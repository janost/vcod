//! Bullets, swings and what they hit: means of death, the hit-location
//! table, the box partition a hit point resolves to, and the two attacks
//! themselves (`docs/research/cod11-combat.md`, sections 2 to 4).

use crate::engine::core::LibcRand;
use crate::game::builtins::math::MathRounding;
use crate::game::hitrig::HitRigs;
use crate::game::temp_entity::{Scope, TempEntity};
use crate::spectate::ClientSim;
use glam::{Quat, Vec3};
use vcod_common::animtree::PlayerAnims;
use vcod_common::asset_source::AssetSource;
use vcod_common::bonetrace::{
    BoneWorlds, PriorityMap, bone_trace_in, into_frame_kept, into_frame_stored,
};
use vcod_common::collision::{CONTENTS_GLASS, CollisionWorld, sound_material};
use vcod_common::net::events::dir_to_byte;
use vcod_common::net::protocol::{ENTITYNUM_NONE, ENTITYNUM_WORLD};
use vcod_common::patch::Arith;
use vcod_common::playerpose::pose_player;
use vcod_common::pmove::weapon::{SpreadStance, hip_spread_min};
use vcod_common::pmove::{MoveRules, PlayerState};
use vcod_common::weapon::WeaponDef;
use vcod_gsc::EntId;

/// The 25 names, in the order of the pointer table at `.so` file offset
/// `0x7cda0` (`docs/research/cod11-hud-protocol.md` section 2). The index is
/// the enum value the obituary encodes.
pub const MOD_NAMES: [&str; 25] = [
    "MOD_UNKNOWN",
    "MOD_PISTOL_BULLET",
    "MOD_RIFLE_BULLET",
    "MOD_GRENADE",
    "MOD_GRENADE_SPLASH",
    "MOD_PROJECTILE",
    "MOD_PROJECTILE_SPLASH",
    "MOD_MELEE",
    "MOD_HEAD_SHOT",
    "MOD_MORTAR",
    "MOD_MORTAR_SPLASH",
    "MOD_KICKED",
    "MOD_GRABBER",
    "MOD_DYNAMITE",
    "MOD_DYNAMITE_SPLASH",
    "MOD_AIRSTRIKE",
    "MOD_WATER",
    "MOD_SLIME",
    "MOD_LAVA",
    "MOD_CRUSH",
    "MOD_TELEFRAG",
    "MOD_FALLING",
    "MOD_SUICIDE",
    "MOD_TRIGGER_HURT",
    "MOD_EXPLOSIVE",
];

/// The seven means of death the obituary sends as `0x80 | mod` instead of a
/// weapon index; every other one sends the weapon's configstring 7 index
/// (hud protocol doc section 2, "Which deaths get the `0x80` flag").
pub const MOD_FLAGGED: [i32; 7] = [7, 8, 16, 17, 19, 21, 22];

/// Atoms intern exactly, not folded; every stock call site spells the name the way the table does.
pub fn mod_index(name: &str) -> Option<i32> {
    MOD_NAMES.iter().position(|n| *n == name).map(|i| i as i32)
}

/// `iDFlags`, as `_callbacksetup.gsc` defines them for the damage callback.
pub const DFLAG_RADIUS: i32 = 1;
pub const DFLAG_NO_ARMOR: i32 = 2;
pub const DFLAG_NO_KNOCKBACK: i32 = 4;
pub const DFLAG_NO_TEAM_PROTECTION: i32 = 8;
pub const DFLAG_NO_PROTECTION: i32 = 16;
pub const DFLAG_PASSTHRU: i32 = 32;

/// The 19 hit locations in retail's index order, the pointer table at `.so`
/// `0x7DD20` (combat doc, section 3).
pub const HITLOC_NAMES: [&str; 19] = [
    "none",
    "helmet",
    "head",
    "neck",
    "torso_upper",
    "torso_lower",
    "right_arm_upper",
    "left_arm_upper",
    "right_arm_lower",
    "left_arm_lower",
    "right_hand",
    "left_hand",
    "right_leg_upper",
    "left_leg_upper",
    "right_leg_lower",
    "left_leg_lower",
    "right_foot",
    "left_foot",
    "gun",
];

/// The pak file `G_ParseHitLocDmgTable` reads, and its header.
const HITLOC_TABLE_PATH: &str = "info/mp_lochit_dmgtable";
const HITLOC_TABLE_HEADER: &str = "LOCDMGTABLE";

/// `g_fHitLocDamageMult`: one damage multiplier per hit location, indexed
/// like `HITLOC_NAMES`.
#[derive(Clone, Debug, PartialEq)]
pub struct HitLocTable {
    mult: [f32; 19],
}

impl Default for HitLocTable {
    /// The state the parser overwrites: every location at 1, `gun` at 0
    /// (combat doc, section 3.5).
    fn default() -> Self {
        let mut mult = [1.0; 19];
        mult[18] = 0.0;
        HitLocTable { mult }
    }
}

impl HitLocTable {
    /// The shipped table out of the paks. Retail `Com_Error`s on a missing or
    /// malformed file and never starts; a server here keeps serving on the
    /// all-ones default and says so.
    pub fn load(fs: &dyn AssetSource) -> HitLocTable {
        let Some(bytes) = fs.read(HITLOC_TABLE_PATH) else {
            log::error!(
                "{HITLOC_TABLE_PATH} not in the mounted paks; every hit location does full damage"
            );
            return HitLocTable::default();
        };
        match HitLocTable::parse(&vcod_common::text::latin1(&bytes)) {
            Ok(t) => t,
            Err(e) => {
                log::error!("{HITLOC_TABLE_PATH}: {e}; every hit location does full damage");
                HitLocTable::default()
            }
        }
    }

    /// `LOCDMGTABLE\name\mult\name\mult...`, an Info string behind a header.
    /// A name the table has no row for is an error, as retail's parse spec
    /// makes it; a location the file leaves out keeps the default.
    pub fn parse(text: &str) -> Result<HitLocTable, String> {
        let body = text
            .trim()
            .strip_prefix(HITLOC_TABLE_HEADER)
            .ok_or_else(|| "does not appear to be a hitloc damage table".to_string())?;
        let mut table = HitLocTable::default();
        let mut fields = body.split('\\').skip(1);
        while let Some(name) = fields.next() {
            let value = fields
                .next()
                .ok_or_else(|| format!("{name} has no value"))?;
            let i = HITLOC_NAMES
                .iter()
                .position(|n| *n == name)
                .ok_or_else(|| format!("{name} is not a hit location"))?;
            table.mult[i] = value
                .trim()
                .parse()
                .map_err(|_| format!("{name}: {value:?} is not a number"))?;
        }
        Ok(table)
    }

    /// The multiplier for a location name; an unknown name is `none`, which
    /// is what `G_GetHitLocationIndexFromString` returns for one.
    pub fn multiplier(&self, name: &str) -> f32 {
        let i = HITLOC_NAMES.iter().position(|n| *n == name).unwrap_or(0);
        self.mult[i]
    }
}

/// `bulletPriorityMap` and `riflePriorityMap`, the two 19-byte tables the
/// engine ranks bone candidates with (combat doc, 2.3). A `rifleBullet`
/// weapon takes the second, everything else the first.
pub const BULLET_PRIORITY: PriorityMap = [1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 0];
pub const RIFLE_PRIORITY: PriorityMap = [1, 9, 9, 9, 8, 7, 6, 6, 6, 6, 5, 5, 4, 4, 4, 4, 3, 3, 0];

/// What the locational trace needs beyond the shot itself: the paks to load a
/// victim's models out of, the animtree its clip names come from, and the rig
/// cache. Without one a hit still lands, at hit location `none`.
pub struct BoneTraceCtx<'a> {
    pub fs: &'a dyn vcod_common::asset_source::AssetSource,
    pub anims: &'a PlayerAnims,
    pub rigs: &'a mut HitRigs,
    /// serverTime the shot is posed at.
    pub now_ms: i32,
    /// `GameHost::dobj_posed`, for a script trace: a bone the frame already
    /// posed keeps that pose, and the trace stamps every other one at
    /// `now_ms` (movers doc 15.9).
    pub posed: &'a mut [DobjStamps],
    /// The server build's float arithmetic: 1.5b's and UO's store every
    /// step of the trace (combat doc 3.1.1).
    pub arith: Arith,
    /// The bodies this context posed. Its hold on `posed` keeps their stamps, and its caller hands
    /// every trace the same [`BodyPose`]s.
    pub poses: Vec<PosedBody>,
}

/// A body's bones as its stamp has them, about its own origin.
pub struct PosedBody {
    slot: usize,
    /// What the pose was built under, besides the [`BodyPose`].
    stamps: Option<DobjStamps>,
    skel: std::rc::Rc<vcod_common::skeleton::Skeleton>,
    worlds: BoneWorlds,
    /// [`body_frame`] of `r.currentAngles`, and `AnglesToAxis`' rounding of it.
    frame: Quat,
    axis_stored: [Vec3; 3],
}

impl<'a> BoneTraceCtx<'a> {
    /// The context when the host has paks and an animtree; `posed` is
    /// `GameHost::dobj_posed`, which every engine and script trace stamps.
    pub fn of(
        fs: Option<&'a vcod_common::pk3::Pk3Fs>,
        anims: Option<&'a PlayerAnims>,
        rigs: &'a mut HitRigs,
        now_ms: i32,
        posed: &'a mut [DobjStamps],
        arith: Arith,
    ) -> Option<Self> {
        Some(Self {
            fs: fs?,
            anims: anims?,
            rigs,
            now_ms,
            posed,
            arith,
            poses: Vec::new(),
        })
    }

    /// The context with an earlier one's `poses` of the same [`BodyPose`]s, less each body stamped
    /// anew or turned since.
    pub fn keeping(mut self, mut poses: Vec<PosedBody>) -> Self {
        poses.retain(|p| self.posed.get(p.slot) == p.stamps.as_ref());
        self.poses = poses;
        self
    }
}

/// `r.currentAngles` as a rotation, each angle turned to radians by the
/// double `pi / 180` and rounded to a float, as `AngleVectors` does
/// (`x87::radians`).
pub fn body_frame(angles: [f32; 3]) -> Quat {
    let [p, y, r] = angles.map(vcod_common::x87::radians);
    Quat::from_euler(glam::EulerRot::ZYX, y, p, r)
}

/// One client's skeleton under the current stamp and his `r.currentAngles`. Each build that finds a
/// bone missing runs the controller hook, which on 1.5 and UO eases the controls one more step from
/// the last build's (coduo-vehicles.md 13.7, "The glide back"; movers doc 15).
#[derive(Clone, Default, Debug, PartialEq)]
pub struct DobjStamps {
    /// Each bone's posing time and build.
    bones: Vec<Option<(i32, usize)>>,
    /// The controls each build posed with.
    builds: Vec<Option<vcod_common::playerpose::Controllers>>,
    /// The controls the last build eased to (the record's `+0x408` block),
    /// kept across stamps: the next build eases on from them.
    record: Option<vcod_common::playerpose::Controllers>,
    /// `r.currentAngles`, degrees: what places his DObj for a trace or a tag (combat doc 3.7) and
    /// what his script `angles` reads and writes. Each cmd writes `(0, view yaw, 0)` (0x405e2);
    /// `SetClientViewAngle` (0x4209f) and `Scr_SetAngles` (0x5c660) write all three.
    angles: [f32; 3],
}

impl DobjStamps {
    /// A new stamp: every bone goes unposed, the record stays.
    pub fn clear(&mut self) {
        self.bones.clear();
        self.builds.clear();
    }

    /// A new client in the slot: no record either.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Stamps each bone of `want` the stamp has not posed with `now_ms`
    /// under a new build (one hook run), and returns every `want` bone's
    /// stamp in order.
    pub fn stamp(
        &mut self,
        n_bones: usize,
        want: &[usize],
        now_ms: i32,
        pose: &BodyPose,
    ) -> Vec<(i32, usize)> {
        self.bones.resize(n_bones, None);
        if want.iter().any(|&b| self.bones[b].is_none()) {
            let build = self.builds.len();
            // `pose.eased` is the record as the last end frame took it; 1.1
            // (`None`) sets its controls outright.
            let last = match self.builds.last() {
                Some(last) => *last,
                None => pose.eased.and(self.record.or(pose.eased)),
            };
            let controls = last.map(|mut c| {
                if let Some(target) = pose.target_controllers() {
                    c.ease_toward(&target, pose.ease_ms);
                }
                c
            });
            if controls.is_some() {
                self.record = controls;
            }
            self.builds.push(controls);
            for &b in want {
                self.bones[b].get_or_insert((now_ms, build));
            }
        }
        want.iter()
            .map(|&b| self.bones[b].expect("stamped"))
            .collect()
    }

    pub fn inputs<'a>(
        &self,
        pose: &'a BodyPose,
        anims: &'a PlayerAnims,
        now_ms: i32,
        build: usize,
    ) -> vcod_common::playerpose::PoseInputs<'a> {
        let mut inputs = pose.pose_inputs(anims, now_ms);
        if let Some(c) = self.builds.get(build).copied().flatten() {
            inputs.controllers = Some(c);
        }
        inputs
    }

    /// `r.currentAngles`, degrees.
    pub fn angles(&self) -> [f32; 3] {
        self.angles
    }

    pub fn set_angles(&mut self, angles: [f32; 3]) {
        self.angles = angles;
    }

    /// The rotation a trace or a tag poses the body in.
    pub fn frame(&self) -> Quat {
        body_frame(self.angles)
    }

    /// [`Self::frame`]'s axes as `AnglesToAxis` rounds them.
    pub fn axis_stored(&self) -> [Vec3; 3] {
        vcod_common::x87::angles_to_axis(self.angles.into())
    }

    /// The controls the last build eased to, which the end frame's record
    /// takes (`ClientSim::keep_eased`).
    pub fn record(&self) -> Option<vcod_common::playerpose::Controllers> {
        self.record
    }
}

/// Who `G_Damage` is handed as the attacker; a field that can hold NULL
/// takes an `Option` (combat doc 13.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attacker {
    /// A client's slot.
    Client(usize),
    /// An entity with no client: a UO vehicle, which its shell's fuse blast
    /// is charged to, or a CoD4 helicopter.
    Entity(EntId),
    /// No client and not NULL: a slot `G_FreeEntity` memset, or
    /// `g_entities[1023]`, which nothing spawns. Its `s.number` reads 0, so
    /// `Scr_AddEntity` pushes entity 0.
    Unspawned,
    /// `g_entities[ENTITYNUM_WORLD]`: a blast the world set off.
    World,
}

impl Attacker {
    /// The client slot, when the attacker is a client.
    pub fn client(self) -> Option<usize> {
        match self {
            Attacker::Client(slot) => Some(slot),
            _ => None,
        }
    }

    /// The number of a client or an entity.
    pub fn number(self) -> Option<u32> {
        match self {
            Attacker::Client(slot) => Some(slot as u32),
            Attacker::Entity(id) => Some(id.0),
            Attacker::Unspawned | Attacker::World => None,
        }
    }

    /// A CoD2 attacker slot, where an ownerless missile charges
    /// `ENTITYNUM_NONE`: NULL for that, else the client.
    pub fn of_slot(slot: usize) -> Option<Attacker> {
        (slot != ENTITYNUM_NONE as usize).then_some(Attacker::Client(slot))
    }
}

/// One player hit, ready for `CodeCallback_PlayerDamage`.
#[derive(Clone, Debug)]
pub struct Hit {
    pub victim: usize,
    /// `None` for NULL: a missile's whose thrower left.
    pub attacker: Option<Attacker>,
    /// The entity the damage came out of, when it is not the attacker
    /// himself: a blast names the missile that went off. `None` on a bullet
    /// and a swing, where the two are the same.
    pub inflictor: Option<EntId>,
    pub damage: i32,
    pub dflags: i32,
    pub mod_: &'static str,
    pub weapon: String,
    pub point: [f32; 3],
    /// The shot's forward, which is the direction `G_Damage` is handed
    /// (combat doc, section 2.4, step 4).
    pub dir: [f32; 3],
    pub hitloc: &'static str,
}

/// The two clients a damage call names, by field so a caller cannot swap
/// them. CoD2's ownerless missile charges `ENTITYNUM_NONE` (1023).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parties {
    pub victim: usize,
    pub attacker: usize,
}

/// One thing an attack does to the frame.
pub enum Effect {
    /// A wall impact or a swing's hit or miss event. A bullet's flesh
    /// impacts are `finishPlayerDamage`'s ([`flesh_impacts`]).
    Impact(TempEntity),
    /// A player struck, for `CodeCallback_PlayerDamage`.
    Hit(Hit),
    /// An entity with no client struck (a UO vehicle), for its `G_Damage`.
    EntityHit(EntityHit),
    /// A leg's `G_CheckHitTriggerDamage`, run before anything the leg
    /// struck takes its damage (combat doc 14.8).
    TriggerSweep(TriggerSweep),
}

/// One segment `G_CheckHitTriggerDamage` walks: the leg's start to where
/// its trace stopped, the leg's damage before any falloff, its means of
/// death.
#[derive(Clone, Copy, Debug)]
pub struct TriggerSweep {
    /// `None` charges the world.
    pub attacker: Option<Attacker>,
    pub start: Vec3,
    pub end: Vec3,
    pub damage: i32,
    pub mod_: &'static str,
}

/// A round's `G_Damage` on an entity with no client: the falloff's damage,
/// the shot's forward as the direction (combat doc 2.4, step 4).
#[derive(Clone, Debug)]
pub struct EntityHit {
    pub target: EntId,
    /// `None` charges the world.
    pub attacker: Option<Attacker>,
    /// The round's own inflictor when it is not the attacker: a vehicle's
    /// gun's vehicle.
    pub inflictor: Option<EntId>,
    pub damage: i32,
    pub dflags: i32,
    pub mod_: &'static str,
    pub point: [f32; 3],
    pub dir: [f32; 3],
}

/// What a swing or one leg of a round ([`Bullet::leg`]) did, in retail's order (combat doc 2.4,
/// 2.5): a caller applies these in sequence, so the callback's temp entities number after them.
#[derive(Default)]
pub struct ShotResult {
    pub effects: Vec<Effect>,
    /// The shootable grenades a round damaged, for `G_GrenadeDie`.
    pub struck: Vec<EntId>,
}

/// An entity with no client a round stops on, UO's shootable grenade: its
/// box, and the client whose traces still pass it (its `r.ownerNum`).
#[derive(Clone, Copy, Debug)]
pub struct ShotTarget {
    pub id: EntId,
    pub lo: Vec3,
    pub hi: Vec3,
    pub owner: Option<usize>,
}

impl ShotResult {
    pub fn impacts(&self) -> impl Iterator<Item = &TempEntity> {
        self.effects.iter().filter_map(|e| match e {
            Effect::Impact(te) => Some(te),
            Effect::Hit(_) | Effect::EntityHit(_) | Effect::TriggerSweep(_) => None,
        })
    }

    pub fn hits(&self) -> impl Iterator<Item = &Hit> {
        self.effects.iter().filter_map(|e| match e {
            Effect::Hit(h) => Some(h),
            Effect::Impact(_) | Effect::EntityHit(_) | Effect::TriggerSweep(_) => None,
        })
    }
}

use vcod_common::net::event_ids::EV_BULLET_HIT_CLIENT_LARGE;
use vcod_common::net::event_ids::EV_BULLET_HIT_CLIENT_SMALL;
use vcod_common::net::event_ids::EV_BULLET_HIT_LARGE;
use vcod_common::net::event_ids::EV_BULLET_HIT_SMALL;
/// The flesh `surfType` (combat doc 4.5).
const SURF_FLESH: i32 = 7;
use vcod_common::clipmap::{SURF_NOIMPACT, SURF_SKY};
/// How far a bullet travels on 1.1 and 1.5: `muzzle + forward * 8192`
/// (combat doc, 2.2).
pub const BULLET_RANGE: f32 = 8192.0;
/// UO's `BG_Bullet_Endpos` (game.mp.uo 0x3011c) runs 10000 out, for every
/// `Bullet_Fire` and the artillery strike (combat doc, 2.2).
pub const UO_BULLET_RANGE: f32 = 10_000.0;

/// The deepest `Bullet_Fire_Extended` recursion that still traces; the
/// first call is depth 0 (combat doc, 2.3).
const MAX_BULLET_DEPTH: u8 = 12;
/// A glass leg's next start is `0.25 / d` past the pane along the ray, where
/// `d` is the cosine off the pane's normal, and none under 0.125
/// (`.rodata 0x79c64` and `0x79c60`, combat doc 2.4, step 3).
const GLASS_NUDGE: f32 = 0.25;
const GLASS_MIN_COS: f32 = 0.125;

/// The aim block's wire-convention degrees as the sim's radians: yaw as is,
/// pitch negated (positive down on the wire, up in the sim).
pub fn aim_radians(aim: [f32; 2]) -> (f32, f32) {
    (aim[1].to_radians(), -aim[0].to_radians())
}

