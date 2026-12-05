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
use crate::game::combat::Pass;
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
/// A clone's `r.contents` (`PlayerCmd_ClonePlayer`, 0x80ad1d8): its 0x4000
/// stays in [`MASK_BULLET`] without `hitCharacters`, so the bullet traces
/// meet a corpse either way (cod4-collision.md 3.4.1.7).
const CONTENTS_CLONE: u32 = 0x400_4000;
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
/// script models', the grenades' and the helicopters' model collision.
/// `SV_ClipMoveToEntity` poses a body (`svFlags` 2) and walks its hit boxes
/// only under a priority map (0x817de86..0x817de8f), so a player meets the
/// trace as its capsule and eases no controls (cod4-combat.md 3.3). Its pass
/// record also passes what shares the pass entity's owner.
pub(crate) fn locational4(
    host: &mut GameHost,
    cx: &mut Cx,
    start: Vec3,
    end: Vec3,
    pass: u32,
    mask: u32,
) -> Option<Tr> {
    let owner = owner_num(host, pass);
    locational_passing(host, cx, start, end, Pass { ent: pass, owner }, mask, false)
}

/// `r.ownerNum` of entity `n` as the pass record reads it (0x817d0c5..0x817d0f8):
/// a missile's thrower or launching vehicle, a mantle blockage's climber.
/// Nothing else vcod traces carries one (cod4-collision.md 3.4.1.3).
pub(crate) fn owner_num(host: &GameHost, n: u32) -> Option<u32> {
    let c4 = host.cod4();
    if let Some(m) = c4.missiles.iter().find(|m| m.id.0 == n) {
        return m.launcher.map(|v| v.0).or(m.owner.map(|s| s as u32));
    }
    c4.trace_bodies.iter().find(|b| b.entity == n)?.owner
}

