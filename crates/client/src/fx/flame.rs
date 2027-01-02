//! United Offensive's flamethrower: the cgame's own chunk system, not an `.efx`
//! (uo cgame 0x30024050 `CG_FireFlameChunks`, 0x30027d10 `CG_AddFlameChunks`;
//! docs/research/coduo-diff.md 19.3, which lists what vcod leaves out).
//!
//! Speeds are units a second and times ms; retail's clock runs 2 ticks a ms and
//! its speeds are per 1000 ticks, half of vcod's. Section numbers below are
//! that doc's.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use vcod_common::clipmap::SURF_NOIMPACT;
use vcod_common::fguard;
use vcod_common::net::msg::{EsField, PsField};

use glam::{Vec2, Vec3};
use vcod_common::collision::{CollisionWorld, MASK_PLAYERSOLID, Trace, sound_material};
use vcod_common::movetrace::{Body, CONTENTS_BODY, MoveWorld, body_trace};

use super::registry::{muzzle_fallback, weapon_at};
use super::sim::{FxQuad, TagPose};
use vcod_common::net::flags::{EF_FIRING, ET_PLAYER};
use vcod_common::net::protocol::{Cod1Wire, ENTITYNUM_WORLD};
use vcod_common::net::snapshot::Snapshot;
use vcod_common::weapon::WeaponDef;
use vcod_common::x87::angle_vectors_msvc;

/// 900 per 1000 ticks.
const START_SPEED: f32 = 1800.0;
/// The friction step (0x30025da0 into 0x30023c30): units per second lost per
/// ms, and the floor a speed that is not 0 is held to.
const FRICTION: f32 = 7.2;
const MIN_SPEED: f32 = 60.0;
/// A stream chunk's friction once its owner's stream has ended or moved on
/// (0x3007c310).
const LOOSE_FRICTION: f32 = 0.35;
/// A stream chunk's `+0xa8`: it sags or climbs by this per 1000 ticks squared,
/// scaled by [`lift`] (0x30025990).
const STREAM_A8: f32 = 60.0;
/// 2332 ticks (19.3.2, "The life").
const LIFE_MS: f32 = 1166.0;
const START_SIZE: f32 = 16.0;
const MAX_SIZE: f32 = 290.0;
/// The pool's chunks (0x300255d8; coduo-diff.md 19.3.6, "The leak").
const MAX_CHUNKS: usize = 0x2000;
const FRAMES: f32 = 43.0;
static FIRES: LazyLock<[Arc<str>; FRAMES as usize]> =
    LazyLock::new(|| std::array::from_fn(|i| format!("flamethrowerFire{}", i + 2).into()));
static SMOKES: LazyLock<[Arc<str>; 6]> =
    LazyLock::new(|| std::array::from_fn(|i| format!("flameSmoke{}", i + 1).into()));
/// A frame draws this many sprites nearer the eye than their size, and no more
/// (`jg` at 0x30026da3).
const NEAR_SPRITES: u32 = 51;
/// Per chunk, before the view scale: `16 / 900` of 1000 ticks.
const SPACING_MS: f32 = 8.888_889;
/// A remote body's stream lives on this long without a frame of firing.
const REMOTE_GRACE_MS: f32 = 75.0;
/// More chunks due than this in a frame spread this many over the gap
/// (0x3007bd48).
const MAX_DUE: f64 = 180.0;
/// A chunk's move traces this far ahead (350 ticks, 0x30026049), and rebases
/// only this long after its base (20 ticks, 0x3007c128).
const LOOK_AHEAD_MS: f64 = 175.0;
const REBASE_MS: f64 = 10.0;
/// A stream leaves this far ahead of `tag_flash` and above it (0x3007be40).
const NOZZLE_OFFSET: f32 = 4.0;

/// A body streaming flame this frame: where its chunks leave and which way, and
/// whether it is the view's own (first person spaces its chunks wider).
#[derive(Clone, Copy, Debug)]
pub struct Nozzle {
    pub owner: u32,
    pub pos: Vec3,
    /// The owner's eye over his origin: what stands between it and `pos` blocks the nozzle.
    pub eye: Vec3,
    pub dir: Vec3,
    pub own_view: bool,
    /// The view's own body: `cg.snap`'s `ps.velocity`, which tilts its
    /// chunks; zero for another body.
    pub ps_velocity: Vec3,
}

/// The caller plays them on `owner`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlameSound {
    /// A new stream: `flamethrower_start` once.
    Start { owner: u32, pos: Vec3 },
    /// Still firing: keep `flamethrower_fire` (a looping row) going.
    Fire { owner: u32, pos: Vec3 },
    /// Released: stop the loop, `flamethrower_cooldown` once.
    Stop { owner: u32, pos: Vec3 },
}

#[derive(Clone, Copy)]
struct Owner {
    last_emit: f64,
    last_fire: f64,
    pos: Vec3,
    /// Its stream (`centFlameInfo` 0x300ab7e0), and the nozzle's aim on its
    /// last firing frame.
    chain: u32,
    aim: Vec2,
    fired_frame: u64,
    /// Last frame's [`owner_velocity`], per 1000 ticks.
    vel: Vec3,
    /// How long the stream has fired (0x300ab7a8, at most 1000 ms counted), and
    /// the aim's turn rate, degrees a second on its faster axis, at most 200
    /// (0x3007bf44).
    run_ms: f32,
    turn_rate: f32,
}

/// `+0x2c`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Type 0.
    Stream,
    /// Type 3, never drawn or tested (0x300268e0).
    Residue,
    /// Type 2 with `+0x14` -1, tested by the report (0x300268e0).
    ResidueFlame,
    /// A residue's flame with `+0x14` 0: what it struck first was no player
    /// (0x3002655e). Drawn white and never tested.
    SpentFlame,
    /// Type 2 with `+0x14` 0 or 1: a stream chunk's flame, never tested.
    Trail,
    /// Type 5, `flameSmoke{n}`.
    Smoke(u8),
}

#[derive(Clone, Copy)]
struct Chunk {
    /// The entity `fdc` names.
    owner: u32,
    kind: Kind,
    /// The drawn origin `+0xd8`, [`place`]d off the base `+0x70` at its time
    /// `+0x80`.
    pos: Vec3,
    base: Vec3,
    base_at: f64,
    /// How far the look-ahead has traced, and when the chunk gets there
    /// (`+0xc0`, `+0xd0`).
    seen: Vec3,
    seen_at: f64,
    dir: Vec3,
    speed: f32,
    size: f32,
    size_max: f32,
    /// `+0x60`: a stream chunk's cap is 140 less it (0x30024b12..0x30024bd2).
    size_rand: f32,
    born: f64,
    life: f32,
    roll: f32,
    moved: f64,
    /// The owner is the view's own player.
    own: bool,
    /// A stream chunk's or a residue's next trail step and its share of the
    /// life to the one after (`+0x130`, `+0x138`).
    trail: Option<(f64, f64)>,
    /// It has bounced (`+0x124`). Only a first bounce leaves a residue or
    /// spends a residue's flame; a flame inherits its residue's.
    struck: bool,
    /// `+0xa8`: lowers the chunk by `a8 * dt * age` in units of 1000 ticks, so
    /// a negative one climbs (0x30025990).
    a8: f32,
    /// `+0xbc`: 1 on a stream chunk, 0.08 on a residue, 0 on its flame, 0.5
    /// once any has bounced (0x30025da0).
    friction: f32,
    /// A stream chunk's stream and the nozzle's aim and place as it left
    /// (`+0x128`, `+0x100`, `+0x10c`), for [`chain_brake`].
    chain: Option<(u32, Vec2, Vec3)>,
    /// This frame's chain draw draws it, so the report may test it
    /// (0x300272b0).
    drawn: bool,
    /// `+0x118`: the face its look-ahead last struck, zero until one; copies
    /// keep it.
    normal: Vec3,
}

impl Chunk {
    /// The pass entity of its move's trace (`+0x34`, 0x300260d6): its
    /// owner, but none for a residue's flame (0x3fe, 0x300281a1), which so
    /// strikes its owner's body and the local player.
    fn pass(&self) -> u32 {
        match self.kind {
            Kind::ResidueFlame | Kind::SpentFlame => ENTITYNUM_WORLD,
            _ => self.owner,
        }
    }
}

/// Dead once the clock is before its birth or past its death (0x30027e14): it
/// then neither trails nor moves, and the chain draw drops it.
fn alive(c: &Chunk, now: f64) -> bool {
    c.born <= now && now - c.born <= f64::from(c.life)
}

/// The bounce: the velocity clipped against the face with an overbounce of 1.1
/// (0x30008390), a slide rather than a mirror.
fn clip_velocity(v: Vec3, normal: Vec3) -> Vec3 {
    let d = v.dot(normal);
    v - normal * if d < 0.0 { d * 1.1 } else { d / 1.1 }
}

/// The friction step (0x30023c30), `dt_ms` long: `friction` is `+0xbc`, `brake`
/// the chain's share.
fn brake(speed: f32, friction: f32, brake: f32, dt_ms: f32) -> f32 {
    if speed <= 2.0 || friction == 0.0 {
        return speed;
    }
    let slowed = speed - FRICTION * friction * brake * dt_ms;
    if slowed != 0.0 && slowed < MIN_SPEED {
        MIN_SPEED
    } else {
        slowed
    }
}

/// Q3's `vectoangles`: pitch and yaw in degrees.
fn aim_of(dir: Vec3) -> Vec2 {
    let pitch = -dir.z.atan2(dir.x.hypot(dir.y)).to_degrees();
    Vec2::new(pitch, dir.y.atan2(dir.x).to_degrees())
}

/// Degrees in `-180..180`.
fn wrap180(a: f32) -> f32 {
    (a + 180.0).rem_euclid(360.0) - 180.0
}

/// Q3's `AngleVectors` forward.
fn dir_of(aim: Vec2) -> Vec3 {
    let (sp, cp) = aim.x.to_radians().sin_cos();
    let (sy, cy) = aim.y.to_radians().sin_cos();
    Vec3::new(cp * cy, cp * sy, -sp)
}

/// The owner's velocity share in a new chunk's direction, per 1000 ticks
/// (0x30024289..0x3002439d; 19.3.2, "The owner's velocity share").
fn owner_velocity(n: &Nozzle, last: Option<(Vec3, f64)>, now: f64) -> Vec3 {
    if n.own_view && n.ps_velocity.length() > 1.0 {
        return n.ps_velocity * 0.75 * 0.5;
    }
    match last {
        Some((pos, at)) => {
            let ticks = ((now - at) * 2.0).max(20.0) as f32;
            (n.pos - pos) * (1000.0 / ticks) * 0.5
        }
        None => Vec3::ZERO,
    }
}

/// A stream chunk's share of the friction, 0..1, while its stream fires on:
/// more the further the aim or the nozzle has moved since it left (19.3.2, "Its
/// friction").
fn chain_brake(fired: (Vec2, Vec3), now: (Vec2, Vec3)) -> f32 {
    let turn = now.0 - fired.0;
    let m = Vec2::new(wrap180(turn.x), wrap180(turn.y))
        .length()
        .max(0.05 * now.1.distance(fired.1));
    let f = if m >= 30.5 {
        0.0
    } else {
        1.0 - (f64::from(m) + 6.8) * 0.026_809_651_337_438_734
    };
    (1.0 - f) as f32
}

/// 0x30025990's `+0xa8` for a stream chunk (19.3.2, "Its fall and climb"): a
/// fast one sags, a slow, large one climbs.
fn lift(c: &Chunk) -> f32 {
    if c.kind != Kind::Stream {
        return c.a8;
    }
    let v = c.speed / START_SPEED;
    let p = fguard::clamp(
        0.35 * (1.0 - c.size * 0.003_448_276) + 0.65 * v * v,
        0.0,
        1.0,
    );
    c.a8 * (1.0 - 1.5 * (1.0 - p))
}

/// 0x3004d200, `t` in 1000-tick turns.
fn wave(a: f32, b: f32, ticks: f64) -> f32 {
    let t = (ticks / 1000.0) as f32 * std::f32::consts::TAU;
    (a * t).sin() * (b * t).cos()
}

/// 0x300851c4, 0x300851d0.
const CHUNK_BOX: Vec3 = Vec3::splat(2.0);

/// What a chunk's move clips (uo cgame 0x30025cd0): the world and the solid
/// entities but [`Chunk::pass`], mask [`MASK_PLAYERSOLID`], then, unless that
/// is `cg.snap`'s own player, that player's capsule.
pub struct ChunkWorld<'a> {
    pub world: &'a CollisionWorld,
    /// The snapshot's solid entities but the local player
    /// (`play::predict::solid_bodies`).
    pub bodies: &'a [Body],
    pub local: Option<Victim>,
    /// `sv_maxclients`: a struck entity under it is a client.
    pub max_clients: u32,
}

/// `sv_maxclients` off the serverinfo, [`ChunkWorld::max_clients`]; all
/// 64 slots when it is missing.
pub fn max_clients(serverinfo: &str) -> u32 {
    vcod_common::net::info_value_for_key(serverinfo, "sv_maxclients")
        .and_then(|v| v.parse().ok())
        .unwrap_or(64)
}

impl ChunkWorld<'_> {
    /// Where a blocked nozzle's chunks are laid (0x30024481..0x30024531; 19.3.2, "A blocked
    /// nozzle"). It does not clip the local player.
    fn blocked(&self, n: &Nozzle) -> Option<Vec3> {
        let w = MoveWorld::new(self.world, self.bodies, n.owner);
        let t = w.cg_trace(n.eye, n.pos, -CHUNK_BOX, CHUNK_BOX, MASK_PLAYERSOLID);
        (t.fraction < 1.0 || t.startsolid).then_some(t.endpos)
    }

    /// The trace and the entity it stopped on.
    fn trace(&self, start: Vec3, end: Vec3, pass: u32) -> (Trace, u32) {
        let w = MoveWorld::new(self.world, self.bodies, pass);
        let t = w.cg_trace(start, end, -CHUNK_BOX, CHUNK_BOX, MASK_PLAYERSOLID);
        let hit = (t, w.entity_num(&t));
        let Some(v) = self.local.filter(|v| v.client != pass) else {
            return hit;
        };
        let body = Body {
            entity: v.client,
            origin: v.origin,
            mins: v.mins,
            maxs: v.maxs,
            contents: CONTENTS_BODY,
            capsule: true,
        };
        let own = body_trace(start, end, -CHUNK_BOX, CHUNK_BOX, &body);
        if own.allsolid || own.fraction < t.fraction {
            (own, v.client)
        } else {
            hit
        }
    }
}

/// A stream chunk's first trail share `+0x138` (0x30024db8): smaller the longer
/// the stream has run and the faster the aim turns.
fn trail_share(own: bool, run_ms: f32, turn_rate: f32) -> f64 {
    let (k, cap, floor) = if own {
        (0.25, 400.0, 0.06)
    } else {
        (0.125, 100.0, 0.04)
    };
    let held = 0.75 + 0.25 * (1.0 - f64::from(run_ms.min(1000.0)) * 0.001);
    let turning = (k * f64::from(turn_rate.min(cap))).min(20.0);
    fguard::clamp64(0.35 / held.max(turning), floor, 100.0)
}

/// The streams fired this frame or the last, by owner: the stream, the nozzle's
/// aim and its place (0x30025e1e..0x30025e3f).
type Streams = HashMap<u32, (u32, Vec2, Vec3)>;

/// Where a chunk is at `t`, off its base (0x30025990). Its present speed stands
/// for the whole span, so a brake since the base moves it all.
fn place(c: &Chunk, t: f64) -> Vec3 {
    let dt = (t - c.base_at) as f32;
    let age = (t - c.born) as f32 / 500.0;
    c.base + c.dir * c.speed * dt / 1000.0 - Vec3::Z * (lift(c) * dt / 500.0 * age)
}

