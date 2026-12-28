//! The server's load-time k-d tree over a leaf's (or a submodel's) brush
//! list, `CMod_PartionLeafBrushes_r` (`cod2_lnxded` 0x08052d16) and its
//! split scorer 0x08052bb2 (doc "What the trace reads"). The trace walks
//! brushes in the tree's order, so ties between brushes follow it.

use anyhow::{Context, Result, bail, ensure};

pub use vcod_common::clipmap::BrushNode;
use vcod_common::treecheck::spend;

/// A brush as the tree sees it: its axial bounds and runtime contents.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushBox {
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
    pub contents: u32,
}

/// A built tree; node 0 is the root.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushTree {
    pub nodes: Vec<BrushNode>,
}

/// Retail's float `min` (0x0805523a over 0x08055388): `a` unless `b - a`
/// is negative or NaN.
fn fmin(a: f32, b: f32) -> f32 {
    if b - a >= 0.0 { a } else { b }
}

/// Retail's int `min` (0x0805525e over 0x080553d2).
fn imin(a: i32, b: i32) -> i32 {
    if b.wrapping_sub(a) < 0 { b } else { a }
}

/// One write into the list, refused past its end.
fn put(buf: &mut [u16], at: usize, b: u16) -> Result<()> {
    match buf.get_mut(at) {
        Some(slot) => *slot = b,
        None => bail!("brush tree writes past the list's end"),
    }
    Ok(())
}

/// Recursion bound against hostile input; retail has none.
const MAX_DEPTH: usize = 1024;

struct Builder<'a> {
    boxes: &'a [BrushBox],
    /// The box tests retail's scorer may still take over the map's trees.
    budget: &'a mut u64,
    nodes: Vec<BrushNode>,
}

