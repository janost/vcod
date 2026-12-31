//! Building the graph: the flood out of the spawns and the passes that
//! prove, link and drop its edges, ladders among them.

use super::*;
use vcod_common::fguard;

/// Grid pitch bounds, units: about a capsule's width plus a doorway's slack, coarser on a large map
/// to keep near [`TARGET_CELLS`].
pub(super) const SPACING_MIN: f32 = 32.0;

pub(super) const SPACING_MAX: f32 = 48.0;

/// The cells the spawn points' bounding box is cut into.
const TARGET_CELLS: f32 = 20_000.0;

/// How far past the spawn points' box the flood goes: past it lies the scenery behind the boundary.
const MARGIN: f32 = 512.0;

/// Two nodes in one grid column are one node when their floors are closer
/// than this; a full storey is ~128.
pub(super) const Z_MERGE: f32 = 40.0;

/// A walk arrives this close to its target, flat and, bound for a node's floor, in height. One 50
/// ms tick at run speed covers 9.5 units, so no walk steps over it.
pub(super) const ARRIVE: f32 = 8.0;

/// The deepest fall a walk may take, from the highest the body rose to where it lands: 6 under
/// `bg_fallDamageMinHeight` ([`falls`]), past which the fall hurts.
pub(super) fn max_drop() -> f32 {
    falls().min - 6.0
}

/// [`max_drop`] for a walk set off at a body's own pace, read from where the body last stood. A bot
/// takes a deeper drop from rest: at a run it flies past a narrow landing.
pub(super) fn paced_drop() -> f32 {
    max_drop() * 4.0 / 5.0
}

/// How long [`coasts_off`] lets a body coast: 190 units/s coasts to rest
/// in about 35 units and half a second.
pub(super) const COAST_TICKS: usize = 16;

/// How high over a drop's landing [`a_miss_hurts`] looks out from.
pub(super) const MISS_EYE: f32 = 48.0;

/// How far either side of the body a run off a drop, or a run on that
/// leaves the ground, whose miss can hurt has to land from too
/// ([`Follower::edge_holds`]).
pub(super) const ASIDE_DROP: f32 = 2.0;

/// How far off a walk's line [`NavGraph::mark_risky`] walks it again beside a
/// fall that hurts: a bot passes a node up to [`REACH`] off it.
const GAP_ASIDE: f32 = 12.0;

/// How far short of a jump edge's foot, back from its top, the bot's jump
/// has to land from too ([`NavGraph::drop_shaky_jumps`]).
const SHAKY_BACK: f32 = 4.0;

/// The most walked edges a way round a shaky jump edge may take ([`NavGraph::drop_shaky_jumps`]).
const ROUND_HOPS: usize = 3;

/// How far either side of a walked edge's foot, and short of it, its walk
/// has to stay on its floor from too ([`NavGraph::drop_shaky_walks`]).
const SHAKY_ASIDE: f32 = 4.0;

/// How far apart [`NavGraph::drop_shaky_walks`] looks for a gap in the
/// floor along a walked edge.
const SHAKY_PROBE: f32 = 8.0;

/// An edge whose ends differ by less than this in height is level, and a
/// walk one way stands in for the walk back.
pub(super) const LEVEL: f32 = 1.0;

/// The flood stops here; a stock map fills well under it. United
/// Offensive's largest, mp_rhinevalley, fills 146 000.
const MAX_NODES: usize = 200_000;

/// The longest a walk runs with a ladder in it: 15 s, ~1400 units of climb at the 95 units/s a
/// full-rate climb makes.
pub(super) const LADDER_TICKS: usize = 300;

/// Degrees up a climbing body looks; past ~9 deg `ladder_move`'s upscale
/// saturates. Shared with the bots, which climb the same way.
pub const LADDER_PITCH: f32 = 45.0;

/// How far a bot steps aside to clear a teammate off its line of fire.
pub const SIDESTEP_MIN: f32 = 24.0;

pub const SIDESTEP_MAX: f32 = 128.0;

/// [`NavGraph::link_pockets`]: the rounds it floods on from the floors it
/// finds, the headings it runs each cut-off node in, and how far.
const POCKET_ROUNDS: usize = 3;

const POCKET_YAWS: usize = 32;

const POCKET_REACH: [f32; 2] = [48.0, 80.0];
/// The runs [`NavGraph::link_pockets`] makes from one node.
const POCKET_RUNS: usize = POCKET_YAWS * POCKET_REACH.len();
/// Where one pocket run came to rest, whether it jumped and whether it
/// jumped crouching; `None` when no gait proved a rest.
type PocketRest = Option<(Vec3, bool, bool)>;

const CARDINALS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

const DIAGONALS: [(i32, i32); 4] = [(1, 1), (-1, 1), (-1, -1), (1, -1)];

impl NavGraph {
    /// The graph of a CoD1 `world`: [`Self::build_opts`] over what its map
    /// hands the build, under `rules`.
    pub fn build(world: &crate::world::World, rules: MoveRules) -> NavGraph {
        Self::build_opts(
            &world.collision,
            &world.spawn_points,
            &world.nav_cover,
            &world.nav_goals,
            &world.hazards,
            rules,
            None,
            None,
            true,
        )
    }

    /// Floods the grid from `seeds` (feet origins); an edge stays where a standing run under
    /// `rules` arrives. The flood reaches [`MARGIN`] past `cover` and into `goals`. No `lip`: the
    /// bots read no leap's lip, so only jumps they land and edges their follower takes stay.
    pub fn build_opts(
        world: &CollisionWorld,
        seeds: &[[f32; 3]],
        cover: &[[f32; 3]],
        goals: &[([f32; 3], [f32; 3])],
        hazards: &[BrushHull],
        rules: MoveRules,
        mantle: Option<&MantleProbe>,
        step: Option<Arc<dyn WalkStep>>,
        lip: bool,
    ) -> NavGraph {
        with_rules(rules, || {
            with_step(step, || {
                Self::build_here(world, seeds, cover, goals, hazards, mantle, lip)
            })
        })
    }

    fn build_here(
        world: &CollisionWorld,
        seeds: &[[f32; 3]],
        cover: &[[f32; 3]],
        goals: &[([f32; 3], [f32; 3])],
        hazards: &[BrushHull],
        mantle: Option<&MantleProbe>,
        lip: bool,
    ) -> NavGraph {
        // About TARGET_CELLS over the spawns' box, rounded up to a multiple of 16; the flood stays
        // within MARGIN of the box and of `cover`.
        let (lo, hi) = seed_bounds(seeds);
        let area = (hi - lo).max(glam::Vec2::ZERO).element_product();
        let spacing = ((area / TARGET_CELLS).sqrt() / 16.0).ceil() * 16.0;
        let (clo, chi) = seed_bounds(cover);
        let (lo, hi) = (
            lo.min(clo) - glam::Vec2::splat(MARGIN),
            hi.max(chi) + glam::Vec2::splat(MARGIN),
        );
        let inside = |p: Vec3| {
            let p = p.truncate();
            p.cmpge(lo).all() && p.cmple(hi).all()
        };
        let mut g = NavGraph {
            nodes: Vec::new(),
            edges: Vec::new(),
            perches: HashSet::new(),
            seeds: Vec::new(),
            spacing: fguard::clamp(spacing, SPACING_MIN, SPACING_MAX),
            columns: Columns::default(),
            comp: Vec::new(),
            members: Vec::new(),
            reach: Vec::new(),
            safe: Vec::new(),
            ladder_boxes: ladders(world),
            rules: RULES.get(),
            body: BODY.get(),
            step: own_step(),
        };
        let mut queue = Vec::new();
        for seed in seeds {
            let Some(p) = settle(world, Vec3::from(*seed), 0.0) else {
                continue;
            };
            // On the lattice when the seed can walk to its own column's
            // centre, so every later walk targets a node's real spot.
            let c = g.column(p);
            let p = walk(world, &g.ladder_boxes, p, g.center(c)).map_or(p, |(p, _)| p);
            match g.find(c, p.z) {
                Some(n) => g.seeds.push(n),
                None => {
                    let n = g.add(c, p);
                    g.seeds.push(n);
                    queue.push(n);
                }
            }
        }
        g.flood(world, hazards, &inside, queue);
        let ends = g.link_ladders(world, hazards);
        g.flood(world, hazards, &inside, ends);
        if let Some(probe) = mantle {
            g.mantle_rounds(world, hazards, &inside, probe, 0, lip);
        }
        let reached = g.nodes.len();
        g.flood_goals(world, hazards, &inside, goals);
        if let Some(probe) = mantle.filter(|_| g.nodes.len() > reached) {
            g.mantle_rounds(world, hazards, &inside, probe, reached, lip);
        }
        let goal_nodes = reached as u32..g.nodes.len() as u32;
        g.link_back(world);
        // Without the lip neither step for the goals: a level leap stays a jump edge to its bots,
        // and a map's floor can lie mostly outside the yard the spawns are in.
        let onto = if lip { goal_nodes.clone() } else { 0..0 };
        let back = g.link_leaps(world, onto);
        if lip {
            g.drop_capped_jumps(world);
        } else {
            g.edges.iter_mut().flatten().for_each(|e| e.leap = false);
        }
        g.reprove_jumps(world);
        g.drop_shaky_jumps(world);
        g.drop_shaky_walks(world);
        if !lip {
            g.drop_slope_climbs(world);
            g.drop_out_of_reach();
        }
        g.link_pockets(world, hazards, &inside, &back);
        let shut = if lip { g.shut_goals(goals) } else { Vec::new() };
        g.walk_into(world, goal_nodes.chain(shut));
        if let Some(probe) = mantle {
            g.land_jumps(world, probe);
        }
        g.mark_perches(world);
        g.mark_risky(world);
        g.index_components();
        g
    }

