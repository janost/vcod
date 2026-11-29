//! CoD4 1.7's script traces through the level's whole world: the clip map
//! and its static models, then the brush entities and (with
//! `CONTENTS_BODY` in the mask) the bodies where their last cmds linked
//! them, as `G_LocationalTrace` and `G_SightTrace` walk them
//! (docs/research/cod4-gsc.md 3.3). The masks are the immediates 1.7's
//! handlers load (`cod4_lnxded` 0x80c6640, 0x80beed8, 0x80c01de). The
//! bullet traces pass no priority map, so a player is its capsule there as
//! in the sight trace, and a script model or a helicopter its models'
//! collision.

use glam::Vec3;
use vcod_cod4::pmove::{CONTENTS_BODY, PmWorld, Tr};
use vcod_gsc::{ArrayKey, Cx, ErrorKind, Target, Value};

use super::Builtin;
use crate::game::cod4::clip::Cod4Clip;
use crate::game::host::GameHost;

pub const NAMES: &[(&str, Builtin)] = &[
    ("bullettrace", bullet_trace),
    ("bullettracepassed", bullet_trace_passed),
    ("sighttracepassed", sight_trace_passed),
];

/// `bulletTrace`'s and `bulletTracePassed`'s mask, `MASK_SHOT`
/// (0x80c6640, 0x80beed8).
const MASK_BULLET: u32 = 0x280_6831;
/// `sightTracePassed`'s (0x80c01de).
const MASK_SIGHT: u32 = 0x280_1803;
/// `ENTITYNUM_NONE` and `ENTITYNUM_WORLD`.
const NONE: u32 = 1023;
const WORLD: u32 = 1022;

/// A trace through the level's world passing entity `pass`, `None` with
/// no clip map. A point trace meets the static models too.
pub(crate) fn trace4(
    host: &GameHost,
    start: Vec3,
    end: Vec3,
    mins: Vec3,
    maxs: Vec3,
    pass: u32,
    mask: u32,
) -> Option<Tr> {
    let c4 = host.cod4();
    let bodies = if mask & CONTENTS_BODY != 0 {
        &c4.trace_bodies[..]
    } else {
        &[]
    };
    trace4_with(host, start, end, mins, maxs, pass, mask, bodies)
}

/// `G_LocationalTrace` (0x80b4020) for a point as the script's bullet
/// traces run it, with no priority map (0x80c6660): [`trace4`], then the
/// script models' and the helicopters' model collision under 0x2080.
/// `SV_ClipMoveToEntity` poses a body (`svFlags` 2) and walks its hit boxes
/// only under a priority map (0x817de86..0x817de8f), so a player meets the
/// trace as its capsule and eases no controls (cod4-combat.md 3.3).
pub(crate) fn locational4(
    host: &mut GameHost,
    cx: &mut Cx,
    start: Vec3,
    end: Vec3,
    pass: u32,
    mask: u32,
) -> Option<Tr> {
    let mut t = trace4(host, start, end, Vec3::ZERO, Vec3::ZERO, pass, mask)?;
    // A nearer contact takes the entity's number and contents
    // (0x817dfef..0x817e087; cod4-collision.md 3.4.1.1).
    for b in crate::game::cod4::entity_damage::script_model_boxes(host, cx, mask) {
        if b.id.0 == pass {
            continue;
        }
        let Some(m) = b
            .trace_surfs(start, end, t.fraction, mask)
            .filter(|m| m.fraction < t.fraction)
        else {
            continue;
        };
        let contents = host.ents.get(b.id).and_then(|e| e.link.as_ref());
        t.fraction = m.fraction;
        t.normal = m.normal;
        t.surface_flags = m.surface_flags;
        t.contents = contents.map_or(0, |l| l.contents as u32);
        t.entity_num = b.id.0;
        t.walkable = m.normal.z >= 0.7;
    }
    let limit = if t.startsolid { 0.0 } else { t.fraction };
    let skip = (pass < WORLD).then(|| host.ents.handle(pass)).flatten();
    if let Some(h) = crate::game::cod4::vehicle::heli_trace(host, start, end, limit, skip, mask) {
        t.fraction = h.fraction;
        t.normal = h.normal;
        t.surface_flags = h.surface_flags;
        t.contents = 0x2080;
        t.entity_num = h.id.0;
        t.startsolid = false;
    }
    Some(t)
}

