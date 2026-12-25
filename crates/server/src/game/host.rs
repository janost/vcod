//! The CoD side of `vcod_gsc::Host`: builtin dispatch and entity field
//! routing. A field read or write is routed through the retail field
//! tables: engine-backed goes to the entity's typed slot, client-tagged
//! goes to the entity's own `client` store when it has one and errors
//! otherwise, everything else goes to the entity's own struct in the VM
//! heap.

use crate::configstrings::{Allocators, CsRange};
use crate::game::builtins;
use crate::game::builtins::set::BuiltinSet;
use crate::game::entity::{FIRST_HUD_ELEM, ObjectTable, ThinkFn};
use crate::game::fields::{self, FieldType, Route};
use crate::game::profile::WeaponNumbering;
use crate::game::slot::ClientSlot;
use crate::server::MAX_CLIENTS;
use std::collections::HashMap;
use std::rc::Rc;
use vcod_common::collision::{ModelSurf, ModelTri};
use vcod_common::net::msg::{MAX_OBJECTIVES, Objective};
use vcod_common::net::protocol::CsLayout;
use vcod_common::pmove::weapon::NUM_AMMO;
use vcod_gsc::{Atom, Cx, EntId, ErrorKind, Host, Target, Value};

/// `G_ExplodeMissile`'s concussion entity's life past the blast (`.rodata`
/// 0x75b48, 500.0).
const CONCUSSIVE_LIFE_MS: i32 = 500;
/// `ENTITYNUM_NONE`, the entity number an unattached objective record and an
/// unowned HUD element both carry.
pub const ENTITYNUM_NONE: i32 = vcod_common::net::protocol::ENTITYNUM_NONE as i32;
/// `G_Trigger`'s queue: 0x100 entries of 12 bytes on all three patches
/// (1.1d `level+0x1dec`, 1.5b `+0x2210`, UO `+0x2260`).
pub const TRIGGER_QUEUE_LEN: usize = 0x100;

/// A cleared level objective record: what `objective_add` starts from and
/// what `objective_delete` leaves.
pub fn empty_objective() -> Objective {
    Objective {
        ent_num: ENTITYNUM_NONE,
        ..Objective::default()
    }
}

/// Whether a level keeps [`GameHost::script_log`]. On for tests and the
/// in-process servers; `vcod-server` turns it off, as nothing there reads it.
pub static KEEP_SCRIPT_LOG: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

/// The builtins `GameHost` answers itself: the env and io names, which have
/// no family module of their own. `builtins::set::implementations` lists
/// them with the families.
pub const INLINE: &[(&str, builtins::Builtin)] = &[
    ("setcullfog", set_cull_fog),
    ("setexpfog", set_exp_fog),
    ("ambientplay", ambient_play),
    ("println", print_line),
    ("logprint", log_print),
    ("iprintln", builtins::io::iprint_line),
    ("announcement", announcement),
    ("clientannouncement", client_announcement),
];

fn set_cull_fog(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let slot = host.allocators.layout().fog;
    builtins::env::set_cull_fog(&mut host.configstrings, slot, cx, args)
}

fn set_exp_fog(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let slot = host.allocators.layout().fog;
    builtins::env::set_exp_fog(&mut host.configstrings, slot, cx, args)
}

fn ambient_play(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let slot = host.profile.spawn.ambient_slot;
    builtins::env::ambient_play(&mut host.configstrings, slot, host.level_time_ms, cx, args)
}

fn print_line(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    builtins::io::print_line(host, cx, args)
}

/// `logPrint`: the joined text to `games_mp.log` as given
/// (`GScr_LogPrint`, CoD1 1.1 game.mp, CoD2 1.3), and to the script log.
fn log_print(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    host.log_printf(builtins::io::render(cx, args));
    builtins::io::print_line(host, cx, args)
}

fn announcement(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    builtins::io::announcement(host, cx, None, args)
}

fn client_announcement(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let (who, rest) = args.split_first().ok_or(ErrorKind::BadType(
        "clientAnnouncement needs a player and a message",
    ))?;
    let Value::Entity(id) = *who else {
        return Err(ErrorKind::BadType("not an entity"));
    };
    builtins::io::announcement(host, cx, Some(Target::Entity(id)), rest)
}

/// One client lifecycle step the netcode raised, by client slot. `Connect`
/// and `Begin` are two events on purpose: `Callback_PlayerConnect` blocks on
/// `waittill("begin")` as its second statement, so the thread has to be
/// running and parked on that wait before the notify goes out.
pub enum ClientEvent {
    /// The client was admitted a slot; allocates its entity, fills `.name`
    /// in from the userinfo the netcode already sanitized, and runs
    /// `CodeCallback_PlayerConnect` on it. The name travels with the event
    /// because the callback reads it (`dm.gsc`'s `logPrint("J;" + ... +
    /// self.name)`), and the object table has nowhere else to get it.
    Connect { slot: usize, name: String },
    /// `ClientBegin`, raised when the client enters the world; notifies
    /// the parked callback.
    Begin(usize),
    /// The client is gone; runs `CodeCallback_PlayerDisconnect` and frees
    /// the entity.
    Disconnect(usize),
}

/// What CoD2's damage and killed callbacks take past 1.1's arguments
/// (cod2-gsc-diff.md 4.1): a hit's
/// `timeOffset` ([`crate::game::cod2::time_offset`] for a bullet, 0 for
/// every other `G_Damage` caller) and the death anim's length
/// `BG_AnimScriptEvent` returns. Both 0 until a hit sets them. CoD4's
/// level fills the same pair (`Cod4HostState::callback`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cod2CallbackArgs {
    pub time_offset: i32,
    pub death_anim_duration: i32,
}

/// A builtin's error on a host without the game state it needs: shared
/// code reaches a game's state through `GameHost::as_cod2` and kin.
pub fn wrong_game(builtin: &str) -> ErrorKind {
    ErrorKind::Custom(format!("{builtin}: not on this game's host"))
}

/// The game's own host state, one arm per game: CoD1 keeps all of its in
/// the shared [`GameHost`] fields.
pub enum HostExt {
    Cod1,
    Cod2(Box<Cod2HostState>),
    Cod4(Box<crate::game::cod4::Cod4HostState>),
}

impl HostExt {
    /// The arm `profile`'s game runs, fresh.
    pub fn of(profile: &crate::game::profile::HostProfile) -> Self {
        match profile.game {
            vcod_common::game::Game::Cod2 => HostExt::Cod2(Box::default()),
            vcod_common::game::Game::Cod4 => HostExt::Cod4(Box::default()),
            vcod_common::game::Game::Cod1 => HostExt::Cod1,
        }
    }

    /// The game whose state this arm holds.
    pub fn game(&self) -> vcod_common::game::Game {
        match self {
            HostExt::Cod1 => vcod_common::game::Game::Cod1,
            HostExt::Cod2(_) => vcod_common::game::Game::Cod2,
            HostExt::Cod4(_) => vcod_common::game::Game::Cod4,
        }
    }
}

/// What CoD2's game module keeps on the host that CoD1's has no field
/// for ([`GameHost::cod2`]).
pub struct Cod2HostState {
    /// CoD2's weapons in registration order, index 1 first
    /// (`builtins::cod2::register_weapon`).
    pub weapons: Vec<String>,
    /// Each of `weapons`' `offhandClass` (weaponDef+0x84): 0 none, 1 frag,
    /// 2 smoke (`vcod_cod2::weapon::OFFHAND_CLASSES`). A grenade's give
    /// makes it the offhand rather than a slot's.
    pub offhands: Vec<i32>,
    /// CoD2's `script_struct` blocks in lump order, for the load to turn
    /// into `level.struct` entries once the spawn pass is done, each block's
    /// keys in lump order.
    pub script_structs: Vec<Vec<(String, String)>>,
    /// The two arguments CoD2's damage and killed callbacks add
    /// ([`GameHost::callback_args`]), as the hit being delivered sets them.
    pub callback: Cod2CallbackArgs,
    /// CoD2's per-client state the game module keeps beside the shared
    /// tables, by slot (`crate::game::cod2`).
    pub clients: Vec<crate::game::cod2::Cod2ClientState>,
    /// The CoD2 game's `rand()`, the same stream as `Combat::rand`.
    pub rand: std::rc::Rc<crate::game::cod2_combat::GameRand>,
    /// The seed `G_InitGame` gave `srand`, which `Rand_Init` gives
    /// `holdrand` too (cod2-combat.md 2.6.1); `None` before a seeded level.
    pub game_seed: Option<u32>,
    /// Test-facing: per client slot, the death anims (`legsAnim` without
    /// the toggle) its kills take in turn over the drawn one, the draw
    /// still made: a gate replays retail's clock-seeded picks with it.
    pub death_pins: Vec<std::collections::VecDeque<i32>>,
    /// Test-facing: the `crandom()` values a CoD2 weapon drop takes in
    /// turn over the drawn ones (its climb, then its spin's roll, yaw and
    /// pitch), the draw still made: a gate replays retail's clock-seeded
    /// draws, read off the item in flight, with it.
    pub drop_pins: std::collections::VecDeque<f64>,
    /// CoD2 weapons dropped from a tag, waiting for the dropper's pose
    /// (`game::cod2_items::TagDrop`).
    pub tag_drops: Vec<crate::game::cod2_items::TagDrop>,
    /// The weapon files the registrations read, which the next level over
    /// the same paks takes ([`WeaponFiles`]).
    pub weapon_files: WeaponFiles,
    /// `g_fHitLocDamageMult[0]`, the `none` row of `info/mp_lochit_dmgtable`
    /// the level loaded (1 without one): the `radiusDamage` builtin's
    /// multiplier.
    pub hitloc_none: f32,
    /// The world's clip map and static models the level's blast traces
    /// clip, for the builtin's walk (`game::cod2_blast::passed`).
    pub blockers: crate::game::cod2_blast::Blockers,
}

/// The weapon files CoD2's registrations (`precacheItem` and kin) read and
/// parsed, by the name the script gave, kept across levels over one
/// search path (`Carry::weapon_files`): a restart registers the same list,
/// so it takes them instead of reading and parsing each file twice again,
/// and touches the file, so its iwd is referenced as a read's would be
/// (cod4-server-frame.md 9.7.2).
#[derive(Clone, Default)]
pub struct WeaponFiles {
    fs: std::rc::Weak<vcod_common::pk3::Pk3Fs>,
    files: HashMap<String, Rc<WeaponFile>>,
}

/// One weapon file: its def and its keys.
pub struct WeaponFile {
    pub def: vcod_common::weapon::WeaponDef,
    pub keys: vcod_common::xmodel::WeaponKeys,
    /// CoD2's own parse of it, which `Combat::sync_weapons` reads: made
    /// on the first level's read, taken by a later one's.
    pub cod2_def: std::cell::OnceCell<Rc<vcod_cod2::weapon::WeaponDef>>,
}

impl WeaponFiles {
    /// `name`'s file off `fs`, parsed once per search path by `parse`;
    /// `None` where `parse` fails, which is tried again next time.
    pub fn get(
        &mut self,
        fs: &Rc<vcod_common::pk3::Pk3Fs>,
        name: &str,
        parse: impl FnOnce() -> Option<WeaponFile>,
    ) -> Option<Rc<WeaponFile>> {
        if !std::ptr::eq(self.fs.as_ptr(), Rc::as_ptr(fs)) {
            *self = WeaponFiles {
                fs: Rc::downgrade(fs),
                files: HashMap::new(),
            };
        }
        if let Some(f) = self.files.get(name) {
            fs.touch(&format!("weapons/mp/{name}"));
            return Some(f.clone());
        }
        let f = Rc::new(parse()?);
        self.files.insert(name.to_string(), f.clone());
        Some(f)
    }

    /// `name`'s file as a registration last took it.
    pub fn file(&self, name: &str) -> Option<&Rc<WeaponFile>> {
        self.files.get(name)
    }
}

impl Default for Cod2HostState {
    fn default() -> Self {
        Cod2HostState {
            weapons: Vec::new(),
            offhands: Vec::new(),
            script_structs: Vec::new(),
            callback: Cod2CallbackArgs::default(),
            clients: vec![Default::default(); MAX_CLIENTS],
            rand: Default::default(),
            game_seed: None,
            death_pins: Vec::new(),
            drop_pins: Default::default(),
            tag_drops: Vec::new(),
            weapon_files: WeaponFiles::default(),
            hitloc_none: 1.0,
            blockers: Default::default(),
        }
    }
}

/// The `r.maxs[2]` `player_die` writes between its unlink and link (1.1d
/// 0x49d6d, 1.5b 0x470d5, UO 0x4fd0b; cod11-gsc-object-model.md 22.3).
pub const PLAYER_DIE_HEIGHT: f32 = 30.0;

/// One `self spawn(origin, angles)` the script performed, by client slot.
/// The other direction from `ClientEvent`, and queued for the same reason:
/// the client's sim lives in `Server`, which a builtin cannot reach.
pub struct SpawnRequest {
    pub slot: usize,
    pub origin: [f32; 3],
    pub yaw_deg: f32,
    /// The whole `angles`: CoD2's `ClientSpawn` (lnxded 0x80f910e) sets
    /// the view to them (`SetClientViewAngle`, 0x80f940e).
    pub angles: [f32; 3],
    pub mode: SpawnMode,
}

/// `SV_AddTestClient`'s state (cod_lnxded 0x808753c). `counter` is the
/// process-wide `bot%d` number, also the bot address's port, and `svs_time_ms`
/// the network clock `Server` mirrors in before the script runs; `udp_slots`
/// the slots a UDP client ever connected into (a bit each, CoD1 only);
/// `added` are the slots the builtin connected, with each one's port and
/// name, for `Server` to give a `Client`.
#[derive(Default)]
pub struct TestClients {
    pub counter: u32,
    pub svs_time_ms: i32,
    pub udp_slots: u64,
    pub added: Vec<(usize, u16, String)>,
}

/// Which movement path `self spawn(origin, angles)` puts a client on, read
/// off its `sessionstate` (map-cycle doc, 6.1: the four legal strings and
/// the word they map onto). `dead` spawns as a spectator: nothing simulates
/// it either, and a death does not go through this builtin.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpawnMode {
    Player,
    Spectator,
    Intermission,
}

/// One edge a weapon builtin made in a client's playerstate, queued for the
/// same reason `SpawnRequest` is: the sim lives in `Server`, out of a
/// builtin's reach. `ps.weapons`, `ps.weaponslots` and the viewmodel are not
/// here; those are state the host owns and `Server` mirrors every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponOp {
    SetClip {
        clip_index: usize,
        rounds: i16,
    },
    SetAmmo {
        ammo_index: usize,
        rounds: i16,
    },
    /// `takeAllWeapons`, whose host half (clearing `HostClient::weapons`) reaches
    /// the sim through the frame mirror; this is the playerstate half, the
    /// ammo and clip arrays emptied.
    TakeAll,
    /// `setSpawnWeapon`: `ps.weapon` set outright, with the machine reset to
    /// ready, which is what a spawn hands a player (object model doc,
    /// section 20).
    SetCurrent(u8),
}

/// A client's `ps.ammo` and `ps.ammoclip` as the host last knew them: copied
/// from the sim once a tick before the touch pass, and moved by every
/// [`GameHost::weapon_op`] in between, so a pickup and a `dropItem` in the
/// same tick read each other's writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmmoArrays {
    pub ammo: [i16; NUM_AMMO],
    pub clip: [i16; NUM_AMMO],
}

impl Default for AmmoArrays {
    fn default() -> Self {
        AmmoArrays {
            ammo: [0; NUM_AMMO],
            clip: [0; NUM_AMMO],
        }
    }
}

impl AmmoArrays {
    pub fn apply(&mut self, op: WeaponOp) {
        match op {
            WeaponOp::SetClip { clip_index, rounds } => {
                if let Some(c) = self.clip.get_mut(clip_index) {
                    *c = rounds;
                }
            }
            WeaponOp::SetAmmo { ammo_index, rounds } => {
                if let Some(a) = self.ammo.get_mut(ammo_index) {
                    *a = rounds;
                }
            }
            WeaponOp::TakeAll => *self = AmmoArrays::default(),
            WeaponOp::SetCurrent(_) => {}
        }
    }
}

/// A client's health as the script sees it: `self.health`, `self.maxhealth`
/// and whether `finishPlayerDamage` has killed it since its last spawn. The
/// host is the owner; `Server` mirrors it into the sim every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vitals {
    pub health: i32,
    pub max_health: i32,
    pub dead: bool,
    /// `ent->takedamage` (`+0x171`), what a blast's victim walk tests
    /// (combat doc, 14.5): `ClientEndFrame` rewrites it from `sessionstate`
    /// every frame, set while playing and clear otherwise, and `player_die`
    /// sets it, so a death leaves the client a candidate until its own end
    /// frame.
    pub takedamage: bool,
}

impl Default for Vitals {
    /// A connecting client: retail's `gclient_t` is zeroed, and the lone
    /// spectator capture reads `stats[2]` 0 until the gametype's spawn
    /// writes `self.maxhealth` (docs/protocol-1.1.md, "Block 1").
    fn default() -> Self {
        Vitals {
            health: 0,
            max_health: 0,
            dead: false,
            takedamage: false,
        }
    }
}

/// One thing script did to a client that its sim has to act on, queued for
/// the same reason `WeaponOp` is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SimOp {
    Damaged {
        damage: i32,
        point: [f32; 3],
        /// The damage direction, normalised; all zero when the callback was
        /// handed none.
        dir: [f32; 3],
        knockback: bool,
        attacker: Option<usize>,
        /// `player_die`'s dead yaw for `stats[1]`, read on a fatal one
        /// (`builtins::combat::dead_yaw`).
        dead_yaw: i32,
        fatal: bool,
    },
    /// One event for the client's own playerstate ring, which the sim owns:
    /// `G_PlaySoundAlias`'s `ent->client` branch
    /// (docs/research/cod11-sound-system.md, section 9).
    Event { event: i32, parm: i32 },
    /// A player's `setOrigin`, the unit lift already applied.
    SetOrigin { origin: [f32; 3] },
    /// A player's `setPlayerAngles`: `SetClientViewAngle` on the sim.
    SetViewAngles { angles: [f32; 3] },
    /// A gun's `useBy` with the player: `turret_use`'s player half
    /// (`crate::game::turret::mount_sim`), its record half already run.
    Mount {
        turret: u32,
        stance: crate::game::turret::TurretStance,
        view: [f32; 3],
    },
    /// `disableWeapon` (true) and `enableWeapon` (false) of 1.5, UO and CoD2.
    WeaponDisabled(bool),
    /// UO's `viewKick(force, origin)`: damage feedback with no damage.
    ViewKick { force: i32, from: [f32; 3] },
    /// UO's `Scr_Vehicle_Pain` on the driver: feedback for `damage` with
    /// no damage, from `from` (`None`: no direction).
    VehiclePain { damage: i32, from: Option<[f32; 3]> },
    /// CoD2's `shellShock` on a player with health: the `shellshock` anim
    /// event.
    ShellshockAnim,
}

/// `linkTo` and `unlink` on a client, queued the way `SimOp` is: the link
/// pins the client's playerstate, which lives on the sim. The offset is the
/// gap the client already stood at when it linked, which is what retail's
/// `G_SetFixedLink` mode-2 arm re-applies every frame
/// (docs/research/cod11-gsc-object-model.md, 23.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkOp {
    Link { parent: EntId, offset: [f32; 3] },
    Unlink,
}

/// `level+0x29f0`'s three readings (docs/research/cod11-map-cycle.md
/// section 1). The latch is per-level: `G_InitGame` zeroes `level`, so a
/// restart clears it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LevelLatch {
    #[default]
    None,
    MapRestart,
    ExitLevel,
}

/// A test's stand-in for an item landing's random lift: level time and the
/// sweep's end in, the lift out.
pub type ItemLift = Box<dyn FnMut(i32, [f32; 3]) -> f32>;

/// What UO's `G_Damage` tells a damaged entity besides the charge and the
/// attacker (game.mp.uo 0x4fedb): the inflictor, the means of death, the
/// direction (normalized) and the point.
pub struct EntityHit {
    pub inflictor: EntId,
    pub mod_: String,
    pub dir: [f32; 3],
    pub point: [f32; 3],
}

impl EntityHit {
    /// UO's six `"damage"` arguments, as `waittill("damage", dmg, who, dir,
    /// point, mod, inflictor)` binds them.
    pub fn uo_args(&self, cx: &mut Cx, damage: i32, attacker: EntId) -> Vec<Value> {
        let len = self.dir.iter().map(|v| v * v).sum::<f32>().sqrt();
        let dir = if len > 0.0 {
            self.dir.map(|v| v / len)
        } else {
            self.dir
        };
        vec![
            Value::Int(damage),
            Value::Entity(attacker),
            Value::Vector(dir),
            Value::Vector(self.point),
            Value::String(cx.intern_exact(&self.mod_)),
            Value::Entity(self.inflictor),
        ]
    }
}

/// Each in-use `script_model` and its `.model` text, in entity order
/// ([`GameHost::placed_script_models`]' walk).
type ScriptModels = std::sync::Arc<[(EntId, String)]>;

/// `getEntArray(text, key)`'s matches for a key routed to an engine slot,
/// by slot and text, in entity order. A slot changes only through a mutable
/// reach into its entity, which moves `ObjectTable::edits` or, for a write
/// to that slot alone, its `ObjectTable::slot_edits`; an answer holds while
/// both read what it was built on. A spawn wave's 500 calls walk the table
/// once per edit instead of once each (cod4-server-frame.md 9.1).
#[derive(Default)]
pub(crate) struct EntArrays {
    edits: u64,
    profile: usize,
    answers: Vec<EntArray>,
}

/// One kept `getEntArray` answer.
struct EntArray {
    slot: usize,
    text: Box<str>,
    /// `ObjectTable::slot_edits` of `slot` as the answer last matched it.
    at: u64,
    ids: Rc<[EntId]>,
}

impl EntArrays {
    /// The answer for `slot` and `text` built at `edits` and `slot_edits`
    /// under `profile`.
    pub(crate) fn get(
        &mut self,
        (edits, slot_edits): (u64, u64),
        profile: usize,
        slot: usize,
        text: &str,
    ) -> Option<Rc<[EntId]>> {
        if (self.edits, self.profile) != (edits, profile) {
            self.edits = edits;
            self.profile = profile;
            self.answers.clear();
            return None;
        }
        let i = self
            .answers
            .iter()
            .position(|a| a.slot == slot && &*a.text == text)?;
        if self.answers[i].at != slot_edits {
            self.answers.swap_remove(i);
            return None;
        }
        Some(self.answers[i].ids.clone())
    }

    /// Whether an answer over `slot` is kept.
    pub(crate) fn watches(&self, slot: usize) -> bool {
        self.answers.iter().any(|a| a.slot == slot)
    }

    /// A write to `ent`'s `slot` that read `old` before and `new` after, at
    /// `edits` and the slot's edits `before` and `after` it: each answer over
    /// the slot current before it takes `ent` in or out as its text is `new`
    /// or `old`, and is restamped; any other goes.
    pub(crate) fn wrote(
        &mut self,
        cx: &Cx,
        ent: EntId,
        slot: usize,
        [old, new]: [Value; 2],
        (edits, before, after): (u64, u64, u64),
    ) {
        if self.edits != edits {
            return;
        }
        let is = |v: Value, text: &str| matches!(v, Value::String(a) if cx.resolve(a) == text);
        self.answers.retain_mut(|a| {
            if a.slot != slot {
                return true;
            }
            if a.at != before {
                return false;
            }
            a.at = after;
            let (was, now) = (is(old, &a.text), is(new, &a.text));
            if was != now {
                let mut v = a.ids.to_vec();
                match (v.binary_search_by_key(&ent.0, |id| id.0), now) {
                    (Err(i), true) => v.insert(i, ent),
                    (Ok(i), false) => {
                        v.remove(i);
                    }
                    _ => {}
                }
                a.ids = v.into();
            }
            true
        });
    }

    /// Keeps an answer [`Self::get`] missed, at the slot edits it read.
    pub(crate) fn put(&mut self, slot: usize, text: &str, slot_edits: u64, ids: Rc<[EntId]>) {
        self.answers.push(EntArray {
            slot,
            text: text.into(),
            at: slot_edits,
            ids,
        });
    }
}

