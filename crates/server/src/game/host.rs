//! The CoD side of `vcod_gsc::Host`: builtin dispatch and entity field
//! routing. A field read or write is routed through the retail field
//! tables: engine-backed goes to the entity's typed slot, client-tagged
//! goes to the entity's own `client` store when it has one and errors
//! otherwise, everything else goes to the entity's own struct in the VM
//! heap.

use crate::configstrings::{Allocators, CsRange, hint_string_alloc};
use crate::follow::SessionState;
use crate::game::builtins;
use crate::game::builtins::args::int;
use crate::game::builtins::set::BuiltinSet;
use crate::game::entity::{FIRST_HUD_ELEM, ObjectTable, ThinkFn};
use crate::game::fields::{self, FieldType, Route};
use crate::game::profile::WeaponNumbering;
use crate::game::slot::ClientSlot;
use crate::server::MAX_CLIENTS;
use anyhow::Context as _;
use std::collections::HashMap;
use std::rc::Rc;
use vcod_common::collision::{ModelSurf, ModelTri};
use vcod_common::net::flags::Team;
use vcod_common::net::msg::{EsField, MAX_OBJECTIVES, Objective};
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

/// One client lifecycle step the netcode raised, by client slot. `Callback_PlayerConnect` parks on
/// `waittill("begin")`, so `Connect` must run before `Begin` notifies.
pub enum ClientEvent {
    /// Allocates the client's entity and runs `CodeCallback_PlayerConnect` on it. The callback
    /// reads `.name`, already sanitized, and the object table has nowhere else to get it.
    Connect { slot: usize, name: String },
    /// `ClientBegin`, raised when the client enters the world; notifies
    /// the parked callback.
    Begin(usize),
    /// The client is gone; runs `CodeCallback_PlayerDisconnect` and frees
    /// the entity.
    Disconnect(usize),
}

/// What CoD2's damage and killed callbacks take past 1.1's arguments (cod2-gsc-diff.md 4.1): a
/// bullet hit's `timeOffset`, 0 from any other caller, and the death anim's length. CoD4's level
/// fills the same pair (`Cod4HostState::callback`).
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
    /// The player anim script and tree, `None` without paks.
    pub anims: Option<Rc<vcod_cod2::pmove::AnimTable>>,
    /// Test-facing: per client slot, the death anims (`legsAnim` without
    /// the toggle) its kills take in turn over the drawn one, the draw
    /// still made: a gate replays retail's clock-seeded picks with it.
    pub death_pins: Vec<std::collections::VecDeque<i32>>,
    /// Test-facing: the `crandom()` values a CoD2 weapon drop takes over the drawn ones (its climb,
    /// then its spin's roll, yaw and pitch), the draw still made: retail's draws are clock-seeded.
    pub drop_pins: std::collections::VecDeque<f64>,
    /// The player tags entities are linked to, by slot and tag, in the body's own frame as this
    /// frame's entity pass posed them (`Cod2Level::pose_linked_tags`).
    pub linked_tags: HashMap<(usize, String), (glam::Vec3, glam::Quat)>,
    /// CoD2 weapons dropped from a tag, waiting for the dropper's pose.
    pub tag_drops: Vec<crate::game::cod2_items::TagDrop>,
    /// The weapon files the registrations read, which the next level over
    /// the same paks takes ([`WeaponFiles`]).
    pub weapon_files: WeaponFiles,
    /// `g_fHitLocDamageMult[0]`, the `none` row of `info/mp_lochit_dmgtable`
    /// the level loaded (1 without one): the `radiusDamage` builtin's
    /// multiplier.
    pub hitloc_none: f32,
    /// The level's sound aliases in lower case, read at the first `soundExists`.
    pub sound_aliases: Option<std::collections::HashSet<String>>,
    /// The world's clip map, for the scripts' passed traces and the blasts'
    /// (`game::cod2_blast::passed`).
    pub clip: Option<std::sync::Arc<vcod_cod2::collision::ClipMap>>,
}

/// The weapon files CoD2's registrations read, by the name the script gave, kept across levels over
/// one search path. A reuse touches the file, so its iwd is referenced as a read's would be
/// (cod4-server-frame.md 9.7.2).
#[derive(Clone, Default)]
pub struct WeaponFiles {
    fs: std::rc::Weak<vcod_common::pk3::Pk3Fs>,
    files: HashMap<String, Rc<WeaponFile>>,
}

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
            script_structs: Vec::new(),
            callback: Cod2CallbackArgs::default(),
            clients: vec![Default::default(); MAX_CLIENTS],
            rand: Default::default(),
            game_seed: None,
            anims: None,
            death_pins: Vec::new(),
            drop_pins: Default::default(),
            linked_tags: HashMap::new(),
            tag_drops: Vec::new(),
            weapon_files: WeaponFiles::default(),
            hitloc_none: 1.0,
            sound_aliases: None,
            clip: None,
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

/// `SV_AddTestClient`'s state (cod_lnxded 0x808753c). `counter` is the process-wide `bot%d` number
/// and the bot address's port, `udp_slots` a bit for each slot a UDP client ever took (CoD1 only),
/// `added` what `Server` still has to give a `Client`.
#[derive(Default)]
pub struct TestClients {
    pub counter: u32,
    pub svs_time_ms: i32,
    pub udp_slots: u64,
    pub added: Vec<(usize, u16, String)>,
}

/// Which movement path `self spawn(origin, angles)` puts a client on, read off its `sessionstate`
/// (map-cycle doc 6.1). `dead` spawns as a spectator: nothing simulates it either.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpawnMode {
    Player,
    Spectator,
    Intermission,
}

/// One edge a weapon builtin made in a client's playerstate, queued because the sim lives in
/// `Server`. `ps.weapons`, `ps.weaponslots` and the viewmodel are not here: the host owns them and
/// `Server` mirrors them every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponOp {
    /// Index into `ps.ammoclip`, rounds.
    SetClip(usize, i16),
    /// Index into `ps.ammo`, rounds.
    SetAmmo(usize, i16),
    /// `takeAllWeapons`, whose host half (clearing `HostClient::weapons`) reaches
    /// the sim through the frame mirror; this is the playerstate half, the
    /// ammo and clip arrays emptied.
    TakeAll,
    /// `setSpawnWeapon`: `ps.weapon` set outright, with the machine reset to
    /// ready, which is what a spawn hands a player (object model doc,
    /// section 20).
    SetCurrent(u8),
}

/// A client's `ps.ammo` and `ps.ammoclip`: copied from the sim once a tick and moved by every
/// [`GameHost::weapon_op`] in between, so a pickup and a `dropItem` in one tick read each other's
/// writes.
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
            WeaponOp::SetClip(clip_index, rounds) => {
                if let Some(c) = self.clip.get_mut(clip_index) {
                    *c = rounds;
                }
            }
            WeaponOp::SetAmmo(ammo_index, rounds) => {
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
    /// `ent->takedamage` (`+0x171`): `ClientEndFrame` rewrites it from `sessionstate`, `player_die`
    /// sets it, so a death leaves the client a candidate until its own end frame (combat doc 14.5).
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
    /// `SetClientViewAngle`.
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
    /// UO's `setFatigue`.
    Fatigue(f32),
    /// `viewKick` of UO, CoD2 and CoD4: the hits of this frame so far get no feedback.
    ViewKick,
    /// UO's `Scr_Vehicle_Pain` on the driver: feedback for `damage` with
    /// no damage, from `from` (`None`: no direction).
    VehiclePain { damage: i32, from: Option<[f32; 3]> },
    /// `cloneplayer` made body `number` of him: it takes his velocity with the damage queued
    /// ahead of it.
    Cloned { number: u32 },
    /// CoD2's `shellShock` on a player with health: the `shellshock` anim
    /// event.
    ShellshockAnim,
}

/// `linkTo` and `unlink` on a client.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkOp {
    Link(crate::game::link::ClientLink),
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
    /// CoD2's `map`.
    Map,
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
    pub dflags: i32,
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

/// `getEntArray(text, key)`'s matches for a key routed to an engine slot, in entity order. An
/// answer holds while `ObjectTable::edits` and the slot's `slot_edits` both read what it was built
/// on (cod4-server-frame.md 9.1).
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

    /// A write to `ent`'s `slot` that read `old` before and `new` after: each answer over the slot
    /// current at `before` takes `ent` in or out and is restamped to `after`; any other goes.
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

/// Each atom's route and builtin, found on first use: the table lookups hash the name's text
/// (cod4-server-frame.md 9.7). Emptied when the interner ([`Cx::interner_id`]) or the profile
/// changes.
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
    "name",
];

/// A field name's place in [`PLAIN_EXCEPT`], `None` for a plain one.
type Except = Option<u8>;

/// `angles`' and `origin`'s [`Except`].
const ANGLES: Except = Some(0);
const ORIGIN: Except = Some(8);
const _: () = assert!(matches!(PLAIN_EXCEPT[0].as_bytes(), b"angles"));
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

/// What the scripts did to a player that ends with his life: `ClientSpawn`'s memset takes it on
/// every game, so a spawn replaces it whole.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClientLife {
    /// `ps.shellshockIndex`, `shellshockTime` and `shellshockDuration`, as
    /// `shellShock` wrote them. Mirrored into the sim like `viewmodel`.
    pub shellshock: [i32; 3],
    /// The level time `pingPlayer`'s compass flash stays until (1.1
    /// `client+0x2268`, CoD2 +0x283c, CoD4 +0x3108).
    pub ping_until: i32,
    /// What a script's `linkTo` holds him by, until its `unlink` or the parent's `delete`.
    pub linked_to: Option<EntId>,
    /// `freezeControls` on CoD2 (`gclient+0x27b4`) and CoD4 (+0x3080).
    pub frozen: bool,
    /// What the last look met, for `isLookingAt` (1.1 `client+0x2260`,
    /// CoD2 +0x282c).
    pub lookat: Option<EntId>,
    /// `g_inactivity`'s, and UO's `g_inactivityspectator`'s.
    pub idle: crate::game::inactivity::Timer,
    pub watched: crate::game::inactivity::Timer,
}