    /// Marks [`Edge::risky`]: a way down that falls from [`RISK_ASIDE`] off its node, a drop onto a
    /// beam or caught only by the rungs, a walk that falls from [`GAP_ASIDE`] off its line or
    /// crosses a ladder's shaft, a climb whose own fall hurts, which no walk's does ([`max_drop`]).
    fn mark_risky(&mut self, world: &CollisionWorld) {
        let drops: Vec<(u32, u32)> = self
            .edges_where(|e| !e.jump && !e.mantle)
            .filter(|&(a, b)| self.nodes[b as usize].z < self.nodes[a as usize].z - LEVEL)
            .collect();
        let risky = par_map(&drops, |&(a, b)| {
            let (p, q) = (self.nodes[a as usize], self.nodes[b as usize]);
            if q.z >= p.z - vcod_common::pmove::JUMP_HEIGHT {
                return beside_a_fall_that_hurts(world, q)
                    && [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y].iter().any(|&d| {
                        let aside = p + d * RISK_ASIDE;
                        let from = settle(world, aside, 0.0).unwrap_or(aside);
                        matches!(
                            walk_as(world, from, q.truncate(), Some(q.z), Gait::Forward),
                            Walked::Fell
                        )
                    });
            }
            // Off a rail onto a beam, both over a fall that kills: bodies slide or jump off it.
            let deadly = deadly_fall();
            if hangs(world, p, deadly) && !hangs(world, q, deadly) && on_a_beam(world, q) {
                return true;
            }
            // A drop that kills but for a grab of the rungs on the way down, from a node not over
            // them: a body that comes onto them off its line slides off.
            if q.z < p.z - deadly_fall()
                && self
                    .ladder_boxes
                    .iter()
                    .all(|b| box_flat(b, p) > vcod_common::pmove::HALF_WIDTH)
            {
                return true;
            }
            let lands = |from: Vec3, gait| {
                matches!(
                    walk_as(world, from, q.truncate(), Some(q.z), gait),
                    Walked::Arrived(..)
                )
            };
            // No gait lands it node to node: a walk that ran from beside the node proved the edge.
            let Some(gait) = [Gait::Forward, Gait::Backward, Gait::Creep]
                .into_iter()
                .find(|&gait| lands(p, gait))
            else {
                return true;
            };
            [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y].iter().any(|&d| {
                let aside = p + d * RISK_ASIDE;
                let from = settle(world, aside, 0.0).unwrap_or(aside);
                matches!(
                    walk_as(world, from, q.truncate(), Some(q.z), gait),
                    Walked::Fell
                )
            })
        });
        let hurts = falls().min;
        self.edges
            .iter_mut()
            .flatten()
            .for_each(|e| e.risky = e.land.is_some_and(|l| l.fall > hurts));
        for ((a, b), r) in drops.into_iter().zip(risky) {
            if let Some(e) = self.edge_mut(a, b) {
                e.risky = r;
            }
        }
        // Every walk no more than a jump up or down beside a fall that hurts
        // that falls from [`GAP_ASIDE`] off its line, either side.
        let walks: Vec<(u32, u32)> = self
            .edges_where(|e| !e.jump && !e.mantle && !e.risky)
            .filter(|&(a, b)| {
                let rise = self.nodes[b as usize].z - self.nodes[a as usize].z;
                rise.abs() <= vcod_common::pmove::JUMP_HEIGHT
            })
            .collect();
        let gaps = par_map(&walks, |&(a, b)| {
            let (p, q) = (self.nodes[a as usize], self.nodes[b as usize]);
            let across = (q - p).truncate().normalize_or_zero().perp() * GAP_ASIDE;
            (beside_a_fall_that_hurts(world, p) || beside_a_fall_that_hurts(world, q))
                && [across, -across].into_iter().any(|d| {
                    // On the same floor, not slid off a slope or a lip.
                    let aside = p + d.extend(0.0);
                    settle(world, aside, 0.0)
                        .filter(|s| s.distance(aside) < LEVEL)
                        .is_some_and(|s| {
                            matches!(
                                walk_as(world, s, q.truncate(), Some(q.z), Gait::Forward),
                                Walked::Fell
                            )
                        })
                })
        });
        for ((a, b), gap) in walks.into_iter().zip(gaps) {
            if let Some(e) = self.edge_mut(a, b).filter(|_| gap) {
                e.risky = true;
            }
        }
        let across: Vec<(u32, u32)> = self
            .edges_where(|e| !e.jump && !e.mantle)
            .filter(|&(a, b)| {
                self.over_a_shaft(self.nodes[a as usize], self.nodes[b as usize], hurts)
            })
            .collect();
        for (a, b) in across {
            if let Some(e) = self.edge_mut(a, b) {
                e.risky = true;
            }
        }
    }

    /// Whether the walk `p` to `q`, more than a step and at most a jump up or down, crosses a
    /// ladder's shaft over `hurts` deep. The graph keeps no ladder face, so a walk off the head the
    /// other way reads the same.
    fn over_a_shaft(&self, p: Vec3, q: Vec3, hurts: f32) -> bool {
        use vcod_common::pmove::{HALF_WIDTH, JUMP_HEIGHT, STEPSIZE};
        let (lo, hi) = if p.z < q.z { (p, q) } else { (q, p) };
        if !(STEPSIZE..=JUMP_HEIGHT).contains(&(hi.z - lo.z)) {
            return false;
        }
        let steps = ((q - p).truncate().length() / 2.0).ceil().max(1.0) as usize;
        self.ladder_boxes.iter().any(|b| {
            (lo.z - STEPSIZE..=hi.z + JUMP_HEIGHT).contains(&b.1.z)
                && lo.z - b.0.z > hurts
                && (1..steps).any(|i| box_flat(b, p.lerp(q, i as f32 / steps as f32)) < HALF_WIDTH)
        })
    }

    /// Links every node from `from` on to where a mantle off it lands, by `probe` along the eight
    /// compass ways, unless a walk already proved the edge. Returns the nodes it added for landings
    /// that had none, for the flood to go on from.
    fn link_mantles(
        &mut self,
        world: &CollisionWorld,
        hazards: &[BrushHull],
        inside: &dyn Fn(Vec3) -> bool,
        probe: &MantleProbe,
        from: usize,
    ) -> Vec<u32> {
        let found = par_map(&self.nodes[from..], |&p| {
            (0..8)
                .filter_map(|k| probe.land(world, p, k as f32 * 45.0))
                .collect::<Vec<Landing>>()
        });
        let mut new = Vec::new();
        for (a, lands) in found.into_iter().enumerate() {
            let a = (from + a) as u32;
            for l in lands {
                let q = l.at;
                let c = self.column(q);
                let b = match self.find(c, q.z) {
                    Some(b) => b,
                    None if inside(q)
                        && !deadly(world, hazards, q)
                        && self.nodes.len() < MAX_NODES =>
                    {
                        let b = self.add(c, q);
                        new.push(b);
                        b
                    }
                    None => continue,
                };
                if a != b && !self.linked(a, b) {
                    self.edges[a as usize].push(Edge {
                        mantle: true,
                        land: Some(l),
                        ..Edge::to(b)
                    });
                }
            }
        }
        new
    }

    /// Gives each jump edge at a wall that pmove climbs instead the climb of the deepest fall, from
    /// the node or [`RISK_ASIDE`] off it: a few units along the wall decide whether a body ends on
    /// the edge's top or behind it.
    fn land_jumps(&mut self, world: &CollisionWorld, probe: &MantleProbe) {
        let jumps: Vec<(u32, u32)> = self.edges_where(|e| e.jump && !e.mantle).collect();
        let lands = par_map(&jumps, |&(a, b)| {
            let p = self.nodes[a as usize];
            let d = self.aim(a, b) - p.truncate();
            let yaw = d.y.atan2(d.x).to_degrees();
            [Vec3::ZERO, Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y]
                .iter()
                .filter_map(|&d| probe.land(world, p + d * RISK_ASIDE, yaw))
                .max_by(|l, m| l.fall.total_cmp(&m.fall))
        });
        for ((a, b), land) in jumps.into_iter().zip(lands) {
            if let Some(e) = self.edge_mut(a, b) {
                e.land = land;
            }
        }
    }

    /// Marks [`Self::perches`]: nodes with no floor under their middle within a fall that hurts
    /// ([`falls`]). A bot whose way ends on one at a run goes on over the edge.
    fn mark_perches(&mut self, world: &CollisionWorld) {
        let hurts = falls().min;
        let over = par_map(&self.nodes, |&p| hangs(world, p, hurts));
        self.perches = (0..self.nodes.len() as u32)
            .zip(over)
            .filter_map(|(n, o)| o.then_some(n))
            .collect();
    }