/// [`locational4`] skipping what `pass` skips: `SV_Trace`'s record
/// (0x817dd03..0x817dd56) or, with `sight`, `SV_TracePassed`'s pass
/// (0x817d6e5..0x817d70b), which keeps the pass entity's owner out of it.
/// A model-less script model is a box of no size: `SV_Trace` sweeps it as
/// `CM_Trace`'s temp box capsule, `SV_TracePassed` through the sight test
/// ([`vcod_cod4::collision::sight_meets_point`]), which stops it as a hit
/// at fraction 0 (cod4-collision.md 3.4.1.6). `SV_TracePassed` meets a body
/// through the same test ([`sight_body`]).
fn locational_passing(
    host: &mut GameHost,
    cx: &mut Cx,
    start: Vec3,
    end: Vec3,
    pass: Pass,
    mask: u32,
    sight: bool,
) -> Option<Tr> {
    let mut t = if sight {
        let mut t = trace4_with(
            host,
            start,
            end,
            Vec3::ZERO,
            Vec3::ZERO,
            pass.ent,
            mask,
            &[],
        )?;
        // `SV_TracePassed` returns 0 on the world's verdict before it walks
        // an entity (0x817d139..0x817d140), and nothing after it could
        // clear the line again.
        if t.fraction < 1.0 || t.startsolid {
            return Some(t);
        }
        if let Some(n) = sight_body(host, start, end, pass, mask) {
            t.fraction = 0.0;
            t.entity_num = n;
        }
        t
    } else {
        trace4(host, start, end, Vec3::ZERO, Vec3::ZERO, pass.ent, mask)?
    };
    // A nearer contact takes the entity's number and contents
    // (0x817dfef..0x817e087; cod4-collision.md 3.4.1.1).
    let mut models: Vec<_> = crate::game::cod4::entity_damage::script_model_boxes(host, cx, mask)
        .into_iter()
        .map(|b| {
            let link = host.ents.get(b.id).and_then(|e| e.link.as_ref());
            let contents = link.map_or(0, |l| l.contents as u32);
            (b, None, contents)
        })
        .collect();
    models.extend(crate::game::cod4::entity_damage::grenade_boxes(host, mask));
    for (b, owner, contents) in models {
        if pass.skips(b.id.0, owner) {
            continue;
        }
        let Some(m) = b
            .trace_surfs(start, end, t.fraction, mask)
            .filter(|m| m.fraction < t.fraction)
        else {
            continue;
        };
        t.fraction = m.fraction;
        t.normal = m.normal;
        t.surface_flags = m.surface_flags;
        t.contents = contents;
        t.entity_num = b.id.0;
        t.walkable = m.normal.z >= 0.7;
    }
    // A clone is its temp box (svFlags 2, no priority map): `CM_Trace`'s
    // capsule, as a client's; the sight form meets it in `sight_body`.
    let clones = if sight {
        Vec::new()
    } else {
        clones(host, mask)
    };
    for b in clones.iter().filter(|b| !pass.skips(b.entity, None)) {
        let body = vcod_common::movetrace::Body {
            entity: b.entity,
            origin: b.origin,
            mins: b.mins,
            maxs: b.maxs,
            contents: b.contents,
        };
        t.fold_capsule(start, end, Vec3::ZERO, Vec3::ZERO, &body);
    }
    let bare = crate::game::cod4::entity_damage::bare_script_models(host, cx, mask);
    for b in bare.iter().filter(|b| !pass.skips(b.id.0, None)) {
        if !sight {
            let body = vcod_common::movetrace::Body {
                entity: b.id.0,
                origin: b.origin,
                mins: Vec3::ZERO,
                maxs: Vec3::ZERO,
                contents: b.contents,
            };
            t.fold_capsule(start, end, Vec3::ZERO, Vec3::ZERO, &body);
        } else if vcod_cod4::collision::sight_meets_point(start, end, b.origin) {
            t.fraction = 0.0;
            t.entity_num = b.id.0;
        }
    }
    let limit = if t.startsolid { 0.0 } else { t.fraction };
    let skip = (pass.ent < WORLD)
        .then(|| host.ents.handle(pass.ent))
        .flatten();
    if let Some(h) =
        crate::game::cod4::vehicle::heli_trace(host, start, end, limit, skip.as_slice(), mask)
    {
        t.fraction = h.fraction;
        t.normal = h.normal;
        t.surface_flags = h.surface_flags;
        t.contents = 0x2080;
        t.entity_num = h.id.0;
        t.startsolid = false;
    }
    Some(t)
}

/// The first body `SV_TracePassed`'s clip (0x817d6ac) stops the point
/// sweep on, but what `pass` skips. A client's `svFlags` 2 with no priority
/// map (`bulletTracePassed`, `CanDamage`, 0x80b3f06) or no locational flag
/// (`sightTracePassed` through `SV_SightTrace` 0x817cf14) sends it to the
/// temp box arm (0x817d7c4..0x817d7dc), its capsule through the sight kernel
/// ([`vcod_cod4::collision::sight_meets_capsule`], cod4-collision.md 3.4.1.7).
/// A clone (svFlags 2) takes the same arm.
fn sight_body(host: &GameHost, start: Vec3, end: Vec3, pass: Pass, mask: u32) -> Option<u32> {
    let clones = clones(host, mask);
    let meets = |b: &&crate::game::cod4::clip::Body4| {
        mask & b.contents != 0
            && !pass.skips(b.entity, b.owner)
            && vcod_cod4::collision::sight_meets_capsule(start, end, b.origin, b.mins, b.maxs)
    };
    let bodies = host.cod4().trace_bodies.iter().chain(&clones);
    bodies.into_iter().find(meets).map(|b| b.entity)
}

