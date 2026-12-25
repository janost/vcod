//! `CM_Trace`'s set-up, the BSP walk and the brushes
//! (`docs/research/cod2-d3dbsp-format.md`, "The trace").
//! Addresses are `cod2_lnxded`'s.
// The negated float tests keep the binary's branch on a NaN.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use glam::{Vec3, Vec3A};

use super::BrushNode;
use super::{CBrush, CLeaf, ClipMap, ClipTrace, Reach, Stamps, TraceFloats};
use crate::bounds::Bounds;
use crate::x87::F80;

/// The parallel split's epsilon (rodata 0x8140254, 0x8140268).
const SPLIT_EPS: f32 = 4.768_371_6e-7;
/// `SURFACE_CLIP_EPSILON` (0x814024c and its copies).
pub(super) const CLIP_EPS: f32 = 0.125;
/// `BoxLeafnums`' list (0x08059c4c passes 0x400, as 1.7's client 0x4f36f9
/// and its physics 0x5a8388 do).
const MAX_LEAFS: usize = 0x400;

/// A dot product as the engine's helpers sum it (0x0805d758, 0x080562b2):
/// x plus y, then z, extended.
pub(super) fn dot(a: Vec3, b: Vec3) -> f64 {
    f64::from(a.x) * f64::from(b.x)
        + f64::from(a.y) * f64::from(b.y)
        + f64::from(a.z) * f64::from(b.z)
}

/// The 2D dot (0x08057610): y, then x.
pub(super) fn dot2(a: [f32; 2], b: [f32; 2]) -> f64 {
    f64::from(a[1]) * f64::from(b[1]) + f64::from(a[0]) * f64::from(b[0])
}

/// `a + b * s` per component, stored (0x0805625e).
pub(super) fn ma(a: Vec3, s: f32, b: Vec3) -> Vec3 {
    Vec3::from(std::array::from_fn::<f32, 3, _>(|k| {
        (f64::from(a[k]) + f64::from(s) * f64::from(b[k])) as f32
    }))
}

/// The engine's `fsel`-built min and max (0x0805d5f2, 0x0805d5ce): the
/// difference is passed as a float.
pub(super) fn fmin(a: f32, b: f32) -> f32 {
    if b - a >= 0.0 { a } else { b }
}

pub(super) fn fmax(a: f32, b: f32) -> f32 {
    if a - b >= 0.0 { a } else { b }
}

/// The sweep `CM_Trace` (0x0805b414) sets up for the kernels: shifted to
/// the box's centre, the capsule the box becomes and the bounds it covers.
pub(super) struct Sweep {
    // What is traced: both ends on the box's centre, and the mask.
    pub start: Vec3,
    pub end: Vec3,
    pub mask: u32,
    // The shape.
    /// The box's half extents about its centre.
    pub half_box: Vec3,
    /// A sweep of no size.
    pub point: bool,
    /// The capsule's radius, and its end spheres' centres' height off its
    /// middle.
    pub radius: f32,
    pub sphere_z: f32,
    /// The capsule's half extents per axis; zero for a position test.
    pub capsule_half: Vec3,
    /// `|half_box|`, stored: 1.7's split slack on a non-axial plane, plus
    /// 0.125 (trace work +0x9c; `iw3mp.exe` 0x4f4f30 roots the stored
    /// square, `cod4_lnxded` 0x811d073 the kept one).
    pub box_radius: f32,
    // The move.
    /// `end - start`, its length and squared length.
    pub sweep: Vec3,
    pub sweep_len: f32,
    pub sweep_len2: f32,
    pub half_sweep: Vec3,
    pub half_sweep_abs: Vec3,
    pub mid: Vec3,
    /// `1 / (start - end)` per axis, 0 where the two are equal.
    pub back_recip: Vec3,
    // What it covers.
    /// The box the capsule sweeps through.
    pub swept_box: [Vec3; 2],
    /// The sweep is short against its box: `CM_CullBox` tests the axes
    /// only.
    pub cull_by_axes: bool,
    /// The box the whole sweep covers, grown by [`REACH_SLACK`]: an AABB
    /// tree's or a leaf's box it misses is culled.
    pub reach: Bounds,
    /// The box the capsule covers up to the fraction it was last
    /// [`Sweep::cut`] at, grown by [`REACH_SLACK`]: a brush box it misses
    /// has a side the sweep clears.
    pub near: Bounds,
    near_at: f32,
    /// [`Sweep::passes`] tests the segment and not only its box: a long
    /// sweep off the axes, whose box takes in much it never comes near.
    slanted: bool,
    /// `1 / sweep` per axis, huge where the sweep does not move.
    recip: Vec3A,
    /// What the segment test grows a box by.
    grow: Vec3A,
    /// Whose float model the set-up and the kernels keep.
    pub floats: TraceFloats,
}

/// How far past a box a sweep's own must stay for what is in it to be
/// passed over: well past the last bits the tests' float sums can round by.
const REACH_SLACK: f32 = 1.0;
/// The length a sweep off the axes is worth [`Sweep::passes`]' segment test
/// from.
const SLANT: f32 = 128.0;

