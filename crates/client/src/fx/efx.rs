//! Parser for CoD's `.efx` particle-script text. Curves are parsed, not
//! evaluated; that is `fx::sim`. Grammar and defaults: `docs/research/efx-grammar.md`.

use glam::Vec3;
use std::sync::Arc;
use vcod_cod2::efx::{Group, MAX_PRIMITIVES, Value, attr, parse_tree, range, range3, spawn};
use vcod_common::asset_source::{Asset, AssetSource};
use vcod_common::game::Game;
use vcod_common::text::atoi_msvc;

pub struct Effect {
    pub emitters: Vec<Emitter>,
}

/// In the source game's dialect, a CoD2 install's through
/// [`crate::fx::cod2::load`]. Uncached: `FxSystem` keeps its own cache.
impl Asset for Effect {
    fn find(src: &dyn AssetSource, path: &str) -> anyhow::Result<Self> {
        let Some(bytes) = src.read(&chained_path(path)) else {
            anyhow::bail!("not found");
        };
        if src.game() != Game::Cod1 {
            return crate::fx::cod2::load(src, path).map_err(anyhow::Error::msg);
        }
        // CoDMP.exe 0x4930cf, CoDUOMP.exe 0x4a682d.
        if bytes.len() >= 0xffff {
            anyhow::bail!("file too large");
        }
        let effect = parse(&bytes);
        let unknown = effect.emitters.iter().flat_map(|em| &em.unknown_keys);
        let unknown: Vec<_> = unknown.collect();
        if !unknown.is_empty() {
            log::debug!("fx {path}: unknown keys {unknown:?}");
        }
        Ok(effect)
    }
}

/// Uniform-random scalar range; one value in the file means b == a.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct R1 {
    pub a: f32,
    pub b: f32,
}

#[cfg(test)]
impl R1 {
    pub(crate) fn fixed(v: f32) -> R1 {
        R1 { a: v, b: v }
    }
}

/// Vec3 range: 3 values = fixed, 6 = min/max corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct R3 {
    pub a: [f32; 3],
    pub b: [f32; 3],
}

#[cfg(test)]
impl R3 {
    pub(crate) fn fixed(v: [f32; 3]) -> R3 {
        R3 { a: v, b: v }
    }
}

/// Which part of a channel's life its `parm` marks (grammar doc R3).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum RampMode {
    #[default]
    None,
    /// `start` until `parm` percent of the life, then towards `end`.
    NonLinear,
    /// `end` reached at `parm` percent of the life.
    Clamp,
    /// A cosine between the two.
    Wave,
}

/// How a channel runs from `start` to `end`: its `flags` and `parm`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ramp {
    pub linear: bool,
    /// Scaled by a new random share every frame.
    pub random: bool,
    pub mode: RampMode,
    pub parm: R1,
}

impl Ramp {
    /// No flags: `start` for the whole life.
    pub const HOLD: Ramp = Ramp {
        linear: false,
        random: false,
        mode: RampMode::None,
        parm: R1 { a: 0.0, b: 0.0 },
    };
    pub const LINEAR: Ramp = Ramp {
        linear: true,
        ..Ramp::HOLD
    };
}

#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    pub start: R1,
    pub end: R1,
    pub ramp: Ramp,
}