/// The routes and builtins `profile`'s tables give each atom's folded
/// name, worked out on first use: the table lookups hash the name's text,
/// which was a seventh of the spawn wave's script time
/// (cod4-server-frame.md 9.7). Keyed on the interner
/// ([`Cx::interner_id`]) and the profile; either changing empties it.
#[derive(Default)]
struct AtomMemo {
    interner: u64,
    profile: usize,
    entity: Vec<Option<Route>>,
    hud: Vec<Option<Route>>,
    builtins: Vec<Option<Option<builtins::Builtin>>>,
    plain: Vec<Option<bool>>,
    /// [`AtomMemo::read`]'s answers, an entity's and a hudelem's.
    reads: Vec<Option<(Except, Route)>>,
    hud_reads: Vec<Option<(Except, Route)>>,
}

/// The names `GameHost::get_field` answers ahead of the field's route, for
/// some entity or game.
const PLAIN_EXCEPT: &[&str] = &[
    "angles",
    "health",
    "maxhealth",
    "maxspeed",
    "sessionsquad",
    "statusicon",
    "headicon",
    "headiconteam",
    "origin",
    "color",
    "glowcolor",
    "alpha",
    "glowalpha",
];

/// A field name's place in [`PLAIN_EXCEPT`], `None` for a plain one.
type Except = Option<u8>;

/// `origin`'s [`Except`].
const ORIGIN: Except = Some(8);
const _: () = assert!(matches!(PLAIN_EXCEPT[8].as_bytes(), b"origin"));

impl AtomMemo {
    fn check(&mut self, profile: &'static crate::game::profile::HostProfile, cx: &Cx) {
        let p = profile as *const _ as usize;
        if self.interner != cx.interner_id() || self.profile != p {
            *self = AtomMemo {
                interner: cx.interner_id(),
                profile: p,
                ..AtomMemo::default()
            };
        }
    }

    /// `route_hud` (a hudelem's field) or `route_entity` of `field`.
    fn route(
        &mut self,
        profile: &'static crate::game::profile::HostProfile,
        cx: &Cx,
        field: Atom,
        hud: bool,
    ) -> Route {
        self.check(profile, cx);
        let (cache, f) = if hud {
            (&mut self.hud, profile.route_hud)
        } else {
            (&mut self.entity, profile.route_entity)
        };
        let i = field.0 as usize;
        if cache.len() <= i {
            cache.resize(i + 1, None);
        }
        *cache[i].get_or_insert_with(|| f(cx.resolve_folded(field)))
    }

    /// [`Self::plain`] and [`Self::route`] together, what a read asks: the
    /// name's place in [`PLAIN_EXCEPT`] and its route.
    fn read(
        &mut self,
        profile: &'static crate::game::profile::HostProfile,
        cx: &Cx,
        field: Atom,
        hud: bool,
    ) -> (Except, Route) {
        self.check(profile, cx);
        let (cache, f) = if hud {
            (&mut self.hud_reads, profile.route_hud)
        } else {
            (&mut self.reads, profile.route_entity)
        };
        let i = field.0 as usize;
        if cache.len() <= i {
            cache.resize(i + 1, None);
        }
        *cache[i].get_or_insert_with(|| {
            let name = cx.resolve_folded(field);
            let except = PLAIN_EXCEPT.iter().position(|n| *n == name);
            (except.map(|i| i as u8), f(name))
        })
    }

    /// Whether `field` is outside [`PLAIN_EXCEPT`], so a read takes its
    /// route alone.
    fn plain(
        &mut self,
        profile: &'static crate::game::profile::HostProfile,
        cx: &Cx,
        field: Atom,
    ) -> bool {
        self.check(profile, cx);
        let i = field.0 as usize;
        if self.plain.len() <= i {
            self.plain.resize(i + 1, None);
        }
        *self.plain[i].get_or_insert_with(|| !PLAIN_EXCEPT.contains(&cx.resolve_folded(field)))
    }

    /// The handler `profile`'s builtin set gives `name`, matched under its
    /// folded spelling (`setCullFog` as `setcullfog`).
    fn builtin(
        &mut self,
        profile: &'static crate::game::profile::HostProfile,
        cx: &Cx,
        name: Atom,
    ) -> Option<builtins::Builtin> {
        self.check(profile, cx);
        let i = name.0 as usize;
        if self.builtins.len() <= i {
            self.builtins.resize(i + 1, None);
        }
        *self.builtins[i].get_or_insert_with(|| (profile.builtins)().get(cx.resolve_folded(name)))
    }
}

/// What the scripts did to a player that ends with his life: `ClientSpawn`'s
/// memset takes all of it on every game, so a spawn replaces it whole.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClientLife {
    /// `ps.shellshockIndex`, `shellshockTime` and `shellshockDuration`, as
    /// `shellShock` wrote them. Mirrored into the sim like `viewmodel`.
    pub shellshock: [i32; 3],
    /// The level time `pingPlayer`'s compass flash stays until (1.1
    /// `client+0x2268`, CoD2 +0x283c, CoD4 +0x3108).
    pub ping_until: i32,
    /// `freezeControls` on CoD2 (`gclient+0x27b4`) and CoD4 (+0x3080).
    pub frozen: bool,
}

/// One client slot's share of the `gclient_t` the script and the engine
/// both read: what the builtins write and what `Server` mirrors in. A
/// connect rebuilds it from [`HostClient::default`] (`HostClient::reconnect`).
#[derive(Clone)]
pub struct HostClient {
    /// The client's weapons. `giveWeapon` and `setSpawnWeapon` write them,
    /// `spawn` clears them, and `Server` copies them into the sim every
    /// frame: the same re-read-it-each-frame arrangement the configstring
    /// table has, because a thread past a `wait` can still change them.
    pub weapons: crate::weapons::PlayerWeapons,
    /// The viewmodel, as the model configstring index retail's
    /// `setViewmodel` stores on the `gclient_t` (object model doc, section
    /// 20). Mirrored into the sim every frame the way `weapons` is.
    pub viewmodel: i32,
    /// What a spawn ends.
    pub life: ClientLife,
    /// The ammo arrays ([`AmmoArrays`]).
    pub ammo: AmmoArrays,
    /// Health, authoritative here: the `health` and `maxhealth` accessors on
    /// a client entity read and write it, and `Server` mirrors it into the
    /// sim every frame.
    pub vitals: Vitals,
    /// The slot as `Server` last mirrored it, for the scoreboard and
    /// `player_die`'s follower walk, which run inside the VM.
    pub roster: Option<crate::game::scoreboard::RosterSlot>,
    /// The userinfo name, mirrored with `roster`: what `G_Say` reads
    /// (`gclient+0x21b4`), which follows a rename where the entity's `.name`
    /// does not.
    pub name: String,
    /// Where the client's commands come from, which each engine writes ahead
    /// of them: the key of [`crate::game::script::CLIENT_STRING_BUDGET`].
    /// `None` for a client no engine holds (a test's).
    pub addr: Option<std::net::IpAddr>,
    /// The last usercmd's buttons, mirrored in by `Server` before the frame,
    /// for `useButtonPressed`.
    pub buttons: u8,
    /// The last usercmd, mirrored in beside `buttons`: what the `spawn`
    /// builtin's think runs on 1.5 and UO.
    pub last_cmd: vcod_common::net::msg::UserCmd,
    /// 1.5's `allowSpectateTeam` mask (`gclient+0x2174`): bit `1 << team`
    /// refuses a follow of that team, `1 << 4` free flight. Session state:
    /// a spawn keeps it. `Server` reads it for the spectator rules.
    pub no_spectate: u8,
    /// The wire `ps.pm_type`, mirrored in by `Server::replay_moves` with the
    /// origin the touch pass tests. `G_TouchTriggers` gates on it
    /// (`docs/research/cod11-gsc-object-model.md`, 8.2).
    pub pm_type: i32,
    /// `ps.on_ground`, mirrored in beside `pm_type`, for `isOnGround`
    /// (`docs/research/cod11-gsc-object-model.md`, 23.5).
    pub on_ground: bool,
    /// The stance (`pm_flags` prone and ducked), mirrored beside
    /// `on_ground`, for UO's `getStance`.
    pub stance: vcod_common::pmove::Stance,
    /// The prone cone, mirrored beside `stance` and set by `spawn`: what
    /// `setPlayerAngles` holds the entity's `angles` in.
    pub prone_cone: Option<vcod_common::pmove::ProneCone>,
    /// The eye, `[pitch, yaw]` aim and `rifleBullet` weapon flag as the tick
    /// left them, for the aim trace `Cod1Module::run_frame_cod1` runs after
    /// the script frame.
    pub aim: ([f32; 3], [f32; 2], bool),
    /// What the last aim trace entered, for `isLookingAt`
    /// (`docs/research/cod11-gsc-object-model.md`, 23.1).
    pub lookat: Option<EntId>,
    /// The previous cmd's buttons, for the use key's rising edge
    /// (`ClientThink_real` 0x40106..0x4011d).
    pub old_buttons: u8,
    /// `ps.grenadeTimeLeft`, mirrored in by `Server::replay_moves` with the
    /// entity state, which is the last read of it before a kill this tick:
    /// what a death drops (`docs/research/cod11-combat.md` 5.1 step 5).
    pub grenade_ms: i32,
    /// The box height (`maxs.z - mins.z`, by stance), mirrored in with the
    /// entity state, for the height `Drop_Weapon` launches from.
    pub height: f32,
    /// The eye off the feet, lean included, mirrored in with the height:
    /// what `CanDamage` probes a client from (combat doc 14.3).
    pub eye_offset: glam::Vec3,
    /// `r.currentOrigin` at the last link, mirrored with the height and
    /// moved by `setOrigin`: where the `radiusDamage` walk finds the box
    /// (combat doc 14.3).
    pub link_origin: [f32; 3],
    /// The entity state as the tick's moves left it, mirrored in by
    /// `Server::replay_moves` before the script frame. `cloneplayer` copies
    /// it into the body queue; nothing else reads it.
    pub entity_state: Option<vcod_common::net::msg::EntityState>,
    /// A live, playing client's body as the tick's moves left it, mirrored
    /// in beside `entity_state`: what a scripted blast's `CanDamage` traces
    /// meet (combat doc, 14.4). `None` for a client with no body.
    pub body: Option<crate::game::combat::HitBody>,
    /// The posed model, live or dead, mirrored beside `body` and before
    /// every damage callback: what `dropItem`'s tag lookup poses
    /// (docs/research/cod11-items.md section 8).
    pub dobj: Option<crate::game::combat::HitBody>,
    /// `ps.eFlags` 0x20000: the client's vote is in. `Server` mirrors it
    /// into the sim at end frame.
    pub voted: bool,
    /// The teamkill complaint state (`pers` 0x2164..0x216c).
    pub complaint: crate::game::vote::Complaint,
    /// 1.5's and UO's `maxspeed` client field (`gclient_t` 0x2150, UO
    /// 0x4588): `g_speed`'s integer at the connect, what `ClientEndFrame`
    /// stores in `ps.speed` (cod15-movement.md, "ps.speed"). 1.1 has none.
    pub max_speed: i32,
    /// 1.5's and UO's `sessionsquad` client field (1.5b `sess` 0x217c): 0
    /// none, 1 `squad_alpha`, 2 `squad_bravo`. 1.1 has none
    /// (cod15-protocol-diff.md, "say_squad").
    pub squad: u8,
    /// `client+0x3e8`, the client's own copy of the 16 objective records,
    /// which is what block 4 carries. The per-frame filter writes into it
    /// rather than rebuilding it, so a record the filter blanks keeps the
    /// six fields the last copy left there ([`GameHost::objectives_for`]).
    pub objectives: [Objective; MAX_OBJECTIVES],
}

impl Default for HostClient {
    /// A slot on a fresh host.
    fn default() -> Self {
        HostClient {
            weapons: Default::default(),
            viewmodel: 0,
            life: ClientLife::default(),
            ammo: AmmoArrays::default(),
            vitals: Vitals::default(),
            roster: None,
            name: String::new(),
            addr: None,
            buttons: 0,
            last_cmd: vcod_common::net::msg::NULL_USERCMD,
            no_spectate: 0,
            pm_type: 0,
            on_ground: false,
            stance: vcod_common::pmove::Stance::Stand,
            prone_cone: None,
            aim: ([0.0; 3], [0.0; 2], false),
            lookat: None,
            old_buttons: 0,
            grenade_ms: 0,
            height: vcod_common::pmove::HEIGHT_STAND,
            eye_offset: glam::Vec3::Z * vcod_common::pmove::Stance::Stand.view_height(),
            link_origin: [0.0; 3],
            entity_state: None,
            body: None,
            dobj: None,
            voted: false,
            complaint: Default::default(),
            max_speed: vcod_common::pmove::SPEED_RUN as i32,
            squad: 0,
            objectives: [Objective::default(); MAX_OBJECTIVES],
        }
    }
}

impl HostClient {
    /// `ClientConnect`'s clean `gclient_t`: every field back to a fresh
    /// slot's but the ones named here, and `maxspeed` seeded from `g_speed`
    /// (1.5b 0x3c852, UO 0x44c86).
    fn reconnect(&mut self, g_speed: i32) {
        let old = std::mem::take(self);
        *self = HostClient {
            // Written ahead of the connect (`Cod2Level::connect_at`,
            // `Cod4Level::connect`, `addTestClient`) and mirrored by `Server`.
            roster: old.roster,
            name: old.name,
            // Mirrored in from the sim by `Server` every tick
            // (`replay_moves`) or rewritten by the next aim trace.
            prone_cone: old.prone_cone,
            lookat: old.lookat,
            height: old.height,
            eye_offset: old.eye_offset,
            link_origin: old.link_origin,
            entity_state: old.entity_state,
            body: old.body,
            dobj: old.dobj,
            max_speed: g_speed,
            ..HostClient::default()
        };
    }
}

