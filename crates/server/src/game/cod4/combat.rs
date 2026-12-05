//! CoD4 1.7's shots, damage and deaths on a [`Cod4Level`]
//! (docs/research/cod4-combat.md): `ClientEvents`' fire arm
//! (`FireWeapon` at the client's lag time under `g_antilag`), `Bullet_Fire`'s
//! spread and trace through the clip map and the players' posed hit boxes
//! (`XBoneInfo` bounds by `partClassification`, posed off the player
//! animtree through `vcod_cod2::player`'s body), `G_DamageClient`'s weapon
//! location multipliers into `CodeCallback_PlayerDamage`, and the
//! playerstate half of `finishPlayerDamage` and `player_die`
//! ([`Damage4`], queued by `builtins::cod4_combat` and applied when the
//! callback returns), `P_DamageFeedback` at the end frame, and the weapons
//! `dropItem` puts in the world
//! ([`Item4`]).
//!
//! `cod4_combat_ab` compares the result with the kill capture.

use crate::game::combat::Parties;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use glam::Vec3;
use vcod_cod2::player::{BodyFrame, Character, PlayerAnimSet, PlayerBody, PlayerRig};
use vcod_cod4::anim::BodySource;
use vcod_cod4::net::delta::{EntityState, PlayerState};
use vcod_cod4::pmove::weapon::{WEAPTYPE_GRENADE, WeaponDef, ev as wev};
use vcod_cod4::skel::worlds_of;
use vcod_common::animclock::Times;
use vcod_common::bonetrace::{PriorityMap, bone_trace_worlds_cod4};
use vcod_common::playerpose::{Cod4Arith, Controllers};
use vcod_gsc::{EntId, Value};

use super::level::{Cod4Level, PsExt, ps};
use crate::follow::SessionState;

/// `bulletPriorityMap` and `riflePriorityMap`, one byte per hit
/// location: 1.7's `.data` at 0x826ce60 and 0x826ce73, picked by
/// `rifleBullet` in `Bullet_Trace` (0x8089f3f, 0x8089f4c); the melee
/// traces pass the first (0x80a240f, 0x80a2598). VERIFIED (the bytes and
/// the loads).
pub const BULLET_PRIORITY: PriorityMap = [1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 0];
pub const RIFLE_PRIORITY: PriorityMap = [1, 9, 9, 9, 8, 7, 6, 6, 6, 6, 5, 5, 4, 4, 4, 4, 3, 3, 0];

/// The box round a body's origin a trace must meet before the body is
/// posed and its hit boxes walked: 1.7's `.data` 0x826e41c..0x826e430,
/// read by both entity clips (0x817d82b, 0x817ded1; cod4-combat.md 3).
pub const HIT_BROAD_MINS: Vec3 = Vec3::new(-64.0, -64.0, -32.0);
pub const HIT_BROAD_MAXS: Vec3 = Vec3::new(64.0, 64.0, 72.0);

pub use crate::game::combat::HITLOC_NAMES;

/// `weapType` 2 (a projectile) and `weapClass` 5 (a grenade): the grenade
/// launcher's pair (`gl_m16_mp`, VERIFIED off `common_mp.ff`).
pub const WEAPTYPE_PROJECTILE: i32 = 2;
pub const WEAPCLASS_GRENADE: i32 = 5;
/// `player_meleeRange`, `..Width`, `..Height`: 1.7's 64, 10, 10
/// (`tools/re/cod4_dvars.py`, VERIFIED).
const MELEE_RANGE: f32 = 64.0;
const MELEE_WIDTH: f32 = 10.0;
const MELEE_HEIGHT: f32 = 10.0;
/// Where the melee's rays end, in `player_meleeWidth` right and
/// `..Height` up: the centre, then the corners, upper right first. 1.7's
/// rodata at 0x82173e0, read by the rays (0x80a24c0) and the edges
/// (0x80a26ab). VERIFIED (the floats and the loads).
const MELEE_OFFSETS: [[f32; 2]; 5] = [
    [0.0, 0.0],
    [1.0, 1.0],
    [-1.0, 1.0],
    [1.0, -1.0],
    [-1.0, -1.0],
];
/// Where the melee's rays end, by [`MELEE_OFFSETS`]: the eye plus range
/// along forward, width times x along right and height times y along up,
/// kept on the stack until each component's store (`cod4_lnxded`
/// 0x80a24a3..0x80a2503).
fn melee_ends(eye: Vec3, [forward, right, up]: [Vec3; 3]) -> [Vec3; 5] {
    let d = |v: Vec3| v.as_dvec3();
    let reach = d(forward) * f64::from(MELEE_RANGE) + d(eye);
    MELEE_OFFSETS.map(|[x, y]| {
        let w = f64::from(MELEE_WIDTH) * f64::from(x);
        let h = f64::from(MELEE_HEIGHT) * f64::from(y);
        (reach + d(right) * w + d(up) * h).as_vec3()
    })
}

/// A surface flag the melee's traces swing on through (tested at
/// 0x80a247b and 0x80a25fc).
const SURF_MELEE_PASS: u32 = 0x10;
/// The melee's mask (0x2806891, pushed at 0x80a2417 and 0x80a25a0).
const MASK_MELEE: u32 = 0x280_6891;

/// `EV_ITEM_PICKUP` (cod4-netfields.md 9), what retail sends for the touch
/// of a dropped weapon already held (cod4-combat.md 6).
pub(super) const EV_ITEM_PICKUP: u32 = vcod_cod4::pmove::weapon::ev::ITEM_PICKUP;

pub use vcod_cod4::collision::MASK_SHOT;
/// `iDFlags` 4.
pub const DFLAG_NO_KNOCKBACK: i32 = 4;
/// `Bullet_Fire`'s range for everything but a spread weapon.
pub(super) const BULLET_RANGE: f32 = vcod_cod4::bullet::BULLET_RANGE;
/// The archive of positions the antilag reads: one second of frames, past
/// the 400 ms a rewind reaches ([`Cod4Level::rewound`]).
const ANTILAG_HISTORY_MS: i32 = 1000;

/// The temp entity events this module raises, 1.7's numbers (VERIFIED off
/// the name table, cod4-netfields.md 9).
pub mod ev {
    pub const BULLET_HIT: i32 = 41;
    pub const BULLET_HIT_CLIENT_SMALL: i32 = 42;
    pub const MELEE_HIT: i32 = 35;
    pub const MELEE_MISS: i32 = 36;
    pub const MELEE_BLOOD: u32 = vcod_cod4::pmove::weapon::ev::MELEE_BLOOD;
    pub const OBITUARY: i32 = 66;
}

/// One `finishPlayerDamage`'s playerstate half, applied by the level on its
/// victim ([`Cod4Level::apply_damage_ops`]) as soon as the gsc call that
/// queued it returns: retail writes it inside the call (cod4-combat.md 4).
#[derive(Clone, Debug)]
pub struct Damage4 {
    pub slot: usize,
    pub damage: i32,
    pub dflags: i32,
    /// The normalized direction; `None` when the script passed none.
    pub dir: Option<[f32; 3]>,
    pub fatal: bool,
    /// The attacker's client slot, for the dead view.
    pub attacker: Option<usize>,
    /// A kill's death anim (`BG_AnimScriptEvent(ps, ANIM_ET_DEATH, 0, 1)`).
    pub death: Option<vcod_cod4::pmove::anim::EventAnim>,
    /// A kill's `STAT_DEAD_YAW` toward its killer (`dead_yaw` in
    /// `builtins::cod4_combat`); `None` keeps the body's own view yaw.
    pub dead_yaw: Option<i32>,
}

/// A live grenade `player_die` drops (the death grenade drop, `cod4_lnxded`
/// 0x80b1af7 and 0x80b1e17): the held one with its time left, or
/// Martyrdom's `perk_grenadeDeath` on its fuse, from 40 over the body at
/// a `G_crandom` velocity times 160, spinning. The level fires it
/// ([`Cod4Level::apply_damage_ops`]).
#[derive(Clone, Copy, Debug)]
pub struct DeathGrenade4 {
    pub slot: usize,
    pub weapon: u32,
    pub spot: Vec3,
    pub velocity: Vec3,
    pub time: i32,
}

/// An item's `clientNum` once nobody owns it.
pub const ITEM_NO_OWNER: u32 = 64;

/// A weapon in the world (`LaunchItem`): its entity, the weapon number and
/// camo, the owner's slot, and its `pos`, origin, angles and ground as
/// `G_RunItem` moves them (`game::cod4::item`, cod4-combat.md 6.1).
#[derive(Clone, Debug)]
pub struct Item4 {
    pub id: EntId,
    pub weapon: u32,
    /// The dropper's `weaponmodels[weapon]`, the `gunModel[]` slot a taker
    /// gets and the `worldModel[]` slot drawn (cod4-client-view.md 4.7).
    pub model: u8,
    pub owner: u32,
    /// When the drop's think hands it to anyone: `owner` becomes 64
    /// (`cod4_lnxded` 0x8090050), 1000 ms past the drop (cod4-combat.md 6).
    pub clear_owner_at: i32,
    /// `pos.trType`: `TR_GRAVITY` (5) from the launch, `TR_LINEAR_STOP`
    /// (3) for 50 ms after a hit, `TR_STATIONARY` (0) at rest.
    pub tr_type: u32,
    /// `pos.trTime` and `trDuration`.
    pub start_ms: i32,
    pub duration_ms: i32,
    /// `pos.trBase` and `trDelta`.
    pub base: Vec3,
    pub delta: Vec3,
    /// `r.currentOrigin`.
    pub origin: Vec3,
    /// `apos.trBase`, `r.currentAngles`.
    pub angles: Vec3,
    /// `groundEntityNum`: 0 from `G_Spawn` until the rest.
    pub ground: u32,
    /// `itemWeaponSetAmmo`'s clip and stock: what a taker gets.
    pub clip: i32,
    pub stock: i32,
    /// The item's second ammo slot (+0x1c0..0x1c8).
    pub alt: AltAmmo,
}

/// An item's second ammo slot: the alt mode `Drop_Weapon` fills off the
/// dropper, `itemWeaponSetAmmo`'s alt index 1, what `Touch_Item` hands the
/// taker for the alt (cod4-gsc.md 9.1.2). Weapon 0 for none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AltAmmo {
    pub weapon: u32,
    pub clip: i32,
    pub stock: i32,
}

impl Item4 {
    /// At rest where it fell (`TR_STATIONARY`).
    pub fn resting(&self) -> bool {
        self.tr_type == super::missile::TR_STATIONARY
    }
}

/// A playing body's hit boxes as one frame posed them: its entity, the
/// rig, the pose and the model's place (origin and view yaw).
#[derive(Clone)]
pub struct PosedBody4 {
    pub entity: u32,
    pub origin: Vec3,
    pub rig: Arc<PlayerRig>,
    /// The pose, taken on its first read ([`Self::pose`]) from `job`.
    pose: std::cell::OnceCell<Rc<Pose4>>,
    job: Option<Rc<PoseJob>>,
    pub placed: glam::Mat4,
    /// The yaw the body is placed at (`r.currentAngles`).
    pub yaw: f32,
    /// The controls the pose took, which its skeleton sets as 1.7's
    /// controller does ([`skel_worlds`]).
    pub controls: Controllers,
    /// The controls the next frame's first pose eases them to, what a
    /// script's tag read takes when nothing posed the body that frame yet.
    pub eased_controls: Controllers,
    /// The level time a trace or a tag read last built the skeleton at.
    pub built_at: Option<i32>,
}

/// What a body's end-frame pose reads: [`pose4`]'s inputs as the end
/// frame left them, so a pose taken later is the one it would have taken.
struct PoseJob {
    next: PlayerBody,
    f: BodyFrame,
    now: i32,
    set: Arc<PlayerAnimSet>,
    src: Arc<BodySource>,
}

impl PosedBody4 {
    /// The pose: the end frame's, taken on the first read, or the one a
    /// trace built this frame ([`Self::set_pose`]).
    pub fn pose(&self) -> &Pose4 {
        self.pose.get_or_init(|| {
            let j = self
                .job
                .as_ref()
                .expect("a posed body without a pose has its job");
            Rc::new(pose4(&j.next, &self.rig, &j.set, &j.src, &j.f, j.now))
        })
    }

    fn set_pose(&mut self, pose: Rc<Pose4>) {
        self.pose = pose.into();
        self.job = None;
    }

    /// `G_LocationalTrace`'s body test: `start..end` against the posed
    /// hit boxes under `priority`, nearer than `limit`; the hit and the
    /// struck face's normal in the world.
    pub fn trace(
        &self,
        start: Vec3,
        end: Vec3,
        priority: &PriorityMap,
        limit: f32,
    ) -> Option<(vcod_common::bonetrace::BoneHit, Vec3)> {
        let lo = self.origin + HIT_BROAD_MINS;
        let hi = self.origin + HIT_BROAD_MAXS;
        if !segment_meets_box(start, end, lo, hi, limit) {
            return None;
        }
        let skel = &self.rig.skeleton;
        let h = trace_pose(
            skel,
            self.pose(),
            Some(&self.controls),
            &self.placed,
            start,
            end,
            priority,
            limit,
        )?;
        Some((h, entity_normal(self.yaw, h.normal)))
    }
}

/// Where a body at `origin` turned `yaw` stands: its model's frame.
fn placed_at(origin: Vec3, yaw: f32) -> glam::Mat4 {
    BodyFrame {
        origin,
        angles: [0.0, yaw, 0.0],
        ..Default::default()
    }
    .transform()
}