/// One client slot's share of the `gclient_t`: what the builtins write and what `Server` mirrors
/// in. A connect rebuilds it (`HostClient::reconnect`).
#[derive(Clone)]
pub struct HostClient {
    /// Written by `giveWeapon` and `setSpawnWeapon`, cleared by `spawn`. `Server` copies them into
    /// the sim every frame, since a thread past a `wait` can still change them.
    pub weapons: crate::weapons::PlayerWeapons,
    /// The viewmodel's model configstring index (object model doc 20), mirrored into the sim every
    /// frame.
    pub viewmodel: i32,
    /// What a spawn ends.
    pub life: ClientLife,
    pub ammo: AmmoArrays,
    /// Authoritative here: the `health` and `maxhealth` accessors read and write it, and `Server`
    /// mirrors it into the sim every frame.
    pub vitals: Vitals,
    /// The slot as `Server` last mirrored it, for the scoreboard and
    /// `player_die`'s follower walk, which run inside the VM.
    pub roster: Option<crate::game::scoreboard::RosterSlot>,
    /// The game's name for the client (1.1's `gclient+0x21b4`), the one
    /// home of the entity's `.name` too (`game::netname`).
    pub name: String,
    /// `newnetname` (1.1's `gclient+0x212c`): the last userinfo's cleaned name, which
    /// `updateClientNames` copies over `name`.
    pub new_name: String,
    /// Where the client's commands come from, which each engine writes ahead
    /// of them: the key of [`crate::game::script::CLIENT_STRING_BUDGET`].
    /// `None` for a client no engine holds (a test's).
    pub addr: Option<std::net::IpAddr>,
    /// The last usercmd's buttons, for `useButtonPressed`.
    pub buttons: u8,
    /// The last usercmd, mirrored in beside `buttons`: what the `spawn`
    /// builtin's think runs on 1.5 and UO.
    pub last_cmd: vcod_common::net::msg::UserCmd,
    /// 1.5's `allowSpectateTeam` mask (`gclient+0x2174`): bit `1 << team`
    /// refuses a follow of that team, `1 << 4` free flight. Session state:
    /// a spawn keeps it. `Server` reads it for the spectator rules.
    pub no_spectate: u8,
    /// The wire `ps.pm_type`, on which `G_TouchTriggers` gates (object model doc 8.2).
    pub pm_type: i32,
    /// `ps.on_ground`, for `isOnGround` (object model doc 23.5).
    pub on_ground: bool,
    /// The stance, for UO's `getStance`.
    pub stance: vcod_common::pmove::Stance,
    /// `ps.fatigueScale` and `pm_flags` 0x20, mirrored beside `stance` and set by `spawn`: UO's
    /// `getFatigue` and `isADS`.
    pub fatigue: f32,
    pub ads: bool,
    /// The prone cone, mirrored beside `stance` and set by `spawn`: what
    /// `setPlayerAngles` holds the entity's `angles` in.
    pub prone_cone: Option<vcod_common::pmove::ProneCone>,
    /// The eye, `[pitch, yaw]` aim and `rifleBullet` weapon flag as the tick
    /// left them, for the aim trace `Cod1Module::run_frame_cod1` runs after
    /// the script frame.
    pub aim: ([f32; 3], [f32; 2], bool),
    /// The previous cmd's buttons, for the use key's rising edge
    /// (`ClientThink_real` 0x40106..0x4011d).
    pub old_buttons: u8,
    /// `ps.grenadeTimeLeft`: what a death drops (combat doc 5.1 step 5).
    pub grenade_ms: i32,
    /// The box height (`maxs.z - mins.z`, by stance), which `Drop_Weapon` launches from.
    pub height: f32,
    /// The eye off the feet, lean included: what `CanDamage` probes a client from (combat doc
    /// 14.3).
    pub eye_offset: glam::Vec3,
    /// `r.currentOrigin` at the last link, moved by `setOrigin` too: where the `radiusDamage` walk
    /// finds the box (combat doc 14.3).
    pub link_origin: [f32; 3],
    /// The entity state as the tick's moves left it, mirrored in before the script frame.
    pub entity_state: Option<vcod_common::net::msg::EntityState>,
    /// A live, playing client's body as the tick's moves left it: what a scripted blast's
    /// `CanDamage` traces meet (combat doc 14.4).
    pub body: Option<crate::game::combat::HitBody>,
    /// The posed model, live or dead, also mirrored before every damage callback: what `dropItem`'s
    /// tag lookup poses (items doc 8).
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
    /// `client+0x3e8`, the client's own copy of the objective records. The filter writes into it,
    /// so a record it blanks keeps the fields the last copy left there
    /// ([`GameHost::objectives_for`]).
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
            new_name: String::new(),
            addr: None,
            buttons: 0,
            last_cmd: vcod_common::net::msg::NULL_USERCMD,
            no_spectate: 0,
            pm_type: 0,
            on_ground: false,
            stance: vcod_common::pmove::Stance::Stand,
            fatigue: 1.0,
            ads: false,
            prone_cone: None,
            aim: ([0.0; 3], [0.0; 2], false),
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
            // Mirrored in from the sim every tick (`replay_moves`).
            prone_cone: old.prone_cone,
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
    /// Client lifecycle events the netcode raised, drained by `run_frame`: a callback run inline
    /// from `SV_ClientCommand` would reenter the VM mid-frame.
    pub client_events: Vec<ClientEvent>,
    /// Server commands the script asked for, drained by `Server` after `run_frame`: a builtin
    /// cannot reach the netchan.
    pub client_commands: crate::game::commands::ClientCommands,
    /// Spawns the script performed this frame, drained by `Server` after `run_frame`.
    pub client_spawns: Vec<SpawnRequest>,
    /// Test-only: each slot's queue of `(origin, angles)` that its next
    /// playing `spawn` takes in place of the script's pick.
    pub spawn_pins: Option<SpawnPins>,
    /// `addTestClient`'s engine half, mirrored with `Server`.
    pub test_clients: TestClients,
    pub clients: Vec<HostClient>,
    /// How many slots the CoD1 engine has (its `sv_maxclients`), set where
    /// `Server` mirrors the roster; `MAX_CLIENTS` until then and on CoD2
    /// and CoD4. `addTestClient` searches no further.
    pub engine_slots: usize,
    /// What the weapon builtins did to a client's ammo and current weapon, in call order. Edges,
    /// applied once each after `run_frame`: a full clip applied every frame would make the weapon
    /// bottomless.
    pub client_weapon_ops: Vec<(usize, WeaponOp)>,
    /// `G_RunFrame`'s trigger queue, `(trigger, toucher)`, handed out in rounds once the frame's
    /// clock is set (`ScriptRuntime::trigger_rounds`).
    pub trigger_fires: Vec<(EntId, EntId)>,
    /// `setarchive`'s flag: whether the engine keeps a frame archive for
    /// the killcam (`crate::archive`).
    pub archive_on: bool,
    /// `(entity, event, args)` for every notify retail raises on the spot outside a script step.
    /// Nothing runs between them on retail, so the next frame's start wakes the same waiters.
    pub engine_notifies: Vec<(EntId, &'static str, Vec<Value>)>,
    /// UO: what each client wore at every `G_DObjUpdate` a script ran on
    /// him, in order (`link::model_changed`), for the sim's DObj to take
    /// ahead of the end frame's update.
    pub dobj_updates: Vec<(usize, crate::game::hitrig::Assembly)>,
    /// What `finishPlayerDamage` did to a client this frame, applied to the sim once each after
    /// `run_frame`.
    pub client_sim_ops: Vec<(usize, SimOp)>,
    /// What `linkTo` and `unlink` did to a client this frame. Edges, like `client_sim_ops`.
    pub client_link_ops: Vec<(usize, LinkOp)>,
    /// The map's weapon table, for the fields the builtins need: the ammo and
    /// clip indexes an op addresses, and the rounds it hands out.
    pub weapons: std::rc::Rc<crate::weapons::WeaponTable>,
    /// Runtime configstring slot allocators, one per engine indexer
    /// (`G_ModelIndex` and its siblings).
    pub allocators: Allocators,
    /// The 140/204 configstring mirror is rebuilt from it. `Server` seeds it at load and reads it
    /// back every frame.
    pub cvars: crate::cvars::Cvars,
    pub timeout: crate::game::timeout::MatchTimeout,
    /// The running vote, reset with the level.
    pub vote: crate::game::vote::Vote,
    /// A slot `Cmd_Vote_f` drops for its complaints; `Server` drops it
    /// before it sends the vote's lines.
    pub complaint_drop: Option<usize>,
    /// The frame did not move the game clock (`G_IsInMatchTimeout`,
    /// 1.5b 0x51043: `level.frametime == 0`).
    pub frozen: bool,
    /// The map's collision, set by each level load; `None` in a unit test, where `bulletTrace`
    /// reports a clean miss.
    pub world: Option<std::rc::Rc<crate::world::World>>,
    /// Counts the script's link changes of submodel brushes (`delete`,
    /// `notSolid`, `solid`): the bots' navigation graph is rebuilt once
    /// they settle (`Server::step_bots`).
    pub brush_links: u32,
    /// The engine's entity area tree, which every link and unlink of an
    /// entity goes through and a blast's victim walk reads
    /// (`crate::area`, combat doc 14.7).
    pub area: crate::area::AreaTree,
    /// The game's libc `rand()`. CoD1's is the engine's glibc stream, shared and `srand`ed at each
    /// level's load (`Carry::rand`, map-cycle doc 4.8.1); CoD2's and CoD4's a host-local xorshift.
    pub rng: crate::engine::core::LibcRand,
    /// CoD1's `holdrand`: the script's four draws, the grenade's launch tumble and UO's barrage.
    /// Each level's load seeds it (`Carry::seed`, map-cycle doc 4.8). CoD2 keeps its own
    /// (`Cod2HostState::rand`).
    pub holdrand: vcod_common::rng::HoldRand,
    /// Every `print` and `logPrint` line, in order, for the tests and gates
    /// that replay a retail capture (`games_mp.log` is [`Self::log_printf`]'s).
    /// Kept only while [`KEEP_SCRIPT_LOG`] holds; the server binary clears it.
    pub script_log: Vec<String>,
    /// The `G_LogPrintf` lines (`logPrint`, `ExitLevel`, chat, pickups),
    /// each with `level.time`, for the engine to write to `games_mp.log`
    /// (`engine::gamelog`).
    pub game_log: Vec<(i32, String)>,
    /// `level.time` in ms, set by `ScriptRuntime::load` and by every `run_frame`.
    pub level_time_ms: i32,
    /// `level.time - level.previousTime`.
    pub frame_ms: i32,
    /// CoD2's one open script file ([`builtins::file`]).
    pub script_file: Option<builtins::file::ScriptFile>,
    /// `level.startTime`: the level time `G_InitGame` ran at (1.1 `level+0x1f4`, CoD2 0x864c578).
    pub start_time_ms: i32,
    /// `level.initializing` (`level+0x1c`): set while the bootstrap's three entry points run to
    /// their first `wait`, cleared after (0x4fc5d, 0x4fe7e). A host no bootstrap has finished on
    /// reads set.
    pub initializing: bool,
    /// The level time the players' DObjs were last advanced to: the last
    /// frame's until `G_DObjUpdateServerTime` runs past the frame's first
    /// thread pass (`G_RunFrame` 0x50653, 0x506ed), this frame's after.
    pub dobj_time_ms: i32,
    /// When each bone of each client's skeleton was posed under the current stamp, and the controls
    /// his last build eased to. A bone keeps the pose the stamp first asked for (cod_lnxded
    /// 0x0808cdf8, 0x0808c870, 0x080c4eb8; movers doc 15.9).
    pub dobj_posed: Vec<crate::game::combat::DobjStamps>,
    /// `level+0x29f0`, the one-shot latch `map_restart` and `exitLevel` share (map-cycle doc 1):
    /// the second call is an error naming whichever got there first.
    pub level_latch: LevelLatch,
    /// One client's `pers[]` from the outgoing level, by slot, installed by
    /// `spawn_client` at the `ClientConnect` a restart reruns and taken as
    /// it goes in. Empty on a boundary that kept nothing.
    pub pers_carry: Vec<Option<vcod_gsc::ArrayCarry>>,
    /// The console lines those two builtins queued
    /// (`trap_SendConsoleCommand`). `Server` drains them after the script
    /// frame and runs them at the top of its next tick (`EXEC_APPEND`).
    pub console: Vec<String>,
    /// Who owns a client's name, from `setClientNameMode`. Only CoD4's
    /// userinfo change reads it.
    pub client_name_mode: builtins::cvar::ClientNameMode,
    /// The registered-item bitset, mirrored into configstring 8 (`crate::items`).
    pub items: crate::items::Items,
    /// The game module's tables for the server's protocol (`crate::defs`):
    /// the weapon list, the item rows, the means of death and, through
    /// `defs.proto.cs`, where the configstring blocks sit.
    pub defs: Rc<crate::defs::Defs>,
    /// The game version whose scripts run here and every rule it differs
    /// in (`game::profile`); `defs` starts as its tables.
    pub profile: &'static crate::game::profile::HostProfile,
    /// What `profile`'s tables answer for each field and builtin name,
    /// per atom ([`AtomMemo`]).
    memo: AtomMemo,
    pub radiant_keys: std::collections::HashMap<String, fields::FieldType>,
    /// The game's own state beside the shared tables ([`HostExt`]), read
    /// through [`GameHost::cod2`].
    pub ext: HostExt,
    /// `register_item` reads a weapon's models through this; without it, on a fresh host, an item
    /// registers its bit and no model.
    pub fs: Option<std::rc::Rc<vcod_common::pk3::Pk3Fs>>,
    /// The level's asset source where it is not the paks: CoD4's zones
    /// over its iwds (`game::cod4`). `None` on CoD1 and CoD2, which read
    /// [`Self::fs`].
    pub assets: Option<std::rc::Rc<dyn vcod_common::asset_source::AssetSource>>,
    /// Each turret's live record, built at spawn from its weapon file and its own keys. Mount, aim,
    /// fire and release mutate it in place.
    pub turrets: std::collections::HashMap<EntId, crate::game::turret::TurretRecord>,
    pub misc_spawners: std::collections::HashSet<EntId>,
    /// Empty on 1.1 and 1.5.
    pub vehicles: crate::game::vehicle::Vehicles,
    /// Script entities UO's `setTakeDamage(1)` opened to `G_Damage`
    /// (`ent+0x17d`, game.mp.uo 0x691d2): bas's bases.
    pub script_takedamage: std::collections::BTreeSet<EntId>,
    /// The `script_model`s `setContents` was called on: no move clips the 0x2080 of the others.
    pub solid_models: std::collections::BTreeSet<EntId>,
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
    pub missiles: crate::game::missile::Missiles,
    pub barrages: Vec<crate::game::artillery::Barrage>,
    pub movers: crate::game::mover::Movers,
    /// A `G_Error` raised in the entity pass: the rest of the frame does
    /// not run and the server drops the level (`Server::drop_level`).
    pub game_error: Option<String>,
    /// `linkTo` records of every linked entity that is not a client
    /// (`crate::game::link`).
    pub links: crate::game::link::Links,
    /// Retail keeps this state on the `gentity_t`.
    pub triggers: crate::game::trigger::Triggers,
    /// Per lump-27 model, its clip bounds (`mapworld::Model::clip_bounds`); empty in a test that
    /// mounts no map.
    pub model_bounds: Vec<([f32; 3], [f32; 3])>,
    /// Per lump-27 model, its brushes as clip planes, which the touch pass's exact test measures
    /// against (`trigger::model_brush_hulls`).
    pub model_brushes: Vec<Vec<crate::game::trigger::BrushHull>>,
    /// `setPlayerIgnoreRadiusDamage`'s flag, on the level and not on a client (combat doc 14.2).
    /// Only the `radiusDamage` builtin reads it, never a grenade's blast.
    pub ignore_radius_damage: bool,
    /// `level+0x29F4`, the copy of that flag the builtin takes for the length of its walk (14.2):
    /// the word the walk tests per victim.
    pub radius_ignore_active: bool,
    /// The `radiusDamage` walks under way, innermost last: a damage callback
    /// can call the builtin again before its first `wait`.
    pub blasts: Vec<crate::game::blast_walk::BlastWalk>,
    /// Where each `radiusDamage` since the server last asked went off, and
    /// the client its attacker argument named (UO, CoD4), for CoD1's bots'
    /// hearing; CoD2's and CoD4's frames drop them unread.
    pub blast_noises: Vec<([f32; 3], Option<usize>)>,
    /// Each bomb plant or defuse sound a client played: where he stood, his slot and the level
    /// time, for the bots. [`crate::game::builtins::sound::note_objective`] drops any a second old,
    /// so a server with no bots keeps none.
    pub objective_noises: Vec<([f32; 3], usize, i32)>,
    /// Each quick message a client played that the bots read
    /// ([`crate::game::builtins::sound::QUICK_ALIASES`]): his slot, the
    /// message and the level time, kept as [`Self::objective_noises`] are.
    pub quick_calls: Vec<(usize, crate::game::builtins::sound::QuickCall, i32)>,
    /// What retail's `vmMain` case 16 returns: whether the outgoing level asked to keep `pers` and
    /// `game` across the boundary (map-cycle doc 1).
    pub save_persist: bool,
    /// `level+0x1fc` and `level+0x200`, axis first (map-cycle doc 6.3).
    pub team_scores: [i32; 2],
    /// `level+0x20c`: a score or the roster changed (map-cycle doc 6.3). The scoreboard drain
    /// clears it whether or not a client is in intermission.
    pub ranks_dirty: bool,
    /// `level+0x20`, the 16 objective records (object model doc 23.3). An unattached one reads
    /// `entNum` 0x3ff, so a fresh table starts there, not at 0.
    pub objectives: [Objective; MAX_OBJECTIVES],
    /// Each xmodel's collision triangles in its own frame, by `.model` name, loaded at the map
    /// load's end ([`Self::load_script_models`]) or the first time a trace meets an entity carrying
    /// it; `None` for a name that did not load or has no collision.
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
    /// [`GameHost::placed_script_models`]' walk, in entity order, as of `ObjectTable::edits`, the
    /// `classname` and `model` slots' edits and the profile.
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
    /// Test-facing: the points the next barrage incomings land on over the drawn ones, the draws
    /// still made: retail's are clock-seeded (map-cycle doc 4.8).
    pub barrage_pins: std::collections::VecDeque<glam::Vec3>,
}

/// A `mins`, `maxs` pair.
pub type Bounds = ([f32; 3], [f32; 3]);

/// An xmodel's collision triangles in its own frame with its surfaces over
/// them ([`vcod_common::props::bind_collision_surfs`]).
pub type ModelClip = (std::sync::Arc<[ModelTri]>, std::sync::Arc<[ModelSurf]>);

/// [`GameHost`]'s xmodel caches, which [`crate::game::script::Carry`] hands a restart (map-cycle
/// doc 4.9).
#[derive(Clone, Default)]
pub struct ModelCaches {
    pub collision: HashMap<String, Option<ModelClip>>,
    pub bounds: HashMap<String, Option<Bounds>>,
    pub rigs: HashMap<String, Option<std::sync::Arc<crate::game::vehicle::seat::Rig>>>,
    /// The flagged reads behind each `collision` and `bounds` entry.
    pub reads: ModelReads,
    /// Those of the entries no level used since the flags were cleared.
    pub untouched: ModelReads,
    /// The paks the caches came off, for a load that cleared the referenced flags (a CoD2 `map` or
    /// `map_restart`): a level over them touches each entry's reads on its first use
    /// (cod4-server-frame.md 9.1).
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

/// Per client slot, the spawn points a gate replays from a retail capture, in spawn order, `None`
/// for the script's own pick: retail's generator is clock-seeded (map-cycle doc 4.8).
pub type SpawnPins = std::rc::Rc<std::cell::RefCell<Vec<std::collections::VecDeque<SpawnPin>>>>;
/// One replayed spawn: `(origin, angles)`, or `None` for the script's own.
pub type SpawnPin = Option<([f32; 3], [f32; 3])>;

/// Any non-zero constant works; a zero state is the one xorshift degenerates on.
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
    /// the name taken, the entity allocated with any carried `pers`. The
    /// caller runs `CodeCallback_PlayerConnect` on the entity it returns.
    pub fn connect_client(&mut self, cx: &mut Cx, slot: usize, name: &str) -> Option<EntId> {
        // A reconnect must not inherit the previous occupant's weapons, health or spectate mask in
        // the frames before its first `spawn`.
        let g_speed = self.cvars.int("g_speed");
        if let Some(c) = self.clients.get_mut(slot) {
            c.reconnect(g_speed);
        }
        self.set_client_name(slot, name);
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
        let team = Value::String(cx.intern_exact(self.profile.connect_team));
        if let Some(c) = self.ents.get_mut(id).and_then(|e| e.client.as_mut()) {
            c[fields::client_index("sessionteam")] = team;
        }
        Some(id)
    }