/// The cone's half-angle in degrees (combat doc 2.1): the hip minimum blended toward
/// `hipSpreadMax`, or the same blend from `adsSpread` off a settled sight. `ads` is `fWeaponPosFrac
/// == 1.0`, not the usercmd's sight bit: the hip cone holds until the sight lands.
fn spread_deg(def: &WeaponDef, sim: &ClientSim, ads: bool, stance: &SpreadStance) -> f32 {
    let scale = sim.spread_frac;
    let min = if ads {
        def.ads_spread
    } else {
        hip_spread_min(def, stance)
    };
    min + (def.hip_spread_max - min) * scale
}

/// [`spread_deg`] from the hip for a shot `sim` fires on its next cmd,
/// standing as it stands now.
pub(crate) fn hip_spread_now(def: &WeaponDef, sim: &ClientSim) -> f32 {
    spread_deg(def, sim, false, &SpreadStance::of(&sim.ps, 0, 0))
}

/// [`hip_spread_now`] once his cone has decayed to its least.
pub(crate) fn hip_spread_rest(def: &WeaponDef, sim: &ClientSim) -> f32 {
    hip_spread_min(def, &SpreadStance::of(&sim.ps, 0, 0))
}

/// `gunrandom` (combat doc, 2.2): a point in the unit disc with the radius
/// drawn uniformly, so the cone is denser at its centre.
pub(crate) fn gun_random(rng: &mut LibcRand) -> (f32, f32) {
    let angle = rng.unit() * std::f32::consts::TAU;
    let radius = rng.unit();
    (radius * angle.cos(), radius * angle.sin())
}

/// Ray-vs-box: the entry fraction along `start..end`, if the segment crosses
/// the box at all.
pub(crate) fn ray_box(start: Vec3, end: Vec3, lo: Vec3, hi: Vec3) -> Option<f32> {
    let d = end - start;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for axis in 0..3 {
        if d[axis].abs() < 1e-6 {
            if start[axis] < lo[axis] || start[axis] > hi[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / d[axis];
        let (mut a, mut b) = (
            (lo[axis] - start[axis]) * inv,
            (hi[axis] - start[axis]) * inv,
        );
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        t0 = t0.max(a);
        t1 = t1.min(b);
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

/// A bullet's means of death and damage flags, off the weapon file's `rifleBullet` (combat doc
/// 2.4). The stock bolt-actions spell it `0`, so a kar98k logs `MOD_PISTOL_BULLET`.
fn bullet_mod(rifle_bullet: bool) -> (&'static str, i32) {
    if rifle_bullet {
        ("MOD_RIFLE_BULLET", DFLAG_PASSTHRU)
    } else {
        ("MOD_PISTOL_BULLET", 0)
    }
}

/// Where a shot, a swing or a throw starts (combat doc 2.1): 1.1 truncates the origin toward zero,
/// adds the eye and the lean, and truncates again; 1.5 and UO never truncate ([`muzzle_point_in`]).
pub fn muzzle_point(ps: &PlayerState) -> Vec3 {
    muzzle_point_in(ps, None)
}

/// [`muzzle_point`] with what UO's deployed LMG traces its muzzle against. On 1.5 and UO it is
/// `CalcMuzzlePoint` (1.5 0x7e91f, UO 0x7b8ea; combat doc 2.1, "United Offensive and 1.5"), kept 8
/// over the feet.
pub fn muzzle_point_in(ps: &PlayerState, world: Option<MuzzleWorld<'_>>) -> Vec3 {
    if !ps.rules.v15() {
        // `G_AddLean`, the offset `PlayerState::view` adds, on the snapped
        // origin.
        let eye = ps.origin.trunc() + Vec3::Z * ps.view_height();
        return vcod_common::pmove::aim::add_lean(eye, ps.yaw, ps.lean, Arith::Kept).trunc();
    }
    let o = ps.origin;
    let uo = ps.rules == MoveRules::Uo;
    let eye = if uo && ps.seat.is_some() {
        UO_SEAT_MUZZLE_HEIGHT
    } else {
        ps.view_height()
    };
    let mut p = Vec3::new(o.x, o.y, o.z + eye);
    if ps.mounted.is_some() {
        return p;
    }
    if uo && ps.deployed() {
        p = bipod_muzzle(ps, world, p);
    }
    p = vcod_common::pmove::aim::add_muzzle_bob(ps, p);
    p = vcod_common::pmove::aim::add_lean(p, ps.yaw, ps.lean, Arith::Stored);
    p.z = p.z.max(o.z + MUZZLE_FLOOR);
    p
}

/// UO's muzzle height over a seated rider's origin (game rodata 0xa5f88).
const UO_SEAT_MUZZLE_HEIGHT: f32 = 28.0;
/// How far over the feet 1.5's and UO's muzzle stays (1.5 rodata 0x8f1c4,
/// UO 0xa5f90).
const MUZZLE_FLOOR: f32 = 8.0;
/// UO's deployed-LMG muzzle trace reach (rodata 0xa5f8c).
const BIPOD_MUZZLE_REACH: f32 = 19.0;

/// The world and the box entities UO's bipod muzzle trace meets: each
/// linked script model whose contents meet its mask 0x11, as its temp box
/// (`GameHost::muzzle_boxes`).
#[derive(Clone, Copy)]
pub struct MuzzleWorld<'a> {
    pub world: &'a CollisionWorld,
    pub boxes: &'a [vcod_common::movetrace::ClipBox],
}

/// The mask of UO's bipod muzzle trace (game.mp.uo 0x7ba74).
pub const BIPOD_MUZZLE_MASK: i32 = 0x11;

/// UO's `CalcMuzzlePoint` arm for an LMG on its bipod (0x7b9b6): an 8-unit box traced from the
/// muzzle 19 forward along `proneDirection` under mask 0x11, the muzzle moved to where it stops
/// unless it is all solid.
fn bipod_muzzle(ps: &PlayerState, world: Option<MuzzleWorld<'_>>, muzzle: Vec3) -> Vec3 {
    let Some(w) = world else {
        return muzzle;
    };
    let yaw = ps.prone_direction.to_radians();
    let end = muzzle + Vec3::new(yaw.cos(), yaw.sin(), 0.0) * BIPOD_MUZZLE_REACH;
    let half = Vec3::splat(8.0);
    let tr = vcod_common::movetrace::MoveWorld::bare(w.world)
        .with_clip_boxes(w.boxes)
        .box_trace(muzzle, end, -half, half, BIPOD_MUZZLE_MASK as u32);
    if tr.allsolid { muzzle } else { tr.endpos }
}

/// A player's shot from the eye with spread (combat doc 2, 3); `None` when the shooter has no sim.
/// `ads`: the sight is fully up. `aim`: `ClientSim::aim_angles`, down a sight the swayed gun.
/// `muzzle_boxes`: what a UO bipod's muzzle trace meets besides `world`.
pub fn bullet_fire<'a>(
    shooter: usize,
    def: &WeaponDef,
    weapon_name: &'a str,
    uo: Option<UoRound>,
    ads: bool,
    stance: &SpreadStance,
    aim: [f32; 2],
    sims: &[(usize, &ClientSim)],
    world: Option<&CollisionWorld>,
    muzzle_boxes: &[vcod_common::movetrace::ClipBox],
    rng: &mut LibcRand,
) -> Option<Bullet<'a>> {
    let (_, me) = sims.iter().find(|(slot, _)| *slot == shooter)?;
    // Only a UO server's rounds carry a `UoRound`.
    let range = if uo.is_some() {
        UO_BULLET_RANGE
    } else {
        BULLET_RANGE
    };
    let muzzle_world = world.map(|world| MuzzleWorld {
        world,
        boxes: muzzle_boxes,
    });
    let (muzzle, forward, end) = aim_end(me, def, ads, stance, aim, range, muzzle_world, rng);
    Some(Bullet {
        shooter,
        pass: Pass::client(shooter, sims),
        start: muzzle,
        end,
        forward,
        damage: def.damage,
        rifle_bullet: def.sounds.rifle_bullet,
        weapon_name,
        uo,
        falloff: uo.map(|_| Falloff::of(def)),
        legs: MAX_BULLET_DEPTH + 1,
    })
}

/// `CalcMuzzlePoints` and `BG_Bullet_Endpos`: the muzzle, the aim's forward and where a round with
/// the weapon's spread ends, `range` out. `world` is for a UO LMG on its bipod.
pub fn aim_end(
    me: &ClientSim,
    def: &WeaponDef,
    ads: bool,
    stance: &SpreadStance,
    aim: [f32; 2],
    range: f32,
    world: Option<MuzzleWorld<'_>>,
    rng: &mut LibcRand,
) -> (Vec3, Vec3, Vec3) {
    let muzzle = muzzle_point_in(&me.ps, world);
    let frame = aim_frame(aim);
    let spread = spread_deg(def, me, ads, stance);
    let end = spread_point(&frame, muzzle, spread, range, gun_random(rng), arith_of(me));
    (muzzle, frame[0], end)
}

/// `Weapon_RocketLauncher_Fire` (1.1d 0x68c40, 1.5b 0x6e6bc, UO 0x7b3da):
/// the muzzle, the aim's forward and the rocket's direction, the spread
/// point 16 out normalized (combat doc 13.6). `draw` is `gunrandom`'s pair.
pub fn rocket_aim(
    me: &ClientSim,
    def: &WeaponDef,
    ads: bool,
    stance: &SpreadStance,
    aim: [f32; 2],
    draw: (f32, f32),
) -> (Vec3, Vec3, Vec3) {
    let muzzle = muzzle_point_in(&me.ps, None);
    let frame = aim_frame(aim);
    let spread = spread_deg(def, me, ads, stance);
    let dir = rocket_dir(&frame, spread, draw, arith_of(me));
    (muzzle, frame[0], dir)
}

/// The rocket's spread point 16 out from the origin, normalized as the
/// protocol's `VectorNormalize` rounds.
pub(crate) fn rocket_dir(frame: &[Vec3; 3], spread: f32, draw: (f32, f32), arith: Arith) -> Vec3 {
    let d = spread_point(frame, Vec3::ZERO, spread, ROCKET_REACH, draw, arith);
    match arith {
        Arith::Kept => vcod_common::x87::normalize_in_place(d),
        Arith::Stored | Arith::Msvc => vcod_common::x87::normalize_stored(d),
    }
}

/// How far out `Weapon_RocketLauncher_Fire` builds its spread point
/// (1.1d .rodata 0x79c68, UO 0x7b3ec).
const ROCKET_REACH: f32 = 16.0;

/// A 1.1 shooter's sums stay on the x87 stack; 1.5b's and UO's are stored.
fn arith_of(me: &ClientSim) -> Arith {
    if me.ps.rules.v15() {
        Arith::Stored
    } else {
        Arith::Kept
    }
}

/// `AngleVectors` of the aim's pitch and yaw with no roll: forward, right and up. With the roll 0
/// every component is one product or one sine, so the three servers agree. `right.z` is a negative
/// zero.
pub fn aim_frame(aim: [f32; 2]) -> [Vec3; 3] {
    let sin_cos = |deg: f32| {
        let rad = f64::from((f64::from(deg) * (std::f64::consts::PI / 180.0)) as f32);
        (rad.sin() as f32, rad.cos() as f32)
    };
    let (sp, cp) = sin_cos(aim[0]);
    let (sy, cy) = sin_cos(aim[1]);
    [
        Vec3::new(cp * cy, cp * sy, -sp),
        Vec3::new(sy, -cy, -0.0),
        Vec3::new(sp * cy, sp * sy, cp),
    ]
}

/// `BG_Bullet_Endpos` (UO 0x3011c; 1.1d inline in `Bullet_Fire` 0x690dc): `base + forward * reach`
/// plus the `gunrandom` draw. 1.1d rounds each component once; 1.5b and UO store `k`, the two
/// offsets and each component after every add (combat doc 2.2).
pub(crate) fn spread_point(
    frame: &[Vec3; 3],
    base: Vec3,
    spread: f32,
    reach: f32,
    (x, y): (f32, f32),
    arith: Arith,
) -> Vec3 {
    let [f, r, u] = frame.map(|v| v.as_dvec3());
    let base = base.as_dvec3();
    let t = f64::from((f64::from(spread) * std::f64::consts::PI / 180.0).tan() as f32);
    let reach = f64::from(reach);
    match arith {
        Arith::Kept => {
            let k = t * reach;
            let (x, y) = (f64::from(x) * k, f64::from(y) * k);
            (f * reach + base + r * x + u * y).as_vec3()
        }
        Arith::Stored | Arith::Msvc => {
            let st = |v: f64| f64::from(v as f32);
            let k = st(t * reach);
            let (x, y) = (st(f64::from(x) * k), st(f64::from(y) * k));
            let e = (f * reach + base).as_vec3().as_dvec3();
            let e = (r * x + e).as_vec3().as_dvec3();
            (u * y + e).as_vec3()
        }
    }
}

/// `muzzle + forward * range`, the product unrounded: `BG_Bullet_Endpos`
/// adds it on the x87 stack (game.mp.uo 0x30189), which only a range that
/// is no power of two can tell apart.
fn bullet_end(muzzle: Vec3, forward: Vec3, range: f32) -> Vec3 {
    (muzzle.as_dvec3() + forward.as_dvec3() * f64::from(range)).as_vec3()
}

/// A turret's round (turrets doc 6.3, 13), without spread. The callback is told the gunner's
/// carried weapon and names him as the inflictor. `pass` is the gunner, or for a UO vehicle's gun
/// the vehicle, whose riders it then passes too.
pub fn bullet_fire_from(
    shooter: usize,
    pass: Pass,
    muzzle: Vec3,
    dir: Vec3,
    range: f32,
    damage: i32,
    rifle_bullet: bool,
    falloff: Option<Falloff>,
    weapon_name: &str,
) -> Bullet<'_> {
    let end = bullet_end(muzzle, dir, range);
    bullet_fire_to(
        shooter,
        pass,
        muzzle,
        end,
        dir,
        damage,
        rifle_bullet,
        falloff,
        weapon_name,
    )
}

/// [`bullet_fire_from`] to an end point already worked out: a UO vehicle
/// gun's `BG_Bullet_Endpos` with its spread (`vehicle::fire::prepare`).
pub fn bullet_fire_to(
    shooter: usize,
    pass: Pass,
    muzzle: Vec3,
    end: Vec3,
    forward: Vec3,
    damage: i32,
    rifle_bullet: bool,
    falloff: Option<Falloff>,
    weapon_name: &str,
) -> Bullet<'_> {
    Bullet {
        shooter,
        pass,
        start: muzzle,
        end,
        forward,
        damage,
        rifle_bullet,
        weapon_name,
        uo: None,
        falloff,
        legs: MAX_BULLET_DEPTH + 1,
    }
}

/// `SV_ClipMoveToEntity`'s pass rule (`coduo_lnxded` 0x809a72a; coduo-vehicles.md 13): a trace
/// skips its pass entity, what that owns, and what its owner owns. CoD4's `SV_TracePassed` has no
/// owner test (cod4-collision.md 3.4.1.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
    pub ent: u32,
    /// The pass entity's `r.ownerNum`, `None` for `ENTITYNUM_NONE`.
    pub owner: Option<u32>,
}

impl Pass {
    pub fn client(slot: usize, sims: &[(usize, &ClientSim)]) -> Pass {
        let owner = sims
            .iter()
            .find(|(s, _)| *s == slot)
            .and_then(|(_, sim)| sim.seat.map(|seat| seat.vehicle));
        Pass {
            ent: slot as u32,
            owner,
        }
    }

    pub fn skips(&self, ent: u32, owner: Option<u32>) -> bool {
        ent == self.ent || owner.is_some_and(|o| o == self.ent || Some(o) == self.owner)
    }
}

/// United Offensive's `Damage_Falloff` (game.mp.uo 0x7a7f8; coduo-diff.md 21): whole to the inner
/// radius, `minDamagePercent` of it past the outer, a straight line between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Falloff {
    pub min_percent: i32,
    pub inner: i32,
    pub outer: i32,
}

impl Falloff {
    pub fn of(def: &WeaponDef) -> Falloff {
        Falloff {
            min_percent: def.min_damage_percent,
            inner: def.damage_inner_radius,
            outer: def.damage_outer_radius,
        }
    }

    /// The damage a round carries `dist` units from where its leg started, truncated as
    /// `Bullet_Fire_Extended` stores it (0x7b10b). Each x87 step is stored to an f32 where the
    /// binary stores one.
    pub fn damage(&self, dist: f32, damage: i32) -> i32 {
        let d = f64::from(damage as f32);
        let min = f64::from(self.min_percent as f32);
        let pct = f64::from(0.01f32);
        let v = if dist <= self.inner as f32 {
            damage as f32
        } else if dist > self.outer as f32 {
            (min * pct * d) as f32
        } else {
            let span = f64::from(self.outer - self.inner);
            let t = (1.0 - (f64::from(dist) - f64::from(self.inner)) / span) as f32;
            (((100.0 - min) * f64::from(t) + min) * pct * d) as f32
        };
        v.max(0.0) as i32
    }
}

/// A round in flight. [`Self::leg`] traces one leg, and the caller runs what it did, the damage
/// callback included, before it asks for the next: a player one leg killed is a corpse to the legs
/// behind it (combat doc 2.4).
pub struct Bullet<'a> {
    shooter: usize,
    /// The next leg's pass entity: the shooter's, then the last player struck.
    pass: Pass,
    start: Vec3,
    end: Vec3,
    /// The shot's forward, the direction `G_Damage` is handed.
    forward: Vec3,
    damage: i32,
    rifle_bullet: bool,
    weapon_name: &'a str,
    uo: Option<UoRound>,
    /// A UO weapon's distance falloff, run on every leg.
    falloff: Option<Falloff>,
    /// Legs left before `depth` runs out, 0 once the round has ended.
    legs: u8,
}

/// A UO player's round (`Bullet_Fire_Extended`, game.mp.uo 0x7a920): the world impact carries the
/// weapon and the round's reflection in `es.scale`, and a round that meets a player or nothing may
/// draw `EV_BULLET_TRACER`.
#[derive(Clone, Copy, Debug)]
pub struct UoRound {
    pub weapon: i32,
    /// `g_tracerChanceLMG` for an `lmg`/`hmg`/`umg` gun, else
    /// `g_tracerChance`: what each leg's tracer roll is under.
    pub tracer_chance: f32,
}

/// `(int)(damage * multiplier)`: `G_Damage` multiplies on the x87 stack and
/// truncates with an explicit `fldcw` (combat doc 4.2), so the product is
/// taken wider than a float before the cut.
pub(crate) fn located_damage(damage: i32, multiplier: f32) -> i32 {
    (damage as f64 * multiplier as f64) as i32
}

