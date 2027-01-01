//! Load-time proof that a map's node arrays are trees, run once by the loaders so the hot walkers
//! can follow child links with no visited set and no step bound: a file with a cycle, a shared
//! child or a deep chain is refused. Beside them, the limit on how often records may name one run
//! of data, which every loader copies or walks once per record.

use anyhow::{Result, ensure};

/// The deepest node a tree may hold. Stock trees stay far shallower; a
/// deeper one is hostile, and the recursive kernels would overflow on it.
pub const MAX_DEPTH: usize = 256;

/// How many times over a lump's records may list another lump. In every
/// stock and third-party map of the three engines the runs held to it tile
/// their lump: once.
pub const RUN_FOLD: u64 = 4;

/// [`RUN_FOLD`] for runs that nest, a tree node's holding its children's:
/// at most 5.5 over the same maps.
pub const NESTED_RUN_FOLD: u64 = 64;

/// The highest area a leaf may name (12 is the most a stock or third-party
/// map has): `AreaPortals` counts every pair.
pub const MAX_LEAF_AREA: i32 = 255;

/// The most collision triangles a map's terrain parts may list, each kept
/// with its edge records: 80,008 on the largest map of the three engines.
pub const MAX_TERRAIN_TRIS: u64 = 1 << 20;

/// The most indices a CoD1 or CoD2 map's surfaces may list, each triangle of them kept several
/// times: 966,138 on the largest map. CoD4's maps bake their static models and have their own.
pub const MAX_DRAWN_INDICES: u64 = 8 << 20;

/// Refuses surfaces that list more than [`MAX_DRAWN_INDICES`].
pub fn check_drawn_indices(counts: impl Iterator<Item = u64>) -> Result<()> {
    let n: u64 = counts.sum();
    ensure!(n <= MAX_DRAWN_INDICES, "{n} indices drawn");
    Ok(())
}

/// Refuses records whose runs, `counts` long, add up to more than `fold`
/// times the `len` entries they list.
pub fn check_runs(
    what: &str,
    counts: impl IntoIterator<Item = u64>,
    len: usize,
    fold: u64,
) -> Result<()> {
    let total = counts.into_iter().fold(0, u64::saturating_add);
    ensure!(
        total <= fold.saturating_mul(len as u64),
        "{what} overlap: {total} listed of {len}, past {fold} times over"
    );
    Ok(())
}

/// Takes `n` from the work a load may still do; false, leaving it empty,
/// when it holds less.
pub fn spend(budget: &mut u64, n: u64) -> bool {
    let left = budget.checked_sub(n);
    *budget = left.unwrap_or(0);
    left.is_some()
}

/// Refuses a leaf area outside `-1..=`[`MAX_LEAF_AREA`].
pub fn check_area(leaf: usize, area: i32) -> Result<()> {
    ensure!(
        (-1..=MAX_LEAF_AREA).contains(&area),
        "leaf {leaf}: area {area} past {MAX_LEAF_AREA}"
    );
    Ok(())
}

/// Refuses root runs `(first, count)` over a [`check_forest`]ed array whose
/// walks enter more than [`RUN_FOLD`] times its `nodes`. Each run lies in
/// the array.
pub fn check_forest_walks<I>(
    what: &str,
    nodes: usize,
    children: impl Fn(usize) -> I,
    runs: impl IntoIterator<Item = (usize, usize)>,
) -> Result<()>
where
    I: IntoIterator<Item = i64>,
{
    // `upto[n]`: the nodes under the roots before `n`, each root's subtree.
    let mut size = vec![1u64; nodes];
    for n in (0..nodes).rev() {
        for c in children(n) {
            size[n] += size[c as usize];
        }
    }
    let mut upto = vec![0u64; nodes + 1];
    for n in 0..nodes {
        upto[n + 1] = upto[n] + size[n];
    }
    let walked = runs
        .into_iter()
        .map(|(first, count)| upto[first + count] - upto[first]);
    check_runs(what, walked, nodes, RUN_FOLD)
}

