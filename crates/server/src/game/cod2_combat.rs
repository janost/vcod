//! CoD2's shots, damage, deaths and missiles on a [`Cod2Level`] (cod2-combat.md). The script half
//! (`finishPlayerDamage`, `cloneplayer`) is in `builtins::cod2`; `player_die`'s playerstate half
//! runs here off the `SimOp::Damaged` the builtin queues.

use crate::game::combat::Parties;
use std::collections::{HashMap, VecDeque};
use vcod_common::asset_source::{Asset, AssetSource, RawFile};
use vcod_common::net::msg::EsField;

use super::cod2_archive::Rewind;
use std::rc::Rc;
use std::sync::Arc;

use glam::Vec3;
use vcod_cod2::collision::{CONTENTS_BODY, CONTENTS_GLASS, ClipMap, MASK_DEADSOLID, SURF_NOIMPACT};
use vcod_cod2::net::flags::{EF_DEAD, EF_EXPLOSION_RUNS};
use vcod_cod2::player::dobj::Mat;
use vcod_cod2::player::{BodyFrame, Character, PlayerAnimSet, PlayerBody, PlayerRig};
use vcod_cod2::pmove::weapon::WeaponParams;
use vcod_cod2::pmove::{Bob, PlayerState, Stance, pm_type};
use vcod_common::animclock::Times;
use vcod_common::bonetrace::PriorityMap;
use vcod_common::contents::cod2::{MASK_BLAST, MASK_SHOT};
use vcod_common::net::events::dir_to_byte;
use vcod_common::turretpose::TurretRow;
use vcod_common::x87::{F80, angle_vectors};
use vcod_gsc::{EntId, Value};

use super::cod2::Cod2Level;
use super::combat::{Hit, segment_meets_box};
use super::host::{GameHost, SimOp};
use super::slot::ClientSlot;
use super::temp_entity::{Scope, TempEntity};

/// `bulletPriorityMap` (0x8187c0c) and `riflePriorityMap` (0x8187c1f), one byte per hit location.
pub const BULLET_PRIORITY: PriorityMap = [1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 0];
pub const RIFLE_PRIORITY: PriorityMap = [1, 9, 9, 9, 8, 7, 6, 6, 6, 6, 5, 5, 4, 4, 4, 4, 3, 3, 0];

/// The events the server raises for the client's effects (CoD2's table).
mod ev {
    pub const GRENADE_BOUNCE: i32 = 187;
    pub const GRENADE_EXPLODE: i32 = 188;
    pub const ROCKET_EXPLODE: i32 = 189;
    pub const ROCKET_EXPLODE_NOMARKS: i32 = 190;
    pub const CUSTOM_EXPLODE: i32 = 191;
}

/// `ET_GENERAL` and `ET_MISSILE`.
const ET_GENERAL: i32 = 0;
const ET_MISSILE: i32 = 4;
/// `actorLocationalMins` and `actorLocationalMaxs` (lnxded 0x817db88,
/// 0x817db94): the box a locational trace culls a body by.
const ACTOR_LOCATIONAL_MINS: Vec3 = Vec3::new(-64.0, -64.0, -32.0);
const ACTOR_LOCATIONAL_MAXS: Vec3 = Vec3::new(64.0, 64.0, 72.0);
/// `Bullet_Fire`'s range for everything but a spread weapon, 8192
/// (`Bullet_Endpos` handed 0x46000000, lnxded 0x8120484).
const BULLET_RANGE: f32 = 8192.0;
/// `Bullet_Fire_Extended`'s recursion cap (lnxded 0x811fe90: `< 0xd`).
const MAX_RECURSION: i32 = 13;
/// `DFLAG_RADIUS`, `DFLAG_NO_KNOCKBACK`; the bullet's 0x2 and 0x20
/// (`armorPiercing`, `rifleBullet`).
pub const DFLAG_RADIUS: i32 = 1;
pub const DFLAG_NO_KNOCKBACK: i32 = 4;
const DFLAG_ARMOR_PIERCING: i32 = 2;
const DFLAG_PENETRATION: i32 = 0x20;
/// `EVENT_VALID_MSEC`: an exploded missile is freed this long after.
const EVENT_VALID_MS: i32 = 300;
/// A grenade's and a rocket's clip mask, 0x2802891 (`fire_grenade`
/// lnxded 0x810e68e, `fire_rocket` 0x810e938): the blast probes' mask with
/// bodies.
const MASK_MISSILE: u32 = MASK_BLAST | CONTENTS_BODY;
/// `Player_UpdateLookAtEntity`'s trace mask.
const MASK_LOOK: u32 = 0x2280_2801;
/// Its reach (rodata 0x326400, Mac).
const LOOK_RANGE: f32 = 15000.0;

/// What a trace passes: a client with what he owns, and an entity whose contents read 0.
#[derive(Clone, Copy)]
struct Pass {
    client: Option<usize>,
    entity: Option<EntId>,
}

impl From<Option<usize>> for Pass {
    fn from(client: Option<usize>) -> Pass {
        Pass {
            client,
            entity: None,
        }
    }
}

/// One trace's contact as `G_LocationalTrace` reports it.
#[derive(Clone, Copy, Debug)]
struct Contact {
    fraction: f32,
    normal: Vec3,
    surface_flags: u32,
    contents: u32,
    /// The client struck, or `None` for the world.
    client: Option<usize>,
    /// The entity with no client struck: a brush model or a script model.
    entity: Option<EntId>,
    hit_location: u8,
}

/// The entity a blast passes over (`G_RadiusDamage`'s `ignore`): a
/// client, or an entity with none.
#[derive(Clone, Copy, Debug, Default)]
pub struct Struck {
    pub client: Option<usize>,
    pub entity: Option<EntId>,
}

/// A grenade or rocket in the air, or its explode event waiting out its
/// 300 ms on the wire.
#[derive(Clone, Debug)]
pub struct Missile {
    pub id: EntId,
    pub owner: Option<usize>,
    pub weapon: u8,
    pub rocket: bool,
    pub tr_type: i32,
    pub tr_time: i32,
    pub base: Vec3,
    pub delta: Vec3,
    pub apos_type: i32,
    pub apos_base: Vec3,
    pub apos_delta: Vec3,
    pub apos_time: i32,
    /// `s.time`: the fire's `level.time` plus 50.
    pub time: i32,
    pub origin: Vec3,
    /// `nextthink`: the fuse.
    pub explode_at: i32,
    pub ground: i32,
    pub event_sequence: i32,
    pub events: [i32; 4],
    pub event_parms: [i32; 4],
    pub surf_type: i32,
    /// When the explode went out; the entity goes 300 ms later, or at `effect_end`.
    pub exploded_at: Option<i32>,
    /// `s.time2`: the end of its `projExplosionEffect`, up to which the entity stays.
    pub effect_end: Option<i32>,
    /// A rocket's ms from `trTime` to its next wobble (`ent+0x1a8`).
    pub destab: f32,
    /// Whether it wobbled yet (`flags` 0x10000).
    pub wobbled: bool,
    /// `flags` 0x20000, the owner's `setStableMissile` at the fire: no
    /// wobble.
    pub stable: bool,
}

impl Missile {
    /// [`vcod_cod2::trajectory::Trajectory2::evaluate_f32`] of its `pos`.
    fn evaluate(&self, at: i32) -> Vec3 {
        vcod_cod2::trajectory::Trajectory2 {
            tr_type: self.tr_type,
            tr_time: self.tr_time,
            tr_duration: 0,
            base: self.base,
            delta: self.delta,
        }
        .evaluate_f32(at)
    }

    /// `BG_EvaluateTrajectoryDelta` (lnxded 0x80df948): the seconds stored
    /// as a float, `TR_GRAVITY`'s z `trDelta[2] - t * 800` on the stack,
    /// stored once (cod2-combat.md 9.4).
    fn velocity(&self, at: i32) -> Vec3 {
        match self.tr_type {
            vcod_cod2::trajectory::TR_GRAVITY => {
                let t = (at - self.tr_time) as f32 * 0.001;
                let z = F80::from_f32(self.delta.z) - F80::from_f32(t) * F80::from_f32(800.0);
                Vec3::new(self.delta.x, self.delta.y, z.to_f32())
            }
            vcod_cod2::trajectory::TR_LINEAR => self.delta,
            _ => Vec3::ZERO,
        }
    }

    /// `G_AddEvent` on the missile's own ring.
    fn add_event(&mut self, event: i32, parm: i32) {
        let i = (self.event_sequence & 3) as usize;
        self.events[i] = event;
        self.event_parms[i] = parm & 0xff;
        self.event_sequence += 1;
    }
}

/// Each character's hit rig, `None` where it failed to assemble, and the
/// xmodels they were assembled from, which a rig of another character
/// sharing a body, head or gun takes instead of loading its own.
#[derive(Clone, Default)]
pub struct RigCache {
    rigs: HashMap<Character, Option<Rc<PlayerRig>>>,
    parts: vcod_cod2::player::RigParts,
}

/// The combat state a CoD2 level keeps beside its script host.
#[derive(Default)]
pub struct Combat {
    /// `bg_weaponDefs` by the level's weapon index, 0 empty.
    pub weapons: Vec<Option<WeaponParams>>,
    /// Beside them, the ms each one's `projExplosionEffect` runs; `None` without one.
    explosion_ms: Vec<Option<i32>>,
    /// The world's clip, read for its contents and surface flags.
    clip: Option<Arc<ClipMap>>,
    /// `g_fHitLocDamageMult`, `info/mp_lochit_dmgtable` (1 by default).
    pub hitloc_mult: [f32; 19],
    anims: Option<PlayerAnimSet>,
    rigs: RigCache,
    pub missiles: Vec<Missile>,
    /// The last few hits `G_Damage` handed the damage callback, newest
    /// last: what a test or a log reads back.
    pub hits: VecDeque<Hit>,
    /// The game's two generators, shared with the host's `Cod2HostState::rand`: `player_die`'s
    /// death anim and the script's builtins draw from the same streams.
    pub rand: std::rc::Rc<GameRand>,
    bodies: Vec<ServerBody>,
    /// `SV_ResetSkeletonCache`'s stamp (lnxded 0x8091edc): a new one each
    /// client packet and each frame, and a body's skeleton is built once
    /// under each.
    stamp: u32,
}

/// One client's body on the server: its `clientInfo_t`, zeroed by `ClientConnect`, not by a spawn,
/// and the skeleton last built from it (cod2-combat.md 9.5, "The hit pose").
#[derive(Clone, Default)]
struct ServerBody {
    body: PlayerBody,
    /// What its last end frame read (`ClientEndFrame` copies it into the
    /// `clientInfo_t`), which the controller hook eases toward.
    frame: Option<BodyFrame>,
    /// Whether its DObj exists: from its first `G_RunFrame` end frame
    /// after the connect (`G_DObjUpdate`, lnxded 0x80f7a5c). The spawn's
    /// own end frame runs before the script gives the body its model.
    dobj: bool,
    built: Option<Built>,
    /// The turret groups his placements weighted, the newest first: the group's node, its rows with
    /// their goals and the level time of the placement. A release leaves them (cod2-turrets.md 7.1).
    gunner: Vec<(usize, Vec<TurretRow>, i32)>,
}

/// The weight of a turret row or leaf `frames` steps after a placement gave it `goal`: it starts at
/// a thousandth and gains `goal` squared a step (cod2-turrets.md 7.1).
fn gunner_weight(goal: f32, frames: i32) -> f32 {
    goal.min(goal * (0.001 + frames as f32 * goal))
}

/// The stamp and rig a body's controls were last eased under, and its bones
/// once a trace walked them.
#[derive(Clone)]
struct Built {
    stamp: u32,
    rig: Rc<PlayerRig>,
    pose: Option<BuiltPose>,
}

#[derive(Clone)]
struct BuiltPose {
    mats: Rc<Vec<Mat>>,
    /// Every bone, else only the traced ones.
    whole: bool,
}

/// A built bone's place and turn in the model's frame.
fn mat_world(m: &Mat) -> (Vec3, glam::Quat) {
    let q = glam::Quat::from_array(m.quat);
    let q = if q.length_squared() == 0.0 {
        glam::Quat::IDENTITY
    } else {
        q.normalize()
    };
    (Vec3::from(m.trans), q)
}

/// `info/mp_lochit_dmgtable`: `LOCDMGTABLE` then an info string of
/// location names and multipliers (`G_ParseHitLocDmgTable`, Mac
/// 0x1c3c7e). A location the table leaves out reads 1.
pub fn parse_hitloc_table(text: &str) -> Option<[f32; 19]> {
    let body = text.strip_prefix("LOCDMGTABLE")?;
    let mut out = [1.0; 19];
    let mut parts = body.split('\\').skip_while(|s| s.is_empty());
    while let (Some(k), Some(v)) = (parts.next(), parts.next()) {
        if let Some(i) = vcod_cod2::xmodel::HIT_LOCATIONS
            .iter()
            .position(|n| n.eq_ignore_ascii_case(k.trim()))
        {
            out[i] = v.trim().parse().unwrap_or(1.0);
        }
    }
    Some(out)
}

impl Combat {
    /// What the combat reads off the paks: the hit-location multipliers and
    /// the player anim set the hit poses play (no clip loaded yet).
    pub fn tables(fs: Option<&dyn AssetSource>) -> ([f32; 19], Option<PlayerAnimSet>) {
        let hitloc_mult = fs
            .and_then(|fs| fs.load::<RawFile>("info/mp_lochit_dmgtable").ok())
            .and_then(|b| {
                let table = parse_hitloc_table(&b.text());
                if table.is_none() {
                    log::warn!("info/mp_lochit_dmgtable does not parse, full damage everywhere");
                }
                table
            })
            .unwrap_or([1.0; 19]);
        let anims = fs.and_then(|fs| match PlayerAnimSet::load(fs) {
            Ok(a) => Some(a),
            Err(e) => {
                log::warn!("cod2: no player anims for the hit poses: {e:#}");
                None
            }
        });
        (hitloc_mult, anims)
    }