impl Sweep {
    /// CoD4 1.7's server set-up (`CM_Trace`, `cod4_lnxded`
    /// 0x811ce9f..0x811cfb8): the box's centre offset and the shifted end
    /// stay on the x87 stack, so the sweep is the unrounded end less the
    /// stored start, rounded once (cod4-collision.md 2). CoD2 1.3
    /// (0x0805b414) and the 1.7 client (0x4f4e1f..0x4f4e65) store each.
    pub fn new(
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        floats: TraceFloats,
    ) -> Sweep {
        let d = f64::from;
        let kept = floats == TraceFloats::Cod4Server;
        // Per axis: the half box, both ends, the middle and the sweep.
        let axis = |lo: f32, hi: f32, s: f32, e: f32| {
            let off = 0.5 * (d(lo) + d(hi));
            if kept {
                let from = (d(s) + off) as f32;
                let to = d(e) + off;
                (
                    (d(hi) - off) as f32,
                    from,
                    to as f32,
                    ((d(from) + to) * 0.5) as f32,
                    (to - d(from)) as f32,
                )
            } else {
                let off = off as f32;
                let (from, to) = (s + off, e + off);
                (
                    hi - off,
                    from,
                    to,
                    (0.5 * (d(from) + d(to))) as f32,
                    to - from,
                )
            }
        };
        let x = axis(mins.x, maxs.x, start.x, end.x);
        let y = axis(mins.y, maxs.y, start.y, end.y);
        let z = axis(mins.z, maxs.z, start.z, end.z);
        let half_box = Vec3::new(x.0, y.0, z.0);
        let (from, to) = (Vec3::new(x.1, y.1, z.1), Vec3::new(x.2, y.2, z.2));
        let mid = Vec3::new(x.3, y.3, z.3);
        let sweep = Vec3::new(x.4, y.4, z.4);
        let half_sweep = 0.5 * sweep;
        // `CM_CalcTraceExtents` (0x0805d86c): the reciprocal of start - end.
        let back = |s: f32, e: f32| {
            let gap = s - e;
            if gap != 0.0 {
                (1.0 / d(gap)) as f32
            } else {
                0.0
            }
        };
        let back_recip = Vec3::new(back(from.x, to.x), back(from.y, to.y), back(from.z, to.z));
        let sweep_len2 = dot(sweep, sweep) as f32;
        let sweep_len = d(sweep_len2).sqrt() as f32;
        let radius = if half_box.z < half_box.x {
            half_box.z
        } else {
            half_box.x
        };
        let sphere_z = half_box.z - radius;
        let box_radius = if floats == TraceFloats::Cod2 {
            0.0
        } else {
            let h2 = dot(half_box, half_box);
            (if kept { h2 } else { d(h2 as f32) }).sqrt() as f32
        };
        let r = radius;
        let order = |s: f32, e: f32| if s < e { (s, e) } else { (e, s) };
        let (xs, ys) = (order(from.x, to.x), order(from.y, to.y));
        let zs = if to.z <= from.z {
            (to.z, from.z)
        } else {
            (from.z, to.z)
        };
        let swept_box = [
            Vec3::new(xs.0 - r, ys.0 - r, (d(zs.0) - d(sphere_z) - d(r)) as f32),
            Vec3::new(xs.1 + r, ys.1 + r, (d(zs.1) + d(sphere_z) + d(r)) as f32),
        ];
        // 0x0805b39c: a sweep whose bounds are small against its box is
        // culled by axes alone.
        let b = swept_box[1] - swept_box[0];
        let cull_by_axes = d(b.x) * d(b.y) * d(b.z)
            < 16.0 * d(half_box.x) * d(half_box.y) * d(half_box.z) * d(sweep_len);
        let moves = start != end;
        let grow = half_box.abs() + Vec3::splat(REACH_SLACK);
        let away = sweep.abs();
        let slanted = !cull_by_axes
            && sweep_len >= SLANT
            && away.element_sum() - away.max_element() >= SLANT * 0.25;
        let mut sw = Sweep {
            start: from,
            end: to,
            mask,
            half_box,
            point: moves && d(half_box.x) + d(half_box.y) + d(half_box.z) == 0.0,
            radius,
            sphere_z,
            capsule_half: if moves {
                Vec3::new(r, r, r + sphere_z)
            } else {
                Vec3::ZERO
            },
            box_radius,
            sweep,
            sweep_len,
            sweep_len2,
            half_sweep,
            half_sweep_abs: half_sweep.abs(),
            mid,
            back_recip,
            swept_box,
            cull_by_axes,
            reach: Bounds::new(from.min(to) - grow, from.max(to) + grow),
            near: Bounds::NONE,
            near_at: 1.0,
            slanted,
            recip: Vec3A::ZERO,
            grow: Vec3A::ZERO,
            floats,
        };
        if slanted {
            sw.grow = half_box.abs().max(sw.capsule_half.abs()).into();
            sw.grow += Vec3A::splat(REACH_SLACK);
            sw.recip = Vec3A::from_array(
                sweep
                    .to_array()
                    .map(|s| if s.abs() < 1e-6 { 1e30 } else { 1.0 / s }),
            );
        }
        sw.near = sw.capsule_box(to);
        sw
    }

    /// The box the capsule covers from the start to `to`, grown by
    /// [`REACH_SLACK`].
    fn capsule_box(&self, to: Vec3) -> Bounds {
        let r = self.radius;
        let grow = Vec3::new(r, r, r + self.sphere_z).abs() + Vec3::splat(REACH_SLACK);
        Bounds::new(self.start.min(to) - grow, self.start.max(to) + grow)
    }

