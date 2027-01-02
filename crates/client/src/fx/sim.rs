//! Particle simulation: instantiates a parsed `.efx` [`efx::Effect`],
//! steps it, and flattens it into [`FxQuad`]/[`FxLight`] data. No wgpu, no
//! wire knowledge. Engine semantics: `docs/research/efx-grammar.md`, R1 to R10.

use crate::fx::efx::{self, Effect, Emitter, Kind, R1, R3, Ramp, RampMode, brake};
use crate::fx::{cod2, cod2_cloud, cod2_tracer, cod4_trail};
use crate::marks::{Fade, MarkRequest};
use glam::{BVec3, Vec3};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, LazyLock};
use vcod_cod2::efx::{attr, spawn};
use vcod_common::asset_source::{Asset, AssetSource};
use vcod_common::collision::{CONTENTS_SOLID, CollisionWorld, Trace};
use vcod_common::fguard;
use vcod_common::pmove::aim::angles_to_axis_msvc;

/// The most elements a pool holds: CoD4's (`FX_ELEM_LIMIT`, iw3mp.exe 0x4a0890), which counts a
/// delayed one from its spawn.
pub const MAX_PARTICLES: usize = 2048;
/// CoD1's pool (CoDMP.exe 0x49f1e0) and CoD2's (`FX_AddPrimitive`, 0x5a62a), of started elements.
const POOL_SLOTS: usize = 1800;
/// Most delayed elements waiting outside the pool; past it no new one comes. Retail's list
/// (0x493870) has no bound; a mod's molotov fills 6100.
const MAX_WAITING: usize = 16 * MAX_PARTICLES;
/// How many effects deep a chain may run. Retail has no guard but its 1800-slot
/// pool; stock chains go 5 deep, and `fx/explosions/moltov_hit.efx` replays
/// itself on impact (grammar doc R10).
pub const MAX_CHAIN_DEPTH: u8 = 8;
/// Elements one top-level spawn and the chains it plays at once may create:
/// `FxRunner { count 2048 playfx itself }` is 2048^depth plays.
const MAX_SPAWN_BUDGET: usize = 4 * MAX_PARTICLES;
/// Most chained effects and most marks waiting to fall due, past which the oldest
/// go, and most elements a frame may start before the pool takes its share.
const MAX_PENDING: usize = 4 * MAX_PARTICLES;
/// `CEmitter::Update` walks its path in 12 ms steps (CoDMP.exe 0x48fd10).
const EMIT_STEP_MS: i64 = 12;
/// `RE_AddLightToScene`'s queue (0x4e9b00): later lights in a frame drop.
pub const MAX_SCENE_LIGHTS: usize = 32;

// Bullet tracers are hardcoded in the retail client: `CG_Tracer` 0x30039590,
// `CG_DrawTracer` 0x300390c0 (grammar doc R8). Addresses below are cgame VAs. The plain streak's
// numbers are CoD2's (`cod2_tracer`).

/// United Offensive's `cg_tracer*lmg` defaults, for an lmg, hmg or umg round
/// (uo cgame vmCvars 0x30455900, 0x304506e0, 0x304407c0; coduo-diff.md 19.2).
const TRACER_CHANCE_HEAVY: f32 = 0.7;
const TRACER_LENGTH_HEAVY: f32 = 220.0;
const TRACER_WIDTH_HEAVY: f32 = 1.6;
/// United Offensive's `cg_tracernightscale` default (vmCvar 0x3048c380): widens
/// every tracer while `sv_night` is set (0x3004853d).
const TRACER_NIGHT_SCALE: f32 = 5.0;
/// Flesh branch only: shorter shots draw nothing (0x30039370).
const TRACER_FLESH_MIN_DIST: f32 = 100.0;
/// Flesh branch only: the segment's near end is drawn from `[50, dist - 10)`
/// (0x300393a0).
const TRACER_FLESH_NEAR: f32 = 50.0;
const TRACER_FLESH_SPREAD_CUT: f32 = 60.0;

/// Where an effect is planted; decides emitter orientation.
#[derive(Clone, Copy, Debug)]
pub enum SpawnAt {
    /// No direction: `EV_PLAY_FX` and an `ET_FX` entity with a zero
    /// `origin2`, which play on [`UP_AXIS`].
    Point {
        pos: Vec3,
    },
    Surface {
        pos: Vec3,
        normal: Vec3,
    },
    Directed {
        pos: Vec3,
        dir: Vec3,
    },
    /// On a tag's own axis, `[forward, left, up]`: syscall 0xe5, what
    /// `EV_PLAY_FX_ON_TAG` plays through (docs/research/efx-grammar.md R10).
    Oriented {
        pos: Vec3,
        axis: [Vec3; 3],
    },
}

/// A tag `playFxOnTag` played on: the entity, and the event's parm, which
/// names the tag through configstring `CS_FX_TAGS + slot`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TagBolt {
    pub entity: u32,
    pub slot: i32,
}

/// A tag's world pose this frame: origin and `[forward, left, up]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TagPose {
    pub origin: Vec3,
    pub axis: [Vec3; 3],
}

impl TagPose {
    /// A muzzle known only by its forward: the frame `MakeNormalVectors`
    /// builds on it, as a `Directed` spawn has.
    pub fn along(origin: Vec3, dir: Vec3) -> TagPose {
        TagPose {
            origin,
            axis: tangent_basis(dir.normalize_or_zero()),
        }
    }

    /// A direction off the tag's axes, in the world; [`Self::unrotate`] goes back.
    fn rotate(&self, v: Vec3) -> Vec3 {
        on_axes(&self.axis, v)
    }

    fn unrotate(&self, v: Vec3) -> Vec3 {
        Vec3::from(self.axis.map(|a| v.dot(a)))
    }

    /// As [`Self::rotate`] and [`Self::unrotate`], a point.
    fn point(&self, p: Vec3) -> Vec3 {
        self.origin + self.rotate(p)
    }

    fn unpoint(&self, p: Vec3) -> Vec3 {
        self.unrotate(p - self.origin)
    }

    /// `at` taken into this frame, or with `back` out of it.
    fn carry(&self, at: SpawnAt, back: bool) -> SpawnAt {
        let pos = |p: Vec3| match back {
            false => self.unpoint(p),
            true => self.point(p),
        };
        let dir = |d: Vec3| match back {
            false => self.unrotate(d),
            true => self.rotate(d),
        };
        match at {
            SpawnAt::Point { pos: p } => SpawnAt::Point { pos: pos(p) },
            SpawnAt::Surface { pos: p, normal } => SpawnAt::Surface {
                pos: pos(p),
                normal: dir(normal),
            },
            SpawnAt::Directed { pos: p, dir: d } => SpawnAt::Directed {
                pos: pos(p),
                dir: dir(d),
            },
            SpawnAt::Oriented { pos: p, axis } => SpawnAt::Oriented {
                pos: pos(p),
                axis: axis.map(dir),
            },
        }
    }
}

fn on_axes(&[x, y, z]: &[Vec3; 3], v: Vec3) -> Vec3 {
    x * v.x + y * v.y + z * v.z
}

/// On the tag's own axes.
impl From<TagPose> for SpawnAt {
    fn from(p: TagPose) -> SpawnAt {
        SpawnAt::Oriented {
            pos: p.origin,
            axis: p.axis,
        }
    }
}

/// Where an effect plays.
#[derive(Clone, Copy, Debug)]
pub enum On {
    At(SpawnAt),
    /// A shooter's muzzle, by [`FxSystem::set_bolts`] key: on its whole pose while it has one,
    /// else at the point.
    Muzzle(u32, SpawnAt),
    /// `CG_PlayFxOnTag` (cgame 0x3001db80): only the effect's `relative` elements follow the tag
    /// after this frame (`PlayEffect` 0x493870, R10).
    Tag(TagBolt, TagPose),
}

/// One play of an effect, for [`FxSystem::play`].
#[derive(Clone, Copy, Debug)]
pub struct Play<'a> {
    pub path: &'a str,
    pub on: On,
    /// Off, its `Decal` elements and those it starts at once place nothing
    /// (`EV_ROCKET_EXPLODE_NOMARKS`).
    pub marks: bool,
    /// What `cullrange` is measured from, where that is not the play's own place: the shooter's or
    /// the entity's `lerpOrigin` or the view weapon's origin (cgame 0x30036cf0, R10), its last
    /// `tag_brass` for brass (0x30038a30).
    pub cull_from: Option<Vec3>,
    pub parent: Parent,
}

impl<'a> Play<'a> {
    pub fn new(path: &'a str, on: On) -> Play<'a> {
        Play {
            path,
            on,
            marks: true,
            cull_from: None,
            parent: Parent::default(),
        }
    }

    pub fn at(path: &'a str, at: SpawnAt) -> Play<'a> {
        Play::new(path, On::At(at))
    }
}

/// A shot's tracer, which retail draws as a hardcoded quad, not an `.efx` (grammar doc R8).
#[derive(Clone, Copy, Debug)]
pub struct TracerShot {
    pub muzzle: Vec3,
    pub impact: Vec3,
    /// `surfType == 7`, which retail draws as a one-frame segment.
    pub flesh: bool,
    /// A United Offensive lmg, hmg or umg round (`ammoType` 3..5), the `*lmg` tracer cvars' (uo
    /// cgame 0x30048d60).
    pub heavy: bool,
    /// Whether the tracer chance still has to be rolled; a server's `EV_BULLET_TRACER` comes
    /// rolled.
    pub roll: bool,
}

/// What a played effect is bolted to (the bolt record of R10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bolt {
    /// A shooter's muzzle, by [`FxSystem::set_bolts`] key.
    Muzzle(u32),
    Tag(TagBolt),
}

/// Verts in world space, ring order for the [0,1,2, 0,2,3] index pattern, clockwise from the
/// side its material's `Cull::Back` leaves.
pub struct FxQuad {
    /// CoD2: the place of its blast among the frame's, the farthest 1 ([`Clusters`]). 0 for a quad
    /// of no CoD2 effect.
    pub blast: u32,
    pub verts: [[f32; 3]; 4],
    pub uvs: [[f32; 2]; 4],
    pub rgba: [f32; 4],
    pub shader: Arc<str>,
    /// `depthHack`: it draws in the view weapon's depth range, over the world.
    pub depth_hack: bool,
}

#[cfg(test)]
impl FxQuad {
    /// Whether the side `Cull::Back` leaves is turned to `eye`.
    pub(crate) fn faces(&self, eye: Vec3) -> bool {
        let v = self.verts.map(|v| Vec3::from(v) - eye);
        let around: Vec3 = (0..4).map(|i| v[i].cross(v[(i + 1) % 4])).sum();
        around.dot(v[0] + v[1] + v[2] + v[3]) > 0.0
    }
}

pub struct FxLight {
    pub pos: [f32; 3],
    pub radius: f32,
    pub rgb: [f32; 3],
}

/// A drawn `Emitter` debris model (`CEmitter::Draw`, CoDMP.exe 0x48f9c0):
/// the model at `origin` with its axes `[forward, left, up]` scaled by
/// the element's `size` (grammar doc R9).
#[derive(Clone, Debug, PartialEq)]
pub struct FxModel {
    pub model: Arc<str>,
    pub origin: Vec3,
    pub axis: [Vec3; 3],
    /// The refEntity scale its LOD distance is divided by: a CoD1 element's
    /// size (0x48fb71..0x48fb7b), 0 on CoD2 and CoD4, which go unread
    /// (xmodel-v14-format.md 5.3.2).
    pub lod_scale: f32,
}

/// An effect with CoD4 physics model elements, played: its path (a
/// [`crate::cod4_fx::key`]) and where.
#[derive(Clone, Debug)]
pub struct PhysPlay {
    pub path: String,
    pub at: SpawnAt,
}

/// What a CoD4 effect takes from the one that started it.
#[derive(Clone, Copy, Debug)]
pub struct Parent {
    /// The runner's owner and sort order, which stands for the effect's own mean (0x4a1f13).
    pub runner: Option<(u64, u8)>,
    /// When the first effect of the chain ends its loops, on the fx clock: that ends every loop
    /// it started by then (0x4a19a0).
    pub stop: f64,
    /// The entity its bullet struck, which a runner hands on (0x4a1f89) and a decal marks (0x4a2683).
    pub struck: Option<u32>,
}

impl Parent {
    /// One of the plays `ids` started it.
    pub(crate) fn is_of(&self, ids: &[u64]) -> bool {
        self.runner.is_some_and(|(owner, _)| ids.contains(&owner))
    }
}

impl Default for Parent {
    fn default() -> Parent {
        Parent {
            runner: None,
            stop: f64::INFINITY,
            struck: None,
        }
    }
}

/// A looping CoD4 effect that a chain started: its loops are [`crate::cod4_fx::Cod4Effects`]' to
/// run from `begin` on.
pub(crate) struct ChainedLoops {
    pub(crate) play: crate::cod4_fx::Play,
    pub(crate) parent: Parent,
    pub(crate) begin: f64,
}

/// A `Sound` block cue for the audio system.
#[derive(Clone, Debug, PartialEq)]
pub struct FxSound {
    pub alias: String,
    pub pos: Vec3,
    pub delay_s: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Behavior {
    Billboard,
    Decal,
    Stretch,
    Light,
    /// `Emitter`: an optional debris model, physics, no sprite (R9).
    Emitter,
    /// `FxRunner`: starts its `playfx` effects, draws nothing (R10).
    Runner,
    NoOp,
}

/// [`Lay`] turns the sprites that do not face the camera.
fn classify(kind: Kind) -> Behavior {
    match kind {
        // CoD2's `Cloud` lives as a sprite does and draws through
        // `FxSystem::clouds` (docs/research/cod2-efx.md 5).
        Kind::Particle | Kind::Line | Kind::OrientedParticle | Kind::Cylinder | Kind::Cloud => {
            Behavior::Billboard
        }
        Kind::Decal => Behavior::Decal,
        Kind::Tail => Behavior::Stretch,
        Kind::Light => Behavior::Light,
        Kind::Emitter => Behavior::Emitter,
        Kind::FxRunner => Behavior::Runner,
        Kind::Sound | Kind::CameraShake | Kind::Flash => Behavior::NoOp,
    }
}

/// What a quad lies along, bolt-local while the particle's `bolt` is set
/// (grammar doc R5).
#[derive(Clone, Copy, Default)]
enum Lay {
    /// The view's axes, or the travel under a `length`.
    #[default]
    View,
    /// A `Line`: from the origin to this point.
    To(Vec3),
    /// An `OrientedParticle`: flat across this normal.
    Across(Vec3),
    /// A CoD4 oriented sprite: along its frame's axes 1 and 2 (iw3mp.exe 0x497c10).
    In(PoseFrame),
    /// A `Cylinder`: a ring round this axis at each end of its length.
    Round(Vec3),
}

impl Lay {
    fn map(self, point: impl Fn(Vec3) -> Vec3, dir: impl Fn(Vec3) -> Vec3) -> Lay {
        match self {
            Lay::View => Lay::View,
            Lay::To(p) => Lay::To(point(p)),
            Lay::Across(n) => Lay::Across(dir(n)),
            Lay::In(f) => Lay::In(PoseFrame::Axes(f.axes(dir))),
            Lay::Round(n) => Lay::Round(dir(n)),
        }
    }
}

#[derive(Default)]
struct Particle {
    spawn: f64, // absolute seconds, after delay
    /// A delayed element's, until it falls due.
    held: Option<Held>,
    lay: Lay,
    life: f32, // seconds
    /// Bolt-local while `bolt` is set, like `vel`, `accel` and `vel_clamp`.
    pos: Vec3,
    vel: Vec3,
    /// `acceleration` with `gravity` added on z, world space.
    accel: Vec3,
    /// Where each axis in `clamped` stops, units/s (UO only).
    vel_clamp: Vec3,
    clamped: BVec3,
    rot: f32,       // degrees
    rot_delta: f32, // degrees per 100 ms
    /// What `rot_delta` gains in a second, and where that ends (UO only).
    rot_accel: f32,
    rot_clamp: Option<f32>,
    /// Half-extent at spawn and at death (grammar doc R4).
    size0: f32,
    size1: f32,
    /// A sprite's vertical half-extent at spawn and at death: `size2` under
    /// `nonUniformScale`, else `size` (grammar doc R4).
    height0: f32,
    height1: f32,
    len0: f32,
    len1: f32, // 0 = billboard, else stretch backwards along vel
    alpha0: f32,
    alpha1: f32,
    rgb0: Vec3,
    rgb1: Vec3,
    /// By [`Ramped`].
    ramps: [LiveRamp; 5],
    /// `useAlpha`: the alpha curve rides the vertex alpha; without it the
    /// curve scales the vertex rgb and the alpha byte is 255 (CoDMP.exe
    /// 0x48e92c..0x48e9a8).
    use_alpha: bool,
    depth_hack: bool,
    physics: bool,
    /// What a move traces, `[min, max]` off `pos`: a point without `useBBox`.
    bbox: [Vec3; 2],
    impact_kills: bool,
    /// `bounce`: the share of the reflected velocity a hit keeps.
    elasticity: f32,
    /// Played where the particle hits, until it comes to rest.
    impact_fx: Option<Arc<str>>,
    /// Played where its life runs out (R10).
    death_fx: Option<Arc<str>>,
    shader: Arc<str>,
    is_light: bool,
    /// `Some` for an `Emitter` element, which draws no sprite.
    debris: Option<Debris>,
    /// An `Emitter`'s `emitfx` state.
    emit: Option<Emit>,
    /// A CoD4 element's `effectEmitted` state.
    emit4: Option<Emit4>,
    /// How many effects up the chain this particle's effect sits.
    depth: u8,
    /// [`Parent::stop`], for the effects it starts.
    stop: f64,
    /// A `relative` element of an effect played on a tag rides that tag
    /// (R10).
    bolt: Option<Bolt>,
    /// The bolt's frame as the particle last stood on it: where a deathfx
    /// plays once the tag is gone.
    last_frame: Option<TagPose>,
    /// A CoD2 element's channels and spawn frame (`fx::cod2`).
    cod2: Option<Box<cod2::Live>>,
    /// [`Emitter::cod4`].
    cod4: bool,
    /// What the light at its effect's start scales the colour by (cod4-effects.md 19).
    lit: Vec3,
    order: Order,
    /// Its place in the pool, once it holds one ([`Slots`]), or [`NO_ELEMENT`].
    slot: Option<usize>,
    /// The origin its effect was played at, and the id of its [`Clusters`] entry.
    played_at: Vec3,
    cluster: u32,
}

/// CoD2's `effectClusters` (`FX_AddPrimitive`, Mac 0x5a62a): an element joins the first cluster
/// within 362 units of its play, and a cluster goes with its last element.
#[derive(Default)]
struct Clusters {
    list: Vec<(u32, Vec3)>,
    last_id: u32,
}

impl Clusters {
    const REACH_SQ: f32 = 131072.0;

    fn join(&mut self, at: Vec3) -> u32 {
        let near = |(_, c): &&(u32, Vec3)| c.distance_squared(at) < Self::REACH_SQ;
        if let Some(&(id, _)) = self.list.iter().find(near) {
            return id;
        }
        self.last_id = self.last_id.wrapping_add(1).max(1);
        self.list.push((self.last_id, at));
        self.last_id
    }

    /// Each cluster's place from `eye`, the farthest 1 (`FX_DrawAll`, Mac 0x5a154).
    fn places(&self, eye: Vec3) -> HashMap<u32, u32> {
        let mut far: Vec<_> = (self.list.iter())
            .map(|&(id, at)| (at.distance_squared(eye), id))
            .collect();
        far.sort_by(|a, b| b.0.total_cmp(&a.0));
        (far.iter().zip(1..)).map(|(&(_, id), k)| (id, k)).collect()
    }
}

/// A CoD1 bullet tracer's: a cgame local entity, outside the pool (grammar doc R8).
const NO_ELEMENT: usize = usize::MAX;

/// The pool's places. On CoD1 (CoDMP.exe 0xc9ce60) a new element takes the slot freed last, and
/// the pool draws in slot order (0x49f1e0).
#[derive(Default)]
struct Slots {
    used: Vec<bool>,
    free: Vec<usize>,
    clusters: Clusters,
}

impl Slots {
    /// Frees the slots of the dead, then gives the new elements of `pool` theirs. A full pool
    /// refuses an element on CoD2 and CoD4, and on CoD1 gives it slot 0, whose element dies
    /// (0x49ecb0).
    fn update(
        &mut self,
        pool: &mut VecDeque<Particle>,
        now: f64,
        rng: &mut Rng,
        chains: &mut Vec<Chain>,
    ) {
        let mut held = vec![false; self.used.len()];
        let mut clusters = HashSet::new();
        for (p, slot) in pool.iter().filter_map(|p| Some((p, p.slot?))) {
            if slot != NO_ELEMENT {
                held[slot] = true;
                clusters.insert(p.cluster);
            }
        }
        self.clusters.list.retain(|(id, _)| clusters.contains(id));
        for (slot, held) in held.iter().enumerate() {
            if self.used[slot] && !held {
                self.free.push(slot);
            }
        }
        self.used = held;
        let mut gone = Vec::new();
        let mut first = None;
        for i in 0..pool.len() {
            let p = &pool[i];
            if p.slot.is_some() {
                continue;
            }
            let limit = if p.cod4 { MAX_PARTICLES } else { POOL_SLOTS };
            let slot = match self.free.pop() {
                Some(slot) => slot,
                None if self.used.len() < limit => {
                    self.used.push(true);
                    self.used.len() - 1
                }
                None if p.cod4 || p.cod2.is_some() => {
                    gone.push(i);
                    continue;
                }
                None => {
                    let old = first.or_else(|| pool.iter().position(|p| p.slot == Some(0)));
                    if let Some(old) = old {
                        let p = &pool[old];
                        if !p.impact_kills {
                            death_chain(p, p.last_frame, now, rng, chains);
                        }
                        gone.push(old);
                    }
                    0
                }
            };
            if slot == 0 {
                first = Some(i);
            }
            pool[i].slot = Some(slot);
            self.used[slot] = true;
            if is_cod2(&pool[i]) {
                pool[i].cluster = self.clusters.join(pool[i].played_at);
            }
        }
        if !gone.is_empty() {
            gone.sort_unstable();
            let mut i = 0;
            pool.retain(|_| {
                i += 1;
                gone.binary_search(&(i - 1)).is_err()
            });
        }
    }
}

/// What a delayed element is still owed as it falls due.
#[derive(Clone, Copy)]
struct Held {
    start: Start,
    /// Kept in its effect's tag's frame till then, and posed on the tag as it then stands
    /// (0x493f40).
    repose: bool,
}

/// What joins an element's motion in world axes in the frame it starts (CoDUOMP.exe
/// 0x4a7eba..0x4a8052).
#[derive(Clone, Copy)]
struct Start {
    /// The share of the wind it takes, 0 to 1.
    wind: f32,
    /// `oppositeAccel`: the acceleration brakes every axis.
    oppose: bool,
    gravity: f32,
}

impl Start {
    fn join(&self, vel: &mut Vec3, accel: &mut Vec3, wind: Vec3) {
        *vel += wind * self.wind;
        if self.oppose {
            let speeds_up = (*vel * *accel).cmpgt(Vec3::splat(1e-7));
            *accel = Vec3::select(speeds_up, -*accel, *accel);
        }
        accel.z += self.gravity;
    }
}

impl Particle {
    /// Moves it into another frame, a tag's or the world.
    fn map(&mut self, point: impl Fn(Vec3) -> Vec3, dir: impl Fn(Vec3) -> Vec3) {
        self.pos = point(self.pos);
        // A CoD4 frame is drawn in the tag's space already, as a model's is: here it would
        // turn twice.
        if !matches!(self.lay, Lay::In(_)) {
            self.lay = self.lay.map(&point, &dir);
        }
        self.vel = dir(self.vel);
        self.accel = dir(self.accel);
        self.vel_clamp = dir(self.vel_clamp);
        if let Some(l) = &mut self.cod2 {
            l.carry(&point, &dir);
        }
        if let Some(e) = &mut self.emit {
            (e.pos, e.vel) = (self.pos, self.vel);
        }
    }

    /// Puts a fresh one that rides its play's tag, or waits on it, into the tag's frame.
    fn take_to_tag(&mut self, em: &Emitter, cx: &SpawnCx) {
        let ridden = cx.ridden(em);
        let Some((id, pose)) = ridden.or_else(|| cx.held_on(em, self.spawn)) else {
            return;
        };
        self.map(|p| pose.unpoint(p), |d| pose.unrotate(d));
        self.bolt = Some(id);
        if ridden.is_some() {
            self.last_frame = Some(pose);
            return;
        }
        if let Some(h) = &mut self.held {
            h.repose = true;
        }
        if let Some(d) = self.debris.as_mut().filter(|d| d.cod4.is_none()) {
            d.angles -= super::vectoangles(pose.axis[0]);
        }
    }

    /// A CoD4 element follows its tag, or stays for good where the tag last stood once it is gone
    /// (iw3mp.exe 0x4a4ff0).
    fn track_tag(&mut self, bolts: &HashMap<Bolt, TagPose>) {
        let Some(id) = self.bolt else {
            return;
        };
        if let Some(&pose) = bolts.get(&id) {
            self.last_frame = Some(pose);
            return;
        }
        let Some(pose) = self.last_frame else {
            return;
        };
        self.bolt = None;
        self.map(|p| pose.point(p), |d| pose.rotate(d));
        // its frame, which `map` leaves alone
        let out = |f: PoseFrame| PoseFrame::Axes(f.axes(|v| pose.rotate(v)));
        if let Lay::In(f) = &mut self.lay {
            *f = out(*f);
        }
        if let Some(c) = self.debris.as_mut().and_then(|d| d.cod4.as_mut()) {
            c.frame = out(c.frame);
        }
    }

    /// Seconds since the spawn, off the f64 clock so it stays exact.
    fn age(&self, now: f64) -> f32 {
        (now - self.spawn) as f32
    }

    /// The age its life goes by: CoD4 counts whole milliseconds (cod4-effects.md 9.1.1.1).
    fn life_age(&self, now: f64) -> f32 {
        match self.cod4 {
            true => (((now - self.spawn) * 1000.0 + 1e-3).floor() / 1000.0) as f32,
            false => self.age(now),
        }
    }

    /// Whether its life ran out, which on CoD4 it has in its last millisecond.
    fn spent(&self, now: f64) -> bool {
        let age = self.life_age(now);
        age > self.life || (self.cod4 && age == self.life)
    }

    /// How far `channel` is from its start to its end, `t` through the life.
    fn ramp(&self, channel: Ramped, t: f32) -> f32 {
        self.ramps[channel as usize].at(t, self.life * 1000.0)
    }