    /// Floods the grid out of `frontier`: the spawn points' nodes, then the
    /// ladders' ends, whose floors a walk between neighbouring columns may
    /// never reach. New nodes stay `inside` and out of `hazards`.
    fn flood(
        &mut self,
        world: &CollisionWorld,
        hazards: &[BrushHull],
        inside: &dyn Fn(Vec3) -> bool,
        mut frontier: Vec<u32>,
    ) {
        // Merged in job order, so the graph is the same whatever the thread count. A layer's
        // diagonals run two layers late, once the square's other corners have walked their sides.
        let mut late: VecDeque<Vec<u32>> = VecDeque::new();
        loop {
            let diagonal = if late.len() >= 2 || frontier.is_empty() {
                late.pop_front().unwrap_or_default()
            } else {
                Vec::new()
            };
            if frontier.is_empty() && diagonal.is_empty() {
                break;
            }
            let jobs: Vec<(u32, &[(i32, i32); 4])> = frontier
                .iter()
                .map(|&n| (n, &CARDINALS))
                .chain(diagonal.iter().map(|&n| (n, &DIAGONALS)))
                .collect();
            let ends = par_map(&jobs, |&(n, dirs)| {
                let (cx, cy) = self.column(self.nodes[n as usize]);
                // A rest on a ladder's top is no node: only its exits lead
                // on from there (`link_ladders`).
                dirs.map(|(dx, dy)| {
                    self.step(world, n, (cx + dx, cy + dy))
                        .filter(|&(p, _)| !perched(world, p))
                })
            });
            let mut next = Vec::new();
            let mut recheck = Vec::new();
            for (&(n, dirs), ends) in jobs.iter().zip(ends) {
                let (cx, cy) = self.column(self.nodes[n as usize]);
                for (&(dx, dy), to) in dirs.iter().zip(ends) {
                    let Some((to, jumped)) = to else {
                        continue;
                    };
                    let c = (cx + dx, cy + dy);
                    let from = self.nodes[n as usize];
                    let m = match self.find(c, to.z) {
                        // A rest off the column's node's floor proves no
                        // edge to it: walk to the node itself.
                        Some(m) if (self.nodes[m as usize].z - to.z).abs() >= ARRIVE => {
                            recheck.push((n, m, c, to, jumped, false));
                            continue;
                        }
                        // Nor does one beside a node off its column's centre at the foot of a drop
                        // deeper than a jump: the landing can be narrow.
                        Some(m)
                            if to.z < from.z - vcod_common::pmove::JUMP_HEIGHT
                                && (self.nodes[m as usize] - to).truncate().length() > 1.0 =>
                        {
                            recheck.push((n, m, c, to, jumped, true));
                            continue;
                        }
                        Some(m) => m,
                        None if self.nodes.len() < MAX_NODES
                            && inside(to)
                            && !deadly(world, hazards, to) =>
                        {
                            let m = self.add(c, to);
                            next.push(m);
                            m
                        }
                        None => continue,
                    };
                    self.link_as(n, m, jumped);
                }
            }
            let walked = par_map(&recheck, |&(n, m, ..)| {
                let to = self.nodes[m as usize];
                let from = self.nodes[n as usize];
                walk_to(world, &self.ladder_boxes, from, to.truncate(), Some(to.z))
            });
            for (&(n, m, c, to, jumped, beside), w) in recheck.iter().zip(walked) {
                if let Some((_, jumped)) = w {
                    self.link_as(n, m, jumped);
                    continue;
                }
                if beside {
                    continue;
                }
                // Then the rest is a floor of its own.
                let m = match self.find(c, to.z) {
                    Some(m) if (self.nodes[m as usize].z - to.z).abs() < ARRIVE => m,
                    _ if self.nodes.len() < MAX_NODES
                        && inside(to)
                        && !deadly(world, hazards, to) =>
                    {
                        let m = self.add(c, to);
                        next.push(m);
                        m
                    }
                    _ => continue,
                };
                self.link_as(n, m, jumped);
            }
            if !frontier.is_empty() {
                late.push_back(frontier);
            }
            frontier = next;
        }
    }

    /// Floods off the tops of the mantles found off every node from `from` on. Without `lip` it
    /// probes again from the nodes each flood found, until one finds none: a pit's only way out can
    /// be a mantle.
    fn mantle_rounds(
        &mut self,
        world: &CollisionWorld,
        hazards: &[BrushHull],
        inside: &dyn Fn(Vec3) -> bool,
        probe: &MantleProbe,
        mut from: usize,
        lip: bool,
    ) {
        loop {
            let before = self.nodes.len();
            let tops = self.link_mantles(world, hazards, inside, probe, from);
            self.flood(world, hazards, inside, tops);
            from = before;
            if lip || self.nodes.len() == from {
                break;
            }
        }
    }

    /// Floods on from the middle of each of `goals` that holds no node: the flood aims at column
    /// centres and misses a door between two lattice lines. [`Self::link_pockets`] and
    /// [`Self::walk_into`] join the nodes to the graph.
    fn flood_goals(
        &mut self,
        world: &CollisionWorld,
        hazards: &[BrushHull],
        inside: &dyn Fn(Vec3) -> bool,
        goals: &[([f32; 3], [f32; 3])],
    ) {
        let mut fresh = Vec::new();
        for &(lo, hi) in goals {
            if self.nodes.iter().any(|&n| in_zone(n, lo, hi)) {
                continue;
            }
            let mid = (Vec3::from(lo) + Vec3::from(hi)) * 0.5;
            let Some(p) = settle(world, mid, 0.0).filter(|&p| {
                in_zone(p, lo, hi) && stands(world, p) && inside(p) && !deadly(world, hazards, p)
            }) else {
                continue;
            };
            let c = self.column(p);
            let p = walk(world, &self.ladder_boxes, p, self.center(c)).map_or(p, |(p, _)| p);
            if self.find(c, p.z).is_none() && self.nodes.len() < MAX_NODES {
                fresh.push(self.add(c, p));
            }
        }
        self.flood(world, hazards, inside, fresh);
    }

    /// The nodes cut off from the largest component that lead to a node in one of `goals`: a room
    /// whose way out alone [`Self::link_pockets`] found.
    fn shut_goals(&mut self, goals: &[([f32; 3], [f32; 3])]) -> Vec<u32> {
        if goals.is_empty() {
            return Vec::new();
        }
        self.index_components();
        let Some(&main) = (self.members.iter())
            .max_by_key(|m| m.len())
            .and_then(|m| m.first())
        else {
            return Vec::new();
        };
        let shut = |&n: &u32| !self.reaches(main, n);
        let all = 0..self.nodes.len() as u32;
        let held: Vec<u32> = (all.clone().filter(shut))
            .filter(|&n| {
                let p = self.nodes[n as usize];
                goals.iter().any(|&(lo, hi)| in_zone(p, lo, hi))
            })
            .collect();
        all.filter(shut)
            .filter(|&n| held.iter().any(|&h| self.reaches(n, h)))
            .collect()
    }

    /// Walks each one-way edge on one floor out of `nodes` back, node to node:
    /// [`Self::link_pockets`] links only a pocket's way out, and a goal's room has to be walked
    /// into as well.
    fn walk_into(&mut self, world: &CollisionWorld, nodes: impl Iterator<Item = u32>) {
        let mut jobs = Vec::new();
        for a in nodes {
            let p = self.nodes[a as usize];
            for &Edge { to: b, .. } in &self.edges[a as usize] {
                let q = self.nodes[b as usize];
                if (q.z - p.z).abs() < Z_MERGE && !self.linked(b, a) {
                    jobs.push((b, a));
                }
            }
        }
        self.walk_jobs(world, &jobs, true);
    }

    /// Finds ways out of nodes cut off from the largest component through gaps off the lattice
    /// lines: runs in [`POCKET_YAWS`] headings to [`POCKET_REACH`]; a rest on a new floor becomes a
    /// node and floods on. A leap in `back` ([`Self::link_leaps`]) is no way out.
    fn link_pockets(
        &mut self,
        world: &CollisionWorld,
        hazards: &[BrushHull],
        inside: &dyn Fn(Vec3) -> bool,
        back: &HashSet<(u32, u32)>,
    ) {
        // A run's rest depends only on its node's spot and the world: a node cut off in two rounds
        // is run once.
        let mut rests: HashMap<u32, Vec<PocketRest>> = HashMap::new();
        for _ in 0..POCKET_ROUNDS {
            let cut = self.cut_off(back);
            if cut.is_empty() {
                return;
            }
            let pocket: HashSet<u32> = cut.iter().copied().collect();
            let new: Vec<u32> = cut
                .iter()
                .copied()
                .filter(|n| !rests.contains_key(n))
                .collect();
            let jobs: Vec<(u32, glam::Vec2)> = new
                .iter()
                .flat_map(|&n| {
                    let p = self.nodes[n as usize].truncate();
                    (0..POCKET_YAWS).flat_map(move |i| {
                        let a = (i as f32 * 360.0 / POCKET_YAWS as f32).to_radians();
                        let dir = glam::Vec2::new(a.cos(), a.sin());
                        POCKET_REACH.map(|r| (n, p + dir * r))
                    })
                })
                .collect();
            // A rest proves a way only where a run aimed at it arrives, as a bot aims; one that
            // does not is tried crouching from its jump on, for a window too low to stand in.
            let ends = par_map(&jobs, |&(n, t)| {
                let from = self.nodes[n as usize];
                [Gait::Forward, Gait::CrouchJump]
                    .into_iter()
                    .find_map(|gait| match walk_as(world, from, t, None, gait) {
                        Walked::Arrived(q, _)
                            if !perched(world, q)
                                && (gait == Gait::Forward || stands(world, q)) =>
                        {
                            match walk_as(world, from, q.truncate(), Some(q.z), gait) {
                                Walked::Arrived(_, jumped) => {
                                    Some((q, jumped, gait == Gait::CrouchJump && jumped))
                                }
                                _ => None,
                            }
                        }
                        _ => None,
                    })
            });
            for (&n, ends) in new.iter().zip(ends.chunks(POCKET_RUNS)) {
                rests.insert(n, ends.to_vec());
            }
            let mut fresh = Vec::new();
            let mut recheck = Vec::new();
            // In cut order, each node's runs in job order, as one pass of
            // every run would take them.
            let runs = (cut.iter()).flat_map(|&n| rests[&n].iter().map(move |&end| (n, end)));
            for (n, end) in runs {
                let Some((q, jumped, crouched)) = end else {
                    continue;
                };
                let c = self.column(q);
                match self.find(c, q.z) {
                    Some(m) if (self.nodes[m as usize].z - q.z).abs() < ARRIVE => {
                        if !pocket.contains(&m) && !self.linked(n, m) {
                            recheck.push((n, m));
                        }
                    }
                    _ if self.nodes.len() < MAX_NODES
                        && inside(q)
                        && !deadly(world, hazards, q) =>
                    {
                        let m = self.add(c, q);
                        self.link_crouched(n, m, jumped, crouched);
                        fresh.push(m);
                    }
                    _ => {}
                }
            }
            recheck.sort_unstable();
            recheck.dedup();
            let walked = par_map(&recheck, |&(n, m)| {
                let (from, to) = (self.nodes[n as usize], self.nodes[m as usize]);
                walk_to(world, &self.ladder_boxes, from, to.truncate(), Some(to.z))
                    .map(|(_, jumped)| (jumped, false))
                    .or_else(|| {
                        match walk_as(world, from, to.truncate(), Some(to.z), Gait::CrouchJump) {
                            Walked::Arrived(_, true) => Some((true, true)),
                            _ => None,
                        }
                    })
            });
            let mut linked = false;
            for (&(n, m), w) in recheck.iter().zip(walked) {
                if let Some((jumped, crouched)) = w {
                    self.link_crouched(n, m, jumped, crouched);
                    linked = true;
                }
            }
            if fresh.is_empty() && !linked {
                return;
            }
            self.flood(world, hazards, inside, fresh);
        }
    }