    /// Moves [`Self::near`] to where the trace stands.
    fn cut(&mut self, fraction: f32) {
        if fraction != self.near_at {
            self.near_at = fraction;
            self.near = self.capsule_box(self.start + self.sweep * fraction);
        }
    }

    /// The box a triangle's contact lies in: [`Self::near`], or everything
    /// for a sweep so long that the discriminants' stored floats round by
    /// more than its slack.
    pub(super) fn capsule_reach(&self) -> Bounds {
        const EXACT_LEN: f32 = 1024.0;
        if self.sweep_len < EXACT_LEN {
            self.near
        } else {
            Bounds::ALL
        }
    }

    /// [`Self::capsule_reach`] for a border: a wall the capsule already
    /// overlaps at the start is met up to a radius behind it.
    pub(super) fn border_reach(&self) -> Bounds {
        self.capsule_reach().grown(self.radius.abs())
    }

    /// Whether the sweep passes `b` by: off `swept`, [`Self::reach`] or
    /// [`Self::near`], or for a slanted sweep off the segment itself.
    pub(super) fn passes(&self, swept: &Bounds, b: &Bounds) -> bool {
        swept.apart(b) || self.slanted && self.off_the_line(b)
    }

    fn off_the_line(&self, b: &Bounds) -> bool {
        let start = Vec3A::from(self.start);
        let t0 = (b.lo - self.grow - start) * self.recip;
        let t1 = (b.hi + self.grow - start) * self.recip;
        t0.min(t1).max_element() > t0.max(t1).min_element()
    }
}

/// One trace in progress.
pub(super) struct Cx<'a> {
    pub map: &'a ClipMap,
    pub reach: &'a Reach,
    pub stamps: &'a mut Stamps,
    pub sw: Sweep,
}

/// The side a contact came in through: an axial side of the brush, or one
/// of its planes.
#[derive(Clone, Copy)]
enum Lead {
    Axial {
        axis: usize,
        sign: f32,
        material: u16,
    },
    Side(u32, u16),
}