#[cfg(test)]
impl Curve {
    pub(crate) fn fixed(v: f32) -> Curve {
        Curve {
            start: R1::fixed(v),
            end: R1::fixed(v),
            ramp: Ramp::HOLD,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CurveV3 {
    pub start: R3,
    pub end: R3,
    pub ramp: Ramp,
}

/// A block's keyword, as CoD1 spells it (CoD2's [`vcod_cod2::efx::Kind`]
/// maps onto it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    Particle,
    OrientedParticle,
    Cylinder,
    Cloud,
    Decal,
    Tail,
    Line,
    Light,
    Emitter,
    FxRunner,
    Sound,
    CameraShake,
    Flash,
    /// A keyword vcod does not draw, as written.
    #[default]
    Other,
}

impl Kind {
    /// The block keyword in any letter case (CoDMP.exe 0x4931b0); anything unknown is
    /// [`Kind::Other`].
    pub fn parse(word: &str) -> Kind {
        match word.to_ascii_lowercase().as_str() {
            "particle" => Kind::Particle,
            "orientedparticle" => Kind::OrientedParticle,
            "cylinder" => Kind::Cylinder,
            "decal" => Kind::Decal,
            "tail" => Kind::Tail,
            "line" => Kind::Line,
            "light" => Kind::Light,
            "emitter" => Kind::Emitter,
            "fxrunner" => Kind::FxRunner,
            "sound" => Kind::Sound,
            "camerashake" => Kind::CameraShake,
            "flash" => Kind::Flash,
            _ => Kind::Other,
        }
    }
}

impl From<vcod_cod2::efx::Kind> for Kind {
    fn from(k: vcod_cod2::efx::Kind) -> Kind {
        use vcod_cod2::efx::Kind as K;
        match k {
            K::Particle => Kind::Particle,
            K::Line => Kind::Line,
            K::Tail => Kind::Tail,
            K::Cylinder => Kind::Cylinder,
            K::Emitter => Kind::Emitter,
            K::Decal => Kind::Decal,
            K::OrientedParticle => Kind::OrientedParticle,
            K::FxRunner => Kind::FxRunner,
            K::Light => Kind::Light,
            K::CameraShake => Kind::CameraShake,
            K::Flash => Kind::Flash,
            K::Cloud => Kind::Cloud,
        }
    }
}

/// United Offensive's flags on how an element slows down, as its templates hold them (grammar doc
/// R14).
pub mod brake {
    pub const CLAMP_VELOCITY_X: u32 = 0x1;
    pub const CLAMP_VELOCITY_Y: u32 = 0x2;
    pub const CLAMP_VELOCITY_Z: u32 = 0x4;
    pub const CLAMP_ROTATION: u32 = 0x8;
    pub const OPPOSITE_ACCEL: u32 = 0x40000;
    pub const OPPOSITE_ROTATION: u32 = 0x80000;
}

/// CoD1's top-level `flags` tokens (grammar doc 3): name, CoD2's attribute bits, [`brake`] bits.
/// Retail parses and ignores `expensivePhysics` (R9).
const FLAG_BITS: [(&str, u32, u32); 17] = [
    ("useAlpha", attr::USE_ALPHA, 0),
    ("emitFx", attr::EMIT_FX, 0),
    ("relative", attr::RELATIVE, 0),
    ("usePhysics", attr::USE_PHYSICS, 0),
    ("impactKills", attr::IMPACT_KILLS, 0),
    ("useModel", attr::USE_MODEL, 0),
    ("useBBox", attr::USE_BBOX, 0),
    ("impactFx", attr::IMPACT_FX, 0),
    ("depthHack", attr::DEPTH_HACK, 0),
    ("deathFx", attr::DEATH_FX, 0),
    ("setShaderTime", attr::SET_SHADER_TIME, 0),
    ("expensivePhysics", 0, 0),
    ("clampVelocity", 0, 0x7),
    ("clampVelocityX", 0, brake::CLAMP_VELOCITY_X),
    ("clampVelocityY", 0, brake::CLAMP_VELOCITY_Y),
    ("clampVelocityZ", 0, brake::CLAMP_VELOCITY_Z),
    ("clampRotation", 0, brake::CLAMP_ROTATION),
];

/// CoD1's `spawnFlags` tokens (grammar doc 3): name, attribute bits, spawn
/// bits, [`brake`] bits. In CoD2's layout `absoluteVel` and `absoluteAccel` are attribute bits
/// too.
const SPAWN_BITS: [(&str, u32, u32, u32); 12] = [
    ("orgOnCylinder", 0, spawn::ORG_ON_CYLINDER, 0),
    ("axisFromSphere", 0, spawn::AXIS_FROM_SPHERE, 0),
    ("evenDistribution", 0, spawn::EVEN_DISTRIBUTION, 0),
    ("rgbComponentInterpolation", 0, 0, 0),
    ("orgOnSphere", 0, spawn::ORG_ON_SPHERE, 0),
    ("absoluteAccel", attr::ABSOLUTE_VEL2, 0, 0),
    ("cheapOrgCalc", 0, spawn::CHEAP_ORG_CALC, 0),
    ("absoluteVel", attr::ABSOLUTE_VEL, 0, 0),
    ("randrotaroundfwd", 0, spawn::RAND_ROT_AROUND_FWD, 0),
    ("affectedByWind", attr::AFFECTED_BY_WIND, 0, 0),
    ("oppositeAccel", 0, 0, brake::OPPOSITE_ACCEL),
    ("oppositeRotation", 0, 0, brake::OPPOSITE_ROTATION),
];

/// The farthest a `useBBox` box reaches from its particle on any axis, units:
/// a pool of wider ones traces the whole map every frame.
const MAX_BBOX: f32 = 128.0;

/// What a `useBBox` element traces, `[min, max]`: a box turned inside out or
/// past [`MAX_BBOX`] is the point an element without the flag traces.
pub fn trace_box(flags: u32, [min, max]: [Vec3; 2]) -> [Vec3; 2] {
    let fits = min.cmple(max).all()
        && min.cmpge(Vec3::splat(-MAX_BBOX)).all()
        && max.cmple(Vec3::splat(MAX_BBOX)).all();
    if flags & attr::USE_BBOX != 0 && fits {
        [min, max]
    } else {
        [Vec3::ZERO; 2]
    }
}

#[derive(Clone, Debug)]
pub struct Emitter {
    pub kind: Kind,
    pub name: Option<String>,
    /// `flags` (and CoD1's `spawnFlags` `absoluteVel`, `absoluteAccel`) as
    /// CoD2's attribute bits ([`attr`]).
    pub flags: u32,
    /// `spawnFlags` as CoD2's spawn bits ([`spawn`]).
    pub spawn_flags: u32,
    /// [`brake`] bits.
    pub brakes: u32,
    pub count: R1,
    pub life: R1,  // ms
    pub delay: R1, // ms
    pub radius: R1,
    pub height: R1,
    pub origin: R3, // offset from the trigger point
    /// `Line` only: its other end, offset from the trigger point.
    pub origin2: R3,
    pub velocity: R3,
    pub accel: R3,
    pub gravity: R1,        // units/sec^2, on z
    pub wind: R1,           // percent of the level's, under `affectedByWind`
    pub rotation: R1,       // degrees
    pub rotation_delta: R1, // degrees per 100 ms
    /// Where `brakes` stops the velocity, units/s, and the spin, as `rotation_delta`; what the spin
    /// gains in a second.
    pub velocity_clamp: R3,
    pub rotation_clamp: R1,
    pub rotation_accel: R1,
    pub cullrange: f32, // 0 = never culled
    /// `Emitter` only: initial euler angles and their rate, degrees and
    /// degrees per 100 ms (grammar doc R9).
    pub angle: R3,
    pub angle_delta: R3,
    /// Restitution. `Some` means physics whatever `flags` says (R7, R9).
    pub bounce: Option<R1>,
    /// `min` and `max`, the box a physics element traces, through [`trace_box`].
    pub bbox: [Vec3; 2],
    /// United Offensive's `CameraShake` strength. Retail parses it into
    /// `bounce`'s slot (CoDUOMP.exe 0x4ac0c0); stock files write `bounce`
    /// first, so this one wins.
    pub intensity: Option<R1>,
    /// `Emitter` debris, `xmodel/...` paths.
    pub models: Vec<Arc<str>>,
    /// Effects a physics particle plays where it hits; the list turns on
    /// `usePhysics` and `impactFx` (R9). Named, as the lists below, by [`chained_path`].
    pub impact_fx: Vec<Arc<str>>,
    /// `Emitter` only: effects it plays every `density` units along its path;
    /// the list turns on `emitFx` (R10).
    pub emit_fx: Vec<Arc<str>>,
    /// Effects played where the life runs out; the list turns on `deathFx`
    /// (R10).
    pub death_fx: Vec<Arc<str>>,
    /// `FxRunner` only: the effects it starts (R10).
    pub play_fx: Vec<Arc<str>>,
    /// `Emitter` only: units between two `emitfx` plays, and the jitter
    /// on that spacing, both in units (R10).
    pub density: R1,
    pub variance: R1,
    pub size: Curve,
    /// `nonUniformScale`'s vertical half-extent (grammar doc R4); read only
    /// when [`Self::non_uniform_scale`] is set.
    pub size2: Curve,
    /// `nonUniformScale`: `atol` of its value, non-zero on (CoDMP.exe
    /// 0x49d8b0, template `+0xc0`).
    pub non_uniform_scale: bool,
    pub length: Curve,
    pub alpha: Curve,
    pub rgb: CurveV3,
    /// Shared with every particle and quad drawn from them.
    pub shaders: Vec<Arc<str>>,
    pub sounds: Vec<String>,
    pub unknown_keys: Vec<String>,
    /// A CoD2 element's channels (`fx::cod2`); `None` for a CoD1 file.
    pub cod2: Option<Arc<crate::fx::cod2::Element>>,
    /// A CoD4 element's `effectEmitted` spacing: any type plays
    /// [`Self::emit_fx`] along the path it moved (docs/research/cod4-effects.md
    /// 15).
    pub cod4_emit: Option<Cod4Emit>,
    /// A CoD4 trail element (type 3; cod4-effects.md 16).
    pub cod4_trail: Option<crate::fx::cod4_trail::TrailDef>,
    /// The frame a CoD4 element moves in, a model's angles turn in and an
    /// oriented sprite lies in (cod4-effects.md 3, 9, 9.1).
    pub cod4_frame: Option<Cod4Frame>,
    /// A CoD4 physics model element (flag 0x8000000): played as a body through
    /// [`crate::fx::sim::FxSystem::take_phys_plays`], it spawns no particle
    /// (cod4-effects.md 9.1.1).
    pub cod4_phys: bool,
    /// CoD4's delayed elements age from their due time.
    pub cod4: bool,
    /// How much a CoD4 element takes of the light where its effect starts, 0..1
    /// (`FxElemDef` +0xf9, cod4-effects.md 19).
    pub light_frac: f32,
    /// A CoD4 element's sort order (`FxElemDef` +0xf8), then the mean of its effect's
    /// (cod4-effects.md 20).
    pub sort_order: [u8; 2],
}

/// The frame a CoD4 element moves, lies and turns in: 0x4a5d30's by the
/// element's run bits (`FxElemDef` flags 0xc0, cod4-effects.md 9.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cod4Frame {
    /// Run bits 0: the world's axes.
    World,
    /// 0x40 and 0x80: the effect's, as it spawned or as it stands.
    Effect,
    /// 0xc0: a frame on the spawn offset's direction, built as a sphere
    /// offset's (spawn bits 0x10) or as any other's.
    Offset { sphere: bool },
}

/// `FX_ProcessEmitting`'s spacing: an element draws `dist` once, adds
/// `variance_base`, and each play adds a fresh share of `variance_amp`;
/// units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cod4Emit {
    pub dist: R1,
    pub variance_base: f32,
    pub variance_amp: f32,
}