pub struct GameHost {
    pub configstrings: crate::configstrings::ConfigStrings,
    pub ents: ObjectTable,
    /// Client lifecycle events the netcode raised, drained by `run_frame`
    /// before the think pass: a callback run inline from `SV_ClientCommand`
    /// would reenter the VM mid-frame.
    pub client_events: Vec<ClientEvent>,
    /// Per-client server commands the script asked for, by client slot,
    /// drained by `Server` after `run_frame`. A builtin cannot reach the
    /// netchan, so it queues, the same reason `client_events` does.
    pub client_commands: crate::game::commands::ClientCommands,
    /// Spawns the script performed this frame, drained by `Server` after
    /// `run_frame` the way `client_commands` is.
    pub client_spawns: Vec<SpawnRequest>,
    /// Test-only: each slot's queue of `(origin, angles)` that its next
    /// playing `spawn` takes in place of the script's pick.
    pub spawn_pins: Option<SpawnPins>,
    /// `addTestClient`'s engine half, mirrored with `Server`.
    pub test_clients: TestClients,
    /// Each client slot's per-client state ([`HostClient`]), by slot.
    pub clients: Vec<HostClient>,
    /// How many slots the CoD1 engine has (its `sv_maxclients`), set where
    /// `Server` mirrors the roster; `MAX_CLIENTS` until then and on CoD2
    /// and CoD4. `addTestClient` searches no further.
    pub engine_slots: usize,
    /// What the weapon builtins did to a client's ammo and current weapon,
    /// by slot, in call order. Unlike `HostClient::weapons` these are edges rather
    /// than state (`ps.ammoclip` is spent by firing, so re-applying a full
    /// clip every frame would make the weapon bottomless), so `Server`
    /// drains them after `run_frame` and applies each once.
    pub client_weapon_ops: Vec<(usize, WeaponOp)>,
    /// `(trigger, toucher)` for every trigger that fired since the last
    /// script frame: `G_RunFrame`'s trigger queue, handed out in rounds
    /// once that frame's clock is set (`ScriptRuntime::trigger_rounds`).
    pub trigger_fires: Vec<(EntId, EntId)>,
    /// `setarchive`'s flag: whether the engine keeps a frame archive for
    /// the killcam (`crate::archive`).
    pub archive_on: bool,
    /// `(entity, event, args)` for every notify retail raises on the spot
    /// outside a script step (the touch pass's `"touch"`, an item's or the
    /// use key's `"trigger"`, the entity pass's `movedone`/`rotatedone`)
    /// since the last script frame. Nothing runs between them on retail,
    /// so delivering them at the frame's start wakes the same waiters.
    pub engine_notifies: Vec<(EntId, &'static str, Vec<Value>)>,
    /// UO: what each client wore at every `G_DObjUpdate` a script ran on
    /// him, in order (`link::model_changed`), for the sim's DObj to take
    /// ahead of the end frame's update.
    pub dobj_updates: Vec<(usize, crate::game::hitrig::Assembly)>,
    /// What `finishPlayerDamage` did to a client this frame, drained by
    /// `Server` after `run_frame` and applied to the sim once each.
    pub client_sim_ops: Vec<(usize, SimOp)>,
    /// What `linkTo` and `unlink` did to a client this frame, drained by
    /// `Server` after `run_frame`. Edges, like `client_sim_ops`.
    pub client_link_ops: Vec<(usize, LinkOp)>,
    /// The map's weapon table, for the fields the builtins need: the ammo and
    /// clip indexes an op addresses, and the rounds it hands out.
    pub weapons: std::rc::Rc<crate::weapons::WeaponTable>,
    /// Runtime configstring slot allocators, one per engine indexer
    /// (`G_ModelIndex` and its siblings).
    pub allocators: Allocators,
    /// The cvar table. `getCvar` and friends read it, `setCvar` and
    /// `makeCvarServerInfo` write it, and the 140/204 configstring mirror is
    /// rebuilt from it. `Server` seeds it at load and reads it back every
    /// frame, the same single-owner arrangement the configstring table has.
    pub cvars: crate::cvars::Cvars,
    /// 1.5's match timeout state, reset with the level.
    pub timeout: crate::game::timeout::MatchTimeout,
    /// The running vote, reset with the level.
    pub vote: crate::game::vote::Vote,
    /// A slot `Cmd_Vote_f` drops for its complaints; `Server` drops it
    /// before it sends the vote's lines.
    pub complaint_drop: Option<usize>,
    /// The frame did not move the game clock (`G_IsInMatchTimeout`,
    /// 1.5b 0x51043: `level.frametime == 0`).
    pub frozen: bool,
    /// The map's collision, once one exists. `None` in every unit test and
    /// on a fresh `GameHost`; `bulletTrace` traces against it when present
    /// and reports a clean miss when it is not. Each level load sets it from
    /// the map the server built (`Server::load_world`).
    pub world: Option<std::rc::Rc<crate::world::World>>,
    /// Counts the script's link changes of submodel brushes (`delete`,
    /// `notSolid`, `solid`): the bots' navigation graph is rebuilt once
    /// they settle (`Server::step_bots`).
    pub brush_links: u32,
    /// The engine's entity area tree, which every link and unlink of an
    /// entity goes through and a blast's victim walk reads
    /// (`crate::area`, combat doc 14.7).
    pub area: crate::area::AreaTree,
    /// The game's libc `rand()` (the pickups, the teams, the drops,
    /// `multi_wait`, the bounces). CoD1's is the engine's glibc stream,
    /// shared and `srand`ed at each level's load (`Carry::rand`, map-cycle
    /// doc 4.8.1); CoD2's and CoD4's a host-local xorshift.
    pub rng: crate::engine::core::LibcRand,
    /// CoD1's `holdrand`: the script's `randomInt`, `randomFloat`,
    /// `randomIntRange` and `randomFloatRange`, the grenade's launch tumble
    /// and UO's barrage draw from it. Each level's load seeds it
    /// (`Carry::seed`), as `G_InitGame`'s `Rand_Init(trap_Milliseconds())`
    /// does (map-cycle doc 4.8). CoD2 keeps its own (`Cod2HostState::rand`).
    pub holdrand: vcod_common::rng::HoldRand,
    /// Every `print` and `logPrint` line, in order, for the tests and gates
    /// that replay a retail capture (`games_mp.log` is [`Self::log_printf`]'s).
    /// Kept only while [`KEEP_SCRIPT_LOG`] holds; the server binary clears it.
    pub script_log: Vec<String>,
    /// The `G_LogPrintf` lines (`logPrint`, `ExitLevel`, chat, pickups),
    /// each with `level.time`, for the engine to write to `games_mp.log`
    /// (`engine::gamelog`).
    pub game_log: Vec<(i32, String)>,
    /// The level clock in milliseconds: `getTime()` reads it, and it is set
    /// by `ScriptRuntime::load` at map load and by `run_frame` every frame
    /// after: milliseconds of `level.time` (cod11-gsc-language.md 9).
    /// The deferred entity free reads it too.
    pub level_time_ms: i32,
    /// `level.initializing` (`level+0x1c`): set by `G_InitGame` before the
    /// gametype's `main`, the map's `main` and `Callback_StartGameType` run
    /// to their first `wait`, cleared after (game.mp 0x4fc5d, 0x4fe7e).
    /// `loadFx` of a new effect is an error once it is clear. A host no
    /// bootstrap has finished on reads set.
    pub initializing: bool,
    /// The level time the players' DObjs were last advanced to: the last
    /// frame's until `G_DObjUpdateServerTime` runs past the frame's first
    /// thread pass (`G_RunFrame` 0x50653, 0x506ed), this frame's after.
    pub dobj_time_ms: i32,
    /// When each bone of each client's skeleton was posed under the
    /// current stamp, and the controls his last build eased to. The engine
    /// caches a DObj's bones under a stamp `SV_Frame` bumps ahead of the
    /// bots' cmds and of `G_RunFrame`, and `SV_PacketEvent` ahead of each
    /// client packet (`cod_lnxded` 0x0808cdf8, 0x0808c870, 0x080c4eb8), so
    /// a bone, and every bone above it, keeps the pose the stamp first asked
    /// for (movers doc 15.9).
    pub dobj_posed: Vec<crate::game::combat::DobjStamps>,
    /// `level+0x29f0`, the one-shot latch `map_restart` and `exitLevel`
    /// share (docs/research/cod11-map-cycle.md section 1): 0 until one of
    /// them runs, then 1 or 2, and the second call is a script error naming
    /// whichever got there first.
    pub level_latch: LevelLatch,
    /// One client's `pers[]` from the outgoing level, by slot, installed by
    /// `spawn_client` at the `ClientConnect` a restart reruns and taken as
    /// it goes in. Empty on a boundary that kept nothing.
    pub pers_carry: Vec<Option<vcod_gsc::ArrayCarry>>,
    /// The console lines those two builtins queued
    /// (`trap_SendConsoleCommand`), drained by
    /// `ScriptRuntime::take_console` into the server's own buffer.
    pub console: Vec<String>,
    /// Who owns a client's name, from `setClientNameMode`. Only CoD4's
    /// userinfo change reads it.
    pub client_name_mode: builtins::cvar::ClientNameMode,
    /// The registered-item bitset. `precacheItem` writes it and mirrors it
    /// into configstring 8 (`crate::items`); nothing else reads or writes
    /// it directly.
    pub items: crate::items::Items,
    /// The game module's tables for the server's protocol (`crate::defs`):
    /// the weapon list, the item rows, the means of death and, through
    /// `defs.proto.cs`, where the configstring blocks sit.
    pub defs: &'static crate::defs::Defs,
    /// The game version whose scripts run here and every rule it differs
    /// in (`game::profile`); `defs` starts as its tables.
    pub profile: &'static crate::game::profile::HostProfile,
    /// What `profile`'s tables answer for each field and builtin name,
    /// per atom ([`AtomMemo`]).
    memo: AtomMemo,
    /// CoD2's Radiant keys, `radiant/keys.txt` as the load read it
    /// (`fields::parse_radiant_keys`); `None` runs 1.1's compiled-in set.
    pub radiant_keys: Option<std::collections::HashMap<String, fields::FieldType>>,
    /// The game's own state beside the shared tables ([`HostExt`]), read
    /// through [`GameHost::cod2`].
    pub ext: HostExt,
    /// The mounted paks, once there are any. `register_item` reads a
    /// weapon's models out of its weapon file through this; `None` on a
    /// fresh host, so a unit test that mounts nothing registers the bit and
    /// precaches no weapon model.
    pub fs: Option<std::rc::Rc<vcod_common::pk3::Pk3Fs>>,
    /// The level's asset source where it is not the paks: CoD4's zones
    /// over its iwds (`game::cod4`). `None` on CoD1 and CoD2, which read
    /// [`Self::fs`].
    pub assets: Option<std::rc::Rc<dyn vcod_common::asset_source::AssetSource>>,
    /// Each turret's live record, by entity, built at spawn from its weapon
    /// file and its own arc/damage keys (`crate::game::turret`). `wire.rs`
    /// reads `angles2` and the view-lock/firing bits off it; mount, aim,
    /// fire and release mutate it in place.
    pub turrets: std::collections::HashMap<EntId, crate::game::turret::TurretRecord>,
    /// Every `misc_spawner` `SP_misc_spawner` gave `misc_spawner_use`: a map
    /// one with a `spawnitem` (`crate::game::item::spawn_misc_spawner`).
    pub misc_spawners: std::collections::HashSet<EntId>,
    /// United Offensive's vehicle files and live vehicles
    /// (`crate::game::vehicle`); empty on 1.1 and 1.5.
    pub vehicles: crate::game::vehicle::Vehicles,
    /// Script entities UO's `setTakeDamage(1)` opened to `G_Damage`
    /// (`ent+0x17d`, game.mp.uo 0x791d2): bas's bases.
    pub script_takedamage: std::collections::BTreeSet<EntId>,
    /// `playLoopedFx`'s `ET_FX` entities, what `wire.rs` sends for each.
    pub looped_fx: std::collections::HashMap<EntId, builtins::fx::LoopedFx>,
    /// Mounts the use key made this cmd, drained by the server onto the sims
    /// right after `item_pass`, and releases a freed gun queued for its
    /// gunner, drained in `ClientEndFrame`.
    pub turret_ops: Vec<crate::game::turret::TurretOp>,
    /// Every live temp entity, oldest first: each holds the object-table
    /// number `G_TempEntity` took from `G_Spawn` and rides every snapshot
    /// until the entity pass frees it (`GameHost::run_temp_entity`).
    pub temp_entities: Vec<crate::game::temp_entity::LiveTemp>,
    /// The eight corpse entities `cloneplayer` fills
    /// (`crate::game::bodies`).
    pub bodies: crate::game::bodies::BodyQueue,
    /// The grenades in the air (`crate::game::missile`).
    pub missiles: crate::game::missile::Missiles,
    /// United Offensive's artillery strikes in progress
    /// (`crate::game::artillery`).
    pub barrages: Vec<crate::game::artillery::Barrage>,
    /// Every entity a mover verb has been called on (`crate::game::mover`).
    pub movers: crate::game::mover::Movers,
    /// A `G_Error` raised in the entity pass: the rest of the frame does
    /// not run and the server drops the level (`Server::drop_level`).
    pub game_error: Option<String>,
    /// `linkTo` records of every linked entity that is not a client
    /// (`crate::game::link`).
    pub links: crate::game::link::Links,
    /// The map's triggers. Host-side beside the object table for the reason
    /// `missiles` is: retail's own state lives on the `gentity_t`, ours in a
    /// table the object model does not have to carry.
    pub triggers: crate::game::trigger::Triggers,
    /// Per lump-27 model, its clip bounds (`mapworld::Model::clip_bounds`), for
    /// the brush entities that read one. Filled at map load from the BSP;
    /// empty in a test that mounts no map.
    pub model_bounds: Vec<([f32; 3], [f32; 3])>,
    /// Per lump-27 model, its brushes as clip planes, which is what the touch
    /// pass's exact test measures against (`trigger::model_brush_hulls`).
    /// Filled alongside `model_bounds`; empty in a test that mounts no map.
    pub model_brushes: Vec<Vec<crate::game::trigger::BrushHull>>,
    /// `setPlayerIgnoreRadiusDamage`'s flag, which sits on the level and not
    /// on a client (combat doc, 14.2): the `radiusDamage` builtin is the one
    /// reader, and a grenade's own blast never looks at it.
    pub ignore_radius_damage: bool,
    /// `level+0x29F4`, the copy of that flag the builtin takes for the
    /// length of its walk and zeroes when the walk ends (14.2), which is the
    /// word the walk tests per victim.
    pub radius_ignore_active: bool,
    /// The `radiusDamage` walks under way, innermost last: a damage callback
    /// can call the builtin again before its first `wait`.
    pub blasts: Vec<crate::game::builtins::combat::ScriptBlast>,
    /// Where each `radiusDamage` since the server last asked went off, and
    /// the client its attacker argument named (UO, CoD4), for CoD1's bots'
    /// hearing; CoD2's and CoD4's frames drop them unread.
    pub blast_noises: Vec<([f32; 3], Option<usize>)>,
    /// Each bomb plant or defuse sound a client played
    /// ([`crate::game::builtins::sound::OBJECTIVE_ALIASES`]): where he stood,
    /// his slot and the level time, until the bots' driver takes them.
    /// [`crate::game::builtins::sound::note_objective`] drops any a second
    /// old, so a server with no bots keeps none.
    pub objective_noises: Vec<([f32; 3], usize, i32)>,
    /// Each quick message a client played that the bots read
    /// ([`crate::game::builtins::sound::QUICK_ALIASES`]): his slot, the
    /// message and the level time, kept as [`Self::objective_noises`] are.
    pub quick_calls: Vec<(usize, crate::game::builtins::sound::QuickCall, i32)>,
    /// The value retail's `vmMain` case 16 returns
    /// (docs/research/cod11-map-cycle.md section 1): whether the outgoing
    /// level asked to keep its script `pers` and `game` variable across the
    /// boundary. Written by the `map_restart`/`exitLevel` builtins.
    pub save_persist: bool,
    /// `level+0x1fc` and `level+0x200`, axis first (map-cycle doc, 6.3):
    /// what `getTeamScore` reads, what `setTeamScore` writes alongside
    /// configstrings 5 and 6, and what the scoreboard's tokens 2 and 3
    /// carry.
    pub team_scores: [i32; 2],
    /// `level+0x20c`: set where a score changes and read by the drain that
    /// pushes the scoreboard to every client in intermission (map-cycle doc,
    /// 6.3). Retail sets it in `CalculateRanks` and in `setTeamScore`; here
    /// the `score` client field's own setter stands in for the first, since
    /// no other write moves a rank.
    pub ranks_dirty: bool,
    /// `level+0x20`, the 16 objective records
    /// (docs/research/cod11-gsc-object-model.md 23.3). A slot no
    /// `objective_onentity` has attached reads `entNum` 0x3ff, which is what
    /// `objective_add` and `objective_delete` write, so a fresh table starts
    /// there rather than at the zeroed field's 0.
    pub objectives: [Objective; MAX_OBJECTIVES],
    /// Each xmodel's collision triangles in its own frame and their
    /// surfaces, by `.model` name, loaded through `fs` the first time a
    /// trace meets an entity carrying it; `None` for a name that did not
    /// load or has no collision.
    pub xmodel_collision: HashMap<String, Option<ModelClip>>,
    /// Each xmodel's descriptor bounds by `.model` name, for the box a
    /// `script_model` is filed in the area tree under; `None` for a name
    /// that did not load.
    pub xmodel_bounds: HashMap<String, Option<Bounds>>,
    /// The flagged reads behind `xmodel_collision` and `xmodel_bounds`.
    pub xmodel_reads: ModelReads,
    /// The carried entries a reload has not used yet, whose reads their
    /// first use touches ([`ModelCaches::reload`]).
    pub xmodel_untouched: ModelReads,
    /// [`GameHost::placed_script_models`]' walk: each in-use
    /// `script_model` and its `.model`, in entity order, as of
    /// `ObjectTable::edits` and the `classname` and `model` slots' edits
    /// (the `.0`) and the profile (the `.1`).
    script_models: Option<([u64; 3], usize, ScriptModels)>,
    /// `getEntArray`'s answers over engine fields, as of one
    /// `ObjectTable::edits` ([`EntArrays`]).
    pub(crate) ent_arrays: EntArrays,
    /// `level+0x1d5c`, the 32 most recent drops (`crate::game::item`).
    pub drop_ring: crate::game::item::DropRing,
    /// The player animtree and the rig cache a locational trace poses a body
    /// with, for the builtins that trace players. `anims` is `None` until
    /// `Server` hands it over, and on a host with no paks.
    pub anims: Option<Rc<vcod_common::animtree::PlayerAnims>>,
    pub hit_rigs: crate::game::hitrig::HitRigs,
    /// Test-facing: when set, an item landing takes its lift from
    /// `f(level_time, floor)` instead of the random half unit
    /// (`Server::test_item_lifts`).
    pub test_item_lift: Option<ItemLift>,
    /// Test-facing: the outcomes of the next UO turret tracer rolls, a retail
    /// capture's, taken in place of the drawn ones (`Server::pin_tracer_rolls`).
    pub tracer_pins: std::collections::VecDeque<bool>,
    /// Test-facing: the next `rand()` values the item draws (launch climb,
    /// spin, respawn, team pick, lift) take, a retail capture's
    /// (`Server::pin_item_draws`).
    pub item_draw_pins: std::collections::VecDeque<i32>,
    /// `G_FindTeams`' line at the load: the teams and their entities
    /// (`crate::game::teams::find_teams`).
    pub team_counts: (u32, u32),
    /// Test-facing: the points the next barrage incomings land on in turn
    /// over the drawn ones, the draws still made. A gate replays a retail
    /// capture's strike with them: its yaw and spread draw off clock-seeded
    /// streams (map-cycle doc 4.8).
    pub barrage_pins: std::collections::VecDeque<glam::Vec3>,
}

/// A `mins`, `maxs` pair.
pub type Bounds = ([f32; 3], [f32; 3]);

/// An xmodel's collision triangles in its own frame with its surfaces over
/// them ([`vcod_common::props::bind_collision_surfs`]).
pub type ModelClip = (std::sync::Arc<[ModelTri]>, std::sync::Arc<[ModelSurf]>);

/// [`GameHost`]'s xmodel caches, which [`crate::game::script::Carry`]
/// hands a restart: `xmodel_collision`, `xmodel_bounds` and the vehicles'
/// rigs. Loaded again after a `bas` restart they held the bot pass's first
/// model gather 20 to 27 ms (map-cycle doc 4.9).
#[derive(Clone, Default)]
pub struct ModelCaches {
    pub collision: HashMap<String, Option<ModelClip>>,
    pub bounds: HashMap<String, Option<Bounds>>,
    pub rigs: HashMap<String, Option<Rc<crate::game::vehicle::seat::Rig>>>,
    /// The flagged reads behind each `collision` and `bounds` entry.
    pub reads: ModelReads,
    /// Those of the entries no level used since the flags were cleared.
    pub untouched: ModelReads,
    /// For a load that cleared the referenced flags (a CoD2 `map` or
    /// `map_restart`), the paks the caches came off: a level over them
    /// takes the caches and touches each entry's reads on its first use,
    /// when its own load would have read them (cod4-server-frame.md 9.1).
    pub reload: Option<std::rc::Weak<vcod_common::pk3::Pk3Fs>>,
}

/// The paths a model cache entry's load flagged, by `.model` name.
#[derive(Clone, Default)]
pub struct ModelReads {
    pub collision: HashMap<String, Rc<[String]>>,
    pub bounds: HashMap<String, Rc<[String]>>,
}

impl ModelCaches {
    /// The caches for a load that clears the referenced flags over `fs`:
    /// the vehicles' rigs, read with no log, stay behind.
    pub fn for_reload(self, fs: Option<&Rc<vcod_common::pk3::Pk3Fs>>) -> Option<ModelCaches> {
        Some(ModelCaches {
            rigs: HashMap::new(),
            untouched: self.reads.clone(),
            reload: Some(Rc::downgrade(fs?)),
            ..self
        })
    }
}

/// `f`'s result and the paths its reads flagged, which an outer log also
/// takes.
fn logged<R>(f: impl FnOnce() -> R) -> (R, Rc<[String]>) {
    let outer = vcod_common::pk3::ReadLog::current();
    let log = vcod_common::pk3::ReadLog::default();
    let r = log.record(f);
    let paths = log.paths();
    if let Some(outer) = outer {
        outer.note_all(&paths);
    }
    (r, paths.into())
}

/// Per client slot, the spawn points a gate replays from a retail capture,
/// in spawn order (`None` keeps the script's own pick): the pick draws from
/// a clock-seeded generator on retail (map-cycle doc 4.8), so no seed
/// reproduces it.
pub type SpawnPins = std::rc::Rc<std::cell::RefCell<Vec<std::collections::VecDeque<SpawnPin>>>>;
/// One replayed spawn: `(origin, angles)`, or `None` for the script's own.
pub type SpawnPin = Option<([f32; 3], [f32; 3])>;

/// Fixed non-zero xorshift64* seed. Any non-zero constant works; a zero
/// state is the one xorshift degenerates on.
pub(crate) const RNG_SEED: u64 = 0x9e37_79b9_7f4a_7c15;

impl GameHost {
    /// One line onto [`Self::script_log`] while [`KEEP_SCRIPT_LOG`] holds.
    pub fn keep_script_line(&mut self, line: String) {
        if KEEP_SCRIPT_LOG.load(std::sync::atomic::Ordering::Relaxed) {
            self.script_log.push(line);
        }
    }

    /// Starts a new skeleton stamp: every client's bones go unposed.
    pub fn clear_dobj_stamps(&mut self) {
        for stamps in &mut self.dobj_posed {
            stamps.clear();
        }
    }

    /// `ClientConnect` up to its callback: the slot's `gclient_t` cleared,
    /// the entity allocated with any carried `pers`, `.name` filled in. The
    /// caller runs `CodeCallback_PlayerConnect` on the entity it returns.
    pub fn connect_client(&mut self, cx: &mut Cx, slot: usize, name: &str) -> Option<EntId> {
        // The slot's `gclient_t` starts clean, so a reconnect into a slot
        // cannot inherit the previous occupant's weapons, health or
        // spectate mask in the frames before its first `spawn`.
        let g_speed = crate::game::builtins::cvar::atoi(self.cvars.get("g_speed"));
        if let Some(c) = self.clients.get_mut(slot) {
            c.reconnect(g_speed);
        }
        if let Some(s) = self.dobj_posed.get_mut(slot) {
            s.reset();
        }
        // The carried `pers`, if the boundary this client crossed kept one;
        // taken, so a later reconnect starts empty as retail's does.
        let pers = self.pers_carry.get_mut(slot).and_then(Option::take);
        // 1.1's reconnect zeroes the held player's entity in place and
        // unlinks nothing: the area tree keeps its entry until the next link.
        if self
            .ents
            .handle(slot as u32)
            .and_then(|id| self.ents.get(id))
            .is_some_and(|e| e.client.is_some())
        {
            self.area.zero_entity(slot as u32);
        }
        let id = match self.ents.spawn_client(cx, slot, pers.as_ref()) {
            Ok(id) => id,
            Err(e) => {
                log::error!("client {slot}: no entity: {e:?}");
                return None;
            }
        };
        // `.name` is `CLIENT_FIELDS[0]`; retail fills it in
        // `ClientUserinfoChanged`, before the callback runs.
        let field = cx.intern_folded("name");
        let value = Value::String(cx.intern_exact(name));
        if let Err(e) = vcod_gsc::Host::set_field(self, cx, id, field, value) {
            log::error!("client {slot}: name not set: {e:?}");
        }
        Some(id)
    }

    /// The vitals half of `player_die`, the one place a client dies: health
    /// 0, dead until the next spawn, `takedamage` set (5.1 step 10). The
    /// follower walk runs once the killed callback returns
    /// ([`GameHost::player_die_walk`]).
    pub fn die(&mut self, slot: usize) {
        let v = &mut self.clients[slot].vitals;
        v.health = 0;
        v.dead = true;
        v.takedamage = true;
        // `player_die` unlinks and links again with `CONTENTS_CORPSE` and
        // `r.maxs[2]` 30, so the dying player goes to its node's head (combat
        // doc 14.7) with the box `isTouching` reads until his next cmd
        // (object-model doc 22.3).
        self.clients[slot].height = PLAYER_DIE_HEIGHT;
        if let Some(link) = self.area.last_link(slot as u32) {
            let contents = vcod_common::movetrace::CONTENTS_CORPSE as i32;
            let mut link = link.with_contents(contents);
            // The link grows the box a unit each way; a player's mins z is 0.
            link.absmax[2] = link.absmin[2] + PLAYER_DIE_HEIGHT + 2.0;
            self.area.unlink(slot as u32);
            self.area.link(slot as u32, &link);
        }
    }

    /// `G_SpawnTurret`'s closing `trap_LinkEntity` (0x53025): the turret's
    /// box at its origin.
    pub fn link_turret(&mut self, cx: &mut Cx, id: EntId) {
        let (mins, maxs) = crate::game::turret::TURRET_BOX;
        let shape = crate::game::entity::LinkShape {
            kind: crate::game::entity::LinkKind::Turret,
            contents: crate::game::turret::TURRET_CONTENTS,
            mins,
            maxs,
        };
        self.link_shaped(cx, id, shape);
    }

    /// Sets what `id` links with, then links it: a spawn function's
    /// `r.contents` write followed by its `trap_LinkEntity`.
    pub fn link_shaped(&mut self, cx: &mut Cx, id: EntId, shape: crate::game::entity::LinkShape) {
        if let Some(e) = self.ents.get_mut(id) {
            e.link = Some(shape);
        }
        self.link_entity(cx, id);
    }

    /// A registered trigger's spawn links (`trigger::link`), spawnflags 0.
    pub fn link_trigger(&mut self, cx: &mut Cx, id: EntId) {
        crate::game::trigger::link(self, cx, id, 0);
    }

    /// A write of `r.contents` with no link after it: the tree keeps the
    /// entity where it is and its walk tests the new contents.
    pub fn set_link_contents(&mut self, id: EntId, contents: i32) {
        if let Some(shape) = self.ents.get_mut(id).and_then(|e| e.link.as_mut()) {
            shape.contents = contents;
            self.area.set_contents(id.0, contents);
        }
        if let Some(world) = self.world_copy_of(id) {
            world.collision.set_world_copy_contents(id.0, contents);
        }
    }

    /// `SV_LinkEntity` for an entity with no client, at its `origin` and
    /// `angles` as they stand (combat doc 14.7). One with no shape, or
    /// contents 0, leaves the tree.
    pub fn link_entity(&mut self, cx: &mut Cx, id: EntId) {
        self.link_entity_at(cx, id, None);
    }

    /// `trap_LinkEntity` on a shootable grenade where its flight left it:
    /// its box, contents 0x2000 (`fire_grenade`, game.mp.uo 0x5f7ad). The
    /// other missiles stay out of the tree.
    pub fn link_shootable(&mut self, id: EntId) {
        use crate::game::missile::{SHOOTABLE_CONTENTS, SHOOTABLE_MAXS, SHOOTABLE_MINS};
        if let Some(o) = self.missiles.shootable_origin(id) {
            let link = crate::area::Link::boxed(
                o.into(),
                SHOOTABLE_MINS.into(),
                SHOOTABLE_MAXS.into(),
                SHOOTABLE_CONTENTS,
            );
            self.area.link(id.0, &link);
        }
    }

    /// `fire_grenade` (UO 0x5f7ad), which a throw and `player_die`'s drop
    /// both call: the missile, then what UO's reads off the weapon file.
    #[expect(clippy::too_many_arguments)]
    pub fn fire_grenade(
        &mut self,
        cx: &mut Cx,
        model: i32,
        owner: usize,
        weapon: u8,
        origin: glam::Vec3,
        velocity: glam::Vec3,
        carried: glam::Vec3,
        fuse_left_ms: i32,
        now_ms: i32,
    ) {
        let spawned = self.missiles.fire_grenade(
            &mut self.ents,
            &mut self.holdrand,
            cx,
            model,
            owner,
            weapon,
            origin,
            velocity,
            carried,
            fuse_left_ms,
            now_ms,
        );
        let id = match spawned {
            Ok(id) => id,
            Err(e) => {
                log::warn!("the grenade of client {owner} was not spawned: {e:?}");
                return;
            }
        };
        let (kind, take_damage) = self.weapons.get(weapon as usize).map_or((0, false), |d| {
            (
                crate::game::missile::explosion_type(&d.proj_explosion_type),
                d.take_damage,
            )
        });
        if self.missiles.set_uo_kind(id, kind, take_damage, now_ms) {
            self.link_shootable(id);
        }
    }

    /// [`Self::link_entity`] at `pose` (origin, angles) rather than the
    /// fields: a mover's `r.currentOrigin`, which runs a frame ahead of what
    /// script reads (movers doc, section 8). Every link first snaps
    /// `.angles` (`r.currentAngles`) as `SV_LinkEntity` does, linked or not
    /// (the profile's `link_snap`, movers doc 12.2).
    pub fn link_entity_at(&mut self, cx: &mut Cx, id: EntId, pose: Option<([f32; 3], [f32; 3])>) {
        use crate::game::entity::LinkKind;
        let Some(e) = self.ents.get(id) else {
            return;
        };
        if e.client.is_some() {
            return;
        }
        let shape = e.link;
        let vector = |host: &mut Self, cx: &mut Cx, name: &str| {
            let atom = cx.intern_folded(name);
            match host.get_field(cx, id, atom) {
                Value::Vector(v) => v,
                _ => [0.0; 3],
            }
        };
        let (origin, raw) = match pose {
            Some(p) => p,
            None => (vector(self, cx, "origin"), vector(self, cx, "angles")),
        };
        let angles = (self.profile.link_snap)(raw.into()).to_array();
        if angles != raw {
            let atom = cx.intern_folded("angles");
            let _ = self.write_field(cx, id, atom, Value::Vector(angles));
            if pose.is_none()
                && self.profile.unsnapped_apos
                && let Some(e) = self.ents.get_mut(id)
            {
                e.apos_base = Some(raw);
            }
        }
        let Some(shape) = shape else {
            // A CoD4 grenade's `origin` write (`Scr_SetOrigin`) files it as
            // its own move does.
            match crate::game::cod4::missile::grenade_link(self, cx, id, origin) {
                Some(link) => self.area.link(id.0, &link),
                None => self.area.unlink(id.0),
            }
            return;
        };
        let link = match shape.kind {
            LinkKind::Brush | LinkKind::ScriptBrush | LinkKind::Vehicle => {
                let brush = match self.as_cod4() {
                    Some(_) => crate::area::Link::brush_cod4,
                    None => crate::area::Link::brush,
                };
                brush(origin, angles, shape.mins, shape.maxs, shape.contents)
            }
            LinkKind::ScriptModel => {
                let boxed =
                    crate::area::Link::boxed(origin, shape.mins, shape.maxs, shape.contents);
                let model = cx.intern_folded("model");
                let name = match self.get_field(cx, id, model) {
                    Value::String(s) => cx.resolve(s).to_string(),
                    _ => String::new(),
                };
                if self.as_cod4().is_some() {
                    let r = crate::game::cod4::dobj_radius(self, cx, id, &name);
                    boxed.filed_about(origin, r)
                } else {
                    match self.model_bounds_of(&name) {
                        Some((lo, hi)) => boxed.filed_under(
                            [origin[0] + lo[0], origin[1] + lo[1]],
                            [origin[0] + hi[0], origin[1] + hi[1]],
                        ),
                        None => boxed,
                    }
                }
            }
            LinkKind::Item | LinkKind::Turret => {
                crate::area::Link::boxed(origin, shape.mins, shape.maxs, shape.contents)
            }
        };
        self.area.link(id.0, &link);
        // A brush model's clip goes where it is linked: `bas.gsc` lifts a
        // base's `rubble` 1000 units with a bare `origin` write
        // (`BaseAssault_base_think`). A mover has posed it there already.
        if let (Some(n), Some(world)) = (
            self.ents
                .get(id)
                .and_then(|e| e.brush_model)
                .filter(|n| *n != 0),
            self.world.as_ref(),
        ) {
            world
                .collision
                .set_model_pose(n as usize, origin.into(), angles.into());
            // What a round reads as the contents of a hit on its brushes.
            if matches!(shape.kind, LinkKind::Brush | LinkKind::ScriptBrush) {
                world
                    .collision
                    .set_model_contents(n as usize, shape.contents);
            }
        }
        if let Some(world) = self.world_copy_of(id) {
            let pose = (
                glam::Vec3::from(origin),
                glam::Vec3::from(angles),
                shape.contents,
            );
            world.collision.set_world_copy(id.0, Some(pose));
        }
    }