/// Whether a drawn stream chunk takes in the next older one of its chain
/// (0x30027505..0x3002760a; 19.3.5, "The merge").
fn overlaps(c: &Chunk, n: &Chunk) -> bool {
    let k = if c.own { 0.1 } else { 0.25 };
    let r = f64::from((c.size / 72.5).min(1.0));
    let reach = 2.0 * ((r + 1.0) * 0.5).powf(1.5) * f64::from(c.size) * k;
    reach > f64::from(c.pos.distance(n.pos)) && ((c.born - n.born).abs() as f32) < 25.0
}

/// `c` takes in `n`, the next older chunk of its chain (0x300257e0): the larger
/// one's size, clocks, place and motion, but `c`'s own look-ahead, chain angles
/// and friction.
fn merge(c: &mut Chunk, n: &Chunk) {
    if n.size > c.size {
        (c.size, c.size_max, c.size_rand) = (n.size, n.size_max, n.size_rand);
        (c.moved, c.born, c.life, c.roll) = (n.moved, n.born, n.life, n.roll);
        (c.base, c.base_at, c.pos) = (n.base, n.base_at, n.pos);
        (c.a8, c.dir, c.speed) = (n.a8, n.dir, n.speed);
    }
}

/// Whether a chunk of another body's live stream is alike the last drawn one
/// and in line with it from the eye (0x30027632..0x300277a7; 19.3.5, "The
/// skip").
fn hidden_behind(c: &Chunk, last: &Chunk, now: f64, eye: Vec3) -> bool {
    if (last.size - c.size).abs() >= c.size / 10.0 {
        return false;
    }
    let (to_c, to_eye) = (c.pos - last.pos, eye - last.pos);
    let cos = f64::from(
        to_c.normalize_or_zero()
            .dot(to_eye.normalize_or_zero())
            .abs(),
    );
    let spread = (1.0 - cos) * 0.9 + 0.1;
    let apart = f64::from(to_eye.length() / c.size.min(30.0) * to_c.length());
    let frac = (now - c.born) / f64::from(c.life);
    let fade = (1.0 - frac).powi(3) * f64::from((c.size / 30.0).min(1.0)) * 32.0;
    fade > spread * apart
}

/// The last look-ahead trace of any chunk: its end and its fraction
/// (0x300a85bc, 0x300a85b8).
type LastTrace = Option<(Vec3, f32)>;

/// One chunk's move to `now` (0x30025da0; 19.3.2, 19.3.4): grow, brake, trace
/// ahead, and act on a contact once the clock passes it. Returns the struck
/// normal when the strike may leave a residue.
fn move_chunk(
    c: &mut Chunk,
    now: f64,
    world: Option<&ChunkWorld>,
    streams: &Streams,
    last: &mut LastTrace,
) -> Option<Vec3> {
    let dt_ms = ((now - c.moved) as f32).max(0.0);
    c.moved = now;
    // 0x30023b70: a stream chunk grows slower the faster it goes.
    let slow = match c.kind {
        Kind::Stream => {
            let v = c.speed / START_SPEED;
            2.0 * v * v * v + 0.8
        }
        _ => 1.0,
    };
    if c.size < c.size_max {
        c.size = (c.size + c.size_max / c.life / slow * dt_ms).min(c.size_max);
    }
    c.size = c.size.min(MAX_SIZE);
    if c.speed > 2.0 && c.friction != 0.0 {
        let share = match (c.chain, streams.get(&c.owner)) {
            (Some((chain, aim, at)), Some(&(now_chain, now_aim, now_at))) if now_chain == chain => {
                chain_brake((aim, at), (now_aim, now_at))
            }
            _ if c.kind == Kind::Stream => LOOSE_FRICTION,
            _ => 1.0,
        };
        c.speed = brake(c.speed, c.friction, share, dt_ms);
        // 0x30023c30 sets a stream chunk's cap by its speed.
        if c.kind == Kind::Stream {
            c.size_max = ((1.0 - c.speed / START_SPEED) + 140.0 - c.size_rand).min(MAX_SIZE);
        }
    }
    if (c.speed <= 2.0 && c.a8 == 0.0) || now - c.base_at <= REBASE_MS {
        c.pos = place(c, now);
        return None;
    }
    let rebase = |c: &mut Chunk| {
        c.base = place(c, now);
        c.base_at = now;
        c.pos = c.base;
    };
    if now <= c.seen_at || matches!(c.kind, Kind::Smoke(_)) {
        rebase(c);
        return None;
    }
    let ahead = now + LOOK_AHEAD_MS;
    let end = place(c, ahead);
    let traced = match (*last, world) {
        (Some((at, frac)), _) if frac == 1.0 && at.distance(end) < CHUNK_BOX.x => {
            c.seen = at;
            c.seen_at = ahead;
            None
        }
        (_, Some(w)) => {
            let (mut tr, entity) = w.trace(c.seen, end, c.pass());
            if tr.startsolid {
                tr.fraction = 0.0;
                tr.endpos = c.seen;
            }
            *last = Some((tr.endpos, tr.fraction));
            c.seen_at += f64::from(tr.fraction) * (ahead - c.seen_at);
            c.seen = tr.endpos;
            Some((tr, entity, w.max_clients))
        }
        (_, None) => {
            *last = Some((end, 1.0));
            c.seen = end;
            c.seen_at = ahead;
            None
        }
    };
    if now < c.seen_at {
        rebase(c);
        return None;
    }
    let Some((tr, entity, max_clients)) = traced else {
        c.pos = place(c, now);
        return None;
    };
    // Any face struck, a `SURF_NOIMPACT` one too.
    if tr.fraction < 1.0 && tr.normal != Vec3::ZERO {
        c.normal = tr.normal;
    }
    if tr.startsolid {
        c.dir = Vec3::ZERO;
        c.speed = 0.0;
    } else if tr.surface_flags & SURF_NOIMPACT == 0 {
        let v = clip_velocity(c.dir * c.speed, tr.normal);
        c.dir = v.normalize_or_zero();
        c.speed = v.length() * 0.25;
        c.friction = 0.5;
        (c.base, c.seen, c.base_at, c.seen_at) = (tr.endpos, tr.endpos, now, now);
        c.pos = tr.endpos;
        if !std::mem::replace(&mut c.struck, true)
            && entity >= max_clients
            && !NO_RESIDUE_SURFACES.contains(&sound_material(tr.surface_flags))
        {
            match c.kind {
                Kind::Stream => return Some(tr.normal),
                Kind::ResidueFlame => c.kind = Kind::SpentFlame,
                _ => {}
            }
        }
        return None;
    }
    c.pos = place(c, now);
    None
}

/// A residue lives this times 1 on a floor up to 1.5 on a wall, plus up to this
/// more at random (2000 ticks, 0x3007bd28).
const RESIDUE_LIFE_MS: f32 = 1000.0;
/// A residue sheds a flame this often on average, half to one and a half of it
/// apart (0x3007c2f0, 0x3007bde8).
const RESIDUE_STEP_MS: f32 = 75.0;
/// A chunk larger than this leaves a residue of this size (0x3007c308), which
/// grows to twice it, at most [`MAX_SIZE`] (0x30027c0a..0x30027c3a).
const RESIDUE_MAX_SIZE: f32 = 145.0;
/// One owner leaves no residue within this of its last, and none within
/// [`RESIDUE_NEAR`] of its last inside [`RESIDUE_NEAR_MS`] (0x3007c0f8,
/// 0x3007bdd0).
const RESIDUE_EVERY_MS: f32 = 100.0;
const RESIDUE_NEAR: f32 = 32.0;
const RESIDUE_NEAR_MS: f32 = 3000.0;
/// 400 + 2400 ticks (0x3007c3b8, 0x3007c3b0), started up to
/// [`RESIDUE_FLAME_LAG_MS`] into it (0x3007c3a8).
const RESIDUE_FLAME_LIFE_MS: f32 = 1400.0;
const RESIDUE_FLAME_LAG_MS: f32 = 300.0;
/// A residue's `+0xa8` (0x30027ad0's third argument).
const RESIDUE_SINK: f32 = -0.2;
/// While more than this is left of a residue's life, each flame it sheds tests
/// its face: a box this deep into it that meets nothing kills it (0x3007c3d0,
/// 0x3007be40; 0x300281c6..0x300282b2; 19.3, "Residue").
const RESIDUE_FACE_MS: f64 = 650.0;
const RESIDUE_FACE_DEPTH: f32 = 4.0;
/// Ice, snow and water, by the struck `surfaceFlags`.
const NO_RESIDUE_SURFACES: [i32; 3] = [12, 19, 20];

/// The report's check runs at most this often per client (uo cgame 0x30027d10).
const CHECK_MS: f32 = 50.0;
/// Per client (0x300291c0).
const FDC_MS: f32 = 2000.0;
/// A chunk's reach is its size times this, halved for the victim's own flame,
/// never under [`MIN_REACH`] (0x300265c0).
const REACH: f32 = 0.4;
const MIN_REACH: f32 = 14.0;
/// Chunks this far through their life are not tested (0x300268e0), nor the
/// victim's own before [`OWN_MIN_FRAC`] (0x3007c098).
const MAX_FRAC: f32 = 0.9;
const OWN_MIN_FRAC: f32 = 0.4;

/// The flame test's `CG_Trace` (uo cgame 0x30035310, mask 0x2802031, no
/// pass entity): the world, then every solid entity of the snapshot. It
/// returns the fraction and the entity it stopped on.
pub type ShotTrace<'a> = &'a dyn Fn(Vec3, Vec3) -> (f32, u32);

/// The player a flame report tests: the snapshot playerstate's
/// `clientNum`, origin and box.
#[derive(Clone, Copy, Debug)]
pub struct Victim {
    pub client: u32,
    pub origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
}

/// A frame's flame report: the in-flame flag the next cmds carry as
/// `wbuttons` 0x1, and the owner to name in an `fdc` command.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlameReport {
    pub in_flame: bool,
    pub fdc: Option<u32>,
}

/// One client slot's report clocks (`centFlameInfo`'s 0x300ab7bc and
/// 0x300ab7f8 rows).
#[derive(Clone, Copy)]
struct ReportClock {
    next_check: f64,
    last_fdc: f64,
}

pub struct FlameSystem {
    owners: HashMap<u32, Owner>,
    /// In retail's allocation order, the newest last.
    chunks: Vec<Chunk>,
    /// Each owner's last residue, when and where (`centFlameInfo` rows
    /// 0x300ab7f0, 0x300ab7e4).
    last_residue: HashMap<u32, (f64, Vec3)>,
    rng: u32,
    report_clocks: HashMap<u32, ReportClock>,
    in_flame: bool,
    /// The last chunk tested and when: a nearby chunk in the same frame is
    /// skipped (0x300a8710, 0x300d9760).
    last_test: Option<(f64, Vec3)>,
    /// Frames stepped, and streams started (each owner's `centFlameInfo`
    /// 0x300ab750 and 0x300ab7e0 count against these).
    frame: u64,
    chains: u32,
    last_trace: LastTrace,
}

impl Default for FlameSystem {
    fn default() -> Self {
        FlameSystem {
            owners: HashMap::new(),
            chunks: Vec::new(),
            last_residue: HashMap::new(),
            rng: 0x1234_5678,
            report_clocks: HashMap::new(),
            in_flame: false,
            last_test: None,
            frame: 0,
            chains: 0,
            last_trace: None,
        }
    }
}

