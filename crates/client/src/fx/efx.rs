//! Parser for CoD's `.efx` particle-script text. Curves are parsed, not
//! evaluated; that is `fx::sim`. Grammar and defaults: `docs/research/efx-grammar.md`.

use glam::Vec3;
use vcod_cod2::efx::{attr, spawn};
use vcod_common::asset_source::{Asset, AssetKind, AssetSource};
use vcod_common::game::Game;
use vcod_common::text::atoi_msvc;
use vcod_common::text::latin1;

pub struct Effect {
    pub emitters: Vec<Emitter>,
}

/// In the source game's dialect, a CoD2 install's through
/// [`crate::fx::cod2::load`]. Uncached: `FxSystem` keeps its own cache.
impl Asset for Effect {
    const KIND: AssetKind = AssetKind::Effect;

    fn find(src: &dyn AssetSource, path: &str) -> anyhow::Result<Self> {
        let Some(bytes) = src.read(&chained_path(path)) else {
            anyhow::bail!("not found");
        };
        match src.game() {
            Game::Cod2 | Game::Cod4 => crate::fx::cod2::load(src, path),
            // CoDMP.exe 0x4930cf, CoDUOMP.exe 0x4a682d.
            Game::Cod1 if bytes.len() >= 0xffff => Err("file too large".into()),
            Game::Cod1 => parse(&latin1(&bytes)).inspect(|e| {
                let unknown = e.emitters.iter().flat_map(|em| &em.unknown_keys);
                let unknown: Vec<_> = unknown.collect();
                if !unknown.is_empty() {
                    log::debug!("fx {path}: unknown keys {unknown:?}");
                }
            }),
        }
        .map_err(anyhow::Error::msg)
    }
}

/// Uniform-random scalar range; one value in the file means b == a.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct R1 {
    pub a: f32,
    pub b: f32,
}

/// Vec3 range: 3 values = fixed, 6 = min/max corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct R3 {
    pub a: [f32; 3],
    pub b: [f32; 3],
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
            "cloud" => Kind::Cloud,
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

/// CoD1's top-level `flags` tokens (grammar doc 3) as CoD2's attribute bits.
/// Retail parses and ignores `expensivePhysics` (R9).
const FLAG_BITS: [(&str, u32); 12] = [
    ("useAlpha", attr::USE_ALPHA),
    ("emitFx", attr::EMIT_FX),
    ("relative", attr::RELATIVE),
    ("usePhysics", attr::USE_PHYSICS),
    ("impactKills", attr::IMPACT_KILLS),
    ("useModel", attr::USE_MODEL),
    ("useBBox", attr::USE_BBOX),
    ("impactFx", attr::IMPACT_FX),
    ("depthHack", attr::DEPTH_HACK),
    ("deathFx", attr::DEATH_FX),
    ("setShaderTime", attr::SET_SHADER_TIME),
    ("expensivePhysics", 0),
];