    /// How far through its life the particle is, 0 to 1.
    fn frac(&self, now: f64) -> f32 {
        fguard::clamp(self.life_age(now) / self.life, 0.0, 1.0)
    }
}

/// `CEmitter`'s emit cursor (CoDMP.exe 0x48fcd4, grammar doc R10): the
/// path it walks is its spawn origin and velocity under its current
/// acceleration, not its traced position, so bounces do not move it.
struct Emit {
    fx: Arc<str>,
    pos: Vec3,
    vel: Vec3,
    last_ms: i64,
    /// Units to the next play.
    spacing: f32,
    density: f32,
    variance: f32,
}

/// A CoD4 element's `effectEmitted` cursor (docs/research/cod4-effects.md 15):
/// plays `gap + spread * rand` apart along the element's path.
struct Emit4 {
    fx: Arc<str>,
    /// The spacing's fixed part: the element's `emitDist` draw plus
    /// `emitDistVariance.base`.
    gap: f32,
    /// `emitDistVariance.amplitude`, scaled by a fresh draw each spacing.
    spread: f32,
    /// The element's world position at the last step.
    at: Vec3,
    /// Units travelled since the last play, in 256ths of the widest
    /// spacing: retail keeps the leftover in a byte (`emitResidual`).
    owed: u8,
}

impl Emit4 {
    fn widest(&self) -> f32 {
        self.gap + self.spread
    }
}

/// An effect another one starts: an `FxRunner`'s `playfx`, an `Emitter`'s
/// `emitfx`, a hit's `impactfx`, a death's `deathfx`.
struct Chain {
    due: f64,
    path: Arc<str>,
    at: SpawnAt,
    depth: u8,
    bolt: Option<Bolt>,
    /// `at` is in the bolt's frame, posed on it when the chain falls due
    /// (0x493f40).
    repose: bool,
    parent: Parent,
}

/// An `Emitter` element's own state (`CEmitter`, CoDMP.exe 0x4a02c0).
struct Debris {
    model: Option<Arc<str>>,
    /// Euler angles, degrees.
    angles: Vec3,
    /// Degrees per 100 ms (0x490300 scales by `frametime * 0.01`).
    angle_delta: Vec3,
    /// A CoD4 model element's pose, which takes the place of the three
    /// above's CoD1 spin.
    cod4: Option<Cod4Pose>,
}

/// A CoD4 model element's axes (`FX_DrawElem_Model`, iw3mp.exe 0x497cc0,
/// cod4-effects.md 9.1): its angles at a time, turned through its frame.
struct Cod4Pose {
    /// `spawnAngles` and `angularVelocity` as drawn: degrees, degrees per
    /// ms.
    angles: Vec3,
    rate: Vec3,
    frame: PoseFrame,
    /// `atRestFraction`: the 255ths of its life at which it came to rest,
    /// 255 while it moves.
    at_rest: u8,
}

/// A CoD4 element's frame, bolt-local on a bolted one.
#[derive(Clone, Copy)]
enum PoseFrame {
    Axes([Vec3; 3]),
    /// Run bits 0xc0: built each draw on the spawn offset's direction.
    Offset {
        dir: Vec3,
        sphere: bool,
    },
}

impl PoseFrame {
    fn axes(self, rotate: impl Fn(Vec3) -> Vec3) -> [Vec3; 3] {
        match self {
            PoseFrame::Axes(a) => a.map(rotate),
            PoseFrame::Offset { dir, sphere } => offset_frame(rotate(dir), sphere),
        }
    }
}

/// The ms 0x497c40 turns a CoD4 model element's angles by: its elapsed
/// time, slowed to a stop over the 300 ms after the time it came to rest.
fn spin_msec(elapsed: f32, life: f32, at_rest: u8) -> f32 {
    let rest = f32::from(at_rest) * life / 255.0;
    let d = elapsed - rest;
    if d <= 0.0 {
        elapsed
    } else if d >= 300.0 {
        rest + 150.0
    } else {
        elapsed - d * d / 600.0
    }
}

/// iw3mp.exe 0x4a3e90 and its caller's truncating store.
fn at_rest_fraction(elapsed: f32, life: f32) -> u8 {
    fguard::clamp((elapsed * 255.0 / life - 0.25).ceil(), 0.0, 255.0) as u8
}

/// 0x55fed0: the unit vector off the axis `v` is shortest along (the
/// lower index on a tie), less its share along `v`.
fn perpendicular(v: Vec3) -> Vec3 {
    let sq = v * v;
    let mut i = usize::from(sq.x > sq.y);
    if sq[i] > sq.z {
        i = 2;
    }
    let mut d = v * -v[i];
    d[i] += 1.0;
    d.normalize_or_zero()
}

/// The frame of 0x4a5d30's run bits 0xc0 on `dir` (forward, left, up), `(1, 0,
/// 0)` for no direction. A sphere offset's up is [`perpendicular`] to it; any
/// other's left is z x forward, or y x forward within 0.999 of z.
pub(crate) fn offset_frame(dir: Vec3, sphere: bool) -> [Vec3; 3] {
    let f = dir.try_normalize().unwrap_or(Vec3::X);
    if sphere {
        let up = perpendicular(f);
        [f, up.cross(f), up]
    } else {
        let r = if f.z.abs() < 0.999 { Vec3::Z } else { Vec3::Y };
        let left = r.cross(f).normalize_or_zero();
        [f, left, f.cross(left)]
    }
}

/// Seconds: two times on the fx clock this near are the same millisecond, which retail counts in. The
/// clock starts where the load left it, so its seconds round differently each run.
pub(crate) const SAME_MS_S: f64 = 1e-6;

/// Whether `t` has come by `now`, both on the fx clock.
pub(crate) fn due(t: f64, now: f64) -> bool {
    t <= now + SAME_MS_S
}

/// xorshift64. Also used by `audio::AudioSystem`.
pub(crate) struct Rng(u64);

impl Rng {
    /// `seed` is forced non-zero; xorshift64 is stuck at 0.
    pub(crate) fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub(crate) fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub(crate) fn range(&mut self, a: f32, b: f32) -> f32 {
        a + self.next_f32() * (b - a)
    }
}

fn sample_r1(rng: &mut Rng, r: R1) -> f32 {
    rng.range(r.a, r.b)
}

fn sample_r3(rng: &mut Rng, r: R3) -> Vec3 {
    Vec3::new(
        rng.range(r.a[0], r.b[0]),
        rng.range(r.a[1], r.b[1]),
        rng.range(r.a[2], r.b[2]),
    )
}

/// A curve that holds collapses onto `start`. Both ends are always sampled
/// so the rng stream does not depend on `linear`.
fn sample_curve(rng: &mut Rng, c: &efx::Curve) -> (f32, f32) {
    let a = sample_r1(rng, c.start);
    let b = sample_r1(rng, c.end);
    if c.ramp == Ramp::HOLD { (a, a) } else { (a, b) }
}

fn sample_curve_v3(rng: &mut Rng, c: &efx::CurveV3) -> (Vec3, Vec3) {
    let a = sample_r3(rng, c.start);
    let b = sample_r3(rng, c.end);
    if c.ramp == Ramp::HOLD { (a, a) } else { (a, b) }
}

/// One particle's draw of a channel's [`Ramp`].
#[derive(Clone, Copy)]
struct LiveRamp {
    ramp: Ramp,
    parm: f32,
    /// This frame's random share (0x48e913).
    share: f32,
}

impl Default for LiveRamp {
    fn default() -> LiveRamp {
        LiveRamp {
            ramp: Ramp::LINEAR,
            parm: 0.0,
            share: 1.0,
        }
    }
}

impl LiveRamp {
    /// `peaks`: the channel reads `parm` under a bare `linear` ([`UoRules::peaks`]).
    fn sample(rng: &mut Rng, ramp: Ramp, peaks: bool) -> LiveRamp {
        let parm = match ramp.mode {
            RampMode::None if !(peaks && ramp.linear) => 0.0,
            _ => sample_r1(rng, ramp.parm),
        };
        let mut live = LiveRamp {
            ramp,
            parm,
            share: 1.0,
        };
        live.roll(rng);
        live
    }

    fn roll(&mut self, rng: &mut Rng) {
        if self.ramp.random {
            self.share = rng.next_f32();
        }
    }

    /// How far from `start` to `end` the channel is, `t` through a life of
    /// `life_ms` (CoDMP.exe 0x48e7d0 and its siblings).
    fn at(&self, t: f32, life_ms: f32) -> f32 {
        let linear = if self.ramp.linear { 1.0 - t } else { 1.0 };
        let mark = self.parm * 0.01;
        let mean = |f: f32| {
            if self.ramp.linear {
                (f + linear) * 0.5
            } else {
                f
            }
        };
        let f = match self.ramp.mode {
            // from `end` up to `start` at the peak, then back (CoDUOMP.exe 0x4a1e50)
            RampMode::None if self.parm > 0.0 && self.parm < 0.999 => {
                if t < self.parm {
                    t / self.parm
                } else {
                    (1.0 - t) / (1.0 - self.parm)
                }
            }
            RampMode::None => linear,
            RampMode::NonLinear if t > mark => mean(1.0 - (t - mark) / (1.0 - mark)),
            RampMode::NonLinear => mean(1.0),
            RampMode::Clamp if t < mark => mean((mark - t) / mark),
            RampMode::Clamp => mean(0.0),
            RampMode::Wave => (t * life_ms * self.parm * WAVE_STEP).cos() * linear,
        };
        1.0 - f * self.share
    }
}

/// `wave`'s radians a millisecond for each unit of `parm` (CoDMP.exe 0x569134).
const WAVE_STEP: f32 = 0.003_141_59;

/// CoD1's animated channels, each at its [`LiveRamp`] in `Particle::ramps`.
#[derive(Clone, Copy)]
enum Ramped {
    Size,
    Height,
    Length,
    Alpha,
    Rgb,
}

impl SpawnAt {
    /// Its point and the emitter frame it plays in, `[forward, left, up]`.
    pub fn frame(self) -> (Vec3, [Vec3; 3]) {
        (spawn_pos(self), spawn_frame(self))
    }
}

fn spawn_pos(at: SpawnAt) -> Vec3 {
    match at {
        SpawnAt::Point { pos }
        | SpawnAt::Surface { pos, .. }
        | SpawnAt::Directed { pos, .. }
        | SpawnAt::Oriented { pos, .. } => pos,
    }
}

/// The axes `axisFromSphere` gives an element spread along `radial`: a cylinder's stand on the
/// world's z (CoDMP.exe 0x494050, CoD2's Mac `FX_CalcOriginAndAxis`).
fn spread_axes(spawn_flags: u32, radial: Vec3) -> [Vec3; 3] {
    if spawn_flags & spawn::ORG_ON_SPHERE != 0 {
        return tangent_basis(radial);
    }
    let up = if radial.z == 1.0 { Vec3::Y } else { Vec3::Z };
    let right = up.cross(radial).normalize_or_zero();
    [radial, right, radial.cross(right)]
}

/// The effect axis a direction plays on: `MakeNormalVectors` (CoDMP.exe
/// 0x42e1b0), run by syscall 0xe4 (docs/research/efx-grammar.md R11).
pub(super) fn tangent_basis(axis: Vec3) -> [Vec3; 3] {
    let r = Vec3::new(axis.z, -axis.x, axis.y);
    let right = (r - axis * r.dot(axis)).normalize_or_zero();
    [axis, right, right.cross(axis)]
}

/// Syscall 0xe3's fixed axis (CoDMP.exe 0x4936c0), what an effect played
/// with no direction gets: forward up, then world x and y.
const UP_AXIS: [Vec3; 3] = [Vec3::Z, Vec3::X, Vec3::Y];

const WORLD_AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];

/// Rotate the 2D basis `(x, y)` by `rad` radians in their shared plane.
fn rotate2(x: Vec3, y: Vec3, rad: f32) -> (Vec3, Vec3) {
    let (s, c) = rad.sin_cos();
    (x * c + y * s, y * c - x * s)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The `orgOnSphere` or `orgOnCylinder` offset (grammar doc R6), the cylinder round the play's
/// forward axis; else none.
fn spawn_offset(rng: &mut Rng, em: &Emitter, [f, a1, a2]: [Vec3; 3]) -> Vec3 {
    use std::f32::consts::{PI, TAU};
    if em.spawn_flags & spawn::ORG_ON_SPHERE != 0 {
        let radius = sample_r1(rng, em.radius);
        let (s, c) = (rng.next_f32() * TAU).sin_cos();
        if em.cod4 {
            // Uniform on the sphere (iw3mp.exe 0x49f8e0).
            let z = 1.0 - 2.0 * rng.next_f32();
            let r = (1.0 - z * z).max(0.0).sqrt();
            return Vec3::new(r * c, r * s, z) * radius;
        }
        // An even angle from the pole, and `height` on z (CoDMP.exe 0x494050).
        let height = sample_r1(rng, em.height);
        let (r, z) = (rng.next_f32() * PI).sin_cos();
        Vec3::new(radius * r * c, radius * r * s, height * z)
    } else if em.spawn_flags & spawn::ORG_ON_CYLINDER != 0 {
        let radius = sample_r1(rng, em.radius);
        let height = sample_r1(rng, em.height);
        let (s, c) = (rng.next_f32() * TAU).sin_cos();
        // CoD4's height runs from the play's point (iw3mp.exe 0x4a5bad), the others' round it.
        let along = match em.cod4 {
            true => height,
            false => rng.range(-0.5, 0.5) * height,
        };
        f * along + (a1 * c + a2 * s) * radius
    } else {
        Vec3::ZERO
    }
}

/// One [`FxSound`] per alias of a `Sound` block; origin and delay are
/// sampled once per block, since it has no `count`.
fn spawn_sound_cues(rng: &mut Rng, em: &Emitter, at: SpawnAt) -> Vec<FxSound> {
    if em.kind != Kind::Sound || em.sounds.is_empty() {
        return Vec::new();
    }
    let pos = spawn_pos(at) + sample_r3(rng, em.origin);
    let delay_s = sample_r1(rng, em.delay) / 1000.0;
    em.sounds
        .iter()
        .map(|alias| FxSound {
            alias: alias.clone(),
            pos,
            delay_s,
        })
        .collect()
}

/// A `Decal` element waiting for its delay.
struct PendingMark {
    due: f64,
    req: MarkRequest,
    /// The tag a delayed `Decal` of an effect on a tag waits on: `req`'s
    /// origin and direction are in its frame, posed when it falls due
    /// (0x493f40).
    repose: Option<Bolt>,
}

/// A camera's frustum as `FX_SetNextUpdateCamera` builds it: the view's
/// forward plane through the eye, then its four sides, each `(normal,
/// distance)` with the normal inward (cod4-effects.md 18).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frustum {
    planes: [(Vec3, f32); 5],
}

impl Frustum {
    /// The frustum of an eye at `pos` along `fwd`, `left` and `up`,
    /// `tan_x` and `tan_y` the tangents of its half fovs.
    pub fn new(pos: Vec3, (fwd, left, up): (Vec3, Vec3, Vec3), tan_x: f32, tan_y: f32) -> Frustum {
        let side = |t: f32, axis: Vec3| {
            let c = 1.0 / (t * t + 1.0).sqrt();
            (fwd * (t * c) + axis * c, fwd * (t * c) - axis * c)
        };
        let (l, r) = side(tan_x, left);
        let (u, d) = side(tan_y, up);
        let plane = |n: Vec3| (n, n.dot(pos));
        Frustum {
            planes: [plane(fwd), plane(l), plane(r), plane(u), plane(d)],
        }
    }

    /// `FX_CullSphere` (iw3mp.exe 0x4a6290): the sphere lies wholly behind
    /// one plane.
    pub fn culls(&self, centre: Vec3, radius: f32) -> bool {
        self.planes
            .iter()
            .any(|(n, d)| n.dot(centre) - d <= -radius)
    }
}

/// Where one spawn's elements land.
struct SpawnOut<'a> {
    particles: &'a mut VecDeque<Particle>,
    waiting: &'a mut Vec<Particle>,
    marks: &'a mut Vec<PendingMark>,
    chains: &'a mut Vec<Chain>,
    trails: &'a mut Vec<(Bolt, cod4_trail::Trail)>,
    /// What is left of [`MAX_SPAWN_BUDGET`].
    budget: &'a mut usize,
}

/// What one effect spawn shares between its elements.
#[derive(Clone, Copy)]
struct SpawnCx {
    at: SpawnAt,
    now: f64,
    /// The camera, for `cullrange`.
    view: Option<Vec3>,
    /// The origin `PlayEffect` was handed, which `cullrange` measures from
    /// (0x4939e5) where a tag's pose replaces it for the spawn; `None` is
    /// the spawn's own origin.
    cull_from: Option<Vec3>,
    /// The camera's frustum, for `frustumCull` (CoD4 only).
    frustum: Option<Frustum>,
    uo: UoRules,
    wind: Vec3,
    /// The light at `at`, for a CoD4 effect with an element that takes some.
    light: Option<[u8; 3]>,
    /// This play of the effect, and the one whose runner started it, or itself.
    instance: u64,
    owner: u64,
    /// [`Parent::runner`]'s.
    sort: Option<u8>,
    /// [`Parent::stop`].
    stop: f64,
    /// [`Parent::struck`].
    struck: Option<u32>,
    depth: u8,
    /// The tag the effect was played on, and its frame when it is posed.
    bolt: Option<(Bolt, Option<TagPose>)>,
}

/// The emitter frame of `at`: forward along its direction or normal.
fn spawn_frame(at: SpawnAt) -> [Vec3; 3] {
    match at {
        SpawnAt::Directed { dir, .. } => tangent_basis(dir.normalize_or_zero()),
        SpawnAt::Surface { normal, .. } => tangent_basis(normal.normalize_or_zero()),
        SpawnAt::Point { .. } => UP_AXIS,
        SpawnAt::Oriented { axis, .. } => axis,
    }
}

/// `at` moved to `pos`, its direction or normal kept.
fn spawn_moved(at: SpawnAt, pos: Vec3) -> SpawnAt {
    match at {
        SpawnAt::Point { .. } => SpawnAt::Point { pos },
        SpawnAt::Surface { normal, .. } => SpawnAt::Surface { pos, normal },
        SpawnAt::Directed { dir, .. } => SpawnAt::Directed { pos, dir },
        SpawnAt::Oriented { axis, .. } => SpawnAt::Oriented { pos, axis },
    }
}

/// The sampled `origin` in the emitter frame unless cheapOrgCalc (R6),
/// then spread by orgOnSphere/orgOnCylinder: (centre, spawn point).
fn element_origin(rng: &mut Rng, em: &Emitter, at: SpawnAt, frame: [Vec3; 3]) -> (Vec3, Vec3) {
    let mut offset = sample_r3(rng, em.origin);
    if em.spawn_flags & spawn::CHEAP_ORG_CALC == 0 {
        offset = on_axes(&frame, offset);
    }
    let center = spawn_pos(at) + offset;
    (center, center + spawn_offset(rng, em, frame))
}

impl SpawnCx {
    /// The play's tag, where it poses.
    fn posed(&self) -> Option<(Bolt, TagPose)> {
        self.bolt.and_then(|(id, pose)| Some((id, pose?)))
    }

    /// The tag a `relative` element rides.
    fn ridden(&self, em: &Emitter) -> Option<(Bolt, TagPose)> {
        self.posed().filter(|_| em.flags & attr::RELATIVE != 0)
    }

    /// The tag in whose frame an element that starts at `spawn` waits until it falls due. CoD4's
    /// has its place from the play on (iw3mp.exe 0x4a276b).
    fn held_on(&self, em: &Emitter, spawn: f64) -> Option<(Bolt, TagPose)> {
        self.posed().filter(|_| !em.cod4 && !due(spawn, self.now))
    }

    /// Tested at the play, and for good (CoDMP.exe 0x493a1f, grammar doc R9).
    fn past_cullrange(&self, em: &Emitter) -> bool {
        let from = self.cull_from.unwrap_or(spawn_pos(self.at));
        let past = |view: Vec3| (from - view).length() > em.cullrange;
        em.cullrange > 0.0 && self.view.is_some_and(past)
    }

    fn culled(&self, em: &Emitter) -> bool {
        let at = spawn_pos(self.at);
        let prim = em.cod2.as_ref().map(|el| &el.prim);
        // `relative` on a tag that is gone (0x494050's 0x200000 branch, R10).
        let tag_gone = em.flags & attr::RELATIVE != 0 && matches!(self.bolt, Some((_, None)));
        // CoD2's `spawnRange` also has a near end (cod2-efx.md 4.1).
        let too_near = |view: Vec3| prim.is_some_and(|p| (at - view).length() < p.spawn_range.0);
        // `FX_CullElemForSpawn` (iw3mp.exe 0x4a0b90; cod4-effects.md 18).
        let frustum_cull = prim.filter(|p| p.has_spawn(spawn::FRUSTUM_CULL));
        let out_of_sight =
            |f: &Frustum| frustum_cull.is_some_and(|p| f.culls(at, p.spawn_frustum_cull_radius));
        tag_gone
            || self.past_cullrange(em)
            || self.view.is_some_and(too_near)
            || self.frustum.as_ref().is_some_and(out_of_sight)
    }
}

fn spawn_emitter(rng: &mut Rng, out: &mut SpawnOut, em: &Emitter, cx: &SpawnCx) {
    let behavior = classify(em.kind);
    if behavior == Behavior::NoOp {
        return;
    }
    if let Some(def) = &em.cod4_trail {
        start_trail(rng, out.trails, em, def, cx);
        return;
    }
    if cx.culled(em) {
        return;
    }
    // Clamped so a malformed count (1e9) does not spin the loop.
    let count = (sample_r1(rng, em.count).round().max(0.0) as usize).min(MAX_PARTICLES);
    let even = even_step(em, count);
    let first = if cx.uo.even_from_min { em.delay.a } else { 0.0 };
    for index in 0..count {
        if *out.budget == 0 {
            break;
        }
        *out.budget -= 1;
        let delay = match even {
            Some(step) => (index as f32 * step + first).trunc() / 1000.0,
            None if em.cod4 => sample_r1(rng, em.delay) / 1000.0,
            None => sample_r1(rng, em.delay).trunc() / 1000.0,
        };
        let spawn = cx.now + f64::from(delay);
        match behavior {
            Behavior::Runner => out.chains.extend(runner_chain(rng, em, cx, spawn)),
            Behavior::Decal => out.marks.push(decal_mark(rng, em, cx, spawn)),
            _ => {
                let Some(mut p) = draw_particle(rng, em, cx, index as u32, spawn) else {
                    continue;
                };
                p.take_to_tag(em, cx);
                if p.held.is_some() && !p.cod4 {
                    if out.waiting.len() < MAX_WAITING {
                        out.waiting.push(p);
                    }
                } else if out.particles.len() < MAX_PENDING {
                    out.particles.push_back(p);
                }
            }
        }
    }
}

/// A CoD4 trail drops its cross-sections as the effect's tag moves; an effect on no tag never
/// moves, so it draws none.
fn start_trail(
    rng: &mut Rng,
    trails: &mut Vec<(Bolt, cod4_trail::Trail)>,
    em: &Emitter,
    def: &cod4_trail::TrailDef,
    cx: &SpawnCx,
) {
    let (Some((id, pose)), Some(el)) = (cx.posed(), &em.cod2) else {
        return;
    };
    let shader = pick(rng, &em.shaders).cloned().unwrap_or_default();
    let trail = cod4_trail::Trail::start(el.clone(), def.clone(), shader, pose, cx.now, rng);
    trails.push((id, trail));
    if trails.len() > MAX_TRAILS {
        trails.remove(0);
    }
}

/// `evenDistribution` spreads the delays by the spawn's index, this many ms apart (CoDMP.exe
/// 0x493a6b, grammar doc R6; CoD2's `FxScheduler::PlayEffect`).
fn even_step(em: &Emitter, count: usize) -> Option<f32> {
    (em.spawn_flags & spawn::EVEN_DISTRIBUTION != 0)
        .then(|| (em.delay.b - em.delay.a).abs() / count.max(1) as f32)
}

/// Case 10 of the spawner: the element's origin and frame, then PlayEffect on one `playfx` entry
/// (0x492780 picks).
fn runner_chain(rng: &mut Rng, em: &Emitter, cx: &SpawnCx, spawn: f64) -> Option<Chain> {
    let (_, pos) = element_origin(rng, em, cx.at, spawn_frame(cx.at));
    let fx = pick(rng, &em.play_fx)?;
    let at = spawn_moved(cx.at, pos);
    let tag = cx.held_on(em, spawn);
    Some(Chain {
        due: spawn,
        path: fx.clone(),
        at: tag.map_or(at, |(_, pose)| pose.carry(at, false)),
        depth: cx.depth + 1,
        bolt: cx.bolt.map(|(id, _)| id),
        repose: tag.is_some(),
        parent: Parent {
            runner: em.cod4.then_some((cx.owner, em.sort_order[0])),
            stop: cx.stop,
            struck: cx.struck,
        },
    })
}

/// What a `Decal` element hands `CG_ImpactMark` (CoDMP.exe 0x496896); its
/// `size` is the radius.
fn decal_mark(rng: &mut Rng, em: &Emitter, cx: &SpawnCx, spawn: f64) -> PendingMark {
    let life = sample_r1(rng, em.life) / 1000.0;
    let mut origin = spawn_pos(cx.at);
    let mut dir = match cx.at {
        SpawnAt::Surface { normal, .. } => normal,
        SpawnAt::Directed { dir, .. } => dir,
        SpawnAt::Oriented { axis, .. } => axis[0],
        SpawnAt::Point { .. } => Vec3::Z,
    };
    let tag = cx.held_on(em, spawn);
    if let Some((_, pose)) = tag {
        (origin, dir) = (pose.unpoint(origin), pose.unrotate(dir));
    }
    let orientation = sample_r1(rng, em.rotation);
    let (radius, _) = sample_curve(rng, &em.size);
    let (alpha, _) = sample_curve(rng, &em.alpha);
    let (rgb, _) = sample_curve_v3(rng, &em.rgb);
    let shader = pick(rng, &em.shaders);
    PendingMark {
        due: spawn,
        req: MarkRequest {
            shader: shader.map_or_else(String::new, |s| s.to_string()),
            origin,
            dir,
            orientation,
            rgba: [rgb.x, rgb.y, rgb.z, alpha],
            fade: match cx.uo.late_fade {
                true => Fade::UoAlpha,
                false => Fade::Alpha,
            },
            radius,
            life_ms: (!em.cod4).then(|| (life * 1000.0).round() as i32),
            entity: cx.struck,
        },
        repose: tag.map(|(id, _)| id),
    }
}

/// Element `index` of its play in the world, off any tag. `None` for an explicit `life 0`, which
/// would make the age fraction 0/0.
fn draw_particle(
    rng: &mut Rng,
    em: &Emitter,
    cx: &SpawnCx,
    index: u32,
    spawn: f64,
) -> Option<Particle> {
    let at = cx.at;
    let behavior = classify(em.kind);
    let life = sample_r1(rng, em.life) / 1000.0;
    if life <= 0.0 {
        return None;
    }
    let ridden = cx.ridden(em).map(|(_, pose)| pose);

    let frame = spawn_frame(at);
    let (center, pos) = element_origin(rng, em, at, frame);
    // axisFromSphere: the frame turns to the way the spread took the element.
    let spread = (pos - center)
        .try_normalize()
        .filter(|_| em.spawn_flags & spawn::AXIS_FROM_SPHERE != 0)
        .map(|radial| spread_axes(em.spawn_flags, radial));
    let axes = spread.unwrap_or(frame);
    // The absoluteVel and absoluteAccel spawnFlags (not flags) keep a
    // vector world-space (grammar doc R6).
    let turned = |v: Vec3| on_axes(&axes, v);
    let mut vel = sample_r3(rng, em.velocity);
    if em.flags & attr::ABSOLUTE_VEL == 0 {
        vel = turned(vel);
    }
    let mut accel = sample_r3(rng, em.accel);
    if em.flags & attr::ABSOLUTE_VEL2 == 0 {
        accel = turned(accel);
    }
    let pose = em.cod4_frame.map(|run| match run {
        efx::Cod4Frame::World => PoseFrame::Axes(WORLD_AXES),
        // a bolted element turns with the tag as it stands
        efx::Cod4Frame::Effect => PoseFrame::Axes(match ridden {
            None => frame,
            Some(_) => WORLD_AXES,
        }),
        efx::Cod4Frame::Offset { sphere } => PoseFrame::Offset {
            dir: ridden.map_or(pos - center, |f| f.unrotate(pos - center)),
            sphere,
        },
    });
    let lay = match em.kind {
        // Off the play's point, not off `origin` (CoDMP.exe 0x494050).
        Kind::Line => {
            let end = sample_r3(rng, em.origin2);
            Lay::To(spawn_pos(at) + turned(end))
        }
        Kind::OrientedParticle => pose.map_or(Lay::Across(axes[0]), Lay::In),
        Kind::Cylinder => Lay::Round(axes[0]),
        _ => Lay::View,
    };

    let brakes = if cx.uo.brakes { em.brakes } else { 0 };
    let start = Start {
        wind: match em.cod2 {
            None if em.flags & attr::AFFECTED_BY_WIND != 0 => sample_r1(rng, em.wind) * 0.01,
            _ => 0.0,
        },
        oppose: brakes & brake::OPPOSITE_ACCEL != 0,
        gravity: sample_r1(rng, em.gravity),
    };
    let held = !due(spawn, cx.now);
    if !held {
        start.join(&mut vel, &mut accel, cx.wind);
    }
    let clamped = BVec3::new(
        brakes & brake::CLAMP_VELOCITY_X != 0,
        brakes & brake::CLAMP_VELOCITY_Y != 0,
        brakes & brake::CLAMP_VELOCITY_Z != 0,
    );
    // Turned with the velocity, though the flags name the axes it ends up on (0x4a7d2c).
    let mut vel_clamp = Vec3::ZERO;
    if clamped.any() {
        vel_clamp = Vec3::select(clamped, sample_r3(rng, em.velocity_clamp), Vec3::ZERO);
        if em.flags & attr::ABSOLUTE_VEL == 0 {
            vel_clamp = turned(vel_clamp);
        }
    }
    let rot = sample_r1(rng, em.rotation);
    let mut rot_delta = sample_r1(rng, em.rotation_delta);
    let (mut rot_accel, mut rot_clamp) = (0.0, None);
    if cx.uo.brakes {
        rot_accel = sample_r1(rng, em.rotation_accel);
        if brakes & brake::OPPOSITE_ROTATION != 0 && rot_accel * rot_delta > 0.0 {
            rot_accel = -rot_accel;
        }
        if brakes & brake::CLAMP_ROTATION != 0 {
            let clamp = sample_r1(rng, em.rotation_clamp);
            // Already past it and going on (0x4a86d1).
            if (rot_delta - clamp) * rot_accel > 0.0 {
                (rot_delta, rot_accel) = (clamp, 0.0);
            }
            rot_clamp = Some(clamp);
        }
    }
    let (size0, size1) = sample_curve(rng, &em.size);
    // The constructor copies `size` into `size2` without the flag
    // (CoDMP.exe 0x49f360), but on a `Cylinder` (0x49ffb0).
    let own_height = em.non_uniform_scale || em.kind == Kind::Cylinder;
    let (height0, height1) = if own_height {
        sample_curve(rng, &em.size2)
    } else {
        (size0, size1)
    };
    // A `Tail` and a `Cylinder` have a `length` (grammar doc R3); sprites
    // carrying one (fx/muzzleflashes/heavy.efx) stay square.
    let (len0, len1) = match sample_curve(rng, &em.length) {
        l if behavior == Behavior::Stretch || em.kind == Kind::Cylinder => l,
        _ => (0.0, 0.0),
    };
    let (alpha0, alpha1) = sample_curve(rng, &em.alpha);
    let (rgb0, rgb1) = sample_curve_v3(rng, &em.rgb);
    let height = if own_height {
        em.size2.ramp
    } else {
        em.size.ramp
    };
    let ramps = [
        em.size.ramp,
        height,
        em.length.ramp,
        em.alpha.ramp,
        em.rgb.ramp,
    ];
    let mut ramps = [
        Ramped::Size,
        Ramped::Height,
        Ramped::Length,
        Ramped::Alpha,
        Ramped::Rgb,
    ]
    .map(|c| {
        let peaks = cx.uo.peaks && !matches!(c, Ramped::Length);
        LiveRamp::sample(rng, ramps[c as usize], peaks)
    });
    if !own_height {
        ramps[Ramped::Height as usize].parm = ramps[Ramped::Size as usize].parm;
    }
    let elasticity = em.bounce.map_or(0.0, |b| sample_r1(rng, b));
    let impact_fx = pick(rng, &em.impact_fx).cloned();
    let death_fx = pick(rng, &em.death_fx).cloned();
    let shader = pick(rng, &em.shaders).cloned().unwrap_or_default();
    let debris = (behavior == Behavior::Emitter)
        .then(|| draw_debris(rng, em, pose, ridden.is_none().then_some(frame[0])));
    // `CEmitter` (0x4a02c0) starts its cursor at its own origin and
    // velocity; the first spacing is drawn like every later one.
    let mut emit = match pick(rng, &em.emit_fx) {
        Some(fx) if behavior == Behavior::Emitter && em.cod4_emit.is_none() => {
            let density = sample_r1(rng, em.density);
            let variance = sample_r1(rng, em.variance);
            Some(Emit {
                fx: fx.clone(),
                pos,
                vel,
                last_ms: (spawn * 1000.0).round() as i64,
                spacing: emit_spacing(rng, density, variance),
                density,
                variance,
            })
        }
        _ => None,
    };
    let emit4 = em.cod4_emit.and_then(|c| {
        let fx = pick(rng, &em.emit_fx)?;
        Some(Emit4 {
            fx: fx.clone(),
            gap: sample_r1(rng, c.dist) + c.variance_base,
            spread: c.variance_amp,
            at: pos,
            owed: 0,
        })
    });
    // A CoD2 element moves on its curves from here, on the effect's axis or, under
    // axisFromSphere, the spread's; CoD4's on its run frame (iw3mp.exe 0x4a5f30).
    let cod2 = em.cod2.as_ref().map(|el| {
        let axis = spread.unwrap_or_else(|| match em.cod4_frame {
            Some(efx::Cod4Frame::World) => WORLD_AXES,
            Some(efx::Cod4Frame::Offset { sphere }) => offset_frame(pos - center, sphere),
            _ => frame,
        });
        let from = (pos, axis);
        let l = cod2::Live::spawn(
            el.clone(),
            rng,
            from,
            Vec3::Z,
            life * 1000.0,
            &shader,
            index,
        );
        vel = (l.position(0.001) - l.position(0.0)) / 0.001;
        if let Some(e) = &mut emit {
            e.vel = vel;
        }
        Box::new(l)
    });
    Some(Particle {
        spawn,
        held: held.then_some(Held {
            start,
            repose: false,
        }),
        lay,
        life,
        pos,
        vel,
        accel,
        vel_clamp,
        clamped,
        rot,
        rot_delta,
        rot_accel,
        rot_clamp,
        size0,
        size1,
        height0,
        height1,
        len0,
        len1,
        alpha0,
        alpha1,
        rgb0,
        rgb1,
        ramps,
        use_alpha: em.flags & attr::USE_ALPHA != 0,
        depth_hack: em.flags & attr::DEPTH_HACK != 0,
        // `bounce` and an `impactfx` list each turn physics on (R9).
        physics: em.flags & attr::USE_PHYSICS != 0
            || em.bounce.is_some()
            || !em.impact_fx.is_empty(),
        bbox: em.bbox,
        impact_kills: em.flags & attr::IMPACT_KILLS != 0,
        elasticity,
        impact_fx,
        death_fx,
        shader,
        is_light: behavior == Behavior::Light,
        debris,
        emit,
        emit4,
        depth: cx.depth,
        stop: cx.stop,
        cod2,
        cod4: em.cod4,
        lit: cx.light.map_or(Vec3::ONE, |l| lit_scale(l, em.light_frac)),
        order: Order {
            instance: cx.instance,
            owner: cx.owner,
            effect: cx.sort.unwrap_or(em.sort_order[1]),
            elem: em.sort_order[0],
        },
        played_at: spawn_pos(at),
        ..Particle::default()
    })
}