    /// Takes `id`'s world copy, if it has one, out of the clip: the unlink
    /// of `G_FreeEntity` or `delete`.
    pub fn unlink_world_copy(&self, id: EntId) {
        if let Some(world) = self.world_copy_of(id) {
            world.collision.set_world_copy(id.0, None);
        }
    }

    /// Whether `id` is a brush entity with inline model 0, whose clip is a
    /// copy of the world's (movers doc 19).
    pub fn is_world_copy(&self, id: EntId) -> bool {
        self.world_copy_of(id).is_some()
    }

    /// The world whose clip holds `id` as a world copy: a brush entity
    /// with inline model 0, which is every brush entity a script `spawn`
    /// makes (movers doc 19).
    fn world_copy_of(&self, id: EntId) -> Option<Rc<crate::world::World>> {
        use crate::game::entity::LinkKind;
        let e = self.ents.get(id)?;
        let brush = e
            .link
            .is_some_and(|l| matches!(l.kind, LinkKind::Brush | LinkKind::ScriptBrush));
        (brush && e.brush_model.unwrap_or(0) == 0)
            .then(|| self.world.clone())
            .flatten()
    }

    /// `xmodel_bounds`' entry for a `.model` value, loading it on first use.
    /// `None` for no model, which is a `script_model` with no DObj yet.
    pub fn model_bounds_of(&mut self, name: &str) -> Option<Bounds> {
        if name.is_empty() {
            return None;
        }
        if let Some(b) = self.xmodel_bounds.get(name) {
            let b = *b;
            if let (Some(paths), Some(fs)) = (self.xmodel_untouched.bounds.remove(name), &self.fs) {
                paths.iter().for_each(|p| fs.touch(p));
            }
            return b;
        }
        let (b, paths) = logged(|| {
            self.fs.as_ref().and_then(|fs| {
                let (lo, hi) = vcod_common::model::bounds(&**fs, name.strip_prefix("xmodel/")?)?;
                Some((lo.to_array(), hi.to_array()))
            })
        });
        self.xmodel_bounds.insert(name.to_string(), b);
        self.xmodel_reads.bounds.insert(name.to_string(), paths);
        b
    }

    /// A client's link as the tree files it: its box at `origin` and
    /// `contents`, under the playing client's fixed square while `playing`
    /// (combat doc 14.7). Contents 0 unlinks.
    pub fn link_client(
        &mut self,
        slot: usize,
        origin: [f32; 3],
        (mins, maxs): ([f32; 3], [f32; 3]),
        contents: i32,
        playing: bool,
    ) {
        let link = if playing {
            crate::area::Link::player(origin, mins, maxs, contents)
        } else {
            crate::area::Link::boxed(origin, mins, maxs, contents)
        };
        self.area.link(slot as u32, &link);
    }

    /// A client's `r.mins`/`r.maxs`: the stance box its last cmd's pmove left
    /// (`ClientThink_real` copies `pm.mins`/`pm.maxs`,
    /// docs/research/cod11-gsc-object-model.md 22.3), for a link, the touch
    /// pass and `isTouching`. The stance lives on the sim, the height here.
    pub fn client_box(&self, slot: usize) -> ([f32; 3], [f32; 3]) {
        use vcod_common::pmove::HALF_WIDTH;
        (
            [-HALF_WIDTH, -HALF_WIDTH, 0.0],
            [HALF_WIDTH, HALF_WIDTH, self.clients[slot].height],
        )
    }

    /// Every live entity with no client that a blast can damage, in entity
    /// order: the turrets, `takedamage` from `G_SpawnTurret` on (0x5301a),
    /// with the box it links (combat doc, 14.6), the linked `func_static`s
    /// with `takedamage`, with their brush model's box (movers doc 21), and
    /// what `setTakeDamage` opened, with its brush model's or its link's.
    pub fn blast_entities(&mut self, cx: &mut Cx) -> Vec<crate::game::combat::EntityVictim> {
        let origin = cx.intern_folded("origin");
        let (tmins, tmaxs) = crate::game::turret::TURRET_BOX;
        let mut ids: Vec<(EntId, bool)> = self.turrets.keys().map(|&id| (id, false)).collect();
        ids.extend(
            crate::game::mover::damageable_statics(self)
                .into_iter()
                .map(|id| (id, true)),
        );
        let opened = self.script_takedamage.iter();
        ids.extend(
            opened
                .filter(|id| !self.turrets.contains_key(id))
                .map(|&id| {
                    let brush = self.ents.get(id).is_some_and(|e| e.brush_model.is_some());
                    (id, brush)
                }),
        );
        ids.sort_by_key(|(id, _)| id.0);
        let mut victims: Vec<crate::game::combat::EntityVictim> = ids
            .into_iter()
            .filter_map(|(id, brush)| {
                let Value::Vector(at) = self.get_field(cx, id, origin) else {
                    return None;
                };
                let (mins, maxs, brush) = if brush {
                    let model = self.ents.get(id).and_then(|e| e.brush_model).unwrap_or(0) as usize;
                    let (lo, hi) = self.model_bounds.get(model).copied()?;
                    let pusher = if model == 0 {
                        vcod_common::collision::Pusher::Copy(id.0)
                    } else {
                        vcod_common::collision::Pusher::Model(model)
                    };
                    (lo, hi, Some(pusher))
                } else if self.turrets.contains_key(&id) {
                    (tmins, tmaxs, None)
                } else {
                    // A script model links as a point until `setBounds`.
                    let link = self.ents.get(id).and_then(|e| e.link);
                    let (lo, hi) = link.map_or(([0.0; 3], [0.0; 3]), |l| (l.mins, l.maxs));
                    (lo, hi, None)
                };
                Some(crate::game::combat::EntityVictim {
                    id,
                    origin: glam::Vec3::from(at),
                    mins: glam::Vec3::from(mins),
                    maxs: glam::Vec3::from(maxs),
                    brush,
                    vehicle_link: None,
                })
            })
            .collect();
        // A door, measured off its link's `r.absmin`/`r.absmax`: a turned
        // one links a box of its farthest corner's radius about its origin
        // (movers doc 26.9).
        for id in crate::game::mover::door::damageable(self) {
            let (Value::Vector(at), Some(link)) =
                (self.get_field(cx, id, origin), self.area.last_link(id.0))
            else {
                continue;
            };
            let at = glam::Vec3::from(at);
            let model = self.ents.get(id).and_then(|e| e.brush_model).unwrap_or(0) as usize;
            victims.push(crate::game::combat::EntityVictim {
                id,
                origin: at,
                mins: glam::Vec3::from(link.absmin) + glam::Vec3::ONE - at,
                maxs: glam::Vec3::from(link.absmax) - glam::Vec3::ONE - at,
                brush: Some(if model == 0 {
                    vcod_common::collision::Pusher::Copy(id.0)
                } else {
                    vcod_common::collision::Pusher::Model(model)
                }),
                vehicle_link: None,
            });
        }
        // A `trigger_damage`, measured off its brush model's box
        // (combat doc 14.8).
        let damage_triggers: Vec<(EntId, crate::game::trigger::Trigger)> = self
            .triggers
            .iter()
            .filter(|(_, t)| t.kind == crate::game::trigger::TriggerKind::Damage)
            .map(|(id, t)| (id, *t))
            .collect();
        for (id, t) in damage_triggers {
            if self.ents.get(id).is_none_or(|e| e.unlinked) {
                continue;
            }
            let Value::Vector(at) = self.get_field(cx, id, origin) else {
                continue;
            };
            victims.push(crate::game::combat::EntityVictim {
                id,
                origin: glam::Vec3::from(at),
                mins: glam::Vec3::from(t.shape.mins),
                maxs: glam::Vec3::from(t.shape.maxs),
                brush: t.shape.model.map(|m| match m {
                    0 => vcod_common::collision::Pusher::Copy(id.0),
                    m => vcod_common::collision::Pusher::Model(m as usize),
                }),
                vehicle_link: None,
            });
        }
        // A UO vehicle takes blasts on its collmap's box.
        for (&id, v) in &self.vehicles.live {
            if !v.takedamage || self.ents.get(id).is_none_or(|e| e.unlinked) {
                continue;
            }
            let info = self.vehicles.info_of(v);
            let (mins, maxs, brush) = match v
                .collmap
                .and_then(|n| Some((n, self.model_bounds.get(n as usize)?)))
            {
                Some((_, b)) => (b.0, b.1, Some(vcod_common::collision::Pusher::Copy(id.0))),
                None => (info.mins, info.maxs, None),
            };
            let vehicle_link = self
                .area
                .last_link(id.0)
                .map(|l| (glam::Vec3::from(l.absmin), glam::Vec3::from(l.absmax)));
            victims.push(crate::game::combat::EntityVictim {
                id,
                origin: glam::Vec3::from(v.pose.origin),
                mins: glam::Vec3::from(mins),
                maxs: glam::Vec3::from(maxs),
                brush,
                vehicle_link,
            });
        }
        // A shootable grenade that still takes damage (`G_GrenadeDie`).
        for (id, origin) in self.missiles.blast_targets() {
            victims.push(crate::game::combat::EntityVictim {
                id,
                origin,
                mins: crate::game::missile::SHOOTABLE_MINS,
                maxs: crate::game::missile::SHOOTABLE_MAXS,
                brush: None,
                vehicle_link: None,
            });
        }
        victims.sort_by_key(|v| v.id.0);
        victims
    }

    /// `G_Damage` on an entity with no client: a `func_static`'s or a door's
    /// `use` arm ([`crate::game::mover::use_static`],
    /// [`crate::game::mover::door::damaged`]), its `"trigger"` notify with the
    /// attacker, or else [`Self::damage_entity`]. The notifies are returned
    /// for the caller to raise, in order.
    pub fn damage_nonclient(
        &mut self,
        cx: &mut Cx,
        id: EntId,
        damage: i32,
        attacker: EntId,
        hit: &EntityHit,
    ) -> Vec<(&'static str, Vec<Value>)> {
        if self.missiles.kill(id, self.level_time_ms) {
            return Vec::new();
        }
        if crate::game::mover::use_static(self, cx, id) {
            return vec![("trigger", vec![Value::Entity(attacker)])];
        }
        if let Some(out) = crate::game::mover::door::damaged(self, cx, id, attacker) {
            return out;
        }
        if self.script_takedamage.contains(&id) && self.is_script_mover(cx, id) {
            // UO's `eType` 8 arm (`G_Damage`, game.mp.uo 0x4fedb): the notify and
            // nothing else, no `health` (coduo-diff.md 22).
            return vec![("damage", hit.uo_args(cx, damage, attacker))];
        }
        let mut out = self.damage_entity(cx, id, damage, attacker);
        if self.profile.combat.damage_notify_six_args {
            out[0].1 = hit.uo_args(cx, damage.max(1), attacker);
        }
        // A `trigger_damage`'s `pain` or `die` (combat doc 14.8).
        let fired =
            crate::game::damage_trigger::damaged(self, cx, id, attacker, damage.max(1), &hit.mod_);
        if fired == crate::game::damage_trigger::Fired::Spot {
            out.push(("trigger", vec![Value::Entity(attacker)]));
        }
        out
    }

    /// A script's move of a client to `origin` (`setOrigin`, `spawn`), which
    /// relinks him there at once: the bodies a later spawn's think and a
    /// scripted blast meet in the same frame move with it
    /// (docs/research/cod11-player-clip.md 13.5). `None` takes the body out.
    pub fn move_client_body(&mut self, slot: usize, origin: Option<[f32; 3]>) {
        let Some(b) = self.clients.get_mut(slot).map(|c| &mut c.body) else {
            return;
        };
        match origin {
            Some(o) => {
                if let Some(b) = b.as_mut() {
                    b.origin = o.into();
                }
            }
            None => *b = None,
        }
    }

    /// The other live players as a `Pmove` meets them, off
    /// [`HostClient::body`]: what the spawn's think moves among. A body
    /// `StuckInClient` marked a corpse still reads as one here.
    pub fn move_bodies(&self, except: usize) -> Vec<vcod_common::movetrace::Body> {
        self.clients
            .iter()
            .map(|c| &c.body)
            .enumerate()
            .filter(|(s, _)| *s != except)
            .filter_map(|(s, b)| {
                let b = b.as_ref()?;
                Some(vcod_common::movetrace::Body {
                    entity: s as u32,
                    origin: b.origin,
                    mins: b.mins,
                    maxs: b.maxs,
                    contents: vcod_common::movetrace::CONTENTS_BODY,
                })
            })
            .collect()
    }

    /// `ClientImpacts` (1.1d 0x3f780, 1.5b 0x38574, UO 0x3f9ba) after a
    /// client's `Pmove`, as `(notified, other)` pairs: per entity its move
    /// touched, once each, a `"touch"` on the client with the entity, then
    /// one on the entity with the client (docs/research/cod11-player-clip.md
    /// 13).
    pub fn impacts(&self, slot: usize, touched: &[u32]) -> Vec<(EntId, Value)> {
        let Some(client) = u32::try_from(slot).ok().and_then(|n| self.ents.handle(n)) else {
            return Vec::new();
        };
        touched
            .iter()
            .filter_map(|&n| self.ents.handle(n))
            .flat_map(|other| {
                [
                    (client, Value::Entity(other)),
                    (other, Value::Entity(client)),
                ]
            })
            .collect()
    }

    /// [`Self::impacts`] for a cmd's move, raised outside a script step.
    pub fn client_impacts(&mut self, slot: usize, touched: &[u32]) {
        for (id, arg) in self.impacts(slot, touched) {
            self.engine_notifies.push((id, "touch", vec![arg]));
        }
    }

    /// `G_Trigger` (1.5b 0x69f68, UO 0x76218; 1.1d inlines it): queues a
    /// `"trigger"` on `id` with `activator` for `G_RunFrame`'s rounds, or
    /// returns false when the queue already holds its 0x100 entries, where
    /// retail notifies on the spot and the caller does
    /// (docs/research/cod11-gsc-language.md, "Engine notifies and the
    /// trigger queue").
    pub fn queue_trigger(&mut self, id: EntId, activator: EntId) -> bool {
        if self.trigger_fires.len() >= TRIGGER_QUEUE_LEN {
            return false;
        }
        self.trigger_fires.push((id, activator));
        true
    }

    /// Whether an entity with no client has `takedamage` (+0x171, UO
    /// +0x17d): a turret, a UO vehicle, an entity `setTakeDamage` opened, a
    /// linked damageable `func_static` or door.
    pub fn entity_takes_damage(&self, id: EntId) -> bool {
        self.turrets.contains_key(&id)
            || self.vehicles.live.contains_key(&id)
            || self.script_takedamage.contains(&id)
            || crate::game::mover::is_damageable_static(self, id)
            || crate::game::mover::door::is_damageable(self, id)
            || self.is_damage_trigger(id)
    }

    /// The brush entities with `takedamage` a swing's trace can stop on: the
    /// damageable doors and `func_static`s, and what `setTakeDamage` opened.
    pub fn damageable_brushes(&self) -> Vec<EntId> {
        let mut ids = crate::game::mover::damageable_statics(self);
        ids.extend(crate::game::mover::door::damageable(self));
        ids.extend(self.script_takedamage.iter().copied());
        ids
    }

    /// A `trigger_damage`, `takedamage` from its spawn on.
    pub fn is_damage_trigger(&self, id: EntId) -> bool {
        self.triggers
            .get(id)
            .is_some_and(|t| t.kind == crate::game::trigger::TriggerKind::Damage)
    }

    /// A `script_model` or `script_brushmodel`, `eType` 8 on the wire.
    fn is_script_mover(&mut self, cx: &mut Cx, id: EntId) -> bool {
        let classname = cx.intern_folded("classname");
        match self.get_field(cx, id, classname) {
            Value::String(a) => matches!(cx.resolve(a), "script_model" | "script_brushmodel"),
            _ => false,
        }
    }

    /// `G_Damage`'s arm for an entity with no client (combat doc, 4.2):
    /// a charge of 0 is raised to 1 and comes off `health`, and the entity
    /// is notified `"damage"` with the damage and the attacker; at or below
    /// 0 health is clamped at -999 and `"death"` follows with the attacker,
    /// on every such hit, since nothing clears `takedamage`. A turret has no
    /// `pain` or `die` to call. The notifies are returned for the caller to
    /// raise, in order.
    pub fn damage_entity(
        &mut self,
        cx: &mut Cx,
        id: EntId,
        damage: i32,
        attacker: EntId,
    ) -> Vec<(&'static str, Vec<Value>)> {
        let field = cx.intern_folded("health");
        let health = match self.get_field(cx, id, field) {
            Value::Int(h) => h,
            _ => 0,
        };
        let damage = damage.max(1);
        let left = health - damage;
        let mut notifies = vec![("damage", vec![Value::Int(damage), Value::Entity(attacker)])];
        if left <= 0 {
            notifies.push(("death", vec![Value::Entity(attacker)]));
        }
        if let Err(e) = self.set_field(cx, id, field, Value::Int(left.max(-999))) {
            log::warn!("blast on entity {}: {e:?}", id.0);
        }
        notifies
    }

    /// Every client slot that holds a client entity, which is every client
    /// from its `ClientConnect` to its disconnect. What a broadcast reliable
    /// command (`iPrintLn`) goes to.
    pub fn client_slots(&self) -> Vec<ClientSlot> {
        (0..MAX_CLIENTS as u32)
            .filter_map(|s| ClientSlot::of_entity(&self.ents, self.ents.handle(s)?))
            .collect()
    }

    /// `slot` as a [`ClientSlot`] if it is below the engine's client count.
    pub fn client_slot(&self, slot: usize) -> Option<ClientSlot> {
        ClientSlot::new(slot, self.engine_slots.min(self.clients.len()))
    }

    /// Queues `text` for the client in `slot`, for code that holds a bare
    /// slot; one past the client count is dropped.
    pub fn command_to(&mut self, slot: usize, text: String) {
        if let Some(to) = self.client_slot(slot) {
            self.client_commands.push(to, text);
        }
    }

    /// `xmodel_collision`'s entry for `name` (the `.model` value, `xmodel/`
    /// prefix and all), loading it on first use.
    pub fn xmodel_tris(&mut self, name: &str) -> Option<ModelClip> {
        if let Some(t) = self.xmodel_collision.get(name) {
            let t = t.clone();
            if let (Some(paths), Some(fs)) =
                (self.xmodel_untouched.collision.remove(name), &self.fs)
            {
                paths.iter().for_each(|p| fs.touch(p));
            }
            return t;
        }
        let (tris, paths) = logged(|| {
            self.fs.as_ref().and_then(|fs| {
                let model = vcod_common::model::load(&**fs, name.strip_prefix("xmodel/")?).ok()?;
                let (tris, surfs) = vcod_common::props::bind_collision_surfs(&model);
                (!tris.is_empty()).then(|| (tris.into(), surfs.into()))
            })
        });
        self.xmodel_collision.insert(name.to_string(), tris.clone());
        self.xmodel_reads.collision.insert(name.to_string(), paths);
        tris
    }

    /// Every linked `script_model` whose xmodel has collision, where a
    /// locational trace meets it: hidden or `notSolid()`ed alike, so neither
    /// is read, but not once `delete` has unlinked it, though its slot waits
    /// (docs/research/cod11-combat.md 2.7).
    pub fn placed_script_models(&mut self, cx: &mut Cx) -> Vec<crate::game::combat::PlacedModel> {
        let origin = cx.intern_folded("origin");
        let angles = cx.intern_folded("angles");
        let vec = |v: Value| match v {
            Value::Vector(v) => glam::Vec3::from(v),
            _ => glam::Vec3::ZERO,
        };
        let mut out = Vec::new();
        for (id, name) in self.script_models(cx).iter() {
            let id = *id;
            if self.ents.get(id).is_none_or(|e| e.unlinked) {
                continue;
            }
            let Some((tris, surfs)) = self.xmodel_tris(name) else {
                continue;
            };
            let bounds = self
                .model_bounds_of(name)
                .map(|(lo, hi)| (glam::Vec3::from(lo), glam::Vec3::from(hi)));
            out.push(crate::game::combat::PlacedModel {
                id,
                origin: vec(self.get_field(cx, id, origin)),
                axis: vcod_common::props::rotation(vec(self.get_field(cx, id, angles))),
                tris,
                surfs,
                owner: None,
                takes_damage: self.script_takedamage.contains(&id),
                body: self
                    .ents
                    .get(id)
                    .and_then(|e| e.link.as_ref())
                    .is_some_and(|l| l.contents & 0x200_0000 != 0),
                bounds,
            });
        }
        out
    }

    /// [`Self::placed_script_models`]' model lookups alone, for a trace the
    /// world settled: each linked model's collision and bounds, loaded (and
    /// their reads touched) where the placing would have.
    pub fn touch_shot_models(&mut self, cx: &mut Cx) {
        for (id, name) in self.script_models(cx).iter() {
            if self.ents.get(*id).is_none_or(|e| e.unlinked) {
                continue;
            }
            if self.xmodel_tris(name).is_some() {
                self.model_bounds_of(name);
            }
        }
    }

    /// What UO's bipod muzzle trace (`trap_Trace`, mask `mask`) meets
    /// besides the world: each linked `script_model` whose contents meet
    /// the mask, as the temp box of its `r.mins`/`r.maxs` about its origin,
    /// a point unless a script gave it a box (cod11-combat.md 2.1).
    pub fn muzzle_boxes(&mut self, cx: &mut Cx, mask: i32) -> Vec<vcod_common::movetrace::ClipBox> {
        use crate::game::entity::LinkKind;
        let origin = cx.intern_folded("origin");
        let ids: Vec<(EntId, crate::game::entity::LinkShape)> = self
            .ents
            .iter_inuse()
            .filter(|(_, e)| !e.unlinked)
            .filter_map(|(id, e)| Some((id, *e.link.as_ref()?)))
            .filter(|(_, l)| l.kind == LinkKind::ScriptModel && l.contents & mask != 0)
            .collect();
        ids.into_iter()
            .map(|(id, l)| {
                let at = match self.get_field(cx, id, origin) {
                    Value::Vector(v) => glam::Vec3::from(v),
                    _ => glam::Vec3::ZERO,
                };
                vcod_common::movetrace::ClipBox {
                    entity: id.0,
                    owner: ENTITYNUM_NONE as u32,
                    mins: at + glam::Vec3::from(l.mins),
                    maxs: at + glam::Vec3::from(l.maxs),
                    contents: l.contents as u32,
                }
            })
            .collect()
    }

    /// Every in-use `script_model` with its `.model` text, in entity order:
    /// the classname and model reads behind [`Self::placed_script_models`],
    /// walked again only once a slot was spawned, freed or reached mutably
    /// (`ObjectTable::edits`), so a frame's burst of traces walks once.
    fn script_models(&mut self, cx: &mut Cx) -> ScriptModels {
        let classname = cx.intern_folded("classname");
        let model = cx.intern_folded("model");
        let slot = |host: &mut Self, cx: &Cx, f| {
            host.plain_engine_slot(cx, f)
                .map_or(0, |s| host.ents.slot_edits(s))
        };
        let edits = [
            self.ents.edits(),
            slot(self, cx, classname),
            slot(self, cx, model),
        ];
        let profile = std::ptr::from_ref(self.profile) as usize;
        if let Some((at, p, list)) = &self.script_models
            && (*at, *p) == (edits, profile)
        {
            return list.clone();
        }
        let ids: Vec<EntId> = self.ents.iter_inuse().map(|(id, _)| id).collect();
        let mut list = Vec::new();
        for id in ids {
            let Value::String(c) = self.get_field(cx, id, classname) else {
                continue;
            };
            if cx.resolve(c) != "script_model" {
                continue;
            }
            let Value::String(m) = self.get_field(cx, id, model) else {
                continue;
            };
            list.push((id, cx.resolve(m).to_string()));
        }
        // The reads above take no mutable slot, so the count still holds.
        debug_assert_eq!(edits[0], self.ents.edits());
        let list: ScriptModels = list.into();
        self.script_models = Some((edits, profile, list.clone()));
        list
    }

    /// What a round, a swing or a missile's locational trace meets besides
    /// the world and the bodies: every script model, then on United
    /// Offensive every vehicle's hull (combat doc, 2.7).
    pub fn shot_models(&mut self, cx: &mut Cx) -> Vec<crate::game::combat::PlacedModel> {
        let p = crate::tick_profile::phase("models/script");
        let mut out = self.placed_script_models(cx);
        drop(p);
        let _p = crate::tick_profile::phase("models/vehicles");
        out.extend(crate::game::vehicle::placed_models(self, cx));
        out
    }

