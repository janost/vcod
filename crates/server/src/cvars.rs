//! The server's cvar table. `GameHost` owns it while the script runs and
//! `Server` reads it back every frame, the same shape as the configstring
//! table: one owner at a time, no half-synced copy.
//!
//! Configstrings 140..203 hold the names of the mirrored cvars and
//! 204..267 their values, paired by offset 64, and the client runs
//! `Cvar_Set(cs[140 + i], cs[204 + i])` down the block until a value is
//! empty. The block is sorted by name, not written in call order. The
//! engine's writer is in `docs/research/cod11-map-cycle.md` 3.2.

use std::collections::BTreeMap;
use vcod_common::fguard;
use vcod_common::game::Game;
use vcod_common::text::{cmd_tokenize, split_commands, with_ascii_lowercase};
use vcod_gsc::ErrorKind;

mod no_effect;
mod registry;

use no_effect::no_effect;
pub use no_effect::no_effect_now;
pub use vcod_common::net::protocol::{
    CS_CVAR_NAMES_V1 as MIRROR_NAMES, CS_CVAR_VALUES_V1 as MIRROR_VALUES,
};

/// The 21 cvars the game module registers into the mirror at init, before
/// any script runs: its cvar table's 0x800-flagged rows. Values are the
/// retail capture's, recorded in docs/research/cod11-server-handshake.md.
const ENGINE_MIRRORED: &[(&str, &str)] = &[
    ("bg_duck2prone_time", "400"),
    ("bg_foliagesnd_fastinterval", "500"),
    ("bg_foliagesnd_maxspeed", "180"),
    ("bg_foliagesnd_minspeed", "40"),
    ("bg_foliagesnd_resetinterval", "500"),
    ("bg_foliagesnd_slowinterval", "1500"),
    ("bg_ladder_yawcap", "100"),
    ("bg_prone2duck_time", "400"),
    ("bg_prone_softyawedge", "1"),
    ("bg_prone_yawcap", "85"),
    ("bg_viewheight_crouched", "40"),
    ("bg_viewheight_prone", "11"),
    ("bg_viewheight_standing", "60"),
    ("g_ScoresBanner_Allies", "gfx/hud/hud@mpflag_american.tga"),
    ("g_ScoresBanner_Axis", "gfx/hud/hud@mpflag_german.tga"),
    ("g_ScoresBanner_None", "gfx/hud/hud@mpflag_none.tga"),
    (
        "g_ScoresBanner_Spectators",
        "gfx/hud/hud@mpflag_spectator.tga",
    ),
    ("g_TeamColor_Allies", "0.5 0.5 1"),
    ("g_TeamColor_Axis", "1 0.5 0.5"),
    ("g_TeamName_Allies", "GAME_ALLIES"),
    ("g_TeamName_Axis", "GAME_AXIS"),
];

/// Rows of the same table that are not mirrored but that something here
/// reads. `character\_utility::useOptionalModels` gates every character
/// script's gear model precaches on `g_useGear`, so without it the model
/// configstring block loses every gear model
/// (docs/research/cod11-gsc-object-model.md section 18). The two fall damage
/// bounds are the server's own `PM_CrashLand` input and ride systeminfo
/// (docs/research/cod11-player-clip.md 8.3). `g_weaponrespawn` is the
/// seconds a `spawnflags & 8` weapon takes to come back
/// (docs/research/cod11-items.md section 7).
///
/// The middle field is the row's `cvarlist` flag letters. Every other
/// registered cvar is in [`registry::REGISTRY`].
const ENGINE_DEFAULTS: &[(&str, &str, &str)] = &[
    ("g_useGear", "AL", "1"),
    ("bg_fallDamageMinHeight", "C", "256"),
    ("bg_fallDamageMaxHeight", "C", "480"),
    ("g_weaponrespawn", "", "5"),
];

/// `cvar_t` flag bits, in `cvarlist`'s column order: the letters
/// `S U R I A L C` (`Cvar_List_f`, cod_lnxded 0x806f530).
pub mod flag {
    pub const ARCHIVE: u16 = 0x1;
    pub const USERINFO: u16 = 0x2;
    pub const SERVERINFO: u16 = 0x4;
    /// `cvarlist` has no column for it; only the 1.5 rows that ride
    /// configstring 1 carry it here ([`super::registry::SYSTEMINFO_V6`]).
    pub const SYSTEMINFO: u16 = 0x8;
    pub const INIT: u16 = 0x10;
    pub const LATCH: u16 = 0x20;
    pub const ROM: u16 = 0x40;
    pub const CHEAT: u16 = 0x200;
    /// 1.5's and UO's `setCvar(name, value, true)`: serverinfo until the next
    /// level load clears it (cod11-map-cycle.md 5.5.2, "The 0x2000 flag").
    /// CoD2's 0x400 here (cod2-protocol.md 15.4.1.5).
    pub const SCRIPT_SERVERINFO: u16 = 0x2000;
    /// What `Cvar_InfoString` of the serverinfo takes, and `cvarlist`'s `S`
    /// (1.5b 0x8094623, 0x8073c11).
    pub const ANY_SERVERINFO: u16 = SERVERINFO | SCRIPT_SERVERINFO;
    /// Not a cvar's flag: what a write that changes a mirrored cvar ORs
    /// into the modified flags, CoD2's and CoD4's 0x100
    /// (cod4-handshake.md 2.1).
    pub const MIRRORED: u16 = 0x100;
    /// Bit and letter, in the order `cvarlist` prints them.
    pub const COLUMNS: [(u16, char); 7] = [
        (SERVERINFO, 'S'),
        (USERINFO, 'U'),
        (ROM, 'R'),
        (INIT, 'I'),
        (ARCHIVE, 'A'),
        (LATCH, 'L'),
        (CHEAT, 'C'),
    ];

    pub fn parse(letters: &str) -> u16 {
        COLUMNS
            .iter()
            .filter(|(_, c)| letters.contains(*c))
            .fold(0, |f, (b, _)| f | b)
    }
}

#[derive(Clone)]
struct Cvar {
    /// The registration spelling. Lookup folds, the mirror does not: the
    /// capture holds `g_TeamName_Allies`, not `g_teamname_allies`.
    name: String,
    value: String,
    /// `resetString`: the value the cvar was created with, by a `set` or a
    /// registration, which a console query prints beside the value. A
    /// registration of a cvar a `set` created takes over its default, which
    /// is why retail's `scr_allow_fg42` reads `"0"` with default `"1"`.
    default: String,
    /// Created by a `set` and not registered since.
    user_created: bool,
    /// Last written by something other than a registration or a cfg exec:
    /// the command line, the console, rcon or a script. A level load's cfg
    /// ([`Cvars::exec_cfg_under_sets`]) leaves such a value alone.
    set_by_hand: bool,
    /// A registration or a config of the game names it: a set by hand is
    /// no misspelling.
    known: bool,
    flags: u16,
    /// `latchedString`: a console write to a `LATCH` cvar, taken at the
    /// next level load by [`Cvars::apply_latched`].
    latched: Option<String>,
    /// In the 140/204 mirror. Set by `makeCvarServerInfo`, which despite
    /// its name does not put the cvar in configstring 0: retail's cs 0
    /// holds only the `sv_*` and `g_gametype` set.
    mirrored: bool,
    /// A CoD2 dvar's domain ([`Cvars::register_domain`]).
    domain: Option<Domain>,
    /// CoD2's `modified` byte (`[dvar+7]`): set by a write that changes the
    /// value (0x80b2e4d), cleared only by [`Cvars::clear_modified`].
    modified: bool,
}

impl Cvar {
    /// What a write that changes the value ORs into the modified flags.
    fn modified_bits(&self) -> u16 {
        self.flags | if self.mirrored { flag::MIRRORED } else { 0 }
    }
}

/// The domain CoD2's `Dvar_RegisterInt` (0x80b403a), `Dvar_RegisterFloat`
/// (0x80b408c) or `Dvar_RegisterBool` (0x80b3fd2) gives a dvar: an int's
/// or a float's min and max (cod2-protocol.md 15.4.1). The dvar holds a
/// number, so a value it takes reads back rendered: `%i` of its `atoi`,
/// `%g` of its `atof` as a float, `1` or `0` for a bool (0x80b187c). A dvar
/// with none is a string one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Domain {
    Int(i32, i32),
    Float(f32, f32),
    Bool,
    /// CoD2's colour dvar: four components, no bounds (type 8, 0x80b27a3).
    Color,
}

/// CoD2's and CoD4's dvar flags the console's set refuses or holds on
/// (CoD2 0x80b2bfa..0x80b2c8f, cod2-protocol.md 15.4.1.2; CoD4
/// 0x81a0646..0x81a086b, cod4-handshake.md 14.5), and a registration over a
/// `set`-made dvar reads (CoD2 0x80b377b..0x80b37a9).
pub mod dvar_flag {
    pub const WRITE_PROTECTED: u16 = 0x10;
    pub const LATCH: u16 = 0x20;
    pub const ROM: u16 = 0x40;
    pub const CHEAT: u16 = 0x80;

    /// `flags`' four bits above and the serverinfo (4) and systeminfo (8)
    /// bits as [`super::flag`]'s, the same ones but for the cheat bit (0x200
    /// there).
    pub fn to_cvar(flags: u16) -> u16 {
        use super::flag;
        [
            (flag::SERVERINFO, flag::SERVERINFO),
            (flag::SYSTEMINFO, flag::SYSTEMINFO),
            (WRITE_PROTECTED, flag::INIT),
            (LATCH, flag::LATCH),
            (ROM, flag::ROM),
            (CHEAT, flag::CHEAT),
        ]
        .iter()
        .filter(|(bit, _)| flags & bit != 0)
        .fold(0, |f, (_, to)| f | to)
    }
}

