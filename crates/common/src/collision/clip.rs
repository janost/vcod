//! Contains routines ported from the Quake III Arena GPL source, Copyright (C) 1999-2005 Id Software, Inc..
//! See NOTICE.
//!
//! The primitive clips, with no world state: the capsule, brushes, model triangles and patches.

use super::{BoxTree, ModelTri, Prim, SURFACE_CLIP_EPSILON, Trace, WorldPatch};
use crate::patch::{Arith, Sweep};
use crate::terrain::CapsuleSweep;
use glam::Vec3;

/// How far outside an edge plane the static-model clip still counts a
/// crossing as inside the triangle (`cod_lnxded` rodata 0x80db974 and
/// 0x80db978: -0.001 and 1.001).
const MODEL_BARY_EPS: f32 = 0.001;

/// The capsule a trace's box becomes: the radius is the smaller of half width and half height, the
/// sphere centres sit `offset` above and below the middle, for the player 15 and 55 above the feet
/// (docs/research/cod11-mantle.md, "The player is a capsule").
#[derive(Clone, Copy)]
pub(crate) struct Capsule {
    /// From the trace origin to the box centre.
    pub(crate) center: Vec3,
    pub(crate) radius: f32,
    pub(crate) offset: Vec3,
}

impl Capsule {
    pub(crate) fn of(mins: Vec3, maxs: Vec3) -> Capsule {
        let half = (maxs - mins) * 0.5;
        let radius = half.x.min(half.z);
        Capsule {
            center: (mins + maxs) * 0.5,
            radius,
            offset: Vec3::Z * (half.z - radius),
        }
    }

    /// The capsule UO's box trace hands terrain and patches: the half width for the radius whatever
    /// the height, so a box wider than it is tall sits on its lower sphere's foot. A Panzer's hull
    /// lands where the retail capture parks it only so (`vehicle_ab`).
    pub(crate) fn wide(mins: Vec3, maxs: Vec3) -> Capsule {
        let half = (maxs - mins) * 0.5;
        Capsule {
            center: (mins + maxs) * 0.5,
            radius: half.x,
            offset: Vec3::Z * (half.z - half.x),
        }
    }
}

/// The temp box model an entity links with (`CM_TempBoxModel`), absolute. A contact names `entity`
/// ([`CollisionWorld::entity_num`](super::CollisionWorld::entity_num)) and its `hit` is
/// `Prim::Clip(contents)`.
pub fn clip_entity_box(
    trace: &mut Trace,
    start: Vec3,
    end: Vec3,
    mins: Vec3,
    maxs: Vec3,
    box_min: Vec3,
    box_max: Vec3,
    contents: u32,
    entity: u32,
) {
    let planes = [
        (Vec3::NEG_X, maxs.x - box_min.x),
        (Vec3::X, box_max.x - mins.x),
        (Vec3::NEG_Y, maxs.y - box_min.y),
        (Vec3::Y, box_max.y - mins.y),
        (Vec3::NEG_Z, maxs.z - box_min.z),
        (Vec3::Z, box_max.z - mins.z),
    ];
    let before = (trace.fraction, trace.startsolid, trace.hit);
    clip_segment(
        trace,
        start,
        end,
        &planes,
        &[],
        Vec3::ZERO,
        Prim::Clip(contents),
    );
    if (trace.fraction, trace.startsolid, trace.hit) != before {
        trace.copy = Some(entity);
    }
}

/// Where a point segment meets the brush `planes` as `trap_SightTraceToEntity` reads it
/// (cod11-combat.md 14.8.1): with no `SURFACE_CLIP_EPSILON`, so an end on or ahead of a face
/// misses. The enter fraction, 0 for a start inside.
pub fn sight_meets_brush(start: Vec3, end: Vec3, planes: &[(Vec3, f32)]) -> Option<f32> {
    let (mut enter, mut leave, mut startout) = (0.0f32, 1.0f32, false);
    for &(n, d) in planes {
        let (d1, d2) = (n.dot(start) - d, n.dot(end) - d);
        if d1 > 0.0 {
            if d2 >= 0.0 {
                return None;
            }
            startout = true;
            enter = enter.max(d1 / (d1 - d2));
        } else if d2 > 0.0 {
            leave = leave.min(d1 / (d1 - d2));
        }
    }
    (!planes.is_empty() && (!startout || enter < leave)).then_some(enter)
}

