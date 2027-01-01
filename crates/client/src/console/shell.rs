//! The console's command layer: retail's tokenizer, a cvar table, key binds
//! and the client commands vcod implements (docs/research/cod11-console.md).
//! Commands that act on the window or the connection come back as
//! [`Effect`]s for `lib.rs` to carry out; the rest run here.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vcod_common::fguard;
use vcod_common::game::Game;
use vcod_common::localize::Localized;
use vcod_common::net::{self, Userinfo};
use vcod_common::text::{
    atof, atoi, atoi_msvc, cmd_tokenize, cvar_float, split_commands, with_ascii_lowercase,
};

use crate::hud::hudelem::format_g;
use crate::play::input::Action;

use super::keys;

/// Something a command asks of the app, in the order the commands ran.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Print(String),
    Clear,
    Connect(String),
    Disconnect,
    Reconnect,
    Quit,
    /// `record [name]`; no name picks the next free `demoNNNN`.
    Record(Option<String>),
    StopRecord,
    /// `demo <name>`, or CoD2's `timedemo <name>`, which plays it under
    /// `timedemo` (Mac 0x14c288).
    Demo {
        name: String,
        timedemo: bool,
    },
    /// `rcon <args>`: the arguments after the word, as tokenized
    /// ([`super::rcon::packet`] rebuilds the line).
    Rcon(Vec<String>),
    /// A client command for the server: `say`, `say_team`, `cmd <text>`.
    Forward(String),
    /// A command the client does not know. Retail forwards it to the server
    /// while connected (`CL_ForwardCommandToServer`), except `+`/`-` ones.
    Unknown {
        word: String,
        line: String,
    },
    /// A `+button` bind's press or release.
    Button(Action, bool),
    /// A one-shot bind (`gocrouch`, `weaponslot`, `weapnext`, `weapalt`).
    Impulse(Action),
    /// `weapon <name|number>`, the argument as typed ("" for none).
    Weapon(String),
    Scores(bool),
    MessageMode {
        team: bool,
    },
    ToggleConsole,
    /// `togglemenu`, a command from CoD2 on (`CoD2MP_s.exe` 0x4107b0),
    /// which every game's `default_mp.cfg` binds Esc to: what Esc does in a
    /// game.
    ToggleMenu,
    /// `centerview` (CoDMP.exe 0x40ab60): level the view.
    CenterView,
    /// `toggle_overlay`, vcod's own: the debug overlay.
    ToggleOverlay,
    /// `cycle_cull`, vcod's own: the next `CullMode`.
    CycleCull,
    /// A userinfo cvar (`name`) changed.
    Userinfo,
    /// A bind or an archived cvar changed.
    SaveConfig,
    /// The player bound or unbound this key, or every one with `unbindall`.
    Rebound(Option<String>),
    /// `exec <file>`: run a config file from the game's search path as
    /// `origin`. The commands after it come as the next effect,
    /// [`Effect::Then`].
    Exec {
        file: String,
        origin: Origin,
    },
    /// The commands after an `exec`, run once its file has: `Cmd_Exec_f`
    /// inserts the file ahead of the rest of the buffer (cod11-console.md 10).
    Then(Rest),
    /// The commands after a `wait`, for [`Shell::hold`].
    Wait {
        frames: u32,
        rest: Rest,
    },
    /// `writeconfig <name>`: the config into a file of that name.
    WriteConfig(String),
    /// `vid_restart`: apply `r_mode` and `r_fullscreen` to the window and
    /// restart the UI.
    VidRestart,
    /// `snd_restart`: reopen the sound output under the latched `mss_*`
    /// cvars, then `vid_restart` (CoDMP.exe 0x40fdf0).
    SndRestart,
    /// CoD4's `r_applyPicmip` (`R_ApplyPicmip`, iw3mp.exe 0x5f2c80): the
    /// picmip dvars read again and the images reloaded at them.
    ApplyPicmip,
    /// `ui_load`: reload the menus off `ui_menuFiles`.
    UiLoad,
    /// `screenshot` (`jpeg` false) or `screenshotJPEG` and the arguments
    /// after the word (crate::screenshot).
    Screenshot {
        jpeg: bool,
        args: Vec<String>,
    },
    /// `mp_QuickMessage`, a cgame command (cgame_mp_x86.dll 0x300140e0):
    /// open the quick message menu.
    QuickMessage,
    /// `mp_quickmap`, a command of UO's cgame (0x30017750): open the map the server names.
    QuickMap,
    /// `cg_shellshock <duration> [file]`, a cgame command (0x30013e70):
    /// the arguments after the word.
    ShellShock(Vec<String>),
    /// CoD2's and CoD4's `openscriptmenu <menu> <response>` (`CL_OpenScriptMenu_f`,
    /// Mac 0x1484fe, iw3mp.exe 0x46d3f0): a script menu response sent as if
    /// `menu` had answered it (docs/research/cod2-protocol.md 9).
    OpenScriptMenu {
        menu: String,
        response: String,
    },
}

/// Who runs a console line, which decides what it may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Typed, or on the command line.
    Console,
    /// A bind's press or release.
    Key,
    /// A config file.
    Config,
    /// The front end on the player's click or key.
    Menu,
    /// A front end menu's own script (`onOpen`, `onClose`).
    Event,
    /// A server's script menu, or a cvar the server wrote.
    Server,
}

/// Commands still to run, in order, each with its own rights: `vstr` puts a
/// server's among the player's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rest {
    lines: VecDeque<(String, Origin)>,
    /// What `lines` takes of a command buffer, an end after each.
    bytes: usize,
}

impl Rest {
    pub fn new(text: &str, origin: Origin) -> Rest {
        let mut rest = Rest::default();
        rest.insert(text, origin);
        rest
    }

    /// `Cbuf_InsertText`: `text` ahead of the others.
    fn insert(&mut self, text: &str, origin: Origin) {
        for line in split_commands(text).into_iter().rev() {
            self.bytes += line.len() + 1;
            self.lines.push_front((line, origin));
        }
    }

    fn pop(&mut self) -> Option<(String, Origin)> {
        let next = self.lines.pop_front()?;
        self.bytes -= next.0.len() + 1;
        Some(next)
    }
}

/// What neither a server's menu nor a menu's own event script runs. The
/// stock ones run none of these.
const NOT_WITHOUT_PLAYER: &[&str] = &[
    "rcon",
    "bind",
    "unbind",
    "unbindall",
    "seta",
    "connect",
    // Hundreds of lines each.
    "bindlist",
    "cmdlist",
    "cvarlist",
];

/// The cvars only the player sets, never a server or a menu: they write
/// files each frame or hold his rcon login.
const LOCAL_CVARS: &[&str] = &[
    "cl_avidemo",
    "cl_forceavidemo",
    "winvoice_save_voice",
    "rconAddress",
    "rconPassword",
];

/// Whether `name` is one of [`LOCAL_CVARS`].
pub fn is_local(name: &str) -> bool {
    LOCAL_CVARS.iter().any(|c| c.eq_ignore_ascii_case(name))
}

impl Origin {
    /// Whether the player wrote the line himself, a config or bind of his
    /// included.
    pub fn is_players(self) -> bool {
        matches!(self, Origin::Console | Origin::Key | Origin::Config)
    }

    fn author(self) -> Author {
        match self {
            Origin::Event | Origin::Server => Author::Server,
            Origin::Console | Origin::Key | Origin::Config | Origin::Menu => Author::Player,
        }
    }

    fn file(self) -> Origin {
        match self {
            Origin::Menu => Origin::Menu,
            Origin::Event | Origin::Server => Origin::Server,
            Origin::Console | Origin::Key | Origin::Config => Origin::Config,
        }
    }

    /// Whether `word` runs. `leads` is a bind's first command, whose
    /// release runs the `-` twin.
    fn runs(self, word: &str, leads: bool) -> bool {
        match (self, word) {
            (Origin::Console, _) => true,
            // The microphone is open while it is held.
            (Origin::Key, "+talk") => leads,
            (_, "+talk") => false,
            (_, "writeconfig") => self.is_players(),
            // CoD2's stock `options_graphics` runs a cfg in its `onOpen`.
            (Origin::Server, "exec") => false,
            (Origin::Server | Origin::Event, w) => !NOT_WITHOUT_PLAYER.contains(&w),
            _ => true,
        }
    }
}

/// Who wrote a cvar's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Author {
    /// `Shell::register`.
    Client,
    /// The player, a config of his or the front end.
    Player,
    /// A server or a menu's own script.
    Server,
}

/// One cvar; `flags` are retail's `CVAR_*`.
#[derive(Debug, Clone)]
pub struct Cvar {
    pub name: String,
    pub value: String,
    pub default: String,
    flags: u32,
    /// A [`LATCH`] cvar's value from the next restart on.
    pub latched: Option<String>,
    value_by: Author,
    default_by: Author,
    /// `Shell::cvar_f32`'s parse of `value`, stamped with the table's write
    /// count: any cvar write makes it stale.
    parsed: std::cell::Cell<Option<(u64, f32)>>,
    domain: Option<Domain>,
}

impl Cvar {
    fn new(name: &str, value: &str, flags: u32, by: Author) -> Cvar {
        Cvar {
            name: name.to_string(),
            value: value.to_string(),
            default: value.to_string(),
            flags,
            latched: None,
            value_by: by,
            default_by: by,
            parsed: Default::default(),
            domain: None,
        }
    }

    /// Whether it has one of `flags`.
    fn is(&self, flags: u32) -> bool {
        self.flags & flags != 0
    }

    /// The rights its value has as a command that `origin` runs. The game's own config and an
    /// older vcod's hold what a server wrote into the client's cvars and not who wrote it.
    fn runs_as(&self, origin: Origin) -> Origin {
        let unknown = self.is(ARCHIVE) && self.default_by == Author::Client;
        match self.value_by == Author::Server || unknown {
            true => Origin::Server,
            false => origin,
        }
    }
}

/// Retail's cvar flag bits (docs/research/cod11-console.md, section 5).
const ARCHIVE: u32 = 0x1;
const USERINFO: u32 = 0x2;
/// `CVAR_INIT`: only the command line or a forced set moves it.
const INIT: u32 = 0x10;
/// `CVAR_LATCH`: a set waits in [`Cvar::latched`] until the next restart.
const LATCH: u32 = 0x20;
/// `CVAR_ROM`: only the client itself sets it ([`Shell::set_rom`]).
const ROM: u32 = 0x40;
/// `CVAR_CHEAT`: only `sv_cheats 1` lets it move off its default.
const CHEAT: u32 = 0x200;

/// The client commands beside the [`BUTTONS`], for `cmdlist` and completion.
const COMMANDS: &[&str] = &[
    "+actionslot",
    "+scores",
    "-actionslot",
    "-scores",
    "bind",
    "bindlist",
    "centerview",
    "cg_shellshock",
    "chatmodepublic",
    "chatmodeteam",
    "clear",
    "cmd",
    "cmdlist",
    "connect",
    "cvarlist",
    "cycle_cull",
    "demo",
    "disconnect",
    "echo",
    "exec",
    "gocrouch",
    "goprone",
    "leaveads",
    "lowerstance",
    "messagemode",
    "messagemode2",
    "mp_quickmap",
    "mp_QuickMessage",
    "openscriptmenu",
    "quit",
    "r_applypicmip",
    "raisestance",
    "rcon",
    "reconnect",
    "record",
    "reset",
    "say",
    "say_team",
    "screenshot",
    "screenshotJPEG",
    "set",
    "seta",
    "setfromcvar",
    "setfromdvar",
    "setRecommended",
    "snd_restart",
    "stoprecord",
    "timedemo",
    "toggle",
    "toggle_overlay",
    "toggleads",
    "toggleconsole",
    "togglecrouch",
    "togglemenu",
    "toggleprone",
    "ui_load",
    "unbind",
    "unbindall",
    "version",
    "vid_restart",
    "vstr",
    "wait",
    "weapalt",
    "weapnext",
    "weapon",
    "weaponslot",
    "weapprev",
    "writeconfig",
];

/// The `+` and `-` commands and the input each holds.
const BUTTONS: &[(&str, Action)] = &[
    ("forward", Action::Forward),
    ("back", Action::Back),
    ("moveleft", Action::Left),
    ("moveright", Action::Right),
    ("gostand", Action::Jump),
    // CoDMP.exe 0x40a670, 0x40a700, 0x40aa60 (cod11-console.md 9).
    ("moveup", Action::MoveUp),
    ("movedown", Action::MoveDown),
    ("prone", Action::HoldProne),
    ("speed", Action::Ads),
    ("attack", Action::Attack),
    ("melee", Action::Melee),
    ("activate", Action::Use),
    ("reload", Action::Reload),
    ("leanleft", Action::LeanLeft),
    ("leanright", Action::LeanRight),
    ("sprint", Action::Sprint),
    ("mlook", Action::MLook),
    ("strafe", Action::Strafe),
    // CoDMP.exe 0x40a7a0..0x40a840 (cod11-console.md 5).
    ("left", Action::TurnLeft),
    ("right", Action::TurnRight),
    ("lookup", Action::LookUp),
    ("lookdown", Action::LookDown),
    ("frag", Action::Frag),
    ("smoke", Action::Smoke),
    ("binoculars", Action::Binoculars),
    ("holdbreath", Action::HoldBreath),
    ("melee_breath", Action::MeleeBreath),
    ("usereload", Action::UseReload),
    // CoD4's (`CL_InitInput`): `+speed_throw` is the held
    // sight with the throw key, as vcod's `+speed` already sends.
    ("speed_throw", Action::Ads),
    ("breath_sprint", Action::BreathSprint),
    ("toggleads_throw", Action::ToggleAdsThrow),
    ("talk", Action::Talk),
];

fn button(word: &str) -> Option<Action> {
    let (_, action) = BUTTONS.iter().find(|(n, _)| *n == word)?;
    Some(*action)
}

/// `weaponslot`'s slot (cgame 0x3000f220, `atol` at 0x3003836a): a name, case
/// folded, else a number. Every protocol's name table is a prefix of UO's, and
/// `PlayInput` refuses a slot past the protocol's last.
fn weapon_slot(arg: &str) -> usize {
    vcod_common::weapon::SLOT_NAMES
        .iter()
        .position(|n| n.eq_ignore_ascii_case(arg))
        .unwrap_or_else(|| usize::try_from(atoi(arg)).unwrap_or(0))
}

/// A CoD1 start's binds without a config: 1.1's and 1.5's `default_mp.cfg`, but
/// for MOUSE2, whose stock `toggle cl_run` is a toggled sight, and ALT, which
/// they leave free.
pub const DEFAULT_BINDS: &[(&str, &str)] = &[
    ("TAB", "+scores"),
    ("SPACE", "+gostand"),
    ("1", "weaponslot primary"),
    ("2", "weaponslot primaryb"),
    ("3", "weaponslot pistol"),
    ("4", "weaponslot grenade"),
    ("`", "toggleconsole"),
    ("A", "+moveleft"),
    ("C", "gocrouch"),
    ("D", "+moveright"),
    ("E", "+leanright"),
    ("F", "+activate"),
    ("M", "weapalt"),
    ("Q", "+leanleft"),
    ("R", "+reload"),
    ("S", "+back"),
    ("T", "messagemode"),
    ("V", "mp_QuickMessage"),
    ("W", "+forward"),
    ("Y", "messagemode2"),
    ("F1", "vote yes"),
    ("F2", "vote no"),
    ("F4", "+scores"),
    ("F12", "screenshotJPEG"),
    ("CTRL", "goprone"),
    // United Offensive's sprint. The cmds of CoD1 and CoD2 have no sprint
    // bit: there it is only the fly camera's boost.
    ("ALT", "+sprint"),
    ("SHIFT", "+melee"),
    ("MOUSE1", "+attack"),
    ("MOUSE2", "+speed"),
    ("MWHEELDOWN", "weapnext"),
    ("MWHEELUP", "weapprev"),
];

/// What UO's `default_mp.cfg` (`localized_english_pakuo01.pk3`) binds
/// beyond [`DEFAULT_BINDS`].
const UO_BINDS: &[(&str, &str)] = &[
    ("5", "weaponslot smokegrenade"),
    ("6", "weaponslot satchel"),
    ("7", "weaponslot binocular"),
    ("G", "mp_quickmap"),
];

/// CoD2 1.3's `default_mp.cfg` binds (`iw_00.iwd`) where they differ
/// from [`DEFAULT_BINDS`]; "" is a key the file leaves free.
const COD2_BINDS: &[(&str, &str)] = &[
    ("SHIFT", "+melee_breath"),
    ("MOUSE2", "toggleads"),
    ("1", "weapnext"),
    ("2", "weapnext"),
    ("3", ""),
    ("MOUSE3", "+frag"),
    ("G", "+frag"),
    ("4", "+smoke"),
    ("B", "+binoculars"),
    ("M", ""),
    ("T", "chatmodepublic"),
    ("X", "openscriptmenu ingame changeweapon"),
    ("Y", "chatmodeteam"),
    ("Z", "+talk"),
    ("MWHEELDOWN", ""),
    ("MWHEELUP", ""),
];

/// CoD4 1.7's `default_mp_controls.cfg` binds (a rawfile of
/// `localized_code_post_gfx_mp.ff`) where they differ from CoD2's; "" is a
/// key the file leaves free.
const COD4_BINDS: &[(&str, &str)] = &[
    ("SHIFT", "+breath_sprint"),
    ("ALT", ""),
    ("MOUSE2", "+toggleads_throw"),
    ("V", "+melee"),
    ("B", "mp_QuickMessage"),
    ("N", "+actionslot 1"),
    ("5", "+actionslot 3"),
    ("6", "+actionslot 4"),
    ("7", "+actionslot 2"),
    ("X", ""),
];

/// Binds a config of an older vcod lacks: (the stamp from which every config has had the
/// choice, key, command, game, whether only on UO). Bound once, where the key is free and
/// no other holds the command ([`Shell::upgrade_config`]).
const LATE_BINDS: &[(u32, &str, &str, Game, bool)] = &[
    // Bound at each start until stamp 3, so a stamp 2 config without them has
    // cleared them.
    (2, "ALT", "+sprint", Game::Cod1, true),
    (2, "Z", "+talk", Game::Cod2, false),
    // M opened the menu whatever it was bound to until stamp 3.
    (3, "M", "togglemenu", Game::Cod1, false),
];

