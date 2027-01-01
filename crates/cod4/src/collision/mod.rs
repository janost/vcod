//! CoD4 1.7's world collision (`docs/research/cod4-collision.md`): the map zone's `clipMap_t` as
//! the shared [`vcod_common::clipmap::ClipMap`], with its submodels (`cmodel_t`) and the static
//! models' point clip. The leaf brush trees come prebuilt in the zone, in the shape CoD2 builds at
//! load ([`BrushNode`]); the triangles carry no planes and go through the kernels' indexed arm
//! ([`IndexedMesh`]).

#![allow(clippy::neg_cmp_op_on_partial_ord)]

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use glam::{DMat3, DVec3, Vec3};
use vcod_common::clipmap::{
    self, BrushNode, CBrush, CLeaf, CNode, CPlane, ClipTrace, CollAabbTree, CollBorder,
    CollPartition, IndexedMesh, TraceFloats,
};
use vcod_common::collision::{BoxTree, WorldClip};
use vcod_common::treecheck::{RUN_FOLD, check_runs};

use crate::assets::Assets;
use crate::assets::model::{XModel, XModelCollSurf};
use crate::assets::world;
use crate::walk::{f32_at, i16_at, i32_at, u16_at, u32_at};
use crate::zone::Pointer;

mod pieces;

pub(crate) use pieces::face_neighbours;
pub use pieces::{BrushFaces, Piece};

pub use vcod_common::clipmap::{
    CONTENTS_BODY, CONTENTS_GLASS, CONTENTS_PLAYERCLIP, CONTENTS_SOLID, MASK_PLAYERSOLID,
    SURF_LADDER,
};

/// `CM_Trace`'s closing rule: a contact no kernel called walkable is
/// walkable when its normal climbs at least this steeply.
pub const WALKABLE_NORMAL_Z: f32 = 0.7;
/// `EQUAL_EPSILON`, the static model triangles' barycentric slack.
const EQUAL_EPS: f32 = 0.001;
/// `SURFACE_CLIP_EPSILON`.
const CLIP_EPS: f32 = 0.125;

/// A `cmodel_t` (0x48): bounds, radius and the leaf its brushes and
/// triangles hang off.
#[derive(Clone, Copy, Debug)]
pub struct Submodel {
    pub mins: Vec3,
    pub maxs: Vec3,
    pub radius: f32,
    pub leaf: CLeaf,
}

/// A `cStaticModel_s` (0x50) with its xmodel's collision.
#[derive(Clone, Debug)]
pub struct StaticModel {
    pub origin: Vec3,
    /// `invScaledAxis` rows: world to model is `d.x r0 + d.y r1 + d.z r2`.
    pub inv_axis: [Vec3; 3],
    pub absmin: Vec3,
    pub absmax: Vec3,
    /// The xmodel's `contents`, what the point trace masks first.
    pub contents: u32,
    /// `collLod` below 0: the model clips nothing.
    pub no_collision: bool,
    pub surfs: Arc<Vec<XModelCollSurf>>,
}

/// The world's clip map: model 0 in [`world`](Self::world), the
/// submodels after it, the static models beside.
#[derive(Clone, Debug)]
pub struct ClipMap {
    pub name: String,
    /// A hash of the clip map's arrays as the zone holds them
    /// ([`content_hash`]): what the server's bots key their graph on disk by.
    pub checksum: u64,
    pub world: clipmap::ClipMap,
    /// `cmodels`; index 0 is the world's own and traces as [`Self::world`].
    pub submodels: Vec<Submodel>,
    pub static_models: Vec<StaticModel>,
    /// The boxes of [`Self::static_models`] that can stop a trace.
    static_tree: BoxTree,
    /// Per static model, its surfaces' triangle trees ([`tri_trees`]).
    static_tris: Vec<Arc<Vec<Option<BoxTree>>>>,
    /// Per brush, each face's neighbours in winding order ([`BrushFaces::adjacent`]): `cbrush_t`
    /// +0x30, +0x34 and +0x40 (the axial faces' first and count, `[is_max][axis]`), a side's +8 and
    /// +0xa. Empty when built without them.
    pub brush_adjacent: Vec<Vec<Vec<u8>>>,
}

impl ClipMap {
    pub fn new(
        name: String,
        checksum: u64,
        world: clipmap::ClipMap,
        submodels: Vec<Submodel>,
        static_models: Vec<StaticModel>,
    ) -> ClipMap {
        let solid = |(_, m): &(usize, &StaticModel)| !m.no_collision && m.contents != 0;
        let boxes = (static_models.iter().enumerate())
            .filter(solid)
            .map(|(i, m)| (i as u32, m.absmin, m.absmax));
        let mut trees = HashMap::new();
        ClipMap {
            name,
            checksum,
            world,
            submodels,
            static_tree: BoxTree::build(boxes.collect()),
            static_tris: (static_models.iter())
                .map(|m| {
                    let trees = trees.entry(Arc::as_ptr(&m.surfs));
                    trees.or_insert_with(|| tri_trees(&m.surfs)).clone()
                })
                .collect(),
            static_models,
            brush_adjacent: Vec::new(),
        }
    }

    /// The clip map of a map zone walked with
    /// [`crate::walk::Keep::Collision`] or more: its one `col_map_mp` or
    /// `col_map_sp`.
    pub fn from_assets(a: &Assets) -> Result<ClipMap> {
        Self::from_zones(a, &[])
    }

    /// [`Self::from_assets`] with the zones loaded before the map's: a static model the map zone
    /// only names (a leading comma) clips with the first model of that name in `refs`
    /// (`DB_FindXAssetHeader`).
    pub fn from_zones(a: &Assets, refs: &[&Assets]) -> Result<ClipMap> {
        let c = match (&a.clip_maps_pvs[..], &a.clip_maps[..]) {
            ([c], []) => c,
            ([], [c]) => &c.0,
            (p, s) => bail!("{} + {} clip maps", p.len(), s.len()),
        };
        build(c, a, refs).with_context(|| c.name.clone())
    }

    /// `CM_BoxTrace` on model 0 and `CM_Trace`'s closing walkable rule.
    pub fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> ClipTrace {
        close(self.world.trace(start, end, mins, maxs, mask))
    }