    /// What one victim's `CanDamage` traces meet besides the world and the
    /// bodies: every script model but the victim, and on United Offensive
    /// every vehicle's hull but the victim's own and one it drives, the
    /// victim being the traces' pass entity (docs/research/coduo-vehicles.md
    /// 13).
    pub fn blast_models(
        &mut self,
        cx: &mut Cx,
        victim: EntId,
    ) -> Vec<crate::game::combat::PlacedModel> {
        let mut out = self.placed_script_models(cx);
        out.retain(|m| m.id != victim);
        out.extend(
            crate::game::vehicle::placed_models(self, cx)
                .into_iter()
                .filter(|m| m.id != victim && m.owner != Some(victim.0)),
        );
        out
    }

    /// What `ClientEndFrame` stores in `slot`'s `ps.speed`: 1.1's
    /// `(int)g_speed.value` (game.mp 0x41100), 1.5's and UO's `maxspeed`
    /// (1.5b 0x3ada8, UO 0x4329f).
    pub fn client_speed(&self, slot: usize) -> i32 {
        if self.profile.speed_off_maxspeed {
            self.clients.get(slot).map(|c| c.max_speed).unwrap_or(0)
        } else {
            crate::game::builtins::cvar::atof(self.cvars.get("g_speed")) as i32
        }
    }

    /// What `ClientEndFrame` stores in every playing body's `ps.gravity`:
    /// `(int)g_gravity.value`, truncated, on all three servers (1.1d
    /// game.mp 0x410aa-0x410cc, cod15-movement.md "ps.gravity").
    pub fn client_gravity(&self) -> i32 {
        crate::game::builtins::cvar::atof(self.cvars.get("g_gravity")) as i32
    }

    /// The movement cvars every body's pmove reads, its `vmCvar.integer`s
    /// (cod11-mantle.md, "The ladder yaw cap"; coduo-movement.md 1, 7).
    pub fn bg_cvars(&self) -> vcod_common::pmove::BgCvars {
        vcod_common::pmove::BgCvars::from_cvars(|n| {
            self.cvars.lookup(n).map(|(_, v, _)| v.to_owned())
        })
    }

    /// The name `G_ShaderIndex` indexes: CoD2's lowercases it first
    /// (cod2_lnxded 0x811d44a, `I_strlwr`; cod2-protocol.md 15.3), 1.1's
    /// keeps the script's spelling.
    pub fn shader_name(&self, name: &str) -> String {
        if self.profile.lowercase_shaders {
            name.to_ascii_lowercase()
        } else {
            name.to_string()
        }
    }

    /// Queues `op` for the client's sim and applies it to the host's mirror
    /// now. Every weapon op goes through here; a push straight onto
    /// `client_weapon_ops` leaves the mirror stale for the rest of the frame.
    pub fn weapon_op(&mut self, slot: usize, op: WeaponOp) {
        if let Some(a) = self.clients.get_mut(slot).map(|c| &mut c.ammo) {
            a.apply(op);
        }
        self.client_weapon_ops.push((slot, op));
    }

    /// The builtins this level's game version answers.
    pub fn builtins(&self) -> &'static BuiltinSet {
        (self.profile.builtins)()
    }

    /// Runs `profile`'s rules and tables from here on: a test's switch of
    /// version on a host built for another.
    pub fn set_profile(&mut self, profile: &'static crate::game::profile::HostProfile) {
        if profile.game != self.profile.game {
            self.ext = HostExt::of(profile);
        }
        self.profile = profile;
        self.defs = profile.defs;
    }

    /// CoD2's state, `None` on another game's host: the way in for code
    /// When `slot` last relayed a voice frame (CoD2 and CoD4), `None` on
    /// CoD1 or before any.
    pub fn last_voice_time(&self, slot: usize) -> Option<i32> {
        match &self.ext {
            HostExt::Cod1 => None,
            HostExt::Cod2(c) => c.clients.get(slot)?.last_voice_time,
            HostExt::Cod4(c) => c.clients.get(slot)?.last_voice_time,
        }
    }

    /// `G_BroadcastVoice`'s stamp of the talker's `lastVoiceTime`.
    pub fn voice_talked(&mut self, slot: usize) {
        let now = Some(self.level_time_ms);
        let last = match &mut self.ext {
            HostExt::Cod1 => None,
            HostExt::Cod2(c) => c.clients.get_mut(slot).map(|c| &mut c.last_voice_time),
            HostExt::Cod4(c) => c.clients.get_mut(slot).map(|c| &mut c.last_voice_time),
        };
        if let Some(last) = last {
            *last = now;
        }
    }

    /// `irand` off the generator a game's script draws from: CoD2's
    /// `holdrand` beside its other draws (cod2-combat.md 2.6.1), else
    /// CoD1's.
    pub fn script_irand(&mut self, min: i32, max: i32) -> i32 {
        match &self.ext {
            HostExt::Cod2(c) => c.rand.irand(min, max),
            _ => self.holdrand.irand(min, max),
        }
    }

    /// [`Self::script_irand`]'s `flrand`.
    pub fn script_flrand(&mut self, min: f32, max: f32) -> f32 {
        match &self.ext {
            HostExt::Cod2(c) => c.rand.flrand(min, max),
            _ => self.holdrand.flrand(min, max),
        }
    }

    /// every game shares.
    pub fn as_cod2(&self) -> Option<&Cod2HostState> {
        match &self.ext {
            HostExt::Cod2(c) => Some(c),
            _ => None,
        }
    }

    /// [`Self::as_cod2`], mutable.
    pub fn as_cod2_mut(&mut self) -> Option<&mut Cod2HostState> {
        match &mut self.ext {
            HostExt::Cod2(c) => Some(c),
            _ => None,
        }
    }

    /// CoD4's state, `None` on another game's host.
    pub fn as_cod4(&self) -> Option<&crate::game::cod4::Cod4HostState> {
        match &self.ext {
            HostExt::Cod4(c) => Some(c),
            _ => None,
        }
    }

    /// [`Self::as_cod4`], mutable.
    pub fn as_cod4_mut(&mut self) -> Option<&mut crate::game::cod4::Cod4HostState> {
        match &mut self.ext {
            HostExt::Cod4(c) => Some(c),
            _ => None,
        }
    }

    /// CoD2's state; panics on another game's host. Only CoD2's own
    /// modules call it, where the builtin table or the level proves the
    /// game (`shared_code_reaches_game_state_without_panicking`); shared
    /// code takes [`Self::as_cod2`].
    pub fn cod2(&self) -> &Cod2HostState {
        match &self.ext {
            HostExt::Cod2(c) => c,
            _ => panic!("CoD2 host state on a non-CoD2 host"),
        }
    }

    /// [`Self::cod2`], mutable.
    pub fn cod2_mut(&mut self) -> &mut Cod2HostState {
        match &mut self.ext {
            HostExt::Cod2(c) => c,
            _ => panic!("CoD2 host state on a non-CoD2 host"),
        }
    }

    /// CoD4's state; panics on another game's host. As [`Self::cod2`],
    /// for CoD4's own modules only.
    pub fn cod4(&self) -> &crate::game::cod4::Cod4HostState {
        match &self.ext {
            HostExt::Cod4(c) => c,
            _ => panic!("CoD4 host state on a non-CoD4 host"),
        }
    }

    /// [`Self::cod4`], mutable.
    pub fn cod4_mut(&mut self) -> &mut crate::game::cod4::Cod4HostState {
        match &mut self.ext {
            HostExt::Cod4(c) => c,
            _ => panic!("CoD4 host state on a non-CoD4 host"),
        }
    }

    /// The `script_struct` blocks the spawn pass keeps
    /// (`HostProfile::script_structs`), on the game that keeps them.
    pub fn script_structs_mut(&mut self) -> &mut Vec<Vec<(String, String)>> {
        match &mut self.ext {
            HostExt::Cod2(c) => &mut c.script_structs,
            HostExt::Cod4(c) => &mut c.script_structs,
            HostExt::Cod1 => panic!("script_struct blocks on a CoD1 host"),
        }
    }

    /// An engine callback's arguments as the game passes them, `name` the
    /// `_callbacksetup` function. CoD2's damage callback takes a tenth,
    /// `timeOffset`, and the killed callback two more, `timeOffset` and
    /// `deathAnimDuration` (cod2_lnxded `Scr_PlayerDamage` 0x81183b8,
    /// `Scr_PlayerKilled` 0x8118492; cod2-gsc-diff.md 4.1), off
    /// [`Cod2HostState::callback`].
    pub fn callback_args(&self, name: &str, mut args: Vec<Value>) -> Vec<Value> {
        if self.profile.callback_extra_args {
            let c = match &self.ext {
                HostExt::Cod2(c) => c.callback,
                HostExt::Cod4(c) => c.callback,
                HostExt::Cod1 => Cod2CallbackArgs::default(),
            };
            match name {
                "CodeCallback_PlayerDamage" => args.push(Value::Int(c.time_offset)),
                "CodeCallback_PlayerKilled" => {
                    args.push(Value::Int(c.time_offset));
                    args.push(Value::Int(c.death_anim_duration));
                }
                _ => {}
            }
        }
        args
    }

    /// The Radiant key `G_ParseField` stores on the script struct: CoD2's
    /// parsed `radiant/keys.txt`, else 1.1's compiled-in list.
    pub fn radiant_key(&self, folded: &str) -> Option<fields::FieldType> {
        match &self.radiant_keys {
            Some(keys) => keys.get(folded).copied(),
            None => fields::radiant_key(folded),
        }
    }

    pub fn new(
        profile: &'static crate::game::profile::HostProfile,
        configstrings: Vec<String>,
    ) -> GameHost {
        let allocators =
            Allocators::seeded(&configstrings, &vcod_common::net::protocol::PROTOCOL_V1.cs);
        let mut ents = ObjectTable::new();
        // CoD2's `G_Spawn` keeps a freed slot 500 ms, so the map's freed
        // blocks still take numbers (cod2-protocol.md 15.1).
        if let Some(ms) = profile.ent_reuse_after_ms {
            ents.set_reuse_after(ms);
        }
        GameHost {
            configstrings: crate::configstrings::ConfigStrings::new(configstrings),
            ents,
            client_events: Vec::new(),
            client_commands: Default::default(),
            client_spawns: Vec::new(),
            test_clients: TestClients::default(),
            clients: vec![HostClient::default(); MAX_CLIENTS],
            engine_slots: MAX_CLIENTS,
            client_weapon_ops: Vec::new(),
            complaint_drop: None,
            trigger_fires: Vec::new(),
            archive_on: false,
            engine_notifies: Vec::new(),
            brush_links: 0,
            dobj_updates: Vec::new(),
            client_sim_ops: Vec::new(),
            client_link_ops: Vec::new(),
            weapons: std::rc::Rc::new(crate::weapons::WeaponTable::empty()),
            allocators,
            cvars: crate::cvars::Cvars::new(),
            timeout: Default::default(),
            vote: Default::default(),
            frozen: false,
            world: None,
            area: crate::area::AreaTree::unbounded(),
            rng: crate::engine::core::LibcRand::xorshift(RNG_SEED),
            holdrand: vcod_common::rng::HoldRand(RNG_SEED as u32),
            spawn_pins: None,
            script_log: Vec::new(),
            game_log: Vec::new(),
            level_time_ms: 0,
            initializing: true,
            dobj_time_ms: 0,
            dobj_posed: vec![Default::default(); MAX_CLIENTS],
            level_latch: LevelLatch::None,
            pers_carry: Vec::new(),
            console: Vec::new(),
            items: crate::items::Items::default(),
            defs: profile.defs,
            profile,
            memo: AtomMemo::default(),
            radiant_keys: None,
            ext: HostExt::of(profile),
            client_name_mode: builtins::cvar::ClientNameMode::default(),
            fs: None,
            assets: None,
            turrets: std::collections::HashMap::new(),
            misc_spawners: std::collections::HashSet::new(),
            vehicles: crate::game::vehicle::Vehicles::default(),
            script_takedamage: Default::default(),
            looped_fx: std::collections::HashMap::new(),
            turret_ops: Vec::new(),
            temp_entities: Vec::new(),
            bodies: crate::game::bodies::BodyQueue::new(crate::game::bodies::BODY_QUEUE_SIZE),
            missiles: crate::game::missile::Missiles::default(),
            barrages: Vec::new(),
            movers: crate::game::mover::Movers::default(),
            game_error: None,
            links: crate::game::link::Links::default(),
            triggers: crate::game::trigger::Triggers::default(),
            model_bounds: Vec::new(),
            model_brushes: Vec::new(),
            ignore_radius_damage: false,
            radius_ignore_active: false,
            blasts: Vec::new(),
            blast_noises: Vec::new(),
            objective_noises: Vec::new(),
            quick_calls: Vec::new(),
            save_persist: false,
            team_scores: [0, 0],
            ranks_dirty: false,
            objectives: [empty_objective(); MAX_OBJECTIVES],
            xmodel_collision: HashMap::new(),
            xmodel_bounds: HashMap::new(),
            xmodel_reads: ModelReads::default(),
            xmodel_untouched: ModelReads::default(),
            script_models: None,
            ent_arrays: EntArrays::default(),
            drop_ring: Default::default(),
            anims: None,
            hit_rigs: Default::default(),
            test_item_lift: None,
            tracer_pins: Default::default(),
            item_draw_pins: Default::default(),
            team_counts: (0, 0),
            barrage_pins: Default::default(),
        }
    }

    /// One client's copy of the table, stepped the way the filter inlined in
    /// `G_RunFrame` steps it: a record whose state is 0, or whose team is set
    /// and is not the client's, contributes its state alone, and every other
    /// one is copied whole (docs/research/cod11-gsc-object-model.md 23.3).
    /// That is why a deleted slot keeps the icon and origin an earlier frame
    /// copied over.
    pub fn objectives_for(&mut self, slot: usize, team: i32) -> [Objective; MAX_OBJECTIVES] {
        let table = self.objectives;
        let Some(copy) = self.clients.get_mut(slot).map(|c| &mut c.objectives) else {
            return [Objective::default(); MAX_OBJECTIVES];
        };
        for (dst, src) in copy.iter_mut().zip(table) {
            if src.state == 0 || (src.team_num != 0 && src.team_num != team) {
                dst.state = 0;
            } else {
                *dst = src;
            }
        }
        *copy
    }

    /// A client's copy back to the zeroed `gclient_t` the connect gives it.
    pub fn reset_client_objectives(&mut self, slot: usize) {
        if let Some(c) = self.clients.get_mut(slot) {
            c.objectives = [Objective::default(); MAX_OBJECTIVES];
        }
    }

    /// `ExitLevel`'s first pass (map-cycle doc, section 2): every connected
    /// client's `score` back to 0. It writes the field rather than calling
    /// the setter, so the ranks are not dirtied and the outgoing level
    /// pushes no last scoreboard.
    ///
    /// The second pass, which demotes each connected client to the
    /// "connecting" state, has no counterpart here: nothing between this and
    /// the `map_rotate` the same builtin queues reads a connection state, so
    /// the demotion would be invisible on the wire.
    pub fn zero_client_scores(&mut self) {
        let i = fields::score_index();
        for slot in 0..MAX_CLIENTS {
            if let Some(c) = self
                .ents
                .by_number_mut(slot as u32)
                .and_then(|e| e.client.as_mut())
            {
                c[i] = Value::Int(0);
            }
        }
    }

    /// A weapon's 1-based wire index: [`crate::defs::Defs::weapon_index`]'s
    /// fixed list on CoD1; on CoD2 `G_GetWeaponIndexForName`, which loads
    /// and appends a weapon not yet named (`builtins::cod2::register_weapon`).
    pub fn weapon_index(&mut self, name: &str) -> Option<usize> {
        match self.profile.weapons {
            WeaponNumbering::Registered => builtins::cod2::register_weapon(self, name),
            WeaponNumbering::Fixed => self.defs.weapon_index(name),
        }
    }

    /// The weapon at a 1-based wire index, as [`GameHost::weapon_index`]
    /// numbers them.
    pub fn weapon_name(&self, index: usize) -> Option<String> {
        match self.profile.weapons {
            WeaponNumbering::Registered => {
                self.as_cod2()?.weapons.get(index.checked_sub(1)?).cloned()
            }
            WeaponNumbering::Fixed => self.defs.weapon_name(index).map(str::to_string),
        }
    }

    /// `RegisterItem` (0x4e504): the registration bit, the alt-fire link,
    /// the item's own two model fields and configstring 8. Every caller
    /// goes through here rather than `Items::register`, so an item takes
    /// its model slots wherever it is registered: at spawn for a placed
    /// weapon, in `precacheItem` for the script's own list.
    ///
    /// A chained alt mode gets the same model pair as the item itself,
    /// which retail may not: it reads a different struct there (object
    /// model doc, section 15, M3). No stock alt-fire file carries a model
    /// the base does not, so the two readings cannot be told apart.
    ///
    /// A new item past `level.initializing` is a script error
    /// (`Scr_Error` at 0x4e577; UO and 1.5b the same).
    pub fn register_item(&mut self, name: &str) -> Result<(), ErrorKind> {
        // CoD2's `RegisterItem` of a weapon is `G_GetWeaponIndexForName`.
        if self.profile.weapons == WeaponNumbering::Registered {
            builtins::cod2::register_weapon(self, name);
            return Ok(());
        }
        let registered = self
            .items
            .register(name, &self.weapons, self.initializing)
            .map_err(ErrorKind::Custom)?;
        for item in registered {
            for model in
                crate::items::item_models(self.defs, self.fs.as_deref().map(|f| f as _), item)
            {
                if let Err(e) =
                    self.allocators
                        .index(&mut self.configstrings, CsRange::Model, &model)
                {
                    log::warn!("gsc: item model {model:?} not indexed: {e:?}");
                }
            }
        }
        self.configstrings.set(8, self.items.bitstring());
        Ok(())
    }

    /// Registers `names` as a level's precache would, for a test that hands
    /// a player weapons without going through `giveWeapon`.
    #[cfg(test)]
    pub fn precache_items_for_test(&mut self, names: &[&str]) {
        let was = std::mem::replace(&mut self.initializing, true);
        for name in names {
            self.register_item(name).unwrap();
        }
        self.initializing = was;
    }

    /// A uniform draw in `[0, 1)` off [`Self::rng`] (`LibcRand::unit`).
    pub fn rand_unit(&mut self) -> f32 {
        self.rng.unit()
    }

    /// One `rand()` off [`Self::rng`]; the pickup's `dropAmmoMin..Max`
    /// draw uses it.
    pub fn rand_int(&mut self) -> i32 {
        self.rng.rand()
    }

    /// The host half of `TeleportPlayer` (1.1d 0x51380, combat doc 14.7):
    /// `r.currentOrigin` a unit above `origin`, and a client the tree held
    /// unlinked and linked again there with the box and contents it had.
    fn teleport_client_link(&mut self, slot: usize, origin: [f32; 3]) {
        let origin = [origin[0], origin[1], origin[2] + 1.0];
        if let crate::game::fields::Route::Engine { slot: field, .. } =
            crate::game::fields::route_entity("origin")
            && let Some(e) = self
                .ents
                .by_number_mut(slot as u32)
                .filter(|e| e.client.is_some())
        {
            e.engine[field] = Value::Vector(origin);
        }
        if self.area.last_link(slot as u32).is_none() {
            return;
        }
        let contents = self.area.contents(slot as u32);
        self.area.unlink(slot as u32);
        let playing = !self.clients[slot].vitals.dead;
        self.link_client(slot, origin, self.client_box(slot), contents, playing);
        self.clients[slot].link_origin = origin;
    }

    /// Free an entity and everything the host hangs off it. Retail's
    /// `G_FreeEntity` unlinks the entity, which is what takes a submodel's
    /// brushes out of the clip and a trigger out of the touch pass, so the
    /// three have one entry point here rather than three call sites each.
    pub fn free_entity(&mut self, id: EntId) {
        self.temp_entities.retain(|t| t.id != id);
        self.misc_spawners.remove(&id);
        // `G_FreeTurret` (turrets doc 8): a manned gun lets its gunner go
        // before the record goes. `TeleportPlayer`'s link and origin happen
        // here, in the freeing thread; the sim half waits for
        // `ClientEndFrame`.
        if let Some(mut rec) = self.turrets.remove(&id)
            && let Some((slot, origin, stance)) = crate::game::turret::release(&mut rec)
        {
            if matches!(self.ext, HostExt::Cod1) {
                self.teleport_client_link(slot, origin);
            }
            self.turret_ops
                .push(crate::game::turret::TurretOp::Release {
                    slot,
                    origin,
                    stance,
                });
        }
        // `G_FreeVehicle`: the sound-blend entities join the free list
        // ahead of the vehicle.
        crate::game::vehicle::free(self, id);
        self.missiles.free_vehicle_refs(id);
        if let HostExt::Cod4(c) = &mut self.ext {
            c.missiles.retain(|m| m.id != id);
        }
        self.triggers.remove(id);
        self.looped_fx.remove(&id);
        self.script_takedamage.remove(&id);
        // `G_FreeEntity` unlinks (0x66aab).
        if self.ents.get(id).is_some_and(|e| e.client.is_none()) {
            self.area.unlink(id.0);
        }
        self.unlink_world_copy(id);
        // A mover's row goes with the entity rather than a frame later: the
        // number is on the free list from here, and the next entity to take
        // it would start out on the dead one's trajectory.
        self.movers.forget(id);
        self.links.forget(id);
        self.free_ground_refs(id.0);
        // A corpse `cloneplayer` handed to script leaves the queue with it.
        if self.ents.get(id).is_some() {
            self.bodies.free(id.0);
        }
        self.ents.free(id);
        // `G_FreeEntity` lets the children go where they stand
        // (0x669f1..0x66a9e), so a child later in the entity pass is never
        // re-anchored on a freed parent.
        crate::game::link::prune(self);
    }

    /// `G_FreeEntity`'s sweep (game.mp 0x66ad1..0x66b13; 1.5b's and UO's
    /// `G_FreeEntityRefs`, turrets doc 8): every entity in
    /// use whose `s.groundEntityNum` names the freed number reads 1023 from
    /// then on. A script model or a turret holds `G_Spawn`'s 0, entity 0,
    /// so the first client's disconnect turns them all (protocol doc,
    /// "The static fields"). A player's comes off its playerstate instead.
    pub fn free_ground_refs(&mut self, num: u32) {
        let num = num as i32;
        for e in self.ents.iter_inuse_mut() {
            if e.ground == num {
                e.ground = ENTITYNUM_NONE;
            }
            if let Some(item) = e.item.as_mut()
                && item.ground == num
            {
                item.ground = ENTITYNUM_NONE;
            }
        }
        self.missiles.free_ground_refs(num);
    }

    /// Every due think at once, each `ThinkFn::Free` routed through
    /// `free_entity`. The `delete` builtin and an evicted drop both schedule
    /// the free, so this is the path a deleted trigger's row is dropped on.
    /// The server runs [`GameHost::run_entity_think`] on each entity's turn
    /// instead; this is for tests and callers with no entity pass.
    pub fn run_entity_thinks(&mut self, _cx: &mut Cx, now_ms: i32) {
        for (id, think) in self.ents.run_thinks(now_ms) {
            self.finish_think(id, think);
        }
    }

    /// `G_TempEntity` (0x67938): the event takes its number from `G_Spawn`
    /// (0x67947), so it shares the free list with every script spawn
    /// (combat doc 14.7.3). Dropped when the table is full.
    pub fn add_temp_entity(&mut self, cx: &mut Cx, te: crate::game::temp_entity::TempEntity) {
        match self.ents.spawn(cx) {
            Ok(id) => self.temp_entities.push(crate::game::temp_entity::LiveTemp {
                id,
                born_ms: self.level_time_ms,
                te,
            }),
            Err(e) => log::warn!("temp entity {} dropped: {e:?}", te.event),
        }
    }