/// `CM_TraceThroughBrush` (`cod_lnxded` 0x8054e90, the `sphere.use` branch) on planes already
/// expanded by the shape: each plane against the sphere nearest it, `sphere` the capsule's offset,
/// `start` and `end` at its centre.
pub(super) fn clip_segment(
    trace: &mut Trace,
    start: Vec3,
    end: Vec3,
    planes: &[(Vec3, f32)],
    side_flags: &[u32],
    sphere: Vec3,
    prim: Prim,
) {
    let mut enter = -1.0f32;
    let mut leave = 1.0f32;
    let mut clip_normal = Vec3::ZERO;
    let mut clip_side = 0;
    let mut getout = false;
    let mut startout = false;

    for (k, &(n, d)) in planes.iter().enumerate() {
        // The sphere nearest the plane is the one the plane's normal points
        // away from.
        let shift = if n.dot(sphere) > 0.0 { -sphere } else { sphere };
        let d1 = n.dot(start + shift) - d;
        let d2 = n.dot(end + shift) - d;
        if d2 > 0.0 {
            getout = true;
        }
        if d1 > 0.0 {
            startout = true;
        }
        // entirely in front of this face
        if d1 > 0.0 && (d2 >= SURFACE_CLIP_EPSILON || d2 >= d1) {
            return;
        }
        if d1 <= 0.0 && d2 <= 0.0 {
            continue;
        }
        if d1 > d2 {
            let f = (d1 - SURFACE_CLIP_EPSILON) / (d1 - d2);
            if f > enter {
                enter = f;
                clip_normal = n;
                clip_side = k;
            }
        } else {
            let f = (d1 + SURFACE_CLIP_EPSILON) / (d1 - d2);
            if f < leave {
                leave = f;
            }
        }
    }

    if !startout {
        trace.startsolid = true;
        if !getout {
            trace.allsolid = true;
            trace.fraction = 0.0;
            trace.surface_flags = 0;
            trace.hit = Some(prim);
        }
        return;
    }
    // `<=` where Q3 has `<`; it only differs for a zero-thickness slab, which
    // no brush has.
    if enter <= leave && enter > -1.0 {
        let fraction = enter.max(0.0);
        if trace.hit.is_some() {
            note_contact(f64::from(fraction), f64::from(trace.fraction));
        }
        if fraction < trace.fraction || (fraction == trace.fraction && enter > trace.enter) {
            trace.fraction = fraction;
            trace.enter = enter;
            trace.normal = clip_normal;
            trace.surface_flags = side_flags.get(clip_side).copied().unwrap_or(0);
            trace.hit = Some(prim);
        }
    }
}