impl Bullet<'_> {
    /// Whether the last leg ended the round.
    pub fn ended(&self) -> bool {
        self.legs == 0
    }

    /// One call of `Bullet_Fire_Extended` (combat doc 2.3, 2.4; UO coduo-diff.md 21): a rifle round
    /// goes on through a player at half damage, any round through glass at full. It ends on any
    /// other surface, on nothing, or after 13 legs.
    pub fn leg(
        &mut self,
        sims: &[(usize, &ClientSim)],
        targets: &[ShotTarget],
        world: Option<&CollisionWorld>,
        models: &[PlacedModel],
        hitlocs: &HitLocTable,
        bones: Option<&mut BoneTraceCtx>,
        mut rng: Option<&mut LibcRand>,
    ) -> ShotResult {
        self.legs = self.legs.saturating_sub(1);
        let Bullet {
            shooter,
            pass,
            start,
            end,
            forward,
            damage,
            uo,
            falloff,
            ..
        } = *self;
        let mut out = ShotResult::default();
        let (priority, event) = if self.rifle_bullet {
            (&RIFLE_PRIORITY, EV_BULLET_HIT_LARGE)
        } else {
            (&BULLET_PRIORITY, EV_BULLET_HIT_SMALL)
        };
        let (mod_, dflags) = bullet_mod(self.rifle_bullet);
        // `EV_BULLET_TRACER` from the leg's start, drawn when `g_tracerChance`
        // beats the leg's `rand()` (0x7adb7, 0x7aeb1).
        let mut tracer = |to: Vec3| {
            let u = uo?;
            let drawn = rng.as_deref_mut()?.unit() < u.tracer_chance;
            drawn.then(|| {
                Effect::Impact(TempEntity {
                    event: vcod_common::net::event_ids::EV_BULLET_TRACER,
                    parm: u.weapon,
                    surf_type: 0,
                    other: 0,
                    attacker: 0,
                    weapon: 0,
                    origin: start.into(),
                    client_num: 0,
                    scale: 0,
                    scope: Scope::Pvs,
                    quake: None,
                    origin2: Some(to.into()),
                })
            })
        };
        // A surface with no impact and a miss draw the tracer on a leg from the shooter only
        // (0x7ac3f, 0x7ae38), a player hit on any leg.
        let from_shooter = pass.ent == shooter as u32;
        // A UO round draws its impact only on a leg whose pass entity is the
        // shooter (game.mp.uo 0x7aa77): not past a player it went through.
        let draws_impact = uo.is_none() || from_shooter;
        // The leg's damage at `at`: the falloff over the leg, or the whole.
        let leg_damage = |at: Vec3| match falloff {
            Some(f) => f.damage((at - start).length(), damage),
            None => damage,
        };
        let impact = |at: Vec3, normal: Vec3, surf_type: i32| {
            let dir = (end - start).normalize_or_zero();
            let reflected = dir - normal * (2.0 * dir.dot(normal));
            Effect::Impact(TempEntity {
                event,
                parm: dir_to_byte(normal.into()),
                surf_type,
                other: shooter as u32,
                attacker: 0,
                weapon: uo.map_or(0, |u| u.weapon),
                origin: at.into(),
                client_num: 0,
                scale: uo.map_or(0, |_| dir_to_byte(reflected.into())),
                scope: Scope::Broadcast,
                quake: None,
                origin2: None,
            })
        };
        let traced = trace_attack(
            start, end, pass, sims, targets, world, models, priority, bones,
        );
        out.effects.push(Effect::TriggerSweep(TriggerSweep {
            attacker: Some(Attacker::Client(shooter)),
            start,
            end: traced.endpos(start, end),
            damage,
            mod_,
        }));
        let goes_on = match traced {
            Traced::Player {
                slot,
                hitloc,
                point,
                ..
            } => {
                out.effects.extend(tracer(point));
                let dealt = leg_damage(point);
                if dealt > 0 {
                    // `Bullet_Fire_Extended` raises no impact on a client (2.4).
                    out.effects.push(Effect::Hit(Hit {
                        victim: slot,
                        attacker: Some(Attacker::Client(shooter)),
                        inflictor: None,
                        damage: located_damage(dealt, hitlocs.multiplier(hitloc)),
                        dflags,
                        mod_,
                        weapon: self.weapon_name.to_string(),
                        point: point.into(),
                        dir: forward.into(),
                        hitloc,
                    }));
                }
                self.damage = match falloff {
                    // `(int)(0.5f * damage)`, truncated (0x7b266).
                    Some(_) => (0.5 * dealt as f32) as i32,
                    None => damage / 2,
                };
                self.start = point;
                self.pass = Pass::client(slot, sims);
                dflags & DFLAG_PASSTHRU != 0 && self.damage > 0
            }
            Traced::Model {
                id,
                fraction,
                normal,
                surface_flags,
                takes_damage,
            } => {
                let point = start + (end - start) * fraction;
                if surface_flags & SURF_SKY != 0 && from_shooter {
                    out.effects.extend(tracer(point));
                }
                if surface_flags & SURF_SKY == 0 && draws_impact {
                    out.effects
                        .push(impact(point, normal, sound_material(surface_flags)));
                }
                // The entity's own contents are the trace's, never glass: the round ends here
                // (combat doc 2.4).
                let dealt = leg_damage(point);
                if takes_damage && dealt > 0 {
                    out.effects.push(Effect::EntityHit(EntityHit {
                        target: id,
                        attacker: Some(Attacker::Client(shooter)),
                        inflictor: None,
                        damage: dealt,
                        dflags,
                        mod_,
                        point: point.into(),
                        dir: forward.into(),
                    }));
                }
                false
            }
            Traced::World(t) => {
                if t.surface_flags & SURF_SKY != 0 && from_shooter {
                    out.effects.extend(tracer(t.endpos));
                }
                if t.surface_flags & SURF_SKY == 0 && draws_impact {
                    out.effects
                        .push(impact(t.endpos, t.normal, sound_material(t.surface_flags)));
                }
                // Glass (combat doc 2.4, step 3). A door's contents are -1, so a round goes on past
                // one and never reaches its `G_Damage` (movers doc 26.9).
                let glass = world.is_some_and(|w| w.shot_contents(&t) & CONTENTS_GLASS != 0);
                if glass {
                    let dir = (end - start).normalize();
                    let d = -t.normal.dot(dir);
                    let nudge = if d >= GLASS_MIN_COS {
                        GLASS_NUDGE / d
                    } else {
                        0.0
                    };
                    self.start = t.endpos + dir * nudge;
                }
                glass
            }
            Traced::Entity {
                id,
                fraction,
                normal,
            } => {
                // A box with no surface: the impact carries surface 0, and
                // `G_Damage` takes the shootable grenade's 1 health.
                if draws_impact {
                    out.effects
                        .push(impact(start + (end - start) * fraction, normal, 0));
                }
                if damage > 0 {
                    out.struck.push(id);
                }
                false
            }
            Traced::Nothing => {
                if from_shooter {
                    out.effects.extend(tracer(end));
                }
                false
            }
        };
        if !goes_on {
            self.legs = 0;
        }
        out
    }
}

/// The pair `finishPlayerDamage` raises at `point` for a bullet's hit (combat doc 4.5): the plain
/// impact for everyone but the victim, the client one for him alone. `dir` is the callback's `vDir`
/// normalized, or zero; no `attacker` is the world.
pub fn flesh_impacts(
    point: [f32; 3],
    dir: [f32; 3],
    rifle_bullet: bool,
    attacker: u32,
    victim: usize,
) -> [TempEntity; 2] {
    let (plain, client) = if rifle_bullet {
        (EV_BULLET_HIT_LARGE, EV_BULLET_HIT_CLIENT_LARGE)
    } else {
        (EV_BULLET_HIT_SMALL, EV_BULLET_HIT_CLIENT_SMALL)
    };
    let byte = dir_to_byte(dir);
    let base = TempEntity {
        event: plain,
        parm: byte,
        surf_type: SURF_FLESH,
        other: attacker,
        attacker: 0,
        weapon: 0,
        client_num: 0,
        scale: byte,
        origin: point,
        scope: Scope::AllBut(victim),
        quake: None,
        origin2: None,
    };
    let client = TempEntity {
        event: client,
        parm: 0,
        scale: 0,
        client_num: victim as i32,
        scope: Scope::Only(victim),
        quake: None,
        origin2: None,
        ..base
    };
    [base, client]
}

/// What an attack's trace found: the nearest live player whose bones the ray
/// scored, a placed model it met first, the world surface it stopped on, or
/// none of them.
enum Traced {
    Player {
        slot: usize,
        hitloc: &'static str,
        /// Where along `muzzle..end`, as the server build rounds it
        /// ([`trace_point`]).
        point: Vec3,
    },
    /// An entity's xmodel collision (a script model, a UO vehicle's hull):
    /// `G_Damage`'s target when it takes damage, else a wall.
    Model {
        id: EntId,
        fraction: f32,
        normal: Vec3,
        surface_flags: u32,
        takes_damage: bool,
    },
    World(vcod_common::collision::Trace),
    /// A [`ShotTarget`]'s box, with the face's normal.
    Entity {
        id: EntId,
        fraction: f32,
        normal: Vec3,
    },
    Nothing,
}

impl Traced {
    fn endpos(&self, start: Vec3, end: Vec3) -> Vec3 {
        match self {
            Traced::Player { point, .. } => *point,
            Traced::Model { fraction, .. } | Traced::Entity { fraction, .. } => {
                start + (end - start) * *fraction
            }
            Traced::World(t) => t.endpos,
            Traced::Nothing => end,
        }
    }
}

/// A live player as a locational trace meets him (combat doc 3): the box of his last cmd, the bones
/// of his last end frame (16.1). Only a playing client has one: a corpse's contents meet neither
/// mask.
#[derive(Clone, Debug)]
pub struct HitBody {
    pub slot: usize,
    /// `r.currentOrigin`, at the feet.
    pub origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub pose: BodyPose,
}

/// What `ClientEndFrame`'s `BG_PlayerAnimation` hands the DObj: its models,
/// both anim channels and the controllers' inputs.
#[derive(Clone, Default, Debug)]
pub struct BodyPose {
    /// Shared with the DObj record that built it: a mirror's copy is a count.
    pub assembly: std::rc::Rc<crate::game::hitrig::Assembly>,
    /// Wire `legsAnim` / `torsoAnim` and each channel's clip clock.
    pub legs: i32,
    pub torso: i32,
    pub legs_clock: vcod_common::animclock::ChannelClock,
    pub torso_clock: vcod_common::animclock::ChannelClock,
    /// What the end frame copied into the record, and the swings it left
    /// (`docs/research/cod11-combat.md` 16.3, 16.4).
    pub input: vcod_common::playerpose::BodyInput,
    pub angles: vcod_common::playerpose::BodyAngles,
    pub slope: vcod_common::playerpose::BodySlope,
    /// A gunner's legs blend: the turret group and the rows its placement
    /// gave it.
    pub turret_leaves: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    /// `ClientSim::gunner_left`.
    pub turret_left: Option<(usize, Vec<vcod_common::turretpose::TurretRow>)>,
    /// A UO rider's seat: the frame the body is posed in and the
    /// controllers' rider branch (docs/research/coduo-vehicles.md 11.4).
    pub seat: Option<vcod_common::playerpose::BodySeat>,
    /// The patch, which picks the controllers' split and whether they ease.
    pub rules: vcod_common::pmove::MoveRules,
    /// 1.5's and UO's controls as eased so far (the record's `+0x408`
    /// block); `None` under 1.1, which sets them outright.
    pub eased: Option<vcod_common::playerpose::Controllers>,
    /// The seat blend's weights as the end frames ramped them.
    pub seat_ramp: vcod_common::playerpose::SeatRamp,
    /// `bg.frametime` at the end frame, each ease's step.
    pub ease_ms: i32,
    /// The entity fields the controllers' hook reads as the last `BG_PlayerStateToEntityState`
    /// wrote them, which runs after each cmd's move too (coduo-vehicles.md 13.7, "The weapon-swap
    /// frame").
    pub es: HookEs,
    /// The record's seat angles (`+0x3f4`): the last seat tag an end frame
    /// placed the rider by, kept past an exit, zero from the connect.
    pub ci_seat_angles: [f32; 3],
}

/// What [`BodyPose::es`] holds: whether the entity rides (`eFlags`
/// 0x100000) with its vehicle's kind and seat (`s+0x88`), its `weapon`
/// (`s+0xcc`) and its `eFlags`.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct HookEs {
    /// `(kind, seat)`, `None` on foot.
    pub seat: Option<(i32, i32)>,
    pub weapon: i32,
    /// `s.eFlags`, which 1.1d's hook tests (`BG_Player_DoControllers` 0x2b804); `None` until a cmd
    /// or the end frame writes it, when the end frame's copy in `input` stands.
    pub eflags: Option<i32>,
}

impl BodyPose {
    pub fn pose_inputs<'a>(
        &'a self,
        anims: &'a PlayerAnims,
        now_ms: i32,
    ) -> vcod_common::playerpose::PoseInputs<'a> {
        let mounted = self.input.eflags & vcod_common::net::flags::EF_MOUNTED != 0;
        let (legs_layers, torso_layers) =
            vcod_common::animclock::body_layers(&self.legs_clock, &self.torso_clock, anims, now_ms);
        vcod_common::playerpose::PoseInputs {
            anims,
            legs: self.legs,
            torso: self.torso,
            legs_layers,
            torso_layers,
            nodes: self.torso_clock.node_weights(now_ms),
            // Down positive, as `descend_aim` reads it; only a gunner with no
            // placement blend descends an aim group.
            group_pitch: vcod_common::pmove::aim::angle_normalize_180(self.input.view[0]),
            turret_leaves: self
                .turret_leaves
                .as_ref()
                .map(|(n, l)| (*n, l.as_slice()))
                .filter(|_| mounted),
            // A group the gunner left fades on its carried rows past the
            // dismount as well (cod11-turrets.md 13.9.5.2).
            turret_left: self.turret_left.as_ref().map(|(n, l)| (*n, l.as_slice())),
            controllers: self.eased.or_else(|| self.target_controllers()),
            seat_leaves: match self.seat_ramp.at(now_ms) {
                ramped if !ramped.is_empty() => ramped,
                _ => self
                    .seat
                    .as_ref()
                    .and_then(|seat| vcod_common::playerpose::seat_inputs(anims, self.legs, seat))
                    .into_iter()
                    .collect(),
            },
            leaf_times: self.seat_ramp.leaf_times(now_ms),
            node_time: true,
            arith: if self.rules.v15() {
                Arith::Stored
            } else {
                Arith::Kept
            },
            binds: None,
        }
    }

    /// The controls the hook aims at now; `None` for a mounted player under 1.1. The seat and the
    /// `eFlags` come off the entity as his last cmd left it, the angles off the record as the end
    /// frame wrote it (coduo-vehicles.md 13.7, "The weapon-swap frame"; turrets doc 13.9.5.3).
    pub fn target_controllers(&self) -> Option<vcod_common::playerpose::Controllers> {
        use vcod_common::playerpose::{BodySeat, Controllers};
        match self.es.seat {
            Some((kind, pos)) => {
                let steer = self.seat.map_or(0.0, |s| s.steer);
                let seat =
                    BodySeat::new(self.ci_seat_angles, kind, pos, steer).armed(self.es.weapon);
                Some(Controllers::rider(&self.input, &seat, &self.slope))
            }
            None => {
                let input = vcod_common::playerpose::BodyInput {
                    eflags: self.es.eflags.unwrap_or(self.input.eflags),
                    ..self.input
                };
                Controllers::target(self.rules, &self.angles, &input, &self.slope)
            }
        }
    }
}

/// The trace a bullet and a swing both make (combat doc, sections 2.2, 2.5
/// and 3): the world, every placed model and shootable box, then every live
/// player's body, each entity under `pass`'s rule.
fn trace_attack(
    muzzle: Vec3,
    end: Vec3,
    pass: Pass,
    sims: &[(usize, &ClientSim)],
    targets: &[ShotTarget],
    world: Option<&CollisionWorld>,
    models: &[PlacedModel],
    priority: &PriorityMap,
    bones: Option<&mut BoneTraceCtx>,
) -> Traced {
    let trace = world.map(|w| w.shot_trace(muzzle, end));
    let mut limit = trace.as_ref().map_or(1.0, |t| t.fraction);
    let mut model_hit = None;
    for m in models {
        if pass.skips(m.id.0, m.owner) {
            continue;
        }
        if let Some((f, n, flags)) = m.clip(muzzle, end, vcod_common::collision::MASK_SHOT, limit) {
            limit = f;
            model_hit = Some((m.id, f, n, flags, m.takes_damage));
        }
    }
    // `SV_ClipMoveToEntities` skips an entity the pass entity owns.
    let target = targets
        .iter()
        .filter(|t| !pass.skips(t.id.0, t.owner.map(|o| o as u32)))
        .filter_map(|t| Some((t, ray_box(muzzle, end, t.lo, t.hi)?)))
        .filter(|(_, f)| *f < limit)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((_, f)) = target {
        limit = f;
        model_hit = None;
    }
    let p = crate::tick_profile::phase("trace/hit bodies");
    let bodies: Vec<HitBody> = sims
        .iter()
        .filter(|(s, sim)| !pass.skips(*s as u32, sim.seat.map(|seat| seat.vehicle)))
        .filter_map(|(s, sim)| sim.hit_body(*s))
        .collect();
    drop(p);
    let arith = bones.as_ref().map_or(Arith::Kept, |b| b.arith);
    if let Some((slot, fraction, hitloc)) =
        trace_bodies(muzzle, end, usize::MAX, &bodies, limit, priority, bones)
    {
        return Traced::Player {
            slot,
            hitloc,
            point: trace_point(muzzle, end, fraction, arith),
        };
    }
    if let Some((t, fraction)) = target {
        return Traced::Entity {
            id: t.id,
            fraction,
            normal: box_normal(muzzle + (end - muzzle) * fraction, t.lo, t.hi),
        };
    }
    if let Some((id, fraction, normal, surface_flags, takes_damage)) = model_hit {
        return Traced::Model {
            id,
            fraction,
            normal,
            surface_flags,
            takes_damage,
        };
    }
    match trace {
        Some(t) if t.fraction < 1.0 => Traced::World(t),
        _ => Traced::Nothing,
    }
}

/// A locational trace's end point (`SV_ClipMoveToEntity`, 1.1d 0x8091352, 1.5b 0x8099b18, UO
/// 0x809ab10): `start + (end - start) * fraction` rounded once off the x87 stack (combat doc 3.1).
pub fn trace_point(start: Vec3, end: Vec3, fraction: f32, arith: Arith) -> Vec3 {
    match arith {
        Arith::Stored | Arith::Kept => {
            let s = start.as_dvec3();
            (s + (end.as_dvec3() - s) * f64::from(fraction)).as_vec3()
        }
        Arith::Msvc => start + (end - start) * fraction,
    }
}

/// The outward normal of the face of `lo..hi` that `p`, on its surface,
/// lies on.
fn box_normal(p: Vec3, lo: Vec3, hi: Vec3) -> Vec3 {
    let mut best = (f32::MAX, Vec3::Z);
    for axis in 0..3 {
        for (d, sign) in [(p[axis] - lo[axis], -1.0), (hi[axis] - p[axis], 1.0)] {
            if d.abs() < best.0 {
                let mut n = Vec3::ZERO;
                n[axis] = sign;
                best = (d.abs(), n);
            }
        }
    }
    best.1
}

/// `Weapon_ArtilleryStrike_Fire`'s trace (game.mp.uo 0x7b758, mask 0x2802031): where the aim stops,
/// on the world, a live body or a shootable grenade, and whether it struck a sky face. `None` when
/// it met nothing.
pub fn strike_point(
    muzzle: Vec3,
    end: Vec3,
    shooter: usize,
    sims: &[(usize, &ClientSim)],
    targets: &[ShotTarget],
    world: Option<&CollisionWorld>,
    models: &[PlacedModel],
    bones: Option<&mut BoneTraceCtx>,
) -> Option<(Vec3, bool)> {
    match trace_attack(
        muzzle,
        end,
        Pass::client(shooter, sims),
        sims,
        targets,
        world,
        models,
        &BULLET_PRIORITY,
        bones,
    ) {
        Traced::Player { point, .. } => Some((point, false)),
        Traced::Entity { fraction, .. } | Traced::Model { fraction, .. } => {
            Some((muzzle + (end - muzzle) * fraction, false))
        }
        Traced::World(t) => Some((t.endpos, t.surface_flags & SURF_SKY != 0)),
        Traced::Nothing => None,
    }
}

/// `SV_ClipMoveToEntity`'s broad box around a player's `r.currentOrigin`
/// (`.data 0x80f5110` in `coduo_lnxded`, 0x80e30d0 in `cod_lnxded`):
/// fixed, whatever the stance. docs/research/coduo-vehicles.md 13.
const BODY_BROAD_MINS: Vec3 = Vec3::new(-64.0, -64.0, -32.0);
const BODY_BROAD_MAXS: Vec3 = Vec3::new(64.0, 64.0, 72.0);

/// The nearest bone a segment scores before `limit`, skipping `pass`: slot, fraction and hit
/// location. The box only picks the candidates: a ray can cross it and meet no bone (combat doc 3).
/// With no rig to pose, the box is the hit.
pub fn trace_bodies(
    start: Vec3,
    end: Vec3,
    pass: usize,
    bodies: &[HitBody],
    limit: f32,
    priority: &PriorityMap,
    bones: Option<&mut BoneTraceCtx>,
) -> Option<(usize, f32, &'static str)> {
    trace_bodies_faced(start, end, pass, bodies, limit, priority, bones)
        .map(|h| (h.slot, h.fraction, h.hitloc))
}

/// A body [`trace_bodies_faced`] met.
#[derive(Clone, Copy, Debug)]
pub struct BodyHit {
    pub slot: usize,
    pub fraction: f32,
    pub hitloc: &'static str,
    /// The struck bone face's world normal (combat doc 3.1); off a link
    /// box, that box's face.
    pub normal: Vec3,
}