impl Default for Emitter {
    /// Defaults for keys absent from the file, as the template initializer writes them
    /// (CoDMP.exe 0x49a460, grammar doc R7).
    fn default() -> Self {
        let zero1 = R1 { a: 0.0, b: 0.0 };
        let one = R1 { a: 1.0, b: 1.0 };
        let hold = Curve {
            start: one,
            end: one,
            ramp: Ramp::HOLD,
        };
        let zero3 = R3 {
            a: [0.0; 3],
            b: [0.0; 3],
        };
        Emitter {
            kind: Kind::Other,
            name: None,
            flags: 0,
            spawn_flags: 0,
            brakes: 0,
            count: one,
            life: one,
            delay: zero1,
            // Only read under the orgOnSphere/orgOnCylinder spawnFlags.
            radius: one,
            height: one,
            origin: zero3,
            origin2: zero3,
            velocity: zero3,
            accel: zero3,
            gravity: zero1,
            wind: zero1,
            rotation: zero1,
            rotation_delta: zero1,
            velocity_clamp: zero3,
            rotation_clamp: zero1,
            rotation_accel: zero1,
            cullrange: 0.0,
            angle: zero3,
            angle_delta: zero3,
            bounce: None,
            bbox: [Vec3::ZERO; 2],
            intensity: None,
            models: Vec::new(),
            impact_fx: Vec::new(),
            emit_fx: Vec::new(),
            death_fx: Vec::new(),
            play_fx: Vec::new(),
            density: R1 { a: 10.0, b: 10.0 },
            variance: one,
            size: hold.clone(),
            size2: hold.clone(),
            non_uniform_scale: false,
            length: hold.clone(),
            alpha: hold,
            rgb: CurveV3 {
                start: R3 {
                    a: [1.0; 3],
                    b: [1.0; 3],
                },
                end: R3 {
                    a: [1.0; 3],
                    b: [1.0; 3],
                },
                ramp: Ramp::HOLD,
            },
            shaders: Vec::new(),
            sounds: Vec::new(),
            unknown_keys: Vec::new(),
            cod2: None,
            cod4_emit: None,
            cod4_trail: None,
            cod4_frame: None,
            cod4_phys: false,
            cod4: false,
            light_frac: 0.0,
            sort_order: [0; 2],
        }
    }
}