    /// `G_RunEntity`'s `freeAfterEvent` arm (0x502f9..0x50363) for `id`, on
    /// its turn: a temp entity is freed once `level.time` is more than 300
    /// ms past its event, and runs nothing else either way. Returns whether
    /// `id` is a temp entity.
    pub fn run_temp_entity(&mut self, id: EntId, now_ms: i32) -> bool {
        let Some(t) = self.temp_entities.iter().find(|t| t.id == id) else {
            return false;
        };
        if now_ms.wrapping_sub(t.born_ms) > crate::game::temp_entity::EVENT_VALID_MS {
            self.free_entity(id);
        }
        true
    }

    /// `G_BarrageThink` on a barrage's turn in the entity pass: its temp
    /// events and shells, or its free once both counts ran out. Returns
    /// whether `id` is a barrage.
    pub fn run_barrage(&mut self, cx: &mut Cx, id: EntId, now_ms: i32) -> bool {
        let Some(i) = self.barrages.iter().position(|b| b.id == id) else {
            return false;
        };
        let b = &mut self.barrages[i];
        if b.done {
            if now_ms >= b.next_think_ms {
                self.barrages.remove(i);
                self.free_entity(id);
            }
            return true;
        }
        let (rng, hold) = (&mut self.rng, &mut self.holdrand);
        let Some(mut outs) = b.think(now_ms, hold, || rng.unit()) else {
            return true;
        };
        for out in &mut outs {
            if let crate::game::artillery::Out::Incoming(at) = out
                && let Some(pin) = self.barrage_pins.pop_front()
            {
                *at = pin;
            }
        }
        let b = self.barrages[i].clone();
        for out in outs {
            self.add_temp_entity(
                cx,
                crate::game::artillery::temp_entity(&out, b.explosion_type),
            );
            if let crate::game::artillery::Out::Incoming(at) = out {
                let shell = crate::game::missile::Shell {
                    drop_at_ms: Some(now_ms + crate::game::artillery::DROP_DELAY_MS),
                    speed: b.speed,
                    damage: b.damage,
                    vehicle: None,
                };
                if let Err(e) = self.missiles.fire_artillery(
                    &mut self.ents,
                    cx,
                    b.owner,
                    b.weapon,
                    crate::game::artillery::drop_point(at),
                    shell,
                    b.explosion_type,
                    now_ms,
                ) {
                    log::warn!("an artillery shell was not spawned: {e:?}");
                }
            }
        }
        true
    }

    /// `G_RunThink` for `id` on its turn in the entity pass. Returns a think the host cannot run without
    /// the script context (`ThinkFn::MiscSpawner`) for the entity pass.
    #[must_use]
    pub fn run_entity_think(&mut self, id: EntId, now_ms: i32) -> Option<ThinkFn> {
        let think = self.ents.run_think(id, now_ms)?;
        self.finish_think(id, think);
        (think == ThinkFn::MiscSpawner).then_some(think)
    }

    fn finish_think(&mut self, id: EntId, think: ThinkFn) {
        match think {
            ThinkFn::Free => self.free_entity(id),
            ThinkFn::ClearOwner
            | ThinkFn::RespawnItem
            | ThinkFn::FinishSpawningItem
            | ThinkFn::Concussive(_)
            | ThinkFn::HurtLife(_)
            | ThinkFn::MultiWait
            | ThinkFn::MiscSpawner => {}
        }
    }

    /// The second entity `G_ExplodeMissile` spawns after its blast
    /// (0x53f6f): unlinked and never sent, it holds a number off the free
    /// list until `Concussive_think` frees it, 700 ms on (combat doc 13.2,
    /// 14.7 "Entity numbers").
    pub fn spawn_concussive(&mut self, cx: &mut Cx) {
        use crate::game::entity::CONCUSSIVE_THINK_MS;
        let Ok(id) = self.ents.spawn(cx) else {
            return;
        };
        let now = self.level_time_ms;
        self.ents.schedule(
            id,
            ThinkFn::Concussive(now + CONCUSSIVE_LIFE_MS),
            now + CONCUSSIVE_THINK_MS,
        );
    }

    /// `turret_think` (0x5328c, turrets doc 9) for a gun nobody mans, on its
    /// turn in the entity pass: the loop sound runs out, the firing bit
    /// clears and the barrel walks home. A manned gun's frame is
    /// `ScriptRuntime::turret_think_client`.
    pub fn run_turret_think(&mut self, id: EntId) {
        use crate::game::turret::{loop_tick, slew_home, sound_indices};
        let Some(rec) = self.turrets.get_mut(&id) else {
            return;
        };
        if self.profile.combat.turret_heat && crate::game::turret::heat_tick(rec) {
            self.engine_notifies.push((id, "overheating", Vec::new()));
            if let Some(ent) = self.ents.get_mut(id) {
                ent.events
                    .add(vcod_common::net::event_ids::EV_UO_OVERHEATING, 0);
            }
        }
        let Some(rec) = self.turrets.get_mut(&id) else {
            return;
        };
        if rec.owner.is_some() {
            return;
        }
        if let Some(at) = rec.init_at {
            if self.level_time_ms < at {
                return;
            }
            // `turret_think_init`'s own frame measures the rest pitch and
            // moves nothing.
            rec.init_at = None;
            return;
        }
        let (loop_index, stop_index) =
            sound_indices(rec, &self.configstrings, self.allocators.layout());
        let (loop_sound, stop) = loop_tick(rec, loop_index, self.frozen);
        rec.firing = false;
        if self.profile.game == vcod_common::game::Game::Cod4 {
            crate::game::cod4::slew_home_x87(rec);
        } else {
            slew_home(rec);
        }
        if let Some(ent) = self.ents.get_mut_quiet(id) {
            ent.loop_sound = loop_sound;
            if stop {
                ent.events
                    .add(crate::game::script::EV_SOUND_ALIAS, stop_index);
            }
        }
    }

    /// The three HUD fields whose retail setter is not a plain store, and
    /// `None` for every other name so the caller falls through to the
    /// generic path. `color` (0x4b03c) and `alpha` (0x4c1fc) write byte
    /// lanes of one packed word; `label` (0x4c400) takes a localized string
    /// and stores what `G_LocalizedStringIndex` answers.
    fn set_hud_field(
        &mut self,
        cx: &Cx,
        ent: EntId,
        field: Atom,
        value: Value,
    ) -> Option<Result<(), ErrorKind>> {
        // CoD4's `glowcolor` and `glowalpha` pack a word of their own as
        // `color` and `alpha` do (cod4_lnxded's rows share offset 0x84).
        let cod4 = self.profile.game == vcod_common::game::Game::Cod4;
        let byte = if cod4 {
            fields::hud_color_byte_cod4
        } else {
            fields::hud_color_byte
        };
        let lane = |v: Value| match v {
            Value::Int(i) => Some(byte(i as f32)),
            Value::Float(f) => Some(byte(f)),
            _ => None,
        };
        let packed = match cx.resolve_folded(field) {
            "glowcolor" | "glowalpha" if cod4 => "glowcolor",
            _ => "color",
        };
        let route = self.packed_hud_route();
        let old_word = |host: &Self| {
            host.ents
                .get(ent)
                .map_or(0, |e| hud_color_word(e, route(packed)))
        };
        let word = match cx.resolve_folded(field) {
            n @ ("color" | "glowcolor") if n == "color" || cod4 => {
                let Value::Vector(v) = value else {
                    return Some(Err(ErrorKind::BadType("color takes a vector")));
                };
                let old = old_word(self);
                (old & 0xff00_0000) | byte(v[0]) | (byte(v[1]) << 8) | (byte(v[2]) << 16)
            }
            n @ ("alpha" | "glowalpha") if n == "alpha" || cod4 => {
                let Some(a) = lane(value) else {
                    return Some(Err(ErrorKind::BadType("alpha takes a number")));
                };
                let old = old_word(self);
                (old & 0x00ff_ffff) | (a << 24)
            }
            "label" => {
                let (Value::String(a) | Value::Localized(a)) = value else {
                    return Some(Err(ErrorKind::BadType("label takes a string")));
                };
                let name = cx.resolve(a).to_string();
                let index = match self.allocators.localized_index(
                    &mut self.configstrings,
                    &name,
                    self.initializing,
                ) {
                    Ok(i) => i,
                    Err(e) => return Some(Err(e)),
                };
                return Some(self.store_hud_slot(ent, "label", Value::Int(index)));
            }
            _ => return None,
        };
        Some(self.store_hud_slot(ent, packed, Value::Int(word as i32)))
    }

    /// One HUD engine slot by name, for the setters that compute their own
    /// stored value.
    fn store_hud_slot(&mut self, ent: EntId, name: &str, v: Value) -> Result<(), ErrorKind> {
        let Route::Engine { slot, .. } = (self.packed_hud_route())(name) else {
            return Err(ErrorKind::BadType("no such HUD field"));
        };
        let Some(e) = self.ents.get_mut(ent) else {
            return Err(ErrorKind::BadType("no such entity"));
        };
        e.engine[slot] = v;
        Ok(())
    }
}

impl GameHost {
    /// `G_LogPrintf`: `text` queued with `level.time` for `games_mp.log`
    /// (`engine::gamelog`).
    pub fn log_printf(&mut self, text: String) {
        self.game_log.push((self.level_time_ms, text));
    }

    /// Whether the log lines take 1.1's forms (`HostProfile::log_1_1_lines`).
    pub fn logs_1_1(&self) -> bool {
        self.profile.log_1_1_lines
    }

    /// The route the packed HUD setters store through: CoD4's own table,
    /// CoD1's slots for the others (CoD2's `color` and `label` share them).
    fn packed_hud_route(&self) -> fn(&str) -> Route {
        if self.profile.game == vcod_common::game::Game::Cod4 {
            self.profile.route_hud
        } else {
            fields::route_hud
        }
    }
}

/// The packed RGBA word behind `color` and `alpha` (CoD4's `glowcolor` and
/// `glowalpha` too), both of which share one engine slot because they share
/// `hudelem_t+0x1c`; `route` is the word's field's route.
fn hud_color_word(e: &crate::game::entity::GEntity, route: Route) -> u32 {
    match route {
        Route::Engine { slot, .. } => match e.engine[slot] {
            Value::Int(i) => i as u32,
            _ => 0,
        },
        _ => 0,
    }
}

/// A uniform draw in `[0, 1)` off [`vcod_common::rng::xorshift`]'s whole
/// word: the xorshift `LibcRand`'s, and the bots' own streams'.
pub fn rand_unit(state: &mut u64) -> f32 {
    unit_of(vcod_common::rng::xorshift(state))
}

/// [`rand_unit`] off one generator word.
fn unit_of(x: u64) -> f32 {
    // The top 2^39 words round to 2^64 as f32: held under 1, which leaves
    // every other draw as it was.
    (u64_to_f32(x) / u64::MAX as f32).min(f32::from_bits(0x3f7f_ffff))
}

/// `x as f32` without a `u64` to `f32` cast: LLVM 23's instruction selection
/// for x86_64-pc-windows-msvc ran out of memory on `combat::aim_end` with
/// `rand_unit`'s cast inlined into it. Above `i64::MAX` the halving keeps the
/// low bit (round to odd), so the signed cast rounds as the unsigned one.
fn u64_to_f32(x: u64) -> f32 {
    match i64::try_from(x) {
        Ok(v) => v as f32,
        Err(_) => ((x >> 1 | x & 1) as i64 as f32) * 2.0,
    }
}

/// A glibc-`rand()`-shaped draw, `0..=0x7fff_ffff`.
pub fn rand_int(state: &mut u64) -> i32 {
    (vcod_common::rng::xorshift(state) >> 33) as i32 & 0x7fff_ffff
}

/// The field read through its route alone ([`GameHost::read_routed`]),
/// on the entity `e` is.
fn read_route(
    ext: &HostExt,
    cx: &mut Cx,
    ent: EntId,
    e: &crate::game::entity::GEntity,
    field: Atom,
    route: Route,
) -> Value {
    match route {
        Route::Engine {
            slot,
            ty: FieldType::Enum(names),
        } => match e.engine[slot] {
            Value::Int(i) => match names.get(i as usize) {
                Some(n) => Value::String(cx.intern_exact(n)),
                None => Value::Undefined,
            },
            other => other,
        },
        // `Scr_GetGenericField`'s type-8 arm (0x6248c) reads the model
        // byte through `G_ModelName`, so a model never set reads model
        // configstring 0, "".
        Route::Engine {
            slot,
            ty: FieldType::ModelIndex,
        } => match e.engine[slot] {
            Value::Undefined => Value::String(cx.intern_exact("")),
            other => other,
        },
        // `Scr_GetGenericField` reads an int, float or vector straight
        // out of the zeroed `gentity_t` (object model doc, section 4):
        // never undefined.
        Route::Engine { slot, ty } if ent.0 < FIRST_HUD_ELEM => match (e.engine[slot], ty) {
            (Value::Undefined, FieldType::Int) => Value::Int(0),
            (Value::Undefined, FieldType::Float) => Value::Float(0.0),
            (Value::Undefined, FieldType::Vector) => Value::Vector([0.0; 3]),
            (v, _) => v,
        },
        Route::Engine { slot, .. } => e.engine[slot],
        // `e.client` is `Some` only for an entity `spawn_client` made:
        // that is the real test, not a number range that would merely
        // coincide with it. Retail errors on a null `ent->client`; a
        // read has no error channel, so a client-less entity reads
        // undefined and the write path carries the error.
        Route::Client(i) => match &e.client {
            Some(c) if i == fields::archive_time_index() => {
                Value::Float(archive_time_seconds(archive_time_ms(c[i])))
            }
            Some(c) => c[i],
            // CoD4 reaches the client fields only for a client: on any
            // other entity `pers` and `maxhealth` are its own (the
            // helicopter's, cod4-gsc.md 3.2).
            None if matches!(ext, HostExt::Cod4(_)) => cx.get_field(e.script, field),
            None => Value::Undefined,
        },
        Route::Script => {
            let v = cx.get_field(e.script, field);
            if v == Value::Undefined {
                cx.touch_field(e.script, field);
            }
            v
        }
    }
}

/// A script field's write: undefined removes the variable, as retail's
/// does (the read leaves one, `read_route`; `scriptUsage` counts both,
/// cod11-server-handshake.md "Console commands over rcon").
fn store_script(cx: &mut Cx, s: vcod_gsc::StructId, field: Atom, value: Value) {
    match value {
        Value::Undefined => cx.clear_field(s, field),
        v => cx.set_field(s, field, v),
    }
}

impl Host for GameHost {
    fn builtin(
        &mut self,
        cx: &mut Cx,
        name: Atom,
        recv: Option<Target>,
        args: &[Value],
    ) -> Result<Value, ErrorKind> {
        match self.memo.builtin(self.profile, cx, name) {
            // A set's own handlers reach its game's state through the
            // panicking accessors: on a host without it none runs.
            Some(_) if self.builtins().game != self.ext.game() => {
                Err(wrong_game(cx.resolve_folded(name)))
            }
            Some(f) => f(self, cx, recv, args),
            None => Err(ErrorKind::MissingBuiltin(name)),
        }
    }

    fn is_live(&self, ent: EntId) -> bool {
        self.ents.get(ent).is_some()
    }

    /// A `spawn_then` is a `radiusDamage` victim's
    /// `CodeCallback_PlayerDamage` (CoD1's walk or CoD4's), whose walk goes on
    /// to the next victim, a vehicle's death, or a
    /// `CodeCallback_PlayerKilled` whose token is the victim's slot.
    fn spawn_returned(&mut self, cx: &mut Cx, token: u32) {
        if token == crate::game::builtins::combat::BLAST_TOKEN {
            crate::game::builtins::combat::blast_step(self, cx);
        } else if token == crate::game::cod4::radius::BLAST4_TOKEN {
            crate::game::cod4::radius::step(self, cx);
        } else if token == crate::game::vehicle::die::DIE_TOKEN {
            crate::game::vehicle::die_next(self, cx);
        } else {
            self.player_die_walk(cx, token as usize);
        }
    }

    fn get_field(&mut self, cx: &mut Cx, ent: EntId, field: Atom) -> Value {
        self.get_live_field(cx, ent, field)
            .unwrap_or(Value::Undefined)
    }

    /// `is_live` is `ents.get`'s answer, which the read looks up anyway.
    fn get_live_field(&mut self, cx: &mut Cx, ent: EntId, field: Atom) -> Option<Value> {
        let (except, route) = self
            .memo
            .read(self.profile, cx, field, ent.0 >= FIRST_HUD_ELEM);
        let e = self.ents.get(ent)?;
        if except.is_none() {
            return Some(read_route(&self.ext, cx, ent, e, field, route));
        }
        // A player's health lives on the host, not in the entity's engine
        // slot: retail's `health` setter (`Scr_SetHealth`) writes
        // `ps.stats[0]` and `maxhealth`'s writes `sess.maxHealth`, which is
        // what the wire and the damage path read (docs/protocol-1.1.md,
        // "Block 1"). A map entity's `health` is still its own slot.
        if let (Some(c), Some(slot)) = (&e.client, ClientSlot::of_entity(&self.ents, ent)) {
            let slot = slot.index();
            match cx.resolve_folded(field) {
                // A CoD1 player's `r.currentAngles` live with his DObj's
                // stamps, which place his body for a trace or a tag.
                "angles" if matches!(self.ext, HostExt::Cod1) => {
                    return Some(Value::Vector(self.dobj_posed[slot].angles()));
                }
                "health" => return Some(Value::Int(self.clients[slot].vitals.health)),
                "maxhealth" => {
                    return Some(Value::Int(self.clients[slot].vitals.max_health));
                }
                "maxspeed" if self.profile.maxspeed_and_squads => {
                    return Some(Value::Int(self.clients[slot].max_speed));
                }
                "sessionsquad" if self.profile.maxspeed_and_squads => {
                    let name = SQUADS[self.clients[slot].squad as usize];
                    return Some(Value::String(cx.intern_exact(name)));
                }
                // Retail keeps an icon index and reads 0 back as ""
                // (0x41b7c); the name is stored here, so only the unset
                // case needs the answer.
                "statusicon" => {
                    let i = fields::client_index("statusicon");
                    if c[i] == Value::Undefined {
                        return Some(Value::String(cx.intern_exact("")));
                    }
                }
                "headicon" => {
                    let n = head_icon_of(c);
                    let name = match n {
                        0 => "",
                        n => {
                            let (first, _) = self.allocators.layout().bounds(CsRange::HeadIcon);
                            self.configstrings
                                .get(first + n as usize - 1)
                                .map_or("", String::as_str)
                        }
                    };
                    return Some(Value::String(cx.intern_exact(name)));
                }
                "headiconteam" => {
                    let name = HEAD_ICON_TEAMS[head_icon_team_of(c) as usize];
                    return Some(Value::String(cx.intern_exact(name)));
                }
                _ => {}
            }
        }
        // A CoD2 corpse's `origin` is its `r.currentOrigin`, which
        // `cloneplayer` set to the player's (`G_SetOrigin`, Mac 0x1c3574)
        // and its fall moves; the engine slot is never written for one
        // (cod2-hud.md 19.1, the death icons).
        if except == ORIGIN
            && let Some(o) = self.bodies.cod2_origin(ent.0)
        {
            return Some(Value::Vector(o.to_array()));
        }
        // A CoD4 corpse's `origin` is where `clonePlayer` stood it; the
        // engine slot is never written for one either (the death icons,
        // cod4-hud.md 16.4).
        if self.profile.game == vcod_common::game::Game::Cod4
            && except == ORIGIN
            && let Some(o) = self
                .bodies
                .tr_base(ent.0, &crate::game::cod4::COD4_HOST_PROTO)
        {
            return Some(Value::Vector(o.to_array()));
        }
        if ent.0 >= FIRST_HUD_ELEM {
            // The two lanes of the packed colour word, each its own getter
            // in retail (0x4c1ac, 0x4c27c).
            let cod4 = self.profile.game == vcod_common::game::Game::Cod4;
            let word = |name| hud_color_word(e, (self.packed_hud_route())(name));
            match cx.resolve_folded(field) {
                n @ ("color" | "glowcolor") if n == "color" || cod4 => {
                    let w = word(n);
                    return Some(Value::Vector([
                        fields::hud_color_float(w & 0xff),
                        fields::hud_color_float((w >> 8) & 0xff),
                        fields::hud_color_float((w >> 16) & 0xff),
                    ]));
                }
                n @ ("alpha" | "glowalpha") if n == "alpha" || cod4 => {
                    let packed = if n == "alpha" { "color" } else { "glowcolor" };
                    return Some(Value::Float(fields::hud_color_float(word(packed) >> 24)));
                }
                _ => {}
            }
        }
        Some(read_route(&self.ext, cx, ent, e, field, route))
    }

    /// The field write, then `Scr_SetOrigin`'s link (0x5c64f) for an
    /// `origin` on an entity with no client (on a missile its `G_SetOrigin`
    /// stops the flight, `Missiles::set_origin`): the setter script reaches and
    /// the one every engine move here (an item's flight, a drop, a placement)
    /// stands in for. `angles` has no link behind it (`Scr_SetAngles`).
    fn set_field(
        &mut self,
        cx: &mut Cx,
        ent: EntId,
        field: Atom,
        value: Value,
    ) -> Result<(), ErrorKind> {
        self.write_field(cx, ent, field, value)?;
        if ent.0 < FIRST_HUD_ELEM && cx.resolve_folded(field) == "angles" {
            if let Some(e) = self.ents.get_mut_quiet(ent) {
                e.apos_base = None;
            }
            if let Value::Vector(v) = value {
                self.movers.set_angles(ent, glam::Vec3::from_array(v));
            }
        }
        if ent.0 < FIRST_HUD_ELEM && cx.resolve_folded(field) == "origin" {
            if let Value::Vector(v) = value {
                self.missiles.set_origin(ent, glam::Vec3::from_array(v));
                self.movers.set_origin(ent, glam::Vec3::from_array(v));
            }
            self.link_entity(cx, ent);
        }
        Ok(())
    }

    /// `classname`, `model` and `spawnflags` (and UO's `vehicletype`) carry
    /// the read-only setter (1.1d 0x6262c, 1.5b 0x65344, UO 0x71480): a
    /// script write is an error and leaves the field alone
    /// (cod11-combat.md 5.9).
    fn store_field(
        &mut self,
        cx: &mut Cx,
        ent: EntId,
        field: Atom,
        value: Value,
    ) -> Result<(), ErrorKind> {
        if ent.0 < FIRST_HUD_ELEM {
            let name = cx.resolve_folded(field);
            if matches!(name, "classname" | "model" | "spawnflags")
                || (name == "vehicletype" && self.profile.readonly_vehicletype)
            {
                return Err(ErrorKind::Custom(
                    "Tried to set a read only entity field".to_string(),
                ));
            }
        }
        self.set_field(cx, ent, field, value)
    }

    /// The print and log builtins, whose handlers in every game render
    /// their arguments to a `String` and keep no atom (`io::render`,
    /// `message::construct`, `developer_statement`, `is_defined`): stock
    /// CoD4's `logPrint` lines were most of a never-rotating level's string
    /// growth (cod2-gsc-diff.md 3.7). A handler added under one of these
    /// names that keeps an argument's atom must come off this list.
    fn reads_text_only(&mut self, cx: &Cx, name: Atom) -> bool {
        matches!(
            cx.resolve_folded(name),
            "print"
                | "println"
                | "iprintln"
                | "iprintlnbold"
                | "logprint"
                | "logstring"
                | "assert"
                | "assertex"
                | "assertmsg"
                | "isdefined"
        )
    }

    /// The objects, and the notifies queued for the next frame.
    fn roots(&self, out: &mut Vec<Value>) {
        self.ents.script_roots(out);
        let queued = self.engine_notifies.iter().map(|n| &n.2);
        for args in queued.chain(self.vehicles.die_notifies.iter().map(|n| &n.2)) {
            out.extend_from_slice(args);
        }
    }
}

impl GameHost {
    /// Entity `id`'s vector field `name` (folded), zero when unset or not a
    /// vector.
    pub fn vec_field(&mut self, cx: &mut Cx, id: EntId, name: &str) -> glam::Vec3 {
        let atom = cx.intern_folded(name);
        self.vec_field_at(cx, id, atom)
    }

    /// [`Self::vec_field`] by an already-interned field atom.
    pub fn vec_field_at(&mut self, cx: &mut Cx, id: EntId, field: Atom) -> glam::Vec3 {
        match self.get_field(cx, id, field) {
            Value::Vector(v) => glam::Vec3::from(v),
            _ => glam::Vec3::ZERO,
        }
    }