    /// The vitals half of `player_die`, the one place a client dies (combat doc 5.1 step 10). The
    /// rest waits for the killed callback's return ([`GameHost::player_died`]).
    pub fn die(&mut self, slot: usize) {
        let v = &mut self.clients[slot].vitals;
        v.health = 0;
        v.dead = true;
        v.takedamage = true;
    }

    /// `player_die` past the killed callback, whose own traces still meet the dying man (combat doc
    /// 5.1.3): the follower walk, then the corpse's contents and box. Not for one it respawned.
    pub fn player_died(&mut self, cx: &mut Cx, slot: usize) {
        self.player_die_walk(cx, slot);
        if !self.clients.get(slot).is_some_and(|c| c.vitals.dead) {
            return;
        }
        if let Some(c4) = self.as_cod4_mut() {
            c4.trace_bodies.retain(|b| b.entity != slot as u32);
        }
        // `player_die` relinks, so the dying player goes to its node's head (combat doc 14.7) with
        // the box `isTouching` reads until his next cmd (object model doc 22.3).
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

    /// Whether client `slot`'s last link has `CONTENTS_BODY`: a body a trace meets.
    pub fn body_linked(&self, slot: usize) -> bool {
        let link = self.area.last_link(slot as u32);
        link.is_some_and(|l| l.contents & vcod_common::movetrace::CONTENTS_BODY as i32 != 0)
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
        if let Some(e) = self.ents.get_mut_quiet(id) {
            e.link = Some(shape);
        }
        self.link_entity(cx, id);
    }

    pub fn link_trigger(&mut self, cx: &mut Cx, id: EntId) {
        crate::game::trigger::link(self, cx, id, 0);
    }

    /// A write of `r.contents` with no link after it: the tree keeps the
    /// entity where it is and its walk tests the new contents.
    pub fn set_link_contents(&mut self, id: EntId, contents: i32) {
        if let Some(shape) = self.ents.get_mut(id).and_then(|e| e.link.as_mut()) {
            shape.contents = contents;
            self.area.set_contents(id.0, contents);
            if shape.kind == crate::game::entity::LinkKind::ScriptModel {
                self.solid_models.insert(id);
            }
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

    /// [`Self::link_entity`] at `pose` (origin, angles) rather than the fields: a mover's runs a
    /// frame ahead of what script reads (movers doc 8). Every link first snaps `.angles`, linked or
    /// not (`link_snap`, movers doc 12.2).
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
        // `CM_LinkEntity` takes a model with no contents of its own out of the tree, and the world's
        // has none (CoD2 0x805e390; movers doc 19.1).
        let world_shaped = |t: &crate::game::trigger::Trigger| t.shape.model == Some(0);
        if self.profile.game != vcod_common::game::Game::Cod1
            && self.triggers.get(id).is_some_and(world_shaped)
        {
            self.area.unlink(id.0);
            return;
        }
        let link = match shape.kind {
            LinkKind::Brush | LinkKind::ScriptBrush => {
                let brush = match &self.ext {
                    HostExt::Cod4(_) => crate::area::Link::brush_cod4,
                    HostExt::Cod2(_) => crate::area::Link::brush_cod2,
                    _ => crate::area::Link::brush,
                };
                brush(origin, angles, shape.mins, shape.maxs, shape.contents)
            }
            // `svFlags` 4 and a DObj: the world box is its own, the filing the model's.
            LinkKind::ScriptModel | LinkKind::Vehicle => {
                let (mins, maxs, contents) = (shape.mins, shape.maxs, shape.contents);
                let link = match shape.kind {
                    LinkKind::Vehicle => {
                        crate::area::Link::brush(origin, angles, mins, maxs, contents)
                    }
                    _ => crate::area::Link::boxed(origin, mins, maxs, contents),
                };
                let model = cx.intern_folded("model");
                let name = match self.get_field(cx, id, model) {
                    Value::String(s) => cx.resolve(s).to_string(),
                    _ => String::new(),
                };
                if self.as_cod4().is_some() {
                    let r = crate::game::cod4::dobj_radius(self, cx, id, &name);
                    link.filed_about(origin, r)
                } else {
                    match self.model_bounds_of(&name) {
                        Some((lo, hi)) => link.filed_under(
                            [origin[0] + lo[0], origin[1] + lo[1]],
                            [origin[0] + hi[0], origin[1] + hi[1]],
                        ),
                        None => link,
                    }
                }
            }
            LinkKind::Item | LinkKind::Turret => {
                crate::area::Link::boxed(origin, shape.mins, shape.maxs, shape.contents)
            }
        };
        self.area.link(id.0, &link);
        // What a round reads as the contents of a hit on its brushes.
        if let (Some(n), Some(world)) = (
            self.ents.get(id).and_then(|e| e.brush_model),
            self.world.as_ref(),
        ) && n != 0
            && matches!(shape.kind, LinkKind::Brush | LinkKind::ScriptBrush)
        {
            world
                .collision
                .set_model_contents(n as usize, shape.contents);
        }
        // `bas.gsc` lifts a base's `rubble` with a bare `origin` write. A mover has posed it
        // already.
        self.pose_clip(id, origin.into(), angles.into());
    }

    /// Puts a brush entity's clip at `origin` and `angles`: a trace reads `r.currentOrigin` and
    /// `r.currentAngles` as it finds them, linked or not (movers doc 22).
    pub fn pose_clip(&mut self, id: EntId, origin: glam::Vec3, angles: glam::Vec3) {
        let Some(e) = self.ents.get(id) else {
            return;
        };
        if let (Some(n), Some(world)) = (e.brush_model.filter(|n| *n != 0), &self.world) {
            world.collision.set_model_pose(n as usize, origin, angles);
        }
        if let (Some(world), Some(shape)) = (self.world_copy_of(id), e.link) {
            let pose = (origin, angles, shape.contents);
            world.collision.set_world_copy(id.0, Some(pose));
        }
        if let Some(c4) = self.as_cod4_mut()
            && let Ok(i) = c4.brushes.binary_search_by_key(&id.0, |b| b.entity)
        {
            let b = &mut Rc::make_mut(&mut c4.brushes)[i];
            (b.origin, b.angles) = (origin, angles);
        }
    }

    /// `solid()` and `notSolid()` on a CoD4 brush entity: the traces after the call in the same
    /// frame meet it or pass it (cod4-collision.md 3.4.1.2).
    pub fn list_brush4(&mut self, cx: &mut Cx, id: EntId, solid: bool) {
        let model = self.ents.get(id).and_then(|e| e.brush_model);
        let listed = match model.filter(|n| solid && *n != 0) {
            Some(n) if self.as_cod4().is_some() => Some(self.brush4(cx, id, n as usize)),
            _ => None,
        };
        if let Some(c4) = self.as_cod4_mut() {
            let brushes = Rc::make_mut(&mut c4.brushes);
            brushes.retain(|b| b.entity != id.0);
            let at = brushes.partition_point(|b| b.entity < id.0);
            brushes.splice(at..at, listed);
        }
    }

    /// Brush entity `id` as it stands, with inline model `model`.
    pub fn brush4(
        &mut self,
        cx: &mut Cx,
        id: EntId,
        model: usize,
    ) -> crate::game::cod4::clip::Brush4 {
        let [origin, angles] = ["origin", "angles"]
            .map(|f| cx.intern_folded(f))
            .map(|f| self.vec_field_at(cx, id, f));
        crate::game::cod4::clip::Brush4 {
            entity: id.0,
            model,
            origin,
            angles,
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

    /// `id`'s `r.mins`, `r.maxs` off its `*N`, 0 for none (`trap_SetBrushModel`: the lump box a
    /// unit out, cod11-movers.md 18).
    pub fn brush_box(&self, id: EntId) -> ([f32; 3], [f32; 3]) {
        let model = self.ents.get(id).and_then(|e| e.brush_model).unwrap_or(0);
        let bounds = self.model_bounds.get(model as usize);
        bounds.copied().unwrap_or_default()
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

    /// A script trace's bones, posed at `now_ms`.
    pub fn bone_ctx<'a>(
        &'a mut self,
        fs: Option<&'a vcod_common::pk3::Pk3Fs>,
        anims: Option<&'a vcod_common::animtree::PlayerAnims>,
        now_ms: i32,
    ) -> Option<crate::game::combat::BoneTraceCtx<'a>> {
        let arith = vcod_common::patch::Arith::for_protocol(self.defs.proto);
        let (rigs, posed) = (&mut self.hit_rigs, &mut self.dobj_posed);
        crate::game::combat::BoneTraceCtx::of(fs, anims, rigs, now_ms, posed, arith)
    }

    /// A client's `r.mins`/`r.maxs`: the stance box its last cmd's pmove left (object model doc
    /// 22.3).
    pub fn client_box(&self, slot: usize) -> ([f32; 3], [f32; 3]) {
        use vcod_common::pmove::HALF_WIDTH;
        (
            [-HALF_WIDTH, -HALF_WIDTH, 0.0],
            [HALF_WIDTH, HALF_WIDTH, self.clients[slot].height],
        )
    }

    /// Entity `id` as a blast measures it, `None` when a blast cannot damage it: a turret (combat
    /// doc 14.6), a linked `func_static` with `takedamage` (movers doc 21), a door, what
    /// `setTakeDamage` opened, a `trigger_damage`, a UO vehicle or a shootable grenade.
    pub fn blast_entity(
        &mut self,
        cx: &mut Cx,
        id: EntId,
    ) -> Option<crate::game::combat::EntityVictim> {
        use vcod_common::collision::Pusher;
        let victim = |origin, (mins, maxs): Bounds, brush, vehicle_link| {
            Some(crate::game::combat::EntityVictim {
                id,
                origin,
                mins: glam::Vec3::from(mins),
                maxs: glam::Vec3::from(maxs),
                brush,
                vehicle_link,
            })
        };
        let pusher = |model: usize| match model {
            0 => Pusher::Copy(id.0),
            m => Pusher::Model(m),
        };
        let origin = cx.intern_folded("origin");
        let at = match self.get_field(cx, id, origin) {
            Value::Vector(at) => Some(glam::Vec3::from(at)),
            _ => None,
        };
        if self.turrets.contains_key(&id) {
            return victim(at?, crate::game::turret::TURRET_BOX, None, None);
        }
        let model = self.ents.get(id).and_then(|e| e.brush_model);
        let opened = self.script_takedamage.contains(&id);
        if crate::game::mover::is_damageable_static(self, id) || (opened && model.is_some()) {
            let model = model.unwrap_or(0) as usize;
            let bounds = self.model_bounds.get(model).copied()?;
            return victim(at?, bounds, Some(pusher(model)), None);
        }
        if opened {
            // A script model links as a point until `setBounds`.
            let link = self.ents.get(id).and_then(|e| e.link);
            let bounds = link.map_or(([0.0; 3], [0.0; 3]), |l| (l.mins, l.maxs));
            return victim(at?, bounds, None, None);
        }
        // A door off its link's box: a turned one links a box of its farthest corner's radius about
        // its origin (movers doc 26.9).
        if crate::game::mover::door::is_damageable(self, id) {
            let (at, link) = (at?, self.area.last_link(id.0)?);
            let mins = glam::Vec3::from(link.absmin) + glam::Vec3::ONE - at;
            let maxs = glam::Vec3::from(link.absmax) - glam::Vec3::ONE - at;
            let brush = pusher(model.unwrap_or(0) as usize);
            return victim(at, (mins.into(), maxs.into()), Some(brush), None);
        }
        // A `trigger_damage`, measured off its brush model's box (combat doc 14.8).
        let unlinked = self.ents.get(id).is_none_or(|e| e.unlinked);
        if self.is_damage_trigger(id) {
            let shape = self.triggers.get(id).filter(|_| !unlinked)?.shape;
            let brush = shape.model.map(|m| pusher(m as usize));
            return victim(at?, (shape.mins, shape.maxs), brush, None);
        }
        // A UO vehicle takes blasts on its collmap's box.
        if let Some(v) = self.vehicles.live.get(&id) {
            if !v.takedamage || unlinked {
                return None;
            }
            let (bounds, brush) = match v.collmap.and_then(|n| self.model_bounds.get(n as usize)) {
                Some(b) => (*b, Some(Pusher::Copy(id.0))),
                None => {
                    let info = self.vehicles.info_of(v);
                    ((info.mins, info.maxs), None)
                }
            };
            let link = self
                .area
                .last_link(id.0)
                .map(|l| (glam::Vec3::from(l.absmin), glam::Vec3::from(l.absmax)));
            return victim(glam::Vec3::from(v.pose.origin), bounds, brush, link);
        }
        // A shootable grenade that still takes damage (`G_GrenadeDie`).
        use crate::game::missile::{SHOOTABLE_MAXS, SHOOTABLE_MINS};
        let bounds = (SHOOTABLE_MINS.into(), SHOOTABLE_MAXS.into());
        victim(self.missiles.blast_target(id)?, bounds, None, None)
    }

    /// `G_Damage` on an entity with no client: a vehicle's arm (the caller runs the riders of one
    /// it kills, `vehicle::die`), a `func_static`'s or a door's `use` arm, or else
    /// [`Self::damage_entity`]. Returns the notifies to raise, in order.
    pub fn damage_nonclient(
        &mut self,
        cx: &mut Cx,
        id: EntId,
        damage: i32,
        attacker: EntId,
        hit: &EntityHit,
    ) -> Vec<(&'static str, Vec<Value>)> {
        if self.vehicles.live.contains_key(&id) {
            return crate::game::vehicle::vehicle_damage(
                self,
                cx,
                id,
                Some(hit.inflictor),
                Some(attacker),
                glam::Vec3::from(hit.dir).normalize_or_zero().to_array(),
                hit.point,
                damage,
                hit.dflags,
                &hit.mod_,
            );
        }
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

    /// A script's move of a client (`setOrigin`, `spawn`), which relinks him at once: a later
    /// spawn's think and a scripted blast in the same frame meet him there (player-clip doc 13.5).
    /// `None` takes the body out.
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

    /// The other live players as a `Pmove` meets them, off [`HostClient::body`], and
    /// [`Self::model_bodies`]: what the spawn's think moves among. A body `StuckInClient` marked a
    /// corpse still reads as one here.
    pub fn move_bodies(&mut self, cx: &mut Cx, except: usize) -> Vec<vcod_common::movetrace::Body> {
        let models = self.model_bodies(cx);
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
                    capsule: true,
                })
            })
            .chain(models)
            .collect()
    }