/// `sscanf("%f %f")` into `slot`, one number for both ends. A value with none, here and in [`r3`],
/// leaves the key's default (CoDMP.exe 0x49b5f0 and its siblings).
fn r1(slot: &mut R1, s: &str) {
    if let Some((a, b)) = range(s) {
        *slot = R1 { a, b };
    }
}

/// Three numbers for both corners, or six (0x49b360).
fn r3(slot: &mut R3, s: &str) {
    if let Some(v) = range3(s) {
        *slot = R3 {
            a: v.map(|r| r.0),
            b: v.map(|r| r.1),
        };
    }
}

fn some_r1(s: &str) -> Option<R1> {
    range(s).map(|(a, b)| R1 { a, b })
}

/// The keys of a curve group (0x49d040 and its siblings): a key it lacks
/// leaves the curve's default, which `start` and `end` share (grammar doc R7).
fn curve<T>(
    g: &Group,
    (start, end, ramp): (&mut T, &mut T, &mut Ramp),
    read: fn(&mut T, &str),
    unknown: &mut Vec<String>,
) {
    for (key, value) in &g.pairs {
        let text = first(value);
        match key.to_ascii_lowercase().as_str() {
            "start" => read(start, text),
            "end" => read(end, text),
            "flags" | "flag" => curve_flags(ramp, text),
            "parm" | "parms" => r1(&mut ramp.parm, text),
            _ => unknown.push(key.clone()),
        }
    }
}

/// A curve's flag words (CoDMP.exe 0x49b3e0): each ORs its bits in, `clamp`'s are `nonlinear`'s and
/// `wave`'s together, and a line with any other word sets none.
fn curve_flags(ramp: &mut Ramp, text: &str) {
    let mut to = *ramp;
    let mut nonlinear = matches!(ramp.mode, RampMode::NonLinear | RampMode::Clamp);
    let mut wave = matches!(ramp.mode, RampMode::Wave | RampMode::Clamp);
    for w in text.split_ascii_whitespace().take(MAX_CURVE_FLAGS) {
        match w.to_ascii_lowercase().as_str() {
            "linear" => to.linear = true,
            "random" => to.random = true,
            "nonlinear" => nonlinear = true,
            "wave" => wave = true,
            "clamp" => (nonlinear, wave) = (true, true),
            _ => return,
        }
    }
    to.mode = match (nonlinear, wave) {
        (true, true) => RampMode::Clamp,
        (true, false) => RampMode::NonLinear,
        (false, true) => RampMode::Wave,
        (false, false) => RampMode::None,
    };
    *ramp = to;
}

/// How many words `sscanf` reads of a block's `flags` (0x49bb30, 0x49be30) and a curve's
/// (0x49b3e0).
const MAX_FLAGS: usize = 7;
const MAX_CURVE_FLAGS: usize = 4;

/// What a value key reads: its line, or the first entry of a list.
fn first(v: &Value) -> &str {
    match v {
        Value::Text(t) => t,
        Value::List(items) => items.first().map_or("", String::as_str),
    }
}

/// What a list key reads: its entries, or the one value on its line.
fn entries(v: &Value) -> impl Iterator<Item = &String> {
    let one = match v {
        Value::Text(t) => std::slice::from_ref(t),
        Value::List(items) => items.as_slice(),
    };
    one.iter().filter(|e| !e.is_empty())
}