thread_local! {
    /// Set when a sweep met two contacts so close that the clip order decides which it reports:
    /// brushes a few float steps apart, or a terrain contact within its `FRACTION_EPS` of another.
    /// Retail's leaf order settles those (`walk_tree`).
    pub(super) static NEAR_TIE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How far apart two contacts' fractions may sit and still be ordered by
/// the walk: twice the terrain back-off, and a margin over a brush's float
/// steps.
pub(super) const TIE_WINDOW: f64 = 2.0 * crate::terrain::FRACTION_EPS as f64 + 1e-6;

/// Notes a contact at `candidate` met while the trace already held one at
/// `fraction`, kept or not.
pub(crate) fn note_contact(candidate: f64, fraction: f64) {
    if (candidate - fraction).abs() <= TIE_WINDOW {
        NEAR_TIE.set(true);
    }
}

/// Retail's brush clip, capsule arm (`cod_lnxded` 0x8054e90, 0x8055080-0x8055176), on
/// `brush_side_planes`: `planes` starts with the six axial sides, which take the capsule as its
/// box. `sphere` is the sphere offset in the brush's frame (movers doc 21).
pub(super) fn clip_brush_capsule(
    trace: &mut Trace,
    sw: &CapsuleSweep,
    sphere: Vec3,
    planes: &[(Vec3, f32)],
    side_flags: &[u32],
    prim: Prim,
    arith: Arith,
    same_model: bool,
) {
    let d = f64::from;
    let r = sw.radius;
    // The capsule's box in the brush's frame, each axis `|offset| + radius` (0x8056310, read at
    // `+0x10c`).
    let ext = [0, 1, 2].map(|i| sphere[i].abs() + r);
    let (start, end) = (Vec3::from(sw.start), Vec3::from(sw.end));
    let msvc = arith == Arith::Msvc;
    let far = |n: Vec3, dist: f32| {
        let toward = if crate::x87::dot(n, sphere) > 0.0 {
            -sphere
        } else {
            sphere
        };
        // Windows keeps the pushed distance and the shifted start and stores only the shifted end
        // (CoDMP15.exe 0x4251c7, 0x4251fb, 0x42521e).
        let pushed = if msvc { d(dist) + d(r) } else { d(dist + r) };
        let d1 = if msvc {
            let (p, n) = (start.as_dvec3() + toward.as_dvec3(), n.as_dvec3());
            (n.x * p.x + n.y * p.y) + n.z * p.z - pushed
        } else {
            crate::x87::dot(n, start + toward) - pushed
        };
        (d1, crate::x87::dot(n, end + toward) - pushed)
    };
    let sides = BrushSides {
        start: sw.start,
        end: sw.end,
        ext,
        planes,
        side_flags,
        prim,
        arith,
        same_model,
    };
    sides.clip(trace, far);
}

/// The box arm of the same clip (UO `coduo_lnxded` 0x8058f0a, 0x80593dc; coduo-vehicles.md 17.5):
/// the axial sides against the half size, every other side's distance pulled in by the box corner
/// its normal points away from, stored. A leave fraction takes no `SURFACE_CLIP_EPSILON`.
pub(super) fn clip_brush_box(
    trace: &mut Trace,
    start: Vec3,
    end: Vec3,
    mins: Vec3,
    maxs: Vec3,
    planes: &[(Vec3, f32)],
    side_flags: &[u32],
    prim: Prim,
    arith: Arith,
    same_model: bool,
) {
    let off = (mins + maxs) * 0.5;
    let (s, e) = (start + off, end + off);
    let (lo, hi) = (mins - off, maxs - off);
    let far = |n: Vec3, dist: f32| {
        let corner = Vec3::new(
            if n.x < 0.0 { hi.x } else { lo.x },
            if n.y < 0.0 { hi.y } else { lo.y },
            if n.z < 0.0 { hi.z } else { lo.z },
        );
        let pulled = arith.var(f64::from(dist) - crate::x87::dot(corner, n));
        (
            crate::x87::dot(n, s) - pulled,
            crate::x87::dot(n, e) - pulled,
        )
    };
    let sides = BrushSides {
        start: s.to_array(),
        end: e.to_array(),
        ext: hi.to_array(),
        planes,
        side_flags,
        prim,
        arith,
        same_model,
    };
    sides.clip(trace, far);
}

/// One brush as both arms of retail's brush clip walk it.
struct BrushSides<'a> {
    start: [f32; 3],
    end: [f32; 3],
    /// The shape's reach along each axis, which the axial sides add.
    ext: [f32; 3],
    planes: &'a [(Vec3, f32)],
    side_flags: &'a [u32],
    prim: Prim,
    arith: Arith,
    same_model: bool,
}