/// The cvars of every game's client, at retail's defaults but for vcod's own (`vc_*` and
/// where a line says so). The first groups are `CL_Init`'s (cod11-console.md 4 and 5).
const COMMON_CVARS: &[(&str, &str, u32)] = &[
    ("name", "Unknown Soldier", ARCHIVE | USERINFO),
    // only a systeminfo moves it
    ("sv_cheats", "0", ROM),
    ("cl_run", "1", ARCHIVE),
    ("scr_conspeed", "3", 0),
    // vcod only (console::scale)
    ("con_scale", "0", ARCHIVE),
    ("sensitivity", "5", ARCHIVE),
    ("m_yaw", "0.022", ARCHIVE),
    ("m_pitch", "0.022", ARCHIVE),
    ("m_forward", "0.25", ARCHIVE),
    ("m_side", "0.25", ARCHIVE),
    // the turn keys' rates (0x41201f..0x412128)
    ("cl_yawspeed", "140", ARCHIVE),
    ("cl_pitchspeed", "140", ARCHIVE),
    ("cl_anglespeedkey", "1.5", 0),
    ("cl_mouseAccel", "0", ARCHIVE),
    // Retail's first-run rate is 5000, which starves snapshots on a busy server.
    ("rate", "25000", ARCHIVE | USERINFO),
    ("snaps", "20", ARCHIVE | USERINFO),
    // only a 1.5 or UO connect sends it (cod15-protocol-diff.md 14)
    ("cl_wwwDownload", "1", ARCHIVE | USERINFO),
    // CoD2's and CoD4's voice chat (cod2-voice.md 4)
    ("cl_voice", "1", ARCHIVE | USERINFO),
    // the body's yaw swings (cod11-combat.md 16.4)
    ("bg_swingSpeed", "0.2", CHEAT),
    // 0 hides the view weapon, 2 keeps it under a scope overlay (cod11-combat.md 17.4)
    ("cg_drawGun", "1", ARCHIVE | CHEAT),
    // gates the weapon-select binds (docs/research/cod11-hud-protocol.md)
    ("cg_weaponCycleDelay", "0", ARCHIVE),
    // cod11-chat.md 3.2
    ("cg_teamChatsOnly", "0", ARCHIVE),
    ("cg_chatHeight", "8", ARCHIVE),
    ("cg_chatTime", "12000", ARCHIVE),
    // cod11-quick-chat.md 2
    ("cg_noVoiceChats", "0", ARCHIVE),
    ("cg_voiceSpriteTime", "6000", ARCHIVE),
    // 1 drops a blob under each player (crate::blob_shadow)
    ("cg_shadows", "0", ARCHIVE | CHEAT),
    // non-zero keeps the forced-stance events off `cl_stance`
    // (docs/research/cod11-mantle.md, "The forced-stance events")
    ("cl_stanceTemp", "0", 0),
    // docs/protocol-1.1.md, "The client's clock"
    ("cl_maxpackets", "30", ARCHIVE),
    ("cl_packetdup", "1", ARCHIVE),
    ("cl_timeNudge", "0", 0),
    // how long a browser ping waits, ms (CoDMP.exe 0x41228d)
    ("cl_maxPing", "800", ARCHIVE),
    // 1.5 and UO: record on the server's `C` and stop on its `D`, name the demo on the
    // `RECORDING` line, shoot a JPEG on its `E` (cod11-demos.md 6, 8 and 10.5)
    ("cg_autodemo", "0", ARCHIVE),
    ("cg_showdemoname", "1", ARCHIVE),
    ("cg_autoscreenshot", "0", ARCHIVE),
    // cod11-demos.md, "Playback"; 10.6 for the last two
    ("timedemo", "0", 0),
    ("cl_freezeDemo", "0", 0),
    ("cl_avidemo", "0", 0),
    ("cl_forceavidemo", "0", 0),
    // Paces every frame (cod11-demos.md 5). Retail's 85 holds high-refresh vsync near
    // 90 fps; 0 is a 1 ms floor.
    ("com_maxfps", "0", ARCHIVE),
    // the browser's password popup edits it (0x4123ea)
    ("password", "", USERINFO),
    // `rcon` reads both (cod11-console.md 7)
    ("rconPassword", "", 0),
    ("rconAddress", "", 0),
    // Retail's is 0 (0x412152). A server's systeminfo value wins either way.
    ("cl_allowDownload", "1", ARCHIVE),
    // vcod only (crate::bloom)
    ("vc_bloom", "0", ARCHIVE),
    ("vc_bloomThreshold", "0.8", ARCHIVE),
    // the browser's (cvar table at 0x40036c8c..0x40036dfc)
    ("ui_netSource", "0", ARCHIVE),
    ("ui_joinGametype", "0", ARCHIVE),
    ("ui_browserShowFull", "1", ARCHIVE),
    ("ui_browserShowEmpty", "1", ARCHIVE),
    ("ui_browserShowPassword", "1", ARCHIVE),
    ("ui_browserShowNoPassword", "1", ARCHIVE),
    // vcod only: 0 leaves CoD4x servers out, most of which authenticate clients
    // (cod4x-protocol.md 18.4)
    ("ui_browserShowCoD4x", "1", ARCHIVE),
    // the menu list `ui_load` reads (0x40036c9c)
    ("ui_menuFiles", "ui_mp/menus.txt", 0),
    // read when the UI loads a menu file (cod11-front-end.md 1)
    ("cl_language", "0", ARCHIVE | LATCH),
    // set by the language check (CoDMP.exe 0x4a9b10)
    ("cl_languagesavailable", "1", 0),
    // Start New Server's (rows at 0x40036c28, 0x40036cc8, 0x40036cd8)
    ("ui_dedicated", "0", ARCHIVE),
    ("ui_netGametype", "0", ARCHIVE),
    ("ui_netGametypeName", "", ARCHIVE),
    // the server cvars CoDMP.exe registers in a client too (0x459130)
    ("g_gametype", "dm", 0),
    ("sv_hostname", "CoDHost", ARCHIVE),
    ("sv_maxclients", "20", 0),
    ("sv_maxRate", "0", ARCHIVE),
    ("sv_minPing", "0", ARCHIVE),
    ("sv_maxPing", "0", ARCHIVE),
    ("sv_pure", "1", 0),
    // vcod only (frontend::create::BOT_ROWS)
    ("vc_bot_minplayers", "0", ARCHIVE),
    ("vc_bot_skill", "1", ARCHIVE),
    // vcod only (cod11-gamma.md 7; crate::ssao, crate::soft_particles)
    ("vc_bicubic", "0", ARCHIVE),
    ("vc_ssao", "0", ARCHIVE),
    ("vc_softParticles", "0", ARCHIVE),
    // vcod only, for the profile's sweep (cod4-client-perf.md 25)
    ("r_vc_normalMaps", "1", 0),
    ("r_vc_film", "1", 0),
    // the mip chain's and the picmip halving's filter (texture_settings::MipFilter)
    ("r_simpleMipMaps", "1", ARCHIVE | LATCH),
    ("r_weightMipMaps", "0", LATCH),
    // texture_settings::prepare, gamma::texture_table
    ("r_colorMipLevels", "0", LATCH),
    ("r_intensity", "1", LATCH),
    // vcod only (crate::shadows)
    ("vc_shadows", "0", ARCHIVE),
    // CoD4 1.7's sun shadow map (cod4-world.md 3.6), on by default (0x62c08c)
    ("sm_enable", "1", ARCHIVE),
    ("sm_sunSampleSizeNear", "0.25", ARCHIVE | CHEAT),
    // the far partition's share of its square and a fixed centre, 0 0 0 for none (0x62c3a3)
    ("sm_sunShadowScale", "1", ARCHIVE | CHEAT),
    ("sm_sunShadowCenter", "0 0 0", CHEAT),
    // the spot light's map (crate::cod4_spotshadow, cod4-world.md 3.5)
    ("r_spotLightShadows", "1", CHEAT),
    ("r_spotLightSModelShadows", "1", CHEAT),
    ("r_spotLightEntityShadows", "1", CHEAT),
    ("sm_spotEnable", "1", 0),
    ("sm_spotShadowFadeTime", "1", 0),
    ("sm_maxLights", "4", 0),
    ("sm_lightScore_eyeProjectDist", "64", 0),
    ("sm_lightScore_spotProjectFrac", "0.125", 0),
    ("sm_polygonOffsetBias", "0.5", 0),
    ("sm_polygonOffsetScale", "2", 0),
    // vcod only (crate::post, crate::sun_shafts)
    ("vc_hdr", "0", ARCHIVE | LATCH),
    ("vc_grade", "0", ARCHIVE),
    ("vc_vignette", "0", ARCHIVE),
    ("vc_grain", "0", ARCHIVE),
    ("vc_sunShafts", "0", ARCHIVE),
    // cod11-shader-scripts.md 8.6; the size and fades 8.6.1 (0x4b3c73..0x4b3cc4)
    ("r_flares", "1", CHEAT),
    ("r_flareSize", "96", CHEAT),
    ("r_flareFadeIn", ".2", CHEAT),
    ("r_flareFadeOut", ".2", CHEAT),
    // a far plane above 0, where linear fog ends too (cod11-shader-scripts.md 8.4.1)
    ("r_zfar", "0", CHEAT),
    // forced LOD tables and distance (CoDMP.exe 0x4b4128..0x4b419a; xmodel-v14-format.md 5.3.1)
    ("r_highLodDist", "-1", CHEAT),
    ("r_mediumLodDist", "0", CHEAT),
    ("r_lowLodDist", "0", CHEAT),
    ("r_lodViewDist", "0", CHEAT),
    // CoD4: 0 still runs the effects but draws none of their sprites (cod4-client-perf.md 15)
    ("fx_draw", "1", CHEAT),
    // the sun's disc and its flare (0x4e84d0)
    ("r_drawSun", "1", ARCHIVE),
    // vcod only: 1 widens the view on a wide window (Hor+) and keeps the HUD's side
    // pieces at its edges; 0 is retail's fixed horizontal fov (camera::view_fov_x).
    ("vc_widescreen", "1", ARCHIVE),
    // vcod only, CoD4: 1 projects the view at the window's own aspect; 0 is 1.7's
    // picked aspect stretched over the window (cod4-front-end.md 10).
    ("vc_windowAspect", "0", ARCHIVE),
    // The size `r_mode -1` asks for (0x4b374b, 0x4b3760); 0 keeps vcod's own window
    // size (crate::video). The pixel aspect is not read.
    ("r_customwidth", "0", ARCHIVE),
    ("r_customheight", "0", ARCHIVE),
    ("r_customaspect", "1", ARCHIVE),
    // vcod only: the window's last size and place (video::WindowPlace)
    ("vc_window", "", ARCHIVE),
    // vcod only: 1 under `--vanilla` (Pk3Fs::vanilla)
    ("vc_vanilla", "0", ROM),
    // The player's mod and a server's systeminfo both force it; a disconnect leaves it
    // (cod11-front-end.md 16).
    ("fs_game", "", INIT),
];

/// The stock options screens' cvars (cod11-front-end.md 14); `r_mode`, `r_fullscreen`, `r_picmip`,
/// `r_picmip2` and `r_swapInterval` are not at retail's registered defaults. `R_Register`
/// (CoDMP.exe 0x4b3300; cod11-gamma.md 1) latches the image settings, 0x44fe60 `mss_khz`.
const MENU_CVARS: &[(&str, &str, u32)] = &[
    ("mss_volume", "0.8", ARCHIVE),
    ("mss_khz", "44", ARCHIVE | LATCH),
    ("mss_3d_provider", "Miles Fast 2D Positional Audio", ARCHIVE),
    ("r_mode", "-1", ARCHIVE),
    ("r_fullscreen", "0", ARCHIVE),
    ("r_picmip", "0", ARCHIVE | LATCH),
    ("r_picmip2", "0", ARCHIVE | LATCH),
    ("r_textureMode", "GL_LINEAR_MIPMAP_NEAREST", ARCHIVE),
    ("r_texturebits", "0", ARCHIVE | LATCH),
    ("r_gamma", "1.0", ARCHIVE),
    ("r_ignorehwgamma", "0", ARCHIVE | LATCH),
    ("r_lodscale", "1", ARCHIVE),
    ("r_lodbias", "0", ARCHIVE),
    ("r_dynamiclight", "1", ARCHIVE),
    ("r_dlightQuality", "1", ARCHIVE),
    ("r_swapInterval", "1", ARCHIVE),
    ("r_nv_fog_dist", "1", ARCHIVE),
    ("cl_freelook", "1", ARCHIVE),
    ("m_filter", "0", ARCHIVE),
    ("cg_drawCrosshair", "1", ARCHIVE),
    ("cg_drawStatus", "1", ARCHIVE),
    // cgame 0x30074ab0
    ("cg_drawCrosshairNames", "1", ARCHIVE),
    // cgame 0x30074ae0
    ("cg_hudAlpha", "1.0", ARCHIVE),
    // Retail reads neither.
    ("cg_drawCompass", "1", ARCHIVE),
    ("cg_drawTeamOverlay", "2", ARCHIVE),
    ("cg_marks", "1", ARCHIVE),
    // cgame 0x30075110
    ("cg_scoreboardScrollStep", "3", ARCHIVE),
    // the spectator's follow key lines (1.1 0x30075120, 1.5 0x30077110, UO
    // 0x300859b0)
    ("cg_descriptiveText", "1", ARCHIVE),
    ("cg_brass", "1", ARCHIVE),
    ("cg_blood", "1", ARCHIVE),
    // the wheel and tread dust (uo cgame 0x30085d60)
    ("cg_vehicletrails", "1", ARCHIVE),
];

/// The voice options' dvars (cod2-voice.md 4, cod4-voice.md 4). vcod reads the
/// level and the scaler (`voice::mic_gain`).
const WINVOICE_DVARS: [(&str, &str, u32); 4] = [
    ("winvoice_mic_mute", "1", ARCHIVE),
    ("winvoice_mic_reclevel", "65535", ARCHIVE),
    ("winvoice_save_voice", "0", ARCHIVE),
    ("winvoice_mic_scaler", "1", ARCHIVE),
];

/// What 1.5's filter popup adds to 1.1's (ui_mp_x86.dll 0x40037dfc, UO's 0x400401cc, CoD2 Mac
/// 0x1506ba). -1 takes any server.
const BROWSER_FILTERS: &[(&str, &str, u32)] = &[
    ("ui_browserShowPure", "1", ARCHIVE),
    ("ui_browserShowDedicated", "0", ARCHIVE),
    ("ui_browserMod", "-1", ARCHIVE),
    ("ui_browserFriendlyfire", "-1", ARCHIVE),
    ("ui_browserKillcam", "-1", ARCHIVE),
    ("ui_browserShowPunkBuster", "-1", ARCHIVE),
];

/// UO's own beside them (0x400401ec).
const UO_BROWSER_FILTERS: &[(&str, &str, u32)] = &[
    ("ui_browserShowJeeps", "-1", ARCHIVE),
    ("ui_browserShowTanks", "-1", ARCHIVE),
];

/// The enum dvars with fixed names (`Dvar_RegisterEnum`): CoD2's off Mac `_textureModeNames`,
/// CoD4's off iw3mp.exe 0x71c5f0.
const ENUM_DVARS: &[(Game, &str, &[&str])] = &[
    (
        Game::Cod2,
        "r_textureMode",
        &["nearest", "linear", "bilinear", "trilinear", "anisotropic"],
    ),
    (
        Game::Cod4,
        "r_aspectRatio",
        &["auto", "standard", "wide 16:10", "wide 16:9"],
    ),
    (
        Game::Cod4,
        "cg_drawFPS",
        &["Off", "Simple", "SimpleRanges", "Verbose"],
    ),
    (Game::Cod4, "r_normalMap", &["Flat", "Unchanged"]),
    (
        Game::Cod4,
        "r_specularMap",
        &["Black", "Unchanged", "White", "Gray"],
    ),
];

/// CoD2's dvars ([`Shell::use_cod2_cvars`]).
const COD2_DVARS: &[(&str, &str, u32)] = &[
    WINVOICE_DVARS[0],
    WINVOICE_DVARS[1],
    WINVOICE_DVARS[2],
    WINVOICE_DVARS[3],
    // `SND_Init` (Mac 0x4b496)
    ("snd_volume", "1", ARCHIVE),
    ("snd_khz", "44", ARCHIVE | LATCH),
    // `Con_Init` (`CoD2MP_s.exe` 0x404050)
    ("con_restricted", "0", ARCHIVE),
    // `CG_Init` (Mac 0x145214; cod2-hud.md 9, 14)
    ("cg_drawMantleHint", "1", ARCHIVE),
    ("cg_drawCrosshairNames", "1", ARCHIVE),
    ("cg_hudChatPosition", "5 150", ARCHIVE),
    ("cg_hudSayPosition", "5 126", ARCHIVE),
    ("cg_hudStanceHintPrints", "0", ARCHIVE),
    ("cg_hintFadeTime", "100", ARCHIVE),
    ("cg_drawLagometer", "0", ARCHIVE),
    // `CG_AntiBurnInHUD_RegisterDvars`; cod2-hud.md 1.2
    ("hud_enable", "1", ARCHIVE),
    ("cl_punkbuster", "0", ARCHIVE),
    ("cg_drawCrosshairNamesPosX", "300", 0),
    ("cg_drawCrosshairNamesPosY", "180", 0),
    // the player profile dvars (`Com_InitPlayerProfiles`, Mac 0x111aa6;
    // `UI_RegisterDvars`, Mac 0x1505b0)
    ("com_playerProfile", "", 0),
    ("ui_playerProfileCount", "0", 0),
    ("ui_playerProfileSelected", "", 0),
    ("ui_playerProfileNameNew", "", 0),
    ("ui_playerProfileAlreadyChosen", "0", 0),
    // `R_RegisterDvars` (Mac 0x000cb8b6; cod2-fonts-menus.md 4.3)
    ("r_dlightLimit", "4", 0),
    ("r_textureMode", "bilinear", ARCHIVE),
    ("r_picmip_manual", "0", ARCHIVE),
    ("r_picmip", "0", ARCHIVE),
    ("r_picmip_bump", "0", ARCHIVE),
    ("r_picmip_spec", "0", ARCHIVE),
    ("r_aspectRatio", "auto", ARCHIVE | LATCH),
    ("r_rendererPreference", "none", ARCHIVE | LATCH),
    ("r_multiGpu", "0", 0),
    // cod2-materials.md 9.8; nothing reads `sc_count`
    ("sc_enable", "1", 0),
    // cod2-materials.md 9.13
    ("r_blur", "0", CHEAT),
    ("sc_blur", "2", 0),
    ("sc_count", "24", 0),
    ("sc_debugCasterCount", "24", 0),
    ("sc_debugReceiverCount", "24", 0),
    ("sc_wantCount", "12", 0),
    ("sc_wantCountMargin", "1", 0),
    ("sc_fadeRange", "0.25", 0),
    ("sc_shadowInRate", "2", 0),
    ("sc_shadowOutRate", "5", 0),
    ("sc_length", "400", 0),
    ("sc_offscreenCasterLodBias", "0", 0),
    ("sc_offscreenCasterLodScale", "20", 0),
];

/// What a CoD4 dvar takes (`Dvar_ValueInDomain`, `iw3mp.exe` 0x56aa20): a switch, or an integer or
/// one to three numbers within the bounds. The server's `cvars::Domain` is out of the client's reach.
#[derive(Clone, Copy, Debug)]
enum Domain {
    Bool,
    Int(i32, i32),
    Float(f32, f32),
    Vec2(f32, f32),
    Vec3(f32, f32),
}

impl Domain {
    /// `value` as the dvar stores it (0x56a1f0).
    fn render(self, value: &str) -> String {
        match self {
            Domain::Bool => i32::from(atoi_msvc(value) != 0).to_string(),
            Domain::Int(..) => atoi_msvc(value).to_string(),
            Domain::Float(..) => Self::numbers(value, 1, |v| v),
            Domain::Vec2(..) => Self::numbers(value, 2, |v| v),
            Domain::Vec3(..) => Self::numbers(value, 3, |v| v),
        }
    }

    /// `value` held to the bounds (0x56a7d4, 0x56a82f).
    fn clamp(self, value: &str) -> String {
        match self {
            Domain::Bool => self.render(value),
            Domain::Int(lo, hi) => atoi_msvc(value).clamp(lo, hi).to_string(),
            Domain::Float(lo, hi) => Self::numbers(value, 1, |v| fguard::clamp(v, lo, hi)),
            Domain::Vec2(lo, hi) => Self::numbers(value, 2, |v| fguard::clamp(v, lo, hi)),
            Domain::Vec3(lo, hi) => Self::numbers(value, 3, |v| fguard::clamp(v, lo, hi)),
        }
    }

    fn numbers(value: &str, n: usize, held: impl Fn(f32) -> f32) -> String {
        let v = dvar_floats::<3>(value).map(|v| format_g(held(v)));
        v[..n].join(" ")
    }

    /// 0x56ac00.
    fn describe(self) -> String {
        match self {
            Domain::Bool => "Domain is 0 or 1".into(),
            Domain::Int(lo, hi) => format!("Domain is any integer from {lo} to {hi}"),
            Domain::Float(lo, hi) => {
                format!(
                    "Domain is any number from {} to {}",
                    format_g(lo),
                    format_g(hi)
                )
            }
            Domain::Vec2(lo, hi) => {
                format!("Domain is any 2D vector with components from {lo} to {hi}")
            }
            Domain::Vec3(lo, hi) => {
                format!("Domain is any 3D vector with components from {lo} to {hi}")
            }
        }
    }
}

/// The grenade icon's dvars on CoD2 and CoD4 alike.
const RANGE: Domain = Domain::Float(0.0, 1000.0);
const ICON: Domain = Domain::Float(0.0, 512.0);

/// CoD2's with a domain (cod2-hud.md 20).
const COD2_DOMAIN_DVARS: &[(&str, &str, u32, Domain)] = &[
    ("cg_hudGrenadeIconMaxRange", "250", CHEAT, RANGE),
    ("cg_hudGrenadeIconOffset", "50", ARCHIVE, ICON),
    ("cg_hudGrenadeIconHeight", "25", ARCHIVE, ICON),
    ("cg_hudGrenadeIconWidth", "25", ARCHIVE, ICON),
];

/// 1.7's HUD places and message widths (`iw3mp.exe` 0x43ba5f..0x43d23f), its field of view
/// (0x43ad70..0x43ae89) and `r_blur` (0x62c55d): name, default, flags, domain.
const COD4_DOMAIN_DVARS: &[(&str, &str, u32, Domain)] = {
    const PLACE: Domain = Domain::Vec2(0.0, 640.0);
    const WIDTH: Domain = Domain::Int(130, 1664);
    const TINT: Domain = Domain::Vec3(0.0, 2.0);
    &[
        ("cg_hudChatPosition", "5 204", ARCHIVE, PLACE),
        ("cg_hudChatIntermissionPosition", "5 110", ARCHIVE, PLACE),
        ("cg_hudSayPosition", "5 180", ARCHIVE, PLACE),
        ("cg_hudVotePosition", "5 220", ARCHIVE, PLACE),
        ("cg_hudProneY", "-160", ARCHIVE, Domain::Float(-1e4, 1e4)),
        ("cg_gameMessageWidth", "455", ARCHIVE, WIDTH),
        ("cg_gameBoldMessageWidth", "390", ARCHIVE, WIDTH),
        ("cg_fov", "65", ARCHIVE, Domain::Float(65.0, 80.0)),
        ("cg_fovScale", "1", CHEAT, Domain::Float(0.2, 2.0)),
        ("cg_fovMin", "10", CHEAT, Domain::Float(1.0, 160.0)),
        ("r_blur", "0", CHEAT, Domain::Float(0.0, 32.0)),
        // cod4-world.md 11.5
        ("r_filmUseTweaks", "0", CHEAT, Domain::Bool),
        ("r_filmTweakEnable", "0", 0, Domain::Bool),
        ("r_filmTweakContrast", "1.4", 0, Domain::Float(0.0, 4.0)),
        ("r_filmTweakBrightness", "0", 0, Domain::Float(-1.0, 1.0)),
        ("r_filmTweakDesaturation", "0.2", 0, Domain::Float(0.0, 1.0)),
        ("r_filmTweakInvert", "0", 0, Domain::Bool),
        ("r_filmTweakLightTint", "1.1 1.05 0.85", 0, TINT),
        ("r_filmTweakDarkTint", "0.7 0.85 1", 0, TINT),
        ("r_glowUseTweaks", "0", CHEAT, Domain::Bool),
        ("r_glowTweakEnable", "0", CHEAT, Domain::Bool),
        ("r_glowTweakRadius0", "5", CHEAT, Domain::Float(0.0, 32.0)),
        (
            "r_glowTweakBloomIntensity0",
            "1",
            CHEAT,
            Domain::Float(0.0, 20.0),
        ),
        (
            "r_glowTweakBloomCutoff",
            "0.5",
            CHEAT,
            Domain::Float(0.0, 1.0),
        ),
        (
            "r_glowTweakBloomDesaturation",
            "0",
            CHEAT,
            Domain::Float(0.0, 1.0),
        ),
        ("r_fullbright", "0", CHEAT, Domain::Bool),
        ("r_lightTweakSunLight", "1", CHEAT, Domain::Float(0.0, 4.0)),
        // cod4-client-view.md 14.2; retail registers `bg_viewKickRandom` and never reads it
        ("bg_viewKickScale", "0.2", CHEAT, Domain::Float(0.0, 1.0)),
        ("bg_viewKickMin", "5", CHEAT, Domain::Float(0.0, 90.0)),
        ("bg_viewKickMax", "90", CHEAT, Domain::Float(0.0, 90.0)),
        // cod4-combat.md 2.4
        (
            "perk_weapSpreadMultiplier",
            "0.65",
            CHEAT,
            Domain::Float(0.0, 1.0),
        ),
        (
            "perk_weapRateMultiplier",
            "0.75",
            CHEAT,
            Domain::Float(0.0, 1.0),
        ),
        ("player_meleeRange", "64", CHEAT, RANGE),
        ("cg_draw2D", "1", CHEAT, Domain::Bool),
        // cod4-effects.md 23
        ("cg_laserForceOn", "0", CHEAT, Domain::Bool),
        ("cg_laserLight", "1", ARCHIVE, Domain::Bool),
        ("fx_enable", "1", CHEAT, Domain::Bool),
        (
            "cg_scoreboardHeight",
            "435",
            0,
            Domain::Float(0.0, f32::MAX),
        ),
        ("cg_hudGrenadeIconMaxRangeFrag", "250", CHEAT, RANGE),
        ("cg_hudGrenadeIconOffset", "50", ARCHIVE, ICON),
        ("cg_hudGrenadeIconHeight", "25", ARCHIVE, ICON),
        ("cg_hudGrenadeIconWidth", "25", ARCHIVE, ICON),
        // cod4-world.md 9.11
        ("r_texFilterDisable", "0", CHEAT, Domain::Bool),
        // 0x4408b1
        ("hud_fade_stance", "1.7", ARCHIVE, Domain::Float(0.0, 30.0)),
    ]
};