    /// [`Self::trace`] as the client's `CM_Trace` (0x4f4d30) rounds it
    /// (cod4-collision.md 2, 3).
    pub fn trace_client(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
    ) -> ClipTrace {
        close(
            self.world
                .trace_as(TraceFloats::Cod4Client, start, end, mins, maxs, mask),
        )
    }

    /// `CM_BoxTrace` on clip model `model`: 0 the world, else the
    /// submodel's leaf alone, in the model's frame.
    pub fn trace_model(
        &self,
        model: usize,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
    ) -> ClipTrace {
        if model == 0 {
            return self.trace(start, end, mins, maxs, mask);
        }
        let leaf = &self.submodels[model].leaf;
        close(self.world.trace_in_leaf(leaf, start, end, mins, maxs, mask))
    }

    /// Every brush under submodel `model`'s leaf as clip planes `(normal, dist)`, the six axial
    /// ones first; inside is `normal . p <= dist` on all. Empty for the world (0).
    pub fn submodel_brush_planes(&self, model: usize) -> Vec<Vec<(Vec3, f32)>> {
        let Some(sub) = self.submodels.get(model).filter(|_| model != 0) else {
            return Vec::new();
        };
        let w = &self.world;
        let mut found: Vec<u16> = Vec::new();
        let mut stack = vec![sub.leaf.brush_node as usize];
        while let Some(n) = stack.pop() {
            if n == 0 {
                continue;
            }
            match w.brush_nodes[n] {
                BrushNode::Leaf { first, count, .. } => {
                    found.extend(&w.leaf_brush_list[first as usize..][..count as usize]);
                }
                BrushNode::Split {
                    straddlers,
                    children,
                    ..
                } => {
                    if straddlers {
                        stack.push(n + 1);
                    }
                    stack.extend(children.iter().map(|&c| n + c as usize));
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        found
            .iter()
            .map(|&b| self.brush_planes(b as usize))
            .collect()
    }

    /// Brush `b`'s clip planes `(normal, dist)`, the six axial ones first.
    fn brush_planes(&self, b: usize) -> Vec<(Vec3, f32)> {
        let w = &self.world;
        let b = &w.brushes[b];
        let mut planes = Vec::with_capacity(6 + b.sides.len());
        for k in 0..3 {
            let mut n = Vec3::ZERO;
            n[k] = 1.0;
            planes.push((n, b.maxs[k]));
            planes.push((-n, -b.mins[k]));
        }
        planes.extend(b.sides.iter().map(|&(pi, _)| {
            let p = w.planes[pi as usize];
            (p.normal, p.dist)
        }));
        planes
    }

    /// `CM_PointContents` on model 0.
    pub fn point_contents(&self, p: Vec3) -> u32 {
        self.world.point_contents(p)
    }

    /// `CM_PointContents` on clip model `model`.
    pub fn point_contents_model(&self, model: usize, p: Vec3) -> u32 {
        if model == 0 {
            return self.point_contents(p);
        }
        self.world
            .point_contents_in_leaf(&self.submodels[model].leaf, p)
    }

    /// `CM_PointTraceStaticModels` through `XModelTraceLine`: the model hit last. Retail walks its
    /// world sectors; vcod walks a box tree's candidates in index order, which differs only on
    /// exact ties.
    pub fn trace_static_models(
        &self,
        start: Vec3,
        end: Vec3,
        mask: u32,
        tr: &mut ClipTrace,
    ) -> Option<usize> {
        self.static_models_until(start, end, mask, 0.0, tr)
    }

    /// [`Self::trace_static_models`], over at the first contact at or under the fraction `stop`.
    pub fn static_models_until(
        &self,
        start: Vec3,
        end: Vec3,
        mask: u32,
        stop: f32,
        tr: &mut ClipTrace,
    ) -> Option<usize> {
        let mut hit = None;
        let mut near = Vec::new();
        self.static_tree
            .candidates(start, end, tr.fraction, &mut near);
        for i in near.into_iter().map(|i| i as usize) {
            let sm = &self.static_models[i];
            if sm.contents & mask == 0 || box_misses(start, end, sm.absmin, sm.absmax, tr.fraction)
            {
                continue;
            }
            let axis = sm.inv_axis.map(|a| a.as_dvec3());
            let local = |p: Vec3| {
                // The row vector `p - origin` times the matrix, all kept on
                // the stack until each component's store (0x8118699..0x8118745).
                let d = p.as_dvec3() - sm.origin.as_dvec3();
                (axis[0] * d.x + axis[1] * d.y + axis[2] * d.z).as_vec3()
            };
            let trees = &self.static_tris[i];
            if trace_surfs(&sm.surfs, trees, local(start), local(end), mask, stop, tr) {
                // Each dot kept on the stack and stored, then `Vec3NormalizeTo`'s rounding
                // (cod4-collision.md 4).
                let n = tr.normal.as_dvec3();
                let world = Vec3::new(
                    n.dot(axis[0]) as f32,
                    n.dot(axis[1]) as f32,
                    n.dot(axis[2]) as f32,
                );
                tr.normal = vcod_common::x87::normalize_to(world);
                hit = Some(i);
                if tr.fraction <= stop {
                    break;
                }
            }
        }
        hit
    }

    /// The bounds of every brush with a [`SURF_LADDER`] side.
    pub fn ladder_boxes(&self) -> Vec<(Vec3, Vec3)> {
        self.world.ladder_boxes()
    }

    /// The leafs the BSP's nodes reach, in index order. The leaf array
    /// ends with one more per submodel, which no node names.
    pub fn world_leafs(&self) -> Vec<usize> {
        let mut seen = vec![false; self.world.leafs.len()];
        let mut stack = vec![0i32];
        while let Some(n) = stack.pop() {
            if n < 0 {
                seen[!n as usize] = true;
            } else {
                stack.extend(self.world.nodes[n as usize].children);
            }
        }
        (0..seen.len()).filter(|&i| seen[i]).collect()
    }

    /// The brushes clip model `model`'s leaf brush tree names, each once:
    /// for the world, those of the leafs its nodes reach.
    pub fn model_brushes(&self, model: usize) -> Vec<u16> {
        let leaf = if model == 0 {
            None
        } else {
            Some(self.submodels[model].leaf)
        };
        let roots: Vec<u32> = match leaf {
            Some(l) => vec![l.brush_node],
            None => self
                .world_leafs()
                .into_iter()
                .map(|l| self.world.leafs[l].brush_node)
                .collect(),
        };
        let mut seen = vec![false; self.world.brushes.len()];
        let mut out = Vec::new();
        for r in roots.into_iter().filter(|&r| r != 0) {
            let mut stack = vec![r as usize];
            while let Some(n) = stack.pop() {
                match self.world.brush_nodes[n] {
                    BrushNode::Leaf { first, count, .. } => {
                        for &b in &self.world.leaf_brush_list[first as usize..][..count as usize] {
                            if !std::mem::replace(&mut seen[b as usize], true) {
                                out.push(b);
                            }
                        }
                    }
                    BrushNode::Split {
                        straddlers,
                        children,
                        ..
                    } => {
                        if straddlers {
                            stack.push(n + 1);
                        }
                        stack.extend(children.map(|c| n + c as usize));
                    }
                }
            }
        }
        out
    }
}

impl WorldClip for ClipMap {
    fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> ClipTrace {
        ClipMap::trace(self, start, end, mins, maxs, mask)
    }

    fn point_contents(&self, p: Vec3) -> u32 {
        ClipMap::point_contents(self, p)
    }

    fn shot_mask(&self) -> u32 {
        vcod_common::contents::cod4::MASK_SHOT
    }

    fn ladder_boxes(&self) -> Vec<(Vec3, Vec3)> {
        ClipMap::ladder_boxes(self)
    }

    fn has_ladder(&self) -> bool {
        let mut surfs = self.static_models.iter().flat_map(|m| m.surfs.iter());
        self.world.has_ladder() || surfs.any(|s| s.surface_flags as u32 & SURF_LADDER != 0)
    }
}

/// `CM_Trace`'s last step: a contact the kernels left unwalkable, not
/// started solid, is walkable on a steep enough normal.
fn close(mut t: ClipTrace) -> ClipTrace {
    if !t.walkable && !t.startsolid {
        t.walkable = t.normal.z >= WALKABLE_NORMAL_Z;
    }
    t
}

/// `CM_TraceBox` for a point: whether the segment misses the box or meets
/// it no nearer than `fraction`.
fn box_misses(start: Vec3, end: Vec3, lo: Vec3, hi: Vec3, fraction: f32) -> bool {
    let (mut enter, mut leave) = (0.0f32, fraction);
    for k in 0..3 {
        let d = end[k] - start[k];
        if d == 0.0 {
            if start[k] < lo[k] || start[k] > hi[k] {
                return true;
            }
            continue;
        }
        let (mut a, mut b) = ((lo[k] - start[k]) / d, (hi[k] - start[k]) / d);
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        enter = enter.max(a);
        leave = leave.min(b);
        if leave < enter {
            return true;
        }
    }
    false
}

/// Whether `SV_TracePassed`'s temp box arm (0x817d744 into 0x811dfe6 and 0x811c4ee) stops a point
/// sweep on a box of no size at `at`, a model-less script model's (cod4-collision.md 3.4.1.6).
pub fn sight_meets_point(start: Vec3, end: Vec3, at: Vec3) -> bool {
    sight_meets_capsule(start, end, at, Vec3::ZERO, Vec3::ZERO)
}

/// `SV_TracePassed`'s temp box arm (0x817d998 into 0x811dfe6 and 0x811c4ee;
/// cod4-collision.md 3.4.1.6, 3.4.1.7): whether a point sweep stops on the box at `origin`, as a
/// capsule. The backoff is a length, so a line that ends just short of it can stop too.
pub fn sight_meets_capsule(start: Vec3, end: Vec3, origin: Vec3, mins: Vec3, maxs: Vec3) -> bool {
    // Into the model's frame, each coordinate stored (0x811e06e..0x811e093).
    let (s, e) = (start - origin, end - origin);
    for i in 0..3 {
        let (lo, hi) = (f64::from(s[i].min(e[i])), f64::from(s[i].max(e[i])));
        if lo > f64::from(maxs[i]) + 1.0 || hi < f64::from(mins[i]) - 1.0 {
            return false;
        }
    }
    let d = e - s;
    // The capsule, its halves kept on the stack (0x811ca0a..0x811cab9).
    let centre = (mins.as_dvec3() + maxs.as_dvec3()) * 0.5;
    let half = maxs.as_dvec3() - centre;
    let r = (if half.x > half.z { half.z } else { half.x }) as f32;
    let h64 = half.z - f64::from(r);
    let h = h64 as f32;
    let c = centre.as_vec3();
    let top = Vec3::new(c.x, c.y, (centre.z + h64) as f32);
    let bottom = Vec3::new(c.x, c.y, (centre.z - h64) as f32);
    if s.z > top.z {
        if sight_sphere(s, d, top, r) {
            return true;
        }
        if d.z >= 0.0 {
            return false;
        }
    } else if bottom.z > s.z {
        if sight_sphere(s, d, bottom, r) {
            return true;
        }
        if d.z <= 0.0 {
            return false;
        }
    }
    let (s64, d64) = (s.as_dvec3(), d.as_dvec3());
    let (rx, ry, rz) = (s64.x - centre.x, s64.y - centre.y, s64.z - centre.z);
    let rr = f64::from(r);
    let cc = rx * rx + ry * ry - rr * rr;
    if cc <= 0.0 {
        // Inside the radius: blocks unless off the height (0x811ce33).
        if rz.abs() as f32 <= h {
            return true;
        }
    } else {
        // `b` and the discriminant kept on the stack, `b`, `a`, the
        // discriminant and the xy length stored (0x811cb35..0x811ccdc).
        let b = rx * d64.x + ry * d64.y;
        let a = d64.x * d64.x + d64.y * d64.y;
        let disc = b * b - a * cc;
        if b < 0.0 && disc >= 0.0 {
            let (sx, sy) = (f64::from(rx as f32), f64::from(ry as f32));
            let len = f64::from((sx * sx + sy * sy).sqrt() as f32);
            let b = f64::from(b as f32);
            let back = b * f64::from(CLIP_EPS) / len;
            let f = (-b - f64::from(disc as f32).sqrt()) / f64::from(a as f32) + back;
            if f < 1.0 {
                let z = (f64::from(s.z) + (f - back) * d64.z - f64::from(c.z)).abs();
                if z as f32 <= h {
                    return true;
                }
            }
        }
    }
    if e.z > top.z {
        return s.z <= top.z && sight_sphere(s, d, top, r);
    }
    bottom.z > e.z && s.z >= bottom.z && sight_sphere(s, d, bottom, r)
}

/// The sight trace's sphere test (0x811b99e) of radius `r` about `centre`,
/// `s` the start and `d` the sweep: whether it blocks. The sweep's squared
/// length comes off the trace work as a float.
fn sight_sphere(s: Vec3, d: Vec3, centre: Vec3, r: f32) -> bool {
    let rel = s.as_dvec3() - centre.as_dvec3();
    let d = d.as_dvec3();
    let rr = f64::from(r);
    let c = rel.length_squared() - rr * rr;
    if c <= 0.0 {
        return true;
    }
    let b = rel.dot(d);
    let a = f64::from(d.length_squared() as f32);
    let disc = b * b - a * c;
    if b >= 0.0 || disc < 0.0 {
        return false;
    }
    let len = f64::from(rel.as_vec3().as_dvec3().length() as f32);
    let b = f64::from(b as f32);
    let f0 = (-b - f64::from(disc as f32).sqrt()) / a;
    f0 + f64::from(CLIP_EPS) * b / len < 1.0
}

/// `XModelTraceLine` (cod4_lnxded 0x81c5f14, iw3mp.exe 0x58c5a0; cod4-collision.md 4): a point
/// sweep in the model's frame at its bind pose, front faces only, the fraction pulled back
/// [`CLIP_EPS`]. Whether any triangle was hit nearer than `tr`.
pub fn trace_line(
    surfs: &[XModelCollSurf],
    start: Vec3,
    end: Vec3,
    mask: u32,
    tr: &mut ClipTrace,
) -> bool {
    trace_surfs(surfs, &[], start, end, mask, 0.0, tr)
}

/// [`trace_line`] with `trees` ([`tri_trees`]) over the surfaces' triangles, none of them flat,
/// over at the first contact at or under the fraction `stop`.
fn trace_surfs(
    surfs: &[XModelCollSurf],
    trees: &[Option<BoxTree>],
    start: Vec3,
    end: Vec3,
    mask: u32,
    stop: f32,
    tr: &mut ClipTrace,
) -> bool {
    let mut met = false;
    let mut near = Vec::new();
    for (i, s) in surfs.iter().enumerate() {
        let (lo, hi) = (Vec3::from_array(s.mins), Vec3::from_array(s.maxs));
        if mask & s.contents as u32 == 0 || box_misses(start, end, lo, hi, tr.fraction) {
            continue;
        }
        let mut clip = |tri: &[f32; 12]| {
            if let Some(fraction) = tri_crossing(tri, start, end, tr.fraction) {
                *tr = ClipTrace {
                    fraction,
                    normal: Vec3::new(tri[0], tri[1], tri[2]),
                    surface_flags: s.surface_flags as u32,
                    contents: s.contents as u32,
                    material: None,
                    allsolid: false,
                    startsolid: false,
                    ..*tr
                };
                met = true;
            }
            met && tr.fraction <= stop
        };
        let over = match trees.get(i) {
            // To the segment's end: a hit is pulled back from the plane it crosses past `tr`.
            Some(Some(t)) => {
                t.candidates(start, end, 1.0, &mut near);
                near.iter().any(|&k| clip(&s.tris[k as usize]))
            }
            _ => s.tris.iter().any(clip),
        };
        if over {
            break;
        }
    }
    met
}

/// A tree over each surface's triangles, none for a small one.
fn tri_trees(surfs: &[XModelCollSurf]) -> Arc<Vec<Option<BoxTree>>> {
    let tree = |s: &XModelCollSurf| BoxTree::over_tris(s.tris.iter().map(tri_box));
    Arc::new(surfs.iter().map(tree).collect())
}

/// A box round every point [`tri_crossing`] takes for one on `tri`: the corners its three planes
/// meet in, past them by twice the barycentric slack, and a tenth of a unit for the rounding.
fn tri_box(tri: &[f32; 12]) -> (Vec3, Vec3) {
    let row = |k: usize| DVec3::new(tri[k].into(), tri[k + 1].into(), tri[k + 2].into());
    let planes = DMat3::from_cols(row(0), row(4), row(8)).transpose();
    let slack = f64::from(2.0 * EQUAL_EPS);
    let at = planes.inverse();
    let corner = |s: f64, t: f64| {
        let d = |k: usize| f64::from(tri[k + 3]);
        at * DVec3::new(d(0), d(4) + s, d(8) + t)
    };
    let far = 1.0 + 2.0 * slack;
    let [a, b, c] = [(-slack, -slack), (far, -slack), (-slack, far)].map(|(s, t)| corner(s, t));
    let (lo, hi) = (a.min(b).min(c) - 0.1, a.max(b).max(c) + 0.1);
    match lo.is_finite() && hi.is_finite() {
        true => (lo.as_vec3(), hi.as_vec3()),
        // Planes that meet in no point bound nothing.
        false => (Vec3::NEG_INFINITY, Vec3::INFINITY),
    }
}

/// A triangle is twelve floats: its plane, then two planes whose distances are the barycentric `s`
/// and `t`. Only `end - start` and the fraction are stored (`cod4_lnxded` 0x81c5f68..0x81c5f80,
/// 0x81c6051..0x81c6195).
fn tri_crossing(tri: &[f32; 12], start: Vec3, end: Vec3, nearest: f32) -> Option<f32> {
    let side = |p: DVec3, k: usize| {
        (f64::from(tri[k]) * p.x + f64::from(tri[k + 1]) * p.y) + f64::from(tri[k + 2]) * p.z
            - f64::from(tri[k + 3])
    };
    let behind = side(end.as_dvec3(), 0);
    if !(behind < 0.0) {
        return None;
    }
    let front = side(start.as_dvec3(), 0);
    if !(front > 0.0) {
        return None;
    }
    let span = front - behind;
    let fraction = ((front - f64::from(CLIP_EPS)) / span).max(0.0);
    if !(f64::from(nearest) > fraction) {
        return None;
    }
    let on = (end - start).as_dvec3() * (front / span) + start.as_dvec3();
    let eps = f64::from(-EQUAL_EPS);
    let top = f64::from(1.0 + EQUAL_EPS);
    let s = side(on, 4);
    let t = side(on, 8);
    (s >= eps && s <= top && t >= eps && s + t <= top).then_some(fraction as f32)
}

fn vec3_at(b: &[u8], o: usize) -> Vec3 {
    Vec3::from_array(crate::walk::vec3_at(b, o))
}

/// A hash of every array of `c` the clip reads, none of them dropped by the walk, and of the
/// collision `statics` took off their xmodels, which another zone can hold. `DefaultHasher::new()`
/// hashes alike under one compiler, and nothing compares two compilers' values.
fn content_hash(c: &world::ClipMap, statics: &[StaticModel]) -> Result<u64> {
    use std::hash::Hasher;
    let bulks = [
        (c.planes.as_deref(), c.plane_count, "planes"),
        (c.brush_sides.as_deref(), c.brush_side_count, "brush sides"),
        (c.brush_edges.as_deref(), c.brush_edge_count, "brush edges"),
        (c.nodes.as_deref(), c.node_count, "nodes"),
        (c.leafs.as_deref(), c.leaf_count, "leafs"),
        (
            c.leaf_brushes.as_deref(),
            c.leaf_brush_count,
            "leaf brushes",
        ),
        (
            c.leaf_brush_nodes.as_deref(),
            c.leaf_brush_node_count,
            "leaf brush nodes",
        ),
        (
            c.leaf_surfaces.as_deref(),
            c.leaf_surface_count,
            "leaf surfaces",
        ),
        (c.verts.as_deref(), c.vert_count, "verts"),
        (c.tri_indices.as_deref(), c.tri_count, "tri indices"),
        (c.tri_edge_walkable.as_deref(), c.tri_count, "walkable bits"),
        (c.borders.as_deref(), c.border_count, "borders"),
        (c.partitions.as_deref(), c.partition_count, "partitions"),
        (c.aabb_trees.as_deref(), c.aabb_tree_count, "aabb trees"),
        (c.cmodels.as_deref(), c.submodel_count, "submodels"),
        (c.brushes.as_deref(), c.brush_count.into(), "brushes"),
    ];
    for (array, count, what) in bulks {
        ensure!(
            array.is_some() || count == 0,
            "{count} {what} not kept by the walk"
        );
    }
    let models = c.static_models.iter().map(|(_, b)| b.as_slice());
    let mut h = std::hash::DefaultHasher::new();
    for a in bulks
        .into_iter()
        .map(|(array, ..)| array.unwrap_or_default())
        .chain([c.materials.as_slice()])
        .chain(models)
    {
        h.write_usize(a.len());
        h.write(a);
    }
    // A model's surfaces once, then by the order they came in.
    let mut seen: std::collections::HashMap<*const Vec<XModelCollSurf>, usize> = Default::default();
    for m in statics {
        h.write_u32(m.contents);
        h.write_u8(m.no_collision.into());
        let n = seen.len();
        let i = *seen.entry(Arc::as_ptr(&m.surfs)).or_insert(n);
        h.write_usize(i);
        if i != n {
            continue;
        }
        h.write_usize(m.surfs.len());
        for s in m.surfs.iter() {
            h.write_usize(s.tris.len());
            let floats = s.tris.iter().flatten().chain(&s.mins).chain(&s.maxs);
            floats.for_each(|f| h.write_u32(f.to_bits()));
            [s.bone, s.contents, s.surface_flags]
                .iter()
                .for_each(|&v| h.write_i32(v));
        }
    }
    Ok(h.finish())
}

fn bulk<'a, B: std::ops::Deref<Target = [u8]>>(b: &'a Option<B>, what: &str) -> Result<&'a [u8]> {
    b.as_deref()
        .with_context(|| format!("{what} not kept by the walk"))
}

/// The entry a stored pointer names in an array of `size`-byte entries
/// that landed at packed address `base`.
fn index_of(token: u32, base: u32, size: u32, count: usize, what: &str) -> Result<usize> {
    let Pointer::Offset { block, offset } = Pointer::from_token(token) else {
        bail!("{what}: pointer token {token:#x} is not an offset");
    };
    let o = (u32::from(block) << 28 | offset).wrapping_sub(base);
    ensure!(o % size == 0, "{what}: pointer inside an entry");
    let i = (o / size) as usize;
    ensure!(i < count, "{what}: {i} past {count}");
    Ok(i)
}

/// A `cLeaf_t` (0x2C).
fn leaf_at(l: &[u8]) -> CLeaf {
    CLeaf {
        first_aabb: u16_at(l, 0),
        aabb_count: u16_at(l, 2),
        brush_contents: u32_at(l, 4),
        terrain_contents: u32_at(l, 8),
        mins: vec3_at(l, 12),
        maxs: vec3_at(l, 24),
        brush_node: u32_at(l, 36),
    }
}

/// Refuses brushes whose runs of sides and of edges list the map's arrays
/// many times over: [`build`] copies them once a brush. The map's own check
/// asks it too, so a server refuses the map with its level still up.
pub(crate) fn check_brush_runs(c: &world::ClipMap) -> Result<()> {
    let brushes = bulk(&c.brushes, "brushes")?.as_chunks::<0x50>().0;
    let sides = bulk(&c.brush_sides, "brush sides")?.as_chunks::<0xC>().0;
    let counts = brushes.iter().map(|b| u32_at(b, 28).into());
    check_runs("brush sides", counts, sides.len(), RUN_FOLD)?;
    let edges = brushes.iter().map(|b| {
        let count = u32_at(b, 28) as usize;
        let own = (count > 0)
            .then(|| index_of(u32_at(b, 32), c.at.brush_sides, 0xC, sides.len(), "").ok())
            .flatten()
            .and_then(|first| sides.get(first..first + count));
        let axial: u64 = b[64..70].iter().map(|&n| u64::from(n)).sum();
        axial + (own.into_iter().flatten().map(|s| u64::from(s[10]))).sum::<u64>()
    });
    let len = c.brush_edges.as_deref().map_or(0, <[u8]>::len);
    check_runs("brush edges", edges, len, RUN_FOLD)
}

fn build(c: &world::ClipMap, a: &Assets, refs: &[&Assets]) -> Result<ClipMap> {
    let n = |v: u32| v as usize;
    let planes: Vec<CPlane> = bulk(&c.planes, "planes")?
        .as_chunks::<0x14>()
        .0
        .iter()
        .map(|p| CPlane {
            normal: vec3_at(p, 0),
            dist: f32_at(p, 12),
            kind: p[16],
            signbits: p[17],
        })
        .collect();
    ensure!(planes.len() == n(c.plane_count), "plane count");
    let plane = |token: u32, what: &str| {
        index_of(token, c.at.planes, 0x14, planes.len(), what).map(|i| i as u32)
    };
    let materials: Vec<(u32, u32)> = c
        .materials
        .as_chunks::<0x48>()
        .0
        .iter()
        .map(|m| (u32_at(m, 64), u32_at(m, 68)))
        .collect();
    let nodes = bulk(&c.nodes, "nodes")?
        .as_chunks::<8>()
        .0
        .iter()
        .map(|nd| {
            Ok(CNode {
                plane: plane(u32_at(nd, 0), "node plane")?,
                children: [i32::from(i16_at(nd, 4)), i32::from(i16_at(nd, 6))],
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let leafs: Vec<CLeaf> = bulk(&c.leafs, "leafs")?
        .as_chunks::<0x2C>()
        .0
        .iter()
        .map(|l| leaf_at(l))
        .collect();

    // The prebuilt `cLeafBrushNode_s` (0x14) pool: a positive count is a
    // leaf with its list, a negative one tests the next node first.
    let mut leaf_brush_list = Vec::new();
    let mut brush_nodes = Vec::new();
    for (i, e) in bulk(&c.leaf_brush_nodes, "leaf brush nodes")?
        .as_chunks::<0x14>()
        .0
        .iter()
        .enumerate()
    {
        let count = i16_at(e, 2);
        let contents = u32_at(e, 4);
        brush_nodes.push(if count > 0 {
            let list = c.leaf_brush_lists[i]
                .as_ref()
                .with_context(|| format!("leaf brush node {i}: list not copied"))?;
            let first = leaf_brush_list.len() as u32;
            leaf_brush_list.extend_from_slice(list);
            BrushNode::Leaf {
                first,
                count: count as u16,
                contents,
            }
        } else {
            BrushNode::Split {
                axis: e[0],
                dist: f32_at(e, 8),
                clearance: f32_at(e, 12),
                straddlers: count < 0,
                children: [u16_at(e, 16), u16_at(e, 18)],
                contents,
            }
        });
    }

    let sides = bulk(&c.brush_sides, "brush sides")?;
    let side_count = n(c.brush_side_count);
    let brush_bytes = bulk(&c.brushes, "brushes")?.as_chunks::<0x50>().0;
    check_brush_runs(c)?;
    let mut brushes = Vec::with_capacity(usize::from(c.brush_count) + 1);
    let edges = c.brush_edges.as_deref().unwrap_or_default();
    let mut brush_adjacent = Vec::with_capacity(usize::from(c.brush_count));
    let mut dropped = 0;
    for (i, b) in brush_bytes.iter().enumerate() {
        let numsides = n(u32_at(b, 28));
        let mut list = Vec::with_capacity(numsides);
        if numsides > 0 {
            let first = index_of(
                u32_at(b, 32),
                c.at.brush_sides,
                0xC,
                side_count,
                "brush sides",
            )
            .with_context(|| format!("brush {i}"))?;
            ensure!(
                first + numsides <= side_count,
                "brush {i}: sides past the array"
            );
            for s in sides[0xC * first..]
                .as_chunks::<0xC>()
                .0
                .iter()
                .take(numsides)
            {
                list.push((
                    plane(u32_at(s, 0), "brush side plane")?,
                    u32_at(s, 4) as u16,
                ));
            }
        }
        // Each face's (first, count) into the brush's run of edges.
        let mut runs: Vec<(i16, u8)> = (0..6)
            .map(|i| {
                let j = 3 * (i & 1) + (i >> 1);
                (i16_at(b, 52 + 2 * j), b[64 + j])
            })
            .collect();
        if numsides > 0 {
            let first = index_of(
                u32_at(b, 32),
                c.at.brush_sides,
                0xC,
                side_count,
                "brush sides",
            )?;
            runs.extend(
                sides[0xC * first..]
                    .as_chunks::<0xC>()
                    .0
                    .iter()
                    .take(numsides)
                    .map(|s| (i16_at(s, 8), s[10])),
            );
        }
        let base = if runs.iter().any(|&(_, k)| k > 0) {
            index_of(
                u32_at(b, 48),
                c.at.brush_edges,
                1,
                edges.len(),
                "brush edges",
            )?
        } else {
            0
        };
        let own = edges.get(base..).unwrap_or_default();
        let (faces, lost) = face_neighbours(own, &runs, 6 + numsides);
        brush_adjacent.push(faces);
        dropped += lost;
        let mut axial_material = [[0u16; 3]; 2];
        for (k, row) in axial_material.iter_mut().enumerate() {
            for (j, m) in row.iter_mut().enumerate() {
                *m = u16_at(b, 36 + 2 * (3 * k + j));
            }
        }
        brushes.push(CBrush {
            mins: vec3_at(b, 0),
            maxs: vec3_at(b, 16),
            contents: u32_at(b, 12),
            sides: list,
            axial_material,
        });
    }
    if dropped > 0 {
        log::warn!("cod4 {}: {dropped} brush faces with bad edges", c.name);
    }
    // The box model's leaf names brush `numBrushes`, the temp box brush
    // `CM_TempBoxModel` fills at run time: a placeholder that clips nothing.
    brushes.push(CBrush {
        mins: Vec3::ZERO,
        maxs: Vec3::ZERO,
        contents: 0,
        sides: Vec::new(),
        axial_material: [[0; 3]; 2],
    });

    let verts: Vec<Vec3> = bulk(&c.verts, "verts")?
        .as_chunks::<12>()
        .0
        .iter()
        .map(|v| vec3_at(v, 0))
        .collect();
    let tris: Vec<[u16; 3]> = bulk(&c.tri_indices, "tri indices")?
        .as_chunks::<6>()
        .0
        .iter()
        .map(|t| [u16_at(t, 0), u16_at(t, 2), u16_at(t, 4)])
        .collect();
    let borders: Vec<CollBorder> = bulk(&c.borders, "borders")?
        .as_chunks::<0x1C>()
        .0
        .iter()
        .map(|b| CollBorder {
            dist_eq: [f32_at(b, 0), f32_at(b, 4), f32_at(b, 8)],
            z_base: f32_at(b, 12),
            z_slope: f32_at(b, 16),
            start: f32_at(b, 20),
            length: f32_at(b, 24),
        })
        .collect();
    let partitions = bulk(&c.partitions, "partitions")?
        .as_chunks::<0xC>()
        .0
        .iter()
        .map(|p| {
            let border_count = p[1];
            let first_border = if border_count > 0 {
                index_of(
                    u32_at(p, 8),
                    c.at.borders,
                    0x1C,
                    borders.len(),
                    "partition borders",
                )? as i32
            } else {
                0
            };
            Ok(CollPartition {
                unused: 0,
                tri_count: p[0],
                border_count,
                first_tri: i32_at(p, 4),
                first_border,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let aabbs: Vec<CollAabbTree> = bulk(&c.aabb_trees, "aabb trees")?
        .as_chunks::<0x20>()
        .0
        .iter()
        .map(|t| CollAabbTree {
            origin: vec3_at(t, 0),
            half_size: vec3_at(t, 12),
            material: u16_at(t, 24),
            child_count: u16_at(t, 26),
            child_or_partition: i32_at(t, 28),
        })
        .collect();
    let submodels = bulk(&c.cmodels, "submodels")?
        .as_chunks::<0x48>()
        .0
        .iter()
        .map(|m| Submodel {
            mins: vec3_at(m, 0),
            maxs: vec3_at(m, 12),
            radius: f32_at(m, 24),
            leaf: leaf_at(&m[28..]),
        })
        .collect();
    let mut whole: HashMap<&str, Option<&XModel>> = HashMap::new();
    let static_models = c
        .static_models
        .iter()
        .enumerate()
        .map(|(i, (m, b))| {
            let id = m.with_context(|| format!("static model {i} has no xmodel"))?;
            let mut x = &a.xmodels[id.index()];
            if let Some(name) = x.name.strip_prefix(',')
                && let Some(r) = *whole.entry(name).or_insert_with(|| {
                    refs.iter()
                        .find_map(|r| r.xmodels.iter().find(|m| m.name == name))
                })
            {
                x = r;
            }
            Ok(StaticModel {
                origin: vec3_at(b, 8),
                inv_axis: [vec3_at(b, 20), vec3_at(b, 32), vec3_at(b, 44)],
                absmin: vec3_at(b, 56),
                absmax: vec3_at(b, 68),
                contents: x.contents as u32,
                no_collision: x.coll_lod < 0,
                surfs: x.coll.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let world = clipmap::ClipMap {
        planes,
        nodes,
        leafs,
        brush_nodes,
        leaf_brush_list,
        brushes,
        materials,
        verts: Vec::new(),
        edges: Vec::new(),
        tris: Vec::new(),
        borders,
        partitions,
        aabbs,
        indexed: Some(IndexedMesh {
            verts,
            tris,
            walkable: bulk(&c.tri_edge_walkable, "walkable bits")?.to_vec(),
        }),
        reach: Default::default(),
    };
    world.check_trees()?;
    let mut clip = ClipMap::new(
        c.name.clone(),
        content_hash(c, &static_models)?,
        world,
        submodels,
        static_models,
    );
    clip.brush_adjacent = brush_adjacent;
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `radius_damage` take's `pass` rows (cod4-collision.md 3.4.1.6): `bulletTracePassed` by a
    /// model-less script model on retail mp_crash.
    #[test]
    fn a_sight_sweep_aimed_at_a_bare_point_stops_short_of_it() {
        let at = Vec3::new(429.0, 126.0, 1540.0);
        let v = Vec3::new;
        let y = |dx: f32, dz: f32| (v(dx, -150.0, dz), v(dx, 150.0, dz));
        let from = v(0.0, -150.0, 0.0);
        let rows = [
            (y(0.0, 0.0), false),
            (y(0.01, 0.0), true),
            (y(0.1, 0.0), true),
            (y(0.5, 0.0), true),
            (y(0.99, 0.0), true),
            (y(1.5, 0.0), true),
            (y(0.0, 0.5), true),
            (y(0.0, -0.5), true),
            (y(-0.5, 0.0), true),
            ((from, Vec3::ZERO), false),
            ((from, v(0.0, -0.1, 0.0)), false),
            ((from, v(0.0, -0.2, 0.0)), false),
            ((from, v(0.0, -0.5, 0.0)), false),
            ((from, v(0.5, 0.0, 0.0)), true),
            ((from, v(0.0, -0.9, 0.0)), false),
            ((from, v(0.0, -0.99, 0.0)), false),
            ((from, v(0.0, -1.01, 0.0)), true),
            ((from, v(0.0, -1.5, 0.0)), true),
            ((from, v(0.01, -0.5, 0.0)), true),
            ((v(-150.0, 0.0, 0.0), v(-0.5, 0.0, 0.0)), false),
            ((v(0.0, 0.0, -150.0), v(0.0, 0.0, -0.5)), false),
            ((v(0.0, 0.0, 150.0), v(0.0, 0.0, 0.5)), false),
            ((Vec3::splat(-100.0), Vec3::splat(100.0)), false),
            ((Vec3::splat(-100.0), Vec3::splat(-0.3)), false),
            ((v(0.0, 0.5, 0.0), v(0.0, 150.0, 0.0)), true),
            ((v(0.0, -0.5, 0.0), v(0.0, 150.0, 0.0)), false),
        ];
        for ((s, e), passed) in rows {
            let met = sight_meets_point(at + s, at + e, at);
            assert_eq!(!met, passed, "{s} to {e}");
        }
    }

    /// `bulletTracePassed` by a standing test client on retail mp_crash
    /// (cod4-collision.md 3.4.1.7).
    #[test]
    fn a_sight_sweep_aimed_at_a_body_stops_within_its_grown_box() {
        const GSC: &str =
            include_str!("../../tests/fixtures/gsc/body_passed/maps/mp/gametypes/war.gsc");
        const TAKE: &str = include_str!("../../tests/fixtures/clip/body-passed-mp_crash-1.7.txt");
        let o = Vec3::new(429.0, 126.0, 134.642);
        let rows = crate::testing::body_passed_rows(GSC);
        assert_eq!(rows.len(), 21);
        for (name, s, e) in rows {
            let passed = crate::testing::body_passed_take(TAKE, name)[0] == "1";
            let (mins, maxs) = (crate::pmove::PLAYER_MINS, crate::pmove::PLAYER_MAXS);
            let met = sight_meets_capsule(o + s, o + e, o, mins, maxs);
            assert_eq!(!met, passed, "{name}");
        }
    }

    /// A triangle (0,0,0) (64,0,0) (0,64,0) facing +z: its plane, and the
    /// planes whose distances are its barycentric `s` and `t`.
    fn surf(z: f32, contents: i32) -> XModelCollSurf {
        let tri = [
            0.0,
            0.0,
            1.0,
            z,
            1.0 / 64.0,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0 / 64.0,
            0.0,
            0.0,
        ];
        let back = [
            0.0,
            0.0,
            -1.0,
            -z - 4.0,
            0.0,
            1.0 / 64.0,
            0.0,
            0.0,
            1.0 / 64.0,
            0.0,
            0.0,
            0.0,
        ];
        XModelCollSurf {
            tris: vec![tri, back],
            mins: [-1.0, -1.0, z - 5.0],
            maxs: [65.0, 65.0, z + 1.0],
            bone: 0,
            contents,
            surface_flags: 0x40 | contents,
        }
    }

    /// Stacked triangles `x/64, y/64` at 0, 10 and 20 and their back faces.
    #[test]
    fn a_model_line_trace_takes_front_faces_within_the_edge_slack() {
        let surfs = [surf(0.0, 1), surf(10.0, 2), surf(20.0, 1)];
        let low = &surfs[..1];
        let down = |x: f32, y: f32| (Vec3::new(x, y, 30.0), Vec3::new(x, y, -10.0));
        let z = |from: f32, to: f32| (Vec3::new(16.0, 16.0, from), Vec3::new(16.0, 16.0, to));
        // (case, surfaces, mask, fraction before, segment, the hit's fraction and surface)
        let cases = [
            (
                "front face",
                low,
                1,
                1.0,
                z(30.0, -10.0),
                Some((29.875 / 40.0, 1)),
            ),
            ("from behind", low, 1, 1.0, z(-10.0, 2.0), None),
            ("starts on the plane", low, 1, 1.0, z(0.0, -10.0), None),
            ("starts behind it", low, 1, 1.0, z(-1.0, -10.0), None),
            (
                "starts inside the clip epsilon",
                low,
                1,
                1.0,
                z(0.0625, -10.0),
                Some((0.0, 1)),
            ),
            (
                "s inside the slack",
                low,
                1,
                1.0,
                down(-0.032, 16.0),
                Some((29.875 / 40.0, 1)),
            ),
            ("s outside it", low, 1, 1.0, down(-0.128, 16.0), None),
            ("t outside it", low, 1, 1.0, down(16.0, -0.128), None),
            (
                "s + t inside",
                low,
                1,
                1.0,
                down(32.0, 32.032),
                Some((29.875 / 40.0, 1)),
            ),
            ("s + t outside", low, 1, 1.0, down(32.0, 32.128), None),
            ("masked", low, 2, 1.0, z(30.0, -10.0), None),
            (
                "nearest of three",
                &surfs[..],
                3,
                1.0,
                z(30.0, -10.0),
                Some((9.875 / 40.0, 1)),
            ),
            (
                "the middle one alone",
                &surfs[..],
                2,
                1.0,
                z(30.0, -10.0),
                Some((19.875 / 40.0, 2)),
            ),
            ("past the fraction", low, 1, 0.73, z(30.0, -10.0), None),
        ];
        for (case, surfs, mask, before, (start, end), want) in cases {
            let mut tr = ClipTrace::clear();
            tr.fraction = before;
            let hit = trace_line(surfs, start, end, mask, &mut tr);
            let got = (tr.fraction, tr.normal, tr.contents, tr.surface_flags);
            let want_all = match want {
                Some((f, c)) => (f, Vec3::Z, c, 0x40 | c),
                None => {
                    let clear = ClipTrace::clear();
                    (before, clear.normal, clear.contents, clear.surface_flags)
                }
            };
            assert_eq!((hit, got), (want.is_some(), want_all), "{case}");
        }
    }

    /// 400 triangles, from slivers to a hundred units, in the file's order.
    #[test]
    fn a_surfaces_triangle_tree_answers_as_the_flat_walk() {
        let mut seed = 5u32;
        let mut r = move |span: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as f32 / (1 << 24) as f32 - 0.5) * span
        };
        let tri = |a: Vec3, b: Vec3, c: Vec3| {
            let (e1, e2) = (b - a, c - a);
            let n = e1.cross(e2).normalize();
            let (s, t) = (e2.cross(n), n.cross(e1));
            let (s, t) = (s / e1.dot(s), t / e2.dot(t));
            let row = |v: Vec3| [v.x, v.y, v.z, v.dot(a)];
            let [n, s, t] = [row(n), row(s), row(t)];
            std::array::from_fn(|i| [n, s, t][i / 4][i % 4])
        };
        let tris: Vec<[f32; 12]> = (0..400)
            .map(|i| {
                let size = [2.0, 20.0, 100.0][i % 3];
                let mut at = |span| Vec3::new(r(span), r(span), r(span));
                let a = at(300.0);
                tri(a, a + at(size), a + at(size))
            })
            .collect();
        let surfs = [XModelCollSurf {
            tris,
            mins: [-400.0; 3],
            maxs: [400.0; 3],
            bone: 0,
            contents: 1,
            surface_flags: 0,
        }];
        let trees = tri_trees(&surfs);
        let mut hits = 0;
        for i in 0..4000 {
            let mut at = |span| Vec3::new(r(span), r(span), r(span));
            let (start, end) = (at(500.0), at(500.0));
            let fresh = ClipTrace {
                fraction: [1.0, 0.6][i % 2],
                ..ClipTrace::clear()
            };
            let (mut flat, mut tree) = (fresh, fresh);
            hits += u32::from(trace_line(&surfs, start, end, 1, &mut flat));
            trace_surfs(&surfs, &trees, start, end, 1, 0.0, &mut tree);
            assert_eq!(flat, tree, "{start} {end}");
        }
        assert!(hits > 300, "{hits} hits");
    }

    #[test]
    fn the_content_hash_refuses_an_array_the_walk_dropped() {
        let mut c = world::ClipMap {
            leaf_surface_count: 1,
            ..Default::default()
        };
        let e = content_hash(&c, &[]).unwrap_err().to_string();
        assert!(e.contains("leaf surfaces not kept"), "{e}");
        c.leaf_surfaces = Some(vec![0; 4]);
        content_hash(&c, &[]).unwrap();
    }
}