/// CoD1's `spawnFlags` tokens (grammar doc 3): name, attribute bits, spawn
/// bits. In CoD2's layout `absoluteVel` and `absoluteAccel` are attribute bits
/// too.
const SPAWN_BITS: [(&str, u32, u32); 10] = [
    ("orgOnCylinder", 0, spawn::ORG_ON_CYLINDER),
    ("axisFromSphere", 0, spawn::AXIS_FROM_SPHERE),
    ("evenDistribution", 0, spawn::EVEN_DISTRIBUTION),
    ("rgbComponentInterpolation", 0, 0),
    ("orgOnSphere", 0, spawn::ORG_ON_SPHERE),
    ("absoluteAccel", attr::ABSOLUTE_VEL2, 0),
    ("cheapOrgCalc", 0, spawn::CHEAP_ORG_CALC),
    ("absoluteVel", attr::ABSOLUTE_VEL, 0),
    ("randrotaroundfwd", 0, spawn::RAND_ROT_AROUND_FWD),
    ("affectedByWind", attr::AFFECTED_BY_WIND, 0),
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
    pub rotation: R1,       // degrees
    pub rotation_delta: R1, // deg/sec
    pub cullrange: f32,     // 0 = never culled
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
    pub models: Vec<String>,
    /// Effects a physics particle plays where it hits; the list turns on
    /// `usePhysics` and `impactFx` (R9).
    pub impact_fx: Vec<String>,
    /// `Emitter` only: effects it plays every `density` units along its path;
    /// the list turns on `emitFx` (R10).
    pub emit_fx: Vec<String>,
    /// Effects played where the life runs out; the list turns on `deathFx`
    /// (R10).
    pub death_fx: Vec<String>,
    /// `FxRunner` only: the effects it starts (R10).
    pub play_fx: Vec<String>,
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
    pub shaders: Vec<std::sync::Arc<str>>,
    pub sounds: Vec<String>,
    pub unknown_keys: Vec<String>,
    /// A CoD2 element's channels (`fx::cod2`); `None` for a CoD1 file.
    pub cod2: Option<std::sync::Arc<crate::fx::cod2::Element>>,
    /// A CoD4 element's `effectEmitted` spacing: any type plays
    /// [`Self::emit_fx`] along the path it moved (docs/research/cod4-effects.md
    /// 15).
    pub cod4_emit: Option<Cod4Emit>,
    /// A CoD4 trail element (type 3; cod4-effects.md 16).
    pub cod4_trail: Option<crate::fx::cod4_trail::TrailDef>,
    /// The frame a CoD4 model's angles turn in and an oriented sprite lies in
    /// (cod4-effects.md 9, 9.1).
    pub cod4_frame: Option<Cod4Frame>,
    /// A CoD4 physics model element (flag 0x8000000): played as a body through
    /// [`crate::fx::sim::FxSystem::take_phys_plays`], it spawns no particle
    /// (cod4-effects.md 9.1.1).
    pub cod4_phys: bool,
    /// CoD4's sprites have the image's bottom row up and at a tail's head
    /// (iw3mp.exe 0x496ef0), the others' the top row. Its delayed elements age from their due time.
    pub cod4: bool,
}

/// The frame a CoD4 model element's angles turn in: 0x4a5d30's by the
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
    /// Defaults for keys absent from the file: grammar doc section 4 and R7.
    /// The template initializer (CoDMP.exe 0x49a460) sets `life` to 1 ms.
    fn default() -> Self {
        let zero1 = R1 { a: 0.0, b: 0.0 };
        let zero3 = R3 {
            a: [0.0; 3],
            b: [0.0; 3],
        };
        Emitter {
            kind: Kind::Other,
            name: None,
            flags: 0,
            spawn_flags: 0,
            count: R1 { a: 1.0, b: 1.0 },
            life: R1 { a: 1.0, b: 1.0 },
            delay: zero1,
            // Only read under the orgOnSphere/orgOnCylinder spawnFlags.
            radius: R1 { a: 1.0, b: 1.0 },
            height: R1 { a: 1.0, b: 1.0 },
            origin: zero3,
            origin2: zero3,
            velocity: zero3,
            accel: zero3,
            gravity: zero1,
            rotation: zero1,
            rotation_delta: zero1,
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
            density: zero1,
            variance: zero1,
            size: Curve {
                start: zero1,
                end: zero1,
                ramp: Ramp::HOLD,
            },
            size2: Curve {
                start: zero1,
                end: zero1,
                ramp: Ramp::HOLD,
            },
            non_uniform_scale: false,
            length: Curve {
                start: zero1,
                end: zero1,
                ramp: Ramp::HOLD,
            },
            alpha: Curve {
                start: R1 { a: 1.0, b: 1.0 },
                end: R1 { a: 1.0, b: 1.0 },
                ramp: Ramp::HOLD,
            },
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
        }
    }
}

#[derive(Clone, Copy)]
struct Tok<'a> {
    line: usize,
    text: &'a str,
}

/// `{ } [ ]` are tokens without whitespace round them too. Drops `//` lines:
/// two retail files (`fx/atmosphere/rockets_altocloud.efx`,
/// `missile_skyflash.efx`) carry one.
fn tokenize(text: &str) -> Vec<Tok<'_>> {
    let mut toks = Vec::new();
    for (i, raw_line) in text.split('\n').enumerate() {
        let line = i + 1;
        // The corpus is CRLF throughout (grammar doc, section 0).
        let content = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if content.trim_start().starts_with("//") {
            continue;
        }
        let mut start: Option<usize> = None;
        for (pos, c) in content.char_indices() {
            match c {
                c if c.is_whitespace() => {
                    if let Some(s) = start.take() {
                        toks.push(Tok {
                            line,
                            text: &content[s..pos],
                        });
                    }
                }
                '{' | '}' | '[' | ']' => {
                    if let Some(s) = start.take() {
                        toks.push(Tok {
                            line,
                            text: &content[s..pos],
                        });
                    }
                    toks.push(Tok {
                        line,
                        text: &content[pos..pos + c.len_utf8()],
                    });
                }
                _ => {
                    if start.is_none() {
                        start = Some(pos);
                    }
                }
            }
        }
        if let Some(s) = start.take() {
            toks.push(Tok {
                line,
                text: &content[s..],
            });
        }
    }
    toks
}