/// `start..end` against the hit boxes of `skel` under `pose` and
/// `controls`, placed by `placed`, nearer than `limit`: the hit, its
/// struck face's normal in the model's frame.
#[allow(clippy::too_many_arguments)]
fn trace_pose(
    skel: &vcod_common::skeleton::Skeleton,
    pose: &Pose4,
    controls: Option<&Controllers>,
    placed: &glam::Mat4,
    start: Vec3,
    end: Vec3,
    priority: &PriorityMap,
    limit: f32,
) -> Option<vcod_common::bonetrace::BoneHit> {
    let inv = placed.inverse();
    let (ls, le) = (inv.transform_point3(start), inv.transform_point3(end));
    let mats = skel_mats(skel, pose, controls);
    let worlds = worlds_of(&mats);
    let mut h = bone_trace_worlds_cod4(skel, &worlds, ls, le, priority, limit)?;
    h.normal = struck_normal(&mats, &worlds, &h);
    Some(h)
}

/// A live body posed for this frame ([`Cod4Level::posed`]).
struct Posed4 {
    rig: Arc<PlayerRig>,
    pose: Rc<Pose4>,
    controls: Controllers,
    yaw: f32,
    /// The pose stepped the controls a frame: the frame's first.
    built: bool,
}

/// Everything [`pose4`] reads that moves within a frame: the time, the
/// rig, the body's frame and its controls, the floats by their bits. The
/// body's clips move only in its end frame, which drops its kept pose.
struct PoseKey {
    now: i32,
    rig: Arc<PlayerRig>,
    frame: [u32; 15],
    controls: [u32; 24],
}

impl PoseKey {
    fn new(now: i32, rig: &Arc<PlayerRig>, f: &BodyFrame, c: &Controllers) -> PoseKey {
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        let mut frame = [0; 15];
        let words = [
            bits(&f.origin.to_array()),
            bits(&f.angles),
            vec![f.legs_anim as u32, f.torso_anim as u32, f.eflags as u32],
            bits(&[
                f.movement_dir,
                f.lean,
                f.torso_height,
                f.torso_pitch,
                f.waist_pitch,
            ]),
            vec![f.client_num as u32],
        ]
        .concat();
        frame.copy_from_slice(&words);
        let mut controls = [0; 24];
        let words = [
            c.origin_trans.to_array(),
            c.origin,
            c.pelvis,
            c.back_low,
            c.back_mid,
            c.back_up,
            c.neck,
            c.head,
        ]
        .concat();
        controls.copy_from_slice(&bits(&words));
        PoseKey {
            now,
            rig: rig.clone(),
            frame,
            controls,
        }
    }
}

impl PartialEq for PoseKey {
    fn eq(&self, o: &PoseKey) -> bool {
        self.now == o.now
            && Arc::ptr_eq(&self.rig, &o.rig)
            && self.frame == o.frame
            && self.controls == o.controls
    }
}

/// A body's pose for the server's traces and tags: the shared sampler's
/// locals, and over them the locals 1.7's own sampler left on every bone
/// its clips reach (`vcod_cod4::xanimcalc`, cod4-player-anims.md 11).
pub struct Pose4 {
    pub buf: vcod_common::skeleton::PoseBuffer,
    pub sampled: Vec<Option<vcod_cod4::skel::AnimMat>>,
}

/// `b`'s pose at `now` ([`Pose4`]).
fn pose4(
    b: &PlayerBody,
    rig: &PlayerRig,
    set: &PlayerAnimSet,
    src: &BodySource,
    f: &BodyFrame,
    now: i32,
) -> Pose4 {
    let buf = b.pose_in(rig, set, src, f, now, true, None);
    let sampled = sample4(b, rig, set, src, f, now).unwrap_or_default();
    Pose4 { buf, sampled }
}

/// `DObjCalcAnim` over `b`'s tree at its node times
/// (`vcod_cod4::xanimcalc::player_locals`) in `cod4_lnxded`'s arithmetic.
/// `None` for a clip the zones lack.
fn sample4(
    b: &PlayerBody,
    rig: &PlayerRig,
    set: &PlayerAnimSet,
    src: &BodySource,
    f: &BodyFrame,
    now: i32,
) -> Option<Vec<Option<vcod_cod4::skel::AnimMat>>> {
    let channels = b.leaves(set, src, f, now, true)?;
    let models: Vec<&str> = rig.models.iter().map(|(m, _)| m.as_str()).collect();
    vcod_cod4::xanimcalc::player_locals(src, &rig.skeleton, &models, &channels, Cod4Arith::Server)
}

/// A posed body's bones as 1.7's `DObjCalcSkel` composes the locals the
/// pose left (`vcod_cod4::skel::calc_posed`, cod4-gsc.md 3.2, "The
/// skeleton"): each bone's place and turn in the body's frame. Its matrices
/// place the dying body's `tag_weapon_right` word for word where the
/// quaternions' composition (`PoseBuffer::bone_worlds`) landed a few
/// millionths off (cod4-combat.md 6.1).
pub(crate) fn skel_worlds(
    skel: &vcod_common::skeleton::Skeleton,
    pose: &Pose4,
    controls: Option<&Controllers>,
) -> Vec<(glam::Vec3, glam::Quat)> {
    worlds_of(&skel_mats(skel, pose, controls))
}

/// The `DObjAnimMat`s [`skel_worlds`] reads: `DObjCalcSkel`'s bones, the
/// controls' bones set as 1.7's controller sets them, in `cod4_lnxded`'s
/// arithmetic (`vcod_cod4::skel::player_mats_sampled`).
pub(crate) fn skel_mats(
    skel: &vcod_common::skeleton::Skeleton,
    pose: &Pose4,
    controls: Option<&Controllers>,
) -> Vec<vcod_cod4::skel::AnimMat> {
    vcod_cod4::skel::player_mats_sampled(
        skel,
        &pose.buf,
        &pose.sampled,
        controls,
        Cod4Arith::Server,
    )
}

/// The struck face's normal in the body's frame as `DObjTraceline` gives
/// it (0x81ad4e6..0x81ad615): the face's axis row of the bone's weighted
/// matrix ([`vcod_cod4::skel::AnimMat::trace_axis`]), signed.
fn struck_normal(
    mats: &[vcod_cod4::skel::AnimMat],
    worlds: &[(glam::Vec3, glam::Quat)],
    h: &vcod_common::bonetrace::BoneHit,
) -> Vec3 {
    let (Some(m), Some((_, turn))) = (mats.get(h.bone), worlds.get(h.bone)) else {
        return h.normal;
    };
    let local = turn.inverse() * h.normal;
    let k = (0..3)
        .max_by(|&a, &b| local[a].abs().total_cmp(&local[b].abs()))
        .unwrap_or(0);
    Vec3::from(m.trace_axis()[k]) * local[k].signum()
}

/// A body-frame normal in the world (`cod4_lnxded` 0x817e01b..0x817e075):
/// summed over `AnglesToAxis` of the body's yaw (0x818e910) on the stack,
/// one store a component.
pub(super) fn entity_normal(yaw: f32, n: Vec3) -> Vec3 {
    entity_normal_at(Vec3::new(0.0, yaw, 0.0), n)
}

/// [`entity_normal`] for an entity at `angles`, a corpse's on its ground
/// among them.
fn entity_normal_at(angles: Vec3, n: Vec3) -> Vec3 {
    let axis = vcod_common::x87::angles_to_axis(angles);
    let at = |c: usize| {
        (f64::from(n.x) * f64::from(axis[0][c])
            + f64::from(n.y) * f64::from(axis[1][c])
            + f64::from(n.z) * f64::from(axis[2][c])) as f32
    };
    Vec3::new(at(0), at(1), at(2))
}

/// `f` with the view and lean the controllers read off the body's
/// `clientInfo_t`: the last end frame's, once there was one.
fn controller_frame(f: &BodyFrame, end_frame: Option<([f32; 3], f32)>) -> BodyFrame {
    let mut c = *f;
    if let Some((angles, lean)) = end_frame {
        (c.angles, c.lean) = (angles, lean);
    }
    c
}

/// The newest [`Tail::CAP`] entries of a level-long log, numbered from the
/// level's first so a reader keeps its place by count.
pub struct Tail<T> {
    items: VecDeque<T>,
    dropped: usize,
}

impl<T> Default for Tail<T> {
    fn default() -> Self {
        Tail {
            items: VecDeque::new(),
            dropped: 0,
        }
    }
}

impl<T> Tail<T> {
    pub const CAP: usize = 4096;

    pub fn push(&mut self, v: T) {
        if self.items.len() == Self::CAP {
            self.items.pop_front();
            self.dropped += 1;
        }
        self.items.push_back(v);
    }

    /// How many were ever pushed.
    pub fn total(&self) -> usize {
        self.dropped + self.items.len()
    }

    /// The entries numbered `from` on that are still kept.
    pub fn since(&self, from: usize) -> impl Iterator<Item = &T> {
        self.items.iter().skip(from.saturating_sub(self.dropped))
    }
}

/// What the level keeps for the shots: the body poses, the hit poses' rigs,
/// the weapon defs pmove reads and the antilag's positions.
#[derive(Default)]
pub struct Combat4 {
    pub src: Option<Arc<BodySource>>,
    anims: Option<Option<Arc<PlayerAnimSet>>>,
    rigs: HashMap<Character, Option<Arc<PlayerRig>>>,
    bodies: Vec<PlayerBody>,
    /// Each body queue corpse's anims by entity number ([`CorpseBody4`]).
    corpses: HashMap<u32, CorpseBody4>,
    /// Each body's last pose and what it read ([`Cod4Level::posed`]): the
    /// rounds of one frame meet a body many times at one pose.
    poses: Vec<Option<(PoseKey, Rc<Pose4>)>>,
    /// The level time each body's controls last eased: 1.7 runs the
    /// controller only when the frame's skeleton is not yet built
    /// (0x80ca75b, 0x80ca9c7), so once a frame however many traces meet it.
    eased: Vec<Option<i32>>,
    /// Each body's view angles and `leanf` as the last `ClientEndFrame`
    /// copied them into its `clientInfo_t` (`cod4_lnxded` 0x80a6ed0..
    /// 0x80a6f00), which the controllers read (0x804cfcb, 0x804d031)
    /// rather than the playerstate a cmd since moved (cod4-combat.md 3.3).
    end_frame: Vec<Option<([f32; 3], f32)>>,
    /// The level's weapon defs by number, as pmove reads them.
    pub defs: Vec<WeaponDef>,
    /// Each frame's live origins (`SV_GetClientPositionAtTime`'s archive),
    /// newest first.
    history: VecDeque<(i32, Vec<Option<Vec3>>)>,
    /// `client->damage_blood` and `damage_from`, by slot, until the end
    /// frame's feedback takes them.
    blood: Vec<(i32, Option<[f32; 3]>)>,
    /// The direction of the blow behind each slot's last `damageEvent`
    /// step, for the bots: a real one can pack as the bytes' 255 none
    /// (cod4-combat.md 4).
    hit_dir: Vec<Option<[f32; 3]>>,
    /// `client->currentAimSpreadScale`: the end frame's spread over 255.
    aim_spread: Vec<f32>,
    /// The aim block's state by slot (`vcod_cod4::pmove::aim`), zeroed at
    /// each spawn.
    pub(super) aim: Vec<vcod_cod4::pmove::aim::AimState>,
    /// The gun pitch and yaw by slot: what the last cmd's aim block left,
    /// the angles a round leaves along (cod4-combat.md 3.2).
    pub(super) gun_angles: Vec<[f32; 2]>,
    /// The bullet and melee hits scored, `(attacker, victim, hit
    /// location)`: the bots' hit feed and the tests.
    pub hits: Tail<(usize, usize, u8)>,
    /// The bullet rounds fired, a gunner's turret rounds too, `(shooter,
    /// game time, start, the aim's end, where the spread put it)`, for the
    /// tests.
    pub shots: Tail<(usize, i32, Vec3, Vec3, Vec3)>,
    /// The players a blast's splash reached, `(victim, damage)` as the
    /// engine hands it to the scripts, for the tests.
    pub splashes: Tail<(usize, i32)>,
    /// `info/bullet_penetration_mp`, read at the level's first shot
    /// (`None` inside when the zones carry none).
    pub(super) penetration: Option<Option<Rc<super::bullet::PenTable>>>,
}

/// A corpse's own anims (`corpseInfo`): the client's body as
/// `clonePlayer`'s copy took it (0x80ad0c0..0x80ad0f6, 0x4cc bytes of
/// its `clientInfo_t`), which `G_RunCorpseAnimate` steps each frame
/// (0x80ba1c3, 0x80ba1e5), and the client's character for its models;
/// `born_ms` tells a reused body queue slot's new corpse from the old.
/// Its handler row names no controller (`.data` 0x826d104), so its
/// skeleton is the anims alone (cod4-combat.md 5.3).
#[derive(Clone)]
struct CorpseBody4 {
    born_ms: i32,
    character: Character,
    body: PlayerBody,
    /// Whether its anim update has run: its DObj's birth.
    animated: bool,
}

/// A body under 1.7's angle updater and controllers (cod4-player-anims.md
/// 8) at the lean dvars' defaults, its arithmetic `cod4_lnxded`'s; a bare
/// [`PlayerBody`] runs CoD2's.
fn cod4_body() -> PlayerBody {
    let mut b = PlayerBody::default();
    b.cod4_lean = Some(vcod_common::playerpose::LeanDvars::default());
    b.cod4_arith = vcod_common::playerpose::Cod4Arith::Server;
    b
}

impl Combat4 {
    /// `ClientSpawn`'s memset of the whole client (`cod4_lnxded` 0x80a7cc9,
    /// 0x3184 bytes) drops the blood and the blow not yet fed back, so a
    /// killing blow steps no `damageEvent` on the next life.
    pub(super) fn clear_blood(&mut self, slot: usize) {
        self.blood[slot] = (0, None);
        self.hit_dir[slot] = None;
    }