    /// The combat over parts already read ([`Self::tables`]).
    pub fn with_parts(
        clip: Option<Arc<ClipMap>>,
        hitloc_mult: [f32; 19],
        anims: Option<PlayerAnimSet>,
    ) -> Combat {
        Combat {
            weapons: vec![None],
            explosion_ms: vec![None],
            clip,
            hitloc_mult,
            anims,
            rigs: RigCache::default(),
            missiles: Vec::new(),
            hits: VecDeque::new(),
            rand: Default::default(),
            bodies: vec![ServerBody::default(); crate::server::MAX_CLIENTS],
            stamp: 0,
        }
    }

    /// The player anim tree and script, `None` without paks.
    pub fn player_anims(&self) -> Option<&vcod_common::animtree::PlayerAnims> {
        self.anims.as_ref().map(|a| &*a.anims)
    }

    /// The clip a wire anim index plays (toggle ignored), loaded once.
    pub fn anim_clip(
        &mut self,
        fs: &dyn AssetSource,
        wire: i32,
    ) -> Option<std::sync::Arc<vcod_common::xanim::XAnim>> {
        let set = self.anims.as_mut()?;
        let name = set.anims.name(wire)?.to_string();
        set.clip(fs, &name)
    }

    /// Whether the world lets a shot from `a` to `b`.
    #[cfg(test)]
    pub fn clear_shot(&self, a: Vec3, b: Vec3) -> bool {
        self.clip.as_ref().is_none_or(|c| {
            c.trace(a, b, Vec3::ZERO, Vec3::ZERO, MASK_SHOT & !CONTENTS_BODY)
                .fraction
                >= 1.0
        })
    }

    /// The floor a point stands over, by a ray 2000 down under the player
    /// mask.
    pub fn floor_under(&self, p: Vec3) -> Option<Vec3> {
        let clip = self.clip.as_ref()?;
        let end = p - Vec3::Z * 2000.0;
        let t = clip.trace(p, end, Vec3::ZERO, Vec3::ZERO, MASK_DEADSOLID);
        (t.fraction < 1.0 && !t.startsolid).then(|| p + (end - p) * t.fraction)
    }

    /// A draw in [0, 1), stored as a float.
    fn randomf(&mut self) -> f32 {
        self.g_random() as f32
    }

    /// `G_random` (lnxded 0x80a3774): `rand() / 2^31`, left on the stack.
    pub fn g_random(&self) -> f64 {
        self.rand.g_random()
    }

    /// `G_PlayerEvent` (0x80f7b38) over a cmd's new events, after `Pmove`: each fire event kicks
    /// the gun spring (`BG_WeaponFireRecoil`), four draws.
    pub fn fire_recoil(
        &self,
        aim: &mut vcod_cod2::pmove::aim::AimState,
        ps: &PlayerState,
        ws: &vcod_cod2::pmove::weapon::WeaponState,
        events: impl Iterator<Item = i32>,
    ) {
        for e in events {
            if matches!(e, 158..=160 | 175) {
                aim.fire_recoil(ws, ps, &self.weapons, &mut || self.rand.g_random());
            }
        }
    }

    /// Pins the game's `rand()` to glibc's `srand(seed)`, `skip` draws in, and leaves `holdrand`
    /// alone: a replay seeds both at the load ([`GameRand::reseed`]; cod2-combat.md 9.6, 9.7), then
    /// pins glibc's where it starts.
    pub fn pin_rand(&mut self, seed: u32, skip: usize) {
        *self.rand.g.borrow_mut() = vcod_common::rng::GlibcRand::new(seed);
        for _ in 0..skip {
            self.rand.rand();
        }
    }

    /// Each weapon the level registered since the last call, read from its
    /// file with the table's ammo, clip and alt indices.
    pub fn sync_weapons(&mut self, host: &GameHost) {
        let Some(fs) = host.fs.as_deref() else {
            return;
        };
        while self.weapons.len() <= host.cod2().weapons.len() {
            let index = self.weapons.len();
            let name = &host.cod2().weapons[index - 1];
            // The file's parse a level over the same paks made, its two
            // reads touched as a read's (cod4-server-frame.md 9.1).
            let file = host.cod2().weapon_files.file(name);
            let def = match file.and_then(|f| f.cod2_def.get()) {
                Some(def) => {
                    fs.touch(&format!("weapons/mp/{name}"));
                    fs.touch("mp/playeranimtypes.txt");
                    Ok(def.clone())
                }
                None => vcod_cod2::weapon::load(fs, name).map(|p| {
                    let def = std::rc::Rc::new(p.def);
                    if let Some(f) = file {
                        let _ = f.cod2_def.set(def.clone());
                    }
                    def
                }),
            };
            let params = match def {
                Ok(def) => {
                    let table = host.weapons.get(index);
                    Some(WeaponParams::from_def(
                        &def,
                        table.map_or(0, |d| d.ammo_index),
                        table.map_or(0, |d| d.clip_index),
                        table.map_or(0, |d| d.alt_index as u8),
                    ))
                }
                Err(e) => {
                    log::warn!("cod2: weapon {name}: {e:#}");
                    None
                }
            };
            let effect = (params.as_ref())
                .map(|w: &WeaponParams| w.proj_explosion_effect.as_str())
                .filter(|e| !e.is_empty());
            self.explosion_ms.push(effect.and_then(|e| {
                vcod_cod2::efx::Effect::find(fs, e)
                    .inspect_err(|why| log::warn!("cod2: effect {e}: {why:#}"))
                    .ok()
                    // `(int)(length + 1)` (`G_ExplodeMissile`)
                    .map(|e| (e.length_ms() + 1.0) as i32)
            }));
            self.weapons.push(params);
        }
    }

    /// The end frame's `G_DObjUpdate`: `slot`'s body has its DObj.
    pub fn mark_dobj(&mut self, slot: usize) {
        self.bodies[slot].dobj = true;
    }

    /// Whether `slot`'s own tree plays the death anim `legs` since his last end frame.
    pub fn plays_death(&self, slot: usize, legs: i32) -> bool {
        let dead = |f: &BodyFrame| f.legs_anim == legs && f.eflags & EF_DEAD != 0;
        (self.bodies.get(slot)).is_some_and(|b| b.frame.as_ref().is_some_and(dead))
    }

    /// A placement's rows on `slot`'s tree.
    pub(super) fn place_rows(&mut self, slot: usize, node: usize, rows: Vec<TurretRow>, now: i32) {
        let groups = &mut self.bodies[slot].gunner;
        groups.retain(|g| g.0 != node);
        groups.insert(0, (node, rows, now));
    }

    /// `ClientConnect`'s memset of the client's body.
    pub fn reset_body(&mut self, slot: usize) {
        self.bodies[slot] = ServerBody::default();
    }

    /// `SV_ResetSkeletonCache`: every body's next trace builds its
    /// skeleton anew.
    pub fn new_stamp(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
    }

    /// The rigs assembled so far, for the next level of a restart
    /// (`Cod2Init::rigs`).
    pub fn rigs(&self) -> &RigCache {
        &self.rigs
    }

    /// A restart's carried rigs ([`Self::rigs`]).
    pub fn set_rigs(&mut self, rigs: RigCache) {
        self.rigs = rigs;
    }

    fn rig(&mut self, fs: &dyn AssetSource, c: &Character) -> Option<Rc<PlayerRig>> {
        if let Some(r) = self.rigs.rigs.get(c) {
            return r.clone();
        }
        let rig = match PlayerRig::assemble_bones_with(fs, c, &mut self.rigs.parts) {
            Ok(r) => Some(Rc::new(r)),
            Err(e) => {
                log::warn!("cod2: no hit rig for {}: {e:#}", c.body);
                None
            }
        };
        self.rigs.rigs.insert(c.clone(), rig.clone());
        rig
    }
}

/// The game module's two generators (cod2-combat.md 2.6.1, 9.6): glibc's `rand()` and q_shared's
/// `holdrand`, its static 0x89abcdef (0x817e338). Behind cells so a draw can sit beside a borrow of
/// the weapon table.
#[derive(Debug)]
pub struct GameRand {
    g: std::cell::RefCell<vcod_common::rng::GlibcRand>,
    drawn: std::cell::Cell<u64>,
    hold: std::cell::Cell<vcod_common::rng::HoldRand>,
}

impl Default for GameRand {
    fn default() -> Self {
        GameRand {
            g: std::cell::RefCell::new(vcod_common::rng::GlibcRand::new(1)),
            drawn: std::cell::Cell::new(0),
            hold: std::cell::Cell::new(vcod_common::rng::HoldRand(0x89ab_cdef)),
        }
    }
}

impl GameRand {
    /// `G_InitGame`'s `srand(seed)` then `Rand_Init(seed)` (lnxded
    /// 0x810911e, 0x8109129).
    pub fn reseed(&self, seed: u32) {
        *self.g.borrow_mut() = vcod_common::rng::GlibcRand::new(seed);
        self.hold.set(vcod_common::rng::HoldRand(seed));
    }

    /// `Rand_Init(seed)` alone: `holdrand`, glibc's stream left as it is.
    pub fn rand_init(&self, seed: u32) {
        self.hold.set(vcod_common::rng::HoldRand(seed));
    }

    /// `flrand(min, max)` off `holdrand`.
    pub fn flrand(&self, min: f32, max: f32) -> f32 {
        let mut h = self.hold.get();
        let v = h.flrand(min, max);
        self.hold.set(h);
        v
    }

    /// `irand(min, max)` off `holdrand`.
    pub fn irand(&self, min: i32, max: i32) -> i32 {
        let mut h = self.hold.get();
        let v = h.irand(min, max);
        self.hold.set(h);
        v
    }

    /// How many draws the stream has made, reseeds included: what a gate
    /// counts against a retail trace.
    pub fn drawn(&self) -> u64 {
        self.drawn.get()
    }

    /// `rand()`: 31 bits.
    pub fn rand(&self) -> u32 {
        self.drawn.set(self.drawn.get() + 1);
        self.g.borrow_mut().next_u31()
    }

    /// `G_random` (lnxded 0x80a3774): `rand() / 2^31` on the stack.
    pub fn g_random(&self) -> f64 {
        f64::from(self.rand()) / 2_147_483_648.0
    }
}

/// `ByteToDir`'s inverse over a direction.
fn dir_byte(v: Vec3) -> i32 {
    dir_to_byte(v.to_array())
}

/// `Melee_Trace`'s `traceOffsets` (lnxded 0x815ed20): the centre, then the
/// four corners, as (right, up) shares of the width and height.
const MELEE_OFFSETS: [(f32, f32); 5] = [
    (0.0, 0.0),
    (1.0, 1.0),
    (1.0, -1.0),
    (-1.0, 1.0),
    (-1.0, -1.0),
];

/// `VectorMA`: `a + b * s` on the stack, one store per component.
fn vector_ma(a: Vec3, s: f32, b: Vec3) -> Vec3 {
    let d = f64::from;
    Vec3::new(
        (d(s) * d(b.x) + d(a.x)) as f32,
        (d(s) * d(b.y) + d(a.y)) as f32,
        (d(s) * d(b.z) + d(a.z)) as f32,
    )
}

/// `Vec3Lerp`: `(b - a) * f + a` on the stack, one store per component.
fn vec3_lerp(a: Vec3, b: Vec3, f: f32) -> Vec3 {
    let l = |a: f32, b: f32| ((f64::from(b) - f64::from(a)) * f64::from(f) + f64::from(a)) as f32;
    Vec3::new(l(a.x, b.x), l(a.y, b.y), l(a.z, b.z))
}

impl Cod2Level {
    /// The eye raised `viewHeightCurrent` over the origin and leaned
    /// (`AddLeanToPosition` with 16 and 20), without the walk bob
    /// [`Cod2Level::player_view_origin`] adds.
    pub fn view_origin(ps: &PlayerState) -> Vec3 {
        let eye = ps.origin + Vec3::Z * ps.view_height_current;
        Self::leaned(ps, eye)
    }

    fn leaned(ps: &PlayerState, eye: Vec3) -> Vec3 {
        vcod_common::pmove::aim::add_lean(
            eye,
            vcod_common::x87::radians(ps.view_angles[1]),
            ps.leanf,
            vcod_common::patch::Arith::Stored,
        )
    }

    /// `G_GetPlayerViewOrigin` (lnxded 0x80f8916): the eye with the walk
    /// bob (`vcod_cod2::pmove::aim::bobbed_eye`), leaned, held at least 8
    /// over the origin.
    pub fn player_view_origin(ps: &PlayerState, bob: &Bob, level_time: i32) -> Vec3 {
        let mut eye = Self::leaned(ps, vcod_cod2::pmove::aim::bobbed_eye(ps, bob, level_time));
        let floor = ps.origin.z + 8.0;
        if eye.z < floor {
            eye.z = floor;
        }
        eye
    }

    /// The `[forward, right, up]` and muzzle `FireWeaponAntiLag` and
    /// `G_UseOffHand` build (`G_CalcMuzzlePoints`, lnxded 0x81207ec): the
    /// aim block's angles of the client's last cmd, the view's roll.
    fn weapon_parms(&self, slot: usize) -> Option<([Vec3; 3], Vec3)> {
        let p = self.players.get(slot)?.as_ref()?;
        let [pitch, yaw] = p.fire_angles;
        let axes = angle_vectors(Vec3::new(pitch, yaw, p.ps.view_angles[2]));
        Some((
            axes,
            Self::player_view_origin(&p.ps, &self.rules.bob, self.level_time()),
        ))
    }