struct Cursor<'a> {
    toks: Vec<Tok<'a>>,
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(toks: Vec<Tok<'a>>) -> Self {
        Cursor { toks, pos: 0 }
    }

    fn peek(&self) -> Option<Tok<'a>> {
        self.toks.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<Tok<'a>> {
        let t = self.toks.get(self.pos).copied()?;
        self.pos += 1;
        Some(t)
    }

    fn eof_line(&self) -> usize {
        self.toks.last().map(|t| t.line).unwrap_or(1)
    }

    /// A keyval's values sit on the key's own line throughout the corpus.
    fn take_same_line_values(&mut self, line: usize) -> Vec<&'a str> {
        let mut out = Vec::new();
        while let Some(t) = self.peek() {
            if t.line != line || matches!(t.text, "{" | "}" | "[" | "]") {
                break;
            }
            out.push(t.text);
            self.pos += 1;
        }
        out
    }

    /// Skip a balanced region whose opener was already consumed.
    fn skip_balanced(&mut self, open: &str, close: &str) -> Result<(), String> {
        let mut depth = 1u32;
        loop {
            match self.next() {
                Some(t) if t.text == open => depth += 1,
                Some(t) if t.text == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                Some(_) => {}
                None => {
                    return Err(format!(
                        "line {}: unexpected end of input, expected '{close}'",
                        self.eof_line()
                    ));
                }
            }
        }
    }
}

fn parse_f32(s: &str, line: usize) -> Result<f32, String> {
    vcod_common::text::float_prefix(s).ok_or_else(|| format!("line {line}: invalid number '{s}'"))
}

fn parse_f32_list(vals: &[&str], line: usize) -> Result<Vec<f32>, String> {
    vals.iter().map(|s| parse_f32(s, line)).collect()
}

fn r1_from_values(v: &[f32], line: usize) -> Result<R1, String> {
    match v {
        [a] => Ok(R1 { a: *a, b: *a }),
        [a, b] => Ok(R1 { a: *a, b: *b }),
        _ => Err(format!(
            "line {line}: expected 1 or 2 numbers, got {}",
            v.len()
        )),
    }
}

fn r3_from_values(v: &[f32], line: usize) -> Result<R3, String> {
    match v {
        [x, y, z] => Ok(R3 {
            a: [*x, *y, *z],
            b: [*x, *y, *z],
        }),
        [x0, y0, z0, x1, y1, z1] => Ok(R3 {
            a: [*x0, *y0, *z0],
            b: [*x1, *y1, *z1],
        }),
        _ => Err(format!(
            "line {line}: expected 3 or 6 numbers, got {}",
            v.len()
        )),
    }
}

fn r1_from_tokens(vals: &[&str], line: usize) -> Result<R1, String> {
    r1_from_values(&parse_f32_list(vals, line)?, line)
}

fn r3_from_tokens(vals: &[&str], line: usize) -> Result<R3, String> {
    r3_from_values(&parse_f32_list(vals, line)?, line)
}

/// `cullrange` is arity 1 throughout the corpus (grammar doc, section 2a).
fn scalar_from_tokens(vals: &[&str], line: usize) -> Result<f32, String> {
    match vals {
        [a] => parse_f32(a, line),
        _ => Err(format!(
            "line {line}: expected exactly 1 number, got {}",
            vals.len()
        )),
    }
}

/// Curve sub-block contents before `start`/`end` are folded into `R1`/`R3`.
#[derive(Default)]
struct CurveRaw {
    start: Option<Vec<f32>>,
    end: Option<Vec<f32>>,
    parm: Option<Vec<f32>>,
    ramp: Option<Ramp>,
}