/// `forward` is the play's; `None` for a model on a tag, whose angles are in the tag's frame.
fn draw_debris(
    rng: &mut Rng,
    em: &Emitter,
    pose: Option<PoseFrame>,
    forward: Option<Vec3>,
) -> Debris {
    // The models list turns `useModel` on (0x49cae0).
    let model = pick(rng, &em.models).cloned();
    let angles = sample_r3(rng, em.angle);
    let angle_delta = sample_r3(rng, em.angle_delta);
    match pose {
        Some(frame) => Debris {
            model,
            angles: Vec3::ZERO,
            angle_delta: Vec3::ZERO,
            cod4: Some(Cod4Pose {
                angles,
                // degrees per second to per ms
                rate: angle_delta / 1000.0,
                frame,
                at_rest: 255,
            }),
        },
        None => Debris {
            model,
            angles: forward.map_or(angles, |f| angles + super::vectoangles(f)),
            angle_delta,
            cod4: None,
        },
    }
}

/// 0x4902a9; `CEmitter`'s constructor draws the first the same way.
fn emit_spacing(rng: &mut Rng, density: f32, variance: f32) -> f32 {
    density + variance * (2.0 * rng.next_f32() - 1.0)
}

/// One entry at random, as the shader, model and impact lists are drawn.
fn pick<'a, T>(rng: &mut Rng, list: &'a [T]) -> Option<&'a T> {
    if list.is_empty() {
        return None;
    }
    let idx = ((rng.next_f32() * list.len() as f32) as usize).min(list.len() - 1);
    list.get(idx)
}

/// `v` cut to its newest `cap` entries.
fn drop_oldest<T>(v: &mut Vec<T>, cap: usize) {
    let excess = v.len().saturating_sub(cap);
    v.drain(..excess);
}

/// What stops a colliding particle.
pub trait FxWorld {
    fn fx_trace(&self, start: Vec3, end: Vec3, bbox: [Vec3; 2]) -> Trace;
}

impl FxWorld for CollisionWorld {
    fn fx_trace(&self, start: Vec3, end: Vec3, [mins, maxs]: [Vec3; 2]) -> Trace {
        self.move_trace(start, end, mins, maxs, CONTENTS_SOLID)
    }
}

/// Per-frame inputs [`step_pool`] shares between particles.
struct StepCx<'a> {
    dt: f32,
    now: f64,
    world: Option<&'a dyn FxWorld>,
    bolts: &'a HashMap<Bolt, TagPose>,
    wind: Vec3,
}

/// A delayed element starts in the frame it falls due in, at age 0, moved on by what it is late
/// (CoDMP.exe 0x493f40, 0x494050; CoD2's Mac `FX_AddPrimitive` 0x5a62a).
fn start_late(p: &mut Particle, now: f64) {
    let late = (now - p.spawn) as f32;
    p.spawn = now;
    if let Some(l) = &mut p.cod2 {
        l.origin = l.position(late);
        p.pos = l.origin;
    } else {
        p.vel += p.accel * late;
        p.pos += p.vel * (late + 0.5 * late * late);
    }
    if let Some(e) = &mut p.emit {
        e.pos = p.pos;
        e.vel = p.vel;
        e.last_ms = (now * 1000.0).round() as i64;
    }
}

/// What a frame does to a sprite's spin (CoDMP.exe 0x48e9c0, CoDUOMP.exe 0x4a20c0): it dies away
/// by itself, or runs on `rotationAccel` up to its clamp.
fn spin(p: &mut Particle, dt: f32) {
    let from = f64::from(p.rot_delta);
    // Compared before it is rounded: a sum that comes out on the clamp has passed it.
    let to = from + f64::from(p.rot_accel) * f64::from(dt);
    let left = |v: f64| p.rot_clamp.map_or(0.0, |clamp| f64::from(clamp) - v);
    if left(to) * left(from) < 0.0 {
        p.rot_delta = p.rot_clamp.take().unwrap_or_default();
        p.rot_accel = 0.0;
    } else if p.rot_clamp.is_none() && p.rot_accel.abs() <= 1e-6 {
        p.rot_delta *= 1.0 - dt * 0.65;
    } else {
        p.rot_delta = to as f32;
    }
}

/// Delayed particles wait, expired ones drop. Effects the step starts
/// (impacts, emits, deaths) land in `chains`.
fn step_pool(pool: &mut VecDeque<Particle>, cx: &StepCx, rng: &mut Rng, chains: &mut Vec<Chain>) {
    let (dt, now) = (cx.dt, cx.now);
    pool.retain_mut(|p| {
        if p.cod4 {
            p.track_tag(cx.bolts);
        }
        if now < p.spawn {
            return true;
        }
        if let Some(Held { start, repose }) = p.held.take() {
            let tag = p.bolt.and_then(|id| cx.bolts.get(&id).copied());
            if repose {
                // Posed on the tag as it stands now; a tag that no longer poses
                // spawns nothing (0x493f40, by its call of 0x49e8d0).
                let Some(f) = tag else {
                    return false;
                };
                p.bolt = None;
                p.map(|v| f.point(v), |d| f.rotate(d));
                if let Some(e) = &mut p.emit4 {
                    e.at = p.pos;
                }
                if let Some(d) = p.debris.as_mut().filter(|d| d.cod4.is_none()) {
                    d.angles += super::vectoangles(f.axis[0]);
                }
            }
            match tag.filter(|_| !repose) {
                Some(f) => {
                    let (mut vel, mut accel) = (f.rotate(p.vel), f.rotate(p.accel));
                    start.join(&mut vel, &mut accel, cx.wind);
                    (p.vel, p.accel) = (f.unrotate(vel), f.unrotate(accel));
                }
                None => start.join(&mut p.vel, &mut p.accel, cx.wind),
            }
            if !p.cod4 {
                start_late(p, now);
            }
        }
        let frame = match p.bolt {
            None => None,
            Some(id) => match cx.bolts.get(&id) {
                Some(&f) => Some(f),
                // The tag is gone: `Update` fails and `Die` runs with the
                // `impactKills` bit still set (0x49f1e0, R10).
                None => {
                    if !p.impact_kills {
                        death_chain(p, p.last_frame, now, rng, chains);
                    }
                    return false;
                }
            },
        };
        if frame.is_some() {
            p.last_frame = frame;
        }
        if p.life <= 0.0 || p.spent(now) {
            death_chain(p, frame, now, rng, chains);
            return false;
        }
        let before = p.pos;
        if !update_origin(p, frame, dt, cx.world, now, chains) {
            return false;
        }
        if let Some(l) = &p.cod2 {
            // Degrees per 100 ms (cod2-efx.md 4.3).
            p.rot_delta = l.rotation_delta(p.frac(now));
        }
        p.rot += p.rot_delta * dt * 10.0;
        if p.cod2.is_none() {
            spin(p, dt);
        }
        p.ramps.iter_mut().for_each(|r| r.roll(rng));
        let (age_ms, life_ms) = (p.age(now) * 1000.0, p.life * 1000.0);
        if let Some(d) = &mut p.debris {
            match &mut d.cod4 {
                // An element whose position held over an update comes to
                // rest (iw3mp.exe 0x4a4b51..0x4a4bb2).
                Some(c) => {
                    if p.pos == before && c.at_rest == 255 {
                        c.at_rest = at_rest_fraction(age_ms.min(life_ms), life_ms);
                    }
                }
                // A resting model's spin dies away (CEmitter::Update, 0x48fa2f).
                None => {
                    if p.pos == before {
                        d.angle_delta *= 0.7;
                    }
                    d.angles += d.angle_delta * (dt * 1000.0 * 0.01);
                }
            }
        }
        if let Some(mut e) = p.emit.take() {
            let now_ms = (now * 1000.0).round() as i64;
            let forward = p.debris.as_ref().map_or(Vec3::X, |d| {
                Vec3::from(angles_to_axis_msvc(d.angles.to_array())[0])
            });
            let still = e.vel == Vec3::ZERO && p.accel == Vec3::ZERO;
            let along = |plays: Vec<Vec3>| plays.into_iter().map(|pos| (pos, forward)).collect();
            let plays: Vec<_> = match &p.cod2 {
                Some(l) => emit_cod2(&mut e, l, age_ms as i64, now_ms, rng),
                None if frame.is_some() && still => along(emit_held(&mut e, now_ms)),
                None => along(emit_along(&mut e, p.accel, now_ms, rng)),
            };
            for (pos, dir) in plays {
                let (pos, dir) = match frame {
                    Some(f) => (f.point(pos), f.rotate(forward)),
                    None => (pos, dir),
                };
                chains.push(Chain {
                    due: now,
                    path: e.fx.clone(),
                    at: SpawnAt::Directed { pos, dir },
                    depth: p.depth + 1,
                    bolt: p.bolt,
                    repose: false,
                    parent: Parent {
                        stop: p.stop,
                        ..Parent::default()
                    },
                });
            }
            p.emit = Some(e);
        }
        if let Some(e) = &mut p.emit4 {
            let end = frame.map_or(p.pos, |f| f.point(p.pos));
            for (pos, dir) in emit4_along(e, end, rng) {
                // iw3mp.exe 0x4a3651
                let left = perpendicular(dir);
                let axis = [dir, left, dir.cross(left)];
                chains.push(Chain {
                    due: now,
                    path: e.fx.clone(),
                    at: SpawnAt::Oriented { pos, axis },
                    depth: p.depth + 1,
                    bolt: None,
                    repose: false,
                    parent: Parent {
                        stop: p.stop,
                        ..Parent::default()
                    },
                });
            }
        }
        true
    });
}

/// Most plays one element's emission makes in one step.
const MAX_EMITS_PER_STEP: usize = 64;

/// Walks `e` to `end` and returns where its effect plays on the way, each
/// with the move's direction. A spacing that ends exactly at `end` plays;
/// one shorter than what was already owed plays at the move's start.
fn emit4_along(e: &mut Emit4, end: Vec3, rng: &mut Rng) -> Vec<(Vec3, Vec3)> {
    let from = std::mem::replace(&mut e.at, end);
    let (dir, len) = (end - from).normalize_and_length();
    let widest = e.widest();
    // No move, or a spacing that could never advance.
    if len == 0.0 || widest <= 0.0 {
        return Vec::new();
    }
    // The carried units put the walk's origin behind the move's start. vcod
    // caps a step's plays against a near-zero spacing.
    let owed = f32::from(e.owed) / 256.0 * widest;
    let (gap, spread) = (e.gap, e.spread);
    let marks: Vec<f32> = std::iter::successors(Some(-owed), |&d| {
        let next = d + gap + spread * rng.next_f32();
        (next <= len).then_some(next.max(0.0))
    })
    .skip(1)
    .take(MAX_EMITS_PER_STEP)
    .collect();
    let since = len - marks.last().copied().unwrap_or(-owed);
    e.owed = fguard::clamp((since / widest * 256.0).round(), 0.0, 255.0) as u8;
    marks.into_iter().map(|d| (from + dir * d, dir)).collect()
}

/// `Die` (CoDMP.exe 0x48dda0): a `deathfx` plays along a random direction,
/// unless an `impactKills` hit ended the particle ([`update_origin`] drops
/// those).
fn death_chain(
    p: &Particle,
    frame: Option<TagPose>,
    now: f64,
    rng: &mut Rng,
    chains: &mut Vec<Chain>,
) {
    let Some(fx) = &p.death_fx else {
        return;
    };
    let dir = Vec3::new(
        2.0 * rng.next_f32() - 1.0,
        2.0 * rng.next_f32() - 1.0,
        2.0 * rng.next_f32() - 1.0,
    )
    .normalize_or_zero();
    let pos = frame.map_or(p.pos, |f| f.point(p.pos));
    chains.push(Chain {
        due: now,
        path: fx.clone(),
        at: SpawnAt::Directed { pos, dir },
        depth: p.depth + 1,
        bolt: None,
        repose: false,
        parent: Parent {
            stop: p.stop,
            ..Parent::default()
        },
    });
}

/// The same loop for an emitter that lies still on its tag. Retail never sets the tag's speed it
/// adds to the walk (0x48fada skips it without a model), so every step plays, at the tag's pose
/// of the frame (grammar doc R10).
fn emit_held(e: &mut Emit, now_ms: i64) -> Vec<Vec3> {
    let steps = (now_ms - e.last_ms + EMIT_STEP_MS - 1).max(0) / EMIT_STEP_MS;
    e.last_ms += steps * EMIT_STEP_MS;
    vec![e.pos; steps as usize]
}

/// CoD2's `UpdateEmitFx` (Mac 0xa3f76): it plays on the 12 ms step that passed the
/// spacing, along the velocity there, and only then steps back to the spacing. Returns each play's
/// point and direction.
fn emit_cod2(
    e: &mut Emit,
    l: &cod2::Live,
    age_ms: i64,
    now_ms: i64,
    rng: &mut Rng,
) -> Vec<(Vec3, Vec3)> {
    let secs = |ms: i64| ms as f32 * 0.001;
    let mut out = Vec::new();
    let (mut clock, mut walked, mut s) = (e.last_ms, 0, 0);
    while clock < now_ms {
        s += EMIT_STEP_MS;
        let v = l.velocity(secs(age_ms + walked));
        let gone = v * secs(s);
        let over = gone.length_squared() - e.spacing * e.spacing;
        if over < 0.0 {
            clock += EMIT_STEP_MS;
            continue;
        }
        out.push((e.pos + gone, v.normalize_or(l.axis[0])));
        let slope = 2.0 * v.length_squared() * secs(s);
        if slope != 0.0 {
            s = (s - (over / slope * 1000.0 + 0.5).floor() as i64).max(clock - e.last_ms);
        }
        e.pos += l.velocity(secs(age_ms + walked + s)) * secs(s);
        e.last_ms += s;
        walked += s;
        clock = e.last_ms;
        s = 0;
        e.spacing = emit_spacing(rng, e.density, e.variance);
    }
    out
}

/// `CEmitter::Update`'s `emitFx` loop (CoDMP.exe 0x48fcd4..0x4902ef; grammar
/// doc R10): walks the path in 12 ms steps up to `now_ms`, with one Newton step
/// back to `spacing` per play. Returns the play positions.
fn emit_along(e: &mut Emit, accel: Vec3, now_ms: i64, rng: &mut Rng) -> Vec<Vec3> {
    let mut out = Vec::new();
    let at = |e: &Emit, ms: i64| {
        let t = ms as f32 * 0.001;
        e.pos + e.vel * t + 0.5 * accel * t * t
    };
    let mut clock = e.last_ms;
    let mut s = 0;
    while clock < now_ms {
        s += EMIT_STEP_MS;
        let p = at(e, s);
        let thresh2 = e.spacing * e.spacing;
        if (p - e.pos).length_squared() < thresh2 {
            clock += EMIT_STEP_MS;
            continue;
        }
        let t = s as f32 * 0.001;
        let (v2, va, a2) = (
            e.vel.length_squared(),
            e.vel.dot(accel),
            accel.length_squared(),
        );
        let slope = 2.0 * t * v2 + 3.0 * t * t * va + t * t * t * a2;
        if slope != 0.0 {
            let excess = t * t * v2 + t * t * t * va + 0.25 * t * t * t * t * a2 - thresh2;
            // Never at or before the last play, or a zero spacing would
            // spin here; retail has no such floor.
            s = (s - (excess / slope * 1000.0).round() as i64)
                .max(clock - e.last_ms)
                .max(1);
        }
        let p = at(e, s);
        out.push(p);
        e.vel += accel * (s as f32 * 0.001);
        e.pos = p;
        e.last_ms += s;
        clock = e.last_ms;
        s = 0;
        e.spacing = emit_spacing(rng, e.density, e.variance);
    }
    out
}

/// `CParticle::UpdateOrigin` (CoDMP.exe 0x48df20, grammar doc R9): velocity first, then
/// position. False when the particle dies. A bolted one moves in `frame`, its tag's pose:
/// it traces both ends posed on it and reflects in it (0x48dfa3, 0x48e1a5, R10).
fn update_origin(
    p: &mut Particle,
    frame: Option<TagPose>,
    dt: f32,
    world: Option<&dyn FxWorld>,
    now: f64,
    chains: &mut Vec<Chain>,
) -> bool {
    let new_pos = match p.cod2.as_deref().filter(|l| l.moving) {
        // A CoD2 element sits where its velocity integrals put it.
        Some(l) => {
            let at = l.position(p.age(now));
            if p.cod4 && at == p.pos {
                // not moved yet: a tail points along the velocity it has (iw3mp.exe 0x49823c)
                p.vel = l.velocity(p.age(now));
            } else if dt > 0.0 {
                p.vel = (at - p.pos) / dt;
            }
            at
        }
        None => {
            let to = p.vel + p.accel * dt;
            // An axis that meets its clamp from either side stays there (CoDUOMP.exe 0x4a1700).
            let meets = ((p.vel_clamp - to) * (p.vel_clamp - p.vel)).cmplt(Vec3::ZERO) & p.clamped;
            p.vel = Vec3::select(meets, p.vel_clamp, to);
            p.accel = Vec3::select(meets, Vec3::ZERO, p.accel);
            p.pos + p.vel * dt + 0.5 * p.accel * dt * dt
        }
    };
    if p.physics
        && let Some(world) = world
    {
        let world_pos = |v: Vec3| frame.map_or(v, |f| f.point(v));
        let tr = world.fx_trace(world_pos(p.pos), world_pos(new_pos), p.bbox);
        if tr.fraction < 1.0 && !tr.startsolid && !tr.allsolid {
            if let Some(fx) = &p.impact_fx {
                let (pos, normal) = (tr.endpos, tr.normal);
                // CoD4's stands on the normal as an offset frame does (iw3mp.exe 0x4a3ee0).
                let at = match p.cod4 {
                    true => SpawnAt::Oriented {
                        pos,
                        axis: offset_frame(normal, true),
                    },
                    false => SpawnAt::Surface { pos, normal },
                };
                chains.push(Chain {
                    due: now,
                    path: fx.clone(),
                    at,
                    depth: p.depth + 1,
                    bolt: None,
                    repose: false,
                    parent: Parent {
                        stop: p.stop,
                        ..Parent::default()
                    },
                });
            }
            if p.impact_kills {
                return false;
            }
            // A bounced CoD2 element falls on as a CoD1 one does from here.
            if let Some(l) = &mut p.cod2
                && l.moving
            {
                l.moving = false;
                p.accel = l.up * l.gravity;
            }
            p.vel += p.accel * (tr.fraction * dt);
            let n = frame.map_or(tr.normal, |f| f.unrotate(tr.normal));
            p.vel = (p.vel - 2.0 * p.vel.dot(n) * n) * p.elasticity;
            // Too slow off a floor: it rests, and stops tracing.
            if tr.normal.z > 0.0 && p.vel.z < 4.0 {
                p.vel = Vec3::ZERO;
                p.accel = Vec3::ZERO;
                p.physics = false;
                p.impact_fx = None;
            }
            p.pos = p.pos.lerp(new_pos, tr.fraction);
            return true;
        }
    }
    p.pos = new_pos;
    true
}

/// What a CoD4 sprite is ordered by (cod4-effects.md 20) beside `played_at`: its effect's play,
/// owner and sort order, and its own.
#[derive(Clone, Copy, Default)]
struct Order {
    instance: u64,
    owner: u64,
    effect: u8,
    elem: u8,
}

/// A CoD4 effect's sprites this frame: `dist2` is the squared distance of its origin.
struct Group<'a> {
    dist2: f32,
    owner: u64,
    sort: u8,
    sprites: Vec<&'a Particle>,
}

/// Farthest from `cam_pos` first, the order `Renderer::set_fx_quads` draws in.
pub fn sort_back_to_front(quads: &mut Vec<FxQuad>, cam_pos: Vec3) {
    // each distance once, not twice per comparison
    let mut keyed: Vec<(f32, FxQuad)> = quads
        .drain(..)
        .map(|q| ((quad_center(&q) - cam_pos).length_squared(), q))
        .collect();
    // total_cmp: a NaN must not panic here.
    keyed.sort_by(|a, b| b.0.total_cmp(&a.0));
    quads.extend(keyed.into_iter().map(|(_, q)| q));
}

fn quad_center(q: &FxQuad) -> Vec3 {
    q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0
}

/// The image's columns run along `x`, its rows along `y`.
fn make_quad(center: Vec3, x: Vec3, y: Vec3, rgb: Vec3, alpha: f32, shader: &Arc<str>) -> FxQuad {
    let mut verts = [[0.0f32; 3]; 4];
    let mut uvs = [[0.0f32; 2]; 4];
    for (i, (u, v)) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
        .into_iter()
        .enumerate()
    {
        verts[i] = (center + x * (u * 2.0 - 1.0) + y * (v * 2.0 - 1.0)).to_array();
        uvs[i] = [u, v];
    }
    FxQuad {
        blast: 0,
        verts,
        uvs,
        rgba: [rgb.x, rgb.y, rgb.z, alpha],
        shader: shader.clone(),
        depth_hack: false,
    }
}

/// Unit vector perpendicular to `axis`, preferring `view_dir`. The fallbacks
/// cover a segment aimed at the camera, which would collapse the quad.
fn stretch_side_dir(axis: Vec3, view_dir: Vec3, cam_up: Vec3, cam_right: Vec3) -> Vec3 {
    for candidate in [view_dir, cam_up, cam_right] {
        let c = axis.cross(candidate);
        if c.length_squared() > 1e-8 {
            return c.normalize();
        }
    }
    Vec3::ZERO
}

/// A particle's world origin and velocity; `None` when its tag is gone.
fn world_state(p: &Particle, bolts: &HashMap<Bolt, TagPose>) -> Option<(Vec3, Vec3)> {
    match p.bolt {
        None => Some((p.pos, p.vel)),
        Some(id) => {
            let f = *bolts.get(&id)?;
            Some((f.point(p.pos), f.rotate(p.vel)))
        }
    }
}

fn live(p: &Particle, now: f64) -> bool {
    due(p.spawn, now) && p.life > 0.0 && !p.spent(now)
}

/// A particle's extents at life fraction `t`: half-width, half-height,
/// and the tail's length for a stretched one.
struct Shape {
    half: f32,
    height: f32,
    len: Option<f32>,
}

impl Shape {
    fn at(p: &Particle, t: f32) -> Shape {
        match &p.cod2 {
            // `size2` draws only under `nonUniformScale`, as on CoD1.
            Some(l) => Shape {
                half: l.size(t),
                height: if l.prim().non_uniform_scale {
                    l.size2(t)
                } else {
                    l.size(t)
                },
                // A CoD4 tail with one size is as long as it is wide (0x496b1d).
                len: l
                    .stretches()
                    .then(|| match p.cod4 && !l.prim().non_uniform_scale {
                        true => 2.0 * l.size(t),
                        false => l.length(t),
                    }),
            },
            None => Shape {
                half: lerp(p.size0, p.size1, p.ramp(Ramped::Size, t)),
                height: lerp(p.height0, p.height1, p.ramp(Ramped::Height, t)),
                len: (p.len0 != 0.0 || p.len1 != 0.0)
                    .then(|| lerp(p.len0, p.len1, p.ramp(Ramped::Length, t))),
            },
        }
    }
}

/// 0x496b60: an element's colour scales by `1 + frac * (2 light - 1)`. The effect keeps five bits
/// a channel, their top three repeated below (0x4a1249, 0x496b68).
fn lit_scale(light: [u8; 3], frac: f32) -> Vec3 {
    Vec3::from(light.map(|c| {
        let c = c & 0xf8 | c >> 5;
        1.0 + frac * (2.0 * f32::from(c) / 255.0 - 1.0)
    }))
}

/// [`vertex_colour`] at `pos`, a CoD4 element's alpha scaled by its
/// distance fade from `cam_pos` ([`cod2::Live::distance_fade`]).
fn faded_colour(p: &Particle, t: f32, pos: Vec3, cam_pos: Vec3) -> (Vec3, f32) {
    let (rgb, alpha) = vertex_colour(p, t);
    let fade = p
        .cod2
        .as_ref()
        .map_or(1.0, |l| l.distance_fade(pos.distance(cam_pos)));
    if p.use_alpha {
        (rgb, alpha * fade)
    } else {
        (rgb * fade, alpha)
    }
}

/// A sprite's vertex colour at `t` through its life: the rgb curve, then
/// the alpha curve clamped to 0..1, into the alpha (`useAlpha`) or onto the
/// rgb with an opaque alpha (0x48e640 then 0x48e7d0).
fn vertex_colour(p: &Particle, t: f32) -> (Vec3, f32) {
    let (rgb, alpha) = match &p.cod2 {
        Some(l) => ((l.rgb(t) * p.lit).min(Vec3::ONE), l.alpha(t)),
        None => (
            p.rgb0.lerp(p.rgb1, p.ramp(Ramped::Rgb, t)),
            fguard::clamp(lerp(p.alpha0, p.alpha1, p.ramp(Ramped::Alpha, t)), 0.0, 1.0),
        ),
    };
    if p.use_alpha {
        (rgb, alpha)
    } else {
        (rgb * alpha, 1.0)
    }
}

/// A `Cylinder`'s sides (CoDMP.exe 0x511350): a ring of a radius round each end, the image's
/// bottom row at the first, its columns once round.
fn push_ring(
    (near, near_radius): (Vec3, f32),
    (far, far_radius): (Vec3, f32),
    cam_pos: Vec3,
    mut push: impl FnMut([[f32; 3]; 4], [[f32; 2]; 4]),
) {
    /// 32 segments close by, down to 8 at 1024 units, at the stock 80 degrees of view.
    const FALLOFF: f32 = 80.0 / 90.0 / 1024.0;
    let dist = ((near + far) * 0.5).distance(cam_pos);
    let n = fguard::clamp((32.0 * (1.0 - dist * FALLOFF)).round(), 8.0, 32.0) as u32;
    let [_, right, up] = tangent_basis((near - far).normalize_or_zero());
    let column = |k: u32| {
        let u = k as f32 / n as f32;
        let (s, c) = (u * std::f32::consts::TAU).sin_cos();
        let round = right * s + up * c;
        let v = |p: Vec3, r: f32| (p + round * r).to_array();
        (u, v(near, near_radius), v(far, far_radius))
    };
    for k in 0..n {
        let ((u0, a0, b0), (u1, a1, b1)) = (column(k), column(k + 1));
        push(
            [a0, b0, b1, a1],
            [[u0, 1.0], [u0, 0.0], [u1, 0.0], [u1, 1.0]],
        );
    }
}

fn is_cod2(p: &Particle) -> bool {
    p.cod2.is_some() && !p.cod4
}

/// [`FxQuad::blast`] of `p`, off [`Clusters::places`].
fn blast(p: &Particle, places: &HashMap<u32, u32>) -> u32 {
    if !is_cod2(p) {
        return 0;
    }
    places.get(&p.cluster).copied().unwrap_or(1)
}

/// A CoD2 or CoD4 `Cloud`, drawn by [`FxSystem::clouds`] instead of as a quad.
fn is_cloud(p: &Particle) -> bool {
    p.cod2.as_ref().is_some_and(|l| l.cloud_axis.is_some())
}

static DEFAULT: LazyLock<Arc<str>> = LazyLock::new(|| vcod_common::shader::DEFAULT_SHADER.into());