    /// Entity `id`'s number field `name` (folded) as a float, zero when
    /// unset or not a number.
    pub fn float_field(&mut self, cx: &mut Cx, id: EntId, name: &str) -> f32 {
        let atom = cx.intern_folded(name);
        match self.get_field(cx, id, atom) {
            Value::Float(f) => f,
            Value::Int(i) => i as f32,
            _ => 0.0,
        }
    }

    /// The engine slot an entity's `field` reads, when its read is that slot
    /// alone (a plain name routed to the engine table); `None` for a client
    /// or script field, or one [`PLAIN_EXCEPT`] names.
    pub(crate) fn plain_engine_slot(&mut self, cx: &Cx, field: Atom) -> Option<usize> {
        if !self.memo.plain(self.profile, cx, field) {
            return None;
        }
        match self.memo.route(self.profile, cx, field, false) {
            Route::Engine { slot, .. } => Some(slot),
            _ => None,
        }
    }

    /// The field read through its route alone: all a read of a name
    /// outside [`PLAIN_EXCEPT`] does.
    fn read_routed(&mut self, cx: &mut Cx, ent: EntId, field: Atom) -> Value {
        let route = self
            .memo
            .route(self.profile, cx, field, ent.0 >= FIRST_HUD_ELEM);
        let Some(e) = self.ents.get(ent) else {
            return Value::Undefined;
        };
        read_route(&self.ext, cx, ent, e, field, route)
    }

    /// The field write alone, with no link: what a caller that links the
    /// entity itself (a mover at its clip pose) writes through.
    pub fn write_field(
        &mut self,
        cx: &mut Cx,
        ent: EntId,
        field: Atom,
        value: Value,
    ) -> Result<(), ErrorKind> {
        // A `getEntArray` answer over this slot follows the write
        // (`EntArrays::wrote`).
        let watch = if ent.0 < FIRST_HUD_ELEM {
            self.plain_engine_slot(cx, field)
                .filter(|s| self.ent_arrays.watches(*s))
        } else {
            None
        };
        let old = watch.map(|s| (self.read_routed(cx, ent, field), self.ents.slot_edits(s)));
        let r = self.write_field_alone(cx, ent, field, value);
        if let (Some(slot), Some((old, before))) = (watch, old) {
            let new = self.read_routed(cx, ent, field);
            let at = (self.ents.edits(), before, self.ents.slot_edits(slot));
            self.ent_arrays.wrote(cx, ent, slot, [old, new], at);
        }
        r
    }

    fn write_field_alone(
        &mut self,
        cx: &mut Cx,
        ent: EntId,
        field: Atom,
        value: Value,
    ) -> Result<(), ErrorKind> {
        if ent.0 >= FIRST_HUD_ELEM
            && let Some(r) = self.set_hud_field(cx, ent, field, value)
        {
            return r;
        }
        let route = self
            .memo
            .route(self.profile, cx, field, ent.0 >= FIRST_HUD_ELEM);
        // CoD4's `killcamentity` setter (cod4_lnxded 0x808b288): -1 or an
        // entity number, else a script error (cod4-combat.md 7).
        if matches!(self.ext, HostExt::Cod4(_))
            && ent.0 < FIRST_HUD_ELEM
            && cx.resolve_folded(field) == "killcamentity"
        {
            let n = match value {
                Value::Int(n) => n,
                Value::Float(f) => f as i32,
                _ => return Err(ErrorKind::BadType("killcamentity takes a number")),
            };
            if !(-1..1024).contains(&n) {
                return Err(ErrorKind::Custom(
                    "killcamentity can only be set to -1, or a valid entity number".into(),
                ));
            }
        }
        // A plain name off the tables is the entity's script struct alone,
        // in the VM's heap: no slot of the table is reached, so
        // `ObjectTable::edits` holds.
        if matches!(route, Route::Script)
            && ent.0 < FIRST_HUD_ELEM
            && self.memo.plain(self.profile, cx, field)
        {
            let Some(e) = self.ents.get(ent) else {
                return Err(ErrorKind::BadType("no such entity"));
            };
            store_script(cx, e.script, field, value);
            return Ok(());
        }
        let max_speed = self.profile.maxspeed_and_squads && cx.resolve_folded(field) == "maxspeed";
        let slot = ClientSlot::of_entity(&self.ents, ent).map(ClientSlot::index);
        if let Some(slot) = slot
            && self.profile.maxspeed_and_squads
            && cx.resolve_folded(field) == "sessionsquad"
        {
            self.clients[slot].squad = squad_of(cx, value)?;
            return Ok(());
        }
        let cod1 = matches!(self.ext, HostExt::Cod1);
        // The reach names what the write moves (`ObjectTable::edits`): a
        // client field, or what the client arm below keeps off the entity,
        // moves none of what the table's caches read (but `maxspeed`'s
        // `speed`), an engine field its own slot alone.
        let client_arm = cx.resolve_folded(field);
        let client_arm = matches!(
            client_arm,
            "health" | "maxhealth" | "statusicon" | "headicon" | "headiconteam"
        ) || (cod1 && client_arm == "angles");
        let has_client = slot.is_some();
        let reach = match route {
            _ if max_speed && has_client => self.ents.get_mut(ent),
            _ if client_arm && has_client => self.ents.get_mut_quiet(ent),
            Route::Client(_) => self.ents.get_mut_quiet(ent),
            Route::Engine { slot, .. } if ent.0 < FIRST_HUD_ELEM => {
                self.ents.get_mut_slot(ent, slot)
            }
            _ => self.ents.get_mut(ent),
        };
        let Some(e) = reach else {
            return Err(ErrorKind::BadType("no such entity"));
        };
        if let (Some(c), Some(slot)) = (e.client.as_mut(), slot) {
            if cod1 && cx.resolve_folded(field) == "angles" {
                let Value::Vector(v) = value else {
                    return Err(ErrorKind::BadType("wrong type for an engine field"));
                };
                self.dobj_posed[slot].set_angles(v);
                return Ok(());
            }
            // 1.5's and UO's setter (1.5b 0x3b88e, UO 0x43b82) floors the
            // int at 0 and copies it, as a float, into the entity's `speed`.
            if max_speed {
                let speed = as_health(value)?.max(0);
                self.clients[slot].max_speed = speed;
                if let Route::Engine { slot, .. } = fields::route_entity("speed") {
                    e.engine[slot] = Value::Float(speed as f32);
                }
                return Ok(());
            }
            let v = &mut self.clients[slot].vitals;
            match cx.resolve_folded(field) {
                "health" => {
                    v.health = as_health(value)?;
                    return Ok(());
                }
                // The setter clamps the health down to the new maximum
                // (docs/protocol-1.1.md, "Block 1", INFERRED there).
                "maxhealth" => {
                    v.max_health = as_health(value)?;
                    v.health = v.health.min(v.max_health);
                    return Ok(());
                }
                "statusicon" => {
                    let name =
                        status_icon_name(&self.configstrings, self.allocators.layout(), cx, value)?;
                    c[fields::client_index("statusicon")] = Value::String(name);
                    return Ok(());
                }
                "headicon" => {
                    let n =
                        head_icon_index(&self.configstrings, self.allocators.layout(), cx, value)?;
                    c[fields::client_index("headicon")] = Value::Int(n);
                    return Ok(());
                }
                "headiconteam" => {
                    let n = head_icon_team(cx, value, self.profile.head_icon_spectator)?;
                    c[fields::client_index("headiconteam")] = Value::Int(n);
                    return Ok(());
                }
                _ => {}
            }
        }
        match route {
            Route::Engine {
                slot,
                ty: FieldType::Enum(names),
            } => {
                e.engine[slot] = enum_index(cx, names, value)?;
                Ok(())
            }
            Route::Engine { slot, ty } => {
                let value = coerce(ty, value);
                if !type_accepts(ty, value) {
                    return Err(ErrorKind::BadType("wrong type for an engine field"));
                }
                e.engine[slot] = value;
                Ok(())
            }
            // Retail's null `ent->client` check: an entity `spawn_client`
            // never touched has no `client` store to write into.
            Route::Client(_) if e.client.is_none() && matches!(self.ext, HostExt::Cod4(_)) => {
                let s = e.script;
                cx.set_field(s, field, value);
                Ok(())
            }
            Route::Client(i) => {
                let Some(c) = e.client.as_mut() else {
                    return Err(ErrorKind::BadType("that entity has no client"));
                };
                let ty = fields::CLIENT_FIELDS[i].ty;
                let value = coerce(ty, value);
                if !type_accepts(ty, value) {
                    return Err(ErrorKind::BadType("wrong type for a client field"));
                }
                // `archivetime` is milliseconds behind the float script
                // sees (0x41db8, 0x41dfc), and the engine trims it in place
                // (`crate::archive`).
                c[i] = if i == fields::archive_time_index() {
                    Value::Int(archive_time_from_seconds(value))
                } else {
                    value
                };
                // Retail reaches `CalculateRanks` from the client field
                // setter (`game.mp.i386.so` relocations at 0x418ef and
                // 0x41b07), and that is what arms the intermission
                // scoreboard drain (map-cycle doc, 6.3). Only a score moves
                // a rank here.
                if fields::CLIENT_FIELDS[i].name == "score" {
                    self.ranks_dirty = true;
                }
                Ok(())
            }
            Route::Script => {
                let s = e.script;
                store_script(cx, s, field, value);
                Ok(())
            }
        }
    }
}

/// `iHeadIconTeam`'s four values as the getter (0x41d3c) names them.
const HEAD_ICON_TEAMS: [&str; 4] = ["none", "axis", "allies", "spectator"];

fn head_icon_of(c: &[Value]) -> i32 {
    match c[fields::client_index("headicon")] {
        Value::Int(n) => n,
        _ => 0,
    }
}

fn head_icon_team_of(c: &[Value]) -> i32 {
    match c[fields::client_index("headiconteam")] {
        Value::Int(n) => n & 3,
        _ => 0,
    }
}

/// `.statusicon`'s setter (0x41b50) through `GScr_GetStatusIconIndex`
/// (0x5c7c8): "" is no icon, a precached icon (`Q_stricmp`) is kept as its
/// precached spelling, which is what the getter (0x41b7c) reads back off
/// the index, and anything else is an error at any time.
fn status_icon_name(
    cs: &[String],
    layout: &CsLayout,
    cx: &mut Cx,
    value: Value,
) -> Result<Atom, ErrorKind> {
    let Value::String(a) = value else {
        return Err(ErrorKind::BadType("statusicon takes a string"));
    };
    let name = cx.resolve(a).to_string();
    if name.is_empty() {
        return Ok(a);
    }
    let (first, last) = layout.bounds(CsRange::StatusIcon);
    let icon = cs
        .get(first..=last)
        .and_then(|r| r.iter().find(|s| s.eq_ignore_ascii_case(&name)))
        .ok_or_else(|| ErrorKind::Custom(format!("Status icon '{name}' was not precached\n")))?;
    Ok(cx.intern_exact(icon))
}

/// `.headicon`'s setter (0x41bd4) through `GScr_GetHeadIconIndex`
/// (0x5c840): "" is 0, a precached icon its 1-based slot in
/// `CsRange::HeadIcon`, anything else an error. The index is what the
/// entity's `iHeadIcon` carries (docs/research/cod11-gametypes-re-bel.md, 7.3).
fn head_icon_index(
    cs: &[String],
    layout: &CsLayout,
    cx: &mut Cx,
    value: Value,
) -> Result<i32, ErrorKind> {
    let Value::String(a) = value else {
        return Err(ErrorKind::BadType("headicon takes a string"));
    };
    let name = cx.resolve(a).to_string();
    if name.is_empty() {
        return Ok(0);
    }
    let (first, last) = layout.bounds(CsRange::HeadIcon);
    cs.get(first..=last)
        .and_then(|r| r.iter().position(|s| s.eq_ignore_ascii_case(&name)))
        .map(|i| i as i32 + 1)
        .ok_or_else(|| ErrorKind::Custom(format!("Head icon '{name}' was not precached\n")))
}

/// `.sessionsquad`'s names by stored value (1.5b getter 0x3b5e4).
const SQUADS: [&str; 3] = ["none", "squad_alpha", "squad_bravo"];

/// `.sessionsquad`'s setter (1.5b 0x3b515, UO 0x43803): the three names in
/// [`SQUADS`], anything else the error.
fn squad_of(cx: &mut Cx, value: Value) -> Result<u8, ErrorKind> {
    let Value::String(a) = value else {
        return Err(ErrorKind::BadType("sessionsquad takes a string"));
    };
    let name = cx.resolve(a);
    SQUADS
        .iter()
        .position(|&s| s == name)
        .map(|i| i as u8)
        .ok_or_else(|| {
            ErrorKind::Custom(format!(
                "'{name}' is an illegal sessionsquad string. Must be squad_alpha, squad_bravo, \
                 or none."
            ))
        })
}

/// `.headiconteam`'s setter: `none`, `axis` and `allies` store 0, 1 and 2;
/// 1.1d (0x41c84) and 1.5b (0x3bb58) store 3 for
/// any string but the four names and refuse "spectator"; UO's (0x43e4c)
/// stores 3 for "spectator" and refuses the rest (gametypes doc 7.3). The
/// names compare case and all.
fn head_icon_team(cx: &mut Cx, value: Value, uo: bool) -> Result<i32, ErrorKind> {
    let Value::String(a) = value else {
        return Err(ErrorKind::BadType("headiconteam takes a string"));
    };
    let s = cx.resolve(a);
    Ok(match s {
        "none" => 0,
        "axis" => 1,
        "allies" => 2,
        "spectator" if uo => 3,
        _ if uo || s == "spectator" => {
            return Err(ErrorKind::Custom(format!(
                "'{s}' is an illegal head icon team string. Must be none, allies, axis, or \
                 spectator."
            )));
        }
        _ => 3,
    })
}

impl GameHost {
    /// A client's `(iHeadIcon, iHeadIconTeam)`, the two entity-state words
    /// retail's setters write straight into `ent->s`.
    pub fn head_icon(&self, slot: usize) -> (i32, i32) {
        let Some(c) = self
            .ents
            .handle(slot as u32)
            .and_then(|e| self.ents.get(e))
            .and_then(|e| e.client.as_ref())
        else {
            return (0, 0);
        };
        (head_icon_of(c), head_icon_team_of(c))
    }
}

/// The milliseconds a client's stored `archivetime` holds.
pub fn archive_time_ms(v: Value) -> i32 {
    match v {
        Value::Int(ms) => ms,
        _ => 0,
    }
}

/// `archivetime`'s setter (`game.mp.i386.so` 0x41db8): seconds times 1000.0
/// (0x7306c), truncated toward zero.
fn archive_time_from_seconds(v: Value) -> i32 {
    match v {
        Value::Float(f) => (f64::from(f) * 1000.0) as i32,
        Value::Int(n) => n.saturating_mul(1000),
        _ => 0,
    }
}

/// `archivetime`'s getter (0x41dfc): the milliseconds times 0.001 (0x73070).
fn archive_time_seconds(ms: i32) -> f32 {
    (f64::from(ms) * f64::from(0.001f32)) as f32
}

/// The integer a health field takes; retail's int setter truncates a float.
fn as_health(value: Value) -> Result<i32, ErrorKind> {
    match value {
        Value::Int(i) => Ok(i),
        Value::Float(f) => Ok(f as i32),
        _ => Err(ErrorKind::BadType("health takes a number")),
    }
}

/// The index a `FieldType::Enum` field stores for the string script wrote.
/// Retail's shared setter (0x4af80) raises a script error listing the whole
/// table when the name is not in it, and takes nothing but a string.
fn enum_index(cx: &Cx, names: &[&str], value: Value) -> Result<Value, ErrorKind> {
    let Value::String(s) = value else {
        return Err(ErrorKind::BadType(
            "that field takes one of a fixed set of names",
        ));
    };
    match names.iter().position(|n| *n == cx.resolve(s)) {
        Some(i) => Ok(Value::Int(i as i32)),
        None => Err(ErrorKind::BadType("not one of that field's names")),
    }
}

/// The one conversion a field setter makes before the type check: a float
/// into an int-typed slot, truncated toward zero.
///
/// INFERRED, and only from the fact that stock `sd.gsc` runs on retail: the
/// hudelem `x` is type 0, an int, in retail's field table (object-model doc,
/// "HUD element fields"), and the plant writes
/// `320 - level.barsize / 2.0` into it, so `Scr_SetGenericField`'s int arm
/// cannot be refusing a float. The rounding is not measured (that value is
/// 176.0, integral whichever way retail rounds), and truncation toward zero
/// is taken from the language doc's other numeric conversions. Open: a probe
/// writing 1.7 into an int field and reading it back would pin it.
fn coerce(ty: FieldType, v: Value) -> Value {
    match (ty, v) {
        (FieldType::Int, Value::Float(f)) => Value::Int(f as i32),
        _ => v,
    }
}