impl<'a> Cx<'a> {
    pub fn new(map: &'a ClipMap, stamps: &'a mut Stamps, sw: Sweep) -> Cx<'a> {
        Cx {
            map,
            reach: map.reach(),
            stamps,
            sw,
        }
    }

    /// The moving arm of `CM_Trace` on model 0.
    pub fn sweep(&mut self, tr: &mut ClipTrace) {
        let p1 = [self.sw.start.x, self.sw.start.y, self.sw.start.z, 0.0];
        let p2 = [self.sw.end.x, self.sw.end.y, self.sw.end.z, tr.fraction];
        if !self.sw.passes(&self.sw.reach, &self.reach.nodes[0]) {
            self.trace_tree(0, p1, p2, tr);
        }
    }

    /// The box round everything a sweep can clip under tree child `num`.
    fn under(&self, num: i32) -> &'a Bounds {
        let reach = self.reach;
        if num < 0 {
            &reach.leafs[!num as usize]
        } else {
            &reach.nodes[num as usize]
        }
    }

    /// `CM_TraceThroughTree` (0x0805b058): Q3's split with the box's extent
    /// plus 0.125 on axial planes and 2048 (0.125 for a point) on the rest.
    /// 1.7's slack there is the box's radius plus 0.125 (`cod4_lnxded`
    /// 0x811c19c, `iw3mp.exe` 0x4f4920), and the client stores a non-axial
    /// plane's dot before taking `dist` off it (cod4-collision.md 2). A
    /// node the sweep passes holds no leaf test that passes
    /// (cod4-server-frame.md 11): the caller has tested `num`'s.
    fn trace_tree(&mut self, mut num: i32, mut p1: [f32; 4], p2: [f32; 4], tr: &mut ClipTrace) {
        let map = self.map;
        let client = self.sw.floats == TraceFloats::Cod4Client;
        let slack = if self.sw.point {
            0.125
        } else if self.sw.floats == TraceFloats::Cod2 {
            2048.0
        } else {
            (f64::from(self.sw.box_radius) + f64::from(CLIP_EPS)) as f32
        };
        loop {
            if num < 0 {
                self.trace_leaf(!num as usize, tr);
                return;
            }
            let node = &map.nodes[num as usize];
            let plane = &map.planes[node.plane as usize];
            let (t1, t2, offset) = if plane.kind < 3 {
                let k = plane.kind as usize;
                (
                    p1[k] - plane.dist,
                    p2[k] - plane.dist,
                    (f64::from(CLIP_EPS) + f64::from(self.sw.half_box[k])) as f32,
                )
            } else {
                let at = |p: [f32; 4]| {
                    let d = dot(Vec3::new(p[0], p[1], p[2]), plane.normal);
                    let d = if client { f64::from(d as f32) } else { d };
                    (d - f64::from(plane.dist)) as f32
                };
                (at(p1), at(p2), slack)
            };
            match split(t1, t2, offset) {
                Split::Front => num = node.children[0],
                Split::Back => num = node.children[1],
                Split::Cross { side, frac, frac2 } => {
                    if tr.fraction <= p1[3] {
                        return;
                    }
                    let near = node.children[side];
                    if !self.sw.passes(&self.sw.reach, self.under(near)) {
                        let mid = lerp4(p1, p2, frac);
                        self.trace_tree(near, p1, mid, tr);
                    }
                    num = node.children[side ^ 1];
                    if self.sw.passes(&self.sw.reach, self.under(num)) {
                        return;
                    }
                    p1 = lerp4(p1, p2, frac2);
                    continue;
                }
            }
            if self.sw.passes(&self.sw.reach, self.under(num)) {
                return;
            }
        }
    }

    /// 0x0805a6ae: a leaf's brushes, then while the fraction is not 0 its
    /// AABB trees in lump order.
    fn trace_leaf(&mut self, leaf: usize, tr: &mut ClipTrace) {
        self.trace_in_leaf(self.map.leafs[leaf], tr);
    }

    /// `CM_TraceThroughLeaf` on a leaf of the tree or a submodel's.
    pub fn trace_in_leaf(&mut self, l: CLeaf, tr: &mut ClipTrace) {
        if tr.fraction == 0.0 {
            return;
        }
        self.sw.cut(tr.fraction);
        if self.sw.mask & l.brush_contents != 0 && self.trace_leaf_brushes(l, tr) {
            return;
        }
        if self.sw.mask & l.terrain_contents == 0 {
            return;
        }
        for i in 0..l.aabb_count as usize {
            if tr.fraction == 0.0 {
                break;
            }
            self.trace_aabb_tree(l.first_aabb as usize + i, tr);
        }
    }

    /// `CM_TraceThroughLeafBrushNode` (0x0805a5a8): the leaf's brush box
    /// grown by the trace's box culls first. True when the fraction ended
    /// at 0.
    fn trace_leaf_brushes(&mut self, l: CLeaf, tr: &mut ClipTrace) -> bool {
        let root = l.brush_node as usize;
        if self.sw.passes(&self.sw.near, &self.reach.brush_nodes[root]) {
            return false;
        }
        let lo = l.mins - self.sw.half_box;
        let hi = l.maxs + self.sw.half_box;
        if self.trace_box_culls(lo, hi, tr.fraction) {
            return false;
        }
        let p1 = [self.sw.start.x, self.sw.start.y, self.sw.start.z, 0.0];
        let p2 = [self.sw.end.x, self.sw.end.y, self.sw.end.z, tr.fraction];
        self.trace_brush_node(root, p1, p2, tr);
        tr.fraction == 0.0
    }

    /// `CM_TraceBox` (0x0805d8e0): whether the segment misses the box, or
    /// meets it no nearer than `fraction`.
    fn trace_box_culls(&self, lo: Vec3, hi: Vec3, fraction: f32) -> bool {
        let sw = &self.sw;
        let (mut enter, mut leave) = (0.0f32, fraction);
        for (sign, b) in [(-1.0f32, lo), (1.0, hi)] {
            for k in 0..3 {
                let d1 = (sw.start[k] - b[k]) * sign;
                let d2 = (sw.end[k] - b[k]) * sign;
                if d1 > 0.0 {
                    if d2 > 0.0 {
                        return true;
                    }
                    let f = (f64::from(d1) * f64::from(sw.back_recip[k]) * f64::from(sign)) as f32;
                    if leave <= f {
                        return true;
                    }
                    enter = fmax(enter, f);
                } else if d2 > 0.0 {
                    let f = (f64::from(d1) * f64::from(sw.back_recip[k]) * f64::from(sign)) as f32;
                    if f <= enter {
                        return true;
                    }
                    leave = fmin(leave, f);
                }
            }
        }
        false
    }

    /// `CM_TraceThroughLeafBrushNode_r` (0x0805a1e0): the k-d tree, the
    /// straddlers' subtree first, then near side before far. The caller has
    /// tested `n`'s box, as [`Self::trace_tree`]'s has `num`'s.
    fn trace_brush_node(
        &mut self,
        mut n: usize,
        mut p1: [f32; 4],
        p2: [f32; 4],
        tr: &mut ClipTrace,
    ) {
        let (map, reach) = (self.map, self.reach);
        loop {
            let node = &map.brush_nodes[n];
            if self.sw.mask & node.contents() == 0 {
                return;
            }
            let &BrushNode::Split {
                axis,
                dist,
                clearance,
                straddlers,
                children,
                ..
            } = node
            else {
                let &BrushNode::Leaf { first, count, .. } = node else {
                    unreachable!()
                };
                for &b in &map.leaf_brush_list[first as usize..][..count as usize] {
                    if self.sw.passes(&self.sw.near, &reach.brushes[b as usize]) {
                        continue;
                    }
                    let brush = &map.brushes[b as usize];
                    if self.sw.mask & brush.contents != 0 {
                        self.trace_brush(brush, tr);
                        self.sw.cut(tr.fraction);
                    }
                }
                return;
            };
            if straddlers && !self.sw.passes(&self.sw.near, &reach.brush_nodes[n + 1]) {
                self.trace_brush_node(n + 1, p1, p2, tr);
            }
            let k = axis as usize;
            let t1 = p1[k] - dist;
            let t2 = p2[k] - dist;
            let offset = (f64::from(CLIP_EPS) + f64::from(self.sw.half_box[k])
                - f64::from(clearance)) as f32;
            let mx = fmax(t1, t2);
            if fmin(t1, t2) >= offset {
                if mx <= -offset {
                    return;
                }
                n += children[0] as usize;
            } else if mx <= -offset {
                n += children[1] as usize;
            } else {
                if tr.fraction <= p1[3] {
                    return;
                }
                let Split::Cross { side, frac, frac2 } = cross(t1, t2, offset) else {
                    unreachable!()
                };
                let near = n + children[side] as usize;
                if !self.sw.passes(&self.sw.near, &reach.brush_nodes[near]) {
                    let mid = lerp4(p1, p2, frac);
                    self.trace_brush_node(near, p1, mid, tr);
                }
                n += children[side ^ 1] as usize;
                if self.sw.passes(&self.sw.near, &reach.brush_nodes[n]) {
                    return;
                }
                p1 = lerp4(p1, p2, frac2);
                continue;
            }
            if self.sw.passes(&self.sw.near, &reach.brush_nodes[n]) {
                return;
            }
        }
    }

    /// `CM_TraceThroughBrush` (0x08059dc0): the axial sides against the
    /// capsule's box, every other side against the sphere nearer it. The
    /// 1.7 client's (`iw3mp.exe` 0x4f37e0) also stores each side's dot
    /// before taking the distance off it, and a sweep all inside clears the
    /// surface flags (cod4-collision.md 2).
    fn trace_brush(&self, b: &CBrush, tr: &mut ClipTrace) {
        let sw = &self.sw;
        if sw.floats == TraceFloats::Cod4Server {
            return self.trace_brush_kept(b, tr);
        }
        let client = sw.floats == TraceFloats::Cod4Client;
        let side_dist = |p: Vec3, n: Vec3, dist: f32| {
            let d = dot(p, n);
            let d = if client { f64::from(d as f32) } else { d };
            (d - f64::from(dist)) as f32
        };
        let (mut enter, mut leave) = (0.0f32, tr.fraction);
        let mut allsolid = true;
        let mut lead: Option<Lead> = None;
        for (pass, (sign, bound)) in [(-1.0f32, b.mins), (1.0, b.maxs)].into_iter().enumerate() {
            for k in 0..3 {
                let at = |p: f32| {
                    ((f64::from(p) - f64::from(bound[k])) * f64::from(sign)
                        - f64::from(sw.capsule_half[k])) as f32
                };
                let (d1, d2) = (at(sw.start[k]), at(sw.end[k]));
                if d1 > 0.0 {
                    if fmin(d1, CLIP_EPS) <= d2 {
                        return;
                    }
                    let f = ((f64::from(d1) - f64::from(CLIP_EPS))
                        * f64::from(sw.back_recip[k])
                        * f64::from(sign)) as f32;
                    if leave <= f {
                        return;
                    }
                    if d2 > 0.0 {
                        allsolid = false;
                    }
                    if enter < f || lead.is_none() {
                        enter = enter.max(f);
                        lead = Some(Lead::Axial {
                            axis: k,
                            sign,
                            material: b.axial_material[pass][k],
                        });
                    }
                } else if d2 > 0.0 {
                    let f = (f64::from(d1) * f64::from(sw.back_recip[k]) * f64::from(sign)) as f32;
                    if f <= enter {
                        return;
                    }
                    allsolid = false;
                    leave = fmin(leave, f);
                }
            }
        }
        for &(plane, material) in &b.sides {
            let p = self.map.planes[plane as usize];
            let lift = (p.normal.z * sw.sphere_z).abs();
            let dist = (f64::from(p.dist) + f64::from(sw.radius) + f64::from(lift)) as f32;
            let d1 = side_dist(sw.start, p.normal, dist);
            let d2 = side_dist(sw.end, p.normal, dist);
            if d1 > 0.0 {
                if fmin(d1, CLIP_EPS) <= d2 {
                    return;
                }
                if d2 > 0.0 {
                    allsolid = false;
                }
                let denom = d1 - d2;
                let num = d1 - CLIP_EPS;
                if f64::from(enter) * f64::from(denom) < f64::from(num) {
                    enter = (f64::from(num) / f64::from(denom)) as f32;
                    if leave <= enter {
                        return;
                    }
                    lead = Some(Lead::Side(plane, material));
                } else if lead.is_none() {
                    lead = Some(Lead::Side(plane, material));
                }
            } else if d2 > 0.0 {
                let denom = d1 - d2;
                if f64::from(leave) * f64::from(denom) < f64::from(d1) {
                    leave = (f64::from(d1) / f64::from(denom)) as f32;
                    if leave <= enter {
                        return;
                    }
                }
                allsolid = false;
            }
        }
        tr.contents = b.contents;
        let Some(lead) = lead else {
            tr.startsolid = true;
            if allsolid {
                tr.allsolid = true;
                tr.fraction = 0.0;
                if client {
                    tr.surface_flags = 0;
                }
            }
            return;
        };
        let (normal, material) = match lead {
            Lead::Axial {
                axis,
                sign,
                material,
            } => {
                let mut n = Vec3::ZERO;
                n[axis] = sign;
                (n, material)
            }
            Lead::Side(plane, material) => (self.map.planes[plane as usize].normal, material),
        };
        tr.fraction = enter;
        tr.normal = normal;
        tr.surface_flags = self.map.materials[material as usize].0;
        tr.material = Some(material);
        tr.walkable = false;
    }

    /// CoD4 1.7's `CM_TraceThroughBrush`, inlined in its leaf brush walk
    /// (`cod4_lnxded` 0x811ad67..0x811b40e): [`Self::trace_brush`]'s tests
    /// in its order, but every distance and the enter fraction stay on the
    /// x87 stack (an `f64` here), the leave fraction is stored at each
    /// update, the fraction goes out in one store, and a brush the sweep
    /// starts all inside clears the surface flags (cod4-collision.md 2).
    fn trace_brush_kept(&self, b: &CBrush, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let eps = f64::from(CLIP_EPS);
        // `fmin(d1, CLIP_EPS)` on the stack, the difference unrounded.
        let fmin_eps = |d1: f64| if eps - d1 < 0.0 { eps } else { d1 };
        let (mut enter, mut leave) = (0.0f64, tr.fraction);
        let mut allsolid = true;
        let mut lead: Option<Lead> = None;
        for (pass, (sign, bound)) in [(-1.0f32, b.mins), (1.0, b.maxs)].into_iter().enumerate() {
            for k in 0..3 {
                let s = f64::from(sign);
                let at = |p: f32| {
                    (f64::from(p) - f64::from(bound[k])) * s - f64::from(sw.capsule_half[k])
                };
                let (d1, d2) = (at(sw.start[k]), at(sw.end[k]));
                let recip = f64::from(sw.back_recip[k]);
                if d1 > 0.0 {
                    if d2 >= fmin_eps(d1) {
                        return;
                    }
                    let f = (d1 - eps) * recip * s;
                    if f >= f64::from(leave) {
                        return;
                    }
                    if d2 > 0.0 {
                        allsolid = false;
                    }
                    if f > enter || lead.is_none() {
                        enter = enter.max(f);
                        lead = Some(Lead::Axial {
                            axis: k,
                            sign,
                            material: b.axial_material[pass][k],
                        });
                    }
                } else if d2 > 0.0 {
                    let f = d1 * recip * s;
                    if enter >= f {
                        return;
                    }
                    allsolid = false;
                    if f - f64::from(leave) < 0.0 {
                        leave = f as f32;
                    }
                }
            }
        }
        for &(plane, material) in &b.sides {
            let p = self.map.planes[plane as usize];
            let lift = (sw.sphere_z * p.normal.z).abs();
            let dist = (f64::from(sw.radius) + f64::from(p.dist)) + f64::from(lift);
            let d1 = dot(sw.start, p.normal) - dist;
            let d2 = dot(sw.end, p.normal) - dist;
            if d1 > 0.0 {
                if d2 >= fmin_eps(d1) {
                    return;
                }
                if d2 > 0.0 {
                    allsolid = false;
                }
                let denom = d1 - d2;
                let num = d1 - eps;
                if num > enter * denom {
                    enter = num / denom;
                    if enter >= f64::from(leave) {
                        return;
                    }
                    lead = Some(Lead::Side(plane, material));
                } else if lead.is_none() {
                    lead = Some(Lead::Side(plane, material));
                }
            } else if d2 > 0.0 {
                let denom = d1 - d2;
                if d1 > f64::from(leave) * denom {
                    let l = d1 / denom;
                    leave = l as f32;
                    if enter >= l {
                        return;
                    }
                }
                allsolid = false;
            }
        }
        tr.contents = b.contents;
        let Some(lead) = lead else {
            tr.startsolid = true;
            if allsolid {
                tr.allsolid = true;
                tr.fraction = 0.0;
                tr.surface_flags = 0;
            }
            return;
        };
        let (normal, material) = match lead {
            Lead::Axial {
                axis,
                sign,
                material,
            } => {
                let mut n = Vec3::ZERO;
                n[axis] = sign;
                (n, material)
            }
            Lead::Side(plane, material) => (self.map.planes[plane as usize].normal, material),
        };
        tr.fraction = enter as f32;
        tr.normal = normal;
        tr.surface_flags = self.map.materials[material as usize].0;
        tr.material = Some(material);
        tr.walkable = false;
    }

    /// The still arm of `CM_Trace` on model 0 (0x08059c4c): the leaves the
    /// box grown by 1 touches, in `CM_BoxLeafnums` order, until one holds
    /// it. 1.7's server (`cod4_lnxded` 0x811d76b..0x811d7e1) keeps `start
    /// -+ half` and rounds each bound once (cod4-collision.md 3.3); its
    /// client (0x4f36c0) stores each step, as CoD2's, and lists the leaves
    /// its own way (3.5).
    pub fn position_test(&mut self, tr: &mut ClipTrace) {
        let (s, h) = (self.sw.start, self.sw.half_box);
        let (lo, hi) = if self.sw.floats == TraceFloats::Cod4Server {
            let grown = |s: f32, h: f32, one: f32| {
                (F80::from_f32(s) + F80::from_f32(h) + F80::from_f32(one)).to_f32()
            };
            (
                Vec3::from_array(std::array::from_fn(|k| grown(s[k], -h[k], -1.0))),
                Vec3::from_array(std::array::from_fn(|k| grown(s[k], h[k], 1.0))),
            )
        } else {
            (s - h - Vec3::ONE, s + h + Vec3::ONE)
        };
        thread_local! {
            static LEAFS: std::cell::Cell<Vec<usize>> = const { std::cell::Cell::new(Vec::new()) };
        }
        // Taken, not borrowed, so a nested test just starts a list of its own.
        let mut leafs = LEAFS.take();
        leafs.clear();
        box_leafnums(self.map, lo, hi, 0, self.sw.floats, &mut leafs);
        for &leaf in &leafs {
            if tr.allsolid {
                break;
            }
            self.test_in_leaf(self.map.leafs[leaf], tr);
        }
        LEAFS.set(leafs);
    }

    /// 0x08059878 (`CM_TestInLeaf`), on a leaf of the tree or a
    /// submodel's.
    pub fn test_in_leaf(&mut self, l: CLeaf, tr: &mut ClipTrace) {
        if self.sw.mask & l.brush_contents != 0 && self.test_leaf_brushes(l, tr) {
            return;
        }
        if self.sw.mask & l.terrain_contents != 0 {
            self.mesh_test_in_leaf(l, tr);
        }
    }

    /// 0x080597ce: the leaf's brush box must overlap the trace's bounds
    /// strictly. True when the box ended all solid.
    fn test_leaf_brushes(&self, l: CLeaf, tr: &mut ClipTrace) -> bool {
        for k in 0..3 {
            if self.sw.swept_box[1][k] <= l.mins[k] || l.maxs[k] <= self.sw.swept_box[0][k] {
                return false;
            }
        }
        self.test_brush_node(l.brush_node as usize, tr);
        tr.allsolid
    }

    /// `CM_TestInLeafBrushNode_r` (0x08059636).
    fn test_brush_node(&self, mut n: usize, tr: &mut ClipTrace) {
        loop {
            let node = self.map.brush_nodes[n];
            if self.sw.mask & node.contents() == 0 {
                return;
            }
            match node {
                BrushNode::Leaf { first, count, .. } => {
                    for &b in &self.map.leaf_brush_list[first as usize..][..count as usize] {
                        let brush = &self.map.brushes[b as usize];
                        if self.sw.mask & brush.contents != 0 {
                            self.test_brush(brush, tr);
                            if tr.allsolid {
                                return;
                            }
                        }
                    }
                    return;
                }
                BrushNode::Split {
                    axis,
                    dist,
                    straddlers,
                    children,
                    ..
                } => {
                    if straddlers {
                        self.test_brush_node(n + 1, tr);
                        if tr.allsolid {
                            return;
                        }
                    }
                    let k = axis as usize;
                    if dist < self.sw.swept_box[0][k] {
                        n += children[0] as usize;
                    } else {
                        if dist <= self.sw.swept_box[1][k] {
                            self.test_brush_node(n + children[0] as usize, tr);
                            if tr.allsolid {
                                return;
                            }
                        }
                        n += children[1] as usize;
                    }
                }
            }
        }
    }

    /// `CM_TestBoxInBrush` (0x080594f6): the capsule's box against the
    /// brush's bounds, its spheres against the other sides. 1.7's (the
    /// client's `iw3mp.exe` 0x4f3140, the server's inlined in
    /// `cod4_lnxded` 0x811a8ee) culls on strict bounds and clears the
    /// surface flags; the client stores the dot and the grown distance
    /// (cod4-collision.md 2, 3.3).
    fn test_brush(&self, b: &CBrush, tr: &mut ClipTrace) {
        let sw = &self.sw;
        let client = sw.floats == TraceFloats::Cod4Client;
        let cod4 = sw.floats != TraceFloats::Cod2;
        let [lo, hi] = sw.swept_box;
        for k in 0..3 {
            let apart = if cod4 {
                b.maxs[k] <= lo[k] || b.mins[k] >= hi[k]
            } else {
                !(lo[k] <= b.maxs[k] && b.mins[k] <= hi[k])
            };
            if apart {
                return;
            }
        }
        for &(plane, _) in &b.sides {
            let p = self.map.planes[plane as usize];
            let lift = (p.normal.z * sw.sphere_z).abs();
            let dist = f64::from(p.dist) + f64::from(sw.radius) + f64::from(lift);
            let out = if client {
                let d = dot(sw.start, p.normal) as f32;
                (f64::from(d) - f64::from(dist as f32)) as f32
            } else {
                (dot(sw.start, p.normal) - dist) as f32
            };
            if out > 0.0 {
                return;
            }
        }
        if cod4 {
            tr.surface_flags = 0;
        }
        tr.allsolid = true;
        tr.startsolid = true;
        tr.fraction = 0.0;
        tr.contents = b.contents;
    }
}