    pub fn new(src: Option<Arc<BodySource>>, slots: usize) -> Combat4 {
        Combat4 {
            src,
            bodies: vec![cod4_body(); slots],
            eased: vec![None; slots],
            poses: (0..slots).map(|_| None).collect(),
            end_frame: vec![None; slots],
            blood: vec![(0, None); slots],
            hit_dir: vec![None; slots],
            aim_spread: vec![0.0; slots],
            aim: vec![Default::default(); slots],
            gun_angles: vec![[0.0; 2]; slots],
            ..Default::default()
        }
    }

    /// The player anims once loaded (`anims`).
    pub fn anim_set(&self) -> Option<&PlayerAnimSet> {
        self.anims.as_ref()?.as_deref()
    }

    pub(super) fn anims(&mut self) -> Option<&PlayerAnimSet> {
        let src = self.src.clone()?;
        self.anims
            .get_or_insert_with(|| {
                PlayerAnimSet::load(&*src)
                    .inspect_err(|e| log::warn!("cod4 hit poses: {e:#}"))
                    .ok()
                    .map(Arc::new)
            })
            .as_deref()
    }

    fn rig(&mut self, c: &Character) -> Option<Arc<PlayerRig>> {
        let src = self.src.clone()?;
        self.rigs
            .entry(c.clone())
            .or_insert_with(|| {
                PlayerRig::assemble(&*src, c)
                    .inspect_err(|e| log::warn!("cod4 hit pose {}: {e:#}", c.body))
                    .ok()
                    .map(Arc::new)
            })
            .clone()
    }
}

pub(super) use vcod_cod4::bullet::random_dir;
use vcod_cod4::bullet::{bullet_end, shots_and_range, spread_amount, spread_for_weapon};

/// `G_GetPlayerViewOrigin` (`cod4_lnxded` 0x80a7778) for a body off a
/// turret: `BG_GetPlayerViewOrigin` at `time` (`level.time` on retail),
/// the eye with its walk bob and lean (cod4-combat.md 3.2).
pub fn view_origin(ps: &vcod_cod4::pmove::PlayerState, time: i32) -> Vec3 {
    vcod_cod4::pmove::aim::view_origin(ps, time)
}

/// The melee's contact, the point it was met at and the entity met past
/// the world and the bodies, if any, with `G_Damage`'s model, tag and part
/// names.
type MeleeContact = (Contact, Vec3, Option<(u32, [String; 3])>);

/// A trace's contact.
#[derive(Clone, Copy, Debug)]
pub(super) struct Contact {
    pub(super) fraction: f32,
    pub(super) client: Option<usize>,
    pub(super) hit_location: u8,
    pub(super) surface_flags: u32,
    pub(super) startsolid: bool,
}

pub(super) use crate::game::combat::segment_meets_box;

impl Cod4Level {
    /// The level's weapon table as pmove reads it, rebuilt when a weapon
    /// registered since the last call.
    pub(super) fn sync_defs(&mut self) {
        let table = &self.rt.host.cod4().table;
        if self.combat.defs.len() == table.defs.len() {
            return;
        }
        let files = &self.rt.host.cod4().weapon_files;
        self.combat.defs = table
            .defs
            .iter()
            .enumerate()
            .map(|(i, d)| {
                if i == 0 {
                    return WeaponDef::default();
                }
                let mut w = files
                    .get(&d.name)
                    .and_then(|f| f.pm.clone())
                    .unwrap_or_default();
                w.ammo_index = d.ammo_slot;
                w.clip_index = d.clip_slot;
                w.alt_weapon = d.alt as u32;
                w
            })
            .collect();
    }

    /// `ClientEvents` for the events `slot`'s cmd raised
    /// (`old_seq..ps.eventSequence`): a fire event shoots at the cmd's
    /// time under `g_antilag`, else at `level.time`.
    pub(super) fn client_events(&mut self, slot: usize, old_seq: i32, cmd_time: i32) {
        let Some(p) = self.players[slot].as_ref() else {
            return;
        };
        let ps = &p.ps;
        let seq = ps.word(ps!("eventSequence")) as i32;
        let events: Vec<(u32, u32)> = (old_seq.max(seq - 4)..seq)
            .map(|k| {
                (
                    ps.word(ps!(4 "events")[(k & 3) as usize]),
                    ps.word(ps!(4 "eventParms")[(k & 3) as usize]),
                )
            })
            .collect();
        let antilag = self.rt.host.cvars.get("g_antilag") != "0";
        let t = if antilag { cmd_time } else { self.level_time() };
        for (e, parm) in events {
            if matches!(e, wev::FIRE_WEAPON | wev::FIRE_WEAPON_LASTSHOT) {
                // `BG_WeaponFireRecoil` (0x80609fc) off the fire event's
                // callback (0x80a47b4): the view's two kicks (the client's
                // own, only drawn) and the gun's two into the spring the
                // next cmd's aim block reads.
                let Some(p) = self.players[slot].as_ref() else {
                    return;
                };
                let ps = vcod_cod4::pmove::PlayerState::from_wire(&p.ps);
                let keys = self
                    .combat
                    .defs
                    .get(vcod_cod4::pmove::aim::view_weapon(&ps) as usize)
                    .map(|d| d.aim.clone())
                    .unwrap_or_default();
                let c4 = self.rt.host.cod4_mut();
                self.combat.aim[slot].fire_recoil(&ps, &keys, || {
                    f64::from(c4.rand()) * f64::from(f32::from_bits(0x3000_0000))
                });
            }
            match e {
                wev::FIRE_WEAPON | wev::FIRE_WEAPON_LASTSHOT => self.fire_weapon(slot, t),
                wev::FIRE_MELEE => self.fire_melee(slot, t),
                wev::USE_OFFHAND => self.use_offhand(slot),
                wev::PREP_OFFHAND | wev::PULLBACK_WEAPON => self.grenade_pullback(slot, parm),
                wev::RELOAD_START_NOTIFY => self.notify_player(slot, "reload_start"),
                wev::RELOAD_ADDAMMO => self.notify_player(slot, "reload"),
                wev::GRENADE_SUICIDE => self.grenade_suicide(slot, parm),
                wev::SWITCH_OFFHAND => self.attempt_live_grenade_pickup(slot, parm),
                e if (LANDING_PAIN_FIRST..=LANDING_PAIN_LAST).contains(&e) => {
                    self.fall_damage(slot, parm);
                }
                _ => {}
            }
        }
    }

    /// `ClientEvents`' landing arm (`cod4_lnxded` 0x80a5841..0x80a58d9,
    /// cod4-combat.md 16): `G_Damage` on the body with no inflictor,
    /// attacker, direction or point, `MOD_FALLING`, by [`fall_damage`].
    /// `G_DamageClient` (0x80b14f8) turns the weapon -1 with neither
    /// party into weapon 0, whose `mp_lochit_dmgtable` multiplier at hit
    /// location 0 is 1.
    fn fall_damage(&mut self, slot: usize, parm: u32) {
        let Some(p) = self.players[slot].as_ref() else {
            return;
        };
        let Some(damage) = fall_damage(parm as i32, p.ps.stats[2]) else {
            return;
        };
        let session = self.rt.client_session(slot).map(|s| s.state);
        if damage <= 0
            || session != Some(SessionState::Playing)
            || !self.rt.client_vitals(slot).takedamage
        {
            return;
        }
        self.rt.host.cod4_mut().callback.time_offset = 0;
        self.rt.deliver_fall(slot, damage);
        self.apply_damage_ops();
    }

    /// `FireWeapon` for a bullet weapon: the spread between the
    /// weapon's two ends by the end frame's aim spread, then `Bullet_Fire`:
    /// the bodies rewound to `game_time`, one round (a spread weapon its
    /// `shotCount`) from the eye along the view, its end off the disc
    /// `Bullet_RandomDir` draws from `game_time`.
    fn fire_weapon(&mut self, slot: usize, game_time: i32) {
        let Some(p) = self.players[slot].as_ref() else {
            return;
        };
        let ps = vcod_cod4::pmove::PlayerState::from_wire(&p.ps);
        // `FireWeapon` (0x80a3030) notifies `weapon_fired` first, every
        // weapon type, unless the body is on a turret (`eFlags` 0x300 and
        // the entity's byte at +0x16c, 0x80a3045..0x80a3074).
        if ps.e_flags & 0x300 == 0 {
            self.notify_player(slot, "weapon_fired");
        }
        let Some(d) = self.combat.defs.get(ps.weapon as usize).cloned() else {
            return;
        };
        if ps.weapon == 0 {
            return;
        }
        match (d.weap_type, d.weap_class) {
            (0, _) => {}
            (WEAPTYPE_GRENADE, _) => return self.throw_grenade(slot, ps.weapon, &d),
            (WEAPTYPE_PROJECTILE, WEAPCLASS_GRENADE) => {
                return self.launch_grenade(slot, ps.weapon, &d);
            }
            (WEAPTYPE_PROJECTILE, _) => {}
            _ => return,
        }
        let scale = self.combat.aim_spread[slot];
        let spread = spread_amount(
            &d,
            spread_for_weapon(&ps, &d),
            scale,
            ps.weapon_pos_frac == 1.0,
        );
        if d.weap_type == WEAPTYPE_PROJECTILE {
            return self.fire_rocket(slot, ps.weapon, &d, spread);
        }
        let axis = self.muzzle_axis(slot, &ps);
        let start = view_origin(&ps, self.level_time());
        let origins = self.rewound(game_time);
        self.rt.host.cod4_mut().antilag = origins.clone();
        let (shots, range) = shots_and_range(&d);
        for shot in 0..shots {
            let end = bullet_end(game_time + shot, spread, start, &axis, range);
            let aimed = start + axis[0] * range;
            self.combat.shots.push((slot, game_time, start, aimed, end));
            let dir = (end - start).normalize_or_zero();
            let priority = if d.rifle_bullet {
                &RIFLE_PRIORITY
            } else {
                &BULLET_PRIORITY
            };
            let c = self.locational_trace(start, end, slot, priority, &origins);
            // A helicopter on the way: its collision under the shot mask
            // (`SV_ClipMoveToEntity`'s model trace).
            if let Some(h) = self.heli_trace(start, end, c.fraction, None, MASK_SHOT) {
                // `Bullet_Trace`'s point (0x8089fc2..0x8089ff2).
                let hit = vcod_common::x87::lerp_stored(start, end, h.fraction);
                let damage = bullet_damage(&d, hit.distance(start));
                let mod_ = if d.rifle_bullet {
                    "MOD_RIFLE_BULLET"
                } else {
                    "MOD_PISTOL_BULLET"
                };
                let dflags = if d.armor_piercing { 2 } else { 0 };
                self.damage_heli(h.id, Some(slot), &d, damage, dflags, mod_, dir, hit);
                continue;
            }
            self.bullet_fire_round(slot, slot as u32, &d, start, end, game_time, &origins);
        }
        self.rt.host.cod4_mut().antilag.clear();
    }

    /// `CalcMuzzlePoints`' axis (inlined at 0x80a2b81 and 0x80a30a7): the
    /// gun pitch and yaw the last cmd's aim block left, over the view's roll
    /// (cod4-combat.md 3.2).
    pub(super) fn muzzle_axis(&self, slot: usize, ps: &vcod_cod4::pmove::PlayerState) -> [Vec3; 3] {
        let [pitch, yaw] = self.combat.gun_angles[slot];
        vcod_common::x87::angle_vectors_libm(Vec3::new(pitch, yaw, ps.view_angles[2]))
    }

