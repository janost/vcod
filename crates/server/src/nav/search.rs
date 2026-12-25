//! A* over the graph, sliced into budgets, and its route noise.

use super::*;

/// A bot's own route noise ([`Search::noisy`]): each [`NOISE_CELL`]-wide
/// square of the map costs it up to this fraction more or less, so a
/// team's plans split over ways of near the same length. Drawn per square,
/// not per edge: a path's many short edges would average a per-edge draw out.
pub const ROUTE_NOISE: f32 = 0.25;

pub const NOISE_CELL: f32 = 384.0;

/// What [`ROUTE_NOISE`] makes of an edge's length under the noise `seed`:
/// a factor drawn by the square its middle lies in.
fn route_noise(seed: u64, a: Vec3, b: Vec3) -> f32 {
    let mid = (a + b) * (0.5 / NOISE_CELL);
    let cell =
        (u64::from(mid.x.floor() as i32 as u32) << 32) | u64::from(mid.y.floor() as i32 as u32);
    let mut z = (seed ^ cell).wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    let u = (z >> 40) as f32 / (1u64 << 24) as f32;
    1.0 + ROUTE_NOISE * (2.0 * u - 1.0)
}

/// What a jump edge down more than a jump costs a plan over its length: the
/// bot comes to rest on its foot first ([`Follower`]'s `rest_top`), one body
/// at a time, about a second at the graph's 190 units/s.
const JUMP_DOWN_COST: f32 = 200.0;

/// Where a [`Search`] stands after a call to [`Search::run`].
#[derive(Debug, PartialEq)]
pub enum Plan {
    /// The node list from `from` to `to` inclusive.
    Found(Vec<u32>),
    /// No way.
    Failed,
    /// The budget ran out first; call again.
    Pending,
}

/// Edges a plan pays more on ([`Search::crowded`]).
#[derive(Clone, Default)]
pub struct Crowd {
    /// Each edge `(low, high)` with how many run along it, sorted.
    edges: Arc<[((u32, u32), u32)]>,
    /// Those of them the bot runs along itself, sorted: one of each count.
    own: Vec<(u32, u32)>,
}

impl Crowd {
    pub fn new(edges: Arc<[((u32, u32), u32)]>, own: Vec<(u32, u32)>) -> Crowd {
        Crowd { edges, own }
    }

    /// Whether another runs along the edge `e`, `(low, high)`.
    pub(crate) fn holds(&self, e: (u32, u32)) -> bool {
        (self.edges.binary_search_by_key(&e, |x| x.0))
            .is_ok_and(|i| self.edges[i].1 > u32::from(self.own.binary_search(&e).is_ok()))
    }
}

/// Of edges `(low, high)`, sorted, no two alike.
impl From<&[(u32, u32)]> for Crowd {
    fn from(edges: &[(u32, u32)]) -> Crowd {
        Crowd::new(edges.iter().map(|&e| (e, 1)).collect(), Vec::new())
    }
}

/// An A* under way, over the directed edges at their lengths and the costs
/// on top of them, with a Euclidean heuristic. [`Search::run`] expands at
/// most its budget per call, so a long plan spreads over ticks rather than
/// stalling one.
#[derive(Clone)]
pub struct Search {
    pub(super) from: u32,
    pub(super) to: u32,
    pub(super) avoid: Vec<(u32, u32)>,
    pub(super) crowd: Crowd,
    pub(super) crowd_cost: f32,
    pub(super) noise: u64,
    pub(super) blocked: Arc<[u32]>,
    /// Nodes another body stands over ([`Follower::bodies_in_way`]):
    /// passed through only by the plan after this one fails.
    pub(super) shun: Arc<[u32]>,
    pub(super) jump_cost: f32,
    /// The lowest fall that kills the bot now ([`fall_that_kills`]): a drop
    /// as deep costs [`DEATH_COST`].
    pub(super) fall_kills: f32,
    /// Risky drops stay in with edges avoided: the last plan, round the
    /// dead edges only ([`Search::risking`]).
    risks: bool,
    cost: Vec<f32>,
    came: Vec<u32>,
    /// Expanded nodes, never opened again, so a search expands each node
    /// once at most. Under [`ROUTE_NOISE`] an edge costs down to 0.75 of
    /// the straight line the heuristic reads; reopened, mp_brecourt's plans
    /// across the map spent 40 000 expansions on 1 100 nodes and failed.
    closed: Vec<bool>,
    open: BinaryHeap<Open>,
}