/// Where a node puts the segment: wholly on a side, or across it with the
/// near child and the two fractions the split goes on with.
enum Split {
    Front,
    Back,
    Cross { side: usize, frac: f32, frac2: f32 },
}

/// The node test both walks share: front when both ends clear `offset`,
/// back when both clear `-offset`.
fn split(t1: f32, t2: f32, offset: f32) -> Split {
    if fmin(t1, t2) >= offset {
        return Split::Front;
    }
    if fmax(t1, t2) <= -offset {
        return Split::Back;
    }
    cross(t1, t2, offset)
}

/// The crossing's fractions: the near side runs to `frac` (at most 1), the
/// far side from `frac2` (at least 0); a segment nearly parallel to the
/// plane walks the front first, whole.
fn cross(t1: f32, t2: f32, offset: f32) -> Split {
    let diff = t2 - t1;
    let (side, frac, frac2) = if diff.abs() > SPLIT_EPS {
        let d = if diff >= 0.0 { -t1 } else { t1 };
        let inv = (1.0 / f64::from(diff.abs())) as f32;
        (
            usize::from(diff >= 0.0),
            ((f64::from(d) + f64::from(offset)) * f64::from(inv)) as f32,
            ((f64::from(d) - f64::from(offset)) * f64::from(inv)) as f32,
        )
    } else {
        (0, 1.0, 0.0)
    };
    Split::Cross {
        side,
        frac: fmin(frac, 1.0),
        frac2: fmax(frac2, 0.0),
    }
}