/// Parse a curve sub-block body after its `{`, through its `}`.
fn parse_curve_body(p: &mut Cursor, em: &mut Emitter) -> Result<CurveRaw, String> {
    let mut raw = CurveRaw::default();
    loop {
        let key_tok = p.next().ok_or_else(|| {
            format!(
                "line {}: unexpected end of input, expected '}}'",
                p.eof_line()
            )
        })?;
        if key_tok.text == "}" {
            return Ok(raw);
        }
        let key = key_tok.text;
        let line = key_tok.line;
        match p.peek().map(|t| t.text) {
            Some("{") => {
                p.next();
                p.skip_balanced("{", "}")?;
                em.unknown_keys.push(key.to_string());
            }
            Some("[") => {
                p.next();
                p.skip_balanced("[", "]")?;
                em.unknown_keys.push(key.to_string());
            }
            _ => {
                let vals = p.take_same_line_values(line);
                match key.to_ascii_lowercase().as_str() {
                    "start" => raw.start = Some(parse_f32_list(&vals, line)?),
                    "end" => raw.end = Some(parse_f32_list(&vals, line)?),
                    "flags" | "flag" => raw.ramp = Some(ramp_from_flags(&vals)),
                    "parm" | "parms" => raw.parm = Some(parse_f32_list(&vals, line)?),
                    _ => em.unknown_keys.push(key.to_string()),
                }
            }
        }
    }
}

/// A curve's flag words (CoDMP.exe 0x49b3e0): each ORs its bits in, and `clamp`'s are
/// `nonlinear`'s and `wave`'s together.
fn ramp_from_flags(vals: &[&str]) -> Ramp {
    let has = |w: &str| vals.iter().any(|v| v.eq_ignore_ascii_case(w));
    let mode = match (has("nonlinear"), has("wave")) {
        _ if has("clamp") => RampMode::Clamp,
        (true, true) => RampMode::Clamp,
        (true, false) => RampMode::NonLinear,
        (false, true) => RampMode::Wave,
        (false, false) => RampMode::None,
    };
    Ramp {
        linear: has("linear"),
        random: has("random"),
        mode,
        ..Ramp::HOLD
    }
}

impl CurveRaw {
    fn ramp(&self, line: usize) -> Result<Ramp, String> {
        let mut ramp = self.ramp.unwrap_or(Ramp::HOLD);
        if let Some(v) = &self.parm {
            ramp.parm = r1_from_values(v, line)?;
        }
        Ok(ramp)
    }
}

/// The engine shares one default per curve between `start` and `end` (grammar
/// doc R7), so a `linear` curve with no `end` ramps to the default, not to
/// `start`.
fn curve_from_raw(raw: CurveRaw, missing_default: f32, line: usize) -> Result<Curve, String> {
    let fallback = R1 {
        a: missing_default,
        b: missing_default,
    };
    let ramp = raw.ramp(line)?;
    let start = match raw.start {
        Some(v) => r1_from_values(&v, line)?,
        None => fallback,
    };
    let end = match raw.end {
        Some(v) => r1_from_values(&v, line)?,
        None => fallback,
    };
    Ok(Curve { start, end, ramp })
}

/// `curve_from_raw` for the 3-wide `rgb` curve.
fn curve_v3_from_raw(
    raw: CurveRaw,
    missing_default: [f32; 3],
    line: usize,
) -> Result<CurveV3, String> {
    let fallback = R3 {
        a: missing_default,
        b: missing_default,
    };
    let ramp = raw.ramp(line)?;
    let start = match raw.start {
        Some(v) => r3_from_values(&v, line)?,
        None => fallback,
    };
    let end = match raw.end {
        Some(v) => r3_from_values(&v, line)?,
        None => fallback,
    };
    Ok(CurveV3 { start, end, ramp })
}

fn dispatch_curve(p: &mut Cursor, em: &mut Emitter, key: &str, line: usize) -> Result<(), String> {
    let raw = parse_curve_body(p, em)?;
    // Per-curve defaults: grammar doc, section 4.
    match key.to_ascii_lowercase().as_str() {
        "rgb" => em.rgb = curve_v3_from_raw(raw, [1.0; 3], line)?,
        "alpha" => em.alpha = curve_from_raw(raw, 1.0, line)?,
        "size" | "width" => em.size = curve_from_raw(raw, 0.0, line)?,
        "length" | "height" => em.length = curve_from_raw(raw, 0.0, line)?,
        "size2" | "width2" => em.size2 = curve_from_raw(raw, 0.0, line)?,
        _ => em.unknown_keys.push(key.to_string()),
    }
    Ok(())
}

