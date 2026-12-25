//! Contains routines ported from the Quake III Arena GPL source, Copyright (C) 1999-2005 Id Software, Inc..
//! See NOTICE.
//!
//! Retail's world trace order: `CM_TraceThroughTree` (`cod_lnxded`
//! 0x8055fe0) walks the trace through model 0's BSP tree near side first,
//! and each leaf it enters clips the brushes it lists, then the lump-24
//! partitions it lists, each once (0x8055608). A patch only lists in some
//! leaves, and a patch hit tests its unpushed fraction against the trace's,
//! so which leaf comes first decides some answers
//! (docs/research/bsp-ibsp59-format.md, "The leaf walk").

use crate::bounds::Bounds;
use crate::mapworld::{MapWorld, Partition};
use crate::treecheck::spend;

const SURFACE_CLIP_EPSILON: f64 = 0.125;
/// The walk's offset at a slanted plane for anything but a point
/// (rodata 0x80cd434).
const NON_AXIAL_OFFSET: f64 = 2048.0;

/// One thing a leaf lists, as an index into the collision world's own
/// brushes, terrain partitions or patches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Brush(u32),
    Terrain(u32),
    Patch(u32),
}

#[derive(Clone, Debug)]
struct TreeNode {
    normal: [f32; 3],
    dist: f32,
    /// 0..3 for a plane along +x, +y, +z, else 3 (Q3's `PlaneTypeForNormal`).
    kind: u8,
    children: [i32; 2],
}

/// One thing a leaf lists and its box, which a sweep has to meet before
/// it clips it.
#[derive(Clone, Copy, Debug)]
pub struct Listing {
    pub item: Item,
    pub bounds: Bounds,
}

/// Model 0's BSP tree and what each leaf lists, brushes first.
#[derive(Clone, Debug)]
pub struct LeafWalk {
    nodes: Vec<TreeNode>,
    /// Per leaf, its run in `items`.
    leaves: Vec<(u32, u32)>,
    /// Per leaf, how many of its items are brushes.
    brush_counts: Vec<u32>,
    items: Vec<Listing>,
    /// Per node and per leaf, the box round everything listed under it.
    node_bounds: Vec<Bounds>,
    leaf_bounds: Vec<Bounds>,
}

/// [`LeafWalk::listed`]'s answer, indexed as lump 24's terrain and patches.
#[derive(Clone, Debug)]
pub struct Listed {
    pub terrain: Vec<bool>,
    pub patches: Vec<bool>,
}

/// A leaf the walk enters and the trace fraction it enters at.
#[derive(Clone, Copy, Debug)]
pub struct Entered {
    pub leaf: u32,
    pub from: f32,
}

impl LeafWalk {
    /// `brush[i]`, `terrain[i]` and `patch[i]` are lump 4's, the terrain's
    /// and the patches' `i` as the world built them, `None` where it kept
    /// none; `bounds` gives each its box. `None` for a map without a tree.
    pub fn new(
        bsp: &MapWorld,
        brush: &[Option<u32>],
        terrain: &[Option<u32>],
        patch: &[Option<u32>],
        bounds: impl Fn(Item) -> ([f32; 3], [f32; 3]),
    ) -> Option<Self> {
        if bsp.nodes.is_empty() || bsp.leaf_lists.len() != bsp.leafs.len() {
            return None;
        }
        let nodes = bsp
            .nodes
            .iter()
            .map(|n| {
                let p = &bsp.planes[n.plane as usize];
                TreeNode {
                    normal: p.normal,
                    dist: p.dist,
                    kind: (0..3).find(|&i| p.normal[i] == 1.0).unwrap_or(3) as u8,
                    children: n.children,
                }
            })
            .collect();
        let get = |v: &[Option<u32>], i: u32| v.get(i as usize).copied().flatten();
        let mut leaves = Vec::with_capacity(bsp.leaf_lists.len());
        let mut items = Vec::new();
        let mut brush_counts = Vec::with_capacity(bsp.leaf_lists.len());
        for lists in &bsp.leaf_lists {
            let at = items.len() as u32;
            let (first, count) = lists.brushes;
            for &b in &bsp.leaf_brushes[first as usize..][..count as usize] {
                items.extend(get(brush, b).map(Item::Brush));
            }
            brush_counts.push(items.len() as u32 - at);
            let (first, count) = lists.partitions;
            for part in &bsp.leaf_partitions[first as usize..][..count as usize] {
                items.extend(match *part {
                    Partition::Terrain(i) => get(terrain, i).map(Item::Terrain),
                    Partition::Patch(i) => get(patch, i).map(Item::Patch),
                });
            }
            leaves.push((at, items.len() as u32 - at));
        }
        let items = items
            .into_iter()
            .map(|item| {
                let (lo, hi) = bounds(item);
                let bounds = Bounds::new(lo.into(), hi.into());
                Listing { item, bounds }
            })
            .collect();
        Some(Self::boxed(nodes, leaves, brush_counts, items))
    }