/// Which `Value` shapes each field type accepts once [`coerce`] has run.
/// Retail converts more widely in `Scr_SetGenericField`; anything that is not
/// the float-into-int above is refused here, so a script bug surfaces where
/// retail would silently store a zero.
fn type_accepts(ty: FieldType, v: Value) -> bool {
    use FieldType::*;
    match ty {
        // `Enum` never reaches here; `set_field` converts it first.
        Int | Enum(_) => matches!(v, Value::Int(_) | Value::Undefined),
        Float => matches!(v, Value::Int(_) | Value::Float(_) | Value::Undefined),
        CString | IString | ModelIndex => {
            matches!(v, Value::String(_) | Value::Localized(_) | Value::Undefined)
        }
        Vector | YawVector => matches!(v, Value::Vector(_) | Value::Undefined),
        Entity => matches!(v, Value::Entity(_) | Value::Undefined),
        Object => matches!(v, Value::Struct(_) | Value::Array(_) | Value::Undefined),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::testing::fixture;

    /// Code every game shares reaches a game's state through
    /// `GameHost::as_cod2` and kin; the panicking accessors stay in the
    /// game's own modules, the files whose paths name it.
    #[test]
    fn shared_code_reaches_game_state_without_panicking() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(vcod_common::manifest_dir!()).join("src");
        let mut files = Vec::new();
        walk(&root, &mut files);
        let accessors: Vec<String> = ["cod2", "cod4"]
            .iter()
            .flat_map(|g| ["()", "_mut()"].map(|tail| format!(".{g}{tail}")))
            .collect();
        let mut hits = Vec::new();
        for f in files {
            let rel = f
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if rel.contains("cod2") || rel.contains("cod4") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            // Comments aside: the merge gate runs no test on a diff of those.
            let code = |(_, l): &(usize, &str)| !l.trim_start().starts_with("//");
            for (i, line) in text.lines().enumerate().filter(code) {
                if accessors.iter().any(|a| line.contains(a.as_str())) {
                    hits.push(format!("{rel}:{}", i + 1));
                }
            }
        }
        assert!(
            hits.is_empty(),
            "panicking game state accessors in shared code: {hits:?}"
        );
    }

    /// UO's `CanDamage` on a script model `setTakeDamage` opened: the
    /// victim is the traces' pass entity, so its own mesh stops no probe and
    /// another's does, and the probes start at the middle of its link box
    /// (0x503f8).
    #[test]
    fn a_blast_measures_a_script_model_by_its_link_box_and_passes_its_mesh() {
        use glam::Vec3;
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let model = |host: &mut GameHost, cx: &mut Cx, name: &str| {
                let e = host.ents.spawn(cx).unwrap();
                for (field, v) in [("classname", "script_model"), ("model", name)] {
                    let field = cx.intern_folded(field);
                    let v = Value::String(cx.intern_exact(v));
                    host.set_field(cx, e, field, v).unwrap();
                }
                let origin = cx.intern_folded("origin");
                host.set_field(cx, e, origin, Value::Vector([0.0; 3]))
                    .unwrap();
                crate::game::spawn::link_script_model(host, cx, e);
                e
            };
            // One face at x 50, its front toward the origin.
            let face = vcod_common::collision::ModelTri {
                tri: [
                    Vec3::new(50.0, -400.0, -400.0),
                    Vec3::new(50.0, 0.0, 800.0),
                    Vec3::new(50.0, 400.0, -400.0),
                ],
                contents: 1,
                surface_flags: 0,
            };
            let mesh: ModelClip = (vec![face].into(), Vec::new().into());
            host.xmodel_collision
                .insert("xmodel/wall".to_string(), Some(mesh));
            let base = model(&mut host, cx, "xmodel/wall");
            let bare = model(&mut host, cx, "xmodel/bare");
            host.script_takedamage.extend([base, bare]);
            let charge = |host: &mut GameHost,
                          cx: &mut Cx,
                          id: EntId,
                          world: &vcod_common::collision::CollisionWorld,
                          models: bool| {
                let mut all = host.blast_entities(cx).into_iter();
                let v = all.find(|v| v.id == id).unwrap();
                let at = Vec3::new(100.0, 0.0, 4.0);
                let models = match models {
                    true => host.blast_models(cx, id),
                    false => Vec::new(),
                };
                crate::game::combat::Blast::new(at, 200.0, 100.0, 50.0, None, None, "", "")
                    .entity_damage(&v, Some(world), &models, &[], None)
            };
            let open = vcod_common::collision::test_world(&[]);
            assert_eq!(charge(&mut host, cx, base, &open, true), Some(74));
            assert_eq!(charge(&mut host, cx, bare, &open, true), None);

            let slab = vcod_common::collision::test_world(&[(
                Vec3::new(-64.0, -64.0, 10.0),
                Vec3::new(64.0, 64.0, 20.0),
            )]);
            assert_eq!(charge(&mut host, cx, bare, &slab, false), Some(74));
            let bounds = [[-16.0, -16.0, 0.0], [16.0, 16.0, 56.0]].map(Value::Vector);
            let recv = Some(Target::Entity(bare));
            crate::game::builtins::uo::set_bounds(&mut host, cx, recv, &bounds).unwrap();
            assert_eq!(charge(&mut host, cx, bare, &slab, false), None);
        });
    }

    /// The workaround cast rounds as `as f32` does, ties and the top included.
    #[test]
    fn u64_to_f32_rounds_as_the_cast() {
        let mut s = 0x1234_5678_9abc_def1u64;
        let edges = [
            0,
            1,
            (1 << 24) + 1,
            i64::MAX as u64,
            1 << 63,
            (1 << 63) + (1 << 39),
            (1 << 63) + (1 << 39) + 1,
            (1 << 63) + (3 << 39),
            u64::MAX - (1 << 39),
            u64::MAX,
        ];
        let draws = (0..100_000).map(|_| vcod_common::rng::xorshift(&mut s));
        for x in edges.into_iter().chain(draws) {
            assert_eq!(u64_to_f32(x).to_bits(), (x as f32).to_bits(), "{x:#x}");
        }
    }

    /// Each slot's per-client fields as `name: Debug`, `dobj_posed` included.
    fn client_view(h: &GameHost, s: usize) -> Vec<(&'static str, String)> {
        macro_rules! view {
            ($($name:literal: $e:expr),* $(,)?) => { vec![$(($name, format!("{:?}", $e))),*] };
        }
        view![
            "weapons": h.clients[s].weapons,
            "viewmodel": h.clients[s].viewmodel,
            "life": h.clients[s].life,
            "ammo": h.clients[s].ammo,
            "vitals": h.clients[s].vitals,
            "roster": h.clients[s].roster,
            "name": h.clients[s].name,
            "buttons": h.clients[s].buttons,
            "last_cmd": h.clients[s].last_cmd,
            "no_spectate": h.clients[s].no_spectate,
            "pm_type": h.clients[s].pm_type,
            "on_ground": h.clients[s].on_ground,
            "stance": h.clients[s].stance,
            "prone_cone": h.clients[s].prone_cone,
            "aim": h.clients[s].aim,
            "lookat": h.clients[s].lookat,
            "old_buttons": h.clients[s].old_buttons,
            "grenade_ms": h.clients[s].grenade_ms,
            "height": h.clients[s].height,
            "eye_offset": h.clients[s].eye_offset,
            "link_origin": h.clients[s].link_origin,
            "entity_state": h.clients[s].entity_state,
            "body": h.clients[s].body,
            "dobj": h.clients[s].dobj,
            "voted": h.clients[s].voted,
            "complaint": h.clients[s].complaint,
            "max_speed": h.clients[s].max_speed,
            "squad": h.clients[s].squad,
            "objectives": h.clients[s].objectives,
            "dobj_posed": h.dobj_posed[s],
        ]
    }

    /// `ClientConnect`'s clean `gclient_t`, field by field: each field a
    /// connect clears reads as a fresh host's, `maxspeed` takes `g_speed`,
    /// and each the engine writes ahead of the connect or mirrors in every
    /// frame reads as the last occupant left it (BUG-141, QUAL-031).
    #[test]
    fn a_connect_clears_the_slot_and_keeps_what_the_engine_mirrors() {
        use crate::game::combat::{BodyPose, HitBody};
        use vcod_common::pmove::{MoveRules, ProneCone, Stance};
        let s = 2;
        let mut vm = vcod_gsc::Vm::new();
        let profile = &crate::game::profile::COD1_11;
        let fresh = GameHost::new(profile, vec![String::new(); 2048]);
        let mut host = GameHost::new(profile, vec![String::new(); 2048]);
        host.cvars.set("g_speed", "211");
        let id = vm.with_cx(|cx| host.connect_client(cx, s, "a")).unwrap();
        let body = HitBody {
            slot: s,
            origin: glam::Vec3::ONE,
            mins: glam::Vec3::NEG_ONE,
            maxs: glam::Vec3::ONE,
            pose: BodyPose::default(),
        };
        host.clients[s].weapons.held = 1 << 3;
        host.clients[s].viewmodel = 5;
        host.clients[s].life = ClientLife {
            shellshock: [1, 2, 3],
            ping_until: 9,
            frozen: true,
        };
        host.clients[s].ammo.ammo[1] = 30;
        host.clients[s].vitals = Vitals {
            health: 100,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        host.clients[s].roster = Some(crate::game::scoreboard::RosterSlot {
            active: true,
            ..Default::default()
        });
        host.clients[s].name = "a".into();
        host.clients[s].buttons = 7;
        host.clients[s].last_cmd.server_time = 1234;
        host.clients[s].no_spectate = 0x17;
        host.clients[s].pm_type = 4;
        host.clients[s].on_ground = true;
        host.clients[s].stance = Stance::Prone;
        host.clients[s].prone_cone = Some(ProneCone {
            direction: 10.0,
            torso_pitch: 5.0,
            rules: MoveRules::default(),
        });
        host.clients[s].aim = ([1.0, 2.0, 3.0], [4.0, 5.0], true);
        host.clients[s].lookat = Some(id);
        host.clients[s].old_buttons = 1;
        host.clients[s].grenade_ms = 500;
        host.clients[s].height = 30.0;
        host.clients[s].eye_offset = glam::Vec3::ONE;
        host.clients[s].link_origin = [1.0, 2.0, 3.0];
        host.clients[s].entity_state = Some(vcod_common::net::msg::EntityState::null(
            &vcod_common::net::protocol::PROTOCOL_V1,
        ));
        host.clients[s].body = Some(body.clone());
        host.clients[s].dobj = Some(body);
        host.clients[s].voted = true;
        host.clients[s].complaint = crate::game::vote::Complaint {
            count: 1,
            against: 3,
            end_ms: 4,
        };
        host.clients[s].max_speed = 7;
        host.clients[s].squad = 1;
        host.clients[s].objectives[0].state = 1;
        host.dobj_posed[s].set_angles([1.0, 2.0, 3.0]);
        let marked = client_view(&host, s);
        host.ents.free_client(s);
        vm.with_cx(|cx| host.connect_client(cx, s, "b"));
        let (after, clean) = (client_view(&host, s), client_view(&fresh, s));

        let kept = [
            "roster",
            "name",
            "prone_cone",
            "lookat",
            "height",
            "eye_offset",
            "link_origin",
            "entity_state",
            "body",
            "dobj",
        ];
        for (((name, m), (_, a)), (_, c)) in marked.iter().zip(&after).zip(&clean) {
            assert_ne!(m, c, "{name}: the marker reads as a fresh slot's");
            if kept.contains(name) {
                assert_eq!(a, m, "{name} survives a connect");
            } else if *name == "max_speed" {
                assert_eq!(a, "211", "max_speed takes g_speed");
            } else {
                assert_eq!(a, c, "{name} is cleared by a connect");
            }
        }
    }

    /// The top 2^39 words round to 2^64 as f32; the draw still stays under
    /// 1, so CoD4's `randomInt(n)` stays under `n` (BUG-140).
    #[test]
    fn the_top_generator_words_stay_under_one() {
        for x in [u64::MAX, u64::MAX - (1 << 38), 1 << 63] {
            assert!(unit_of(x) < 1.0, "{x:#x}");
            assert!(((unit_of(x) * 10.0) as i32) < 10);
        }
        assert_eq!(unit_of(0), 0.0);
    }

    /// `mp_pavlov.gsc` opens with exactly these two calls, and they are the
    /// only configstrings the script writes so far: slot 12 from setCullFog
    /// (docs/protocol-1.1.md, "Constants worth having") and slot 3 from ambientPlay.
    #[test]
    fn setcullfog_and_ambientplay_write_their_configstring_slots() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD1_11, vec![String::new(); 2048]);
        let src = r#"main() {
            setCullFog(0, 6000, 0.8, 0.8, 0.8, 0);
            ambientPlay("ambient_mp_pavlov");
        }"#;
        let ast = vcod_gsc::parse::parse_file(src).unwrap();
        let fns = vcod_gsc::compile::compile_file(&ast, "test", vm.interner_mut()).unwrap();
        vm.install(fns).unwrap();
        let f = vm.func_ref("test", "main");
        vm.call_now(&mut host, f, None, Vec::new()).unwrap();

        assert_eq!(host.configstrings[12], "0 6000 1 0.8 0.8 0.8 0");
        assert_eq!(host.configstrings[3], "n\\ambient_mp_pavlov\\t\\0");
    }

    /// `ambientPlay`'s `t` is `level.time` plus the fade's milliseconds
    /// (`GScr_AmbientPlay` 0x5adc4), and each write is logged in call order,
    /// the fog's after the ambient's here.
    #[test]
    fn ambientplay_stamps_the_level_time_and_writes_keep_call_order() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD1_11, vec![String::new(); 2048]);
        host.level_time_ms = 70050;
        host.initializing = true;
        let src = r#"main() {
            ambientPlay("ambient_mp_carentan", 1.5);
            setCullFog(0, 16500, 0.7, 0.85, 1.0, 0);
        }"#;
        let ast = vcod_gsc::parse::parse_file(src).unwrap();
        let fns = vcod_gsc::compile::compile_file(&ast, "test", vm.interner_mut()).unwrap();
        vm.install(fns).unwrap();
        let f = vm.func_ref("test", "main");
        vm.call_now(&mut host, f, None, Vec::new()).unwrap();

        assert_eq!(host.configstrings[3], "n\\ambient_mp_carentan\\t\\71550");
        let slots: Vec<usize> = host
            .configstrings
            .writes()
            .iter()
            .map(|(i, _)| *i)
            .collect();
        assert_eq!(slots, [3, 12]);
    }

    /// `G_FreeEntity`'s sweep (0x66b0e..0x66b13): a freed number goes out of
    /// every `groundEntityNum` that names it, the zeroed one a script model
    /// spawns with included, and no other.
    #[test]
    fn freeing_an_entity_clears_the_ground_that_names_it() {
        let mut host = run_main(r#"main() { e = spawn("script_model", (0, 0, 0)); }"#).unwrap();
        let grounds =
            |h: &GameHost| -> Vec<i32> { h.ents.iter_inuse().map(|(_, e)| e.ground).collect() };
        assert!(!grounds(&host).is_empty());
        assert!(grounds(&host).iter().all(|g| *g == 0));
        host.free_ground_refs(3);
        assert!(grounds(&host).iter().all(|g| *g == 0));
        host.free_ground_refs(0);
        assert!(grounds(&host).iter().all(|g| *g == ENTITYNUM_NONE));
    }

    /// Runs `src`'s `main()` on a bare host and hands the host back, or the
    /// error kind the call died on.
    fn run_main(src: &str) -> Result<GameHost, vcod_gsc::ErrorKind> {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD1_11, vec![String::new(); 2048]);
        let ast = vcod_gsc::parse::parse_file(src).unwrap();
        let fns = vcod_gsc::compile::compile_file(&ast, "test", vm.interner_mut()).unwrap();
        vm.install(fns).unwrap();
        let f = vm.func_ref("test", "main");
        vm.call_now(&mut host, f, None, Vec::new())
            .map(|_| host)
            .map_err(|e| e.kind)
    }

    /// mp_chateau's own call, against the retail capture's slot 12
    /// (`tests/fixtures/configstrings/mp_chateau-re.txt`): near 0 and far 1
    /// fixed, the density in `%g`'s exponent form, the time in ms. A
    /// transition time goes out as milliseconds on `setCullFog` too.
    #[test]
    fn setexpfog_writes_slot_12_in_retails_format() {
        let host = run_main("main() { setExpFog(0.00001, 0, 0, 0, 0); }").unwrap();
        assert_eq!(host.configstrings[12], "0 1 1e-05 0 0 0 0");
        let host = run_main("main() { setCullFog(0, 6000, 0.8, 0.8, 0.8, 2.5); }").unwrap();
        assert_eq!(host.configstrings[12], "0 6000 1 0.8 0.8 0.8 2500");
        for bad in [
            "setExpFog(1, 0, 0, 0, 0)",
            "setExpFog(0, 0, 0, 0, 0)",
            "setExpFog(0.5, 2, 0, 0, 0)",
            "setExpFog(0.5, 0, 0, 0, -1)",
        ] {
            assert!(run_main(&format!("main() {{ {bad}; }}")).is_err(), "{bad}");
        }
    }

    /// Every handler dispatches under the version that lists it (UO lists
    /// them all). Argument errors are fine here, `MissingBuiltin` is not.
    #[test]
    fn every_listed_builtin_dispatches() {
        for (name, _) in builtins::set::implementations() {
            let mut vm = vcod_gsc::Vm::new();
            let mut host = GameHost::new(&crate::game::profile::COD1_11, vec![String::new(); 2048]);
            host.set_profile(&crate::game::profile::COD1_UO);
            let src = format!("main() {{ {name}(); }}");
            let ast = vcod_gsc::parse::parse_file(&src).unwrap();
            let fns = vcod_gsc::compile::compile_file(&ast, "test", vm.interner_mut()).unwrap();
            vm.install(fns).unwrap();
            let f = vm.func_ref("test", "main");
            let err = vm.call_now(&mut host, f, None, Vec::new()).err();
            assert!(
                !matches!(
                    err.map(|e| e.kind),
                    Some(vcod_gsc::ErrorKind::MissingBuiltin(_))
                ),
                "{name} is listed but does not dispatch"
            );
        }
    }

    /// The 37 builtins `mp_pavlov`'s closure calls, from the server's own
    /// load-time census. The stage gate is a clean pre-scan on the map
    /// path, so a name dropped here is a regression the map load would hit
    /// at runtime.
    #[test]
    fn every_builtin_mp_pavlovs_closure_calls_is_answered() {
        const CENSUS: &[&str] = &[
            "anglestoforward",
            "attach",
            "bullettrace",
            "delete",
            "detachall",
            "distance",
            "getattachmodelname",
            "getattachsize",
            "getattachtagname",
            "getcvar",
            "getent",
            "getentarray",
            "getorigin",
            "getviewmodel",
            "hide",
            "isdefined",
            "isplayer",
            "istouching",
            "length",
            "loadfx",
            "movegravity",
            "notsolid",
            "playfx",
            "playfxontag",
            "playloopsound",
            "playsound",
            "radiusdamage",
            "randomfloat",
            "rotatevelocity",
            "setmodel",
            "setviewmodel",
            "show",
            "solid",
            "spawn",
            "spawnstruct",
            "vectornormalize",
            "vectortoangles",
        ];
        assert_eq!(CENSUS.len(), 37);
        let set = BuiltinSet::of(&vcod_common::net::protocol::PROTOCOL_V1);
        let missing: Vec<_> = CENSUS.iter().filter(|n| set.get(n).is_none()).collect();
        assert!(missing.is_empty(), "not answered: {missing:?}");
    }

    /// An engine field round-trips through its typed slot; a script-defined
    /// name round-trips through the entity's own struct in the VM heap. One
    /// object, two stores, chosen by the field table.
    #[test]
    fn engine_and_script_fields_use_their_own_stores() {
        let (mut vm, mut host) = fixture();
        let e = vm.with_cx(|cx| host.ents.spawn(cx).unwrap());
        vm.with_cx(|cx| {
            let tn = cx.intern_folded("targetname");
            let sx = cx.intern_folded("script_exploder");
            let v = cx.intern_exact("exploder");
            host.set_field(cx, e, tn, Value::String(v)).unwrap();
            host.set_field(cx, e, sx, Value::Int(3)).unwrap();
            assert_eq!(host.get_field(cx, e, tn), Value::String(v));
            assert_eq!(host.get_field(cx, e, sx), Value::Int(3));
            // The script store is the heap struct, not a second map.
            let s = host.ents.get(e).unwrap().script;
            assert_eq!(cx.get_field(s, sx), Value::Int(3));
            assert_eq!(cx.get_field(s, tn), Value::Undefined);
        });
    }

    /// `color` and `alpha` are byte lanes of one word, so each has to leave
    /// the other's lane alone, and both read back as the 0..1 numbers script
    /// wrote. The record starts opaque white, which is what the retail round
    /// clock carries on the wire.
    #[test]
    fn color_and_alpha_share_one_packed_word() {
        let (mut vm, mut host) = fixture();
        let h = vm.with_cx(|cx| host.ents.spawn_hud_elem(cx).unwrap());
        vm.with_cx(|cx| {
            let color = cx.intern_folded("color");
            let alpha = cx.intern_folded("alpha");
            let word = |host: &GameHost| host.ents.get(h).unwrap().engine[hud_slot("color")];
            assert_eq!(word(&host), Value::Int(-1), "opaque white");

            // dm.gsc's killcam bars: half alpha, colour untouched.
            host.set_field(cx, h, alpha, Value::Float(0.5)).unwrap();
            assert_eq!(word(&host), Value::Int(0x80ff_ffffu32 as i32));
            assert_eq!(host.get_field(cx, h, alpha), Value::Float(128.0 / 255.0));

            host.set_field(cx, h, color, Value::Vector([1.0, 0.0, 0.0]))
                .unwrap();
            assert_eq!(word(&host), Value::Int(0x8000_00ffu32 as i32), "red lane 0");
            assert_eq!(
                host.get_field(cx, h, color),
                Value::Vector([1.0, 0.0, 0.0]),
                "the alpha lane stays out of the vector"
            );
            assert!(host.set_field(cx, h, color, Value::Int(1)).is_err());
        });
    }

    /// `label` takes a localized string and stores the index the client
    /// resolves through configstring `1244 + n`, not the string.
    #[test]
    fn a_hud_label_stores_a_localized_index() {
        let (mut vm, mut host) = fixture();
        let h = vm.with_cx(|cx| host.ents.spawn_hud_elem(cx).unwrap());
        vm.with_cx(|cx| {
            let label = cx.intern_folded("label");
            let key = Value::Localized(cx.intern_exact("MPSCRIPT_KILLCAM"));
            host.set_field(cx, h, label, key).unwrap();
            assert_eq!(host.get_field(cx, h, label), Value::Int(1));
            assert_eq!(host.configstrings[1245], "MPSCRIPT_KILLCAM");
        });
    }

    /// A HUD enum field stores retail's index and reads back the name, the
    /// set/get hook pair retail hangs on the field record. The stock
    /// `startGame` writes `level.clock.alignX = "center"`, so a string has
    /// to be what the field takes, but `"center"` alone proves nothing
    /// about the order, since it is index 1 of three either way, so every
    /// name in all three tables is checked against its index here.
    #[test]
    fn the_hud_enum_fields_store_retails_indices_and_read_back_names() {
        const TABLES: &[(&str, [&str; 3])] = &[
            ("font", ["default", "bigfixed", "smallfixed"]),
            ("alignx", ["left", "center", "right"]),
            ("aligny", ["top", "middle", "bottom"]),
        ];
        let (mut vm, mut host) = fixture();
        let h = vm.with_cx(|cx| host.ents.spawn_hud_elem(cx).unwrap());
        vm.with_cx(|cx| {
            for (field, names) in TABLES {
                let f = cx.intern_folded(field);
                for (i, name) in names.iter().enumerate() {
                    let v = cx.intern_exact(name);
                    host.set_field(cx, h, f, Value::String(v)).unwrap();
                    assert_eq!(
                        host.ents.get(h).unwrap().engine[hud_slot(field)],
                        Value::Int(i as i32),
                        "{field} = {name:?} is retail's index {i}"
                    );
                    let Value::String(back) = host.get_field(cx, h, f) else {
                        panic!("{field} reads back as a name");
                    };
                    assert_eq!(cx.resolve(back), *name);
                }
                // A name from another one of the three tables is still not
                // one of this field's, which is retail's error too.
                let wrong = cx.intern_exact("middle");
                assert!(
                    *field == "aligny" || host.set_field(cx, h, f, Value::String(wrong)).is_err(),
                    "{field} took a name that is not in its table"
                );
            }
        });
    }

    /// One HUD field's dense slot, for the assertion above.
    fn hud_slot(name: &str) -> usize {
        match fields::route_hud(name) {
            Route::Engine { slot, .. } => slot,
            _ => panic!("{name} is an engine field"),
        }
    }

    /// Reading a Radiant key nothing has written is `undefined`, which is
    /// what makes `isDefined(ents[i].script_exploder)` in `_load.gsc` the
    /// filter it is. An engine int reads the zeroed `gentity_t`: retail's
    /// `probe_bobbing` logged a script-spawned entity's `spawnflags` as 0
    /// (movers doc 18).
    #[test]
    fn an_unwritten_field_reads_undefined() {
        let (mut vm, mut host) = fixture();
        let e = vm.with_cx(|cx| host.ents.spawn(cx).unwrap());
        vm.with_cx(|cx| {
            let f = cx.intern_folded("script_exploder");
            assert_eq!(host.get_field(cx, e, f), Value::Undefined);
            let g = cx.intern_folded("health");
            assert_eq!(host.get_field(cx, e, g), Value::Int(0));
        });
    }

    /// Field names fold case: `.TargetName` and `.targetname` are one field.
    #[test]
    fn field_access_folds_case() {
        let (mut vm, mut host) = fixture();
        let e = vm.with_cx(|cx| host.ents.spawn(cx).unwrap());
        vm.with_cx(|cx| {
            let lower = cx.intern_folded("targetname");
            let mixed = cx.intern_folded("TargetName");
            let v = cx.intern_exact("a");
            host.set_field(cx, e, mixed, Value::String(v)).unwrap();
            assert_eq!(host.get_field(cx, e, lower), Value::String(v));
        });
    }

    /// A client field reads back what was written, and the same field on a
    /// map entity is still an error, because retail has no `gclient_t` there.
    /// The map-entity refusal is pinned to its exact message, not just
    /// `is_err()`: `set_field` has two distinct refusals now (a nonexistent
    /// entity's "no such entity" and a client-less entity's "that entity has
    /// no client"), and this test exists to exercise the second, not either.
    #[test]
    fn a_client_field_round_trips_and_a_map_entity_still_refuses_one() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let f = cx.intern_folded("sessionteam");
            let v = Value::String(cx.intern_exact("allies"));
            host.set_field(cx, c, f, v).unwrap();
            assert_eq!(host.get_field(cx, c, f), v);

            let m = host.ents.spawn(cx).unwrap();
            assert_eq!(
                host.set_field(cx, m, f, v).unwrap_err(),
                ErrorKind::BadType("that entity has no client")
            );
        });
    }

    /// `Route::Client(i)` and `Route::Engine{slot}` (from `ENTITY_FIELDS`)
    /// used to share one `GEntity.engine` array on a client entity, with two
    /// unrelated index spaces landing in the same cells: client index 1
    /// (`sessionteam`) and engine slot 1 (`origin`) collided. `client` is
    /// now a separate store, so setting both on one client entity must not
    /// let either overwrite the other, in either write order.
    #[test]
    fn a_client_field_and_an_entity_field_do_not_alias_on_a_client_entity() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let sessionteam = cx.intern_folded("sessionteam");
            let origin = cx.intern_folded("origin");
            let team = Value::String(cx.intern_exact("allies"));
            let pos = Value::Vector([1.0, 2.0, 3.0]);

            let a = host.ents.spawn_client(cx, 0, None).unwrap();
            host.set_field(cx, a, sessionteam, team).unwrap();
            host.set_field(cx, a, origin, pos).unwrap();
            assert_eq!(host.get_field(cx, a, sessionteam), team);
            assert_eq!(host.get_field(cx, a, origin), pos);

            let b = host.ents.spawn_client(cx, 1, None).unwrap();
            host.set_field(cx, b, origin, pos).unwrap();
            host.set_field(cx, b, sessionteam, team).unwrap();
            assert_eq!(host.get_field(cx, b, origin), pos);
            assert_eq!(host.get_field(cx, b, sessionteam), team);
        });
    }

    /// Writing the wrong type into a typed engine slot is refused. Retail
    /// converts per field type in `Scr_SetGenericField`; only the
    /// float-into-int [`coerce`] makes is followed here, and every other
    /// mismatch is refused so a script bug surfaces.
    #[test]
    fn an_engine_slot_refuses_the_wrong_type() {
        let (mut vm, mut host) = fixture();
        let e = vm.with_cx(|cx| host.ents.spawn(cx).unwrap());
        vm.with_cx(|cx| {
            let origin = cx.intern_folded("origin");
            assert!(host.set_field(cx, e, origin, Value::Int(1)).is_err());
            assert!(
                host.set_field(cx, e, origin, Value::Vector([1.0, 2.0, 3.0]))
                    .is_ok()
            );
        });
    }

    /// A numeric client field reads 0 before anything writes it, which is
    /// what retail's getter finds on the `gclient_t` `ClientConnect` zeroed.
    /// It is what lets `self.deaths++` and `attacker.score++` run on a
    /// client that has neither yet; `.pers` is still the array
    /// `spawn_client` seeded, and a string field is still undefined.
    /// `spectatorclient` is the exception: `ClientConnect` writes -1 into it
    /// after the zeroing.
    #[test]
    fn a_numeric_client_field_starts_at_zero() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let read = |host: &mut GameHost, cx: &mut Cx, f: &str| {
                let atom = cx.intern_folded(f);
                host.get_field(cx, c, atom)
            };
            assert_eq!(read(&mut host, cx, "score"), Value::Int(0));
            assert_eq!(read(&mut host, cx, "deaths"), Value::Int(0));
            assert_eq!(read(&mut host, cx, "spectatorclient"), Value::Int(-1));
            assert_eq!(read(&mut host, cx, "archivetime"), Value::Float(0.0));
            let empty = Value::String(cx.intern_exact(""));
            assert_eq!(read(&mut host, cx, "statusicon"), empty);
            assert_eq!(read(&mut host, cx, "headicon"), empty);
            let none = Value::String(cx.intern_exact("none"));
            assert_eq!(read(&mut host, cx, "headiconteam"), none);
            assert!(matches!(read(&mut host, cx, "pers"), Value::Array(_)));
        });
    }

    /// `archivetime` is milliseconds under the seconds script reads: the
    /// setter truncates toward zero and the getter scales back (0x41db8,
    /// 0x41dfc).
    #[test]
    fn archivetime_is_whole_milliseconds() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 2, None).unwrap();
            let atom = cx.intern_folded("archivetime");
            let ms = |host: &GameHost| {
                archive_time_ms(
                    host.ents.get(c).unwrap().client.as_ref().unwrap()
                        [fields::archive_time_index()],
                )
            };
            host.set_field(cx, c, atom, Value::Int(9)).unwrap();
            assert_eq!(host.get_field(cx, c, atom), Value::Float(9.0));
            assert_eq!(ms(&host), 9000);
            host.set_field(cx, c, atom, Value::Float(1.0009)).unwrap();
            assert_eq!(ms(&host), 1000);
            assert_eq!(host.get_field(cx, c, atom), Value::Float(1.0));
            host.set_field(cx, c, atom, Value::Float(-0.0507)).unwrap();
            assert_eq!(ms(&host), -50);
        });
    }
}