/// A repeated list key adds to the list (CoDMP.exe 0x49c8b0 and its siblings).
fn dispatch_list(em: &mut Emitter, key: &str, items: Vec<String>) {
    match key.to_ascii_lowercase().as_str() {
        "shaders" | "shader" => em.shaders.extend(items.into_iter().map(Into::into)),
        "sounds" | "sound" => em.sounds.extend(items),
        "models" | "model" => em.models.extend(items),
        "impactfx" => em.impact_fx.extend(items),
        "emitfx" => em.emit_fx.extend(items),
        "deathfx" => em.death_fx.extend(items),
        "playfx" => em.play_fx.extend(items),
        _ => em.unknown_keys.push(key.to_string()),
    }
}

fn dispatch_keyval(em: &mut Emitter, key: &str, vals: &[&str], line: usize) -> Result<(), String> {
    match key.to_ascii_lowercase().as_str() {
        "name" => em.name = Some(vals.join(" ")),
        // A repeated key adds its tokens (0x49bb30, 0x49be30).
        "flags" | "flag" => {
            for &v in vals {
                match FLAG_BITS.iter().find(|(n, _)| n.eq_ignore_ascii_case(v)) {
                    Some((_, bit)) => em.flags |= bit,
                    None => em.unknown_keys.push(v.to_string()),
                }
            }
        }
        "spawnflags" | "spawnflag" => {
            for &v in vals {
                match SPAWN_BITS
                    .iter()
                    .find(|(n, _, _)| n.eq_ignore_ascii_case(v))
                {
                    Some((_, a, s)) => {
                        em.flags |= a;
                        em.spawn_flags |= s;
                    }
                    None => em.unknown_keys.push(v.to_string()),
                }
            }
        }
        "count" => em.count = r1_from_tokens(vals, line)?,
        "life" => em.life = r1_from_tokens(vals, line)?,
        "delay" => em.delay = r1_from_tokens(vals, line)?,
        "radius" => em.radius = r1_from_tokens(vals, line)?,
        "height" => em.height = r1_from_tokens(vals, line)?,
        "velocity" | "vel" => em.velocity = r3_from_tokens(vals, line)?,
        "acceleration" | "accel" => em.accel = r3_from_tokens(vals, line)?,
        "gravity" => em.gravity = r1_from_tokens(vals, line)?,
        "rotation" => em.rotation = r1_from_tokens(vals, line)?,
        "rotationdelta" => em.rotation_delta = r1_from_tokens(vals, line)?,
        "cullrange" => em.cullrange = scalar_from_tokens(vals, line)?,
        "origin" => em.origin = r3_from_tokens(vals, line)?,
        "origin2" => em.origin2 = r3_from_tokens(vals, line)?,
        "angle" | "angles" => em.angle = r3_from_tokens(vals, line)?,
        "angledelta" => em.angle_delta = r3_from_tokens(vals, line)?,
        "bounce" => em.bounce = Some(r1_from_tokens(vals, line)?),
        k @ ("min" | "max") => {
            em.bbox[usize::from(k == "max")] = r3_from_tokens(vals, line)?.b.into();
            em.flags |= attr::USE_BBOX | attr::USE_PHYSICS;
        }
        "intensity" => em.intensity = Some(r1_from_tokens(vals, line)?),
        "density" => em.density = r1_from_tokens(vals, line)?,
        "variance" => em.variance = r1_from_tokens(vals, line)?,
        "nonuniformscale" => {
            em.non_uniform_scale = atoi_msvc(vals.first().copied().unwrap_or("")) != 0
        }
        // A census key without a field, kept out of unknown_keys.
        "wind" => {}
        // A list key also takes one value on its own line, spaces and all.
        _ => {
            let value = (!vals.is_empty()).then(|| vals.join(" "));
            dispatch_list(em, key, value.into_iter().collect());
        }
    }
    Ok(())
}