    /// A bullet's `G_DamageClient` at the shot's time.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn damage_client(
        &mut self,
        who: Parties,
        d: &WeaponDef,
        damage: i32,
        dflags: i32,
        dir: Vec3,
        point: Vec3,
        hitloc: u8,
        game_time: i32,
    ) {
        let mod_ = if d.rifle_bullet {
            "MOD_RIFLE_BULLET"
        } else {
            "MOD_PISTOL_BULLET"
        };
        let dflags = dflags | if d.armor_piercing { 2 } else { 0 };
        self.combat.hits.push((who.attacker, who.victim, hitloc));
        let offset = self.level_time() - game_time;
        self.rt.host.cod4_mut().callback.time_offset = offset;
        self.damage_from(who, None, d, damage, dflags, mod_, dir, point, hitloc);
        self.rt.host.cod4_mut().callback = Default::default();
    }

    /// `G_DamageClient`: a playing victim that takes damage, the
    /// weapon's location multiplier (not on a melee), at least 1, into
    /// `CodeCallback_PlayerDamage`, then the playerstate half the script's
    /// `finishPlayerDamage` queued.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn damage_from(
        &mut self,
        Parties { victim, attacker }: Parties,
        inflictor: Option<EntId>,
        d: &WeaponDef,
        damage: i32,
        dflags: i32,
        mod_: &'static str,
        dir: Vec3,
        point: Vec3,
        hitloc: u8,
    ) {
        let session = self.rt.client_session(victim).map(|s| s.state);
        if damage <= 0
            || session != Some(SessionState::Playing)
            || !self.rt.client_vitals(victim).takedamage
        {
            return;
        }
        // `G_GetWeaponHitLocationMultiplier`: a bullet weapon's
        // own table; anything else (a grenade, a turret) reads
        // `info/mp_lochit_dmgtable`, 1 everywhere but the gun's 0 (VERIFIED,
        // the `common_mp` rawfile).
        let damage = if mod_ == "MOD_MELEE" {
            damage
        } else {
            let mult = if d.weap_type == 0 && d.weap_class != super::weapons::WEAPCLASS_TURRET {
                d.location_damage
                    .get(hitloc as usize)
                    .copied()
                    .unwrap_or(1.0)
            } else if hitloc == 18 {
                0.0
            } else {
                1.0
            };
            ((f64::from(mult) * f64::from(damage)) as i32).max(1)
        };
        let hit = crate::game::combat::Hit {
            victim,
            attacker: crate::game::combat::Attacker::of_slot(attacker),
            inflictor,
            damage,
            dflags,
            mod_,
            weapon: d.name.clone(),
            point: point.to_array(),
            dir: dir.normalize_or_zero().to_array(),
            hitloc: HITLOC_NAMES[(hitloc as usize).min(18)],
        };
        self.rt.deliver_hits(vec![hit]);
        self.apply_damage_ops();
    }

    /// `FireWeaponMelee` on `EV_FIRE_MELEE` (cod4-combat.md 10.4): nothing
    /// on a turret. The swing's contact ([`Self::melee_contact`]) on a
    /// body bleeds the attacker (`EV_MELEE_BLOOD`), raises `EV_MELEE_HIT`
    /// and deals `meleeDamage` plus `G_rand() % 5` as `MOD_MELEE` along
    /// the view at the shot's time; on anything else `EV_MELEE_MISS`, its
    /// `otherEntityNum` the entity met, which takes the same damage when
    /// it is open to it (a C4, a destructible car, 0x80a28b4..0x80a2956;
    /// cod4-collision.md 3.4.1.5, 3.4.1.5.2). The event's parm is the knife
    /// bit.
    pub(super) fn fire_melee(&mut self, slot: usize, game_time: i32) {
        let Some(ps) = self.pm_state(slot) else {
            return;
        };
        if ps.e_flags & vcod_cod4::pmove::ef::TURRET != 0 {
            return;
        }
        let Some(d) = self.combat.defs.get(ps.weapon as usize).cloned() else {
            return;
        };
        let eye = view_origin(&ps, self.level_time());
        let view = vcod_common::x87::angle_vectors_libm(Vec3::from(ps.view_angles));
        let bodies = self.rewound(game_time);
        let Some((contact, at, entity)) = self.melee_contact(slot, eye, view, &bodies) else {
            return;
        };
        let victim = contact.client;
        let met = entity.as_ref().map(|(n, _)| *n);
        if victim.is_some()
            && let Some(p) = self.players[slot].as_mut()
        {
            let mut own = vcod_cod4::pmove::PlayerState::from_wire(&p.ps);
            own.add_event(ev::MELEE_BLOOD, 0);
            own.write_wire(&mut p.ps);
        }
        let event = crate::game::temp_entity::TempEntity {
            event: if victim.is_some() {
                ev::MELEE_HIT
            } else {
                ev::MELEE_MISS
            },
            parm: i32::from(d.knife_model),
            surf_type: 0,
            other: victim
                .map(|v| v as u32)
                .or(met)
                .unwrap_or(vcod_cod4::pmove::ENTITYNUM_WORLD as u32),
            attacker: 0,
            weapon: ps.weapon as i32,
            client_num: 0,
            scale: 0,
            origin: at.to_array(),
            scope: crate::game::temp_entity::Scope::Broadcast,
            quake: None,
            origin2: None,
        };
        self.rt.with_host(|h, cx| h.add_temp_entity(cx, event));
        if let Some((n, [model, tag, part])) = entity
            && let Some(ent) = self.takedamage_entity(n)
        {
            // `G_rand` is drawn only for a victim open to damage (0x80a28df).
            let damage = d.melee_damage + self.rt.host.cod4_mut().rand() % 5;
            self.damage_entity(
                ent,
                Some(slot),
                damage,
                0,
                "MOD_MELEE",
                view[0],
                at,
                [&model, &tag, &part],
            );
        }
        let Some(victim) = victim else {
            return;
        };
        self.combat.hits.push((slot, victim, contact.hit_location));
        let damage = d.melee_damage + self.rt.host.cod4_mut().rand() % 5;
        self.rt.host.cod4_mut().callback.time_offset = self.level_time() - game_time;
        self.damage_from(
            Parties {
                victim,
                attacker: slot,
            },
            None,
            &d,
            damage,
            0,
            "MOD_MELEE",
            view[0],
            at,
            contact.hit_location,
        );
        self.rt.host.cod4_mut().callback = Default::default();
    }

    /// `Melee_Trace` from `eye` along `view` (forward, right, up), past
    /// `slot`'s own body, the others where `bodies` puts them: the five
    /// rays out to the [`MELEE_OFFSETS`] points at `player_meleeRange`,
    /// then the two edges joining the upper and the lower pair of corners,
    /// which must not start in solid. The first that ends on something
    /// other than a [`SURF_MELEE_PASS`] surface wins: its contact, the
    /// point it was met at, `from + (to - from) fraction` rounded once
    /// (0x80a243e..0x80a2471, 0x80a25c7..0x80a25fa), and the entity met,
    /// if any, with the notify's model, tag and part names.
    /// `G_LocationalTrace` (0x80b4020) under the melee's mask meets the
    /// script models (contents 0x2080) and the grenades (0x2100) by their
    /// models' collision, all but the grenades `slot` threw (the pass
    /// record's owned-by test), a model-less script model as a point
    /// (3.4.1.6), the brush entities (cod4-collision.md 3.4.1.5) and a
    /// fresh corpse as a round meets it (3.4.1.8).
    fn melee_contact(
        &mut self,
        slot: usize,
        eye: Vec3,
        [forward, right, up]: [Vec3; 3],
        bodies: &HashMap<usize, Vec3>,
    ) -> Option<MeleeContact> {
        let mut models = self
            .rt
            .with_host(|h, cx| super::entity_damage::entity_boxes(h, cx, MASK_MELEE));
        models.extend(
            super::entity_damage::grenade_boxes(&mut self.rt.host, MASK_MELEE)
                .into_iter()
                .filter(|(_, owner, _)| *owner != Some(slot as u32))
                .map(|(b, _, _)| b),
        );
        let bare = self
            .rt
            .with_host(|h, cx| super::entity_damage::bare_script_models(h, cx, MASK_MELEE));
        let corpses = self.shot_corpses();
        let corners = melee_ends(eye, [forward, right, up]);
        let rays = corners.iter().map(|&end| (eye, end, false));
        let edges = [
            (corners[1], corners[2], true),
            (corners[3], corners[4], true),
        ];
        for (from, to, open_start) in rays.chain(edges) {
            let mut c =
                self.locational_trace_mask(from, to, slot, &BULLET_PRIORITY, bodies, MASK_MELEE);
            let mut met = None;
            for b in &models {
                if let Some(h) = b
                    .trace_surfs(from, to, c.fraction, MASK_MELEE)
                    .filter(|h| h.fraction < c.fraction)
                {
                    c = Contact {
                        fraction: h.fraction,
                        client: None,
                        hit_location: 0,
                        surface_flags: h.surface_flags,
                        startsolid: false,
                    };
                    met = Some((b.id.0, [h.model, h.tag, h.part]));
                }
            }
            for k in &corpses {
                if let Some(h) = self
                    .corpse_trace(k, from, to, &BULLET_PRIORITY, c.fraction)
                    .filter(|h| h.fraction < c.fraction)
                {
                    c = Contact {
                        fraction: h.fraction,
                        client: None,
                        hit_location: 0,
                        surface_flags: 0,
                        startsolid: h.startsolid,
                    };
                    met = Some((k.number, Default::default()));
                }
            }
            for p in &bare {
                if let Some(t) = p.trace(from, to, c.fraction) {
                    c = Contact {
                        fraction: t.fraction,
                        client: None,
                        hit_location: 0,
                        surface_flags: 0,
                        startsolid: t.startsolid,
                    };
                    met = Some((p.id.0, Default::default()));
                }
            }
            if let Some((n, t)) = self.brush_trace(from, to, c.fraction, MASK_MELEE) {
                c = Contact {
                    fraction: t.fraction,
                    client: None,
                    hit_location: 0,
                    surface_flags: t.surface_flags,
                    startsolid: t.startsolid,
                };
                met = Some((n, Default::default()));
            }
            let hit = c.fraction != 1.0 && c.surface_flags & SURF_MELEE_PASS == 0;
            if hit && !(open_start && c.startsolid) {
                let at = vcod_common::x87::lerp_stored(from, to, c.fraction);
                return Some((c, at, met));
            }
        }
        None
    }

    /// The nearest brush entity `start` to `end` meets under `mask` before
    /// `limit` (`CM_TransformedBoxTrace` on its inline model), and its
    /// number.
    fn brush_trace(
        &self,
        start: Vec3,
        end: Vec3,
        limit: f32,
        mask: u32,
    ) -> Option<(u32, vcod_common::clipmap::ClipTrace)> {
        let c = self.clip.as_ref()?;
        let mut best: Option<(u32, vcod_common::clipmap::ClipTrace)> = None;
        for b in &self.brushes {
            if b.model == 0 || b.model >= c.submodels.len() {
                continue;
            }
            let q = vcod_common::turretpose::angles_quat(b.angles.to_array());
            let local = |p: Vec3| q.inverse() * (p - b.origin);
            let mut t = c.trace_model(
                b.model,
                local(start),
                local(end),
                Vec3::ZERO,
                Vec3::ZERO,
                mask,
            );
            let nearest = best.as_ref().map_or(limit, |(_, t)| t.fraction);
            if t.fraction < nearest {
                t.normal = q * t.normal;
                best = Some((b.entity, t));
            }
        }
        best
    }

    /// A bare notify on the player off its event: `reload_start` on
    /// `EV_RELOAD_START_NOTIFY`, `reload` on `EV_RELOAD_ADDAMMO`
    /// (cod4-combat.md 15), `weapon_fired` on a fire.
    fn notify_player(&mut self, slot: usize, event: &'static str) {
        if let Some(id) = self.rt.client_entity(slot) {
            self.rt.host.engine_notifies.push((id, event, Vec::new()));
        }
    }

    /// The pullback notify on `EV_PREP_OFFHAND` and `EV_PULLBACK_WEAPON`:
    /// `grenade_pullback` with the weapon's name on the thrower.
    pub(super) fn grenade_pullback(&mut self, slot: usize, weapon: u32) {
        let Some(id) = self.rt.client_entity(slot) else {
            return;
        };
        let name = self
            .combat
            .defs
            .get(weapon as usize)
            .map(|d| d.name.clone())
            .unwrap_or_default();
        let v = self
            .rt
            .with_host(|_, cx| Value::String(cx.intern_exact(&name)));
        self.rt
            .host
            .engine_notifies
            .push((id, "grenade_pullback", vec![v]));
    }

    /// `EV_GRENADE_SUICIDE`: a grenade cooked to its end kills its holder
    /// (`player_die` as `MOD_SUICIDE`; held back from a throw back, the
    /// thrower's `MOD_GRENADE_SPLASH`).
    pub(super) fn grenade_suicide(&mut self, slot: usize, weapon: u32) {
        let Some(d) = self.combat.defs.get(weapon as usize).cloned() else {
            return;
        };
        let health = self.rt.client_vitals(slot).health;
        let Some(ps) = self.pm_state(slot) else {
            return;
        };
        let origin = ps.origin;
        // A throw back held too long kills as its thrower's `MOD_GRENADE`
        // (3), else as `MOD_SUICIDE` (12): `cod4_lnxded` 0x80a593c tests
        // `throwBackGrenadeOwner` against 1023, VERIFIED.
        let owner = ps.throw_back_grenade_owner;
        let (attacker, mod_) = match usize::try_from(owner) {
            Ok(o)
                if owner != vcod_cod4::net::delta::ENTITYNUM_NONE as i32
                    && o < self.players.len() =>
            {
                (o, "MOD_GRENADE")
            }
            _ => (slot, "MOD_SUICIDE"),
        };
        self.damage_from(
            Parties {
                victim: slot,
                attacker,
            },
            None,
            &d,
            health.max(1) + 100_000,
            0,
            mod_,
            Vec3::ZERO,
            origin,
            0,
        );
    }

    /// The clients' origins at `time` (`G_AntiLagRewindClientPos`): only for a
    /// shot 50 to 400 ms old, through CoD2's
    /// `SV_GetClientPositionAtTime` walk over this level's archive.
    pub(super) fn rewound(&mut self, time: i32) -> HashMap<usize, Vec3> {
        let now = self.level_time();
        let age = now - time;
        let mut out = HashMap::new();
        // `1000 / sv_fps`, not 50 (0x80a2a54, cod4-server-frame.md 8).
        let frame = self.frame_ms();
        if !(age <= 400 && age > frame) {
            return out;
        }
        let playing: Vec<usize> = (0..self.players.len())
            .filter(|&s| self.playing(s))
            .collect();
        for slot in playing {
            // The archive by frames back, `age * sv_fps / 1000` (0x81795fa).
            let fps = i64::from(self.sv_fps());
            let at = crate::game::cod2_archive::position_at_time(now, time, frame, |age| {
                let back = usize::try_from(i64::from(*age) * fps / 1000).ok()?;
                let (t, row) = self.combat.history.get(back)?;
                (*t == now - back as i32 * frame)
                    .then(|| *row.get(slot)?)
                    .flatten()
            });
            if let Some(crate::game::cod2_archive::Rewind::At(o)) = at {
                out.insert(slot, o);
            }
        }
        out
    }

    /// A body in play: playing, `pm_type` normal or last stand.
    pub(super) fn playing(&mut self, slot: usize) -> bool {
        self.players[slot].as_ref().is_some_and(|p| {
            super::level::in_play(p.ps.pm_type()) && p.ps.word(ps!("otherFlags")) & 4 != 0
        }) && self
            .rt
            .client_session(slot)
            .is_some_and(|s| s.state == SessionState::Playing)
    }

    /// `G_LocationalTrace` from `start` to `end`, passing `skip`'s body:
    /// the clip map under the shot mask, then every other playing body's
    /// hit boxes where its box meets the segment before the world.
    pub(super) fn locational_trace(
        &mut self,
        start: Vec3,
        end: Vec3,
        skip: usize,
        priority: &PriorityMap,
        origins: &HashMap<usize, Vec3>,
    ) -> Contact {
        self.locational_trace_mask(start, end, skip, priority, origins, MASK_SHOT)
    }

    /// [`Self::locational_trace`] under `mask`.
    fn locational_trace_mask(
        &mut self,
        start: Vec3,
        end: Vec3,
        skip: usize,
        priority: &PriorityMap,
        origins: &HashMap<usize, Vec3>,
        mask: u32,
    ) -> Contact {
        let mut best = match &self.clip {
            Some(c) => {
                let mut t = c.trace(
                    start,
                    end,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    mask & !vcod_cod4::pmove::CONTENTS_BODY,
                );
                // The static models clip point traces (cod4-collision.md 4).
                c.trace_static_models(start, end, mask, &mut t);
                Contact {
                    fraction: t.fraction,
                    client: None,
                    hit_location: 0,
                    surface_flags: t.surface_flags,
                    startsolid: t.startsolid,
                }
            }
            None => Contact {
                fraction: 1.0,
                client: None,
                hit_location: 0,
                surface_flags: 0,
                startsolid: false,
            },
        };
        for slot in 0..self.players.len() {
            if slot == skip || !self.playing(slot) {
                continue;
            }
            let ps =
                vcod_cod4::pmove::PlayerState::from_wire(&self.players[slot].as_ref().unwrap().ps);
            let origin = origins.get(&slot).copied().unwrap_or(ps.origin);
            let lo = origin + HIT_BROAD_MINS;
            let hi = origin + HIT_BROAD_MAXS;
            if !segment_meets_box(start, end, lo, hi, best.fraction) {
                continue;
            }
            if let Some(h) = self.body_trace(slot, origin, start, end, priority, best.fraction)
                && h.fraction < best.fraction
            {
                best = Contact {
                    fraction: h.fraction,
                    client: Some(slot),
                    hit_location: h.hit_location,
                    surface_flags: 0,
                    startsolid: h.start_solid,
                };
            }
        }
        best
    }

    /// The first playing body but `skip`'s whose hit boxes `start..end`
    /// meets before `limit`: its slot, the hit, and the struck face's
    /// normal in the world.
    pub(super) fn body_hit(
        &mut self,
        start: Vec3,
        end: Vec3,
        skip: Option<usize>,
        priority: &PriorityMap,
        origins: &HashMap<usize, Vec3>,
        limit: f32,
    ) -> Option<(usize, vcod_common::bonetrace::BoneHit, Vec3)> {
        let mut best: Option<(usize, vcod_common::bonetrace::BoneHit, Vec3)> = None;
        let mut limit = limit;
        for slot in 0..self.players.len() {
            if Some(slot) == skip || !self.playing(slot) {
                continue;
            }
            let ps =
                vcod_cod4::pmove::PlayerState::from_wire(&self.players[slot].as_ref().unwrap().ps);
            let origin = origins.get(&slot).copied().unwrap_or(ps.origin);
            let lo = origin + HIT_BROAD_MINS;
            let hi = origin + HIT_BROAD_MAXS;
            if !segment_meets_box(start, end, lo, hi, limit) {
                continue;
            }
            if let Some(h) = self.body_trace(slot, origin, start, end, priority, limit)
                && h.fraction < limit
            {
                let normal = entity_normal(ps.view_angles[1], h.normal);
                limit = h.fraction;
                best = Some((slot, h, normal));
            }
        }
        best
    }

    /// The frame `slot`'s body poses from at `origin`: the playerstate's
    /// anims, the view and the stance bits.
    fn body_frame(&mut self, slot: usize, origin: Vec3) -> Option<BodyFrame> {
        let ps = vcod_cod4::pmove::PlayerState::from_wire(&self.players.get(slot)?.as_ref()?.ps);
        let w = &self.players[slot].as_ref()?.ps;
        let (legs, torso) = (
            w.word(ps!("legsAnim")) as i32,
            w.word(ps!("torsoAnim")) as i32,
        );
        // A spawn's own end frame reads `legsAnim` 0 and sets no clip
        // (cod4-player-anims.md 3); the idle comes with the first think's.
        self.combat.anims()?;
        let mut eflags = ps.e_flags as i32;
        if ps.pm_flags & vcod_cod4::pmove::pmf::SIGHT != 0 {
            eflags |= vcod_cod2::player::eflags::ADS;
        }
        Some(BodyFrame {
            origin,
            angles: [ps.view_angles[0], ps.view_angles[1], 0.0],
            legs_anim: legs,
            torso_anim: torso,
            eflags,
            movement_dir: ps.movement_dir as i8 as f32,
            lean: ps.leanf,
            torso_height: 0.0,
            torso_pitch: ps.torso_pitch,
            waist_pitch: ps.waist_pitch,
            client_num: slot as i32,
        })
    }

    /// `BG_PlayerAnimation` as the end frame runs it: `slot`'s lerp frames
    /// and swings a frame on.
    pub(super) fn animate_body(&mut self, slot: usize) {
        let Some(p) = self.players[slot].as_ref() else {
            return;
        };
        let origin = Vec3::new(
            f32::from_bits(p.ps.word(ps!("origin[0]"))).trunc(),
            f32::from_bits(p.ps.word(ps!("origin[1]"))).trunc(),
            f32::from_bits(p.ps.word(ps!("origin[2]"))).trunc(),
        );
        let now = self.level_time();
        // `level.frametime` (0x80a4838).
        let dt = self.frame_time();
        let Some(f) = self.body_frame(slot, origin) else {
            return;
        };
        self.combat.end_frame[slot] = Some((f.angles, f.lean));
        self.combat.poses[slot] = None;
        let Combat4 { anims, bodies, .. } = &mut self.combat;
        let Some(Some(set)) = anims.as_ref() else {
            return;
        };
        let at = Times {
            clock_ms: now,
            snapshot_ms: now,
        };
        // The updater reads the `MOVETYPE` the frame's cmds wrote
        // (cod4-player-anims.md 8.1).
        bodies[slot].script_movetype(&set.anims, &f);
        bodies[slot].animate(
            &set.anims,
            &f,
            at,
            dt,
            vcod_common::playerpose::BG_SWING_SPEED,
        );
    }

    /// `slot`'s body posed at `origin` and traced from `start` to `end` in
    /// the model's frame (the origin and the view's yaw).
    fn body_trace(
        &mut self,
        slot: usize,
        origin: Vec3,
        start: Vec3,
        end: Vec3,
        priority: &PriorityMap,
        limit: f32,
    ) -> Option<vcod_common::bonetrace::BoneHit> {
        self.body_trace_eased(slot, origin, start, end, priority, limit, true)
    }

    /// [`Self::body_trace`]; `ease` steps the body's controls a frame
    /// first, as every trace but a round's penetration legs does.
    pub(super) fn body_trace_eased(
        &mut self,
        slot: usize,
        origin: Vec3,
        start: Vec3,
        end: Vec3,
        priority: &PriorityMap,
        limit: f32,
        ease: bool,
    ) -> Option<vcod_common::bonetrace::BoneHit> {
        self.take_script_poses();
        let Posed4 {
            rig,
            pose,
            controls,
            yaw,
            built,
        } = self.posed(slot, origin, ease)?;
        let placed = placed_at(origin, yaw);
        let hit = trace_pose(
            &rig.skeleton,
            &pose,
            Some(&controls),
            &placed,
            start,
            end,
            priority,
            limit,
        );
        if built {
            // The frame's skeleton: a tag read later in the frame (the
            // dying body's `tag_weapon_right`) reads this pose.
            let now = self.level_time();
            let entity = self.rt.client_entity(slot).map(|e| e.0);
            if let Some(p) = self
                .rt
                .host
                .cod4_mut()
                .posed_bodies
                .iter_mut()
                .find(|p| Some(p.entity) == entity)
            {
                p.set_pose(pose);
                p.controls = controls;
                p.built_at = Some(now);
            }
        }
        hit
    }

    /// `slot`'s body posed at `origin` at this frame's time; `ease` steps
    /// its controls a frame first unless a pose already did this frame.
    fn posed(&mut self, slot: usize, origin: Vec3, ease: bool) -> Option<Posed4> {
        let character = self.rt.client_character(slot)?;
        let f = self.body_frame(slot, origin)?;
        let rig = self.combat.rig(&character)?;
        let now = self.level_time();
        let src = self.combat.src.clone()?;
        let dt = self.frame_time();
        let Combat4 {
            anims,
            bodies,
            eased,
            end_frame,
            poses,
            ..
        } = &mut self.combat;
        let set = anims.as_ref()?.as_deref()?;
        let b = &mut bodies[slot];
        let built = ease && eased[slot] != Some(now);
        if built {
            eased[slot] = Some(now);
            b.ease_controls(&set.anims, &controller_frame(&f, end_frame[slot]), dt);
        }
        let key = PoseKey::new(now, &rig, &f, b.controls());
        let pose = match &poses[slot] {
            Some((k, p)) if *k == key => p.clone(),
            _ => {
                let p = Rc::new(pose4(b, &rig, set, &src, &f, now));
                poses[slot] = Some((key, p.clone()));
                p
            }
        };
        Some(Posed4 {
            rig,
            pose,
            controls: *b.controls(),
            yaw: f.angles[1],
            built,
        })
    }

    /// Every playing body where it stands at this frame's time, for the
    /// script's tag reads through the next frame's threads. A body is
    /// posed on its first read ([`PosedBody4::pose`]): few are read.
    pub(super) fn posed_bodies(&mut self) -> Vec<PosedBody4> {
        self.take_script_poses();
        let now = self.level_time();
        let dt = self.frame_time();
        let mut out = Vec::new();
        for slot in 0..self.players.len() {
            if !self.playing(slot) {
                continue;
            }
            let Some(entity) = self.rt.client_entity(slot) else {
                continue;
            };
            let Some(ps) = self.pm_state(slot) else {
                continue;
            };
            let Some(character) = self.rt.client_character(slot) else {
                continue;
            };
            let Some(f) = self.body_frame(slot, ps.origin) else {
                continue;
            };
            let Some(rig) = self.combat.rig(&character) else {
                continue;
            };
            let (Some(src), Some(Some(set))) = (&self.combat.src, &self.combat.anims) else {
                continue;
            };
            // The next frame's reads find each goal weight a step on
            // from where this end frame set it, the node times where they
            // stand (cod4-player-anims.md 3); a cmd's trace before that
            // frame reads the weights unstepped (`body_trace_eased`).
            let body = &self.combat.bodies[slot];
            let controls = *body.controls();
            let mut next = body.clone();
            next.set_weight_lead(dt);
            // The pose reads the controls unstepped, a tag read the eased.
            next.ease_controls(
                &set.anims,
                &controller_frame(&f, self.combat.end_frame[slot]),
                dt,
            );
            let eased_controls = *next.controls();
            next.set_controls(controls);
            out.push(PosedBody4 {
                entity: entity.0,
                origin: ps.origin,
                placed: placed_at(ps.origin, f.angles[1]),
                yaw: f.angles[1],
                rig,
                pose: Default::default(),
                job: Some(Rc::new(PoseJob {
                    next,
                    f,
                    now,
                    set: set.clone(),
                    src: src.clone(),
                })),
                controls,
                eased_controls,
                built_at: None,
            });
        }
        out
    }

    /// The bodies the last end frame posed ([`Self::posed_bodies`]).
    pub fn end_frame_poses(&self) -> &[PosedBody4] {
        &self.rt.host.cod4().posed_bodies
    }

    /// The bodies a script's tag read posed since the level last looked
    /// ([`Cod4HostState::script_poses`]): their controls as that read's ease
    /// left them, eased for the frame.
    fn take_script_poses(&mut self) {
        let poses = std::mem::take(&mut self.rt.host.cod4_mut().script_poses);
        for (slot, at, controls) in poses {
            if self.combat.eased[slot] != Some(at) {
                self.combat.eased[slot] = Some(at);
                self.combat.bodies[slot].set_controls(controls);
            }
        }
    }

    /// The world centre of the first hit box of `slot`'s posed body whose
    /// location is `hitloc` (2 the head), as a shot this frame meets it.
    pub fn hit_box_center(&mut self, slot: usize, hitloc: u8) -> Option<Vec3> {
        self.take_script_poses();
        let ps = self.pm_state(slot)?;
        let Posed4 {
            rig,
            pose,
            controls,
            yaw,
            ..
        } = self.posed(slot, ps.origin, true)?;
        let skel = &rig.skeleton;
        let (i, bone) = skel
            .bones()
            .iter()
            .enumerate()
            .find(|(_, b)| b.has_hit_box() && b.hit_location == hitloc)?;
        let (pos, rot) = skel_worlds(skel, &pose, Some(&controls))[i];
        let local = pos + rot * ((bone.hit_mins + bone.hit_maxs) * 0.5);
        Some(placed_at(ps.origin, yaw).transform_point3(local))
    }

    /// The archive the antilag reads: this frame's live origins.
    pub(super) fn record_positions(&mut self) {
        let now = self.level_time();
        let playing: Vec<bool> = (0..self.players.len()).map(|s| self.playing(s)).collect();
        let row = (0..self.players.len())
            .map(|s| {
                playing[s].then(|| {
                    let ps = &self.players[s].as_ref().unwrap().ps;
                    Vec3::new(
                        f32::from_bits(ps.word(ps!("origin[0]"))),
                        f32::from_bits(ps.word(ps!("origin[1]"))),
                        f32::from_bits(ps.word(ps!("origin[2]"))),
                    )
                })
            })
            .collect();
        self.combat.history.push_front((now, row));
        let keep = (ANTILAG_HISTORY_MS / self.frame_ms()) as usize;
        self.combat.history.truncate(keep);
    }

    /// The playerstate half of each `finishPlayerDamage` the script ran
    /// ([`Damage4`], cod4-combat.md 4), in order: the push
    /// ([`knock_back`]), the blood and its direction for the end frame's
    /// feedback, `damageTimer` (and `damageDuration`) by the
    /// `player_dmgtimer_*` dvars ([`damage_timer`]), the script's health
    /// into the stats, and on a kill `player_die`'s dead `pm_type` (8 for a
    /// linked body), death anim, empty hands and health 0. Then the live
    /// grenades `player_die` dropped.
    pub(super) fn apply_damage_ops(&mut self) {
        let ops = std::mem::take(&mut self.rt.host.cod4_mut().damage_ops);
        let g_knockback = g_knockback(&self.rt.host.cvars);
        let per_point = cvar_float(&self.rt.host.cvars, "player_dmgtimer_timePerPoint", 100.0);
        let max_time = cvar_float(&self.rt.host.cvars, "player_dmgtimer_maxTime", 750.0);
        for op in ops {
            let health = self.rt.client_vitals(op.slot).health;
            let Some(p) = self.players[op.slot].as_mut() else {
                continue;
            };
            let mut ps = vcod_cod4::pmove::PlayerState::from_wire(&p.ps);
            if op.dflags & DFLAG_NO_KNOCKBACK == 0 {
                let dir = op.dir.map_or(Vec3::ZERO, Vec3::from);
                knock_back(&mut ps, op.damage, dir, g_knockback);
            }
            let blood = &mut self.combat.blood[op.slot];
            *blood = (blood.0 + op.damage, op.dir);
            let flinch = flinch_yaw(op.dir, ps.view_angles[1]);
            ps.damage_timer = damage_timer(ps.damage_timer, op.damage, per_point, max_time);
            ps.damage_duration = ps.damage_timer;
            if op.fatal {
                use vcod_cod4::pmove::pm_type;
                // `player_die` (0x80b1bf3): 7, or 8 off a linked body's 1.
                ps.pm_type = if ps.pm_type == pm_type::NORMAL_LINKED {
                    pm_type::DEAD_LINKED
                } else {
                    pm_type::DEAD
                };
                if let Some(anim) = op.death {
                    (ps.legs_anim, ps.legs_timer) = (anim.legs_anim, anim.legs_timer);
                    (ps.torso_anim, ps.torso_timer) = (anim.torso_anim, anim.torso_timer);
                }
            }
            ps.write_wire(&mut p.ps);
            p.ps.set(ps!("damageDuration"), ps.damage_duration as u32);
            p.ps.set(ps!("flinchYawAnim"), flinch);
            p.ps.stats[0] = if op.fatal { 0 } else { health.max(0) };
            if op.fatal {
                p.ps.set(ps!("weapon"), 0);
                p.ps.stats[1] = op.dead_yaw.unwrap_or(ps.view_angles[1] as i32);
            }
        }
        for g in std::mem::take(&mut self.rt.host.cod4_mut().death_grenades) {
            self.sync_defs();
            let Some(d) = self.combat.defs.get(g.weapon as usize).cloned() else {
                continue;
            };
            self.fire_grenade(g.slot, g.spot, g.velocity, g.weapon, &d, true, g.time);
        }
    }

    /// `P_DamageFeedback` (0x80a5156) at `slot`'s end frame, for a body not
    /// dead (cod4-combat.md 4): `damageCount` clears once the last kick is
    /// 500 ms old; blood since the last frame becomes a count, its share
    /// of max health in per cent (at most 127), which widens the aim
    /// spread, steps `damageEvent`, names where it came from in 256ths of
    /// a turn (255 both ways from nowhere) and starts the damage kick the
    /// next cmds' aim blocks ease in (3.2). Then `currentAimSpreadScale`
    /// for the next frame's shots.
    pub(super) fn damage_feedback(&mut self, slot: usize) {
        let now = self.level_time();
        let max_health = self.rt.client_vitals(slot).max_health;
        let kick_age = now - self.combat.aim[slot].kick.time;
        let (blood, from) = self.combat.blood[slot];
        let Some(p) = self.players[slot].as_mut() else {
            return;
        };
        let ps = &mut p.ps;
        let hurt =
            (blood > 0 && max_health > 0).then(|| (100 * blood / max_health).min(MAX_DAMAGE_COUNT));
        match hurt {
            _ if ps.pm_type() >= vcod_cod4::pmove::pm_type::DEAD => {}
            Some(count) => {
                let [pitch, yaw] = damage_direction(from);
                ps.set(
                    ps!("damageEvent"),
                    ps.word(ps!("damageEvent")).wrapping_add(1),
                );
                ps.set(ps!("damageCount"), count as u32);
                ps.set(ps!("damagePitch"), pitch);
                ps.set(ps!("damageYaw"), yaw);
                let widened =
                    f64::from(f32::from_bits(ps.word(ps!("aimSpreadScale")))) + f64::from(count);
                ps.setf(ps!("aimSpreadScale"), widened.min(255.0) as f32);
                let view = std::array::from_fn(|k| f32::from_bits(ps.word(ps!(3 "viewangles")[k])));
                self.combat.blood[slot] = (0, None);
                self.combat.hit_dir[slot] = from;
                self.combat.aim[slot].kick = vcod_cod4::pmove::aim::DamageKick::feedback(
                    count,
                    from.map(Vec3::from),
                    view,
                    now,
                );
            }
            None if kick_age > DAMAGE_COUNT_MS => ps.set(ps!("damageCount"), 0),
            None => {}
        }
        self.combat.aim_spread[slot] = f32::from_bits(ps.word(ps!("aimSpreadScale"))) / 255.0;
    }

    /// The weapons `dropItem` launched, each through `G_RunItem`
    /// (`game::cod4::item`): the world and the brush entities clip it, a
    /// client's entity counts as moving ground, and one freed at its rest
    /// goes.
    pub(super) fn run_items(&mut self) {
        let now = self.level_time();
        let clip = self.clip.clone();
        let in_use: Vec<bool> = self.players.iter().map(|p| p.is_some()).collect();
        let brushes = self.brushes.clone();
        let host = &mut self.rt.host;
        let mut items = std::mem::take(&mut host.cod4_mut().items);
        items.retain(|i| host.ents.get(i.id).is_some());
        let mut freed = Vec::new();
        for it in items.iter_mut() {
            let Some(c) = clip.as_deref() else { continue };
            let world = super::clip::Cod4Clip {
                clip: c,
                bodies: &[],
                brushes: &brushes,
            };
            let moves = |n: u32| in_use.get(n as usize).copied().unwrap_or(false);
            let contents = |p: Vec3| c.point_contents(p);
            if let super::item::Step::Freed = super::item::run(it, now, &world, moves, contents) {
                freed.push(it.id);
            }
            if it.owner != ITEM_NO_OWNER && now >= it.clear_owner_at {
                it.owner = ITEM_NO_OWNER;
            }
        }
        items.retain(|i| !freed.contains(&i.id));
        host.cod4_mut().items = items;
        for id in freed {
            host.free_entity(id);
        }
    }

    /// `G_TouchTriggers`' items for `slot` (`cod4_lnxded` 0x80a5352,
    /// cod4-combat.md 6.2.1): a playing client at `pm_type` 1 or under
    /// touches every item, falling or at rest, that
    /// [`super::item::player_touches`] meets: `"touch"` on the item with the
    /// client, then on the client with the item, then `Touch_Item`. With
    /// health, an item `BG_CanItemBeGrabbed` leaves it (not its dropper's)
    /// gives its rounds to a weapon on the same ammo slot
    /// ([`vcod_cod4::pmove::weapon::add_reserve`]), its second slot to its alt
    /// the same way, and on any taken the item
    /// is notified `"trigger"` with the client and no drop. A held weapon's
    /// item gives stock and clip and goes; another's gives its stock and
    /// stays with the rest. Picking up a weapon not held is the use key's
    /// swap (cod4-gsc.md 9.1.2).
    pub(super) fn touch_items(&mut self, slot: usize) {
        /// `pm_flags` bit `BG_CanItemBeGrabbed` refuses on (0x8053051).
        const PMF_NO_GRAB: u32 = 0x10_0000;
        if self.rt.host.cod4().items.is_empty() {
            return;
        }
        let (Some(mut ps), Some(client)) = (self.pm_state(slot), self.rt.client_entity(slot))
        else {
            return;
        };
        if ps.pm_type > vcod_cod4::pmove::pm_type::NORMAL_LINKED || !self.playing(slot) {
            return;
        }
        let grabs = self.rt.client_vitals(slot).health >= 1
            && ps.weap_flags & 0x80 == 0
            && ps.pm_flags & PMF_NO_GRAB == 0;
        let now = self.level_time();
        let height = vcod_cod4::pmove::wire::body_height(ps.pm_flags);
        let items = self.rt.host.cod4().items.clone();
        let (mut taken, mut left) = (Vec::new(), Vec::new());
        for it in &items {
            if !super::item::player_touches(it, ps.origin, height, now) {
                continue;
            }
            let notes = &mut self.rt.host.engine_notifies;
            notes.push((it.id, "touch", vec![Value::Entity(client)]));
            notes.push((client, "touch", vec![Value::Entity(it.id)]));
            if !grabs || it.owner == ps.client_num {
                continue;
            }
            let Some(def) = self.combat.defs.get(it.weapon as usize) else {
                continue;
            };
            // The weapon held, else one held on its ammo slot (0x8060dd4,
            // def+0x328).
            let held = ps.has_weapon(it.weapon);
            let shared = (1..self.combat.defs.len() as u32).any(|w| {
                ps.has_weapon(w) && self.combat.defs[w as usize].ammo_index == def.ammo_index
            });
            if !held && !shared {
                continue;
            }
            let rounds = |stock: i32, clip: i32| stock.max(0) + if held { clip.max(0) } else { 0 };
            let took =
                vcod_cod4::pmove::weapon::add_reserve(&mut ps, def, rounds(it.stock, it.clip));
            // The second slot's alt, held or sharing an ammo slot (0x8091df0,
            // `Add_Ammo` 0x8091b1a), under the same event.
            let alt = it.alt;
            let alt_def = self.combat.defs.get(alt.weapon as usize).filter(|a| {
                alt.weapon != 0
                    && (ps.has_weapon(alt.weapon)
                        || (1..self.combat.defs.len() as u32).any(|w| {
                            ps.has_weapon(w)
                                && self.combat.defs[w as usize].ammo_index == a.ammo_index
                        }))
            });
            let alt_took = alt_def.map_or(0, |a| {
                vcod_cod4::pmove::weapon::add_reserve(&mut ps, a, rounds(alt.stock, alt.clip))
            });
            if took == 0 && alt_took == 0 {
                continue;
            }
            ps.add_event(EV_ITEM_PICKUP, it.weapon);
            let l = &mut self.rt.host.cod4_mut().clients[slot].loadout;
            l.ammo[def.ammo_index] = ps.ammo[def.ammo_index];
            if let Some(a) = alt_def {
                l.ammo[a.ammo_index] = ps.ammo[a.ammo_index];
            }
            self.rt.host.engine_notifies.push((
                it.id,
                "trigger",
                vec![Value::Entity(client), Value::Undefined],
            ));
            if held {
                taken.push(it.id);
            } else {
                left.push((it.id, it.stock - took, alt.stock - alt_took));
            }
        }
        if taken.is_empty() && left.is_empty() {
            return;
        }
        let p = self.players[slot].as_mut().unwrap();
        ps.write_wire(&mut p.ps);
        let c4 = self.rt.host.cod4_mut();
        for (id, stock, alt_stock) in left {
            if let Some(it) = c4.items.iter_mut().find(|i| i.id == id) {
                it.stock = stock;
                it.alt.stock = alt_stock;
            }
        }
        // Out of the world now, freed once the frame's notifies reached it.
        c4.items.retain(|i| !taken.contains(&i.id));
        c4.free_next.extend(taken);
    }

    /// Each live item as 1.7 sends it: `ET_ITEM` (3), `index` its weapon
    /// plus 128 times its camo (`cod4_lnxded` 0x80916e3..0x80916ee),
    /// `clientNum` its dropper, its `pos`, angles and ground (the wire
    /// rounds `trBase`).
    pub(crate) fn item_entities(&self) -> Vec<EntityState> {
        let host = &self.rt.host;
        host.cod4()
            .items
            .iter()
            .filter(|i| host.ents.get(i.id).is_some())
            .map(|i| {
                let mut e = EntityState::default();
                e.0[0] = i.id.0;
                e.0[1] = 3;
                let table = EntityState::table(3);
                let mut set = |name: &str, v: u32| {
                    if let Some(f) = table.iter().find(|f| f.name == name) {
                        e.0[f.word()] = v;
                    }
                };
                set("index", i.weapon + 128 * u32::from(i.model));
                set("clientNum", i.owner);
                set("groundEntityNum", i.ground);
                set("lerp.pos.trType", i.tr_type);
                set("lerp.pos.trTime", i.start_ms as u32);
                set("lerp.pos.trDuration", i.duration_ms as u32);
                for k in 0..3 {
                    set(&format!("lerp.pos.trBase[{k}]"), i.base[k].to_bits());
                    set(&format!("lerp.pos.trDelta[{k}]"), i.delta[k].to_bits());
                    set(&format!("lerp.apos.trBase[{k}]"), i.angles[k].to_bits());
                }
                e
            })
            .collect()
    }

    /// The temp entities in 1.7's numbering (the host raises them with
    /// 1.7's event numbers already, `builtins::cod4_combat`): `eType` 17
    /// plus the event, each field into its word.
    pub(super) fn temp_entities4(&self) -> Vec<(EntityState, crate::game::temp_entity::Scope)> {
        self.rt
            .temp_entities()
            .map(|(n, te)| {
                // The shared `earthquake` raises CoD1's number; 1.7's is 61.
                let event = if te.quake.is_some() {
                    61
                } else {
                    te.event as u32
                };
                let etype = 17 + event;
                let mut e = EntityState::default();
                e.0[0] = n;
                e.0[1] = etype;
                let table = EntityState::table(etype);
                let mut set = |name: &str, v: u32| {
                    if let Some(f) = table.iter().find(|f| f.name == name) {
                        e.0[f.word()] = v;
                    }
                };
                set("eventParm", te.parm as u32);
                set("surfType", te.surf_type as u32);
                set("otherEntityNum", te.other);
                set("attackerEntityNum", te.attacker as u32);
                set("weapon", te.weapon as u32);
                set("clientNum", te.client_num as u32);
                // `un1`, the event tables' name for the byte at +212.
                set("un1", te.scale as u32);
                if let Some(q) = te.quake {
                    set("lerp.u.anonymous.data[0]", q.scale.to_bits());
                    set("lerp.u.anonymous.data[1]", q.radius.to_bits());
                    set("lerp.u.anonymous.data[2]", q.duration_ms as u32);
                }
                // `EV_PHYS_EXPLOSION_SPHERE` (57) and `_CYLINDER` (58): `physicsExplosion*`'s inner radius and magnitude;
                // `EV_PHYS_JITTER` (60): `physicsJitter`'s inner radius and
                // pushes (`builtins::cod4_vehicle`); else `playFx`'s angles
                // (`builtins::cod4_script::play_fx`).
                if (event == 57 || event == 58)
                    && let Some([inner, magnitude, _]) = te.origin2
                {
                    set("lerp.u.anonymous.data[0]", inner.to_bits());
                    set("lerp.u.anonymous.data[1]", magnitude.to_bits());
                } else if event == 60
                    && let Some(words) = te.origin2
                {
                    for (k, v) in words.iter().enumerate() {
                        set(&format!("lerp.u.anonymous.data[{k}]"), v.to_bits());
                    }
                } else {
                    for (k, v) in te.origin2.iter().flatten().enumerate() {
                        set(&format!("lerp.apos.trBase[{k}]"), v.to_bits());
                    }
                }
                for (k, v) in te.origin.iter().enumerate() {
                    set(
                        &format!("lerp.pos.trBase[{k}]"),
                        (v.trunc() + 0.0).to_bits(),
                    );
                }
                (e, te.scope)
            })
            .collect()
    }

    /// Who may see each temp entity: the numbers `viewer`'s snapshot leaves
    /// out.
    pub fn hidden_from(&self, viewer: usize) -> Vec<u32> {
        self.rt
            .temp_entities()
            .filter(|(_, te)| !te.scope.admits(viewer))
            .map(|(n, _)| n)
            .collect()
    }

    /// The dropped weapons at rest, where they lie.
    pub fn items_at_rest(&self) -> Vec<Vec3> {
        self.rt
            .host
            .cod4()
            .items
            .iter()
            .filter(|i| i.resting())
            .map(|i| i.base)
            .collect()
    }

    /// [`Combat4::hits`].
    pub fn combat_hits(&self) -> Vec<(usize, usize, u8)> {
        self.combat.hits.since(0).copied().collect()
    }

    /// [`Combat4::splashes`].
    pub fn combat_splashes(&self) -> Vec<(usize, i32)> {
        self.combat.splashes.since(0).copied().collect()
    }

    /// [`Combat4::shots`].
    pub fn combat_shots(&self) -> Vec<(usize, i32, Vec3, Vec3, Vec3)> {
        self.combat.shots.since(0).copied().collect()
    }

    /// `slot`'s playerstate as a pmove one.
    pub fn pm_state(&self, slot: usize) -> Option<vcod_cod4::pmove::PlayerState> {
        Some(vcod_cod4::pmove::PlayerState::from_wire(
            &self.players.get(slot)?.as_ref()?.ps,
        ))
    }

    /// The wire playerstate.
    pub fn wire_state(&self, slot: usize) -> Option<&PlayerState> {
        self.players.get(slot)?.as_ref().map(|p| &p.ps)
    }

    /// The unit direction of the blow behind `slot`'s last `damageEvent`
    /// step, from the attacker toward the body, or `None` for one with
    /// none. Not from `damagePitch`/`damageYaw`: a real direction can
    /// truncate to their 255 none (cod4-combat.md 4).
    pub fn hit_dir(&self, slot: usize) -> Option<Vec3> {
        Vec3::from(self.combat.hit_dir.get(slot).copied()??).try_normalize()
    }
}