impl BrushSides<'_> {
    /// The side walk: the axial sides in the binary's order (mins x, y, z, then maxs), then the
    /// rest through `far`'s distances. The enter fraction is stored, the leave fraction starts at
    /// the trace's and takes no epsilon. 1.5b's (0x80590d6) stores all of them.
    fn clip(&self, trace: &mut Trace, mut far: impl FnMut(Vec3, f32) -> (f64, f64)) {
        let &BrushSides {
            start,
            end,
            ext,
            planes,
            side_flags,
            prim,
            arith,
            same_model,
        } = self;
        let d = f64::from;
        let var = |x: f64| arith.var(x);
        let mut enter = 0.0f32;
        let frac0 = d(trace.fraction);
        let mut leave = frac0;
        let mut allsolid = true;
        let mut lead: Option<(Vec3, usize)> = None;
        let contact = trace.hit.is_some();
        // A contact that repeats the trace's own (same fraction, side and
        // surface, a brush of the same model) reads alike in either order.
        let (frac_f, normal0, flags0) = (trace.fraction, trace.normal, trace.surface_flags);
        let repeats = |f: f32, normal: Vec3, k: usize| {
            same_model
                && f == frac_f
                && normal == normal0
                && side_flags.get(k).copied().unwrap_or(0) == flags0
        };
        // `false` when the side rules the brush out. The Windows clients store `d1`, the enter
        // path's gap and both fractions only (CoDMP15.exe 0x424fc0, cod15-movement.md 8).
        let gcc = |x: f64| arith.gcc_var(x);
        let mut side = |d1: f64, d2: f64, normal: Vec3, k: usize| -> bool {
            let (d1, d2) = (var(d1), gcc(d2));
            if d1 <= 0.0 {
                let gap = gcc(d1 - d2);
                if d2 > 0.0 {
                    allsolid = false;
                    if leave * gap < d1 {
                        leave = var(d1 / gap);
                        if leave <= d(enter) {
                            return false;
                        }
                    }
                }
                return true;
            }
            let gap = var(d1 - d2);
            if d2 > 0.0 {
                if gap <= 0.0 || d(SURFACE_CLIP_EPSILON) <= d2 {
                    return false;
                }
                allsolid = false;
            }
            let back = gcc(d1 - d(SURFACE_CLIP_EPSILON));
            if d(enter) * gap < back {
                let e = back / gap;
                enter = e as f32;
                if leave <= gcc(e) {
                    // Entering at about the trace's fraction is a tie the walk
                    // order settles (`walk_tree`).
                    if contact && leave == frac0 && !repeats(e as f32, normal, k) {
                        note_contact(gcc(e), frac0);
                    }
                    return false;
                }
                lead = Some((normal, k));
            } else if lead.is_none() {
                lead = Some((normal, k));
            }
            true
        };
        for (k, sign) in [(0usize, -1.0f64), (1, 1.0)] {
            for axis in 0..3 {
                let (n, dist) = planes[axis * 2 + k];
                let bound = d(dist) * sign;
                let d1 = (d(start[axis]) - bound) * sign - d(ext[axis]);
                let d2 = (d(end[axis]) - bound) * sign - d(ext[axis]);
                if !side(d1, d2, n, axis * 2 + k) {
                    return;
                }
            }
        }
        for (k, &(n, dist)) in planes.iter().enumerate().skip(6) {
            let (d1, d2) = far(n, dist);
            if !side(d1, d2, n, k) {
                return;
            }
        }
        match lead {
            None => {
                trace.startsolid = true;
                if allsolid {
                    trace.allsolid = true;
                    trace.fraction = 0.0;
                    trace.surface_flags = 0;
                    trace.hit = Some(prim);
                }
            }
            Some((normal, k)) => {
                if contact && !repeats(enter, normal, k) {
                    note_contact(f64::from(enter), frac0);
                }
                trace.fraction = enter;
                trace.enter = enter;
                trace.normal = normal;
                trace.surface_flags = side_flags.get(k).copied().unwrap_or(0);
                trace.hit = Some(prim);
            }
        }
    }
}