impl FlameSystem {
    fn rand(&mut self) -> f32 {
        // xorshift32
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// [`Streams`]: each owner that fired this frame or the last.
    fn streams(&self) -> Streams {
        self.owners
            .iter()
            .filter(|(_, o)| o.fired_frame + 1 >= self.frame)
            .map(|(&owner, o)| (owner, (o.chain, o.aim, o.pos)))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty() && self.owners.is_empty()
    }

    /// Emits from this frame's `nozzles`, moves every chunk `dt_ms` on to
    /// `now` (ms), and reports the sound transitions. `eye` scales a remote
    /// body's spacing with its distance.
    pub fn step(
        &mut self,
        now: f64,
        dt_ms: f32,
        nozzles: &[Nozzle],
        eye: Vec3,
        world: Option<&ChunkWorld>,
    ) -> Vec<FlameSound> {
        let mut sounds = Vec::new();
        self.frame += 1;
        for n in nozzles {
            let started = match self.owners.get(&n.owner) {
                Some(o) => (now - o.last_fire) as f32 > dt_ms.max(1.0) + REMOTE_GRACE_MS,
                None => true,
            };
            // Last frame's nozzle, aim and velocity share, and the last
            // chunk's birth, which each chunk of this frame lerps from.
            let last = self
                .owners
                .get(&n.owner)
                .filter(|_| !started)
                .map(|o| (o.pos, o.aim, o.vel, o.last_emit, o.last_fire));
            let vel = owner_velocity(n, last.map(|l| (l.0, l.4)), now);
            if started {
                sounds.push(FlameSound::Start {
                    owner: n.owner,
                    pos: n.pos,
                });
                self.chains += 1;
                self.owners.insert(
                    n.owner,
                    Owner {
                        last_emit: now,
                        last_fire: now,
                        pos: n.pos,
                        chain: self.chains,
                        aim: aim_of(n.dir),
                        fired_frame: self.frame,
                        vel,
                        run_ms: -dt_ms,
                        turn_rate: 0.0,
                    },
                );
            }
            if let Some(o) = self.owners.get_mut(&n.owner) {
                let aim = aim_of(n.dir);
                let turned = aim - o.aim;
                let turn = wrap180(turned.x).abs().max(wrap180(turned.y).abs());
                o.turn_rate = (turn / (dt_ms.max(0.1) / 1000.0)).min(200.0);
                o.run_ms = (o.run_ms + dt_ms).min(1000.0);
                o.aim = aim;
                o.pos = n.pos;
                o.vel = vel;
                o.fired_frame = self.frame;
            }
            sounds.push(FlameSound::Fire {
                owner: n.owner,
                pos: n.pos,
            });
            let k = if n.own_view { 0.75 } else { 0.35 };
            let far = if n.own_view {
                1.0
            } else {
                (fguard::clamp(n.pos.distance(eye), 2048.0, 6000.0)) / 2048.0
            };
            let mut spacing = f64::from((k * SPACING_MS * far).max(1.0));
            // A new stream's frame lays only its type 1 head, never drawn or tested,
            // whose birth the next frame's chunks space from (0x30024538).
            let last_emit = self.owners[&n.owner].last_emit;
            if (now - last_emit) / spacing > MAX_DUE {
                spacing = (now - last_emit) / MAX_DUE;
            }
            let mut t = match started {
                true => f64::INFINITY,
                false => last_emit + spacing,
            };
            let aim = aim_of(n.dir);
            let blocked = world.and_then(|w| w.blocked(n));
            let nozzle = blocked.unwrap_or(n.pos);
            while t <= now {
                // Nozzle, velocity share and forward lerp from last frame's; the chain
                // angles lerp plainly, with no wrap (0x30024810, 0x300248e4).
                let (pos, at, fwd, v) = match last {
                    Some((pos0, aim0, vel0, born0, _)) if now > born0 => {
                        let f = fguard::clamp64((now - t) / (now - born0), 0.0, 1.0) as f32;
                        let fwd = dir_of(aim0).lerp(dir_of(aim), 1.0 - f);
                        (
                            pos0.lerp(nozzle, 1.0 - f),
                            aim0.lerp(aim, 1.0 - f),
                            fwd.normalize_or(dir_of(aim)),
                            vel0.lerp(vel, 1.0 - f),
                        )
                    }
                    _ => (nozzle, aim, dir_of(aim), vel),
                };
                let at_t = Nozzle { pos, ..*n };
                self.emit(&at_t, at, fwd, v, t, blocked.is_some());
                t += spacing;
            }
            if let Some(o) = self.owners.get_mut(&n.owner) {
                if !started {
                    o.last_emit = t - spacing;
                }
                o.last_fire = now;
            }
        }
        let streams = self.streams();
        // Released: no nozzle this frame and past the grace.
        let firing: Vec<u32> = nozzles.iter().map(|n| n.owner).collect();
        self.owners.retain(|&owner, o| {
            let keep = firing.contains(&owner) || (now - o.last_fire) as f32 <= REMOTE_GRACE_MS;
            if !keep {
                sounds.push(FlameSound::Stop { owner, pos: o.pos });
            }
            keep
        });

        // The move pass (0x300ab728 down `+0x0`, 0x30027db5..0x300290c9) goes newest first, so the
        // last trace passes from newer chunks to older; a birth goes in front, unvisited this frame.
        for i in (0..self.chunks.len()).rev() {
            let mut c = self.chunks[i];
            if !alive(&c, now) {
                continue;
            }
            let mut born = Vec::new();
            match c.kind {
                Kind::Residue => self.shed_residue_flames(&mut c, now, world, &streams),
                _ => self.trail(&mut c, now, eye, world, &streams, &mut born),
            }
            let struck = move_chunk(&mut c, now, world, &streams, &mut self.last_trace);
            self.chunks[i] = c;
            for b in born {
                self.lay(b);
            }
            // Its residue is laid inside its move (0x3002646b).
            if let Some(normal) = struck
                && let Some(r) = self.leave_residue(&c, normal, now)
            {
                self.lay(r);
            }
        }
        self.draw_chains(now, eye);
        sounds
    }

    /// A stream chunk's trail steps due by `now`, run before its own move
    /// (0x30027f22; 19.3.3). Each sheds a trail flame and may shed a smoke puff
    /// into `born`.
    fn trail(
        &mut self,
        c: &mut Chunk,
        now: f64,
        eye: Vec3,
        world: Option<&ChunkWorld>,
        streams: &Streams,
        born: &mut Vec<Chunk>,
    ) {
        let Some((mut next, mut share)) = c.trail else {
            return;
        };
        let span = f64::from(c.life);
        while share != 0.0 && next < now {
            let frac = ((next - c.born) / span) as f32;
            // A type 2 copy moved to the step (0x30027f8a..0x3002800c).
            let mut flame = Chunk {
                kind: Kind::Trail,
                trail: None,
                ..*c
            };
            move_chunk(&mut flame, next, world, streams, &mut self.last_trace);
            flame.chain = None;
            // It is older than its parent by a share of the life left
            // (0x30028026..0x300288a8); the clamp draws anew per test.
            let lag_share = |r: f32| ((2.0 * r - 1.0) * 0.15 + 1.5 * (1.0 - frac).powi(3)) * 0.3;
            let lag_share = if lag_share(self.rand()) < 0.0 {
                0.0
            } else if lag_share(self.rand()) > 0.8 {
                0.8
            } else {
                lag_share(self.rand())
            };
            let lag = (c.born + span - next) * f64::from(lag_share);
            if c.own {
                flame.born -= (f64::from(frac).sqrt() + 1.0) * lag;
            } else {
                flame.born -= lag;
                flame.life -= lag as f32;
            }
            // 0x30028911..0x30028be7: it climbs, its cap opens, it brakes
            // at 0.15 and slows.
            flame.a8 = -2.25
                * (c.a8 / STREAM_A8)
                * (3.0 * self.rand() + 16.0 * (flame.size / MAX_SIZE).powi(2) + 10.0 * frac);
            // A draw times 0 (0x30028a4b).
            self.rand();
            flame.size_rand = fguard::clamp(
                (0.25 * flame.size_rand + 105.0) * 0.75 * (0.5 * (1.0 - frac).powi(5) + 0.2),
                0.0,
                MAX_SIZE,
            );
            if streams.contains_key(&c.owner) {
                flame.size += (1.0 - (1.0 - frac).powi(4)) * 20.0;
            }
            flame.size_max = 140.0 - flame.size_rand;
            flame.friction = 0.15;
            flame.roll += (self.rand() * 15.0).floor();
            flame.speed *= if c.own { frac * 0.2 + 0.1 } else { 0.25 };
            // The flame's pool call precedes its smoke's (0x30027f8a,
            // 0x30028cca).
            let at = born.len();
            if 0.02 < frac && frac < 0.8 {
                self.smoke(c, &flame, frac, next, born);
            }
            move_chunk(&mut flame, now, world, streams, &mut self.last_trace);
            born.insert(at, flame);
            share *= f64::from(2.0 * frac + 1.0);
            let mut step = span * share;
            let dist = eye.distance(c.pos).max(2.0);
            if !c.own && dist < c.size * 4.0 {
                step *= f64::from(c.size * 4.0 / dist);
            }
            next += step / 2.0 + f64::from(self.rand()) * step;
        }
        c.trail = Some((next, share));
    }

    /// A birth goes in front of the pool (0x30025600), the newest parent's
    /// first, so the oldest's end up newest.
    fn lay(&mut self, c: Chunk) {
        if self.chunks.len() >= MAX_CHUNKS {
            return;
        }
        self.chunks.push(c);
    }

    /// A trail step's smoke (0x30028c32; 19.3.3), by chance the more the faster
    /// the stream chunk; a type 2 parent sheds none (0x30028bfb). It is not
    /// moved again until the next frame.
    fn smoke(&mut self, c: &Chunk, flame: &Chunk, frac: f32, at: f64, born: &mut Vec<Chunk>) {
        let v = c.speed / START_SPEED;
        let own = if c.own { 1.0 } else { 0.5 };
        if v * v * own * 0.5 <= self.rand() {
            return;
        }
        let shade = (self.rand() * 6.0) as u8 + 1;
        let size_max = (flame.size * 3.5 + 20.0).min(MAX_SIZE);
        let roll = (2.0 * self.rand() - 1.0) * 25.0 + 180.0;
        let life = (1600.0 + self.rand() * 2600.0) / 2.0;
        let pos = flame.pos + Vec3::Z * (c.size * 0.19 + 6.0);
        born.push(Chunk {
            kind: Kind::Smoke(shade.min(6)),
            pos,
            // The rise goes on the base's z alone (0x30028e1d, 0x30028e23).
            base: flame.base.with_z(pos.z),
            size: size_max / 20.0,
            size_max,
            born: at,
            life,
            roll,
            moved: at,
            a8: fguard::clamp((frac * 1.85 + 0.55) * flame.a8, -15.0, -2.0),
            ..*flame
        });
    }

    /// The residue a stream chunk's first bounce leaves (0x30027ad0; 19.3,
    /// "Residue"): a whole copy of the chunk as type 3 at the contact, still but
    /// climbing, its life by the face's slope (0x3002647d..0x30026558).
    fn leave_residue(&mut self, c: &Chunk, normal: Vec3, now: f64) -> Option<Chunk> {
        if let Some(&(t, at)) = self.last_residue.get(&c.owner)
            && (((now - t) as f32) <= RESIDUE_EVERY_MS
                || (t <= now
                    && (now - t) as f32 <= RESIDUE_NEAR_MS
                    && at.distance(c.pos) <= RESIDUE_NEAR))
        {
            return None;
        }
        self.last_residue.insert(c.owner, (now, c.pos));
        let life =
            RESIDUE_LIFE_MS * (1.0 + (1.0 - normal.z.abs()) * 0.5) + self.rand() * RESIDUE_LIFE_MS;
        let next_emit = now + f64::from(self.rand() * RESIDUE_STEP_MS);
        let size = c.size.min(RESIDUE_MAX_SIZE);
        Some(Chunk {
            kind: Kind::Residue,
            speed: 0.0,
            size,
            size_max: (size * 2.0).min(MAX_SIZE),
            born: now,
            life,
            trail: Some((next_emit, f64::from(RESIDUE_STEP_MS / life))),
            struck: false,
            a8: RESIDUE_SINK,
            // `+0xbc` 0.08 (0x30027c1e), never used at speed 0.
            friction: 0.08,
            chain: None,
            drawn: false,
            normal,
            ..*c
        })
    }

    /// Residue `r`'s flames due by `now` (0x30027d10; 19.3, "Residue flames in motion").
    /// Each step moves the residue's copy to the step before it becomes the flame, which
    /// keeps where that look-ahead got to, and then moves the flame to the clock.
    fn shed_residue_flames(
        &mut self,
        r: &mut Chunk,
        now: f64,
        world: Option<&ChunkWorld>,
        streams: &Streams,
    ) {
        let Some((mut next, share)) = r.trail else {
            return;
        };
        while next < now {
            // The step and the life spent, off the death before this
            // step's face test (0x30027f78, 0x30027f99..0x30027fb8).
            let step = f64::from(r.life) * share;
            let frac = ((next - r.born) / f64::from(r.life)) as f32;
            let mut flame = Chunk { trail: None, ..*r };
            move_chunk(&mut flame, next, world, streams, &mut self.last_trace);
            if let Some(w) = world
                && r.born + f64::from(r.life) - now > RESIDUE_FACE_MS
            {
                let start = place(r, next + RESIDUE_FACE_MS);
                let (tr, _) = w.trace(start, start - r.normal * RESIDUE_FACE_DEPTH, r.owner);
                if !tr.startsolid && tr.fraction == 1.0 {
                    r.life = (now - r.born) as f32;
                }
            }
            // A wall's residue redraws its `+0xa8` each step (|z| of
            // the normal under 0.2, 0x3007c3c0).
            if r.normal.z.abs() < 0.2 {
                r.a8 = -0.3 - 2.0 * self.rand();
            }
            let lag = self.rand() * RESIDUE_FLAME_LAG_MS;
            let size_max =
                (fguard::clamp(r.size * 1.5, 60.0, 120.0) + self.rand() * 25.0).min(MAX_SIZE);
            // A random share of `right` off the face's angles (0x3004a000, 0x3004a200)
            // plus, off a wall, 0.25..0.7 of the normal. A floor's `right` is -y.
            let n = r.normal;
            let yaw = if n.x == 0.0 && n.y == 0.0 {
                0.0
            } else {
                n.y.atan2(n.x)
            };
            let right = Vec3::new(yaw.sin(), -yaw.cos(), 0.0);
            let mut dir = Vec3::from_array(
                [right.x, right.y, right.z].map(|a| (2.0 * self.rand() - 1.0) * a),
            );
            let wall = 1.0 - n.z.abs();
            dir +=
                Vec3::from_array([n.x, n.y, n.z].map(|a| wall * (self.rand() * 0.45 + 0.25) * a));
            // Units per 1000 ticks (500 ms): `(1 - frac) * rand * |+0xa8|
            // + 2`.
            let speed = ((1.0 - frac) * self.rand() * r.a8.abs() + 2.0) * 2.0;
            let roll = self.rand() * 360.0;
            // It keeps the step move's look-ahead, normal and growth clock (0x30028191);
            // the owner stays for the report and the sprite's pull.
            let mut flame = Chunk {
                kind: Kind::ResidueFlame,
                // Based at the residue's last place, at the step
                // (0x300287d1..0x30028816).
                pos: r.pos,
                base: r.pos,
                base_at: next,
                dir: dir.normalize_or_zero(),
                speed,
                size: size_max * 0.5,
                size_max,
                born: next - f64::from(lag),
                life: RESIDUE_FLAME_LIFE_MS,
                roll,
                // The parent's less 20, less 5 times `1 - normal z`.
                a8: (r.a8 - 20.0) - (1.0 - n.z) * 5.0,
                friction: 0.0,
                ..flame
            };
            move_chunk(&mut flame, now, world, streams, &mut self.last_trace);
            self.lay(flame);
            next += step / 2.0 + f64::from(self.rand()) * step;
        }
        r.trail = Some((next, share));
    }

    /// Marks what the chain draw draws (0x300272b0; 19.3.5): a stream's chunks
    /// link newest to oldest and a dead one ends its chain. Every other chunk
    /// is a chain of its own.
    fn draw_chains(&mut self, now: f64, eye: Vec3) {
        let mut chains: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, c) in self.chunks.iter_mut().enumerate() {
            match c.chain {
                Some((id, ..)) if c.kind == Kind::Stream => chains.entry(id).or_default().push(i),
                _ => c.drawn = c.kind != Kind::Residue && now > c.born,
            }
        }
        let alive = |c: &Chunk| alive(c, now);
        let mut gone = vec![false; self.chunks.len()];
        for (id, links) in chains {
            let mut links: Vec<usize> = links.into_iter().rev().collect();
            if let Some(cut) = links.iter().position(|&i| !alive(&self.chunks[i])) {
                for &i in &links[cut..] {
                    gone[i] = true;
                }
                links.truncate(cut);
            }
            let Some(&newest) = links.first() else {
                continue;
            };
            let head = self.chunks[newest];
            let live = self
                .owners
                .get(&head.owner)
                .is_some_and(|o| o.chain == id && o.fired_frame == self.frame);
            let t0 = if live { head.born } else { now };
            let mut last: Option<Chunk> = None;
            let mut k = 0;
            while let Some(&i) = links.get(k) {
                k += 1;
                let mut c = self.chunks[i];
                c.drawn = false;
                if t0 - c.born > 0.0 {
                    while let Some(&j) = links.get(k)
                        && overlaps(&c, &self.chunks[j])
                    {
                        merge(&mut c, &self.chunks[j]);
                        gone[j] = true;
                        k += 1;
                    }
                    c.drawn =
                        !(live && !c.own && last.is_some_and(|l| hidden_behind(&c, &l, now, eye)));
                    if c.drawn {
                        last = Some(c);
                    }
                }
                self.chunks[i] = c;
            }
        }
        let mut i = 0;
        self.chunks.retain(|c| {
            i += 1;
            !gone[i - 1] && alive(c)
        });
    }

    /// The cgame's flame report at `now` (ms), run after [`Self::step`] (19.3): the
    /// `wbuttons` flag and the owner to name in `fdc`. `None` for a victim keeps the flag
    /// down. `flood_open`, the server's flood window, holds `fdc` back for a later check.
    pub fn report(
        &mut self,
        now: f64,
        victim: Option<Victim>,
        flood_open: bool,
        trace: Option<ShotTrace>,
    ) -> FlameReport {
        let Some(v) = victim else {
            self.in_flame = false;
            return FlameReport::default();
        };
        let clock = *self.report_clocks.entry(v.client).or_insert(ReportClock {
            next_check: f64::NEG_INFINITY,
            last_fdc: f64::NEG_INFINITY,
        });
        let mut fdc = None;
        if clock.next_check < now {
            self.in_flame = false;
            for i in self.walk() {
                if self.in_flame {
                    break;
                }
                let c = self.chunks[i];
                if !c.drawn
                    || matches!(c.kind, Kind::Trail | Kind::SpentFlame)
                    || (self.rand() * 5.0) as u32 != 0
                {
                    continue;
                }
                let frac = (now - c.born) as f32 / c.life;
                if frac >= MAX_FRAC || !self.reaches(&c, frac, now, &v, trace) {
                    continue;
                }
                self.in_flame = true;
                if clock.last_fdc <= now - f64::from(FDC_MS) && !flood_open {
                    self.report_clocks.get_mut(&v.client).unwrap().last_fdc = now;
                    fdc = Some(c.owner);
                }
            }
            self.report_clocks.get_mut(&v.client).unwrap().next_check = now + f64::from(CHECK_MS);
        }
        FlameReport {
            in_flame: self.in_flame,
            fdc,
        }
    }