/// [`trace4`] over `bodies`.
fn trace4_with(
    host: &GameHost,
    start: Vec3,
    end: Vec3,
    mins: Vec3,
    maxs: Vec3,
    pass: u32,
    mask: u32,
    bodies: &[crate::game::cod4::clip::Body4],
) -> Option<Tr> {
    let c4 = host.cod4();
    let clip = c4.clip.as_deref()?;
    let world = Cod4Clip {
        clip,
        bodies,
        brushes: &c4.trace_brushes,
    };
    let mut t = world.trace(start, end, mins, maxs, pass, mask);
    if mins == Vec3::ZERO && maxs == Vec3::ZERO {
        let mut ct = vcod_common::clipmap::ClipTrace::clear();
        ct.fraction = t.fraction;
        if clip
            .trace_static_models(start, end, mask, &mut ct)
            .is_some()
            && ct.fraction < t.fraction
        {
            // `XModelTraceLine`'s contact: the surface's flags and contents,
            // both solid bytes cleared, `walkable` left (0x81c618d..0x81c61a0).
            t.fraction = ct.fraction;
            t.normal = ct.normal;
            t.surface_flags = ct.surface_flags;
            t.contents = ct.contents;
            t.entity_num = WORLD;
            t.startsolid = false;
            t.allsolid = false;
        }
    }
    if t.fraction >= 1.0 && !t.startsolid {
        t.entity_num = NONE;
    }
    Some(t)
}

/// One script trace's inputs: the segment, the mask and the entity it
/// passes through.
struct Query {
    start: Vec3,
    end: Vec3,
    mask: u32,
    pass: u32,
}

impl Query {
    /// `(start, end, hitCharacters, ignoreEnt)` as all three read them
    /// (`cod4_lnxded` 0x80c6603..0x80c6655, 0x80bee9b, 0x80c01a1): a false
    /// `hitCharacters` takes `CONTENTS_BODY` off `mask`, and an
    /// `ignoreEnt` that is no entity passes `ENTITYNUM_NONE`.
    fn read(a: &[Value], mask: u32) -> Result<Query, ErrorKind> {
        const USAGE: &str = "takes start, end, hitCharacters and ignoreEnt";
        let point = |i: usize| match a.get(i) {
            Some(Value::Vector(v)) => Ok(Vec3::from(*v)),
            _ => Err(ErrorKind::BadType(USAGE)),
        };
        let (start, end) = (point(0)?, point(1)?);
        let hits_bodies = a.get(2).ok_or(ErrorKind::BadType(USAGE))?.as_bool()?;
        let pass = match a.get(3) {
            Some(Value::Entity(id)) => id.0,
            _ => NONE,
        };
        Ok(Query {
            start,
            end,
            mask: if hits_bodies {
                mask
            } else {
                mask & !CONTENTS_BODY
            },
            pass,
        })
    }

    /// `G_LocationalTrace` under the bullet mask.
    fn locational(&self, host: &mut GameHost, cx: &mut Cx) -> Tr {
        locational4(host, cx, self.start, self.end, self.pass, self.mask).unwrap_or_default()
    }
}

/// Nothing met on the way.
fn clear(t: &Tr) -> Value {
    Value::Int(i32::from(t.fraction >= 1.0 && !t.startsolid))
}

/// `bulletTrace(start, end, hitCharacters, ignoreEnt)` (0x80c65fa): an
/// array of `fraction`, `position` (`start + (end - start) fraction`,
/// rounded once, 0x80c66a2..0x80c66cf), `entity` (undefined for the world
/// or nothing, 0x80c66f6), `normal` and `surfacetype`, keyed in that
/// order. A hit (fraction under 1, 0x80c6743) gives the struck plane and
/// its surface's name off `surfaceFlags` bits 20..24 (0x80c6806); a miss
/// gives [`miss_normal`] and `none`.
fn bullet_trace(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    a: &[Value],
) -> Result<Value, ErrorKind> {
    let q = Query::read(a, MASK_BULLET)?;
    let t = q.locational(host, cx);
    let hit_entity = (t.entity_num < WORLD)
        .then(|| host.ents.handle(t.entity_num))
        .flatten();
    let (normal, surface) = if t.fraction < 1.0 {
        let index = (t.surface_flags >> 20 & 0x1f) as usize;
        let name = vcod_cod4::sound::SURFACES.get(index).copied();
        (t.normal, name.unwrap_or("default"))
    } else {
        (miss_normal(q.start, q.end), "none")
    };
    let position = vcod_common::x87::lerp_stored(q.start, q.end, t.fraction);
    let fields = [
        ("fraction", Value::Float(t.fraction)),
        ("position", Value::Vector(position.to_array())),
        ("entity", hit_entity.map_or(Value::Undefined, Value::Entity)),
        ("normal", Value::Vector(normal.to_array())),
        ("surfacetype", Value::String(cx.intern_exact(surface))),
    ];
    let result = cx.new_array();
    for (name, value) in fields {
        let key = ArrayKey::Str(cx.intern_exact(name));
        cx.set_index(result, key, value);
    }
    Ok(Value::Array(result))
}