/// `finishPlayerDamage`'s numbers (cod4-combat.md 4): `g_knockback`'s
/// default, the body's mass, the push's cap, `pm_time`'s bounds, and the
/// damage timer's ms a point and cap.
const DEFAULT_KNOCKBACK: f32 = 1000.0;
const PLAYER_MASS: f32 = 250.0;
const MAX_KNOCKBACK: i32 = 60;
const KNOCKBACK_TIME_MS: (i32, i32) = (50, 200);
/// `finishPlayerDamage`'s `flinchYawAnim` (`cod4_lnxded` 0x80ac7b5..0x80ac85a,
/// 0x80acdbd..0x80ace25): the blow's `vectoyaw` less the view yaw's whole
/// degrees (the view put in 0..360 first), put in 0..360: 0 from 315 or
/// under 45, 2 to 135, 1 to 225, 3 to 315 (rodata 0x8218dc0..0x8218dc8,
/// 0x820dec0); 0 for a blow with no direction (0x80acad4).
fn flinch_yaw(dir: Option<[f32; 3]>, view_yaw: f32) -> u32 {
    let Some(dir) = dir else {
        return 0;
    };
    let yaw = crate::game::builtins::math::vectoyaw(dir) as f32;
    let view = if view_yaw < 0.0 {
        (f64::from(view_yaw) + 360.0) as f32
    } else {
        view_yaw
    };
    let mut d = f64::from(yaw) - f64::from(view as i32);
    if d < 0.0 {
        d += 360.0;
    }
    match d {
        d if !(45.0..315.0).contains(&d) => 0,
        d if d < 135.0 => 2,
        d if d < 225.0 => 1,
        _ => 3,
    }
}