    /// Links a jump at the lip ([`Gait::Leap`]) from each node to one two columns off and up to a
    /// jump higher that three edges do not reach; onto `goals` a level one too. Not from a ladder's
    /// head, where a climb rests off the node. Returns the leaps linked back, `(top, foot)`.
    pub(super) fn link_leaps(
        &mut self,
        world: &CollisionWorld,
        goals: std::ops::Range<u32>,
    ) -> HashSet<(u32, u32)> {
        use vcod_common::pmove::{JUMP_HEIGHT, STEPSIZE};
        let mut heads: HashSet<u32> = HashSet::new();
        for (a, out) in self.edges.iter().enumerate() {
            let z = self.nodes[a].z + JUMP_HEIGHT;
            heads.extend(
                out.iter()
                    .map(|e| e.to)
                    .filter(|&b| self.nodes[b as usize].z > z),
            );
        }
        let mut jobs = Vec::new();
        for (a, &p) in self.nodes.iter().enumerate() {
            if heads.contains(&(a as u32)) {
                continue;
            }
            let (cx, cy) = self.column(p);
            let mut near: Option<HashSet<u32>> = None;
            for dx in -2..=2i32 {
                for dy in -2..=2i32 {
                    if dx.abs().max(dy.abs()) < 2 {
                        continue;
                    }
                    for &m in self.columns.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                        let rise = self.nodes[m as usize].z - p.z;
                        if (rise > STEPSIZE || (goals.contains(&m) && rise.abs() <= STEPSIZE))
                            && rise <= JUMP_HEIGHT
                            && !near
                                .get_or_insert_with(|| self.within(a as u32, 3))
                                .contains(&m)
                        {
                            jobs.push((a as u32, m));
                        }
                    }
                }
            }
        }
        let up = self.leaps(world, &jobs);
        let back: Vec<(u32, u32)> = (up.iter())
            .filter(|&&(a, b)| !heads.contains(&b) && !self.within(b, 3).contains(&a))
            .map(|&(a, b)| (b, a))
            .collect();
        let down = self.leaps(world, &back);
        let mut linked = HashSet::new();
        for (a, b) in up.into_iter().chain(down.iter().copied()) {
            if !self.linked(a, b) {
                self.edges[a as usize].push(Edge {
                    jump: true,
                    leap: true,
                    ..Edge::to(b)
                });
                linked.insert((a, b));
            }
        }
        down.into_iter().filter(|j| linked.contains(j)).collect()
    }

    /// The `(a, b)` of `jobs`, up or down, whose standing-start leap from
    /// `a` arrives at `b` ([`Self::link_leaps`]).
    fn leaps(&self, world: &CollisionWorld, jobs: &[(u32, u32)]) -> Vec<(u32, u32)> {
        let walked = par_map(jobs, |&(a, b)| {
            let to = self.nodes[b as usize];
            let from = self.nodes[a as usize];
            matches!(
                walk_as(world, from, to.truncate(), Some(to.z), Gait::Leap),
                Walked::Arrived(..)
            )
        });
        (jobs.iter().zip(walked))
            .filter_map(|(&j, ok)| ok.then_some(j))
            .collect()
    }

    /// Drops each jump up onto a top whose standing box has under 0.875 to rise. A CoD1 body pinned
    /// on the face takes the jump's step, which stops a unit under what its up trace reached
    /// (`step_slide`), so under the top's floor. CoD2's and CoD4's bots jump by their own pmove.
    fn drop_capped_jumps(&mut self, world: &CollisionWorld) {
        let ps = body(Vec3::ZERO, 0.0);
        let (mins, maxs) = (ps.mins(), ps.maxs());
        let room = 1.0 - vcod_common::collision::SURFACE_CLIP_EPSILON;
        let capped = |p: Vec3| {
            world
                .move_trace(p, p + Vec3::Z, mins, maxs, MASK_PLAYERSOLID)
                .fraction
                < room
        };
        for a in 0..self.edges.len() {
            let from = self.nodes[a];
            let nodes = &self.nodes;
            self.edges[a].retain(|e| {
                let to = nodes[e.to as usize];
                !(e.jump
                    && !e.leap
                    && !e.crouched
                    && to.z - from.z > vcod_common::pmove::STEPSIZE
                    && capped(to))
            });
        }
    }

    /// Walks every jump but the leaps again node to node, jumping as a bot does ([`as_a_bot`]):
    /// from the node a walk can bob under the top. One that lands only aimed [`SIDESTEP`] aside or
    /// at its column's centre keeps that aim ([`Edge::aim`]); one that never lands is dropped.
    pub(super) fn reprove_jumps(&mut self, world: &CollisionWorld) {
        let mut jobs: Vec<(u32, u32)> = self.edges_where(|e| e.jump && !e.leap).collect();
        jobs.sort_unstable();
        let walked = par_map(&jobs, |&(a, b)| {
            let (from, to) = (self.nodes[a as usize], self.nodes[b as usize]);
            let across = (to - from).truncate().perp().normalize_or_zero() * SIDESTEP;
            let at = to.truncate();
            let centre = self.center(self.column(to));
            [at, at + across, at - across, centre]
                .into_iter()
                .find_map(|target| {
                    let w = as_a_bot(|| walk_as(world, from, target, Some(to.z), Gait::Forward));
                    matches!(w, Walked::Arrived(..)).then_some((target != at).then_some(target))
                })
        });
        for (&(a, b), aim) in jobs.iter().zip(walked) {
            match aim {
                Some(Some(p)) => {
                    if let Some(e) = self.edge_mut(a, b) {
                        e.aim = Some(p);
                    }
                }
                Some(None) => {}
                None => self.edges[a as usize].retain(|e| e.to != b),
            }
        }
    }

    /// Drops a jump edge that fails from [`ASIDE_DROP`] beside its foot or [`SHAKY_BACK`] short of
    /// it, where walked edges lead round in [`ROUND_HOPS`]: a bot comes onto it off the line. One
    /// with no way round stays.
    pub(super) fn drop_shaky_jumps(&mut self, world: &CollisionWorld) {
        let mut jobs: Vec<(u32, u32)> = self
            .edges_where(|e| e.jump && !e.leap && !e.crouched)
            .collect();
        jobs.sort_unstable();
        let shaky = par_map(&jobs, |&(a, b)| {
            let (from, to) = (self.nodes[a as usize], self.nodes[b as usize]);
            let aim = self.aim(a, b);
            let dir = (aim - from.truncate()).normalize_or_zero();
            let across = dir.perp().extend(0.0) * ASIDE_DROP;
            let back = dir.extend(0.0) * SHAKY_BACK;
            [from + across, from - across, from - back]
                .into_iter()
                .any(|p| {
                    let w = as_a_bot(|| walk_as(world, p, aim, Some(to.z), Gait::Forward));
                    !matches!(w, Walked::Arrived(..))
                })
        });
        let drop: Vec<(u32, u32)> = jobs
            .iter()
            .zip(shaky)
            .filter(|&(&(a, b), shaky)| shaky && self.walks_round(a, b))
            .map(|(&e, _)| e)
            .collect();
        for (a, b) in drop {
            self.edges[a as usize].retain(|e| e.to != b);
        }
    }

    /// Drops a walked edge that a bot [`SHAKY_ASIDE`] off its line falls from, no deeper than a
    /// step, and leaves only by a jump, where walked edges lead round in [`ROUND_HOPS`] on what the
    /// drops before it left. A deeper fall stays: it came off a ledge bots climb back up from.
    pub(super) fn drop_shaky_walks(&mut self, world: &CollisionWorld) {
        let step = vcod_common::pmove::STEPSIZE;
        let mut jobs: Vec<(u32, u32)> = self
            .edges_where(|e| !(e.jump || e.leap || e.crouched || e.mantle || e.risky))
            .filter(|&(a, b)| (self.nodes[a as usize].z - self.nodes[b as usize].z).abs() <= step)
            .collect();
        jobs.sort_unstable();
        let ps = body(Vec3::ZERO, 0.0);
        let (mins, maxs) = (ps.mins(), ps.maxs());
        // No ground a step under a standing box at `p`.
        let open = |p: Vec3| {
            let t = world.move_trace(
                p + Vec3::Z,
                p - Vec3::Z * (step + 1.0),
                mins,
                maxs,
                MASK_PLAYERSOLID,
            );
            !t.startsolid && t.fraction == 1.0
        };
        let shaky = par_map(&jobs, |&(a, b)| {
            let (from, to) = (self.nodes[a as usize], self.nodes[b as usize]);
            let dir = (to - from).truncate().normalize_or_zero();
            let across = dir.perp().extend(0.0) * SHAKY_ASIDE;
            let back = dir.extend(0.0) * SHAKY_ASIDE;
            let n = ((to - from).truncate().length() / SHAKY_PROBE).ceil() as usize;
            let gap = [Vec3::ZERO, across, -across]
                .into_iter()
                .any(|off| (0..=n).any(|i| open(from.lerp(to, i as f32 / n as f32) + off)));
            gap && [from, from + across, from - across, from - back]
                .into_iter()
                .filter_map(|p| settle(world, p, 0.0).filter(|q| (q.z - from.z).abs() <= step))
                .any(|p| {
                    let mut trail = Trail::default();
                    let w = as_a_bot(|| {
                        walk_sliding(
                            world,
                            p,
                            None,
                            1.0,
                            to.truncate(),
                            Some(to.z),
                            Gait::Forward,
                            &mut trail,
                        )
                    });
                    trail.dip > LEVEL && trail.dip <= step && matches!(w, Walked::Arrived(_, true))
                })
        });
        for (&(a, b), shaky) in jobs.iter().zip(shaky) {
            if shaky && self.walks_round(a, b) {
                self.edges[a as usize].retain(|e| e.to != b);
            }
        }
    }

    /// Without the lip: drops each walk up more than a jump, away from a ladder, that slides or
    /// fails from rest. Only a run straight from the node carries it, and the follower takes any
    /// such climb for a ladder (`Follower::rising`).
    fn drop_slope_climbs(&mut self, world: &CollisionWorld) {
        let mut jobs: Vec<(u32, u32)> = self
            .edges_where(|e| !(e.jump || e.leap || e.crouched || e.mantle))
            .filter(|&(a, b)| {
                let (from, to) = (self.nodes[a as usize], self.nodes[b as usize]);
                to.z > from.z + vcod_common::pmove::JUMP_HEIGHT
                    && !ladder_near(&self.ladder_boxes, from)
                    && !ladder_near(&self.ladder_boxes, to)
            })
            .collect();
        jobs.sort_unstable();
        let holds = par_map(&jobs, |&(a, b)| {
            let (from, to) = (self.nodes[a as usize], self.nodes[b as usize]);
            let mut trail = Trail::default();
            let w = walk_sliding(
                world,
                from,
                Some(Vec3::ZERO),
                1.0,
                to.truncate(),
                Some(to.z),
                Gait::Forward,
                &mut trail,
            );
            matches!(w, Walked::Arrived(_, false)) && trail.slid.is_empty()
        });
        for (&(a, b), holds) in jobs.iter().zip(holds) {
            if !holds {
                self.edges[a as usize].retain(|e| e.to != b);
            }
        }
    }

    /// Whether `b` is reached from `a` along [`ROUND_HOPS`] or fewer walked
    /// edges other than `a` to `b` itself: no jump, leap, crouched jump or
    /// mantle.
    fn walks_round(&self, a: u32, b: u32) -> bool {
        let mut seen = HashSet::from([a]);
        let mut layer = vec![a];
        for _ in 0..ROUND_HOPS {
            let mut next = Vec::new();
            for n in layer {
                for e in &self.edges[n as usize] {
                    if e.jump || e.leap || e.crouched || e.mantle || (n, e.to) == (a, b) {
                        continue;
                    }
                    if e.to == b {
                        return true;
                    }
                    if seen.insert(e.to) {
                        next.push(e.to);
                    }
                }
            }
            layer = next;
        }
        false
    }

    /// Drops every edge but a mantle longer than [`OFF_PATH_STEPS`]: the follower reads a waypoint
    /// that far off as a body knocked off its path, so it never sets off on one.
    fn drop_out_of_reach(&mut self) {
        let reach = OFF_PATH_STEPS * self.spacing;
        for a in 0..self.edges.len() {
            let p = self.nodes[a];
            let mut out = std::mem::take(&mut self.edges[a]);
            out.retain(|e| {
                e.mantle || (self.nodes[e.to as usize] - p).truncate().length() <= reach
            });
            self.edges[a] = out;
        }
    }

    /// Where a bot on edge `a -> b` steers: `b`'s spot, or the point
    /// beside it the edge's jump was proved at ([`Edge::aim`]).
    pub fn aim(&self, a: u32, b: u32) -> glam::Vec2 {
        self.edge(a, b)
            .and_then(|e| e.aim)
            .unwrap_or_else(|| self.nodes[b as usize].truncate())
    }

    /// The nodes `hops` edges or fewer from `a`.
    fn within(&self, a: u32, hops: usize) -> HashSet<u32> {
        let mut seen = HashSet::from([a]);
        let mut layer = vec![a];
        for _ in 0..hops {
            let mut next = Vec::new();
            for n in layer {
                for m in self.next(n) {
                    if seen.insert(m) {
                        next.push(m);
                    }
                }
            }
            layer = next;
        }
        seen
    }

    /// Walks every one-way edge between nodes on one floor back, node to node: the flood aims at a
    /// column's centre, so a node off its centre is walked out of but never into.
    fn link_back(&mut self, world: &CollisionWorld) {
        let mut jobs = Vec::new();
        for (a, out) in self.edges.iter().enumerate() {
            let p = self.nodes[a];
            for &Edge { to: b, .. } in out {
                let q = self.nodes[b as usize];
                if (q.z - p.z).abs() < Z_MERGE && !self.linked(b, a as u32) {
                    jobs.push((b, a as u32));
                }
            }
        }
        self.walk_jobs(world, &jobs, true);
    }

    /// Gives each ladder face a foot in front of it and a head where a climb up it comes to rest,
    /// linked where the bots' own steering proves the way, and links both to the graph around them.
    /// The flood's columns rarely line up with a ladder.
    fn link_ladders(&mut self, world: &CollisionWorld, hazards: &[BrushHull]) -> Vec<u32> {
        let faces: Vec<(Vec3, Vec3, Vec3)> = self
            .ladder_boxes
            .iter()
            .copied()
            .flat_map(|(lo, hi)| {
                let ext = hi - lo;
                let axis = if ext.x < ext.y { Vec3::X } else { Vec3::Y };
                [(lo, hi, axis), (lo, hi, -axis)]
            })
            .collect();
        let rungs = par_map(&faces, |&(lo, hi, n)| {
            rung(world, lo, hi, n).map(|r| (r, ladder_exits(world, r.1, n)))
        });
        let mut ends = Vec::new();
        let safe = |r: &(Vec3, Vec3, bool, bool)| {
            !deadly(world, hazards, r.0) && !deadly(world, hazards, r.1)
        };
        for ((foot, head, up, down), exits) in rungs.into_iter().flatten().filter(|(r, _)| safe(r))
        {
            let f = self.add(self.column(foot), foot);
            let h = self.add(self.column(head), head);
            if up {
                self.link(f, h);
            }
            if down {
                self.link(h, f);
            }
            ends.push(f);
            // A head perched on the ladder's top leads only to its exits' floor: walks across the
            // hatch from the perch arrive or fall by a few units.
            if exits.is_empty() {
                ends.push(h);
            }
            for (exit, back) in exits
                .into_iter()
                .filter(|&(e, _)| !deadly(world, hazards, e))
            {
                let e = self.add(self.column(exit), exit);
                self.link(h, e);
                if back {
                    self.link(e, h);
                }
                ends.push(e);
            }
        }
        // Each end to the nodes on its floor around it, each way walked.
        let mut jobs = Vec::new();
        for &e in &ends {
            let p = self.nodes[e as usize];
            let (cx, cy) = self.column(p);
            for dx in -2..=2 {
                for dy in -2..=2 {
                    for &m in self.columns.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                        let q = self.nodes[m as usize];
                        if m != e && (q.z - p.z).abs() < Z_MERGE {
                            jobs.extend([(e, m), (m, e)]);
                        }
                    }
                }
            }
        }
        self.walk_jobs(world, &jobs, false);
        ends
    }

    /// Links the `(a, b)` that a walk node to node arrives at. With `sidestep`, one that does not
    /// is tried [`SIDESTEP`] either side of `b`: a run pinned on a door frame can slide past. A
    /// walk proved only aside keeps that aim ([`Edge::aim`]); a jump's is [`Self::reprove_jumps`]'.
    fn walk_jobs(&mut self, world: &CollisionWorld, jobs: &[(u32, u32)], sidestep: bool) {
        let walked = par_map(jobs, |&(a, b)| {
            let to = self.nodes[b as usize];
            let from = self.nodes[a as usize];
            let across = (to - from).truncate().perp().normalize_or_zero() * SIDESTEP;
            let tries: &[f32] = if sidestep { &[0.0, 1.0, -1.0] } else { &[0.0] };
            tries.iter().find_map(|&k| {
                let target = to.truncate() + across * k;
                match walk_as(world, from, target, Some(to.z), Gait::Forward) {
                    Walked::Arrived(_, jumped) => Some((jumped, (k != 0.0).then_some(target))),
                    _ => None,
                }
            })
        });
        for (&(a, b), walked) in jobs.iter().zip(walked) {
            if let Some((jumped, aim)) = walked {
                self.link_as(a, b, jumped);
                if let (false, Some(aim), Some(e)) = (jumped, aim, self.edge_mut(a, b)) {
                    e.aim = Some(aim);
                }
            }
        }
    }
}