fn parse_block_body(p: &mut Cursor, em: &mut Emitter) -> Result<(), String> {
    loop {
        let key_tok = p.next().ok_or_else(|| {
            format!(
                "line {}: unexpected end of input, expected '}}'",
                p.eof_line()
            )
        })?;
        if key_tok.text == "}" {
            return Ok(());
        }
        let key = key_tok.text;
        let line = key_tok.line;
        match p.peek().map(|t| t.text) {
            Some("{") => {
                p.next();
                dispatch_curve(p, em, key, line)?;
            }
            Some("[") => {
                p.next();
                let mut items = Vec::new();
                loop {
                    let t = p.next().ok_or_else(|| {
                        format!(
                            "line {}: unexpected end of input, expected ']'",
                            p.eof_line()
                        )
                    })?;
                    if t.text == "]" {
                        break;
                    }
                    items.push(t.text.to_string());
                }
                dispatch_list(em, key, items);
            }
            _ => {
                let vals = p.take_same_line_values(line);
                dispatch_keyval(em, key, &vals, line)?;
            }
        }
    }
}

/// The file a chained-effect list entry (`impactfx`, `emitfx`, `deathfx`,
/// `playfx`) names. Entries are registered up to their first `.` and read
/// back as `.efx` (CoDMP.exe 0x492eb0, grammar doc R9).
pub fn chained_path(name: &str) -> String {
    let stem = name.split('.').next().unwrap_or(name);
    format!("{stem}.efx")
}