fn chained(v: &Value) -> impl Iterator<Item = Arc<str>> {
    entries(v).map(|e| chained_path(e).into())
}

/// One `key value` line or list of a block (0x49d8b0). A repeated list or flag key adds to the
/// one before.
fn key_value(em: &mut Emitter, key: &str, value: &Value) {
    let text = first(value);
    match key.to_ascii_lowercase().as_str() {
        "name" => em.name = Some(text.to_string()),
        "flags" | "flag" => {
            for v in text.split_ascii_whitespace().take(MAX_FLAGS) {
                match FLAG_BITS.iter().find(|(n, ..)| n.eq_ignore_ascii_case(v)) {
                    Some((_, a, b)) => {
                        em.flags |= a;
                        em.brakes |= b;
                    }
                    None => em.unknown_keys.push(v.to_string()),
                }
            }
        }
        "spawnflags" | "spawnflag" => {
            for v in text.split_ascii_whitespace().take(MAX_FLAGS) {
                match SPAWN_BITS.iter().find(|(n, ..)| n.eq_ignore_ascii_case(v)) {
                    Some((_, a, s, b)) => {
                        em.flags |= a;
                        em.spawn_flags |= s;
                        em.brakes |= b;
                    }
                    None => em.unknown_keys.push(v.to_string()),
                }
            }
        }
        "count" => r1(&mut em.count, text),
        "life" => r1(&mut em.life, text),
        "delay" => r1(&mut em.delay, text),
        "radius" => r1(&mut em.radius, text),
        "height" => r1(&mut em.height, text),
        "velocity" | "vel" => r3(&mut em.velocity, text),
        "acceleration" | "accel" => r3(&mut em.accel, text),
        "gravity" => r1(&mut em.gravity, text),
        "rotation" => r1(&mut em.rotation, text),
        "rotationdelta" => r1(&mut em.rotation_delta, text),
        "velocityclamp" => r3(&mut em.velocity_clamp, text),
        "rotationclamp" => r1(&mut em.rotation_clamp, text),
        "rotationaccel" => r1(&mut em.rotation_accel, text),
        "cullrange" => em.cullrange = atoi_msvc(text) as f32,
        "origin" => r3(&mut em.origin, text),
        "origin2" => r3(&mut em.origin2, text),
        "angle" | "angles" => r3(&mut em.angle, text),
        "angledelta" => r3(&mut em.angle_delta, text),
        "bounce" => em.bounce = some_r1(text).or(em.bounce),
        k @ ("min" | "max") => {
            if let Some(v) = range3(text) {
                em.bbox[usize::from(k == "max")] = v.map(|r| r.1).into();
                em.flags |= attr::USE_BBOX | attr::USE_PHYSICS;
            }
        }
        "intensity" => em.intensity = some_r1(text).or(em.intensity),
        "density" => r1(&mut em.density, text),
        "variance" => r1(&mut em.variance, text),
        "nonuniformscale" => em.non_uniform_scale = atoi_msvc(text) != 0,
        "wind" => r1(&mut em.wind, text),
        "shaders" | "shader" => (em.shaders).extend(entries(value).map(|e| e.as_str().into())),
        "sounds" | "sound" => em.sounds.extend(entries(value).cloned()),
        "models" | "model" => (em.models).extend(entries(value).map(|e| e.as_str().into())),
        "impactfx" => em.impact_fx.extend(chained(value)),
        "emitfx" => em.emit_fx.extend(chained(value)),
        "deathfx" => em.death_fx.extend(chained(value)),
        "playfx" => em.play_fx.extend(chained(value)),
        _ => em.unknown_keys.push(key.to_string()),
    }
}

/// The file a chained-effect list entry (`impactfx`, `emitfx`, `deathfx`,
/// `playfx`) names. Entries are registered up to their first `.` and read
/// back as `.efx` (CoDMP.exe 0x492eb0, grammar doc R9).
pub fn chained_path(name: &str) -> String {
    let stem = name.split('.').next().unwrap_or(name);
    format!("{stem}.efx")
}