fn push_quads<'a>(
    pool: impl IntoIterator<Item = &'a Particle>,
    bolts: &HashMap<Bolt, TagPose>,
    cam_pos: Vec3,
    cam_right: Vec3,
    cam_up: Vec3,
    now: f64,
    out: &mut Vec<FxQuad>,
) {
    for p in pool {
        if p.is_light || p.debris.is_some() || !live(p, now) || is_cloud(p) {
            continue;
        }
        // An element with no `shaders` list draws retail's `<default>` (grammar doc R4). CoD2's
        // without a material draws nothing.
        let shader = match (&*p.shader, &p.cod2) {
            ("", Some(_)) => continue,
            ("", None) => &DEFAULT,
            _ => &p.shader,
        };
        let Some((pos, vel)) = world_state(p, bolts) else {
            continue;
        };
        let t = p.frac(now);
        let shape = Shape::at(p, t);
        // `size` is a half-extent (grammar doc R4).
        let half = shape.half;
        let (rgb, alpha) = faded_colour(p, t, pos, cam_pos);
        let rad = p.rot.to_radians();
        let uvs = p.cod2.as_ref().and_then(|l| l.uvs(p.age(now) * 1000.0));
        let mut push = |mut q: FxQuad| {
            if let Some(uvs) = uvs {
                q.uvs = uvs;
            }
            q.depth_hack = p.depth_hack;
            out.push(q);
        };

        // The image's top row is a sprite's upper edge and a tail's head (0x50fe20,
        // 0x511010; CoD2's Mac 0xfe330, 0xfee96; CoD4's iw3mp.exe 0x496ef0).
        let lay = match p.bolt.and_then(|id| bolts.get(&id)) {
            Some(f) => p.lay.map(|v| f.point(v), |d| f.rotate(d)),
            None => p.lay,
        };
        // Anchored at the head, trailing `length` back along travel,
        // `2 * size` wide (grammar doc R5).
        let tail = match (lay, shape.len) {
            (Lay::Round(axis), len) => {
                let far = pos + axis * len.unwrap_or(0.0);
                push_ring((pos, shape.height), (far, half), cam_pos, |verts, uvs| {
                    out.push(FxQuad {
                        blast: 0,
                        verts,
                        uvs,
                        rgba: [rgb.x, rgb.y, rgb.z, alpha],
                        shader: shader.clone(),
                        depth_hack: p.depth_hack,
                    });
                });
                continue;
            }
            (Lay::To(end), _) => Some(end),
            (_, Some(len)) => Some(pos - vel.normalize_or_zero() * len),
            _ => None,
        };
        if let Some(tail) = tail {
            let head = pos;
            let mid = (head + tail) * 0.5;
            let axis = (head - tail) * 0.5;
            let view_dir = (cam_pos - mid).normalize_or_zero();
            let side = stretch_side_dir(axis, view_dir, cam_up, cam_right) * half;
            push(make_quad(mid, side, -axis, rgb, alpha, shader));
        } else {
            // `size` across the view, `size2` up it, both turned by the
            // rotation (0x5101d0, 0x5103c0).
            let height = shape.height;
            let (right, up) = match lay {
                Lay::Across(normal) => {
                    let [_, left, up] = tangent_basis(normal);
                    (-left, up)
                }
                Lay::In(f) => {
                    let [_, left, up] = f.axes(|v| v);
                    (left, up)
                }
                _ => (cam_right, cam_up),
            };
            let (rx, ry) = rotate2(right, up, rad);
            push(make_quad(pos, rx * half, -ry * height, rgb, alpha, shader));
        }
    }
}

/// Seconds: the tail's travel to `impact - length*dir`, truncated to whole ms
/// (`CG_SpawnTracer` 0x30038f30, grammar doc R8).
fn moving_tracer_life(muzzle: Vec3, impact: Vec3, len: f32) -> f32 {
    let dir = (impact - muzzle).normalize_or_zero();
    let travel = (impact - dir * len - muzzle).length();
    (travel * 1000.0 / cod2_tracer::SPEED).trunc() / 1000.0
}

/// A tracer as a stretch particle: `head` leads, the tail trails `len` back
/// along `vel`.
fn tracer_particle(spawn: f64, life: f32, head: Vec3, vel: Vec3, len: f32, width: f32) -> Particle {
    Particle {
        spawn,
        life,
        pos: head,
        vel,
        size0: width,
        size1: width,
        height0: width,
        height1: width,
        len0: len,
        len1: len,
        alpha0: 1.0,
        alpha1: 1.0,
        rgb0: Vec3::ONE,
        rgb1: Vec3::ONE,
        shader: cod2_tracer::MATERIAL.into(),
        slot: Some(NO_ELEMENT),
        played_at: head,
        ..Particle::default()
    }
}

pub struct FxSystem {
    cache: HashMap<String, Option<Effect>>,
    warned: HashSet<String>,
    particles: VecDeque<Particle>,
    slots: Slots,
    /// The scheduler's list (CoDMP.exe 0x493870): delayed elements not yet due. CoD4's wait
    /// in the pool.
    waiting: Vec<Particle>,
    marks: Vec<PendingMark>,
    /// Effects other effects started, for [`Self::spawn_chained`].
    chains: Vec<Chain>,
    /// The paths of the chained effects started so far.
    #[cfg(test)]
    pub(crate) chained: Vec<Arc<str>>,
    /// What the current top-level spawn may still create, see
    /// [`MAX_SPAWN_BUDGET`].
    budget: usize,
    /// The camera, for `cullrange`.
    view: Option<Vec3>,
    /// CoD1's 0x305430c0: the view weapon's `tag_brass` the last frame it
    /// drew one, zero in a fresh cgame, which every case's `cullrange`
    /// measures from (`Resolved::Spawn::brass`).
    view_brass: Vec3,
    /// The camera's frustum, for `frustumCull`; see [`Self::set_frustum`].
    frustum: Option<Frustum>,
    /// The last [`SpawnCx::instance`] counted out.
    plays: u64,
    /// The CoD4 level's; `None` elsewhere.
    pub(crate) light: Option<vcod_cod4::mapworld::PointLight>,
    /// This frame's tags effects are played on, see [`Self::set_bolts`]
    /// and [`Self::set_tag_bolts`].
    bolts: HashMap<Bolt, TagPose>,
    rng: Rng,
    /// `CameraShake` elements played since [`Self::take_shakes`].
    shakes: Vec<Shake>,
    /// A United Offensive `F` waiting for the next step, ms.
    rewind_ms: Option<f32>,
    /// See [`Self::set_uo_rules`].
    uo_rules: UoRules,
    /// See [`Self::set_wind`].
    wind: Vec3,
    /// CoD2's and CoD4's tracers in flight ([`Self::spawn_local_tracer`]).
    cod2_tracers: Vec<cod2_tracer::Tracer>,
    /// CoD4 trails on their effects' tags.
    trails: Vec<(Bolt, cod4_trail::Trail)>,
    /// Effects with CoD4 physics model elements played since
    /// [`Self::take_phys_plays`].
    phys_plays: Vec<PhysPlay>,
    chained_loops: Vec<ChainedLoops>,
}

/// What a CoD1 or CoD2 level's effects draw.
#[derive(Default)]
pub struct LevelAssets {
    /// `Decal` elements' shaders.
    pub marks: BTreeSet<Arc<str>>,
    pub sprites: BTreeSet<Arc<str>>,
    /// The xmodels their `Emitter` elements throw (brass, debris).
    pub models: BTreeSet<Arc<str>>,
    /// Every shader once, in registration order.
    pub order: Vec<Arc<str>>,
}

/// Most CoD4 trails running at once; a new one past it ends the oldest.
const MAX_TRAILS: usize = 64;

/// What a United Offensive client draws otherwise than 1.1's and 1.5's
/// (docs/research/coduo-diff.md 19.2, "The tracer cvars"; efx-grammar.md R3).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UoRules {
    /// A `linear` curve whose `parm` lies in (0, 1) peaks there.
    pub peaks: bool,
    /// The moving streak needs a shot at least as long as the tracer
    /// (uo cgame 0x300482ff); 1.1's and 1.5's spawn one for any length.
    pub min_length: bool,
    /// `sv_night` (systeminfo): every tracer drawn
    /// [`TRACER_NIGHT_SCALE`] times as wide.
    pub night: bool,
    /// Marks go by [`Fade::UoAlpha`].
    pub late_fade: bool,
    /// `evenDistribution` spreads the delays from the shortest one, not from 0
    /// (CoDUOMP.exe 0x4a722f).
    pub even_from_min: bool,
    /// [`Emitter::brakes`] and `rotationAccel` are read.
    pub brakes: bool,
}

/// A United Offensive `CameraShake` element (CoDUOMP.exe 0x4a908a): the
/// engine hands the cgame's shake core (uo cgame 0x3001b420) a random
/// `life` in ms, `radius`, and `intensity` scaled by 0.05, at the effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shake {
    pub scale: f32,
    pub duration_ms: f32,
    pub radius: f32,
    pub origin: Vec3,
}

impl Default for FxSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl FxSystem {
    pub fn new() -> FxSystem {
        FxSystem {
            cache: HashMap::new(),
            warned: HashSet::new(),
            particles: VecDeque::new(),
            slots: Slots::default(),
            waiting: Vec::new(),
            marks: Vec::new(),
            chains: Vec::new(),
            #[cfg(test)]
            chained: Vec::new(),
            budget: MAX_SPAWN_BUDGET,
            view: None,
            view_brass: Vec3::ZERO,
            frustum: None,
            plays: 0,
            light: None,
            bolts: HashMap::new(),
            rng: Rng::new(0x9E3779B97F4A7C15),
            shakes: Vec::new(),
            rewind_ms: None,
            uo_rules: UoRules::default(),
            wind: Vec3::ZERO,
            cod2_tracers: Vec::new(),
            trails: Vec::new(),
            phys_plays: Vec::new(),
            chained_loops: Vec::new(),
        }
    }

    /// The effects played since the last call whose physics models the caller
    /// spawns as bodies (`Emitter::cod4_phys`).
    pub fn take_phys_plays(&mut self) -> Vec<PhysPlay> {
        std::mem::take(&mut self.phys_plays)
    }

    pub(crate) fn take_chained_loops(&mut self) -> Vec<ChainedLoops> {
        std::mem::take(&mut self.chained_loops)
    }

    /// A CoD2 or CoD4 tracer (`CG_SpawnTracer` under `rules`), spawned at `now`
    /// less `back_ms`; the caller rolled its chance.
    pub fn spawn_local_tracer(
        &mut self,
        rules: cod2_tracer::Rules,
        muzzle: Vec3,
        hit: Vec3,
        now: f64,
        back_ms: i32,
    ) {
        crate::frame_digest::effect("", muzzle);
        crate::frame_digest::effect("", hit);
        crate::frame_digest::u32(crate::frame_digest::Part::Fx, back_ms as u32);
        // A full pool reuses the oldest (`CG_AllocLocalEntity`).
        if self.cod2_tracers.len() >= cod2_tracer::MAX_LOCAL_ENTITIES {
            self.cod2_tracers.remove(0);
        }
        self.cod2_tracers
            .push(cod2_tracer::Tracer::with(rules, muzzle, hit, now, back_ms));
    }

    /// The connection's rules: a United Offensive server's, with
    /// its systeminfo `sv_night`, or the plain ones.
    pub fn set_uo_rules(&mut self, rules: UoRules) {
        self.uo_rules = rules;
    }

    /// United Offensive's `setWind`, `text` its configstring: pitch, yaw, roll and strength in
    /// units a second (CoDUOMP.exe 0x4a04f0). Kept over a `map_restart`.
    pub fn set_wind(&mut self, text: &str) {
        let v = vcod_common::text::scan_floats(text);
        let &[pitch, yaw, _, strength, ..] = v.as_slice() else {
            return;
        };
        let [forward, ..] = angles_to_axis_msvc([pitch, yaw, 0.0]);
        self.wind = Vec3::from(forward) * strength;
    }

    /// United Offensive's `F <ms>` (`rewindFx`; uo cgame trap 0xf0,
    /// CoDUOMP.exe 0x4af950): the next step frees every element spawned in
    /// the last `ms`, and the chained effects due in it.
    pub fn rewind(&mut self, ms: f32) {
        self.rewind_ms = Some(ms);
    }

    /// The camera shakes the effects played since the last call started.
    pub fn take_shakes(&mut self) -> Vec<Shake> {
        std::mem::take(&mut self.shakes)
    }

    fn ensure_cached(&mut self, fs: &dyn AssetSource, path: &str) {
        if self.cache.contains_key(path) {
            return;
        }
        // Registration cuts a name at its first `.` and reads `.efx` (0x492eb0,
        // efx-grammar.md R9): UO names `mf_kar98.efx.efx`.
        let effect = match efx::Effect::find(fs, path) {
            Ok(e) => Some(e),
            Err(err) => {
                if self.warned.insert(path.to_string()) {
                    log::warn!("fx {path}: {err}");
                }
                None
            }
        };
        self.cache.insert(path.to_string(), effect);
    }

    /// With the gamestate, so no first play reads a file in its frame (cod11-client-soak.md):
    /// registers `paths` as the engine does (CoDMP.exe 0x492eb0, CoD2's Mac 0x5d218), an effect
    /// a key names before the parent's next element.
    pub fn preload<'a>(
        &mut self,
        fs: &dyn AssetSource,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> LevelAssets {
        let mut out = LevelAssets::default();
        let mut seen: HashSet<Arc<str>> = HashSet::new();
        for path in paths {
            // each open effect and its next element, the innermost last
            let mut open: Vec<(Arc<str>, usize)> = vec![(path.into(), 0)];
            while let Some((path, at)) = open.last_mut() {
                if *at == 0 && !seen.insert(path.clone()) {
                    open.pop();
                    continue;
                }
                self.ensure_cached(fs, path);
                let effect = self.cache.get(&**path).and_then(Option::as_ref);
                let Some(em) = effect.and_then(|e| e.emitters.get(*at)) else {
                    open.pop();
                    continue;
                };
                *at += 1;
                let (set, other) = match em.kind {
                    Kind::Decal => (&mut out.marks, &out.sprites),
                    _ => (&mut out.sprites, &out.marks),
                };
                for s in &em.shaders {
                    if set.insert(s.clone()) && !other.contains(s) {
                        out.order.push(s.clone());
                    }
                }
                out.models.extend(em.models.iter().cloned());
                // CoD2 registers at each key, and every stock element has them in this order.
                let lists = match em.cod2 {
                    Some(_) => [&em.impact_fx, &em.death_fx, &em.emit_fx, &em.play_fx],
                    None => [&em.play_fx, &em.emit_fx, &em.impact_fx, &em.death_fx],
                };
                let chained = lists.into_iter().flatten();
                let mut chained: Vec<_> = chained.map(|fx| (fx.clone(), 0)).collect();
                chained.reverse();
                open.extend(chained);
            }
        }
        out
    }

    /// Every path the cache holds, a miss included.
    #[cfg(test)]
    pub(crate) fn cached_paths(&self) -> HashSet<String> {
        self.cache.keys().cloned().collect()
    }

    /// An effect built elsewhere (CoD4's zone effects, `cod4_fx`), held
    /// under `path` as [`Self::play`] and the chains look it up.
    pub fn insert(&mut self, path: &str, effect: Effect) {
        self.cache.insert(path.to_string(), Some(effect));
    }

    /// A download reopened the search path: effect files parse again, and a
    /// miss may now resolve.
    pub fn reopen(&mut self) {
        self.cache.clear();
        self.warned.clear();
    }

    /// A freshly loaded cgame: [`Self::clear`], no wind (CoDUOMP.exe 0x4af890), and the view
    /// weapon's `tag_brass` back to its zeroed start.
    pub fn restart_cgame(&mut self) {
        self.clear();
        self.wind = Vec3::ZERO;
        self.view_brass = Vec3::ZERO;
    }

    /// The view weapon's `tag_brass` this frame, which retail keeps past
    /// the frames it draws none (cgame 0x30037151).
    pub fn set_view_brass(&mut self, at: Vec3) {
        self.view_brass = at;
    }

    /// Where brass `cullrange` is measured from ([`Self::set_view_brass`]).
    pub fn view_brass(&self) -> Vec3 {
        self.view_brass
    }

    /// A new map: world-space particles and marks are meaningless there.
    pub fn clear(&mut self) {
        self.particles.clear();
        self.slots = Slots::default();
        self.waiting.clear();
        self.marks.clear();
        self.chains.clear();
        self.bolts.clear();
        self.cod2_tracers.clear();
        self.trails.clear();
        self.phys_plays.clear();
        self.chained_loops.clear();
    }

    /// Ends the CoD4 plays `ids` with what their runners started (iw3mp.exe 0x4a1ba0).
    pub(crate) fn end_plays(&mut self, ids: &[u64]) {
        self.particles.retain(|p| !ids.contains(&p.order.owner));
        self.chains.retain(|c| !c.parent.is_of(ids));
        self.chained_loops.retain(|c| !c.parent.is_of(ids));
    }

    /// What the next play of `path` at `at` is numbered. A looping CoD4 effect's elements and spawns
    /// come one by one (`cod4_fx::loop_key`); at one place they are one play.
    pub(crate) fn next_play(&self, path: &str, at: SpawnAt) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let Some((effect, _)) = path.rsplit_once('#') else {
            return self.plays + 1;
        };
        let mut h = DefaultHasher::new();
        (effect, spawn_pos(at).to_array().map(f32::to_bits)).hash(&mut h);
        h.finish() | 1 << 63
    }

    /// The light at `at`, when an element of `effect` takes some.
    fn light_on(&self, effect: &Effect, at: SpawnAt) -> Option<[u8; 3]> {
        let light = self.light.as_ref()?;
        let takes = effect.emitters.iter().any(|em| em.light_frac > 0.0);
        takes.then(|| light(spawn_pos(at).to_array()))
    }

    /// The camera this frame's spawns are culled against. Drops the last
    /// frustum: set that after this.
    pub fn set_view(&mut self, pos: Vec3) {
        self.view = Some(pos);
        self.frustum = None;
    }

    /// The camera's frustum this frame's `frustumCull` spawns are culled
    /// against (cod4-effects.md 18). Only CoD4's frame sets one.
    pub fn set_frustum(&mut self, frustum: Frustum) {
        self.frustum = Some(frustum);
    }

    #[cfg(test)]
    pub fn view(&self) -> Option<Vec3> {
        self.view
    }

    /// This frame's tags, as (origin, forward) by key: the shooters'
    /// muzzles, `u32::MAX` the viewmodel's. A `relative` element of an
    /// effect played on one rides it, and dies with it.
    pub fn set_bolts(&mut self, bolts: &HashMap<u32, TagPose>) {
        self.bolts.retain(|b, _| !matches!(b, Bolt::Muzzle(_)));
        self.bolts
            .extend(bolts.iter().map(|(&id, &pose)| (Bolt::Muzzle(id), pose)));
    }

    /// This frame's poses of the `playFxOnTag` tags [`Self::tag_bolts`]
    /// named. A `relative` element on a tag missing here dies, as a bolt
    /// that fails to pose does (R10).
    pub fn set_tag_bolts(&mut self, tags: &HashMap<TagBolt, TagPose>) {
        self.bolts.retain(|b, _| !matches!(b, Bolt::Tag(_)));
        self.bolts
            .extend(tags.iter().map(|(&t, &pose)| (Bolt::Tag(t), pose)));
    }

    /// The `playFxOnTag` tags something still rides, which the caller poses for
    /// [`Self::set_tag_bolts`] each frame.
    pub fn tag_bolts(&self) -> HashSet<TagBolt> {
        (self.bolts_ridden())
            .filter_map(|b| match b {
                Bolt::Tag(t) => Some(t),
                Bolt::Muzzle(_) => None,
            })
            .collect()
    }

    /// The muzzles something still rides, for [`Self::set_bolts`].
    pub fn muzzle_bolts(&self) -> impl Iterator<Item = u32> {
        self.bolts_ridden().filter_map(|b| match b {
            Bolt::Muzzle(num) => Some(num),
            Bolt::Tag(_) => None,
        })
    }

    fn bolts_ridden(&self) -> impl Iterator<Item = Bolt> {
        let particles = (self.particles.iter().chain(&self.waiting)).filter_map(|p| p.bolt);
        let chains = self.chains.iter().filter_map(|c| c.bolt);
        let marks = self.marks.iter().filter_map(|m| m.repose);
        let trails = self
            .trails
            .iter()
            .filter(|(_, t)| !t.ended)
            .map(|(b, _)| *b);
        particles.chain(chains).chain(marks).chain(trails)
    }

    /// The tags something rides and where each was last posed.
    #[cfg(test)]
    pub(crate) fn ridden(&self) -> Vec<(TagBolt, Option<Vec3>)> {
        let at = |b: &TagBolt| self.bolts.get(&Bolt::Tag(*b)).map(|f| f.origin);
        self.tag_bolts().iter().map(|b| (*b, at(b))).collect()
    }

    /// Missing or broken files warn once and no-op. Returns the `Sound`
    /// cues for the audio system.
    pub fn play(&mut self, fs: &dyn AssetSource, play: &Play, now: f64) -> Vec<FxSound> {
        let (bolt, at) = match play.on {
            On::At(at) => (None, at),
            On::Muzzle(key, at) => (Some(Bolt::Muzzle(key)), at),
            On::Tag(tag, pose) => {
                self.bolts.insert(Bolt::Tag(tag), pose);
                (Some(Bolt::Tag(tag)), pose.into())
            }
        };
        crate::frame_digest::effect(play.path, spawn_pos(at));
        // PlayEffect spawns on a posed bolt's whole pose (0x493912..0x49397d)
        let posed = bolt.and_then(|b| self.bolts.get(&b));
        let at = posed.map_or(at, |&pose| pose.into());
        let first_mark = self.marks.len();
        let first_chain = self.chains.len();
        self.budget = MAX_SPAWN_BUDGET;
        let (from, parent) = (play.cull_from, play.parent);
        let mut sounds = self.spawn_effect(fs, play.path, at, now, 0, bolt, from, parent);
        // An `FxRunner` without a delay plays inside PlayEffect (0x493870).
        sounds.extend(self.drain_chains(fs, now, first_chain));
        if !play.marks {
            self.marks.truncate(first_mark);
        }
        self.drop_oldest_pending();
        sounds
    }

    /// What the last [`Self::play`] took of its [`MAX_SPAWN_BUDGET`].
    pub(crate) fn last_cost(&self) -> usize {
        MAX_SPAWN_BUDGET - self.budget
    }

    fn drop_oldest_pending(&mut self) {
        drop_oldest(&mut self.chains, MAX_PENDING);
        drop_oldest(&mut self.marks, MAX_PENDING);
    }

    fn spawn_effect(
        &mut self,
        fs: &dyn AssetSource,
        path: &str,
        at: SpawnAt,
        now: f64,
        depth: u8,
        bolt: Option<Bolt>,
        cull_from: Option<Vec3>,
        parent: Parent,
    ) -> Vec<FxSound> {
        if depth > MAX_CHAIN_DEPTH {
            return Vec::new();
        }
        self.ensure_cached(fs, path);
        let instance = self.next_play(path, at);
        if instance == self.plays + 1 {
            self.plays = instance;
        }
        let effect = self.cache.get(path).and_then(Option::as_ref);
        let cx = SpawnCx {
            at,
            now,
            view: self.view,
            cull_from,
            frustum: self.frustum,
            uo: self.uo_rules,
            wind: self.wind,
            light: effect.and_then(|e| self.light_on(e, at)),
            instance,
            owner: parent.runner.map_or(instance, |(owner, _)| owner),
            sort: parent.runner.map(|(_, sort)| sort),
            stop: parent.stop,
            struck: parent.struck,
            depth,
            bolt: bolt.map(|id| (id, self.bolts.get(&id).copied())),
        };
        let mut sounds = Vec::new();
        if let Some(Some(effect)) = self.cache.get(path) {
            let mut out = SpawnOut {
                particles: &mut self.particles,
                waiting: &mut self.waiting,
                marks: &mut self.marks,
                chains: &mut self.chains,
                trails: &mut self.trails,
                budget: &mut self.budget,
            };
            if effect.emitters.iter().any(|em| em.cod4_phys) {
                self.phys_plays.push(PhysPlay {
                    path: path.to_string(),
                    at,
                });
            }
            for em in &effect.emitters {
                if em.cod4_phys {
                    continue;
                }
                if em.kind == Kind::CameraShake && em.cod2.is_some() {
                    // CoD2's own `FxHelper::CameraShake` (Mac 0xab0b0) is a
                    // bare return.
                    log::debug!("fx {path}: CoD2 CameraShake at {:?}", spawn_pos(at));
                    continue;
                }
                if em.kind == Kind::CameraShake {
                    let origin = spawn_pos(at);
                    if !cx.past_cullrange(em)
                        && let Some(strength) = em.intensity.or(em.bounce)
                    {
                        self.shakes.push(Shake {
                            scale: sample_r1(&mut self.rng, strength) * 0.05,
                            duration_ms: sample_r1(&mut self.rng, em.life),
                            radius: sample_r1(&mut self.rng, em.radius),
                            origin,
                        });
                    }
                    continue;
                }
                spawn_emitter(&mut self.rng, &mut out, em, &cx);
                sounds.extend(spawn_sound_cues(&mut self.rng, em, at));
            }
        }
        sounds
    }

    /// Spawns the chained effects due by `now` from `chains[from..]`,
    /// and those they start in turn, until the spawn budget runs out.
    fn drain_chains(&mut self, fs: &dyn AssetSource, now: f64, from: usize) -> Vec<FxSound> {
        let mut sounds = Vec::new();
        let (mut queue, mut later) = (VecDeque::new(), Vec::new());
        while self.budget > 0 {
            // What the last one started goes behind those before it.
            queue.extend(self.chains.drain(from..));
            let Some(mut c) = queue.pop_front() else {
                break;
            };
            if !due(c.due, now) {
                later.push(c);
                continue;
            }
            if !due(c.due, c.parent.stop) {
                c.parent.stop = f64::INFINITY;
            }
            #[cfg(test)]
            self.chained.push(c.path.clone());
            if c.repose {
                let frame = c.bolt.and_then(|id| self.bolts.get(&id).copied());
                let Some(f) = frame else {
                    continue;
                };
                c.at = f.carry(c.at, true);
            }
            let one_shot = crate::cod4_fx::one_shot_key(&c.path);
            if self.cache.contains_key(&one_shot) {
                let bolt = match c.bolt {
                    Some(Bolt::Tag(b)) => Some(b),
                    _ => None,
                };
                let key = c.path.to_string();
                c.path = one_shot.into();
                self.chained_loops.push(ChainedLoops {
                    play: crate::cod4_fx::Play {
                        key,
                        at: c.at,
                        bolt,
                        struck: None,
                    },
                    parent: c.parent,
                    begin: c.due,
                });
            }
            // A CoD4 runner hands its effect its own time (iw3mp.exe 0x4a2670).
            let start = if c.parent.runner.is_some() {
                c.due
            } else {
                now
            };
            sounds.extend(
                self.spawn_effect(fs, &c.path, c.at, start, c.depth, c.bolt, None, c.parent),
            );
        }
        self.chains
            .splice(from..from, later.into_iter().chain(queue));
        sounds
    }

    /// Plays the effects due by `now` that others started: delayed
    /// `playfx`, and the `impactfx`, `emitfx` and `deathfx` the steps
    /// since the last call raised. They enter the pool after the step's dead left it.
    pub fn spawn_chained(&mut self, fs: &dyn AssetSource, now: f64) -> Vec<FxSound> {
        self.budget = MAX_SPAWN_BUDGET;
        let sounds = self.drain_chains(fs, now, 0);
        self.enter_pool(now);
        self.drop_oldest_pending();
        sounds
    }

    /// The step that follows moves it by `frame_dt`. False when the chance or a length gate drops
    /// it.
    pub fn spawn_tracer(&mut self, shot: &TracerShot, now: f64, frame_dt: f32) -> bool {
        let &TracerShot {
            muzzle,
            impact,
            flesh,
            heavy,
            roll,
        } = shot;
        crate::frame_digest::effect("", muzzle);
        crate::frame_digest::effect("", impact);
        let flags = u32::from(flesh) | u32::from(heavy) << 1 | u32::from(roll) << 2;
        crate::frame_digest::u32(crate::frame_digest::Part::Fx, flags);
        let (chance, len, mut width) = match heavy {
            true => (TRACER_CHANCE_HEAVY, TRACER_LENGTH_HEAVY, TRACER_WIDTH_HEAVY),
            false => (cod2_tracer::CHANCE, cod2_tracer::LENGTH, cod2_tracer::WIDTH),
        };
        if roll && self.rng.next_f32() >= chance {
            return false;
        }
        if self.uo_rules.night {
            width *= TRACER_NIGHT_SCALE;
        }
        let delta = impact - muzzle;
        let dist = delta.length();
        let dir = delta.normalize_or_zero();
        if !flesh && self.uo_rules.min_length && dist < len {
            return false;
        }
        let p = if flesh {
            if dist < TRACER_FLESH_MIN_DIST {
                return false;
            }
            let near = TRACER_FLESH_NEAR + (dist - TRACER_FLESH_SPREAD_CUT) * self.rng.next_f32();
            let far = (near + len).min(dist);
            tracer_particle(
                now,
                // Drawn on the spawn frame only; `step` drops it before it moves.
                f32::MIN_POSITIVE,
                muzzle + dir * far,
                dir,
                far - near,
                width,
            )
        } else {
            // `(rand() % cg.frametime) / 2` in whole ms.
            let frame_ms = (frame_dt * 1000.0) as u64;
            let back = if frame_ms == 0 {
                0.0
            } else {
                ((self.rng.next_u64() % frame_ms) / 2) as f32 / 1000.0
            };
            let vel = dir * cod2_tracer::SPEED;
            tracer_particle(
                now - f64::from(back),
                moving_tracer_life(muzzle, impact, len),
                muzzle + dir * len + vel * (back - frame_dt),
                vel,
                len,
                width,
            )
        };
        self.particles.push_back(p);
        true
    }

    fn enter_pool(&mut self, now: f64) {
        self.slots
            .update(&mut self.particles, now, &mut self.rng, &mut self.chains);
    }

    /// Advance the simulation. `world` enables usePhysics collision. Call
    /// [`Self::spawn_chained`] after it for the effects the step started.
    pub fn step(&mut self, dt: f32, now: f64, world: Option<&dyn FxWorld>) {
        if let Some(ms) = self.rewind_ms.take() {
            let since = now - f64::from(ms) / 1000.0;
            self.particles.retain(|p| due(p.spawn, since));
            self.waiting.retain(|p| due(p.spawn, since));
            self.chains.retain(|c| due(c.due, since));
        }
        let come = self.waiting.extract_if(.., |p| due(p.spawn, now));
        self.particles.extend(come);
        self.enter_pool(now);
        let cx = StepCx {
            dt,
            now,
            world,
            bolts: &self.bolts,
            wind: self.wind,
        };
        step_pool(&mut self.particles, &cx, &mut self.rng, &mut self.chains);
        drop_oldest(&mut self.chains, MAX_PENDING);
        for (id, t) in &mut self.trails {
            t.advance(self.bolts.get(id).copied(), now, &mut self.rng);
        }
        self.trails.retain(|(_, t)| !t.done(now));
        self.cod2_tracers.retain(|t| !due(t.end, now));
    }

    /// `FX_WarpTime` (CoD2's Mac 0xaaee8): the effects run on from `from` to `to`, 200 ms a step
    /// at most.
    pub fn warp(&mut self, fs: &dyn AssetSource, from: f64, to: f64) {
        let mut now = from;
        while now < to {
            let dt = (to - now).min(0.2);
            now += dt;
            self.step(dt as f32, now, None);
            self.spawn_chained(fs, now);
        }
    }

    /// This frame's `Emitter` debris models.
    pub fn models(&self, now: f64) -> Vec<FxModel> {
        self.particles
            .iter()
            .filter(|p| live(p, now))
            .filter_map(|p| {
                let d = p.debris.as_ref()?;
                let model = d.model.clone()?;
                let (origin, _) = world_state(p, &self.bolts)?;
                let frame = p.bolt.and_then(|id| self.bolts.get(&id)).copied();
                let t = p.frac(now);
                let scale = Shape::at(p, t).half;
                let axis = match &d.cod4 {
                    Some(c) => {
                        let life = p.life * 1000.0;
                        let ms = spin_msec((p.age(now) * 1000.0).min(life), life, c.at_rest);
                        let local = angles_to_axis_msvc((c.angles + c.rate * ms).to_array());
                        let f = c.frame.axes(|v| frame.map_or(v, |f| f.rotate(v)));
                        // 0x4a62f0: each axis is the angles' in the frame's
                        local.map(|a| (a[0] * f[0] + a[1] * f[1] + a[2] * f[2]) * scale)
                    }
                    None => angles_to_axis_msvc(d.angles.to_array()).map(|a| {
                        let a = Vec3::from(a) * scale;
                        frame.map_or(a, |f| f.rotate(a))
                    }),
                };
                Some(FxModel {
                    model,
                    origin,
                    axis,
                    lod_scale: if p.cod2.is_none() && d.cod4.is_none() {
                        scale
                    } else {
                        0.0
                    },
                })
            })
            .collect()
    }

    /// This frame's quads, far to near from `cam_pos`; the renderer draws
    /// in order. CoD2's come last, by blast and in it by the elements' distance
    /// (`CompareSortedEffects`, Mac 0x58d06), whose material order is the renderer's.
    pub fn build_quads(
        &self,
        cam_pos: Vec3,
        cam_right: Vec3,
        cam_up: Vec3,
        now: f64,
    ) -> Vec<FxQuad> {
        let mut out = Vec::new();
        let cam_fwd = cam_up.cross(cam_right);
        if self.particles.iter().any(|p| p.cod4) {
            // The beams come before all effects (0x4990ad, 0x4990df).
            for t in self.cod2_tracers.iter().filter(|t| t.live(now)) {
                t.quads(now, cam_pos, cam_fwd, cam_right, cam_up, &mut out);
            }
            for g in self.cod4_groups(cam_pos, now) {
                let ps = g.sprites;
                push_quads(ps, &self.bolts, cam_pos, cam_right, cam_up, now, &mut out);
            }
            // The trails of every effect come after all sprites (0x498f96).
            for (_, t) in &self.trails {
                t.quads(now, cam_pos, &mut out);
            }
            return out;
        }
        push_quads(
            self.particles.iter().filter(|p| !is_cod2(p)),
            &self.bolts,
            cam_pos,
            cam_right,
            cam_up,
            now,
            &mut out,
        );
        for t in self.cod2_tracers.iter().filter(|t| t.live(now)) {
            t.quads(now, cam_pos, cam_fwd, cam_right, cam_up, &mut out);
        }
        for (_, t) in &self.trails {
            t.quads(now, cam_pos, &mut out);
        }
        sort_back_to_front(&mut out, cam_pos);
        let places = self.slots.clusters.places(cam_pos);
        let mut cod2: Vec<(u32, f32, &Particle)> = (self.particles.iter())
            .filter(|p| is_cod2(p))
            .filter_map(|p| {
                let (pos, _) = world_state(p, &self.bolts)?;
                Some((blast(p, &places), pos.distance_squared(cam_pos), p))
            })
            .collect();
        cod2.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
        for (blast, _, p) in cod2 {
            let from = out.len();
            push_quads([p], &self.bolts, cam_pos, cam_right, cam_up, now, &mut out);
            out[from..].iter_mut().for_each(|q| q.blast = blast);
        }
        out
    }

    /// A CoD4 frame's effects in draw order, each one's sprites by sort order, then far to near
    /// (cod4-effects.md 20).
    fn cod4_groups(&self, eye: Vec3, now: f64) -> Vec<Group<'_>> {
        let mut at: HashMap<u64, usize> = HashMap::new();
        let mut found: Vec<Group> = Vec::new();
        for p in self.particles.iter().filter(|p| live(p, now)) {
            let o = p.order;
            let i = *at.entry(o.instance).or_insert_with(|| {
                let bolt = p.bolt.and_then(|b| self.bolts.get(&b));
                found.push(Group {
                    dist2: bolt.map_or(p.played_at, |f| f.origin).distance_squared(eye),
                    owner: o.owner,
                    sort: o.effect,
                    sprites: Vec::new(),
                });
                found.len() - 1
            });
            found[i].sprites.push(p);
        }
        for g in &mut found {
            g.sprites.sort_by_cached_key(|p| {
                let pos = world_state(p, &self.bolts).map_or(p.pos, |(pos, _)| pos);
                // non-negative floats order as their bits
                (
                    p.order.elem,
                    std::cmp::Reverse(pos.distance_squared(eye).to_bits()),
                )
            });
        }
        // 0x49fa00's insertion, far to near; within a ten thousandth one owner's by sort order.
        let mut out: Vec<Group> = Vec::with_capacity(found.len());
        for g in found {
            let i = out.iter().rposition(|h| {
                let level = h.dist2 < g.dist2 * 1.0001;
                h.dist2 >= g.dist2 * 0.9999 && !(level && h.owner == g.owner && g.sort < h.sort)
            });
            out.insert(i.map_or(0, |i| i + 1), g);
        }
        out
    }

    /// This frame's quads of CoD1's effects as retail queues them ([`Slots`]): no distance
    /// is read, and one shader's sprites draw in this order.
    pub fn quads_in_slot_order(
        &self,
        cam_pos: Vec3,
        cam_right: Vec3,
        cam_up: Vec3,
        now: f64,
    ) -> Vec<FxQuad> {
        let mut pool: Vec<&Particle> = self.particles.iter().filter(|p| p.slot.is_some()).collect();
        pool.sort_by_key(|p| p.slot);
        let mut out = Vec::new();
        push_quads(pool, &self.bolts, cam_pos, cam_right, cam_up, now, &mut out);
        out
    }

    /// This frame's CoD2 clouds (`fx::cod2_cloud`), far to near from
    /// `cam_pos`.
    pub fn clouds(
        &self,
        cam_pos: Vec3,
        cam_right: Vec3,
        cam_up: Vec3,
        now: f64,
    ) -> cod2_cloud::Clouds {
        let mut out: Vec<cod2_cloud::FxCloud> = Vec::new();
        let places = self.slots.clusters.places(cam_pos);
        for p in &self.particles {
            let Some((l, axis)) = p.cod2.as_ref().and_then(|l| Some((l, l.cloud_axis?))) else {
                continue;
            };
            if p.shader.is_empty() || !live(p, now) {
                continue;
            }
            let Some((pos, vel)) = world_state(p, &self.bolts) else {
                continue;
            };
            let t = p.frac(now);
            let size = l.size(t);
            let width = if l.prim().non_uniform_scale {
                l.size2(t)
            } else {
                size
            };
            let length = if l.prim().use_length {
                l.length(t)
            } else {
                width
            };
            let (rgb, alpha) = faded_colour(p, t, pos, cam_pos);
            // CoD4's flakes point back along the motion (cod4-effects.md 5).
            let along = if p.cod4 { -vel } else { vel };
            let mut cloud = cod2_cloud::FxCloud::new(
                pos,
                along,
                (size, width, length),
                p.rot,
                axis,
                [rgb.x, rgb.y, rgb.z, alpha],
                p.shader.clone(),
                (cam_right, cam_up),
            );
            cloud.blast = blast(p, &places);
            out.push(cloud);
        }
        let d = |c: &cod2_cloud::FxCloud| c.origin.distance_squared(cam_pos);
        out.sort_by(|a, b| a.blast.cmp(&b.blast).then(d(b).total_cmp(&d(a))));
        cod2_cloud::Clouds {
            list: out,
            right: cam_right,
            up: cam_up,
        }
    }

    /// Live Light-kind particles as point lights: the first
    /// `MAX_SCENE_LIGHTS` in spawn order, as retail queues them while it
    /// draws, then sorted nearest `cam_pos` first.
    pub fn lights(&self, cam_pos: Vec3, now: f64) -> Vec<FxLight> {
        let mut candidates: Vec<(f32, FxLight)> = self
            .particles
            .iter()
            .filter(|p| p.is_light && live(p, now))
            .filter_map(|p| {
                let (pos, _) = world_state(p, &self.bolts)?;
                let t = p.frac(now);
                let radius = Shape::at(p, t).half;
                let rgb = match &p.cod2 {
                    Some(l) => l.light_rgb(t),
                    None => p.rgb0.lerp(p.rgb1, p.ramp(Ramped::Rgb, t)),
                };
                let dist_sq = (pos - cam_pos).length_squared();
                Some((
                    dist_sq,
                    FxLight {
                        pos: pos.to_array(),
                        radius,
                        rgb: rgb.to_array(),
                    },
                ))
            })
            .take(MAX_SCENE_LIGHTS)
            .collect();
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        candidates.into_iter().map(|(_, l)| l).collect()
    }

    /// The share of the way from an eye to a point that the smoke across it leaves open, 1 for a
    /// clear one (`iw3mp.exe` 0x4a2b20, cod4-effects.md 18.1).
    pub fn visibility(&self, eye: Vec3, to: Vec3, now: f64) -> f32 {
        /// `fx_visMinTraceDist`, units.
        const MIN_DIST: f32 = 80.0;
        let len = eye.distance(to);
        if len < MIN_DIST {
            return 1.0;
        }
        let dir = (to - eye) / len;
        self.particles
            .iter()
            .filter(|p| {
                let l = p.cod2.as_ref();
                l.is_some_and(|l| l.prim().flags & attr::BLOCKS_SIGHT != 0) && live(p, now)
            })
            .filter_map(|p| {
                let (pos, _) = world_state(p, &self.bolts)?;
                let t = p.frac(now);
                let along = (pos - eye).dot(dir);
                let near = pos.distance(eye + dir * along) < Shape::at(p, t).half;
                (near && (0.0..=len).contains(&along)).then(|| 1.0 - faded_colour(p, t, pos, eye).1)
            })
            .product()
    }

    /// The `Decal` elements due by `now`; `cullrange` was tested at spawn. One
    /// delayed on a tag lands where the tag stands now, and nowhere with the
    /// tag gone.
    pub fn take_marks(&mut self, now: f64) -> Vec<MarkRequest> {
        let mut out = Vec::new();
        let bolts = &self.bolts;
        self.marks.retain(|m| {
            if !due(m.due, now) {
                return true;
            }
            let mut req = m.req.clone();
            if let Some(id) = m.repose {
                let Some(f) = bolts.get(&id) else {
                    return false;
                };
                req.origin = f.point(req.origin);
                req.dir = f.rotate(req.dir);
            }
            out.push(req);
            false
        });
        out
    }

    /// (live particles, pending marks, lights) for the F3 overlay's `fx` line.
    pub fn counts(&self) -> (usize, usize, usize) {
        let lights = self.particles.iter().filter(|p| p.is_light).count();
        let particles = self.particles.len() - lights;
        (particles, self.marks.len(), lights)
    }
}