    /// 0x300265c0's test of one chunk: within its reach of the victim's box,
    /// with a clear line to it from the box's axis at the chunk's height, or
    /// one that ends on the victim.
    fn reaches(
        &mut self,
        c: &Chunk,
        frac: f32,
        now: f64,
        v: &Victim,
        trace: Option<ShotTrace>,
    ) -> bool {
        if c.pos == Vec3::ZERO {
            return false;
        }
        let own = c.owner == v.client;
        let mut reach = c.size * REACH;
        if own {
            reach *= 0.5;
        }
        if reach < MIN_REACH {
            reach = MIN_REACH;
        }
        if let Some((t, at)) = self.last_test
            && t == now
            && at.distance(c.pos) < reach
        {
            return false;
        }
        self.last_test = Some((now, c.pos));
        if own && frac <= OWN_MIN_FRAC {
            return false;
        }
        let near = v.origin + (c.pos - v.origin).clamp(v.mins, v.maxs);
        if near.distance(c.pos) >= reach {
            return false;
        }
        let dz = c.pos.z - v.origin.z;
        let z = if dz > v.maxs.z - 1.0 {
            v.origin.z + v.maxs.z - 1.0
        } else if dz < v.mins.z + 1.0 {
            v.origin.z + v.mins.z + 1.0
        } else {
            c.pos.z
        };
        let start = Vec3::new(v.origin.x, v.origin.y, z);
        trace.is_none_or(|t| {
            let (fraction, entity) = t(start, c.pos);
            fraction >= 1.0 || entity == v.client
        })
    }

    /// One stream chunk leaving `n` at `born` along `dir`, its chain angles
    /// `aim` and its owner's velocity share `vel` (0x30024050; 19.3.2, "A
    /// stream chunk").
    fn emit(&mut self, n: &Nozzle, aim: Vec2, dir: Vec3, vel: Vec3, born: f64, blocked: bool) {
        if self.chunks.len() >= MAX_CHUNKS {
            return;
        }
        let size_rand = self.size_rand(born);
        let k = if n.own_view { 0.9 } else { 0.6 };
        let roll = self.rand() * 360.0;
        let (speed, life) = match blocked {
            true => (0.0, LIFE_MS * 0.5),
            false => (START_SPEED, LIFE_MS),
        };
        let o = self.owners[&n.owner];
        let step_k = trail_share(n.own_view, o.run_ms, o.turn_rate);
        // The faster its owner moves, the later (0x300250a7).
        let late = f64::from((o.vel.length() * 0.0005).min(0.07));
        let first = born + (f64::from(self.rand()) * step_k + late) * f64::from(life);
        self.chunks.push(Chunk {
            owner: n.owner,
            kind: Kind::Stream,
            pos: n.pos,
            base: n.pos,
            base_at: born,
            seen: n.pos,
            seen_at: born,
            dir: (dir * speed * 0.5 + vel).normalize_or(dir),
            speed,
            size: (1.0 - k * size_rand / 140.0) * START_SIZE,
            size_max: 140.0 - size_rand,
            size_rand,
            born,
            life,
            roll,
            moved: born,
            own: n.own_view,
            trail: Some((first, step_k)),
            struck: false,
            a8: STREAM_A8,
            friction: 1.0,
            chain: Some((o.chain, aim, o.pos)),
            drawn: false,
            normal: Vec3::ZERO,
        });
    }

    /// A stream chunk's size draw `+0x60` at its birth, at most 110
    /// (0x30024b01; 19.3.2, "Its size").
    fn size_rand(&mut self, born: f64) -> f32 {
        let ticks = born * 2.0;
        let r = self.rand() * 0.5;
        let a = wave(4.723_876, 6.522_44, ticks);
        let b = wave(10.453_76, 11.476_52, ticks);
        ((0.75 + 0.35) * ((b + 1.0) * 0.125 + (a * 0.5 + 1.0) * 0.25 + r) * 140.0).min(110.0)
    }

    /// The indices of [`Self::chunks`] in the chain draw's order (0x300290f5):
    /// the newest chain first, each from its newest chunk.
    fn walk(&self) -> Vec<usize> {
        let mut newest: HashMap<u32, usize> = HashMap::new();
        for (i, c) in self.chunks.iter().enumerate() {
            if let (Kind::Stream, Some((id, ..))) = (c.kind, c.chain) {
                newest.insert(id, i);
            }
        }
        let head = |i: usize| match self.chunks[i].chain {
            Some((id, ..)) if self.chunks[i].kind == Kind::Stream => newest[&id],
            _ => i,
        };
        let mut order: Vec<usize> = (0..self.chunks.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse((head(i), i)));
        order
    }

    /// Sprites in the chain draw's order, the roll cut to whole degrees
    /// (0x30026db1; 19.3.6). A rolled view's roll goes unused. `halve` is the
    /// cgame's `r_fullscreen` and `r_overbrightbits` test.
    pub fn quads(&self, now: f64, view: &SpriteView, halve: bool) -> Vec<FxQuad> {
        let aim = super::vectoangles(view.forward);
        let mut near = 0;
        self.walk()
            .into_iter()
            .map(|i| &self.chunks[i])
            .filter(|c| c.drawn)
            .filter_map(|c| {
                let (p, r) = sprite(c, view.eye, view.forward, &mut near)?;
                let frac = fguard::clamp((now - c.born) as f32 / c.life, 0.0, 1.0);
                let shader = match c.kind {
                    Kind::Smoke(n) => &SMOKES[usize::from(n) - 1],
                    _ => &FIRES[fguard::clamp((frac * FRAMES).floor(), 0.0, FRAMES - 1.0) as usize],
                };
                let [_, right, up] = angle_vectors_msvc(aim.with_z(c.roll.trunc()));
                let (right, up) = (right * r, up * r);
                Some(FxQuad {
                    blast: 0,
                    verts: [
                        (p - up - right).to_array(),
                        (p + up - right).to_array(),
                        (p + up + right).to_array(),
                        (p - up + right).to_array(),
                    ],
                    uvs: [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
                    rgba: [colour(c.kind, frac, halve); 4],
                    shader: shader.clone(),
                    depth_hack: false,
                })
            })
            .collect()
    }
}

/// The view the flame sprites face: `cg.refdef`'s `vieworg` and
/// `viewaxis[0]`.
#[derive(Clone, Copy, Debug)]
pub struct SpriteView {
    pub eye: Vec3,
    pub forward: Vec3,
}

/// Centre and radius of a chunk's sprite, `None` when it is not drawn
/// (0x300268e0; 19.3.6). `near` counts the sprites nearer the eye than their
/// size, of which [`NEAR_SPRITES`] draw; the view's own is pulled in (0x30026a4b).
fn sprite(c: &Chunk, eye: Vec3, forward: Vec3, near: &mut u32) -> Option<(Vec3, f32)> {
    let mut p = c.pos;
    let mut r = c.size * 0.5;
    if c.normal != Vec3::ZERO && c.normal.z < 0.0 {
        p.z -= c.normal.z.abs() * 20.0;
    }
    if c.own {
        let to = p - eye;
        let len = to.length();
        let pull = if len <= r { -len - 20.0 } else { -r };
        p += to.normalize_or_zero() * pull;
        r *= pull / len + 1.0;
    }
    r = r.max(0.5);
    let depth = forward.dot(p - eye);
    if depth <= 0.0 {
        return None;
    }
    if depth < c.size {
        *near += 1;
        if *near > NEAR_SPRITES {
            return None;
        }
    }
    p.z += r.min(72.5) * 0.55 - 8.8;
    Some((p, r))
}

/// A drawn chunk's vertex colour, truncated to bytes (0x30026b08; 19.3.5, "The
/// colour"). `halve` shifts all but smoke's grey right by one, on top of the
/// renderer's `rgbGen vertex` shift.
fn colour(kind: Kind, frac: f32, halve: bool) -> [f32; 4] {
    let byte = |v: f32| f32::from(v as u8 >> u8::from(halve)) / 255.0;
    match kind {
        Kind::Stream | Kind::Trail | Kind::Residue | Kind::SpentFlame => {
            let g = byte(255.0);
            [g, g, g, 1.0]
        }
        Kind::ResidueFlame => {
            let g = byte((2.0 * frac).min(1.0) * 255.0);
            [g, g, g, 1.0]
        }
        Kind::Smoke(_) => {
            let byte = |v: f32| f32::from(v as u8) / 255.0;
            let g = f32::from(((1.0 - 2.0 * (frac - 0.5).max(0.0)) * 80.0 + 20.0) as u8);
            let tent = if frac < 0.5 {
                2.0 * frac
            } else {
                2.0 - 2.0 * frac
            };
            [
                byte(g * 0.976_470_6),
                byte(g * 0.937_254_9),
                byte(g * 0.858_823_5),
                byte(tent * 0.5 * 76.5),
            ]
        }
    }
}

/// Weapon `w` of configstring 7 is a flamethrower.
fn gas(weapons: &[Option<WeaponDef>], w: i32) -> bool {
    weapon_at(weapons, w).is_some_and(|d| d.weapon_type == "gas")
}

/// The bodies of `snap` whose `eFlags` firing bit is up with a `gas` weapon in hand (UO alone has
/// one).
pub fn burning<'a>(
    p: &'a Cod1Wire,
    snap: &'a Snapshot,
    weapons: &'a [Option<WeaponDef>],
) -> impl Iterator<Item = u32> + 'a {
    (snap.entities.iter())
        .filter(|(_, ent)| {
            p.is_uo()
                && ent.get(p, EsField::EType) == ET_PLAYER
                && ent.get(p, EsField::EFlags) & EF_FIRING != 0
                && gas(weapons, ent.get(p, EsField::Weapon))
        })
        .map(|(&num, _)| num)
}