/// The `SURF_LADDER` brushes of the world, of every submodel linked where it spawned and of a world
/// clip (CoD2's, which keeps model 0's brushes out of [`CollisionWorld::brushes`]), as boxes.
/// Touching ones are merged: a tall ladder is often several brushes.
pub(super) fn ladders(world: &CollisionWorld) -> Vec<(Vec3, Vec3)> {
    let mut boxes: Vec<(Vec3, Vec3)> = world
        .brushes
        .iter()
        .filter(|b| b.surface_flags & vcod_common::collision::SURF_LADDER != 0)
        .filter(|b| world.model_in_place(b.model as usize))
        .filter_map(|b| {
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for &(n, d) in &b.planes {
                for i in 0..3 {
                    if n[i] == 1.0 {
                        hi[i] = d;
                    } else if n[i] == -1.0 {
                        lo[i] = -d;
                    }
                }
            }
            lo.cmple(hi).all().then_some((lo, hi))
        })
        .chain(world.world_clip_ladders())
        .collect();
    let mut merged = true;
    while merged {
        merged = false;
        'outer: for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                let (a, b) = (boxes[i], boxes[j]);
                if (a.0 - 2.0).cmple(b.1).all() && (b.0 - 2.0).cmple(a.1).all() {
                    boxes[i] = (a.0.min(b.0), a.1.max(b.1));
                    boxes.swap_remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
    }
    boxes
}

/// A ladder face's `(foot, head, up, down)`: a body settled in front of the face with normal `n`,
/// and where a climb from there rests a few steps past the top. `up` and `down`: whether the bots'
/// steering between the two arrives (`Bot::steer`).
fn rung(world: &CollisionWorld, lo: Vec3, hi: Vec3, n: Vec3) -> Option<(Vec3, Vec3, bool, bool)> {
    let mid = (lo + hi) * 0.5;
    let half = (hi - lo).dot(n.abs()) * 0.5;
    let front = mid.truncate() + n.truncate() * (half + 16.0);
    let side = glam::Vec2::new(-n.y, n.x);
    let probe = body(lo, 0.0);
    // A ladder brush often runs on below the floor, and a wall can crowd one edge of it: the drop
    // starts at the first height a body fits, the middle first, then up to 16 units aside.
    let start = (1..=FOOT_TRIES)
        .map(|i| lo.z + 16.0 * i as f32)
        .take_while(|&z| z < hi.z)
        .flat_map(|z| [0.0, -8.0, 8.0, -16.0, 16.0].map(|s| (front + side * s).extend(z)))
        .find(|&p| !world.box_trace(p, p, probe.mins(), probe.maxs()).startsolid)?;
    // Dropped facing away, or an airborne grab would hang it on the face.
    let foot = settle(world, start, (n.y).atan2(n.x).to_degrees())?;
    if foot.z < lo.z - 48.0 || under_ground(world, foot) {
        return None;
    }
    let yaw = (-n.y).atan2(-n.x).to_degrees();
    let mut ps = body(foot, yaw);
    let mut sim = Sim::default();
    let mut climbed = false;
    let mut top: Option<Vec3> = None;
    for _ in 0..LADDER_TICKS {
        let pitch = if ps.on_ladder { -LADDER_PITCH } else { 0.0 };
        // A few steps in past the lip, then the keys come up and it stands.
        let forward = match top {
            Some(t) if (ps.origin - t).truncate().length() >= LADDER_STEP_IN => 0,
            _ => 127,
        };
        let cmd = UserCmd {
            forward,
            angles: [(pitch * ANGLE2SHORT) as i32, (yaw * ANGLE2SHORT) as i32, 0],
            ..NULL_USERCMD
        };
        sim.tick(world, &mut ps, &cmd);
        climbed |= ps.on_ladder;
        if top.is_none() && climbed && ps.on_ground && ps.origin.z > foot.z + 48.0 {
            top = Some(ps.origin);
        }
        // Stopped past the top, or pinned at the lip against whatever
        // stands beyond it.
        if top.is_some() && ps.on_ground && ps.velocity.length() < 1.0 {
            break;
        }
    }
    top?;
    if !ps.on_ground || under_ground(world, ps.origin) {
        return None;
    }
    let head = ps.origin;
    let arrives = |from: Vec3, to: Vec3, gait| {
        matches!(
            walk_as(world, from, to.truncate(), Some(to.z), gait),
            Walked::Arrived(_, false)
        )
    };
    let up = arrives(foot, head, Gait::Forward);
    // From rest too: off a head beside the rungs' top a running start carries the body out of their
    // reach before it has dropped the 8 under the top they hold from.
    let down = arrives(head, foot, Gait::Creep)
        || matches!(
            walk_with(
                world,
                head,
                Some(Vec3::ZERO),
                foot.truncate(),
                Some(foot.z),
                Gait::Creep
            ),
            Walked::Arrived(_, false)
        );
    (up || down).then_some((foot, head, up, down))
}

/// Whether a body at `p` stands on a ladder brush's top alone: a plate that comes up through a
/// hatch holds it on a 1-unit edge over the hole.
fn perched(world: &CollisionWorld, p: Vec3) -> bool {
    let ps = body(p, 0.0);
    let t = world.box_trace(p + Vec3::Z, p - Vec3::Z, ps.mins(), ps.maxs());
    t.fraction < 1.0
        && t.surface_flags & vcod_common::collision::SURF_LADDER != 0
        && !footed(world, p)
}

/// How far aside of a node [`deadly`] stands a body: a bot that stops on a node coasts some 20
/// units past it.
const BRINK: f32 = 16.0;

/// Whether no node may stand at `q`: a standing body there touches one of `hazards`, or one
/// [`BRINK`] units aside comes to rest in one. A bot that stops or turns on such a brink falls or
/// slides in.
fn deadly(world: &CollisionWorld, hazards: &[BrushHull], q: Vec3) -> bool {
    use vcod_common::pmove::STEPSIZE;
    if hazard(hazards, q) {
        return true;
    }
    let ways = || {
        (0..8).map(|i| {
            let a = (i as f32 * 45.0).to_radians();
            Vec3::new(a.cos(), a.sin(), 0.0)
        })
    };
    // Cheap first: a floor more than a step down in one within a slide's
    // reach, however little the fall.
    let near = || {
        ways().any(|dir| {
            [32.0, 48.0].iter().any(|&r| {
                let top = q + dir * r + Vec3::Z * STEPSIZE;
                let down = top - Vec3::Z * (STEPSIZE + falls().min);
                let t = world.point_trace(top, down, MASK_PLAYERSOLID, false);
                t.endpos.z < q.z - STEPSIZE && hazard(hazards, t.endpos)
            })
        })
    };
    !hazards.is_empty()
        && near()
        && ways().any(|dir| {
            settle(world, q + dir * BRINK, 0.0).is_some_and(|rest| hazard(hazards, rest))
        })
}

/// Whether a standing body fits at `p`: a crouched jump's rest on a
/// window's sill, where it cannot stand, is no node; a walk from a node
/// starts standing.
pub(super) fn stands(world: &CollisionWorld, p: Vec3) -> bool {
    let ps = body(p, 0.0);
    !world.box_trace(p, p, ps.mins(), ps.maxs()).startsolid
}

/// Whether a body standing at `p` has ground right under its middle, not
/// a ladder's: the floor beside a hatch, not the hole's rim.
fn footed(world: &CollisionWorld, p: Vec3) -> bool {
    let down = p - Vec3::Z * vcod_common::pmove::STEPSIZE;
    let t = world.point_trace(p + Vec3::Z, down, MASK_PLAYERSOLID, false);
    t.fraction < 1.0 && t.surface_flags & vcod_common::collision::SURF_LADDER == 0
}

/// Where a [`perched`] ladder head walks off along the face onto its own floor with ground under
/// its middle ([`footed`]): `(exit, back)`, `back` when the walk back to the head arrives too.
/// Empty for a head not perched.
fn ladder_exits(world: &CollisionWorld, head: Vec3, n: Vec3) -> Vec<(Vec3, bool)> {
    if !perched(world, head) {
        return Vec::new();
    }
    let side = glam::Vec2::new(-n.y, n.x);
    [side, -side]
        .into_iter()
        .filter_map(|dir| {
            EXIT_STEPS.iter().find_map(|&d| {
                let to = head.truncate() + dir * d;
                match walk_as(world, head, to, Some(head.z), Gait::Forward) {
                    Walked::Arrived(p, false) if footed(world, p) => Some(p),
                    _ => None,
                }
            })
        })
        .filter(|&p| !under_ground(world, p))
        .map(|p| {
            let back = walk_as(world, p, head.truncate(), Some(head.z), Gait::Forward);
            (p, matches!(back, Walked::Arrived(_, false)))
        })
        .collect()
}

/// How far along the face a perched head's exit is looked for.
const EXIT_STEPS: [f32; 3] = [24.0, 32.0, 48.0];

/// Heights, 16 units apart from the ladder's bottom, a foot's drop is
/// tried from.
const FOOT_TRIES: usize = 6;

/// How far a climb walks on past the top of a ladder before it stops.
const LADDER_STEP_IN: f32 = 24.0;

/// Whether a body at `p` has no floor under its middle within `deep`.
fn hangs(world: &CollisionWorld, p: Vec3, deep: f32) -> bool {
    world
        .point_trace(p + Vec3::Z, p - Vec3::Z * deep, MASK_PLAYERSOLID, false)
        .fraction
        >= 1.0
}

/// Whether `q` stands on a beam over a fall that kills ([`deadly_fall`]):
/// a floor point 32 units off it on both sides of one of four axes has
/// nothing under it within that fall.
fn on_a_beam(world: &CollisionWorld, q: Vec3) -> bool {
    let open = |d: Vec3| {
        let top = q + d * 32.0 + Vec3::Z * 16.0;
        world
            .point_trace(
                top,
                top - Vec3::Z * (16.0 + deadly_fall()),
                MASK_PLAYERSOLID,
                false,
            )
            .fraction
            >= 1.0
    };
    (0..4).any(|i| {
        let a = (i as f32 * 45.0).to_radians();
        let d = Vec3::new(a.cos(), a.sin(), 0.0);
        open(d) && open(-d)
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A floor across a gap from the one the stairs lead to, both 64 over the ground.
    #[test]
    fn a_goal_across_a_gap_is_flooded_and_leapt_to() {
        let stair = |i: i32| {
            let (x, z) = (-228.0 + 32.0 * i as f32, 16.0 * (i + 1) as f32);
            (Vec3::new(x, -80.0, 0.0), Vec3::new(x + 32.0, 80.0, z))
        };
        let mut boxes: Vec<_> = (0..4).map(stair).collect();
        boxes.push((Vec3::new(-100.0, -80.0, 0.0), Vec3::new(10.0, 80.0, 64.0)));
        boxes.push((Vec3::new(50.0, -80.0, 0.0), Vec3::new(200.0, 80.0, 64.0)));
        let world = vcod_common::collision::test_world(&boxes);
        let zone = ([80.0, -80.0, 84.0], [180.0, 80.0, 114.0]);
        let build = |goals: &[_], lip| {
            let seeds = [[-300.0, 0.0, 0.125], [0.0, 200.0, 0.125]];
            NavGraph::build_opts(
                &world,
                &seeds,
                &[],
                goals,
                &[],
                MoveRules::Uo,
                None,
                None,
                lip,
            )
        };
        let held = |g: &NavGraph| {
            let from = g.nearest([-300.0, 0.0, 0.0]).unwrap();
            (0..g.nodes.len() as u32)
                .any(|n| in_zone(g.nodes[n as usize], zone.0, zone.1) && g.reaches(from, n))
        };
        assert!(!held(&build(&[], true)));
        assert!(held(&build(&[zone], true)));
        // Bots that read no lip get no level leap.
        assert!(!held(&build(&[zone], false)));
    }

    /// The stair opens between two lattice lines, so only its way down was walked.
    #[test]
    fn arnhems_upstairs_radio_is_walked_to() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let entry = fs.resolve_map("mp_arnhem").unwrap();
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        let g = NavGraph::build(&world, MoveRules::Uo);
        let street = g.nearest([-2071.0, 48.0, 48.0]).unwrap();
        let radio = g.nearest([-1939.0, 251.0, 212.0]).unwrap();
        assert!(g.nodes[radio as usize].z > 200.0);
        assert!(g.reaches(street, radio));
    }

    /// The probe's climbs all lead 128 on: over the floor a mantle edge, at the box the climb a
    /// jump onto it turns into.
    #[test]
    fn a_climb_whose_fall_hurts_is_risky() {
        let step = (Vec3::new(300.0, -64.0, 0.0), Vec3::new(400.0, 64.0, 30.0));
        let world = vcod_common::collision::test_world(&[step]);
        let risky = |fall: f32| {
            let probe = MantleProbe::new(Sources::Cod4, &(), move |_, from, _| {
                Some(Landing {
                    at: from + Vec3::X * 128.0,
                    fall,
                })
            });
            let g = NavGraph::build_opts(
                &world,
                &[[0.0, 0.0, 0.125], [256.0, 0.0, 0.125]],
                &[],
                &[],
                &[],
                MoveRules::Uo,
                Some(&probe),
                None,
                true,
            );
            let [a, b] = [0.0, 128.0].map(|x| g.nearest([x, 0.0, 0.0]).unwrap());
            assert!(g.has(a, b, |e| e.mantle));
            let jumps: Vec<bool> = (g.edges_where(|e| e.jump))
                .map(|(a, b)| g.has(a, b, |e| e.risky))
                .collect();
            assert!(!jumps.is_empty());
            assert!(jumps.iter().all(|&r| r == jumps[0]), "{jumps:?}");
            [g.has(a, b, |e| e.risky), jumps[0]]
        };
        assert_eq!(risky(falls().min + 1.0), [true; 2]);
        assert_eq!(risky(falls().min - 1.0), [false; 2]);
    }

    /// A door frame whose jamb stands 4 units into the line between two nodes: a body run node to
    /// node pins on it, one run at [`SIDESTEP`] aside slides past.
    pub(in crate::nav) fn door_jamb() -> (CollisionWorld, Vec3, Vec3) {
        let world = vcod_common::collision::test_world(&[
            (Vec3::new(40.0, -200.0, 0.0), Vec3::new(48.0, -4.0, 128.0)),
            (Vec3::new(40.0, 64.0, 0.0), Vec3::new(48.0, 200.0, 128.0)),
        ]);
        (
            world,
            Vec3::new(0.0, 10.0, 0.125),
            Vec3::new(96.0, 12.0, 0.125),
        )
    }

    /// [`NavGraph::link_back`]'s edge through [`door_jamb`] keeps the aim
    /// its walk arrived at.
    #[test]
    fn a_walk_linked_back_only_aside_of_its_far_node_keeps_the_aim() {
        let (world, a, b) = door_jamb();
        let walks = |t: glam::Vec2| {
            matches!(
                walk_as(&world, a, t, Some(b.z), Gait::Forward),
                Walked::Arrived(_, false)
            )
        };
        assert!(!walks(b.truncate()), "node to node");
        let mut g = NavGraph::from_parts(vec![a, b], vec![vec![], vec![0]]);
        g.link_back(&world);
        assert!(g.has(0, 1, |e| !e.jump), "linked back");
        let aim = g.aim(0, 1);
        assert!(
            (aim.distance(b.truncate()) - SIDESTEP).abs() < 0.01,
            "aimed aside: {aim}"
        );
        assert!(walks(aim));
    }

    /// The walk down to the ridge node falls to the hold from 4 units aside; the level hull floor's
    /// walks do not.
    #[test]
    fn a_walk_down_beside_a_deadly_fall_that_misses_from_aside_is_risky() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let roof = g.nearest([3514.0, -283.0, 623.0]).unwrap();
        let ridge = g.nearest([3496.0, -318.0, 611.0]).unwrap();
        assert!(g.linked(roof, ridge));
        assert!(g.has(roof, ridge, |k| k.risky));
        let hull = g.nearest([3839.6, -611.7, 54.125]).unwrap();
        let below = g.nearest([3875.0, -578.4, 27.13]).unwrap();
        assert!(g.linked(hull, below));
        assert!(!g.has(hull, below, |k| k.risky));
    }

    /// The crow's nest exits land 527 down only by a grab of the rungs; the head's own way down the
    /// rungs is safe.
    #[test]
    fn a_drop_that_kills_but_for_the_rungs_is_risky() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let node = |p: [f32; 3]| g.nearest(p).unwrap();
        let below = node([4929.0, 68.0, 692.125]);
        for exit in [[4963.9, 35.5, 1219.125], [4963.9, 92.5, 1219.125]] {
            let exit = node(exit);
            assert!(g.linked(exit, below));
            assert!(g.has(exit, below, |k| k.risky));
        }
        let (head, foot) = (
            node([4963.9, 64.0, 1219.125]),
            node([4959.0, 64.0, 692.125]),
        );
        assert!(g.linked(head, foot));
        assert!(!g.has(head, foot, |k| k.risky));
    }

    /// The rail drops onto the spar, a beam over the deck; its drops back onto the head's floor are
    /// safe.
    #[test]
    fn a_drop_off_a_perch_onto_a_beam_is_risky() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let node = |p: [f32; 3]| g.nearest(p).unwrap();
        let (rail, spar) = (
            node([4928.5, 60.8, 1254.125]),
            node([4888.3, 64.6, 1211.65]),
        );
        assert!(g.perches.contains(&rail));
        assert!(g.linked(rail, spar));
        assert!(g.has(rail, spar, |k| k.risky));
        assert!(!g.safe[spar as usize]);
        let floor = node([4963.9, 35.5, 1219.125]);
        assert!(g.linked(rail, floor));
        assert!(!g.has(rail, floor, |k| k.risky));
    }

    /// The tops stand 0.875 under the ceiling; the other step, 1.875 under its own, keeps its jump.
    #[test]
    fn a_jump_up_under_a_ceiling_a_step_cannot_clear_is_dropped() {
        let Some(world) = map_world("mp_rocket") else {
            return;
        };
        let g = graph_for("mp_rocket", &world);
        let node = |p: [f32; 3]| g.nearest(p).unwrap();
        for top in [
            [9216.8, 5904.1, 371.125],
            [9264.1, 5908.8, 371.125],
            [9175.4, 6000.2, 371.125],
        ] {
            let top = node(top);
            assert!(
                g.edges_where(|e| e.jump).all(|(_, b)| b != top),
                "{}",
                g.nodes[top as usize]
            );
        }
        let (foot, step) = (
            node([10563.8, 5280.0, 160.125]),
            node([10512.1, 5280.0, 207.125]),
        );
        assert!(g.has(foot, step, |k| k.jump));
    }

    #[test]
    fn carentans_spawns_reach_each_other() {
        let Some(fs) = vcod_common::testing::stock_maps_fs() else {
            return;
        };
        let entry = fs
            .resolve_map("mp_carentan")
            .expect("mp_carentan in the paks");
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        let g = graph_for("mp_carentan", &world);
        let on: Vec<u32> = world
            .spawn_points
            .iter()
            .filter_map(|s| g.nearest(*s))
            .collect();
        assert_eq!(on.len(), world.spawn_points.len(), "a spawn off the graph");
        let comp = g.components();
        let mut count = std::collections::BTreeMap::new();
        for n in &on {
            *count.entry(comp[*n as usize]).or_insert(0) += 1;
        }
        let most = count.values().max().copied().unwrap_or(0);
        assert!(
            most * 100 >= on.len() * 95,
            "only {most} of {} spawns in one component",
            on.len()
        );
    }

    /// The climb under the mast's spar is up only: a creep back off its edge is 40 units out before
    /// it has dropped the 8 under the plate the ladder box needs.
    #[test]
    fn ships_ladders_are_climbed_both_ways() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let entry = fs
            .resolve_map("mp_ship")
            .expect("a stock map every install ships");
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        let boxes = ladders(&world.collision);
        for (at, n, foot_z, head_z, want_down) in [
            ([5872.5, 47.0], Vec3::X, 352.125, 480.125, true),
            ([3711.5, 56.0], -Vec3::X, 760.125, 992.125, true),
            ([3792.5, 65.0], Vec3::X, 304.125, 616.125, true),
            // The hold's 560-unit ladder, the mast's under a spar, a crow's nest.
            ([4332.0, -77.5], -Vec3::Y, 56.125, 615.125, true),
            ([3675.0, -86.5], -Vec3::Y, 896.125, 1147.125, true),
            ([4975.5, 64.0], -Vec3::X, 692.125, 1219.125, true),
            // A brush running on below the floor, a wall crowding one edge.
            ([6487.0, 324.5], Vec3::Y, 80.125, 216.125, true),
            ([3600.5, -119.0], Vec3::X, 760.125, 896.125, true),
        ] {
            let &(lo, hi) = boxes
                .iter()
                .find(|(lo, hi)| (0..2).all(|i| lo[i] <= at[i] && at[i] <= hi[i]))
                .unwrap_or_else(|| panic!("no ladder at {at:?}"));
            let (foot, head, up, down) =
                rung(&world.collision, lo, hi, n).unwrap_or_else(|| panic!("{at:?}: no rung"));
            assert!((foot.z - foot_z).abs() < 1.0, "{at:?}: foot {foot}");
            assert!((head.z - head_z).abs() < 1.0, "{at:?}: head {head}");
            assert!(up && down == want_down, "{at:?}: up {up} down {down}");
            assert!(
                rung(&world.collision, lo, hi, -n).is_none(),
                "{at:?}: the back"
            );
        }
    }

    /// A 1.1 stock map's world; `None` at a UO install, where the base
    /// install's pass ran the same map (`stock_maps_fs`).
    pub(in crate::nav) fn map_world(map: &str) -> Option<crate::world::World> {
        let fs = vcod_common::testing::stock_maps_fs()?;
        let data = vcod_common::testing::stock_file(&fs, &format!("maps/mp/{map}.bsp"));
        let bsp = vcod_common::bsp::parse(&data).unwrap();
        Some(crate::world::World::from_bsp(&bsp, Some(&fs)))
    }

    /// The walks across the gaps hold on the node's line and fall in from 12 units aside; those
    /// along the crates do not.
    #[test]
    fn a_walk_over_a_gap_that_falls_in_aside_is_risky() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let risky = |a: [f32; 3], b: [f32; 3]| {
            let (a, b) = (g.nearest(a).unwrap(), g.nearest(b).unwrap());
            let e = g.edge(a, b).expect("an edge");
            assert!(!e.jump, "{} > {}", g.nodes[a as usize], g.nodes[b as usize]);
            e.risky
        };
        assert!(risky([2816.0, 510.0, 400.0], [2784.0, 476.0, 415.0]));
        assert!(risky([2880.0, 512.0, 400.0], [2908.0, 480.0, 400.0]));
        assert!(risky([2880.0, -384.0, 400.0], [2908.0, -352.0, 400.0]));
        assert!(!risky([2816.0, 510.0, 400.0], [2816.0, 539.0, 400.0]));
        assert!(!risky([2784.0, 447.0, 415.0], [2784.0, 476.0, 415.0]));
    }

    /// The flood's back down toward the ledge column's centre lands beside the node there, and no
    /// walk from the one to the other lands.
    #[test]
    fn a_drop_beside_a_node_off_its_columns_centre_is_walked_to_the_node() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let node = |p: [f32; 3]| {
            g.nearest(p)
                .filter(|&n| g.nodes[n as usize].distance(Vec3::from(p)) < 1.0)
                .unwrap_or_else(|| panic!("no node at {p:?}"))
        };
        let ledge = node([3685.5, -354.3, 400.125]);
        let north = node([3647.9, -316.9, 618.5]);
        let west = node([3647.0, -352.9, 611.125]);
        assert!(!g.linked(north, ledge), "from the north");
        assert!(g.linked(west, ledge), "from the west");
        assert!(g.has(west, ledge, |k| k.risky), "missed from 4 units south");
    }

    /// The sea, 80 under the quays, kills at a touch: a quay's lip, a mooring post and the steep
    /// bank beside are brinks.
    #[test]
    fn no_node_stands_on_the_brink_of_deadly_water() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let entry = fs.resolve_map("mp_sicily").unwrap();
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        let brink = |p: [f32; 3]| deadly(&world.collision, &world.hazards, p.into());
        for p in [
            [910.0, 1102.0, 632.125],
            [-6912.0, 3936.0, 640.125],
            [668.0, 767.0, 610.0],
        ] {
            assert!(brink(p), "{p:?}");
        }
        for p in [[862.0, 1056.0, 632.125], [720.0, 912.0, 640.125]] {
            assert!(!brink(p), "{p:?}");
        }
    }

    /// The climb's head stands on the ladder plate's 1-unit top over the hole; the mast's own top
    /// has no exit.
    #[test]
    fn a_head_perched_on_a_ladder_plate_exits_along_the_face() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let w = &world.collision;
        let hatch = Vec3::new(3704.8699, 56.0, 992.125);
        assert!(perched(w, hatch));
        let exits = ladder_exits(w, hatch, -Vec3::X);
        assert_eq!(exits.len(), 2, "{exits:?}");
        for (p, back) in exits {
            assert!(back && footed(w, p) && (p.z - hatch.z).abs() < 1.0, "{p}");
            assert!((p.y - hatch.y).abs() > 24.0, "{p}");
        }
        let mast = Vec3::new(3675.0, -101.12528, 1145.126);
        assert!(perched(w, mast) && ladder_exits(w, mast, -Vec3::Y).is_empty());
        // A head on a deck is no perch.
        let deck = Vec3::new(3751.1277, 65.0, 616.125);
        assert!(!perched(w, deck) && ladder_exits(w, deck, Vec3::X).is_empty());
    }

    /// The allied `bas` bunker is left by the ladders in its base's `*4`, not the world's: none is
    /// left once a breach unlinks it.
    #[test]
    fn italys_allied_bunker_ladders_are_its_bases() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let entry = fs.resolve_map("mp_italy").unwrap();
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        let inside = |b: &(Vec3, Vec3)| {
            b.0.x >= 6436.0 && b.1.x <= 6876.0 && b.0.y >= -2844.0 && b.1.y <= -2404.0
        };
        let climbs = |world: &CollisionWorld| {
            with_rules(MoveRules::Uo, || {
                ladders(world)
                    .into_iter()
                    .filter(inside)
                    .flat_map(|(lo, hi)| [Vec3::Y, -Vec3::Y].map(|n| rung(world, lo, hi, n)))
                    .flatten()
                    .filter(|(foot, head, up, _)| *up && foot.z < -700.0 && head.z > foot.z + 100.0)
                    .count()
            })
        };
        assert_eq!(climbs(&world.collision), 2);
        world.collision.set_model_linked(4, false);
        assert_eq!(climbs(&world.collision), 0);
    }

    /// CoD4's worlds know a ladder by the clip map alone, with brush entities beside it or not.
    #[test]
    fn a_cod4_clip_maps_ladder_is_climbed() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        use crate::nav::cod4;
        let zones = crate::game::cod4::Cod4Zones::load(&install, "mp_crash").unwrap();
        let brush = crate::game::cod4::clip::Brush4 {
            entity: 900,
            model: 1,
            origin: Vec3::splat(-9000.0),
            angles: Vec3::ZERO,
        };
        for brushes in [Vec::new(), vec![brush]] {
            let clip = zones.clip.clone().unwrap();
            let world = cod4::bot_world(clip, &zones.map.entities, brushes);
            let climbs = cod4::moving(|| {
                let faces = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y];
                ladders(&world.collision)
                    .into_iter()
                    .flat_map(|(lo, hi)| faces.map(|n| rung(&world.collision, lo, hi, n)))
                    .flatten()
                    .count()
            });
            assert!(climbs > 0);
        }
    }

    /// The pit is walled close on every side; out on the slot's floor a walk arrives.
    #[test]
    fn cassinos_pit_has_no_walk_out() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let entry = fs.resolve_map("mp_cassino").unwrap();
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        with_rules(MoveRules::Uo, || {
            let g = crate::nav::graph_for("mp_cassino", &world);
            let start = |p: Vec3| {
                g.walkable_start(&world.collision, p, None, &|_| true)
                    .map(|s| s.1)
            };
            assert_eq!(start(Vec3::new(875.6, -783.8, 64.125)), Some(None));
            assert_eq!(start(Vec3::new(912.0, -730.0, 64.125)), Some(Some(false)));
        });
    }

    /// The jumps up the face land only from their foot node; walked edges reach the row by its east
    /// end.
    #[test]
    fn the_shaky_jumps_up_pavlovs_slope_are_dropped() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let entry = fs.resolve_map("mp_pavlov").unwrap();
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        world.collision.unlink_script_brushes(&bsp.entities, "re");
        with_rules(MoveRules::Uo, || {
            let g = crate::nav::graph_for("mp_pavlov", &world);
            let slope = |p: Vec3| {
                (-8800.0..-8690.0).contains(&p.x)
                    && (10130.0..10160.0).contains(&p.y)
                    && p.z < -30.0
            };
            let row = |p: Vec3| {
                (-8800.0..-8690.0).contains(&p.x)
                    && (10075.0..10120.0).contains(&p.y)
                    && p.z > -25.0
            };
            let up_the_face = g
                .edges_where(|e| e.jump)
                .filter(|&(a, b)| slope(g.nodes[a as usize]) && row(g.nodes[b as usize]))
                .collect::<Vec<_>>();
            assert!(up_the_face.is_empty(), "{up_the_face:?}");
            let on = |p: [f32; 3], ok: &dyn Fn(Vec3) -> bool| {
                g.nearest(p)
                    .filter(|&n| ok(g.nodes[n as usize]))
                    .unwrap_or_else(|| panic!("no node at {p:?}"))
            };
            let foot = on([-8740.0, 10144.0, -42.7], &slope);
            let top = on([-8740.0, 10108.0, -20.0], &row);
            assert!(g.path(foot, top).is_some());
        });
    }

    /// The edge runs a unit past a corner of the roof's dent; it goes only where walked edges lead
    /// round the dent's south side.
    #[test]
    fn the_walks_past_cassinos_roof_dent_are_dropped_for_the_way_round() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let entry = fs.resolve_map("mp_cassino").unwrap();
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        world.collision.unlink_script_brushes(&bsp.entities, "tdm");
        let w = &world.collision;
        with_rules(MoveRules::Uo, || {
            let roof = [
                [4938.0, -1393.0],
                [4991.0, -1440.0],
                [4895.0, -1433.0],
                [4944.0, -1433.0],
            ]
            .map(|[x, y]| settle(w, Vec3::new(x, y, 303.125), 0.0).unwrap());
            assert!(roof.iter().all(|p| (p.z - 303.125).abs() < 1.0), "{roof:?}");
            // 0 and 1 the dent's edge, 0 - 2 - 3 - 1 the way round.
            let out = vec![vec![1, 2], vec![0, 3], vec![0, 3], vec![2, 1]];
            let mut g = NavGraph::from_parts(roof.to_vec(), out);
            g.drop_shaky_walks(w);
            assert!(!g.linked(0, 1) && !g.linked(1, 0));
            for (a, b) in [(0, 2), (2, 0), (2, 3), (3, 2), (3, 1), (1, 3)] {
                assert!(g.linked(a, b), "{a} to {b}");
            }
            let mut g = NavGraph::from_parts(roof[..2].to_vec(), vec![vec![1], vec![0]]);
            g.drop_shaky_walks(w);
            assert!(g.linked(0, 1) && g.linked(1, 0), "no way round");
        });
    }

    /// The walks between the deck at 352 and the 320 ledge cross a shaft 296 deep. One down beside
    /// the shaft, the back down the rungs and a shaft too shallow to hurt do not.
    #[test]
    fn a_walk_across_a_ladders_shaft_is_over_it() {
        let mut g = NavGraph::from_parts(Vec::new(), Vec::new());
        // The rungs' brush, from the floor at 56 up to the deck at 352.
        g.ladder_boxes = vec![(
            Vec3::new(3353.0, 496.0, 56.0),
            Vec3::new(3354.0, 520.0, 352.0),
        )];
        let hurts = FallHeights::COD1.min;
        let head = Vec3::new(3359.0, 512.0, 352.0);
        let ledge = Vec3::new(3399.0, 508.0, 320.0);
        assert!(g.over_a_shaft(head, ledge, hurts), "onto the ledge");
        assert!(g.over_a_shaft(ledge, head, hurts), "back up");
        let beside = Vec3::new(3399.0, 560.0, 320.0);
        assert!(
            !g.over_a_shaft(Vec3::new(3359.0, 560.0, 352.0), beside, hurts),
            "beside"
        );
        let foot = Vec3::new(3391.0, 547.0, 56.0);
        assert!(!g.over_a_shaft(head, foot, hurts), "the back down");
        g.ladder_boxes[0].0.z = 120.0;
        assert!(!g.over_a_shaft(head, ledge, hurts), "a shallow shaft");
    }
}