    /// `G_AntiLagRewindClientPos`' lookup (0x811fc76) for `slot` at `time`: the archive's record,
    /// or with an age walked to 0 the live playerstate's origin (`GetFollowPlayerState`).
    pub(super) fn rewound_origin(&self, slot: usize, time: i32) -> Option<Rewind> {
        use super::cod2_archive::{ClientInfo, position_at_time};
        let (on, now) = (self.rt.host.archive_on, self.level_time());
        position_at_time(now, time, crate::cod2::FRAME_MS, |age| {
            match self.archive.client_origin(on, slot, age) {
                Ok(o) => Some(o),
                Err(ClientInfo::Live) => self.players.get(slot)?.as_ref().and_then(|p| {
                    (p.ps.pm_flags & super::cod2::PMF_PLAYING != 0).then_some(p.ps.origin)
                }),
                Err(_) => None,
            }
        })
    }

    /// The level's clients that take a shot: playing, not `skip`.
    fn targets(&self, skip: Option<usize>) -> Vec<usize> {
        (0..self.players.len())
            .filter(|&s| Some(s) != skip && self.playing(s))
            .collect()
    }

    /// The frame `slot`'s body poses from at `origin`: its playerstate's
    /// anims, stance, view and lean.
    fn body_frame(&self, slot: usize, origin: Vec3) -> Option<BodyFrame> {
        let ps = &self.players.get(slot)?.as_ref()?.ps;
        self.combat.anims.as_ref()?;
        // A spawn's own end frame carries none (0): the idle starts a frame later, when the first
        // cmd's pmove picks it (cod2-player-anims.md 7).
        let legs = ps.legs_anim;
        // As `BG_PlayerStateToEntityState` (0x80dfcc2) writes them: `eFlags` with 0x20000 dead and
        // 0x40000 sighted.
        let mut eflags = ps.e_flags as i32;
        if ps.pm_type >= pm_type::DEAD {
            eflags |= vcod_cod2::player::eflags::DEAD;
        }
        if ps.pm_flags & 0x40 != 0 {
            eflags |= vcod_cod2::player::eflags::ADS;
        }
        let prone = ps.effective_stance() == Stance::Prone;
        let pitches = if prone { ps.prone_valid } else { [0.0; 3] };
        Some(BodyFrame {
            origin,
            // The playerstate's view (`ClientEndFrame` copies ps+0xe8 to ci+0x3e8), not the
            // entity's snapped angles.
            angles: [ps.view_angles[0], ps.view_angles[1], 0.0],
            legs_anim: legs,
            torso_anim: ps.torso_anim,
            eflags,
            movement_dir: ps.movement_dir as f32,
            lean: ps.leanf,
            torso_height: pitches[0],
            torso_pitch: pitches[1],
            waist_pitch: pitches[2],
            client_num: slot as i32,
            corpse: false,
        })
    }

    /// `BG_PlayerAnimation` as `ClientEndFrame` runs it (lnxded 0x80dbdbc,
    /// from 0x80f7516): `slot`'s swings and lerp frames stepped a frame.
    pub(super) fn animate_body(&mut self, slot: usize, frametime_ms: i32) {
        let now = self.level_time();
        let Some(p) = self.players.get(slot).and_then(Option::as_ref) else {
            return;
        };
        // The lerp frames measure the rate off the entity's `pos.trBase` (0x80da42a), truncated to
        // whole units.
        let Some(f) = self.body_frame(slot, p.ps.origin.map(f32::trunc)) else {
            return;
        };
        let Some(set) = self.combat.anims.as_ref() else {
            return;
        };
        let at = Times {
            clock_ms: now,
            snapshot_ms: now,
        };
        self.combat.bodies[slot].frame = Some(f);
        self.combat.bodies[slot]
            .body
            .script_movetype(&set.anims, &f);
        self.combat.bodies[slot].body.animate(
            &set.anims,
            &f,
            at,
            frametime_ms,
            vcod_common::playerpose::BG_SWING_SPEED,
        );
    }

    /// `slot`'s body posed at `origin`. The skeleton is built once a stamp (`G_DObjCalcPose`
    /// 0x811e3c0), since a build eases the controls a frame on. The hook reads the `clientInfo_t`
    /// of the body's last end frame, not a later cmd's view (cod2-combat.md 9.7).
    fn body_pose(
        &mut self,
        slot: usize,
        origin: Vec3,
    ) -> Option<(Rc<PlayerRig>, Rc<Vec<Mat>>, BodyFrame)> {
        let f = self.last_frame(slot, origin)?;
        self.body_pose_at(slot, f, false)
    }

    /// What `slot`'s last end frame read, at `origin`.
    fn last_frame(&self, slot: usize, origin: Vec3) -> Option<BodyFrame> {
        match self.combat.bodies[slot].frame {
            Some(f) => Some(BodyFrame { origin, ..f }),
            None => self.body_frame(slot, origin),
        }
    }

    /// The controller hook of a skeleton build: `slot`'s controls eased
    /// toward `f`, once a stamp.
    fn ease_body(&mut self, slot: usize, f: &BodyFrame) -> Option<Rc<PlayerRig>> {
        let fs = self.rt.host.fs.clone()?;
        let character = self.rt.client_character(slot)?;
        let rig = self.combat.rig(&*fs, &character)?;
        let frametime = self.frametime_ms();
        let stamp = self.combat.stamp;
        let anims = &self.combat.anims.as_ref()?.anims;
        let b = &mut self.combat.bodies[slot];
        let eased =
            (b.built.as_ref()).is_some_and(|b| b.stamp == stamp && Rc::ptr_eq(&b.rig, &rig));
        if !eased {
            b.body.ease_controls(anims, f, frametime);
            b.built = Some(Built {
                stamp,
                rig: rig.clone(),
                pose: None,
            });
        }
        Some(rig)
    }

    /// [`Self::body_pose`] with the controls eased toward `f`.
    fn body_pose_at(
        &mut self,
        slot: usize,
        f: BodyFrame,
        all: bool,
    ) -> Option<(Rc<PlayerRig>, Rc<Vec<Mat>>, BodyFrame)> {
        let rig = self.ease_body(slot, &f)?;
        let fs = self.rt.host.fs.clone()?;
        let (now, frametime) = (self.level_time(), self.frametime_ms());
        let Combat { anims, bodies, .. } = &mut self.combat;
        let ServerBody {
            body,
            built,
            gunner,
            ..
        } = &mut bodies[slot];
        let pose = &mut built.as_mut()?.pose;
        if let Some(p) = pose.as_ref().filter(|p| p.whole || !all) {
            return Some((rig, p.mats.clone(), f));
        }
        let mut groups = gunner.iter().map(|(node, rows, placed)| {
            let at = |goal| gunner_weight(goal, (now - placed) / frametime);
            let row = |(goal, leaves): &TurretRow| {
                let leaves = leaves.iter().map(|&(leaf, goal)| (leaf, at(goal)));
                (at(*goal), leaves.collect())
            };
            (*node, rows.iter().map(row).collect())
        });
        (body.turret, body.turret_left) = (groups.next(), groups.next());
        let mats = Rc::new(body.dobj_mats(&rig, anims.as_mut()?, &*fs, &f, now, !all)?);
        *pose = Some(BuiltPose {
            mats: mats.clone(),
            whole: all,
        });
        Some((rig, mats, f))
    }