/// `finishPlayerDamage`'s `damageTimer` (0x80ac787..0x80ac888): the
/// damage times `player_dmgtimer_timePerPoint`, a float product stored and
/// truncated, added on; a sum past `player_dmgtimer_maxTime` (compared as
/// floats) becomes that maximum truncated (cod4-combat.md 4).
pub(crate) fn damage_timer(timer: i32, damage: i32, per_point: f32, max_time: f32) -> i32 {
    let timer = timer.wrapping_add((damage as f32 * per_point) as i32);
    if f64::from(timer) > f64::from(max_time) {
        max_time as i32
    } else {
        timer
    }
}

/// A float dvar as the host's cvars hold it, `default` while unset.
fn cvar_float(cvars: &crate::cvars::Cvars, name: &str, default: f32) -> f32 {
    match cvars.get(name) {
        "" => default,
        v => crate::game::builtins::cvar::atof(v),
    }
}

/// `P_DamageFeedback`'s count cap and how long a count stands.
const MAX_DAMAGE_COUNT: i32 = 127;
const DAMAGE_COUNT_MS: i32 = 500;

/// The push a hit of `damage` from along `dir` gives a body with these
/// `pm_flags` and `eFlags`, added to `velocity`: a share of the damage by
/// stance (0.3 standing, 0.15 crouched, 0.02 prone), truncated and capped,
/// as speed scaled by `g_knockback` over the body's mass, each component
/// summed on the x87 stack and stored once; none on a turret
/// (`cod4_lnxded` 0x80aca21..0x80aca9b). The push, or `None` for none.
pub(crate) fn knockback(
    velocity: &mut [f32; 3],
    pm_flags: u32,
    e_flags: u32,
    damage: i32,
    dir: [f32; 3],
    g_knockback: f32,
) -> Option<i32> {
    use vcod_cod4::pmove::pmf;
    let share = match pm_flags {
        f if f & pmf::PRONE != 0 => 0.02f32,
        f if f & pmf::DUCKED != 0 => 0.15,
        _ => 0.3,
    };
    let push = ((damage as f32 * share) as i32).min(MAX_KNOCKBACK);
    if push == 0 || e_flags & vcod_cod4::pmove::ef::TURRET != 0 {
        return None;
    }
    let speed = f64::from(push) * f64::from(g_knockback) / f64::from(PLAYER_MASS);
    for k in 0..3 {
        velocity[k] = (f64::from(velocity[k]) + f64::from(dir[k]) * speed) as f32;
    }
    Some(push)
}