/// [`trace_bodies`] with the struck face's normal, which a missile bounces
/// off (combat doc 12.4).
pub fn trace_bodies_faced(
    start: Vec3,
    end: Vec3,
    pass: usize,
    bodies: &[HitBody],
    limit: f32,
    priority: &PriorityMap,
    mut bones: Option<&mut BoneTraceCtx>,
) -> Option<BodyHit> {
    let link_box = |b: &HitBody, t: f32| BodyHit {
        slot: b.slot,
        fraction: t,
        hitloc: "none",
        normal: box_normal(
            start + (end - start) * t,
            b.origin + b.mins,
            b.origin + b.maxs,
        ),
    };
    let Some(ctx) = bones.as_mut() else {
        return bodies
            .iter()
            .filter(|b| b.slot != pass)
            .filter_map(|b| {
                let t = ray_box(start, end, b.origin + b.mins, b.origin + b.maxs)?;
                (t < limit).then(|| link_box(b, t))
            })
            .min_by(|a, b| a.fraction.total_cmp(&b.fraction));
    };
    let mut candidates: Vec<(&HitBody, f32)> = bodies
        .iter()
        .filter(|b| b.slot != pass)
        .filter_map(|b| {
            let t = ray_box(
                start,
                end,
                b.origin + BODY_BROAD_MINS,
                b.origin + BODY_BROAD_MAXS,
            )?;
            (t < limit).then_some((b, t))
        })
        .collect();
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut best: Option<BodyHit> = None;
    let mut limit = limit;
    for (body, box_t) in candidates {
        // Sorted by the box's entry, which no bone inside it comes before.
        if box_t >= limit {
            break;
        }
        let BoneTraceCtx {
            fs,
            anims,
            rigs,
            now_ms,
            posed,
            arith,
            poses,
        } = &mut **ctx;
        let arith = *arith;
        let kept = match poses.iter().position(|p| p.slot == body.slot) {
            Some(i) => i,
            None => {
                let Some(skel) = rigs.rig(*fs, &body.pose.assembly) else {
                    let Some(t) =
                        ray_box(start, end, body.origin + body.mins, body.origin + body.maxs)
                            .filter(|&t| t < limit)
                    else {
                        continue;
                    };
                    limit = t;
                    best = Some(link_box(body, t));
                    continue;
                };
                let _p = crate::tick_profile::phase("trace/pose");
                let mut stamps = posed.get_mut(body.slot);
                // A trace with no host poses at zero.
                let angles = stamps.as_deref().map_or([0.0; 3], DobjStamps::angles);
                let pose = stamped_pose(
                    &skel,
                    body,
                    anims,
                    rigs,
                    *fs,
                    *now_ms,
                    stamps.as_deref_mut(),
                );
                poses.push(PosedBody {
                    slot: body.slot,
                    stamps: stamps.as_deref().cloned(),
                    worlds: BoneWorlds::of(&skel, &pose, arith),
                    skel,
                    frame: body_frame(angles),
                    axis_stored: vcod_common::x87::angles_to_axis(angles.into()),
                });
                poses.len() - 1
            }
        };
        let PosedBody {
            skel,
            worlds,
            frame,
            axis_stored,
            ..
        } = &poses[kept];
        // `tag_origin` sits at the feet.
        let (ls, le) = match arith {
            Arith::Stored => (
                into_frame_stored(start, axis_stored, body.origin),
                into_frame_stored(end, axis_stored, body.origin),
            ),
            // 1.1d's `0x8066520`: each difference kept, each dot stored.
            Arith::Kept => (
                into_frame_kept(start, axis_stored, body.origin),
                into_frame_kept(end, axis_stored, body.origin),
            ),
            Arith::Msvc => {
                let inv = frame.inverse();
                (inv * (start - body.origin), inv * (end - body.origin))
            }
        };
        // The box can open in front of a hull or wall the bones stand behind (coduo-vehicles.md 13,
        // "The silhouette").
        let Some(hit) =
            bone_trace_in(skel, worlds, ls, le, priority, limit).filter(|h| h.fraction < limit)
        else {
            continue;
        };
        let hitloc = HITLOC_NAMES
            .get(hit.hit_location as usize)
            .copied()
            .unwrap_or("none");
        limit = hit.fraction;
        let normal = if arith != Arith::Msvc {
            // UO 0x8069154: each component of the turned normal rounded once.
            let [f, l, u] = axis_stored.map(|a| a.as_dvec3());
            let n = hit.normal.as_dvec3();
            (f * n.x + l * n.y + u * n.z).as_vec3()
        } else {
            *frame * hit.normal
        };
        best = Some(BodyHit {
            slot: body.slot,
            fraction: hit.fraction,
            hitloc,
            normal,
        });
    }
    best
}

/// `body` posed at `now_ms`, or with `stamps` each bone at the time and
/// with the controls the frame first posed it, those not yet posed stamped
/// `now_ms` under one new build.
fn stamped_pose(
    skel: &vcod_common::skeleton::Skeleton,
    body: &HitBody,
    anims: &PlayerAnims,
    rigs: &mut HitRigs,
    fs: &dyn vcod_common::asset_source::AssetSource,
    now_ms: i32,
    stamps: Option<&mut DobjStamps>,
) -> vcod_common::skeleton::PoseBuffer {
    let Some(stamps) = stamps.filter(|_| !skel.bones().is_empty()) else {
        let inputs = body.pose.pose_inputs(anims, now_ms);
        return pose_player(skel, &inputs, |name| rigs.clip(fs, name));
    };
    let all: Vec<usize> = (0..skel.bones().len()).collect();
    stamped_bones(skel, &body.pose, anims, rigs, fs, stamps, &all, now_ms)
}

/// `want`'s bones posed under `stamps`: each at its first stamp's time and build, merged into one
/// buffer. A bone outside `want` reads the earliest stamp's pose.
pub fn stamped_bones(
    skel: &vcod_common::skeleton::Skeleton,
    pose: &BodyPose,
    anims: &PlayerAnims,
    rigs: &mut HitRigs,
    fs: &dyn vcod_common::asset_source::AssetSource,
    stamps: &mut DobjStamps,
    want: &[usize],
    now_ms: i32,
) -> vcod_common::skeleton::PoseBuffer {
    let marks = stamps.stamp(skel.bones().len(), want, now_ms, pose);
    let mut kinds: Vec<(i32, usize)> = marks.clone();
    kinds.sort_unstable();
    kinds.dedup();
    let mut out: Option<vcod_common::skeleton::PoseBuffer> = None;
    for k in kinds {
        let inputs = stamps.inputs(pose, anims, k.0, k.1);
        let then = pose_player(skel, &inputs, |name| rigs.clip(fs, name));
        match out.as_mut() {
            None => out = Some(then),
            Some(p) => {
                for (&b, _) in want.iter().zip(&marks).filter(|(_, m)| **m == k) {
                    p.copy_bone(&then, b);
                }
            }
        }
    }
    out.expect("want names a bone")
}

pub use vcod_common::net::event_ids::EV_MELEE_HIT;
pub use vcod_common::net::event_ids::EV_MELEE_MISS;
/// `Weapon_Melee`'s reach, `.rodata 0x79c00` (combat doc, 2.5).
pub const MELEE_RANGE: f32 = 64.0;

/// `Weapon_Melee` (combat doc 2.5): 64 units along the view with `bulletPriorityMap` whatever the
/// weapon. `damageable`: the brush entities with `takedamage`, whose brushes a swing stops on with
/// no glass test (movers doc 26.9).
#[expect(clippy::too_many_arguments)]
pub fn melee_fire(
    attacker: usize,
    def: &WeaponDef,
    weapon_name: &str,
    weapon_index: u8,
    aim: [f32; 2],
    sims: &[(usize, &ClientSim)],
    targets: &[ShotTarget],
    damageable: &[EntId],
    world: Option<&CollisionWorld>,
    models: &[PlacedModel],
    hitlocs: &HitLocTable,
    bones: Option<&mut BoneTraceCtx>,
    rng: &mut LibcRand,
) -> ShotResult {
    let Some((_, me)) = sims.iter().find(|(slot, _)| *slot == attacker) else {
        return ShotResult::default();
    };
    let muzzle = muzzle_point(&me.ps);
    let (yaw, pitch) = aim_radians(aim);
    let forward = Vec3::new(
        pitch.cos() * yaw.cos(),
        pitch.cos() * yaw.sin(),
        pitch.sin(),
    );
    let end = muzzle + forward * MELEE_RANGE;
    let pass = Pass::client(attacker, sims);
    let traced = trace_attack(
        muzzle,
        end,
        pass,
        sims,
        targets,
        world,
        models,
        &BULLET_PRIORITY,
        bones,
    );
    // `G_CheckHitTriggerDamage` with `meleeDamage` ahead of the swing's
    // own damage roll (1.1d 0x687a0, combat doc 14.8).
    let sweep = Effect::TriggerSweep(TriggerSweep {
        attacker: Some(Attacker::Client(attacker)),
        start: muzzle,
        end: traced.endpos(muzzle, end),
        damage: def.melee_damage,
        mod_: "MOD_MELEE",
    });
    let mut swing = || -> ShotResult {
        let weapon = weapon_index as i32;
        if let Traced::Player {
            slot,
            hitloc,
            point,
            ..
        } = traced
        {
            let damage = def.melee_damage + rng.rand() % 5;
            let damage = located_damage(damage, hitlocs.multiplier(hitloc));
            return ShotResult {
                effects: vec![
                    Effect::Impact(TempEntity {
                        event: EV_MELEE_HIT,
                        // Retail's normal is the bone's own, which the melee capture reads as the
                        // swing reversed and tilted.
                        parm: dir_to_byte((-forward).into()),
                        surf_type: SURF_FLESH,
                        other: slot as u32,
                        attacker: 0,
                        weapon,
                        origin: point.into(),
                        client_num: 0,
                        scale: 0,
                        scope: Scope::Broadcast,
                        quake: None,
                        origin2: None,
                    }),
                    Effect::Hit(Hit {
                        victim: slot,
                        attacker: Some(Attacker::Client(attacker)),
                        inflictor: None,
                        damage,
                        dflags: 0,
                        mod_: "MOD_MELEE",
                        weapon: weapon_name.to_string(),
                        point: point.into(),
                        dir: forward.into(),
                        hitloc,
                    }),
                ],
                struck: Vec::new(),
            };
        }
        // A miss names what the trace met; a sky face or nothing at all
        // spawns no event (0x687a9, 0x687c2; UO 0x8a6ff).
        let miss = |normal: Vec3, surface_flags: u32, other: u32, at: Vec3| {
            Effect::Impact(TempEntity {
                event: EV_MELEE_MISS,
                parm: dir_to_byte(normal.into()),
                surf_type: sound_material(surface_flags),
                other,
                attacker: 0,
                weapon,
                origin: at.into(),
                client_num: 0,
                scale: 0,
                scope: Scope::Broadcast,
                quake: None,
                origin2: None,
            })
        };
        match traced {
            Traced::Player { .. } => unreachable!("returned above"),
            // A UO script model `setTakeDamage` opened; `MOD_MELEE` hurts no vehicle, and a 1.1
            // script model has no `takedamage`.
            Traced::Model {
                id,
                fraction,
                normal,
                surface_flags,
                takes_damage,
            } => {
                let at = muzzle + (end - muzzle) * fraction;
                let mut effects = vec![miss(normal, surface_flags, id.0, at)];
                if takes_damage {
                    effects.push(Effect::EntityHit(EntityHit {
                        target: id,
                        attacker: Some(Attacker::Client(attacker)),
                        inflictor: None,
                        damage: def.melee_damage + rng.rand() % 5,
                        dflags: 0,
                        mod_: "MOD_MELEE",
                        point: at.into(),
                        dir: forward.into(),
                    }));
                }
                ShotResult {
                    effects,
                    struck: Vec::new(),
                }
            }
            // A shootable grenade's box: its 1 health goes as a round's does.
            Traced::Entity {
                id,
                fraction,
                normal,
            } => ShotResult {
                effects: vec![miss(normal, 0, id.0, muzzle + (end - muzzle) * fraction)],
                struck: vec![id],
            },
            // A brush entity's face names it, and `G_Damage` runs on one with
            // `takedamage`: a door at rest opens (movers doc 26.6).
            Traced::World(t) if t.surface_flags & SURF_NOIMPACT == 0 => {
                let other = world.map_or(ENTITYNUM_WORLD, |w| w.entity_num(&t));
                let mut effects = vec![miss(t.normal, t.surface_flags, other, t.endpos)];
                if let Some(&target) = damageable.iter().find(|id| id.0 == other) {
                    effects.push(Effect::EntityHit(EntityHit {
                        target,
                        attacker: Some(Attacker::Client(attacker)),
                        inflictor: None,
                        damage: def.melee_damage + rng.rand() % 5,
                        dflags: 0,
                        mod_: "MOD_MELEE",
                        point: t.endpos.into(),
                        dir: forward.into(),
                    }));
                }
                ShotResult {
                    effects,
                    struck: Vec::new(),
                }
            }
            Traced::World(_) | Traced::Nothing => ShotResult::default(),
        }
    };
    let mut out = swing();
    out.effects.insert(0, sweep);
    out
}

/// The rise `G_RadiusDamage` adds to the direction it hands the callback
/// (combat doc, 14.1).
const RADIUS_DIR_RISE: f32 = 24.0;
/// How close to the blast the second-chance arm reaches, as a share of the
/// radius, and what share of the falloff it charges there (14.1).
const SECOND_CHANCE_RANGE: f32 = 0.2;
const SECOND_CHANCE_SHARE: f32 = 0.1;
/// The half-width of `CanDamage`'s probe rectangle (14.3).
const CAN_DAMAGE_HALF_WIDTH: f32 = 15.0;
/// UO's `CanDamage` early-out on an entity's box midpoint (`.rodata
/// 0x9fbbc`, combat doc 14.3).
const CAN_DAMAGE_MID_EPSILON_SQ: f32 = 1e-5;
/// The second chance's `trap_Trace` mask, SOLID and GLASS (14.1). A plain
/// trace, so no static model stops it, and a script model's 0x2080 shares no
/// bit with the mask.
const SECOND_CHANCE_MASK: u32 = 0x11;

/// An entity's xmodel collision as a locational trace meets it: a linked
/// `script_model`'s surfaces at its origin and angles (combat doc, 2.7), or
/// a UO vehicle's posed per bone (docs/research/coduo-vehicles.md 13).
#[derive(Clone)]
pub struct PlacedModel {
    pub id: EntId,
    pub origin: Vec3,
    pub axis: glam::Mat3,
    pub mesh: ModelMesh,
    /// `r.ownerNum`, `None` for `ENTITYNUM_NONE`: a driven vehicle's
    /// driver, which a trace's pass rule reads.
    pub owner: Option<u32>,
    /// `takedamage`: a vehicle's, and a UO script model's after
    /// `setTakeDamage(1)`; never a 1.1 script model's (combat doc, 2.7).
    pub takes_damage: bool,
    /// `r.contents` carries `CONTENTS_BODY` (0x2000000): only UO's
    /// `setContents` can give a script model that, and a missile's bounce
    /// off it is soft (combat doc 12.4).
    pub body: bool,
    /// The xmodel descriptor's own bounds, unrotated about `origin`: the
    /// entity clip drops the model when the segment misses them before it
    /// clips a triangle (combat doc 2.7). `None` skips the test.
    pub bounds: Option<(Vec3, Vec3)>,
}

/// A [`PlacedModel`]'s triangles in its own frame and the collision surfaces over them, each
/// culled by its bounds in its bone's frame (combat doc 2.7.1). Without surfaces every triangle clips.
#[derive(Clone)]
pub enum ModelMesh {
    /// A script model's, at its bind.
    Bind(crate::game::host::ModelClip),
    /// A UO vehicle's, posed by the first segment that enters the model's bounds.
    Hull(std::sync::Arc<crate::game::vehicle::seat::HullCollision>),
}