    /// `slot`'s `tag` in his body's own frame, his whole skeleton posed at `origin`. The controller
    /// hook reads the `clientInfo_t` his last end frame filled, not the playerstate a death since
    /// rewrote. `None` without the paks or the tag.
    fn body_tag(&mut self, slot: usize, origin: Vec3, tag: &str) -> Option<Mat> {
        let f = self.last_frame(slot, origin)?;
        let (rig, pose, _) = self.body_pose_at(slot, f, true)?;
        let bones = rig.skeleton.bones();
        let bone = bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case(tag))?;
        pose.get(bone).copied()
    }

    /// Poses the players that entities hang on a tag of, ahead of the entity pass: retail's link
    /// builds the parent's skeleton in that pass (`G_CalcTagParentAxis` 0x811dfca).
    pub fn pose_linked_tags(&mut self) {
        let host = &self.rt.host;
        let slot = |p| Some(ClientSlot::of_entity(&host.ents, p)?.index());
        let players = (self.players.iter().flatten()).filter_map(|p| {
            let link = p.link_to.as_ref()?;
            Some((link.parent, link.tag.as_deref()?))
        });
        let tags: Vec<_> = (host.links.tagged().chain(players))
            .filter_map(|(p, tag)| Some((p, slot(p)?, tag.to_string())))
            .collect();
        self.rt.host.cod2_mut().linked_tags.clear();
        for (parent, slot, tag) in tags {
            let Some(origin) = self.players[slot].as_ref().map(|p| p.ps.origin) else {
                continue;
            };
            let Some(m) = self.body_tag(slot, origin, &tag) else {
                continue;
            };
            let at = mat_world(&m);
            self.rt.host.links.pose(parent, &tag, at);
            let posed = &mut self.rt.host.cod2_mut().linked_tags;
            posed.insert((slot, tag), at);
        }
    }

    /// `G_DObjGetWorldTagMatrix`'s origin (0x811e542) for `slot`'s `tag`, turned by (0, the view's
    /// yaw, 0) and moved to `origin`, each component stored once.
    fn world_tag(&mut self, slot: usize, origin: Vec3, tag: &str) -> Option<Vec3> {
        let [lx, ly, lz] = self.body_tag(slot, origin, tag)?.trans.map(F80::from_f32);
        let yaw = self.players[slot].as_ref()?.ps.view_angles[1];
        let axis = vcod_common::x87::angles_to_axis(Vec3::new(0.0, yaw, 0.0));
        let at = |c: usize| {
            let r = |i: usize| F80::from_f32(axis[i][c]);
            (((lx * r(0) + ly * r(1)) + lz * r(2)) + F80::from_f32(origin[c])).to_f32()
        };
        Some(Vec3::new(at(0), at(1), at(2)))
    }

    /// `Drop_Weapon`'s start from a tag (0x81064de) for every weapon a script dropped since the
    /// last call: the item's box swept from the dropper's centre to the tag under 0x491. A body
    /// with no tag keeps the launch's start.
    pub fn place_drops(&mut self) {
        let drops = std::mem::take(&mut self.rt.host.cod2_mut().tag_drops);
        for d in drops {
            let Some(body) = self.rt.host.cod2().clients[d.slot].body else {
                continue;
            };
            let Some(at) = self.world_tag(d.slot, body.origin, &d.tag) else {
                continue;
            };
            // `0.5 * (mins + maxs)` stored, then the origin added.
            let half = ((body.mins.as_dvec3() + body.maxs.as_dvec3()) * 0.5).as_vec3();
            let centre = (half.as_dvec3() + body.origin.as_dvec3()).as_vec3();
            let tr = self.world.collision.move_trace(
                centre,
                at,
                Vec3::splat(-1.0),
                Vec3::splat(1.0),
                super::item::RUN_CLIPMASK,
            );
            // `Vec3Lerp(centre, tag, fraction)`.
            let c = centre.as_dvec3();
            let start = (c + (at.as_dvec3() - c) * f64::from(tr.fraction)).as_vec3();
            let now = self.level_time();
            self.rt.with_host(|host, cx| {
                let origin = cx.intern_folded("origin");
                let _ = vcod_gsc::Host::set_field(
                    host,
                    cx,
                    d.item,
                    origin,
                    Value::Vector(start.into()),
                );
                if let Some(pos) = host
                    .ents
                    .get_mut(d.item)
                    .and_then(|e| e.item.as_mut())
                    .and_then(|i| i.pos.as_mut())
                {
                    pos.base = start;
                    pos.tr_time = now;
                }
            });
        }
    }

    /// `slot`'s body traced from `start` to `end` under `priority`, posed
    /// at `origin` ([`Self::body_pose`]); the fraction is clipped to
    /// `limit` (cod11-combat.md 3.1's walk).
    fn body_trace(
        &mut self,
        slot: usize,
        origin: Vec3,
        start: Vec3,
        end: Vec3,
        priority: &PriorityMap,
        limit: f32,
    ) -> Option<vcod_common::bonetrace::BoneHit> {
        let p = crate::tick_profile::phase("bodies/pose");
        let (rig, pose, _) = self.body_pose(slot, origin)?;
        drop(p);
        let _p = crate::tick_profile::phase("bodies/bones");
        // The DObj sits at `r.currentAngles`, the unsnapped view's yaw (`SV_PointTraceToEntity`
        // 0x809d0b1).
        let yaw = self.players[slot].as_ref()?.ps.view_angles[1];
        let axis = vcod_common::x87::angles_to_axis(Vec3::new(0.0, yaw, 0.0));
        let into = |p: Vec3| vcod_common::x87::into_frame_x87(p, &axis, origin).to_array();
        let h = vcod_cod2::player::dobj::traceline(
            &rig.skeleton,
            &pose,
            into(start),
            into(end),
            priority,
            limit,
        )?;
        Some(vcod_common::bonetrace::BoneHit {
            fraction: h.fraction,
            hit_location: h.hit_location,
            bone: h.bone,
            start_solid: h.start_solid,
            normal: vcod_common::x87::out_of_frame_x87(Vec3::from(h.normal), &axis),
        })
    }

    /// Where `names` sit in the world on a skeleton built at `now_ms` with the controls eased once:
    /// `probe_combat.gsc`'s `probe_tags` lines.
    #[cfg(test)]
    pub(super) fn tag_positions(&mut self, slot: usize, now_ms: i32, names: &[&str]) -> Vec<Vec3> {
        let fs = self.rt.host.fs.clone().unwrap();
        let character = self.rt.client_character(slot).unwrap();
        let ps = &self.players[slot].as_ref().unwrap().ps;
        let (origin, yaw) = (ps.origin, ps.view_angles[1]);
        let f = self.body_frame(slot, origin).unwrap();
        let rig = self.combat.rig(&*fs, &character).unwrap();
        let frametime = self.frametime_ms();
        let Combat { anims, bodies, .. } = &mut self.combat;
        let set = anims.as_mut().unwrap();
        let body = &mut bodies[slot].body;
        body.ease_controls(&set.anims, &f, frametime);
        let pose = body.dobj_mats(&rig, set, &*fs, &f, now_ms, false).unwrap();
        let placed = BodyFrame {
            origin,
            angles: [0.0, yaw, 0.0],
            ..Default::default()
        }
        .transform();
        names
            .iter()
            .map(|n| {
                let i = rig
                    .skeleton
                    .bones()
                    .iter()
                    .position(|b| b.name == *n)
                    .unwrap();
                placed.transform_point3(Vec3::from(pose[i].trans))
            })
            .collect()
    }

    /// The look-at trace of a shooter the gate keeps out of the level, off its playerstate `ps`: a
    /// body whose actor box the view meets eases its controls (cod2-combat.md 9.5).
    #[cfg(test)]
    pub(super) fn look_trace_from(&mut self, ps: &PlayerState) {
        let eye = Self::player_view_origin(ps, &self.rules.bob, self.level_time());
        let forward = angle_vectors(Vec3::from_array(ps.view_angles))[0];
        let end = eye + forward * LOOK_RANGE;
        self.locational_trace(eye, end, None, MASK_LOOK, &BULLET_PRIORITY, &HashMap::new());
    }

    /// `slot`'s last built skeleton, by the body model's bone order: what
    /// a gate sets beside retail's dumped `DObjAnimMat`s.
    #[cfg(test)]
    pub(super) fn built_body_mats(&self, slot: usize) -> Option<Vec<Mat>> {
        let Built { rig, pose, .. } = self.combat.bodies[slot].built.as_ref()?;
        let mats = &pose.as_ref()?.mats;
        Some(rig.skeleton.model_map(0).iter().map(|&i| mats[i]).collect())
    }

    /// The entity with no client a segment meets before `limit`
    /// ([`entity_hit`]); what `skip` names is passed.
    fn entity_contact(
        &mut self,
        start: Vec3,
        end: Vec3,
        mask: u32,
        skip: Pass,
        limit: f32,
    ) -> Option<Contact> {
        let client = skip.client.and_then(|s| self.rt.client_entity(s));
        let ignore: Vec<EntId> = client.into_iter().chain(skip.entity).collect();
        let (fraction, normal, id, surface_flags) = self
            .rt
            .with_host(|h, cx| entity_hit(h, cx, (start, end), mask, limit, &ignore))?;
        Some(Contact {
            fraction,
            normal,
            surface_flags,
            contents: 1,
            client: None,
            entity: Some(id),
            hit_location: 0,
        })
    }

    /// A grenade's trace from `a` to `b` through the world and the static
    /// models, as `locational_trace` clips them under `MASK_MISSILE`, with
    /// no entity and no body: the bots' lob probe flies its frags on it.
    pub fn missile_world_trace(&self, a: Vec3, b: Vec3) -> vcod_common::collision::Trace {
        let mut out = vcod_common::collision::Trace::clear(b);
        let mask = MASK_MISSILE & !CONTENTS_BODY;
        if let Some(clip) = &self.combat.clip {
            let t = clip.trace(a, b, Vec3::ZERO, Vec3::ZERO, mask);
            (out.fraction, out.normal, out.surface_flags) = (t.fraction, t.normal, t.surface_flags);
            out.startsolid = t.startsolid;
        }
        (self.world.collision)
            .static_trace(a, b, mask, out.fraction)
            .unwrap_or(out)
    }

    /// `G_LocationalTrace` under `mask`, passing `skip`: the world's clip, then the other
    /// bodies' hit boxes. `origins` overrides where a client stands (the antilag's rewind).
    fn locational_trace(
        &mut self,
        start: Vec3,
        end: Vec3,
        skip: impl Into<Pass>,
        mask: u32,
        priority: &PriorityMap,
        origins: &HashMap<usize, Rewind>,
    ) -> Contact {
        let skip = skip.into();
        let mut _p = crate::tick_profile::phase("trace/world");
        let mut best = match &self.combat.clip {
            Some(clip) => {
                let t = clip.trace(start, end, Vec3::ZERO, Vec3::ZERO, mask & !CONTENTS_BODY);
                Contact {
                    fraction: t.fraction,
                    normal: t.normal,
                    surface_flags: t.surface_flags,
                    contents: t.contents,
                    client: None,
                    entity: None,
                    hit_location: 0,
                }
            }
            None => Contact {
                fraction: 1.0,
                normal: Vec3::ZERO,
                surface_flags: 0,
                contents: 0,
                client: None,
                entity: None,
                hit_location: 0,
            },
        };
        // `SV_Trace` clips the static models after the world, before the entities (cod2-combat.md
        // 9.3).
        _p = crate::tick_profile::phase("trace/statics");
        let world = &self.world.collision;
        if let Some(t) = world.static_trace(start, end, mask & !CONTENTS_BODY, best.fraction) {
            best = Contact {
                fraction: t.fraction,
                normal: t.normal,
                surface_flags: t.surface_flags,
                contents: vcod_cod2::collision::CONTENTS_SOLID,
                client: None,
                entity: None,
                hit_location: 0,
            };
        }
        _p = crate::tick_profile::phase("trace/entities");
        if let Some(e) = self.entity_contact(start, end, mask, skip, best.fraction) {
            best = e;
        }
        if mask & CONTENTS_BODY == 0 {
            return best;
        }
        _p = crate::tick_profile::phase("trace/bodies");
        for slot in self.targets(skip.client) {
            let ps = &self.players[slot].as_ref().expect("a target plays").ps;
            let origin = match origins.get(&slot) {
                Some(Rewind::At(o)) => *o,
                // Retail's NaN body: no round meets it (2.3.3).
                Some(Rewind::Nowhere) => continue,
                None => ps.origin,
            };
            // Before its first end frame a body has no DObj (0x80f7a5c) and clips as its box's
            // capsule (`SV_ClipMoveToEntity` 0x809cfbb; cod2-combat.md 9.7).
            if !self.combat.bodies[slot].dobj {
                let (mins, maxs) = ps.stance_box();
                let body = vcod_common::movetrace::Body {
                    entity: slot as u32,
                    origin,
                    mins,
                    maxs,
                    contents: CONTENTS_BODY,
                    capsule: true,
                };
                let t =
                    vcod_common::movetrace::body_trace(start, end, Vec3::ZERO, Vec3::ZERO, &body);
                if t.fraction < best.fraction {
                    best = Contact {
                        fraction: t.fraction,
                        normal: t.normal,
                        surface_flags: 0,
                        contents: CONTENTS_BODY,
                        client: Some(slot),
                        entity: None,
                        hit_location: 0,
                    };
                }
                continue;
            }
            // Under a priority map a body is culled by the actor box about `r.currentOrigin`, and
            // its skeleton built past the cull (cod2-combat.md 9.5).
            let (lo, hi) = (
                origin + ACTOR_LOCATIONAL_MINS,
                origin + ACTOR_LOCATIONAL_MAXS,
            );
            if !segment_meets_box(start, end, lo, hi, best.fraction) {
                continue;
            }
            if let Some(h) = self.body_trace(slot, origin, start, end, priority, best.fraction)
                && h.fraction < best.fraction
            {
                best = Contact {
                    fraction: h.fraction,
                    normal: h.normal,
                    // Flesh (7), as `finishPlayerDamage` names it.
                    surface_flags: 7 << 20,
                    contents: CONTENTS_BODY,
                    client: Some(slot),
                    entity: None,
                    hit_location: h.hit_location,
                };
            }
        }
        best
    }

    /// A round's `G_LocationalTrace` under the pistol-bullet priority map, no body passed, the
    /// clients in `origins` standing there: the fraction, the client struck and its hit location.
    #[cfg(test)]
    pub(super) fn round_trace(
        &mut self,
        start: Vec3,
        end: Vec3,
        origins: &HashMap<usize, Vec3>,
    ) -> (f32, Option<usize>, u8) {
        let origins = origins.iter().map(|(&s, &o)| (s, Rewind::At(o))).collect();
        let c = self.locational_trace(start, end, None, MASK_SHOT, &BULLET_PRIORITY, &origins);
        (c.fraction, c.client, c.hit_location)
    }

    /// `ClientEvents` (Mac 0x1a30ec) for the events `slot`'s cmd raised. A shot goes off at the
    /// client's lag time under `g_antilag`, else at `level.time`.
    pub fn client_events(&mut self, slot: usize, events: &[(i32, i32)]) {
        use vcod_cod2::pmove::weapon::ev as wev;
        for &(event, parm) in events {
            match event {
                wev::FIRE_WEAPON | 159 | wev::FIRE_WEAPON_LASTSHOT | 175 => {
                    let antilag = self.rt.host.cvars.get("g_antilag") != "0";
                    let lag = if antilag {
                        self.rt.host.cod2().clients[slot].lag_time
                    } else {
                        self.level_time()
                    };
                    self.fire_weapon(slot, lag);
                }
                wev::FIRE_MELEE => self.fire_melee(slot),
                wev::USE_OFFHAND => self.use_offhand(slot),
                wev::GRENADE_SUICIDE => self.grenade_suicide(slot),
                116..=138 => self.fall_damage(slot, parm),
                _ => {}
            }
        }
    }

    /// The landing events' `G_Damage` (`MOD_FALLING`, `ClientEvents`):
    /// the parm is the share of max health, 100 and up all of it.
    fn fall_damage(&mut self, slot: usize, parm: i32) {
        let max = self.rt.client_vitals(slot).max_health;
        let scale = if parm > 99 { 1.0 } else { parm as f32 * 0.01 };
        if scale == 0.0 {
            return;
        }
        let damage = (max as f32 * scale) as i32;
        self.rt.host.cod2_mut().callback.time_offset = 0;
        self.rt.deliver_fall(slot, damage);
        self.apply_damage_ops();
    }

    /// `FireWeaponAntiLag` (lnxded 0x8120870) at `lag_time`.
    pub fn fire_weapon(&mut self, slot: usize, lag_time: i32) {
        let Some(p) = self.players.get(slot).and_then(Option::as_ref) else {
            return;
        };
        if p.ps.e_flags & 0x300 != 0 {
            return;
        }
        let (weapon, ps) = (p.ws.weapon, p.ps.clone());
        let pos_frac = p.ws.pos_frac;
        let spread_scale = p.spread_scale;
        let Some(w) = self
            .combat
            .weapons
            .get(usize::from(weapon))
            .cloned()
            .flatten()
        else {
            return;
        };
        let Some((axes, muzzle)) = self.weapon_parms(slot) else {
            return;
        };
        let spread = vcod_cod2::pmove::weapon::shot_spread(
            ps.view_height_current,
            pos_frac,
            spread_scale * 255.0,
            &w,
        );
        match w.weap_type {
            0 => self.bullet_fire(
                slot,
                slot as u32,
                &w,
                weapon,
                axes,
                muzzle,
                spread,
                lag_time,
            ),
            1 => self.grenade_fire(slot, weapon, axes, muzzle),
            2 => self.rocket_fire(slot, &w, weapon, axes, muzzle, spread),
            _ => {}
        }
    }

    /// `Bullet_Fire` (0x8120484): every playing client, the shooter too, rewound to the lag time.
    /// `weapon` is the one `G_Damage` reads, a gunner's the one in his hands (cod2-turrets.md 11);
    /// `owner` the entity a world impact names, a gunner's turret.
    pub(crate) fn bullet_fire(
        &mut self,
        slot: usize,
        owner: u32,
        w: &WeaponParams,
        weapon: u8,
        axes: [Vec3; 3],
        muzzle: Vec3,
        spread: f32,
        lag_time: i32,
    ) {
        let now = self.level_time();
        let mut origins = HashMap::new();
        if self.rt.host.cvars.get("g_antilag") != "0" && now - lag_time > crate::cod2::FRAME_MS {
            for s in self.targets(None) {
                if let Some(at) = self.rewound_origin(s, lag_time) {
                    origins.insert(s, at);
                }
            }
        }
        let saved = self.antilag_move(&origins);
        // `G_Damage`'s tenth argument, `timeOffset`: `level.time` less the shot's time (0x811fe90's
        // caller); 0 from every other caller.
        let time_offset = now - lag_time;
        let (pellets, range) = if w.weap_class == 3 {
            (w.shot_count.max(0), w.min_damage_range)
        } else {
            (1, BULLET_RANGE)
        };
        for _ in 0..pellets {
            let end = self.bullet_endpos(spread, axes, muzzle, range);
            self.bullet_extended(
                slot,
                owner,
                Some(slot),
                w,
                weapon,
                axes[0],
                muzzle,
                end,
                1.0,
                0,
                time_offset,
                &origins,
            );
        }
        self.antilag_restore(saved);
    }

    /// `G_AntiLagRewindClientPos`' move (0x811fc76; cod2-combat.md 2.3.2): each rewound client's
    /// `r.currentOrigin` relinked at its answer until [`Self::antilag_restore`], `ps.origin` left
    /// alone. Returns each one's saved pair.
    fn antilag_move(
        &mut self,
        origins: &HashMap<usize, Rewind>,
    ) -> Vec<(usize, Option<Vec3>, [f32; 3])> {
        let mut saved = Vec::new();
        for s in 0..self.players.len() {
            let Some(&Rewind::At(at)) = origins.get(&s) else {
                continue;
            };
            let state = &mut self.rt.host.cod2_mut().clients[s];
            let body = state.body.map(|b| b.origin);
            if let Some(b) = state.body.as_mut() {
                b.origin = at;
            }
            let field = self.rt.client_origin(s);
            self.rt.set_client_origin(s, at.to_array());
            self.link_body(s, at.to_array(), true);
            saved.push((s, body, field));
        }
        saved
    }

    /// `G_AntiLag_RestoreClientPos` (lnxded 0x811fdec): the saved origins
    /// written back over whatever the callbacks left, while `g_antilag`
    /// still reads true.
    fn antilag_restore(&mut self, saved: Vec<(usize, Option<Vec3>, [f32; 3])>) {
        if self.rt.host.cvars.get("g_antilag") == "0" {
            return;
        }
        for (s, body, field) in saved {
            if let (Some(b), Some(o)) = (self.rt.host.cod2_mut().clients[s].body.as_mut(), body) {
                b.origin = o;
            }
            self.rt.set_client_origin(s, field);
            self.link_body(s, field, true);
        }
    }

    /// `Bullet_Endpos` (0x811fac8). Two draws: the angle `360 * G_random()`, then the fraction
    /// (0x811fa70); every product and `VectorMA` component stored.
    fn bullet_endpos(&mut self, spread: f32, axes: [Vec3; 3], muzzle: Vec3, range: f32) -> Vec3 {
        let d = f64::from;
        let rad = std::f64::consts::PI / 180.0;
        let tan = (d(spread) * rad).tan() as f32;
        let k = (d(tan) * d(range)) as f32;
        let angle = (d(360.0f32) * self.combat.g_random()) as f32;
        let frac = self.combat.g_random() as f32;
        let a = (d(angle) * rad) as f32;
        let (s, c) = (d(a).sin() as f32, d(a).cos() as f32);
        let x = (d((d(frac) * d(c)) as f32) * d(k)) as f32;
        let y = (d((d(frac) * d(s)) as f32) * d(k)) as f32;
        let ma = |a: Vec3, s: f32, b: Vec3| {
            Vec3::new(
                (d(s) * d(b.x) + d(a.x)) as f32,
                (d(s) * d(b.y) + d(a.y)) as f32,
                (d(s) * d(b.z) + d(a.z)) as f32,
            )
        };
        let end = ma(muzzle, range, axes[0]);
        let end = ma(end, x, axes[1]);
        ma(end, y, axes[2])
    }

    /// `Bullet_Fire_Extended` (0x811fe90): glass passes the round a quarter unit on, and a rifle
    /// round goes on at half through a client not on the shooter's side.
    #[expect(clippy::too_many_arguments)]
    fn bullet_extended(
        &mut self,
        attacker: usize,
        owner: u32,
        skip: Option<usize>,
        w: &WeaponParams,
        weapon: u8,
        forward: Vec3,
        start: Vec3,
        end: Vec3,
        scale: f32,
        depth: i32,
        time_offset: i32,
        origins: &HashMap<usize, Rewind>,
    ) {
        if depth >= MAX_RECURSION {
            log::debug!("Bullet_Fire_Extended: Too many resursions, bullet aborted");
            return;
        }
        let mut dflags = 0;
        let (mod_, priority) = if w.rifle_bullet {
            dflags |= DFLAG_PENETRATION;
            ("MOD_RIFLE_BULLET", &RIFLE_PRIORITY)
        } else {
            ("MOD_PISTOL_BULLET", &BULLET_PRIORITY)
        };
        if w.armor_piercing {
            dflags |= DFLAG_ARMOR_PIERCING;
        }
        let tr = self.locational_trace(start, end, skip, MASK_SHOT, priority, origins);
        let hit = start + (end - start) * tr.fraction;
        // `G_CheckHitTriggerDamage` along the leg, the weapon's `damage` and
        // its means (Mac 0x1c867e).
        self.rt.trigger_sweep(&super::combat::TriggerSweep {
            attacker: super::combat::Attacker::of_slot(attacker),
            start,
            end: hit,
            damage: w.damage,
            mod_,
        });
        let dir = (end - start).normalize_or_zero();
        let reflect = dir + tr.normal * (-2.0 * dir.dot(tr.normal));
        if tr.surface_flags & SURF_NOIMPACT == 0 && tr.client.is_none() && tr.fraction < 1.0 {
            self.temp_entity(TempEntity {
                event: if w.rifle_bullet {
                    vcod_common::net::event_ids::EV_BULLET_HIT_LARGE
                } else {
                    vcod_common::net::event_ids::EV_BULLET_HIT_SMALL
                },
                parm: dir_byte(tr.normal),
                surf_type: ((tr.surface_flags & 0x1f0_0000) >> 20) as i32,
                other: owner,
                attacker: 0,
                weapon: 0,
                client_num: 0,
                scale: dir_byte(reflect),
                origin: hit.to_array(),
                scope: Scope::Pvs,
                quake: None,
                origin2: None,
            });
        }
        if tr.contents & CONTENTS_GLASS != 0 {
            let d = -dir.dot(tr.normal);
            let off = if d >= 0.125 { 0.25 / d } else { 0.0 };
            let next = hit + dir * off;
            self.bullet_extended(
                attacker,
                owner,
                skip,
                w,
                weapon,
                forward,
                next,
                end,
                scale,
                depth + 1,
                time_offset,
                origins,
            );
            return;
        }
        // The range's damage times the leg's scale on the stack, truncated
        // (lnxded 0x81202ba).
        let damage = (f64::from(w.damage_at(super::cod2_blast::stored_length(start - hit)))
            * f64::from(scale)) as i32;
        if let Some(id) = tr.entity {
            self.entity_damage(id, attacker, None, damage, dflags, mod_, hit, forward);
            return;
        }
        let Some(victim) = tr.client.filter(|&v| v != attacker) else {
            return;
        };
        self.g_damage(
            Parties { victim, attacker },
            None,
            weapon,
            hit,
            Some(forward),
            damage,
            dflags,
            mod_,
            tr.hit_location,
            time_offset,
        );
        let friendly =
            self.rt.host.cvars.on("scr_friendlyfire") || !self.same_team(victim, attacker);
        if dflags & DFLAG_PENETRATION != 0 && friendly {
            self.bullet_extended(
                attacker,
                owner,
                Some(victim),
                w,
                weapon,
                forward,
                hit,
                end,
                scale * 0.5,
                depth + 1,
                time_offset,
                origins,
            );
        }
    }

    /// `Player_UpdateLookAtEntity` (lnxded 0x812200a, cod2-combat.md 9.2):
    /// the crosshair's `pm_flags`, `isLookingAt`'s entity and the
    /// `trigger_lookat`'s fire. The smoke test is not done.
    pub(crate) fn look_at_flags(&mut self, slot: usize) {
        const FRIENDLY: u32 = 0x10_0000;
        const ENEMY: u32 = 0x20_0000;
        let level_time = self.level_time();
        let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        p.ps.pm_flags &= !(FRIENDLY | ENEMY);
        let eye = Self::player_view_origin(&p.ps, &self.rules.bob, level_time);
        let forward = angle_vectors(Vec3::from_array(p.ps.view_angles))[0];
        let end = eye + forward * LOOK_RANGE;
        let weapon = p.ws.weapon;
        self.rt.host.clients[slot].life.lookat = None;
        let lookat = (self.rt).with_host(|h, cx| crate::game::trigger::lookat_on(h, cx, eye, end));
        let near = self.bodies_near(slot, eye, end);
        if near.is_empty() && lookat.is_none() {
            return;
        }
        let w = (self.combat.weapons.get(usize::from(weapon))).and_then(Option::as_ref);
        let range = w.map_or(0.0, |w| w.enemy_crosshair_range);
        let priority = match w {
            Some(w) if weapon != 0 && w.rifle_bullet => &RIFLE_PRIORITY,
            _ => &BULLET_PRIORITY,
        };
        let met = match lookat.is_some() || self.has_reader(slot) {
            true => {
                let origins = HashMap::new();
                let tr = self.locational_trace(eye, end, Some(slot), MASK_LOOK, priority, &origins);
                if let Some((f, id)) = lookat
                    && f < tr.fraction
                    && let Some(client) = self.rt.client_entity(slot)
                {
                    self.rt.host.clients[slot].life.lookat = Some(id);
                    self.rt.fire_lookat(client, id, level_time);
                }
                tr.client
            }
            false => self.look_at_bounds(slot, &near, eye, forward),
        };
        let Some(other) = met else {
            return;
        };
        let Some(o) = self.players.get(other).and_then(Option::as_ref) else {
            return;
        };
        let d = o.ps.origin - eye;
        let dist2 = d.dot(d);
        let within = |r: f32| dist2 < r * r;
        let (looks, flag) = if self.same_team(slot, other) {
            let dist = |name| self.rt.host.cvars.float(name);
            let flag = within(dist("g_friendlyfireDist")).then_some(FRIENDLY);
            (within(dist("g_friendlyNameDist")), flag)
        } else {
            (within(range), within(range).then_some(ENEMY))
        };
        let other = self.rt.client_entity(other).filter(|_| looks);
        let lookat = &mut self.rt.host.clients[slot].life.lookat;
        *lookat = lookat.or(other);
        if let (Some(f), Some(p)) = (flag, self.players[slot].as_mut()) {
            p.ps.pm_flags |= f;
        }
    }

    /// Whether a client that is no bot plays `slot` or follows it, so that
    /// its crosshair is on a screen now.
    fn has_reader(&self, slot: usize) -> bool {
        let reads = |s: usize| self.readers >> s & 1 != 0;
        reads(slot)
            || self.players.iter().enumerate().any(|(s, p)| {
                let follow = p.as_ref().and_then(|p| p.follow.as_ref());
                reads(s) && follow.is_some_and(|f| f.target == slot)
            })
    }

    /// The look of a client nobody watches, among the bodies `near` its line: the
    /// nearest by its bounds, which only a later killcam shows. Those it meets
    /// ease their controls, as a build does (cod2-combat.md 9.5).
    fn look_at_bounds(
        &mut self,
        slot: usize,
        near: &[usize],
        start: Vec3,
        forward: Vec3,
    ) -> Option<usize> {
        let at = |s: usize| {
            let ps = &self.players[s].as_ref().expect("a target plays").ps;
            (ps.origin, ps.stance_box())
        };
        let bodies: Vec<_> = near.iter().map(|&s| (s, at(s))).collect();
        let ahead = bodies.iter().map(|(_, b)| (b.0 - start).dot(forward));
        let reach = ACTOR_LOCATIONAL_MINS
            .abs()
            .max(ACTOR_LOCATIONAL_MAXS)
            .length();
        let end = start + forward * (ahead.fold(0.0, f32::max) + reach).min(LOOK_RANGE);
        let (mask, origins) = (MASK_LOOK & !CONTENTS_BODY, HashMap::new());
        let clear = self
            .locational_trace(start, end, Some(slot), mask, &BULLET_PRIORITY, &origins)
            .fraction;
        let mut met: Option<(f32, usize)> = None;
        for (s, (origin, (mins, maxs))) in bodies {
            let (lo, hi) = (
                origin + ACTOR_LOCATIONAL_MINS,
                origin + ACTOR_LOCATIONAL_MAXS,
            );
            let b = &self.combat.bodies[s];
            let eased = (b.built.as_ref()).is_some_and(|b| b.stamp == self.combat.stamp);
            if b.dobj
                && !eased
                && segment_meets_box(start, end, lo, hi, clear)
                && let Some(f) = self.last_frame(s, origin)
            {
                self.ease_body(s, &f);
            }
            let at = super::combat::ray_box(start, end, origin + mins, origin + maxs);
            let best = met.map_or(clear, |(f, _)| f);
            met = at.filter(|&f| f < best).map(|f| (f, s)).or(met);
        }
        met.map(|(_, s)| s)
    }

    /// The bodies `slot`'s view line could stop on: those whose box it meets,
    /// the one [`Self::locational_trace`] culls by, padded for a body with
    /// no DObj, whose capsule clip backs off its surface.
    fn bodies_near(&self, slot: usize, start: Vec3, end: Vec3) -> Vec<usize> {
        let mut near = self.targets(Some(slot));
        near.retain(|&s| {
            let ps = &self.players[s].as_ref().expect("a target plays").ps;
            let (lo, hi) = match self.combat.bodies[s].dobj {
                true => (ACTOR_LOCATIONAL_MINS, ACTOR_LOCATIONAL_MAXS),
                false => {
                    let (mins, maxs) = ps.stance_box();
                    (mins - Vec3::ONE, maxs + Vec3::ONE)
                }
            };
            segment_meets_box(start, end, ps.origin + lo, ps.origin + hi, 1.0)
        });
        near
    }

    /// `OnSameTeam`: both on one team under a team gametype (a free-for-all
    /// reads every client's `sessionteam` as `none`).
    fn same_team(&mut self, a: usize, b: usize) -> bool {
        self.rt.with_host(|h, cx| h.same_team(cx, a, b))
    }

    /// `G_Damage` on a client (Mac 0x1c4272): the weapon's `loc*` multiplier for a bullet weapon,
    /// else the level's hit-location table, truncated; a result above 0 goes to the damage
    /// callback.
    pub fn g_damage(
        &mut self,
        Parties { victim, attacker }: Parties,
        inflictor: Option<EntId>,
        weapon: u8,
        point: Vec3,
        dir: Option<Vec3>,
        damage: i32,
        dflags: i32,
        mod_: &'static str,
        hit_location: u8,
        time_offset: i32,
    ) {
        if !self.playing(victim) || !self.rt.client_vitals(victim).takedamage {
            return;
        }
        // `G_Damage` passes over a client in `noclip` or `ufo`.
        let cheat = self.rt.host.cod2().clients[victim];
        if cheat.noclip || cheat.ufo {
            return;
        }
        let loc = usize::from(hit_location).min(18);
        let mult = match self
            .combat
            .weapons
            .get(usize::from(weapon))
            .cloned()
            .flatten()
        {
            Some(w) if w.is_bullet() => w.loc_multipliers[loc],
            _ => self.combat.hitloc_mult[loc],
        };
        let damage = (mult * damage as f32) as i32;
        if damage <= 0 {
            return;
        }
        let name = self
            .rt
            .host
            .weapon_name(usize::from(weapon))
            .unwrap_or_else(|| "none".into());
        self.rt.host.cod2_mut().callback.time_offset = time_offset;
        let hit = Hit {
            victim,
            attacker: super::combat::Attacker::of_slot(attacker),
            inflictor,
            damage,
            dflags,
            mod_,
            weapon: name,
            point: point.to_array(),
            dir: dir.unwrap_or(Vec3::ZERO).to_array(),
            hitloc: vcod_cod2::xmodel::HIT_LOCATIONS[loc],
        };
        if self.combat.hits.len() == 32 {
            self.combat.hits.pop_front();
        }
        self.combat.hits.push_back(hit.clone());
        self.rt.deliver_hits(vec![hit]);
        self.rt.host.cod2_mut().callback = Default::default();
        self.apply_damage_ops();
    }

    /// `FireWeaponMelee` (0x8120a70; cod2-combat.md 2.7): the centre, then four corners; the first
    /// contact without `SURF_NOIMPACT` counts. The hit triggers take the first trace's sweep.
    fn fire_melee(&mut self, slot: usize) {
        let Some(p) = self.players.get(slot).and_then(Option::as_ref) else {
            return;
        };
        // Retail tests `ent+0x162` too, which vcod's gunner never has clear (not measured).
        if p.ps.e_flags & 0x300 != 0 {
            return;
        }
        let (weapon, ps) = (p.ws.weapon, p.ps.clone());
        let damage = self
            .combat
            .weapons
            .get(usize::from(weapon))
            .and_then(Option::as_ref)
            .map_or(0, |w| w.melee_damage);
        let eye = Self::player_view_origin(&ps, &self.rules.bob, self.level_time());
        let axes = angle_vectors(Vec3::from_array(ps.view_angles));
        let dvar = |name: &str, default: f32| match self.rt.host.cvars.get(name) {
            "" => default,
            v => crate::game::builtins::cvar::atof(v),
        };
        let range = dvar("player_meleeRange", 64.0);
        let width = dvar("player_meleeWidth", 10.0);
        let height = dvar("player_meleeHeight", 10.0);
        let traces = if width > 0.0 || height > 0.0 { 5 } else { 1 };
        let mut contact = None;
        for (k, &(right, up)) in MELEE_OFFSETS.iter().take(traces).enumerate() {
            let end = vector_ma(eye, range, axes[0]);
            let end = vector_ma(end, width * right, axes[1]);
            let end = vector_ma(end, height * up, axes[2]);
            let tr = self.locational_trace(
                eye,
                end,
                Some(slot),
                MASK_SHOT,
                &BULLET_PRIORITY,
                &HashMap::new(),
            );
            let hit = vec3_lerp(eye, end, tr.fraction);
            if k == 0 {
                self.rt.trigger_sweep(&super::combat::TriggerSweep {
                    attacker: Some(super::combat::Attacker::Client(slot)),
                    start: eye,
                    end: hit,
                    damage,
                    mod_: "MOD_MELEE",
                });
            }
            if tr.surface_flags & SURF_NOIMPACT == 0 && tr.fraction != 1.0 {
                contact = Some((tr, hit));
                break;
            }
        }
        let Some((tr, hit)) = contact else {
            return;
        };
        use vcod_common::net::event_ids::{EV_MELEE_HIT, EV_MELEE_MISS};
        let (event, other) = match (tr.client, tr.entity) {
            (Some(c), _) => (EV_MELEE_HIT, c as u32),
            (None, Some(id)) => (EV_MELEE_MISS, id.0),
            (None, None) => (EV_MELEE_MISS, vcod_common::net::protocol::ENTITYNUM_WORLD),
        };
        self.temp_entity(TempEntity {
            event,
            parm: dir_byte(tr.normal),
            surf_type: 0,
            other,
            attacker: 0,
            weapon: i32::from(weapon),
            client_num: 0,
            scale: 0,
            origin: hit.to_array(),
            scope: Scope::Pvs,
            quake: None,
            origin2: None,
        });
        if let Some(victim) = tr.client {
            let damage = (self.combat.rand.rand() % 5) as i32 + damage;
            self.g_damage(
                Parties {
                    victim,
                    attacker: slot,
                },
                None,
                weapon,
                hit,
                Some(axes[0]),
                damage,
                0,
                "MOD_MELEE",
                tr.hit_location,
                0,
            );
        } else if let Some(id) = tr.entity
            && self.rt.host.entity_takes_damage(id)
        {
            let damage = (self.combat.rand.rand() % 5) as i32 + damage;
            self.entity_damage(id, slot, None, damage, 0, "MOD_MELEE", hit, axes[0]);
        }
    }

    /// `G_UseOffHand` (Mac 0x1c8192): the offhand grenade thrown.
    fn use_offhand(&mut self, slot: usize) {
        let Some(p) = self.players.get(slot).and_then(Option::as_ref) else {
            return;
        };
        let offhand = p.ws.offhand;
        let Some((axes, muzzle)) = self.weapon_parms(slot) else {
            return;
        };
        self.grenade_fire(slot, offhand, axes, muzzle);
    }

    /// `weapon_grenadelauncher_fire` (lnxded 0x8120552): `projectileSpeed`
    /// along the aim plus `projectileSpeedUp` up, `fire_grenade` on the
    /// fuse left in hand, and the thrower's velocity along the throw added.
    fn grenade_fire(&mut self, slot: usize, weapon: u8, axes: [Vec3; 3], muzzle: Vec3) {
        let Some(w) = self
            .combat
            .weapons
            .get(usize::from(weapon))
            .cloned()
            .flatten()
        else {
            return;
        };
        let mut dir = axes[0] * w.projectile_speed as f32;
        dir.z += w.projectile_speed_up as f32;
        let (fuse, vel) = match self.players[slot].as_mut() {
            Some(p) => {
                let left = std::mem::take(&mut p.ws.grenade_time_left);
                (left, p.ps.velocity)
            }
            None => (0, Vec3::ZERO),
        };
        let fuse = if fuse != 0 { fuse } else { w.fuse_time };
        let Some(i) = self.fire_grenade(Some(slot), weapon, muzzle, dir, fuse) else {
            return;
        };
        let n = dir.normalize_or_zero();
        let m = &mut self.combat.missiles[i];
        m.delta += n * vel.dot(n);
    }

    /// `fire_grenade` (0x810e68e): from `origin` at the truncated `velocity`, tumbling at 720 and
    /// 360 degrees a second plus a `flrand(-45, 45)` each, its fuse `fuse_ms` out. Returns its
    /// index in the level's list.
    pub fn fire_grenade(
        &mut self,
        owner: Option<usize>,
        weapon: u8,
        origin: Vec3,
        velocity: Vec3,
        fuse_ms: i32,
    ) -> Option<usize> {
        let now = self.level_time();
        let id = self.spawn_missile_entity(origin)?;
        let delta = Vec3::new(velocity.x.trunc(), velocity.y.trunc(), velocity.z.trunc());
        let angles = vcod_cod2::pmove::aim::vectoangles(velocity.to_array());
        let pitch = (angles[0] - 120.0).rem_euclid(360.0);
        let tumble = |about: f32| {
            (f64::from(about) + f64::from(self.combat.rand.flrand(-45.0, 45.0))) as f32
        };
        let spin = Vec3::new(tumble(720.0), 0.0, tumble(360.0));
        self.combat.missiles.push(Missile {
            id,
            owner,
            weapon,
            rocket: false,
            tr_type: vcod_cod2::trajectory::TR_GRAVITY,
            tr_time: now,
            base: origin,
            delta,
            apos_type: vcod_cod2::trajectory::TR_LINEAR,
            apos_base: Vec3::new(pitch, angles[1], angles[2]),
            apos_delta: spin,
            apos_time: now,
            time: now + 50,
            origin,
            explode_at: now + fuse_ms,
            ground: 1023,
            event_sequence: 0,
            events: [0; 4],
            event_parms: [0; 4],
            surf_type: 0,
            exploded_at: None,
            effect_end: None,
            destab: 0.0,
            wobbled: false,
            stable: false,
        });
        Some(self.combat.missiles.len() - 1)
    }

    /// `Weapon_RocketLauncher_Fire` (lnxded 0x812061a): the aim pushed off
    /// by the spread at 16 units, `fire_rocket` along it, and the shooter
    /// knocked back 64.
    fn rocket_fire(
        &mut self,
        slot: usize,
        w: &WeaponParams,
        weapon: u8,
        axes: [Vec3; 3],
        muzzle: Vec3,
        spread: f32,
    ) {
        let r = 16.0 * (f64::from(spread).to_radians().tan() as f32);
        let angle = (self.combat.randomf() * 360.0).to_radians();
        let frac = self.combat.randomf();
        let dir = (axes[0] * 16.0
            + axes[1] * (angle.cos() * frac * r)
            + axes[2] * (angle.sin() * frac * r))
            .normalize_or_zero();
        self.fire_rocket(slot, w, weapon, muzzle, dir);
        if let Some(p) = self.players[slot].as_mut() {
            p.ps.velocity -= axes[0] * 64.0;
        }
    }

    /// `fire_rocket` (0x810e938): along `dir` at `projectileSpeed` truncated to whole units,
    /// `trTime` 50 ms back, the first wobble `destabilizeDistance / projectileSpeed` seconds out
    /// and the explode 30 s out.
    fn fire_rocket(&mut self, slot: usize, w: &WeaponParams, weapon: u8, start: Vec3, dir: Vec3) {
        let dir = vcod_common::x87::normalize_stored(dir);
        let now = self.level_time();
        let Some(id) = self.spawn_missile_entity(start) else {
            return;
        };
        let speed = w.projectile_speed as f32;
        let delta = (dir * speed).trunc();
        let destab = (1000.0 * (f64::from(w.destabilize_distance) / f64::from(speed))) as f32;
        let angles = vcod_cod2::pmove::aim::vectoangles(dir.to_array());
        let stable = self.rt.host.cod2().clients[slot].flags
            & crate::game::cod2_cmds::FL_STABLE_MISSILE
            != 0;
        self.combat.missiles.push(Missile {
            id,
            owner: Some(slot),
            weapon,
            rocket: true,
            tr_type: vcod_cod2::trajectory::TR_LINEAR,
            tr_time: now - 50,
            base: start,
            delta,
            apos_type: vcod_cod2::trajectory::TR_STATIONARY,
            apos_base: Vec3::from(angles),
            apos_delta: Vec3::ZERO,
            apos_time: 0,
            time: now + 50,
            origin: start,
            explode_at: now + 30_000,
            ground: 1023,
            event_sequence: 0,
            events: [0; 4],
            event_parms: [0; 4],
            surf_type: 0,
            exploded_at: None,
            effect_end: None,
            destab,
            wobbled: false,
            stable,
        });
    }

    /// `G_RunMissile`'s wobble (0x810de4e) for a rocket in clear air: three `flrand(-1, 1)` times
    /// `tan(destabilizationAngleMax)`. The next is `destabilizationBaseTime` seconds out, each
    /// after that `destabilizationTimeReductionRatio` of the last.
    fn wobble_rocket(&mut self, i: usize) {
        use vcod_common::x87::normalize_stored;
        let now = self.level_time();
        let m = &self.combat.missiles[i];
        if m.destab as i32 + m.tr_time >= now {
            return;
        }
        let Some(w) = self
            .combat
            .weapons
            .get(usize::from(m.weapon))
            .and_then(Option::as_ref)
        else {
            return;
        };
        let (angle, base, ratio, speed) = (
            w.destabilization_angle_max,
            w.destabilization_base_time,
            w.destabilization_time_reduction_ratio,
            w.projectile_speed as f32,
        );
        // The angle through the double `M_PI / 180`, stored, then `tan`.
        let rad = (f64::from(angle) * (std::f64::consts::PI / 180.0)) as f32;
        let t = f64::from(rad).tan() as f32;
        let mut dir = normalize_stored(m.delta);
        for k in 0..3 {
            let push = self.combat.rand.flrand(-1.0, 1.0) * t;
            dir[k] += push;
        }
        let dir = normalize_stored(dir);
        let angles = vcod_cod2::pmove::aim::vectoangles(dir.to_array());
        let m = &mut self.combat.missiles[i];
        m.delta = dir * speed;
        m.base = m.origin;
        m.apos_type = vcod_cod2::trajectory::TR_STATIONARY;
        m.apos_base = Vec3::from(angles);
        m.apos_delta = Vec3::ZERO;
        m.apos_time = 0;
        m.tr_time = now;
        m.destab = if m.wobbled {
            m.destab * ratio
        } else {
            1000.0 * base
        };
        m.wobbled = true;
    }

    /// A cooked grenade gone off in hand (`ClientEvents`' event 197):
    /// `player_die` with `MOD_SUICIDE` through the script's damage path is
    /// retail's; vcod blows the grenade up where its holder stands.
    fn grenade_suicide(&mut self, slot: usize) {
        let Some(p) = self.players.get(slot).and_then(Option::as_ref) else {
            return;
        };
        let (offhand, origin) = (p.ws.offhand, p.ps.origin);
        if let Some(i) = self.fire_grenade(Some(slot), offhand, origin, Vec3::ZERO, 0) {
            let now = self.level_time();
            self.combat.missiles[i].explode_at = now;
        }
    }

    /// An entity number for a missile at `origin`: `G_Spawn` with classname `grenade`,
    /// which the object table's wire pass leaves to [`Self::missile_entities`].
    fn spawn_missile_entity(&mut self, origin: Vec3) -> Option<EntId> {
        self.rt.with_host(|h, cx| {
            let id = h.ents.spawn(cx).ok()?;
            if let crate::game::fields::Route::Engine { slot, .. } =
                crate::game::fields::route_entity("classname")
                && let Some(e) = h.ents.get_mut(id)
            {
                e.engine[slot] = Value::String(cx.intern_exact("grenade"));
            }
            set_origin(h, cx, id, origin);
            Some(id)
        })
    }

    /// Missile `i` at `to`, `r.currentOrigin` for the scripts too.
    fn place_missile(&mut self, i: usize, to: Vec3) {
        let m = &mut self.combat.missiles[i];
        m.origin = to;
        let id = m.id;
        self.rt.with_host(|h, cx| set_origin(h, cx, id, to));
    }

    fn temp_entity(&mut self, te: TempEntity) {
        self.rt.with_host(|h, cx| h.add_temp_entity(cx, te));
    }

    /// `G_RunMissile` for every missile, then the fuses (`G_ExplodeMissile`
    /// off `G_RunThink`), and the explode events' frees.
    pub fn run_missiles(&mut self) {
        let now = self.level_time();
        let mut i = 0;
        while i < self.combat.missiles.len() {
            let m = &self.combat.missiles[i];
            // Gone by a script's `delete()`.
            if self.rt.host.ents.get(m.id).is_none() {
                self.combat.missiles.remove(i);
                continue;
            }
            if let Some(at) = m.exploded_at {
                if now > m.effect_end.unwrap_or(at).max(at + EVENT_VALID_MS) {
                    let id = m.id;
                    self.combat.missiles.remove(i);
                    self.rt.with_host(|h, _| h.free_entity(id));
                    continue;
                }
                i += 1;
                continue;
            }
            if !self.run_missile(i) {
                // Freed (into the sky).
                let id = self.combat.missiles.remove(i).id;
                self.rt.with_host(|h, _| h.free_entity(id));
                continue;
            }
            if self.combat.missiles[i].exploded_at.is_none()
                && now >= self.combat.missiles[i].explode_at
            {
                self.explode_missile(i);
            }
            i += 1;
        }
    }

    /// One missile's move (Mac 0x1ca0e4). False when the missile is freed.
    fn run_missile(&mut self, i: usize) -> bool {
        let now = self.level_time();
        let m = self.combat.missiles[i].clone();
        if m.tr_type == vcod_cod2::trajectory::TR_STATIONARY {
            return true;
        }
        let to = m.evaluate(now);
        let delta = to - m.origin;
        if delta.length() < 0.001 {
            return true;
        }
        let origins = HashMap::new();
        let mut tr = self.locational_trace(
            m.origin,
            to,
            m.owner,
            MASK_MISSILE,
            &BULLET_PRIORITY,
            &origins,
        );
        // A grenade's move runs again without what `disableGrenadeBounce` marked; the snap below does
        // not (0x810e35b..0x810e39d).
        let struck = (tr.client.and_then(|s| self.rt.client_entity(s))).or(tr.entity);
        let passes = |id| self.rt.host.ents.get(id).is_some_and(|e| e.grenades_pass);
        if let Some(id) = struck.filter(|&id| !m.rocket && passes(id)) {
            let marked = tr
                .client
                .map(|s| (s, Rewind::Nowhere))
                .into_iter()
                .collect();
            let skip = Pass {
                client: m.owner,
                entity: Some(id),
            };
            tr = self.locational_trace(m.origin, to, skip, MASK_MISSILE, &BULLET_PRIORITY, &marked);
        }
        let lerp = vec3_lerp;
        let mut hit = lerp(m.origin, to, tr.fraction);
        // A missile that flew clear or met a floor rides 1.5 above the ground it finds 1.5 down,
        // and bounces off that trace (cod2-combat.md 9.4).
        if !m.rocket && (tr.fraction >= 1.0 || tr.normal.z > 0.7) {
            let below = hit - Vec3::Z * 1.5;
            let down = self.locational_trace(
                hit,
                below,
                m.owner,
                MASK_MISSILE,
                &BULLET_PRIORITY,
                &origins,
            );
            if down.fraction < 1.0 && down.client.is_none() {
                let end = lerp(hit, below, down.fraction);
                self.combat.missiles[i].base.z += (end.z + 1.5) - hit.z;
                hit = end + Vec3::Z * 1.5;
                tr = down;
            }
        }
        self.place_missile(i, hit);
        if tr.fraction >= 1.0 {
            // In the air a projectile weapon's missile wobbles unless `setStableMissile` marked it
            // (0x810e66c).
            if self.combat.missiles[i].delta != Vec3::ZERO {
                self.combat.missiles[i].ground = 1023;
                let projectile = self
                    .combat
                    .weapons
                    .get(usize::from(m.weapon))
                    .and_then(Option::as_ref)
                    .is_some_and(|w| w.weap_type == 2);
                if projectile && !m.stable {
                    self.wobble_rocket(i);
                }
            }
            return true;
        }
        if tr.surface_flags & SURF_NOIMPACT != 0 {
            return false;
        }
        let surf = ((tr.surface_flags & 0x1f0_0000) >> 20) as i32;
        self.combat.missiles[i].surf_type = surf;
        if m.rocket {
            self.rocket_impact(i, &tr, hit);
            return true;
        }
        // `(int)((level.time - level.previousTime) * fraction)` on the
        // stack, truncated (lnxded 0x810d1f0).
        let prev = now - 50;
        let at = prev + (f64::from(now - prev) * f64::from(tr.fraction)) as i32;
        if self.bounce_missile(i, &tr, at) {
            self.combat.missiles[i].add_event(ev::GRENADE_BOUNCE, surf);
        }
        true
    }

    /// A rocket's contact (0x810d512): it goes off at the point snapped to whole units toward its
    /// `trBase` (`SnapVectorTowards`), with a no-marks event on a body. The blast passes the struck
    /// one, which has taken the weapon's `damage`.
    fn rocket_impact(&mut self, i: usize, tr: &Contact, hit: Vec3) {
        let m = self.combat.missiles[i].clone();
        if let Some(v) = tr.client {
            self.impact_damage(i, v, hit);
        } else if let Some(id) = tr.entity {
            self.impact_entity(i, id, hit);
        }
        let damage = self
            .combat
            .weapons
            .get(usize::from(m.weapon))
            .and_then(Option::as_ref)
            .map_or(0, |w| w.damage);
        if let (Some(attacker), true) = (m.owner, damage != 0) {
            self.rt.trigger_sweep(&super::combat::TriggerSweep {
                attacker: Some(super::combat::Attacker::Client(attacker)),
                start: hit,
                end: hit,
                damage,
                mod_: "MOD_PROJECTILE",
            });
        }
        let toward = |v: f32, to: f32| if to <= v { v.floor() } else { v.ceil() };
        let at = Vec3::new(
            toward(hit.x, m.base.x),
            toward(hit.y, m.base.y),
            toward(hit.z, m.base.z),
        );
        let struck = Struck {
            client: tr.client,
            entity: tr.entity,
        };
        self.explode_missile_at(i, at, tr.normal, struck);
        let m = &mut self.combat.missiles[i];
        m.tr_time = 0;
        // The contact raises the rocket's pair whatever `projExplosionType`
        // says, unlike `G_ExplodeMissile`.
        let k = ((m.event_sequence - 1) & 3) as usize;
        m.events[k] = if tr.client.is_some() {
            ev::ROCKET_EXPLODE_NOMARKS
        } else {
            ev::ROCKET_EXPLODE
        };
    }

    /// A rocket's direct hit: its `damage` on the body it struck, as
    /// `MOD_PROJECTILE`, along its velocity as it is (`(0, 0, 1)` when
    /// still), not normalized (lnxded 0x810d512).
    fn impact_damage(&mut self, i: usize, victim: usize, at: Vec3) {
        let m = self.combat.missiles[i].clone();
        let Some(w) = self
            .combat
            .weapons
            .get(usize::from(m.weapon))
            .cloned()
            .flatten()
        else {
            return;
        };
        if w.damage == 0 {
            return;
        }
        let mut dir = m.velocity(self.level_time());
        if dir == Vec3::ZERO {
            dir.z = 1.0;
        }
        self.g_damage(
            Parties {
                victim,
                attacker: m.owner.unwrap_or(1023),
            },
            Some(m.id),
            m.weapon,
            at,
            Some(dir),
            w.damage,
            0,
            "MOD_PROJECTILE",
            0,
            0,
        );
    }

    /// `G_BounceMissile` (0x810d1a8, Mac 0x1c9db0; cod2-combat.md 9.4): returns whether the bounce
    /// raises its event, not in water and the velocity changed by over 100. Each float the build
    /// stores is rounded where it stores it.
    fn bounce_missile(&mut self, i: usize, tr: &Contact, at: i32) -> bool {
        let now = self.level_time();
        let surf = ((tr.surface_flags & 0x1f0_0000) >> 20) as usize;
        let weapon = self.combat.missiles[i].weapon;
        let w = self
            .combat
            .weapons
            .get(usize::from(weapon))
            .cloned()
            .flatten();
        let water = self
            .combat
            .clip
            .as_ref()
            .is_some_and(|c| c.point_contents(self.combat.missiles[i].origin) & 0x20 != 0);
        let f = F80::from_f32;
        // `DotProduct` and `VectorLength` sum on the x87 stack; the length's square and its root
        // are stored (0x810ed26). `VectorMA` and `VectorScale` store each component.
        let dot3 = |a: Vec3, b: Vec3| (f(a.x) * f(b.x) + f(a.y) * f(b.y)) + f(a.z) * f(b.z);
        let length = |v: Vec3| (f64::from(dot3(v, v).to_f32())).sqrt() as f32;
        let scale =
            |v: Vec3, s: f32| Vec3::from_array(v.to_array().map(|c| (f(s) * f(c)).to_f32()));
        let n = tr.normal;
        let m = &mut self.combat.missiles[i];
        let vel = m.velocity(at);
        let dot = dot3(vel, n).to_f32();
        let s = (f(dot) * F80::from_f64(-2.0)).to_f32();
        let ma = |v: f32, n: f32| (f(s) * f(n) + f(v)).to_f32();
        let mut delta = Vec3::new(ma(vel.x, n.x), ma(vel.y, n.y), ma(vel.z, n.z));
        if n.z > 0.7 {
            m.ground = tr.client.map_or(1022, |c| c as i32);
        }
        let speed = length(vel);
        if speed > 0.0 && dot <= 0.0 {
            let (par, perp) = w.as_ref().map_or((0.5, 0.5), |w| {
                (
                    w.parallel_bounce[surf.min(22)],
                    w.perpendicular_bounce[surf.min(22)],
                )
            });
            let square = (f(dot) / -f(speed)).to_f32();
            delta = scale(delta, ((f(perp) - f(par)) * f(square) + f(par)).to_f32());
        }
        if n.z > 0.7 && length(delta) < 20.0 {
            m.tr_type = vcod_cod2::trajectory::TR_STATIONARY;
            m.base = m.origin;
            m.delta = Vec3::ZERO;
            m.tr_time = 0;
            m.apos_delta = Vec3::ZERO;
            return false;
        }
        let mut lift = scale(n, 0.1);
        lift.z = lift.z.min(0.0);
        m.origin += lift;
        m.base = m.origin;
        m.delta = delta;
        m.tr_time = now;
        !water && length(delta - vel) > 100.0
    }

    /// `G_ExplodeMissile` (Mac 0x1c94f4) at the trajectory's point, its
    /// normal off a 16-unit trace down.
    fn explode_missile(&mut self, i: usize) {
        let now = self.level_time();
        let m = &self.combat.missiles[i];
        let p = m.evaluate(now);
        let at = Vec3::new(p.x.trunc(), p.y.trunc(), p.z.trunc());
        let normal = match &self.combat.clip {
            Some(c) => {
                let t = c.trace(at, at - Vec3::Z * 16.0, Vec3::ZERO, Vec3::ZERO, 0x811);
                if t.fraction < 1.0 { t.normal } else { Vec3::Z }
            }
            None => Vec3::Z,
        };
        let id = self.combat.missiles[i].id;
        self.explode_missile_at(
            i,
            at,
            normal,
            Struck {
                client: None,
                entity: Some(id),
            },
        );
        let m = &mut self.combat.missiles[i];
        if let Some(&Some(ms)) = self.combat.explosion_ms.get(usize::from(m.weapon)) {
            m.time = now;
            m.effect_end = Some(now + ms);
        }
    }

    /// The explode's tail: the entity turns into its explode event, hidden, and `G_RadiusDamage`
    /// runs with the weapon's explosion keys, passing `ignore`.
    fn explode_missile_at(&mut self, i: usize, at: Vec3, normal: Vec3, ignore: Struck) {
        let now = self.level_time();
        let weapon = self.combat.missiles[i].weapon;
        let w = self
            .combat
            .weapons
            .get(usize::from(weapon))
            .cloned()
            .flatten();
        let event = match w.as_ref().map_or(0, |w| w.proj_explosion_type) {
            2 => ev::CUSTOM_EXPLODE,
            _ if self.combat.missiles[i].rocket => ev::ROCKET_EXPLODE,
            _ => ev::GRENADE_EXPLODE,
        };
        self.place_missile(i, at);
        let m = &mut self.combat.missiles[i];
        m.base = at;
        m.tr_type = vcod_cod2::trajectory::TR_STATIONARY;
        m.delta = Vec3::ZERO;
        m.add_event(event, dir_byte(normal));
        m.exploded_at = Some(now);
        let (id, owner, rocket) = (m.id, m.owner, m.rocket);
        let Some(w) = w else {
            return;
        };
        if w.explosion_inner_damage != 0 {
            let mod_ = if rocket {
                "MOD_PROJECTILE_SPLASH"
            } else {
                "MOD_GRENADE_SPLASH"
            };
            self.radius_damage(
                at,
                id,
                owner,
                weapon,
                w.explosion_inner_damage as f32,
                w.explosion_outer_damage as f32,
                w.explosion_radius as f32,
                mod_,
                ignore,
            );
        }
    }

    /// `G_RadiusDamage` (Mac 0x1c45b8). One `CanDamage` cannot see takes a tenth when a trace to its
    /// box's centre meets something within a fifth of the radius. A thrower who left takes no walk
    /// at all.
    pub fn radius_damage(
        &mut self,
        at: Vec3,
        inflictor: EntId,
        owner: Option<usize>,
        weapon: u8,
        inner: f32,
        outer: f32,
        radius: f32,
        mod_: &'static str,
        ignore: Struck,
    ) {
        use super::blast_walk::Victim;
        let Some(attacker) = owner else {
            return;
        };
        let by = self.rt.client_entity(attacker);
        let blast = super::cod2_blast::ScriptBlast2 {
            at,
            inner,
            outer,
            radius,
        };
        for victim in super::cod2_blast::victims_near(&self.rt.host, at, radius) {
            match victim {
                Victim::Client(v) if Some(v) != ignore.client && self.playing(v) => {
                    let ps = &self.players[v].as_ref().expect("a player plays").ps;
                    let body = super::cod2_blast::BlastBody::of(ps).victim();
                    let mut clear = |a: Vec3, b: Vec3, probe| self.blast_clear(v, a, b, probe);
                    let reached = super::cod2_blast::victim_damage(
                        &mut clear, &body, at, inner, outer, radius,
                    );
                    let Some((dealt, dir)) = reached else {
                        continue;
                    };
                    self.g_damage(
                        Parties {
                            victim: v,
                            attacker,
                        },
                        Some(inflictor),
                        weapon,
                        at,
                        Some(dir),
                        dealt,
                        DFLAG_RADIUS,
                        mod_,
                        0,
                        0,
                    );
                }
                Victim::Entity(id) if Some(id) != ignore.entity => self.rt.with_host(|h, cx| {
                    // Queued: load-time `with_cx` takes no notify.
                    for (event, args) in blast.damage_entity(h, cx, id, by, Some(inflictor), mod_) {
                        h.engine_notifies.push((id, event, args));
                    }
                }),
                _ => {}
            }
        }
    }

    /// The level's clear-test for `victim`'s blast
    /// ([`super::cod2_blast::passed`]), passing the victim.
    fn blast_clear(
        &mut self,
        victim: usize,
        a: Vec3,
        b: Vec3,
        probe: super::cod2_blast::Probe,
    ) -> bool {
        let ignore = self.rt.client_entity(victim);
        self.rt
            .with_host(|h, cx| super::cod2_blast::passed(h, cx, a, b, probe, ignore))
    }

    /// The missiles for the snapshot, in CoD2's numbers: `ET_MISSILE` in the air, `ET_GENERAL` with
    /// `EF_NODRAW` once it went off (`G_ExplodeMissile` 0x810d970).
    pub fn missile_entities(&self) -> Vec<(u32, vcod_common::net::msg::EntityState)> {
        use vcod_common::net::msg::EntityState;
        let p = vcod_cod2::net::PROTOCOL_118.as_cod1_shim();
        self.combat
            .missiles
            .iter()
            .map(|m| {
                let mut e = EntityState::null(p);
                e.number = m.id.0;
                let mut seti = |f: EsField, v: i32| e.set(p, f, v);
                let exploded = m.exploded_at.is_some();
                seti(
                    EsField::EType,
                    if exploded { ET_GENERAL } else { ET_MISSILE },
                );
                // The bounce flag 0x1000000 lies above the field's 24 bits; the delta's change and
                // zero bits still carry it (cod2-protocol.md 5.2).
                let flags = match (m.rocket, exploded) {
                    (false, false) => 0x0100_0000,
                    (false, true) => 0x20,
                    (true, false) => 0x400,
                    (true, true) => 0x422,
                };
                let runs = m.effect_end.map_or(0, |_| EF_EXPLOSION_RUNS);
                seti(EsField::EFlags, flags | runs);
                seti(EsField::Time, m.time);
                seti(EsField::Time2, m.effect_end.unwrap_or(0));
                seti(EsField::Weapon, i32::from(m.weapon));
                seti(EsField::PosTrType, m.tr_type);
                seti(EsField::PosTrTime, m.tr_time);
                seti(EsField::AposTrType, if exploded { 0 } else { m.apos_type });
                seti(EsField::AposTrTime, m.apos_time);
                for k in 0..3 {
                    seti(EsField::POS_TR_BASE[k], m.base[k].to_bits() as i32);
                    seti(EsField::POS_TR_DELTA[k], m.delta[k].to_bits() as i32);
                    seti(EsField::APOS_TR_BASE[k], m.apos_base[k].to_bits() as i32);
                    seti(EsField::APOS_TR_DELTA[k], m.apos_delta[k].to_bits() as i32);
                }
                seti(EsField::GroundEntityNum, m.ground);
                seti(EsField::SurfType, m.surf_type);
                seti(EsField::ClientNum, m.owner.map_or(1023, |o| o as i32));
                seti(EsField::EventSequence, m.event_sequence & 0xff);
                // The ring is kept in CoD2's numbers.
                for k in 0..4 {
                    seti(EsField::EVENTS[k], m.events[k]);
                    seti(EsField::EVENT_PARMS[k], m.event_parms[k]);
                }
                (m.id.0, e)
            })
            .collect()
    }

    /// What `finishPlayerDamage` queued for the playerstates: the
    /// knockback, the damage timer and the flinch, and `player_die`'s
    /// playerstate half on a fatal one.
    pub fn apply_damage_ops(&mut self) {
        let ops = std::mem::take(&mut self.rt.host.client_sim_ops);
        let mut rest = Vec::new();
        for (slot, op) in ops {
            match op {
                SimOp::Damaged {
                    damage,
                    dir,
                    knockback,
                    fatal,
                    dead_yaw,
                    attacker,
                    ..
                } => {
                    let now = self.level_time();
                    if let Some(a) = attacker.filter(|&a| a != slot)
                        && let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut)
                    {
                        p.last_attacker = Some((a, now));
                    }
                    self.damaged(slot, damage, Vec3::from(dir), knockback, fatal, dead_yaw)
                }
                other => rest.push((slot, other)),
            }
        }
        self.rt.host.client_sim_ops.extend(rest);
    }

    /// `finishPlayerDamage`'s playerstate stores (0x80fb170, Mac 0x1c2e32): the knockback, the
    /// damage timer (100 ms a point, 750 at most) and the flinch's yaw. A fatal one runs
    /// `player_die`'s (Mac 0x1c4a7c).
    fn damaged(
        &mut self,
        slot: usize,
        damage: i32,
        dir: Vec3,
        knockback: bool,
        fatal: bool,
        dead_yaw: i32,
    ) {
        let g_knockback = crate::game::builtins::cod2::g_knockback(&self.rt.host);
        let now = self.level_time();
        let Some(p) = self.players.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        if knockback {
            vcod_cod2::pmove::knock_back(&mut p.ps, damage, dir, g_knockback);
        }
        // A god takes the knockback alone (`finishPlayerDamage`, Mac 0x1c2e32).
        if self.rt.host.cod2().clients[slot].flags & crate::game::cod2_cmds::FL_GODMODE != 0 {
            return;
        }
        // A suicide is `player_die` alone: no points, no direction.
        if damage > 0 {
            let ps = &mut p.ps;
            ps.damage_timer = ((ps.damage_timer as f32 + damage as f32 * 100.0) as i32).min(750);
            ps.damage_duration = ps.damage_timer;
            // `P_DamageFeedback`'s input (`gclient+0x27e0..`).
            let from_world = dir == Vec3::ZERO;
            let from = if from_world { ps.origin } else { dir };
            // Two truncations and an int subtraction (0x80fb170; cod2-combat.md 9.2). The Mac build
            // subtracts in float.
            let flinch = if dir == Vec3::ZERO {
                0
            } else {
                vcod_common::pmove::vectoyaw(dir) as i32
            };
            let mut view = ps.view_angles[1];
            if view < 0.0 {
                view += 360.0;
            }
            ps.flinch_yaw = flinch - view as i32;
            p.damage_blood += damage;
            p.damage_from_world = from_world;
            p.damage_from = from;
        }
        if !fatal {
            return;
        }
        // `player_die`: a grenade in hand drops from 40 up on three draws
        // of 160 (two `crandom`, one `random`).
        let fuse = std::mem::take(&mut p.ws.grenade_time_left);
        let offhand = p.ws.offhand;
        let origin = p.ps.origin;
        let was_dead = p.ps.pm_type >= pm_type::DEAD;
        p.ps.pm_type = if p.ps.pm_type == pm_type::NORMAL_LINKED {
            pm_type::DEAD_LINKED
        } else {
            pm_type::DEAD
        };
        // The dead look level, (0, view yaw, 0) (cod2-killcam.md 5). A `setPlayerAngles` since the
        // last cmd, which sets them whole, is not kept apart.
        if !was_dead {
            p.ps.view_angles = [0.0, p.ps.view_angles[1], 0.0];
            p.contents = vcod_common::movetrace::CONTENTS_CORPSE;
            // `player_die`'s relink (0x8101ac4).
            p.solid = 0;
        }
        p.dead_yaw = dead_yaw;
        p.died_at = now;
        // Then `BG_AnimScriptEvent(ps, ANIM_ET_DEATH, 0, 1)` on the line
        // `finishPlayerDamage` drew: legs the death anim, torso none.
        let drawn = self.rt.host.cod2().clients[slot].death_anim;
        // `player_die` returns for a body already dead (`pm_type` past 1).
        if let (false, Some(table)) = (was_dead, self.anims.as_deref())
            && let Some(k) = (super::builtins::cod2::death_choices(&self.rt.host, slot).iter())
                .position(|a| a.0 == drawn)
        {
            let held = self
                .combat
                .weapons
                .get(usize::from(p.ws.weapon))
                .and_then(Option::as_ref);
            let input = vcod_cod2::pmove::AnimInput {
                table,
                player_anim_type: held.map_or(0, |w| w.player_anim_type),
                weapon_class: held.map_or(0, |w| w.weap_class),
                pick: None,
            };
            let flags = (false, true);
            vcod_cod2::pmove::anim::script_event(&mut p.ps, 0, &input, "death", |_| k, flags);
        }
        if fuse != 0 {
            let v = Vec3::new(
                (self.combat.randomf() * 2.0 - 1.0) * 160.0,
                (self.combat.randomf() * 2.0 - 1.0) * 160.0,
                self.combat.randomf() * 160.0,
            );
            self.fire_grenade(Some(slot), offhand, origin + Vec3::Z * 40.0, v, fuse);
        }
    }
}