/// Retail's static-model clip on one triangle (`cod_lnxded` 0x80c203c; its point-vs-terrain arm,
/// 0x8052894, has the same epsilons), front side only. A nearer hit replaces the trace's, a tie
/// only with `takes_tie`. Retail leaves a fraction under 0, ours clamps. True when it replaced.
pub(super) fn clip_segment_model(
    trace: &mut Trace,
    start: Vec3,
    end: Vec3,
    mt: &ModelTri,
    prim: Prim,
    takes_tie: bool,
) -> bool {
    let [a, b, c] = mt.tri;
    let n = (b - a).cross(c - a).normalize();
    let d1 = n.dot(start - a);
    let d2 = n.dot(end - a);
    if !(d2 < 0.0 && d1 >= 0.0) {
        return false;
    }
    let f = (d1 - SURFACE_CLIP_EPSILON) / (d1 - d2);
    if f > trace.fraction || f == trace.fraction && !takes_tie {
        return false;
    }
    let p = start + (end - start) * (d1 / (d1 - d2));
    // Barycentrics of `p` in the triangle's plane: p = a + u (c - a) + v (b - a).
    let (e1, e2, w) = (c - a, b - a, p - a);
    let (d11, d12, d22) = (e1.dot(e1), e1.dot(e2), e2.dot(e2));
    let (dw1, dw2) = (w.dot(e1), w.dot(e2));
    let det = d11 * d22 - d12 * d12;
    if det.abs() < 1e-12 {
        return false;
    }
    let u = (d22 * dw1 - d12 * dw2) / det;
    let v = (d11 * dw2 - d12 * dw1) / det;
    if u < -MODEL_BARY_EPS || v < -MODEL_BARY_EPS || u + v > 1.0 + MODEL_BARY_EPS {
        return false;
    }
    trace.fraction = f.max(0.0);
    trace.enter = f;
    trace.normal = n;
    trace.surface_flags = mt.surface_flags;
    trace.hit = Some(prim);
    true
}

/// A box round every point [`clip_segment_model`] takes for one on the triangle: past the corners by
/// its barycentric slack, and by the rounding, which grows as the triangle gets thinner.
pub(super) fn model_tri_box(mt: &ModelTri) -> (Vec3, Vec3) {
    let [a, b, c] = mt.tri;
    let (e1, e2) = (c - a, b - a);
    // One over the squared sine of the angle at `a`.
    let thin = e1.length_squared() * e2.length_squared() / e1.cross(e2).length_squared();
    let slack = (e1.length() + e2.length()) * (3.0 * MODEL_BARY_EPS + 4e-6 * thin);
    match thin < 1e4 {
        true => (a.min(b).min(c) - slack, a.max(b).max(c) + slack),
        // Too thin to say where its clip hits.
        false => (Vec3::NEG_INFINITY, Vec3::INFINITY),
    }
}

/// The nearest hit under `fraction` of a point segment on one model's collision triangles, both in
/// one frame: its fraction, normal and surface flags. Retail's entity pass runs it on a linked
/// xmodel entity (docs/research/cod11-combat.md 2.7).
pub fn clip_model_tris(
    start: Vec3,
    end: Vec3,
    tris: &[ModelTri],
    mask: u32,
    fraction: f32,
) -> Option<(f32, Vec3, u32)> {
    let mut trace = Trace {
        fraction,
        ..Trace::clear(end)
    };
    for (i, mt) in tris.iter().enumerate() {
        if mt.contents & mask != 0 {
            clip_segment_model(&mut trace, start, end, mt, Prim::Model(i as u32), false);
        }
    }
    trace
        .hit
        .map(|_| (trace.fraction, trace.normal, trace.surface_flags))
}

/// One xmodel collision surface of a posed model: its run in the model's
/// triangle list, the map from the model's frame into its bone's posed
/// frame (`bone = rot * p + pos`) and its stored bounds there.
#[derive(Clone, Debug)]
pub struct ModelSurf {
    pub tris: std::ops::Range<usize>,
    pub rot: glam::Quat,
    pub pos: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
}