/// [`Shell::register_cod4_options`]'s dvars: name, default, flags
/// (`Dvar_RegisterNew` 0x56c350 calls, cod4-front-end.md 9).
const COD4_OPTION_DVARS: &[(&str, &str, u32)] = &[
    // 0x43af51
    ("cg_drawBreathHint", "1", ARCHIVE),
    // cod4-hud.md 17
    ("cg_friendlyNameFadeIn", "0", CHEAT),
    ("cg_enemyNameFadeIn", "250", CHEAT),
    ("cg_friendlyNameFadeOut", "1500", CHEAT),
    ("cg_enemyNameFadeOut", "250", CHEAT),
    ("cg_crosshairAlpha", "1", ARCHIVE | CHEAT),
    ("cg_crosshairAlphaMin", "0.5", ARCHIVE | CHEAT),
    ("cg_crosshairDynamic", "0", ARCHIVE | CHEAT),
    ("cg_crosshairEnemyColor", "1", ARCHIVE | CHEAT),
    ("cg_drawTurretCrosshair", "1", ARCHIVE),
    ("ui_drawCrosshair", "1", ARCHIVE),
    // cod4-voice.md 4
    ("cg_drawTalk", "ALL", 0),
    // the names over heads (0x43b1d8; cod4-hud.md 17.1)
    ("cg_drawCrosshairNames", "1", ARCHIVE | CHEAT),
    ("cg_drawFriendlyNames", "1", CHEAT),
    ("cg_drawThroughWalls", "0", CHEAT),
    ("cg_overheadNamesMaxDist", "10000", CHEAT),
    ("cg_overheadNamesNearDist", "256", CHEAT),
    ("cg_overheadNamesFarDist", "1024", CHEAT),
    ("cg_overheadNamesFarScale", "0.6", CHEAT),
    ("cg_overheadNamesSize", "0.5", CHEAT),
    ("cg_overheadNamesFont", "2", CHEAT),
    ("cg_overheadIconSize", "0.7", CHEAT),
    ("cg_overheadRankSize", "0.5", CHEAT),
    ("cg_overheadNamesGlow", "0 0 0 1", CHEAT),
    // `Voice_Init`'s (0x57a92e; CoD2's at `CoD2MP_s.exe` 0x4b8dd0)
    WINVOICE_DVARS[0],
    WINVOICE_DVARS[1],
    WINVOICE_DVARS[2],
    WINVOICE_DVARS[3],
    // the custom classes' names (`LiveStorage_StatsInit`, 0x4fc5d7;
    // cod4-front-end.md 4.1)
    ("customclass1", "", ARCHIVE),
    ("customclass2", "", ARCHIVE),
    ("customclass3", "", ARCHIVE),
    ("customclass4", "", ARCHIVE),
    ("customclass5", "", ARCHIVE),
    // cod4-front-end.md 9.3: not latched, `r_applyPicmip` reloads the images
    ("r_picmip_manual", "0", ARCHIVE),
    ("r_picmip", "0", ARCHIVE),
    ("r_picmip_bump", "0", ARCHIVE),
    ("r_picmip_spec", "0", ARCHIVE),
    ("r_texFilterAnisoMin", "1", ARCHIVE),
    ("r_texFilterAnisoMax", "16", ARCHIVE),
    // 0x62d358
    ("r_aspectRatio", "auto", ARCHIVE | LATCH),
    ("r_glow_allowed", "1", ARCHIVE),
    // cod4-world.md 11.4
    ("r_glow", "1", CHEAT),
    ("r_zFeather", "1", ARCHIVE),
    // cod4-effects.md 17
    ("r_distortion", "1", ARCHIVE),
    ("r_dof_enable", "1", ARCHIVE),
    ("r_specular", "1", 0),
    // cod4-world.md 9.6.4
    ("r_normalMap", "Unchanged", CHEAT),
    ("r_specularMap", "Unchanged", CHEAT),
    // 0 draws no fog (cod4-client-perf.md 25)
    ("r_fog", "1", CHEAT),
    ("r_dlightLimit", "4", 0),
    ("r_lodScaleRigid", "1", ARCHIVE),
    ("r_lodBiasRigid", "0", ARCHIVE),
    ("r_drawWater", "1", ARCHIVE),
    ("r_texFilterMipMode", "Unchanged", ARCHIVE),
    ("monkeytoy", "0", ARCHIVE),
    // cod4-player-anims.md 10
    ("ragdoll_enable", "1", ARCHIVE),
    // cod4-client-view.md 16
    ("cg_thirdPerson", "0", CHEAT),
    ("cg_thirdPersonRange", "120", CHEAT),
    ("cg_thirdPersonAngle", "0", CHEAT),
    // cod4-hud.md 28
    ("cg_drawFPS", "Off", ARCHIVE),
    // the scoreboard's ping graph (cod4-hud.md 7.1)
    ("cg_scoreboardPingGraph", "0", 0),
    ("cg_ScoresPing_MaxBars", "4", ARCHIVE),
    ("cg_ScoresPing_Interval", "100", ARCHIVE),
    ("cg_ScoresPing_HighColor", "0.8 0 0 1", ARCHIVE),
    ("cg_ScoresPing_MedColor", "0.8 0.8 0 1", ARCHIVE),
    ("cg_ScoresPing_LowColor", "0 0.75 0 1", ARCHIVE),
    ("cg_ScoresPing_BgColor", "0.25 0.25 0.25 0.5", ARCHIVE),
    // cod4-netfields.md 14.2
    ("cl_nodelta", "0", 0),
    // cod4-hud.md 25
    ("nightVisionDisableEffects", "0", 0),
    // 0x46d697; cod4-hud.md 2.1
    ("cl_hudDrawsBehindUI", "1", 0),
];

/// The cvars a game registers and none of its code reads, and why: `cvarlist` says so.
const NOT_READ: &[(&[Game], &str, &str)] = {
    use Game::{Cod1, Cod2, Cod4};
    const ALL: &[Game] = &[Cod1, Cod2, Cod4];
    const LATER: &[Game] = &[Cod2, Cod4];
    &[
        (ALL, "mss_3d_provider", "vcod has no Miles provider to pick"),
        (ALL, "r_nv_fog_dist", "an NVIDIA GL extension's fog mode"),
        (ALL, "cg_drawCompass", "the compass draws with no switch"),
        (ALL, "cg_drawTeamOverlay", "vcod draws no team overlay"),
        (&[Cod1], "cl_voice", "CoD1 has no voice chat"),
        (LATER, "bg_swingSpeed", "only CoD1's body swing takes it"),
        (LATER, "cg_noVoiceChats", "only CoD1's quick chat reads it"),
        (
            LATER,
            "cg_voiceSpriteTime",
            "only CoD1's quick chat icon reads it",
        ),
        (LATER, "cg_shadows", "only CoD1 draws the blob shadow"),
        (LATER, "cl_stanceTemp", "only CoD1's input reads it"),
        (LATER, "cl_timeNudge", "only CoD1's clock takes a nudge"),
        (LATER, "cg_autodemo", "only CoD1 records a demo by itself"),
        (
            LATER,
            "cg_autoscreenshot",
            "only CoD1 takes the match end shot",
        ),
        (LATER, "cg_hudAlpha", "only CoD1's HUD fades by it"),
        (LATER, "cg_descriptiveText", "only CoD1's HUD reads it"),
        (
            LATER,
            "winvoice_mic_mute",
            "nothing mutes the capture by it",
        ),
        (
            &[Cod2],
            "r_aspectRatio",
            "CoD2's view keeps the window's own aspect",
        ),
        (
            &[Cod2],
            "r_rendererPreference",
            "vcod has one renderer, retail's DirectX 9 path",
        ),
        (&[Cod2], "r_multiGpu", "vcod draws on one card"),
        (&[Cod2], "cl_punkbuster", "vcod runs no PunkBuster"),
        (&[Cod2], "sc_count", "the cookies have no such cap"),
        (
            &[Cod2],
            "sc_offscreenCasterLodBias",
            "casters off screen take no LOD of their own",
        ),
        (
            &[Cod2],
            "sc_offscreenCasterLodScale",
            "casters off screen take no LOD of their own",
        ),
    ]
};

/// Why nothing in vcod reads `game`'s cvar `name`, `None` when something does.
pub fn unread(game: Game, name: &str) -> Option<&'static str> {
    NOT_READ
        .iter()
        .find(|(of, n, _)| of.contains(&game) && n.eq_ignore_ascii_case(name))
        .map(|&(.., why)| why)
}

/// Retail's cvar table size: `Cvar_Get` stops at 1024 (CoDMP.exe 0x4394bb,
/// `MAX_CVARS` 0x562368). A server makes at most this many new names.
pub const MAX_CVARS: usize = 1024;

/// How many `exec`s and `vstr`s one frame or config may run, whatever their
/// nesting.
const MAX_EXECS: u32 = 64;

/// `cmd_text`'s size, the most text that stands at a `wait`
/// (cod11-console.md 12); past it a `wait` holds nothing.
const CBUF_SIZE: usize = 0x4000;

/// The most text all `vstr`s of one frame or config bring: [`MAX_EXECS`] of
/// the longest a retail config line can set. A server's stops at [`CBUF_SIZE`].
const MAX_VSTR_TEXT: usize = MAX_EXECS as usize * 1024;

/// How deep `exec` nests before a file that execs itself is skipped.
pub const EXEC_DEPTH: u8 = 8;

/// The stamp [`Shell::config_text`] writes as `vc_cfgVersion`: the newest
/// one [`STALE_DEFAULTS`] and [`LATE_BINDS`] speak of (cod11-console.md 8).
pub const CONFIG_VERSION: u32 = 7;

/// The first line of every config vcod writes, since the first one.
pub(crate) const CONFIG_HEADER: &str = "// generated by vcod, do not modify";

/// vcod's own old defaults of archived cvars: (the stamp that retired it, name,
/// the old default, the games that had it). An old default that was retail's
/// own (`com_maxfps` 85, `rate` 5000, `r_picmip` 1) has no row.
const STALE_DEFAULTS: &[(u32, &str, &str, &[Game])] = &[
    // 4x MSAA on CoD1 and UO until 68d97193, on CoD4 until 36372025;
    // retail's 1 since (cod11-client-perf.md 4, cod4-client-perf.md 19)
    (1, "r_aaSamples", "4", &[Game::Cod1, Game::Cod4]),
    // vcod's name until f5635f70; CL_Init's "Unknown Soldier" since
    (1, "name", "vcod", &[Game::Cod1, Game::Cod2, Game::Cod4]),
    // CoD4x rows hidden until the browser listed them (cod4x-protocol.md 18.4)
    (
        2,
        "ui_browserShowCoD4x",
        "0",
        &[Game::Cod1, Game::Cod2, Game::Cod4],
    ),
    // CoD1's widths, in characters
    (4, "cg_gameMessageWidth", "70", &[Game::Cod4]),
    (4, "cg_gameBoldMessageWidth", "60", &[Game::Cod4]),
    // CoD1's name of the filter
    (
        5,
        "r_textureMode",
        "GL_LINEAR_MIPMAP_NEAREST",
        &[Game::Cod2],
    ),
    (6, "com_maxfps", "0", &[Game::Cod4]),
    // CoD1's angle, which nothing read
    (7, "cg_fov", "80", &[Game::Cod4]),
];

/// What `configure_mp.csv` sets beside the `r_` cvars on CoD1, UO and CoD2
/// (cod11-front-end.md 14.5), lowercased.
const RECOMMENDED: &[&str] = &[
    "cg_brass",
    "cg_marks",
    "cg_vehicletrails",
    "mss_khz",
    "sc_enable",
];

/// CoD4's: what `configure_mp.csv` and `configure_mp.cfg` set and vcod has, but the video mode and
/// the sound (cod4-front-end.md 9.5), lowercased.
const COD4_RECOMMENDED: &[&str] = &[
    "cg_laserlight",
    "cg_marks",
    "r_aasamples",
    "r_aspectratio",
    "r_distortion",
    "r_dlightlimit",
    "r_dof_enable",
    "r_drawwater",
    "r_gamma",
    "r_glow_allowed",
    "r_lodbiasrigid",
    "r_lodscalerigid",
    "r_picmip_manual",
    "r_specular",
    "r_swapinterval",
    "r_texfilteranisomax",
    "r_texfilteranisomin",
    "r_texfiltermipmode",
    "r_zfeather",
    "ragdoll_enable",
    "sm_enable",
];

/// The video mode's cvars, lowercased.
const VIDEO_MODE: [&str; 5] = [
    "r_mode",
    "r_fullscreen",
    "r_customwidth",
    "r_customheight",
    "r_customaspect",
];

/// What else takes effect at a `vid_restart` without the [`LATCH`] flag, on CoD2 and CoD4.
const AT_RESTART: [&str; 4] = [
    "r_displayrefresh",
    "r_picmip",
    "r_picmip_bump",
    "r_picmip_spec",
];

pub struct Shell {
    /// Whose console grammar the lines and the config file follow.
    pub(crate) game: Game,
    /// Keyed by lowercase name; `Cvar::name` keeps the registered spelling.
    cvars: Counted<BTreeMap<String, Cvar>>,
    /// Keyed by canonical key name ([`keys::canonical`]).
    binds: Counted<BTreeMap<String, String>>,
    /// Cvars set for this run only ([`Shell::set_for_run`]), keyed like
    /// `cvars`, with the value the config keeps for them.
    run_only: BTreeMap<String, String>,
    /// The player's own state of the saved cvars a server wrote, keyed like `cvars`, until the
    /// connection ends or he sets them himself.
    lent: BTreeMap<String, Cvar>,
    /// A `vid_restart` ran while something was lent.
    restarted: bool,
    /// The names in `cvars` a server made, keyed like it
    /// ([`Shell::connection_ended`]).
    server_made: BTreeSet<String>,
    /// The commands and cvars refused so far, each logged once.
    refused: std::collections::HashSet<String>,
    /// What is left of [`MAX_EXECS`] until [`Self::next_frame`].
    execs_left: u32,
    /// What counts against [`MAX_VSTR_TEXT`], as long.
    vstr_text: usize,
    /// The runs that stand at a `wait` and the frames each has left.
    waits: Vec<(u32, Rest)>,
    /// The [`Rest::bytes`] of all `waits`.
    waiting: usize,
    /// CoD2's enum dvars' domains ([`Shell::set_enum_domain`]), keyed like
    /// `cvars`.
    enums: Counted<BTreeMap<String, Vec<String>>>,
    /// Commands run, for [`Shell::generation`]: a refused `set` writes
    /// nothing but still tells a copy to look again.
    commands: u64,
}

/// A table every write to goes through [`Counted::edit`], which counts it
/// for [`Shell::generation`].
#[derive(Clone, Debug, Default)]
struct Counted<T> {
    inner: T,
    writes: u64,
}

impl<T> std::ops::Deref for Counted<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.inner
    }
}

impl<T> Counted<T> {
    fn edit(&mut self) -> &mut T {
        self.writes += 1;
        &mut self.inner
    }
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}

impl Shell {
    /// [`Self::of`] CoD1.
    pub fn new() -> Shell {
        Shell::of(Game::Cod1)
    }

    /// A CoD4 client's without a config.
    #[cfg(any(test, feature = "testing"))]
    pub fn cod4() -> Shell {
        let mut s = Shell::of(Game::Cod4);
        s.register_cod4_options();
        s
    }

    /// The client's own cvars at their retail defaults, and [`DEFAULT_BINDS`].
    pub fn of(game: Game) -> Shell {
        let mut s = Shell {
            game,
            cvars: Counted::default(),
            binds: Counted::default(),
            run_only: BTreeMap::new(),
            lent: BTreeMap::new(),
            restarted: false,
            server_made: BTreeSet::new(),
            refused: Default::default(),
            execs_left: MAX_EXECS,
            vstr_text: 0,
            waits: Vec::new(),
            waiting: 0,
            enums: Counted::default(),
            commands: 0,
        };
        s.register_table(COMMON_CVARS);
        s.register_table(MENU_CVARS);
        // cod11-chat.md 3.3; CoD4's are in COD4_DOMAIN_DVARS
        if game != Game::Cod4 {
            s.register("cg_fov", "80", ARCHIVE | CHEAT);
            s.register("cg_gameMessageWidth", "70", ARCHIVE);
            s.register("cg_gameBoldMessageWidth", "60", ARCHIVE);
        }
        // cod11-console.md 9
        if game == Game::Cod1 {
            s.register("cl_goStandJumpTime", "0", ARCHIVE);
        }
        // a cmd a frame: the 128 kept ones then cover 512 ms of ping
        if game == Game::Cod4 {
            s.register("com_maxfps", "250", ARCHIVE);
        }
        // the game type is `default_mp.cfg`'s, the name `SV_Init`'s (Mac 0x141d62)
        if game == Game::Cod2 {
            s.register("g_gametype", "random", 0);
            s.register("sv_hostname", "CoD2Host", ARCHIVE);
        }
        // vcod only: the build a saved config was written by; a config without
        // it reads 0
        s.register("vc_cfgVersion", &CONFIG_VERSION.to_string(), ARCHIVE);
        for (key, cmd) in DEFAULT_BINDS {
            s.binds.edit().insert(key.to_string(), cmd.to_string());
        }
        s
    }

    fn register(&mut self, name: &str, value: &str, flags: u32) {
        self.cvars.edit().insert(
            name.to_ascii_lowercase(),
            Cvar::new(name, value, flags, Author::Client),
        );
    }

    /// A new default, which the cvar takes: a map's own value of a dvar.
    pub fn set_default(&mut self, name: &str, value: &str) {
        let key = name.to_ascii_lowercase();
        self.lent.remove(&key);
        if let Some(c) = self.cvars.edit().get_mut(&key) {
            c.default = c.domain.map_or(value.to_string(), |d| d.clamp(value));
            c.value.clone_from(&c.default);
        }
    }

    /// The cvar's number while it is off its default.
    pub fn off_default(&self, name: &str) -> Option<f32> {
        let c = with_ascii_lowercase(name, |n| self.cvars.get(n))?;
        (c.value != c.default).then(|| self.cvar_f32(name))
    }

    fn register_table(&mut self, table: &[(&str, &str, u32)]) {
        for (name, value, flags) in table {
            self.register_kept(name, value, *flags);
        }
    }

    /// `CL_SystemInfoChanged` (CoDMP.exe 0x415eb0; 1.5 0x4176f0, UO 0x418b80):
    /// `sv_cheats` 0 or none puts every cheat cvar back to its default, then every pair
    /// is set with `force`. A demo sets nothing; the caller skips it.
    pub fn apply_systeminfo(&mut self, info: &str) -> Vec<Effect> {
        let mut out = Vec::new();
        if atoi_msvc(net::info_value_for_key(info, "sv_cheats").unwrap_or("")) == 0 {
            for c in self.cvars.edit().values_mut().filter(|c| c.is(CHEAT)) {
                if c.value != c.default {
                    c.value.clone_from(&c.default);
                    if c.is(ARCHIVE) {
                        out.push(Effect::SaveConfig);
                    }
                }
            }
        }
        for (key, value) in net::info_pairs(info) {
            out.extend(self.server_set(key, value));
        }
        let mut once = Vec::new();
        for e in out {
            if !once.contains(&e) {
                once.push(e);
            }
        }
        once
    }

    /// `Cvar_Set2` with `force` (CoDMP.exe 0x439650, `eax` 1): no read-only,
    /// write-protect, cheat or latch check; a pending latched value is
    /// dropped. A cvar the client never registered is made with no flags.
    fn set_forced(&mut self, name: &str, value: &str, by: Author, out: &mut Vec<Effect>) {
        let key = name.to_ascii_lowercase();
        let Some(value) = self.in_domain(&key, value, out) else {
            return;
        };
        self.config_keeps(&key, by, by == Author::Server);
        let lent = self.lent.contains_key(&key);
        let c = self
            .cvars
            .edit()
            .entry(key)
            .or_insert_with(|| Cvar::new(name, &value, 0, by));
        c.latched = None;
        // The mod the player picked stays his when the server names it too.
        if by != Author::Server || !c.value.eq_ignore_ascii_case(&value) {
            c.value_by = by;
        }
        if c.value == value {
            return;
        }
        c.value = value;
        if c.is(USERINFO) {
            out.push(Effect::Userinfo);
        }
        if c.is(ARCHIVE) && !lent {
            out.push(Effect::SaveConfig);
        }
    }