/// `p1 + (p2 - p1) * f` per component, the fraction word included.
fn lerp4(p1: [f32; 4], p2: [f32; 4], f: f32) -> [f32; 4] {
    std::array::from_fn(|k| {
        (f64::from(p1[k]) + (f64::from(p2[k]) - f64::from(p1[k])) * f64::from(f)) as f32
    })
}

/// `BoxOnPlaneSide` (0x080aa17e): 1 in front, 2 behind, 3 across. 1.7
/// takes every plane through its sign bits and keeps both corners' `(x +
/// y) + z` dots: the client's (`iw3mp.exe` 0x562300) is in front when the
/// far one is at or over `dist`, the server's (inlined in `cod4_lnxded`
/// 0x8118dee) only when it is over (cod4-collision.md 3.3, 3.5).
fn box_on_plane_side(lo: Vec3, hi: Vec3, p: &super::CPlane, floats: TraceFloats) -> u8 {
    let n = p.normal;
    let pick = |bit: u8, k: usize, near: bool| {
        // Sign bit set: the far corner on that axis is the min.
        if (p.signbits >> bit & 1 == 1) == near {
            hi[k]
        } else {
            lo[k]
        }
    };
    let kept = |near: bool| {
        dot(
            n,
            Vec3::from_array(std::array::from_fn(|k| pick(k as u8, k, near))),
        )
    };
    match floats {
        TraceFloats::Cod4Server => {
            let dist = f64::from(p.dist);
            u8::from(kept(false) > dist) | if dist > kept(true) { 2 } else { 0 }
        }
        TraceFloats::Cod4Client => {
            let dist = f64::from(p.dist);
            u8::from(kept(false) >= dist) | if !(kept(true) >= dist) { 2 } else { 0 }
        }
        TraceFloats::Cod2 if p.kind < 3 => {
            let k = p.kind as usize;
            if p.dist <= lo[k] {
                1
            } else if hi[k] <= p.dist {
                2
            } else {
                3
            }
        }
        TraceFloats::Cod2 => {
            let corner = |near: bool| {
                (f64::from(n.z) * f64::from(pick(2, 2, near))
                    + f64::from(n.y) * f64::from(pick(1, 1, near))
                    + f64::from(n.x) * f64::from(pick(0, 0, near))) as f32
            };
            let (far, near) = (corner(false), corner(true));
            u8::from(p.dist <= far) | if near < p.dist { 2 } else { 0 }
        }
    }
}