impl Search {
    pub fn new(g: &NavGraph, from: u32, to: u32, avoid: Vec<(u32, u32)>) -> Search {
        let n = g.nodes.len();
        let mut s = Search {
            from,
            to,
            avoid,
            crowd: Crowd::default(),
            crowd_cost: CROWD_COST,
            noise: 0,
            blocked: Arc::default(),
            shun: Arc::default(),
            jump_cost: 0.0,
            fall_kills: f32::INFINITY,
            risks: false,
            cost: vec![f32::INFINITY; n],
            came: vec![u32::MAX; n],
            closed: vec![false; n],
            open: BinaryHeap::new(),
        };
        if (from as usize) < n && (to as usize) < n {
            s.cost[from as usize] = 0.0;
            s.open.push(Open {
                f: g.nodes[from as usize].distance(g.nodes[to as usize]),
                node: from,
            });
        }
        s
    }

    /// The search with `crowd`'s edges costing `cost` times more
    /// ([`CROWD_COST`], [`FLANK_COST`]).
    pub fn crowded(mut self, crowd: Crowd, cost: f32) -> Search {
        self.crowd = crowd;
        self.crowd_cost = cost;
        self
    }

    /// The search with every edge's length under the bot's own
    /// [`ROUTE_NOISE`] drawn from `seed`; 0 leaves the lengths alone. The
    /// heuristic stays the straight line, so a noisy plan is near its
    /// cheapest, not always it.
    pub fn noisy(mut self, seed: u64) -> Search {
        self.noise = seed;
        self
    }

    /// How many nodes the search has reached: all its start reaches, once
    /// it has failed.
    pub(super) fn reached(&self) -> usize {
        self.cost.iter().filter(|c| c.is_finite()).count()
    }

    /// The nodes [`Self::reached`] counts, sorted.
    pub(super) fn reached_nodes(&self) -> Vec<u32> {
        (self.cost.iter().enumerate())
            .filter(|(_, c)| c.is_finite())
            .map(|(n, _)| n as u32)
            .collect()
    }

    /// The search with every jump edge `cost` longer than it is.
    pub fn jumps_costing(mut self, cost: f32) -> Search {
        self.jump_cost = cost;
        self
    }

    /// The search for a bot that a fall of `height` kills.
    pub fn falls_killing(mut self, height: f32) -> Search {
        self.fall_kills = height;
        self
    }

    /// The search through none of `blocked`'s nodes (sorted) but its
    /// destination.
    pub fn blocking(mut self, blocked: Arc<[u32]>) -> Search {
        self.blocked = blocked;
        self
    }

    /// The search through none of `shun` (sorted) but its destination.
    pub fn shunning(mut self, shun: Arc<[u32]>) -> Search {
        self.shun = shun;
        self
    }

    /// The search down risky drops (at [`RISK_COST`]) even with edges
    /// avoided.
    pub fn risking(mut self) -> Search {
        self.risks = true;
        self
    }