/// [`clip_model_tris`] a surface at a time (1.1d 0x80c203c, 1.5b 0x80cf4fe, `coduo_lnxded`
/// 0x80c4892; cod11-combat.md 2.7.1): one is tried only when the segment enters its bounds before
/// the best fraction (0x805e387, no epsilon). A later triangle can lose to an earlier, farther one.
pub fn clip_model_surfs(
    start: Vec3,
    end: Vec3,
    tris: &[ModelTri],
    surfs: &[ModelSurf],
    mask: u32,
    fraction: f32,
) -> Option<(f32, Vec3, u32)> {
    let mut trace = Trace {
        fraction,
        ..Trace::clear(end)
    };
    clip_surfs(&mut trace, start, end, tris, surfs, &[], mask, false);
    trace
        .hit
        .map(|_| (trace.fraction, trace.normal, trace.surface_flags))
}

/// The walk of [`clip_model_surfs`] into `trace`, each hit naming its triangle as [`Prim::Model`].
/// With `takes_tie` the first hit may tie the trace's fraction, the rest must beat it. `trees` are
/// the surfaces' own, or none. Whether any hit replaced the trace's.
pub(super) fn clip_surfs(
    trace: &mut Trace,
    start: Vec3,
    end: Vec3,
    tris: &[ModelTri],
    surfs: &[ModelSurf],
    trees: &[Option<BoxTree>],
    mask: u32,
    mut takes_tie: bool,
) -> bool {
    let mut hit = false;
    let mut near = Vec::new();
    for (k, s) in surfs.iter().enumerate() {
        let Some(first) = tris.get(s.tris.start) else {
            continue;
        };
        if first.contents & mask == 0 {
            continue;
        }
        let (bs, be) = (s.rot * start + s.pos, s.rot * end + s.pos);
        if segment_misses_box(bs, be, s.mins, s.maxs, trace.fraction) {
            continue;
        }
        let mut clip = |i: usize| {
            let prim = Prim::Model(i as u32);
            if clip_segment_model(trace, start, end, &tris[i], prim, takes_tie) {
                hit = true;
                takes_tie = false;
            }
        };
        match trees.get(k) {
            // To the segment's end: a hit is pulled back from the plane it crosses past `trace`.
            Some(Some(tree)) => {
                tree.candidates(start, end, 1.0, &mut near);
                near.iter().for_each(|&i| clip(s.tris.start + i as usize));
            }
            _ => s.tris.clone().for_each(clip),
        }
    }
    hit
}

/// `coduo_lnxded` 0x805e387 (1.1d `cod_lnxded` 0x805a788, 1.5b 0x805e553):
/// whether the segment's part up to `max` misses the box, slab by slab, the
/// minimum faces first.
pub fn segment_misses_box(start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, max: f32) -> bool {
    let (mut lo, mut hi) = (0.0f32, max);
    for (sign, b) in [(-1.0f32, mins), (1.0, maxs)] {
        for i in 0..3 {
            let f1 = (start[i] - b[i]) * sign;
            let f2 = (end[i] - b[i]) * sign;
            if 0.0 < f1 {
                if 0.0 < f2 {
                    return true;
                }
                if lo * (f1 - f2) < f1 {
                    lo = f1 / (f1 - f2);
                    if hi <= lo {
                        return true;
                    }
                }
            } else if 0.0 < f2 && hi * (f1 - f2) < f1 {
                hi = f1 / (f1 - f2);
                if hi <= lo {
                    return true;
                }
            }
        }
    }
    false
}

/// What a brush clip sweeps: the capsule every movement trace is, or the
/// plain box of retail's `trap_Trace`, which `G_MoverPush` tests bodies with.
#[derive(Clone, Copy)]
pub(super) enum Shape {
    /// The capsule and the box it was made of.
    Capsule(Capsule, Vec3, Vec3),
    Box(Vec3, Vec3),
}

/// A brush's planes pushed out by the capsule's radius, Q3's
/// `dist = plane->dist + tw->sphere.radius`.
pub(super) fn expand_brush(planes: &[(Vec3, f32)], radius: f32, out: &mut Vec<(Vec3, f32)>) {
    out.clear();
    for &(n, d) in planes {
        out.push((n, d + radius));
    }
}