pub(super) fn set_origin(host: &mut GameHost, cx: &mut vcod_gsc::Cx, id: EntId, at: Vec3) {
    let origin = cx.intern_folded("origin");
    let _ = host.write_field(cx, id, origin, Value::Vector(at.to_array()));
}

/// The brush model or script model a segment meets before `limit` under the
/// trace's own `mask` (cod2-combat.md 9.3), passing `ignore`: fraction, normal,
/// entity, surface flags. A `limit` of 0 meets nothing and still loads the models.
pub(super) fn entity_hit(
    host: &mut GameHost,
    cx: &mut vcod_gsc::Cx,
    (start, end): (Vec3, Vec3),
    mask: u32,
    limit: f32,
    ignore: &[EntId],
) -> Option<(f32, Vec3, EntId, u32)> {
    // A client has no brushes.
    let brushes = |id: &&EntId| host.ents.get(**id).is_some_and(|e| e.client.is_none());
    let past = ignore.iter().find(brushes).map(|id| id.0);
    let brush = host.world.as_ref().and_then(|w| {
        let w = &w.collision;
        let t = w.entity_trace(start, end, mask & !CONTENTS_BODY, limit, past)?;
        let surface = super::builtins::combat::point_surface(host, w, &t);
        Some((t.fraction, t.normal, w.entity_num(&t), surface))
    });
    // A submodel no entity links names the world.
    let entity = |n| {
        (n < vcod_common::net::protocol::ENTITYNUM_WORLD)
            .then(|| host.ents.handle(n))
            .flatten()
    };
    let brush = brush.map(|(f, n, num, sf)| (f, n, entity(num), sf));
    let best = brush.map_or(limit, |b| b.0);
    super::builtins::combat::script_model_hit(host, cx, (start, end), mask, ignore, best)
        .and_then(|(f, n, id, sf)| Some((f, n, id?, sf)))
        .or_else(|| brush.and_then(|(f, n, id, sf)| Some((f, n, id?, sf))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Slot 0's crosshair `aside` units beside the other's chest, whose view
    /// turns meanwhile: the flag, the controls the looks eased, and whether the
    /// last look posed bones.
    fn look(
        readers: u64,
        aside: f32,
    ) -> Option<(bool, vcod_common::playerpose::Controllers, bool)> {
        let mut f = crate::game::cod2_fight::fight()?;
        f.face_off();
        f.level.readers = readers;
        let at = |s: usize| f.level.players[s].as_ref().unwrap().ps.origin;
        f.aim[0][1] += (aside / at(0).distance(at(1))).atan().to_degrees();
        f.aim[1] = [-30.0, f.aim[1][1] + 40.0];
        f.frames(6);
        let flags = f.level.players[0].as_ref().unwrap().ps.pm_flags;
        let b = &f.level.combat.bodies[1];
        let built = b.built.as_ref().unwrap();
        assert_eq!(built.stamp, f.level.combat.stamp);
        let posed = built.pose.is_some();
        Some((flags & 0x20_0000 != 0, *b.body.controls(), posed))
    }

    #[test]
    fn a_bots_crosshair_eases_the_body_it_meets_and_poses_nothing() {
        let (Some(client), Some(bot)) = (look(u64::MAX, 0.0), look(0, 0.0)) else {
            return;
        };
        assert_eq!((client.0, client.2), (true, true));
        assert_eq!((bot.0, bot.2), (true, false));
        assert_eq!(client.1, bot.1);
        // Inside the actor box, outside the bounds.
        assert!(!look(0, 30.0).unwrap().0);

        let mut f = crate::game::cod2_fight::fight().unwrap();
        f.level.readers = 1 << 1;
        assert!(!f.level.has_reader(0));
        assert!(f.level.has_reader(1));
        f.level.players[1].as_mut().unwrap().follow = Some(crate::game::cod2_cmds::FollowView {
            target: 0,
            team: 0,
            forced: false,
        });
        assert!(f.level.has_reader(0));
    }

    #[test]
    fn the_hitloc_table_parses_its_info_string() {
        let t =
            parse_hitloc_table("LOCDMGTABLE\\head\\2.5\\torso_upper\\1\\left_foot\\0.5").unwrap();
        assert_eq!(t[2], 2.5);
        assert_eq!(t[4], 1.0);
        assert_eq!(t[17], 0.5);
        assert_eq!(t[0], 1.0);
        assert!(parse_hitloc_table("nope").is_none());
    }
}