/// A colour dvar's value as CoD2 keeps it: four components, a missing or
/// unreadable one 0, a fifth dropped, each clamped to 0..1 and stored as a
/// byte, printed back `%g` of the byte over 255. The console's `set`, the
/// command line's `+set` and a script's `setCvar` all read back this way
/// (cod2-protocol.md 15.4.1.6).
pub fn quantize_colour(value: &str) -> String {
    let mut parts = value.split_whitespace().map(vcod_common::text::atof);
    (0..4)
        .map(|_| {
            let v = fguard::clamp64(parts.next().unwrap_or(0.0), 0.0, 1.0);
            vcod_gsc::format_g(f32::from((v * 255.0).round() as u8) / 255.0)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Domain {
    fn atof(value: &str) -> f32 {
        vcod_common::text::atof(value) as f32
    }

    /// The test at 0x80b21dc. A NaN is unordered against both bounds and
    /// passes, as there.
    fn holds(self, value: &str) -> bool {
        match self {
            Domain::Int(lo, hi) => (lo..=hi).contains(&vcod_common::text::atoi(value)),
            Domain::Float(lo, hi) => {
                let v = Self::atof(value);
                !(v < lo || v > hi)
            }
            Domain::Bool | Domain::Color => true,
        }
    }

    /// `value` as the dvar stores it.
    fn render(self, value: &str) -> String {
        match self {
            Domain::Int(..) => vcod_common::text::atoi(value).to_string(),
            Domain::Float(..) => vcod_gsc::format_g(Self::atof(value)),
            // `atoi != 0` (0x80b1a58): `0.5` reads 0, `-3` reads 1.
            Domain::Bool => u8::from(vcod_common::text::atoi(value) != 0).to_string(),
            Domain::Color => quantize_colour(value),
        }
    }

    /// `value` clamped into the domain (0x80b20b8), rendered.
    fn clamp(self, value: &str) -> String {
        match self {
            Domain::Int(lo, hi) => vcod_common::text::atoi(value).clamp(lo, hi).to_string(),
            Domain::Float(lo, hi) => {
                let v = Self::atof(value);
                vcod_gsc::format_g(if v < lo {
                    lo
                } else if v > hi {
                    hi
                } else {
                    v
                })
            }
            Domain::Bool | Domain::Color => self.render(value),
        }
    }

    /// The domain line (0x80b245c): an int bound at `i32::MIN` or
    /// `i32::MAX`, or a float one at `-f32::MAX` or `f32::MAX`, is open.
    pub fn describe(self) -> String {
        let g = vcod_gsc::format_g;
        match self {
            Domain::Int(i32::MIN, i32::MAX) => "Domain is any integer".into(),
            Domain::Int(i32::MIN, hi) => format!("Domain is any integer {hi} or smaller"),
            Domain::Int(lo, i32::MAX) => format!("Domain is any integer {lo} or bigger"),
            Domain::Int(lo, hi) => format!("Domain is any integer from {lo} to {hi}"),
            Domain::Float(lo, hi) => match (lo == -f32::MAX, hi == f32::MAX) {
                (true, true) => "Domain is any number".into(),
                (true, false) => format!("Domain is any number {} or smaller", g(hi)),
                (false, true) => format!("Domain is any number {} or bigger", g(lo)),
                (false, false) => format!("Domain is any number from {} to {}", g(lo), g(hi)),
            },
            Domain::Bool => "Domain is 0 or 1".into(),
            Domain::Color => "Domain is any 4-component color, in RGBA format".into(),
        }
    }
}

/// What a console write did; the message, if any, is `Cvar_Set2`'s.
/// The roots file commands resolve names under, write protected in every
/// game (cod4-handshake.md 14.1, cod2-protocol.md 17.5).
pub const FILE_ROOTS: &[&str] = &["fs_basepath", "fs_homepath", "fs_game"];

/// Whether `name` is one of [`FILE_ROOTS`].
pub fn is_file_root(name: &str) -> bool {
    FILE_ROOTS.iter().any(|r| r.eq_ignore_ascii_case(name))
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConsoleSet {
    /// The value is live.
    Applied,
    /// Held for the next level load, or a latch cleared; the live value
    /// is unchanged.
    Latched(Option<String>),
    /// Refused: read only, write protected or cheat protected.
    Refused(String),
}

#[derive(Clone)]
pub struct Cvars {
    /// Keyed by the folded name, so lookup is case-insensitive the way
    /// `Cvar_FindVar` is, while the mirror keeps the registration
    /// spelling.
    vars: BTreeMap<String, Cvar>,
    /// Where the protocol's mirror block sits (`CsLayout::cvar_names`).
    mirror: &'static vcod_common::net::protocol::CsLayout,
    /// CoD2's `dvar_modifiedFlags` (0x85abe04), CoD4's (0x1402b260): the
    /// flags of every dvar a write changed, OR'd, until
    /// [`Cvars::take_modified_flags`].
    modified_flags: u16,
}

impl Default for Cvars {
    fn default() -> Self {
        Cvars::new()
    }
}

impl Cvars {
    /// The cvar any spelling of `name` names, found without allocating.
    fn var(&self, name: &str) -> Option<&Cvar> {
        with_ascii_lowercase(name, |n| self.vars.get(n))
    }

    fn var_mut(&mut self, name: &str) -> Option<&mut Cvar> {
        with_ascii_lowercase(name, |n| self.vars.get_mut(n))
    }

    pub fn new() -> Cvars {
        Cvars::for_protocol(1)
    }

    /// The table a server speaking `protocol` starts from: 1.1's, or for 6
    /// 1.5b's, which mirrors and registers a different set
    /// ([`registry::REGISTRY_V6`]), or for 22 United Offensive's, 1.5's with
    /// its own rows on top ([`registry::REGISTRY_V22`]).
    pub fn for_protocol(protocol: u32) -> Cvars {
        let uo = protocol == 22;
        let v6 = protocol == 6 || uo;
        let mut cv = Cvars {
            vars: BTreeMap::new(),
            modified_flags: 0,
            mirror: vcod_common::net::protocol::Cod1Wire::by_version(Game::Cod1, protocol)
                .map_or(&vcod_common::net::protocol::PROTOCOL_V1.cs, |p| &p.cs),
        };
        let mirrored = ENGINE_MIRRORED
            .iter()
            .filter(|(n, _)| !(v6 && registry::UNMIRRORED_V6.contains(n)))
            .chain(if v6 { registry::MIRRORED_V6 } else { &[] })
            .chain(if uo { registry::MIRRORED_V22 } else { &[] });
        for &(name, value) in mirrored {
            cv.make_server_info(name, value);
        }
        let v22: &[_] = if uo { registry::REGISTRY_V22 } else { &[] };
        let v6_rows = if v6 { registry::REGISTRY_V6 } else { &[] }
            .iter()
            .filter(|(n, ..)| !v22.iter().any(|(o, ..)| o == n));
        let overlay: Vec<&(&str, &str, &str)> = v6_rows.chain(v22).collect();
        let base = ENGINE_DEFAULTS
            .iter()
            .chain(registry::REGISTRY)
            .chain(registry::VCOD_ONLY)
            .filter(|(n, ..)| !overlay.iter().any(|(o, ..)| o == n));
        for &(name, flags, value) in base.chain(overlay.iter().copied()) {
            cv.register(name, value);
            cv.add_flags(name, flag::parse(flags));
        }
        let systeminfo: &[&str] = if uo { registry::SYSTEMINFO_V22 } else { &[] };
        if v6 {
            for name in registry::SYSTEMINFO_V6.iter().chain(systeminfo) {
                cv.add_flags(name, flag::SYSTEMINFO);
            }
        }
        cv
    }

    /// `G_SetUICvars` (1.5 game.mp 0x4ec08), which 1.5's `G_InitGame` runs
    /// at every level load: the vote, friendly fire, killcam and timeout
    /// settings copied into the `ui_*` rows configstring 1 carries.
    pub fn set_ui_cvars(&mut self) {
        const PAIRS: &[(&str, &str)] = &[
            ("g_allowvote", "ui_allowvote"),
            ("g_allowVoteMapRestart", "ui_allowVoteMapRestart"),
            ("g_allowVoteMapRotate", "ui_allowVoteMapRotate"),
            ("g_allowVoteTypeMap", "ui_allowVoteTypeMap"),
            ("g_allowVoteMap", "ui_allowVoteMap"),
            ("g_allowVoteGameType", "ui_allowVoteGameType"),
            ("g_allowVoteKick", "ui_allowVoteKick"),
            ("g_allowVoteClientKick", "ui_allowVoteClientKick"),
            ("g_allowVoteTempBanUser", "ui_allowVoteTempBanUser"),
            ("g_allowVoteTempBanClient", "ui_allowVoteTempBanClient"),
            ("g_allowVoteDrawFriend", "ui_allowVoteDrawFriend"),
            ("g_allowVoteKillCam", "ui_allowVoteKillCam"),
            ("g_allowVoteFriendlyFire", "ui_allowVoteFriendlyFire"),
            ("scr_drawfriend", "ui_drawfriend"),
            ("scr_friendlyfire", "ui_friendlyfire"),
            ("scr_killcam", "ui_killcam"),
            ("g_timeoutsAllowed", "ui_timeoutsAllowed"),
            ("g_timeoutBank", "ui_timeoutBank"),
            ("g_timeoutLength", "ui_timeoutLength"),
            ("g_timeoutRecovery", "ui_timeoutRecovery"),
        ];
        for (from, to) in PAIRS {
            let v = self.get(from).to_string();
            self.set(to, &v);
        }
    }

    pub fn get(&self, name: &str) -> &str {
        self.var(name).map_or("", |c| c.value.as_str())
    }

    /// `Cvar_Command`'s view of one cvar: the registration spelling, the
    /// value and the default. `None` when no such cvar exists.
    pub fn lookup(&self, name: &str) -> Option<(&str, &str, &str)> {
        self.var(name)
            .map(|c| (c.name.as_str(), c.value.as_str(), c.default.as_str()))
    }

    /// Whether a `set` made the cvar rather than a registration.
    pub fn user_created(&self, name: &str) -> bool {
        self.var(name).is_some_and(|c| c.user_created)
    }

    /// `Cvar_Set`: registers the cvar if it does not exist, and never
    /// changes an existing one's flags. A dvar with a domain refuses a value
    /// off it and keeps its own ([`Cvars::refusal`]), and stores one it
    /// takes rendered ([`Domain`]). Forced (`Cvar_Set2`'s force, a dvar
    /// set's source 0), so a latched value waiting is gone.
    pub fn set(&mut self, name: &str, value: &str) {
        if let Some(msg) = self.refusal(name, value) {
            log::info!("{}", msg.trim_end());
            return;
        }
        let rendered = self
            .var(name)
            .and_then(|c| c.domain)
            .map(|d| d.render(value));
        let value = rendered.as_deref().unwrap_or(value);
        let entry = self
            .vars
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| Cvar {
                name: name.to_string(),
                value: String::new(),
                default: value.to_string(),
                user_created: true,
                set_by_hand: false,
                known: false,
                flags: 0,
                latched: None,
                mirrored: false,
                domain: None,
                modified: false,
            });
        if entry.value != value {
            entry.modified = true;
            self.modified_flags |= entry.modified_bits();
        }
        entry.value = value.to_string();
        entry.latched = None;
        entry.set_by_hand = true;
    }

    /// What to tell an admin whose `--set` of `name` does nothing on
    /// `game`: a cvar without effect, or a name that no script (`scripted`)
    /// and nothing else knows, with the nearest one that is known.
    pub fn idle_set(&self, game: Game, name: &str, scripted: bool) -> Option<String> {
        if let Some(line) = no_effect(game, name) {
            return Some(format!("--set {line}"));
        }
        if scripted || self.var(name).is_none_or(|c| c.known) {
            return None;
        }
        let near = (self.vars.values().filter(|c| c.known))
            .map(|c| (vcod_common::text::edit_distance(name, &c.name), &c.name))
            .min()
            .filter(|(d, _)| *d <= 2)
            .map_or(String::new(), |(_, n)| format!(" (did you mean {n}?)"));
        Some(format!("--set {name}: no cvar of that name is known{near}"))
    }

    /// The domain of a dvar that has one.
    pub fn domain(&self, name: &str) -> Option<Domain> {
        self.var(name)?.domain
    }

    /// CoD2's `Dvar_SetVariant` (0x80b2afa) on a dvar with a domain: a
    /// value off it (the test at 0x80b2b5f) prints these two lines and is
    /// not stored (cod2-combat.md 6.3.1.1).
    pub fn refusal(&self, name: &str, value: &str) -> Option<String> {
        let c = self.var(name)?;
        let d = c.domain?;
        (!d.holds(value)).then(|| {
            format!(
                "'{}' is not a valid value for dvar '{}'\n  {}\n",
                d.render(value),
                c.name,
                d.describe()
            )
        })
    }

    /// CoD2's `Dvar_RegisterInt`, `Dvar_RegisterFloat` or
    /// `Dvar_RegisterBool`: [`Cvars::register`] with a domain and the
    /// registration's `flags` ([`Cvars::constrain`]).
    pub fn register_domain(&mut self, name: &str, default: &str, domain: Domain, flags: u16) {
        self.register(name, default);
        self.constrain(name, domain, flags);
    }

    /// The domain half of a CoD2 registration, over a cvar that exists. The
    /// first one takes a value set before it, by the command line, as
    /// 0x80b3740 does a `set`-made dvar's: the default when `flags` holds
    /// [`dvar_flag::ROM`], or [`dvar_flag::CHEAT`] with `sv_cheats` 0;
    /// otherwise clamped into the domain (0x80b20b8, reached from 0x80b3811)
    /// and rendered (cod2-protocol.md 15.4.1.1). A later one keeps the value.
    pub fn constrain(&mut self, name: &str, domain: Domain, flags: u16) {
        let reset =
            flags & dvar_flag::ROM != 0 || (flags & dvar_flag::CHEAT != 0 && self.cheats_off());
        let Some(c) = self.var_mut(name) else {
            return;
        };
        if c.domain.is_none() {
            c.value = if reset {
                c.default.clone()
            } else {
                domain.clamp(&c.value)
            };
        }
        c.domain = Some(domain);
        c.flags |= dvar_flag::to_cvar(flags);
    }

    /// `sv_cheats` reads 0.
    fn cheats_off(&self) -> bool {
        self.var("sv_cheats")
            .is_some_and(|c| vcod_common::text::atoi(&c.value) == 0)
    }

    /// ORs a CoD2 or CoD4 registration's `flags` ([`dvar_flag`]) into an
    /// existing dvar.
    pub fn add_dvar_flags(&mut self, name: &str, flags: u16) {
        self.add_flags(name, dvar_flag::to_cvar(flags));
    }

    /// Why the console set (CoD2 0x80b2afa, CoD4's from 0x81a0646) refuses
    /// `name value`, in its order: a value off the domain
    /// ([`Cvars::refusal`]), then read only (0x40), write protected (0x10),
    /// and cheat protected (0x80 while `sv_cheats` is 0). The flag lines name the dvar as registered
    /// (cod2-protocol.md 15.4.1.2).
    pub fn dvar_refusal(&self, name: &str, value: &str) -> Option<String> {
        if let Some(msg) = self.refusal(name, value) {
            return Some(msg);
        }
        let c = self.var(name)?;
        let why = if c.flags & flag::ROM != 0 {
            "read only"
        } else if c.flags & flag::INIT != 0 {
            "write protected"
        } else if c.flags & flag::CHEAT != 0 && self.cheats_off() {
            "cheat protected"
        } else {
            return None;
        };
        Some(format!("{} is {why}.\n", c.name))
    }

    /// The console set of a latched dvar (CoD2 0x80b2c91..0x80b2ce4, CoD4
    /// 0x81a0666..0x81a06fd): the value, rendered, waits for the next registration, and the line says
    /// so unless it is the live one. `None` when `name` does not latch.
    pub fn dvar_latch(&mut self, name: &str, value: &str) -> Option<Option<String>> {
        let c = self.var_mut(name).filter(|c| c.flags & flag::LATCH != 0)?;
        let v = c
            .domain
            .map_or_else(|| value.to_string(), |d| d.render(value));
        let msg = (v != c.value).then(|| format!("{} will be changed upon restarting.\n", c.name));
        c.latched = Some(v);
        Some(msg)
    }

    /// CoD2's console query of a dvar (0x8063057): the value and the
    /// default, the latched value if one waits, and the domain line, `any
    /// text` for a string dvar (cod2-protocol.md 15.4.1.1).
    pub fn query(&self, name: &str) -> Option<String> {
        let domain = self
            .domain(name)
            .map_or_else(|| "Domain is any text".to_string(), Domain::describe);
        Some(format!("{}  {domain}\n", self.query_values(name)?))
    }

    /// [`Cvars::query`] without the domain line.
    pub fn query_values(&self, name: &str) -> Option<String> {
        let c = self.var(name)?;
        let mut out = format!(
            "\"{}\" is: \"{}^7\" default: \"{}^7\"\n",
            c.name, c.value, c.default
        );
        // Printed while it differs from the value (0x80b2a94).
        if let Some(l) = c.latched.as_ref().filter(|l| **l != c.value) {
            out.push_str(&format!("latched: \"{l}\"\n"));
        }
        Some(out)
    }

    /// `Cvar_Set2` without `force`, as `set` and a bare `<name> <value>`
    /// reach it: read-only, init and cheat cvars refuse, a latched one
    /// holds the value for the next load. `cheats` is `sv_cheats`.
    /// The messages name the cvar as the caller spelled it.
    pub fn console_set(&mut self, name: &str, value: &str, cheats: bool) -> ConsoleSet {
        let Some(c) = with_ascii_lowercase(name, |n| self.vars.get_mut(n)) else {
            self.set(name, value);
            return ConsoleSet::Applied;
        };
        if c.flags & flag::ROM != 0 {
            return ConsoleSet::Refused(format!("{name} is read only.\n"));
        }
        if c.flags & flag::INIT != 0 {
            return ConsoleSet::Refused(format!("{name} is write protected.\n"));
        }
        if c.flags & flag::LATCH != 0 {
            return ConsoleSet::Latched(latch(&mut c.latched, &c.value, name, value));
        }
        if c.flags & flag::CHEAT != 0 && !cheats {
            return ConsoleSet::Refused(format!("{name} is cheat protected.\n"));
        }
        if c.value != value {
            c.modified = true;
            self.modified_flags |= c.modified_bits();
        }
        c.value = value.to_string();
        c.set_by_hand = true;
        ConsoleSet::Applied
    }

    /// Whether a write changed `name`'s value since the last
    /// [`Cvars::clear_modified`].
    pub fn modified(&self, name: &str) -> bool {
        self.var(name).is_some_and(|c| c.modified)
    }

    /// `Dvar_ClearModified` (0x80b2eec).
    pub fn clear_modified(&mut self, name: &str) {
        if let Some(c) = self.var_mut(name) {
            c.modified = false;
        }
    }

    /// The value a latched cvar waits with, if any.
    pub fn latched(&self, name: &str) -> Option<&str> {
        self.var(name).and_then(|c| c.latched.as_deref())
    }

    /// A level load's `Cvar_Get` of every latched cvar: the waiting value
    /// goes live.
    pub fn apply_latched(&mut self) {
        for c in self.vars.values_mut() {
            if let Some(v) = c.latched.take() {
                if c.value != v {
                    c.modified = true;
                    self.modified_flags |= c.modified_bits();
                }
                c.value = v;
                c.set_by_hand = true;
            }
        }
    }

    /// A CoD2 registration of each of `names`: a waiting value goes live
    /// (cod2-protocol.md 15.4.1.2).
    pub fn apply_latched_of(&mut self, names: &[&str]) {
        for name in names {
            let Some(c) = with_ascii_lowercase(name, |n| self.vars.get_mut(n)) else {
                continue;
            };
            if let Some(v) = c.latched.take() {
                if c.value != v {
                    c.modified = true;
                    self.modified_flags |= c.modified_bits();
                }
                c.value = v;
                c.set_by_hand = true;
            }
        }
    }

    /// Whether a write changed a dvar carrying one of `bits` since the last
    /// call, those bits cleared: `SV_Frame`'s test at its head (CoD2
    /// 0x8096d16, CoD4 `SV_PreFrame` 0x8176f5d).
    pub fn take_modified_flags(&mut self, bits: u16) -> bool {
        let hit = self.modified_flags & bits != 0;
        self.modified_flags &= !bits;
        hit
    }

    /// ORs flag bits into an existing cvar, as a registration does.
    pub fn add_flags(&mut self, name: &str, bits: u16) {
        if let Some(c) = self.var_mut(name) {
            c.flags |= bits;
        }
    }

    /// Every cvar's name as registered, case-folded order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.vars.values().map(|c| c.name.as_str())
    }

    /// `Cvar_InfoString(bit)`: every cvar carrying `bit` as `(name,
    /// value)`, case-folded order, empty values left out as
    /// `Info_SetValueForKey` leaves them.
    pub fn info_pairs(&self, bit: u16) -> impl Iterator<Item = (&str, &str)> {
        self.vars
            .values()
            .filter(move |c| c.flags & bit != 0 && !c.value.is_empty())
            .map(|c| (c.name.as_str(), c.value.as_str()))
    }

    /// Gives an existing cvar `name`'s spelling, as another game registers
    /// it (CoD4's `sv_floodprotect` over CoD1's `sv_floodProtect`).
    pub fn respell(&mut self, name: &str) {
        if let Some(c) = self.var_mut(name) {
            c.name = name.to_string();
        }
    }

    /// Clears `bits` on every cvar.
    pub fn clear_flags(&mut self, bits: u16) {
        for c in self.vars.values_mut() {
            c.flags &= !bits;
        }
    }

    /// Clears `bits` on every cvar sorted at or past `first`, case folded.
    pub fn clear_flags_from(&mut self, first: &str, bits: u16) {
        for (_, c) in self.vars.range_mut(first.to_ascii_lowercase()..) {
            c.flags &= !bits;
        }
    }

    /// Every cvar carrying `bit` as `(name, value)`, case-folded order,
    /// a latched value in place of the live one, empty values kept: what
    /// CoD4's `writeconfig` archives (cod4-handshake.md 14.1).
    pub fn flagged(&self, bit: u16) -> impl Iterator<Item = (&str, &str)> {
        self.vars
            .values()
            .filter(move |c| c.flags & bit != 0)
            .map(|c| (c.name.as_str(), c.latched.as_deref().unwrap_or(&c.value)))
    }

    pub fn flags(&self, name: &str) -> Option<u16> {
        self.var(name).map(|c| c.flags)
    }

    /// `Cvar_List_f` (cod_lnxded 0x806f530): every cvar whose name matches
    /// `filter` (`com_filter`), sorted case-folded, each
    /// as seven flag columns, the name and the quoted value; then the
    /// count of every cvar, matched or not, twice.
    pub fn list(&self, filter: Option<&str>) -> String {
        let mut out = String::new();
        for c in self.vars.values() {
            if filter.is_some_and(|f| !com_filter(f, &c.name)) {
                continue;
            }
            for (bit, letter) in flag::COLUMNS {
                let bit = if bit == flag::SERVERINFO {
                    flag::ANY_SERVERINFO
                } else {
                    bit
                };
                out.push(if c.flags & bit != 0 { letter } else { ' ' });
            }
            out.push_str(&format!(" {} \"{}\"\n", c.name, c.value));
        }
        let n = self.vars.len();
        out.push_str(&format!("\n{n} total cvars\n{n} cvar indexes\n"));
        out
    }

    /// `Cvar_Get(name, default)`: takes the default only when the cvar does
    /// not exist, so a cvar already set on the command line keeps its
    /// value. This is how a cvar table's row is seeded, and the opposite of
    /// `set` above: seeding with `set` would silently overwrite whatever
    /// the operator passed.
    pub fn register(&mut self, name: &str, default: &str) {
        let c = self
            .vars
            .entry(name.to_ascii_lowercase())
            .or_insert_with(|| Cvar {
                name: name.to_string(),
                value: default.to_string(),
                default: default.to_string(),
                user_created: false,
                set_by_hand: false,
                known: true,
                flags: 0,
                latched: None,
                mirrored: false,
                domain: None,
                modified: false,
            });
        c.known = true;
        if c.user_created && !default.is_empty() {
            c.user_created = false;
            c.default = default.to_string();
        }
    }

    /// Another game's registration of a row 1.1's table may already hold:
    /// `set`, and `value` the default too, which the console query prints
    /// and a CoD2 read-only or cheat registration resets to.
    pub fn reregister(&mut self, name: &str, value: &str) {
        self.register(name, value);
        self.set(name, value);
        let c = self.var_mut(name).expect("registered");
        c.default = value.to_string();
    }

    /// Applies a config file's `set`, `seta`, `sets` and `setu` lines, as
    /// `Cvar_Set` each (`seta` archives too), and returns how many it
    /// applied. `bind`, `unbindall` and everything else in the file is
    /// dropped: nothing else in `default_mp.cfg` reaches a dedicated
    /// server's cvar table. A line is split as the console splits it
    /// (`Cmd_TokenizeString`) and a set's value is argv 2 onward joined, as
    /// the console's `set` takes it (cod11-server-handshake.md, Cvars).
    ///
    /// `set` and not `register` is the right primitive here. Nothing the
    /// stock file names is in the game module's own cvar table, so there is
    /// no registration to lose, and `set` never flags a cvar into the
    /// 140/204 mirror: a `scr_*` value from the file reaches the mirror
    /// only if a script later calls `makeCvarServerInfo` on that name,
    /// which keeps the existing value.
    pub fn exec_cfg(&mut self, game: Game, text: &str) -> usize {
        self.exec_cfg_lines(game, text, false)
    }

    /// [`Self::exec_cfg`] under the command line: a cvar the operator or a
    /// script already set (`+set` runs after the startup configs) keeps its
    /// value, its default value included.
    pub fn exec_cfg_under_sets(&mut self, game: Game, text: &str) -> usize {
        self.exec_cfg_lines(game, text, true)
    }

    fn exec_cfg_lines(&mut self, game: Game, text: &str, under_sets: bool) -> usize {
        let mut applied = 0;
        for line in split_commands(text) {
            let argv = cmd_tokenize(game, &line);
            let Some(cmd) = argv.first().map(|c| c.to_ascii_lowercase()) else {
                continue;
            };
            if !matches!(cmd.as_str(), "set" | "seta" | "sets" | "setu") {
                continue;
            }
            let Some((name, value)) = set_args(&argv) else {
                continue;
            };
            let held = |c: &&mut Cvar| under_sets && c.set_by_hand;
            if let Some(c) = self.var_mut(name).filter(held) {
                c.known = true;
                continue;
            }
            self.set(name, &value);
            let c = self.var_mut(name).expect("set just made it");
            c.set_by_hand = false;
            c.known = true;
            if cmd == "seta" {
                c.flags |= flag::ARCHIVE;
            }
            applied += 1;
        }
        applied
    }

    /// `makeCvarServerInfo(name, default)`: `register` plus the mirror
    /// flag, which it sets whether or not the cvar already existed.
    pub fn make_server_info(&mut self, name: &str, default: &str) {
        self.register(name, default);
        if let Some(c) = self.var_mut(name) {
            c.mirrored = true;
        }
    }

    /// Another game's mirror: the block at `layout`'s `cvar_names`, and
    /// `rows` its engine's mirrored dvars at their defaults in place of the
    /// 1.1 table's (CoD2's, cod2-protocol.md 15.4).
    pub fn remirror(
        &mut self,
        layout: &'static vcod_common::net::protocol::CsLayout,
        rows: &[(&str, &str)],
    ) {
        for c in self.vars.values_mut() {
            c.mirrored = false;
        }
        self.mirror = layout;
        for &(name, value) in rows {
            self.register(name, value);
            if let Some(c) = self.var_mut(name) {
                c.value = value.to_string();
                c.default = value.to_string();
                c.mirrored = true;
            }
        }
    }

    /// Rebuilds the 140/204 block from the flagged set, sorted by folded
    /// name: the 1.5b capture puts `ui_allow_thompson` before
    /// `ui_allowVote`, which byte order would not
    /// (docs/research/cod15-protocol-diff.md, "Server side").
    pub fn write_mirror(&self, cs: &mut [String]) -> Result<(), ErrorKind> {
        // `vars` iterates in folded-name order.
        let flagged: Vec<&Cvar> = self.vars.values().filter(|c| c.mirrored).collect();
        let (first, last) = self.mirror.cvar_names;
        let values = self.mirror.cvar_values;
        if flagged.len() > last + 1 - first {
            // Checked before the clear loop below: `engine::tick` passes its
            // live configstring table in, and an overflow here must leave
            // the previous frame's mirror stale rather than wipe it.
            return Err(ErrorKind::BadType("cvar mirror range exhausted"));
        }
        for i in (first..=last).chain(values..=values + last - first) {
            cs[i] = String::new();
        }
        for (n, c) in flagged.iter().enumerate() {
            cs[first + n] = c.name.clone();
            cs[values + n] = c.value.clone();
        }
        Ok(())
    }

    /// The mirrored cvars' names and values in folded-name order, the
    /// order the engines' walks take.
    pub fn mirrored(&self) -> impl Iterator<Item = (&str, &str)> {
        (self.vars.values())
            .filter(|c| c.mirrored)
            .map(|c| (c.name.as_str(), c.value.as_str()))
    }

    /// CoD2's mirror write over the block `cs` holds (0x806412c, 0x8092abe;
    /// cod2-protocol.md 15.4.1.7): each mirrored cvar in folded-name order
    /// to the slot holding its name (case folded), else to the first empty
    /// one, whose name goes first; then its value. The writes in order,
    /// unchanged ones included. On an empty block this is [`Self::write_mirror`].
    pub fn mirror_writes(&self, cs: &[String]) -> Result<Vec<(usize, String)>, ErrorKind> {
        let (first, last) = self.mirror.cvar_names;
        let values = self.mirror.cvar_values;
        let mut names: Vec<&str> = cs[first..=last].iter().map(String::as_str).collect();
        let mut writes = Vec::new();
        for c in self.vars.values().filter(|c| c.mirrored) {
            let Some(n) =
                (names.iter()).position(|s| s.is_empty() || s.eq_ignore_ascii_case(&c.name))
            else {
                return Err(ErrorKind::BadType("cvar mirror range exhausted"));
            };
            if names[n].is_empty() {
                names[n] = &c.name;
                writes.push((first + n, c.name.clone()));
            }
            writes.push((values + n, c.value.clone()));
        }
        Ok(writes)
    }
}

/// The `LATCH` arm of `Cvar_Set2`, measured on retail: the live value
/// clears a waiting one silently, the waiting value again is silent, and
/// anything else waits and says so.
pub fn latch(latched: &mut Option<String>, live: &str, name: &str, value: &str) -> Option<String> {
    if value == live {
        *latched = None;
        None
    } else if latched.as_deref() == Some(value) {
        None
    } else {
        *latched = Some(value.to_string());
        Some(format!("{name} will be changed upon restarting.\n"))
    }
}

/// `Com_Filter` (cod_lnxded 0x8067774), case-insensitive: a prefix match
/// (the filter's end matches whatever is left of the name), `?` steps one
/// character, `*` finds the first occurrence of the run up to the next `*`
/// or `?` (a `[` in that run is literal), `[...]` is a set with `a-z`
/// ranges, `]]` a literal `]` in one, and `[[` drops the first `[`
/// (handshake doc, "Console commands over rcon"). A `?` past the name's
/// end leaves retail reading past its terminator; that position matches
/// nothing more here.
fn com_filter(filter: &str, name: &str) -> bool {
    let (f, n) = (filter.as_bytes(), name.as_bytes());
    // The name's byte at `i`: its terminator at the end, `None` past it.
    let at = |i: usize| match i.cmp(&n.len()) {
        std::cmp::Ordering::Less => Some(n[i].to_ascii_uppercase()),
        std::cmp::Ordering::Equal => Some(0),
        std::cmp::Ordering::Greater => None,
    };
    let up = |c: u8| c.to_ascii_uppercase();
    let set_end = |fi: usize| f[fi] == b']' && f.get(fi + 1) != Some(&b']');
    let (mut fi, mut ni) = (0, 0);
    while fi < f.len() {
        match f[fi] {
            b'*' => {
                fi += 1;
                let start = fi;
                while fi < f.len() && f[fi] != b'*' && f[fi] != b'?' {
                    fi += 1;
                }
                let run = &f[start..fi];
                if run.is_empty() {
                    continue;
                }
                let Some(rest) = n.get(ni..) else {
                    return false;
                };
                match rest
                    .windows(run.len())
                    .position(|w| w.eq_ignore_ascii_case(run))
                {
                    Some(p) => ni += p + run.len(),
                    None => return false,
                }
            }
            b'?' => {
                fi += 1;
                ni += 1;
            }
            b'[' if f.get(fi + 1) == Some(&b'[') => fi += 1,
            b'[' => {
                fi += 1;
                let Some(c) = at(ni) else {
                    return false;
                };
                let mut found = false;
                while fi < f.len() && !found && !set_end(fi) {
                    let hi = f.get(fi + 2).copied();
                    if f.get(fi + 1) == Some(&b'-')
                        && hi.is_some_and(|h| h != b']' || f.get(fi + 3) == Some(&b']'))
                    {
                        found = (up(f[fi])..=up(f[fi + 2])).contains(&c);
                        fi += 3;
                    } else {
                        found = up(f[fi]) == c;
                        fi += 1;
                    }
                }
                if !found {
                    return false;
                }
                while fi < f.len() && !set_end(fi) {
                    fi += 1;
                }
                fi += 1;
                ni += 1;
            }
            c => {
                if at(ni) != Some(up(c)) {
                    return false;
                }
                fi += 1;
                ni += 1;
            }
        }
    }
    true
}

/// A `set`-family command's name and value off its argv: argv 1 and
/// argv 2 onward joined by single spaces, `None` under three arguments,
/// where retail prints its usage line (cod11-server-handshake.md, Cvars).
pub fn set_args(argv: &[String]) -> Option<(&str, String)> {
    (argv.len() >= 3).then(|| (argv[1].as_str(), argv[2..].join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1.5 table mirrors what the 1.5b gamestate's 140/204 block carries
    /// before the scripts add theirs (`gamestate-1.5.bin`, less
    /// `scr_layoutimage` and the `ui_*` rows the stock scripts make), sorted
    /// by folded name, which puts `ui_allow_bar` before `ui_allowVote`.
    #[test]
    fn a_15_table_mirrors_15bs_set() {
        let mut cv = Cvars::for_protocol(6);
        let mut cs = vec![String::new(); 2048];
        cv.write_mirror(&mut cs).unwrap();
        let names: Vec<&str> = MIRROR_NAMES
            .map(|i| cs[i].as_str())
            .take_while(|n| !n.is_empty())
            .collect();
        assert_eq!(
            names,
            [
                "bg_foliagesnd_fastinterval",
                "bg_foliagesnd_maxspeed",
                "bg_foliagesnd_minspeed",
                "bg_foliagesnd_resetinterval",
                "bg_foliagesnd_slowinterval",
                "bg_ladder_yawcap",
                "bg_prone_yawcap",
                "bg_viewheight_crouched",
                "bg_viewheight_prone",
                "bg_viewheight_standing",
                "cg_bobAmplitudeDucked",
                "cg_bobAmplitudeProne",
                "cg_bobAmplitudeStanding",
                "cg_bobMax",
                "g_ScoresBanner_Allies",
                "g_ScoresBanner_Axis",
                "g_ScoresBanner_None",
                "g_ScoresBanner_Spectators",
                "g_TeamColor_Allies",
                "g_TeamColor_Axis",
                "g_TeamName_Allies",
                "g_TeamName_Axis",
                "timescale",
            ]
        );
        cv.make_server_info("ui_allowVote", "1");
        cv.make_server_info("ui_allow_bar", "1");
        cv.write_mirror(&mut cs).unwrap();
        let at = |n: &str| MIRROR_NAMES.clone().find(|&i| cs[i] == n).unwrap();
        assert!(at("ui_allow_bar") < at("ui_allowVote"));
        assert_eq!(cv.get("protocol"), "6");
        assert_eq!(cv.get("shortversion"), "1.5");
        assert_eq!(cv.flags("scr_killcam"), Some(flag::parse("SRA")));
    }

    /// `g_useGear` is in the game module's own cvar table with default
    /// `"1"` and flags 0x21, not the 0x800 the mirrored set carries, so it
    /// never reaches the 140/204 block, but every character script gates
    /// its gear model precaches on it through
    /// `character\_utility::useOptionalModels`, so a missing default costs
    /// the model configstring block every gear model on the map.
    #[test]
    fn g_use_gear_defaults_to_one_and_stays_out_of_the_mirror() {
        let cv = Cvars::new();
        assert_eq!(cv.get("g_useGear"), "1");
        let mut cs = vec![String::new(); 2048];
        cv.write_mirror(&mut cs).unwrap();
        assert!(!cs[MIRROR_NAMES].iter().any(|n| n == "g_useGear"));
    }

    /// The 20 stock script cvars beyond the engine's 21: the 18
    /// `scr_allow_*` names and `scr_motd` that `_teams::initGlobalCvars()`
    /// passes to `makeCvarServerInfo`, plus `scr_layoutimage`, flagged
    /// earlier in `Callback_StartGameType`. Names and values are the
    /// retail capture's 161..180 / 225..244 block
    /// (crates/server/tests/fixtures/configstrings/mp_pavlov-dm.txt).
    ///
    /// `scr_allow_fg42` is `"0"` here (slot 164/228 in that capture) while
    /// every other `scr_allow_*` is `"1"`. Activision's own
    /// `_teams::initGlobalCvars()` passes `"1"` as fg42's default too, and
    /// `makeCvarServerInfo` never overwrites a cvar that already has a
    /// value, so that call is not what produced the `"0"`. What did is
    /// `default_mp.cfg`, which the engine execs at startup and whose line
    /// 95 is `set scr_allow_fg42 0`: the file's only `scr_allow_*` row
    /// set to `0` (docs/research/cod11-gsc-object-model.md section 18).
    /// `Server::cvars` runs the file, so this table is a transcription of
    /// the capture, not a source of values.
    const STOCK_SCRIPT_CVARS: &[(&str, &str)] = &[
        ("scr_allow_bar", "1"),
        ("scr_allow_bren", "1"),
        ("scr_allow_enfield", "1"),
        ("scr_allow_fg42", "0"),
        ("scr_allow_kar98k", "1"),
        ("scr_allow_kar98ksniper", "1"),
        ("scr_allow_m1carbine", "1"),
        ("scr_allow_m1garand", "1"),
        ("scr_allow_mp40", "1"),
        ("scr_allow_mp44", "1"),
        ("scr_allow_nagant", "1"),
        ("scr_allow_nagantsniper", "1"),
        ("scr_allow_panzerfaust", "1"),
        ("scr_allow_ppsh", "1"),
        ("scr_allow_springfield", "1"),
        ("scr_allow_sten", "1"),
        ("scr_allow_thompson", "1"),
        ("scr_allow_vote", "1"),
        ("scr_layoutimage", "levelshots/layouts/hud@layout_mp_pavlov"),
        ("scr_motd", ""),
    ];

    /// The mirror is a sorted rebuild of the flagged set, not a call-order
    /// log. `scr_layoutimage` is flagged in `Callback_StartGameType`,
    /// before `_teams::initGlobalCvars()` runs its 18 calls, and still
    /// lands after every `scr_allow_*`; `scr_motd`, one of those 18, lands
    /// last. Registering the full stock flagged set (the 21 engine cvars
    /// plus these 20) is what makes the absolute slots match the retail
    /// capture; a handful of cvars sorts into different slots than the
    /// stock set does.
    #[test]
    fn the_mirror_is_sorted_not_call_ordered() {
        let mut cv = Cvars::new();
        let mut cs = vec![String::new(); 2048];
        for &(name, value) in STOCK_SCRIPT_CVARS {
            cv.make_server_info(name, value);
        }
        cv.write_mirror(&mut cs).unwrap();
        assert_eq!(cs[178], "scr_allow_vote");
        assert_eq!(cs[179], "scr_layoutimage");
        assert_eq!(cs[180], "scr_motd");
        assert_eq!(cs[243], "levelshots/layouts/hud@layout_mp_pavlov");
        // scr_motd's value is empty, which is also the client's loop stop
        // condition, so 244 stays unset.
        assert_eq!(cs[244], "");
    }

    /// The 21 cvars the engine registers into the mirror before any script
    /// runs, from the retail capture's 140..160 block.
    #[test]
    fn the_engine_defaults_fill_140_to_160() {
        let cv = Cvars::new();
        let mut cs = vec![String::new(); 2048];
        cv.write_mirror(&mut cs).unwrap();
        assert_eq!(cs[140], "bg_duck2prone_time");
        assert_eq!(cs[204], "400");
        assert_eq!(cs[152], "bg_viewheight_standing");
        assert_eq!(cs[216], "60");
        assert_eq!(cs[159], "g_TeamName_Allies");
        assert_eq!(cs[223], "GAME_ALLIES");
        assert_eq!(cs[160], "g_TeamName_Axis");
        assert_eq!(cs[224], "GAME_AXIS");
    }

    /// `exec_cfg` takes the `set` lines and nothing else, dequotes a
    /// quoted value, stops at a `//` comment, and overwrites a value that
    /// is already there the way `Cvar_Set` does. The shapes here are all
    /// from `default_mp.cfg` itself: tab-separated binds, a `set` whose
    /// value is quoted, and a commented-out line.
    #[test]
    fn exec_cfg_applies_set_lines_only() {
        let mut cv = Cvars::new();
        cv.set("scr_allow_fg42", "1");
        let applied = cv.exec_cfg(
            Game::Cod1,
            concat!(
                "// Hello Dave, Would you like to play a game?\r\n",
                "unbindall\r\n",
                "bind\tPAUSE\t\t\"toggle cl_paused\"\r\n",
                "//set scr_allow_mp40 0\r\n",
                "set scr_allow_fg42 0\r\n",
                "set m_pitch \"0.022\"\r\n",
            ),
        );
        assert_eq!(applied, 2);
        assert_eq!(cv.get("scr_allow_fg42"), "0");
        assert_eq!(cv.get("m_pitch"), "0.022");
        assert_eq!(cv.get("scr_allow_mp40"), "");
        assert_eq!(cv.get("toggle cl_paused"), "");
    }

    /// A level load's cfg under the command line: a registered cvar the
    /// operator set, to its default value too, keeps it; one only the
    /// registration or an earlier cfg wrote takes the file's. A line is the
    /// console's: `seta` sets and archives, argv 2 onward is the value, and
    /// a `set` with no value is a usage line, not an empty write.
    #[test]
    fn exec_cfg_under_sets_keeps_what_was_set_by_hand() {
        let mut cv = Cvars::new();
        for name in ["scr_dm_scorelimit", "scr_dm_timelimit", "scr_motd"] {
            cv.register(name, "30");
        }
        cv.set("scr_dm_scorelimit", "30");
        let cfg =
            "set scr_dm_scorelimit 50\nset scr_dm_timelimit 20\nseta scr_motd \"a\" b c\nset g_x\n";
        assert_eq!(cv.exec_cfg_under_sets(Game::Cod2, cfg), 2);
        assert_eq!(cv.get("scr_dm_scorelimit"), "30");
        assert_eq!(cv.get("scr_dm_timelimit"), "20");
        assert_eq!(cv.get("scr_motd"), "a b c");
        assert!(cv.lookup("g_x").is_none());
        assert_eq!(
            cv.flags("scr_motd").map(|f| f & flag::ARCHIVE),
            Some(flag::ARCHIVE)
        );
        assert_eq!(
            cv.exec_cfg_under_sets(Game::Cod2, "set scr_dm_timelimit 25\n"),
            1,
            "a cfg's own value is not the operator's"
        );
        assert_eq!(cv.get("scr_dm_timelimit"), "25");
        cv.set("g_pasword", "x");
        cv.set("unlike", "x");
        cv.set("scr_tdm_timelimit", "5");
        cv.exec_cfg_under_sets(Game::Cod2, "set scr_tdm_timelimit 30\n");
        let idle = |name| cv.idle_set(Game::Cod2, name, false);
        for known in ["scr_dm_scorelimit", "scr_tdm_timelimit", "G_Speed"] {
            assert_eq!(idle(known), None, "{known}");
        }
        assert_eq!(
            idle("g_pasword").as_deref(),
            Some("--set g_pasword: no cvar of that name is known (did you mean g_password?)")
        );
        assert_eq!(
            idle("unlike").as_deref(),
            Some("--set unlike: no cvar of that name is known")
        );
        assert_eq!(
            idle("SV_FPS").as_deref(),
            Some("--set sv_fps has no effect: the server always runs 20 frames a second")
        );
    }

    /// A cfg value never reaches the 140/204 mirror by itself: `set` does
    /// not flag, so a `scr_*` row only appears there once a script's
    /// `makeCvarServerInfo` flags that name, and then with the cfg's value
    /// rather than the script's default. That pair is exactly how retail's
    /// slot 228 reads `0` while `_teams::initGlobalCvars()` passes `"1"`.
    #[test]
    fn a_cfg_value_enters_the_mirror_only_when_a_script_flags_it() {
        let mut cv = Cvars::new();
        cv.exec_cfg(
            Game::Cod1,
            "set scr_allow_fg42 0\nset scr_dm_scorelimit 50\n",
        );
        let mut cs = vec![String::new(); 2048];
        cv.write_mirror(&mut cs).unwrap();
        assert!(!cs[MIRROR_NAMES].iter().any(|n| n == "scr_allow_fg42"));
        cv.make_server_info("scr_allow_fg42", "1");
        cv.write_mirror(&mut cs).unwrap();
        let at = cs[MIRROR_NAMES]
            .iter()
            .position(|n| n == "scr_allow_fg42")
            .expect("flagged now");
        assert_eq!(cs[MIRROR_VALUES.start() + at], "0");
        assert!(!cs[MIRROR_NAMES].iter().any(|n| n == "scr_dm_scorelimit"));
    }

    /// `setCvar` on a mirrored cvar updates the mirrored value; on an
    /// unflagged one it does not enter the mirror at all.
    #[test]
    fn set_updates_a_mirrored_value_and_does_not_flag_a_new_one() {
        let mut cv = Cvars::new();
        let mut cs = vec![String::new(); 2048];
        cv.set("g_TeamName_Allies", "MPSCRIPT_RUSSIAN");
        cv.set("scr_dm_scorelimit", "50");
        cv.write_mirror(&mut cs).unwrap();
        assert_eq!(cs[223], "MPSCRIPT_RUSSIAN");
        assert!(!cs[140..=203].contains(&"scr_dm_scorelimit".to_string()));
        assert_eq!(cv.get("scr_dm_scorelimit"), "50");
    }

    /// CoD2's mirror write: a cvar new to the block takes its first empty
    /// slot, not its sorted place, name then value; a known one writes its
    /// value alone, found by its folded name.
    #[test]
    fn mirror_writes_append_a_new_cvar_and_keep_the_known_slots() {
        let mut cv = Cvars::new();
        let mut cs = vec![String::new(); 2048];
        cv.write_mirror(&mut cs).unwrap();
        let used = cs[MIRROR_NAMES].iter().filter(|n| !n.is_empty()).count();
        cs[140] = cs[140].to_uppercase();
        cv.make_server_info("aa_probe", "7");
        let writes = cv.mirror_writes(&cs).unwrap();
        assert_eq!(writes.len(), used + 2);
        assert_eq!(writes[0], (140 + used, "aa_probe".into()));
        assert_eq!(writes[1], (204 + used, "7".into()));
        assert!(
            writes[2..]
                .iter()
                .all(|&(i, ref v)| MIRROR_VALUES.contains(&i) && *v == cs[i])
        );
        assert_eq!(writes[2].0, 204);
    }

    /// The mirror never reaches a slot the static table owns; 140..267 is
    /// clear of all six.
    #[test]
    fn the_mirror_is_clear_of_the_static_table() {
        for &(i, _) in crate::configstrings::STATIC {
            assert!(
                !MIRROR_NAMES.contains(&i) && !MIRROR_VALUES.contains(&i),
                "the static table sets {i}, which the mirror writes"
            );
        }
    }
    /// `cvarlist g_*` off a retail 1.1d server before any client joined
    /// (handshake doc, "Console commands over rcon"): flag columns, case-folded order, every
    /// engine and game module row. That server's archived config had
    /// `g_logSync 1`; the default is 0.
    #[test]
    fn cvarlist_matches_retail() {
        let mut cv = Cvars::new();
        cv.set("g_logSync", "1");
        let want = concat!(
            "        g_allowVote \"1\"\n",
            "    A   g_banIPs \"\"\n",
            "      C g_bounds_height_standing \"70\"\n",
            "      C g_bounds_width \"30\"\n",
            "    A   g_complaintlimit \"3\"\n",
            "        g_debugAlloc \"0\"\n",
            "      C g_debuganim \"0\"\n",
            "      C g_debugBullets \"0\"\n",
            "      C g_debugDamage \"0\"\n",
            "      C g_debugLocDamage \"0\"\n",
            "        g_debugMove \"0\"\n",
            "        g_debugProneCheck \"0\"\n",
            "        g_debugProneCheckDepthCheck \"1\"\n",
            "      C g_debugShowHit \"0\"\n",
            "      C g_dumpAnims \"-1\"\n",
            "S    L  g_gametype \"dm\"\n",
            "        g_gravity \"800\"\n",
            "        g_inactivity \"0\"\n",
            "        g_intermissionDelay \"1000\"\n",
            "        g_knockback \"1000\"\n",
            "        g_listEntity \"0\"\n",
            "    A   g_log \"games_mp.log\"\n",
            "    A   g_logSync \"1\"\n",
            "        g_motd \"\"\n",
            "        g_no_script_spam \"0\"\n",
            "        g_password \"\"\n",
            "        g_ScoresBanner_Allies \"gfx/hud/hud@mpflag_american.tga\"\n",
            "        g_ScoresBanner_Axis \"gfx/hud/hud@mpflag_german.tga\"\n",
            "        g_ScoresBanner_None \"gfx/hud/hud@mpflag_none.tga\"\n",
            "        g_ScoresBanner_Spectators \"gfx/hud/hud@mpflag_spectator.tga\"\n",
            "        g_scriptMainMenu \"\"\n",
            "        g_smoothClients \"1\"\n",
            "        g_speed \"190\"\n",
            "        g_synchronousClients \"0\"\n",
            "        g_TeamColor_Allies \"0.5 0.5 1\"\n",
            "        g_TeamColor_Axis \"1 0.5 0.5\"\n",
            "        g_TeamName_Allies \"GAME_ALLIES\"\n",
            "        g_TeamName_Axis \"GAME_AXIS\"\n",
            "    AL  g_useGear \"1\"\n",
            "    A   g_voiceChatsAllowed \"4\"\n",
            "        g_weaponAmmoPools \"0\"\n",
            "        g_weaponrespawn \"5\"\n",
        );
        let n = cv.vars.len();
        assert_eq!(
            cv.list(Some("g_*")),
            format!("{want}\n{n} total cvars\n{n} cvar indexes\n")
        );
        assert_eq!(
            cv.list(Some("G_SPEED")),
            format!("        g_speed \"190\"\n\n{n} total cvars\n{n} cvar indexes\n")
        );
        assert!(
            cv.list(Some("*_debugMove"))
                .starts_with("        g_debugMove \"0\"\n\n")
        );
    }

    /// The registry was captured off a server started with its own
    /// rcon password; a fresh table carries none, as retail's default is
    /// empty (BUG-104).
    #[test]
    fn a_fresh_table_has_no_rcon_password() {
        for p in [1, 6, 22] {
            assert_eq!(Cvars::for_protocol(p).get("rconPassword"), "", "{p}");
        }
    }

    /// `cvarlist <filter>` on a retail 1.1d server's 210 cvars (handshake
    /// doc, "Console commands over rcon"): the names each filter listed.
    #[test]
    fn com_filter_matches_retail() {
        let cv = Cvars::new();
        let listed = |f: &str| -> Vec<&str> {
            cv.vars
                .values()
                .map(|c| c.name.as_str())
                .filter(|n| com_filter(f, n))
                .collect()
        };
        let fs = [
            "fs_basegame",
            "fs_basepath",
            "fs_cdpath",
            "fs_copyfiles",
            "fs_debug",
            "fs_game",
            "fs_homepath",
            "fs_ignoreLozalized",
            "fs_restrict",
        ];
        assert_eq!(listed("fs_"), fs);
        for f in [
            "g_spe",
            "g_spe?",
            "g_speed??",
            "[[g]_speed",
            "g_s[pq-r]",
            "G_[A-z]PEED",
        ] {
            assert_eq!(listed(f), ["g_speed"], "{f}");
        }
        assert_eq!(listed("sv_*rate"), ["sv_maxRate"]);
        assert_eq!(listed("*speeds"), ["com_speeds"]);
        assert_eq!(
            listed("g_[s]"),
            [
                "g_ScoresBanner_Allies",
                "g_ScoresBanner_Axis",
                "g_ScoresBanner_None",
                "g_ScoresBanner_Spectators",
                "g_scriptMainMenu",
                "g_smoothClients",
                "g_speed",
                "g_synchronousClients",
            ]
        );
        // A `[` inside a `*` run is literal; `[]` and `[` past the name's
        // end never match.
        for f in ["*_[s]", "*[ab]", "g_s[]]", "g_speed[]", "g_speed[a]"] {
            assert!(listed(f).is_empty(), "{f}");
        }
    }

    /// `Cvar_Set2`'s refusals and its latch, each string as retail printed
    /// it over rcon.
    #[test]
    fn console_writes_follow_the_flags() {
        let mut cv = Cvars::new();
        let refused = |m: &str| ConsoleSet::Refused(m.to_string());
        assert_eq!(
            cv.console_set("sv_cheats", "1", false),
            refused("sv_cheats is read only.\n")
        );
        assert_eq!(
            cv.console_set("fs_game", "x", false),
            refused("fs_game is write protected.\n")
        );
        assert_eq!(
            cv.console_set("timescale", "2", false),
            refused("timescale is cheat protected.\n")
        );
        assert_eq!(cv.console_set("timescale", "2", true), ConsoleSet::Applied);
        assert_eq!(cv.get("timescale"), "2");

        assert_eq!(
            cv.console_set("g_useGear", "0", false),
            ConsoleSet::Latched(Some("g_useGear will be changed upon restarting.\n".into()))
        );
        assert_eq!(
            cv.console_set("g_useGear", "0", false),
            ConsoleSet::Latched(None)
        );
        assert_eq!(
            (cv.get("g_useGear"), cv.latched("g_usegear")),
            ("1", Some("0"))
        );
        // The live value again clears the latch without a word.
        assert_eq!(
            cv.console_set("g_useGear", "1", false),
            ConsoleSet::Latched(None)
        );
        assert_eq!(cv.latched("g_useGear"), None);
        cv.console_set("g_useGear", "0", false);
        cv.apply_latched();
        assert_eq!((cv.get("g_useGear"), cv.latched("g_useGear")), ("0", None));
    }

    /// A registration takes over the default of a cvar a `set` created:
    /// retail's `scr_allow_fg42` reads `"0"` from `default_mp.cfg` and
    /// `default:"1"` from `makeCvarServerInfo`.
    #[test]
    fn a_registration_takes_over_a_set_cvar_s_default() {
        let mut cv = Cvars::new();
        cv.exec_cfg(Game::Cod1, "set scr_allow_fg42 0\n");
        cv.make_server_info("scr_allow_fg42", "1");
        assert_eq!(
            cv.lookup("scr_allow_fg42"),
            Some(("scr_allow_fg42", "0", "1"))
        );
        cv.register("scr_allow_fg42", "2");
        assert_eq!(
            cv.lookup("scr_allow_fg42"),
            Some(("scr_allow_fg42", "0", "1"))
        );
    }

    /// CoD2's int dvar (cod2-combat.md 6.3.1.1): a command-line value off
    /// the domain is clamped at the registration, a later set off it is
    /// refused with retail's two lines and the value stays.
    #[test]
    fn an_int_dvar_clamps_at_registration_and_refuses_off_its_domain() {
        for (set, reads) in [("0", "1"), ("-1", "1"), ("33", "32"), ("2", "2")] {
            let mut cv = Cvars::new();
            cv.set("g_maxDroppedWeapons", set);
            cv.register_domain("g_maxDroppedWeapons", "16", Domain::Int(1, 32), 0);
            assert_eq!(cv.get("g_maxDroppedWeapons"), reads, "+set {set}");
        }
        let mut cv = Cvars::new();
        cv.register_domain("g_maxDroppedWeapons", "16", Domain::Int(1, 32), 0);
        cv.set("g_maxDroppedWeapons", "2");
        assert_eq!(
            cv.refusal("g_maxdroppedweapons", "33").as_deref(),
            Some(
                "'33' is not a valid value for dvar 'g_maxDroppedWeapons'\n  Domain is any integer from 1 to 32\n"
            )
        );
        for v in ["0", "-1", "33"] {
            cv.set("g_maxDroppedWeapons", v);
        }
        assert_eq!(cv.get("g_maxDroppedWeapons"), "2");
    }

    /// A colour dvar's domain line (0x814f200) and the byte-quantized default
    /// retail renders for it (cod2-protocol.md 15.4.1.6).
    #[test]
    fn a_colour_dvar_queries_with_the_rgba_domain_line() {
        let mut cv = Cvars::new();
        cv.register_domain("probe_color", "0.501961 0.501961 1 1", Domain::Color, 0);
        assert_eq!(
            cv.query("probe_color").unwrap(),
            "\"probe_color\" is: \"0.501961 0.501961 1 1^7\" default: \"0.501961 0.501961 1 1^7\"\n  Domain is any 4-component color, in RGBA format\n"
        );
    }

    /// A colour dvar stores bytes: rounded, clamped, a missing component 0,
    /// a fifth dropped (cod2-protocol.md 15.4.1.6).
    #[test]
    fn a_colour_dvar_stores_bytes() {
        for (set, read) in [
            (".25 .25 .75", "0.25098 0.25098 0.74902 0"),
            ("2 -1 0.5", "1 0 0.501961 0"),
            ("0.1 0.2 0.3 0.4 0.5", "0.101961 0.2 0.301961 0.4"),
            ("a b c", "0 0 0 0"),
        ] {
            assert_eq!(quantize_colour(set), read, "{set}");
        }
    }

    /// The domain line's open forms (0x80b245c): a bound at the type's
    /// extreme drops out of the sentence.
    /// The domain line's open forms (0x80b245c): a bound at the type's
    /// extreme drops out of the sentence.
    #[test]
    fn a_domain_line_leaves_out_an_open_bound() {
        let lines = [
            Domain::Int(i32::MIN, i32::MAX),
            Domain::Int(i32::MIN, 5),
            Domain::Int(0, i32::MAX),
            Domain::Float(-f32::MAX, f32::MAX),
            Domain::Float(-f32::MAX, 0.5),
            Domain::Float(1.0, f32::MAX),
            Domain::Float(0.001, 1000.0),
        ]
        .map(Domain::describe);
        assert_eq!(
            lines,
            [
                "Domain is any integer",
                "Domain is any integer 5 or smaller",
                "Domain is any integer 0 or bigger",
                "Domain is any number",
                "Domain is any number 0.5 or smaller",
                "Domain is any number 1 or bigger",
                "Domain is any number from 0.001 to 1000",
            ]
        );
    }

    /// A registration over a command-line value (cod2-protocol.md
    /// 15.4.1.1): the first takes the default for a cheat-flagged dvar
    /// while `sv_cheats` is 0 and clamps a plain one; a later one keeps a
    /// value set in between.
    #[test]
    fn a_cod2_registration_resets_a_cheat_dvar_and_clamps_the_rest() {
        let mut cv = Cvars::new();
        cv.set("sv_cheats", "0");
        cv.register("jump_stepSize", "18");
        cv.set("jump_stepSize", "20");
        cv.set("sv_maxRate", "30000");
        cv.set("g_antilag", "7");
        cv.register_domain("jump_stepSize", "18", Domain::Float(0.0, 64.0), 0x1180);
        cv.register_domain("sv_maxRate", "0", Domain::Int(0, 25000), 0x1005);
        cv.register_domain("g_antilag", "1", Domain::Bool, 0x1005);
        assert_eq!(
            ["jump_stepSize", "sv_maxRate", "g_antilag"].map(|n| cv.get(n)),
            ["18", "25000", "1"]
        );
        cv.set("jump_stepSize", "20");
        cv.register_domain("jump_stepSize", "18", Domain::Float(0.0, 64.0), 0x1180);
        assert_eq!(cv.get("jump_stepSize"), "20");
        for (set, reads) in [("5", "1"), ("0.5", "0"), ("-3", "1"), ("abc", "0")] {
            cv.set("g_antilag", set);
            assert_eq!(cv.get("g_antilag"), reads, "{set}");
        }
    }

    /// The console query's lines (0x8063057): a string dvar's domain is any
    /// text.
    #[test]
    fn a_cod2_query_prints_the_domain_line() {
        let mut cv = Cvars::new();
        cv.set("probe_str", "hello");
        cv.register_domain("sv_pure", "1", Domain::Bool, 0x100c);
        assert_eq!(
            cv.query("probe_str").as_deref(),
            Some("\"probe_str\" is: \"hello^7\" default: \"hello^7\"\n  Domain is any text\n")
        );
        assert_eq!(
            cv.query("sv_pure").as_deref(),
            Some("\"sv_pure\" is: \"1^7\" default: \"1^7\"\n  Domain is 0 or 1\n")
        );
    }

    /// CoD2's console set, retail's capture (cod2-protocol.md 15.4.1.2): the
    /// domain before the flags, the flags' lines under the registered name,
    /// cheat protection only while `sv_cheats` is 0, and a latch that
    /// prints every set off the live value.
    #[test]
    fn a_cod2_console_set_refuses_by_flag_and_latches() {
        let mut cv = Cvars::new();
        cv.clear_flags(flag::ROM | flag::INIT | flag::LATCH | flag::CHEAT);
        cv.register_domain("sv_cheats", "0", Domain::Bool, 0x1018);
        cv.register_domain("dedicated", "2", Domain::Int(0, 2), 0x1040);
        cv.register_domain("timescale", "1", Domain::Float(0.001, 1000.0), 0x1088);
        cv.register_domain("sv_maxclients", "20", Domain::Int(1, 64), 0x1025);
        let refusal = |cv: &Cvars, n, v| cv.dvar_refusal(n, v);
        assert_eq!(
            refusal(&cv, "dedicated", "5").as_deref(),
            Some(
                "'5' is not a valid value for dvar 'dedicated'\n  Domain is any integer from 0 to 2\n"
            )
        );
        assert_eq!(
            refusal(&cv, "DEDICATED", "0").as_deref(),
            Some("dedicated is read only.\n")
        );
        assert_eq!(
            refusal(&cv, "sv_cheats", "1").as_deref(),
            Some("sv_cheats is write protected.\n")
        );
        assert_eq!(
            refusal(&cv, "timescale", "2").as_deref(),
            Some("timescale is cheat protected.\n")
        );
        cv.set("sv_cheats", "1");
        assert_eq!(refusal(&cv, "timescale", "2"), None);
        assert_eq!(refusal(&cv, "sv_maxclients", "8"), None);
        let changed = Some(Some(
            "sv_maxclients will be changed upon restarting.\n".into(),
        ));
        assert_eq!(cv.dvar_latch("sv_maxclients", "8"), changed);
        assert_eq!(cv.dvar_latch("sv_maxclients", "8"), changed);
        assert_eq!(cv.dvar_latch("SV_MAXCLIENTS", "08"), changed);
        assert!(
            cv.query("sv_maxclients")
                .unwrap()
                .contains("latched: \"8\"\n")
        );
        assert_eq!(cv.dvar_latch("sv_maxclients", "20"), Some(None));
        assert!(!cv.query("sv_maxclients").unwrap().contains("latched"));
        assert_eq!(cv.dvar_latch("timescale", "2"), None);
        cv.dvar_latch("sv_maxclients", "8");
        cv.apply_latched_of(&["sv_maxclients"]);
        assert_eq!(cv.get("sv_maxclients"), "8");
    }
}