impl ModelMesh {
    /// Whether both are one list, not merely equal ones.
    pub fn same(&self, other: &ModelMesh) -> bool {
        use std::sync::Arc;
        match (self, other) {
            (Self::Bind(a), Self::Bind(b)) => Arc::ptr_eq(&a.0, &b.0) && Arc::ptr_eq(&a.1, &b.1),
            (Self::Hull(a), Self::Hull(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl PlacedModel {
    /// The segment's first hit on this model closer than `best`: fraction,
    /// world normal and the surface's flags.
    pub fn clip(&self, start: Vec3, end: Vec3, mask: u32, best: f32) -> Option<(f32, Vec3, u32)> {
        if let Some((mins, maxs)) = self.bounds {
            let (lo, hi) = (self.origin + mins, self.origin + maxs);
            if vcod_common::collision::segment_misses_box(start, end, lo, hi, best) {
                return None;
            }
        }
        let local = |p: Vec3| self.axis.transpose() * (p - self.origin);
        let (s, e) = (local(start), local(end));
        let (tris, surfs) = match &self.mesh {
            ModelMesh::Bind((tris, surfs)) => (&tris[..], &surfs[..]),
            ModelMesh::Hull(hull) => hull.posed(),
        };
        match surfs.is_empty() {
            true => vcod_common::collision::clip_model_tris(s, e, tris, mask, best),
            false => vcod_common::collision::clip_model_surfs(s, e, tris, surfs, mask, best),
        }
        .map(|(f, n, flags)| (f, self.axis * n, flags))
    }
}

/// A client as a blast candidate. The other kind is [`EntityVictim`].
#[derive(Clone, Copy, Debug)]
pub struct BlastVictim {
    pub slot: usize,
    /// `r.currentOrigin`, at the feet: what the distance is measured to.
    /// Unsnapped, since a blast runs outside every client's cmd (14.3).
    pub origin: Vec3,
    /// `r.currentOrigin` at the client's last link, which `r.absmin` and
    /// `r.absmax`, and so the second chance's box midpoint, are built off:
    /// the snapped origin after a cmd (14.1).
    pub link_origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    /// The eye, lean included, that `CanDamage` builds its probes around.
    pub eye: Vec3,
}

impl BlastVictim {
    /// The same body set down at `at`.
    pub fn stood_at(self, at: Vec3) -> Self {
        BlastVictim {
            origin: at,
            link_origin: at,
            eye: at + (self.eye - self.origin),
            ..self
        }
    }
}

/// `CanDamage`'s client arm (combat doc 14.3): the body centre and the corners of a 30-unit-wide,
/// body-tall rectangle broadside to the blast; one to three clear give `count / 3`, four or five 1.
/// The victim is the pass entity; `models` and the other `bodies` stop a trace (14.4).
pub fn can_damage(
    at: Vec3,
    v: &BlastVictim,
    world: &CollisionWorld,
    models: &[PlacedModel],
    bodies: &[HitBody],
    mut bones: Option<&mut BoneTraceCtx>,
) -> f32 {
    let mid = (v.eye + v.origin) * 0.5;
    let mut to_blast = at - v.origin;
    to_blast.z = 0.0;
    let d = to_blast.normalize_or_zero();
    let across = Vec3::new(-d.y, d.x, 0.0) * CAN_DAMAGE_HALF_WIDTH;
    let up = Vec3::Z * (v.eye.z - v.origin.z) * 0.5;
    let probes = [
        mid,
        mid + across + up,
        mid + across - up,
        mid - across + up,
        mid - across - up,
    ];
    let mask = vcod_common::collision::MASK_BLAST;
    let clear = probes
        .iter()
        .filter(|&&p| {
            world.point_trace(p, at, mask, true).fraction >= 1.0
                && models.iter().all(|m| m.clip(p, at, mask, 1.0).is_none())
                && trace_bodies(
                    p,
                    at,
                    v.slot,
                    bodies,
                    1.0,
                    &BULLET_PRIORITY,
                    bones.as_deref_mut(),
                )
                .is_none()
        })
        .count();
    match clear {
        0 => 0.0,
        4 | 5 => 1.0,
        n => n as f32 / 3.0,
    }
}

/// A blast candidate with no client: a turret, a `func_static` spawned
/// with spawnflags 2 or 4 (combat doc 14.6, movers doc 21) or a
/// `trigger_damage` (14.8), or a door with `takedamage` (movers doc 26.9).
#[derive(Clone)]
pub struct EntityVictim {
    pub id: EntId,
    pub origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    /// A brush model's clip (`r.bmodel`): the distance is to its box rather
    /// than its origin, and `CanDamage`'s traces pass through it, the
    /// entity being their pass entity.
    pub brush: Option<vcod_common::collision::Pusher>,
    /// A UO vehicle's last link, `r.absmin`/`r.absmax`: the distance is to that box drawn in by
    /// three quarters of `mins`/`maxs`, and `CanDamage` probes about its middle.
    pub vehicle_link: Option<(Vec3, Vec3)>,
}

impl EntityVictim {
    /// What `G_RadiusDamage` hands `G_Damage` for this victim (game.mp.uo
    /// 0x5098b): the direction from the blast to `r.currentOrigin` lifted
    /// 24 units, the blast's own origin as the point.
    pub fn hit(&self, blast: &Blast, inflictor: EntId) -> crate::game::host::EntityHit {
        let d = self.origin - blast.at + Vec3::Z * 24.0;
        crate::game::host::EntityHit {
            inflictor,
            mod_: blast.mod_.to_string(),
            dir: d.into(),
            point: blast.at.into(),
        }
    }

    /// The middle of `r.absmin`/`r.absmax`, whose one-unit widening cancels.
    fn mid(&self) -> Vec3 {
        match self.vehicle_link {
            Some((lo, hi)) => (lo + hi) * 0.5,
            None => self.origin + (self.mins + self.maxs) * 0.5,
        }
    }

    /// `G_RadiusDamage`'s distance vector (combat doc 14.1; UO 0x5098b, coduo-vehicles.md 13):
    /// origin to origin, or for a box the gap on each axis, 0 inside.
    fn gap(&self, at: Vec3) -> Vec3 {
        if self.brush.is_none() {
            return self.origin - at;
        }
        let (lo, hi) = match self.vehicle_link {
            Some((lo, hi)) => (lo - self.mins * 0.75, hi - self.maxs * 0.75),
            None => (
                self.origin + self.mins - Vec3::ONE,
                self.origin + self.maxs + Vec3::ONE,
            ),
        };
        (lo - at).max(at - hi).max(Vec3::ZERO)
    }
}

/// `CanDamage` for an entity with no client (combat doc 14.3): the box midpoint and four points 15
/// off it on x and y, all or nothing. With `mid_clears` (UO's) a blast on the midpoint clears
/// before any probe.
fn can_damage_entity(
    at: Vec3,
    v: &EntityVictim,
    world: &CollisionWorld,
    models: &[PlacedModel],
    bodies: &[HitBody],
    mut bones: Option<&mut BoneTraceCtx>,
    mid_clears: bool,
) -> f32 {
    let mid = v.mid();
    if mid_clears && mid.distance_squared(at) < CAN_DAMAGE_MID_EPSILON_SQ {
        return 1.0;
    }
    let h = CAN_DAMAGE_HALF_WIDTH;
    let probes = [
        mid,
        mid + Vec3::new(h, h, 0.0),
        mid + Vec3::new(h, -h, 0.0),
        mid + Vec3::new(-h, h, 0.0),
        mid + Vec3::new(-h, -h, 0.0),
    ];
    let mask = vcod_common::collision::MASK_BLAST;
    let clear = probes.iter().any(|&p| {
        world
            .point_trace_except(p, at, mask, true, v.brush)
            .fraction
            >= 1.0
            && models.iter().all(|m| m.clip(p, at, mask, 1.0).is_none())
            && trace_bodies(
                p,
                at,
                usize::MAX,
                bodies,
                1.0,
                &BULLET_PRIORITY,
                bones.as_deref_mut(),
            )
            .is_none()
    });
    if clear { 1.0 } else { 0.0 }
}

/// One `G_RadiusDamage` call (combat doc 14.1). The caller asks [`Blast::reaches`] once per
/// candidate at the start, then [`Blast::hit`] one by one, and runs each victim's callback before
/// it asks for the next (14.5).
pub struct Blast {
    pub at: Vec3,
    /// Raised to 1 the way retail raises it.
    pub radius: f32,
    pub inner: f32,
    pub outer: f32,
    /// `None` for a blast the world set off.
    pub attacker: Option<Attacker>,
    pub inflictor: Option<EntId>,
    pub weapon: String,
    pub mod_: &'static str,
    /// The build's rounding of the distance and the falloff
    /// (`CombatRules::blast_rounding`), set by [`Blast::rounded`].
    pub rounding: Option<MathRounding>,
    /// `CombatRules::blast_at_entity_mid_clears`, set by
    /// [`Blast::at_entity_mid_clears`].
    pub mid_clears: bool,
}

impl Blast {
    pub fn new(
        at: Vec3,
        radius: f32,
        inner: f32,
        outer: f32,
        attacker: Option<Attacker>,
        inflictor: Option<EntId>,
        weapon: &str,
        mod_: &'static str,
    ) -> Self {
        Blast {
            at,
            radius: radius.max(1.0),
            inner,
            outer,
            attacker,
            inflictor,
            weapon: weapon.to_string(),
            mod_,
            rounding: None,
            mid_clears: false,
        }
    }

    /// The blast measured and charged as the build rounds it (14.9).
    pub fn rounded(self, rounding: Option<MathRounding>) -> Self {
        Blast { rounding, ..self }
    }

    /// A blast at an entity's box midpoint clears `CanDamage` before its
    /// probes, as UO's does (14.3).
    pub fn at_entity_mid_clears(self, mid_clears: bool) -> Self {
        Blast { mid_clears, ..self }
    }

    /// The length of the gap, stored per axis as every build stores it (combat doc 14.9).
    fn distance(&self, gap: Vec3) -> f32 {
        match self.rounding {
            Some(r) => crate::game::builtins::math::stored_gap_length(r, gap),
            None => gap.length(),
        }
    }

    /// Whether `trap_EntitiesInBox` puts `v` on the candidate list: its
    /// linked box, `r.absmin` and `r.absmax` with their one-unit widening
    /// (14.1), against `at` plus and minus `radius * sqrt(2)`.
    pub fn reaches(&self, v: &BlastVictim) -> bool {
        self.box_reaches(v.link_origin, v.mins, v.maxs)
    }

    /// [`Blast::reaches`] for an entity with no client.
    pub fn reaches_entity(&self, v: &EntityVictim) -> bool {
        if let Some((lo, hi)) = v.vehicle_link {
            let (slo, shi) = self.search_box();
            return lo.cmple(Vec3::from(shi)).all() && hi.cmpge(Vec3::from(slo)).all();
        }
        self.box_reaches(v.origin, v.mins, v.maxs)
    }

    /// `trap_EntitiesInBox`' box: the blast plus and minus `radius * sqrt 2`
    /// on each axis (14.1).
    pub fn search_box(&self) -> ([f32; 3], [f32; 3]) {
        let half = Vec3::splat(self.radius * std::f32::consts::SQRT_2);
        ((self.at - half).into(), (self.at + half).into())
    }

    fn box_reaches(&self, origin: Vec3, mins: Vec3, maxs: Vec3) -> bool {
        let (lo, hi) = self.search_box();
        let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
        let min = origin + mins - Vec3::ONE;
        let max = origin + maxs + Vec3::ONE;
        min.cmple(hi).all() && max.cmpge(lo).all()
    }

    /// The falloff before line of sight at `dist`, `None` at or past the
    /// radius. Each step at double precision, as on the x87 stack; 1.5b and
    /// UO store the sum as a float (14.9), 1.1d keeps it.
    fn points(&self, dist: f32) -> Option<f64> {
        (dist < self.radius).then(|| {
            let p = self.outer as f64
                + (1.0 - dist as f64 / self.radius as f64)
                    * (self.inner as f64 - self.outer as f64);
            match self.rounding {
                Some(MathRounding::Stored) => f64::from(p as f32),
                _ => p,
            }
        })
    }

    /// The damage `CanDamage`'s `fraction` leaves, or with none the second
    /// chance's tenth when the trace to the box midpoint `mid` was blocked
    /// and `mid` is inside `radius * 0.2` (14.1).
    fn charge(
        &self,
        points: f64,
        fraction: f32,
        mid: Vec3,
        world: Option<&CollisionWorld>,
    ) -> Option<i32> {
        if fraction > 0.0 {
            return Some((fraction as f64 * points) as i32);
        }
        let blocked = world.is_some_and(|w| {
            w.point_trace(self.at, mid, SECOND_CHANCE_MASK, false)
                .fraction
                < 1.0
        });
        if !blocked || (mid - self.at).length() >= self.radius * SECOND_CHANCE_RANGE {
            return None;
        }
        Some((points * SECOND_CHANCE_SHARE as f64) as i32)
    }

    /// What the blast charges an entity with no client, before `G_Damage` raises a charge of 0 to 1
    /// (combat doc 4.2).
    pub fn entity_damage(
        &self,
        v: &EntityVictim,
        world: Option<&CollisionWorld>,
        models: &[PlacedModel],
        bodies: &[HitBody],
        bones: Option<&mut BoneTraceCtx>,
    ) -> Option<i32> {
        let points = self.points(self.distance(v.gap(self.at)))?;
        let fraction = world.map_or(1.0, |w| {
            can_damage_entity(self.at, v, w, models, bodies, bones, self.mid_clears)
        });
        self.charge(points, fraction, v.mid(), world)
    }

    /// The charge on a client, `None` out of reach or sight. A shielded victim takes a tenth when
    /// the trace to its box midpoint, taken at `link_origin`, was blocked within `radius * 0.2`;
    /// `models` and `bodies` do not stop that trace. Without a `world` nothing is traced.
    pub fn hit(
        &self,
        v: &BlastVictim,
        world: Option<&CollisionWorld>,
        models: &[PlacedModel],
        bodies: &[HitBody],
        bones: Option<&mut BoneTraceCtx>,
    ) -> Option<Hit> {
        let at = self.at;
        let points = self.points(self.distance(v.origin - at))?;
        let fraction = world.map_or(1.0, |w| can_damage(at, v, w, models, bodies, bones));
        let mid = v.link_origin + (v.mins + v.maxs) * 0.5;
        let damage = self.charge(points, fraction, mid, world)?;
        Some(Hit {
            victim: v.slot,
            attacker: Some(self.attacker.unwrap_or(Attacker::World)),
            inflictor: self.inflictor,
            damage,
            dflags: DFLAG_RADIUS,
            mod_: self.mod_,
            weapon: self.weapon.clone(),
            point: at.into(),
            // Unnormalized, and raised, exactly as retail hands it over: its
            // length is what carries the distance.
            dir: (v.origin - at + Vec3::Z * RADIUS_DIR_RISE).into(),
            hitloc: "none",
        })
    }
}

/// Whether the segment `start..start + (end - start) * limit` meets the
/// box `lo..hi`: the broad box a hit-box trace meets before the body is
/// posed (CoD2, CoD4).
pub(crate) fn segment_meets_box(start: Vec3, end: Vec3, lo: Vec3, hi: Vec3, limit: f32) -> bool {
    let d = end - start;
    let (mut t0, mut t1) = (0.0f32, limit);
    for a in 0..3 {
        if d[a].abs() < 1e-9 {
            if start[a] < lo[a] || start[a] > hi[a] {
                return false;
            }
            continue;
        }
        let (mut x, mut y) = ((lo[a] - start[a]) / d[a], (hi[a] - start[a]) / d[a]);
        if x > y {
            std::mem::swap(&mut x, &mut y);
        }
        t0 = t0.max(x);
        t1 = t1.min(y);
        if t0 > t1 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::core::LibcRand;

    /// A fixed `rand()` stream.
    fn draws() -> LibcRand {
        LibcRand::xorshift(1)
    }

    #[test]
    fn a_segment_meets_a_box_only_inside_its_limit() {
        let (lo, hi) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
        let (s, e) = (Vec3::new(-100.0, 0.0, 40.0), Vec3::new(100.0, 0.0, 40.0));
        assert!(segment_meets_box(s, e, lo, hi, 1.0));
        assert!(!segment_meets_box(s, e, lo, hi, 0.3));
        assert!(!segment_meets_box(
            s,
            e + Vec3::Z * 200.0,
            lo,
            hi + Vec3::Z * 0.0,
            0.2
        ));
    }
    use crate::game::trigger::{PLAYER_MAXS, PLAYER_MINS};

    fn ps_on(rules: MoveRules, origin: Vec3) -> PlayerState {
        let mut ps = PlayerState::spawn(origin, 45.0);
        ps.rules = rules;
        ps
    }

    /// The prone frag strike on mp_carentan, read under gdb on 1.5b (combat doc 3.1.6).
    #[test]
    fn a_strike_on_a_turned_body_lands_on_retails_bits() {
        let b = |h: u32| f32::from_bits(h);
        let mut stamps = DobjStamps::default();
        stamps.set_angles([0.0, 225.0, 0.0]);
        let axis = stamps.axis_stored();
        assert_eq!(axis[0].x.to_bits(), 0xbf3504f4);
        let start = Vec3::new(b(0x44b2bde3), b(0x4526e093), b(0x409d9b68));
        let end = Vec3::new(b(0x44b69c49), b(0x4528cfc7), b(0xc15acbe7));
        let p = trace_point(start, end, b(0x3f569a06), Arith::Stored);
        assert_eq!(
            p.to_array().map(f32::to_bits),
            [0x44b5fc20, 0x45287fb2, 0xc12aabc1]
        );
    }

    /// 0x8091352; the turret `-spawn` capture's wound, whose z an `f32` product rounds a step low.
    #[test]
    fn a_1_1_hit_point_rounds_once() {
        let b = |h: [u32; 3]| Vec3::from_array(h.map(f32::from_bits));
        let (start, end) = (
            b([0x44d54d3a, 0x44e3e2d7, 0x41e5738f]),
            b([0xc55cbd0b, 0xc58bc88a, 0xc30b61ca]),
        );
        let p = trace_point(start, end, f32::from_bits(0x3d0e1d95), Arith::Kept);
        assert_eq!(p.z.to_bits(), 0x41b6cd59);
    }

    /// A turret round read under gdb on retail UO 1.51b (turrets doc 13.8).
    #[test]
    fn a_uo_round_ends_on_retails_bits() {
        let b = |h: [u32; 3]| Vec3::from_array(h.map(f32::from_bits));
        let end = bullet_end(
            b([0x44d544ae, 0x44e3ea34, 0x41e57399]),
            b([0xbf29781e, 0xbf3fcdb6, 0xbca8103c]),
            UO_BULLET_RANGE,
        );
        assert_eq!(
            end.to_array().map(f32::to_bits),
            [0xc5998df5, 0xc5b12810, 0xc330795e]
        );
    }

    /// Read under gdb on retail UO 1.51b (combat doc 13.6): `probe_uofx`'s hip shot, then two of
    /// `probe_skyshot`'s 80 degrees up.
    #[test]
    fn a_uo_rocket_leaves_on_retails_bits() {
        let bits = |v: Vec3| v.to_array().map(f32::to_bits);
        // aim, frame, spread, draw, pre-normalize, dir, delta
        type Row = (
            [u32; 2],
            [[u32; 3]; 3],
            u32,
            [u32; 2],
            [u32; 3],
            [u32; 3],
            [u32; 3],
        );
        let rows: [Row; 3] = [
            (
                [0, 0],
                [
                    [0x3f800000, 0, 0x80000000],
                    [0, 0xbf800000, 0x80000000],
                    [0, 0, 0x3f800000],
                ],
                0x40e00000,
                [0xbea62115, 0xbf0d3c83],
                [0x41800000, 0x3f232f51, 0xbf8abbb1],
                [0x3f7f368f, 0x3d22aee9, 0xbd8a4e86],
                [0x452e7000, 0x42de0000, 0xc33d0000],
            ),
            (
                [0x438c13af, 0x4239034e],
                [
                    [0x3df9a6d8, 0x3e0268d6, 0x3f7bfd95],
                    [0x3f38ef66, 0xbf310455, 0x80000000],
                    [0xbf2e3e98, 0xbf3609e9, 0x3e348598],
                ],
                0x40800000,
                [0x3edcb079, 0xbec36cc8],
                [0x4025b98e, 0x400080a1, 0x417ac938],
                [0x3e259737, 0x3e006601, 0x3f7a9542],
                [0x43e20000, 0x43af8000, 0x452b4000],
            ),
            (
                [0x438c1400, 0x422ff91e],
                [
                    [0x3e01e702, 0x3dfad4e8, 0x3f7bfd16],
                    [0x3f31cf9a, 0xbf382bfe, 0x80000000],
                    [0xbf354935, 0xbf2f0655, 0x3e3490ab],
                ],
                0x40800000,
                [0xbdeb9f54, 0xbed0aff9],
                [0x4010d921, 0x40174be9, 0x417ab3b7],
                [0x3e10c8e2, 0x3e173af0, 0x3f7a9798],
                [0x43c58000, 0x43ce8000, 0x452b4000],
            ),
        ];
        for (aim, frame, spread, draw, pre, dir, delta) in rows {
            let ours = aim_frame(aim.map(f32::from_bits));
            assert_eq!(ours.map(bits), frame, "the frame at {aim:x?}");
            let spread = f32::from_bits(spread);
            let draw = (f32::from_bits(draw[0]), f32::from_bits(draw[1]));
            let d = spread_point(&ours, Vec3::ZERO, spread, ROCKET_REACH, draw, Arith::Stored);
            assert_eq!(bits(d), pre);
            // `fire_rocket` normalizes it once more.
            let d = crate::game::missile::rocket_launch_dir(
                rocket_dir(&ours, spread, draw, Arith::Stored),
                true,
            );
            assert_eq!(bits(d), dir);
            assert_eq!(bits((d * 2800.0).trunc()), delta);
        }
    }

    /// Read under gdb on retail UO 1.51b (`probe_uofx`).
    #[test]
    fn a_uo_rounds_spread_lands_on_retails_bits() {
        let v = |h: [u32; 3]| Vec3::from_array(h.map(f32::from_bits));
        let frame = aim_frame([0.0, 0.0]);
        let muzzle = v([0x44a70000, 0xc3ac0000, 0x43442000]);
        let spread = f32::from_bits(0x40000000);
        for (draw, end) in [
            (
                [0x3e7b9475, 0xbe369fc7],
                [0x46312000, 0xc3d6e5b4, 0x4305d890],
            ),
            (
                [0xbe9a816c, 0x3da3ec80],
                [0x46312000, 0xc36e9ebc, 0x4360136f],
            ),
            (
                [0x3f45c833, 0x3f16b6ac],
                [0x46312000, 0xc41972c0, 0x43c8db2b],
            ),
        ] {
            let draw = (f32::from_bits(draw[0]), f32::from_bits(draw[1]));
            let e = spread_point(&frame, muzzle, spread, UO_BULLET_RANGE, draw, Arith::Stored);
            assert_eq!(e.to_array().map(f32::to_bits), end);
        }
    }

    /// Read under gdb on the retail 1.1d server (`probe_panzer`, combat doc 13.6).
    #[test]
    fn a_11_rocket_leaves_on_retails_bits() {
        let v = |h: [u32; 3]| Vec3::from_array(h.map(f32::from_bits));
        let bits = |v: Vec3| v.to_array().map(f32::to_bits);
        let spread = f32::from_bits(0x40600000);
        let draw = (f32::from_bits(0xbcf26ff0), f32::from_bits(0xbe91d118));
        let t = (f64::from(spread) * std::f64::consts::PI / 180.0).tan() as f32;
        assert_eq!(t.to_bits(), 0x3d7a85a8);
        let frame = [
            v([0x3f7fff8d, 0xbb6e84eb, 0x3a357443]),
            v([0xbb6e84ef, 0xbf7fff91, 0x80000000]),
            v([0xba3573f4, 0x36291050, 0x3f7ffffc]),
        ];
        let pre = spread_point(&frame, Vec3::ZERO, spread, ROCKET_REACH, draw, Arith::Kept);
        assert_eq!(bits(pre), [0x41800063, 0xbcefcbd2, 0xbe8906ae]);
        let dir = crate::game::missile::rocket_launch_dir(
            rocket_dir(&frame, spread, draw, Arith::Kept),
            false,
        );
        assert_eq!(bits(dir), [0x3f7ff6ba, 0xbaefc269, 0xbc89014e]);
        assert_eq!(
            bits((dir * 2800.0).trunc()),
            [0x452ef000, 0xc0a00000, 0xc2380000]
        );
    }

    /// Read under gdb on the retail 1.1d server (`--save-combat`, combat doc 2.2): standing,
    /// crouched and prone rounds, each at a spread scale of 0.
    #[test]
    fn an_11_rounds_spread_lands_on_retails_bits() {
        let v = |h: [u32; 3]| Vec3::from_array(h.map(f32::from_bits));
        let bits = |v: Vec3| v.to_array().map(f32::to_bits);
        let frame = [
            v([0xb33bbd2e, 0xbf800000, 0x80000000]),
            v([0xbf800000, 0x333bbd2e, 0x80000000]),
            v([0x80000000, 0, 0x3f800000]),
        ];
        // spread, draw, tan, muzzle z, end
        type Row = (u32, [u32; 2], u32, u32, [u32; 3]);
        let rows: [Row; 5] = [
            (
                0x40000000,
                [0xbdd526b5, 0x3f1dd6fc],
                0x3d0f0915,
                0x435c0000,
                [0x440d717d, 0xc5dd4800, 0x43c630b0],
            ),
            (
                0x40000000,
                [0xbf2882b3, 0x3e255b42],
                0x3d0f0915,
                0x435c0000,
                [0x44351378, 0xc5dd4800, 0x438518f6],
            ),
            (
                0x40000000,
                [0xbe8a354e, 0xbe2833f6],
                0x3d0f0915,
                0x435c0000,
                [0x44194e26, 0xc5dd4800, 0x432d0281],
            ),
            (
                0x3fcccccd,
                [0xbc5a4688, 0xbdc73b48],
                0x3ce4d2c3,
                0x43480000,
                [0x4406c315, 0xc5dd4800, 0x4331bd66],
            ),
            (
                0x3fa978d5,
                [0xbf042bd4, 0xbcdcb58c],
                0x3cbd55f3,
                0x432f0000,
                [0x441e7029, 0xc5dd4800, 0x4329e61f],
            ),
        ];
        for (spread, draw, tan, z, end) in rows {
            let spread = f32::from_bits(spread);
            let t = (f64::from(spread) * std::f64::consts::PI / 180.0).tan() as f32;
            assert_eq!(t.to_bits(), tan);
            let muzzle = v([0x44060000, 0x448ae000, z]);
            let draw = (f32::from_bits(draw[0]), f32::from_bits(draw[1]));
            let e = spread_point(&frame, muzzle, spread, BULLET_RANGE, draw, Arith::Kept);
            assert_eq!(bits(e), end);
        }
    }

    /// coduo-vehicles.md 13.7, "The glide back"; movers doc 15.
    #[test]
    fn each_build_eases_the_controls_once_more() {
        use vcod_common::playerpose::Controllers;
        let mut pose = BodyPose {
            rules: MoveRules::Uo,
            ease_ms: 50,
            eased: Some(Controllers::default()),
            ..Default::default()
        };
        pose.input.view = [0.0, 90.0, 0.0];
        pose.angles.torso_yaw = 40.0;
        let target = pose.target_controllers().expect("UO aims its controls");
        let steps = |n: usize| {
            let mut c = Controllers::default();
            for _ in 0..n {
                c.ease_toward(&target, 50);
            }
            c
        };
        assert_ne!(steps(1), steps(2), "the target is more than a step away");

        let mut stamps = DobjStamps::default();
        assert_eq!(stamps.record(), None);
        assert_eq!(stamps.stamp(4, &[0, 1], 50, &pose), [(50, 0), (50, 0)]);
        assert_eq!(stamps.record(), Some(steps(1)));
        assert_eq!(stamps.stamp(4, &[1], 50, &pose), [(50, 0)], "no new build");
        assert_eq!(stamps.record(), Some(steps(1)));
        assert_eq!(stamps.stamp(4, &[1, 2], 50, &pose), [(50, 0), (50, 1)]);
        assert_eq!(stamps.record(), Some(steps(2)));
        // A new stamp eases on from the record, not from the end frame's.
        stamps.clear();
        assert_eq!(stamps.stamp(4, &[3], 100, &pose), [(100, 0)]);
        assert_eq!(stamps.record(), Some(steps(3)));
        // A stamp nothing builds in eases nothing.
        stamps.clear();
        stamps.clear();
        assert_eq!(stamps.record(), Some(steps(3)));
        stamps.reset();
        assert_eq!(stamps.record(), None);
    }

    /// The 1.5b throw capture reads 36.1252 over feet at -23.8748.
    #[test]
    fn the_muzzle_truncates_on_11_only() {
        let o = Vec3::new(1368.034, 2608.136, -23.8748);
        assert_eq!(
            muzzle_point(&ps_on(MoveRules::V1_1, o)),
            Vec3::new(1368.0, 2608.0, 37.0)
        );
        for rules in [MoveRules::V1_5, MoveRules::Uo] {
            assert_eq!(muzzle_point(&ps_on(rules, o)), o + Vec3::Z * 60.0);
        }
    }

    /// `(sin 4pi + 0.2 sin(pi/2 + 8pi)) * 0.75 * 1.4` at bob cycle 0 and a run of 200.
    #[test]
    fn the_15_muzzle_bobs_and_stays_over_the_feet() {
        let mut ps = ps_on(MoveRules::V1_5, Vec3::ZERO);
        ps.velocity = Vec3::new(200.0, 0.0, 0.0);
        let up = muzzle_point(&ps).z - 60.0;
        assert!((up - 0.21).abs() < 1e-4, "{up}");
        ps.mounted = Some(vcod_common::pmove::Stance::Stand);
        assert_eq!(muzzle_point(&ps), Vec3::Z * 60.0);
        let mut ps = ps_on(MoveRules::V1_5, Vec3::ZERO);
        ps.bob.max = 100.0;
        ps.velocity = Vec3::new(10_000.0, 0.0, 0.0);
        // sin(2c) and sin(pi/2 + 4c) both near -1: 60 - 0.9 * 70 is under 8.
        ps.bob_cycle = 96;
        assert_eq!(muzzle_point(&ps).z, MUZZLE_FLOOR);
    }

    #[test]
    fn a_uo_rider_fires_from_28_up() {
        let mut ps = ps_on(MoveRules::Uo, Vec3::new(0.0, 0.0, 100.0));
        ps.seat = Some(vcod_common::pmove::VehicleSeat {
            kind: 1,
            pos: 3,
            angles: [0.0; 3],
        });
        assert_eq!(muzzle_point(&ps).z, 128.0);
    }

    /// Every victim of one blast with nothing changing between them.
    #[expect(clippy::too_many_arguments)]
    fn radius_damage(
        at: Vec3,
        radius: f32,
        inner: f32,
        outer: f32,
        attacker: Option<Attacker>,
        inflictor: Option<EntId>,
        weapon: &str,
        mod_: &'static str,
        victims: &[BlastVictim],
        world: Option<&CollisionWorld>,
        models: &[PlacedModel],
        bodies: &[HitBody],
        mut bones: Option<&mut BoneTraceCtx>,
    ) -> Vec<Hit> {
        let blast = Blast::new(at, radius, inner, outer, attacker, inflictor, weapon, mod_);
        victims
            .iter()
            .filter_map(|v| blast.hit(v, world, models, bodies, bones.as_deref_mut()))
            .collect()
    }

    fn effect_kind(e: &Effect) -> &'static str {
        match e {
            Effect::Impact(_) => "impact",
            Effect::Hit(_) => "hit",
            Effect::EntityHit(_) => "entity",
            Effect::TriggerSweep(_) => "sweep",
        }
    }

    fn only<T>(v: impl IntoIterator<Item = T>, what: &str) -> T {
        let mut v: Vec<T> = v.into_iter().collect();
        assert_eq!(v.len(), 1, "{what}");
        v.remove(0)
    }

    #[test]
    fn the_flagged_mods_are_the_seven_the_builtin_tags() {
        assert_eq!(mod_index("MOD_MELEE"), Some(7));
        assert_eq!(mod_index("MOD_HEAD_SHOT"), Some(8));
        assert_eq!(mod_index("MOD_SUICIDE"), Some(22));
        assert_eq!(mod_index("MOD_EXPLOSIVE"), Some(24));
        assert_eq!(mod_index("MOD_NOT_A_THING"), None);
        for m in MOD_FLAGGED {
            assert!(MOD_NAMES.get(m as usize).is_some());
        }
        // The two the client draws a weapon icon for, not a MOD icon.
        assert!(!MOD_FLAGGED.contains(&mod_index("MOD_RIFLE_BULLET").unwrap()));
        assert!(!MOD_FLAGGED.contains(&mod_index("MOD_TRIGGER_HURT").unwrap()));
    }

    /// A kar98k torso hit logging `MOD_PISTOL_BULLET` is retail behaviour.
    #[test]
    fn the_stock_weapons_means_of_death_is_the_files_rifle_bullet() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let want = [
            ("kar98k_mp", "MOD_PISTOL_BULLET"),
            ("enfield_mp", "MOD_PISTOL_BULLET"),
            ("mosin_nagant_mp", "MOD_PISTOL_BULLET"),
            ("mp44_mp", "MOD_PISTOL_BULLET"),
            ("thompson_mp", "MOD_PISTOL_BULLET"),
            ("colt_mp", "MOD_PISTOL_BULLET"),
            ("m1carbine_mp", "MOD_RIFLE_BULLET"),
            ("m1garand_mp", "MOD_RIFLE_BULLET"),
            ("springfield_mp", "MOD_RIFLE_BULLET"),
            ("kar98k_sniper_mp", "MOD_RIFLE_BULLET"),
            ("bar_mp", "MOD_RIFLE_BULLET"),
        ];
        for (name, mod_) in want {
            let def = vcod_common::weapon::load(&fs, name).unwrap();
            assert_eq!(bullet_mod(def.sounds.rifle_bullet).0, mod_, "{name}");
        }
    }

    #[test]
    fn the_table_parses_the_shipped_format_and_refuses_a_stranger() {
        let t = HitLocTable::parse("LOCDMGTABLE\\head\\1.5\\left_foot\\0.4").unwrap();
        assert_eq!(t.multiplier("head"), 1.5);
        assert_eq!(t.multiplier("left_foot"), 0.4);
        assert_eq!(
            t.multiplier("torso_upper"),
            1.0,
            "an unlisted location keeps the default"
        );
        assert_eq!(t.multiplier("gun"), 0.0);
        assert_eq!(t.multiplier("nowhere"), 1.0, "an unknown name is `none`");
        assert!(HitLocTable::parse("\\head\\1.5").is_err());
        assert!(HitLocTable::parse("LOCDMGTABLE\\elbow\\1.5").is_err());
        assert_eq!(
            (45.0 * t.multiplier("head")) as i32,
            67,
            "section 8.4's head hit"
        );
    }

    /// The retail capture's 45-damage carbine takes 67 at the head (combat doc 8.4).
    #[test]
    fn the_shipped_table_gives_the_head_one_and_a_half() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let t = HitLocTable::load(&fs);
        assert_eq!(t.multiplier("head"), 1.5);
        assert_eq!(t.multiplier("helmet"), 1.5);
        assert_eq!(t.multiplier("torso_upper"), 0.9);
        assert_eq!(t.multiplier("left_foot"), 0.4);
        assert_eq!(t.multiplier("gun"), 0.0);
        assert_eq!((45.0 * t.multiplier("head")) as i32, 67);
    }

    /// `GameHost::dobj_posed` for slots facing `yaws` (degrees), the
    /// `r.currentAngles` each one's last cmd wrote.
    fn facing(yaws: &[f32]) -> Vec<DobjStamps> {
        yaws.iter()
            .map(|&y| {
                let mut s = DobjStamps::default();
                s.set_angles([0.0, y, 0.0]);
                s
            })
            .collect()
    }

    /// 1.1's context over `posed`.
    fn kept_ctx<'a>(
        fs: &'a vcod_common::pk3::Pk3Fs,
        anims: &'a PlayerAnims,
        rigs: &'a mut HitRigs,
        now_ms: i32,
        posed: &'a mut [DobjStamps],
    ) -> BoneTraceCtx<'a> {
        BoneTraceCtx::of(Some(fs), Some(anims), rigs, now_ms, posed, Arith::Kept).expect("both")
    }

    fn new_for_test(origin: [f32; 3], yaw_deg: f32) -> ClientSim {
        let mut sim = ClientSim::spectator(origin, yaw_deg, [0; 3]);
        sim.become_player(origin, yaw_deg, [0; 3]);
        sim
    }

    /// End frames enough for a body standing at its yaw to have swung its
    /// legs and torso onto it, as the retail captures' bodies had.
    fn settle(sim: &mut ClientSim) {
        for _ in 0..20 {
            sim.commit_pose(
                crate::spectate::EndFrame {
                    frametime_ms: 50,
                    command_time: 0,
                    now_ms: 0,
                    client_num: 0,
                },
                vcod_common::playerpose::BG_SWING_SPEED,
                None,
            );
        }
    }

    fn zero_spread_carbine() -> WeaponDef {
        let mut m = vcod_common::xmodel::WeaponKeys::default();
        m.insert("damage", "45".to_string());
        m.insert("rifleBullet", "1".to_string());
        m.insert("weaponClass", "rifle".to_string());
        WeaponDef::from_map(&m)
    }

    /// Every leg of `bullet` over one world, with nothing run between them.
    fn fly(
        mut bullet: Bullet,
        sims: &[(usize, &ClientSim)],
        targets: &[ShotTarget],
        world: Option<&CollisionWorld>,
        models: &[PlacedModel],
        hitlocs: &HitLocTable,
        mut bones: Option<&mut BoneTraceCtx>,
        mut rng: Option<&mut LibcRand>,
    ) -> ShotResult {
        let mut out = ShotResult::default();
        while !bullet.ended() {
            let leg = bullet.leg(
                sims,
                targets,
                world,
                models,
                hitlocs,
                bones.as_deref_mut(),
                rng.as_deref_mut(),
            );
            out.effects.extend(leg.effects);
            out.struck.extend(leg.struck);
        }
        out
    }

    /// Fires with no trace context, which is the no-paks path: the box hit
    /// stands and carries no location. The aim is the shooter's raw view, so
    /// a test can point the shot by setting `ps.pitch` and `ps.yaw`.
    fn fire(
        def: &WeaponDef,
        sims: &[(usize, &ClientSim)],
        world: &CollisionWorld,
        rng: &mut LibcRand,
    ) -> ShotResult {
        let table = HitLocTable::default();
        let ps = &sims[0].1.ps;
        fly(
            bullet_fire(
                0,
                def,
                "m1carbine_mp",
                None,
                false,
                &SpreadStance::of(ps, 0, 0),
                [-ps.pitch.to_degrees(), ps.yaw.to_degrees()],
                sims,
                Some(world),
                &[],
                rng,
            )
            .unwrap(),
            sims,
            &[],
            Some(world),
            &[],
            &table,
            None,
            Some(rng),
        )
    }

    /// `Weapon_ArtilleryStrike_Fire`'s mask 0x2802031 carries `CONTENTS_BODY`.
    #[test]
    fn a_strike_on_a_body_stops_at_the_body() {
        let world = vcod_common::collision::test_world(&[(
            Vec3::new(500.0, -64.0, 0.0),
            Vec3::new(516.0, 64.0, 128.0),
        )]);
        let spotter = new_for_test([0.0, 0.0, 0.0], 0.0);
        let target = new_for_test([200.0, 0.0, 0.0], 180.0);
        let muzzle = Vec3::new(0.0, 0.0, 40.0);
        let end = Vec3::new(1000.0, 0.0, 40.0);
        let (at, sky) = strike_point(
            muzzle,
            end,
            0,
            &[(0, &spotter)],
            &[],
            Some(&world),
            &[],
            None,
        )
        .unwrap();
        assert!(!sky);
        assert!((at.x - 500.0).abs() < 1.0, "the wall: {at}");
        let sims = [(0, &spotter), (1, &target)];
        let (at, _) = strike_point(muzzle, end, 0, &sims, &[], Some(&world), &[], None).unwrap();
        assert!((at.x - 185.0).abs() < 1.0, "the body's box: {at}");
    }

    #[test]
    fn a_round_stops_on_a_satchel_its_shooter_does_not_own() {
        let world = vcod_common::collision::test_world(&[(
            Vec3::new(500.0, -64.0, 0.0),
            Vec3::new(516.0, 64.0, 128.0),
        )]);
        let shooter = new_for_test([0.0, 0.0, 0.0], 0.0);
        let muzzle = crate::game::combat::muzzle_point(&shooter.ps);
        let at = Vec3::new(200.0, 0.0, muzzle.z - 3.0);
        let id = EntId(150, 0);
        let table = HitLocTable::default();
        let through = new_for_test([100.0, 0.0, 0.0], 180.0);
        let shoot = |owner: Option<usize>, sims: &[(usize, &ClientSim)], uo: Option<UoRound>| {
            let target = ShotTarget {
                id,
                lo: at + Vec3::new(-6.0, -6.0, 0.0),
                hi: at + Vec3::new(6.0, 6.0, 6.0),
                owner,
            };
            let mut bullet = bullet_fire_from(
                0,
                Pass {
                    ent: 0,
                    owner: None,
                },
                muzzle,
                Vec3::X,
                BULLET_RANGE,
                45,
                true,
                None,
                "m1carbine_mp",
            );
            bullet.uo = uo;
            let world = Some(&world);
            fly(bullet, sims, &[target], world, &[], &table, None, None)
        };
        let r = shoot(Some(2), &[(0, &shooter)], None);
        assert_eq!(r.struck, vec![id]);
        let te = r.impacts().next().unwrap();
        assert!((te.origin[0] - 194.0).abs() < 0.01, "{:?}", te.origin);
        assert_eq!(te.surf_type, 0);
        let r = shoot(Some(0), &[(0, &shooter)], None);
        assert!(r.struck.is_empty());
        assert!(r.impacts().next().unwrap().origin[0] > 499.0);

        // UO's draws no impact past a player it went through (0x7aa77).
        let uo = Some(UoRound {
            weapon: 7,
            tracer_chance: 0.0,
        });
        let r = shoot(Some(2), &[(0, &shooter)], uo);
        assert_eq!((r.struck.len(), r.impacts().count()), (1, 1));
        let r = shoot(Some(2), &[(0, &shooter), (1, &through)], uo);
        assert_eq!(r.hits().count(), 1);
        assert_eq!((r.struck.len(), r.impacts().count()), (1, 0));
    }

    /// The stock American body, head and helmet, the assembly the character
    /// script dresses a client in.
    fn stock_assembly() -> crate::game::hitrig::Assembly {
        crate::game::hitrig::Assembly {
            body: "playerbody_american_airborne".into(),
            attachments: vec![
                ("basehead2".into(), None),
                ("USAirborneHelmet".into(), Some("tag_helmet".into())),
            ],
            ignore_collision: 0,
        }
    }

    /// The one measured hit location (combat doc 8.4), from 100 units away.
    #[test]
    fn a_level_eye_height_shot_reads_head_through_the_bone_trace() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let anims = vcod_common::animtree::PlayerAnims::load(&fs).expect("the player anims");
        let world = vcod_common::collision::test_world(&[]);
        let table = HitLocTable::load(&fs);
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let mut b = new_for_test([100.0, 0.0, 0.0], 180.0);
        b.assembly = stock_assembly();
        // The animscript selects nothing off the ground, and a sim no pmove
        // has stepped is airborne; without this B stands in bind pose.
        b.ps.on_ground = true;
        let inputs = crate::spectate::AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        b.update_anims(
            &inputs,
            &vcod_common::net::msg::NULL_USERCMD,
            (0, 0),
            &[],
            &mut draws(),
        );
        settle(&mut b);
        let mut rigs = HitRigs::default();
        let mut posed = facing(&[0.0, 180.0]);
        let mut ctx = kept_ctx(&fs, &anims, &mut rigs, 0, &mut posed);
        let mut rng = LibcRand::xorshift(1);
        let r = fly(
            bullet_fire(
                0,
                &zero_spread_carbine(),
                "m1carbine_mp",
                None,
                false,
                &SpreadStance::of(&a.ps, 0, 0),
                a.aim_angles(),
                &[(0, &a), (1, &b)],
                Some(&world),
                &[],
                &mut rng,
            )
            .unwrap(),
            &[(0, &a), (1, &b)],
            &[],
            Some(&world),
            &[],
            &table,
            Some(&mut ctx),
            Some(&mut rng),
        );
        let hit = only(r.hits(), "the shot reached B");
        assert_eq!(hit.hitloc, "head");
        assert_eq!(hit.damage, 67, "45 through the head multiplier");
    }