    /// `ClientImpacts` (1.1d 0x3f780, 1.5b 0x38574, UO 0x3f9ba; player-clip doc 13) after a
    /// client's `Pmove`, as `(notified, other)` pairs: per entity touched, once, the client with
    /// it, then it with the client.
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

    /// `G_Trigger` (1.5b 0x69f68, UO 0x76218; 1.1d inlines it): queues a `"trigger"` for
    /// `G_RunFrame`'s rounds. False with the queue full, where the caller notifies on the spot as
    /// retail does (language doc, "Engine notifies and the trigger queue").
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

    /// `G_Damage` on an entity with no client: at least 1 off `health`, held at -999. Returns the
    /// notifies to raise, in order (combat doc 4.2). `"death"` goes out on every hit at or below 0,
    /// since nothing clears `takedamage`.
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
                let model = vcod_common::model::load(&**fs, name.strip_prefix("xmodel/")?);
                let model = vcod_common::asset_source::warn_broken(&**fs, name, model)?;
                let (tris, surfs) = vcod_common::props::bind_collision_surfs(&model);
                (!tris.is_empty()).then(|| (tris.into(), surfs.into()))
            })
        });
        self.xmodel_collision.insert(name.to_string(), tris.clone());
        self.xmodel_reads.collision.insert(name.to_string(), paths);
        tris
    }

    /// Whether a trace may meet script model `id`: not once `delete` has unlinked it, nor without
    /// contents.
    fn model_stands(&self, id: EntId) -> bool {
        let empty = |l: crate::game::entity::LinkShape| l.contents == 0;
        (self.ents.get(id)).is_some_and(|e| !e.unlinked && !e.link.is_some_and(empty))
    }

    /// Every standing `script_model` whose xmodel has collision, hidden ones too (combat doc 2.7).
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
            if !self.model_stands(id) {
                continue;
            }
            let Some(clip) = self.xmodel_tris(name) else {
                continue;
            };
            let bounds = self
                .model_bounds_of(name)
                .map(|(lo, hi)| (glam::Vec3::from(lo), glam::Vec3::from(hi)));
            out.push(crate::game::combat::PlacedModel {
                id,
                origin: vec(self.get_field(cx, id, origin)),
                axis: vcod_common::props::rotation(vec(self.get_field(cx, id, angles))),
                mesh: crate::game::combat::ModelMesh::Bind(clip),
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
            if !self.model_stands(*id) {
                continue;
            }
            if self.xmodel_tris(name).is_some() {
                self.model_bounds_of(name);
            }
        }
    }

    /// The collision and bounds of every script model no script deleted, so that no round's tick
    /// loads what the map load placed. The caller has made the level's pak lists by then: they name
    /// the paks of the load's own reads.
    pub fn load_script_models(&mut self, cx: &mut Cx) {
        for (id, name) in self.script_models(cx).iter() {
            if self.ents.get(*id).is_some_and(|e| !e.unlinked) {
                self.xmodel_tris(name);
                self.model_bounds_of(name);
            }
        }
    }

    /// Each linked `script_model` with contents a move can clip, as its box about its origin, a
    /// point unless a script gave it one (`SV_ClipMoveToEntity`'s `CM_TempBoxModel` arm, UO
    /// 0x809a72a; combat doc 2.1).
    pub fn model_bodies(&mut self, cx: &mut Cx) -> Vec<vcod_common::movetrace::Body> {
        let origin = cx.intern_folded("origin");
        let linked: Vec<(EntId, crate::game::entity::LinkShape)> = self
            .solid_models
            .iter()
            .filter_map(|&id| Some((id, self.ents.get(id).filter(|e| !e.unlinked)?.link?)))
            .collect();
        linked
            .into_iter()
            .map(|(id, l)| vcod_common::movetrace::Body {
                entity: id.0,
                origin: self.vec_field_at(cx, id, origin),
                mins: l.mins.into(),
                maxs: l.maxs.into(),
                contents: l.contents as u32,
                capsule: false,
            })
            .collect()
    }

    /// Every in-use `script_model` with its `.model` text, in entity order, walked again only once
    /// a slot was spawned, freed or reached mutably (`ObjectTable::edits`).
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

    /// What one victim's `CanDamage` traces meet besides the world and the bodies: every script
    /// model but the victim, and on UO every vehicle's hull but the victim's own and one it drives
    /// (coduo-vehicles.md 13).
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
            self.cvars.float("g_speed") as i32
        }
    }

    /// What `ClientEndFrame` stores in every playing body's `ps.gravity`:
    /// `(int)g_gravity.value`, truncated, on all three servers (1.1d
    /// game.mp 0x410aa-0x410cc, cod15-movement.md "ps.gravity").
    pub fn client_gravity(&self) -> i32 {
        self.cvars.float("g_gravity") as i32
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
        self.defs = Rc::new(profile.defs.clone());
    }

    /// When `slot` last relayed a voice frame; `None` on CoD1 or before any.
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

    pub fn as_cod2_mut(&mut self) -> Option<&mut Cod2HostState> {
        match &mut self.ext {
            HostExt::Cod2(c) => Some(c),
            _ => None,
        }
    }

    pub fn as_cod4(&self) -> Option<&crate::game::cod4::Cod4HostState> {
        match &self.ext {
            HostExt::Cod4(c) => Some(c),
            _ => None,
        }
    }

    pub fn as_cod4_mut(&mut self) -> Option<&mut crate::game::cod4::Cod4HostState> {
        match &mut self.ext {
            HostExt::Cod4(c) => Some(c),
            _ => None,
        }
    }

    fn item4_mut(&mut self, id: EntId) -> Option<&mut crate::game::cod4::combat::Item4> {
        let c4 = self.as_cod4_mut()?;
        let placing = c4.placing.iter_mut().map(|(_, i)| i);
        c4.items.iter_mut().chain(placing).find(|i| i.id == id)
    }

    /// CoD2's state; panics on another game's host. For CoD2's own modules, where the builtin table
    /// or the level proves the game; shared code takes [`Self::as_cod2`].
    pub fn cod2(&self) -> &Cod2HostState {
        match &self.ext {
            HostExt::Cod2(c) => c,
            _ => panic!("CoD2 host state on a non-CoD2 host"),
        }
    }

    pub fn cod2_mut(&mut self) -> &mut Cod2HostState {
        match &mut self.ext {
            HostExt::Cod2(c) => c,
            _ => panic!("CoD2 host state on a non-CoD2 host"),
        }
    }

    /// CoD4's state, for CoD4's own modules, as [`Self::cod2`].
    pub fn cod4(&self) -> &crate::game::cod4::Cod4HostState {
        match &self.ext {
            HostExt::Cod4(c) => c,
            _ => panic!("CoD4 host state on a non-CoD4 host"),
        }
    }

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

    /// An engine callback's arguments as the game passes them, `name` the `_callbacksetup`
    /// function. CoD2's damage callback takes one more and its killed callback two
    /// (`Scr_PlayerDamage` 0x81183b8, `Scr_PlayerKilled` 0x8118492; cod2-gsc-diff.md 4.1).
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
        if profile.vm.removed_entities {
            ents.keep_removed_objects();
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
            weapons: std::rc::Rc::new(crate::weapons::WeaponTable::empty(profile.defs)),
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
            frame_ms: 0,
            script_file: None,
            start_time_ms: 0,
            initializing: true,
            dobj_time_ms: 0,
            dobj_posed: vec![Default::default(); MAX_CLIENTS],
            level_latch: LevelLatch::None,
            pers_carry: Vec::new(),
            console: Vec::new(),
            items: crate::items::Items::default(),
            defs: Rc::new(profile.defs.clone()),
            profile,
            memo: AtomMemo::default(),
            radiant_keys: Default::default(),
            ext: HostExt::of(profile),
            client_name_mode: builtins::cvar::ClientNameMode::default(),
            fs: None,
            assets: None,
            turrets: std::collections::HashMap::new(),
            misc_spawners: std::collections::HashSet::new(),
            vehicles: crate::game::vehicle::Vehicles::default(),
            script_takedamage: Default::default(),
            solid_models: Default::default(),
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

    /// Steps the client's copy as `G_RunFrame` does: a record it may not see changes its state
    /// alone, so a deleted slot keeps the icon and origin of an earlier frame (object model doc
    /// 23.3).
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

    /// `ExitLevel`'s first pass: every score back to 0 (map-cycle doc 2). It writes the field, not
    /// through the setter, so the ranks are not dirtied and no last scoreboard goes out. The second
    /// pass, the connection states, is left out.
    pub fn zero_client_scores(&mut self) {
        let i = fields::client_index("score");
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

    /// The level's weapon files into the game: the list (configstring 7) and each file's
    /// `useHintString`, in list order (`BG_SetupWeaponInfo`, cod11-items.md 15.1).
    pub fn set_weapon_files(
        &mut self,
        weapons: Rc<crate::weapons::WeaponTable>,
    ) -> anyhow::Result<()> {
        self.defs = weapons.list().clone();
        self.configstrings
            .set(crate::configstrings::CS_WEAPONS, &*self.defs.weapons);
        let layout = &self.defs.proto.cs;
        for def in weapons.defs().iter().flatten() {
            let hint = &def.use_hint_string;
            if !hint.is_empty() {
                hint_string_alloc(&mut self.configstrings, layout, hint)
                    .context("Too many different hintstring values on weapons.")?;
            }
        }
        self.weapons = weapons;
        Ok(())
    }

    /// A weapon's 1-based wire index: [`crate::defs::Defs::weapon_named`]'s
    /// fixed list on CoD1; on CoD2 `G_GetWeaponIndexForName`, which loads
    /// and appends a weapon not yet named (`builtins::cod2::register_weapon`).
    pub fn weapon_index(&mut self, name: &str) -> Option<usize> {
        match self.profile.weapons {
            WeaponNumbering::Registered => builtins::cod2::register_weapon(self, name),
            WeaponNumbering::Fixed => self.defs.weapon_named(name),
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

    /// The item row a spawned classname names, CoD2's `G_GetItemForClassname` (0x811a9ba): behind
    /// `weapon_` it takes any weapon the level has, and loads a new one while it starts.
    pub fn item_of_class(&mut self, classname: &str) -> Option<usize> {
        // 1.7 compiles no item row in: `weapon_` is all it asks for (0x80c85f5).
        if self.as_cod4().is_some() {
            return None;
        }
        let registered = self.profile.weapons == WeaponNumbering::Registered;
        match classname.strip_prefix("weapon_").filter(|_| registered) {
            Some(name) => self.weapon_index(name),
            // An empty name equals the first `radiantName` no file gives (1.1d 0x6163c).
            None if classname.is_empty() && !registered => (1..self.weapons.defs().len())
                .find(|&i| (self.weapons.get(i)).is_some_and(|d| d.radiant_name.is_empty())),
            None => crate::items::classname_index(&self.weapons, classname),
        }
    }

    /// `RegisterItem` (0x4e504; object model doc 15): the bit, the alt mode, both models,
    /// configstring 8. A new item is an error once `initializing` is clear. The alt mode gets the
    /// item's own model pair; no stock alt file tells retail's reading apart.
    pub fn register_item(&mut self, name: &str) -> Result<(), ErrorKind> {
        // CoD2's `RegisterItem` of a weapon is `G_GetWeaponIndexForName`, and configstring 8 waits
        // for the end of the load.
        let listed = self.profile.weapons == WeaponNumbering::Registered;
        if listed && !crate::items::is_item(&self.defs, name) {
            builtins::cod2::register_weapon(self, name);
            return Ok(());
        }
        let registered = self
            .items
            .register(name, &self.weapons, self.initializing)
            .map_err(ErrorKind::Custom)?;
        for item in registered {
            for model in
                crate::items::item_models(&self.defs, self.fs.as_deref().map(|f| f as _), &item)
            {
                if let Err(e) =
                    self.allocators
                        .index(&mut self.configstrings, CsRange::Model, &model)
                {
                    log::warn!("gsc: item model {model:?} not indexed: {e:?}");
                }
            }
        }
        if !listed {
            self.configstrings.set(8, self.items.bitstring());
        }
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

    /// `G_FreeTurret` (turrets doc 8): `TeleportPlayer`'s link and origin happen here, in the
    /// freeing thread; the sim half waits for `ClientEndFrame`.
    pub(crate) fn free_turret(&mut self, id: EntId) {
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
    }

    /// Frees an entity and every host table row keyed by it.
    pub fn free_entity(&mut self, id: EntId) {
        self.temp_entities.retain(|t| t.id != id);
        self.misc_spawners.remove(&id);
        self.free_turret(id);
        // `G_FreeVehicle`: the sound-blend entities join the free list
        // ahead of the vehicle.
        crate::game::vehicle::free(self, id);
        self.missiles.free_vehicle_refs(id);
        if let HostExt::Cod4(c) = &mut self.ext {
            c.missiles.retain(|m| m.id != id);
            c.items.retain(|i| i.id != id);
            c.placing.retain(|(_, i)| i.id != id);
            if c.brushes.iter().any(|b| b.entity == id.0) {
                Rc::make_mut(&mut c.brushes).retain(|b| b.entity != id.0);
            }
            c.free_owner_refs(crate::game::combat::Attacker::Entity(id));
        }
        self.triggers.remove(id);
        self.looped_fx.remove(&id);
        self.script_takedamage.remove(&id);
        self.solid_models.remove(&id);
        // `G_FreeEntity` unlinks (0x66aab).
        if self.ents.get(id).is_some_and(|e| e.client.is_none()) {
            self.area.unlink(id.0);
        }
        self.unlink_world_copy(id);
        // The number is on the free list from here: its next tenant would start on the dead one's
        // trajectory.
        self.movers.forget(id);
        self.links.forget(id);
        self.free_ground_refs(id.0);
        // A corpse `cloneplayer` handed to script leaves the queue with it.
        if self.ents.get(id).is_some() {
            self.bodies.free(id.0);
        }
        self.ents.free(id);
        // `G_FreeEntity` lets the children go where they stand (0x669f1), so a later child is never
        // re-anchored on a freed parent.
        crate::game::link::prune(self);
    }

    /// `G_FreeEntity`'s sweep (0x66ad1; turrets doc 8): every `s.groundEntityNum` naming the freed
    /// number reads 1023. `G_Spawn` leaves 0, so the first client's disconnect turns them all
    /// (protocol doc, "The static fields").
    pub fn free_ground_refs(&mut self, num: u32) {
        let num = num as i32;
        for e in self.ents.iter_inuse_quiet() {
            if e.ground == num {
                e.ground = ENTITYNUM_NONE;
            }
            if let Some(item) = e.item.as_mut()
                && item.ground == num
            {
                item.ground = ENTITYNUM_NONE;
            }
        }
        self.bodies.free_ground_refs(num, self.defs.proto);
        self.missiles.free_ground_refs(num);
    }

    /// Whether entity `n`'s `s.pos.trType` is set at level time `now`: an item on it falls again in
    /// CoD2's and CoD4's `G_RunItem` (0x8107dfb, 0x80908cb). A client's always is.
    pub fn moves(&self, n: u32, now: i32) -> bool {
        self.ents.handle(n).is_some_and(|id| {
            self.ents.get(id).is_some_and(|e| e.client.is_some())
                || self.links.contains(id)
                || (self.movers.wire(id, now)).is_some_and(|(pos, _)| pos.tr_type != 0)
        })
    }

    /// Every due think at once, for tests. The server runs [`GameHost::run_entity_think`] on each
    /// entity's turn.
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

    /// `G_RunEntity`'s `freeAfterEvent` arm (0x502f9) for `id`: a temp entity is freed once
    /// `level.time` is more than 300 ms past its event. Returns whether `id` is a temp entity,
    /// which runs nothing else.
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

    /// The second entity `G_ExplodeMissile` spawns (0x53f6f; combat doc 13.2, 14.7 "Entity
    /// numbers"): never sent, it holds a number until `Concussive_think` frees it, 700 ms on.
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

    /// `turret_think` (0x5328c; turrets doc 9) for a gun nobody mans: the loop sound runs out and
    /// the barrel walks home. A manned gun's frame is `ScriptRuntime::turret_think_client`.
    pub fn run_turret_think(&mut self, cx: &mut Cx, id: EntId) {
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
            let rest = crate::game::spawn::settle_turret_pitch(self, cx, id);
            if let Some(rec) = self.turrets.get_mut(&id) {
                rec.rest_pitch = rest;
            }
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

    /// The three HUD fields whose setter is not a plain store, `None` for every other name. `color`
    /// and `alpha` are byte lanes of one packed word; `label` (0x4c400) stores what
    /// `G_LocalizedStringIndex` answers.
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
                let Some(a) = cx.as_float(value).map(byte) else {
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

/// `x as f32` without a `u64` to `f32` cast: LLVM 23 ran out of memory on it for
/// x86_64-pc-windows-msvc. Above `i64::MAX` the halving keeps the low bit (round to odd), so the
/// signed cast rounds as the unsigned one.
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
        // `Scr_GetGenericField` (0x6248c) reads the model through `G_ModelName`, so one never set
        // reads model configstring 0, "".
        Route::Engine {
            slot,
            ty: FieldType::ModelIndex,
        } => match e.engine[slot] {
            Value::Undefined => Value::String(cx.intern_exact("")),
            other => other,
        },
        // Read straight out of the zeroed `gentity_t`: never undefined (object model doc 4).
        Route::Engine { slot, ty } if ent.0 < FIRST_HUD_ELEM => match (e.engine[slot], ty) {
            (Value::Undefined, FieldType::Int) => Value::Int(0),
            (Value::Undefined, FieldType::Float) => Value::Float(0.0),
            (Value::Undefined, FieldType::Vector) => Value::Vector([0.0; 3]),
            (v, _) => v,
        },
        Route::Engine { slot, .. } => e.engine[slot],
        // Retail errors on a null `ent->client`; a read has no error channel here, so it is
        // undefined and the write path carries the error.
        Route::Client(i) => match &e.client {
            Some(c) if i == fields::client_index("archivetime") => {
                Value::Float(archive_time_seconds(archive_time_ms(c[i])))
            }
            Some(c) => c[i],
            // On any other CoD4 entity `pers` and `maxhealth` are its own (cod4-gsc.md 3.2).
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

    /// The token is `radiusDamage`'s, whose walk goes on to the next victim, a vehicle death's, or
    /// a `CodeCallback_PlayerKilled`'s, the victim's slot.
    fn spawn_returned(&mut self, cx: &mut Cx, token: u32) {
        if token == crate::game::blast_walk::BLAST_TOKEN {
            crate::game::blast_walk::step(self, cx);
        } else if token == crate::game::vehicle::die::DIE_TOKEN {
            crate::game::vehicle::die_next(self, cx, token);
        } else if token == crate::game::vehicle::die::BLAST_DIE_TOKEN {
            if !crate::game::vehicle::die_next(self, cx, token) {
                crate::game::blast_walk::step(self, cx);
            }
        } else {
            self.player_died(cx, token as usize);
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
        let Some(e) = self.ents.get(ent) else {
            return Some(cx.get_field(self.ents.removed_object(ent)?, field));
        };
        if except.is_none() {
            return Some(read_route(&self.ext, cx, ent, e, field, route));
        }
        // A player's health is `ps.stats[0]` and `sess.maxHealth` (protocol doc, "Block 1"), kept
        // on the host. A map entity's `health` is its own slot.
        if let (Some(c), Some(slot)) = (&e.client, ClientSlot::of_entity(&self.ents, ent)) {
            let slot = slot.index();
            match cx.resolve_folded(field) {
                // A CoD1 player's `r.currentAngles` live with his DObj's
                // stamps, which place his body for a trace or a tag.
                "angles" if matches!(self.ext, HostExt::Cod1) => {
                    return Some(Value::Vector(self.dobj_posed[slot].angles()));
                }
                "health" => return Some(Value::Int(self.clients[slot].vitals.health)),
                "name" => {
                    return Some(Value::String(cx.intern_exact(&self.clients[slot].name)));
                }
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
                // Retail keeps an icon index and reads 0 back as "" (0x41b7c); the name is stored
                // here.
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
        // A CoD4 weapon in the world lies where `G_RunItem` has it.
        if (except == ORIGIN || except == ANGLES)
            && let Some(c4) = self.as_cod4()
            && let Some(it) = c4.items.iter().find(|i| i.id == ent)
        {
            let v = if except == ORIGIN {
                it.origin
            } else {
                it.angles
            };
            return Some(Value::Vector(v.into()));
        }
        // A corpse's `origin` is its `r.currentOrigin`, which its fall moves; the engine slot is
        // never written for one (cod2-hud.md 19.1), nor its `angles`.
        if except == ORIGIN
            && let Some(o) = self.bodies.current_origin(ent.0)
        {
            return Some(Value::Vector(o.to_array()));
        }
        if except == ANGLES
            && let Some(a) = (self.bodies).tr_base(ent.0, EsField::APOS_TR_BASE, self.defs.proto)
        {
            return Some(Value::Vector(a));
        }
        // A CoD4 corpse's is where `clonePlayer` stood it; its engine slot is never written either
        // (cod4-hud.md 16.4).
        if self.profile.game == vcod_common::game::Game::Cod4
            && except == ORIGIN
            && let Some(o) = self.bodies.tr_base(
                ent.0,
                EsField::POS_TR_BASE,
                &crate::game::cod4::COD4_HOST_PROTO,
            )
        {
            return Some(Value::Vector(o));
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

    /// The field write, then `Scr_SetOrigin`'s link (0x5c64f) for an `origin` on an entity with no
    /// client. Every engine move here goes through it too. `angles` has no link behind it
    /// (`Scr_SetAngles`).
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
                if self.ents.get(ent).is_some_and(|e| e.link.is_some()) {
                    let origin = self.vec_field(cx, ent, "origin");
                    self.pose_clip(ent, origin, v.into());
                }
                if let Some(it) = self.item4_mut(ent) {
                    it.angles = v.into();
                }
            }
        }
        if ent.0 < FIRST_HUD_ELEM && cx.resolve_folded(field) == "origin" {
            if let Value::Vector(v) = value {
                self.missiles.set_origin(ent, glam::Vec3::from_array(v));
                self.movers.set_origin(ent, glam::Vec3::from_array(v));
                if let Some(it) = self.item4_mut(ent) {
                    it.stand(v.into());
                }
            }
            self.link_entity(cx, ent);
        }
        Ok(())
    }

    /// `classname`, `model` and `spawnflags` (and UO's `vehicletype`) are read-only: a write is an
    /// error (1.1d 0x6262c, 1.5b 0x65344, UO 0x71480; combat doc 5.9).
    fn store_field(
        &mut self,
        cx: &mut Cx,
        ent: EntId,
        field: Atom,
        value: Value,
    ) -> Result<(), ErrorKind> {
        // `= undefined`, the one write a removed entity takes (cod4-gsc.md 11.1)
        if self.ents.get(ent).is_none() {
            if let Some(left) = self.ents.removed_object(ent) {
                cx.set_field(left, field, value);
            }
            return Ok(());
        }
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
        self.set_field(cx, ent, field, value)?;
        if ent.0 < FIRST_HUD_ELEM
            && cx.resolve_folded(field) == "health"
            && let Some(e) = self.ents.get_mut_quiet(ent)
        {
            e.max_health = cx.as_int(value).unwrap_or(0);
        }
        Ok(())
    }

    /// Builtins whose handlers in every game render their arguments to a `String` and keep no atom
    /// (cod2-gsc-diff.md 3.7). A handler that keeps an argument's atom must come off this list.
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
            let n = int(cx, Some(&value), "killcamentity takes a number")?;
            if !(-1..1024).contains(&n) {
                return Err(ErrorKind::Custom(
                    "killcamentity can only be set to -1, or a valid entity number".into(),
                ));
            }
        }
        // A script struct's name reaches no slot of the table, so `ObjectTable::edits` holds.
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
        // What the write moves (`ObjectTable::edits`): a client field none of what the caches read,
        // but `maxspeed`'s `speed`; an engine field its own slot alone.
        let client_arm = cx.resolve_folded(field);
        let client_arm = matches!(
            client_arm,
            "health" | "maxhealth" | "statusicon" | "headicon" | "headiconteam" | "name"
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
                let speed = int(cx, Some(&value), "that field takes a number")?.max(0);
                self.clients[slot].max_speed = speed;
                if let Route::Engine { slot, .. } = fields::route_entity("speed") {
                    e.engine[slot] = Value::Float(speed as f32);
                }
                return Ok(());
            }
            if cx.resolve_folded(field) == "name" {
                let (Value::String(a) | Value::Localized(a)) = value else {
                    return Err(ErrorKind::BadType("wrong type for a client field"));
                };
                self.clients[slot].name = cx.resolve(a).to_string();
                return Ok(());
            }
            let v = &mut self.clients[slot].vitals;
            match cx.resolve_folded(field) {
                "health" => {
                    v.health = int(cx, Some(&value), "that field takes a number")?;
                    return Ok(());
                }
                // The setter clamps the health down to the new maximum (protocol doc, "Block 1").
                "maxhealth" => {
                    v.max_health = int(cx, Some(&value), "that field takes a number")?;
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
                let text = match value {
                    Value::Int(_) | Value::Float(_) | Value::Vector(_)
                        if ty == FieldType::IString =>
                    {
                        cx.format_number(value)
                    }
                    _ => None,
                };
                let value = match text {
                    Some(t) => Value::String(cx.intern_exact(&t)),
                    None => coerce(cx, ty, value),
                };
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
                let value = coerce(cx, ty, value);
                if !type_accepts(ty, value) {
                    return Err(ErrorKind::BadType("wrong type for a client field"));
                }
                legal_session(cx, fields::CLIENT_FIELDS[i].name, value)?;
                // Milliseconds behind the float script sees (0x41db8, 0x41dfc); the engine trims it
                // in place (`crate::archive`).
                c[i] = if i == fields::client_index("archivetime") {
                    Value::Int(archive_time_from_seconds(value))
                } else {
                    value
                };
                // Retail's setter reaches `CalculateRanks`, which arms the intermission scoreboard
                // drain (map-cycle doc 6.3).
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

/// `.statusicon`'s setter (0x41b50) through `GScr_GetStatusIconIndex` (0x5c7c8): "" is no icon, a
/// precached icon is kept as its precached spelling, anything else is an error at any time.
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

/// `.headicon`'s setter (0x41bd4) through `GScr_GetHeadIconIndex` (0x5c840;
/// cod11-gametypes-re-bel.md 7.3): "" is 0, a precached icon its 1-based slot in
/// `CsRange::HeadIcon`, anything else an error.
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

/// The setters of `.sessionteam` (1.1d 0x41838, CoD2 0x80f7db6, CoD4 0x808b764) and
/// `.sessionstate` (0x41968, 0x80f7efc, 0x808b508) refuse any value but their four names.
fn legal_session(cx: &Cx, field: &str, value: Value) -> Result<(), ErrorKind> {
    let s = match value {
        Value::String(a) => cx.resolve(a),
        _ => "",
    };
    let names = match field {
        "sessionteam" if Team::from_script(s).is_none() => "allies, axis, none, or spectator",
        "sessionstate" if SessionState::from_script(s).is_none() => {
            "playing, dead, spectator, or intermission"
        }
        _ => return Ok(()),
    };
    Err(ErrorKind::Custom(format!(
        "'{s}' is an illegal {field} string. Must be {names}."
    )))
}

/// `.headiconteam`'s setter (gametypes doc 7.3): 1.1d (0x41c84) and 1.5b (0x3bb58) store 3 for any
/// string but the four names and refuse "spectator"; UO's (0x43e4c) stores 3 for "spectator" and
/// refuses the rest.
fn head_icon_team(cx: &mut Cx, value: Value, uo: bool) -> Result<i32, ErrorKind> {
    let Value::String(a) = value else {
        return Err(ErrorKind::BadType("headiconteam takes a string"));
    };
    let s = cx.resolve(a);
    match Team::from_script(s) {
        Some(Team::Spectator) if !uo => {}
        Some(t) => return Ok(t.wire()),
        None if uo => {}
        None => return Ok(Team::Spectator.wire()),
    }
    Err(ErrorKind::Custom(format!(
        "'{s}' is an illegal head icon team string. Must be none, allies, axis, or spectator."
    )))
}

impl GameHost {
    /// `slot`'s `fields::CLIENT_FIELDS` as stored, `None` for a slot with no client.
    pub(crate) fn client_fields(&self, slot: usize) -> Option<&[Value]> {
        let e = self.ents.get(self.ents.handle(slot as u32)?)?;
        e.client.as_deref()
    }

    /// A client's `(iHeadIcon, iHeadIconTeam)`, the two entity-state words
    /// retail's setters write straight into `ent->s`.
    pub fn head_icon(&self, slot: usize) -> (i32, i32) {
        self.client_fields(slot)
            .map_or((0, 0), |c| (head_icon_of(c), head_icon_team_of(c)))
    }

    /// `sess.sessionState`, as [`Self::client_team`].
    pub fn client_state(&self, cx: &Cx, slot: usize) -> Option<SessionState> {
        match self.client_fields(slot)?[fields::client_index("sessionstate")] {
            Value::String(a) => SessionState::from_script(cx.resolve(a)),
            _ => None,
        }
    }

    /// `sess.sessionTeam`, `None` for a slot with no client: the connect and the setter store
    /// nothing but the four names.
    pub fn client_team(&self, cx: &Cx, slot: usize) -> Option<Team> {
        match self.client_fields(slot)?[fields::client_index("sessionteam")] {
            Value::String(a) => Team::from_script(cx.resolve(a)),
            _ => None,
        }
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

/// `Scr_SetGenericField`'s casts, the arguments' own: stock `sd.gsc` writes a float into the
/// hudelem `x` (object model doc, "HUD element fields"), CoD1 takes a numeric string.
fn coerce(cx: &Cx, ty: FieldType, v: Value) -> Value {
    let cast = match (ty, v) {
        (FieldType::Int, _) => cx.as_int(v).map(Value::Int),
        (FieldType::Float, Value::String(_)) => cx.as_float(v).map(Value::Float),
        _ => None,
    };
    cast.unwrap_or(v)
}

/// Which `Value` shapes each field type accepts once [`coerce`] has run. Retail converts more
/// widely in `Scr_SetGenericField`; refusing surfaces a script bug where retail would silently
/// store a zero.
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

    /// The panicking accessors stay in the files whose paths name the game.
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

    /// The probes start at the middle of its link box (0x503f8).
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
                let v = host.blast_entity(cx, id).unwrap();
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
            "buttons": h.clients[s].buttons,
            "last_cmd": h.clients[s].last_cmd,
            "no_spectate": h.clients[s].no_spectate,
            "pm_type": h.clients[s].pm_type,
            "on_ground": h.clients[s].on_ground,
            "stance": h.clients[s].stance,
            "fatigue": h.clients[s].fatigue,
            "ads": h.clients[s].ads,
            "prone_cone": h.clients[s].prone_cone,
            "aim": h.clients[s].aim,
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
            lookat: Some(id),
            ..ClientLife::default()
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
        host.clients[s].buttons = 7;
        host.clients[s].last_cmd.server_time = 1234;
        host.clients[s].no_spectate = 0x17;
        host.clients[s].pm_type = 4;
        host.clients[s].on_ground = true;
        host.clients[s].stance = Stance::Prone;
        host.clients[s].fatigue = 0.5;
        host.clients[s].ads = true;
        host.clients[s].prone_cone = Some(ProneCone {
            direction: 10.0,
            torso_pitch: 5.0,
            rules: MoveRules::default(),
        });
        host.clients[s].aim = ([1.0, 2.0, 3.0], [4.0, 5.0], true);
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
            "prone_cone",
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

    /// The top 2^39 words round to 2^64 as f32.
    #[test]
    fn the_top_generator_words_stay_under_one() {
        for x in [u64::MAX, u64::MAX - (1 << 38), 1 << 63] {
            assert!(unit_of(x) < 1.0, "{x:#x}");
            assert!(((unit_of(x) * 10.0) as i32) < 10);
        }
        assert_eq!(unit_of(0), 0.0);
    }

    /// `GScr_AmbientPlay` 0x5adc4.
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

        // Protocol doc, "Constants worth having"; with no fade the stamp stays 0.
        let host = run_main(
            r#"main() {
                setCullFog(0, 6000, 0.8, 0.8, 0.8, 0);
                ambientPlay("ambient_mp_pavlov");
            }"#,
        )
        .unwrap();
        assert_eq!(host.configstrings[12], "0 6000 1 0.8 0.8 0.8 0");
        assert_eq!(host.configstrings[3], "n\\ambient_mp_pavlov\\t\\0");
    }

    /// 0x66b0e..0x66b13. A script model spawns with 0 there.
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

    /// mp_chateau's own call; the capture's slot 12 is in
    /// `tests/fixtures/configstrings/mp_chateau-re.txt`.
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

    /// An argument error is fine here, `MissingBuiltin` is not.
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

    #[test]
    fn color_and_alpha_share_one_packed_word() {
        let (mut vm, mut host) = fixture();
        let h = vm.with_cx(|cx| host.ents.spawn_hud_elem(cx, host.profile.game).unwrap());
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

    /// The client resolves it through configstring `1244 + n`.
    #[test]
    fn a_hud_label_stores_a_localized_index() {
        let (mut vm, mut host) = fixture();
        let h = vm.with_cx(|cx| host.ents.spawn_hud_elem(cx, host.profile.game).unwrap());
        vm.with_cx(|cx| {
            let label = cx.intern_folded("label");
            let key = Value::Localized(cx.intern_exact("MPSCRIPT_KILLCAM"));
            host.set_field(cx, h, label, key).unwrap();
            assert_eq!(host.get_field(cx, h, label), Value::Int(1));
            assert_eq!(host.configstrings[1245], "MPSCRIPT_KILLCAM");
        });
    }

    /// `"center"` is index 1 of three either way, so it proves nothing about the order.
    #[test]
    fn the_hud_enum_fields_store_retails_indices_and_read_back_names() {
        const TABLES: &[(&str, [&str; 3])] = &[
            ("font", ["default", "bigfixed", "smallfixed"]),
            ("alignx", ["left", "center", "right"]),
            ("aligny", ["top", "middle", "bottom"]),
        ];
        let (mut vm, mut host) = fixture();
        let h = vm.with_cx(|cx| host.ents.spawn_hud_elem(cx, host.profile.game).unwrap());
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

    /// Retail's `probe_bobbing` logged a spawned entity's `spawnflags` as 0 (movers doc 18).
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

    /// The exact message: `set_field` has a second refusal, "no such entity".
    #[test]
    fn a_client_field_round_trips_and_a_map_entity_still_refuses_one() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            let f = cx.intern_folded("sessionteam");
            let v = Value::String(cx.intern_exact("allies"));
            host.set_field(cx, c, f, v).unwrap();
            assert_eq!(host.get_field(cx, c, f), v);
            // An illegal name leaves the team as it was.
            let bad = Value::String(cx.intern_exact("Axis"));
            for bad in [bad, Value::Undefined] {
                assert!(host.set_field(cx, c, f, bad).is_err());
            }
            assert_eq!(host.client_team(cx, 0), Some(Team::Allies));

            let m = host.ents.spawn(cx).unwrap();
            assert_eq!(
                host.set_field(cx, m, f, v).unwrap_err(),
                ErrorKind::BadType("that entity has no client")
            );
        });
    }

    /// Client index 1 (`sessionteam`) and engine slot 1 (`origin`) must not share a cell.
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

    /// `ClientConnect` zeroes the `gclient_t`, then writes -1 into `spectatorclient`.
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

    /// 0x41db8, 0x41dfc.
    #[test]
    fn archivetime_is_whole_milliseconds() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 2, None).unwrap();
            let atom = cx.intern_folded("archivetime");
            let ms = |host: &GameHost| {
                archive_time_ms(
                    host.ents.get(c).unwrap().client.as_ref().unwrap()
                        [fields::client_index("archivetime")],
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