/// `bulletTrace`'s normal on a miss (0x80c6749..0x80c679d): each `end -
/// start` stored, times the reciprocal of a length taken off the unrounded
/// differences and kept on the stack (1 for a point), rounded once.
fn miss_normal(start: Vec3, end: Vec3) -> Vec3 {
    let len = (end.as_dvec3() - start.as_dvec3()).length();
    let inv = if len > 0.0 { 1.0 / len } else { 1.0 };
    ((end - start).as_dvec3() * inv).as_vec3()
}

/// `bulletTracePassed(start, end, hitCharacters, ignoreEnt)` (0x80bee92):
/// the bullet trace met nothing.
fn bullet_trace_passed(
    host: &mut GameHost,
    cx: &mut Cx,
    _: Option<Target>,
    a: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(clear(&Query::read(a, MASK_BULLET)?.locational(host, cx)))
}

/// `sightTracePassed(start, end, hitCharacters, ignoreEnt)` (0x80c0198):
/// `G_SightTrace` under the sight mask met nothing; a body is its box.
fn sight_trace_passed(
    host: &mut GameHost,
    _: &mut Cx,
    _: Option<Target>,
    a: &[Value],
) -> Result<Value, ErrorKind> {
    let q = Query::read(a, MASK_SIGHT)?;
    let t = trace4(host, q.start, q.end, Vec3::ZERO, Vec3::ZERO, q.pass, q.mask);
    Ok(clear(&t.unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::cod4::clip::{Body4, Brush4};

    /// The mp_crash host as `cod4_boot` loads it, with a body linked; `None`
    /// without `COD4_DIR`.
    fn level() -> Option<crate::game::script::ScriptRuntime> {
        crate::game::cod4::boot::booted_for_test()
    }

    #[test]
    fn a_body_cuts_a_trace_that_hits_characters() {
        let Some(mut rt) = level() else {
            return;
        };
        // Open air over the map's middle.
        let (s, e) = (
            Vec3::new(429.0, 126.0, 1500.0),
            Vec3::new(629.0, 126.0, 1500.0),
        );
        let body = Body4 {
            entity: 3,
            origin: Vec3::new(529.0, 126.0, 1460.0),
            mins: Vec3::new(-15.0, -15.0, 0.0),
            maxs: Vec3::new(15.0, 15.0, 70.0),
            contents: CONTENTS_BODY,
            owner: None,
        };
        let host = &mut rt.host;
        let clear = trace4(host, s, e, Vec3::ZERO, Vec3::ZERO, NONE, MASK_BULLET).unwrap();
        assert_eq!(clear.fraction, 1.0, "the spot must be open air");
        host.cod4_mut().trace_bodies = vec![body];
        let hit = trace4(host, s, e, Vec3::ZERO, Vec3::ZERO, NONE, MASK_BULLET).unwrap();
        assert!((hit.fraction - 0.425).abs() < 0.01, "{}", hit.fraction);
        assert_eq!(hit.entity_num, 3);
        // Without the characters, or passing the body, it goes through.
        let off = trace4(
            host,
            s,
            e,
            Vec3::ZERO,
            Vec3::ZERO,
            NONE,
            MASK_BULLET & !CONTENTS_BODY,
        );
        assert_eq!(off.unwrap().fraction, 1.0);
        let pass = trace4(host, s, e, Vec3::ZERO, Vec3::ZERO, 3, MASK_BULLET).unwrap();
        assert_eq!(pass.fraction, 1.0);
        // A brush entity with no model of its own clips nothing.
        host.cod4_mut().trace_brushes = vec![Brush4 {
            entity: 90,
            model: 0,
            origin: Vec3::ZERO,
            angles: Vec3::ZERO,
        }];
        let t = trace4(host, s, e, Vec3::ZERO, Vec3::ZERO, 3, MASK_SIGHT).unwrap();
        assert_eq!(t.fraction, 1.0);
    }

    /// `bulletTrace`'s array, keyed as 0x80c65fa adds them: a miss reads
    /// the segment's direction and `none`, a hit the struck plane and a
    /// named surface; the world's entity reads undefined either way.
    #[test]
    fn bullet_trace_fills_its_array_for_a_miss_and_a_hit() {
        let Some(mut rt) = level() else {
            return;
        };
        rt.with_host(|host, cx| {
            let call = |host: &mut GameHost, cx: &mut Cx, s: Vec3, e: Vec3| {
                let a = [
                    Value::Vector(s.to_array()),
                    Value::Vector(e.to_array()),
                    Value::Int(0),
                    Value::Undefined,
                ];
                let Ok(Value::Array(arr)) = bullet_trace(host, cx, None, &a) else {
                    panic!("bulletTrace returns an array");
                };
                let keys: Vec<String> = cx
                    .array_keys_newest_first(arr)
                    .into_iter()
                    .rev()
                    .map(|k| match k {
                        ArrayKey::Str(a) => cx.resolve(a).to_string(),
                        k => panic!("{k:?}"),
                    })
                    .collect();
                assert_eq!(
                    keys,
                    ["fraction", "position", "entity", "normal", "surfacetype"]
                );
                let field = |cx: &mut Cx, k: &str| {
                    let key = ArrayKey::Str(cx.intern_exact(k));
                    cx.get_index(arr, key)
                };
                let surface = match field(cx, "surfacetype") {
                    Value::String(a) => cx.resolve(a).to_string(),
                    v => panic!("{v:?}"),
                };
                let (Value::Float(f), Value::Vector(n), entity) = (
                    field(cx, "fraction"),
                    field(cx, "normal"),
                    field(cx, "entity"),
                ) else {
                    panic!("fraction and normal");
                };
                assert_eq!(entity, Value::Undefined);
                (f, Vec3::from(n), surface)
            };
            // Open air over the map's middle.
            let s = Vec3::new(429.0, 126.0, 1500.0);
            let (f, n, surface) = call(host, cx, s, s + Vec3::new(0.0, 200.0, 0.0));
            assert_eq!((f, n, surface.as_str()), (1.0, Vec3::Y, "none"));
            // Straight down onto the ground.
            let (f, n, surface) = call(host, cx, s, s - Vec3::new(0.0, 0.0, 4000.0));
            assert!(f < 1.0, "{f}");
            assert!(n.z > 0.5, "{n:?}");
            assert_ne!(surface, "none");
        });
    }

    /// The bullet take's probe, `maps/mp/gametypes/war.gsc` under it.
    static PROBE: vcod_common::manifest::ManifestPath =
        vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/bullet_trace");
    /// The pass probe (cod4-collision.md 3.4.1.2).
    static PASS_PROBE: vcod_common::manifest::ManifestPath =
        vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/bullet_trace_pass");

    /// mp_crash with `probe`'s `war.gsc` as the gametype's script and no
    /// client, as retail ran it, so no `_gameobjects` pass deletes the S&D
    /// objectives; a frame past the load as the probes wait one, so the
    /// brush entities clip. `None` without `COD4_DIR`.
    fn probe_level(probe: &std::path::Path) -> Option<crate::game::cod4::level::Cod4Level> {
        let install = vcod_cod4::testing::cod4_install()?;
        let mut sv = crate::cod4::Cod4Server::new(
            crate::cod4::Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "vcod".into(),
                max_clients: 8,
            },
            7,
        );
        sv.set_cvar("sv_pure", "0");
        sv.set_script_overrides(probe.to_path_buf());
        sv.load(Some(&install)).unwrap();
        let mut level = sv.game.level.take().unwrap();
        let t = level.level_time();
        level.run_frame(t + 50);
        Some(level)
    }

    /// The pass probe's rows as retail 1.7 logged them (cod4-collision.md
    /// 3.4.1.2): a script model is passed as the pass entity alone, never
    /// by its script `owner` or the entity it is linked to.
    #[test]
    fn bullet_trace_passes_a_script_model_as_retail() {
        const RETAIL: &str = "PROBE pass none 1 0.758677
PROBE pass self 0 1
PROBE pass other 1 0.758677
PROBE pass owner_var 1 0.758677
PROBE pass linked_parent 1 0.758677
PROBE pass linked_self 0 1
PROBE pass owned_var 1 0.758677
PROBE pass done";
        let Some(mut level) = probe_level(std::path::Path::new(&*PASS_PROBE)) else {
            return;
        };
        for _ in 0..10 {
            let t = level.level_time();
            level.run_frame(t + 50);
        }
        let ours: Vec<&str> = level
            .rt
            .host
            .game_log
            .iter()
            .filter_map(|(_, l)| l.strip_prefix("PROBE pass").map(|_| l.trim_end()))
            .collect();
        assert_eq!(ours.join("\n"), RETAIL);
    }

    /// Retail's 400 `bulletTrace` calls on mp_crash (cod4-collision.md
    /// 3.4.1): each array's fraction, position and normal to the bit and its
    /// surface type, two of them on a script model's collision (3.4.1.1).
    /// glam's `lerp` parted from retail's position on 218,
    /// `normalize_or_zero` from its miss normal on 77 of the 107 misses.
    #[test]
    fn bullet_trace_returns_retails_position_and_normal() {
        const TAKE: &str =
            include_str!("../../../../cod4/tests/fixtures/clip/bullet-trace-mp_crash-1.7.txt");
        let Some(mut level) = probe_level(std::path::Path::new(&*PROBE)) else {
            return;
        };
        let mut rows = 0;
        let mut bad = Vec::new();
        level.rt.with_host(|host, cx| {
            for line in TAKE.lines().filter(|l| !l.starts_with('#')) {
                let h: Vec<u32> = line
                    .split_whitespace()
                    .skip(2)
                    .map(|x| u32::from_str_radix(x, 16).unwrap())
                    .collect();
                let v = |i: usize| [h[i], h[i + 1], h[i + 2]].map(f32::from_bits);
                let a = [
                    Value::Vector(v(0)),
                    Value::Vector(v(3)),
                    Value::Int(0),
                    Value::Undefined,
                ];
                let Ok(Value::Array(arr)) = bullet_trace(host, cx, None, &a) else {
                    panic!("bulletTrace returns an array");
                };
                let mut field = |k: &str| {
                    let key = ArrayKey::Str(cx.intern_exact(k));
                    cx.get_index(arr, key)
                };
                let (Value::Float(f), Value::Vector(p), Value::Vector(n), Value::String(s)) = (
                    field("fraction"),
                    field("position"),
                    field("normal"),
                    field("surfacetype"),
                ) else {
                    panic!("fraction, position, normal and surface type");
                };
                let bits = |v: [f32; 3]| v.map(f32::to_bits);
                let s = cx.resolve(s).to_string();
                // The `trace_t` under the array: its contents and its
                // allsolid, startsolid and walkable bytes.
                let tr = locational4(
                    host,
                    cx,
                    v(0).into(),
                    v(3).into(),
                    NONE,
                    MASK_BULLET & !CONTENTS_BODY,
                )
                .unwrap();
                let flags = u32::from(tr.allsolid)
                    | u32::from(tr.startsolid) << 8
                    | u32::from(tr.walkable) << 16;
                let ours = (
                    f.to_bits(),
                    bits(p),
                    bits(n),
                    s.as_str(),
                    tr.contents,
                    flags,
                );
                let surface = if f32::from_bits(h[6]) < 1.0 {
                    vcod_cod4::sound::SURFACES[(h[12] >> 20 & 0x1f) as usize]
                } else {
                    "none"
                };
                let retail = (
                    h[6],
                    [h[13], h[14], h[15]],
                    [h[16], h[17], h[18]],
                    surface,
                    h[11],
                    h[10],
                );
                rows += 1;
                if ours != retail {
                    bad.push(format!("{line}\n  ours {ours:08x?}"));
                }
            }
        });
        assert_eq!(rows, 400);
        assert!(
            bad.is_empty(),
            "{} of {rows} part:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }
}