/// The fx clock at a time in ms past where a load left it, for 400 loads.
#[cfg(test)]
pub(crate) fn clocks() -> impl Iterator<Item = impl Fn(u64) -> f64> {
    use std::time::Duration;
    (0..400).map(|k| {
        let left = Duration::from_nanos(5_000_000_000 + k * 123_456_789);
        move |ms| (left + Duration::from_millis(ms)).as_secs_f64()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::efx::{Curve, Emitter, R1};
    use glam::Vec3;
    use vcod_common::pk3::Pk3Fs;

    /// `absoluteVel` and `absoluteAccel`: world-space velocity and accel.
    const ABSOLUTE: u32 = attr::ABSOLUTE_VEL | attr::ABSOLUTE_VEL2;

    /// A minimal one-particle emitter: no ranges, so behavior is exact.
    #[allow(clippy::field_reassign_with_default)]
    fn simple_emitter() -> Emitter {
        let mut e = Emitter::default();
        e.kind = Kind::Particle;
        e.count = R1::fixed(1.0);
        e.life = R1::fixed(1000.0); // 1s
        e.velocity.a = [10.0, 0.0, 0.0];
        e.velocity.b = [10.0, 0.0, 0.0];
        e.gravity = R1::fixed(-100.0);
        e.size = Curve {
            start: R1::fixed(2.0),
            end: R1::fixed(4.0),
            ramp: Ramp::LINEAR,
        };
        e.alpha = Curve {
            start: R1::fixed(1.0),
            end: R1::fixed(0.0),
            ramp: Ramp::LINEAR,
        };
        e.shaders = vec!["gfx/effects/test".into()];
        // World-space vectors, so a `Point` spawn's up axis leaves them be.
        e.flags = ABSOLUTE;
        e
    }

    fn sys_with(e: Emitter, at: SpawnAt) -> FxSystem {
        let mut s = FxSystem::new();
        play_effect(&mut s, Effect { emitters: vec![e] }, at, 0.0);
        s
    }

    fn play_effect(s: &mut FxSystem, effect: Effect, at: SpawnAt, now: f64) -> Vec<FxSound> {
        s.insert("fx/test.efx", effect);
        s.play(&Pk3Fs::empty(), &Play::at("fx/test.efx", at), now)
    }

    /// A rolled streak off the world's origin.
    fn shot(impact: f32) -> TracerShot {
        TracerShot {
            muzzle: Vec3::ZERO,
            impact: Vec3::X * impact,
            flesh: false,
            heavy: false,
            roll: false,
        }
    }

    /// `iw3mp.exe` 0x4a2b20: puffs 50 units wide at (200, 0, 0), alpha 0.7.
    #[test]
    fn smoke_hides_what_its_puffs_stand_before() {
        let puff = |flags: u32| {
            let text = b"Particle\n{\n\tlife 9000\n\tshaders\n\t[\n\t\tm\n\t]\n\
                \talpha\n\t{\n\t\tcurve\n\t\t[\n\t\t\t0 0.7 0 0\n\t\t\t1 0.7 0 0\n\t\t]\n\t}\n\
                \tsize\n\t{\n\t\tcurve\n\t\t[\n\t\t\t0 50 0 0\n\t\t\t1 50 0 0\n\t\t]\n\t}\n}\n";
            let mut p = vcod_cod2::efx::parse(text).unwrap().primitives.remove(0);
            p.flags |= attr::USE_ALPHA | flags;
            cod2::to_emitter(p, &|_| (1, 1))
        };
        let at = |emitters| {
            let mut s = FxSystem::new();
            let pos = Vec3::X * 200.0;
            play_effect(&mut s, Effect { emitters }, SpawnAt::Point { pos }, 0.0);
            s
        };
        let smoke = attr::BLOCKS_SIGHT;
        let (one, two) = (at(vec![puff(smoke)]), at(vec![puff(smoke), puff(smoke)]));
        let sprite = at(vec![puff(0)]);
        let (eye, far) = (Vec3::ZERO, Vec3::X * 400.0);
        for (what, fx, eye, to, want) in [
            ("through a puff", &one, eye, far, 0.3),
            ("through two", &two, eye, far, 0.09),
            ("any other sprite", &sprite, eye, far, 1.0),
            (
                "49 beside its middle",
                &one,
                Vec3::Y * 49.0,
                far + Vec3::Y * 49.0,
                0.3,
            ),
            (
                "51 beside it",
                &one,
                Vec3::Y * 51.0,
                far + Vec3::Y * 51.0,
                1.0,
            ),
            (
                "in the puff, short of its middle",
                &one,
                eye,
                Vec3::X * 190.0,
                1.0,
            ),
            ("the puff behind the eye", &one, Vec3::X * 210.0, far, 1.0),
            ("80 units", &one, Vec3::X * 160.0, Vec3::X * 240.0, 0.3),
            ("79 units", &one, Vec3::X * 160.0, Vec3::X * 239.0, 1.0),
        ] {
            let got = fx.visibility(eye, to, 1.0);
            assert!((got - want).abs() < 1e-3, "{what}: {got}");
        }
        assert_eq!(one.visibility(eye, far, 10.0), 1.0, "a puff that ended");
    }

    /// 11 h in, where f32 seconds step 3.9 ms.
    #[test]
    fn a_particle_ages_alike_hours_into_the_clock() {
        let sizes = |base: f64| {
            let mut s = FxSystem::new();
            let effect = Effect {
                emitters: vec![simple_emitter()],
            };
            play_effect(&mut s, effect, SpawnAt::Point { pos: Vec3::ZERO }, base);
            (1..=70)
                .map(|k| {
                    let now = base + f64::from(k) * 0.007;
                    s.step(0.007, now, None);
                    let q = s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, now);
                    quad_half_x(&q[0])
                })
                .collect::<Vec<_>>()
        };
        for (early, late) in sizes(10.0).iter().zip(sizes(40_000.0)) {
            assert!((early - late).abs() < 1e-4, "{early} {late}");
        }
    }

    #[test]
    fn particle_integrates_velocity_and_gravity_and_expires() {
        let mut s = sys_with(simple_emitter(), SpawnAt::Point { pos: Vec3::ZERO });
        s.step(0.5, 0.5, None);
        let q = s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, 0.5);
        assert_eq!(q.len(), 1);
        // v = (10, 0, -50) first, then x = 10*0.5 = 5, z = -50*0.5 -
        // 0.5*100*0.25 = -37.5
        let c = quad_center(&q[0]);
        assert!(
            (c.x - 5.0).abs() < 1e-3 && (c.z + 37.5).abs() < 1e-3,
            "{c:?}"
        );
        // half-size at mid-life: 2 + (4-2)*0.5 = 3
        assert!((quad_half_x(&q[0]) - 3.0).abs() < 1e-3);
        // No `useAlpha`: the half-faded alpha scales the rgb.
        assert_eq!(q[0].rgba, [0.5, 0.5, 0.5, 1.0]);
        s.step(0.6, 1.1, None); // past 1s life
        assert!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 1.1).is_empty());
    }

    /// CoDMP.exe 0x48e7d0, on `grenade2.efx`'s flash half-way through its life.
    #[test]
    fn use_alpha_picks_where_the_alpha_curve_goes() {
        let mut e = still_particle();
        e.rgb.end = R3::fixed([0.7608, 0.4353, 0.2392]);
        e.rgb.ramp = Ramp::LINEAR;
        e.alpha.start = R1::fixed(1.5);
        e.alpha.end = R1::fixed(-0.5);
        let colour = |e: &Emitter, t: f32| {
            let mut s = sys_with(e.clone(), SpawnAt::Point { pos: Vec3::ZERO });
            s.step(t, f64::from(t), None);
            s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, f64::from(t))[0].rgba
        };
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        let rgb = [0.8804, 0.71765, 0.6196];
        let a = colour(&e, 0.5);
        assert!(
            near(a, [rgb[0] * 0.5, rgb[1] * 0.5, rgb[2] * 0.5, 1.0]),
            "{a:?}"
        );
        // The curve passes 1 early on: clamped first.
        let a = colour(&e, 0.1);
        assert!(a[3] == 1.0 && a[0] > 0.97, "{a:?}");
        e.flags |= attr::USE_ALPHA;
        let a = colour(&e, 0.5);
        assert!(near(a, [rgb[0], rgb[1], rgb[2], 0.5]), "{a:?}");
    }

    #[test]
    fn a_particle_without_shaders_draws_the_default_shader() {
        let mut e = simple_emitter();
        e.shaders.clear();
        let mut s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        s.step(0.1, 0.1, None);
        assert_eq!(s.counts().0, 1);
        let quads = s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 0.1);
        assert_eq!(quads.len(), 1);
        assert_eq!(&*quads[0].shader, vcod_common::shader::DEFAULT_SHADER);
    }

    #[test]
    fn delay_holds_particle_invisible() {
        let mut e = simple_emitter();
        e.delay = R1::fixed(500.0);
        let mut s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        s.step(0.25, 0.25, None);
        assert!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 0.25).is_empty());
        s.step(0.5, 0.75, None);
        assert_eq!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 0.75).len(), 1);
        // Due a quarter of its life ago (size 2 to 4) it is new, but on CoD4.
        for (cod4, size) in [(false, 2.0), (true, 2.5)] {
            let mut e = still_particle();
            e.delay = R1::fixed(500.0);
            e.cod4 = cod4;
            let mut s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
            s.step(0.75, 0.75, None);
            let q = s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, 0.75);
            assert!((quad_half_x(&q[0]) - size).abs() < 1e-4, "cod4 {cod4}");
        }
    }

    #[test]
    fn malformed_count_is_clamped_at_spawn() {
        let mut e = simple_emitter();
        e.count = R1::fixed(1e9);
        let at = SpawnAt::Point { pos: Vec3::ZERO };
        let mut s = sys_with(e.clone(), at);
        assert_eq!(s.counts().0, MAX_PARTICLES);
        e.delay = R1::fixed(500.0);
        for _ in 0..20 {
            s.budget = MAX_SPAWN_BUDGET;
            let emitters = vec![e.clone()];
            play_effect(&mut s, Effect { emitters }, at, 0.0);
        }
        assert_eq!(s.waiting.len(), MAX_WAITING);
    }

    /// `CompareSortedEffects` (Mac 0x58d06): the farther play first, whole, an element by its own
    /// distance only inside it.
    #[test]
    fn cod2_draws_blast_by_blast() {
        let mut fs = Pk3Fs::empty();
        let file = b"Particle\n{\n\tlife 9000\n\tshaders\n\t[\n\t\tm\n\t]\n}\n";
        fs.overlay("fx/a.efx", file.to_vec());
        let em = cod2::load(&fs, "fx/a").unwrap().emitters.remove(0);
        let mut s = FxSystem::new();
        // the near play's element lands behind the far play's; the third joins the first
        for (play, off) in [(500.0, 900.0), (1000.0, 0.0), (600.0, 0.0)] {
            let mut em = em.clone();
            em.origin = R3::fixed([off, 0.0, 0.0]);
            em.spawn_flags |= spawn::CHEAP_ORG_CALC;
            let effect = Effect { emitters: vec![em] };
            let pos = Vec3::new(play, 0.0, 0.0);
            play_effect(&mut s, effect, SpawnAt::Point { pos }, 0.0);
        }
        s.spawn_chained(&fs, 0.0);
        let q = s.build_quads(Vec3::ZERO, Vec3::Y, Vec3::Z, 0.0);
        let drawn: Vec<_> = q.iter().map(|q| (q.blast, quad_center(q).x)).collect();
        assert_eq!(drawn, [(1, 1000.0), (2, 1400.0), (2, 600.0)]);
    }

    /// CoD1 gives slot 0 away (CoDMP.exe 0x49ecb0), CoD2 (Mac 0x5a62a) and CoD4 (iw3mp.exe
    /// 0x4a0890) refuse the new one. A delayed element holds a place on CoD4 alone.
    #[test]
    fn a_full_pool_keeps_its_old_elements() {
        let mut fs = Pk3Fs::empty();
        let file = b"Particle\n{\n\tlife 9000\n\tshaders\n\t[\n\t\tm\n\t]\n}\n";
        fs.overlay("fx/a.efx", file.to_vec());
        let cod2 = cod2::load(&fs, "fx/a").unwrap().emitters.remove(0);
        let cod1 = still_particle();
        let mut cod4 = cod2.clone();
        cod4.cod4 = true;
        for (game, e, waiting, held, ends) in [
            ("CoD1", &cod1, 3000, 1800, (1.0, 1809.0)),
            ("CoD2", &cod2, 3000, 1800, (0.0, 1799.0)),
            ("CoD4", &cod4, 5, 2043, (0.0, 2042.0)),
        ] {
            let mut s = FxSystem::new();
            let mut spawn = |x: f32, delay: f32| {
                let mut e = e.clone();
                e.delay = R1::fixed(delay);
                let effect = Effect { emitters: vec![e] };
                let pos = Vec3::new(x, 0.0, 0.0);
                play_effect(&mut s, effect, SpawnAt::Point { pos }, 0.0);
            };
            (0..waiting).for_each(|_| spawn(-1.0, 500.0));
            (0..held + 10).for_each(|i| spawn(i as f32, 0.0));
            s.spawn_chained(&fs, 0.0);
            let live: Vec<f32> = (s.particles.iter())
                .filter(|p| p.spawn == 0.0)
                .map(|p| p.pos.x)
                .collect();
            assert_eq!(live.len(), held, "{game}");
            assert_eq!((live[0], live[held - 1]), ends, "{game}");
            let all = s.particles.len() + s.waiting.len();
            assert_eq!(all, held + waiting, "{game}: the delayed ones wait");
        }
    }

    #[test]
    fn quads_sorted_far_to_near() {
        let mut s = FxSystem::new();
        for x in [10.0f32, 200.0, 50.0] {
            play_effect(
                &mut s,
                Effect {
                    emitters: vec![simple_emitter()],
                },
                SpawnAt::Point {
                    pos: Vec3::new(x, 0.0, 0.0),
                },
                0.0,
            );
        }
        let q = s.build_quads(Vec3::ZERO, Vec3::Y, Vec3::Z, 0.0);
        let xs: Vec<f32> = q.iter().map(|q| quad_center(q).x).collect();
        assert_eq!(xs, vec![200.0, 50.0, 10.0]);
    }

    fn quad_center(q: &FxQuad) -> Vec3 {
        q.verts.iter().map(|v| Vec3::from(*v)).sum::<Vec3>() / 4.0
    }
    fn quad_half_x(q: &FxQuad) -> f32 {
        (Vec3::from(q.verts[1]) - Vec3::from(q.verts[0])).length() / 2.0
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn spawn_returns_sound_cues_at_the_spawn_point() {
        let mut em = Emitter::default();
        em.kind = Kind::Sound;
        em.sounds = vec!["kaboom".to_string()];
        em.delay = R1::fixed(250.0);
        let effect = Effect { emitters: vec![em] };
        let mut fx = FxSystem::new();
        let cues = play_effect(
            &mut fx,
            effect,
            SpawnAt::Point {
                pos: Vec3::new(1.0, 2.0, 3.0),
            },
            0.0,
        );
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].alias, "kaboom");
        assert_eq!(cues[0].pos, Vec3::new(1.0, 2.0, 3.0));
        assert!((cues[0].delay_s - 0.25).abs() < 1e-6);
        assert_eq!(fx.counts(), (0, 0, 0));
    }

    #[test]
    fn decal_kind_hands_the_mark_code_a_request_not_a_quad() {
        let mut e = simple_emitter();
        e.kind = Kind::Decal;
        e.rotation = R1::fixed(90.0);
        e.cullrange = 1200.0;
        let mut s = sys_with(
            e,
            SpawnAt::Surface {
                pos: Vec3::new(0.0, 0.0, 10.0),
                normal: Vec3::Z,
            },
        );
        assert_eq!(s.counts(), (0, 1, 0));
        assert!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Y, 0.0).is_empty());
        let marks = s.take_marks(0.0);
        assert_eq!(
            marks,
            vec![MarkRequest {
                entity: None,
                shader: "gfx/effects/test".into(),
                origin: Vec3::new(0.0, 0.0, 10.0),
                dir: Vec3::Z,
                orientation: 90.0,
                rgba: [1.0; 4],
                fade: Fade::Alpha,
                radius: 2.0,
                life_ms: Some(1000),
            }]
        );
        assert_eq!(s.counts(), (0, 0, 0));

        // `GetDecalSize`: the rand curve under its flag, and a drawn scale
        let mut radii = |flags: &str, scale: &str| {
            let curve = |k| format!("curve\n[\n0 {k}\n1 {k}\n]\n");
            let size = format!("size\n{{\n{}scale {scale}\n}}\n", curve(1));
            let rand = format!("sizeRand\n{{\n{}}}\n", curve(2));
            let efx = format!("Decal\n{{\nflags {flags}\n{size}{rand}}}\n");
            let prim = vcod_cod2::efx::parse(efx.as_bytes()).unwrap().primitives;
            let e = crate::fx::cod2::to_emitter(prim[0].clone(), &|_| (1, 1));
            let emitters = vec![e; 64];
            play_effect(
                &mut s,
                Effect { emitters },
                SpawnAt::Point { pos: Vec3::ZERO },
                0.0,
            );
            let marks = s.take_marks(0.0);
            let ends = |(a, b): (f32, f32), m: &MarkRequest| (a.min(m.radius), b.max(m.radius));
            let (lo, hi) = marks.iter().fold((99.0, 0.0), ends);
            (lo.round(), hi.round())
        };
        assert_eq!(radii("useRandomSize", "4"), (4.0, 8.0), "a random curve");
        assert_eq!(radii("useAlpha", "4 6"), (4.0, 6.0), "a random scale");
    }

    #[test]
    fn a_nomarks_spawn_drops_its_decals_and_keeps_the_rest() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let at = SpawnAt::Surface {
            pos: Vec3::ZERO,
            normal: Vec3::Z,
        };
        let path = "fx/explosions/grenade2.efx";
        let mut s = FxSystem::new();
        let silent = Play {
            marks: false,
            ..Play::at(path, at)
        };
        s.play(&fs, &silent, 0.0);
        assert_eq!(s.counts().1, 0);
        assert!(s.counts().0 > 0);
        s.play(&fs, &Play::at(path, at), 0.0);
        assert_eq!(s.take_marks(0.0).len(), 1);
    }

    /// `CG_MapRestart` frees every live effect.
    #[test]
    fn a_map_restart_drops_particles_and_pending_decals() {
        let mut decal = simple_emitter();
        decal.kind = Kind::Decal;
        let mut s = FxSystem::new();
        play_effect(
            &mut s,
            Effect {
                emitters: vec![simple_emitter(), decal],
            },
            SpawnAt::Surface {
                pos: Vec3::ZERO,
                normal: Vec3::Z,
            },
            0.0,
        );
        assert_eq!(s.counts(), (1, 1, 0));
        s.cache.insert("x".into(), None);
        s.clear();
        assert_eq!(s.counts(), (0, 0, 0));
        assert!(s.take_marks(0.0).is_empty());
        assert!(s.cache.contains_key("x"), "the effect cache stays");
    }

    #[test]
    fn a_decal_spawned_past_its_cullrange_places_no_mark() {
        let mut e = simple_emitter();
        e.kind = Kind::Decal;
        e.cullrange = 100.0;
        let mut s = FxSystem::new();
        s.set_view(Vec3::new(0.0, 101.0, 0.0));
        play_effect(
            &mut s,
            Effect { emitters: vec![e] },
            SpawnAt::Point { pos: Vec3::ZERO },
            0.0,
        );
        assert!(s.take_marks(0.0).is_empty());
        assert_eq!(s.counts(), (0, 0, 0));
    }

    #[test]
    fn light_kind_contributes_a_light_not_a_quad() {
        let mut e = simple_emitter();
        e.kind = Kind::Light;
        let s = sys_with(
            e,
            SpawnAt::Point {
                pos: Vec3::new(1.0, 2.0, 3.0),
            },
        );
        assert_eq!(s.counts(), (0, 0, 1));
        assert!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 0.0).is_empty());
        let lights = s.lights(Vec3::ZERO, 0.0);
        assert_eq!(lights.len(), 1);
        assert_eq!(lights[0].pos, [1.0, 2.0, 3.0]);
        assert!((lights[0].radius - 2.0).abs() < 1e-3); // size.start at t=0
        assert_eq!(lights[0].rgb, [1.0, 1.0, 1.0]); // rgb absent -> white
        // cod4-effects.md 9.1.1.1: a CoD4 element of 1 ms is as it starts, then gone
        for (cod4, at_end) in [(false, 1), (true, 0)] {
            let mut e = simple_emitter();
            (e.kind, e.cod4, e.life) = (Kind::Light, cod4, R1::fixed(1.0));
            let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
            let [half, end] = [0.0005, 0.001].map(|t| s.lights(Vec3::ZERO, t));
            assert_eq!((half.len(), end.len()), (1, at_end), "cod4 {cod4}");
            assert_eq!(half[0].radius == lights[0].radius, cod4, "cod4 {cod4}");
        }
        // CoD2's scale goes past 1
        let efx = b"Light\n{\n\trgb\n\t{\n\t\tcurve\n\t\t[\n\t\t\t0 1 0.5 0.25\n\
            \t\t\t1 1 0.5 0.25\n\t\t]\n\t\tscale 1.5\n\t}\n}\n";
        let prim = vcod_cod2::efx::parse(efx).unwrap().primitives.remove(0);
        let e = crate::fx::cod2::to_emitter(prim, &|_| (1, 1));
        let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        assert_eq!(s.lights(Vec3::ZERO, 0.0)[0].rgb, [1.5, 0.75, 0.375]);
    }

    #[test]
    fn lights_are_returned_nearest_cam_pos_first() {
        let mut e = simple_emitter();
        e.kind = Kind::Light;
        let mut s = FxSystem::new();
        for x in [50.0f32, 5.0, 20.0] {
            play_effect(
                &mut s,
                Effect {
                    emitters: vec![e.clone()],
                },
                SpawnAt::Point {
                    pos: Vec3::new(x, 0.0, 0.0),
                },
                0.0,
            );
        }
        let lights = s.lights(Vec3::ZERO, 0.0);
        let xs: Vec<f32> = lights.iter().map(|l| l.pos[0]).collect();
        assert_eq!(xs, vec![5.0, 20.0, 50.0]);
    }

    #[test]
    fn lights_keep_the_first_32_spawned() {
        let mut e = simple_emitter();
        e.kind = Kind::Light;
        let mut s = FxSystem::new();
        for i in 0..40 {
            play_effect(
                &mut s,
                Effect {
                    emitters: vec![e.clone()],
                },
                SpawnAt::Point {
                    pos: Vec3::new(1000.0 - i as f32, 0.0, 0.0),
                },
                0.0,
            );
        }
        let lights = s.lights(Vec3::ZERO, 0.0);
        assert_eq!(lights.len(), MAX_SCENE_LIGHTS);
        assert_eq!(lights[0].pos[0], 1000.0 - 31.0);
    }

    /// Syscalls 0xe4 (`MakeNormalVectors`) and 0xe3.
    #[test]
    fn spawn_frames_are_retails_axes() {
        let [f, r, u] = tangent_basis(Vec3::X);
        assert_eq!((f, r, u), (Vec3::X, Vec3::NEG_Y, Vec3::Z));
        let d = Vec3::new(0.6, 0.0, 0.8);
        let [_, r, u] = tangent_basis(d);
        // (z, -x, y) = (0.8, -0.6, 0) less its 0.48 along d, normalized.
        let want = (Vec3::new(0.8, -0.6, 0.0) - d * 0.48).normalize();
        assert!((r - want).length() < 1e-6, "{r:?}");
        assert!((u - r.cross(d)).length() < 1e-6);
        assert!(r.dot(d).abs() < 1e-6 && u.dot(d).abs() < 1e-6);
        let point = spawn_frame(SpawnAt::Point { pos: Vec3::ZERO });
        assert_eq!(point, [Vec3::Z, Vec3::X, Vec3::Y]);
    }

    /// The play's frame turns a velocity and an origin, but not under `absoluteVel` or
    /// `cheapOrgCalc`.
    #[test]
    fn a_spawn_turns_velocity_and_origin_into_its_frame() {
        let (pos, up) = (Vec3::ZERO, Vec3::Z);
        let surface = SpawnAt::Surface { pos, normal: up };
        let directed = SpawnAt::Directed { pos, dir: up };
        let own = simple_emitter().flags;
        let turned = own & !ABSOLUTE;
        let (still, x, ten) = (Vec3::ZERO, Vec3::X, Vec3::X * 10.0);
        // case, play, flags, spawnFlags, (velocity, origin), (velocity, position) wanted
        let cases = [
            ("surface", surface, turned, 0, (x, still), (up, still)),
            ("directed", directed, turned, 0, (x, still), (up, still)),
            ("origin", directed, own, 0, (still, ten), (still, up * 10.0)),
            (
                "absoluteVel",
                directed,
                attr::ABSOLUTE_VEL,
                0,
                (x, still),
                (x, still),
            ),
            (
                "cheapOrgCalc",
                directed,
                turned,
                spawn::CHEAP_ORG_CALC,
                (still, ten),
                (still, ten),
            ),
        ];
        for (case, at, flags, spawn_flags, (velocity, origin), (vel, pos)) in cases {
            let mut e = simple_emitter();
            (e.flags, e.spawn_flags) = (flags, spawn_flags);
            e.velocity = R3::fixed(velocity.to_array());
            e.origin = R3::fixed(origin.to_array());
            e.gravity = R1::fixed(0.0);
            let s = sys_with(e, at);
            let p = &s.particles[0];
            assert!((p.vel - vel).length() < 1e-4, "{case}: {:?}", p.vel);
            assert!((p.pos - pos).length() < 1e-4, "{case}: {:?}", p.pos);
        }
    }

    #[test]
    fn accel_integrates_in_retails_frame_order() {
        let mut e = simple_emitter();
        e.velocity = R3::fixed([0.0, 0.0, 0.0]);
        e.gravity = R1::fixed(0.0);
        e.accel = R3::fixed([5.0, 0.0, 0.0]);
        let mut s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        s.step(0.5, 0.5, None);
        s.step(0.5, 1.0, None);
        // v 2.5 then x 1.25 + 0.625; v 5 then x += 2.5 + 0.625: 5, not
        // the closed form's 2.5 (CoDMP.exe 0x48df20).
        let q = s.build_quads(Vec3::new(100.0, 0.0, 0.0), Vec3::Y, Vec3::Z, 1.0);
        let c = quad_center(&q[0]);
        assert!((c.x - 5.0).abs() < 1e-4, "{c:?}");
    }

    #[test]
    fn stretch_quad_axis_is_parallel_to_velocity_with_curve_length() {
        let mut e = simple_emitter();
        e.kind = Kind::Tail;
        e.velocity = R3::fixed([0.0, 10.0, 0.0]);
        e.length = Curve {
            start: R1::fixed(6.0),
            end: R1::fixed(12.0),
            ramp: Ramp::LINEAR,
        };
        for cod4 in [false, true] {
            e.cod4 = cod4;
            let s = sys_with(e.clone(), SpawnAt::Point { pos: Vec3::ZERO });
            // t = 0.5 (life is 1s, spawn at 0): length(t) = 6 + (12-6)*0.5 = 9
            let eye = Vec3::new(100.0, 0.0, 0.0);
            let q = s.build_quads(eye, Vec3::X, Vec3::Z, 0.5);
            assert!(q.len() == 1 && q[0].faces(eye));
            // The image's rows run exactly length(t) back from the head (grammar doc R5).
            let edge = up_the_image(&q[0]);
            assert!(
                (edge - Vec3::Y * 9.0).length() < 1e-3,
                "cod4 {cod4}: {edge:?}"
            );
        }
    }

    /// From the image's bottom row to its top one.
    fn up_the_image(q: &FxQuad) -> Vec3 {
        let row = |v| Vec3::from(q.verts[q.uvs.iter().position(|&uv| uv == [0.0, v]).unwrap()]);
        row(0.0) - row(1.0)
    }

    /// The pool walk 0x49f1e0 and its free list: a new element takes the slot freed last.
    #[test]
    fn cod1_sprites_draw_by_pool_slot_not_by_distance() {
        let mut s = FxSystem::new();
        let spawn = |s: &mut FxSystem, y: f32, life: f32, now: f64| {
            let mut e = still_particle();
            e.life = R1::fixed(life);
            let effect = Effect { emitters: vec![e] };
            let pos = Vec3::new(0.0, y, 0.0);
            play_effect(s, effect, SpawnAt::Point { pos }, now);
        };
        let drawn = |s: &mut FxSystem, now: f64| {
            s.spawn_chained(&Pk3Fs::empty(), now);
            let q = s.quads_in_slot_order(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, now);
            q.iter().map(|q| quad_center(q).y).collect::<Vec<_>>()
        };
        for (y, life) in [(1.0, 9000.0), (2.0, 100.0), (3.0, 9000.0)] {
            spawn(&mut s, y, life, 0.0);
        }
        assert_eq!(drawn(&mut s, 0.0), [1.0, 2.0, 3.0]);
        s.step(0.5, 0.5, None);
        assert_eq!(drawn(&mut s, 0.5), [1.0, 3.0]);
        spawn(&mut s, 4.0, 9000.0, 0.5);
        spawn(&mut s, 5.0, 9000.0, 0.5);
        assert_eq!(drawn(&mut s, 0.5), [1.0, 4.0, 3.0, 5.0]);
    }

    #[test]
    fn stretch_quad_is_anchored_at_the_head_and_trails_backwards() {
        let mut e = simple_emitter();
        e.kind = Kind::Tail;
        e.gravity = R1::fixed(0.0);
        e.velocity = R3::fixed([0.0, 10.0, 0.0]);
        e.length = Curve::fixed(8.0);
        let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        let q = s.build_quads(Vec3::new(100.0, 0.0, 0.0), Vec3::X, Vec3::Z, 0.0);
        assert_eq!(q.len(), 1);
        let ys: Vec<f32> = q[0].verts.iter().map(|v| v[1]).collect();
        let max = ys.iter().cloned().fold(f32::MIN, f32::max);
        let min = ys.iter().cloned().fold(f32::MAX, f32::min);
        // Head sits exactly on the particle (y = 0), tail 8 units behind it.
        assert!(max.abs() < 1e-4, "{ys:?}");
        assert!((min + 8.0).abs() < 1e-4, "{ys:?}");
        // A `Line` ends at `origin2`, on the play's axes (forward up, right +x).
        let mut e = still_particle();
        e.kind = Kind::Line;
        e.origin2 = R3::fixed([30.0, 4.0, 0.0]);
        let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        let q = &s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, 0.0)[0];
        let [a, b, c, d] = q.verts.map(Vec3::from);
        let ends = [(a + b) / 2.0, (c + d) / 2.0];
        assert!(ends[0].abs_diff_eq(Vec3::ZERO, 1e-4), "{ends:?}");
        assert!(
            ends[1].abs_diff_eq(Vec3::new(4.0, 0.0, 30.0), 1e-4),
            "{ends:?}"
        );
    }

    /// `fx/muzzleflashes/heavy.efx`; retail evaluates `length` for tails only
    /// (grammar doc R3).
    #[test]
    fn length_curve_on_a_particle_does_not_stretch_it() {
        let mut e = simple_emitter();
        e.gravity = R1::fixed(0.0);
        e.length = Curve {
            start: R1::fixed(12.0),
            end: R1::fixed(275.0),
            ramp: Ramp::LINEAR,
        };
        let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        let q = s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, 0.5);
        assert_eq!(q.len(), 1);
        let w = (Vec3::from(q[0].verts[1]) - Vec3::from(q[0].verts[0])).length();
        let h = (Vec3::from(q[0].verts[2]) - Vec3::from(q[0].verts[1])).length();
        // size at t = 0.5 is 3, so 6 across both ways.
        assert!((w - 6.0).abs() < 1e-3, "{w}");
        assert!((h - 6.0).abs() < 1e-3, "{h}");
    }

    /// The size's `flags` and `parm`, start 10 and end 0 over a second: CoDMP.exe 0x48e3a0,
    /// UO's CoDUOMP.exe 0x4a18c0.
    #[test]
    fn a_curves_flags_say_how_it_runs_from_start_to_end() {
        for (uo, flags, at_quarter, at_half, at_end) in [
            (false, "", 10.0, 10.0, 10.0),
            (false, "linear", 7.5, 5.0, 0.0),
            (false, "nonlinear\nparm 50", 10.0, 10.0, 0.0),
            (false, "nonlinear\nparm 0", 7.5, 5.0, 0.0),
            (false, "clamp\nparm 50", 5.0, 0.0, 0.0),
            (false, "linear nonlinear\nparm 50", 8.75, 7.5, 0.0),
            // an eighth of a turn at half the life
            (false, "wave\nparm 0.5", 9.239, 7.071, 0.0),
            (false, "linear\nparm 0.5", 7.5, 5.0, 0.0),
            (true, "linear\nparm 0.5", 5.0, 10.0, 0.0),
            (true, "linear\nparm 25", 7.5, 5.0, 0.0),
        ] {
            let text = format!(
                "Particle\n{{\nlife 1000\nsize\n{{\nstart 10\nend 0\nflags {flags}\n}}\nshaders a\n}}\n"
            );
            let effect = efx::parse(text.as_bytes());
            let mut s = FxSystem::new();
            s.set_uo_rules(UoRules {
                peaks: uo,
                ..UoRules::default()
            });
            play_effect(&mut s, effect, SpawnAt::Point { pos: Vec3::ZERO }, 0.0);
            for (now, want) in [(0.25, at_quarter), (0.5, at_half), (1.0, at_end)] {
                let q = s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, now);
                let half = quad_half_x(&q[0]).abs();
                assert!((half - want).abs() < 0.01, "{flags} at {now}: {half}");
            }
        }
    }

    /// The one tracer's (tail, head) x along a +x shot, and its width.
    fn tracer_extent(s: &FxSystem, now: f64) -> Option<(f32, f32, f32)> {
        let q = s.build_quads(Vec3::new(0.0, -500.0, 0.0), Vec3::X, Vec3::Z, now);
        let q = q.first()?;
        assert_eq!(&*q.shader, "gfx/misc/tracer");
        let xs = q.verts.map(|v| v[0]);
        let width = (Vec3::from(q.verts[1]) - Vec3::from(q.verts[0])).length();
        Some((
            xs.iter().cloned().fold(f32::MAX, f32::min),
            xs.iter().cloned().fold(f32::MIN, f32::max),
            width,
        ))
    }

    #[test]
    fn tracer_tail_leaves_the_muzzle_and_the_head_leads_by_its_length() {
        let mut s = FxSystem::new();
        let impact = Vec3::new(4000.0, 0.0, 0.0);
        assert!(s.spawn_tracer(&shot(impact.x), 0.0, 0.0));
        let (tail, head, width) = tracer_extent(&s, 0.0).unwrap();
        assert!(tail.abs() < 1e-3, "tail {tail} must sit on the muzzle");
        assert!((head - 160.0).abs() < 1e-3, "{head}");
        assert!((width - 1.6).abs() < 1e-3, "{width}");
        // p(t) = muzzle + 4500 * t along the shot, head = p + 160.
        let mut now = 0.0;
        for _ in 0..40 {
            s.step(0.02, now + 0.02, None);
            now += 0.02;
            let Some((tail, head, _)) = tracer_extent(&s, now) else {
                break;
            };
            assert!((tail - 4500.0 * now as f32).abs() < 1e-2, "{now}: {tail}");
            assert!((head - tail - 160.0).abs() < 1e-2, "{now}: {head}");
            assert!(head <= impact.x + 1e-2, "{now}: {head} past the impact");
        }
    }

    #[test]
    fn tracer_lives_until_its_tail_reaches_length_short_of_the_impact() {
        let mut s = FxSystem::new();
        // (4000 - 160) / 4500 s = 853.33 ms, truncated to 853.
        assert!(s.spawn_tracer(&shot(4000.0), 0.0, 0.0));
        s.step(0.853, 0.853, None);
        let (_, head, _) = tracer_extent(&s, 0.853).unwrap();
        assert!((head - (0.853 * 4500.0 + 160.0)).abs() < 1e-1, "{head}");
        s.step(0.002, 0.855, None);
        assert!(tracer_extent(&s, 0.855).is_none());
    }

    #[test]
    fn tracer_backdate_moves_the_tail_ahead_never_behind() {
        let mut s = FxSystem::new();
        let impact = Vec3::new(4000.0, 0.0, 0.0);
        for i in 0..200 {
            s.clear();
            let now = i as f64;
            assert!(s.spawn_tracer(&shot(impact.x), now, 0.016));
            s.step(0.016, now, None);
            let (tail, head, _) = tracer_extent(&s, now).unwrap();
            // `(rand() % 16) / 2` ms, so at most 7 ms of travel.
            assert!((0.0..=4500.0 * 0.007 + 1e-2).contains(&tail), "{tail}");
            assert!((head - tail - 160.0).abs() < 1e-2);
        }
    }

    #[test]
    fn tracer_short_of_its_length_still_starts_at_the_muzzle() {
        // Retail's moving branch has no distance gate.
        let mut s = FxSystem::new();
        assert!(s.spawn_tracer(&shot(80.0), 0.0, 0.0));
        let (tail, head, _) = tracer_extent(&s, 0.0).unwrap();
        assert!(
            tail.abs() < 1e-3 && (head - 160.0).abs() < 1e-3,
            "{tail} {head}"
        );
    }

    /// 0x300482ff; the flesh segment keeps its own gate.
    #[test]
    fn uo_tracers_need_their_length_and_widen_at_night() {
        let mut s = FxSystem::new();
        s.set_uo_rules(UoRules {
            min_length: true,
            ..UoRules::default()
        });
        assert!(!s.spawn_tracer(&shot(159.0), 0.0, 0.0));
        assert_eq!(s.counts().0, 0);
        assert!(s.spawn_tracer(&shot(160.0), 0.0, 0.0));
        assert!(!s.spawn_tracer(
            &TracerShot {
                heavy: true,
                ..shot(219.0)
            },
            0.0,
            0.0
        ));
        assert!(s.spawn_tracer(
            &TracerShot {
                flesh: true,
                ..shot(150.0)
            },
            0.0,
            0.0
        ));
        s.clear();
        s.set_uo_rules(UoRules {
            min_length: true,
            night: true,
            ..UoRules::default()
        });
        assert!(s.spawn_tracer(&shot(4000.0), 0.0, 0.0));
        let (_, _, width) = tracer_extent(&s, 0.0).unwrap();
        assert!((width - 8.0).abs() < 1e-3, "{width}");
    }

    #[test]
    fn flesh_tracer_is_a_one_frame_segment_inside_the_shot() {
        let mut s = FxSystem::new();
        for i in 0..100 {
            s.clear();
            let now = i as f64;
            assert!(s.spawn_tracer(
                &TracerShot {
                    flesh: true,
                    ..shot(1000.0)
                },
                now,
                0.016
            ));
            let (near, far, _) = tracer_extent(&s, now).unwrap();
            // near in [50, 1000 - 10), far = min(near + 160, 1000).
            assert!((50.0..990.0).contains(&near), "{near}");
            assert!(
                (far - (near + 160.0).min(1000.0)).abs() < 1e-2,
                "{near} {far}"
            );
            s.step(0.016, now + 0.016, None);
            assert!(tracer_extent(&s, now + 0.016).is_none());
        }
    }

    #[test]
    fn flesh_tracer_is_skipped_for_short_shots() {
        let mut s = FxSystem::new();
        assert!(!s.spawn_tracer(
            &TracerShot {
                flesh: true,
                ..shot(80.0)
            },
            0.0,
            0.0
        ));
        assert_eq!(s.counts().0, 0);
    }

    #[test]
    fn stretch_quad_falls_back_to_cam_up_when_velocity_is_parallel_to_view_dir() {
        let mut e = simple_emitter();
        e.kind = Kind::Tail;
        e.velocity = R3::fixed([0.0, 0.0, 10.0]);
        e.length = Curve::fixed(6.0);
        let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        // Camera along the velocity axis degenerates the primary cross product.
        let q = s.build_quads(Vec3::new(0.0, 0.0, 100.0), Vec3::X, Vec3::Y, 0.0);
        assert_eq!(q.len(), 1);
        let side_edge = Vec3::from(q[0].verts[1]) - Vec3::from(q[0].verts[0]);
        // size.start is 2; the side edge is 2 * size, not collapsed.
        assert!((side_edge.length() - 4.0).abs() < 1e-3, "{side_edge:?}");
    }

    #[test]
    fn life_zero_emitter_does_not_panic_and_produces_no_quads() {
        // Spawn, step and build at the same `now`, as the live frame does.
        let mut e = simple_emitter();
        e.life = R1::fixed(0.0);
        let mut s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        s.step(0.0, 0.0, None);
        assert!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 0.0).is_empty());
        assert_eq!(s.counts(), (0, 0, 0));
    }

    /// CoDMP.exe 0x494050 and iw3mp.exe 0x4a5ab0, played off a wall that faces +y.
    #[test]
    fn a_spread_lies_round_the_play() {
        let at = SpawnAt::Directed {
            pos: Vec3::ZERO,
            dir: Vec3::Y,
        };
        let spread = |flag: u32, cod4: bool| {
            let mut e = still_particle();
            e.count = R1::fixed(64.0);
            e.spawn_flags = flag;
            e.radius = R1::fixed(50.0);
            e.height = R1::fixed(10.0);
            e.cod4 = cod4;
            let s = sys_with(e, at);
            s.particles.iter().map(|p| p.pos).collect::<Vec<_>>()
        };
        let width = |p: &Vec3| Vec3::new(p.x, 0.0, p.z).length();
        let round = spread(spawn::ORG_ON_CYLINDER, false);
        assert!(round.iter().all(|p| (width(p) - 50.0).abs() < 1e-3));
        assert!(round.iter().all(|p| p.y.abs() <= 5.0));
        assert!(round.iter().any(|p| p.y < -1.0) && round.iter().any(|p| p.y > 1.0));
        // CoD4's height starts at the play's point.
        let round = spread(spawn::ORG_ON_CYLINDER, true);
        assert!(round.iter().all(|p| (width(p) - 50.0).abs() < 1e-3));
        assert!(round.iter().all(|p| (p.y - 10.0).abs() < 1e-3));
        // The sphere stands on the world's z, `height` tall but on CoD4.
        let ball = spread(spawn::ORG_ON_SPHERE, false);
        let on = |p: &Vec3| (p.truncate() / 50.0).length_squared() + (p.z / 10.0).powi(2);
        assert!(ball.iter().all(|p| (on(p) - 1.0).abs() < 1e-3));
        assert!(ball.iter().any(|p| p.truncate().length() > 25.0));
        let ball = spread(spawn::ORG_ON_SPHERE, true);
        assert!(ball.iter().all(|p| (p.length() - 50.0).abs() < 1e-3));
    }

    /// fx/impacts/snowhit_large.efx's flakes: the velocity's x runs out from the centre, its z
    /// across that (CoDMP.exe 0x494050).
    #[test]
    fn axis_from_sphere_turns_the_velocity_with_the_spread() {
        let mut e = simple_emitter();
        e.count = R1::fixed(8.0);
        e.flags &= !ABSOLUTE;
        e.spawn_flags = spawn::ORG_ON_CYLINDER | spawn::AXIS_FROM_SPHERE;
        e.radius = R1::fixed(50.0);
        let v = [153.0, 0.0, 154.0];
        e.velocity = R3::fixed(v);
        let mut fs = Pk3Fs::empty();
        let curve = |axis: &str, v: &str| {
            let line = "\n{\ncurve\n[\n0 1 0 0\n1 1 0 0\n]\nscale ";
            format!("velocity{axis}{line}{v}\n}}\n")
        };
        let file = "Particle\n{\ncount 8\nlife 9000\nradius 50\nheight 0\n\
            spawnFlags orgOnCylinder axisFromSphere\nshaders\n[\nm\n]\n"
            .to_string();
        let file = file + &curve("X", "153") + &curve("Z", "154") + "}\n";
        fs.overlay("fx/a.efx", file.into_bytes());
        let cod2 = cod2::load(&fs, "fx/a").unwrap().emitters.remove(0);
        for (game, e) in [("CoD1", e), ("CoD2", cod2)] {
            let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
            assert_eq!(s.counts().0, 8, "{game}");
            for p in &s.particles {
                let radial = p.pos.normalize_or_zero(); // center is the origin
                assert!(
                    (p.vel.dot(radial) - 153.0).abs() < 0.1,
                    "{game} {:?}",
                    p.vel
                );
                let across = p.vel - radial * p.vel.dot(radial);
                assert!((across.length() - 154.0).abs() < 0.1, "{game} {:?}", p.vel);
                assert!(across.z > 153.0, "{game} {across:?}");
            }
        }
    }

    #[test]
    fn a_preloaded_level_plays_its_effects_without_reading_a_file() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        crate::fx::registry::init(&fs);
        let p = vcod_common::net::protocol::PROTOCOL_V1;
        let weapons: Vec<_> = [
            "kar98k_mp",
            "thompson_mp",
            "fraggrenade_mp",
            "panzerfaust_mp",
        ]
        .iter()
        .map(|w| vcod_common::weapon::load(&fs, w).ok())
        .collect();
        let paths = crate::fx::registry::level_effects(&[], &p.cs, &weapons, false);
        assert!(paths.len() > 20, "{paths:?}");
        let mut s = FxSystem::new();
        let built = s.preload(&fs, paths.iter().map(String::as_str));
        assert!(!built.marks.is_empty() && !built.sprites.is_empty());
        let cached: HashSet<String> = s.cache.keys().cloned().collect();
        let empty = Pk3Fs::empty();
        let at = SpawnAt::Surface {
            pos: Vec3::ZERO,
            normal: Vec3::Z,
        };
        for (i, path) in paths.iter().enumerate() {
            s.play(&empty, &Play::at(path, at), i as f64);
        }
        let mut now = paths.len() as f64;
        for _ in 0..200 {
            now += 0.05;
            s.step(0.05, now, None);
            s.spawn_chained(&empty, now);
        }
        let read: Vec<_> = s.cache.keys().filter(|k| !cached.contains(*k)).collect();
        assert!(read.is_empty(), "read in play: {read:?}");
    }

    #[test]
    fn physics_particle_bounces_off_the_floor_and_damps() {
        let world = vcod_common::collision::test_world(&[]);
        let mut e = simple_emitter();
        e.velocity = R3::fixed([0.0, 0.0, -50.0]);
        e.gravity = R1::fixed(0.0);
        e.flags |= attr::USE_PHYSICS;
        // floor top face is at z=0 (see collision::test_world)
        let mut s = sys_with(
            e,
            SpawnAt::Point {
                pos: Vec3::new(0.0, 0.0, 1.0),
            },
        );
        s.step(0.1, 0.1, Some(&world));
        let q = s.build_quads(Vec3::new(0.0, 0.0, 100.0), Vec3::X, Vec3::Y, 0.1);
        assert_eq!(q.len(), 1);
        let c = quad_center(&q[0]);
        // stopped just above the floor, not fallen through it
        assert!(c.z > 0.0 && c.z < 1.0, "{c:?}");

        let efx = b"Particle\n{\n\tlife 5000\n\tgravity -800\n\tbounce 0.5\n\tshaders\n\t[\n\t\tm\n\t]\n}\n";
        let prim = vcod_cod2::efx::parse(efx).unwrap().primitives.remove(0);
        let e = crate::fx::cod2::to_emitter(prim, &|_| (1, 1));
        let pos = Vec3::new(0.0, 0.0, 100.0);
        let mut s = sys_with(e, SpawnAt::Point { pos });
        let zs = (1..=250).map(|i| {
            let now = f64::from(i) / 250.0;
            s.step(1.0 / 250.0, now, Some(&world));
            s.particles[0].pos.z
        });
        let zs: Vec<f32> = zs.collect();
        // 100 units take 0.5 s at 800 a second squared; half the speed gives a quarter back.
        let hit = zs.iter().position(|z| *z < 2.0).unwrap();
        assert!((120..=127).contains(&hit), "CoD2 lands in frame {hit}");
        let top = zs[hit..].iter().copied().fold(0.0, f32::max);
        assert!((23.0..27.0).contains(&top), "CoD2 rises to {top}");
    }

    /// 0x48e0e2. The box of a mod's file that is inside out or huge traces a point.
    #[test]
    fn a_boxed_particle_stops_where_its_box_does() {
        let world = vcod_common::collision::test_world(&[]);
        let rests_at = |keys: &str| {
            let file = efx::parse(format!("Particle\n{{\n{keys}\n}}\n").as_bytes());
            let mut e = simple_emitter();
            e.life = R1::fixed(5000.0);
            e.velocity = R3::fixed([0.0, 0.0, -100.0]);
            e.gravity = R1::fixed(0.0);
            e.flags |= file.emitters[0].flags;
            e.bbox = file.emitters[0].bbox;
            let mut s = sys_with(
                e,
                SpawnAt::Point {
                    pos: Vec3::new(0.0, 0.0, 20.0),
                },
            );
            for i in 1..=10 {
                s.step(0.05, 0.05 * f64::from(i), Some(&world));
            }
            centers(&s, 0.5)[0].z
        };
        for (keys, z) in [
            ("min -4 -4 -8\nmax 4 4 8", 8.0),
            ("max 4 4 8\nmin -4 -4 -8\nflags useAlpha", 8.0),
            ("flags usePhysics", 0.0),
            ("min 0 0 0\nmax 0 0 0", 0.0),
            ("min 4 4 8\nmax -4 -4 -8", 0.0),
            ("min -4 -4 -1e38\nmax 4 4 1e38", 0.0),
            ("min -129 -129 -8\nmax 129 129 8", 0.0),
        ] {
            let at = rests_at(keys);
            assert!((at - z).abs() < 0.2, "{keys:?} rests at {at}, not {z}");
        }
        assert!(rests_at("flags useBBox") < -29.0, "no `usePhysics`");
    }

    /// 0x493a1f.
    #[test]
    fn cullrange_is_tested_at_spawn_only_and_zero_never_culls() {
        let far = SpawnAt::Point {
            pos: Vec3::new(1000.0, 0.0, 0.0),
        };
        let mut e = simple_emitter();
        e.cullrange = 10.0;
        let spawn_seen_from = |view: Vec3, e: Emitter| {
            let mut s = FxSystem::new();
            s.set_view(view);
            play_effect(&mut s, Effect { emitters: vec![e] }, far, 0.0);
            s
        };
        let s = spawn_seen_from(Vec3::ZERO, e.clone());
        assert_eq!(s.counts().0, 0);
        // Spawned in range, it draws from anywhere afterwards.
        let s = spawn_seen_from(Vec3::new(995.0, 0.0, 0.0), e);
        assert_eq!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 0.0).len(), 1);
        let s = spawn_seen_from(Vec3::ZERO, simple_emitter());
        assert_eq!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 0.0).len(), 1);
    }

    /// `FX_CullSphere` and `FX_SetNextUpdateCamera`.
    #[test]
    fn frustum_culls_a_sphere_wholly_outside_one_plane() {
        // along +x, 90 degrees each way
        let f = Frustum::new(Vec3::ZERO, (Vec3::X, Vec3::Y, Vec3::Z), 1.0, 1.0);
        assert!(!f.culls(Vec3::new(100.0, 0.0, 0.0), 0.0));
        assert!(f.culls(Vec3::new(-100.0, 0.0, 0.0), 50.0));
        assert!(!f.culls(Vec3::new(-100.0, 0.0, 0.0), 150.0));
        // 35.4 past the 45 degree side, either way
        for p in [Vec3::new(100.0, 150.0, 0.0), Vec3::new(100.0, -150.0, 0.0)] {
            assert!(f.culls(p, 30.0) && !f.culls(p, 40.0), "{p}");
        }
        assert!(f.culls(Vec3::new(100.0, 0.0, -150.0), 30.0));
    }

    /// A CoD4 model element: one `xmodel/m` of 1000 ms at angles
    /// (10, 20, 30) turning at (0, 90, 0) degrees a second, scale 2, its
    /// frame `run`.
    fn cod4_model(run: efx::Cod4Frame) -> Effect {
        let three = |v: [f32; 3]| R3::fixed(v);
        let size = efx::Curve {
            start: R1::fixed(2.0),
            end: R1::fixed(2.0),
            ramp: Ramp::HOLD,
        };
        Effect {
            emitters: vec![Emitter {
                kind: Kind::Emitter,
                flags: attr::USE_MODEL,
                life: R1::fixed(1000.0),
                angle: three([10.0, 20.0, 30.0]),
                angle_delta: three([0.0, 90.0, 0.0]),
                models: vec!["xmodel/m".into()],
                size,
                cod4_frame: Some(run),
                ..Emitter::default()
            }],
        }
    }

    fn near(a: [Vec3; 3], b: [Vec3; 3]) -> bool {
        a.iter().zip(&b).all(|(a, b)| a.distance(*b) < 1e-4)
    }

    /// iw3mp.exe 0x497cc0 (cod4-effects.md 9.1). `angularVelocity` is per ms,
    /// not CoD1's per 100 ms.
    #[test]
    fn a_cod4_model_turns_by_its_angular_velocity_in_its_frame() {
        use efx::Cod4Frame;
        // the effect faces +y, its left -x
        let axis = [Vec3::Y, -Vec3::X, Vec3::Z];
        let at = SpawnAt::Oriented {
            pos: Vec3::new(5.0, 6.0, 7.0),
            axis,
        };
        let want = |t: f32, frame: [Vec3; 3]| {
            let a = angles_to_axis_msvc([10.0, 20.0 + 90.0 * t, 30.0]);
            a.map(|a| (a[0] * frame[0] + a[1] * frame[1] + a[2] * frame[2]) * 2.0)
        };
        for (run, frame) in [
            (Cod4Frame::World, [Vec3::X, Vec3::Y, Vec3::Z]),
            (Cod4Frame::Effect, axis),
        ] {
            let mut s = FxSystem::new();
            play_effect(&mut s, cod4_model(run), at, 0.0);
            for t in [0.0, 0.25, 0.5] {
                let m = s.models(f64::from(t));
                assert_eq!(m.len(), 1);
                assert_eq!(m[0].lod_scale, 0.0);
                assert!(
                    near(m[0].axis, want(t, frame)),
                    "{run:?} {t}: {:?}",
                    m[0].axis
                );
            }
        }
    }

    /// iw3mp.exe 0x4a4b51, 0x497c40.
    #[test]
    fn a_resting_cod4_model_slows_to_a_stop_over_300_ms() {
        let at = SpawnAt::Oriented {
            pos: Vec3::ZERO,
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        let mut s = FxSystem::new();
        play_effect(&mut s, cod4_model(efx::Cod4Frame::World), at, 0.0);
        // no velocity: it rests on the first update, 100 ms in
        s.step(0.1, 0.1, None);
        let rest = f32::from(at_rest_fraction(100.0, 1000.0)) * 1000.0 / 255.0;
        for (t, ms) in [
            (0.05, 50.0),
            (0.2, rest + (200.0 - rest) - (200.0 - rest).powi(2) / 600.0),
            (0.6, rest + 150.0),
        ] {
            let a =
                angles_to_axis_msvc([10.0, 20.0 + 0.09 * ms, 30.0]).map(|a| Vec3::from(a) * 2.0);
            assert!(near(s.models(t)[0].axis, a), "{t}");
        }
        assert_eq!(at_rest_fraction(100.0, 1000.0), 26);
        assert_eq!(spin_msec(700.0, 1000.0, 255), 700.0);
    }

    /// `PerpendicularVector` 0x55fed0, 0x4a5e55.
    #[test]
    fn a_cod4_offset_frame_is_built_on_the_offset() {
        for (dir, sphere) in [
            (Vec3::new(3.0, -4.0, 1.0), true),
            (Vec3::new(3.0, -4.0, 1.0), false),
            (Vec3::new(0.0, 0.01, 1.0), false),
            (Vec3::ZERO, true),
        ] {
            let [f, l, u] = offset_frame(dir, sphere);
            assert!(f.distance(dir.try_normalize().unwrap_or(Vec3::X)) < 1e-6);
            for (a, b) in [(f, l), (l, u), (u, f)] {
                assert!(a.dot(b).abs() < 1e-5 && (a.length() - 1.0).abs() < 1e-5);
            }
            assert!(f.cross(l).distance(u) < 1e-5, "{dir} {sphere}");
        }
        // the axis (1, 0, 0) is shortest along y on a tie with z: y less its share
        assert_eq!(perpendicular(Vec3::new(1.0, 0.0, 0.0)), Vec3::Y);
        assert_eq!(offset_frame(Vec3::Z, false)[1], Vec3::X);
    }

    /// `fx/shellejects/pistol.efx` from `pak5.pk3`, verbatim but for the
    /// line endings.
    const PISTOL_BRASS: &str = "Emitter\n{\n\tflags\t\t\t\tuseModel usePhysics\n\tlife\t\t\t\t5000\n\tcullrange\t\t\t100\n\tbounce\t\t\t\t0.5\n\tangle\t\t\t\t360 360 360 -360 -360 -360\n\tangleDelta\t\t\t133 133 133 -133 -133 -133\n\tvelocity\t\t\t100 0 0\n\tacceleration\t\t132 132 132 -132 -132 -132\n\tgravity\t\t\t\t-800\n\tsize\n\t{\n\t\tstart\t\t\t0.09\n\t\tend\t\t\t\t0.09\n\t\tflags\t\t\tlinear\n\t}\n\tmodels\n\t[\n\t\txmodel/shellcasing\n\t]\n}\n\nEmitter\n{\n\tname\t\t\t\tCopy of Unnamed Emitter 0\n\tflags\t\t\t\tusePhysics impactKills impactFx\n\tlife\t\t\t\t5000\n\tbounce\t\t\t\t0.6\n\tangle\t\t\t\t360 360 360 -360 -360 -360\n\tangleDelta\t\t\t133 133 133 -133 -133 -133\n\tvelocity\t\t\t100 0 0\n\tgravity\t\t\t\t-800\n\tsize\n\t{\n\t\tstart\t\t\t0.09\n\t\tend\t\t\t\t0.09\n\t\tflags\t\t\tlinear\n\t}\n\timpactfx\n\t[\n\t\tfx/shellejects/shelleject_pistolsound\n\t]\n}\n";

    fn brass_at(pos: Vec3, dir: Vec3) -> FxSystem {
        let mut s = FxSystem::new();
        s.set_view(pos);
        play_effect(
            &mut s,
            efx::parse(PISTOL_BRASS.as_bytes()),
            SpawnAt::Directed { pos, dir },
            0.0,
        );
        s
    }

    #[test]
    fn brass_flies_one_case_model_and_one_unseen_sound_particle() {
        let s = brass_at(Vec3::new(0.0, 0.0, 40.0), Vec3::Y);
        assert_eq!(s.counts(), (2, 0, 0));
        assert!(s.build_quads(Vec3::ZERO, Vec3::X, Vec3::Z, 0.0).is_empty());
        let models = s.models(0.0);
        assert_eq!(models.len(), 1);
        assert_eq!(&*models[0].model, "xmodel/shellcasing");
        for a in models[0].axis {
            assert!((a.length() - 0.09).abs() < 1e-5, "{a:?}");
        }
        // the size is the refEntity's scale too (CoDMP.exe 0x48fb71..0x48fb7b)
        assert_eq!(models[0].lod_scale, 0.09);
    }

    #[test]
    fn brass_leaves_along_the_tag_forward_and_falls() {
        let mut s = brass_at(Vec3::new(0.0, 0.0, 40.0), Vec3::Y);
        s.step(0.05, 0.05, None);
        let p = s.models(0.05)[0].origin;
        // 100 u/s out along +Y, give or take the +-132 random acceleration.
        assert!(p.y > 4.0 && p.y < 6.0 && p.x.abs() < 0.5, "{p:?}");
        assert!(p.z < 40.0, "{p:?}");
    }

    #[test]
    fn brass_bounces_then_rests_on_the_floor_and_its_spin_dies_away() {
        let world = vcod_common::collision::test_world(&[]);
        let mut s = brass_at(Vec3::new(0.0, 0.0, 20.0), Vec3::X);
        let mut now = 0.0;
        let mut top_after_first_hit: Option<f32> = None;
        let mut hit = false;
        for _ in 0..200 {
            now += 0.01;
            s.step(0.01, now, Some(&world));
            let z = s.models(now)[0].origin.z;
            if z < 1.0 {
                hit = true;
            }
            if hit {
                top_after_first_hit = Some(top_after_first_hit.map_or(z, |t: f32| t.max(z)));
            }
        }
        // It bounced back up off the floor, below where it started.
        let top = top_after_first_hit.expect("reached the floor");
        assert!(top > 1.0 && top < 20.0, "{top}");
        let p = &s.particles.iter().find(|p| p.debris.is_some()).unwrap();
        assert_eq!(p.vel, Vec3::ZERO);
        assert!(!p.physics, "a resting case stops tracing");
        assert!(p.pos.z >= 0.0 && p.pos.z < 0.5, "{:?}", p.pos);
        let spin = p.debris.as_ref().unwrap().angle_delta.length();
        assert!(spin < 1e-3, "{spin}");
    }

    #[test]
    fn brass_sound_particle_queues_its_impact_effect_and_dies() {
        let world = vcod_common::collision::test_world(&[]);
        let mut s = brass_at(Vec3::new(0.0, 0.0, 10.0), Vec3::X);
        let mut now = 0.0;
        while s.chains.is_empty() && now < 2.0 {
            now += 0.01;
            s.step(0.01, now, Some(&world));
        }
        assert_eq!(s.chains.len(), 1);
        let Chain { path, at, .. } = &s.chains[0];
        assert_eq!(&**path, "fx/shellejects/shelleject_pistolsound.efx");
        match at {
            SpawnAt::Surface { pos, normal } => {
                assert!(pos.z.abs() < 0.5, "{pos:?}");
                assert_eq!(*normal, Vec3::Z);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            s.counts().0,
            1,
            "the case flies on, the sound particle is gone"
        );
    }

    #[test]
    fn brass_past_its_cullrange_from_the_view_spawns_nothing() {
        let mut s = FxSystem::new();
        s.set_view(Vec3::new(500.0, 0.0, 0.0));
        play_effect(
            &mut s,
            efx::parse(PISTOL_BRASS.as_bytes()),
            SpawnAt::Directed {
                pos: Vec3::ZERO,
                dir: Vec3::X,
            },
            0.0,
        );
        // The model element culls at 100; the sound element has no cullrange.
        assert_eq!(s.counts().0, 1);
        assert!(s.models(0.0).is_empty());
    }

    // Chaining (grammar doc R10).

    /// A system whose cache holds `effects` by path, as if read from a pak.
    fn sys_with_files(effects: &[(&str, Vec<Emitter>)]) -> FxSystem {
        let mut s = FxSystem::new();
        for (path, emitters) in effects {
            s.cache.insert(
                path.to_string(),
                Some(Effect {
                    emitters: emitters.clone(),
                }),
            );
        }
        s
    }

    #[allow(clippy::field_reassign_with_default)]
    fn runner(play: &str) -> Emitter {
        let mut e = Emitter::default();
        e.kind = Kind::FxRunner;
        e.play_fx = vec![play.into()];
        e
    }

    fn still_particle() -> Emitter {
        let mut e = simple_emitter();
        e.velocity = R3::fixed([0.0; 3]);
        e.gravity = R1::fixed(0.0);
        e
    }

    fn centers(s: &FxSystem, now: f64) -> Vec<Vec3> {
        s.build_quads(Vec3::new(0.0, 0.0, 1000.0), Vec3::X, Vec3::Y, now)
            .iter()
            .map(quad_center)
            .collect()
    }

    #[test]
    fn runner_plays_its_playfx_count_times_at_its_origin_in_the_spawn_frame() {
        let mut r = runner("fx/child.efx");
        r.count = R1::fixed(3.0);
        r.origin = R3::fixed([10.0, 0.0, 0.0]);
        let mut s = sys_with_files(&[
            ("fx/parent.efx", vec![r]),
            ("fx/child.efx", vec![still_particle()]),
        ]);
        let at = SpawnAt::Directed {
            pos: Vec3::new(1.0, 2.0, 3.0),
            dir: Vec3::Y,
        };
        s.play(&Pk3Fs::empty(), &Play::at("fx/parent.efx", at), 0.0);
        let c = centers(&s, 0.0);
        assert_eq!(c.len(), 3);
        for p in c {
            assert!((p - Vec3::new(1.0, 12.0, 3.0)).length() < 1e-4, "{p:?}");
        }
    }

    #[test]
    fn a_delay_holds_an_element_and_a_runners_effect_until_due() {
        let [mut r, mut late] = [runner("fx/child.efx"), still_particle()];
        (r.delay, late.delay) = (R1::fixed(500.0), R1::fixed(500.0));
        let fs = Pk3Fs::empty();
        for at in clocks() {
            let mut s = sys_with_files(&[
                ("fx/parent.efx", vec![r.clone(), late.clone()]),
                ("fx/child.efx", vec![still_particle()]),
            ]);
            let pos = SpawnAt::Point { pos: Vec3::ZERO };
            s.play(&fs, &Play::at("fx/parent.efx", pos), at(0));
            let mut shown = |ms: u64| {
                s.step(0.05, at(ms), None);
                s.spawn_chained(&fs, at(ms));
                s.particles.iter().filter(|p| live(p, at(ms))).count()
            };
            assert_eq!((shown(450), shown(500)), (0, 2), "from {}", at(0));
            assert!(s.chains.is_empty());
        }
    }

    #[test]
    fn a_runner_past_its_cullrange_starts_nothing() {
        let mut r = runner("fx/child.efx");
        r.cullrange = 100.0;
        let mut s = sys_with_files(&[
            ("fx/parent.efx", vec![r]),
            ("fx/child.efx", vec![still_particle()]),
        ]);
        s.set_view(Vec3::new(0.0, 200.0, 0.0));
        let at = SpawnAt::Point { pos: Vec3::ZERO };
        s.play(&Pk3Fs::empty(), &Play::at("fx/parent.efx", at), 0.0);
        assert_eq!(s.counts().0, 0);
    }

    /// `fx/explosions/moltov_hit.efx` replays itself.
    #[test]
    fn a_self_playing_effect_stops_at_the_chain_depth() {
        let mut s =
            sys_with_files(&[("fx/loop.efx", vec![runner("fx/loop.efx"), still_particle()])]);
        let at = SpawnAt::Point { pos: Vec3::ZERO };
        s.play(&Pk3Fs::empty(), &Play::at("fx/loop.efx", at), 0.0);
        assert_eq!(s.counts().0, MAX_CHAIN_DEPTH as usize + 1);
        assert!(s.chains.is_empty());
    }

    /// A runner playing itself 2048 times would be 2048^9 plays.
    #[test]
    fn a_wide_self_playing_runner_stops_at_the_spawn_budget() {
        let mut r = runner("fx/loop.efx");
        r.count = R1::fixed(2048.0);
        let mut s = sys_with_files(&[("fx/loop.efx", vec![r.clone(), still_particle()])]);
        let fs = Pk3Fs::empty();
        let at = SpawnAt::Point { pos: Vec3::ZERO };
        s.play(&fs, &Play::at("fx/loop.efx", at), 0.0);
        assert!(s.chains.len() <= MAX_PENDING);
        assert!(s.counts().0 <= MAX_PARTICLES);
        s.spawn_chained(&fs, 0.0);
        assert!(s.chains.len() <= MAX_PENDING);

        // Delayed past any frame: the queue keeps the newest.
        r.delay = R1::fixed(1e30);
        let mut s = sys_with_files(&[("fx/far.efx", vec![r])]);
        for _ in 0..8 {
            s.play(&fs, &Play::at("fx/far.efx", at), 0.0);
        }
        assert_eq!(s.chains.len(), MAX_PENDING);
    }

    /// Files at CoD1's limit of 64 KB, then frames that start as many effects as may wait.
    #[test]
    fn a_mods_longest_lists_load_and_play_in_time() {
        let limit = std::time::Duration::from_secs(4);
        let mut fs = Pk3Fs::empty();
        let paths = ["fx/a.efx", "fx/b.efx", "fx/c.efx", "fx/d.efx", "fx/e.efx"];
        for (path, first) in paths.iter().zip((0..).step_by(13_000)) {
            let names: Vec<_> = (first..first + 13_000).map(|n| format!("{n:x}")).collect();
            let text = format!("Particle\n{{\nshaders\n[\n{}\n]\n}}\n", names.join("\n"));
            assert!(text.len() < 0xffff);
            fs.overlay(path, text.into_bytes());
        }
        let mut s = FxSystem::new();
        let t0 = std::time::Instant::now();
        let built = s.preload(&fs, paths);
        assert!(t0.elapsed() < limit, "{:?} to load", t0.elapsed());
        assert_eq!((built.order.len(), built.sprites.len()), (65_000, 65_000));

        let mut r = runner("fx/missing.efx");
        (r.count, r.delay) = (R1::fixed(2048.0), R1::fixed(1.0));
        let mut s = sys_with_files(&[("fx/a.efx", vec![r.clone(), r.clone(), r.clone(), r])]);
        let play = Play::at("fx/a.efx", SpawnAt::Point { pos: Vec3::ZERO });
        let t0 = std::time::Instant::now();
        for frame in 0..120 {
            s.play(&fs, &play, f64::from(frame));
            assert_eq!(s.chains.len(), MAX_PENDING);
            s.spawn_chained(&fs, f64::from(frame) + 0.5);
            assert!(s.chains.is_empty());
        }
        assert!(t0.elapsed() < limit, "{:?} to start", t0.elapsed());
    }

    /// At 200 u/s the 12 ms walk passes 10 units at 60 ms and the Newton step
    /// pulls the play back to 51 ms.
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn emitter_plays_its_emitfx_every_density_units_along_its_path() {
        let mut e = Emitter::default();
        e.kind = Kind::Emitter;
        e.life = R1::fixed(100.0);
        e.velocity = R3::fixed([200.0, 0.0, 0.0]);
        e.density = R1::fixed(10.0);
        e.emit_fx = vec!["fx/puff.efx".into()];
        // CoD2 plays on the step itself, along the velocity (Mac 0xa3f76).
        let mut fs = Pk3Fs::empty();
        let curve = |axis: &str, v: &str| {
            format!("velocity{axis}\n{{\ncurve\n[\n0 1\n1 1\n]\nscale {v}\n}}\n")
        };
        let file = "Emitter\n{\nlife 100\ndensity 10\nvariance 0\nemitfx\n[\nfx/puff\n]\n";
        let file = file.to_string() + &curve("X", "160") + &curve("Y", "120") + "}\n";
        fs.overlay("fx/a.efx", file.into_bytes());
        let cod2 = cod2::load(&fs, "fx/a").unwrap().emitters.remove(0);
        for (game, e, want) in [("CoD1", e, [10.2, 20.4]), ("CoD2", cod2, [12.0, 22.2])] {
            let mut s = sys_with_files(&[("fx/emit.efx", vec![e])]);
            let at = SpawnAt::Directed {
                pos: Vec3::ZERO,
                dir: Vec3::X,
            };
            s.play(&Pk3Fs::empty(), &Play::at("fx/emit.efx", at), 0.0);
            let mut plays = Vec::new();
            for i in 1..=10 {
                let now = i as f64 * 0.01;
                s.step(0.01, now, None);
                for c in s.chains.drain(..) {
                    assert_eq!(&*c.path, "fx/puff.efx");
                    assert_eq!(c.depth, 1);
                    let SpawnAt::Directed { pos, dir } = c.at else {
                        panic!("{game}");
                    };
                    assert!((dir - pos.normalize()).length() < 1e-3, "{game} {dir}");
                    plays.push((now, pos.length()));
                }
            }
            assert_eq!(plays.len(), 2, "{game} {plays:?}");
            // The walk steps past `now` once: the 50 ms frame samples 60 ms.
            assert!((plays[0].0 - 0.05).abs() < 1e-4, "{game} {plays:?}");
            for (got, want) in plays.iter().zip(want) {
                assert!((got.1 - want).abs() < 1e-3, "{game} {plays:?}");
            }
        }
    }

    /// cod4-effects.md 15.
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn a_cod4_element_emits_every_emit_distance_it_moves() {
        let mut e = simple_emitter();
        e.gravity = R1::fixed(0.0);
        e.velocity = R3::fixed([200.0, 0.0, 0.0]);
        e.emit_fx = vec!["fx/puff.efx".into()];
        e.cod4_emit = Some(efx::Cod4Emit {
            dist: R1::fixed(10.0),
            variance_base: 0.0,
            variance_amp: 0.0,
        });
        let mut s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        let mut plays = Vec::new();
        // 7 ms steps, 1.4 units each, to 98 units.
        for i in 1..=70 {
            let now = i as f64 * 0.007;
            s.step(0.007, now, None);
            for c in s.chains.drain(..) {
                assert_eq!(&*c.path, "fx/puff.efx");
                let SpawnAt::Oriented { pos, axis } = c.at else {
                    panic!("{:?}", c.at);
                };
                assert!(axis[0].abs_diff_eq(Vec3::X, 1e-5) && axis[1].abs_diff_eq(Vec3::Y, 1e-5));
                plays.push(pos.x);
            }
        }
        assert_eq!(plays.len(), 9, "{plays:?}");
        // The units carried between steps are kept in 256ths of a
        // spacing, as retail keeps them: each play lands a little short.
        for (k, x) in plays.iter().enumerate() {
            assert!((x - 10.0 * (k + 1) as f32).abs() < 0.5, "{plays:?}");
        }
        for w in plays.windows(2) {
            assert!((w[1] - w[0] - 10.0).abs() < 0.1, "{plays:?}");
        }
    }

    #[test]
    fn deathfx_plays_where_the_particle_expires() {
        let mut e = simple_emitter();
        e.life = R1::fixed(100.0);
        e.death_fx = vec!["fx/smoke/whitesmoke.efx".into()];
        let mut s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        s.step(0.1, 0.1, None);
        assert!(s.chains.is_empty());
        let last = s.particles[0].pos;
        s.step(0.01, 0.11, None);
        assert_eq!(s.counts().0, 0);
        assert_eq!(s.chains.len(), 1);
        let c = &s.chains[0];
        assert_eq!(&*c.path, "fx/smoke/whitesmoke.efx");
        assert_eq!(spawn_pos(c.at), last);
        assert!(matches!(c.at, SpawnAt::Directed { dir, .. } if (dir.length() - 1.0).abs() < 1e-4));
    }

    #[test]
    fn an_impact_kill_plays_no_deathfx() {
        let world = vcod_common::collision::test_world(&[]);
        let mut e = simple_emitter();
        e.velocity = R3::fixed([0.0, 0.0, -50.0]);
        e.flags |= attr::USE_PHYSICS | attr::IMPACT_KILLS;
        e.death_fx = vec!["fx/x.efx".into()];
        let mut s = sys_with(
            e,
            SpawnAt::Point {
                pos: Vec3::new(0.0, 0.0, 1.0),
            },
        );
        s.step(0.1, 0.1, Some(&world));
        assert_eq!(s.counts().0, 0);
        assert!(s.chains.is_empty());
    }

    #[test]
    fn relative_elements_ride_their_tag_and_die_with_it() {
        let mut rel = still_particle();
        rel.flags |= attr::RELATIVE;
        rel.origin = R3::fixed([5.0, 0.0, 0.0]);
        let mut fixed = rel.clone();
        fixed.flags &= !attr::RELATIVE;
        let mut s = sys_with_files(&[("fx/flash.efx", vec![rel, fixed])]);
        let mut bolts = HashMap::from([(7, TagPose::along(Vec3::ZERO, Vec3::X))]);
        s.set_bolts(&bolts);
        let at = SpawnAt::Directed {
            pos: Vec3::ZERO,
            dir: Vec3::X,
        };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/flash.efx", On::Muzzle(7, at)),
            0.0,
        );
        assert_eq!(s.counts().0, 2);
        assert!(s.muzzle_bolts().any(|m| m == 7) && s.tag_bolts().is_empty());
        bolts.insert(7, TagPose::along(Vec3::new(100.0, 0.0, 0.0), Vec3::Y));
        s.set_bolts(&bolts);
        s.step(0.01, 0.01, None);
        let mut c = centers(&s, 0.01);
        c.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert!((c[0] - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-4, "{c:?}");
        assert!((c[1] - Vec3::new(100.0, 5.0, 0.0)).length() < 1e-4, "{c:?}");
        s.set_bolts(&HashMap::new());
        s.step(0.01, 0.02, None);
        assert_eq!(s.counts().0, 1);
    }

    /// PlayEffect with a bolt (0x493912): on a gun rolled a quarter turn, an
    /// offset along the tag's left stands above the barrel.
    #[test]
    fn a_muzzle_flash_spawns_on_its_tags_whole_pose() {
        let mut rel = still_particle();
        rel.flags |= attr::RELATIVE;
        rel.origin = R3::fixed([0.0, 5.0, 0.0]);
        let mut fixed = rel.clone();
        fixed.flags &= !attr::RELATIVE;
        let mut s = sys_with_files(&[("fx/flash.efx", vec![rel, fixed])]);
        let rolled = TagPose {
            origin: Vec3::ZERO,
            axis: [Vec3::X, Vec3::Z, -Vec3::Y],
        };
        s.set_bolts(&HashMap::from([(7, rolled)]));
        let at = SpawnAt::Directed {
            pos: Vec3::ZERO,
            dir: Vec3::X,
        };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/flash.efx", On::Muzzle(7, at)),
            0.0,
        );
        for c in centers(&s, 0.0) {
            assert!((c - Vec3::new(0.0, 0.0, 5.0)).length() < 1e-4, "{c:?}");
        }
        let level = TagPose {
            origin: Vec3::new(10.0, 0.0, 0.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        s.set_bolts(&HashMap::from([(7, level)]));
        s.step(0.01, 0.01, None);
        let mut c = centers(&s, 0.01);
        c.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert!((c[0] - Vec3::new(0.0, 0.0, 5.0)).length() < 1e-4, "{c:?}");
        assert!((c[1] - Vec3::new(10.0, 5.0, 0.0)).length() < 1e-4, "{c:?}");
    }

    /// 0x48dfa3.
    #[test]
    fn a_bolted_physics_particle_traces_its_move() {
        let world = vcod_common::collision::test_world(&[]);
        let mut e = simple_emitter();
        e.velocity = R3::fixed([0.0, 0.0, -50.0]);
        e.gravity = R1::fixed(0.0);
        e.flags |= attr::USE_PHYSICS | attr::RELATIVE;
        let mut s = sys_with_files(&[("fx/flash.efx", vec![e])]);
        let tag = TagPose {
            origin: Vec3::new(0.0, 0.0, 1.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        s.set_bolts(&HashMap::from([(7, tag)]));
        let at = SpawnAt::Point {
            pos: Vec3::new(0.0, 0.0, 1.0),
        };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/flash.efx", On::Muzzle(7, at)),
            0.0,
        );
        s.step(0.1, 0.1, Some(&world));
        let c = centers(&s, 0.1);
        assert_eq!(c.len(), 1);
        assert!(c[0].z > 0.0 && c[0].z < 1.0, "{c:?}");
    }

    /// CoDMP.exe 0x493a6b, CoDUOMP.exe 0x4a722f.
    #[test]
    fn even_distribution_spreads_the_delays_by_the_index() {
        let mut e = still_particle();
        e.count = R1::fixed(4.0);
        e.delay = R1 { a: 100.0, b: 300.0 };
        e.spawn_flags |= spawn::EVEN_DISTRIBUTION;
        for (even_from_min, want) in [
            (false, [0.0, 50.0, 100.0, 150.0]),
            (true, [100.0, 150.0, 200.0, 250.0]),
        ] {
            let mut s = FxSystem::new();
            s.set_uo_rules(UoRules {
                even_from_min,
                ..UoRules::default()
            });
            let effect = Effect {
                emitters: vec![e.clone()],
            };
            play_effect(&mut s, effect, SpawnAt::Point { pos: Vec3::ZERO }, 0.0);
            let mut due: Vec<f64> = (s.particles.iter().chain(&s.waiting))
                .map(|p| (p.spawn * 1000.0).round())
                .collect();
            due.sort_by(f64::total_cmp);
            assert_eq!(
                due, want,
                "UO starts at the shortest delay: {even_from_min}"
            );
        }
    }

    /// Syscall 0xe5.
    #[test]
    fn an_effect_on_a_tag_plays_on_its_axis_and_rides_it() {
        let mut rel = still_particle();
        rel.flags |= attr::RELATIVE;
        rel.origin = R3::fixed([5.0, 0.0, 0.0]);
        let mut fixed = rel.clone();
        fixed.flags &= !attr::RELATIVE;
        let mut s = sys_with_files(&[("fx/tag.efx", vec![rel, fixed])]);
        let tag = TagBolt {
            entity: 70,
            slot: 1,
        };
        // Forward +y, left -x, up +z.
        let axis = [Vec3::Y, -Vec3::X, Vec3::Z];
        let pose = TagPose {
            origin: Vec3::new(10.0, 0.0, 0.0),
            axis,
        };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/tag.efx", On::Tag(tag, pose)),
            0.0,
        );
        assert_eq!(s.tag_bolts(), HashSet::from([tag]));
        for c in centers(&s, 0.0) {
            assert!((c - Vec3::new(10.0, 5.0, 0.0)).length() < 1e-4, "{c:?}");
        }
        let moved = TagPose {
            origin: Vec3::new(0.0, 100.0, 0.0),
            axis,
        };
        s.set_tag_bolts(&HashMap::from([(tag, moved)]));
        s.step(0.01, 0.01, None);
        let mut c = centers(&s, 0.01);
        c.sort_by(|a, b| a.y.total_cmp(&b.y));
        assert!((c[0] - Vec3::new(10.0, 5.0, 0.0)).length() < 1e-4, "{c:?}");
        assert!((c[1] - Vec3::new(0.0, 105.0, 0.0)).length() < 1e-4, "{c:?}");
        s.set_tag_bolts(&HashMap::new());
        s.step(0.01, 0.02, None);
        assert_eq!(s.counts().0, 1);
        assert!(s.tag_bolts().is_empty());

        // What an oriented sprite and a model face and where they are, on CoD1 and CoD2 and by
        // CoD4's run bits (iw3mp.exe 0x4a5d30): at the play, on the turned tag and without it.
        use efx::Cod4Frame::{Effect, World};
        let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
        let facing = |axis: [Vec3; 3]| TagPose {
            origin: axis[0] * 10.0,
            axis,
        };
        let poses = [[x, y, z], [y, -x, z], [z, y, -x]].map(facing);
        let (sprite, model) = (Kind::OrientedParticle, Kind::Emitter);
        for (kind, run, rides, delay) in [
            (sprite, None, true, 0.0),
            (sprite, None, false, 0.0),
            (sprite, Some(Effect), true, 0.0),
            (sprite, Some(Effect), true, 5.0),
            (sprite, Some(Effect), true, 15.0),
            (sprite, Some(Effect), false, 0.0),
            (sprite, Some(Effect), false, 15.0),
            (sprite, Some(World), false, 15.0),
            (model, Some(Effect), true, 0.0),
            (model, Some(Effect), true, 15.0),
        ] {
            let mut e = still_particle();
            (e.kind, e.cod4_frame, e.cod4) = (kind, run, run.is_some());
            e.delay = R1::fixed(delay);
            e.flags = (e.flags & !attr::RELATIVE) | if rides { attr::RELATIVE } else { 0 };
            if kind == model {
                e.models = vec!["xmodel/m".into()];
            }
            for (from, to) in [(0, 1), (1, 2), (2, 0)].map(|(a, b)| (poses[a], poses[b])) {
                let mut s = sys_with_files(&[("fx/tag.efx", vec![e.clone()])]);
                let drawn = |s: &FxSystem, now| {
                    let quads = s.build_quads(Vec3::splat(99.0), Vec3::X, Vec3::Z, now);
                    let quad = quads.first().map(|q| {
                        let [a, b, ..] = q.verts.map(Vec3::from);
                        ((b - a).cross(up_the_image(q)), quad_center(q))
                    });
                    let model = s.models(now).first().map(|m| (m.axis[0], m.origin));
                    quad.or(model).map(|(n, at)| (n.normalize(), at))
                };
                let play = Play::new("fx/tag.efx", On::Tag(tag, from));
                s.play(&Pk3Fs::empty(), &play, 0.0);
                let mut got = vec![drawn(&s, 0.0)];
                s.set_tag_bolts(&HashMap::from([(tag, to)]));
                s.step(0.01, 0.01, None);
                got.push(drawn(&s, 0.01));
                s.set_tag_bolts(&HashMap::new());
                s.step(0.01, 0.02, None);
                got.push(drawn(&s, 0.02));
                let played = match run {
                    Some(World) => (x, from.origin),
                    _ => (from.axis[0], from.origin),
                };
                let on = if rides {
                    (to.axis[0], to.origin)
                } else {
                    played
                };
                let gone = (run.is_some() || !rides).then_some(on);
                let want = [
                    (delay == 0.0).then_some(played),
                    (delay < 10.0).then_some(on),
                    gone,
                ];
                for (got, want) in got.into_iter().zip(want) {
                    let same = match (got, want) {
                        (Some(a), Some(b)) => a.0.distance(b.0) + a.1.distance(b.1) < 1e-4,
                        (a, b) => a.is_none() && b.is_none(),
                    };
                    let case = format!("{kind:?}, {run:?}, rides {rides}, delay {delay}");
                    assert!(same, "{case}, {from:?} to {to:?}: {got:?}, not {want:?}");
                }
            }
        }
    }

    /// 0x493f40.
    #[test]
    fn a_delayed_element_on_a_tag_spawns_at_the_tag_when_due() {
        let mut late = still_particle();
        late.origin = R3::fixed([5.0, 0.0, 0.0]);
        late.delay = R1::fixed(100.0);
        let late_clone = late.clone();
        let mut s = sys_with_files(&[("fx/late.efx", vec![late])]);
        let tag = TagBolt {
            entity: 70,
            slot: 1,
        };
        let pose = |origin: Vec3, axis| TagPose { origin, axis };
        let play = pose(Vec3::new(10.0, 0.0, 0.0), [Vec3::X, Vec3::Y, Vec3::Z]);
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/late.efx", On::Tag(tag, play)),
            0.0,
        );
        assert_eq!(s.tag_bolts(), HashSet::from([tag]));
        // Turned to face +y and moved before the element falls due.
        let due = pose(Vec3::new(0.0, 100.0, 0.0), [Vec3::Y, -Vec3::X, Vec3::Z]);
        s.set_tag_bolts(&HashMap::from([(tag, due)]));
        s.step(0.05, 0.05, None);
        assert!(centers(&s, 0.05).is_empty());
        s.step(0.06, 0.11, None);
        let c = centers(&s, 0.11);
        assert_eq!(c.len(), 1);
        assert!((c[0] - Vec3::new(0.0, 105.0, 0.0)).length() < 1e-4, "{c:?}");
        // Spawned, it no longer rides the tag.
        assert!(s.tag_bolts().is_empty());

        // A delayed runner's effect plays where the tag is when due.
        let mut run = runner("fx/child.efx");
        run.origin = R3::fixed([5.0, 0.0, 0.0]);
        run.delay = R1::fixed(100.0);
        let mut s = sys_with_files(&[
            ("fx/run.efx", vec![run]),
            ("fx/child.efx", vec![still_particle()]),
        ]);
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/run.efx", On::Tag(tag, play)),
            0.0,
        );
        s.set_tag_bolts(&HashMap::from([(tag, due)]));
        s.step(0.11, 0.11, None);
        s.spawn_chained(&Pk3Fs::empty(), 0.11);
        let c = centers(&s, 0.11);
        assert_eq!(c.len(), 1, "the runner");
        assert!((c[0] - Vec3::new(0.0, 105.0, 0.0)).length() < 1e-4, "{c:?}");

        let mut s = sys_with_files(&[("fx/late.efx", vec![late_clone])]);
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/late.efx", On::Tag(tag, play)),
            0.0,
        );
        assert_eq!(s.waiting.len(), 1);
        s.set_tag_bolts(&HashMap::new());
        s.step(0.2, 0.2, None);
        assert_eq!(s.counts().0, 0);
    }

    /// CoDUOMP.exe 0x4a7fe7, 0x4a869c, 0x4a1700 and 0x4a20c0; the spin that dies away is every
    /// CoD1 client's (CoDMP.exe 0x48e9c0).
    #[test]
    fn an_element_brakes_and_spins_as_its_keys_say() {
        // Velocity, spin and angle after steps of 0.5 and 1 s, played facing +y.
        let run = |uo: bool, keys: &str| {
            let mut fs = Pk3Fs::empty();
            let file = format!("Particle\n{{\nlife 10000\n{keys}\nshaders gfx/a\n}}\n");
            fs.overlay("fx/a.efx", file.into_bytes());
            let mut s = FxSystem::new();
            s.set_uo_rules(UoRules {
                brakes: uo,
                ..UoRules::default()
            });
            let at = SpawnAt::Oriented {
                pos: Vec3::ZERO,
                axis: [Vec3::Y, -Vec3::X, Vec3::Z],
            };
            s.play(&fs, &Play::at("fx/a.efx", at), 0.0);
            s.step(0.5, 0.5, None);
            s.step(1.0, 1.5, None);
            let p = &s.particles[0];
            (p.vel, p.rot_delta, p.rot)
        };
        let vel = "velocity 100 0 100\nacceleration 40 0 -40\n";
        let clamp = format!("{vel}velocityClamp 110 0 70\n");
        for (case, uo, keys, want) in [
            ("as written", true, vel.into(), [0.0, 160.0, 40.0]),
            (
                "oppositeAccel",
                true,
                format!("{vel}spawnFlags oppositeAccel"),
                [0.0, 40.0, 40.0],
            ),
            (
                "gravity after oppositeAccel",
                true,
                format!("{vel}gravity 20\nspawnFlags oppositeAccel"),
                [0.0, 40.0, 70.0],
            ),
            (
                "oppositeAccel on 1.1",
                false,
                format!("{vel}spawnFlags oppositeAccel"),
                [0.0, 160.0, 40.0],
            ),
            (
                "clampVelocity",
                true,
                format!("{clamp}flags clampVelocity"),
                [0.0, 110.0, 70.0],
            ),
            (
                "clampVelocityZ",
                true,
                format!("{clamp}flags clampVelocityZ"),
                [0.0, 160.0, 70.0],
            ),
            (
                "clampVelocityX is the world's x",
                true,
                format!("{clamp}flags clampVelocityX"),
                [0.0, 160.0, 40.0],
            ),
            ("clamp without its flag", true, clamp, [0.0, 160.0, 40.0]),
            (
                "a clamp on the far side",
                true,
                format!("{vel}velocityClamp 90 0 120\nflags clampVelocity"),
                [0.0, 160.0, 40.0],
            ),
        ] {
            let (got, ..) = run(uo, &keys);
            assert!((got - Vec3::from(want)).length() < 1e-2, "{case}: {got}");
        }
        // Half a second, then one: `1 - 0.65 t` of the spin is left after each step.
        let left = |d: f32| d * 0.675 * 0.35;
        let turned = |d: f32| d * 5.0 + d * 0.675 * 10.0;
        for (case, uo, keys, spin, rot) in [
            ("dies away", true, "", left(4.0), turned(4.0)),
            ("dies away on 1.1", false, "", left(4.0), turned(4.0)),
            ("rotationAccel", true, "rotationAccel 2", 7.0, 70.0),
            (
                "rotationAccel on 1.1",
                false,
                "rotationAccel 2",
                left(4.0),
                turned(4.0),
            ),
            (
                "oppositeRotation",
                true,
                "rotationAccel 2\nspawnFlags oppositeRotation",
                1.0,
                50.0,
            ),
            (
                "clampRotation",
                true,
                "rotationAccel 2\nrotationClamp 6\nflags clampRotation",
                6.0,
                70.0,
            ),
            (
                "clamped from the start",
                true,
                "rotationAccel 2\nrotationClamp 3\nflags clampRotation",
                3.0,
                45.0,
            ),
        ] {
            let (_, got, angle) = run(uo, &format!("rotationDelta 4\n{keys}"));
            assert!((got - spin).abs() < 1e-3, "{case}: spin {got}");
            assert!((angle - rot).abs() < 1e-2, "{case}: angle {angle}");
        }
    }

    /// CoDUOMP.exe 0x4a7eba.
    #[test]
    fn a_scripts_wind_carries_the_elements_it_affects() {
        const NORTH: &str = "0.00 90.00 0.00 100.00";
        // How far a second of `before`, then `after` from when a tenth has passed, takes one.
        let moved = |keys: &str, before: &str, after: &str| {
            let mut fs = Pk3Fs::empty();
            let file = format!("Particle\n{{\nlife 10000\nwind 50\n{keys}\nshaders gfx/a\n}}\n");
            fs.overlay("fx/a.efx", file.into_bytes());
            let mut s = FxSystem::new();
            s.set_wind(before);
            let tag = TagBolt { entity: 7, slot: 1 };
            let pose = |axis| TagPose {
                origin: Vec3::ZERO,
                axis,
            };
            let level = pose([Vec3::X, Vec3::Y, Vec3::Z]);
            s.play(&fs, &Play::new("fx/a.efx", On::Tag(tag, level)), 0.0);
            s.step(0.1, 0.1, None);
            s.set_wind(after);
            let turned = pose([Vec3::Y, -Vec3::X, Vec3::Z]);
            s.set_tag_bolts(&HashMap::from([(tag, turned)]));
            s.step(0.1, 0.2, None);
            let from = centers(&s, 0.2)[0];
            s.step(1.0, 1.2, None);
            centers(&s, 1.2)[0] - from
        };
        let blown = "spawnFlags affectedByWind";
        let late = "spawnFlags affectedByWind\ndelay 150";
        let riding = "spawnFlags affectedByWind\ndelay 150\nflags relative";
        for (case, keys, before, after, want) in [
            ("no wind", blown, "", "", Vec3::ZERO),
            ("half of it", blown, NORTH, NORTH, Vec3::Y * 50.0),
            ("without the flag", "", NORTH, NORTH, Vec3::ZERO),
            ("up", blown, "-90 0 0 10", "", Vec3::Z * 5.0),
            ("set after the spawn", blown, "", NORTH, Vec3::ZERO),
            ("due after it is set", late, "", NORTH, Vec3::Y * 50.0),
            ("due on a turned tag", late, NORTH, NORTH, Vec3::Y * 50.0),
            ("riding a turned tag", riding, NORTH, NORTH, Vec3::Y * 50.0),
        ] {
            let got = moved(keys, before, after);
            assert!((got - want).length() < 1e-2, "{case}: {got}");
        }

        let mut s = FxSystem::new();
        s.set_wind(NORTH);
        s.clear();
        assert_ne!(s.wind, Vec3::ZERO, "a map_restart keeps the wind");
        s.restart_cgame();
        assert_eq!(s.wind, Vec3::ZERO, "a new cgame starts calm");
    }

    #[test]
    fn a_delayed_emitting_element_on_a_tag_walks_from_where_it_was_posed() {
        let mut late = still_particle();
        late.delay = R1::fixed(100.0);
        late.emit_fx = vec!["fx/puff.efx".into()];
        late.cod4_emit = Some(efx::Cod4Emit {
            dist: R1::fixed(10.0),
            variance_base: 0.0,
            variance_amp: 0.0,
        });
        let mut s = sys_with_files(&[("fx/late.efx", vec![late])]);
        let tag = TagBolt {
            entity: 70,
            slot: 1,
        };
        let play = TagPose {
            origin: Vec3::new(10.0, 0.0, 0.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/late.efx", On::Tag(tag, play)),
            0.0,
        );
        let due = TagPose {
            origin: Vec3::new(0.0, 100.0, 0.0),
            axis: [Vec3::Y, -Vec3::X, Vec3::Z],
        };
        s.set_tag_bolts(&HashMap::from([(tag, due)]));
        s.step(0.11, 0.11, None);
        assert_eq!(s.counts().0, 1);
        assert!(s.chains.is_empty(), "{:?}", s.chains.len());
    }

    /// `fx/smoke/smoke_trail_panzerfaust.efx`: `variance 1 5`, no velocity.
    #[test]
    fn an_emitter_still_on_its_tag_plays_each_step_where_the_tag_is() {
        let mut e = still_particle();
        e.kind = Kind::Emitter;
        e.flags |= attr::RELATIVE;
        e.variance = R1::fixed(5.0);
        e.emit_fx = vec!["fx/puff.efx".into()];
        let mut s = sys_with_files(&[("fx/trail.efx", vec![e])]);
        let tag = TagBolt {
            entity: 70,
            slot: -5,
        };
        let pose = |x: f32| TagPose {
            origin: Vec3::new(x, 0.0, 0.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/trail.efx", On::Tag(tag, pose(0.0))),
            0.0,
        );
        for (now, x, plays) in [(0.05, 50.0, 5), (0.1, 100.0, 4)] {
            s.set_tag_bolts(&HashMap::from([(tag, pose(x))]));
            s.step(0.05, now, None);
            let at: Vec<f32> = s.chains.iter().map(|c| spawn_pos(c.at).x).collect();
            assert_eq!(at, vec![x; plays]);
            s.chains.clear();
        }
    }

    #[test]
    fn a_relative_elements_deathfx_plays_where_it_last_stood() {
        let mut rel = still_particle();
        rel.flags |= attr::RELATIVE;
        rel.origin = R3::fixed([5.0, 0.0, 0.0]);
        rel.death_fx = vec!["fx/x.efx".into()];
        let mut s = sys_with_files(&[("fx/tag.efx", vec![rel])]);
        let tag = TagBolt {
            entity: 70,
            slot: 1,
        };
        let axis = [Vec3::Y, -Vec3::X, Vec3::Z];
        let pose = TagPose {
            origin: Vec3::new(10.0, 0.0, 0.0),
            axis,
        };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/tag.efx", On::Tag(tag, pose)),
            0.0,
        );
        let moved = TagPose {
            origin: Vec3::new(0.0, 100.0, 0.0),
            axis,
        };
        s.set_tag_bolts(&HashMap::from([(tag, moved)]));
        s.step(0.01, 0.01, None);
        assert!(s.chains.is_empty());
        s.set_tag_bolts(&HashMap::new());
        s.step(0.01, 0.02, None);
        assert_eq!(s.counts().0, 0);
        assert_eq!(s.chains.len(), 1);
        let at = spawn_pos(s.chains[0].at);
        assert!((at - Vec3::new(0.0, 105.0, 0.0)).length() < 1e-4, "{at:?}");
    }

    /// 0x493f40 poses the bolt before the spawner runs.
    #[test]
    fn a_delayed_decal_on_a_tag_lands_where_the_tag_is_when_due() {
        let mut decal = simple_emitter();
        decal.kind = Kind::Decal;
        decal.delay = R1::fixed(100.0);
        let mut s = sys_with_files(&[("fx/late.efx", vec![decal.clone()])]);
        let tag = TagBolt {
            entity: 70,
            slot: 1,
        };
        let play = TagPose {
            origin: Vec3::new(10.0, 0.0, 0.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/late.efx", On::Tag(tag, play)),
            0.0,
        );
        assert!(s.take_marks(0.05).is_empty());
        assert_eq!(s.tag_bolts(), HashSet::from([tag]));
        let due = TagPose {
            origin: Vec3::new(0.0, 100.0, 0.0),
            axis: [Vec3::Y, -Vec3::X, Vec3::Z],
        };
        s.set_tag_bolts(&HashMap::from([(tag, due)]));
        let m = s.take_marks(0.11);
        assert_eq!(m.len(), 1);
        assert!(
            (m[0].origin - due.origin).length() < 1e-4,
            "{:?}",
            m[0].origin
        );
        assert!((m[0].dir - Vec3::Y).length() < 1e-4, "{:?}", m[0].dir);

        let mut s = sys_with_files(&[("fx/late.efx", vec![decal])]);
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/late.efx", On::Tag(tag, play)),
            0.0,
        );
        s.set_tag_bolts(&HashMap::new());
        assert!(s.take_marks(0.2).is_empty());
    }

    /// `PlayEffect` 0x4939e5.
    #[test]
    fn cullrange_on_a_tag_measures_from_the_origin_handed_in() {
        let mut e = still_particle();
        e.cullrange = 100.0;
        let tag = TagBolt {
            entity: 70,
            slot: 1,
        };
        let pose = TagPose {
            origin: Vec3::new(0.0, 0.0, 60.0),
            axis: [Vec3::X, Vec3::Y, Vec3::Z],
        };
        let fs = Pk3Fs::empty();
        let mut s = sys_with_files(&[("fx/tag.efx", vec![e])]);
        // The tag is 90 from the view, the entity's origin 150.
        s.set_view(Vec3::new(0.0, 0.0, 150.0));
        let play = Play::new("fx/tag.efx", On::Tag(tag, pose));
        let from_entity = Play {
            cull_from: Some(Vec3::ZERO),
            ..play
        };
        s.play(&fs, &from_entity, 0.0);
        assert_eq!(s.counts().0, 0);
        s.play(&fs, &play, 0.0);
        assert_eq!(s.counts().0, 1);
    }

    #[test]
    fn a_relative_element_on_an_unposed_tag_is_not_created() {
        let mut rel = still_particle();
        rel.flags |= attr::RELATIVE;
        let mut s = sys_with_files(&[("fx/flash.efx", vec![rel, still_particle()])]);
        let at = SpawnAt::Point { pos: Vec3::ZERO };
        s.play(
            &Pk3Fs::empty(),
            &Play::new("fx/flash.efx", On::Muzzle(7, at)),
            0.0,
        );
        assert_eq!(s.counts().0, 1);
    }

    #[test]
    fn retail_grenade_runs_its_playfx_and_emitfx() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let at = SpawnAt::Surface {
            pos: Vec3::new(0.0, 0.0, 1.0),
            normal: Vec3::Z,
        };
        let mut alone = FxSystem::new();
        alone.set_view(Vec3::ZERO);
        play_effect(
            &mut alone,
            efx::parse(&fs.read("fx/explosions/grenade2.efx").unwrap()),
            at,
            0.0,
        );
        let mut s = FxSystem::new();
        s.set_view(Vec3::ZERO);
        s.play(&fs, &Play::at("fx/explosions/grenade2.efx", at), 0.0);
        assert!(s.counts().0 > alone.counts().0, "the runner's flash");
        let mut emitted = 0;
        for i in 1..=10 {
            let now = i as f64 * 0.016;
            s.step(0.016, now, None);
            emitted += s.chains.len();
            s.spawn_chained(&fs, now);
        }
        assert!(emitted > 0);
    }

    /// CoDMP.exe 0x5101d0; without the flag `size2` is not read (0x49f360).
    #[test]
    fn a_non_uniform_sprite_takes_size2_up_the_view() {
        let mut e = still_particle();
        e.size2 = Curve {
            start: R1::fixed(122.0),
            end: R1::fixed(2.0),
            ramp: Ramp::LINEAR,
        };
        let extents = |e: &Emitter| {
            let mut s = sys_with_files(&[("fx/flash.efx", vec![e.clone()])]);
            let at = SpawnAt::Point { pos: Vec3::ZERO };
            s.play(&Pk3Fs::empty(), &Play::at("fx/flash.efx", at), 0.0);
            let q = &s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, 0.5)[0];
            let [a, _, c, _] = q.verts.map(Vec3::from);
            ((c.x - a.x).abs() / 2.0, (c.z - a.z).abs() / 2.0)
        };
        // Half-way through its life: size 2 -> 4, size2 122 -> 2.
        let (w, h) = extents(&e);
        assert!((w - 3.0).abs() < 1e-4 && (h - 3.0).abs() < 1e-4, "{w} {h}");
        e.non_uniform_scale = true;
        let (w, h) = extents(&e);
        assert!((w - 3.0).abs() < 1e-4 && (h - 62.0).abs() < 1e-3, "{w} {h}");
    }

    /// `RB_AddQuadStamp` (CoDMP.exe 0x50fe20), CoD4's `FX_GenSpriteVerts` (iw3mp.exe 0x496ef0):
    /// st (0, 0) is the corner up and left.
    #[test]
    fn a_sprite_stands_the_image_upright() {
        for cod4 in [false, true] {
            let mut e = still_particle();
            e.cod4 = cod4;
            let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
            let eye = Vec3::new(0.0, -100.0, 0.0);
            let q = &s.build_quads(eye, Vec3::X, Vec3::Z, 0.0)[0];
            assert!(up_the_image(q).z > 0.0 && q.faces(eye), "cod4 {cod4}");
            assert!(
                q.verts[0][0] < q.verts[1][0],
                "the first column is on the left"
            );
        }
        // An `OrientedParticle` lies across its axis whatever the view, its image read from
        // the side the axis points to (0x5103c0).
        let mut e = still_particle();
        e.kind = Kind::OrientedParticle;
        let s = sys_with(e.clone(), SpawnAt::Point { pos: Vec3::ZERO });
        let q = &s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, 0.0)[0];
        let [a, b, ..] = q.verts.map(Vec3::from);
        assert!(q.verts.iter().all(|v| v[2].abs() < 1e-4), "{:?}", q.verts);
        assert!((b - a).cross(up_the_image(q)).z > 0.0);
        assert!(q.faces(Vec3::Z) && !q.faces(Vec3::NEG_Z));
        // CoD4's lies along its frame's axes 1 and 2 (iw3mp.exe 0x497c10).
        e.cod4 = true;
        e.cod4_frame = Some(efx::Cod4Frame::World);
        let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        let q = &s.build_quads(Vec3::new(0.0, -100.0, 0.0), Vec3::X, Vec3::Z, 0.0)[0];
        let [a, b, ..] = q.verts.map(Vec3::from);
        assert!((b - a).normalize().abs_diff_eq(Vec3::Y, 1e-4), "{a} {b}");
        let up = up_the_image(q).normalize();
        assert!(up.abs_diff_eq(Vec3::Z, 1e-4), "{up}");
        assert!(q.faces(Vec3::X) && !q.faces(Vec3::NEG_X));
    }

    /// CoDMP.exe 0x511350: `size2` round the origin, `size` round the end of `length`, wound to
    /// show its inside.
    #[test]
    fn a_cylinder_is_two_rings_along_the_play() {
        let mut e = still_particle();
        e.kind = Kind::Cylinder;
        e.flags |= attr::DEPTH_HACK;
        (e.size, e.size2, e.length) = (Curve::fixed(5.0), Curve::fixed(20.0), Curve::fixed(100.0));
        let s = sys_with(e, SpawnAt::Point { pos: Vec3::ZERO });
        for (eye, sides) in [(0.0, 32), (5000.0, 8)] {
            let q = s.build_quads(Vec3::new(eye, 0.0, 50.0), Vec3::Y, Vec3::Z, 0.0);
            assert_eq!(q.len(), sides);
            assert!(q.iter().all(|q| q.depth_hack && q.faces(Vec3::Z * 50.0)));
            for (v, uv) in q.iter().flat_map(|q| q.verts.iter().zip(q.uvs)) {
                let p = Vec3::from(*v);
                let (z, r) = if uv[1] == 1.0 {
                    (0.0, 20.0)
                } else {
                    (100.0, 5.0)
                };
                assert!((p.z - z).abs() < 1e-3, "{p}");
                assert!((p.truncate().length() - r).abs() < 1e-3, "{p}");
            }
        }
    }

    /// `intensity` times 0.05, `life` ms, `radius`.
    #[test]
    fn a_camera_shake_element_becomes_a_shake() {
        let mut fs = Pk3Fs::empty();
        fs.overlay(
            "fx/test/shake.efx",
            b"CameraShake\n{\n\tlife 200\n\tbounce 1\n\tradius 2500\n\tintensity 6\n}\n".to_vec(),
        );
        let mut fx = FxSystem::new();
        let pos = Vec3::new(1.0, 2.0, 3.0);
        fx.play(
            &fs,
            &Play::at("fx/test/shake.efx", SpawnAt::Point { pos }),
            0.0,
        );
        assert_eq!(
            fx.take_shakes(),
            [Shake {
                scale: 6.0 * 0.05,
                duration_ms: 200.0,
                radius: 2500.0,
                origin: pos,
            }]
        );
        assert!(fx.particles.is_empty());
        assert!(fx.take_shakes().is_empty());
    }

    #[test]
    fn a_rewind_frees_what_spawned_inside_it() {
        let mut fx = FxSystem::new();
        let effect = || {
            let mut em = simple_emitter();
            em.life = R1::fixed(5000.0);
            Effect { emitters: vec![em] }
        };
        play_effect(&mut fx, effect(), SpawnAt::Point { pos: Vec3::ZERO }, 1.0);
        play_effect(&mut fx, effect(), SpawnAt::Point { pos: Vec3::ZERO }, 2.5);
        fx.rewind(1000.0);
        fx.step(0.0, 3.0, None);
        assert_eq!(fx.particles.len(), 1);
        assert_eq!(fx.particles[0].spawn, 1.0);
    }
}