/// Errors carry the offending line number.
pub fn parse(text: &str) -> Result<Effect, String> {
    let mut p = Cursor::new(tokenize(text));
    let mut emitters = Vec::new();
    while let Some(kind_tok) = p.next() {
        let kind = kind_tok.text;
        match p.next() {
            Some(t) if t.text == "{" => {}
            Some(t) => {
                return Err(format!(
                    "line {}: expected '{{' after block '{kind}', found '{}'",
                    t.line, t.text
                ));
            }
            None => {
                return Err(format!(
                    "line {}: expected '{{' after block '{kind}', found end of input",
                    p.eof_line()
                ));
            }
        }
        let mut emitter = Emitter {
            kind: Kind::parse(kind),
            ..Emitter::default()
        };
        parse_block_body(&mut p, &mut emitter)?;
        emitter.bbox = trace_box(emitter.flags, emitter.bbox);
        emitters.push(emitter);
    }
    Ok(Effect { emitters })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let e = parse(TRACER).unwrap();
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
        assert_eq!(em.size.start, R1 { a: 5.0, b: 5.0 });
        assert_eq!(em.size.end, R1 { a: 10.0, b: 10.0 });
        assert_eq!(em.length.end, R1 { a: 120.0, b: 120.0 });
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
        let read = |t: &str| format!("{:?}", parse(t).unwrap().emitters);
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
    fn non_finite_numbers_and_a_huge_file_are_refused() {
        for v in ["inf", "-inf", "nan", "1e39"] {
            for key in ["delay", "min 0 0"] {
                let text = format!("FxRunner\n{{\n\t{key}\t{v}\n}}\n");
                assert!(parse(&text).is_err(), "{key} {v}");
            }
        }
        assert!(parse("FxRunner\n{\n\tdelay\t1e30\n}\n").is_ok());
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
        let em = &parse(text).unwrap().emitters[0];
        assert!(em.non_uniform_scale);
        assert_eq!(em.size2.start, R1 { a: 122.0, b: 122.0 });
        assert_eq!(em.size2.end, R1 { a: 2.0, b: 2.0 });
        assert!(em.size2.ramp.linear);
        assert!(
            !parse("Particle\n{\n\tnonUniformScale 0\n}\n")
                .unwrap()
                .emitters[0]
                .non_uniform_scale
        );
    }

    #[test]
    fn sound_block_keeps_its_alias_list() {
        let text = "Sound\n{\n\tsounds\n\t[\n\t\tglass_break\n\t]\n}\n";
        let e = parse(text).unwrap();
        assert_eq!(e.emitters.len(), 1);
        assert_eq!(e.emitters[0].kind, Kind::Sound);
        assert_eq!(e.emitters[0].sounds, vec!["glass_break".to_string()]);
        assert!(e.emitters[0].unknown_keys.is_empty());
    }

    #[test]
    fn two_particle_blocks_parse_as_two_emitters() {
        let two = format!("{TRACER}\n{TRACER}");
        assert_eq!(parse(&two).unwrap().emitters.len(), 2);
    }

    #[test]
    fn an_absent_life_reads_one_millisecond() {
        let s = TRACER.replace("life\t\t\t\t3700 4300", "");
        let e = parse(&s).unwrap();
        assert_eq!(e.emitters[0].life, R1 { a: 1.0, b: 1.0 });
    }

    #[test]
    fn unknown_key_is_recorded_not_fatal() {
        let s = TRACER.replace("radius\t\t\t\t45 55", "frobnicate 1 2 3");
        let e = parse(&s).unwrap();
        assert!(
            e.emitters[0]
                .unknown_keys
                .contains(&"frobnicate".to_string())
        );
    }

    #[test]
    fn chained_lists_and_emit_spacing_parse() {
        let text = "Emitter\n{\n\tflags\temitFx\n\tdensity\t4\n\tvariance\t1 5\n\temitfx\n\t[\n\t\tfx/smoke/a\n\t\tfx/smoke/b\n\t]\n\tdeathfx\n\t[\n\t\tfx/c\n\t]\n}\nFxRunner\n{\n\tplayfx\n\t[\n\t\tfx/d\n\t]\n}\n";
        let e = parse(text).unwrap();
        let em = &e.emitters[0];
        assert_eq!(em.emit_fx, vec!["fx/smoke/a", "fx/smoke/b"]);
        assert_eq!(em.death_fx, vec!["fx/c"]);
        assert_eq!(em.density, R1 { a: 4.0, b: 4.0 });
        assert_eq!(em.variance, R1 { a: 1.0, b: 5.0 });
        assert_eq!(e.emitters[1].play_fx, vec!["fx/d"]);
        assert_eq!(chained_path("fx/d"), "fx/d.efx");
        assert_eq!(chained_path("fx/d.efx"), "fx/d.efx");
    }

    #[test]
    fn unbalanced_brace_is_an_error_with_line() {
        let s = TRACER.replacen('}', "", 1);
        assert!(parse(&s).is_err());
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
            let text = latin1(&fs.read(name).unwrap());
            let eff = parse(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
            for em in &eff.emitters {
                for k in &em.unknown_keys {
                    *unknown.entry(k.clone()).or_default() += 1;
                }
                let lists = [&em.impact_fx, &em.emit_fx, &em.death_fx, &em.play_fx];
                for target in lists.into_iter().flatten() {
                    chained += 1;
                    let path = chained_path(target);
                    assert!(fs.read(&path).is_some(), "{name}: {path} is missing");
                }
            }
        }
        // The census is the full key set; any unknown key is a parser gap.
        assert!(unknown.is_empty(), "unhandled keys: {unknown:?}");
        // Grammar doc R10: 260 entries in the 1.1 paks.
        assert!(chained >= 260, "{chained}");
    }

    /// `fx::sim` draws no quad for an element without `shaders`, where
    /// retail draws `<default>` at the element's size (grammar doc R4):
    /// the two agree only while every such stock element is zero-sized.
    fn elements_without_shaders_are_zero_sized(fs: &vcod_common::pk3::Pk3Fs) {
        let mut seen = 0;
        for name in fs.names_with_suffix(".efx") {
            let text = latin1(&fs.read(&name).unwrap());
            let eff = parse(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
            let drawn = [
                Kind::Particle,
                Kind::OrientedParticle,
                Kind::Cylinder,
                Kind::Tail,
                Kind::Line,
            ];
            for em in eff.emitters.iter().filter(|em| drawn.contains(&em.kind)) {
                assert!(em.shaders.iter().all(|s| !s.is_empty()), "{name}");
                if !em.shaders.is_empty() {
                    continue;
                }
                seen += 1;
                let zero = |c: &Curve| [c.start, c.end].iter().all(|r| r.a == 0.0 && r.b == 0.0);
                assert!(zero(&em.size) && zero(&em.length), "{name}: {:?}", em.name);
            }
        }
        // 1.1: boom_dirt's `Particle {}` and fx/test/modeltest.efx.
        assert!(seen >= 2, "{seen}");
    }

    #[test]
    fn every_stock_element_without_shaders_is_zero_sized() {
        if let Some(fs) = vcod_common::testing::game_fs() {
            elements_without_shaders_are_zero_sized(&fs);
        }
    }

    #[test]
    fn a_hostile_effect_never_panics() {
        vcod_common::testing::fuzz("efx", TRACER.as_bytes(), 3000, |b| {
            let _ = parse(&latin1(b));
        });
    }

    mod uo {
        use super::*;

        #[test]
        fn every_uo_element_without_shaders_is_zero_sized() {
            if let Some(fs) = vcod_common::testing::uo_fs() {
                elements_without_shaders_are_zero_sized(&fs);
            }
        }
    }
}