    /// `value` as the cvar under `key` stores it, an enum's entry by its name; one off its
    /// [`Domain`] is refused with `Dvar_SetVariant`'s two lines (`iw3mp.exe` 0x56b25d, 0x56b28d).
    fn in_domain(&self, key: &str, value: &str, out: &mut Vec<Effect>) -> Option<String> {
        if let Some(e) = self.enums.get(key).and_then(|e| enum_entry(e, value)) {
            return Some(e.to_string());
        }
        let Some((c, d)) = self.cvars.get(key).and_then(|c| Some((c, c.domain?))) else {
            return Some(value.to_string());
        };
        let v = d.render(value);
        if v == d.clamp(value) {
            return Some(v);
        }
        let line = format!("'{v}' is not a valid value for dvar '{}'", c.name);
        out.extend([line, format!("  {}", d.describe())].map(Effect::Print));
        None
    }

    /// Before a set by `by`, `servers` when a server asks for it: a saved cvar, a cheat's and one
    /// with a [`Domain`] is then lent, and a saved one the player made is with any text of a
    /// server's, which read back would run as his.
    fn config_keeps(&mut self, key: &str, by: Author, servers: bool) {
        match self.cvars.get(key) {
            Some(c)
                if by == Author::Server
                    && (servers && (c.is(ARCHIVE | CHEAT) || c.domain.is_some())
                        || c.is(ARCHIVE) && c.default_by != Author::Client) =>
            {
                self.keep_own(key);
            }
            Some(_) if by == Author::Server && self.lent.contains_key(key) => {}
            // An explicit set makes a run-only value the user's own.
            _ => {
                self.run_only.remove(key);
                self.lent.remove(key);
            }
        }
    }

    /// `Cvar_Set`: a set whatever the flags, as the UI's `RunMod` sets
    /// `fs_game`.
    pub fn force(&mut self, name: &str, value: &str) -> Vec<Effect> {
        self.server_made.remove(&name.to_ascii_lowercase());
        let mut out = Vec::new();
        self.set_forced(name, value, Author::Client, &mut out);
        out
    }

    /// A cvar the server writes: [`Self::force`], but for the [`LOCAL_CVARS`]
    /// and a name past the [`MAX_CVARS`] a server may make, where retail's
    /// table is full and errors.
    pub fn server_set(&mut self, name: &str, value: &str) -> Vec<Effect> {
        if is_local(name) {
            self.refuse(name, Origin::Server);
            return Vec::new();
        }
        let key = name.to_ascii_lowercase();
        if !self.cvars.contains_key(&key) {
            if self.server_made.len() >= MAX_CVARS {
                return Vec::new();
            }
            self.server_made.insert(key);
            if self.server_made.len() == MAX_CVARS {
                log::warn!("cvars: the server made {MAX_CVARS}, no more of its new names");
            }
        }
        let mut out = Vec::new();
        self.set_forced(name, value, Author::Server, &mut out);
        out
    }

    /// A set by a CoD4 server's menu: it holds until [`Self::connection_ended`] or the player's
    /// own set, and the config keeps the player's value.
    pub fn lend(&mut self, name: &str, value: &str) -> Vec<Effect> {
        self.keep_own(&name.to_ascii_lowercase());
        let mut out = Vec::new();
        self.set(name, value, false, Origin::Server, &mut out);
        out
    }

    fn keep_own(&mut self, key: &str) {
        if let Some(c) = self.cvars.get(key) {
            self.lent
                .entry(key.to_string())
                .or_insert_with(|| c.clone());
        }
    }

    /// The connection ended: the runs that stand at a `wait` go, and the
    /// cvars the server made, but for one the player or the client set since.
    /// What was lent takes the player's value again; true when that needs a `vid_restart`.
    pub fn connection_ended(&mut self) -> bool {
        let restarted = std::mem::take(&mut self.restarted);
        let mut restart = false;
        for (key, own) in std::mem::take(&mut self.lent) {
            if let Some(c) = self.cvars.edit().get_mut(&key) {
                let waits = c.is(LATCH) || VIDEO_MODE.iter().chain(&AT_RESTART).any(|n| *n == key);
                restart |= restarted && waits && c.value != own.value;
                (c.value, c.latched, c.value_by) = (own.value, own.latched, own.value_by);
            }
        }
        self.waits.clear();
        self.waiting = 0;
        for key in std::mem::take(&mut self.server_made) {
            self.cvars.edit().remove(&key);
        }
        restart
    }

    /// `CL_NextDemo`: `nextdemo` emptied and its line run, as the server's
    /// when the server wrote it.
    pub fn run_nextdemo(&mut self) -> Vec<Effect> {
        let Some(c) = self.cvars.get("nextdemo").filter(|c| !c.value.is_empty()) else {
            return Vec::new();
        };
        let (next, origin) = (c.value.clone(), c.runs_as(Origin::Console));
        log::debug!("CL_NextDemo: {next}");
        let mut out = self.execute("set nextdemo \"\"");
        out.extend(self.execute_as(&next, origin));
        out
    }

    /// `sv_cheats` as `Cvar_Set2` reads it: its integer value.
    fn cheats(&self) -> bool {
        atoi_msvc(self.cvar("sv_cheats").unwrap_or("")) != 0
    }

    /// The userinfo the cvars make.
    pub fn userinfo(&self) -> Userinfo {
        let get = |n: &str| self.cvar(n).unwrap_or_default().to_string();
        Userinfo {
            name: get("name"),
            rate: get("rate"),
            snaps: get("snaps"),
            password: get("password"),
            www_download: get("cl_wwwDownload"),
        }
    }

    pub fn cvar(&self, name: &str) -> Option<&str> {
        with_ascii_lowercase(name, |n| self.cvars.get(n)).map(|c| c.value.as_str())
    }

    /// Whether a server wrote the value of `name`.
    pub fn is_servers(&self, name: &str) -> bool {
        with_ascii_lowercase(name, |n| self.cvars.get(n))
            .is_some_and(|c| c.value_by == Author::Server)
    }

    /// Sets a cvar for this run without touching what the config file keeps
    /// for it, until something sets it again (a command-line override).
    pub fn set_for_run(&mut self, name: &str, value: &str) {
        let key = name.to_ascii_lowercase();
        let kept = self.cvars.get(&key).map(|c| c.value.clone());
        self.set(name, value, false, Origin::Console, &mut Vec::new());
        // A command-line value is the start-up value: a latched cvar takes
        // it now rather than at the next restart.
        if let Some(c) = self.cvars.edit().get_mut(&key)
            && let Some(v) = c.latched.take()
        {
            c.value = v;
        }
        if let Some(kept) = kept {
            self.run_only.insert(key, kept);
        }
    }

    /// The client's own correction of a value or a read-only cvar's: who set it stays.
    pub fn set_rom(&mut self, name: &str, value: &str) {
        if let Some(c) = with_ascii_lowercase(name, |n| self.cvars.edit().get_mut(n)) {
            c.value = value.to_string();
        }
    }

    /// The cvar's `value` ([`cvar_float`]): a non-number reads 0. Of a registered cvar: one a
    /// server or a menu makes is read by [`Self::cvar`] or [`Self::int`].
    pub fn cvar_f32(&self, name: &str) -> f32 {
        let c = with_ascii_lowercase(name, |n| self.cvars.get(n));
        debug_assert!(c.is_some(), "{name} is not registered");
        let Some(c) = c else {
            return 0.0;
        };
        match c.parsed.get() {
            Some((stamp, v)) if stamp == self.cvars.writes => v,
            _ => {
                let v = cvar_float(&c.value);
                c.parsed.set(Some((self.cvars.writes, v)));
                v
            }
        }
    }

    /// The cvar's `integer`.
    pub fn cvar_i32(&self, name: &str) -> i32 {
        self.cvar_f32(name) as i32
    }

    /// A switch, on when its integer is not 0, as every game reads one: `0.5` and a word are
    /// off (cod2-protocol.md 15.4.1.1, "Bools").
    pub fn cvar_bool(&self, name: &str) -> bool {
        self.cvar_i32(name) != 0
    }

    #[cfg(test)]
    pub fn bind(&self, key: &str) -> Option<&str> {
        self.binds.get(key).map(String::as_str)
    }

    pub fn is_bound(&self, key: &str) -> bool {
        self.binds.contains_key(key)
    }

    /// What F3 and F4 do while nothing is bound to them.
    pub fn unbound_key(&self, key: &str) -> Option<Effect> {
        let effect = match key {
            "F3" => Effect::ToggleOverlay,
            "F4" => Effect::CycleCull,
            _ => return None,
        };
        (!self.is_bound(key)).then_some(effect)
    }

    /// Only when no key holds `cmd` yet and `key` holds nothing. Returns
    /// whether it bound.
    fn bind_if_free(&mut self, key: &str, cmd: &str) -> bool {
        if !self.keys_bound_to(cmd).is_empty() || self.binds.contains_key(key) {
            return false;
        }
        self.binds.edit().insert(key.to_string(), cmd.to_string());
        true
    }

    /// [`COD2_DVARS`], registered after the config ran; a value it set stays. CoD1's
    /// `timedemo` cvar goes, as CoD2's is a command (`CL_Init`, Mac 0x14b032).
    pub fn use_cod2_cvars(&mut self) {
        // CoD2 has no `mss_khz`: `snd_khz` below.
        for name in ["timedemo", "mss_khz"] {
            self.cvars.edit().remove(name);
        }
        // `CG_Init` (Mac 0x145214): a bool, 1, flags 0x1080, cheat and not
        // archived (cod2-efx.md 6.8).
        self.register("cg_drawGun", "1", CHEAT);
        self.register_table(COD2_DVARS);
        self.register_domains(COD2_DOMAIN_DVARS);
        self.register_table(BROWSER_FILTERS);
        self.register_enums(Game::Cod2);
        self.set_picmip();
    }

    /// Gives `game`'s [`ENUM_DVARS`] their entries, and one whose held value names none its default.
    fn register_enums(&mut self, game: Game) {
        for (_, name, entries) in ENUM_DVARS.iter().filter(|(of, ..)| *of == game) {
            let entries: Vec<String> = entries.iter().map(|s| s.to_string()).collect();
            if let Some(c) = self.cvars.edit().get_mut(&name.to_ascii_lowercase())
                && enum_entry(&entries, &c.value).is_none()
            {
                c.value.clone_from(&c.default);
            }
            self.set_enum_domain(name, entries);
        }
    }

    /// 1.5's filter rows, with UO's; 1.1 has neither.
    pub fn register_browser_filters(&mut self, uo: bool) {
        self.register_table(BROWSER_FILTERS);
        if uo {
            self.register_table(UO_BROWSER_FILTERS);
        }
    }

    /// Makes `name` an enum dvar over `entries` (`Dvar_RegisterEnum`): a set of
    /// an index or of an entry's name in any case stores the entry. A held
    /// value that names none (vcod's `r_mode` -1) stays.
    pub fn set_enum_domain(&mut self, name: &str, entries: Vec<String>) {
        let key = name.to_ascii_lowercase();
        if let Some(c) = self.cvars.edit().get_mut(&key)
            && let Some(e) = enum_entry(&entries, &c.value)
        {
            c.value = e.to_string();
        }
        self.enums.edit().insert(key, entries);
    }

    /// Every enum dvar's entries, by lowercased name.
    pub fn enum_domains(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.enums.iter().map(|(k, v)| (k.as_str(), v.as_slice()))
    }

    /// An enum dvar's entries, `None` for any other cvar.
    pub fn enum_domain(&self, name: &str) -> Option<&[String]> {
        with_ascii_lowercase(name, |n| self.enums.get(n)).map(Vec::as_slice)
    }

    /// `Dvar_GetInt` (Mac 0x51dca): an enum dvar's index, any other's
    /// integer (`atoi`); a value no entry names (vcod's `r_mode` -1) reads
    /// as its integer.
    pub fn int(&self, name: &str) -> i32 {
        let v = self.cvar(name).unwrap_or("");
        self.enum_domain(name)
            .and_then(|es| {
                let e = enum_entry(es, v)?;
                es.iter().position(|x| x == e)
            })
            .map_or_else(|| atoi_msvc(v), |i| i as i32)
    }

    /// The scene's MSAA, 1 or 4, latched, registered after the config ran; a
    /// value it set stays. Retail's default is 1 in every game
    /// (cod11-client-perf.md 4, cod4-front-end.md 9.1; CoD2 Mac 0xc8f98).
    pub fn register_aa_samples(&mut self) {
        self.register_kept("r_aaSamples", "1", ARCHIVE | LATCH);
    }

    /// vcod's depth prepass (cod4-client-perf.md 12). Never archived: older
    /// configs hold a 0 that would pin it off (cod2-client-perf.md 12). Off for
    /// CoD1 and UO, where it costs more than it saves (cod11-client-perf.md 4).
    pub fn register_depth_prepass(&mut self, on: bool) {
        self.register("r_vc_depthprepass", if on { "1" } else { "0" }, 0);
    }

    /// CoD1's video mode cvars latch as `R_Register` registers them
    /// (`0x21`, CoDMP.exe 0x4b3716..0x4b3786): a set waits for
    /// `vid_restart` (cod11-front-end.md 21). CoD2's and CoD4's stay live.
    pub fn latch_video_mode(&mut self) {
        for name in VIDEO_MODE {
            if let Some(c) = self.cvars.edit().get_mut(name) {
                c.flags |= LATCH;
            }
        }
    }

    /// Registers `name` at `value`, keeping what a config made of it (cod4-front-end.md 9.4): its
    /// value, but a cheat dvar's only under `sv_cheats`, and the mark of its `seta`. The other
    /// flags retail keeps would here be CoD1's.
    fn register_kept(&mut self, name: &str, value: &str, flags: u32) {
        let mut c = Cvar::new(name, value, flags, Author::Client);
        if let Some(old) = self.cvars.get(&name.to_ascii_lowercase()) {
            c.flags |= old.flags & ARCHIVE;
            if !c.is(CHEAT) || self.cheats() {
                c.value.clone_from(&old.value);
            }
        }
        self.cvars.edit().insert(name.to_ascii_lowercase(), c);
    }

    /// [`COD4_OPTION_DVARS`] and [`COD4_DOMAIN_DVARS`], registered after the config ran; a value
    /// it set stays, held to the domain.
    pub fn register_cod4_options(&mut self) {
        // `timedemo` is a command beside `demo` on 1.7 too (`CL_Init`,
        // `iw3mp.exe` 0x46f541).
        self.cvars.edit().remove("timedemo");
        self.register_table(COD4_OPTION_DVARS);
        self.register_domains(COD4_DOMAIN_DVARS);
        self.register_enums(Game::Cod4);
        self.set_picmip();
    }

    /// `R_SetPicmip` (iw3mp.exe 0x617520, CoD2 Mac 0xe6e0c): with `r_picmip_manual` 0 the machine
    /// picks the levels. vcod takes every machine for 1.7's top tier, whose
    /// levels are all 0.
    pub fn set_picmip(&mut self) {
        self.restarted |= !self.lent.is_empty();
        if self
            .cvar("r_picmip_manual")
            .is_none_or(|m| atoi_msvc(m) != 0)
        {
            return;
        }
        let lent = self.lent.contains_key("r_picmip_manual");
        for name in ["r_picmip", "r_picmip_bump", "r_picmip_spec"] {
            if lent {
                self.keep_own(name);
            }
            if let Some(c) = self.cvars.edit().get_mut(name) {
                c.value = "0".into();
            }
        }
    }

    /// A value the config set stays, held to the domain.
    fn register_domains(&mut self, table: &[(&str, &str, u32, Domain)]) {
        for &(name, value, flags, domain) in table {
            self.register_kept(name, value, flags);
            if let Some(c) = self.cvars.edit().get_mut(&name.to_ascii_lowercase()) {
                c.value = domain.clamp(&c.value);
                c.domain = Some(domain);
            }
        }
    }

    /// `game`'s stock keys (`uo`: United Offensive's), only without a config: a
    /// key a saved config leaves free was cleared by the player.
    pub fn use_stock_binds(&mut self, game: Game, uo: bool, config_read: bool) {
        if config_read {
            return;
        }
        let tables: &[&[(&str, &str)]] = match game {
            Game::Cod1 if uo => &[UO_BINDS],
            Game::Cod1 => &[],
            Game::Cod2 => &[COD2_BINDS],
            Game::Cod4 => &[COD2_BINDS, COD4_BINDS],
        };
        let binds = self.binds.edit();
        for (key, cmd) in tables.concat() {
            if cmd.is_empty() {
                binds.remove(key);
            } else {
                binds.insert(key.to_string(), cmd.to_string());
            }
        }
    }

    /// Moves on every write to a cvar, a bind or an enum domain and on
    /// every command: a copy of them taken at one generation is current
    /// while it reads the same.
    pub fn generation(&self) -> u64 {
        self.cvars.writes + self.binds.writes + self.enums.writes + self.commands
    }

    /// Every cvar's value by its lowercased name.
    pub fn cvar_values(&self) -> impl Iterator<Item = (&str, &str)> {
        self.cvars
            .iter()
            .map(|(k, c)| (k.as_str(), c.value.as_str()))
    }

    /// The names and defaults CoD4's `uiScript setRecommended` puts back.
    pub fn cod4_recommended(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let default = |n: &&'static str| Some((*n, self.cvars.get(*n)?.default.as_str()));
        COD4_RECOMMENDED.iter().filter_map(default)
    }