impl Builder<'_> {
    fn bx(&self, b: u16) -> Result<&BrushBox> {
        self.boxes
            .get(b as usize)
            .with_context(|| format!("brush {b} out of range"))
    }

    /// 0x08052bb2 for each brush's min and max on `axis`, in list order: the candidate's score and
    /// the split it moves to, the middle of the gap. Retail walks the list once a candidate; over
    /// the sorted bounds one pass from each end gives them all the same counts.
    fn scores(&self, list: &[u16], axis: usize, lo: f32, hi: f32) -> Result<Vec<(f32, f32)>> {
        let mut bounds = Vec::with_capacity(2 * list.len());
        for (i, &b) in list.iter().enumerate() {
            let bx = self.bx(b)?;
            bounds.extend([(bx.mins[axis], 2 * i), (bx.maxs[axis], 2 * i + 1)]);
        }
        bounds.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        // Each bound's place among the distinct values.
        let mut values: Vec<f32> = Vec::with_capacity(bounds.len());
        let mut place = vec![0; bounds.len()];
        for (v, i) in bounds {
            if values.last() != Some(&v) {
                values.push(v);
            }
            place[i] = values.len() - 1;
        }
        // The mins at a value, and the brushes on the low side from it on with their highest max. A
        // brush flat on a candidate counts on the high side alone.
        let mut mins = vec![0i32; values.len()];
        let mut lows = vec![(0i32, -f32::MAX); values.len()];
        for b in place.as_chunks::<2>().0 {
            mins[b[0]] += 1;
            if let Some((n, max)) = lows.get_mut(b[1].max(b[0] + 1)) {
                *n += 1;
                *max = max.max(values[b[1]]);
            }
        }
        let (mut below, mut lo_max) = (-1, -f32::MAX);
        for (n, max) in &mut lows {
            below += *n;
            lo_max = max.max(lo_max);
            (*n, *max) = (below, lo_max);
        }
        let (mut above, mut hi_min) = (-1, f32::MAX);
        let mut scored = vec![(0.0, 0.0); values.len()];
        for (j, &(below, lo_max)) in lows.iter().enumerate().rev() {
            if mins[j] > 0 {
                above += mins[j];
                hi_min = values[j];
            }
            let n = imin(below, above);
            if n >= 1 {
                let gap = fmin(hi_min - lo, hi - lo_max);
                // x87: the sum and the halving stay extended, one rounding to f32.
                let mid = ((lo_max as f64 + hi_min as f64) * 0.5) as f32;
                scored[j] = (gap * n as f32, mid);
            }
        }
        Ok(place.into_iter().map(|j| scored[j]).collect())
    }

    /// One `CMod_PartionLeafBrushes_r` call over `buf[start..start + count]`.
    fn build(
        &mut self,
        buf: &mut [u16],
        start: usize,
        count: usize,
        mins: [f32; 3],
        maxs: [f32; 3],
        depth: usize,
    ) -> Result<usize> {
        ensure!(depth < MAX_DEPTH, "brush tree deeper than {MAX_DEPTH}");
        let me = self.nodes.len();
        self.nodes.push(BrushNode::Leaf {
            first: 0,
            count: 0,
            contents: 0,
        });
        let list = buf
            .get(start..start + count)
            .with_context(|| format!("brush run {start}+{count} past the list's end"))?
            .to_vec();

        // Retail's work: six candidates a brush, each scored over the whole list.
        ensure!(
            spend(self.budget, 6 * (count as u64).pow(2)),
            "{count} brushes in a list are past the work a map's brush trees may take"
        );
        let (mut best, mut best_axis, mut best_d) = (0.0f32, None, 0.0f32);
        // Two brushes a side are the fewest that score.
        let axes = if count < 4 { 0..0 } else { 0..3 };
        for axis in axes {
            for (score, mid) in self.scores(&list, axis, mins[axis], maxs[axis])? {
                if best < score {
                    (best, best_axis, best_d) = (score, Some(axis), mid);
                }
            }
        }

        let Some(axis) = best_axis else {
            let mut contents = 0;
            for &b in &list {
                contents |= self.bx(b)?.contents;
            }
            self.nodes[me] = BrushNode::Leaf {
                first: start as u32,
                count: count as u16,
                contents,
            };
            return Ok(me);
        };
        let d = best_d;
        let mut write = start;

        let mut contents = 0;
        let mut straddle = 0;
        for &b in &list {
            let bx = self.bx(b)?;
            if bx.mins[axis] < d && d < bx.maxs[axis] {
                put(buf, write + straddle, b)?;
                straddle += 1;
            }
        }
        if straddle > 0 {
            let s = self.build(buf, write, straddle, mins, maxs, depth + 1)?;
            contents = self.nodes[s].contents();
            write += straddle;
        }

        // One clearance over both sides: retail never resets it.
        let mut clearance = f32::MAX;
        let mut children = [0u16; 2];
        for (side, child) in children.iter_mut().enumerate() {
            let mut n = 0;
            for &b in &list {
                let bx = *self.bx(b)?;
                let gap = if side == 0 {
                    (d <= bx.mins[axis]).then(|| bx.mins[axis] - d)
                } else {
                    (bx.maxs[axis] <= d).then(|| d - bx.maxs[axis])
                };
                if let Some(gap) = gap {
                    clearance = fmin(clearance, gap);
                    put(buf, write + n, b)?;
                    n += 1;
                }
            }
            let (mut cmins, mut cmaxs) = (mins, maxs);
            if side == 0 {
                cmins[axis] = d + clearance;
            } else {
                cmaxs[axis] = d - clearance;
            }
            let c = self.build(buf, write, n, cmins, cmaxs, depth + 1)?;
            let off = c - me;
            ensure!(
                off <= u16::MAX as usize,
                "brush tree child offset {off} exceeded"
            );
            *child = off as u16;
            contents |= self.nodes[c].contents();
            write += n;
        }
        self.nodes[me] = BrushNode::Split {
            axis: axis as u8,
            dist: d,
            clearance,
            straddlers: straddle > 0,
            children,
            contents,
        };
        Ok(me)
    }
}