/// `CM_BoxLeafnums_r` (0x08058cc2; 1.7's client 0x4f2c60, server
/// 0x8118dee): the leaves the box touches, front child first, at most
/// [`MAX_LEAFS`].
pub(super) fn box_leafnums(
    map: &ClipMap,
    lo: Vec3,
    hi: Vec3,
    mut num: i32,
    floats: TraceFloats,
    out: &mut Vec<usize>,
) {
    while num >= 0 {
        let node = map.nodes[num as usize];
        match box_on_plane_side(lo, hi, &map.planes[node.plane as usize], floats) {
            1 => num = node.children[0],
            2 => num = node.children[1],
            _ => {
                box_leafnums(map, lo, hi, node.children[0], floats, out);
                num = node.children[1];
            }
        }
    }
    if out.len() < MAX_LEAFS {
        out.push(!num as usize);
    }
}

/// `CM_PointContents` on model 0 (0x08058f8c, 0x08058ddc).
pub(super) fn point_contents(map: &ClipMap, p: Vec3) -> u32 {
    let mut num = 0i32;
    while num >= 0 {
        let node = map.nodes[num as usize];
        let plane = map.planes[node.plane as usize];
        let d = if plane.kind < 3 {
            p[plane.kind as usize] - plane.dist
        } else {
            (dot(plane.normal, p) - f64::from(plane.dist)) as f32
        };
        num = node.children[usize::from(d < 0.0)];
    }
    leaf_contents(map, &map.leafs[!num as usize], p)
}