    /// The tree with each node's and leaf's box.
    fn boxed(
        nodes: Vec<TreeNode>,
        leaves: Vec<(u32, u32)>,
        brush_counts: Vec<u32>,
        items: Vec<Listing>,
    ) -> Self {
        let leaf_bounds: Vec<Bounds> = leaves
            .iter()
            .map(|&(first, count)| {
                items[first as usize..][..count as usize]
                    .iter()
                    .fold(Bounds::NONE, |b, l| b.union(&l.bounds))
            })
            .collect();
        let mut node_bounds = vec![Bounds::NONE; nodes.len()];
        // Each node under the root once, its children before it.
        fn fill(nodes: &[TreeNode], leaves: &[Bounds], out: &mut [Bounds], num: i32) -> Bounds {
            if num < 0 {
                return leaves[(-(num + 1)) as usize];
            }
            let [a, b] = nodes[num as usize].children;
            let b = fill(nodes, leaves, out, a).union(&fill(nodes, leaves, out, b));
            out[num as usize] = b;
            b
        }
        fill(&nodes, &leaf_bounds, &mut node_bounds, 0);
        LeafWalk {
            nodes,
            leaves,
            brush_counts,
            items,
            node_bounds,
            leaf_bounds,
        }
    }

    /// Per lump-24 terrain partition and patch of `bsp`, whether some leaf
    /// lists it; `None` for a map without a tree. mp_carentan's patches 69,
    /// 109, 283 and 284 and mp_brecourt's terrain partition 385 are in no
    /// list, so no trace clips them.
    pub fn listed(bsp: &MapWorld) -> Option<Listed> {
        if bsp.nodes.is_empty() || bsp.leaf_lists.len() != bsp.leafs.len() {
            return None;
        }
        let mut listed = Listed {
            terrain: vec![false; bsp.terrain.len()],
            patches: vec![false; bsp.patches.len()],
        };
        for lists in &bsp.leaf_lists {
            let (first, count) = lists.partitions;
            for part in &bsp.leaf_partitions[first as usize..][..count as usize] {
                match *part {
                    Partition::Terrain(i) => listed.terrain[i as usize] = true,
                    Partition::Patch(i) => listed.patches[i as usize] = true,
                }
            }
        }
        Some(listed)
    }

    /// What leaf `leaf` lists, brushes first, each list in its lump's order.
    pub fn items(&self, leaf: u32) -> &[Listing] {
        let (first, count) = self.leaves[leaf as usize];
        &self.items[first as usize..][..count as usize]
    }

    /// Whether leaf `leaf` lists partition `item`.
    pub fn lists(&self, leaf: u32, item: Item) -> bool {
        let skip = self.brush_counts[leaf as usize] as usize;
        self.items(leaf)[skip..].iter().any(|l| l.item == item)
    }

    /// Whether every leaf the box `lo..hi` reaches lists partition `item`.
    /// The nodes and listings read come off `budget`; false once it is empty.
    pub fn box_lists(&self, lo: [f32; 3], hi: [f32; 3], item: Item, budget: &mut u64) -> bool {
        let mut stack = WalkStack::<i32>::new(0);
        while let Some(num) = stack.pop() {
            let listings = match num {
                0.. => 0,
                _ => u64::from(self.leaves[(-(num + 1)) as usize].1),
            };
            if !spend(budget, 1 + listings) {
                return false;
            }
            if num < 0 {
                if !self.lists((-(num + 1)) as u32, item) {
                    return false;
                }
                continue;
            }
            let node = &self.nodes[num as usize];
            // The box's nearest and farthest corners along the normal.
            let (mut near, mut far) = (0.0f64, 0.0f64);
            for i in 0..3 {
                let n = f64::from(node.normal[i]);
                let (a, b) = (n * f64::from(lo[i]), n * f64::from(hi[i]));
                near += a.min(b);
                far += a.max(b);
            }
            let d = f64::from(node.dist);
            if far >= d {
                stack.push(node.children[0]);
            }
            if near < d {
                stack.push(node.children[1]);
            }
        }
        true
    }

