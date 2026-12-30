//! A tree over boxes, so a point trace tests only the static models, and of a
//! big surface only the triangles, that its segment can reach. The walk it
//! feeds still visits them in index order, so the result is the flat walk's.

use glam::{Vec3, Vec3A};

/// Boxes a leaf holds at most.
const LEAF: usize = 8;

/// A surface of this many triangles is walked flat.
const FLAT_TRIS: usize = 32;

/// A box grown for [`Segment::misses`].
#[derive(Clone, Copy, Debug)]
struct Padded {
    lo: Vec3A,
    hi: Vec3A,
}

impl Padded {
    fn new(lo: Vec3, hi: Vec3) -> Padded {
        Padded {
            lo: (lo - 0.05).into(),
            hi: (hi + 0.05).into(),
        }
    }
}

#[derive(Clone, Debug)]
struct Node {
    bounds: Padded,
    /// A leaf's run in `items`, or an inner node's right child (its left
    /// child is the next node) with `count` 0.
    first: u32,
    count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct BoxTree {
    nodes: Vec<Node>,
    items: Vec<(u32, Padded)>,
}

/// A segment up to `fraction`, with a slab test's divisions done once.
#[derive(Clone, Copy)]
pub(super) struct Segment {
    start: Vec3A,
    inverse: Vec3A,
    fraction: f32,
}

impl Segment {
    pub(super) fn new(start: Vec3, end: Vec3, fraction: f32) -> Segment {
        // Finite where the segment runs along no axis: infinity times 0 is no number.
        let inverse = |d: f32| if d == 0.0 { 1e30 } else { d.recip() };
        Segment {
            start: start.into(),
            inverse: Vec3A::from_array((end - start).to_array().map(inverse)),
            fraction,
        }
    }

    /// Whether the segment passes clear of the box `lo..hi`, which its caller grew by more than this
    /// rounds.
    #[inline]
    pub(super) fn misses(&self, lo: Vec3A, hi: Vec3A) -> bool {
        let p = (lo - self.start) * self.inverse;
        let q = (hi - self.start) * self.inverse;
        p.max(q).min_element().min(self.fraction) < p.min(q).max_element().max(0.0)
    }
}

impl BoxTree {
    /// Over a surface's triangles, each in a box that holds every point its clip can hit. None for a
    /// small surface.
    pub fn over_tris(boxes: impl ExactSizeIterator<Item = (Vec3, Vec3)>) -> Option<BoxTree> {
        (boxes.len() > FLAT_TRIS).then(|| {
            let boxes = boxes.enumerate().map(|(i, (lo, hi))| (i as u32, lo, hi));
            BoxTree::build(boxes.collect())
        })
    }

    /// Over `boxes`, each an index with its low and high corner.
    pub fn build(mut boxes: Vec<(u32, Vec3, Vec3)>) -> BoxTree {
        let mut nodes = Vec::new();
        if !boxes.is_empty() {
            Self::split(&mut nodes, &mut boxes, 0);
        }
        BoxTree {
            nodes,
            items: (boxes.iter())
                .map(|&(i, lo, hi)| (i, Padded::new(lo, hi)))
                .collect(),
        }
    }

    /// The nodes over `run`, which starts at `from` in the tree's order.
    fn split(nodes: &mut Vec<Node>, run: &mut [(u32, Vec3, Vec3)], from: usize) {
        let (lo, hi) = run.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), b| (lo.min(b.1), hi.max(b.2)),
        );
        let at = nodes.len();
        nodes.push(Node {
            bounds: Padded::new(lo, hi),
            first: from as u32,
            count: run.len() as u32,
        });
        if run.len() <= LEAF {
            return;
        }
        let e = hi - lo;
        let axis = if e.x >= e.y && e.x >= e.z {
            0
        } else if e.y >= e.z {
            1
        } else {
            2
        };
        let centre = |b: &(u32, Vec3, Vec3)| b.1[axis] + b.2[axis];
        let mid = run.len() / 2;
        run.select_nth_unstable_by(mid, |a, b| centre(a).total_cmp(&centre(b)));
        nodes[at].count = 0;
        let (left, right) = run.split_at_mut(mid);
        Self::split(nodes, left, from);
        nodes[at].first = nodes.len() as u32;
        Self::split(nodes, right, from + mid);
    }

    /// Into `out`, ascending: every index whose box the segment meets
    /// before `fraction`, and maybe some more.
    pub fn candidates(&self, start: Vec3, end: Vec3, fraction: f32, out: &mut Vec<u32>) {
        out.clear();
        if !self.nodes.is_empty() {
            self.reach(0, &Segment::new(start, end, fraction), out);
        }
        out.sort_unstable();
    }

    fn reach(&self, n: usize, seg: &Segment, out: &mut Vec<u32>) {
        let node = &self.nodes[n];
        if seg.misses(node.bounds.lo, node.bounds.hi) {
            return;
        }
        if node.count > 0 {
            let run = node.first as usize..(node.first + node.count) as usize;
            let met = self.items[run]
                .iter()
                .filter(|(_, b)| !seg.misses(b.lo, b.hi));
            out.extend(met.map(|(i, _)| i));
        } else {
            self.reach(n + 1, seg, out);
            self.reach(node.first as usize, seg, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::segment_misses_box;
    use super::*;

    #[test]
    fn the_candidates_hold_every_box_the_segment_meets_in_order() {
        let mut seed = 7u32;
        let mut r = move |span: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * span
        };
        let boxes: Vec<(u32, Vec3, Vec3)> = (0..500)
            .map(|i| {
                let lo = Vec3::new(r(4000.0), r(4000.0), r(400.0));
                (i, lo, lo + Vec3::new(r(200.0), r(200.0), r(100.0)))
            })
            .collect();
        let tree = BoxTree::build(boxes.clone());
        let mut out = Vec::new();
        for _ in 0..2000 {
            let a = Vec3::new(r(4000.0), r(4000.0), r(500.0));
            let mut b = a + Vec3::new(r(2000.0) - 1000.0, r(2000.0) - 1000.0, r(200.0) - 100.0);
            // Some along an axis.
            b.y = if r(4.0) < 1.0 { a.y } else { b.y };
            let f = r(1.0);
            tree.candidates(a, b, f, &mut out);
            assert!(out.is_sorted());
            let met = |&&(_, lo, hi): &&(u32, Vec3, Vec3)| !segment_misses_box(a, b, lo, hi, f);
            let mut want = boxes.iter().filter(met).map(|b| b.0);
            assert!(want.all(|i| out.binary_search(&i).is_ok()), "{a} {b}");
        }
    }
}