/// `g_knockback` as the host's cvars hold it.
pub(crate) fn g_knockback(cvars: &crate::cvars::Cvars) -> f32 {
    match cvars.get("g_knockback") {
        "" => DEFAULT_KNOCKBACK,
        v => crate::game::builtins::cvar::atof(v),
    }
}

/// [`knockback`] on `ps`. A push starts the knockback timer, twice the
/// push in ms within its bounds, unless a `pm_time` already runs
/// (cod4-combat.md 4).
fn knock_back(ps: &mut vcod_cod4::pmove::PlayerState, damage: i32, dir: Vec3, g_knockback: f32) {
    let mut v = ps.velocity.to_array();
    let Some(push) = knockback(
        &mut v,
        ps.pm_flags,
        ps.e_flags,
        damage,
        dir.to_array(),
        g_knockback,
    ) else {
        return;
    };
    ps.velocity = Vec3::from(v);
    if ps.pm_time == 0 {
        let (lo, hi) = KNOCKBACK_TIME_MS;
        ps.pm_time = (2 * push).clamp(lo, hi);
        ps.pm_flags |= vcod_cod4::pmove::pmf::TIME_KNOCKBACK;
    }
}

/// The painful landings' events, one a surface (`EV_LANDING_PAIN_DEFAULT`
/// to `_CERAMIC`, 106 to 134): `ClientEvents` (0x80a5841) takes them past
/// its jump table.
const LANDING_PAIN_FIRST: u32 = vcod_cod4::pmove::ev::LANDING_PAIN_FIRST;
const LANDING_PAIN_LAST: u32 = LANDING_PAIN_FIRST + 28;

/// A painful landing's damage off its event parm, the percent
/// `PM_CrashLand` stored, and the body's `stats[2]`, its max health
/// (0x80a5859..0x80a58ae, 0x80a5b22): past 99 the float 1.1 times it, else
/// the float 0.01 times the parm times it, both products on the x87 stack
/// stored to a float and truncated; `None` when the share is 0, which
/// deals nothing. Both products are exact in `f64`.
pub(crate) fn fall_damage(parm: i32, max_health: i32) -> Option<i32> {
    let share = if parm > 99 {
        f64::from(f32::from_bits(0x3f8c_cccd))
    } else {
        f64::from(f32::from_bits(0x3c23_d70a)) * f64::from(parm)
    };
    (share != 0.0).then(|| (share * f64::from(max_health)) as f32 as i32)
}

/// Where a hit came from as `damagePitch` and `damageYaw`: its angles in
/// 256ths of a turn, truncated, or 255 both ways for a hit from nowhere
/// (cod4-combat.md 4).
fn damage_direction(from: Option<[f32; 3]>) -> [u32; 2] {
    let Some(d) = from else {
        return [255; 2];
    };
    let angles = crate::game::builtins::math::vectoangles_1_7(d);
    [angles[0], angles[1]].map(|a| (f64::from(a) / 360.0 * 256.0) as i32 as u32)
}

#[cfg(test)]
impl Cod4Level {
    /// `slot`'s melee swing at the level's time; for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn fire_melee_for_test(&mut self, slot: usize) {
        let now = self.level_time();
        self.fire_melee(slot, now);
    }

    /// `slot`'s cmd raising `EV_LANDING_PAIN_DEFAULT` with `parm`, through
    /// `ClientEvents`; for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn land_hurt_for_test(&mut self, slot: usize, parm: u32) {
        let Some(p) = self.players[slot].as_mut() else {
            return;
        };
        let seq = p.ps.word(ps!("eventSequence"));
        p.ps.set(ps!(4 "events")[(seq & 3) as usize], LANDING_PAIN_FIRST);
        p.ps.set(ps!(4 "eventParms")[(seq & 3) as usize], parm);
        p.ps.set(ps!("eventSequence"), seq + 1);
        let now = self.level_time();
        self.client_events(slot, seq as i32, now);
    }

    /// Applies the queued [`Damage4`]s now; for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn apply_damage_ops_for_test(&mut self) {
        self.apply_damage_ops();
    }

    /// `slot`'s end-frame damage feedback now; for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn damage_feedback_for_test(&mut self, slot: usize) {
        self.damage_feedback(slot);
    }
}

/// `Bullet_GetDamage`: full damage inside `maxDamageRange`,
/// `minDamage` past `minDamageRange`, lerped between.
pub(super) fn bullet_damage(d: &WeaponDef, dist: f32) -> i32 {
    let range = d.min_damage_range - d.max_damage_range;
    if d.damage == d.min_damage || range == 0.0 || dist < d.max_damage_range {
        return d.damage;
    }
    if dist >= d.min_damage_range {
        return d.min_damage;
    }
    let lerp = (dist - d.max_damage_range) / range;
    (f64::from(lerp) * f64::from(d.min_damage) + (1.0 - f64::from(lerp)) * f64::from(d.damage))
        as f32 as i32
}

impl Cod4Level {
    /// Corpse `number`'s anims, born at `born_ms` off client `slot`: the
    /// client's body and character as they stand when it is first asked
    /// for, which is the death's frame (nothing steps a dead client's
    /// body); a corpse a reused slot replaced starts again.
    fn corpse_body(&mut self, number: u32, born_ms: i32, slot: usize) -> Option<&mut CorpseBody4> {
        let fresh = self
            .combat
            .corpses
            .get(&number)
            .is_none_or(|c| c.born_ms != born_ms);
        if fresh {
            // `G_RunCorpseAnimate` builds the DObj with no attachment
            // left out of the traces (`BG_UpdatePlayerDObj`'s mask 0,
            // 0x80ba1a8): the head the live body's `attach` keeps out
            // takes rounds on the corpse.
            let character = Character {
                ignore_collision: 0,
                ..self.rt.client_character(slot)?
            };
            // The clone's tree has no DObj until its first anim update, so
            // the step of that frame passes it by: its live clips hold a
            // frame (cod4-collision.md 3.4.1.8.2).
            let mut body = self.combat.bodies.get(slot)?.clone();
            body.pause(self.frame_time());
            self.combat.corpses.insert(
                number,
                CorpseBody4 {
                    born_ms,
                    character,
                    body,
                    animated: false,
                },
            );
        }
        self.combat.corpses.get_mut(&number)
    }