/// The body queue's clones `mask` meets, where their moves left them, each
/// the box `clonePlayer` copied off the live body (cod4-combat.md 5.2).
fn clones(host: &GameHost, mask: u32) -> Vec<crate::game::cod4::clip::Body4> {
    if mask & CONTENTS_CLONE == 0 {
        return Vec::new();
    }
    let body =
        |(entity, c): (u32, &crate::game::bodies::Cod2Corpse)| crate::game::cod4::clip::Body4 {
            entity,
            origin: c.origin,
            mins: crate::game::corpse::MINS,
            maxs: c.maxs,
            contents: CONTENTS_CLONE,
            owner: None,
        };
    host.bodies.corpses().map(body).collect()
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

    /// Its passed form (0x80b3f06), through `SV_TracePassed`: the pass
    /// entity and what it owns are passed, what shares its owner met.
    fn locational_passed(&self, host: &mut GameHost, cx: &mut Cx) -> Tr {
        let pass = Pass {
            ent: self.pass,
            owner: None,
        };
        locational_passing(host, cx, self.start, self.end, pass, self.mask, true)
            .unwrap_or_default()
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
    Ok(clear(
        &Query::read(a, MASK_BULLET)?.locational_passed(host, cx),
    ))
}

/// `sightTracePassed(start, end, hitCharacters, ignoreEnt)` (0x80c0198):
/// `G_SightTrace` under the sight mask met nothing; a body is its capsule
/// through the sight kernel ([`sight_body`]).
fn sight_trace_passed(
    host: &mut GameHost,
    _: &mut Cx,
    _: Option<Target>,
    a: &[Value],
) -> Result<Value, ErrorKind> {
    let q = Query::read(a, MASK_SIGHT)?;
    let t = trace4_with(
        host,
        q.start,
        q.end,
        Vec3::ZERO,
        Vec3::ZERO,
        q.pass,
        q.mask,
        &[],
    );
    let mut t = t.unwrap_or_default();
    let pass = Pass {
        ent: q.pass,
        owner: None,
    };
    if sight_body(host, q.start, q.end, pass, q.mask).is_some() {
        t.fraction = 0.0;
    }
    Ok(clear(&t))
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

    use crate::game::cod4::level::probe_level;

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

    /// The owner pass take (cod4-collision.md 3.4.1.3): two C4s, then two
    /// claymores, that one player threw. `bulletTrace` passes a C4 passing
    /// the other C4, which shares its owner, or the thrower, and meets it
    /// passing another player; `bulletTracePassed` meets it passing the
    /// other C4; the thrower is met passing his C4; no trace meets a
    /// claymore.
    #[test]
    fn a_trace_passes_what_shares_the_pass_entitys_owner_as_retail() {
        const TAKE: &str =
            include_str!("../../../../cod4/tests/fixtures/clip/owner-pass-mp_crash-1.7.txt");
        let Some(mut rt) = level() else {
            return;
        };
        // The thrower's and the other player's slots.
        const SHOOTER: u32 = 1;
        const PLAYER: u32 = 0;
        let mut rows = 0;
        let mut bad = Vec::new();
        for section in TAKE.split("# weapon ").skip(1) {
            let (weapon, lines) = section.split_once('\n').unwrap();
            let words = |key: &str| -> Vec<f32> {
                let line = lines
                    .lines()
                    .find(|l| l.starts_with(&format!("PROBE owner {key} ")))
                    .unwrap();
                line.split(' ')
                    .skip(4)
                    .map(|w| w.parse().unwrap())
                    .collect()
            };
            let v = |w: &[f32]| Vec3::new(w[0], w[1], w[2]);
            let (wa, wb, ws) = (words("a"), words("b"), words("shooter"));
            rt.with_host(|host, cx| {
                let w = super::super::cod4::register_weapon(host, weapon).unwrap() as u32;
                let mut grenade = |o: &[f32]| {
                    let id = host.ents.spawn(cx).unwrap();
                    let m = crate::game::cod4::missile::Missile4::resting_for_test(
                        id,
                        w,
                        SHOOTER as usize,
                        v(o),
                        v(&o[3..]),
                    );
                    host.cod4_mut().missiles.push(m);
                    id.0
                };
                let (a, b) = (grenade(&wa), grenade(&wb));
                let shooter = v(&ws);
                host.cod4_mut().trace_bodies = vec![Body4 {
                    entity: SHOOTER,
                    origin: shooter,
                    mins: Vec3::new(-15.0, -15.0, 0.0),
                    maxs: Vec3::new(15.0, 15.0, 70.0),
                    contents: CONTENTS_BODY,
                    owner: None,
                }];
                let name = |e: u32, over: u32, other: u32| match e {
                    e if e == over => "self",
                    e if e == other => "other",
                    SHOOTER => "shooter",
                    _ => "none",
                };
                let mask = MASK_BULLET & !CONTENTS_BODY;
                let mut ours = Vec::new();
                for (key, over, other, at) in [("a", a, b, &wa), ("b", b, a, &wb)] {
                    let origin = v(at);
                    let top = origin + Vec3::new(0.0, 0.0, 40.0);
                    let bottom = origin - Vec3::new(0.0, 0.0, 8.0);
                    let inside = origin + Vec3::new(0.0, 0.0, 1.0);
                    let passes = [
                        ("none", NONE),
                        ("self", over),
                        ("other", other),
                        ("thrower", SHOOTER),
                        ("player", PLAYER),
                    ];
                    for (p, pass) in passes {
                        let r = locational4(host, cx, top, bottom, pass, mask).unwrap();
                        let s = locational4(host, cx, top, inside, pass, mask).unwrap();
                        let q = Query {
                            start: top,
                            end: inside,
                            mask,
                            pass,
                        };
                        let ok = q.locational_passed(host, cx);
                        let (rn, sn) = (
                            name(r.entity_num, over, other),
                            name(s.entity_num, over, other),
                        );
                        ours.push((
                            format!("{key}_{p}"),
                            rn,
                            r.fraction,
                            sn,
                            s.fraction,
                            clear(&ok),
                        ));
                    }
                }
                let start = shooter + Vec3::new(0.0, 0.0, 100.0);
                let end = shooter + Vec3::new(0.0, 0.0, 30.0);
                let t = locational4(host, cx, start, end, a, MASK_BULLET).unwrap();
                let q = Query {
                    start,
                    end,
                    mask: MASK_BULLET,
                    pass: a,
                };
                let p = q.locational_passed(host, cx);
                let retail = |key: &str| -> Vec<&str> {
                    let prefix = format!("PROBE owner {key} ");
                    let row = lines.lines().find_map(|l| l.strip_prefix(&prefix));
                    row.unwrap().split(' ').collect()
                };
                let near = |x: f32, r: &str| (x - r.parse::<f32>().unwrap()).abs() < 2e-5;
                let passed = |v: &Value, r: &str| *v == Value::Int(r.parse().unwrap());
                for (key, rn, rf, sn, sf, ok) in ours {
                    let w = retail(&key);
                    rows += 1;
                    if !(w[0] == rn && near(rf, w[1]) && w[2] == sn && near(sf, w[3]))
                        || !passed(&ok, w[4])
                    {
                        bad.push(format!(
                            "{weapon} {key}: retail {w:?}, ours {rn} {rf} {sn} {sf} {ok:?}"
                        ));
                    }
                }
                let (w, wp) = (retail("thrower_pass_a"), retail("thrower_passed_a"));
                rows += 1;
                let tn = name(t.entity_num, a, b);
                if !(w[0] == tn && near(t.fraction, w[1]) && passed(&clear(&p), wp[0])) {
                    bad.push(format!(
                        "{weapon} thrower: retail {w:?} {wp:?}, ours {tn} {} {:?}",
                        t.fraction,
                        clear(&p)
                    ));
                }
                host.cod4_mut().missiles.clear();
            });
        }
        assert_eq!(rows, 22);
        assert!(
            bad.is_empty(),
            "{} of {rows} part:\n{}",
            bad.len(),
            bad.join("\n")
        );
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

    /// One row of a body take (cod4-collision.md 3.4.1.7), the line `s` to
    /// `e` off `o`, against the take's words for `name`: `bulletTracePassed`
    /// and `sightTracePassed` with `hitCharacters` 1, `bulletTrace`'s
    /// fraction (within `tolerance`), then `bulletTracePassed` with 0. What
    /// parts, if anything.
    fn body_row(
        host: &mut GameHost,
        cx: &mut Cx,
        take: &str,
        name: &str,
        (o, s, e): (Vec3, Vec3, Vec3),
        tolerance: f32,
    ) -> Option<String> {
        let a = |hit: i32| {
            [
                Value::Vector((o + s).to_array()),
                Value::Vector((o + e).to_array()),
                Value::Int(hit),
                Value::Undefined,
            ]
        };
        let word = |v: Value| match v {
            Value::Int(i) => i.to_string(),
            v => panic!("{v:?}"),
        };
        let passed = word(bullet_trace_passed(host, cx, None, &a(1)).unwrap());
        let sight = word(sight_trace_passed(host, cx, None, &a(1)).unwrap());
        let Ok(Value::Array(arr)) = bullet_trace(host, cx, None, &a(1)) else {
            panic!("bulletTrace returns an array");
        };
        let key = ArrayKey::Str(cx.intern_exact("fraction"));
        let Value::Float(fraction) = cx.get_index(arr, key) else {
            panic!("a fraction");
        };
        let off = word(bullet_trace_passed(host, cx, None, &a(0)).unwrap());
        let w = vcod_cod4::testing::body_passed_take(take, name);
        let near = (fraction - w[2].parse::<f32>().unwrap()).abs() < tolerance;
        let words = [passed.as_str(), sight.as_str(), off.as_str()];
        (words != [w[0], w[1], w[3]] || !near)
            .then(|| format!("{name}: {passed} {sight} {fraction} {off}"))
    }

    /// The passed-trace body take (cod4-collision.md 3.4.1.7): a standing
    /// test client on retail mp_crash and lines by its capsule. Both passed
    /// traces meet it through the sight kernel, blocked along any line aimed
    /// at it that ends within its box grown by 1; `bulletTrace` meets it
    /// through the trace kernel, only where the line reaches it.
    #[test]
    fn passed_traces_meet_a_body_as_retail() {
        const GSC: &str = include_str!(
            "../../../../cod4/tests/fixtures/gsc/body_passed/maps/mp/gametypes/war.gsc"
        );
        const TAKE: &str =
            include_str!("../../../../cod4/tests/fixtures/clip/body-passed-mp_crash-1.7.txt");
        let Some(mut rt) = level() else {
            return;
        };
        rt.with_host(|host, cx| {
            // The ground under the map's middle, where the take's client stood.
            let top = Vec3::new(429.0, 126.0, 1540.0);
            let down = top - Vec3::new(0.0, 0.0, 4000.0);
            let g = locational4(host, cx, top, down, NONE, MASK_BULLET).unwrap();
            let o = vcod_common::x87::lerp_stored(top, down, g.fraction);
            assert!((o.z - 134.642).abs() < 1e-3, "{o}");
            host.cod4_mut().trace_bodies = vec![Body4 {
                entity: 0,
                origin: o,
                mins: vcod_cod4::pmove::PLAYER_MINS,
                maxs: vcod_cod4::pmove::PLAYER_MAXS,
                contents: CONTENTS_BODY,
                owner: None,
            }];
            let bad: Vec<_> = vcod_cod4::testing::body_passed_rows(GSC)
                .into_iter()
                .filter_map(|(name, s, e)| body_row(host, cx, TAKE, name, (o, s, e), 1e-6))
                .collect();
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        });
    }

    /// The poses take (cod4-collision.md 3.4.1.7): the test client standing,
    /// crouched and prone, each its box as the take's `box` lines give it,
    /// met as the standing one is; dead, met by nothing; and its clone
    /// (contents 0x4004000), which `bulletTracePassed` meets through the
    /// sight kernel with or without `hitCharacters`, `bulletTrace` as a
    /// capsule and `sightTracePassed` not at all.
    #[test]
    fn passed_traces_meet_posed_bodies_and_clones_as_retail() {
        const GSC: &str = include_str!(
            "../../../../cod4/tests/fixtures/gsc/body_passed_poses/maps/mp/gametypes/war.gsc"
        );
        const TAKE: &str =
            include_str!("../../../../cod4/tests/fixtures/clip/body-passed-poses-mp_crash-1.7.txt");
        let Some(mut rt) = level() else {
            return;
        };
        // `box <entity> <mins> <maxs> <contents> <svFlags> <origin bits>`.
        let boxes: Vec<Body4> = TAKE
            .lines()
            .filter_map(|l| l.strip_prefix("box "))
            .map(|l| {
                let w: Vec<&str> = l.split(' ').collect();
                let f = |i: usize| w[i].parse::<f32>().unwrap();
                let hex = |i: usize| u32::from_str_radix(w[i], 16).unwrap();
                let bits = |i: usize| f32::from_bits(hex(i));
                Body4 {
                    entity: w[0].parse().unwrap(),
                    origin: Vec3::new(bits(9), bits(10), bits(11)),
                    mins: Vec3::new(f(1), f(2), f(3)),
                    maxs: Vec3::new(f(4), f(5), f(6)),
                    contents: hex(7),
                    owner: None,
                }
            })
            .collect();
        let posed = |height: f32| {
            let b = boxes.iter().find(|b| b.entity == 0 && b.maxs.z == height);
            *b.unwrap()
        };
        let clone = *boxes.iter().find(|b| b.entity != 0).unwrap();
        // The dead client meets no row; its origin as the probe printed it.
        let dead = vcod_cod4::testing::body_passed_take(TAKE, "pose dead");
        let dead = Vec3::from(std::array::from_fn(|i| dead[i + 1].parse().unwrap()));
        let p = &crate::game::cod4::COD4_HOST_PROTO;
        rt.with_host(|host, cx| {
            // The clone's slot, its move state set for the `corpse_` rows only.
            let e = vcod_common::net::msg::EntityState::null(p);
            assert_eq!(host.bodies.push_raw(e, 0, None, p, None), clone.entity);
            let mut bad = Vec::new();
            let rows = vcod_cod4::testing::body_passed_rows(GSC);
            assert_eq!(rows.len(), 56);
            for (name, s, e) in rows {
                let (living, corpse) = match name.split('_').next().unwrap() {
                    "stand" => (Some(posed(70.0)), None),
                    "crouch" => (Some(posed(50.0)), None),
                    "prone" => (Some(posed(30.0)), None),
                    "dead" => (None, None),
                    "corpse" => (None, Some(clone)),
                    pose => panic!("{pose}"),
                };
                host.cod4_mut().trace_bodies = living.into_iter().collect();
                let o = living.or(corpse).map_or(dead, |b| b.origin);
                host.bodies.body_mut(clone.entity).unwrap().cod2 =
                    corpse.map(|c| crate::game::bodies::Cod2Corpse {
                        origin: c.origin,
                        maxs: c.maxs,
                        anim: None,
                    });
                // The dead origin's six digits move a world hit by 2e-6.
                let tolerance = if corpse.or(living).is_some() {
                    1e-6
                } else {
                    1e-5
                };
                bad.extend(body_row(host, cx, TAKE, name, (o, s, e), tolerance));
            }
            assert!(
                bad.is_empty(),
                "{} of 56 part:\n{}",
                bad.len(),
                bad.join("\n")
            );
        });
    }
}