    /// The leaf holding point `p` (Q3's `CM_PointLeafnum`): a point on a
    /// plane takes the front child, unlike
    /// [`crate::mapworld::Visibility::leaf_at`]. Retail's rule is unread.
    pub fn leaf_at(&self, p: [f32; 3]) -> u32 {
        let mut num = 0i32;
        while num >= 0 {
            let node = &self.nodes[num as usize];
            let d = if node.kind < 3 {
                p[node.kind as usize] - node.dist
            } else {
                node.normal[0] * p[0] + node.normal[1] * p[1] + node.normal[2] * p[2] - node.dist
            };
            num = node.children[usize::from(d < 0.0)];
        }
        (-(num + 1)) as u32
    }

    /// The leaves a trace from `start` to `end` with half `extents` about
    /// them enters, in the walk's order; `point` is retail's `isPoint`, a
    /// zero box. The walk splits the segment at each node as
    /// `CM_TraceThroughTree` does. `visit` clips a leaf entered at a
    /// fraction and returns the trace's fraction after it; as retail's,
    /// the walk drops any node or leaf entered at or past that fraction.
    /// It also passes by a node or leaf that lists nothing in `swept`, the
    /// box of the trace cut at a fraction.
    pub fn visit(
        &self,
        start: [f32; 3],
        end: [f32; 3],
        extents: [f32; 3],
        point: bool,
        fraction: f32,
        swept: impl Fn(f32) -> Bounds,
        visit: impl FnMut(u32, f32, &Bounds) -> f32,
    ) {
        let mut cx = Visit {
            extents,
            point,
            fraction,
            bounds: swept(fraction),
            swept,
            visit,
        };
        self.descend(0, (0.0, start), (1.0, end), &mut cx);
    }

    /// [`Self::visit`] under node `num`, for the part of the segment from
    /// `(p1f, p1)` to `(p2f, p2)`, each a fraction and its point.
    fn descend(
        &self,
        mut num: i32,
        (mut p1f, mut p1): (f32, [f32; 3]),
        (p2f, p2): (f32, [f32; 3]),
        cx: &mut Visit<impl Fn(f32) -> Bounds, impl FnMut(u32, f32, &Bounds) -> f32>,
    ) {
        loop {
            if cx.fraction <= p1f {
                return;
            }
            if num < 0 {
                let leaf = (-(num + 1)) as u32;
                if self.leaf_bounds[leaf as usize].meets(&cx.bounds) {
                    let after = (cx.visit)(leaf, p1f, &cx.bounds);
                    if after != cx.fraction {
                        cx.fraction = after;
                        cx.bounds = (cx.swept)(after);
                    }
                }
                return;
            }
            if !self.node_bounds[num as usize].meets(&cx.bounds) {
                return;
            }
            let node = &self.nodes[num as usize];
            let d = f64::from(node.dist);
            let (t1, t2, offset) = if node.kind < 3 {
                let k = node.kind as usize;
                (
                    f64::from(p1[k]) - d,
                    f64::from(p2[k]) - d,
                    f64::from(cx.extents[k]),
                )
            } else {
                let dot = |p: [f32; 3]| {
                    (0..3)
                        .map(|i| f64::from(node.normal[i]) * f64::from(p[i]))
                        .sum::<f64>()
                };
                (
                    dot(p1) - d,
                    dot(p2) - d,
                    if cx.point { 0.0 } else { NON_AXIAL_OFFSET },
                )
            };
            if t1 >= offset + 1.0 && t2 >= offset + 1.0 {
                num = node.children[0];
                continue;
            }
            if t1 < -offset - 1.0 && t2 < -offset - 1.0 {
                num = node.children[1];
                continue;
            }
            let (side, frac, frac2) = if t1 < t2 {
                let idist = 1.0 / (t1 - t2);
                (
                    1,
                    (t1 - offset + SURFACE_CLIP_EPSILON) * idist,
                    (t1 + offset + SURFACE_CLIP_EPSILON) * idist,
                )
            } else if t1 > t2 {
                let idist = 1.0 / (t1 - t2);
                (
                    0,
                    (t1 + offset + SURFACE_CLIP_EPSILON) * idist,
                    (t1 - offset - SURFACE_CLIP_EPSILON) * idist,
                )
            } else {
                (0, 1.0, 0.0)
            };
            let cut = |f: f64| -> (f32, [f32; 3]) {
                let f = f.clamp(0.0, 1.0);
                let at = (f64::from(p1f) + (f64::from(p2f) - f64::from(p1f)) * f) as f32;
                let mid = std::array::from_fn(|i| {
                    (f64::from(p1[i]) + f * (f64::from(p2[i]) - f64::from(p1[i]))) as f32
                });
                (at, mid)
            };
            let (mid, mid2) = (cut(frac), cut(frac2));
            self.descend(node.children[side], (p1f, p1), mid, cx);
            (p1f, p1) = mid2;
            num = node.children[side ^ 1];
        }
    }