    /// Every bind, key and command.
    pub fn binds(&self) -> impl Iterator<Item = (&str, &str)> {
        self.binds.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Every key bound to exactly `cmd` (case folded), in retail's key-number
    /// order, which is the order the options screens list them in.
    pub fn keys_bound_to(&self, cmd: &str) -> Vec<&str> {
        let mut keys: Vec<&str> = self
            .binds
            .iter()
            .filter(|(_, v)| v.eq_ignore_ascii_case(cmd))
            .map(|(k, _)| k.as_str())
            .collect();
        keys.sort_by_key(|k| keys::number(k));
        keys
    }

    /// The cgame's key text for `cmd` (0x30046940): its first key's name,
    /// or the first two joined by `KEY_OR`, names through `KEY_*`. `None`
    /// while nothing is bound to it.
    pub fn key_text(&self, cmd: &str, loc: &Localized) -> Option<String> {
        let name = |k: &str| loc.get(&format!("KEY_{k}")).unwrap_or(k).to_string();
        match self.keys_bound_to(cmd).as_slice() {
            [] => None,
            [a] => Some(name(a)),
            [a, b, ..] => Some(format!(
                "{} {} {}",
                name(a),
                loc.translate("@KEY_OR"),
                name(b)
            )),
        }
    }

    /// [`Self::key_text`], `KEY_UNBOUND` for a command without a key.
    pub fn key_text_or_unbound(&self, cmd: &str, loc: &Localized) -> String {
        self.key_text(cmd, loc)
            .unwrap_or_else(|| loc.get("KEY_UNBOUND").unwrap_or("KEY_UNBOUND").to_string())
    }

    /// An `exec` or a `wait` stops the run: the commands after it come back as
    /// [`Effect::Then`] or [`Effect::Wait`].
    pub fn execute(&mut self, text: &str) -> Vec<Effect> {
        self.execute_as(text, Origin::Console)
    }

    /// [`Self::execute`] with `origin`'s rights: a command it may not run
    /// does nothing and is logged once.
    pub fn execute_as(&mut self, text: &str, origin: Origin) -> Vec<Effect> {
        self.run(Rest::new(text, origin), text.starts_with('+'))
    }

    /// The commands an `exec` or a `wait` left.
    pub fn resume(&mut self, rest: Rest) -> Vec<Effect> {
        self.run(rest, false)
    }

    fn run(&mut self, mut rest: Rest, mut leads: bool) -> Vec<Effect> {
        let mut out = Vec::new();
        while let Some((line, origin)) = rest.pop() {
            self.execute_one(&line, origin, leads, &mut rest, &mut out);
            leads = false;
        }
        out
    }

    /// Holds what stands after a `wait` for `frames` calls of [`Self::next_frame`], or runs it
    /// on where the buffer of what waits is full.
    pub fn hold(&mut self, frames: u32, mut rest: Rest) -> Vec<Effect> {
        if self.waiting + rest.bytes > CBUF_SIZE {
            return self.resume(rest);
        }
        self.waiting += rest.bytes;
        rest.lines.shrink_to_fit();
        self.waits.push((frames, rest));
        Vec::new()
    }

    fn refill(&mut self) {
        self.execs_left = MAX_EXECS;
        self.vstr_text = 0;
    }

    /// A frame was drawn: `exec` and `vstr` count anew, and the runs whose
    /// `wait` is over go on.
    pub fn next_frame(&mut self) -> Vec<Effect> {
        self.refill();
        let mut out = Vec::new();
        for (frames, rest) in std::mem::take(&mut self.waits) {
            if frames > 1 {
                self.waits.push((frames - 1, rest));
            } else {
                self.waiting -= rest.bytes;
                out.extend(self.resume(rest));
            }
        }
        out
    }

    /// `effects` with each `exec` run where it stands, its file read through `read`, for a config
    /// run with no app up: a `wait` holds nothing. Nesting stops at [`EXEC_DEPTH`]. The other
    /// effects come back in order.
    pub fn run_execs(
        &mut self,
        effects: Vec<Effect>,
        read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Vec<Effect> {
        let mut out = Vec::new();
        let mut queue: VecDeque<(u8, Effect)> = effects.into_iter().map(|e| (0, e)).collect();
        while let Some((mut depth, effect)) = queue.pop_front() {
            let more = match effect {
                Effect::Exec { file, origin } => match read(&file) {
                    None => vec![Effect::Print(format!("couldn't exec {file}"))],
                    Some(_) if depth >= EXEC_DEPTH => {
                        self.execs_too_deep(&file);
                        continue;
                    }
                    Some(text) => {
                        out.push(Effect::Print(format!("execing {file}")));
                        depth += 1;
                        self.execute_as(&vcod_common::text::utf8_or_latin1(text), origin)
                    }
                },
                Effect::Then(rest) | Effect::Wait { rest, .. } => self.resume(rest),
                e => {
                    out.push(e);
                    continue;
                }
            };
            for e in more.into_iter().rev() {
                queue.push_front((depth, e));
            }
        }
        self.refill();
        out
    }

    /// `file` nests past [`EXEC_DEPTH`]: no more until [`Self::next_frame`].
    pub fn execs_too_deep(&mut self, file: &str) {
        log::warn!("exec {file}: too deep, skipped");
        self.execs_left = 0;
    }

    fn spend_exec(&mut self, line: &str) {
        self.execs_left -= 1;
        if self.execs_left == 0 && self.refused.insert("the exec budget".into()) {
            log::warn!("{line}: {MAX_EXECS} exec and vstr at once, no more");
        }
    }

    /// A bound key's edge. A press runs the bind; a release runs `-cmd` for a
    /// `+cmd` bind and nothing otherwise (CoDMP.exe 0x40dc30).
    pub fn key_event(&mut self, key: &str, down: bool) -> Vec<Effect> {
        let Some(cmd) = self.binds.get(key).cloned() else {
            return Vec::new();
        };
        if down {
            self.execute_as(&cmd, Origin::Key)
        } else if let Some(rest) = cmd.strip_prefix('+') {
            self.execute_as(&format!("-{rest}"), Origin::Key)
        } else {
            Vec::new()
        }
    }

    /// The bind of `key` if it holds a [`Action`] button or impulse, which is
    /// what the mouse grab gates (`lib.rs`).
    pub fn bind_is_gameplay(&self, key: &str) -> bool {
        let Some(cmd) = self.binds.get(key) else {
            return false;
        };
        let tokens = cmd_tokenize(self.game, cmd);
        let word = tokens.first().map(|w| w.to_ascii_lowercase());
        match word.as_deref().unwrap_or("") {
            "+actionslot" | "gocrouch" | "goprone" | "togglecrouch" | "toggleprone"
            | "lowerstance" | "raisestance" | "weaponslot" | "weapnext" | "weapprev"
            | "weapalt" | "weapon" | "toggleads" | "leaveads" | "centerview" => true,
            w => w.strip_prefix('+').is_some_and(|b| button(b).is_some()),
        }
    }

    /// `rest`: the commands after `line`, which `exec` and `wait` take along
    /// and `vstr` puts its own ahead of.
    fn execute_one(
        &mut self,
        line: &str,
        origin: Origin,
        leads: bool,
        rest: &mut Rest,
        out: &mut Vec<Effect>,
    ) {
        self.commands += 1;
        let tokens = cmd_tokenize(self.game, line);
        let Some(word) = tokens.first() else { return };
        let word = word.to_ascii_lowercase();
        let arg = |i: usize| tokens.get(i).map(String::as_str);
        let print = |out: &mut Vec<Effect>, s: String| out.push(Effect::Print(s));
        if !origin.runs(&word, leads) {
            self.refuse(&word, origin);
            return;
        }

        if let Some(rest) = word.strip_prefix('+')
            && let Some(action) = button(rest)
        {
            out.push(Effect::Button(action, true));
            return;
        }
        if let Some(rest) = word.strip_prefix('-')
            && let Some(action) = button(rest)
        {
            out.push(Effect::Button(action, false));
            return;
        }

        match word.as_str() {
            // `+actionslot` (`iw3mp.exe` 0x457960) acts on the press, `-actionslot` does
            // nothing a cmd carries; a slot outside 1..4 does nothing.
            "+actionslot" => match arg(1).map(vcod_common::text::atoi) {
                Some(n @ 1..=4) => out.push(Effect::Impulse(Action::UseSlot(n as usize))),
                Some(n) => print(
                    out,
                    format!(
                        "+/-actionslot; number given is out of range.  Was {n}, expected 1 thru 4."
                    ),
                ),
                None => print(out, "USAGE: +/-actionslot <number>".into()),
            },
            "-actionslot" => {}
            "+scores" => out.push(Effect::Scores(true)),
            "-scores" => out.push(Effect::Scores(false)),
            "gocrouch" => out.push(Effect::Impulse(Action::Crouch)),
            "goprone" => out.push(Effect::Impulse(Action::Prone)),
            "togglecrouch" => out.push(Effect::Impulse(Action::ToggleCrouch)),
            "toggleprone" => out.push(Effect::Impulse(Action::ToggleProne)),
            "lowerstance" => out.push(Effect::Impulse(Action::LowerStance)),
            "raisestance" => out.push(Effect::Impulse(Action::RaiseStance)),
            "weapnext" => out.push(Effect::Impulse(Action::NextWeapon)),
            "weapprev" => out.push(Effect::Impulse(Action::PrevWeapon)),
            "weapalt" => out.push(Effect::Impulse(Action::AltWeapon)),
            "toggleads" => out.push(Effect::Impulse(Action::ToggleAds)),
            "leaveads" => out.push(Effect::Impulse(Action::LeaveAds)),
            "centerview" => out.push(Effect::CenterView),
            "weapon" => out.push(Effect::Weapon(arg(1).unwrap_or("").to_string())),
            // Retail stamps the weapon name before it looks the slot up and
            // prints nothing for a bad one (0x30038342).
            "weaponslot" => out.push(Effect::Impulse(Action::Slot(weapon_slot(
                arg(1).unwrap_or(""),
            )))),
            "openscriptmenu" => match (arg(1), arg(2), tokens.len()) {
                (Some(menu), Some(response), 3) => out.push(Effect::OpenScriptMenu {
                    menu: menu.to_string(),
                    response: response.to_string(),
                }),
                _ => print(
                    out,
                    "USAGE: openscriptmenu <parent menu name> <script menu response>".into(),
                ),
            },
            "messagemode" => out.push(Effect::MessageMode { team: false }),
            "messagemode2" => out.push(Effect::MessageMode { team: true }),
            // CoD4's chat field (`Con_ChatModePublic_f`,
            // `Con_ChatModeTeam_f`): `messagemode`'s and `messagemode2`'s.
            "chatmodepublic" => out.push(Effect::MessageMode { team: false }),
            "chatmodeteam" => out.push(Effect::MessageMode { team: true }),
            "toggleconsole" => out.push(Effect::ToggleConsole),
            "togglemenu" => out.push(Effect::ToggleMenu),
            "toggle_overlay" => out.push(Effect::ToggleOverlay),
            "cycle_cull" => out.push(Effect::CycleCull),
            "clear" => out.push(Effect::Clear),
            "echo" => print(out, args_from(&tokens, 1)),
            "version" => print(out, concat!("vcod ", env!("VCOD_VERSION")).into()),
            "quit" => out.push(Effect::Quit),
            "disconnect" => out.push(Effect::Disconnect),
            "reconnect" => out.push(Effect::Reconnect),
            "connect" => match arg(1) {
                Some(addr) => out.push(Effect::Connect(addr.to_string())),
                None => print(out, "usage: connect [server]".into()),
            },
            // CoDMP.exe 0x40e540, 0x40e430 and 0x40eb40, their usage lines.
            "record" if tokens.len() > 2 => print(out, "record <demoname>".into()),
            "record" => out.push(Effect::Record(arg(1).map(str::to_string))),
            "stoprecord" => out.push(Effect::StopRecord),
            "demo" => match (arg(1), tokens.len()) {
                (Some(name), 2) => out.push(Effect::Demo {
                    name: name.to_string(),
                    timedemo: false,
                }),
                _ => print(out, "playdemo <demoname>".into()),
            },
            // a command beside `demo` on CoD2 and CoD4 (Mac 0x14c288,
            // `iw3mp.exe` 0x46f541), whose install has no such cvar
            "timedemo" if !self.cvars.contains_key("timedemo") => match (arg(1), tokens.len()) {
                (Some(name), 2) => out.push(Effect::Demo {
                    name: name.to_string(),
                    timedemo: true,
                }),
                _ => print(out, "timedemo <demoname>".into()),
            },
            "rcon" => out.push(Effect::Rcon(tokens[1..].to_vec())),
            "say" | "say_team" => out.push(Effect::Forward(line.trim().to_string())),
            "cmd" => out.push(Effect::Forward(match tokens.as_slice() {
                [_, one] => one.clone(),
                _ => rest_of_line(line).to_string(),
            })),
            "bind" => self.cmd_bind(&tokens, out),
            "unbind" => match arg(1) {
                None => print(out, "unbind <key> : remove commands from a key".into()),
                Some(k) => match keys::canonical(k) {
                    None => print(out, format!("\"{k}\" isn't a valid key")),
                    Some(k) => {
                        self.binds.edit().remove(&k);
                        out.extend([Effect::SaveConfig, Effect::Rebound(Some(k))]);
                    }
                },
            },
            "unbindall" => {
                self.binds.edit().clear();
                out.extend([Effect::SaveConfig, Effect::Rebound(None)]);
            }
            "bindlist" => {
                for (k, v) in self.binds.iter() {
                    print(out, format!("{k} \"{v}\""));
                }
            }
            "set" | "seta" => {
                let (Some(name), Some(_)) = (arg(1), arg(2)) else {
                    print(out, format!("usage: {word} <variable> <value>"));
                    return;
                };
                let value = args_from(&tokens, 2);
                self.set(name, &value, word == "seta", origin, out);
            }
            "toggle" => self.cmd_toggle(&tokens, origin, out),
            // CoDMP.exe 0x43a070: a missing source reads "". `setfromdvar` is
            // CoD2's name for it.
            "setfromcvar" | "setfromdvar" => match (arg(1), arg(2)) {
                // The copy could go out in the userinfo.
                (_, Some(src)) if is_local(src) && !origin.is_players() => {
                    self.refuse(src, origin);
                }
                (Some(dest), Some(src)) => {
                    let (value, by) = match self.cvars.get(&src.to_ascii_lowercase()) {
                        Some(c) => (c.value.clone(), c.runs_as(origin)),
                        None => (String::new(), origin),
                    };
                    // A line of his own with a server's text lends nothing.
                    let by = match by {
                        Origin::Server if origin != Origin::Server => Origin::Event,
                        by => by,
                    };
                    self.set(dest, &value, false, by, out);
                }
                _ => print(out, "usage: setfromcvar <variable> <variablein>".into()),
            },
            // Spent: no effect, so the rest of the file runs on in one go.
            "exec" if self.execs_left == 0 => {}
            "exec" => match arg(1) {
                Some(file) => {
                    self.spend_exec(line);
                    out.push(Effect::Exec {
                        file: file.to_string(),
                        origin: origin.file(),
                    });
                    if !rest.lines.is_empty() {
                        out.push(Effect::Then(std::mem::take(rest)));
                    }
                }
                None => print(out, "exec <filename> : execute a script file".into()),
            },
            // `vstr`, `wait`, `reset`, `writeconfig`: cod11-console.md 12.
            "vstr" => match (arg(1), tokens.len()) {
                // Run as a command it goes to the server as text.
                (Some(name), 2) if is_local(name) && !origin.is_players() => {
                    self.refuse(name, origin);
                }
                (Some(name), 2) => match self.cvars.get(&name.to_ascii_lowercase()) {
                    Some(c) if self.execs_left > 0 => {
                        let origin = c.runs_as(origin);
                        let most = match origin.author() {
                            Author::Server => CBUF_SIZE,
                            _ => MAX_VSTR_TEXT,
                        };
                        let text = self.vstr_text + c.value.len() + 1;
                        if text <= most {
                            self.vstr_text = text;
                            rest.insert(&c.value, origin);
                        } else {
                            print(out, "Cbuf_InsertText overflowed".into());
                        }
                        self.spend_exec(line);
                    }
                    Some(_) => {}
                    None if self.game == Game::Cod1 => {}
                    None => print(out, format!("{name} doesn't exist")),
                },
                _ => print(
                    out,
                    "vstr <variablename> : execute a variable command".into(),
                ),
            },
            "wait" => {
                let n = match (arg(1), tokens.len()) {
                    (Some(n), 2) => atoi_msvc(n),
                    _ => 1,
                };
                // Retail counts a negative one down through the wrap.
                let frames = (n as u32).div_ceil(2);
                if frames > 0 && !rest.lines.is_empty() {
                    let rest = std::mem::take(rest);
                    out.push(Effect::Wait { frames, rest });
                }
            }
            "reset" => match (arg(1), tokens.len()) {
                (Some(name), 2) => {
                    if let Some(c) = self.cvars.get(&name.to_ascii_lowercase()) {
                        let (name, value) = (c.name.clone(), c.default.clone());
                        let origin = match c.default_by {
                            Author::Server => Origin::Server,
                            _ => origin,
                        };
                        self.set(&name, &value, false, origin, out);
                    }
                }
                _ if self.game == Game::Cod1 => print(out, "usage: reset <variable>".into()),
                _ => print(out, "USAGE: reset <variable>".into()),
            },
            "writeconfig" => match (arg(1), tokens.len()) {
                (Some(name), 2) => out.push(Effect::WriteConfig(name.to_string())),
                _ => print(out, "Usage: writeconfig <filename>".into()),
            },
            "vid_restart" => out.push(Effect::VidRestart),
            // `CL_SetRecommended_f` (CoDMP.exe 0x411450, Mac 0x147b5a).
            "setrecommended" => {
                let cod4 = self.game == Game::Cod4;
                self.reset_where(origin, out, |k, c| match cod4 {
                    true => COD4_RECOMMENDED.contains(&k),
                    false => !c.is(CHEAT) && (k.starts_with("r_") || RECOMMENDED.contains(&k)),
                });
                if self.latch_pending() {
                    out.push(Effect::SndRestart);
                }
            }
            "snd_restart" => out.push(Effect::SndRestart),
            "r_applypicmip" => out.push(Effect::ApplyPicmip),
            "ui_load" => out.push(Effect::UiLoad),
            "mp_quickmessage" => out.push(Effect::QuickMessage),
            "mp_quickmap" => out.push(Effect::QuickMap),
            "cg_shellshock" => out.push(Effect::ShellShock(tokens[1..].to_vec())),
            "screenshot" | "screenshotjpeg" => out.push(Effect::Screenshot {
                jpeg: word == "screenshotjpeg",
                args: tokens[1..].to_vec(),
            }),
            "cvarlist" => {
                let prefix = arg(1).map(str::to_ascii_lowercase);
                let mut n = 0;
                for (key, c) in self.cvars.iter() {
                    if prefix
                        .as_ref()
                        .is_some_and(|p| !key.starts_with(p.as_str()))
                    {
                        continue;
                    }
                    let flags = if c.is(ARCHIVE) { 'A' } else { ' ' };
                    let unread = unread(self.game, &c.name)
                        .map_or(String::new(), |why| format!(" (no effect in vcod: {why})"));
                    print(out, format!("{flags} {} \"{}\"{unread}", c.name, c.value));
                    n += 1;
                }
                print(out, format!("{n} total cvars"));
            }
            "cmdlist" => {
                let prefix = arg(1).map(str::to_ascii_lowercase);
                let mut n = 0;
                for c in self.commands() {
                    if prefix
                        .as_ref()
                        .is_some_and(|p| !c.to_ascii_lowercase().starts_with(p.as_str()))
                    {
                        continue;
                    }
                    print(out, c);
                    n += 1;
                }
                print(out, format!("{n} commands"));
            }
            _ => {
                // `Cvar_Command`: a bare cvar name prints it, a value sets it.
                if let Some(c) = self.cvars.get(&word) {
                    match arg(1) {
                        None => print(
                            out,
                            format!(
                                "\"{}\" is:\"{}^7\" default:\"{}^7\"",
                                c.name, c.value, c.default
                            ),
                        ),
                        Some(_) => {
                            let name = c.name.clone();
                            self.set(&name, &args_from(&tokens, 1), false, origin, out);
                        }
                    }
                    return;
                }
                out.push(Effect::Unknown {
                    word: tokens[0].clone(),
                    line: line.trim().to_string(),
                });
            }
        }
    }

    /// Logs a command or cvar `origin` may not touch, once each: a menu can
    /// ask every frame.
    fn refuse(&mut self, name: &str, origin: Origin) {
        if self.refused.insert(name.to_ascii_lowercase()) {
            log::warn!("console: {name} refused from {origin:?}");
        }
    }

    fn cmd_bind(&mut self, tokens: &[String], out: &mut Vec<Effect>) {
        let Some(k) = tokens.get(1) else {
            out.push(Effect::Print(
                "bind <key> [command] : attach a command to a key".into(),
            ));
            return;
        };
        let Some(key) = keys::canonical(k) else {
            out.push(Effect::Print(format!("\"{k}\" isn't a valid key")));
            return;
        };
        if tokens.len() == 2 {
            out.push(Effect::Print(match self.binds.get(&key) {
                Some(cmd) => format!("\"{k}\" = \"{cmd}\""),
                None => format!("\"{k}\" is not bound"),
            }));
            return;
        }
        // CoD2's and CoD4's `Key_Bind_f` quotes a word with a space again, so `bind k say
        // "a b"` runs as typed; CoD1's joins them bare (cod11-console.md 11).
        let cmd = match &tokens[2..] {
            [one] => one.clone(),
            words => words
                .iter()
                .map(|w| match w.contains(' ') {
                    true => format!("\"{w}\""),
                    false => w.clone(),
                })
                .collect::<Vec<_>>()
                .join(" "),
        };
        self.binds.edit().insert(key.clone(), cmd);
        out.extend([Effect::SaveConfig, Effect::Rebound(Some(key))]);
    }

    /// `toggle <var>` flips 0/1; `toggle <var> a b c` steps through the list.
    fn cmd_toggle(&mut self, tokens: &[String], origin: Origin, out: &mut Vec<Effect>) {
        let Some(name) = tokens.get(1) else {
            out.push(Effect::Print(
                "usage: toggle <variable> <optional value sequence>".into(),
            ));
            return;
        };
        let current = self.cvar(name).unwrap_or("").to_string();
        let next = if tokens.len() <= 3 {
            if cvar_float(&current) != 0.0 {
                "0".to_string()
            } else {
                "1".to_string()
            }
        } else {
            let seq = &tokens[2..];
            match seq.iter().position(|v| *v == current) {
                Some(i) => seq[(i + 1) % seq.len()].clone(),
                None => seq[0].clone(),
            }
        };
        self.set(name, &next, false, origin, out);
    }

    /// `set` creates a cvar the client does not know, as retail does;
    /// `seta` marks it archived as well.
    fn set(
        &mut self,
        name: &str,
        value: &str,
        archive: bool,
        origin: Origin,
        out: &mut Vec<Effect>,
    ) {
        if is_local(name) && !origin.is_players() {
            self.refuse(name, origin);
            return;
        }
        let by = origin.author();
        let cheats = self.cheats();
        let key = name.to_ascii_lowercase();
        let Some(value) = self.in_domain(&key, value, out) else {
            return;
        };
        let value = value.as_str();
        // The config has another value of it, also when his is the one a menu set.
        if by == Author::Player && self.lent.contains_key(&key) {
            out.push(Effect::SaveConfig);
        }
        self.config_keeps(&key, by, origin == Origin::Server);
        let lent = self.lent.contains_key(&key);
        if origin != Origin::Server {
            self.server_made.remove(&key);
        }
        let c = self
            .cvars
            .edit()
            .entry(key)
            .or_insert_with(|| Cvar::new(name, value, 0, by));
        if c.is(ROM) {
            out.push(Effect::Print(format!("{} is read only.", c.name)));
            return;
        }
        if c.is(INIT) {
            out.push(Effect::Print(format!("{} is write protected.", c.name)));
            return;
        }
        if c.is(CHEAT) && !cheats && c.value != value {
            out.push(Effect::Print(format!("{} is cheat protected.", c.name)));
            return;
        }
        // `Cvar_Set2` (CoDMP.exe 0x4397db): a latched cvar compares against
        // the pending value when there is one, else the live one.
        if c.is(LATCH) {
            if c.latched.as_deref().unwrap_or(&c.value) == value {
                return;
            }
            out.push(Effect::Print(format!(
                "{} will be changed upon restarting.",
                c.name
            )));
            c.latched = Some(value.to_string());
            if by == Author::Server {
                c.value_by = by;
            }
            if c.is(ARCHIVE) && !lent {
                out.push(Effect::SaveConfig);
            }
            return;
        }
        let changed = c.value != value;
        let newly_archived = archive && !c.is(ARCHIVE);
        c.value = value.to_string();
        c.value_by = by;
        if archive {
            c.flags |= ARCHIVE;
        }
        if changed && c.is(USERINFO) {
            out.push(Effect::Userinfo);
        }
        if (changed || newly_archived) && c.is(ARCHIVE) && !lent {
            out.push(Effect::SaveConfig);
        }
    }

    /// `Com_ChangePlayerProfile`'s dvar walk (`iw3mp.exe` 0x56d430): every cvar back to
    /// its default as a console `set` would take it (0x56b1b0), so a cheat cvar refuses
    /// and a latched one latches. A command-line value stays (vcod's).
    pub fn reset_cvars(&mut self) -> Vec<Effect> {
        let kept: Vec<String> = self.run_only.keys().cloned().collect();
        let mut out = Vec::new();
        self.reset_where(Origin::Config, &mut out, |k, c| {
            c.is(ARCHIVE | USERINFO | CHEAT | LATCH)
                && !c.is(ROM | INIT)
                && !kept.iter().any(|n| n == k)
        });
        out
    }

    /// Sets every cvar `pick` accepts, by its lowercase name, to its default.
    fn reset_where(
        &mut self,
        origin: Origin,
        out: &mut Vec<Effect>,
        pick: impl Fn(&str, &Cvar) -> bool,
    ) {
        let reset: Vec<(String, String)> = self
            .cvars
            .iter()
            .filter(|(k, c)| pick(k, c))
            .map(|(_, c)| (c.name.clone(), c.default.clone()))
            .collect();
        for (name, value) in reset {
            self.set(&name, &value, false, origin, out);
        }
    }

    /// Whether a cvar holds a latched value other than its own: the test
    /// `Com_ChangePlayerProfile` runs `snd_restart` on (`iw3mp.exe`
    /// 0x56d370, current against latched for every dvar).
    pub fn latch_pending(&self) -> bool {
        self.cvars
            .values()
            .any(|c| c.latched.as_ref().is_some_and(|l| *l != c.value))
    }

    /// Re-registration takes a latched value (`Cvar_Get`, CoDMP.exe
    /// 0x439489): `vid_restart` re-registers `cl_language` (0x40fd14), and
    /// startup registers it after the config ran. True when a value moved.
    pub fn apply_latched(&mut self) -> bool {
        self.apply_latched_where(|_| true)
    }

    /// `vid_restart`'s latched cvars: all but the sound system's, which
    /// only `snd_restart` re-registers (CoDMP.exe 0x44fe60).
    pub fn apply_latched_video(&mut self) -> bool {
        self.restarted |= !self.lent.is_empty();
        self.apply_latched_where(|n| !is_sound(n))
    }

    /// `snd_restart`'s Miles start-up re-registers the `mss_*` cvars, CoD2's `SND_Init`
    /// `snd_khz`; its `vid_restart` takes the rest.
    pub fn apply_latched_sound(&mut self) -> bool {
        self.apply_latched_where(is_sound)
    }

    /// [`Shell::apply_latched`] for the cvars whose lowercase name `pick`
    /// accepts.
    fn apply_latched_where(&mut self, pick: impl Fn(&str) -> bool) -> bool {
        let mut moved = false;
        for (_, c) in self.cvars.edit().iter_mut().filter(|(k, _)| pick(k)) {
            if let Some(v) = c.latched.take() {
                moved |= c.value != v;
                c.value = v;
            }
        }
        moved
    }

    /// The commands' names. `timedemo` is one where no cvar has the name.
    fn commands(&self) -> impl Iterator<Item = String> {
        let buttons = |sign| BUTTONS.iter().map(move |(n, _)| format!("{sign}{n}"));
        let others = COMMANDS
            .iter()
            .filter(|c| **c != "timedemo" || !self.cvars.contains_key(**c));
        buttons('+')
            .chain(buttons('-'))
            .chain(others.map(|c| c.to_string()))
    }

    /// Command and cvar names starting with `prefix`, case-insensitively,
    /// sorted.
    pub fn complete(&self, prefix: &str) -> Vec<String> {
        let p = prefix.to_ascii_lowercase();
        let mut names: Vec<String> = self
            .commands()
            .filter(|c| c.to_ascii_lowercase().starts_with(&p))
            .chain(
                self.cvars
                    .iter()
                    .filter(|(k, _)| k.starts_with(&p))
                    .map(|(_, c)| c.name.clone()),
            )
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Runs a saved config, each `exec` in it read through `read` where it stands. A vcod
    /// config without a `vc_cfgVersion` line reads as stamp 0, any other file as this
    /// build's, so [`Self::upgrade_config`] leaves what it set alone.
    pub fn exec_config(
        &mut self,
        text: &str,
        read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Vec<Effect> {
        let vcod = text.starts_with(CONFIG_HEADER);
        self.set_rom("vc_cfgVersion", "0");
        let out = self.execute_as(text, Origin::Config);
        let out = self.run_execs(out, read);
        if !vcod {
            self.set_rom("vc_cfgVersion", &CONFIG_VERSION.to_string());
        }
        out
    }

    /// After a config ran and every late cvar registered: applies the [`STALE_DEFAULTS`]
    /// and [`LATE_BINDS`] past its stamp. Returns the cvars reset, and whether anything
    /// moved, the stamp included, so the caller writes the config.
    pub fn upgrade_config(&mut self, game: Game, uo: bool) -> (Vec<String>, bool) {
        let stamp = self.cvar("vc_cfgVersion").map_or(0, atoi_msvc);
        if stamp >= CONFIG_VERSION as i32 {
            return (Vec::new(), false);
        }
        let mut reset = Vec::new();
        for (version, name, old, games) in STALE_DEFAULTS {
            let Some(c) = self.cvars.edit().get_mut(&name.to_ascii_lowercase()) else {
                continue;
            };
            let held = c.latched.as_ref().unwrap_or(&c.value);
            // the registration held the config's value to the domain
            let old = (c.domain).map_or_else(|| old.to_string(), |d| d.clamp(old));
            if *version as i32 > stamp && games.contains(&game) && *held == old {
                c.value.clone_from(&c.default);
                c.latched = None;
                reset.push(c.name.clone());
            }
        }
        for &(version, key, cmd, for_game, uo_only) in LATE_BINDS {
            if version as i32 > stamp
                && for_game == game
                && (uo || !uo_only)
                && self.bind_if_free(key, cmd)
            {
                log::info!("bound {key} to {cmd}, a default this config is older than");
            }
        }
        self.set_rom("vc_cfgVersion", &CONFIG_VERSION.to_string());
        (reset, true)
    }

    /// The config file text, in the shape CoDMP.exe writes `config_mp.cfg`:
    /// `unbindall`, every bind, then every archived cvar as `seta`.
    pub fn config_text(&self) -> String {
        let mut s = format!("{CONFIG_HEADER}\nunbindall\n");
        // `Key_WriteBindings` escapes a quote from CoD2 on, which frees a `;`
        // behind it (cod11-console.md 11): then the quotes go, as in CoD1.
        for (k, v) in self.binds.iter() {
            let parts: Vec<_> = v.split('"').map(quotable).collect();
            let mut line = format!("bind {k} \"{}\"\n", parts.join("\\\""));
            if self.game == Game::Cod1 || split_commands(&line).len() > 1 {
                line = format!("bind {k} \"{}\"\n", quotable(v));
            }
            s.push_str(&line);
        }
        // `Cvar_WriteVariables` (CoDMP.exe 0x43a148) writes a pending latch.
        for (k, c) in self.cvars.iter().filter(|(_, c)| c.is(ARCHIVE)) {
            let own = self.lent.get(k).unwrap_or(c);
            let value = self
                .run_only
                .get(k)
                .or(own.latched.as_ref())
                .unwrap_or(&own.value);
            s.push_str(&format!("seta {} \"{}\"\n", c.name, quotable(value)));
        }
        s
    }
}

/// A vector dvar's numbers, 0 for a missing one (`iw3mp.exe` 0x56a700).
pub(crate) fn dvar_floats<const N: usize>(value: &str) -> [f32; N] {
    let mut words = value.split_whitespace();
    std::array::from_fn(|_| words.next().map_or(0.0, |w| atof(w) as f32))
}

/// A colour dvar's four numbers, each held to 0..1, 0 for a missing one.
pub(crate) fn dvar_colour(value: &str) -> [f32; 4] {
    let mut c = value.split_whitespace().map(cvar_float);
    [0; 4].map(|_| fguard::clamp(c.next().unwrap_or(0.0), 0.0, 1.0))
}

fn is_sound(name: &str) -> bool {
    name.starts_with("mss_") || name == "snd_khz"
}

/// The entry an enum dvar set to `value` holds: by index, else by name in any
/// case (`Dvar_StringToEnum`, Mac 0x1704d6).
pub fn enum_entry<'a>(entries: &'a [String], value: &str) -> Option<&'a str> {
    if let Ok(i) = value.trim().parse::<usize>() {
        return entries.get(i).map(String::as_str);
    }
    entries
        .iter()
        .find(|e| e.eq_ignore_ascii_case(value))
        .map(String::as_str)
}

/// `Cmd_ArgsFrom`: the tokens from `n` on, a space between each two.
fn args_from(tokens: &[String], n: usize) -> String {
    tokens.get(n..).unwrap_or_default().join(" ")
}

/// The raw text after a line's first word, quotes kept, for `cmd`: the
/// server splits it again.
fn rest_of_line(line: &str) -> &str {
    let line = line.trim();
    line.find(|c: char| c <= ' ' || c == '"')
        .map_or("", |i| line[i..].trim_start())
}

/// `s` for a quoted argument of a console line built from server, menu or
/// typed text: `"`, CR and LF out, and a `\` at the end, which would escape
/// the closing quote, so the line reads back with `s` as one token.
pub fn quotable(s: &str) -> String {
    let mut s = s.replace(['"', '\r', '\n'], "");
    s.truncate(s.trim_end_matches('\\').len());
    s
}

/// `s` for an unquoted argument of such a line: [`quotable`] with `;` out
/// too.
pub fn bare(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '"' | ';' | '\r' | '\n'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_held_key_or_the_console_opens_the_microphone() {
        let talk = |down| Effect::Button(Action::Talk, down);
        let mut s = Shell::new();
        s.execute("bind Z \"+talk; say x\"; bind W \"+forward; +talk\"; bind X \" +talk\"");
        assert_eq!(s.key_event("Z", true)[0], talk(true));
        assert!(s.key_event("Z", false).contains(&talk(false)));
        for key in ["W", "X"] {
            for down in [true, false] {
                assert!(
                    !s.key_event(key, down).contains(&talk(true)),
                    "{key} {down}"
                );
            }
        }
        for origin in [Origin::Config, Origin::Menu, Origin::Event, Origin::Server] {
            assert_eq!(s.execute_as("+TALK; -talk", origin), [talk(false)]);
        }
        assert_eq!(s.execute("+talk"), [talk(true)]);
    }

    #[test]
    fn a_server_and_a_menu_set_no_local_cvar() {
        let mut s = Shell::cod4();
        s.execute("set rconPassword secret");
        for name in ["cl_avidemo", "CL_ForceAviDemo", "winvoice_save_voice"] {
            s.apply_systeminfo(&format!(r"\{name}\60\rate\5000"));
            for origin in [Origin::Menu, Origin::Event, Origin::Server] {
                for line in [
                    format!("set {name} 60"),
                    format!("seta {name} 60"),
                    format!("toggle {name}"),
                    format!("{name} 60"),
                    format!("setfromcvar {name} rate"),
                ] {
                    s.execute_as(&line, origin);
                    assert_eq!(s.cvar_f32(name), 0.0, "{line} from {origin:?}");
                }
            }
        }
        assert_eq!(
            s.cvar("rate"),
            Some("5000"),
            "the rest of a systeminfo applies"
        );
        s.server_set("rconaddress", "1.2.3.4");
        s.server_set("rconpassword", "x");
        s.execute_as("setfromcvar name rconPassword; set cg_fov 80", Origin::Menu);
        assert_ne!(s.cvar("name"), Some("secret"));
        assert_eq!(s.cvar("rconAddress").unwrap_or(""), "");
        assert_eq!(s.cvar("rconPassword"), Some("secret"));
        // his own line, bind or config sets them
        s.execute("bind K \"cl_avidemo 30\"");
        s.key_event("K", true);
        assert_eq!(s.cvar_f32("cl_avidemo"), 30.0);
        s.exec_config("set cl_avidemo 25", &mut |_| None);
        assert_eq!(s.cvar_f32("cl_avidemo"), 25.0);
    }

    #[test]
    fn configs_that_exec_each_other_end() {
        let mut s = Shell::new();
        for _ in 0..2 {
            let mut reads = 0;
            let mut read = |_: &str| {
                reads += 1;
                Some(format!("{}toggle ran", "exec x\n".repeat(8)).into_bytes())
            };
            let first = s.execute("exec x; set last 1");
            s.run_execs(first, &mut read);
            assert!((8..=MAX_EXECS).contains(&reads), "{reads}");
            assert_eq!(s.cvar("last"), Some("1"));
            assert!(s.cvar("ran").is_some());
            s.execute("set last 0");
        }
        // so do cvars that run each other, a frame at a time
        s.execute("set a \"vstr b; toggle ran\"; set b \"vstr a; vstr a\"; set ran 0");
        for _ in 0..2 {
            assert_eq!(s.execute("vstr a; set last 1"), []);
            assert_eq!(s.cvar("last"), Some("1"));
            s.execute("set last 0; set seen 0; set mark \"set seen 1\"; vstr mark");
            assert_eq!(s.cvar("seen"), Some("0"), "spent");
            s.next_frame();
            s.execute("vstr mark");
            assert_eq!(s.cvar("seen"), Some("1"), "the next frame has them again");
        }
        // A longest retail line each may run, a frame's worth of more may not.
        s.next_frame();
        s.execute(&format!("set v \"{}toggle ran\"", ";".repeat(1012)));
        let line = "vstr v;".repeat(MAX_EXECS as usize);
        assert_eq!(s.execute(&line), []);
        s.next_frame();
        s.execute(&format!("set v \"{}\"", ";".repeat(8000)));
        let overflowed = Effect::Print("Cbuf_InsertText overflowed".into());
        assert!(s.execute(&line).contains(&overflowed));
    }

    /// Runs every `wait` of `effects` as the app does, for `frames` frames.
    fn frames(s: &mut Shell, effects: Vec<Effect>, frames: usize) -> Vec<Vec<Effect>> {
        let hold = |s: &mut Shell, effects: Vec<Effect>| {
            let (mut queue, mut out) = (VecDeque::from(effects), Vec::new());
            while let Some(e) = queue.pop_front() {
                match e {
                    Effect::Wait { frames, rest } => {
                        for e in s.hold(frames, rest).into_iter().rev() {
                            queue.push_front(e);
                        }
                    }
                    e => out.push(e),
                }
            }
            out
        };
        let mut out = vec![hold(s, effects)];
        for _ in 0..frames {
            let due = s.next_frame();
            out.push(hold(s, due));
        }
        out
    }

    /// cod11-console.md 12.
    #[test]
    fn vstr_wait_and_reset_do_what_retails_do() {
        let say = |t: &str| Effect::Forward(format!("say {t}"));
        let print = |t: &str| Effect::Print(t.into());
        let mut s = Shell::new();
        s.execute("set a \"say 1;say 2\"; set b \"vstr a;exec f\"");
        assert_eq!(
            s.execute("vstr b;say 3"),
            [
                say("1"),
                say("2"),
                Effect::Exec {
                    file: "f".into(),
                    origin: Origin::Config
                },
                Effect::Then(Rest::new("say 3", Origin::Console)),
            ]
        );
        assert_eq!(s.execute("vstr nosuch; reset nosuch"), []);
        let usage = "vstr <variablename> : execute a variable command";
        assert_eq!(s.execute("vstr; vstr a b"), [print(usage), print(usage)]);
        assert_eq!(
            Shell::of(Game::Cod2).execute("vstr nosuch"),
            [print("nosuch doesn't exist")]
        );

        s.execute("sensitivity 9; reset SENSITIVITY; set mine 1; set mine 2; reset mine");
        assert_eq!(s.cvar("sensitivity"), Some("5"));
        assert_eq!(s.cvar("mine"), Some("1"));

        // The buffer runs twice a frame, and each run counts one down.
        let attack = |down| Effect::Button(Action::Attack, down);
        for (wait, after) in [
            ("wait", 1),
            ("wait 1", 1),
            ("wait 2", 1),
            ("wait 3", 2),
            ("wait 9 9", 1),
            ("wait 0", 0),
            ("wait x", 0),
        ] {
            let first = s.execute(&format!("+attack;{wait};-attack"));
            let ran = frames(&mut s, first, 3);
            let at = |e| ran.iter().position(|f| f.contains(&e));
            assert_eq!(
                (at(attack(true)), at(attack(false))),
                (Some(0), Some(after)),
                "{wait}"
            );
        }
        // A toggle loop runs until the player clears it.
        s.execute("set l \"say x;wait;vstr l\"");
        let first = s.execute("vstr l");
        let ran = frames(&mut s, first, 100);
        assert!(ran.iter().all(|f| *f == [say("x")]));
        s.execute("set l \"\"");
        assert_eq!(frames(&mut s, vec![], 2).concat(), []);
    }

    #[test]
    fn a_wait_holds_no_frame_no_memory_and_no_next_connection() {
        let mut s = Shell::new();
        for n in ["2147483647", "-1", "99999999999999"] {
            let first = s.execute(&format!("wait {n};say late"));
            assert_eq!(frames(&mut s, first, 50).concat(), [], "{n}");
        }
        s.connection_ended();
        // As long as a systeminfo carries: runs that grow, that shrank and that loop.
        let fill = |head: &str, tail: &str| format!(r"\a\{head}{}{tail}", "x;".repeat(4060));
        for text in [
            fill("vstr a;wait 2000000000;", ""),
            fill("wait 2000000000;", ""),
            fill("", "wait 2000000000;x"),
            fill("wait;vstr a;", ""),
        ] {
            s.apply_systeminfo(&text);
            let held = |s: &Shell| s.waits.iter().map(|w| w.1.lines.capacity()).sum::<usize>();
            for _ in 0..300 {
                let first = s.execute_as("vstr a", Origin::Server);
                let ran = frames(&mut s, first, 1);
                assert!(ran.iter().all(|f| f.len() <= CBUF_SIZE), "{text:.40}");
                assert!(held(&s) <= CBUF_SIZE, "{} held by {text:.40}", held(&s));
            }
            s.connection_ended();
        }
        for _ in 0..CBUF_SIZE {
            let first = s.execute("wait 999;say late");
            frames(&mut s, first, 0);
        }
        s.connection_ended();
        assert_eq!(frames(&mut s, vec![], 500).concat(), []);
        // A long config waits only for as much as retail's buffer holds, and runs whole.
        s.execute("set early \"wait 2;toggle early_ran\"");
        let long = format!("vstr early\n{}toggle last", "set n 1\n".repeat(3000));
        let first = s.execute_as(&long, Origin::Config);
        frames(&mut s, first, 2);
        assert_eq!(s.cvar("last"), Some("1"));
        assert_eq!(s.cvar("early_ran"), Some("1"));
        // A file of nothing else, with no app up and with one.
        let flood = format!("{}say late", "wait\n".repeat(200_000));
        assert_eq!(
            s.exec_config(&flood, &mut |_| None),
            [Effect::Forward("say late".into())]
        );
        let first = s.execute(&flood);
        assert_eq!(frames(&mut s, first, 1000).concat(), []);
    }

    #[test]
    fn a_text_a_server_wrote_never_gets_the_players_rights() {
        const EVIL: &str = "+talk;bind K quit;exec a;writeconfig x;set ran 1";
        let ran = |s: &mut Shell, line: &str| {
            s.execute("unbind K; set ran 0");
            s.execute(&format!("bind J \"{line}\""));
            let out = s.key_event("J", true);
            (s.bind("K").is_some() || !out.is_empty(), s.cvar_f32("ran"))
        };
        let mut s = Shell::new();
        s.execute(&format!("set mine \"{EVIL}\""));
        assert!(ran(&mut s, "vstr mine").0, "his own");
        assert!(matches!(
            s.key_event("J", true)[..],
            [
                Effect::SaveConfig,
                Effect::Rebound(_),
                Effect::Exec { .. },
                Effect::Then(_)
            ]
        ));

        type Write = fn(&mut Shell);
        let writes: [(&str, Write); 7] = [
            ("the server's set", |s| {
                s.server_set("mine", EVIL);
            }),
            ("a systeminfo", |s| {
                s.apply_systeminfo(&format!("\\mine\\{EVIL}"));
            }),
            ("a server's menu", |s| {
                s.execute_as(&format!("set mine \"{EVIL}\""), Origin::Server);
            }),
            ("a menu's own script", |s| {
                s.execute_as(&format!("set mine \"{EVIL}\""), Origin::Event);
            }),
            ("the player's copy", |s| {
                s.server_set("theirs", EVIL);
                s.execute("setfromcvar mine theirs");
            }),
            ("the default of a cvar it made", |s| {
                s.connection_ended();
                s.server_set("mine", EVIL);
                s.execute("set mine x; reset mine");
            }),
            ("another cvar's text", |s| {
                s.server_set("theirs", EVIL);
                s.execute("set mine \"vstr theirs\"");
            }),
        ];
        for (how, write) in writes {
            let mut s = Shell::new();
            s.server_set("mine", "x");
            write(&mut s);
            assert_eq!(ran(&mut s, "vstr mine"), (false, 1.0), "{how}");
            assert_eq!(ran(&mut s, "wait 0; vstr mine"), (false, 1.0), "{how}");
        }

        // The config does not say who wrote a value: it keeps the player's. An older vcod's
        // has a server's text in the client's own cvars.
        let mut s = Shell::new();
        s.execute("seta mine \"say hi\"");
        s.server_set("mine", EVIL);
        s.server_set("name", EVIL);
        assert_eq!(s.cvar("mine"), Some(EVIL));
        s.execute("seta copy x; setfromcvar copy mine");
        assert_eq!(s.cvar("copy"), Some(EVIL));
        let mut t = Shell::new();
        t.exec_config(&s.config_text(), &mut |_| None);
        assert_eq!(t.cvar("mine"), Some("say hi"));
        assert_eq!(t.cvar("copy"), Some("x"), "his own copy of it");
        assert_eq!(t.cvar("name"), Some("Unknown Soldier"));
        t.exec_config(&format!("seta name \"{EVIL}\""), &mut |_| None);
        assert_eq!(ran(&mut t, "vstr name"), (false, 1.0));

        // His rcon password would go out as a command.
        s.execute("set rconPassword secret");
        assert_eq!(s.execute_as("vstr rconPassword", Origin::Server), []);
        for origin in [Origin::Menu, Origin::Event, Origin::Server] {
            assert_eq!(s.execute_as("writeconfig x", origin), [], "{origin:?}");
        }
        // Thousands of these in one frame would stop the client.
        for list in ["bindlist", "cmdlist", "cvarlist"] {
            assert_eq!(s.execute_as(list, Origin::Server), []);
            assert!(s.execute(list).len() > 10);
        }
    }

    #[test]
    fn a_servers_nextdemo_runs_with_the_servers_rights() {
        let mut s = Shell::new();
        s.execute("set nextdemo \"exec a; demo b\"");
        assert!(matches!(
            s.run_nextdemo()[..],
            [Effect::Exec { .. }, Effect::Then { .. }]
        ));
        s.server_set("nextdemo", "+talk; exec a; demo b");
        assert!(matches!(&s.run_nextdemo()[..], [Effect::Demo { name, .. }] if name == "b"));
        assert_eq!(s.cvar("nextdemo"), Some(""));
        assert_eq!(s.run_nextdemo(), []);
    }

    #[test]
    fn a_cvar_read_takes_any_case_and_any_length() {
        let mut s = Shell::new();
        let long = format!("x{}", "Y".repeat(80));
        s.force(&long, "1");
        assert_eq!(s.cvar(&long.to_ascii_lowercase()), Some("1"));
        assert_eq!(s.cvar(&long), Some("1"));
        assert_eq!(s.cvar("CG_DRAWGUN"), s.cvar("cg_drawgun"));
    }

    #[test]
    fn cvar_f32_follows_every_kind_of_write() {
        let mut s = Shell::new();
        s.force("vc_bloom", "1.5");
        assert_eq!(s.cvar_f32("vc_bloom"), 1.5);
        assert_eq!(s.cvar_f32("VC_Bloom"), 1.5);
        s.force("vc_bloom", " 2 ");
        assert_eq!(s.cvar_f32("vc_bloom"), 2.0);
        s.set_rom("vc_bloom", "junk");
        assert_eq!(s.cvar_f32("vc_bloom"), 0.0);
        s.execute("set vc_bloom 3");
        assert_eq!(s.cvar_f32("vc_bloom"), 3.0);
        for (text, want) in [
            ("nan", 0.0),
            ("inf", 0.0),
            ("1e39", 0.0),
            ("-1e39", 0.0),
            ("5x", 5.0),
            ("1.5;", 1.5),
            ("2", 2.0),
            ("", 0.0),
        ] {
            s.force("vc_bloom", text);
            assert_eq!(s.cvar_f32("vc_bloom"), want, "{text:?}");
        }
        for (text, on) in [
            ("0", false),
            ("0.0", false),
            ("0.5", false),
            ("1", true),
            ("-3", true),
            ("off", false),
            ("", false),
        ] {
            s.force("vc_bloom", text);
            assert_eq!(s.cvar_bool("vc_bloom"), on, "{text:?}");
        }
    }

    #[test]
    fn a_run_only_value_stays_out_of_the_config_until_set_again() {
        let mut s = Shell::new();
        s.set_for_run("vc_bloom", "1");
        assert_eq!(s.cvar_f32("vc_bloom"), 1.0);
        assert!(s.config_text().contains("seta vc_bloom \"0\"\n"));
        s.execute("set vc_bloom 2");
        assert!(s.config_text().contains("seta vc_bloom \"2\"\n"));
    }

    #[test]
    fn a_run_only_latched_cvar_takes_its_value_at_once() {
        let mut s = Shell::new();
        s.set_for_run("vc_hdr", "1");
        assert_eq!(s.cvar_f32("vc_hdr"), 1.0);
        assert!(!s.apply_latched());
        assert!(s.config_text().contains("seta vc_hdr \"0\"\n"));
    }

    /// The config a run reads at start-up, through the late registration.
    fn load(text: &str, game: Game) -> (Shell, Vec<String>, bool) {
        let mut s = Shell::of(game);
        s.exec_config(text, &mut |_| None);
        s.register_aa_samples();
        if game == Game::Cod4 {
            s.register_cod4_options();
        }
        let (reset, moved) = s.upgrade_config(game, false);
        (s, reset, moved)
    }

    /// vcod's old default was 4.
    #[test]
    fn an_old_config_s_stale_default_resets_and_a_chosen_value_stays() {
        let old = "// generated by vcod, do not modify\nunbindall\nseta r_aaSamples \"4\"\n";
        let (s, reset, moved) = load(old, Game::Cod4);
        assert_eq!(s.cvar("r_aaSamples"), Some("1"));
        assert_eq!(reset, ["r_aaSamples"]);
        assert!(moved);
        assert!(
            s.config_text()
                .contains(&format!("seta vc_cfgVersion \"{CONFIG_VERSION}\"\n"))
        );
        let picked = old.replace("\"4\"", "\"2\"");
        let (s, reset, moved) = load(&picked, Game::Cod4);
        assert_eq!(s.cvar("r_aaSamples"), Some("2"));
        assert!(reset.is_empty());
        assert!(moved);
        // CoD1's message widths under a CoD4 config; 1.7's hold a picked one to 130..1664
        let widths = |game: &str, bold: &str| {
            let text = format!(
                "{old}seta cg_gameMessageWidth \"{game}\"\nseta cg_gameBoldMessageWidth \"{bold}\"\n"
            );
            let (s, _, _) = load(&text, Game::Cod4);
            [
                s.cvar_f32("cg_gameMessageWidth"),
                s.cvar_f32("cg_gameBoldMessageWidth"),
            ]
        };
        assert_eq!(widths("70", "60"), [455.0, 390.0], "CoD1's defaults");
        assert_eq!(widths("500", "9999"), [500.0, 1664.0], "picked");
        // CoD2's default was never 4: there it is the user's
        let (s, _, _) = load(old, Game::Cod2);
        assert_eq!(s.cvar("r_aaSamples"), Some("4"));
        let cap = |fps: &str, game| {
            let (s, _, _) = load(&format!("{old}seta com_maxfps \"{fps}\"\n"), game);
            s.int("com_maxfps")
        };
        assert_eq!(cap("0", Game::Cod4), 250, "no cap was CoD4's default");
        assert_eq!(cap("500", Game::Cod4), 500, "a picked cap");
        assert_eq!(cap("0", Game::Cod2), 0, "no cap is still CoD2's default");
        let fov = |text: &str| load(text, Game::Cod4).0.int("cg_fov");
        assert_eq!(
            fov(&format!("{old}seta cg_fov \"80\"\n")),
            65,
            "CoD1's angle"
        );
        assert_eq!(fov("seta cg_fov \"80\"\n"), 80, "1.7's own config");
    }

    #[test]
    fn a_stamped_or_retail_config_keeps_its_values() {
        let mut s = Shell::new();
        s.register_aa_samples();
        s.execute("set r_aaSamples 4");
        let text = s.config_text();
        let (s, reset, moved) = load(&text, Game::Cod1);
        assert_eq!(
            (s.cvar("r_aaSamples"), reset.len(), moved),
            (Some("4"), 0, false)
        );
        let (s, reset, moved) = load("seta r_aaSamples \"4\"\n", Game::Cod4);
        assert_eq!(
            (s.cvar("r_aaSamples"), reset.len(), moved),
            (Some("4"), 0, false)
        );
    }

    /// An opt-in build's `seta r_vc_depthprepass "0"`.
    #[test]
    fn a_config_s_depth_prepass_gives_way_to_the_game_s_default() {
        let mut s = Shell::new();
        s.execute("seta r_vc_depthprepass \"0\"");
        s.register_depth_prepass(true);
        assert_eq!(s.cvar("r_vc_depthprepass"), Some("1"));
        assert!(!s.config_text().contains("r_vc_depthprepass"));
    }

    #[test]
    fn a_config_older_than_a_default_bind_gets_it_once_where_free() {
        let upgraded = |lines: &str, game, uo| {
            let mut s = Shell::new();
            s.exec_config(&format!("{CONFIG_HEADER}\nunbindall\n{lines}"), &mut |_| {
                None
            });
            s.use_stock_binds(game, uo, true);
            assert!(s.upgrade_config(game, uo).1);
            s
        };
        let bind = |lines: &str, game, uo, key: &str| {
            upgraded(lines, game, uo).bind(key).map(str::to_string)
        };
        let sprint = Some("+sprint".to_string());
        assert_eq!(bind("bind W +forward", Game::Cod1, true, "ALT"), sprint);
        assert_eq!(bind("bind W +forward", Game::Cod1, false, "ALT"), None);
        assert_eq!(bind("bind F +sprint", Game::Cod1, true, "ALT"), None);
        assert_eq!(
            bind("bind ALT +melee", Game::Cod1, true, "ALT").as_deref(),
            Some("+melee")
        );
        assert_eq!(bind("seta vc_cfgVersion 2", Game::Cod1, true, "ALT"), None);
        assert_eq!(bind("", Game::Cod2, false, "Z").as_deref(), Some("+talk"));
        assert_eq!(bind("seta vc_cfgVersion 2", Game::Cod2, false, "Z"), None);
        // M goes on opening the menu, but for a player who bound it.
        for uo in [false, true] {
            assert_eq!(
                bind("seta vc_cfgVersion 2", Game::Cod1, uo, "M").as_deref(),
                Some("togglemenu")
            );
            assert_eq!(
                bind("bind M +melee", Game::Cod1, uo, "M").as_deref(),
                Some("+melee")
            );
        }
        assert_eq!(bind("", Game::Cod2, false, "M"), None);
    }

    #[test]
    fn f3_and_f4_give_way_to_a_bind() {
        let mut s = Shell::new();
        s.execute("unbindall");
        assert_eq!(s.unbound_key("F3"), Some(Effect::ToggleOverlay));
        assert_eq!(s.unbound_key("F4"), Some(Effect::CycleCull));
        assert_eq!(s.unbound_key("F5"), None);
        s.execute("bind f4 +scores; bind F3 weapalt; bind K cycle_cull; bind L toggle_overlay");
        assert_eq!((s.unbound_key("F3"), s.unbound_key("F4")), (None, None));
        assert_eq!(s.key_event("F4", true), [Effect::Scores(true)]);
        assert_eq!(s.key_event("K", true), [Effect::CycleCull]);
        assert_eq!(s.key_event("L", true), [Effect::ToggleOverlay]);
    }

    #[test]
    fn an_older_vcods_config_keeps_every_key() {
        let old = [
            ("G", None),
            ("MOUSE2", Some("+speed")),
            ("SHIFT", Some("+melee")),
            ("1", Some("weaponslot primary")),
            ("3", Some("weaponslot pistol")),
            ("5", None),
            ("ALT", None),
            ("F4", None),
            ("F12", None),
            ("T", Some("messagemode")),
            ("V", None),
            ("Z", None),
            ("MWHEELUP", Some("weapprev")),
        ];
        let mut text = format!("{CONFIG_HEADER}\nunbindall\n");
        for (key, cmd) in old {
            if let Some(cmd) = cmd {
                text.push_str(&format!("bind {key} \"{cmd}\"\n"));
            }
        }
        text.push_str("seta vc_cfgVersion \"2\"\n");
        for (game, uo) in [
            (Game::Cod1, false),
            (Game::Cod1, true),
            (Game::Cod2, false),
            (Game::Cod4, false),
        ] {
            let mut s = Shell::new();
            s.exec_config(&text, &mut |_| None);
            s.use_stock_binds(game, uo, true);
            s.upgrade_config(game, uo);
            // What it saves reads back the same at the next start.
            let mut again = Shell::new();
            again.exec_config(&s.config_text(), &mut |_| None);
            again.use_stock_binds(game, uo, true);
            assert!(!again.upgrade_config(game, uo).1);
            for s in [&s, &again] {
                for (key, cmd) in old {
                    assert_eq!(s.bind(key), cmd, "{game:?} uo {uo}: {key}");
                }
            }
        }
    }

    /// `cfg`'s binds, by key, but for the ones vcod differs in on purpose.
    fn stock_binds(cfg: &str, differ: &[&str]) -> BTreeMap<String, String> {
        // `toggle cl_paused` pauses no net game, and Esc needs no bind.
        let differ: Vec<&str> = ["PAUSE", "ESCAPE"].iter().chain(differ).copied().collect();
        let binds: BTreeMap<_, _> = cfg
            .lines()
            .map(|l| cmd_tokenize(Game::Cod1, l))
            .filter(|t| t.first().is_some_and(|w| w == "bind"))
            .map(|t| (keys::canonical(&t[1]).unwrap(), t[2..].join(" ")))
            .filter(|(k, _)| !differ.contains(&k.as_str()))
            .collect();
        assert!(binds.len() > 25, "{cfg}");
        binds
    }

    /// The first start's binds on `game`, but for `differ`.
    fn first_start(game: Game, uo: bool, differ: &[&str]) -> BTreeMap<String, String> {
        let mut s = Shell::new();
        s.use_stock_binds(game, uo, false);
        s.binds()
            .filter(|(k, _)| !differ.contains(k))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// [`first_start`] of a CoD1 game against `fs`' `default_mp.cfg`.
    fn takes_the_stock_keys(fs: &vcod_common::pk3::Pk3Fs, uo: bool, differ: &[&str]) {
        let cfg = vcod_common::text::utf8_or_latin1(fs.read("default_mp.cfg").unwrap());
        let ours = first_start(Game::Cod1, uo, differ);
        assert_eq!(ours, stock_binds(&cfg, differ));
    }

    #[test]
    fn a_first_start_takes_cod1s_stock_keys() {
        if let Some(fs) = vcod_common::testing::stock_fs() {
            takes_the_stock_keys(&fs, false, &["MOUSE2", "ALT"]);
        }
    }

    #[test]
    fn a_first_start_takes_cod2s_stock_keys() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let cfg = vcod_common::text::utf8_or_latin1(fs.read("default_mp.cfg").unwrap());
        assert_eq!(
            first_start(Game::Cod2, false, &["ALT"]),
            stock_binds(&cfg, &["ALT"])
        );
    }

    #[test]
    fn a_first_start_takes_cod4s_stock_keys() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let path = install.zone("english", "localized_code_post_gfx_mp");
        let assets = vcod_cod4::walk::walk_file(&path, Default::default())
            .unwrap()
            .assets;
        // `default_mp.cfg` only execs it.
        let cfg = assets
            .raw_files
            .iter()
            .find(|r| r.name == "default_mp_controls.cfg")
            .unwrap();
        let cfg = vcod_common::text::utf8_or_latin1(cfg.data.clone());
        assert_eq!(first_start(Game::Cod4, false, &[]), stock_binds(&cfg, &[]));
    }

    #[test]
    fn a_value_ends_at_its_comment() {
        let mut s = Shell::new();
        for line in [
            "sensitivity 3 // low",
            "set sensitivity 3// low",
            "seta sensitivity 3 /* low */",
            "seta sensitivity \"3\" // \"low\"",
        ] {
            s.execute("set sensitivity 9");
            s.execute(line);
            assert_eq!(s.cvar("sensitivity"), Some("3"), "{line}");
            assert_eq!(s.cvar_f32("sensitivity"), 3.0);
        }
        s.execute("bind 1 weaponslot primary // rifle");
        assert_eq!(s.bind("1"), Some("weaponslot primary"));
        s.execute("bind 2 say \"well done\" all // chat");
        assert_eq!(s.bind("2"), Some("say \"well done\" all"));
        s.execute("bind 3 \"say hi // x\" // y");
        assert_eq!(s.bind("3"), Some("say hi // x"));
        s.execute("name \"Big Bob\"");
        assert_eq!(s.cvar("name"), Some("Big Bob"));
        s.execute("name Big   Bob");
        assert_eq!(s.cvar("name"), Some("Big Bob"));
        for (line, sent) in [
            ("cmd say \"a b\"", "say \"a b\""),
            ("cmd \"say hi\"", "say hi"),
        ] {
            assert_eq!(s.execute(line), [Effect::Forward(sent.into())]);
        }
    }

    #[test]
    fn bind_and_key_events() {
        let mut s = Shell::new();
        let bound = [Effect::SaveConfig, Effect::Rebound(Some("K".into()))];
        assert_eq!(s.execute("bind k \"+attack\""), bound);
        assert_eq!(s.bind("K"), Some("+attack"));
        assert_eq!(
            s.key_event("K", true),
            [Effect::Button(Action::Attack, true)]
        );
        assert_eq!(
            s.key_event("K", false),
            [Effect::Button(Action::Attack, false)]
        );
        // A one-shot bind fires on the press only.
        s.execute("bind g weaponslot pistol");
        assert_eq!(s.key_event("G", true), [Effect::Impulse(Action::Slot(3))]);
        assert!(s.key_event("G", false).is_empty());
        assert!(s.bind_is_gameplay("G"));
        assert!(!s.bind_is_gameplay("T"));
        s.execute("bind g GoCrouch");
        assert!(s.bind_is_gameplay("G"), "any case, as it runs");
    }

    /// UO's eight names; 0x300382f0.
    #[test]
    fn weaponslot_takes_names_and_numbers() {
        let mut s = Shell::new();
        let slot = |s: &mut Shell, line: &str| match s.execute(line).as_slice() {
            [Effect::Impulse(Action::Slot(n))] => *n,
            other => panic!("{line}: {other:?}"),
        };
        for (n, name) in ["primary", "primaryb", "pistol", "grenade"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(slot(&mut s, &format!("weaponslot {name}")), n + 1);
        }
        assert_eq!(slot(&mut s, "weaponslot SmokeGrenade"), 5);
        assert_eq!(slot(&mut s, "weaponslot satchel"), 6);
        assert_eq!(slot(&mut s, "weaponslot binocular"), 7);
        assert_eq!(slot(&mut s, "weaponslot 4"), 4);
        assert_eq!(slot(&mut s, "weaponslot 2x"), 2);
        for refused in ["none", "binoculars", "-1", ""] {
            assert_eq!(slot(&mut s, &format!("weaponslot {refused}")), 0);
        }
    }

    #[test]
    fn bind_queries_and_bad_keys() {
        let mut s = Shell::new();
        assert_eq!(
            s.execute("bind w"),
            [Effect::Print("\"w\" = \"+forward\"".into())]
        );
        assert_eq!(
            s.execute("bind nosuchkey quit"),
            [Effect::Print("\"nosuchkey\" isn't a valid key".into())]
        );
        s.execute("unbind w");
        assert_eq!(
            s.execute("bind w"),
            [Effect::Print("\"w\" is not bound".into())]
        );
    }

    #[test]
    fn multi_command_binds_run_every_command() {
        let mut s = Shell::new();
        s.execute("bind h \"say hi; weapnext\"");
        assert_eq!(
            s.key_event("H", true),
            [
                Effect::Forward("say hi".into()),
                Effect::Impulse(Action::NextWeapon)
            ]
        );
    }

    #[test]
    fn cvars_set_print_and_toggle() {
        let mut s = Shell::new();
        assert_eq!(
            s.execute("cl_run"),
            [Effect::Print(
                "\"cl_run\" is:\"1^7\" default:\"1^7\"".into()
            )]
        );
        assert_eq!(s.execute("toggle cl_run"), [Effect::SaveConfig]);
        assert_eq!(s.cvar("CL_RUN"), Some("0"));
        assert_eq!(
            s.execute("name \"Big Bob\""),
            [Effect::Userinfo, Effect::SaveConfig]
        );
        assert_eq!(s.cvar("name"), Some("Big Bob"));
        s.execute("rate 15000; seta snaps 30; password x; cl_wwwDownload 0");
        assert_eq!(
            s.userinfo(),
            Userinfo {
                name: "Big Bob".into(),
                rate: "15000".into(),
                snaps: "30".into(),
                password: "x".into(),
                www_download: "0".into(),
            }
        );
        // A user cvar: `set` keeps it out of the config, `seta` writes it.
        assert!(s.execute("set foo bar").is_empty());
        assert!(!s.config_text().contains("foo"));
        s.execute("seta foo baz");
        assert!(s.config_text().contains("seta foo \"baz\"\n"));
        s.execute("toggle foo a b c");
        assert_eq!(s.cvar("foo"), Some("a"));
        s.execute("toggle foo a b c");
        assert_eq!(s.cvar("foo"), Some("b"));
    }

    #[test]
    fn unknown_and_forwarded_commands() {
        let mut s = Shell::new();
        assert_eq!(
            s.execute("say hello world"),
            [Effect::Forward("say hello world".into())]
        );
        assert_eq!(
            s.execute("callvote map mp_harbor"),
            [Effect::Unknown {
                word: "callvote".into(),
                line: "callvote map mp_harbor".into()
            }]
        );
        assert_eq!(s.execute("cmd score"), [Effect::Forward("score".into())]);
    }

    #[test]
    fn config_round_trips() {
        let mut s = Shell::new();
        s.execute("unbindall; bind mouse3 +attack; bind f1 \"vote yes\"; name Rob");
        let text = s.config_text();
        let mut t = Shell::new();
        t.execute(&text);
        assert_eq!(t.config_text(), text);
        assert_eq!(t.bind("F1"), Some("vote yes"));
        assert_eq!(t.bind("W"), None);
        assert_eq!(t.cvar("name"), Some("Rob"));

        // What CoD2 and CoD4 write for a bind with quotes, and one whose `;`
        // would run at the load.
        let retail = "bind F \"say \\\"nade  out\\\"\"\n";
        for (game, bind) in [
            (Game::Cod1, "\"say \\\" nade out\\ "),
            (Game::Cod2, "say \"nade  out\""),
            (Game::Cod4, "say \"nade  out\""),
        ] {
            let mut s = Shell::of(game);
            s.execute(retail);
            assert_eq!(s.bind("F"), Some(bind), "{game:?} reads");
            s.execute("bind G say \"a; quit\"");
            let text = s.config_text();
            let mut t = Shell::of(game);
            let ran = t.exec_config(&text, &mut |_| None);
            assert!(!ran.contains(&Effect::Quit), "{game:?} runs {text}");
            assert_eq!(t.bind("G"), Some("say a; quit"), "{game:?} writes");
            if game != Game::Cod1 {
                assert!(text.contains(retail), "{game:?} writes {text}");
                assert_eq!(t.bind("F"), Some(bind), "{game:?} writes");
            }
        }
    }

    #[test]
    fn a_forced_value_cannot_add_config_lines() {
        let mut s = Shell::new();
        s.execute("unbindall; bind f1 \"say a; say b\"");
        s.force("rate", "25000\"\nbind MOUSE1 \"quit;\r\nseta name x");
        let text = s.config_text();
        let mut t = Shell::new();
        t.exec_config(&text, &mut |_| None);
        assert_eq!(t.cvar("rate"), Some("25000bind MOUSE1 quit;seta name x"));
        assert_eq!(t.bind("F1"), Some("say a; say b"));
        assert_eq!(t.bind("MOUSE1"), None);
        assert_eq!(t.cvar("name"), s.cvar("name"));
        assert_eq!(t.config_text(), text);
    }

    #[test]
    fn completion_covers_commands_and_cvars() {
        let s = Shell::new();
        assert_eq!(s.complete("unb"), ["unbind", "unbindall"]);
        assert_eq!(s.complete("CL_MaxP"), ["cl_maxPing", "cl_maxpackets"]);
        assert!(s.complete("zzz").is_empty());
        assert_eq!(s.complete("-atta"), ["-attack"]);
        let mut cod2 = Shell::of(Game::Cod2);
        cod2.use_cod2_cvars();
        assert_eq!(cod2.complete("timed"), ["timedemo"]);
        for c in cod2.commands().collect::<Vec<_>>() {
            let ran = Shell::of(Game::Cod2).execute(&c);
            assert!(
                !ran.iter().any(|e| matches!(e, Effect::Unknown { .. })),
                "{c}"
            );
        }
    }

    #[test]
    fn cod2_dvars_and_setfromdvar() {
        let mut s = Shell::new();
        s.use_cod2_cvars();
        assert_eq!(s.cvar("snd_volume"), Some("1"));
        let mut s = Shell::new();
        s.execute("seta snd_volume 0.3");
        s.use_cod2_cvars();
        assert_eq!(s.cvar("snd_volume"), Some("0.3"));
        assert!(s.config_text().contains("snd_volume"));
        s.execute("setfromdvar ui_snd_khz snd_volume");
        assert_eq!(s.cvar("ui_snd_khz"), Some("0.3"));
        assert_eq!(s.cvar("r_textureMode"), Some("bilinear"));
        // A profile's old config, loaded later.
        let old = format!("{CONFIG_HEADER}\nseta r_textureMode GL_LINEAR_MIPMAP_NEAREST\n");
        s.exec_config(&old, &mut |_| None);
        s.upgrade_config(Game::Cod2, false);
        assert_eq!(s.cvar("r_textureMode"), Some("bilinear"));
        s.execute("set r_textureMode 4; set snd_khz 22");
        assert_eq!(s.cvar("r_textureMode"), Some("anisotropic"));
        s.apply_latched_video();
        assert_eq!(s.cvar("snd_khz"), Some("44"), "`snd_restart`'s");
        s.apply_latched_sound();
        assert_eq!(s.cvar("snd_khz"), Some("22"));
    }

    #[test]
    fn a_registration_keeps_a_config_s_value_and_seta() {
        for (game, name, default) in [
            (Game::Cod2, "sc_enable", "1"),
            (Game::Cod4, "r_specular", "1"),
        ] {
            let mut s = Shell::of(game);
            s.execute(&format!("seta {name} 0; seta cg_thirdPersonRange 9"));
            match game {
                Game::Cod2 => s.use_cod2_cvars(),
                _ => s.register_cod4_options(),
            }
            let line = format!("seta {name} \"0\"\n");
            assert!(s.config_text().contains(&line), "{game:?}");
            s.execute(&format!("reset {name}"));
            assert_eq!(s.cvar(name), Some(default), "{game:?}: not the config's");
            if game == Game::Cod4 {
                assert_eq!(s.cvar("cg_thirdPersonRange"), Some("120"), "a cheat");
                assert!(!s.cvars["r_picmip"].is(LATCH), "CoD1's flag");
            }
        }
    }

    #[test]
    fn setfromcvar_exec_and_keys_in_key_order() {
        let mut s = Shell::new();
        s.execute("setfromcvar ui_name name; setfromcvar ui_x nosuchcvar");
        assert_eq!(s.cvar("ui_name"), Some("Unknown Soldier"));
        assert_eq!(s.cvar("ui_x"), Some(""));
        assert_eq!(
            s.execute("exec default_mp.cfg; vid_restart"),
            [
                Effect::Exec {
                    file: "default_mp.cfg".into(),
                    origin: Origin::Config
                },
                Effect::Then(Rest::new(" vid_restart", Origin::Console))
            ]
        );
        // Space (32) before letters, letters before named keys, mouse last.
        s.execute("bind MOUSE2 +forward; bind UPARROW +forward; bind SPACE +forward");
        assert_eq!(
            s.keys_bound_to("+FORWARD"),
            ["SPACE", "W", "UPARROW", "MOUSE2"]
        );
    }

    #[test]
    fn key_text_names_the_first_two_keys() {
        let mut loc = Localized::default();
        loc.parse_into(
            "key",
            "REFERENCE SPACE\nLANG_ENGLISH \"Space\"\nREFERENCE OR\nLANG_ENGLISH \"or\"\n",
            "english",
        );
        let mut s = Shell::new();
        assert_eq!(s.key_text("+gostand", &loc).as_deref(), Some("Space"));
        assert_eq!(s.key_text("toggleprone", &loc), None);
        s.execute("bind Z +gostand; bind X +gostand");
        assert_eq!(s.key_text("+gostand", &loc).as_deref(), Some("Space or X"));
    }

    /// Refused with retail's two lines, whoever sets it; `Shell::cvar` keeps the old value.
    #[test]
    fn a_cod4_dvar_takes_only_what_its_domain_holds() {
        let mut s = Shell::of(Game::Cod4);
        s.register_cod4_options();
        let refused = |lines: [&str; 2]| lines.map(|l| Effect::Print(l.into()));
        assert_eq!(
            s.execute("cg_gameMessageWidth 70"),
            refused([
                "'70' is not a valid value for dvar 'cg_gameMessageWidth'",
                "  Domain is any integer from 130 to 1664",
            ])
        );
        assert_eq!(
            s.execute("set cg_hudChatPosition 5 640.5"),
            refused([
                "'5 640.5' is not a valid value for dvar 'cg_hudChatPosition'",
                "  Domain is any 2D vector with components from 0 to 640",
            ])
        );
        assert_eq!(
            s.execute("cg_fov 95"),
            refused([
                "'95' is not a valid value for dvar 'cg_fov'",
                "  Domain is any number from 65 to 80",
            ])
        );
        let mut server = |value: &str, name: &str| {
            s.apply_systeminfo(&format!(r"\{name}\{value}"));
            s.cvar(name).unwrap().to_string()
        };
        for bad in ["0", "-1", "nan", "", "99999999999"] {
            assert_eq!(server(bad, "cg_gameBoldMessageWidth"), "390", "{bad:?}");
        }
        for bad in ["-1 5", "5 1e39", "1e999 5"] {
            assert_eq!(server(bad, "cg_hudVotePosition"), "5 220", "{bad:?}");
        }
        assert_eq!(server("1.1 2.5 0", "r_filmTweakLightTint"), "1.1 1.05 0.85");
        assert_eq!(server("1.99 .5", "r_filmTweakLightTint"), "1.99 0.5 0");
        assert_eq!(server("2", "r_fullbright"), "1", "a switch");
        assert_eq!(server("200.9", "cg_gameBoldMessageWidth"), "200");
        assert_eq!(server("nan 7.50 9", "cg_hudVotePosition"), "0 7.5");
    }

    #[test]
    fn cg_fov_is_cheat_protected() {
        let mut s = Shell::new();
        assert_eq!(
            s.execute("cg_fov 95"),
            [Effect::Print("cg_fov is cheat protected.".into())]
        );
        assert_eq!(s.cvar("cg_fov"), Some("80"));
        assert_eq!(
            s.execute("sv_cheats 1"),
            [Effect::Print("sv_cheats is read only.".into())]
        );
        s.apply_systeminfo(r"\sv_cheats\1");
        assert_eq!(s.execute("cg_fov 95"), [Effect::SaveConfig]);
        assert_eq!(s.cvar("cg_fov"), Some("95"));
        assert_eq!(s.apply_systeminfo(r"\sv_cheats\0"), [Effect::SaveConfig]);
        assert_eq!(s.cvar("cg_fov"), Some("80"), "sv_cheats 0 resets it");
        s.apply_systeminfo(r"\sv_cheats\1");
        s.execute("cg_fov 95");
        s.apply_systeminfo(r"\sv_pure\1");
        assert_eq!(s.cvar("cg_fov"), Some("80"), "no sv_cheats reads 0");
        s.set_rom("vc_vanilla", "1");
        assert_eq!(s.cvar("vc_vanilla"), Some("1"), "the client's own write");
    }

    /// `CVAR_INIT`: only the Mods menu's forced set and a systeminfo.
    #[test]
    fn fs_game_moves_only_by_force() {
        let mut s = Shell::new();
        assert_eq!(
            s.execute("set fs_game x"),
            [Effect::Print("fs_game is write protected.".into())]
        );
        assert!(s.force("fs_game", "uo").is_empty());
        assert_eq!(s.cvar("fs_game"), Some("uo"));
        s.apply_systeminfo(r"\fs_game\mymod");
        assert_eq!(s.cvar("fs_game"), Some("mymod"));
        s.apply_systeminfo(r"\sv_serverid\3");
        assert_eq!(s.cvar("fs_game"), Some("mymod"));
        assert!(!s.config_text().contains("fs_game"));
    }

    /// `CL_SystemInfoChanged`.
    #[test]
    fn the_systeminfo_forces_every_key() {
        let mut s = Shell::new();
        let out = s.apply_systeminfo(
            r"\cl_allowDownload\0\rate\5000\vc_vanilla\1\cg_fov\90\r_picmip\2\fs_game\mymod\sv_serverid\16",
        );
        assert_eq!(out, [Effect::Userinfo], "the config stays the player's");
        assert_eq!(s.cvar("cl_allowDownload"), Some("0"));
        assert_eq!(s.cvar("rate"), Some("5000"));
        assert_eq!(s.cvar("vc_vanilla"), Some("1"));
        assert_eq!(s.cvar("cg_fov"), Some("90"), "forced past the cheat check");
        assert_eq!(s.cvar("r_picmip"), Some("2"), "no latch");
        assert_eq!(s.cvar("fs_game"), Some("mymod"));
        assert_eq!(s.cvar("sv_serverid"), Some("16"));
        // A cvar the systeminfo made is not archived.
        assert!(!s.config_text().contains("sv_serverid"));
        // Keys already at their values change nothing; without `sv_cheats`
        // the forced `cg_fov` goes back to its default.
        assert!(s.apply_systeminfo(r"\sv_cheats\1\rate\5000").is_empty());
        assert_eq!(s.apply_systeminfo(r"\rate\5000"), [Effect::SaveConfig]);
        assert_eq!(s.cvar("cg_fov"), Some("80"));
    }

    /// `Dvar_GetInt`.
    #[test]
    fn an_enum_dvar_reads_as_its_index() {
        let mut s = Shell::new();
        s.set_enum_domain("r_mode", vec!["640x480".into(), "1920x1080".into()]);
        assert_eq!(s.int("r_mode"), -1);
        s.execute("set r_mode 1920x1080");
        assert_eq!(s.int("r_mode"), 1);
        assert_eq!(s.int("com_maxfps"), 0);
    }

    #[test]
    fn cl_language_waits_for_a_restart() {
        let mut s = Shell::new();
        assert_eq!(
            s.execute("seta cl_language 2"),
            [
                Effect::Print("cl_language will be changed upon restarting.".into()),
                Effect::SaveConfig
            ]
        );
        assert_eq!(s.cvar("cl_language"), Some("0"));
        assert!(s.config_text().contains("seta cl_language \"2\"\n"));
        assert!(s.execute("cl_language 2").is_empty());
        assert!(s.apply_latched());
        assert_eq!(s.cvar("cl_language"), Some("2"));
        assert!(!s.apply_latched());
        // Back to the live value with nothing pending is no change at all.
        assert!(s.execute("set cl_language 2").is_empty());
    }

    #[test]
    fn cod1_video_modes_wait_for_vid_restart() {
        let mut s = Shell::new();
        s.execute("r_mode 3");
        assert_eq!(s.cvar("r_mode"), Some("3"), "live until latched");
        s.latch_video_mode();
        s.execute("r_mode 5; r_fullscreen 1; r_customwidth 1280");
        assert_eq!(s.cvar("r_mode"), Some("3"));
        assert_eq!(s.cvar("r_fullscreen"), Some("0"));
        assert!(s.config_text().contains("seta r_mode \"5\"\n"));
        assert!(s.apply_latched_video());
        assert_eq!(s.cvar("r_mode"), Some("5"));
        assert_eq!(s.cvar("r_fullscreen"), Some("1"));
        assert_eq!(s.cvar("r_customwidth"), Some("1280"));
    }

    #[test]
    fn image_and_sound_quality_wait_for_their_restarts() {
        let mut s = Shell::new();
        s.execute("r_picmip 3; r_texturebits 16; mss_khz 11; r_textureMode GL_LINEAR");
        assert_eq!(s.cvar("r_picmip"), Some("0"));
        assert_eq!(s.cvar("r_texturebits"), Some("0"));
        assert_eq!(s.cvar("mss_khz"), Some("44"));
        // read every frame, never latched
        assert_eq!(s.cvar("r_textureMode"), Some("GL_LINEAR"));
        assert!(s.apply_latched_video());
        assert_eq!(s.cvar("r_picmip"), Some("3"));
        assert_eq!(s.cvar("r_texturebits"), Some("16"));
        assert_eq!(
            s.cvar("mss_khz"),
            Some("44"),
            "vid_restart leaves the sound alone"
        );
        assert!(s.apply_latched_sound());
        assert_eq!(s.cvar("mss_khz"), Some("11"));
    }

    #[test]
    fn set_recommended_puts_the_graphics_cvars_back() {
        let mut s = Shell::new();
        s.execute("r_gamma 2; cg_brass 0; sensitivity 9");
        assert!(!s.execute("setRecommended").contains(&Effect::SndRestart));
        assert_eq!(s.cvar("r_gamma"), Some("1.0"));
        assert_eq!(s.cvar("cg_brass"), Some("1"), "a column with no r_");
        assert_eq!(s.cvar("sensitivity"), Some("9"), "not a graphics cvar");
        s.execute("r_picmip 3; vid_restart");
        s.apply_latched_video();
        assert!(
            s.execute_as("setRecommended", Origin::Menu)
                .contains(&Effect::SndRestart),
            "a latched one waits for the restart it asks for"
        );
        s.apply_latched_video();
        assert_eq!(s.cvar("r_picmip"), Some("0"));
    }

    /// `Cmd_Exec_f` inserts the file into the buffer (cod11-console.md 10).
    #[test]
    fn exec_runs_its_file_before_the_rest() {
        let mut s = Shell::new();
        assert_eq!(
            s.execute("exec a.cfg; set x 2"),
            [
                Effect::Exec {
                    file: "a.cfg".into(),
                    origin: Origin::Config
                },
                Effect::Then(Rest::new(" set x 2", Origin::Console))
            ]
        );
        assert_eq!(s.cvar("x"), None);

        let mut read = |f: &str| match f {
            "outer.cfg" => Some(b"set x 1; exec inner.cfg; set y 1".to_vec()),
            "inner.cfg" => Some(b"set x 2; set y 2; set z 2".to_vec()),
            _ => None,
        };
        let out = s.exec_config("exec outer.cfg\nset z 3", &mut read);
        assert_eq!(
            (s.cvar("x"), s.cvar("y"), s.cvar("z")),
            (Some("2"), Some("1"), Some("3"))
        );
        assert_eq!(
            out,
            [
                Effect::Print("execing outer.cfg".into()),
                Effect::Print("execing inner.cfg".into())
            ]
        );
    }

    /// Files with no game in their name that only CoD1's client runs.
    const COD1_ONLY: [&str; 5] = [
        "hud/mod.rs",
        "hud/player.rs",
        "hud/uo.rs",
        "live_frame.rs",
        "online_frame.rs",
    ];

    /// The client's sources but its tests, probes and tools, lower case, each with the game
    /// whose alone it is; `shell.rs` without the tables themselves.
    fn client_sources() -> Vec<(Option<Game>, String)> {
        let src = std::path::Path::new(vcod_common::manifest_dir!()).join("src");
        let mut out = Vec::new();
        for path in vcod_common::testing::rust_files(&src) {
            let rel = path.strip_prefix(&src).unwrap().to_string_lossy();
            let rel = rel.replace('\\', "/");
            let test = ["tests.rs", "_live.rs"].iter().any(|e| rel.ends_with(e));
            if test || rel.contains("tests/") || rel.contains("tools/") || rel.contains("probe") {
                continue;
            }
            let mut text = std::fs::read_to_string(&path).unwrap();
            if let Some(at) = text.find("\n#[cfg(test)]\nmod tests {") {
                text.truncate(at);
            }
            if rel == "console/shell.rs" {
                for table in [
                    "WINVOICE_DVARS",
                    "COMMON_CVARS",
                    "MENU_CVARS",
                    "COD2_DVARS",
                    "BROWSER_FILTERS",
                    "UO_BROWSER_FILTERS",
                    "ENUM_DVARS",
                    "COD2_DOMAIN_DVARS",
                    "COD4_DOMAIN_DVARS",
                    "COD4_OPTION_DVARS",
                    "COD4_RECOMMENDED",
                    "NOT_READ",
                ] {
                    let start = text.find(&format!("\nconst {table}:")).unwrap();
                    let len = ["\n];\n", "\n};\n"]
                        .iter()
                        .filter_map(|end| text[start..].find(end))
                        .min()
                        .unwrap();
                    text.replace_range(start..start + len, "");
                }
            }
            let game = if rel.contains("cod2") {
                Some(Game::Cod2)
            } else if rel.contains("cod4") {
                Some(Game::Cod4)
            } else {
                COD1_ONLY.contains(&rel.as_str()).then_some(Game::Cod1)
            };
            out.push((game, text.to_ascii_lowercase()));
        }
        out
    }

    #[test]
    fn a_games_code_reads_each_cvar_its_tables_register() {
        fn names(table: &[(&'static str, &str, u32)]) -> Vec<&'static str> {
            table.iter().map(|row| row.0).collect()
        }
        let shared = [names(COMMON_CVARS), names(MENU_CVARS)].concat();
        let filters = [names(BROWSER_FILTERS), names(UO_BROWSER_FILTERS)].concat();
        let held = |table: &[(&'static str, &str, u32, Domain)]| -> Vec<&str> {
            table.iter().map(|row| row.0).collect()
        };
        let games = [
            (Game::Cod1, [shared.clone(), filters.clone()].concat()),
            (
                Game::Cod2,
                [
                    shared.clone(),
                    names(COD2_DVARS),
                    held(COD2_DOMAIN_DVARS),
                    filters,
                ]
                .concat(),
            ),
            (
                Game::Cod4,
                [shared, held(COD4_DOMAIN_DVARS), names(COD4_OPTION_DVARS)].concat(),
            ),
        ];
        let sources = client_sources();
        let mut wrong = Vec::new();
        for (game, registered) in &games {
            for name in registered {
                let quoted = format!("\"{}\"", name.to_ascii_lowercase());
                let read = sources
                    .iter()
                    .any(|(of, text)| of.is_none_or(|g| g == *game) && text.contains(&quoted));
                let listed = NOT_READ
                    .iter()
                    .any(|(of, n, _)| n == name && of.contains(game));
                if read && listed {
                    wrong.push(format!(
                        "{game:?}: {name} is read, so drop it from NOT_READ"
                    ));
                } else if !read && !listed && *name != "ui_playerProfileAlreadyChosen" {
                    // that one is for the stock menus
                    wrong.push(format!(
                        "{game:?}: {name} is read by nothing: wire it or list it"
                    ));
                }
            }
        }
        for (of, name, _) in NOT_READ {
            for game in *of {
                if !games.iter().any(|(g, r)| g == game && r.contains(name)) {
                    wrong.push(format!("{game:?}: {name} is in NOT_READ and in no table"));
                }
            }
        }
        wrong.dedup();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));

        for (game, noted) in [(Game::Cod1, false), (Game::Cod4, true)] {
            let list = format!("{:?}", Shell::of(game).execute("cvarlist cg_shadows"));
            assert!(list.contains("cg_shadows"), "{game:?}: {list}");
            let note = "(no effect in vcod: only CoD1 draws the blob shadow)";
            assert_eq!(list.contains(note), noted, "{game:?}: {list}");
        }
    }

    mod uo {
        use super::*;

        #[test]
        fn a_first_start_takes_uos_stock_keys() {
            let main = vcod_common::testing::stock_fs();
            let (Some(main), Some(uo)) = (main, vcod_common::testing::uo_fs()) else {
                return;
            };
            takes_the_stock_keys(&main, false, &["MOUSE2", "ALT"]);
            takes_the_stock_keys(&uo, true, &["MOUSE2"]);
        }
    }
}