    /// Expands nodes until the path is found or ruled out, each one taken
    /// from `budget`; [`Plan::Pending`] once `budget` is 0.
    pub fn run(&mut self, g: &NavGraph, budget: &mut u32) -> Plan {
        let goal = g.nodes.get(self.to as usize).copied().unwrap_or(Vec3::ZERO);
        let h = |i: u32| g.nodes[i as usize].distance(goal);
        while let Some(&Open { f, node }) = self.open.peek() {
            if node == self.to {
                let mut out = vec![node];
                let mut at = node;
                while at != self.from {
                    at = self.came[at as usize];
                    out.push(at);
                }
                out.reverse();
                return Plan::Found(out);
            }
            // A stale heap entry: the node was reached cheaper since.
            if f > self.cost[node as usize] + h(node) + 1e-3 {
                self.open.pop();
                continue;
            }
            if *budget == 0 {
                return Plan::Pending;
            }
            self.open.pop();
            *budget -= 1;
            self.closed[node as usize] = true;
            let here = g.nodes[node as usize];
            for &Edge {
                to: next,
                risky,
                jump,
                ..
            } in &g.edges[node as usize]
            {
                if self.closed[next as usize]
                    || self.avoid.contains(&(node, next))
                    || (next != self.to
                        && (self.blocked.binary_search(&next).is_ok()
                            || self.shun.binary_search(&next).is_ok()))
                {
                    continue;
                }
                let kills = g.fall(node, next) >= self.fall_kills;
                let risk = if risky || kills {
                    // Round a stuck edge, never down a risky drop: with the
                    // ladder off mp_ship's crow's nest avoided after a
                    // meeting at its head, plans took the drop down its
                    // hatch, and a bot fell past the rungs to its death
                    // (seed 969). The plan
                    // through the stuck edge comes next, and round only the
                    // dead ones it may take the drop: mp_ship's deck pocket
                    // at (3560, -60, 352) has one plain way out, and with
                    // it dead the bots stood there 10 s a time.
                    if !self.risks && (!self.avoid.is_empty() || !self.shun.is_empty()) {
                        continue;
                    }
                    if kills { DEATH_COST } else { RISK_COST }
                } else {
                    0.0
                };
                let there = g.nodes[next as usize];
                let mut len = here.distance(there);
                if self.noise != 0 {
                    len *= route_noise(self.noise, here, there);
                }
                if self.crowd.holds((node.min(next), node.max(next))) {
                    len *= 1.0 + self.crowd_cost;
                }
                if self.jump_cost > 0.0 && jump {
                    len += self.jump_cost;
                }
                if jump && there.z < here.z - vcod_common::pmove::JUMP_HEIGHT {
                    len += JUMP_DOWN_COST;
                }
                let c = self.cost[node as usize] + len + risk;
                if c < self.cost[next as usize] {
                    self.cost[next as usize] = c;
                    self.came[next as usize] = node;
                    self.open.push(Open {
                        f: c + h(next),
                        node: next,
                    });
                }
            }
        }
        Plan::Failed
    }
}

impl NavGraph {
    /// A destination away from `threat`: of a handful of random nodes in
    /// [`Self::roam_pool`] of node `start`, which stands at `from`, the one
    /// farthest from the threat among those nearer the bot than the threat
    /// (a way there that runs past the threat is no escape), else the
    /// farthest of all.
    pub(super) fn flee_from(
        &self,
        start: u32,
        from: Vec3,
        threat: Vec3,
        rand: &mut dyn FnMut() -> i32,
    ) -> Option<u32> {
        let pool = self.roam_pool(start)?;
        let mut best: Option<(bool, f32, u32)> = None;
        for _ in 0..12 {
            let n = pool[rand() as usize % pool.len()];
            let p = self.nodes[n as usize];
            let key = (p.distance(from) < p.distance(threat), p.distance(threat));
            if best.is_none_or(|(s, d, _)| key > (s, d)) {
                best = Some((key.0, key.1, n));
            }
        }
        best.map(|(_, _, n)| n)
    }
}

/// What a mantle costs a run from a frag over its length: about two seconds
/// at the graph's 190 units/s. A body off the edge's foot slides along the
/// wall before pmove offers the climb (traps.md, Bots).
const RUN_MANTLE_COST: f32 = 400.0;