/// A BSP tree from node 0 whose `children(n)` are node indices, or
/// `-1 - leaf` for a leaf below `leafs`. Every node the walk reaches is
/// entered once and lies under [`MAX_DEPTH`]; unreached nodes are not read.
pub fn check_bsp(nodes: usize, leafs: usize, children: impl Fn(usize) -> [i32; 2]) -> Result<()> {
    if nodes == 0 {
        return Ok(());
    }
    let mut seen = vec![false; nodes];
    seen[0] = true;
    let mut stack = vec![(0usize, 0usize)];
    while let Some((n, depth)) = stack.pop() {
        ensure!(depth < MAX_DEPTH, "node {n} lies {depth} deep");
        for c in children(n) {
            if c < 0 {
                let leaf = -(i64::from(c) + 1);
                ensure!(
                    (leaf as u64) < leafs as u64,
                    "node {n}: leaf {leaf} of {leafs}"
                );
                continue;
            }
            let c = c as usize;
            ensure!(c < nodes, "node {n}: child {c} of {nodes}");
            ensure!(!seen[c], "node {c} is reached twice");
            seen[c] = true;
            stack.push((c, depth + 1));
        }
    }
    Ok(())
}

/// A forest of `nodes` whose `children(n)` lie past `n`: each child is in
/// the array, has one parent, and lies under [`MAX_DEPTH`]. One pass in
/// index order, since a parent always comes before its children.
pub fn check_forest<I>(nodes: usize, children: impl Fn(usize) -> I) -> Result<()>
where
    I: IntoIterator<Item = i64>,
{
    let mut depth = vec![0usize; nodes];
    let mut has_parent = vec![false; nodes];
    for n in 0..nodes {
        for c in children(n) {
            ensure!(
                c > n as i64 && c < nodes as i64,
                "node {n}: child {c} of {nodes} is not past it"
            );
            let c = c as usize;
            ensure!(!has_parent[c], "node {c} has two parents");
            has_parent[c] = true;
            depth[c] = depth[n] + 1;
            ensure!(depth[c] < MAX_DEPTH, "node {c} lies {} deep", depth[c]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_past_their_fold_are_refused() {
        assert!(check_runs("runs", [10, 10, 20], 10, RUN_FOLD).is_ok());
        assert!(check_runs("runs", [10, 10, 21], 10, RUN_FOLD).is_err());
        assert!(check_runs("runs", [u64::MAX, u64::MAX], 10, RUN_FOLD).is_err());
    }

    /// The walk counts what lies under the root, not the root alone.
    #[test]
    fn walks_over_one_shared_tree_are_refused() {
        let children = |n: usize| if n == 0 { 1..100 } else { 0..0 };
        let walks = |k| check_forest_walks("walks", 100, children, vec![(0, 1); k]);
        assert!(walks(4).is_ok());
        assert!(walks(5).is_err());
    }

    fn bsp(children: &[[i32; 2]], leafs: usize) -> Result<()> {
        check_bsp(children.len(), leafs, |n| children[n])
    }

    #[test]
    fn bsp_tree_passes() {
        assert!(bsp(&[[1, 2], [-1, -2], [-3, -1]], 3).is_ok());
    }

    #[test]
    fn bsp_cycle_shared_and_range_fail() {
        assert!(bsp(&[[0, -1]], 1).is_err());
        assert!(bsp(&[[1, 2], [2, -1], [-1, -1]], 1).is_err());
        assert!(bsp(&[[1, -1]], 1).is_err());
        assert!(bsp(&[[-1, -2]], 1).is_err());
    }

    #[test]
    fn bsp_chain_past_max_depth_fails() {
        let chain = |n: usize| -> Vec<[i32; 2]> {
            (0..n)
                .map(|i| [if i + 1 < n { i as i32 + 1 } else { -1 }, -1])
                .collect()
        };
        assert!(bsp(&chain(MAX_DEPTH), 1).is_ok());
        assert!(bsp(&chain(MAX_DEPTH + 1), 1).is_err());
    }

    fn forest(runs: &[(i64, i64)]) -> Result<()> {
        check_forest(runs.len(), |n| {
            let (first, count) = runs[n];
            first..first + count
        })
    }

    #[test]
    fn forest_passes_and_shared_or_backward_fails() {
        assert!(forest(&[(1, 2), (3, 1), (0, 0), (0, 0)]).is_ok());
        // node i lists i + 1 and i + 2: the Fibonacci DAG
        assert!(forest(&[(1, 2), (2, 2), (3, 1), (0, 0)]).is_err());
        assert!(forest(&[(0, 1)]).is_err());
        assert!(forest(&[(1, 5), (0, 0)]).is_err());
        assert!(forest(&[(-1, 1)]).is_err());
    }

    #[test]
    fn forest_chain_past_max_depth_fails() {
        let chain = |n: usize| -> Vec<(i64, i64)> {
            (0..n as i64)
                .map(|i| if i + 1 < n as i64 { (i + 1, 1) } else { (0, 0) })
                .collect()
        };
        assert!(forest(&chain(MAX_DEPTH)).is_ok());
        assert!(forest(&chain(MAX_DEPTH + 1)).is_err());
    }
}