    /// `G_RunCorpseAnimate`'s `BG_PlayerAnimation` for corpse `number`
    /// off its entity (`f`): its lerp frames a frame on, as a client's
    /// end frame steps a live body's.
    pub(super) fn animate_corpse(&mut self, number: u32, born_ms: i32, f: &BodyFrame) {
        let now = self.level_time();
        let dt = self.frame_time();
        if self.combat.anims().is_none() {
            return;
        }
        let slot = f.client_num as usize;
        if self.corpse_body(number, born_ms, slot).is_none() {
            return;
        }
        let Combat4 { anims, corpses, .. } = &mut self.combat;
        let (Some(Some(set)), Some(c)) = (anims.as_ref(), corpses.get_mut(&number)) else {
            return;
        };
        let at = Times {
            clock_ms: now,
            snapshot_ms: now,
        };
        c.body.animate(
            &set.anims,
            f,
            at,
            dt,
            vcod_common::playerpose::BG_SWING_SPEED,
        );
        c.animated = true;
    }

    /// Corpse `number`'s tree as its traces pose it now
    /// (`PlayerBody::leaves` at node times); for tests.
    #[cfg(test)]
    pub fn corpse_leaves_for_test(
        &mut self,
        number: u32,
    ) -> Option<[(f32, Vec<vcod_common::playerpose::Leaf>); 2]> {
        let c = self
            .shot_corpses()
            .into_iter()
            .find(|c| c.number == number)?;
        let now = self.level_time();
        let src = self.combat.src.clone()?;
        let set = self.combat.anim_set()?;
        let body = &self.combat.corpses.get(&number)?.body;
        body.leaves(set, &*src, &c.frame, now, true)
    }

    /// Client `slot`'s tree as its traces pose it now; for tests.
    #[cfg(test)]
    pub fn player_leaves_for_test(
        &mut self,
        slot: usize,
    ) -> Option<[(f32, Vec<vcod_common::playerpose::Leaf>); 2]> {
        let f = self.body_frame(slot, Vec3::ZERO)?;
        let now = self.level_time();
        let src = self.combat.src.clone()?;
        let set = self.combat.anim_set()?;
        self.combat.bodies[slot].leaves(set, &*src, &f, now, true)
    }

    /// `G_LocationalTrace`'s test of corpse `c`, nearer than `limit`.
    /// Until its first anim update builds its DObj (`BG_UpdatePlayerDObj`,
    /// 0x80ba1c3) `SV_ClipMoveToEntity` finds none (0x817dea3) and sweeps
    /// its box's temp capsule (`CM_TempBoxModel`, 0x817e0dc), which reads
    /// a start inside as a contact at 0; from then on its hit boxes posed by
    /// its anims alone, placed at `r.currentOrigin` and its angles (the
    /// `svFlags` 2 arm, 0x817e169). The struck face's normal is the world's.
    pub(super) fn corpse_trace(
        &mut self,
        c: &super::corpse::ShotCorpse,
        start: Vec3,
        end: Vec3,
        priority: &PriorityMap,
        limit: f32,
    ) -> Option<CorpseHit> {
        let f = &c.frame;
        let slot = f.client_num as usize;
        let posed = self
            .corpse_body(c.number, c.born_ms, slot)
            .is_some_and(|b| b.animated);
        if !posed {
            let body = vcod_common::movetrace::Body {
                entity: c.number,
                origin: f.origin,
                mins: crate::game::corpse::MINS,
                maxs: c.maxs,
                contents: CONTENTS_CORPSE_FRESH,
            };
            let mut t = vcod_common::collision::Trace::clear(end);
            t.fraction = limit;
            vcod_common::movetrace::clip_body_kept(
                &mut t,
                start,
                end,
                Vec3::ZERO,
                Vec3::ZERO,
                &body,
            );
            return (t.hit.is_some() && t.fraction < limit).then_some(CorpseHit {
                fraction: t.fraction,
                normal: t.normal,
                startsolid: t.startsolid,
                hitloc: 0,
            });
        }
        let lo = f.origin + HIT_BROAD_MINS;
        let hi = f.origin + HIT_BROAD_MAXS;
        if !segment_meets_box(start, end, lo, hi, limit) {
            return None;
        }
        let now = self.level_time();
        let src = self.combat.src.clone()?;
        self.combat.anims()?;
        let character = self.combat.corpses.get(&c.number)?.character.clone();
        let rig = self.combat.rig(&character)?;
        let Combat4 { anims, corpses, .. } = &self.combat;
        let set = anims.as_ref()?.as_deref()?;
        let body = corpses.get(&c.number)?;
        let pose = pose4(&body.body, &rig, set, &src, f, now);
        let angles = Vec3::from(f.angles);
        let placed = if angles.x == 0.0 && angles.z == 0.0 {
            placed_at(f.origin, angles.y)
        } else {
            glam::Mat4::from_rotation_translation(
                vcod_common::turretpose::angles_quat(f.angles),
                f.origin,
            )
        };
        let h = trace_pose(
            &rig.skeleton,
            &pose,
            None,
            &placed,
            start,
            end,
            priority,
            limit,
        )?;
        Some(CorpseHit {
            fraction: h.fraction,
            normal: entity_normal_at(angles, h.normal),
            startsolid: h.start_solid,
            hitloc: h.hit_location,
        })
    }
}

/// A round's contact with a corpse ([`Cod4Level::corpse_trace`]): how far
/// along, the face's normal in the world, whether it started inside and
/// the hit location (none on the capsule).
pub(super) struct CorpseHit {
    pub fraction: f32,
    pub normal: Vec3,
    pub startsolid: bool,
    pub hitloc: u8,
}

/// A fresh corpse's contents (`clonePlayer`, 0x80ad1d8).
pub(super) const CONTENTS_CORPSE_FRESH: u32 = 0x400_4000;

#[cfg(test)]
mod tests {
    use super::*;

    /// The knife meets a model-less script model as `SV_PointTraceToEntity`'s
    /// box arm does (0x817dd6a): a point at its origin, met by the middle ray
    /// through it and by none 0.5 aside (cod4-collision.md 3.4.1.6).
    #[test]
    fn a_knife_meets_a_bare_script_model_only_through_its_origin() {
        // Open air over the map's middle, clear of the probe's models.
        let eye = Vec3::new(429.0, 326.0, 1540.0);
        for (aside, met) in [(0.0, true), (0.5, false)] {
            let at = eye + Vec3::new(30.0, aside, 0.0);
            let Some((mut level, id)) = super::super::entity_damage::bare_point_level_for_test(at)
            else {
                return;
            };
            let axes = [Vec3::X, Vec3::NEG_Y, Vec3::Z];
            let contact = level.melee_contact(0, eye, axes, &HashMap::new());
            let number = contact.and_then(|(_, _, m)| m).map(|(n, _)| n);
            assert_eq!(number, met.then_some(id.0), "{aside}");
        }
    }

    /// The melee's ends as the 64-bit stack forms them (0x80a24a3..0x80a2503):
    /// every input of the grid lands on `F80`'s answer, and the float form
    /// parts on some.
    #[test]
    fn the_melee_ends_round_once() {
        use vcod_common::x87::F80;
        let f = F80::from_f32;
        let mut parted = false;
        for i in 0..64 {
            let k = i as f32;
            let eye = Vec3::new(k * 37.123 - 900.0, 411.7 - k * 11.77, 40.0 + k * 0.913);
            let axis =
                vcod_common::x87::angle_vectors_libm(Vec3::new(k * 1.7 - 50.0, k * 5.9, 0.0));
            let ends = melee_ends(eye, axis);
            for (end, [x, y]) in ends.iter().zip(MELEE_OFFSETS) {
                for c in 0..3 {
                    let kept = f(MELEE_RANGE) * f(axis[0][c])
                        + f(eye[c])
                        + f(MELEE_WIDTH) * f(x) * f(axis[1][c])
                        + f(MELEE_HEIGHT) * f(y) * f(axis[2][c]);
                    assert_eq!(end[c].to_bits(), kept.to_f32().to_bits(), "{i} {c}");
                }
                let floats = eye
                    + axis[0] * MELEE_RANGE
                    + axis[1] * (MELEE_WIDTH * x)
                    + axis[2] * (MELEE_HEIGHT * y);
                parted |= floats != *end;
            }
        }
        assert!(parted);
    }

    /// cod4-combat.md 16: 1.1 of max health past 99, else the parm's
    /// share rounded once, as a float, so 25 of 100 deals 25 (1.1d's
    /// unrounded product deals 24); 0 deals nothing.
    #[test]
    fn fall_damage_is_1_7s_share_of_max_health() {
        for (parm, max, damage) in [
            (25, 100, Some(25)),
            (13, 100, Some(13)),
            (50, 30, Some(15)),
            (99, 100, Some(99)),
            (100, 100, Some(110)),
            (255, 30, Some(33)),
            (0, 100, None),
        ] {
            assert_eq!(fall_damage(parm, max), damage, "{parm} of {max}");
        }
    }

    /// `flinchYawAnim` off the blow's yaw less the view's whole degrees:
    /// 0 from 315 or under 45, 2 to 135, 1 to 225, 3 to 315, and 0 with
    /// no direction (cod4-combat.md 4).
    #[test]
    fn the_flinch_takes_its_bucket_off_the_whole_degrees() {
        let east = Some([1.0, 0.0, 0.0]);
        let at = |view: f32| flinch_yaw(east, view);
        // The view yaw goes into 0..360, then loses its fraction.
        assert_eq!(at(0.0), 0);
        assert_eq!(at(-45.0), 2);
        assert_eq!(at(-135.0), 1);
        assert_eq!(at(-225.0), 3);
        assert_eq!(at(45.0), 0);
        assert_eq!(at(46.0), 3);
        assert_eq!(at(45.9), 0);
        assert_eq!(at(-45.5), 2);
        assert_eq!(flinch_yaw(None, 90.0), 0);
        assert_eq!(flinch_yaw(Some([0.0, 1.0, 0.0]), 0.0), 2);
    }

    /// The damage times the ms a point, truncated, added on; past the cap
    /// the cap itself, truncated.
    #[test]
    fn the_damage_timer_adds_and_caps_as_floats() {
        assert_eq!(damage_timer(0, 10, 50.0, 1000.0), 500);
        assert_eq!(damage_timer(0, 7, 33.3, 1000.0), 233);
        assert_eq!(damage_timer(900, 10, 50.0, 1000.0), 1000);
        assert_eq!(damage_timer(900, 10, 50.0, 999.9), 999);
        assert_eq!(damage_timer(900, 0, 50.0, 999.9), 900);
    }

    /// The push's share by stance, truncated and capped at 60, as speed
    /// `g_knockback` over the 250 of mass; none on a turret or for a push
    /// that truncates to 0.
    #[test]
    fn the_knockback_takes_its_share_by_stance() {
        use vcod_cod4::pmove::{ef, pmf};
        let push = |flags: u32, e_flags: u32, damage: i32| {
            let mut v = [0.0, 0.0, 10.0];
            let p = knockback(&mut v, flags, e_flags, damage, [1.0, 0.0, 0.0], 1000.0);
            (p, v)
        };
        assert_eq!(push(0, 0, 100), (Some(30), [120.0, 0.0, 10.0]));
        assert_eq!(push(pmf::DUCKED, 0, 100), (Some(15), [60.0, 0.0, 10.0]));
        assert_eq!(
            push(pmf::PRONE | pmf::DUCKED, 0, 100),
            (Some(2), [8.0, 0.0, 10.0])
        );
        assert_eq!(push(0, 0, 1000), (Some(60), [240.0, 0.0, 10.0]));
        assert_eq!(push(pmf::PRONE, 0, 30), (None, [0.0, 0.0, 10.0]));
        assert_eq!(push(0, ef::TURRET & 0x100, 100), (None, [0.0, 0.0, 10.0]));
    }

    /// `damagePitch` and `damageYaw` in 256ths of a turn, 255 both for a
    /// blow from nowhere.
    #[test]
    fn the_damage_direction_packs_256ths_of_a_turn() {
        assert_eq!(damage_direction(None), [255, 255]);
        assert_eq!(damage_direction(Some([0.0, 1.0, 0.0])), [0, 64]);
        assert_eq!(damage_direction(Some([-1.0, 0.0, 0.0])), [0, 128]);
        assert_eq!(damage_direction(Some([0.0, 0.0, -1.0])), [64, 0]);
        assert_eq!(damage_direction(Some([0.0, 0.0, 1.0])), [192, 0]);
    }

    #[test]
    fn the_disc_draw_stays_in_the_unit_disc() {
        for t in [1, 47950, 48000, 123_456] {
            let (x, y) = random_dir(t);
            assert!(x * x + y * y <= 1.0, "{t}: {x} {y}");
        }
    }

    /// A level-long log keeps its newest entries and its count, so a reader
    /// past the dropped ones still gets exactly what is new.
    #[test]
    fn a_tail_keeps_the_newest_and_counts_them_all() {
        let mut t = Tail::default();
        for i in 0..Tail::<usize>::CAP + 5 {
            t.push(i);
        }
        assert_eq!(t.total(), Tail::<usize>::CAP + 5);
        assert_eq!(t.since(0).count(), Tail::<usize>::CAP);
        assert_eq!(t.since(0).next(), Some(&5));
        let last: Vec<_> = t.since(Tail::<usize>::CAP + 3).copied().collect();
        assert_eq!(last, [Tail::<usize>::CAP + 3, Tail::<usize>::CAP + 4]);
        assert_eq!(t.since(t.total()).count(), 0);
    }
}