impl NavGraph {
    /// The way to run from a live frag, node `start` first: the cheapest one
    /// to a node that is `out` of its reach, past the frag where that is the
    /// way out. Up no ladder, over no leap (the body rests at its foot
    /// first) or crouched jump, down no risky drop, and by no edge `shut`
    /// (with the node it leaves). Adds the nodes it opens to `opened`.
    pub(super) fn way_out(
        &self,
        start: u32,
        out: &dyn Fn(Vec3) -> bool,
        shut: &dyn Fn(u32, &Edge) -> bool,
        opened: &mut u32,
    ) -> Option<Vec<u32>> {
        use vcod_common::pmove::JUMP_HEIGHT;
        // What the way to each node costs, and the node before it.
        let mut came = std::collections::HashMap::from([(start, (0.0f32, start))]);
        let mut open = BinaryHeap::from([Open {
            f: 0.0,
            node: start,
        }]);
        while let Some(Open { f, node }) = open.pop() {
            if f > came[&node].0 {
                continue;
            }
            *opened += 1;
            let here = *self.nodes.get(node as usize)?;
            if out(here) {
                let mut path = vec![node];
                let mut at = node;
                while at != start {
                    at = came[&at].1;
                    path.push(at);
                }
                path.reverse();
                return Some(path);
            }
            for e in &self.edges[node as usize] {
                let there = self.nodes[e.to as usize];
                let ladder = !e.jump && !e.mantle && there.z > here.z + JUMP_HEIGHT;
                if ladder || e.leap || e.crouched || e.risky || shut(node, e) {
                    continue;
                }
                let mut cost = f + here.distance(there);
                if e.jump && there.z < here.z - JUMP_HEIGHT {
                    cost += JUMP_DOWN_COST;
                }
                if e.mantle {
                    cost += RUN_MANTLE_COST;
                }
                if came.get(&e.to).is_none_or(|was| cost < was.0) {
                    came.insert(e.to, (cost, node));
                    open.push(Open {
                        f: cost,
                        node: e.to,
                    });
                }
            }
        }
        None
    }
}

impl NavGraph {
    /// The node nearest node `n` (by [`Self::nearest`]'s score) within
    /// [`CLEAR_STEPS`] grid steps across that is in none of `blocked`
    /// (sorted) and passes `ok`, else within [`CLEAR_STEPS_FAR`].
    pub fn clear_near(&self, n: u32, blocked: &[u32], ok: impl Fn(u32) -> bool) -> Option<u32> {
        self.clear_within(n, blocked, &ok, CLEAR_STEPS)
            .or_else(|| self.clear_within(n, blocked, &ok, CLEAR_STEPS_FAR))
    }

    fn clear_within(
        &self,
        n: u32,
        blocked: &[u32],
        ok: &impl Fn(u32) -> bool,
        steps: i32,
    ) -> Option<u32> {
        let at = self.nodes[n as usize];
        let (cx, cy) = self.column(at);
        let mut best: Option<(f32, u32)> = None;
        for dy in -steps..=steps {
            for dx in -steps..=steps {
                let Some(col) = self.columns.get(&(cx + dx, cy + dy)) else {
                    continue;
                };
                for &m in col {
                    let d = self.nodes[m as usize] - at;
                    let score = d.truncate().length() + 4.0 * d.z.abs();
                    if best.is_none_or(|(s, b)| score < s || (score == s && m < b))
                        && blocked.binary_search(&m).is_err()
                        && ok(m)
                    {
                        best = Some((score, m));
                    }
                }
            }
        }
        best.map(|(_, m)| m)
    }

    /// The node a point goal at `p` is walked to: [`Self::nearest`],
    /// unless that is one of [`Self::perches`] and a node off them stands
    /// within [`RETARGET`] of `p`, the nearest such then. A chase or a
    /// pickup on mp_ship's crow's nest rails otherwise ends at a run on a
    /// rail two units from its edge, as roams did.
    pub fn goal_node(&self, p: [f32; 3]) -> Option<u32> {
        let n = self.nearest(p)?;
        if !self.perches.contains(&n) {
            return Some(n);
        }
        let p = Vec3::from(p);
        let (cx, cy) = self.column(p);
        let mut best: Option<(f32, u32)> = None;
        for dy in -2..=2 {
            for dx in -2..=2 {
                let Some(col) = self.columns.get(&(cx + dx, cy + dy)) else {
                    continue;
                };
                for &m in col {
                    if self.perches.contains(&m) || self.edges[m as usize].is_empty() {
                        continue;
                    }
                    let d = self.nodes[m as usize] - p;
                    if d.length() > RETARGET {
                        continue;
                    }
                    let score = d.truncate().length() + 4.0 * d.z.abs();
                    if best.is_none_or(|(s, b)| score < s || (score == s && m < b)) {
                        best = Some((score, m));
                    }
                }
            }
        }
        Some(best.map_or(n, |(_, m)| m))
    }