    /// Combat doc 16.1.
    #[test]
    fn a_body_stood_up_since_its_end_frame_is_still_posed_crouched() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let anims = vcod_common::animtree::PlayerAnims::load(&fs).expect("the player anims");
        let inputs = crate::spectate::AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut b = new_for_test([0.0, 0.0, 0.0], 180.0);
        b.assembly = stock_assembly();
        b.ps.on_ground = true;
        b.ps.settle_stance(vcod_common::pmove::Stance::Crouch);
        let idle = vcod_common::net::msg::NULL_USERCMD;
        b.update_anims(&inputs, &idle, (0, 0), &[], &mut draws());
        settle(&mut b);
        b.ps.settle_stance(vcod_common::pmove::Stance::Stand);
        b.update_anims(&inputs, &idle, (50, 50), &[], &mut draws());
        let body = b.hit_body(1).expect("a live body");
        assert_eq!(
            body.maxs.z,
            vcod_common::pmove::Stance::Stand.height(),
            "the link box is the cmd's"
        );
        let mut rigs = HitRigs::default();
        let mut trace_at = |z: f32, body: &HitBody| {
            let mut posed = facing(&[0.0, 180.0]);
            let mut ctx = kept_ctx(&fs, &anims, &mut rigs, 50, &mut posed);
            trace_bodies(
                Vec3::new(-100.0, 0.0, z),
                Vec3::new(100.0, 0.0, z),
                0,
                std::slice::from_ref(body),
                1.0,
                &RIFLE_PRIORITY,
                Some(&mut ctx),
            )
            .map(|(_, _, loc)| loc)
        };
        assert_eq!(trace_at(64.0, &body), None, "the crouched bones end lower");
        assert!(
            trace_at(30.0, &body).is_some(),
            "the crouched body is there"
        );
        settle(&mut b);
        let stood = b.hit_body(1).expect("a live body");
        assert_eq!(
            trace_at(64.0, &stood),
            Some("head"),
            "the next end frame stands it up"
        );
    }

    /// coduo-vehicles.md 13, "The silhouette": retail's jeep gunner takes no round on the feet the
    /// hull's bed hides.
    #[test]
    fn a_bone_behind_what_the_trace_met_scores_nothing() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let anims = vcod_common::animtree::PlayerAnims::load(&fs).expect("the player anims");
        let inputs = crate::spectate::AnimInputs {
            anims: &anims,
            weapon: "m1carbine_mp",
            weapon_class: "rifle",
            selects_by: None,
        };
        let mut b = new_for_test([0.0, 0.0, 0.0], 180.0);
        b.assembly = stock_assembly();
        b.ps.on_ground = true;
        let idle = vcod_common::net::msg::NULL_USERCMD;
        b.update_anims(&inputs, &idle, (0, 0), &[], &mut draws());
        settle(&mut b);
        let body = b.hit_body(1).expect("a live body");
        let mut rigs = HitRigs::default();
        let mut trace = |limit: f32| {
            let mut posed = facing(&[0.0, 180.0]);
            let mut ctx = kept_ctx(&fs, &anims, &mut rigs, 50, &mut posed);
            trace_bodies(
                Vec3::new(-100.0, 0.0, 30.0),
                Vec3::new(100.0, 0.0, 30.0),
                0,
                std::slice::from_ref(&body),
                limit,
                &BULLET_PRIORITY,
                Some(&mut ctx),
            )
            .map(|(_, f, _)| f)
        };
        let bone = trace(1.0).expect("the body is there");
        let face = (100.0 + body.mins.x) / 200.0;
        assert!(bone > face, "the bones lie inside the box: {bone} {face}");
        assert_eq!(trace((bone + face) * 0.5), None);
    }

    #[test]
    fn a_shot_at_a_player_in_the_open_hits_it_and_a_shot_at_the_floor_hits_the_world() {
        // Two sims 100 units apart on the test floor; shooter yaw 0 faces +x.
        let world = vcod_common::collision::test_world(&[]);
        let table = HitLocTable::default();
        let mut a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let b = new_for_test([100.0, 0.0, 0.0], 180.0);
        let def = zero_spread_carbine();
        let mut rng = LibcRand::xorshift(1);
        let r = fire(&def, &[(0, &a), (1, &b)], &world, &mut rng);
        let hit = only(r.hits(), "the shot reached B");
        assert_eq!(hit.victim, 1);
        assert_eq!(hit.attacker, Some(Attacker::Client(0)));
        assert_eq!(
            hit.hitloc, "none",
            "with no rig to trace the hit carries no location"
        );
        assert_eq!(hit.damage, (45.0 * table.multiplier(hit.hitloc)) as i32);
        assert_eq!(hit.mod_, "MOD_RIFLE_BULLET");
        assert_eq!(hit.dflags, DFLAG_PASSTHRU);
        assert_eq!(hit.weapon, "m1carbine_mp");
        assert!(
            (hit.point[0] - 85.0).abs() < 0.01,
            "the box's near face, {:?}",
            hit.point
        );
        assert!((hit.dir[0] - 1.0).abs() < 1e-5);
        assert!(
            r.impacts().next().is_none(),
            "the flesh pair is the callback's"
        );

        // Looking down: the floor, broadcast, with the floor's material.
        a.ps.pitch = -1.2;
        let r = fire(&def, &[(0, &a), (1, &b)], &world, &mut rng);
        assert!(r.hits().next().is_none());
        let te = only(r.impacts(), "a wall impact");
        assert_eq!(te.event, 174);
        assert_ne!(te.surf_type, 7);
        assert_eq!(te.scope, Scope::Broadcast);
        assert!(te.origin[2].abs() < 0.2, "on the floor, {:?}", te.origin);
    }

    #[test]
    fn a_hull_stops_a_round_and_takes_it() {
        use vcod_common::collision::ModelTri;
        let world = vcod_common::collision::test_world(&[]);
        let table = HitLocTable::default();
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let b = new_for_test([200.0, 0.0, 0.0], 180.0);
        // A 200-unit wall at x 100 facing the gun.
        let (p, q, r, t) = (
            Vec3::new(0.0, -100.0, -100.0),
            Vec3::new(0.0, 100.0, -100.0),
            Vec3::new(0.0, 100.0, 100.0),
            Vec3::new(0.0, -100.0, 100.0),
        );
        let face = |tri| ModelTri {
            tri,
            contents: 1,
            surface_flags: 13 << 20,
        };
        let hull = PlacedModel {
            id: EntId(300, 0),
            origin: Vec3::new(100.0, 0.0, 40.0),
            axis: glam::Mat3::IDENTITY,
            mesh: ModelMesh::Bind((
                std::sync::Arc::from(vec![face([p, r, q]), face([p, t, r])]),
                Default::default(),
            )),
            owner: None,
            takes_damage: true,
            body: false,
            bounds: None,
        };
        let sims = [(0, &a), (1, &b)];
        let fire = |pass: Pass| {
            fly(
                bullet_fire_from(
                    0,
                    pass,
                    Vec3::new(10.0, 0.0, 40.0),
                    Vec3::X,
                    BULLET_RANGE,
                    50,
                    false,
                    None,
                    "thompson_mp",
                ),
                &sims,
                &[],
                Some(&world),
                std::slice::from_ref(&hull),
                &table,
                None,
                None,
            )
        };
        let r = fire(Pass {
            ent: 0,
            owner: None,
        });
        assert_eq!(r.hits().count(), 0, "the player behind the hull");
        let hit = r
            .effects
            .iter()
            .find_map(|e| match e {
                Effect::EntityHit(h) => Some(h.clone()),
                _ => None,
            })
            .expect("the hull takes the round");
        assert_eq!(
            (hit.target, hit.damage, hit.mod_),
            (EntId(300, 0), 50, "MOD_PISTOL_BULLET")
        );
        assert_eq!(hit.dir, [1.0, 0.0, 0.0]);
        assert!((hit.point[0] - 100.0).abs() < 0.2, "{:?}", hit.point);
        let impact = only(r.impacts(), "the hull's impact");
        assert_eq!(impact.surf_type, 13);
        let r = fire(Pass {
            ent: 300,
            owner: None,
        });
        assert_eq!(
            r.hits().count(),
            1,
            "the vehicle's own round passes its hull"
        );
    }

    /// Combat doc 2.4, 2.5, 2.7.
    #[test]
    fn a_script_model_stops_a_round_and_takes_nothing() {
        use vcod_common::collision::ModelTri;
        let world = vcod_common::collision::test_world(&[]);
        let table = HitLocTable::default();
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let b = new_for_test([200.0, 0.0, 0.0], 180.0);
        let (p, q, r, t) = (
            Vec3::new(0.0, -100.0, -100.0),
            Vec3::new(0.0, 100.0, -100.0),
            Vec3::new(0.0, 100.0, 100.0),
            Vec3::new(0.0, -100.0, 100.0),
        );
        let face = |tri| ModelTri {
            tri,
            contents: 1,
            surface_flags: 4 << 20,
        };
        let crate_ = |x: f32| PlacedModel {
            id: EntId(70, 0),
            origin: Vec3::new(x, 0.0, 40.0),
            axis: glam::Mat3::IDENTITY,
            mesh: ModelMesh::Bind((
                std::sync::Arc::from(vec![face([p, r, q]), face([p, t, r])]),
                Default::default(),
            )),
            owner: None,
            takes_damage: false,
            body: false,
            bounds: None,
        };
        let sims = [(0, &a), (1, &b)];
        let model = crate_(100.0);
        let r = fly(
            bullet_fire_from(
                0,
                Pass::client(0, &sims),
                Vec3::new(10.0, 0.0, 40.0),
                Vec3::X,
                BULLET_RANGE,
                50,
                true,
                None,
                "kar98k_mp",
            ),
            &sims,
            &[],
            Some(&world),
            std::slice::from_ref(&model),
            &table,
            None,
            None,
        );
        assert_eq!(r.hits().count(), 0, "the player behind the model");
        assert!(
            !r.effects.iter().any(|e| matches!(e, Effect::EntityHit(_))),
            "no takedamage, no G_Damage"
        );
        let impact = only(r.impacts(), "the model's impact");
        assert_eq!(impact.surf_type, 4);
        assert!(
            (impact.origin[0] - 100.0).abs() < 0.2,
            "{:?}",
            impact.origin
        );

        // A swing whose reach (64 from the eye) meets the model 40 out.
        let model = crate_(40.0);
        let mut rng = LibcRand::xorshift(1);
        let r = melee_fire(
            0,
            &melee_carbine(),
            "kar98k_mp",
            1,
            [0.0, 0.0],
            &sims[..1],
            &[],
            &[],
            Some(&world),
            std::slice::from_ref(&model),
            &table,
            None,
            &mut rng,
        );
        let miss = only(r.impacts(), "the swing's event");
        assert_eq!(
            (miss.event, miss.other, miss.surf_type),
            (EV_MELEE_MISS, 70, 4)
        );
    }

    /// The thompson's radii and percentage.
    #[test]
    fn a_uo_round_falls_off_with_its_legs_length() {
        let f = Falloff {
            min_percent: 35,
            inner: 1000,
            outer: 5000,
        };
        assert_eq!(f.damage(999.0, 50), 50);
        assert_eq!(f.damage(1000.0, 50), 50);
        // 0.01 * ((100 - 35) * 0.5 + 35) * 50 = 33.75.
        assert_eq!(f.damage(3000.0, 50), 33);
        assert_eq!(f.damage(6000.0, 50), 17);
    }

    /// Turrets doc 6.3.
    #[test]
    fn a_turret_round_leaves_its_muzzle_along_the_view_and_names_the_gun() {
        let world = vcod_common::collision::test_world(&[]);
        let table = HitLocTable::default();
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let b = new_for_test([100.0, 0.0, 0.0], 180.0);
        let r = fly(
            bullet_fire_from(
                0,
                Pass {
                    ent: 0,
                    owner: None,
                },
                Vec3::new(40.0, 0.0, 40.0),
                Vec3::X,
                BULLET_RANGE,
                60,
                true,
                None,
                "m1carbine_mp",
            ),
            &[(0, &a), (1, &b)],
            &[],
            Some(&world),
            &[],
            &table,
            None,
            None,
        );
        let hit = only(r.hits(), "the round reached B");
        assert_eq!((hit.victim, hit.attacker), (1, Some(Attacker::Client(0))));
        assert_eq!(hit.inflictor, None);
        assert_eq!(hit.damage, 60);
        assert_eq!((hit.mod_, hit.dflags), ("MOD_RIFLE_BULLET", DFLAG_PASSTHRU));
        assert_eq!(hit.weapon, "m1carbine_mp");
        assert!((hit.point[0] - 85.0).abs() < 0.01, "{:?}", hit.point);
        assert!((hit.point[2] - 40.0).abs() < 0.01, "{:?}", hit.point);
        assert!(
            r.impacts().next().is_none(),
            "the flesh pair is the callback's"
        );
    }

    /// The turret capture's 53 is 60 * 0.9f on the x87 stack; a float product rounds to 54 (combat
    /// doc 4.2, turrets doc 12.6).
    #[test]
    fn the_hit_location_product_truncates_at_extended_precision() {
        assert_eq!(located_damage(60, 0.9), 53);
        assert_eq!(located_damage(45, 1.5), 67);
    }

    #[test]
    fn a_wall_shields_and_a_corpse_does_not_block() {
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let mut b = new_for_test([100.0, 0.0, 0.0], 180.0);
        let def = zero_spread_carbine();
        let mut rng = LibcRand::xorshift(1);
        let wall = vcod_common::collision::test_world(&[(
            Vec3::new(40.0, -64.0, 0.0),
            Vec3::new(48.0, 64.0, 128.0),
        )]);
        let r = fire(&def, &[(0, &a), (1, &b)], &wall, &mut rng);
        assert!(r.hits().next().is_none(), "the wall is nearer than B");
        assert!((only(r.impacts(), "the wall impact").origin[0] - 40.0).abs() < 0.2);

        let open = vcod_common::collision::test_world(&[]);
        b.die();
        let r = fire(&def, &[(0, &a), (1, &b)], &open, &mut rng);
        assert!(r.hits().next().is_none(), "a dead player is not hit again");
        assert!(
            r.impacts().next().is_none(),
            "and the open floor is out of range of a level shot"
        );

        // A pistol round names the pistol means of death and passes nothing.
        b.dead = false;
        b.update_contents();
        let mut m = vcod_common::xmodel::WeaponKeys::default();
        m.insert("damage", "30".to_string());
        let colt = WeaponDef::from_map(&m);
        let r = fire(&colt, &[(0, &a), (1, &b)], &open, &mut rng);
        let hit = only(r.hits(), "the colt round");
        assert_eq!(
            (hit.mod_, hit.dflags, hit.damage),
            ("MOD_PISTOL_BULLET", 0, 30)
        );
    }

    /// coduo-diff.md 21.
    #[test]
    fn a_uo_round_rolls_its_tracer_on_each_leg() {
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let b = new_for_test([100.0, 0.0, 0.0], 180.0);
        let c = new_for_test([200.0, 0.0, 0.0], 180.0);
        let open = vcod_common::collision::test_world(&[]);
        let table = HitLocTable::default();
        let round = UoRound {
            weapon: 7,
            tracer_chance: 1.0,
        };
        let mut def = zero_spread_carbine();
        def.damage_inner_radius = 1000;
        def.damage_outer_radius = 5000;
        let fire_uo = |sims: &[(usize, &ClientSim)], rng: &mut LibcRand| {
            let ps = &sims[0].1.ps;
            fly(
                bullet_fire(
                    0,
                    &def,
                    "m1carbine_mp",
                    Some(round),
                    false,
                    &SpreadStance::of(ps, 0, 0),
                    [-ps.pitch.to_degrees(), ps.yaw.to_degrees()],
                    sims,
                    Some(&open),
                    &[],
                    rng,
                )
                .unwrap(),
                sims,
                &[],
                Some(&open),
                &[],
                &table,
                None,
                Some(rng),
            )
        };
        let tracers = |r: &ShotResult| -> Vec<(f32, f32)> {
            r.impacts()
                .filter(|te| te.event == vcod_common::net::event_ids::EV_BULLET_TRACER)
                .map(|te| (te.origin[0], te.origin2.unwrap()[0]))
                .collect()
        };
        let mut rng = LibcRand::xorshift(1);
        let r = fire_uo(&[(0, &a), (1, &b), (2, &c)], &mut rng);
        let got = tracers(&r);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!((got[0].1 - 85.0).abs() < 0.01, "A to B: {got:?}");
        assert!((got[1].0 - 85.0).abs() < 0.01, "B to C: {got:?}");
        assert!((got[1].1 - 185.0).abs() < 0.01, "B to C: {got:?}");

        let r = fire_uo(&[(0, &a), (1, &b)], &mut rng);
        assert_eq!(tracers(&r).len(), 1, "B's hit, not the miss past him");

        let r = fire_uo(&[(0, &a)], &mut rng);
        let got = tracers(&r);
        assert_eq!(got.len(), 1, "the miss from the shooter");
        assert!(got[0].1 > 1000.0, "{got:?}");
    }

    /// Combat doc 2.4, step 5.
    #[test]
    fn a_rifle_round_passes_through_a_player_at_half_damage_and_a_pistol_round_stops() {
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let b = new_for_test([100.0, 0.0, 0.0], 180.0);
        let c = new_for_test([200.0, 0.0, 0.0], 180.0);
        let sims = [(0, &a), (1, &b), (2, &c)];
        let wall = vcod_common::collision::test_world(&[(
            Vec3::new(300.0, -64.0, 0.0),
            Vec3::new(308.0, 64.0, 128.0),
        )]);
        let mut rng = LibcRand::xorshift(1);

        let r = fire(&zero_spread_carbine(), &sims, &wall, &mut rng);
        let hits: Vec<&Hit> = r.hits().collect();
        let got: Vec<(usize, i32)> = hits.iter().map(|h| (h.victim, h.damage)).collect();
        assert_eq!(got, [(1, 45), (2, 22)], "B at full damage, C at 45 / 2");
        assert!(
            (hits[1].point[0] - 185.0).abs() < 0.01,
            "{:?}",
            hits[1].point
        );
        assert_eq!(hits[1].dir, hits[0].dir, "both carry the shot's forward");
        let order: Vec<&str> = r.effects.iter().map(effect_kind).collect();
        assert_eq!(
            order,
            ["sweep", "hit", "sweep", "hit", "sweep", "impact"],
            "each leg in turn, its trigger walk first"
        );
        let te = only(r.impacts(), "the wall behind C");
        assert_eq!(te.event, 174);
        assert!((te.origin[0] - 300.0).abs() < 0.2, "{:?}", te.origin);

        let mut m = vcod_common::xmodel::WeaponKeys::default();
        m.insert("damage", "30".to_string());
        let r = fire(&WeaponDef::from_map(&m), &sims, &wall, &mut rng);
        assert_eq!(only(r.hits(), "the colt round").victim, 1);
        assert!(r.impacts().next().is_none(), "the pistol round ends in B");

        let mut weak = zero_spread_carbine();
        weak.damage = 1;
        let r = fire(&weak, &sims, &wall, &mut rng);
        assert_eq!(only(r.hits(), "1 / 2 carries nothing on").victim, 1);
        assert!(r.impacts().next().is_none());
    }

    /// Combat doc 2.4, step 3 and "Water"; a pane met at under 0.125 of the normal is met again.
    #[test]
    fn a_round_goes_on_through_glass_and_ends_on_water() {
        let world = vcod_common::collision::synthetic_world(
            &[
                ("textures/test/solid", 0x1, 0),
                ("textures/test/glass", 0x8000010, 0x900000),
            ],
            &[
                (0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0]),
                (1, [40.0, -1024.0, 0.0], [42.0, 1024.0, 128.0]),
                (0, [300.0, -64.0, 0.0], [308.0, 64.0, 128.0]),
            ],
        );
        let mut a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let b = new_for_test([100.0, 0.0, 0.0], 180.0);
        let mut rng = LibcRand::xorshift(1);

        let r = fire(
            &zero_spread_carbine(),
            &[(0, &a), (1, &b)],
            &world,
            &mut rng,
        );
        let got: Vec<(usize, i32)> = r.hits().map(|h| (h.victim, h.damage)).collect();
        assert_eq!(got, [(1, 45)], "B behind the pane at full damage");
        let order: Vec<&str> = r.effects.iter().map(effect_kind).collect();
        assert_eq!(
            order,
            ["sweep", "impact", "sweep", "hit", "sweep", "impact"],
            "pane, B, wall"
        );
        let at: Vec<(f32, i32)> = r.impacts().map(|t| (t.origin[0], t.surf_type)).collect();
        assert_eq!(r.impacts().count(), 2, "{at:?}");
        assert!((at[0].0 - 40.0).abs() < 0.2 && at[0].1 == 9, "{at:?}");
        assert!((at[1].0 - 300.0).abs() < 0.2, "the wall behind B, {at:?}");

        let mut m = vcod_common::xmodel::WeaponKeys::default();
        m.insert("damage", "30".to_string());
        let r = fire(
            &WeaponDef::from_map(&m),
            &[(0, &a), (1, &b)],
            &world,
            &mut rng,
        );
        assert_eq!(only(r.hits(), "the colt round past the pane").damage, 30);
        assert_eq!(only(r.impacts(), "the pane").surf_type, 9);

        // 84 degrees off the pane's normal: cos 0.105.
        a.ps.yaw = 84f32.to_radians();
        let r = fire(
            &zero_spread_carbine(),
            &[(0, &a), (1, &b)],
            &world,
            &mut rng,
        );
        assert!(r.hits().next().is_none());
        assert_eq!(r.impacts().count(), 13, "one per leg, all on the pane");
        assert!(
            r.impacts()
                .all(|t| t.surf_type == 9 && (t.origin[0] - 40.0).abs() < 0.2)
        );

        // mp_harbor's water between the two, then round the shooter's eye.
        a.ps.yaw = 0.0;
        for (x, name, hits, surfs) in [
            ([40.0, 60.0], "into water", 0, vec![20]),
            ([-20.0, 20.0], "out of water", 1, vec![0]),
        ] {
            let world = vcod_common::collision::synthetic_world(
                &[
                    ("textures/test/solid", 0x1, 0),
                    ("textures/common/water", 0x28000020, 0x14040a0),
                ],
                &[
                    (0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0]),
                    (1, [x[0], -1024.0, 0.0], [x[1], 1024.0, 128.0]),
                    (0, [300.0, -64.0, 0.0], [308.0, 64.0, 128.0]),
                ],
            );
            let r = fire(
                &zero_spread_carbine(),
                &[(0, &a), (1, &b)],
                &world,
                &mut rng,
            );
            assert_eq!(r.hits().count(), hits, "{name}");
            let at: Vec<i32> = r.impacts().map(|t| t.surf_type).collect();
            assert_eq!(at, surfs, "{name}");
        }
    }

    /// Combat doc 4.5.
    #[test]
    fn a_flesh_hit_is_a_plain_copy_for_others_and_a_client_copy_for_the_victim() {
        let [plain, client] = flesh_impacts([85.5, 0.0, 40.0], [1.0, 0.0, 0.0], false, 3, 1);
        let x = dir_to_byte([1.0, 0.0, 0.0]);
        assert_eq!(
            (
                plain.event,
                plain.parm,
                plain.scale,
                plain.surf_type,
                plain.other
            ),
            (173, x, x, 7, 3)
        );
        assert_eq!((plain.client_num, plain.scope), (0, Scope::AllBut(1)));
        assert_eq!(
            (
                client.event,
                client.parm,
                client.scale,
                client.surf_type,
                client.other
            ),
            (175, 0, 0, 7, 3)
        );
        assert_eq!((client.client_num, client.scope), (1, Scope::Only(1)));
        assert_eq!(plain.origin, client.origin);
        let [plain, client] = flesh_impacts([0.0; 3], [0.0; 3], true, 1022, 0);
        assert_eq!((plain.event, client.event), (174, 176));
    }

    fn melee_carbine() -> WeaponDef {
        let mut m = vcod_common::xmodel::WeaponKeys::default();
        m.insert("meleeDamage", "50".to_string());
        WeaponDef::from_map(&m)
    }

    /// Combat doc 2.5. No rig here, so the location is `none`.
    #[test]
    fn a_swing_reaches_64_units_and_names_its_victim() {
        let world = vcod_common::collision::test_world(&[]);
        let table = HitLocTable::default();
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let near = new_for_test([30.0, 0.0, 0.0], 180.0);
        let far = new_for_test([100.0, 0.0, 0.0], 180.0);
        let def = melee_carbine();
        let swing = |sims: &[(usize, &ClientSim)], rng: &mut LibcRand| {
            melee_fire(
                0,
                &def,
                "m1carbine_mp",
                12,
                sims[0].1.aim_angles(),
                sims,
                &[],
                &[],
                Some(&world),
                &[],
                &table,
                None,
                rng,
            )
        };
        let mut rng = LibcRand::xorshift(1);
        let r = swing(&[(0, &a), (1, &near)], &mut rng);
        let hit = only(r.hits(), "the swing reached B");
        assert_eq!(hit.victim, 1);
        assert_eq!(hit.mod_, "MOD_MELEE");
        assert_eq!(hit.dflags, 0);
        assert!((50..55).contains(&hit.damage), "{}", hit.damage);
        let te = only(r.impacts(), "the hit event");
        assert_eq!(te.event, EV_MELEE_HIT);
        assert_eq!(te.other, 1, "the hit names the victim");
        assert_eq!(te.surf_type, SURF_FLESH);
        assert_eq!(te.weapon, 12, "the swinger's weapon rides the event");
        assert_eq!(te.scope, Scope::Broadcast, "the victim is sent it too");

        // Retail 1.1d and UO swing at nothing with no event at all
        // (`client-probes/probe_skyshot`'s air part).
        let r = swing(&[(0, &a), (1, &far)], &mut rng);
        assert!(r.hits().next().is_none(), "100 units is out of reach");
        assert!(
            r.impacts().next().is_none(),
            "a swing at the air spawns nothing"
        );
    }

    /// Retail UO's `setTakeDamage` barrel in `client-probes/probe_takedamage` (combat doc 2.5).
    #[test]
    fn a_swing_damages_what_takes_damage() {
        use vcod_common::collision::ModelTri;
        let world = vcod_common::collision::test_world(&[]);
        let table = HitLocTable::default();
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let def = melee_carbine();
        let muzzle = muzzle_point(&a.ps);
        let (p, q, r, t) = (
            Vec3::new(0.0, -50.0, -50.0),
            Vec3::new(0.0, 50.0, -50.0),
            Vec3::new(0.0, 50.0, 50.0),
            Vec3::new(0.0, -50.0, 50.0),
        );
        let face = |tri| ModelTri {
            tri,
            contents: 0x2080,
            surface_flags: 0,
        };
        let model = |takes_damage| PlacedModel {
            id: EntId(170, 0),
            origin: Vec3::new(30.0, 0.0, muzzle.z),
            axis: glam::Mat3::IDENTITY,
            mesh: ModelMesh::Bind((
                std::sync::Arc::from(vec![face([p, r, q]), face([p, t, r])]),
                Default::default(),
            )),
            owner: None,
            takes_damage,
            body: false,
            bounds: None,
        };
        let swing = |models: &[PlacedModel], targets: &[ShotTarget]| {
            melee_fire(
                0,
                &def,
                "m1carbine_mp",
                12,
                a.aim_angles(),
                &[(0, &a)],
                targets,
                &[],
                Some(&world),
                models,
                &table,
                None,
                &mut draws(),
            )
        };
        let r = swing(&[model(true)], &[]);
        let te = only(r.impacts(), "the miss event");
        assert_eq!((te.event, te.other), (EV_MELEE_MISS, 170));
        let hit = r
            .effects
            .iter()
            .find_map(|e| match e {
                Effect::EntityHit(h) => Some(h.clone()),
                _ => None,
            })
            .expect("G_Damage on the barrel");
        assert_eq!((hit.target, hit.mod_), (EntId(170, 0), "MOD_MELEE"));
        assert!((50..55).contains(&hit.damage), "{}", hit.damage);

        let r = swing(&[model(false)], &[]);
        assert!(
            !r.effects.iter().any(|e| matches!(e, Effect::EntityHit(_))),
            "no takedamage, no damage"
        );

        let satchel = ShotTarget {
            id: EntId(150, 0),
            lo: Vec3::new(30.0, -6.0, muzzle.z - 3.0),
            hi: Vec3::new(42.0, 6.0, muzzle.z + 3.0),
            owner: None,
        };
        let r = swing(&[], &[satchel]);
        assert_eq!(r.struck, vec![EntId(150, 0)]);
        let te = only(r.impacts(), "the miss event");
        assert_eq!((te.event, te.other), (EV_MELEE_MISS, 150));
    }

    /// Turrets doc 12.6.
    #[test]
    fn a_melee_hit_at_a_09_location_truncates_like_a_bullet() {
        let world = vcod_common::collision::test_world(&[]);
        let mut table = HitLocTable::default();
        table.mult[0] = 0.9; // "none": the melee trace here carries no rig.
        let a = new_for_test([0.0, 0.0, 0.0], 0.0);
        let near = new_for_test([30.0, 0.0, 0.0], 180.0);
        let def = melee_carbine();
        let mut rng = LibcRand::xorshift(1);
        let base = def.melee_damage + rng.fork().rand() % 5;
        let r = melee_fire(
            0,
            &def,
            "m1carbine_mp",
            12,
            a.aim_angles(),
            &[(0, &a), (1, &near)],
            &[],
            &[],
            Some(&world),
            &[],
            &table,
            None,
            &mut rng,
        );
        let hit = only(r.hits(), "the swing reached B");
        assert_eq!(hit.damage, located_damage(base, 0.9));
    }

    /// A standing client as a blast candidate: the box and the eye
    /// `CanDamage` builds its probes from.
    fn blast_victim(slot: usize, x: f32) -> BlastVictim {
        BlastVictim {
            slot,
            origin: Vec3::new(x, 0.0, 0.0),
            link_origin: Vec3::new(x.trunc(), 0.0, 0.0),
            mins: PLAYER_MINS.into(),
            maxs: PLAYER_MAXS.into(),
            eye: Vec3::new(x, 0.0, 60.0),
        }
    }

    /// The frag's numbers (combat doc 14.1); 137 units is the retail pair capture, which left the
    /// target health 26.
    #[test]
    fn radius_damage_falls_from_inner_to_outer() {
        let v = [
            blast_victim(1, 0.0),
            blast_victim(2, 137.0),
            blast_victim(3, 175.0),
            blast_victim(4, 349.0),
            blast_victim(5, 351.0),
        ];
        let hits = radius_damage(
            Vec3::ZERO,
            350.0,
            120.0,
            5.0,
            Some(Attacker::Client(0)),
            None,
            "fraggrenade_mp",
            "MOD_GRENADE_SPLASH",
            &v,
            None,
            &[],
            &[],
            None,
        );
        let by: std::collections::BTreeMap<usize, i32> =
            hits.iter().map(|h| (h.victim, h.damage)).collect();
        assert_eq!(by[&1], 120);
        assert_eq!(by[&2], 74, "74.98 truncated, the capture's own number");
        assert_eq!(by[&3], 62, "62.5 truncated");
        assert_eq!(by[&4], 5, "5.33 truncated");
        assert!(!by.contains_key(&5), "past the radius");
        assert!(
            hits.iter()
                .all(|h| h.dflags == DFLAG_RADIUS && h.mod_ == "MOD_GRENADE_SPLASH")
        );
        assert!(
            hits.iter()
                .all(|h| h.hitloc == "none" && h.attacker == Some(Attacker::Client(0)))
        );
        // The direction is the blast to the victim with 24 added to z, and
        // not a unit vector: its length is what carries the distance.
        let at137 = hits.iter().find(|h| h.victim == 2).unwrap();
        assert_eq!(at137.dir, [137.0, 0.0, 24.0]);
        assert_eq!(at137.point, [0.0; 3]);
    }

    /// Combat doc 14.9: 72.999999 kept, 73.0 stored.
    #[test]
    fn a_stored_falloff_truncates_from_the_float() {
        let v = [blast_victim(1, 76.8)];
        let damage = |rounding| {
            Blast::new(
                Vec3::ZERO,
                256.0,
                100.0,
                10.0,
                Some(Attacker::Client(0)),
                None,
                "",
                "",
            )
            .rounded(rounding)
            .hit(&v[0], None, &[], &[], None)
            .unwrap()
            .damage
        };
        assert_eq!(damage(Some(MathRounding::Kept)), 72);
        assert_eq!(damage(Some(MathRounding::Stored)), 73);
    }

    /// Combat doc 14.3.
    #[test]
    fn a_blast_at_an_entitys_midpoint_clears_on_uo_only() {
        let v = EntityVictim {
            id: EntId(1, 0),
            origin: Vec3::new(0.0, 0.0, -8.0),
            mins: Vec3::splat(-4.0),
            maxs: Vec3::splat(4.0),
            brush: None,
            vehicle_link: None,
        };
        let floor = vcod_common::collision::test_world(&[]);
        let damage = |at: Vec3, mid_clears| {
            Blast::new(at, 256.0, 100.0, 10.0, None, None, "", "")
                .at_entity_mid_clears(mid_clears)
                .entity_damage(&v, Some(&floor), &[], &[], None)
        };
        let mid = Vec3::new(0.0, 0.0, -8.0);
        assert_eq!(damage(mid, true), Some(100));
        assert_eq!(damage(mid, false), Some(10), "the second chance's tenth");
        // A thousandth off is a millionth squared, inside 1e-5; a hundredth
        // off is not.
        assert_eq!(damage(mid + Vec3::X * 0.001, true), Some(99));
        assert_eq!(damage(mid + Vec3::X * 0.01, true), Some(9));
    }

    /// Combat doc 14.3.
    #[test]
    fn line_of_sight_scales_the_blast_and_the_second_chance_arm_is_a_tenth() {
        let at = Vec3::new(0.0, 0.0, 8.0);
        let near = blast_victim(1, 50.0);
        let far = blast_victim(2, 100.0);
        let open = vcod_common::collision::test_world(&[]);
        assert_eq!(can_damage(at, &far, &open, &[], &[], None), 1.0);

        // Close to the victim and waist-high: the body centre and the two
        // low probes are behind it, the two shoulder ones clear it.
        let waist = vcod_common::collision::test_world(&[(
            Vec3::new(80.0, -64.0, 0.0),
            Vec3::new(88.0, 64.0, 40.0),
        )]);
        assert!((can_damage(at, &far, &waist, &[], &[], None) - 2.0 / 3.0).abs() < 1e-6);

        let wall = vcod_common::collision::test_world(&[(
            Vec3::new(20.0, -64.0, 0.0),
            Vec3::new(28.0, 64.0, 128.0),
        )]);
        assert_eq!(can_damage(at, &far, &wall, &[], &[], None), 0.0);
        assert_eq!(can_damage(at, &near, &wall, &[], &[], None), 0.0);

        let blast = |v: &BlastVictim, w: &vcod_common::collision::CollisionWorld| {
            radius_damage(
                at,
                350.0,
                120.0,
                5.0,
                Some(Attacker::Client(0)),
                None,
                "fraggrenade_mp",
                "MOD_GRENADE_SPLASH",
                std::slice::from_ref(v),
                Some(w),
                &[],
                &[],
                None,
            )
        };
        // Two thirds of the falloff at 100 units: 87.14 * 2/3.
        let partial = blast(&far, &waist);
        assert_eq!(partial[0].damage, 58);
        // Behind the wall and inside `radius * 0.2`: a tenth of the falloff.
        let second = blast(&near, &wall);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].damage, 10);
        // Behind the same wall but past `radius * 0.2`: nothing at all.
        assert!(blast(&far, &wall).is_empty());

        // At x 64.9 the midpoint is 69.46 from the blast at the link's x 64 and 70.29 at the feet;
        // `radius * 0.2` reaches 70.
        let edge = blast_victim(3, 64.9);
        let snapped = blast(&edge, &wall);
        assert_eq!(snapped.len(), 1);
        // A tenth of 98.68, the falloff at the feet's own 64.9.
        assert_eq!(snapped[0].damage, 9);
        let unsnapped = BlastVictim {
            link_origin: edge.origin,
            ..edge
        };
        assert!(blast(&unsnapped, &wall).is_empty());
    }

    /// Combat doc 14.4: a world wall there gives a tenth.
    #[test]
    fn a_script_model_shields_a_blast_and_leaves_no_second_chance() {
        use vcod_common::collision::ModelTri;
        let at = Vec3::new(0.0, 0.0, 8.0);
        let near = blast_victim(1, 50.0);
        // Facing the victim: the clip is one-sided and `CanDamage` traces from the victim's probes
        // toward the blast.
        let (a, b, c, d) = (
            Vec3::new(0.0, -64.0, 0.0),
            Vec3::new(0.0, 64.0, 0.0),
            Vec3::new(0.0, 64.0, 128.0),
            Vec3::new(0.0, -64.0, 128.0),
        );
        let face = |tri| ModelTri {
            tri,
            contents: 1,
            surface_flags: 0,
        };
        let wall = PlacedModel {
            id: EntId(200, 0),
            origin: Vec3::new(24.0, 0.0, 0.0),
            axis: glam::Mat3::IDENTITY,
            mesh: ModelMesh::Bind((
                std::sync::Arc::from(vec![face([a, b, c]), face([a, c, d])]),
                Default::default(),
            )),
            owner: None,
            takes_damage: false,
            body: false,
            bounds: None,
        };
        let open = vcod_common::collision::test_world(&[]);
        assert_eq!(can_damage(at, &near, &open, &[], &[], None), 1.0);
        let models = std::slice::from_ref(&wall);
        assert_eq!(can_damage(at, &near, &open, models, &[], None), 0.0);
        let hits = radius_damage(
            at,
            350.0,
            120.0,
            5.0,
            None,
            None,
            "none",
            "MOD_EXPLOSIVE",
            std::slice::from_ref(&near),
            Some(&open),
            models,
            &[],
            None,
        );
        assert!(
            hits.is_empty(),
            "{:?}",
            hits.iter().map(|h| h.damage).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_boneless_rig_poses_empty_under_stamps() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let anims = vcod_common::animtree::PlayerAnims::load(&fs).expect("the player anims");
        let skel = vcod_common::skeleton::Skeleton::build(&[]);
        let mut stamps = DobjStamps::default();
        let pose = stamped_pose(
            &skel,
            &box_body(1, 0.0),
            &anims,
            &mut HitRigs::default(),
            &fs,
            1000,
            Some(&mut stamps),
        );
        assert!(pose.bone_worlds(&skel).is_empty());
    }

    /// A standing box body for the no-paks path, where the link box is the
    /// whole hit.
    fn box_body(slot: usize, x: f32) -> HitBody {
        HitBody {
            slot,
            origin: Vec3::new(x, 0.0, 0.0),
            mins: PLAYER_MINS.into(),
            maxs: PLAYER_MAXS.into(),
            pose: Default::default(),
        }
    }

    /// Combat doc 14.4.
    #[test]
    fn another_body_in_the_line_stops_the_probes_and_the_victims_own_does_not() {
        let at = Vec3::new(0.0, 0.0, 8.0);
        let far = blast_victim(2, 100.0);
        let open = vcod_common::collision::test_world(&[]);
        let own = [box_body(2, 100.0)];
        assert_eq!(can_damage(at, &far, &open, &[], &own, None), 1.0);
        let front = [box_body(1, 50.0), box_body(2, 100.0)];
        assert_eq!(can_damage(at, &far, &open, &[], &front, None), 0.0);
    }

    /// `client-probes/probe_blastbody` on the retail server (combat doc 14.4): the back player
    /// drifts under the blasts' knockback, which takes the last two yaw-0 rows from 13 to 6.
    #[test]
    fn a_body_in_the_line_shields_a_blast_the_way_the_retail_probe_measured() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let anims = vcod_common::animtree::PlayerAnims::load(&fs).expect("the player anims");
        let world = vcod_common::collision::test_world(&[]);
        let mut rigs = HitRigs::default();
        // Carentan's floor at -32 onto the test world's at 0.
        let shift = Vec3::new(226.0, -2424.0, 32.0);
        let at = Vec3::new(-176.8, 2473.1, 7.0) + shift;
        let front_feet = Vec3::new(-226.0, 2424.0, -31.87) + shift;
        // (front yaw, back x, back y, damage); `None` is the corpse.
        let rows: [(Option<f32>, f32, f32, i32); 18] = [
            (Some(0.0), -269.0, 2381.0, 13),
            (Some(0.0), -271.0, 2379.0, 13),
            (Some(0.0), -271.77, 2378.23, 13),
            (Some(0.0), -272.53, 2377.47, 13),
            (Some(0.0), -270.94, 2379.06, 13),
            (Some(0.0), -271.71, 2378.29, 13),
            (Some(0.0), -272.71, 2377.30, 13),
            (Some(0.0), -273.80, 2376.20, 13),
            (Some(0.0), -274.66, 2375.34, 13),
            (Some(0.0), -275.36, 2374.64, 6),
            (Some(0.0), -275.80, 2374.21, 6),
            (Some(135.0), -273.30, 2376.70, 0),
            (Some(180.0), -273.30, 2376.70, 6),
            (Some(225.0), -273.30, 2376.70, 0),
            (Some(270.0), -273.30, 2376.70, 0),
            (Some(315.0), -273.30, 2376.70, 0),
            (None, -273.30, 2376.70, 20),
            (None, -276.51, 2373.49, 20),
        ];
        for (yaw, bx, by, want) in rows {
            let back_feet = Vec3::new(bx, by, -31.99) + shift;
            let mut back = new_for_test(back_feet.into(), 225.0);
            back.assembly = stock_assembly();
            settle(&mut back);
            let mut bodies = vec![back.hit_body(1).expect("a live body")];
            if let Some(yaw) = yaw {
                let mut front = new_for_test(front_feet.into(), yaw);
                front.assembly = stock_assembly();
                front.ps.on_ground = true;
                let inputs = crate::spectate::AnimInputs {
                    anims: &anims,
                    weapon: "m1carbine_mp",
                    weapon_class: "rifle",
                    selects_by: None,
                };
                front.update_anims(
                    &inputs,
                    &vcod_common::net::msg::NULL_USERCMD,
                    (0, 0),
                    &[],
                    &mut draws(),
                );
                settle(&mut front);
                bodies.push(front.hit_body(0).expect("a live body"));
            }
            let victim = BlastVictim {
                slot: 1,
                origin: back_feet,
                link_origin: back_feet.trunc(),
                mins: PLAYER_MINS.into(),
                maxs: PLAYER_MAXS.into(),
                eye: back_feet + Vec3::Z * 60.0,
            };
            let mut posed = facing(&[yaw.unwrap_or(0.0), 225.0]);
            let mut ctx = kept_ctx(&fs, &anims, &mut rigs, 0, &mut posed);
            let blast = |ctx: &mut BoneTraceCtx| {
                let hits = radius_damage(
                    at,
                    500.0,
                    20.0,
                    20.0,
                    None,
                    None,
                    "none",
                    "MOD_EXPLOSIVE",
                    std::slice::from_ref(&victim),
                    Some(&world),
                    &[],
                    &bodies,
                    Some(ctx),
                );
                hits.first().map_or(0, |h| h.damage)
            };
            let got = blast(&mut ctx);
            assert_eq!(got, want, "front yaw {yaw:?}, back at ({bx}, {by})");
            // The poses kept for the next victim, the front player turned to 180 meanwhile.
            if yaw.is_some() && bx == -273.30 {
                let poses = ctx.poses;
                posed[0].set_angles([0.0, 180.0, 0.0]);
                let mut ctx = kept_ctx(&fs, &anims, &mut rigs, 0, &mut posed).keeping(poses);
                assert_eq!(blast(&mut ctx), 6, "front yaw {yaw:?}, then 180");
            }
        }
    }
}