/// Whether a sweep reaches `patch`'s clip at all: a position test always
/// does, a moving sweep when its bounds meet the patch's box.
pub(super) fn patch_meets(
    start: Vec3,
    end: Vec3,
    capsule: Capsule,
    patch: &WorldPatch,
    arith: Arith,
    uo: bool,
) -> bool {
    if start == end {
        return true;
    }
    let collide = patch.clip(arith, uo);
    let (lo, hi) = (collide.mins, collide.maxs);
    let (s, e) = (
        (start + capsule.center).to_array(),
        (end + capsule.center).to_array(),
    );
    if capsule.radius == 0.0 {
        crate::terrain::segment_bounds_meet(lo, hi, s, e, arith)
    } else {
        crate::terrain::capsule_bounds_meet(lo, hi, s, e, capsule.offset.z, capsule.radius)
    }
}

/// One patch against a trace, the `CM_TraceThroughPatch` arm of the leaf walk (`cod_lnxded`
/// 0x8055608): a still trace is a position test, the only one that reads `startsolid`. A moving one
/// must meet the patch's box, a unit grown (0x8054c48 at 0x80556e9). A hit must be strictly closer.
pub(super) fn clip_patch(
    trace: &mut Trace,
    start: Vec3,
    end: Vec3,
    capsule: Capsule,
    patch: &WorldPatch,
    arith: Arith,
    uo: bool,
    prim: Prim,
) {
    let collide = patch.clip(arith, uo);
    let sweep = if capsule.radius == 0.0 {
        Sweep::Point
    } else {
        Sweep::Capsule {
            radius: capsule.radius,
            offset: capsule.offset.z,
        }
    };
    let (s, e) = (start + capsule.center, end + capsule.center);
    if start == end {
        if collide.position_test(s.to_array(), sweep, arith) {
            trace.startsolid = true;
            trace.allsolid = true;
            trace.fraction = 0.0;
            trace.hit = Some(prim);
        }
        return;
    }
    if !patch_meets(start, end, capsule, patch, arith, uo) {
        return;
    }
    let (s, e) = (s.to_array(), e.to_array());
    let Some(hit) = collide.trace(s, e, sweep, trace.fraction, arith) else {
        return;
    };
    trace.fraction = hit.fraction;
    trace.enter = hit.raw;
    trace.normal = Vec3::from_array(hit.normal);
    trace.surface_flags = patch.surface_flags;
    trace.hit = Some(prim);
}

/// One patch against a point sight trace (1.1d 0x8057240): the bounds test (0x8054c48), then
/// [`PatchCollide::sight_point`](crate::patch::PatchCollide::sight_point), whose 0.125 reaches past
/// the end (cod11-combat.md 14.8.4).
pub(super) fn sight_patch(
    trace: &mut Trace,
    start: Vec3,
    end: Vec3,
    patch: &WorldPatch,
    arith: Arith,
    uo: bool,
    prim: Prim,
) {
    if !patch_meets(
        start,
        end,
        Capsule::of(Vec3::ZERO, Vec3::ZERO),
        patch,
        arith,
        uo,
    ) {
        return;
    }
    let collide = patch.clip(arith, uo);
    if let Some(f) = collide.sight_point(start.to_array(), end.to_array(), arith)
        && f < trace.fraction
    {
        trace.fraction = f;
        trace.hit = Some(prim);
    }
}

/// The sweep `CM_BoxTrace` (`cod_lnxded` 0x8056310, 0x80563d1-0x805644b) hands the terrain clip:
/// start and end at the box centre, the delta, the capsule's radius and half height.
pub(super) fn capsule_sweep(start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3) -> CapsuleSweep {
    let off = (mins + maxs) * 0.5;
    let (s, e) = (start + off, end + off);
    let delta: [f32; 3] =
        std::array::from_fn(|i| (f64::from(end[i]) + f64::from(off[i]) - f64::from(s[i])) as f32);
    let sq = |i: usize| f64::from(delta[i]) * f64::from(delta[i]);
    let size = maxs - off;
    CapsuleSweep {
        start: s.to_array(),
        end: e.to_array(),
        delta,
        delta_sq: ((sq(0) + sq(1)) + sq(2)) as f32,
        radius: if size.z < size.x { size.z } else { size.x },
        half_height: size.z,
    }
}