    /// A* from `from` to `to` over the directed edges, at [`Search`]'s costs
    /// with a Euclidean heuristic. The node list runs from `from` to `to`
    /// inclusive; `None` when `to` is unreachable or the search runs past its
    /// budget.
    pub fn path(&self, from: u32, to: u32) -> Option<Vec<u32>> {
        self.path_avoiding(from, to, &[])
    }

    /// [`Self::path`] without the directed edges in `avoid`.
    pub fn path_avoiding(&self, from: u32, to: u32, avoid: &[(u32, u32)]) -> Option<Vec<u32>> {
        if !self.reaches(from, to) {
            return None;
        }
        match Search::new(self, from, to, avoid.to_vec()).run(self, &mut { u32::MAX }) {
            Plan::Found(p) => Some(p),
            _ => None,
        }
    }

    /// [`Self::path`], or when `to` is out of reach, the path to the
    /// reachable node nearest it: a goal the graph does not reach (an
    /// objective down a bunker's stairs, on a pitch too coarse for them)
    /// is still closed in on along the graph, not wandered at.
    pub fn path_toward(&self, from: u32, to: u32) -> Option<Vec<u32>> {
        if from as usize >= self.nodes.len() || to as usize >= self.nodes.len() {
            return None;
        }
        self.path(from, self.nearest_reached(from, to)?)
    }

    /// A roam destination: of a handful of random nodes in
    /// [`Self::roam_pool`] of node `start`, which stands at `from`, the
    /// first at least [`ROAM_MIN`] away, else the farthest; never one of
    /// [`Self::perches`], nor, from a start in [`Self::safe`], one outside
    /// it. With `pulls`, all 8 are drawn and the one the pulls score
    /// highest is taken ([`roam_score`]), the first drawn on a tie; with
    /// every score 0, the same rule over those draws.
    pub(super) fn roam_from(
        &self,
        start: u32,
        from: Vec3,
        rand: &mut dyn FnMut() -> i32,
        pulls: &[Pull],
    ) -> Option<u32> {
        let pool = self.roam_pool(start)?;
        let mut picks = Vec::new();
        for _ in 0..8 {
            let n = pool[rand() as usize % pool.len()];
            if self.perches.contains(&n) || (self.safe[start as usize] && !self.safe[n as usize]) {
                continue;
            }
            let d = self.nodes[n as usize].distance(from);
            if d >= ROAM_MIN && pulls.is_empty() {
                return Some(n);
            }
            picks.push((n, d));
        }
        let scored = picks
            .iter()
            .map(|&(n, d)| (n, roam_score(self.nodes[n as usize], d, pulls)))
            .fold(None, |best: Option<(u32, f32)>, p| match best {
                Some(b) if p.1 <= b.1 => Some(b),
                _ => Some(p),
            });
        if let Some((n, score)) = scored
            && score > 0.0
        {
            return Some(n);
        }
        let mut best: Option<(f32, u32)> = None;
        for (n, d) in picks {
            if d >= ROAM_MIN {
                return Some(n);
            }
            if best.is_none_or(|(b, _)| d > b) {
                best = Some((d, n));
            }
        }
        best.map(|(_, n)| n)
    }
}

/// A spot a roam is drawn toward ([`NavGraph::roam_from`]), and how hard:
/// a node within [`PULL_RANGE`] of it scores `weight`, falling to 0 at the
/// range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pull {
    pub at: Vec3,
    pub weight: f32,
}