/// The file as `CFxScheduler` reads it (CoDMP.exe 0x492f50..0x49341c, grammar doc R12). It
/// refuses no text: a value it cannot read leaves the key's default, a block of an unknown kind is
/// passed over, and a syntax error loses only what follows it.
pub fn parse(text: &[u8]) -> Effect {
    let (tree, _) = parse_tree(text);
    let blocks = (tree.groups.iter())
        .map(|g| (Kind::parse(&g.name), g))
        .filter(|(kind, _)| *kind != Kind::Other);
    let read = |(kind, g): (Kind, &Group)| {
        let mut em = Emitter {
            kind,
            ..Emitter::default()
        };
        for (key, value) in &g.pairs {
            key_value(&mut em, key, value);
        }
        let unknown = &mut em.unknown_keys;
        for g in &g.groups {
            let c = match g.name.to_ascii_lowercase().as_str() {
                "rgb" => {
                    let c = &mut em.rgb;
                    curve(g, (&mut c.start, &mut c.end, &mut c.ramp), r3, unknown);
                    continue;
                }
                "alpha" => &mut em.alpha,
                "size" | "width" => &mut em.size,
                "length" | "height" => &mut em.length,
                "size2" | "width2" => &mut em.size2,
                _ => {
                    unknown.push(g.name.clone());
                    continue;
                }
            };
            curve(g, (&mut c.start, &mut c.end, &mut c.ramp), r1, unknown);
        }
        em.bbox = trace_box(em.flags, em.bbox);
        let sized = |g: &Group| ["size", "width"].contains(&&*g.name.to_ascii_lowercase());
        let image = !matches!(em.kind, Kind::Emitter | Kind::Light);
        if image && em.shaders.is_empty() && !g.groups.iter().any(sized) {
            // Retail draws its missing image here, a dark box 2 units wide (grammar doc R4): a
            // glitch, left out on purpose.
            let zero = R1 { a: 0.0, b: 0.0 };
            (em.size.start, em.size.end) = (zero, zero);
        }
        em
    };
    Effect {
        emitters: blocks.take(MAX_PRIMITIVES).map(read).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Effect {
        super::parse(text.as_bytes())
    }

    // Verbatim body of fx/tagged/tracers.efx from main/pak5.pk3.
    const TRACER: &str = r#"
Tail
{
	name				tracer

	flags				useAlpha

	spawnFlags			cheapOrgCalc absoluteAccel evenDistribution

	life				3700 4300

	delay				300 100

	radius				45 55

	height				100 10

	velocity			1.19e+004 0 0 1.18e+004 0 0

	rgb
	{
		flags			linear
	}

	alpha
	{
		flags			linear
	}

	size
	{
		start			5
		end				10
		flags			linear
	}

	length
	{
		start			60 90
		end				120
		flags			random linear
	}

	shaders
	[
		gfx/effects/antiaircraft_tracer
	]
}
"#;

    #[test]
    fn parses_tracer_emitter() {
        let e = parse(TRACER);
        assert_eq!(e.emitters.len(), 1);
        let em = &e.emitters[0];
        assert_eq!(em.kind, Kind::Tail);
        assert_eq!(em.name.as_deref(), Some("tracer"));
        // `absoluteAccel` is a spawnFlags token CoD2 keeps as an attribute bit.
        assert_eq!(em.flags, attr::USE_ALPHA | attr::ABSOLUTE_VEL2);
        assert_eq!(
            em.spawn_flags,
            spawn::CHEAP_ORG_CALC | spawn::EVEN_DISTRIBUTION
        );
        assert_eq!(
            em.life,
            R1 {
                a: 3700.0,
                b: 4300.0
            }
        );
        assert_eq!(em.velocity.a, [1.19e4, 0.0, 0.0]);
        assert_eq!(em.velocity.b, [1.18e4, 0.0, 0.0]);
        assert_eq!(em.size.start, R1::fixed(5.0));
        assert_eq!(em.size.end, R1::fixed(10.0));
        assert_eq!(em.length.end, R1::fixed(120.0));
        assert_eq!(
            em.shaders,
            ["gfx/effects/antiaircraft_tracer"].map(std::sync::Arc::<str>::from)
        );
    }

    /// CoDMP.exe 0x4931b0 and 0x49d8b0 compare with `stricmp`.
    #[test]
    fn keywords_read_in_any_letter_case() {
        let text = format!(
            "{TRACER}FxRunner\n{{\nrotationDelta 1\nangleDelta 1 2 3\nnonUniformScale 1\n}}\n"
        );
        let read = |t: &str| format!("{:?}", parse(t).emitters);
        assert_eq!(read(&text.to_lowercase()), read(&text), "lower case");
        let upper = read(&text.to_uppercase()).to_lowercase();
        assert_eq!(upper, read(&text).to_lowercase(), "upper case");

        // 0x49d8b0 and its curve parsers: each second name, and a list key's one value on its line.
        let body = |b: &str| read(&format!("Particle\n{{\n{b}\n}}\n"));
        for (second, first) in [
            ("shader gfx/a", "shaders [\ngfx/a\n]"),
            ("shaders gfx/a", "shaders [\ngfx/a\n]"),
            ("shader gfx/a\nshader gfx/b", "shaders [\ngfx/a\ngfx/b\n]"),
            ("model [\nxmodel/a\n]", "models [\nxmodel/a\n]"),
            ("sound a", "sounds [\na\n]"),
            ("impactfx fx/a", "impactfx [\nfx/a\n]"),
            ("angles 1 2 3", "angle 1 2 3"),
            ("vel 1 2 3", "velocity 1 2 3"),
            ("min -1 -2 -3 -4 -5 -6", "min -4 -5 -6"),
            ("flags useBBox\nflags useAlpha", "flags useBBox useAlpha"),
            (
                "spawnFlags orgOnSphere\nspawnFlags absoluteVel",
                "spawnFlags orgOnSphere absoluteVel",
            ),
            ("accel 1 2 3", "acceleration 1 2 3"),
            ("flag useAlpha", "flags useAlpha"),
            ("spawnFlag orgOnSphere", "spawnFlags orgOnSphere"),
            ("width\n{\nend 2\n}", "size\n{\nend 2\n}"),
            ("width2\n{\nend 2\n}", "size2\n{\nend 2\n}"),
            ("height\n{\nend 2\n}", "length\n{\nend 2\n}"),
            (
                "size\n{\nflag linear\nparms 1\n}",
                "size\n{\nflags linear\nparm 1\n}",
            ),
        ] {
            assert_eq!(body(second), body(first), "{second:?}");
        }
    }

    #[test]
    fn a_non_finite_number_is_none_and_a_huge_file_is_refused() {
        let runner = |line: &str| {
            let e = parse(&format!("FxRunner\n{{\n\t{line}\n}}\n"));
            (e.emitters[0].delay.a, e.emitters[0].bbox)
        };
        for v in ["inf", "-inf", "nan", "1e39"] {
            assert_eq!(runner(&format!("delay\t{v}")), runner(""), "{v}");
            assert_eq!(runner(&format!("min 0 0\t{v}")), runner(""), "{v}");
        }
        assert_eq!(runner("delay\t1e30").0, 1e30);
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        let mut found = |size: usize| {
            let text = TRACER.bytes().chain(vec![b'\n'; size]);
            fs.overlay("fx/a.efx", text.take(size).collect::<Vec<u8>>());
            Effect::find(&fs, "fx/a.efx")
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        assert_eq!(found(0xfffe), Ok(()));
        assert_eq!(
            found(0xffff),
            Err("file too large".into()),
            "retail's limit"
        );
    }

    /// `fx/impacts/blast_flash2.efx`'s flash.
    #[test]
    fn non_uniform_scale_keeps_size2() {
        let text = "Particle\n{\n\tnonUniformScale\t\t1\n\tsize2\n\t{\n\t\tstart\t\t\t122\n\t\tend\t\t\t\t2\n\t\tflags\t\t\tlinear\n\t}\n}\n";
        let em = &parse(text).emitters[0];
        assert!(em.non_uniform_scale);
        assert_eq!(em.size2.start, R1::fixed(122.0));
        assert_eq!(em.size2.end, R1::fixed(2.0));
        assert!(em.size2.ramp.linear);
        assert!(!parse("Particle\n{\n\tnonUniformScale 0\n}\n").emitters[0].non_uniform_scale);
    }

    #[test]
    fn sound_block_keeps_its_alias_list() {
        let text = "Sound\n{\n\tsounds\n\t[\n\t\tglass_break\n\t]\n}\n";
        let e = parse(text);
        assert_eq!(e.emitters.len(), 1);
        assert_eq!(e.emitters[0].kind, Kind::Sound);
        assert_eq!(e.emitters[0].sounds, vec!["glass_break".to_string()]);
        assert!(e.emitters[0].unknown_keys.is_empty());
    }

    #[test]
    fn unknown_key_is_recorded_not_fatal() {
        let s = TRACER.replace("radius\t\t\t\t45 55", "frobnicate 1 2 3");
        let e = parse(&s);
        assert!(
            e.emitters[0]
                .unknown_keys
                .contains(&"frobnicate".to_string())
        );
    }

    #[test]
    fn chained_lists_and_emit_spacing_parse() {
        let text = "Emitter\n{\n\tflags\temitFx\n\tdensity\t4\n\tvariance\t1 5\n\temitfx\n\t[\n\t\tfx/smoke/a\n\t\tfx/smoke/b\n\t]\n\tdeathfx\n\t[\n\t\tfx/c\n\t]\n}\nFxRunner\n{\n\tplayfx\n\t[\n\t\tfx/d\n\t]\n}\n";
        let e = parse(text);
        let em = &e.emitters[0];
        assert_eq!(em.emit_fx.join(" "), "fx/smoke/a.efx fx/smoke/b.efx");
        assert_eq!(em.death_fx.join(" "), "fx/c.efx");
        assert_eq!(em.density, R1::fixed(4.0));
        assert_eq!(em.variance, R1 { a: 1.0, b: 5.0 });
        assert_eq!(e.emitters[1].play_fx.join(" "), "fx/d.efx");
        assert_eq!(chained_path("fx/d"), "fx/d.efx");
        assert_eq!(chained_path("fx/d.efx"), "fx/d.efx");
    }

    /// `sscanf` over `GetToken`'s words (grammar doc R12), in the shapes mods write.
    #[test]
    fn a_loose_line_reads_as_retail_reads_it() {
        let read = |b: &str| {
            let text = format!("/*---- a banner\nof two lines ----*/\nParticle\n{{\n{b}\n}}\n");
            let e = parse(&text);
            assert_eq!(e.emitters.len(), 1, "{b:?}");
            format!("{:?}", e.emitters)
        };
        for (loose, plain) in [
            ("radius 6 12 //4 8", "radius 6 12"),
            ("radius 6 12//4 8", "radius 6 12"),
            ("radius 6 /*8*/", "radius 6"),
            ("origin 8 0 0\t//ZYX lol", "origin 8 0 0"),
            ("rotationDelta 5 5 5", "rotationDelta 5 5"),
            ("velocity 1 2 3 4 5 6 7", "velocity 1 2 3 4 5 6"),
            ("velocity 1 2 3 4 5", ""),
            ("velocity 1 2", ""),
            ("life 5 x", "life 5"),
            ("life 5x 6", "life 5"),
            ("life x 5", ""),
            ("cullrange 12.7 5", "cullrange 12"),
            ("cullrange x\nlife 5", "life 5"),
            ("size\n{\nend 1 2 3 //4\n}", "size\n{\nend 1 2\n}"),
            ("size //4\n{\nend 1\n}", "size\n{\nend 1\n}"),
            (
                "size\n{\nflags linear\nflags random wave\nflags nonlinear\nflags wave x\n}",
                "size\n{\nflags linear random clamp\n}",
            ),
            ("shaders\n[\n//gfx/a\ngfx/b\t//c\n]", "shaders\n[\ngfx/b\n]"),
            ("life [\n5\n6\n]", "life 5"),
            // A key alone on its line takes the next line as its value.
            ("name\nlife 5", "name life 5"),
            // Trailing bytes below a space go, a space stays: this opens no group.
            ("size { \nend 1", "size \"{ \"\nend 1"),
        ] {
            assert_eq!(read(loose), read(plain), "{loose:?}");
        }
    }

    /// 0x4a2640's result goes unread (0x492f50), 0x4931b0 passes over a kind it does not know.
    #[test]
    fn a_syntax_error_loses_only_what_follows_it() {
        let kinds = |text: &str| -> Vec<Kind> {
            let e = parse(text);
            e.emitters.into_iter().map(|em| em.kind).collect()
        };
        let block = "Particle\n{\nlife 5\n}\n";
        let cases = [
            ("Light\n{\nlife 5\n".to_string(), vec![Kind::Light]),
            (format!("Light\n{{\n}}\n}}\n{block}"), vec![Kind::Light]),
            (
                format!("Light\n{{\nmodels\n[\na\n}}\n{block}"),
                vec![Kind::Light],
            ),
            (
                format!("Nonsense\n{{\n}}\ncloud\n{{\n}}\n{block}"),
                vec![Kind::Particle],
            ),
            (block.repeat(25), vec![Kind::Particle; 24]),
        ];
        for (text, want) in cases {
            assert_eq!(kinds(&text), want, "{text:?}");
        }
        let open = parse(&TRACER.replace("\n\t]\n}", ""));
        assert_eq!(open.emitters[0].shaders.len(), 1, "a list left open");
    }

    #[test]
    fn every_retail_efx_parses() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let names = fs.names_with_suffix(".efx");
        assert!(
            names.len() > 100,
            "expected the retail effect set, got {}",
            names.len()
        );
        let mut unknown: std::collections::BTreeMap<String, usize> = Default::default();
        let mut chained = 0;
        for name in &names {
            let text = fs.read(name).unwrap();
            let (tree, whole) = parse_tree(&text);
            whole.unwrap_or_else(|e| panic!("{name}: {e}"));
            let eff = super::parse(&text);
            assert_eq!(eff.emitters.len(), tree.groups.len(), "{name}");
            for em in &eff.emitters {
                for k in &em.unknown_keys {
                    *unknown.entry(k.clone()).or_default() += 1;
                }
                let lists = [&em.impact_fx, &em.emit_fx, &em.death_fx, &em.play_fx];
                for path in lists.into_iter().flatten() {
                    chained += 1;
                    assert!(fs.read(path).is_some(), "{name}: {path} is missing");
                }
            }
        }
        // The census is the full key set; any unknown key is a parser gap.
        assert!(unknown.is_empty(), "unhandled keys: {unknown:?}");
        // Grammar doc R10: 260 entries in the 1.1 paks.
        assert!(chained >= 260, "{chained}");
    }

    /// Retail draws these with its missing image (grammar doc R4).
    fn elements_without_shaders_and_size_draw_nothing(fs: &vcod_common::pk3::Pk3Fs) {
        let mut seen = 0;
        for name in fs.names_with_suffix(".efx") {
            for em in super::parse(&fs.read(&name).unwrap()).emitters {
                let image = !matches!(em.kind, Kind::Emitter | Kind::Light | Kind::FxRunner);
                if !image || !em.shaders.is_empty() || !em.sounds.is_empty() {
                    continue;
                }
                seen += 1;
                let size = &em.size;
                let zero = |r: R1| r.a == 0.0 && r.b == 0.0;
                let ends = zero(size.end) || size.ramp == Ramp::HOLD;
                assert!(zero(size.start) && ends, "{name}: {:?}", em.name);
            }
        }
        // 1.1: boom_dirt's `Particle {}` and fx/test/modeltest.efx.
        assert!(seen >= 2, "{seen}");
    }

    #[test]
    fn stock_elements_without_shaders_and_size_draw_nothing() {
        if let Some(fs) = vcod_common::testing::game_fs() {
            elements_without_shaders_and_size_draw_nothing(&fs);
        }
    }

    #[test]
    fn a_hostile_effect_never_panics() {
        vcod_common::testing::fuzz("efx", TRACER.as_bytes(), 3000, |b| {
            super::parse(b);
        });
    }

    mod uo {
        use super::*;

        #[test]
        fn uo_elements_without_shaders_and_size_draw_nothing() {
            if let Some(fs) = vcod_common::testing::uo_fs() {
                elements_without_shaders_and_size_draw_nothing(&fs);
            }
        }
    }
}