/// This frame's nozzles on a United Offensive connection: each of the
/// [`burning`] bodies at its muzzle, the view's for the ridden body. A stream leaves along
/// its owner's aim, not the gun (0x3002422d). `eye` is the ridden body's, `places` the others' feet.
pub fn nozzles(
    p: &Cod1Wire,
    snap: &Snapshot,
    ps_client: i32,
    weapons: &[Option<WeaponDef>],
    muzzles: &HashMap<u32, TagPose>,
    (places, angles): (&HashMap<u32, Vec3>, &HashMap<u32, Vec3>),
    [eye, forward, up]: [Vec3; 3],
) -> Vec<Nozzle> {
    if !p.is_uo() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut add = |owner: u32, eye: Option<Vec3>, aim: Option<[Vec3; 2]>, own_view: bool| {
        if let (Some(tag), Some(eye), Some([dir, up])) = (muzzles.get(&owner), eye, aim) {
            out.push(Nozzle {
                owner,
                pos: tag.origin + (dir + up) * NOZZLE_OFFSET,
                eye,
                dir,
                own_view,
                ps_velocity: match own_view {
                    true => Vec3::from_array(PsField::VELOCITY.map(|f| snap.ps.get_f32(p, f))),
                    false => Vec3::ZERO,
                },
            });
        }
    };
    let ridden = u32::try_from(ps_client).ok();
    if let Some(own) = ridden
        && snap.ps.get(p, PsField::EFlags) & EF_FIRING != 0
        && gas(weapons, snap.ps.get(p, PsField::Weapon))
    {
        add(own, Some(eye), Some([forward, up]), true);
    }
    for num in burning(p, snap, weapons).filter(|&n| Some(n) != ridden) {
        let aim = angles.get(&num).map(|&a| {
            let [forward, _, up] = angle_vectors_msvc(a);
            [forward, up]
        });
        let flags = (snap.entities.get(&num)).map_or(0, |e| e.get(p, EsField::EFlags));
        let eye = places.get(&num).map(|&at| muzzle_fallback(at, flags));
        add(num, eye, aim, false);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::collision::CONTENTS_SOLID;

    /// A world with no bodies and no local player.
    fn bare(world: &CollisionWorld) -> ChunkWorld<'_> {
        ChunkWorld {
            world,
            bodies: &[],
            local: None,
            max_clients: 64,
        }
    }

    fn nozzle(owner: u32) -> Nozzle {
        Nozzle {
            owner,
            pos: Vec3::ZERO,
            eye: Vec3::ZERO,
            dir: Vec3::X,
            own_view: true,
            ps_velocity: Vec3::ZERO,
        }
    }

    fn fire(owner: u32, pos: Vec3, size: f32, born: f64, life: f32) -> Chunk {
        Chunk {
            owner,
            kind: Kind::Stream,
            pos,
            base: pos,
            base_at: born,
            seen: pos,
            seen_at: born,
            dir: Vec3::X,
            speed: 0.0,
            size,
            size_max: size,
            size_rand: 0.0,
            born,
            life,
            roll: 0.0,
            moved: born,
            own: false,
            trail: None,
            struck: false,
            a8: 0.0,
            friction: 0.0,
            chain: None,
            drawn: true,
            normal: Vec3::ZERO,
        }
    }

    /// Owner 7's residue at `pos` on a face of `normal`, as
    /// [`FlameSystem::leave_residue`] leaves one of size 100, its next
    /// flame due at `next`.
    fn residue(pos: Vec3, normal: Vec3, born: f64, death: f64, next: f64) -> Chunk {
        let life = (death - born) as f32;
        Chunk {
            kind: Kind::Residue,
            size_max: 200.0,
            trail: Some((next, f64::from(RESIDUE_STEP_MS / life))),
            a8: RESIDUE_SINK,
            friction: 0.08,
            drawn: false,
            normal,
            ..fire(7, pos, 100.0, born, life)
        }
    }

    fn residues(f: &FlameSystem) -> Vec<Chunk> {
        let kind = |c: &&Chunk| c.kind == Kind::Residue;
        f.chunks.iter().filter(kind).copied().collect()
    }

    /// A standing player at the origin, slot 2.
    const VICTIM: Victim = Victim {
        client: 2,
        origin: Vec3::ZERO,
        mins: Vec3::new(-15.0, -15.0, 0.0),
        maxs: Vec3::new(15.0, 15.0, 70.0),
    };

    /// 0x300265c0.
    #[test]
    fn a_chunk_reaches_the_box_within_its_reach() {
        let mut f = FlameSystem::default();
        let mut reaches = |owner: u32, pos: Vec3, size: f32, frac: f32, now: f64| {
            let c = fire(owner, pos, size, 0.0, 1000.0);
            f.reaches(&c, frac, now, &VICTIM, None)
        };
        // Size 100 reaches 40: 35 off the side is in, 45 is out.
        assert!(reaches(7, Vec3::new(50.0, 0.0, 30.0), 100.0, 0.1, 1.0));
        assert!(!reaches(7, Vec3::new(60.0, 0.0, 30.0), 100.0, 0.1, 2.0));
        // Over the head the box's top is the nearest point.
        assert!(reaches(7, Vec3::new(0.0, 0.0, 105.0), 100.0, 0.1, 3.0));
        assert!(!reaches(7, Vec3::new(0.0, 0.0, 115.0), 100.0, 0.1, 4.0));
        // A small chunk still reaches 14.
        assert!(reaches(7, Vec3::new(28.0, 0.0, 30.0), 10.0, 0.1, 5.0));
        assert!(!reaches(7, Vec3::new(30.0, 0.0, 30.0), 10.0, 0.1, 6.0));
        // The player's own flame reaches half as far, and only once past
        // 0.4 of its life.
        assert!(!reaches(2, Vec3::new(50.0, 0.0, 30.0), 100.0, 0.5, 7.0));
        assert!(reaches(2, Vec3::new(30.0, 0.0, 30.0), 100.0, 0.5, 8.0));
        assert!(!reaches(2, Vec3::new(30.0, 0.0, 30.0), 100.0, 0.4, 9.0));
        // The world origin is never tested.
        assert!(!reaches(7, Vec3::ZERO, 100.0, 0.1, 10.0));
        // In one frame a chunk near the last one tested is skipped.
        assert!(reaches(7, Vec3::new(40.0, 0.0, 30.0), 100.0, 0.1, 11.0));
        assert!(!reaches(7, Vec3::new(40.0, 5.0, 30.0), 100.0, 0.1, 11.0));
        assert!(reaches(7, Vec3::new(40.0, 5.0, 30.0), 100.0, 0.1, 12.0));
    }

    /// 0x30027d10, 0x300291c0.
    #[test]
    fn the_report_holds_the_flag_and_spaces_fdc_two_seconds() {
        let mut f = FlameSystem::default();
        f.chunks
            .push(fire(7, Vec3::new(30.0, 0.0, 30.0), 100.0, 0.0, 1e9));
        let mut sent = Vec::new();
        let mut flagged = 0;
        let mut checks = 0;
        let mut now = 10_000.0;
        while now < 15_000.0 {
            let due = f
                .report_clocks
                .get(&VICTIM.client)
                .is_none_or(|c| c.next_check < now);
            let r = f.report(now, Some(VICTIM), false, None);
            checks += due as u32;
            flagged += r.in_flame as u32;
            if let Some(owner) = r.fdc {
                assert_eq!(owner, 7);
                sent.push(now);
            }
            now += 16.0;
        }
        // A check every 64 ms at a 16 ms frame (the first frame past 50).
        assert_eq!(checks, 79);
        assert!(flagged > 0);
        assert!(sent.len() >= 2, "{sent:?}");
        assert!(
            sent.windows(2).all(|w| w[1] - w[0] >= f64::from(FDC_MS)),
            "{sent:?}"
        );

        // The flag holds between checks and drops at the next one.
        f.chunks.clear();
        let held = f.report(now, Some(VICTIM), false, None);
        let mut t = now;
        while f.report(t, Some(VICTIM), false, None).in_flame {
            t += 16.0;
        }
        assert!(
            t - now <= f64::from(CHECK_MS) + 16.0,
            "{held:?} {}",
            t - now
        );

        // Inside the flood window the flag rises but `fdc` waits.
        let mut f = FlameSystem::default();
        f.chunks
            .push(fire(7, Vec3::new(30.0, 0.0, 30.0), 100.0, 0.0, 1e9));
        let mut now = 10_000.0;
        let mut flag = false;
        while now < 12_000.0 {
            let r = f.report(now, Some(VICTIM), true, None);
            assert_eq!(r.fdc, None);
            flag |= r.in_flame;
            now += 16.0;
        }
        assert!(flag);
        let mut fdc = None;
        while fdc.is_none() && now < 14_000.0 {
            fdc = f.report(now, Some(VICTIM), false, None).fdc;
            now += 16.0;
        }
        assert_eq!(fdc, Some(7));
    }

    /// A retail UO client's frames (coduo-diff.md 19.3.1), 8 ms on a 56 ms
    /// check grid.
    #[test]
    fn the_report_replays_a_retail_clients_flag_and_fdc_frames() {
        let text = include_str!("../../tests/fixtures/uo_fdc_retail.txt");
        let rows =
            |key: &str| -> String { text.lines().filter_map(|l| l.strip_prefix(key)).collect() };
        let start: f64 = rows("start ").trim().parse().unwrap();
        let mut times = vec![start];
        for c in rows("steps ").chars() {
            times.push(times.last().unwrap() + f64::from(c.to_digit(10).unwrap()));
        }
        let flags: Vec<bool> = rows("flags ").chars().map(|c| c == '1').collect();
        let sent: Vec<f64> = rows("fdc ")
            .split(' ')
            .map(|t| t.parse().unwrap())
            .collect();
        assert_eq!(times.len(), flags.len());
        let mut f = FlameSystem::default();
        let mut got = Vec::new();
        for (&now, &flag) in times.iter().zip(&flags) {
            f.chunks.clear();
            if flag {
                f.chunks
                    .extend((0..64).map(|_| fire(7, Vec3::new(30.0, 0.0, 30.0), 100.0, 0.0, 1e9)));
            }
            let r = f.report(now, Some(VICTIM), false, None);
            assert_eq!(r.in_flame, flag, "flag at {now}");
            if r.fdc.is_some() {
                got.push(now);
            }
        }
        assert_eq!(got, sent);
    }

    /// 0x3002693c.
    #[test]
    fn trail_flames_and_spent_chunks_never_report_but_smoke_does() {
        let burns = |c: Chunk| {
            let mut f = FlameSystem::default();
            f.chunks.push(c);
            (0..200).any(|i| {
                f.report(900.0 + 16.0 * f64::from(i), Some(VICTIM), false, None)
                    .in_flame
            })
        };
        let near = fire(7, Vec3::new(20.0, 0.0, 30.0), 100.0, 0.0, 1e9);
        assert!(burns(near));
        assert!(burns(Chunk {
            kind: Kind::Smoke(1),
            ..near
        }));
        for kind in [Kind::Trail, Kind::SpentFlame] {
            assert!(!burns(Chunk { kind, ..near }), "{kind:?}");
        }
        assert!(!burns(Chunk {
            life: 1000.0,
            ..near
        }));
    }

    #[test]
    fn a_stream_starts_holds_and_cools_down() {
        let mut f = FlameSystem::default();
        let start = f.step(1000.0, 16.0, &[nozzle(3)], Vec3::ZERO, None);
        assert!(matches!(
            start[..],
            [
                FlameSound::Start { owner: 3, .. },
                FlameSound::Fire { owner: 3, .. }
            ]
        ));
        // The start frame lays only its type 1 head, which is never drawn.
        assert!(f.chunks.is_empty());
        let held = f.step(1016.0, 16.0, &[nozzle(3)], Vec3::ZERO, None);
        assert!(matches!(held[..], [FlameSound::Fire { owner: 3, .. }]));
        // Two at a 6.7 ms spacing from the head's birth in a 16 ms frame.
        let born: Vec<_> = f.chunks.iter().map(|c| c.born).collect();
        assert_eq!(born.len(), 2);
        assert!((born[0] - (1000.0 + 0.75 * f64::from(SPACING_MS))).abs() < 1e-4);
        // Released: the grace runs out, then the cooldown.
        assert!(f.step(1032.0, 16.0, &[], Vec3::ZERO, None).is_empty());
        let stop = f.step(1100.0, 16.0, &[], Vec3::ZERO, None);
        assert!(matches!(stop[..], [FlameSound::Stop { owner: 3, .. }]));
    }

    /// 0x30024289, 0x30024810.
    #[test]
    fn a_stream_chunk_takes_in_its_owners_velocity_and_the_frames_lerp() {
        let mut f = FlameSystem::default();
        let own = Nozzle {
            ps_velocity: Vec3::new(0.0, 200.0, 0.0),
            ..nozzle(1)
        };
        f.step(100.0, 16.0, &[own], Vec3::ZERO, None);
        f.step(116.0, 16.0, &[own], Vec3::ZERO, None);
        let c = f.chunks[0];
        assert!((c.dir - Vec3::new(900.0, 75.0, 0.0).normalize()).length() < 1e-6);
        // The nozzle's speed, braked since its birth as a steady stream's.
        let braked = START_SPEED - FRICTION * 0.182_305_6 * (116.0 - c.born) as f32;
        assert!((c.speed - braked).abs() < 1e-2, "{}", c.speed);

        let mut f = FlameSystem::default();
        let mut far = Nozzle {
            own_view: false,
            ..nozzle(3)
        };
        f.step(100.0, 20.0, &[far], Vec3::ZERO, None);
        far.pos = Vec3::new(0.0, 20.0, 0.0);
        far.dir = Vec3::Y;
        f.step(120.0, 20.0, &[far], Vec3::ZERO, None);
        // 20 units in 40 ticks is 500 a 1000 ticks, halved; the start
        // frame's share was 0.
        let vel = 250.0;
        let fresh: Vec<_> = f.chunks.iter().filter(|c| c.kind == Kind::Stream).collect();
        assert!(fresh.len() > 2);
        for c in fresh {
            let share = ((c.born - 100.0) / 20.0) as f32;
            let (_, aim, at) = c.chain.unwrap();
            assert_eq!(at, far.pos, "the brake reads this frame's nozzle");
            if 120.0 - c.born <= REBASE_MS {
                assert!((c.base.y - 20.0 * share).abs() < 1e-4, "{}", c.base);
            }
            assert!((aim.y - 90.0 * share).abs() < 1e-3, "{aim} at {share}");
            let fwd = Vec3::X.lerp(Vec3::Y, share).normalize();
            let want = (fwd * 900.0 + Vec3::Y * vel * share).normalize();
            assert!((c.dir - want).length() < 1e-5, "{} against {want}", c.dir);
        }
    }

    /// 0x300248e4: only the brake reads the chain angles; the direction lerps
    /// the two forwards the short way.
    #[test]
    fn an_aim_across_yaw_180_sweeps_the_chain_angles_the_long_way() {
        let mut f = FlameSystem::default();
        let mut n = Nozzle {
            own_view: false,
            dir: dir_of(Vec2::new(0.0, 170.0)),
            ..nozzle(3)
        };
        f.step(100.0, 20.0, &[n], Vec3::ZERO, None);
        n.dir = dir_of(Vec2::new(0.0, -170.0));
        f.step(120.0, 20.0, &[n], Vec3::ZERO, None);
        let mid = f
            .chunks
            .iter()
            .filter(|c| c.kind == Kind::Stream)
            .min_by(|a, b| (a.born - 110.0).abs().total_cmp(&(b.born - 110.0).abs()))
            .unwrap();
        let share = ((mid.born - 100.0) / 20.0) as f32;
        let (_, aim, at) = mid.chain.unwrap();
        assert!((aim.y - (170.0 - 340.0 * share)).abs() < 1e-3, "{aim}");
        assert!(aim.y.abs() < 20.0, "{aim}");
        assert!(aim_of(mid.dir).y.abs() > 170.0, "{}", mid.dir);
        let latest = (Vec2::new(0.0, -170.0), at);
        assert_eq!(chain_brake((aim, at), latest), 1.0);
    }

    /// 22 h in, where f32 ms space the chunks 8 ms apart at best.
    #[test]
    fn a_stream_sheds_alike_a_day_into_the_clock() {
        let shed = |base: f64| {
            let mut f = FlameSystem::default();
            for k in 0..30 {
                f.step(
                    base + 16.0 * f64::from(k),
                    16.0,
                    &[nozzle(3)],
                    Vec3::ZERO,
                    None,
                );
            }
            f.chunks.iter().filter(|c| c.kind == Kind::Stream).count()
        };
        assert_eq!(shed(80e6), shed(1000.0));
    }

    /// 0x30025e45, 0x30025990.
    #[test]
    fn chunks_slow_grow_play_through_their_frames_and_die() {
        let mut f = FlameSystem::default();
        f.step(990.0, 10.0, &[nozzle(1)], Vec3::ZERO, None);
        f.step(1000.0, 10.0, &[nozzle(1)], Vec3::ZERO, None);
        let first = f.chunks[0];
        f.step(1200.0, 200.0, &[], Vec3::ZERO, None);
        let c = f
            .chunks
            .iter()
            .find(|c| c.kind == Kind::Stream && c.born == first.born)
            .unwrap();
        let share = chain_brake((Vec2::ZERO, Vec3::ZERO), (Vec2::ZERO, Vec3::ZERO));
        assert!((share - 0.182_305_6).abs() < 1e-6, "{share}");
        // Released last frame, its stream still holds.
        let age = (1200.0 - c.born) as f32;
        assert!((c.speed - (START_SPEED - FRICTION * share * age)).abs() < 1e-2);
        assert!(c.size > first.size && c.size <= c.size_max);
        // Placed off its birth at its present speed.
        let x = c.speed * age / 1000.0;
        assert!((c.pos.x - x).abs() < 1e-2, "{} {x}", c.pos.x);
        assert!(c.pos.z < -1.0, "{}", c.pos.z);
        let q = f.quads(1200.0, &ALONG_X, false);
        assert!(
            q.iter().any(|q| &*q.shader == "flamethrowerFire9"),
            "{:?}",
            q.iter().map(|q| &q.shader).collect::<Vec<_>>()
        );
        f.step(2200.0, 1000.0, &[], Vec3::ZERO, None);
        assert!(f.chunks.iter().all(|c| matches!(c.kind, Kind::Smoke(_))));
    }

    /// 0x30025e45.
    #[test]
    fn a_stream_chunk_brakes_harder_as_its_aim_turns_and_once_released() {
        let held = (Vec2::new(0.0, 90.0), Vec3::ZERO);
        let at = |pitch: f32, yaw: f32, x: f32| (Vec2::new(pitch, yaw), Vec3::new(x, 0.0, 0.0));
        let share = |now| chain_brake(held, now);
        assert!((share(at(0.0, 105.0, 0.0)) - 21.8 / 37.3).abs() < 1e-5);
        assert!((share(at(0.0, 90.0, 200.0)) - 16.8 / 37.3).abs() < 1e-5);
        assert_eq!(share(at(30.5, 90.0, 0.0)), 1.0);
        // Across the wrap: -175 to 175 is a turn of 10.
        let wrap = chain_brake((Vec2::new(0.0, -175.0), Vec3::ZERO), at(0.0, 175.0, 0.0));
        assert!((wrap - 16.8 / 37.3).abs() < 1e-5);

        let chunk = Chunk {
            speed: 1000.0,
            friction: 1.0,
            chain: Some((4, held.0, held.1)),
            ..fire(7, Vec3::ZERO, 50.0, 0.0, LIFE_MS)
        };
        let slowed = |c: Chunk, streams: &Streams| {
            let mut c = c;
            move_chunk(&mut c, 10.0, None, streams, &mut None);
            (1000.0 - c.speed) / (FRICTION * 10.0)
        };
        let firing = Streams::from([(7, (4, held.0, held.1))]);
        assert!((slowed(chunk, &firing) - 0.182_305_6).abs() < 1e-4);
        let next = Streams::from([(7, (5, held.0, held.1))]);
        assert!((slowed(chunk, &next) - LOOSE_FRICTION).abs() < 1e-4);
        assert!((slowed(chunk, &Streams::new()) - LOOSE_FRICTION).abs() < 1e-4);
        let residue = Chunk {
            kind: Kind::ResidueFlame,
            chain: None,
            ..chunk
        };
        assert!((slowed(residue, &firing) - 1.0).abs() < 1e-4);
    }

    /// 0x30025990.
    #[test]
    fn a_fast_stream_chunk_sags_and_a_slow_large_one_climbs() {
        let c = |speed: f32, size: f32| Chunk {
            speed,
            a8: STREAM_A8,
            ..fire(7, Vec3::ZERO, size, 0.0, LIFE_MS)
        };
        assert!(lift(&c(START_SPEED, 16.0)) > 55.0);
        assert!(lift(&c(MIN_SPEED, 140.0)) < -10.0);
        let flame = Chunk {
            kind: Kind::ResidueFlame,
            a8: -20.2,
            ..c(MIN_SPEED, 140.0)
        };
        assert_eq!(lift(&flame), -20.2);
    }

    /// 0x30024b01. Both waves are 0 at tick 0.
    #[test]
    fn a_stream_chunks_size_follows_the_two_waves() {
        assert_eq!(wave(4.723_876, 6.522_44, 0.0), 0.0);
        let mut f = FlameSystem::default();
        let mut remote = nozzle(3);
        remote.own_view = false;
        f.step(0.0, 0.0, &[nozzle(1), remote], Vec3::ZERO, None);
        for c in &f.chunks {
            assert!((57.75..=110.0).contains(&c.size_rand), "{}", c.size_rand);
            assert_eq!(c.size_max, 140.0 - c.size_rand);
            let k = if c.owner == 1 { 0.9 } else { 0.6 };
            assert_eq!(c.size, (1.0 - k * c.size_rand / 140.0) * START_SIZE);
        }
    }

    /// 0x30024db8.
    #[test]
    fn a_stream_chunks_first_trail_share_follows_the_run_and_the_turn() {
        assert_eq!(trail_share(true, 0.0, 0.0), 0.35);
        assert!((trail_share(false, 1000.0, 0.0) - 0.35 / 0.75).abs() < 1e-12);
        assert!((trail_share(false, 4000.0, 0.0) - 0.35 / 0.75).abs() < 1e-12);
        assert!((trail_share(false, 0.0, 16.0) - 0.35 / 2.0).abs() < 1e-12);
        assert_eq!(trail_share(true, 0.0, 200.0), 0.06);
        assert_eq!(trail_share(false, 0.0, 200.0), 0.04);

        // 0x300250a7: a running owner's come later, by half a thousandth of his velocity share.
        let soonest = |speed: f32| {
            let mut f = FlameSystem::default();
            let run = Nozzle {
                ps_velocity: Vec3::X * speed,
                ..nozzle(1)
            };
            let mut soonest = f64::MAX;
            for frame in 0..200 {
                f.step(f64::from(frame) * 16.0, 16.0, &[run], Vec3::ZERO, None);
                let last = f.chunks.iter().rfind(|c| c.kind == Kind::Stream);
                if let Some((first, _)) = last.and_then(|c| c.trail) {
                    soonest = soonest.min(first - last.unwrap().born);
                }
            }
            soonest
        };
        assert!(soonest(0.0) < 10.0, "a standing one's from its birth on");
        let late = soonest(190.0) as f32 / LIFE_MS;
        assert!((0.0356..0.05).contains(&late), "{late}");
    }

    /// A stream chunk at the nozzle's speed with its next trail step at
    /// half its life.
    fn trailing(own: bool, speed: f32, share: f64) -> Chunk {
        Chunk {
            speed,
            own,
            a8: STREAM_A8,
            friction: 1.0,
            size_rand: 80.0,
            trail: Some((1000.0 + f64::from(LIFE_MS) * 0.5, share)),
            ..fire(7, Vec3::ZERO, 50.0, 1000.0, LIFE_MS)
        }
    }

    /// 0x30027f22.
    #[test]
    fn a_trail_step_sheds_an_older_climbing_flame_and_spaces_the_next() {
        for seed in 1..50u32 {
            let mut f = FlameSystem {
                rng: seed.wrapping_mul(0x9e37_79b9),
                ..FlameSystem::default()
            };
            let mut c = trailing(seed % 2 == 0, START_SPEED, 0.3);
            let (at, share) = c.trail.unwrap();
            let mut born = Vec::new();
            let now = at + 1.0;
            let eye = Vec3::X * 5000.0;
            f.trail(&mut c, now, eye, None, &Streams::new(), &mut born);
            let flame = born.iter().find(|b| b.kind == Kind::Trail).unwrap();
            assert_eq!(born.iter().filter(|b| b.kind == Kind::Trail).count(), 1);
            assert!(flame.born <= c.born && flame.born + f64::from(flame.life) <= at + 583.0);
            assert!(flame.a8 < 0.0 && flame.friction == 0.15);
            let slowed = if c.own { 0.5 * 0.2 + 0.1 } else { 0.25 };
            assert!(flame.speed <= START_SPEED * slowed);
            let (next, grown) = c.trail.unwrap();
            assert!((grown - share * 2.0).abs() < 1e-9);
            let step = f64::from(LIFE_MS) * grown;
            assert!(
                (at + step / 2.0..=at + step * 1.5).contains(&next),
                "{next}"
            );
        }
        // Another body's stream chunk within four of its sizes of the eye
        // steps that much farther.
        let mut f = FlameSystem::default();
        let mut c = trailing(false, START_SPEED, 0.3);
        let at = c.trail.unwrap().0;
        f.trail(
            &mut c,
            at + 1.0,
            Vec3::X * 20.0,
            None,
            &Streams::new(),
            &mut Vec::new(),
        );
        let step = f64::from(LIFE_MS) * 0.6 * 10.0;
        assert!((at + step / 2.0..=at + step * 1.5).contains(&c.trail.unwrap().0));
    }

    /// 0x30028bed.
    #[test]
    fn a_trail_step_sheds_smoke_by_the_stream_chunks_speed() {
        let run = |own: bool, speed: f32, at_frac: f64| {
            let mut puffs = Vec::new();
            for seed in 1..2001u32 {
                let mut f = FlameSystem {
                    rng: seed.wrapping_mul(0x9e37_79b9),
                    ..FlameSystem::default()
                };
                let mut c = trailing(own, speed, 10.0);
                let at = 1000.0 + f64::from(LIFE_MS) * at_frac;
                c.trail = Some((at, 10.0));
                let mut born = Vec::new();
                f.trail(
                    &mut c,
                    at + 1.0,
                    Vec3::ZERO,
                    None,
                    &Streams::new(),
                    &mut born,
                );
                for b in born.iter().filter(|b| matches!(b.kind, Kind::Smoke(_))) {
                    assert_eq!((b.born, b.moved), (at, at));
                    assert!((800.0..=2100.0).contains(&b.life), "{}", b.life);
                    assert_eq!(b.size, b.size_max / 20.0);
                    assert!((-15.0..=-2.0).contains(&b.a8));
                    puffs.push(*b);
                }
            }
            puffs.len() as f32 / 2000.0
        };
        let own = run(true, START_SPEED, 0.5);
        assert!((0.45..0.55).contains(&own), "{own}");
        let remote = run(false, START_SPEED, 0.5);
        assert!((0.2..0.3).contains(&remote), "{remote}");
        let slow = run(true, START_SPEED / 2.0, 0.5);
        assert!((0.1..0.15).contains(&slow), "{slow}");
        assert_eq!(run(true, START_SPEED, 0.01), 0.0);
        assert_eq!(run(true, START_SPEED, 0.85), 0.0);
    }

    #[test]
    fn a_residue_whose_face_is_gone_dies_and_its_flames_trail_no_smoke() {
        use vcod_common::collision::synthetic_world;
        let wall = synthetic_world(
            &[("textures/test/wall", CONTENTS_SOLID, 0)],
            &[(0, [100.0, -512.0, -64.0], [116.0, 512.0, 256.0])],
        );
        // The face moved off: only a brush far away.
        let empty = synthetic_world(
            &[("textures/test/wall", CONTENTS_SOLID, 0)],
            &[(0, [2000.0, -512.0, -64.0], [2016.0, 512.0, 256.0])],
        );
        // A wall whose top lies under the residue's box's top.
        let low = synthetic_world(
            &[("textures/test/wall", CONTENTS_SOLID, 0)],
            &[(0, [100.0, -512.0, -64.0], [116.0, 512.0, 29.5])],
        );
        let residue = residue(
            Vec3::new(97.0, 0.0, 30.0),
            Vec3::NEG_X,
            1000.0,
            3000.0,
            1000.0,
        );
        let run = |world: &CollisionWorld, from: f64| {
            let mut f = FlameSystem::default();
            f.chunks.push(Chunk {
                trail: residue.trail.map(|(_, share)| (from, share)),
                ..residue
            });
            let mut now = from;
            let mut smoked = false;
            while now < 3200.0 && !residues(&f).is_empty() {
                f.step(now, 16.0, &[], Vec3::ZERO, Some(&bare(world)));
                smoked |= f.chunks.iter().any(|c| matches!(c.kind, Kind::Smoke(_)));
                now += 16.0;
            }
            (now, smoked)
        };
        // On its wall it lives to its death, freed the frame after
        // (0x30027e14..0x30027e3c), and sheds no smoke.
        assert_eq!(run(&wall, 1000.0), (3032.0, false));
        // Its face gone, the first flame's test kills it.
        assert_eq!(run(&empty, 1000.0).0, 1048.0);
        // Inside its last 650 ms nothing tests.
        assert!(run(&empty, 2400.0).0 > 3000.0);
        // The test starts 650 ms past the step, so once the climb clears the
        // low wall's top it ends the residue; the first, at -0.2, does not.
        let (gone, _) = run(&low, 1000.0);
        assert!((1064.0..2300.0).contains(&gone), "{gone}");
    }

    #[test]
    fn a_stream_at_a_wall_leaves_a_residue_that_burns_after_release() {
        use vcod_common::collision::synthetic_world;
        let wall = |surface: u32| {
            synthetic_world(
                &[("textures/test/wall", CONTENTS_SOLID, surface)],
                &[(0, [100.0, -512.0, -64.0], [116.0, 512.0, 256.0])],
            )
        };
        let at = Vec3::new(0.0, 0.0, 30.0);
        let nozzle = Nozzle {
            pos: at,
            eye: at,
            own_view: false,
            ..nozzle(7)
        };
        let world = wall(0);
        let mut f = FlameSystem::default();
        let mut now = 1000.0;
        while now < 1500.0 {
            f.step(now, 16.0, &[nozzle], Vec3::ZERO, Some(&bare(&world)));
            now += 16.0;
        }
        let [r] = residues(&f)[..] else {
            panic!("{} residues", residues(&f).len());
        };
        assert!(
            // The chunk's 2-unit box stops it short of the face.
            (r.pos.x - 97.0).abs() < 1.0 && r.pos.y.abs() < 1.0,
            "{}",
            r.pos
        );
        assert!(r.life <= 1500.0 + 1000.0, "{}", r.life);
        // Released; a player stands against the wall where it burns.
        let victim = Victim {
            client: 2,
            origin: Vec3::new(70.0, 0.0, 0.0),
            ..VICTIM
        };
        let mut burned = 0;
        while now < 3000.0 {
            f.step(now, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
            if f.chunks.iter().any(|c| c.kind == Kind::Stream) {
                now += 16.0;
                continue;
            }
            burned += f.report(now, Some(victim), false, None).in_flame as u32;
            now += 16.0;
        }
        assert!(burned > 0);
        assert!(f.chunks.iter().any(|c| c.kind == Kind::ResidueFlame));
        while now < 6000.0 {
            f.step(now, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
            now += 16.0;
        }
        let burning = |c: &Chunk| matches!(c.kind, Kind::Residue | Kind::ResidueFlame);
        assert!(!f.chunks.iter().any(burning));

        let ice = wall(12 << 20);
        let mut f = FlameSystem::default();
        let mut now = 1000.0;
        while now < 1500.0 {
            f.step(now, 16.0, &[nozzle], Vec3::ZERO, Some(&bare(&ice)));
            now += 16.0;
        }
        assert!(residues(&f).is_empty());

        // 0x300263ac: 200 ticks after the last is too soon, off any face.
        let hit = |y: f32| fire(7, Vec3::new(98.0, y, 30.0), 16.0, 0.0, LIFE_MS);
        assert!(f.leave_residue(&hit(0.0), Vec3::NEG_X, 9000.0).is_some());
        assert!(f.leave_residue(&hit(200.0), Vec3::NEG_X, 9100.0).is_none());
        assert!(f.leave_residue(&hit(200.0), Vec3::NEG_X, 9101.0).is_some());
    }

    /// 0x30024481; coduo-diff.md 19.3.2, "A blocked nozzle". The gun reaches into the wall.
    #[test]
    fn a_nozzle_behind_a_face_burns_in_front_of_it_and_dies_with_the_trigger() {
        let world = vcod_common::collision::synthetic_world(
            &[("textures/test/wall", CONTENTS_SOLID, 0)],
            &[(0, [100.0, -512.0, -64.0], [116.0, 512.0, 256.0])],
        );
        for own_view in [true, false] {
            let n = |x: f32| Nozzle {
                pos: Vec3::new(x + 50.0, 0.0, 30.0),
                eye: Vec3::new(x, 0.0, 40.0),
                own_view,
                ..nozzle(7)
            };
            let fired = |n: Nozzle| {
                let mut f = FlameSystem::default();
                for frame in 0..64 {
                    let now = f64::from(frame) * 16.0;
                    f.step(now, 16.0, &[n], n.eye, Some(&bare(&world)));
                }
                f
            };
            let mut f = fired(n(70.0));
            let stream = f.chunks.iter().filter(|c| c.kind == Kind::Stream);
            // Each frame's from the last nozzle to the face.
            let nearest = stream.clone().map(|c| c.pos.x).fold(f32::MAX, f32::min);
            assert!((97.0..105.0).contains(&nearest), "{nearest}");
            for c in stream {
                assert_eq!((c.speed, c.life), (0.0, LIFE_MS * 0.5));
            }
            assert!(residues(&f).is_empty());
            for frame in 64..104 {
                let now = f64::from(frame) * 16.0;
                f.step(now, 16.0, &[], n(70.0).eye, Some(&bare(&world)));
            }
            let stream = f.chunks.iter().filter(|c| c.kind == Kind::Stream);
            assert_eq!(stream.count(), 0, "half a life after the release");
            assert!(!residues(&fired(n(0.0))).is_empty(), "an open nozzle's fly");
        }
    }

    mod uo {
        use super::*;

        /// Three of a retail client's 20197 (coduo-diff.md 19.3.4, "Its result"): a slanted
        /// face met with the box, one it touches, and a start in a wall the sweep leaves.
        #[test]
        fn a_chunks_trace_reads_as_a_retail_clients() {
            let Some(fs) = vcod_common::testing::uo_fs() else {
                return;
            };
            let bsp =
                vcod_common::bsp::parse(&fs.read("maps/mp/mp_carentan.bsp").unwrap()).unwrap();
            let build = vcod_common::patch::TraceBuild::client(
                vcod_common::net::protocol::install_protocol(&fs),
            );
            let world = CollisionWorld::with_statics(&bsp, &Default::default(), build);
            let at = |b: [u32; 3]| Vec3::from(b.map(f32::from_bits));
            for (start, end, fraction, startsolid) in [
                (
                    [0xc3b100b2, 0x449920a2, 0x42353288],
                    [0xc45e047c, 0x44684026, 0x42353288],
                    0x3f65ec0e,
                    false,
                ),
                (
                    [0xc43fa954, 0x4483a5af, 0x4240a67d],
                    [0xc43fa954, 0x4483a5af, 0x424249f5],
                    0,
                    false,
                ),
                (
                    [0xc3cc569d, 0x447b266a, 0x423cbac3],
                    [0xc3cc569d, 0x447b266a, 0x41c41b99],
                    0x3f57370e,
                    true,
                ),
            ] {
                let (t, _) = bare(&world).trace(at(start), at(end), 7);
                let read = (t.fraction.to_bits(), t.startsolid);
                assert_eq!(read, (fraction, startsolid), "from {}", at(start));
            }
        }
    }

    #[test]
    fn a_body_between_the_chunk_and_the_victim_blocks_the_burn() {
        let chunk = fire(7, Vec3::new(30.0, 0.0, 30.0), 100.0, 0.0, 1e9);
        let burns = |hit: (f32, u32)| {
            let mut f = FlameSystem::default();
            f.chunks.push(chunk);
            let t = move |_: Vec3, _: Vec3| hit;
            (0..200).any(|i| {
                f.report(
                    10_000.0 + 16.0 * f64::from(i),
                    Some(VICTIM),
                    false,
                    Some(&t),
                )
                .in_flame
            })
        };
        assert!(burns((1.0, 1023)));
        assert!(burns((0.2, VICTIM.client)));
        assert!(!burns((0.5, 9)));
        assert!(!burns((0.5, 1022)));
    }

    /// `net/snapshots-uo-flame.bin`: the followed shooter's flamethrower is
    /// configstring 7's 16.
    #[test]
    fn the_uo_capture_streams_while_its_shooter_fires() {
        use vcod_common::net::msg::EntityState;
        use vcod_common::net::protocol::PROTOCOL_V22;
        let p = &PROTOCOL_V22;
        let mut weapons = vec![None; 17];
        weapons[16] = Some(WeaponDef {
            weapon_type: "gas".into(),
            ..WeaponDef::default()
        });
        let frames = vcod_common::testing::fixture_frames(
            p,
            "net/gamestate-uo-flame.bin",
            "net/snapshots-uo-flame.bin",
        );
        let (mut streaming, mut others) = (0, 0);
        for f in &frames {
            let s = &mut f.snapshot.clone();
            let own = s.ps.field_i32(p, "clientNum");
            // Another body burns beside him; both guns point off their owners' aim.
            let mut other = EntityState::null(p);
            for (name, v) in [("eType", ET_PLAYER), ("eFlags", EF_FIRING), ("weapon", 16)] {
                other.fields[EntityState::field_index(p, name).unwrap()] = v;
            }
            s.entities.insert(60, other);
            let gun = TagPose::along(Vec3::ZERO, -Vec3::X);
            let muzzles = HashMap::from([(own as u32, gun), (60, gun)]);
            let angles = HashMap::from([(60, Vec3::new(0.0, 90.0, 0.0))]);
            let places = HashMap::from([(60, Vec3::Y)]);
            let view = [Vec3::ZERO, Vec3::X, Vec3::Z];
            let n = nozzles(p, s, own, &weapons, &muzzles, (&places, &angles), view);
            for n in &n {
                let (view, aim) = match n.owner == own as u32 {
                    true => (true, Vec3::X),
                    false => (false, Vec3::Y),
                };
                assert_eq!(n.own_view, view);
                assert!((n.dir - aim).length() < 1e-6, "along the aim: {}", n.dir);
                let at = (aim + Vec3::Z) * 4.0;
                assert!((n.pos - at).length() < 1e-5, "ahead and above: {}", n.pos);
            }
            streaming += n.iter().filter(|n| n.own_view).count();
            others += n.iter().filter(|n| n.owner == 60).count();
        }
        assert_eq!(others, frames.len(), "the other body's stream");
        assert!(
            streaming >= 5,
            "{streaming} frames streaming of {}",
            frames.len()
        );
    }

    /// A stream's fire chunks after 300 ms along +x from `from`, on a bare
    /// floor with `bodies` and `local` to clip.
    fn stream(bodies: &[Body], local: Option<Victim>, owner: u32, from: Vec3) -> Vec<Chunk> {
        let world = vcod_common::collision::test_world(&[]);
        let w = ChunkWorld {
            world: &world,
            bodies,
            local,
            max_clients: 20,
        };
        let n = Nozzle {
            pos: from,
            eye: from,
            own_view: false,
            ..nozzle(owner)
        };
        let mut f = FlameSystem::default();
        let mut now = 1000.0;
        while now < 1300.0 {
            f.step(now, 16.0, &[n], Vec3::ZERO, Some(&w));
            now += 16.0;
        }
        f.chunks.retain(|c| c.kind == Kind::Stream);
        f.chunks
    }

    /// The farthest chunk of a [`stream`].
    fn stream_reach(bodies: &[Body], local: Option<Victim>, owner: u32, from: Vec3) -> f32 {
        let chunks = stream(bodies, local, owner, from);
        chunks.iter().map(|c| c.pos.x).fold(f32::MIN, f32::max)
    }

    fn standing(entity: u32, x: f32) -> Body {
        Body {
            entity,
            origin: Vec3::new(x, 0.0, 0.0),
            mins: VICTIM.mins,
            maxs: VICTIM.maxs,
            contents: CONTENTS_BODY,
            capsule: true,
        }
    }

    /// 0x30025cd0.
    #[test]
    fn chunks_strike_bodies_and_the_local_player_but_not_their_owner() {
        let nozzle = Vec3::new(0.0, 0.0, 30.0);
        assert!(stream_reach(&[], None, 7, nozzle) > 300.0);
        // A body 200 on turns the stream at its box.
        let body = standing(5, 200.0);
        assert!(stream_reach(&[body], None, 7, nozzle) < 200.0 - 14.0);
        assert!(stream_reach(&[body], None, 5, nozzle) > 300.0);
        let beside = stream(&[body], None, 7, nozzle + Vec3::Y * 12.0);
        assert!(
            beside.iter().all(|c| c.pos.y == 12.0),
            "off his middle: his box's face turns it straight back"
        );
        assert!(beside.iter().any(|c| c.normal == -Vec3::X), "it struck him");
        // The local player is no snapshot entity: it clips as its own
        // capsule, and its own stream, started inside it, passes.
        let local = Victim {
            origin: Vec3::new(200.0, 0.0, 0.0),
            ..VICTIM
        };
        assert!(stream_reach(&[], Some(local), 7, nozzle) < 200.0 - 14.0);
        let inside = local.origin + Vec3::Z * 30.0;
        assert!(stream_reach(&[], Some(local), VICTIM.client, inside) > 500.0);
    }

    /// 0x30025da0.
    #[test]
    fn a_bounce_off_a_client_leaves_no_residue() {
        let world = vcod_common::collision::test_world(&[]);
        let left = |entity: u32| {
            let bodies = [standing(entity, 100.0)];
            let w = ChunkWorld {
                world: &world,
                bodies: &bodies,
                local: None,
                max_clients: 20,
            };
            let at = Vec3::new(0.0, 0.0, 30.0);
            let n = Nozzle {
                pos: at,
                eye: at,
                own_view: false,
                ..nozzle(7)
            };
            let mut f = FlameSystem::default();
            let mut now = 1000.0;
            while now < 1100.0 {
                f.step(now, 16.0, &[n], Vec3::ZERO, Some(&w));
                now += 16.0;
            }
            residues(&f).len()
        };
        assert_eq!(left(5), 0);
        assert!(left(40) > 0);
    }

    /// One residue's flames after a second of shedding.
    fn residue_flames(pos: Vec3, normal: Vec3) -> (FlameSystem, Chunk) {
        let world = vcod_common::collision::test_world(&[]);
        let r = residue(pos, normal, 1000.0, 3000.0, 1000.0);
        let mut f = FlameSystem {
            chunks: vec![r],
            ..FlameSystem::default()
        };
        let mut now = 1000.0;
        while now < 2000.0 {
            f.step(now, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
            now += 16.0;
        }
        (f, r)
    }

    /// 0x30027d10: `right` off a vertical normal's angles is -y.
    #[test]
    fn residue_flames_drift_along_the_face_and_rise() {
        // Where a chunk's box comes to rest on the floor.
        let (f, r) = residue_flames(Vec3::new(0.0, 0.0, 3.125), Vec3::Z);
        let flames: Vec<&Chunk> = f
            .chunks
            .iter()
            .filter(|c| c.kind == Kind::ResidueFlame)
            .collect();
        assert!(flames.len() > 5);
        assert!(flames.iter().all(|c| c.pos.x == r.pos.x && c.a8 == -20.2));
        assert!(flames.iter().any(|c| (c.pos.y - r.pos.y).abs() > 1.0));
        // The oldest have risen 20.2 * age^2 / 2 in 500 ms units: 40 to 68.
        let top = flames.iter().map(|c| c.pos.z).fold(f32::MIN, f32::max);
        assert!((35.0..70.0).contains(&(top - r.pos.z)), "{top}");

        let (f, r) = residue_flames(Vec3::new(500.0, 0.0, 40.0), -Vec3::X);
        let flames: Vec<&Chunk> = f
            .chunks
            .iter()
            .filter(|c| c.kind == Kind::ResidueFlame)
            .collect();
        assert!(flames.iter().all(|c| c.pos.x < r.pos.x));
        assert!(flames.iter().all(|c| (-27.3..=-25.3).contains(&c.a8)));
    }

    /// 0x30025da0, 0x30008390; the friction it then carries pins a speed above
    /// 2 at 60 (0x30023c30).
    #[test]
    fn a_bounced_residue_flame_slides_along_the_face_and_brakes_to_60() {
        use vcod_common::collision::synthetic_world;
        let world = synthetic_world(
            &[("textures/test/wall", CONTENTS_SOLID, 0)],
            &[(0, [100.0, -512.0, -64.0], [116.0, 512.0, 256.0])],
        );
        let mut f = FlameSystem::default();
        f.chunks.push(Chunk {
            dir: Vec3::new(1.0, 1.0, 0.0).normalize(),
            speed: 20.0,
            kind: Kind::ResidueFlame,
            ..fire(7, Vec3::new(97.0, 0.0, 40.0), 60.0, 1000.0, 5000.0)
        });
        let mut now = 1000.0;
        while f.chunks[0].dir.x > 0.0 && now < 2000.0 {
            f.step(now, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
            now += 16.0;
        }
        let c = f.chunks[0];
        assert_eq!(c.friction, 0.5);
        assert!(c.dir.y > 0.99 && c.dir.x < 0.0, "{:?}", c.dir);
        assert!((3.0..4.0).contains(&c.speed), "{}", c.speed);
        for _ in 0..3 {
            f.step(now, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
            now += 16.0;
        }
        assert_eq!(f.chunks[0].speed, 60.0);
        let head_on = clip_velocity(Vec3::X * 4.0, -Vec3::X);
        assert!(
            head_on.abs_diff_eq(Vec3::new(-0.4, 0.0, 0.0), 1e-5),
            "{head_on}"
        );
    }

    /// 0x30025da0 (19.3.4).
    #[test]
    fn a_chunk_meets_only_what_its_look_ahead_traced() {
        use vcod_common::collision::synthetic_world;
        let wall = |surface: u32| {
            synthetic_world(
                &[("textures/test/wall", CONTENTS_SOLID, surface)],
                &[(0, [100.0, -512.0, -64.0], [116.0, 512.0, 256.0])],
            )
        };
        let open = synthetic_world(
            &[("textures/test/wall", CONTENTS_SOLID, 0)],
            &[(0, [3000.0, -512.0, -64.0], [3016.0, 512.0, 256.0])],
        );
        let fast = Chunk {
            speed: START_SPEED,
            ..fire(7, Vec3::ZERO, 16.0, 0.0, LIFE_MS)
        };
        let run = |c: &mut Chunk, worlds: &[(&CollisionWorld, f64)]| {
            let mut last = None;
            for &(w, now) in worlds {
                move_chunk(c, now, Some(&bare(w)), &Streams::new(), &mut last);
            }
        };
        let solid = wall(0);
        // Traced in the open first: on through the wall until 191 ms.
        let mut c = fast;
        run(&mut c, &[(&open, 16.0), (&solid, 64.0), (&solid, 128.0)]);
        assert!(c.pos.x > 200.0 && c.dir == Vec3::X, "{} {}", c.pos, c.dir);
        assert!((c.seen_at - 191.0).abs() < 1e-9, "{}", c.seen_at);

        // Traced against it: placed on until the contact's time (some 54
        // ms in), then bounced at the contact.
        let mut c = fast;
        run(&mut c, &[(&solid, 16.0), (&solid, 48.0)]);
        assert!(c.pos.x < 98.0 && c.dir == Vec3::X, "{}", c.pos);
        assert!((50.0..60.0).contains(&c.seen_at), "{}", c.seen_at);
        run(&mut c, &[(&solid, 64.0)]);
        assert!(c.dir.x < 0.0 && c.speed < START_SPEED * 0.25, "{}", c.dir);
        assert!((97.5..98.0).contains(&c.pos.x), "{}", c.pos);
        assert_eq!((c.base, c.base_at), (c.pos, 64.0));
        assert_eq!(c.normal, Vec3::NEG_X);

        let mut c = fast;
        let noimpact = wall(SURF_NOIMPACT);
        run(
            &mut c,
            &[(&noimpact, 16.0), (&noimpact, 64.0), (&noimpact, 96.0)],
        );
        assert!(c.dir == Vec3::X && c.pos.x > 116.0, "{}", c.pos);
        assert_eq!(c.normal, Vec3::NEG_X);

        // 0x300260ff: a trace that starts in the wall stops it, though it would come out.
        let mut c = Chunk {
            speed: START_SPEED,
            ..fire(7, Vec3::new(110.0, 0.0, 0.0), 16.0, 0.0, LIFE_MS)
        };
        run(&mut c, &[(&solid, 16.0)]);
        assert_eq!((c.dir, c.speed), (Vec3::ZERO, 0.0), "{}", c.pos);
    }

    /// 0x300269e1; the eye at the origin looks along +x.
    #[test]
    fn the_sprite_add_pulls_the_views_own_chunks_in_and_lowers_one_off_a_ceiling() {
        let at = |pos: Vec3, size: f32, own: bool, normal: Vec3| {
            let c = Chunk {
                own,
                normal,
                ..fire(4, pos, size, 0.0, LIFE_MS)
            };
            sprite(&c, Vec3::ZERO, Vec3::X, &mut 0).map(|(p, r)| (p.to_array(), r))
        };
        let near = |got: Option<([f32; 3], f32)>, want: ([f32; 3], f32)| {
            let (p, r) = got.expect("drawn");
            let close = p.iter().zip(want.0).all(|(a, b)| (a - b).abs() < 1e-4);
            assert!(close && (r - want.1).abs() < 1e-4, "{p:?} {r} != {want:?}");
        };
        let ahead = Vec3::new(200.0, 0.0, 0.0);
        near(
            at(ahead, 40.0, false, Vec3::ZERO),
            ([200.0, 0.0, 2.2], 20.0),
        );
        near(at(ahead, 40.0, true, Vec3::ZERO), ([180.0, 0.0, 1.1], 18.0));
        near(
            at(ahead, 290.0, false, Vec3::ZERO),
            ([200.0, 0.0, 31.075], 145.0),
        );
        assert_eq!(at(Vec3::new(10.0, 0.0, 0.0), 40.0, true, Vec3::ZERO), None);
        assert_eq!(
            at(Vec3::new(-50.0, 0.0, 0.0), 40.0, false, Vec3::ZERO),
            None
        );
        let high = Vec3::new(200.0, 0.0, 100.0);
        near(
            at(high, 40.0, false, Vec3::NEG_Z),
            ([200.0, 0.0, 82.2], 20.0),
        );
        near(at(high, 40.0, false, Vec3::Z), ([200.0, 0.0, 102.2], 20.0));
        let slant = Vec3::new(0.6, 0.0, -0.8);
        near(at(high, 40.0, false, slant), ([200.0, 0.0, 86.2], 20.0));
    }

    /// The view along +x from the origin.
    const ALONG_X: SpriteView = SpriteView {
        eye: Vec3::ZERO,
        forward: Vec3::X,
    };

    /// 0x300290f5, 0x30026d8e.
    #[test]
    fn the_sprite_add_draws_51_near_chunks_a_frame_in_the_chain_walks_order() {
        let at = |place: usize, size: f32, chain: Option<u32>| Chunk {
            kind: if chain.is_some() {
                Kind::Stream
            } else {
                Kind::Trail
            },
            chain: chain.map(|id| (id, Vec2::ZERO, Vec3::ZERO)),
            ..fire(4, Vec3::new(100.0, place as f32, 0.0), size, 0.0, LIFE_MS)
        };
        let mut chunks = vec![at(0, 100.0, None), at(1, 120.0, Some(1))];
        chunks.extend((2..=53).map(|place| at(place, 120.0, None)));
        chunks.push(at(54, 120.0, Some(1)));
        let f = FlameSystem {
            chunks,
            ..FlameSystem::default()
        };
        let order = f.walk();
        assert_eq!(order[..4], [54, 1, 53, 52]);
        assert_eq!(order[order.len() - 2..], [2, 0]);
        let drawn: Vec<usize> = f
            .quads(500.0, &ALONG_X, false)
            .iter()
            .map(|q| ((q.verts[0][1] + q.verts[2][1]) / 2.0).round() as usize)
            .collect();
        let mut want = vec![54, 1];
        want.extend((5..=53).rev());
        want.push(0);
        assert_eq!(drawn, want);
    }

    /// `_ftol` (0x3006be3c) truncates.
    #[test]
    fn the_sprite_turns_by_the_rolls_whole_degrees_toward_zero() {
        let verts = |roll: f32| {
            let f = FlameSystem {
                chunks: vec![Chunk {
                    roll,
                    ..fire(4, Vec3::new(200.0, 0.0, 0.0), 40.0, 0.0, LIFE_MS)
                }],
                ..FlameSystem::default()
            };
            f.quads(500.0, &ALONG_X, false)[0].verts
        };
        assert_eq!(verts(30.9), verts(30.0));
        assert_eq!(verts(-30.9), verts(-30.0));
        assert_ne!(verts(30.0), verts(31.0));
    }

    /// A floor residue at `x` whose next flame is due at 1004 ms.
    fn residue_at(x: f32) -> Chunk {
        residue(Vec3::new(x, 0.0, 3.125), Vec3::Z, 900.0, 3000.0, 1004.0)
    }

    /// 0x30027db5, 0x3002562f.
    #[test]
    fn a_frames_births_take_their_place_from_their_parents_age() {
        let world = vcod_common::collision::test_world(&[]);
        let mut f = FlameSystem {
            chunks: vec![residue_at(100.0), residue_at(200.0)],
            ..FlameSystem::default()
        };
        f.step(1016.0, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
        let walked: Vec<f32> = f
            .walk()
            .into_iter()
            .map(|i| f.chunks[i])
            .filter(|c| c.kind == Kind::ResidueFlame)
            .map(|c| c.pos.x)
            .collect();
        assert_eq!(walked, [100.0, 200.0]);
    }

    /// 0x30028f18: by the 12 ms since its step, not by the frame's 16.
    #[test]
    fn a_residue_flame_grows_from_its_step_in_its_birth_frame() {
        let world = vcod_common::collision::test_world(&[]);
        let mut f = FlameSystem {
            chunks: vec![residue_at(100.0)],
            ..FlameSystem::default()
        };
        f.step(1016.0, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
        let flames: Vec<Chunk> = f
            .chunks
            .iter()
            .filter(|c| c.kind == Kind::ResidueFlame)
            .copied()
            .collect();
        let [c] = flames[..] else {
            panic!("{} flames", flames.len());
        };
        let want = c.size_max * 0.5 + c.size_max / RESIDUE_FLAME_LIFE_MS * 12.0;
        assert!((c.size - want).abs() < 1e-4, "{} != {want}", c.size);
        assert_eq!(c.moved, 1016.0);
    }

    /// 0x30025da0, 0x30025c35: at `+0xa8` -0.2 it rises `0.1 * age^2` in 500 ms
    /// units, 0.4 in its first second.
    #[test]
    fn a_residue_traces_its_climb_in_the_pass_order() {
        let world = vcod_common::collision::test_world(&[]);
        let floor = Vec3::new(0.0, 0.0, 3.125);
        let r = residue(floor, Vec3::Z, 1000.0, 3000.0, f64::INFINITY);
        let beside = Chunk {
            kind: Kind::Trail,
            a8: RESIDUE_SINK,
            ..fire(7, floor + Vec3::X, 16.0, 1000.0, 2000.0)
        };
        let mut f = FlameSystem {
            chunks: vec![beside, r],
            ..FlameSystem::default()
        };
        f.step(1016.0, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
        let (beside, r1) = (f.chunks[0], f.chunks[1]);
        let ahead = place(&r, 1016.0 + LOOK_AHEAD_MS);
        assert!(ahead.z > floor.z);
        assert!(r1.seen.abs_diff_eq(ahead, 1e-4), "{} {ahead}", r1.seen);
        assert_eq!(r1.seen_at, 1016.0 + LOOK_AHEAD_MS);
        assert_eq!((beside.seen, beside.seen_at), (r1.seen, r1.seen_at));

        let mut now = 1032.0;
        while now <= 2000.0 {
            f.step(now, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
            now += 16.0;
        }
        let [r] = residues(&f)[..] else {
            panic!("{} residues", residues(&f).len());
        };
        let rise = r.pos.z - floor.z;
        assert!((0.39..0.42).contains(&rise), "{rise}");
        assert_eq!((r.pos.x, r.pos.y), (0.0, 0.0));
    }

    /// 0x30027fcb: here the step's trace misses 175 ms past the step, so the
    /// flame traces nothing until then.
    #[test]
    fn a_residue_flame_keeps_the_look_ahead_of_its_step_move() {
        let world = vcod_common::collision::test_world(&[]);
        let r = Chunk {
            own: true,
            ..residue(Vec3::new(0.0, 0.0, 3.125), Vec3::Z, 1000.0, 3000.0, 1030.0)
        };
        let mut f = FlameSystem {
            chunks: vec![r],
            ..FlameSystem::default()
        };
        f.step(1040.0, 16.0, &[], Vec3::ZERO, Some(&bare(&world)));
        let flames: Vec<Chunk> = f
            .chunks
            .iter()
            .filter(|c| c.kind == Kind::ResidueFlame)
            .copied()
            .collect();
        let [flame] = flames[..] else {
            panic!("{} flames", flames.len());
        };
        let ahead = place(&r, 1030.0 + LOOK_AHEAD_MS);
        assert!(
            flame.seen.abs_diff_eq(ahead, 1e-4),
            "{} {ahead}",
            flame.seen
        );
        assert_eq!(flame.seen_at, 1030.0 + LOOK_AHEAD_MS);
        // The copy keeps the owner `+0x38` the sprite's pull reads.
        assert!(flame.own);
        let [r] = residues(&f)[..] else {
            panic!("{} residues", residues(&f).len());
        };
        assert_eq!((r.seen, r.seen_at), (flame.seen, 1040.0 + LOOK_AHEAD_MS));
    }

    /// 0x300281a1, 0x30025d0c: it passes entity 0x3fe, not its owner. A trail
    /// flame passes both.
    #[test]
    fn a_residue_flame_strikes_its_owners_body() {
        let open = vcod_common::collision::test_world(&[]);
        let flown = |flame: Chunk, world: &CollisionWorld, bodies: &[Body], local| {
            let w = ChunkWorld {
                world,
                bodies,
                local,
                max_clients: 64,
            };
            let mut c = Chunk {
                speed: 200.0,
                ..flame
            };
            let mut last = None;
            for k in 1..=12 {
                move_chunk(
                    &mut c,
                    16.0 * f64::from(k),
                    Some(&w),
                    &Streams::new(),
                    &mut last,
                );
            }
            (c.dir.x < 0.0, c.kind)
        };
        let flame = |kind| Chunk {
            kind,
            ..fire(7, Vec3::new(160.0, 0.0, 30.0), 16.0, 0.0, 5000.0)
        };
        let (residue, trail) = (flame(Kind::ResidueFlame), flame(Kind::Trail));
        let body = [standing(7, 200.0)];
        assert!(flown(residue, &open, &body, None).0);
        assert!(!flown(trail, &open, &body, None).0);
        let local = Some(Victim {
            client: 7,
            origin: Vec3::new(200.0, 0.0, 0.0),
            ..VICTIM
        });
        assert!(flown(residue, &open, &[], local).0);
        assert!(!flown(trail, &open, &[], local).0);

        // 0x3002631f..0x3002655e: what it strikes first says whether it still burns.
        let wall = |surface: u32| {
            vcod_common::collision::synthetic_world(
                &[("textures/test/wall", CONTENTS_SOLID, surface << 20)],
                &[(0, [184.0, -512.0, -64.0], [200.0, 512.0, 256.0])],
            )
        };
        let (brick, snow) = (wall(2), wall(19));
        let bounced = Chunk {
            struck: true,
            ..residue
        };
        for (what, flame, world, bodies, want) in [
            ("a wall", residue, &brick, &[][..], Kind::SpentFlame),
            ("a player", residue, &open, &body[..], Kind::ResidueFlame),
            ("snow", residue, &snow, &[], Kind::ResidueFlame),
            ("a second face", bounced, &brick, &[], Kind::ResidueFlame),
        ] {
            assert_eq!(flown(flame, world, bodies, None), (true, want), "{what}");
        }
    }

    /// 0x300255d8.
    #[test]
    fn a_full_pool_hands_out_no_chunk() {
        let nozzles: Vec<Nozzle> = (0..64)
            .map(|owner| Nozzle {
                own_view: false,
                pos: Vec3::new(0.0, owner as f32 * 64.0, 0.0),
                ..nozzle(owner)
            })
            .collect();
        let mut f = FlameSystem::default();
        let mut most = 0;
        for frame in 1..=100 {
            f.step(f64::from(frame) * 16.0, 16.0, &nozzles, Vec3::ZERO, None);
            most = most.max(f.chunks.len());
        }
        assert!((7000..=MAX_CHUNKS).contains(&most), "{most}");
    }

    /// 0x30027db5. Of two that strike in one frame the older comes inside its
    /// owner's 100 ms.
    #[test]
    fn the_move_pass_walks_the_pool_newest_first() {
        use vcod_common::collision::synthetic_world;
        let chunk = |y: f32| Chunk {
            speed: START_SPEED,
            struck: false,
            ..fire(7, Vec3::new(0.0, y, 0.0), 16.0, 0.0, LIFE_MS)
        };
        let wall_at = |x: f32| {
            synthetic_world(
                &[("textures/test/wall", CONTENTS_SOLID, 0)],
                &[(0, [x, -512.0, -64.0], [x + 16.0, 512.0, 256.0])],
            )
        };
        let open = wall_at(3000.0);
        let mut f = FlameSystem {
            chunks: vec![chunk(0.0), chunk(1.0)],
            ..FlameSystem::default()
        };
        f.step(16.0, 16.0, &[], Vec3::ZERO, Some(&bare(&open)));
        let (older, newer) = (f.chunks[0], f.chunks[1]);
        assert!(
            (newer.seen.x - 0.191 * START_SPEED).abs() < 1e-3,
            "{}",
            newer.seen
        );
        assert_eq!((older.seen, newer.seen.y), (newer.seen, 1.0));
        assert_eq!(older.seen_at, 16.0 + LOOK_AHEAD_MS);

        let wall = wall_at(100.0);
        let mut f = FlameSystem {
            chunks: vec![chunk(0.0), chunk(40.0)],
            ..FlameSystem::default()
        };
        for now in [16.0, 32.0, 48.0, 64.0] {
            f.step(now, 16.0, &[], Vec3::ZERO, Some(&bare(&wall)));
        }
        assert!(f.chunks.iter().all(|c| c.dir.x < 0.0));
        let [r] = residues(&f)[..] else {
            panic!("{} residues", residues(&f).len());
        };
        assert_eq!(r.pos.y, 40.0);
    }

    /// 0x30026db1, 0x3004a200.
    #[test]
    fn the_sprite_quad_rolls_as_angle_vectors_does() {
        let (p, y, r) = (20f32.to_radians(), 30f32.to_radians(), 50f32.to_radians());
        let forward = Vec3::new(p.cos() * y.cos(), p.cos() * y.sin(), -p.sin());
        let right0 = Vec3::new(y.sin(), -y.cos(), 0.0);
        let up0 = Vec3::new(p.sin() * y.cos(), p.sin() * y.sin(), p.cos());
        let right = right0 * r.cos() - up0 * r.sin();
        let up = up0 * r.cos() + right0 * r.sin();
        let eye = Vec3::new(10.0, -20.0, 30.0);
        let pos = eye + forward * 300.0;
        let f = FlameSystem {
            chunks: vec![Chunk {
                roll: 50.7,
                ..fire(4, pos, 40.0, 0.0, LIFE_MS)
            }],
            ..FlameSystem::default()
        };
        let q = &f.quads(500.0, &SpriteView { eye, forward }, false)[0];
        // Radius 20, raised 0.55 * 20 - 8.8.
        let centre = pos + Vec3::Z * 2.2;
        for (i, (s, t)) in [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)]
            .into_iter()
            .enumerate()
        {
            let want = centre + (right * (2.0 * s - 1.0) + up * (2.0 * t - 1.0)) * 20.0;
            let got = Vec3::from(q.verts[i]);
            assert!(got.abs_diff_eq(want, 1e-3), "corner {i}: {got} != {want}");
            assert_eq!(q.uvs[i], [s, t]);
        }
    }

    /// 0x300272b0.
    #[test]
    fn the_chain_draw_merges_overlapping_chunks_and_drops_the_tail_behind_a_dead_one() {
        let link = |chain: u32, x: f32, size: f32, born: f64, life: f32| Chunk {
            chain: Some((chain, Vec2::ZERO, Vec3::ZERO)),
            drawn: false,
            ..fire(5, Vec3::new(x, 0.0, 0.0), size, born, life)
        };
        // Oldest first, as laid.
        let mut f = FlameSystem {
            chunks: vec![
                link(1, 203.0, 100.0, 950.0, LIFE_MS),
                link(1, 200.0, 100.0, 980.0, LIFE_MS),
                link(1, 0.0, 120.0, 990.0, LIFE_MS),
                link(1, 10.0, 100.0, 1000.0, LIFE_MS),
                link(2, 500.0, 50.0, 0.0, 2000.0),
                link(2, 600.0, 50.0, 100.0, 100.0),
                link(2, 700.0, 50.0, 500.0, 2000.0),
            ],
            ..FlameSystem::default()
        };
        f.draw_chains(1010.0, Vec3::ZERO);
        let left: Vec<_> = f
            .chunks
            .iter()
            .map(|c| (c.chain.unwrap().0, c.pos.x, c.size, c.born, c.drawn))
            .collect();
        assert_eq!(
            left,
            [
                (1, 203.0, 100.0, 950.0, true),
                (1, 200.0, 100.0, 980.0, true),
                (1, 0.0, 120.0, 990.0, true),
                (2, 700.0, 50.0, 500.0, true),
            ]
        );
    }

    /// 0x300274d2, 0x3002761e. The newest's age from its own birth is 0.
    #[test]
    fn another_bodys_live_stream_skips_a_chunk_hidden_behind_the_last_drawn() {
        let drawn = |own: bool| {
            let link = |pos: Vec3, born: f64| Chunk {
                chain: Some((3, Vec2::ZERO, Vec3::ZERO)),
                own,
                drawn: false,
                ..fire(6, pos, 40.0, born, LIFE_MS)
            };
            let mut f = FlameSystem {
                frame: 9,
                ..FlameSystem::default()
            };
            f.owners.insert(
                6,
                Owner {
                    last_emit: 1010.0,
                    last_fire: 1010.0,
                    pos: Vec3::ZERO,
                    chain: 3,
                    aim: Vec2::ZERO,
                    fired_frame: 9,
                    vel: Vec3::ZERO,
                    run_ms: 0.0,
                    turn_rate: 0.0,
                },
            );
            f.chunks = vec![
                link(Vec3::new(100.0, 30.0, 0.0), 910.0),
                link(Vec3::new(101.0, 0.0, 0.0), 940.0),
                link(Vec3::new(100.0, 0.0, 0.0), 970.0),
                link(Vec3::new(0.0, 0.0, 0.0), 1010.0),
            ];
            f.draw_chains(1010.0, Vec3::ZERO);
            f.chunks.iter().map(|c| c.drawn).collect::<Vec<_>>()
        };
        assert_eq!(drawn(false), [true, false, true, false]);
        assert_eq!(drawn(true), [true, true, true, false]);
    }

    /// 0x30026b08, 0x30026c53.
    #[test]
    fn smoke_fades_by_a_tent_of_its_life_and_a_residue_flame_greys_up() {
        let bytes = |c: [f32; 4]| c.map(|v| (v * 255.0).round() as u8);
        for halve in [false, true] {
            let smoke = |frac| bytes(colour(Kind::Smoke(1), frac, halve));
            assert_eq!(smoke(0.25), [97, 93, 85, 19]);
            assert_eq!(smoke(0.5), [97, 93, 85, 38]);
            assert_eq!(smoke(0.75), [58, 56, 51, 19]);
        }
        let rest = |kind, frac, halve| bytes(colour(kind, frac, halve));
        assert_eq!(rest(Kind::ResidueFlame, 0.25, false), [127, 127, 127, 255]);
        assert_eq!(rest(Kind::ResidueFlame, 0.7, false), [255; 4]);
        assert_eq!(colour(Kind::Stream, 0.3, false), [1.0; 4]);
        assert_eq!(rest(Kind::ResidueFlame, 0.25, true), [63, 63, 63, 255]);
        assert_eq!(rest(Kind::ResidueFlame, 0.7, true), [127, 127, 127, 255]);
        assert_eq!(rest(Kind::Stream, 0.3, true), [127, 127, 127, 255]);
        assert_eq!(rest(Kind::Trail, 0.3, true), [127, 127, 127, 255]);
    }
}