/// How far a [`Pull`] reaches, units. At 1200 a side's roamers gathered on
/// one fight and changed goal together, and the covers' cost grew with them.
pub const PULL_RANGE: f32 = 400.0;

/// What `pulls` make of a roam pick at `at`, `away` from the bot: each
/// pull's weight times `1 - dist / PULL_RANGE`, none past the range,
/// summed, and halved under [`ROAM_MIN`].
fn roam_score(at: Vec3, away: f32, pulls: &[Pull]) -> f32 {
    let sum: f32 = pulls
        .iter()
        .map(|p| p.weight * (1.0 - at.distance(p.at) / PULL_RANGE).max(0.0))
        .sum();
    if away < ROAM_MIN { sum * 0.5 } else { sum }
}

/// A* open-list entry; a min-heap on `f`, ties to the lower node index.
#[derive(Clone, PartialEq)]
struct Open {
    f: f32,
    node: u32,
}

impl Eq for Open {}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .total_cmp(&self.f)
            .then_with(|| other.node.cmp(&self.node))
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::graph::tests::{grid_and_island, two_ways};

    /// Whether the plan from 0 to 1 goes north.
    fn north(g: &NavGraph, s: Search) -> bool {
        let mut s = s;
        match s.run(g, &mut 10_000) {
            Plan::Found(p) => p[1] == 2,
            _ => panic!("no plan"),
        }
    }

    /// A run from a frag at the mouth of a dead end goes out past it, where
    /// a run straight away stays in; with no way out there is none. A
    /// mantle out is taken only where it saves its two seconds.
    #[test]
    fn a_way_out_of_a_dead_end_runs_past_the_frag() {
        // 0 the end, a row to 9, 64 apart; the frag by node 2.
        let row = |n: usize| -> Vec<Vec3> { (0..n).map(|i| Vec3::X * 64.0 * i as f32).collect() };
        let both = |n: u32| -> Vec<Vec<u32>> {
            (0..n)
                .map(|i| [i.checked_sub(1), (i + 1 < n).then_some(i + 1)])
                .map(|e| e.into_iter().flatten().collect())
                .collect()
        };
        let out = |p: Vec3| p.distance(Vec3::new(128.0, 20.0, 0.0)) > 400.0;
        let open = |_, _: &Edge| false;
        let g = NavGraph::from_parts(row(10), both(10));
        let way = g.way_out(0, &out, &open, &mut 0).expect("a way out");
        assert_eq!(way, (0..=9).collect::<Vec<u32>>());
        assert_eq!(
            g.way_out(0, &out, &|a, e| (a, e.to) == (4, 5), &mut 0),
            None
        );
        let short = NavGraph::from_parts(row(5), both(5));
        assert_eq!(short.way_out(0, &out, &open, &mut 0), None);
        // Node 10 lies out the other way, 300 off node 0.
        let over = |mantle: bool| {
            let (mut nodes, mut edges) = (row(10), both(10));
            nodes.push(Vec3::X * -300.0);
            edges[0].push(10);
            edges.push(vec![0]);
            let mut g = NavGraph::from_parts(nodes, edges);
            g.edges[0].last_mut().unwrap().mantle = mantle;
            g.way_out(0, &out, &open, &mut 0).expect("a way out").len()
        };
        assert_eq!((over(false), over(true)), (2, 10));
    }

    /// A way out takes no ladder up, no leap, no crouched jump and no risky
    /// drop: with one of them the short way it goes round, and with nothing
    /// else there is none. A drop with no risk is taken.
    #[test]
    fn a_way_out_leaves_the_slow_and_risky_edges() {
        let up = Vec3::new(64.0, 0.0, 200.0);
        let flat = Vec3::X * 64.0;
        let to = |k: fn(&mut Edge)| {
            let mut e = Edge::to(1);
            k(&mut e);
            e
        };
        let edges = [
            ("a ladder up", up, to(|_| {}), false),
            ("a jump up", up, to(|e| e.jump = true), true),
            (
                "a leap",
                flat,
                to(|e| (e.jump, e.leap) = (true, true)),
                false,
            ),
            (
                "a crouched jump",
                flat,
                to(|e| (e.jump, e.crouched) = (true, true)),
                false,
            ),
            ("a risky drop", -up, to(|e| e.risky = true), false),
            ("a drop", -up, to(|_| {}), true),
        ];
        for (what, near, edge, taken) in edges {
            // 0 to 1 by the edge, or round by 2 and 3.
            let round = Vec3::Y * 900.0;
            let mut g = NavGraph::from_parts(
                vec![Vec3::ZERO, near, round, round + near],
                vec![vec![], vec![], vec![3], vec![1]],
            );
            g.edges[0] = vec![edge];
            g.edges[2][0].jump = true;
            let out = |p: Vec3| p == near;
            let way = |g: &NavGraph| g.way_out(0, &out, &|_, _| false, &mut 0);
            assert_eq!(way(&g).is_some(), taken, "{what}, the only way");
            g.edges[0].push(Edge::to(2));
            let len = way(&g).expect("a way round").len();
            assert_eq!(len, if taken { 2 } else { 4 }, "{what}, or round");
        }
    }

    /// Route noise splits plans over two ways of one length by the seed,
    /// and never takes one over twice as long.
    #[test]
    fn route_noise_splits_plans_over_ways_of_a_length() {
        let even = two_ways(800.0, 800.0);
        let seeds = (1..=64u64).map(|s| s.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let norths = seeds
            .clone()
            .filter(|&s| north(&even, Search::new(&even, 0, 1, Vec::new()).noisy(s)))
            .count();
        assert!((8..=56).contains(&norths), "{norths} of 64 north");
        let long = two_ways(800.0, 4000.0);
        assert!(
            seeds
                .clone()
                .all(|s| north(&long, Search::new(&long, 0, 1, Vec::new()).noisy(s)))
        );
        for s in seeds {
            let f = route_noise(s, Vec3::ZERO, Vec3::new(64.0, 0.0, 0.0));
            assert!((1.0 - ROUTE_NOISE..=1.0 + ROUTE_NOISE).contains(&f));
        }
    }

    /// A teammate's way costs a plan [`CROWD_COST`] more, a flanker's
    /// [`FLANK_COST`]: a way round 2.2 times as long is taken by the
    /// flanker only.
    #[test]
    fn a_flanker_goes_round_the_main_groups_way() {
        let g = two_ways(800.0, 4000.0);
        let mut crowd: Vec<(u32, u32)> = (2..9).map(|i| (i, i + 1)).collect();
        crowd.extend([(0, 2), (1, 9)]);
        crowd.sort_unstable();
        assert!(north(&g, Search::new(&g, 0, 1, Vec::new())));
        let crowd = Crowd::from(&crowd[..]);
        let plan = |cost| Search::new(&g, 0, 1, Vec::new()).crowded(crowd.clone(), cost);
        assert!(north(&g, plan(CROWD_COST)));
        assert!(!north(&g, plan(FLANK_COST)));
    }

    /// Under route noise an edge costs less than the straight line the
    /// heuristic reads, so a node can be reached cheaper after its
    /// expansion. Reopened, mp_brecourt's plans across the map spent 40 000
    /// expansions on 1 100 nodes; closed, a
    /// search expands each node once at most and still finds its way.
    #[test]
    fn a_noisy_search_expands_each_node_once_at_most() {
        let side = 120;
        let g = grid_and_island(side);
        let (from, to) = (0, side * side - 1);
        for seed in (1..=32u64).map(|s| s.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1) {
            let mut budget = u32::MAX;
            let mut s = Search::new(&g, from, to, Vec::new()).noisy(seed);
            assert!(matches!(s.run(&g, &mut budget), Plan::Found(_)));
            let spent = (u32::MAX - budget) as usize;
            assert!(spent <= g.nodes.len(), "seed {seed:#x}: {spent} expansions");
        }
    }

    /// A drop as deep as the fall that kills the bot at its health is taken
    /// only where there is no way round, one down a risky drop included. A
    /// back down a ladder as deep is no fall.
    #[test]
    fn a_hurt_bot_plans_round_a_drop_that_kills_it() {
        // 0 drops 300 to 1, or walks there by 2, 1000 longer.
        let nodes = vec![
            Vec3::new(0.0, 0.0, 300.0),
            Vec3::X * 40.0,
            Vec3::new(20.0, 640.0, 150.0),
        ];
        let drops = |next: Vec<Vec<u32>>, kills: f32| {
            let g = NavGraph::from_parts(nodes.clone(), next);
            let mut s = Search::new(&g, 0, 1, Vec::new()).falls_killing(kills);
            match s.run(&g, &mut 10) {
                Plan::Found(p) => p == [0, 1],
                _ => panic!("no plan"),
            }
        };
        let round = || vec![vec![1, 2], vec![], vec![1]];
        assert!(drops(round(), 480.0), "whole");
        assert!(!drops(round(), 290.0), "hurt");
        assert!(drops(vec![vec![1], vec![], vec![]], 290.0), "no way round");
        assert!(drops(vec![vec![1, 2], vec![0], vec![1]], 290.0), "a ladder");
        // A miss may kill, the drop does.
        let mut g = NavGraph::from_parts(nodes.clone(), round());
        g.set_risky(0, 2);
        let mut s = Search::new(&g, 0, 1, Vec::new()).falls_killing(290.0);
        assert!(matches!(s.run(&g, &mut 10), Plan::Found(p) if p == [0, 2, 1]));
    }

    /// A jump down comes to rest on its foot first: a plan walks round by up
    /// to [`JUMP_DOWN_COST`] more, and past that takes the jump. A jump with
    /// no such drop costs its length.
    #[test]
    fn a_jump_down_costs_the_rest_it_is_taken_from() {
        // 0 jumps to 1, or walks there by 2, `round` units longer.
        let jumps = |drop: f32, round: f32| {
            let foot = Vec3::new(0.0, 0.0, drop);
            let len = foot.distance(Vec3::X * 40.0) + round;
            let far = Vec3::new(20.0, len / 2.0, drop / 2.0);
            let mut g = NavGraph::from_parts(
                vec![foot, Vec3::X * 40.0, far],
                vec![vec![1, 2], vec![], vec![1]],
            );
            g.edges[0][0].jump = true;
            match Search::new(&g, 0, 1, Vec::new()).run(&g, &mut 10) {
                Plan::Found(p) => p == [0, 1],
                _ => panic!("no plan"),
            }
        };
        assert!(!jumps(104.0, JUMP_DOWN_COST / 2.0));
        assert!(jumps(104.0, JUMP_DOWN_COST * 2.0));
        assert!(jumps(0.0, 32.0));
    }

    /// 1.1 mp_carentan's house at (900, 500): the plan off its upper floor
    /// walks down the one stair. Over the stair's rail it was 120 units
    /// shorter, and at 60 bots `tdm` the bots spawned up there jammed on the
    /// landing, each waiting its turn to jump.
    #[test]
    fn a_plan_off_carentans_upper_floor_walks_down_the_stair() {
        let Some(world) = crate::nav::build::tests::map_world("mp_carentan") else {
            return;
        };
        let g = crate::nav::graph_for("mp_carentan", &world);
        let node = |p: [f32; 3]| g.nearest(p).expect("a node");
        let (from, to) = (node([996.0, 608.0, 160.0]), node([480.0, 895.0, -8.0]));
        let Plan::Found(path) = Search::new(&g, from, to, Vec::new()).run(&g, &mut 100_000) else {
            panic!("no plan");
        };
        let down = |a: u32, b: u32| {
            g.has(a, b, |k| k.jump)
                && g.nodes[b as usize].z < g.nodes[a as usize].z - vcod_common::pmove::JUMP_HEIGHT
        };
        let jumped = path.windows(2).find(|w| down(w[0], w[1]));
        assert_eq!(jumped, None);
    }
}