    /// Every leaf [`Self::visit`] enters with nothing clipped, and the
    /// fraction it enters at.
    pub fn walk(
        &self,
        start: [f32; 3],
        end: [f32; 3],
        extents: [f32; 3],
        point: bool,
    ) -> Vec<Entered> {
        let mut out = Vec::new();
        self.visit(
            start,
            end,
            extents,
            point,
            1.0,
            |_| Bounds::ALL,
            |leaf, from, _| {
                out.push(Entered { leaf, from });
                1.0
            },
        );
        out
    }
}

/// [`LeafWalk::visit`]'s fixed inputs and where its trace is.
struct Visit<S, V> {
    extents: [f32; 3],
    point: bool,
    fraction: f32,
    /// `swept` at `fraction`.
    bounds: Bounds,
    swept: S,
    visit: V,
}

/// A tree walk's node stack: on the stack up to 64 frames, which
/// covers the depth of any stock tree, and on the heap past that.
pub(crate) struct WalkStack<T: Copy + Default> {
    inline: [T; 64],
    n: usize,
    spill: Vec<T>,
}

impl<T: Copy + Default> WalkStack<T> {
    const INLINE: usize = 64;

    pub(crate) fn new(first: T) -> Self {
        let mut s = WalkStack {
            inline: [T::default(); 64],
            n: 0,
            spill: Vec::new(),
        };
        s.push(first);
        s
    }

    pub(crate) fn push(&mut self, v: T) {
        if self.n < Self::INLINE {
            self.inline[self.n] = v;
            self.n += 1;
        } else {
            self.spill.push(v);
        }
    }

    pub(crate) fn pop(&mut self) -> Option<T> {
        if let Some(v) = self.spill.pop() {
            return Some(v);
        }
        self.n = self.n.checked_sub(1)?;
        Some(self.inline[self.n])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One plane at x = 0, its front leaf 0 and its back leaf 1.
    fn split() -> LeafWalk {
        let node = TreeNode {
            normal: [1.0, 0.0, 0.0],
            dist: 0.0,
            kind: 0,
            children: [-1, -2],
        };
        LeafWalk::boxed(vec![node], vec![(0, 0), (0, 0)], vec![0, 0], vec![])
    }

    #[test]
    fn the_near_side_comes_first_and_the_far_side_starts_short_of_the_plane() {
        let w = split();
        let order = |s, e| {
            w.walk(s, e, [0.0; 3], true)
                .iter()
                .map(|e| (e.leaf, e.from))
                .collect::<Vec<_>>()
        };
        // The far side is entered 0.125 units before the plane.
        let far = (10.0 - 0.125) / 20.0;
        assert_eq!(
            order([10.0, 0.0, 0.0], [-10.0, 0.0, 0.0]),
            [(0, 0.0), (1, far)]
        );
        assert_eq!(
            order([-10.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
            [(1, 0.0), (0, far)]
        );
        // A unit clear of the plane stays on its side.
        assert_eq!(order([1.0, 0.0, 0.0], [10.0, 0.0, 0.0]), [(0, 0.0)]);
    }
}