/// `CM_PointContents`' leaf half: the brushes of `l` that hold `p`.
pub(super) fn leaf_contents(map: &ClipMap, l: &CLeaf, p: Vec3) -> u32 {
    if l.brush_node == 0 {
        return 0;
    }
    for k in 0..3 {
        if p[k] <= l.mins[k] || l.maxs[k] <= p[k] {
            return 0;
        }
    }
    brush_node_contents(map, l.brush_node as usize, p)
}

fn brush_node_contents(map: &ClipMap, mut n: usize, p: Vec3) -> u32 {
    let mut out = 0;
    loop {
        match map.brush_nodes[n] {
            BrushNode::Leaf { first, count, .. } => {
                for &b in &map.leaf_brush_list[first as usize..][..count as usize] {
                    let brush = &map.brushes[b as usize];
                    let inside = (0..3).all(|k| brush.mins[k] <= p[k] && p[k] <= brush.maxs[k])
                        && brush.sides.iter().all(|&(plane, _)| {
                            let pl = map.planes[plane as usize];
                            dot(p, pl.normal) <= f64::from(pl.dist)
                        });
                    if inside {
                        out |= brush.contents;
                    }
                }
                return out;
            }
            BrushNode::Split {
                axis,
                dist,
                straddlers,
                children,
                ..
            } => {
                if straddlers {
                    out |= brush_node_contents(map, n + 1, p);
                }
                let side = usize::from(p[axis as usize] <= dist);
                n += children[side] as usize;
            }
        }
    }
}