/// Rewrites the run in place into the order the leaves clip (0x080531d8); the root's bounds are the
/// union, unwidened. A brush on a split from both sides is listed twice, which writes past the run
/// on retail: an error here without room. An empty `budget` of box tests is an error.
pub fn partition_brushes(
    boxes: &[BrushBox],
    buf: &mut [u16],
    start: usize,
    count: usize,
    budget: &mut u64,
) -> Result<BrushTree> {
    ensure!(
        count <= i16::MAX as usize,
        "leaf brush count {count} exceeded"
    );
    let run = buf
        .get(start..start + count)
        .with_context(|| format!("brush run {start}+{count} past the list's end"))?;
    let (mut mins, mut maxs) = ([f32::MAX; 3], [-f32::MAX; 3]);
    for &b in run {
        let bx = boxes
            .get(b as usize)
            .with_context(|| format!("brush {b} out of range"))?;
        for k in 0..3 {
            if bx.mins[k] < mins[k] {
                mins[k] = bx.mins[k];
            }
            if maxs[k] < bx.maxs[k] {
                maxs[k] = bx.maxs[k];
            }
        }
    }
    let mut b = Builder {
        boxes,
        budget,
        nodes: Vec::new(),
    };
    b.build(buf, start, count, mins, maxs, 0)?;
    Ok(BrushTree { nodes: b.nodes })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`partition_brushes`] without a budget.
    fn partition(
        boxes: &[BrushBox],
        buf: &mut [u16],
        start: usize,
        count: usize,
    ) -> Result<BrushTree> {
        partition_brushes(boxes, buf, start, count, &mut u64::MAX.clone())
    }

    fn bx(x: [f32; 2], y: [f32; 2], contents: u32) -> BrushBox {
        BrushBox {
            mins: [x[0], y[0], 0.0],
            maxs: [x[1], y[1], 1.0],
            contents,
        }
    }

    #[test]
    fn equal_scores_keep_the_first_candidate() {
        let boxes = [
            bx([0.0, 1.0], [0.0, 1.0], 1),
            bx([2.0, 3.0], [0.0, 1.0], 2),
            bx([0.0, 1.0], [2.0, 3.0], 4),
            bx([2.0, 3.0], [2.0, 3.0], 8),
        ];
        let mut buf = vec![0, 1, 2, 3];
        let t = partition(&boxes, &mut buf, 0, 4).unwrap();
        let BrushNode::Split {
            axis,
            dist,
            straddlers,
            children,
            contents,
            ..
        } = t.nodes[0]
        else {
            panic!("root is a leaf: {:?}", t.nodes);
        };
        assert_eq!((axis, dist, straddlers, contents), (0, 1.5, false, 15));
        // High side (x >= 1.5) first, then the low side, each in list order.
        assert_eq!(buf, [1, 3, 0, 2]);
        assert_eq!(children, [1, 2]);
        assert_eq!(
            t.nodes[1],
            BrushNode::Leaf {
                first: 0,
                count: 2,
                contents: 10
            }
        );
        assert_eq!(
            t.nodes[2],
            BrushNode::Leaf {
                first: 2,
                count: 2,
                contents: 5
            }
        );
    }

    #[test]
    fn a_wider_gap_wins_the_axis() {
        let boxes = [
            bx([0.0, 1.0], [0.0, 1.0], 1),
            bx([2.0, 3.0], [0.0, 1.0], 1),
            bx([0.0, 1.0], [4.0, 5.0], 1),
            bx([2.0, 3.0], [4.0, 5.0], 1),
        ];
        let mut buf = vec![0, 1, 2, 3];
        let t = partition(&boxes, &mut buf, 0, 4).unwrap();
        let BrushNode::Split { axis, dist, .. } = t.nodes[0] else {
            panic!()
        };
        assert_eq!((axis, dist), (1, 2.5));
        assert_eq!(buf, [2, 3, 0, 1]);
    }

    #[test]
    fn straddlers_come_first() {
        let boxes = [
            bx([0.0, 1.0], [0.0, 1.0], 1),
            bx([2.0, 3.0], [0.0, 1.0], 2),
            bx([0.0, 1.0], [2.0, 3.0], 4),
            bx([2.0, 3.0], [2.0, 3.0], 8),
            bx([0.0, 3.0], [0.0, 1.0], 16),
        ];
        let mut buf = vec![0, 1, 2, 3, 4];
        let t = partition(&boxes, &mut buf, 0, 5).unwrap();
        assert_eq!(buf, [4, 1, 3, 0, 2]);
        let BrushNode::Split {
            axis,
            straddlers,
            children,
            clearance,
            contents,
            ..
        } = t.nodes[0]
        else {
            panic!()
        };
        assert_eq!((axis, straddlers, clearance, contents), (0, true, 0.5, 31));
        assert_eq!(
            t.nodes[1],
            BrushNode::Leaf {
                first: 0,
                count: 1,
                contents: 16
            }
        );
        assert_eq!(children, [2, 3]);
    }

    /// Counts start at -1: a split needs two brushes a side.
    #[test]
    fn under_two_brushes_a_side_stay_a_leaf() {
        for (what, xs) in [
            ("three apart", &[[4.0, 5.0], [0.0, 1.0], [2.0, 3.0]][..]),
            ("one low", &[[2.0, 5.0], [0.0, 1.0], [2.5, 5.0], [3.0, 5.0]]),
            // At 1.0 the flat one counts on the high side alone.
            (
                "one flat",
                &[[1.0, 4.0], [0.0, 1.0], [1.0, 1.0], [1.0, 3.0]],
            ),
        ] {
            let boxes: Vec<_> = xs.iter().map(|&x| bx(x, [0.0, 1.0], 1)).collect();
            let list: Vec<u16> = (0..xs.len() as u16).rev().collect();
            let mut buf = list.clone();
            let t = partition(&boxes, &mut buf, 0, xs.len()).unwrap();
            assert_eq!((t.nodes.len(), buf), (1, list), "{what}");
        }
    }

    /// 20,000 brushes cost 2.4 G box tests at the root alone.
    #[test]
    fn a_list_past_the_budget_is_refused_unscored() {
        let boxes = [bx([0.0, 1.0], [0.0, 1.0], 1), bx([2.0, 3.0], [0.0, 1.0], 1)];
        let mut long: Vec<u16> = (0..20_000).map(|i| i % 2).collect();
        let mut left = 2_000_000_000;
        let e = partition_brushes(&boxes, &mut long, 0, 20_000, &mut left).unwrap_err();
        assert!(e.to_string().contains("20000 brushes"), "{e}");
        let mut past = vec![0; 32_768];
        let e = partition(&boxes, &mut past, 0, 32_768).unwrap_err();
        assert!(e.to_string().contains("count 32768 exceeded"), "{e}");

        // The nodes share it: the root's 96 tests leave the halves none.
        let spent = |mut left: u64| {
            let mut four = vec![0, 1, 0, 1];
            partition_brushes(&boxes, &mut four, 0, 4, &mut left).map(|_| left)
        };
        assert!(spent(96).is_err());
        assert_eq!(spent(96 + 24 + 24).unwrap(), 0);
    }

    #[test]
    fn bad_input_errors() {
        let boxes = [bx([0.0, 1.0], [0.0, 1.0], 1)];
        assert!(partition(&boxes, &mut [0, 5], 0, 2).is_err());
        assert!(partition(&boxes, &mut [0], 0, 2).is_err());
    }

    #[test]
    fn a_doubly_listed_brush_needs_room() {
        let boxes = [
            bx([0.0, 1.0], [0.0, 1.0], 1),
            bx([0.0, 1.0], [0.0, 1.0], 1),
            bx([1.0, 1.0], [0.0, 1.0], 1),
            bx([1.0, 2.0], [0.0, 1.0], 1),
            bx([1.0, 3.0], [0.0, 1.0], 1),
        ];
        let mut exact = vec![0, 1, 2, 3, 4];
        assert!(partition(&boxes, &mut exact, 0, 5).is_err());
        let mut room = vec![0, 1, 2, 3, 4, 9];
        let t = partition(&boxes, &mut room, 0, 5).unwrap();
        assert_eq!(room, [2, 3, 4, 0, 1, 2]);
        let BrushNode::Split { dist, children, .. } = t.nodes[0] else {
            panic!()
        };
        assert_eq!((dist, children), (1.0, [1, 2]));
    }
}
