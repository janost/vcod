//! Guard posts: where a team's bots stand round an objective they guard,
//! hold or wait at. The driver
//! surveys an objective once per graph ([`survey`]): the graph nodes round
//! it with a line to it, each scored by how many of the ways in
//! ([`Survey::approaches`]) a crouched body there hides from. Once a tick,
//! before any bot thinks, it deals each side's guards of one objective
//! posts apart from each other ([`assign_by`]) and moves each on to another
//! after a spell there. The brain walks to its post and holds it
//! ([`super::BotView::guard_post`]).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::Arc;
use vcod_common::fguard;

use glam::Vec3;

use crate::nav::NavGraph;

/// What a bot guards, as the brain names it ([`super::Bot::guard_anchor`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    /// A ring round `at`, `inner` to `outer` across, with a line to `at`.
    Ring {
        at: [f32; 3],
        inner: f32,
        outer: f32,
    },
    /// Inside a zone's bounds, [`super::SITE_MARGIN`] in: a domination
    /// flag, a capture goal. `stand` is the zone's own stand.
    Zone {
        mins: [f32; 3],
        maxs: [f32; 3],
        stand: [f32; 3],
    },
    /// Within `radius` across and `height` up or down of a radio.
    Radio {
        at: [f32; 3],
        radius: f32,
        height: f32,
        stand: [f32; 3],
    },
}

/// What the survey cache and the deal key on: an anchor's bits, the band
/// its outposts were made in, and whether the guard holds an outpost.
/// Fields are compared in order, as the words of the old flat key were.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    /// The kind (1.0 ring, 2.0 zone, 3.0 radio) and its fields, as f32 bits.
    anchor: [u32; 8],
    /// A band other than [`OUT_BAND`]'s `far_max` bits, 0 for it.
    band: u32,
    hold: Hold,
}

/// Where a guard keyed on an anchor stands: round it or at an outpost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Hold {
    #[default]
    Inner,
    Outer,
    /// On the circuit of the posts round it ([`deal_circuit`]).
    Circuit,
    /// On the outpost with a line to a planted bomb ([`bomb_line`]).
    Line,
}

const RING: f32 = 1.0;
const ZONE: f32 = 2.0;
const RADIO: f32 = 3.0;

impl Key {
    /// Round the anchor, an outpost or the circuit (`bot_match`'s still split).
    #[cfg(any(test, feature = "testing"))]
    pub fn hold(&self) -> Hold {
        self.hold
    }

    /// The point of a [`Anchor::Ring`]'s key, `None` for another kind.
    fn ring_at(&self) -> Option<[f32; 3]> {
        let f = |i: usize| f32::from_bits(self.anchor[i]);
        (f(0) == RING).then(|| [f(1), f(2), f(3)])
    }
}

impl Anchor {
    pub fn key(&self) -> Key {
        let mut k = [0u32; 8];
        let mut put = |i: usize, v: f32| k[i] = v.to_bits();
        match *self {
            Anchor::Ring { at, inner, outer } => {
                put(0, RING);
                (0..3).for_each(|i| put(1 + i, at[i]));
                put(4, inner);
                put(5, outer);
            }
            Anchor::Zone { mins, maxs, .. } => {
                put(0, ZONE);
                (0..3).for_each(|i| put(1 + i, mins[i]));
                (0..3).for_each(|i| put(4 + i, maxs[i]));
            }
            Anchor::Radio {
                at, radius, height, ..
            } => {
                put(0, RADIO);
                (0..3).for_each(|i| put(1 + i, at[i]));
                put(4, radius);
                put(5, height);
            }
        }
        Key {
            anchor: k,
            band: 0,
            hold: Hold::Inner,
        }
    }

    /// The point a post looks at and the survey floods from.
    pub fn centre(&self) -> [f32; 3] {
        match *self {
            Anchor::Ring { at, .. } | Anchor::Radio { at, .. } => at,
            Anchor::Zone { stand, .. } => stand,
        }
    }

    /// Where the flood starts: a ring's point may stand in the air (a
    /// bomb's trigger, a radio), a zone's stand is a node.
    fn start(&self) -> [f32; 3] {
        match *self {
            Anchor::Ring { at, .. } => at,
            Anchor::Zone { stand, .. } | Anchor::Radio { stand, .. } => stand,
        }
    }

    /// The anchor's reach across, which the ways in lie beyond.
    fn reach(&self) -> f32 {
        match *self {
            Anchor::Ring { outer, .. } => outer,
            Anchor::Zone { mins, maxs, .. } => 0.5 * (maxs[0] - mins[0]).hypot(maxs[1] - mins[1]),
            Anchor::Radio { radius, .. } => radius,
        }
    }

    /// Whether feet at `n` stand where the anchor asks.
    fn holds(&self, n: Vec3) -> bool {
        match *self {
            Anchor::Ring { at, inner, outer } => {
                let d = (n - Vec3::from(at)).truncate().length();
                d >= inner && d <= outer && (n.z - at[2]).abs() < RING_RISE
            }
            Anchor::Zone { mins, maxs, .. } => {
                (0..2).all(|i| {
                    n[i] >= mins[i] + super::SITE_MARGIN && n[i] <= maxs[i] - super::SITE_MARGIN
                }) && n.z <= maxs[2]
                    && n.z + super::PLAYER_HEIGHT >= mins[2]
            }
            Anchor::Radio {
                at, radius, height, ..
            } => (n - Vec3::from(at)).truncate().length() < radius && (n.z - at[2]).abs() < height,
        }
    }
}

/// A ring's post stands no more than this above or below its point.
const RING_RISE: f32 = 160.0;
/// A post is reached along the graph within this many times its distance
/// across from the anchor (plus a grid cell): one behind a wall with the
/// way round it far off is no post of this objective.
const WALK_SLACK: f32 = 1.6;
/// Kept candidates stand at least this far apart.
const THIN: f32 = 40.0;
/// At most this many candidates per anchor, nearest along the graph first.
const MAX_POSTS: usize = 48;
/// The ways in: nodes this far past the anchor's reach along the graph,
/// the one nearest [`APPROACH_AT`] past it in each of [`SECTORS`] bearings.
const APPROACH_NEAR: f32 = 200.0;
const APPROACH_FAR: f32 = 700.0;
const APPROACH_AT: f32 = 400.0;
const SECTORS: usize = 8;
/// A standing eye, a crouched eye and a crouched chest over the feet.
const EYE_STAND: f32 = vcod_common::pmove::VIEW_STAND;
const EYE_CROUCH: f32 = 40.0;
const CHEST_CROUCH: f32 = EYE_CROUCH * (2.0 / 3.0);
/// A ring's post sees this high over its point: a planted bomb's or a
/// site's chest-high middle.
const SIGHT_RISE: f32 = 40.0;

/// A post: the feet (a graph node), the share of the ways in a crouched
/// body there hides from, and whether it hides from most of them (the
/// bot crouches there). An outpost ([`outer`]) watches `look` down its
/// lane, numbered `lane`; a post round the objective watches the
/// objective ([`NO_LANE`]). `class` is how a cover post ([`cover_inner`],
/// [`Posts::cover_outer`]) covers its look, `None` on today's posts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Post {
    pub at: Vec3,
    pub score: f32,
    pub crouch: bool,
    pub look: Vec3,
    pub lane: u8,
    pub class: Option<PostClass>,
}

/// What a class adds to a cover post's score, and the part of today's
/// score that orders posts within a class: at most 0.46 (an outpost's
/// 1.15), under the step between two classes.
fn class_rank(c: PostClass) -> f32 {
    match c {
        PostClass::HullDown => 3.0,
        PostClass::Corner { .. } => 2.0,
        PostClass::Open => 1.0,
        PostClass::Blind => 0.0,
    }
}
const IN_CLASS: f32 = 0.4;

/// `p` as the cover deal has it: watching `look`, which it covers as
/// `class`, crouched only hull down, scored hull down over corner over
/// open over blind and by today's score within a class.
fn covered(p: &Post, look: Vec3, class: PostClass) -> Post {
    Post {
        look,
        crouch: class == PostClass::HullDown,
        score: class_rank(class) + IN_CLASS * p.score,
        class: Some(class),
        ..*p
    }
}

/// [`Post::lane`] of a post round the objective itself.
pub const NO_LANE: u8 = u8::MAX;

/// One objective's posts and the eyes on its ways in.
#[derive(Debug, Default)]
pub struct Survey {
    /// Best first.
    pub posts: Vec<Post>,
    /// The ways in: their nodes' feet, and a standing eye over each.
    pub ways: Vec<Vec3>,
    pub approaches: Vec<Vec3>,
}

impl Survey {
    /// The shares of the ways in with a line to a body with its feet at
    /// `feet` and its eye `eye` over them: to the eye or the chest, and to
    /// the chest alone (a hull-down body shows only its head); `None` with
    /// no way in. `bot_match`'s exposure and body exposure.
    pub fn exposure(
        &self,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        feet: Vec3,
        eye: f32,
    ) -> Option<[f32; 2]> {
        let n = self.approaches.len();
        let (head, chest) = (feet + Vec3::Z * eye, feet + Vec3::Z * eye * (2.0 / 3.0));
        let (mut any, mut body) = (0, 0);
        for a in &self.approaches {
            if clear(*a, chest) {
                body += 1;
                any += 1;
            } else if clear(*a, head) {
                any += 1;
            }
        }
        (n > 0).then(|| [any as f32 / n as f32, body as f32 / n as f32])
    }
}

/// Path lengths from `start` along the graph's edges (no risky edge), out
/// to `far`: the reached nodes in node order with their lengths, as
/// [`flood_tree`]'s. The lengths live in a per-thread array kept across
/// calls, so a flood that meets a small part of a large graph costs what
/// it meets.
fn flood(g: &NavGraph, start: u32, far: f32) -> Vec<(u32, f32)> {
    FLOODED.with_borrow_mut(|(cost, stamps, walk)| {
        if stamps.len() < g.nodes.len() {
            stamps.resize(g.nodes.len(), 0);
            cost.resize(g.nodes.len(), 0.0);
        }
        *walk = walk.wrapping_add(1);
        if *walk == 0 {
            stamps.fill(0);
            *walk = 1;
        }
        let walk = *walk;
        let mut reached = vec![start];
        let mut open = BinaryHeap::new();
        (cost[start as usize], stamps[start as usize]) = (0.0, walk);
        open.push((Reverse(0u32), start));
        while let Some((Reverse(c), n)) = open.pop() {
            let here = cost[n as usize];
            if c as f32 > here + 1.0 {
                continue;
            }
            let p = g.nodes[n as usize];
            for m in g.next(n) {
                if g.has(n, m, |k| k.risky) {
                    continue;
                }
                let next = here + p.distance(g.nodes[m as usize]);
                let m_ = m as usize;
                if next <= far && (stamps[m_] != walk || next < cost[m_]) {
                    if stamps[m_] != walk {
                        reached.push(m);
                    }
                    (cost[m_], stamps[m_]) = (next, walk);
                    open.push((Reverse(next as u32), m));
                }
            }
        }
        reached.sort_unstable();
        reached.into_iter().map(|n| (n, cost[n as usize])).collect()
    })
}

thread_local! {
    /// [`flood`]'s path lengths, the number of the flood that last met
    /// each node, and the last flood's number.
    static FLOODED: std::cell::RefCell<(Vec<f32>, Vec<u32>, u32)> =
        const { std::cell::RefCell::new((Vec::new(), Vec::new(), 0)) };
}

/// Graph hops the way round a body at a post may take before the post
/// reads as closing a way ([`closes_way`]).
const DETOUR_HOPS: u32 = 12;

/// Whether a body standing at `p` closes a way: the graph's edges its box
/// meets, flat and within a standing height, have far ends that do not
/// all reach the first of them in [`DETOUR_HOPS`] without those edges. A
/// guard posted in mp_rocket's `re` document room's door held his
/// teammates in the room behind him. The walk round stops once it has
/// met every end: the builds call this per candidate, and it was most of
/// their time.
pub(crate) fn closes_way(g: &NavGraph, p: Vec3) -> bool {
    use vcod_common::pmove::{HALF_WIDTH, HEIGHT_STAND};
    let half = 2.0 * HALF_WIDTH;
    let under = |n: u32| {
        let d = g.nodes[n as usize] - p;
        d.x.abs() < half && d.y.abs() < half && d.z.abs() < HEIGHT_STAND
    };
    let meets = |a: u32, b: u32| {
        let (a, b) = (g.nodes[a as usize], g.nodes[b as usize]);
        (a.z - p.z).abs().min((b.z - p.z).abs()) < HEIGHT_STAND
            && seg_meets_square(a.truncate(), b.truncate(), p.truncate(), half)
    };
    let near = g.nodes_in_box(p, half + 2.0 * g.spacing, HEIGHT_STAND + g.spacing);
    let mut cut: Vec<(u32, u32)> = Vec::new();
    let mut ends: Vec<u32> = Vec::new();
    for &a in &near {
        for b in g.next(a) {
            if under(a) || under(b) || meets(a, b) {
                cut.push((a, b));
                ends.extend([a, b].into_iter().filter(|&n| !under(n)));
            }
        }
    }
    ends.sort_unstable();
    ends.dedup();
    cut.sort_unstable();
    let Some(&first) = ends.first() else {
        return false;
    };
    if ends.len() == 1 {
        return false;
    }
    WALKED.with_borrow_mut(|(stamps, walk)| {
        if stamps.len() < g.nodes.len() {
            stamps.resize(g.nodes.len(), 0);
        }
        *walk = walk.wrapping_add(1);
        if *walk == 0 {
            stamps.fill(0);
            *walk = 1;
        }
        let walk = *walk;
        stamps[first as usize] = walk;
        let mut met = 1;
        let mut ring = vec![first];
        for _ in 0..DETOUR_HOPS {
            let mut next = Vec::new();
            for &a in &ring {
                for b in g.next(a) {
                    // Met already is the common case: tested first.
                    if stamps[b as usize] != walk
                        && !under(b)
                        && cut.binary_search(&(a, b)).is_err()
                    {
                        stamps[b as usize] = walk;
                        met += usize::from(ends.binary_search(&b).is_ok());
                        if met == ends.len() {
                            return false;
                        }
                        next.push(b);
                    }
                }
            }
            ring = next;
        }
        met < ends.len()
    })
}

thread_local! {
    /// [`closes_way`]'s walk round: per node, the number of the walk that
    /// last met it, and the last walk's number.
    static WALKED: std::cell::RefCell<(Vec<u32>, u32)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
}

/// Whether the flat segment `a`-`b` passes inside the square `half` round
/// `c`.
fn seg_meets_square(a: glam::Vec2, b: glam::Vec2, c: glam::Vec2, half: f32) -> bool {
    let d = b - a;
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for i in 0..2 {
        let (o, v) = (a[i] - c[i], d[i]);
        if v.abs() < 1e-6 {
            if o.abs() >= half {
                return false;
            }
            continue;
        }
        let (t0, t1) = ((-half - o) / v, (half - o) / v);
        lo = lo.max(t0.min(t1));
        hi = hi.min(t0.max(t1));
        if lo >= hi {
            return false;
        }
    }
    true
}

/// The posts round `a` and its ways in, `clear` the shot trace's verdict
/// on a segment. Floods the graph once from the anchor and traces each
/// kept candidate against each way in: a few hundred traces, once per
/// anchor and graph. The driver's are [`Posts::survey`]'s.
#[cfg(any(test, feature = "testing"))]
pub fn survey(g: &NavGraph, clear: &dyn Fn(Vec3, Vec3) -> bool, a: &Anchor) -> Survey {
    survey_by(g, clear, &plain(g), a)
}

/// [`survey`], `closes` [`closes_way`] at a node.
fn survey_by(
    g: &NavGraph,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    closes: &dyn Fn(u32) -> bool,
    a: &Anchor,
) -> Survey {
    let Some(start) = g.nearest(a.start()) else {
        return Survey::default();
    };
    let reach = a.reach();
    let reached = flood(g, start, reach + APPROACH_FAR);
    let cost = || reached.iter().copied();
    let centre = Vec3::from(a.centre());
    // The ways in: per bearing from the centre, the node nearest
    // `APPROACH_AT` past the reach along the graph.
    let mut ways: [Option<(f32, u32)>; SECTORS] = [None; SECTORS];
    for (n, c) in cost() {
        if c < reach + APPROACH_NEAR {
            continue;
        }
        let d = g.nodes[n as usize] - centre;
        let bearing = d.y.atan2(d.x).rem_euclid(std::f32::consts::TAU);
        let s = ((bearing / std::f32::consts::TAU) * SECTORS as f32) as usize % SECTORS;
        let off = (c - reach - APPROACH_AT).abs();
        if ways[s].is_none_or(|(o, _)| off < o) {
            ways[s] = Some((off, n));
        }
    }
    let ways: Vec<Vec3> = ways
        .iter()
        .flatten()
        .map(|(_, n)| g.nodes[*n as usize])
        .collect();
    let approaches: Vec<Vec3> = ways.iter().map(|w| *w + Vec3::Z * EYE_STAND).collect();
    // Candidates nearest along the graph first, thinned.
    let mut near: Vec<(f32, u32)> = cost()
        .filter(|&(n, c)| {
            let p = g.nodes[n as usize];
            a.holds(p) && c <= (p - centre).truncate().length() * WALK_SLACK + g.spacing * 2.0
        })
        .map(|(n, c)| (c, n))
        .collect();
    near.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
    let mut kept: Vec<Vec3> = Vec::new();
    for (_, n) in near {
        let p = g.nodes[n as usize];
        if kept.iter().all(|k| k.distance(p) >= THIN) && !closes(n) {
            kept.push(p);
            if kept.len() >= MAX_POSTS {
                break;
            }
        }
    }
    let ring = matches!(a, Anchor::Ring { .. });
    let sight = centre + Vec3::Z * SIGHT_RISE;
    let mut posts: Vec<Post> = kept
        .into_iter()
        .filter(|p| !ring || clear(*p + Vec3::Z * EYE_CROUCH, sight))
        .map(|p| {
            let hid = approaches
                .iter()
                .filter(|w| {
                    !clear(**w, p + Vec3::Z * EYE_CROUCH) && !clear(**w, p + Vec3::Z * CHEST_CROUCH)
                })
                .count();
            let n = approaches.len().max(1);
            Post {
                at: p,
                score: hid as f32 / n as f32,
                crouch: !approaches.is_empty() && 2 * hid >= approaches.len(),
                look: centre,
                lane: NO_LANE,
                class: None,
            }
        })
        .collect();
    // Stable: equal scores keep the graph's order, nearest first.
    posts.sort_by(|x, y| y.score.total_cmp(&x.score));
    Survey {
        posts,
        ways,
        approaches,
    }
}

/// The posts round `a` ([`survey`]'s, `s`) as a side with `Bot::posts` on
/// is dealt them, best first: each watching the nearest way in its
/// standing eye sees, else the nearest one a level neighbour's eye sees
/// (a corner), else the centre, classed against it ([`classify`]). Made
/// only when such a side first asks ([`Posts::cover_inner`]).
pub fn cover_inner(
    g: &NavGraph,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    a: &Anchor,
    s: &Survey,
) -> Vec<Post> {
    let centre = Vec3::from(a.centre());
    let mut out: Vec<Post> = s
        .posts
        .iter()
        .filter_map(|p| {
            let node = g.nearest(p.at.into())?;
            let look = way_seen(&s.ways, &s.approaches, clear, p.at)
                .or_else(|| way_round(g, &s.ways, clear, node))
                .unwrap_or(centre);
            Some(covered(p, look, classify(g, clear, node, look)))
        })
        .collect();
    out.sort_by(|x, y| y.score.total_cmp(&x.score));
    out
}

/// The most of a site's cover posts an attacker pre-aims ([`preaim_spots`]).
pub const PREAIM_POSTS: usize = 8;

/// The spots an attacker with `Bot::push` on checks on its way in to a
/// site: the chests of the best [`PREAIM_POSTS`] of the site's cover posts
/// (`inner`, [`cover_inner`]'s, best first) classed hull down or corner, a
/// hull-down post's crouched. Map knowledge, as a player learns a map's
/// spots.
pub fn preaim_spots(inner: &[Post]) -> Vec<Vec3> {
    (inner.iter())
        .filter(|p| {
            matches!(
                p.class,
                Some(PostClass::HullDown | PostClass::Corner { .. })
            )
        })
        .take(PREAIM_POSTS)
        .map(|p| {
            let chest = if p.crouch { CHEST_CROUCH } else { CHEST_STAND };
            p.at + Vec3::Z * chest
        })
        .collect()
}

/// The nearest of `ways` (feet) to a post at `p` whose standing eye has a
/// line to that way's eye in `approaches`.
fn way_seen(
    ways: &[Vec3],
    approaches: &[Vec3],
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    p: Vec3,
) -> Option<Vec3> {
    let eye = p + Vec3::Z * EYE_STAND;
    let mut by: Vec<usize> = (0..ways.len()).collect();
    by.sort_by(|&i, &j| ways[i].distance(p).total_cmp(&ways[j].distance(p)));
    by.into_iter()
        .find(|&i| clear(eye, approaches[i]))
        .map(|i| ways[i])
}

/// The nearest of `ways` (feet) to node `node` that a level neighbour's
/// standing eye sees ([`classify`]'s step out).
fn way_round(
    g: &NavGraph,
    ways: &[Vec3],
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    node: u32,
) -> Option<Vec3> {
    let at = g.nodes[node as usize];
    let steps: Vec<Vec3> = g.edges[node as usize]
        .iter()
        .map(|e| g.nodes[e.to as usize])
        .filter(|n| (n.z - at.z).abs() <= STEP_OUT_RISE)
        .collect();
    let mut by: Vec<usize> = (0..ways.len()).collect();
    by.sort_by(|&i, &j| ways[i].distance(at).total_cmp(&ways[j].distance(at)));
    by.into_iter()
        .find(|&i| {
            let target = ways[i] + Vec3::Z * CHEST_STAND;
            steps
                .iter()
                .any(|n| clear(*n + Vec3::Z * EYE_STAND, target))
        })
        .map(|i| ways[i])
}

/// A guard watching a way in ([`approach`]) takes the second nearest
/// the enemy's bearing on one draw in this many, where it lies within
/// [`APPROACH_TIE_DEG`] of the first.
pub const APPROACH_SWAP: u64 = 4;
/// How far off the first way's angle the second may lie, degrees.
pub const APPROACH_TIE_DEG: f32 = 30.0;
/// The salt of [`approach`]'s draw.
pub const APPROACH_SALT: u32 = 0x7761_7973;
/// An enemy's plant a guard hears turns its side's eyes back to the
/// objective this long, ms: `level.planttime`, after which the bomb is
/// down or the plant failed.
pub const OBJECTIVE_HEARD_MS: i32 = 5000;

/// The way in a guard on a post round the objective at `at` watches with
/// `Bot::eyes` on: of `s`'s ways in its standing eye sees, the one nearest
/// the bearing from `at` to `from`, where the enemy comes from
/// (`BotView::enemy_from`); on one draw `r` in [`APPROACH_SWAP`], the
/// second nearest where it lies within [`APPROACH_TIE_DEG`] of the first.
/// `None` where it sees none.
pub fn approach(
    s: &Survey,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    at: Vec3,
    from: Vec3,
    r: u64,
) -> Option<Vec3> {
    let eye = at + Vec3::Z * EYE_STAND;
    let to = (from - at).truncate();
    let off = |w: Vec3| {
        let d = (w - at).truncate();
        d.perp_dot(to).atan2(d.dot(to)).abs().to_degrees()
    };
    let mut by: Vec<(f32, usize)> = (0..s.ways.len()).map(|i| (off(s.ways[i]), i)).collect();
    by.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut seen = by.into_iter().filter(|(_, i)| clear(eye, s.approaches[*i]));
    let (first, i) = seen.next()?;
    let swap = r.is_multiple_of(APPROACH_SWAP);
    let second = swap
        .then(|| seen.next())
        .flatten()
        .filter(|(o, _)| *o - first <= APPROACH_TIE_DEG);
    Some(s.ways[second.map_or(i, |(_, j)| j)])
}

/// `posts` with their lanes reordered, the lanes whose look bearing from
/// `centre` lies nearest a source's bearing first, ties in today's order;
/// within a lane, today's order. The sources are where a retake comes
/// from (`driver::retake_sources`). Unchanged with none.
pub fn retake_order(posts: &[Post], centre: Vec3, sources: &[Vec3]) -> Vec<Post> {
    let bearing = |p: Vec3| {
        let d = (p - centre).truncate();
        d.y.atan2(d.x)
    };
    let from: Vec<f32> = sources.iter().map(|s| bearing(*s)).collect();
    let off = |b: f32| {
        (from.iter())
            .map(|f| {
                let d = (b - f).rem_euclid(std::f32::consts::TAU);
                d.min(std::f32::consts::TAU - d)
            })
            .fold(f32::MAX, f32::min)
    };
    // Each lane in today's order, by its first post's look.
    let mut lanes: Vec<(u8, f32)> = Vec::new();
    for p in posts {
        if !lanes.iter().any(|(l, _)| *l == p.lane) {
            lanes.push((p.lane, off(bearing(p.look))));
        }
    }
    lanes.sort_by(|a, b| a.1.total_cmp(&b.1));
    (lanes.iter())
        .flat_map(|(l, _)| posts.iter().filter(move |p| p.lane == *l))
        .copied()
        .collect()
}

/// [`bomb_line`] looks this far from the bomb, at least and at most.
pub const BOMB_LINE_NEAR: f32 = 200.0;
pub const BOMB_LINE_FAR: f32 = 600.0;
/// The most traces one [`bomb_line`] casts.
pub const BOMB_LINE_TRIES: usize = 32;

/// The outpost an attacker holds with a line to the planted bomb
/// (`Bot::plant_watch`): of `outposts` (lane posts only: a survey's posts
/// stop at the ring) [`BOMB_LINE_NEAR`] to [`BOMB_LINE_FAR`] from
/// `bomb_aim`, best score first, the first whose eye (the crouched one
/// where it crouches) has a clear line to `bomb_aim`, within
/// [`BOMB_LINE_TRIES`] traces.
pub fn bomb_line(
    outposts: &[Post],
    bomb_aim: Vec3,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
) -> Option<Post> {
    let mut by: Vec<&Post> = (outposts.iter())
        .filter(|p| p.lane != NO_LANE)
        .filter(|p| (BOMB_LINE_NEAR..=BOMB_LINE_FAR).contains(&p.at.distance(bomb_aim)))
        .collect();
    by.sort_by(|a, b| b.score.total_cmp(&a.score));
    let eye = |p: &Post| p.at + Vec3::Z * if p.crouch { EYE_CROUCH } else { EYE_STAND };
    (by.into_iter().take(BOMB_LINE_TRIES))
        .find(|p| clear(eye(p), bomb_aim))
        .copied()
}

/// Outposts: posts out on the ways in, from
/// [`OUT_NEAR`] along the graph to a far edge that grows with how far the
/// graph runs from the objective ([`OUT_REACH_SHARE`] of it, between
/// [`OUT_FAR_MIN`] and [`OUT_FAR_MAX`]).
pub const OUT_NEAR: f32 = 400.0;
pub const OUT_FAR_MIN: f32 = 700.0;
pub const OUT_FAR_MAX: f32 = 1500.0;
const OUT_REACH_SHARE: f32 = 0.4;

/// The band [`outer`] deals outposts in: from `near` along the graph out
/// to `share` of the graph's run, clamped to `far_min..far_max`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub near: f32,
    pub far_min: f32,
    pub far_max: f32,
    pub share: f32,
}

/// The band of a guard's post out on the ways in.
pub const OUT_BAND: Band = Band {
    near: OUT_NEAR,
    far_min: OUT_FAR_MIN,
    far_max: OUT_FAR_MAX,
    share: OUT_REACH_SHARE,
};

/// A `ctf` flag's with `Bot::ctf_near`.
pub const CTF_NEAR_BAND: Band = Band {
    near: 300.0,
    far_min: 600.0,
    far_max: 800.0,
    share: 0.25,
};
/// The flood that measures the graph's run stops here.
const OUT_FLOOD: f32 = 4000.0;
/// A lane enters this far past the outposts' far edge, along the graph.
const OUT_ENTRY: f32 = 400.0;
/// An outpost stands within this across of its lane's path.
const BESIDE: f32 = 192.0;
/// Two lanes whose paths pass within this at the band's middle are one.
const LANE_SAME: f32 = 256.0;
/// Outposts stand at least this far apart, at most this many a lane,
/// nearest their lane's path first.
const OUT_THIN: f32 = 96.0;
const OUT_PER_LANE: usize = 16;
/// An outpost watches its lane this far further out along the graph.
const WATCH_AHEAD: f32 = 400.0;
/// What an outpost scores: hidden crouched from the lane point it watches
/// (a wall to peek over), else in the open; and what standing beside the
/// path rather than in it adds.
const OUT_HIDDEN: f32 = 1.0;
const OUT_OPEN: f32 = 0.4;
const OUT_BESIDE: f32 = 0.15;
/// A body's chest over its feet, standing: at the watched lane point,
/// and a pre-aim spot's.
pub const CHEST_STAND: f32 = EYE_STAND * (2.0 / 3.0);

/// One objective's outposts: best first within each lane, lanes in
/// bearing order.
#[derive(Debug, Default)]
pub struct Outer {
    pub posts: Vec<Post>,
}

/// Path lengths from `start` along the graph's edges (no risky edge), out
/// to `far`, with each node's parent toward `start`: per node, its path
/// length and parent, `None` unreached.
fn flood_tree(g: &NavGraph, start: u32, far: f32) -> Vec<Option<(f32, u32)>> {
    let mut cost: Vec<Option<(f32, u32)>> = vec![None; g.nodes.len()];
    let mut open = BinaryHeap::new();
    cost[start as usize] = Some((0.0, start));
    open.push((Reverse(0u32), start));
    while let Some((Reverse(c), n)) = open.pop() {
        let Some((here, _)) = cost[n as usize] else {
            continue;
        };
        if c as f32 > here + 1.0 {
            continue;
        }
        let p = g.nodes[n as usize];
        for m in g.next(n) {
            if g.has(n, m, |k| k.risky) {
                continue;
            }
            let next = here + p.distance(g.nodes[m as usize]);
            if next <= far && cost[m as usize].is_none_or(|c| next < c.0) {
                cost[m as usize] = Some((next, n));
                open.push((Reverse(next as u32), m));
            }
        }
    }
    cost
}

/// The reached nodes of a [`flood_tree`], in node order, with their path
/// length and parent.
fn flooded(tree: &[Option<(f32, u32)>]) -> impl Iterator<Item = (u32, (f32, u32))> + '_ {
    (tree.iter().enumerate()).filter_map(|(n, c)| c.map(|c| (n as u32, c)))
}

/// The outposts round `a`: per bearing from the objective, a lane (the
/// graph's shortest way in from a node [`OUT_ENTRY`] past the band), and
/// along it graph nodes on or beside the path inside the band whose
/// standing eye sees the lane [`WATCH_AHEAD`] further out; scored by
/// whether a crouched body there hides from that point. Once per anchor
/// and graph: a few hundred traces. The driver's are [`Posts::outer`]'s,
/// which keeps what they learn for the cover deal's.
#[cfg(any(test, feature = "testing"))]
pub fn outer(g: &NavGraph, clear: &dyn Fn(Vec3, Vec3) -> bool, a: &Anchor, band: &Band) -> Outer {
    Outer {
        posts: outposts(g, clear, &plain(g), &lanes_of(g, a, band), false),
    }
}

/// [`outer`]'s outposts as a side with `Bot::posts` on is dealt them, best
/// first within each lane: classed against their lane point
/// ([`classify`]), and with the corners whose own standing eye does not
/// see it too. Made only when such a side first asks
/// ([`Posts::cover_outer`]), which reads the lanes and verdicts today's
/// outposts left in its memo; this makes them from scratch.
#[cfg(test)]
pub fn cover_outer(
    g: &NavGraph,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    a: &Anchor,
    band: &Band,
) -> Vec<Post> {
    outposts(g, clear, &plain(g), &lanes_of(g, a, band), true)
}

/// [`closes_way`] at a node.
#[cfg(any(test, feature = "testing"))]
fn plain(g: &NavGraph) -> impl Fn(u32) -> bool + '_ {
    |n| closes_way(g, g.nodes[n as usize])
}

/// What [`outposts`] reads off the graph before it tests a candidate, the
/// same for today's outposts of an anchor and band and the cover deal's:
/// per lane its path, entry first, as (feet, cost), and its candidates
/// nearest the path first, as (off the path, cost, node).
#[derive(Debug, Default)]
struct Lanes {
    paths: Vec<Vec<(Vec3, f32)>>,
    candidates: Vec<Vec<(f32, f32, u32)>>,
}

/// [`Lanes`] round `a` in `band`: the flood out to [`OUT_FLOOD`], a lane per
/// bearing, and the nodes in the band beside each lane's path.
fn lanes_of(g: &NavGraph, a: &Anchor, band: &Band) -> Lanes {
    let Some(start) = g.nearest(a.start()) else {
        return Lanes::default();
    };
    let tree = flood_tree(g, start, OUT_FLOOD);
    let run = flooded(&tree).map(|(_, c)| c.0).fold(0.0f32, f32::max);
    let far = fguard::clamp(run * band.share, band.far_min, band.far_max);
    let near = band.near;
    let centre = Vec3::from(a.centre());
    let entry_at = far + OUT_ENTRY;
    let mut entries: [Option<(f32, u32)>; SECTORS] = [None; SECTORS];
    for (n, (c, _)) in flooded(&tree) {
        if c < far + OUT_ENTRY * 0.5 {
            continue;
        }
        let d = g.nodes[n as usize] - centre;
        let bearing = d.y.atan2(d.x).rem_euclid(std::f32::consts::TAU);
        let s = ((bearing / std::f32::consts::TAU) * SECTORS as f32) as usize % SECTORS;
        let off = (c - entry_at).abs();
        if entries[s].is_none_or(|(o, _)| off < o) {
            entries[s] = Some((off, n));
        }
    }
    // Each lane's path, entry first, as (feet, cost); one whose path meets
    // an earlier lane's at the band's middle is that lane.
    let mid = (near + far) * 0.5;
    let mut lanes: Vec<Vec<(Vec3, f32)>> = Vec::new();
    let mut mids: Vec<Vec3> = Vec::new();
    for &(_, e) in entries.iter().flatten() {
        let mut path = Vec::new();
        let mut n = e;
        while let Some((c, up)) = tree[n as usize] {
            path.push((g.nodes[n as usize], c));
            if up == n {
                break;
            }
            n = up;
        }
        let Some(m) = path
            .iter()
            .min_by(|x, y| (x.1 - mid).abs().total_cmp(&(y.1 - mid).abs()))
            .map(|x| x.0)
        else {
            continue;
        };
        if mids.iter().any(|q| q.distance(m) < LANE_SAME) {
            continue;
        }
        mids.push(m);
        lanes.push(path);
    }
    // Candidates per lane: nodes in the band beside its path, nearest the
    // path first. A node out of the box round the lane's band by more than
    // `BESIDE` (and a unit for rounding) is not beside it.
    let in_band: Vec<(u32, f32)> = flooded(&tree)
        .filter(|(_, (c, _))| *c >= near && *c <= far)
        .map(|(n, (c, _))| (n, c))
        .collect();
    let mut candidates = Vec::new();
    for path in &lanes {
        let band: Vec<&(Vec3, f32)> = path
            .iter()
            .filter(|(_, c)| *c >= near * 0.5 && *c <= far + BESIDE)
            .collect();
        let pad = Vec3::splat(BESIDE + 1.0);
        let (lo, hi) = band.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), (q, _)| (lo.min(*q), hi.max(*q)),
        );
        let (lo, hi) = (lo - pad, hi + pad);
        let mut near: Vec<(f32, f32, u32)> = (in_band.iter())
            .filter(|&&(n, _)| {
                let p = g.nodes[n as usize];
                p.cmpge(lo).all() && p.cmple(hi).all()
            })
            .filter_map(|&(n, c)| {
                let p = g.nodes[n as usize];
                let off = band
                    .iter()
                    .map(|(q, _)| q.distance(p))
                    .fold(f32::INFINITY, f32::min);
                (off < BESIDE && (p - centre).truncate().length() >= near * 0.75)
                    .then_some((off, c, n))
            })
            .collect();
        near.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.2.cmp(&y.2)));
        candidates.push(near);
    }
    Lanes {
        paths: lanes,
        candidates,
    }
}

/// [`outer`]'s outposts off `lanes` ([`lanes_of`]), thinned across every
/// lane, as the cover deal's with `cover`; `closes` is [`closes_way`] at
/// a node. A candidate meets the cheap tests first: the one trace to its
/// lane point, then a corner's ([`corner`]), and only then
/// [`closes_way`].
fn outposts(
    g: &NavGraph,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    closes: &dyn Fn(u32) -> bool,
    lanes: &Lanes,
    cover: bool,
) -> Vec<Post> {
    let mut kept: Vec<Vec3> = Vec::new();
    let mut posts = Vec::new();
    for (l, (path, near)) in lanes.paths.iter().zip(&lanes.candidates).enumerate() {
        let mut lane_posts: Vec<Post> = Vec::new();
        for &(off, c, n) in near {
            if lane_posts.len() >= OUT_PER_LANE {
                break;
            }
            let p = g.nodes[n as usize];
            if kept.iter().any(|k| k.distance(p) < OUT_THIN) {
                continue;
            }
            // The lane point it watches: further out along the path.
            let want = c + WATCH_AHEAD;
            let Some(w) = path
                .iter()
                .filter(|(_, pc)| *pc >= c + WATCH_AHEAD * 0.5)
                .min_by(|x, y| (x.1 - want).abs().total_cmp(&(y.1 - want).abs()))
                .map(|x| x.0)
            else {
                continue;
            };
            // Seen or not, only a corner joins the cover deal unseen.
            let sees = clear(p + Vec3::Z * EYE_STAND, w + Vec3::Z * CHEST_STAND);
            let class = match (sees, cover) {
                (true, _) => None,
                (false, true) => match corner(g, clear, n, w) {
                    Some(c) => Some(c),
                    None => continue,
                },
                (false, false) => continue,
            };
            if closes(n) {
                continue;
            }
            let class = class.or_else(|| cover.then(|| classify(g, clear, n, w)));
            kept.push(p);
            let eye = w + Vec3::Z * EYE_STAND;
            let hid =
                !clear(eye, p + Vec3::Z * EYE_CROUCH) && !clear(eye, p + Vec3::Z * CHEST_CROUCH);
            let beside = if off > 48.0 { OUT_BESIDE } else { 0.0 };
            let post = Post {
                at: p,
                score: if hid { OUT_HIDDEN } else { OUT_OPEN } + beside,
                crouch: hid,
                look: w,
                lane: l as u8,
                class: None,
            };
            lane_posts.push(match class {
                Some(c) => covered(&post, w, c),
                None => post,
            });
        }
        lane_posts.sort_by(|x, y| y.score.total_cmp(&x.score));
        posts.extend(lane_posts);
    }
    posts
}

/// How a post at a node covers a watched point ([`classify`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PostClass {
    /// The crouched eye sees the point and the crouched chest is hidden from it.
    HullDown,
    /// Hidden standing, with a level neighbour node that sees the point:
    /// `step_out` is that node's feet.
    Corner { step_out: Vec3 },
    /// The standing eye sees the point and is seen from it.
    Open,
    /// No stance at the node sees the point.
    Blind,
}

/// [`classify`]'s verdict where it is [`PostClass::Corner`], else `None`,
/// its rejections tried cheapest first: no level neighbour sees `look`
/// (traces neighbouring candidates share through [`Posts`]' memo), the
/// post is seen standing, it is hull down.
fn corner(
    g: &NavGraph,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    node: u32,
    look: Vec3,
) -> Option<PostClass> {
    let at = g.nodes[node as usize];
    let up = |p: Vec3, h: f32| p + Vec3::Z * h;
    let (target, watcher) = (up(look, CHEST_STAND), up(look, EYE_STAND));
    let step_out = g.edges[node as usize].iter().find_map(|e| {
        let n = g.nodes[e.to as usize];
        ((n.z - at.z).abs() <= STEP_OUT_RISE && clear(up(n, EYE_STAND), target)).then_some(n)
    })?;
    if clear(watcher, up(at, EYE_STAND)) || clear(watcher, up(at, CHEST_STAND)) {
        return None;
    }
    if clear(up(at, EYE_CROUCH), target) && !clear(watcher, up(at, CHEST_CROUCH)) {
        return None;
    }
    Some(PostClass::Corner { step_out })
}

/// A neighbour counts as level for a corner's step out within this rise.
const STEP_OUT_RISE: f32 = 18.0;

/// How the post at node `node` covers `look` (feet), tried in order: hull
/// down, corner, open, else blind. `clear` is the shot trace's verdict on a
/// segment.
pub fn classify(
    g: &NavGraph,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    node: u32,
    look: Vec3,
) -> PostClass {
    let at = g.nodes[node as usize];
    let up = |p: Vec3, h: f32| p + Vec3::Z * h;
    let (target, watcher) = (up(look, CHEST_STAND), up(look, EYE_STAND));
    if clear(up(at, EYE_CROUCH), target) && !clear(watcher, up(at, CHEST_CROUCH)) {
        return PostClass::HullDown;
    }
    let hidden = !clear(watcher, up(at, EYE_STAND)) && !clear(watcher, up(at, CHEST_STAND));
    if hidden {
        let step = g.edges[node as usize].iter().find_map(|e| {
            let n = g.nodes[e.to as usize];
            ((n.z - at.z).abs() <= STEP_OUT_RISE && clear(up(n, EYE_STAND), target)).then_some(n)
        });
        return match step {
            Some(step_out) => PostClass::Corner { step_out },
            None => PostClass::Blind,
        };
    }
    if clear(up(at, EYE_STAND), target) {
        PostClass::Open
    } else {
        PostClass::Blind
    }
}

/// Test-facing: per way in of `a`, how many of today's posts round it
/// ([`survey`]) and out on its lanes ([`outer`], [`OUT_BAND`]) fall in each
/// [`PostClass`] watching that way ([`HullDown`, `Corner`, `Open`, `Blind`]
/// counts).
#[cfg(any(test, feature = "testing"))]
pub fn census(g: &NavGraph, clear: &dyn Fn(Vec3, Vec3) -> bool, a: &Anchor) -> Vec<[u32; 4]> {
    let s = survey(g, clear, a);
    let o = outer(g, clear, a, &OUT_BAND);
    let nodes: Vec<u32> = s
        .posts
        .iter()
        .chain(&o.posts)
        .filter_map(|p| g.nearest(p.at.into()))
        .collect();
    s.ways
        .iter()
        .map(|&way| {
            let mut n = [0u32; 4];
            for &node in &nodes {
                n[match classify(g, clear, node, way) {
                    PostClass::HullDown => 0,
                    PostClass::Corner { .. } => 1,
                    PostClass::Open => 2,
                    PostClass::Blind => 3,
                }] += 1;
            }
            n
        })
        .collect()
}

/// Test-facing: each of `anchors`' builds made again in a fresh
/// [`Posts`] per anchor, timed, in the driver's order: the survey, the cover deal's
/// posts round it, a patrol's circuit made with no cover posts before it,
/// and per band ([`OUT_BAND`], [`CTF_NEAR_BAND`]) the outposts and the
/// cover deal's outposts. Per build its name, wall ms,
/// user-space instructions (`tick_profile::instructions`, 0 without a
/// counter), the traces it ran, the posts made and an FNV-1a 64 over their `Debug`
/// text, which is equal only for equal lists.
#[cfg(any(test, feature = "testing"))]
pub fn build_times(
    g: &Arc<NavGraph>,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    anchors: &[Anchor],
) -> Vec<(String, f64, u64, u64, usize, u64)> {
    let traces = std::cell::Cell::new(0u64);
    let counted = |a: Vec3, b: Vec3| {
        traces.set(traces.get() + 1);
        clear(a, b)
    };
    let mut out = Vec::new();
    let mut time = |name: String, make: &mut dyn FnMut() -> Vec<Post>| {
        traces.set(0);
        let insns = crate::tick_profile::instructions;
        let (t, i) = (std::time::Instant::now(), insns());
        let posts = make();
        let ms = t.elapsed().as_secs_f64() * 1e3;
        let i = insns().zip(i).map_or(0, |(b, a)| b - a);
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in format!("{posts:?}").bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        out.push((name, ms, i, traces.get(), posts.len(), h));
    };
    for a in anchors {
        // Fresh per anchor: a cold memo, as the first build on a graph.
        let mut p = Posts::default();
        let c = a.centre().map(|v| v.round() as i32);
        let at = format!("({} {} {})", c[0], c[1], c[2]);
        let mut s = Arc::new(Survey::default());
        time(format!("{at} survey"), &mut || {
            s = p.survey(0, g, &counted, a);
            s.posts.clone()
        });
        time(format!("{at} cover_inner"), &mut || {
            p.cover_inner(0, g, &counted, a, &s).to_vec()
        });
        // A patrol's circuit with POSTS off: its cover posts are made with it.
        let mut q = Posts::default();
        q.survey(0, g, &counted, a);
        time(format!("{at} circuit"), &mut || {
            q.circuit(0, g, &counted, a, &s).to_vec()
        });
        for (name, band) in [("out", &OUT_BAND), ("ctf_near", &CTF_NEAR_BAND)] {
            time(format!("{at} outer {name}"), &mut || {
                p.outer(0, g, &counted, a, band).posts.clone()
            });
            time(format!("{at} cover_outer {name}"), &mut || {
                p.cover_outer(0, g, &counted, a, band).to_vec()
            });
        }
    }
    out
}

/// A lane is dealt to a bot this far or more from its objective, and only
/// one whose way in it reaches in no more than [`LANE_DETOUR`] times the
/// straight line (by straight lines); from [`TRAVEL_LANE_FAR`] with
/// `Bot::travel` on.
pub const LANE_FAR: f32 = 1200.0;
pub const TRAVEL_LANE_FAR: f32 = 700.0;
pub const LANE_DETOUR: f32 = 1.3;
/// A lane's way in is passed within this, or once the bot stands nearer
/// the objective than it; given up past [`LANE_MS`].
pub const LANE_PASS: f32 = 160.0;
pub const LANE_MS: i32 = 30_000;

/// A bot's way in to its objective as the driver keeps it.
#[derive(Clone, Copy, Debug)]
pub struct Lane {
    pub key: Key,
    /// `None` once passed or none dealt: no lane till the objective moves.
    pub via: Option<Vec3>,
    pub since: i32,
}

/// Deals one side's bots making for one objective (`bots`: slot and feet,
/// in slot order) a way in each, those [`LANE_FAR`] or more from `centre`
/// that hold none: the most direct ways first and in turn, so a team goes
/// in by as many ways as it has bots, up to the ways the detour cap
/// leaves. A bot keeps its lane until passed. `far` is [`LANE_FAR`] or
/// [`TRAVEL_LANE_FAR`].
pub fn lanes(
    survey: &Survey,
    key: Key,
    centre: Vec3,
    bots: &[(usize, Vec3)],
    kept: &mut BTreeMap<usize, Lane>,
    now: i32,
    far: f32,
) -> Vec<(usize, Vec3)> {
    let mut out = Vec::new();
    for (i, &(slot, feet)) in bots.iter().enumerate() {
        let lane = match kept.get(&slot).copied().filter(|l| l.key == key) {
            Some(l) => l,
            None if feet.distance(centre) < far => continue,
            None => {
                let direct = feet.distance(centre).max(1.0);
                let mut ok: Vec<(f32, Vec3)> = survey
                    .ways
                    .iter()
                    .map(|w| ((feet.distance(*w) + w.distance(centre)) / direct, *w))
                    .filter(|(d, _)| *d <= LANE_DETOUR)
                    .collect();
                ok.sort_by(|a, b| a.0.total_cmp(&b.0));
                Lane {
                    key,
                    via: (!ok.is_empty()).then(|| ok[i % ok.len()].1),
                    since: now,
                }
            }
        };
        let passed = |via: Vec3| {
            feet.distance(via) < LANE_PASS
                || feet.distance(centre) < via.distance(centre)
                || now.wrapping_sub(lane.since) >= LANE_MS
        };
        let via = lane.via.filter(|v| !passed(*v));
        kept.insert(slot, Lane { via, ..lane });
        if let Some(v) = via {
            out.push((slot, v));
        }
    }
    out
}

/// Guards of one objective keep at least this far apart.
pub const SPREAD: f32 = 128.0;
/// A post this near across (and [`super::ARRIVE_HEIGHT`] up or down) is
/// reached.
pub const ARRIVE: f32 = 32.0;
/// A guard holds a post this long once on it, then takes another, ms: the
/// least and the spread a bot's own draw adds.
pub const HOLD_MS: i32 = 8000;
pub const HOLD_SPREAD_MS: i32 = 8000;
/// A post not reached in this long is given up for another, ms.
pub const WALK_MS: i32 = 20_000;
/// What a post's distance from the bot takes off its score, per unit: of
/// two posts as good, the nearer.
const NEAR_WEIGHT: f32 = 1.0 / 1500.0;
/// The most a bot's own draw adds to a post's score: guards of one
/// objective spread over the good posts, not queue for the best.
const JITTER: f32 = 0.35;

/// How [`assign_by`] deals one kind of post.
#[derive(Clone, Copy, Debug)]
pub struct Rules<'a> {
    /// The least distance from the posts teammates hold, tried in turn;
    /// the last 0 lets the rest share.
    pub spread: &'static [f32],
    pub hold_ms: i32,
    pub hold_spread_ms: i32,
    pub walk_ms: i32,
    /// [`NEAR_WEIGHT`]'s part: what distance from the bot costs a post.
    pub near_weight: f32,
    /// Taken off a post on a lane a teammate already holds.
    pub lane_taken: f32,
    /// `Bot::patrol`: holds drawn by [`patrol_hold`], and the next post
    /// from the last one's lane within [`PATROL_REACH`].
    pub patrol: bool,
    /// `Some`: a new pick takes the earliest lane in the list no teammate
    /// holds yet, its best post by today's value; with every lane held,
    /// today's pick (`Bot::plant_watch`, [`retake_order`]). Held is every
    /// other guard's post under the deal's key, those dealt this tick and
    /// the later slots' alike, and the posts given here, which teammates
    /// outside the deal hold; the spread keeps off them all.
    pub ranked: Option<&'a [Post]>,
}

/// The posts round the objective.
pub const INNER: Rules<'static> = Rules {
    spread: &[SPREAD, 0.0],
    hold_ms: HOLD_MS,
    hold_spread_ms: HOLD_SPREAD_MS,
    walk_ms: WALK_MS,
    near_weight: NEAR_WEIGHT,
    lane_taken: 0.0,
    patrol: false,
    ranked: None,
};

/// The outposts on the ways in: teammates several
/// hundred units apart on different lanes, held longer, the next one a
/// short hop from the last.
pub const OUTER: Rules<'static> = Rules {
    spread: &[OUT_SPREAD, OUT_SPREAD * 0.5, 0.0],
    hold_ms: 15_000,
    hold_spread_ms: 15_000,
    walk_ms: 30_000,
    near_weight: 1.0 / 600.0,
    lane_taken: 0.5,
    patrol: false,
    ranked: None,
};

/// Outposts of one objective held by teammates stand at least this far
/// apart where the lanes leave room.
pub const OUT_SPREAD: f32 = 400.0;
/// A post a guard was seen, shot or nearly shot on is passed over within
/// this for [`BURN_MS`].
pub const BURN_NEAR: f32 = 256.0;
pub const BURN_MS: i32 = 30_000;

/// A guard's post as the driver keeps it between ticks.
#[derive(Clone, Copy, Debug)]
pub struct Held {
    pub key: Key,
    pub post: Post,
    /// `level.time` it was dealt, and reached.
    pub since: i32,
    pub reached: Option<i32>,
    /// How long it holds the post once reached.
    pub hold: i32,
    /// Posts dealt this life, the rotation's draw.
    pub turn: u32,
    /// The spread it was dealt at ([`Rules::spread`]): it is kept while
    /// the teammates before it stand that far off.
    pub spread: f32,
    /// A post an enemy saw, shot or nearly shot the guard on
    /// ([`super::BotView::near_miss`]), and when that runs out.
    pub burnt: Option<(Vec3, i32)>,
    /// On a corner post in the cover deal, the step out under way ([`peek`]).
    pub peek: Peek,
    /// On patrol: dealt as a hop on from a post it reached, walked at walk
    /// pace.
    pub hop: bool,
    /// On patrol: the look point it glances at ([`glance_of`]).
    pub glance: Option<Vec3>,
    /// The guard listens to a heard step (`Bot::listens`), set by the
    /// driver each tick: its hold neither ends nor runs late meanwhile, so
    /// no hop starts.
    pub waits: bool,
    /// With `Bot::eyes` on, the way in it watches on a post round the
    /// objective ([`approach`]): `None` until the driver first chooses
    /// one, then the choice, kept for the post.
    pub approach: Option<Option<Vec3>>,
}

/// A corner guard's spell back on its post or out at its step out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Peek {
    pub out: bool,
    /// Spells on this post so far: the draw's turn.
    pub turn: u32,
    /// When the spell's walk began, and when its hold ends once on the spot.
    pub since: i32,
    pub until: Option<i32>,
}

/// With `Bot::posts` on, a guard stands within this across of its post's
/// node ([`super::GuardPost::exact`]): a corner's step out may be one grid
/// cell off it, inside [`ARRIVE`].
pub const ON_NODE: f32 = 16.0;
/// A corner guard holds its step out this long, and its post between,
/// ms (least, most), each from reaching the spot: about as long out as
/// back.
pub const PEEK_OUT_MS: (i32, i32) = (1000, 3000);
pub const PEEK_BACK_MS: (i32, i32) = (1000, 3000);
/// A spot not reached in this long starts its hold where the body is.
const PEEK_WALK_MS: i32 = 1500;
/// The salt of the peek's draws.
const PEEK_SALT: u32 = 0x7065_656b;

/// Where `slot`'s guard, on its post `h` with `Bot::posts` on, stands this
/// tick: the post until it reaches it; on a corner post, then by turns the
/// post for a drawn [`PEEK_BACK_MS`] and the step out for [`PEEK_OUT_MS`]
/// (`posts::draw`), each hold timed from `feet` reaching the spot.
pub fn peek(h: &mut Held, slot: usize, round: u32, feet: Vec3, now: i32) -> Vec3 {
    let Some(PostClass::Corner { step_out }) = h.post.class else {
        return h.post.at;
    };
    if h.reached.is_none() {
        return h.post.at;
    }
    let p = &mut h.peek;
    let spot = if p.out { step_out } else { h.post.at };
    match p.until {
        None => {
            let on = (feet - spot).truncate().length() < ON_NODE
                && (feet.z - spot.z).abs() < super::ARRIVE_HEIGHT;
            if on || now.wrapping_sub(p.since) >= PEEK_WALK_MS {
                let (lo, hi) = if p.out { PEEK_OUT_MS } else { PEEK_BACK_MS };
                let r = draw(slot, round, PEEK_SALT ^ (h.turn << 16) ^ p.turn);
                p.until = Some(now.wrapping_add(lo + (r % (hi - lo) as u64) as i32));
            }
        }
        Some(t) if now.wrapping_sub(t) >= 0 => {
            *p = Peek {
                out: !p.out,
                turn: p.turn + 1,
                since: now,
                until: None,
            };
        }
        Some(_) => {}
    }
    if p.out { step_out } else { h.post.at }
}

/// splitmix64 over a slot, a round and a turn.
pub fn draw(slot: usize, round: u32, turn: u32) -> u64 {
    let mut z = ((slot as u64) << 40) ^ (u64::from(round) << 8) ^ u64::from(turn);
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// With `Bot::patrol` on, a guard holds a post this long, ms, plus an
/// exponential tail of mean [`PATROL_HOLD_MEAN_MS`], all of it at most
/// [`PATROL_HOLD_MAX_MS`] ([`patrol_hold`]): a median of about 4 s.
pub const PATROL_HOLD_MIN_MS: i32 = 3000;
const PATROL_HOLD_MEAN_MS: f64 = 1500.0;
pub const PATROL_HOLD_MAX_MS: i32 = 20_000;
/// On patrol, the next post stands on the last one's lane within this.
pub const PATROL_REACH: f32 = 600.0;
/// Outside guards past one a lane walk the circuit, at most this many an
/// objective ([`deal_circuit`]).
pub const SURPLUS_CAP: usize = 2;
/// A circuit guard holds each post this long once on it, ms (least, most).
pub const CIRCUIT_HOLD_MS: (i32, i32) = (2000, 5000);
/// The salts of the first patrol hold's phase and of the circuit's holds.
const PHASE_SALT: u32 = 0x7068_6173;
const CIRCUIT_SALT: u32 = 0x6369_7263;

/// A patrol hold off the draw `r` ([`draw`]), ms: [`PATROL_HOLD_MIN_MS`]
/// plus an exponential tail, capped.
pub fn patrol_hold(r: u64) -> i32 {
    let u = ((r >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
    let tail = -PATROL_HOLD_MEAN_MS * u.ln();
    (f64::from(PATROL_HOLD_MIN_MS) + tail).min(f64::from(PATROL_HOLD_MAX_MS)) as i32
}

/// The look point a guard on `p` glances at on patrol: the nearest one of
/// another lane's posts. Round the objective every post is on
/// [`NO_LANE`], and a look [`LANE_SAME`] or more off `p`'s is another
/// lane's; with every look on the objective there is none.
fn glance_of(posts: &[Post], p: &Post) -> Option<Vec3> {
    posts
        .iter()
        .filter(|q| match p.lane {
            NO_LANE => q.lane == NO_LANE && q.look.distance(p.look) >= LANE_SAME,
            l => q.lane != l && q.lane != NO_LANE,
        })
        .map(|q| q.look)
        .min_by(|a, b| a.distance(p.at).total_cmp(&b.distance(p.at)))
}

/// Feet at `feet` stand on a post at `p`.
fn reached(feet: Vec3, p: Vec3) -> bool {
    (feet - p).truncate().length() < ARRIVE && (feet.z - p.z).abs() < super::ARRIVE_HEIGHT
}

/// [`assign_by`] by [`INNER`]'s rules.
#[cfg(test)]
pub fn assign(
    posts: &[Post],
    key: Key,
    guards: &[(usize, Vec3)],
    held: &mut BTreeMap<usize, Held>,
    now: i32,
    round: u32,
    covered: &dyn Fn(usize, Vec3) -> bool,
) -> Vec<(usize, Post)> {
    assign_by(posts, &INNER, key, guards, held, now, round, covered)
}

/// Deals one side's guards of one objective (`guards`: slot and feet, in
/// slot order) their posts by `rules` this tick, keeping each on the post
/// it holds until its spell there ends or a teammate earlier in slot order
/// holds one nearer it than the spread it was dealt at, then the best free
/// post at least [`SPREAD`] from the others' and off its last. With more
/// guards than posts that far apart, the rest share, and keep the shared
/// post. A post `covered` names for a guard (one his follower keeps off)
/// is neither dealt to nor kept by him. `posts` are a survey's
/// ([`Survey::posts`]) or the cover deal's ([`cover_inner`]). With
/// [`Rules::patrol`] the hold is [`patrol_hold`]'s, and the next post
/// keeps the last one's lane within [`PATROL_REACH`], the one it is on
/// when no other there is free.
pub fn assign_by(
    posts: &[Post],
    rules: &Rules,
    key: Key,
    guards: &[(usize, Vec3)],
    held: &mut BTreeMap<usize, Held>,
    now: i32,
    round: u32,
    covered: &dyn Fn(usize, Vec3) -> bool,
) -> Vec<(usize, Post)> {
    let mut taken: Vec<Post> = Vec::new();
    let mut out = Vec::new();
    if posts.is_empty() {
        return out;
    }
    for &(slot, feet) in guards {
        let open = |p: Vec3| !covered(slot, p);
        let prior = held.get(&slot).copied().filter(|h| h.key == key);
        let burnt = held
            .get(&slot)
            .and_then(|h| h.burnt)
            .filter(|(_, until)| now.wrapping_sub(*until) < 0);
        let keep = prior.filter(|h| {
            let done = !h.waits && h.reached.is_some_and(|t| now.wrapping_sub(t) >= h.hold);
            let late =
                !h.waits && h.reached.is_none() && now.wrapping_sub(h.since) >= rules.walk_ms;
            !done
                && !late
                && open(h.post.at)
                && taken.iter().all(|t| t.at.distance(h.post.at) >= h.spread)
        });
        let h = match keep {
            Some(mut h) => {
                if h.reached.is_none() && reached(feet, h.post.at) {
                    h.reached = Some(now);
                }
                h.burnt = burnt;
                h
            }
            None => {
                let turn = prior.map_or(0, |h| h.turn + 1);
                // The post before, which the pick passes over.
                let last = prior.map(|h| h.post.at);
                let r = draw(slot, round, turn);
                let value = |i: usize, p: &Post| {
                    let jitter = ((r.rotate_left(i as u32 * 7) & 0xffff) as f32 / 65535.0) * JITTER;
                    let lane = if rules.lane_taken > 0.0
                        && p.lane != NO_LANE
                        && taken.iter().any(|t| t.lane == p.lane)
                    {
                        rules.lane_taken
                    } else {
                        0.0
                    };
                    p.score + jitter - p.at.distance(feet) * rules.near_weight - lane
                };
                let fresh = |p: &Post| {
                    last.is_none_or(|l| l.distance(p.at) >= SPREAD * 0.5)
                        && burnt.is_none_or(|(b, _)| b.distance(p.at) >= BURN_NEAR)
                        && open(p.at)
                };
                // On patrol a post from the last one's lane within reach.
                let laned = |p: &Post| {
                    prior.is_none_or(|h| {
                        p.lane == h.post.lane && p.at.distance(h.post.at) <= PATROL_REACH
                    })
                };
                let others: Vec<Post> = match rules.ranked {
                    Some(also) => (guards.iter())
                        .filter(|(s, _)| *s != slot)
                        .filter_map(|(s, _)| held.get(s).filter(|h| h.key == key))
                        .map(|h| h.post)
                        .chain(also.iter().copied())
                        .collect(),
                    None => Vec::new(),
                };
                let pick = |spread: f32, patrol: bool| {
                    let free = |p: &Post| {
                        fresh(p)
                            && (!patrol || laned(p))
                            && (spread <= 0.0
                                || (taken.iter().chain(&others))
                                    .all(|t| t.at.distance(p.at) >= spread))
                    };
                    let first = (posts.iter())
                        .filter(|_| rules.ranked.is_some())
                        .find(|p| {
                            p.lane != NO_LANE
                                && !(taken.iter().chain(&others)).any(|t| t.lane == p.lane)
                                && free(p)
                        })
                        .map(|p| p.lane);
                    posts
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| free(p) && first.is_none_or(|l| p.lane == l))
                        .max_by(|(i, p), (j, q)| value(*i, p).total_cmp(&value(*j, q)))
                        .map(|(_, p)| *p)
                };
                let deal = |patrol: bool| {
                    (rules.spread.iter()).find_map(|s| pick(*s, patrol).map(|p| (p, *s)))
                };
                // A lane with no other post in reach: its patrol holds the
                // one it reached, unless burnt or covered.
                let stay = prior.filter(|h| {
                    h.reached.is_some()
                        && open(h.post.at)
                        && burnt.is_none_or(|(b, _)| b.distance(h.post.at) >= BURN_NEAR)
                });
                let dealt = if rules.patrol {
                    deal(true)
                        .or(stay.map(|h| (h.post, 0.0)))
                        .or_else(|| deal(false))
                } else {
                    deal(false)
                };
                let Some((post, spread)) =
                    dealt.or(prior.filter(|h| open(h.post.at)).map(|h| (h.post, 0.0)))
                else {
                    continue;
                };
                // A guard's first patrol hold starts at its own phase.
                let hold = match (rules.patrol, prior) {
                    (false, _) => rules.hold_ms + (r % rules.hold_spread_ms as u64) as i32,
                    (true, Some(_)) => patrol_hold(r),
                    (true, None) => {
                        let tail = (patrol_hold(r) - PATROL_HOLD_MIN_MS) as u64;
                        let phase = draw(slot, round, PHASE_SALT ^ turn) % (tail + 1);
                        PATROL_HOLD_MIN_MS + phase as i32
                    }
                };
                Held {
                    key,
                    post,
                    since: now,
                    reached: reached(feet, post.at).then_some(now),
                    hold,
                    turn,
                    spread,
                    burnt,
                    peek: Peek {
                        since: now,
                        ..Peek::default()
                    },
                    hop: rules.patrol
                        && prior.is_some_and(|h| h.reached.is_some() && h.post.at != post.at),
                    glance: if rules.patrol {
                        glance_of(posts, &post)
                    } else {
                        None
                    },
                    waits: false,
                    approach: None,
                }
            }
        };
        taken.push(h.post);
        held.insert(slot, h);
        out.push((slot, h.post));
    }
    out
}

/// The circuit round an objective from its cover posts `inner`
/// ([`cover_inner`]): those hull down or at a corner, in bearing order
/// round `centre`.
pub fn circuit_of(inner: &[Post], centre: Vec3) -> Vec<Post> {
    let bearing = |p: &Post| (p.at.y - centre.y).atan2(p.at.x - centre.x);
    let mut out: Vec<Post> = (inner.iter())
        .filter(|p| {
            matches!(
                p.class,
                Some(PostClass::HullDown | PostClass::Corner { .. })
            )
        })
        .copied()
        .collect();
    out.sort_by(|a, b| bearing(a).total_cmp(&bearing(b)));
    out
}

/// Deals the guards walking a circuit (`guards`: slot and feet, in slot
/// order) its posts (`circuit`, [`circuit_of`]'s), held under `key`: each
/// holds one a drawn [`CIRCUIT_HOLD_MS`] once on it, then walks to the
/// next in bearing order. One new to it starts at the post nearest it
/// [`SPREAD`] from those dealt before it this tick, else the nearest. A
/// post `covered` names for a guard is passed over.
pub fn deal_circuit(
    circuit: &[Post],
    key: Key,
    guards: &[(usize, Vec3)],
    held: &mut BTreeMap<usize, Held>,
    now: i32,
    round: u32,
    covered: &dyn Fn(usize, Vec3) -> bool,
) -> Vec<(usize, Post)> {
    let n = circuit.len();
    let mut taken: Vec<Vec3> = Vec::new();
    let mut out = Vec::new();
    if n == 0 {
        return out;
    }
    for &(slot, feet) in guards {
        let open = |p: Vec3| !covered(slot, p);
        let prior = held.get(&slot).copied().filter(|h| h.key == key);
        let keep = prior.filter(|h| {
            let done = !h.waits && h.reached.is_some_and(|t| now.wrapping_sub(t) >= h.hold);
            let late = !h.waits && h.reached.is_none() && now.wrapping_sub(h.since) >= WALK_MS;
            !done && !late && open(h.post.at)
        });
        let h = match keep {
            Some(mut h) => {
                if h.reached.is_none() && reached(feet, h.post.at) {
                    h.reached = Some(now);
                }
                h
            }
            None => {
                let nearest = |ok: &dyn Fn(Vec3) -> bool| {
                    (0..n).filter(|&i| ok(circuit[i].at)).min_by(|&i, &j| {
                        circuit[i]
                            .at
                            .distance(feet)
                            .total_cmp(&circuit[j].at.distance(feet))
                    })
                };
                let start = match prior.and_then(|h| circuit.iter().position(|p| p.at == h.post.at))
                {
                    Some(i) => i + 1,
                    None => nearest(&|p| taken.iter().all(|t| t.distance(p) >= SPREAD))
                        .or_else(|| nearest(&|_| true))
                        .unwrap_or(0),
                };
                let Some(post) = (0..n)
                    .map(|k| circuit[(start + k) % n])
                    .find(|p| open(p.at))
                else {
                    continue;
                };
                let turn = prior.map_or(0, |h| h.turn + 1);
                let (lo, hi) = CIRCUIT_HOLD_MS;
                let r = draw(slot, round, CIRCUIT_SALT ^ turn);
                Held {
                    key,
                    post,
                    since: now,
                    reached: reached(feet, post.at).then_some(now),
                    hold: lo + (r % (hi - lo) as u64) as i32,
                    turn,
                    spread: 0.0,
                    burnt: None,
                    peek: Peek {
                        since: now,
                        ..Peek::default()
                    },
                    hop: prior.is_some_and(|h| h.reached.is_some() && h.post.at != post.at),
                    glance: glance_of(circuit, &post),
                    waits: false,
                    approach: None,
                }
            }
        };
        taken.push(h.post.at);
        held.insert(slot, h);
        out.push((slot, h.post));
    }
    out
}

/// A guard pulled back to the objective by a cue ([`Cue`]): it keeps its
/// outpost until `start`, then takes a post round the objective, walking in
/// with care, until `until`.
#[derive(Clone, Copy, Debug)]
pub struct Collapse {
    pub key: Key,
    pub start: i32,
    pub until: i32,
}

/// What pulls a side's guards of one objective back to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// A bot of the side sees an enemy within [`CUE_SEEN`] of it.
    Sighting,
    /// A guard hears a shot or blast within [`CUE_FIRE`] of it.
    Gunfire,
    /// A teammate died within [`CUE_DEATH`] of it, a guard within
    /// [`CUE_DEATH_HEAR`] of him.
    Death,
    /// What the side perceives of an enemy taking it, never where he
    /// stands: a guard hears an enemy's plant or defuse within [`CUE_FIRE`]
    /// of it or his step within [`CUE_CONTACT`], or the HUD shows the take
    /// (`driver::contact_heard`).
    Contact,
}

/// The cues' ranges, units, and how long a collapse lasts past the last
/// cue, ms.
pub const CUE_SEEN: f32 = 900.0;
pub const CUE_FIRE: f32 = 600.0;
pub const CUE_DEATH: f32 = 700.0;
pub const CUE_DEATH_HEAR: f32 = 1500.0;
pub const CUE_CONTACT: f32 = 160.0;
pub const COLLAPSE_MS: i32 = 20_000;
/// The share of a side's outposted guards a cue pulls back (at least one),
/// the nearest the cue first, and the time between their starts, ms, with
/// up to [`STAGGER_DRAW_MS`] more each.
pub const COLLAPSE_SHARE: f32 = 0.5;
pub const STAGGER_MS: i32 = 1000;
pub const STAGGER_DRAW_MS: u64 = 600;
/// A guard pulled back is back within this of the objective.
pub const BACK_NEAR: f32 = 300.0;
/// How long a client's death stays in [`Posts::fallen`], ms.
pub const FALLEN_MS: i32 = 120_000;

/// A side's cues as `bot_match` counts them: collapses started, those a
/// guard came back from, and the ms from cue to the first back.
#[derive(Clone, Copy, Debug, Default)]
pub struct CueTally {
    pub cues: u32,
    pub back: u32,
    pub back_ms: u64,
}

/// One side's collapse onto one objective under way.
#[derive(Clone, Copy, Debug)]
pub struct Falling {
    pub fired: i32,
    pub until: i32,
    pub back: bool,
}

/// What the driver keeps for the posts: the surveys of the graph they were
/// made on, and each guard's post.
#[derive(Default)]
pub struct Posts {
    /// The generation of the graph the surveys were made on
    /// (`BotDriver::graph`), `None` before the first.
    graph: Option<u64>,
    pub surveys: Vec<(Key, Arc<Survey>)>,
    /// The anchors [`Self::surveys`] were made for, for the post census.
    #[cfg(any(test, feature = "testing"))]
    pub anchors: Vec<Anchor>,
    /// The outposts, as [`Self::surveys`].
    pub outers: Vec<(Key, Arc<Outer>)>,
    /// The cover deal's posts ([`cover_inner`], [`Self::cover_outer`]), keyed
    /// as [`Self::surveys`] and [`Self::outers`] with outposts'
    /// [`Hold::Outer`]: made only once a side with `Bot::posts` on asks;
    /// and the circuits ([`Self::circuit`]) under [`Hold::Circuit`], once
    /// a side with `Bot::patrol` on walks one.
    pub covers: Vec<(Key, Arc<[Post]>)>,
    /// What the surveys', outposts' and cover builds learnt on this graph,
    /// which the next build reads ([`Memo`]).
    memo: Memo,
    /// The anchor this tick made a list for ([`Self::waits`]), the key of
    /// [`Anchor::key`]; [`Self::new_tick`] clears it.
    made_for: Option<Key>,
    pub held: BTreeMap<usize, Held>,
    /// Per bot, the last exposure sample ([`Survey::exposure`]).
    pub exposure: BTreeMap<usize, [f32; 2]>,
    /// Per bot with an objective this tick, that objective's survey
    /// (`bot_match`'s ways in).
    #[cfg(any(test, feature = "testing"))]
    pub surveyed: BTreeMap<usize, Arc<Survey>>,
    /// Per team (axis 0, allies 1), the S&D site its defenders converge on
    /// and the `level.time` its last sighting there runs out.
    pub hot: [Option<(usize, i32)>; 2],
    /// The round [`Self::hot`] was read in.
    pub round: u32,
    /// Per bot, its way in to the objective it makes for ([`lanes`]).
    pub lanes: BTreeMap<usize, Lane>,
    /// Per bot, its pull back to the objective it guards.
    pub collapse: BTreeMap<usize, Collapse>,
    /// Per side (axis 0, allies 1) and objective, the collapse under way.
    pub falling: BTreeMap<(usize, Key), Falling>,
    /// Every playing client on a side last tick, by slot: who died since.
    pub alive: BTreeMap<usize, (i32, [f32; 3])>,
    /// The deaths of the last [`FALLEN_MS`]: team, where, `level.time`.
    pub fallen: Vec<(i32, [f32; 3], i32)>,
    /// Per side, `bot_match`'s cue counts.
    pub tally: [CueTally; 2],
    /// Per side, where a teammate last saw the enemy carrying its `ctf`
    /// flag, and when.
    pub carrier: [Option<([f32; 3], i32)>; 2],
    /// Per side (its team) and objective, the `level.time` until which an
    /// enemy's plant a guard heard there holds its guards' eyes on it
    /// ([`OBJECTIVE_HEARD_MS`]).
    pub heard: BTreeMap<(i32, Key), i32>,
    /// With a bomb down, the attackers' bomb-line post round it, by the
    /// anchor's key, `None` inside where none was found ([`bomb_line`]):
    /// looked for once per plant, forgotten with no bomb down.
    pub bomb_line: Option<(Key, Option<Post>)>,
}

impl Posts {
    /// [`Self::tally`] as plain counts: cues, backs, ms to the first back.
    pub fn cue_tally(&self) -> [(u32, u32, u64); 2] {
        self.tally.map(|t| (t.cues, t.back, t.back_ms))
    }

    /// Forgets the memo's traces, ahead of a tick's builds: the shot trace
    /// meets movers, world copies and vehicles, which may have moved since
    /// the last tick's ([`Memo`]).
    pub fn new_tick(&mut self) {
        if !self.memo.traces.is_empty() {
            self.memo.traces = Default::default();
        }
        self.made_for = None;
    }

    /// Whether a deal of `a` waits a tick for the lists in `need` not
    /// made yet: one anchor's post lists a tick, the first to make one
    /// taking the tick, so a round's first deal spreads its builds one
    /// anchor a tick (an anchor's outposts and cover outposts share the
    /// tick's traces). Surveys take no tick: the ways in and exposure
    /// need them at once.
    pub fn waits(&self, a: &Anchor, need: &[List]) -> bool {
        fn has<T>(v: &[(Key, T)], k: Key) -> bool {
            v.iter().any(|(x, _)| *x == k)
        }
        let key = a.key();
        let made = |l: &List| {
            match l {
                List::Outer(b) => has(&self.outers, banded(key, b)),
                List::CoverInner => has(&self.covers, key),
                // Made only over outposts ([`Self::outer`]) to deal.
                List::CoverOuter(b) => {
                    has(&self.covers, banded(outer_key(key), b))
                        || (self.outers.iter())
                            .any(|(k, o)| *k == banded(key, b) && o.posts.is_empty())
                }
            }
        };
        self.made_for.is_some_and(|k| k != key) && !need.iter().all(made)
    }

    /// Takes `old`'s surveys and outposts, for a level on the same map and
    /// graph: they rest only on the graph and the world, which a restart
    /// keeps. Everything else a level resets.
    pub fn carry_surveys(&mut self, old: &mut Posts) {
        self.graph = old.graph;
        self.surveys = std::mem::take(&mut old.surveys);
        #[cfg(any(test, feature = "testing"))]
        {
            self.anchors = std::mem::take(&mut old.anchors);
        }
        self.outers = std::mem::take(&mut old.outers);
        self.covers = std::mem::take(&mut old.covers);
        self.memo = std::mem::take(&mut old.memo);
    }

    /// The outposts made round a ring anchor at `at`, in every band.
    pub fn ring_outposts(&self, at: [f32; 3]) -> impl Iterator<Item = &Outer> {
        self.outers
            .iter()
            .filter(move |(k, _)| k.ring_at() == Some(at))
            .map(|(_, o)| &**o)
    }

    /// Drops what the posts keep for `slot`'s bot.
    pub fn forget(&mut self, slot: usize) {
        self.held.remove(&slot);
        self.exposure.remove(&slot);
        #[cfg(any(test, feature = "testing"))]
        self.surveyed.remove(&slot);
        self.lanes.remove(&slot);
        self.collapse.remove(&slot);
    }

    /// Forgets every survey made under another graph generation than
    /// `graph`.
    fn on_graph(&mut self, graph: u64) {
        if self.graph != Some(graph) {
            self.graph = Some(graph);
            self.surveys.clear();
            #[cfg(any(test, feature = "testing"))]
            self.anchors.clear();
            self.outers.clear();
            self.covers.clear();
            self.memo = Memo::default();
            self.held.clear();
        }
    }

    /// The survey of `a` on `g`, generation `graph`, made now if it is
    /// new; `clear` traces.
    pub fn survey(
        &mut self,
        graph: u64,
        g: &Arc<NavGraph>,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        a: &Anchor,
    ) -> Arc<Survey> {
        self.on_graph(graph);
        let key = a.key();
        if let Some((_, s)) = self.surveys.iter().find(|(k, _)| *k == key) {
            return s.clone();
        }
        let s = self.with_memo(g, clear, |clear, closes| {
            Arc::new(survey_by(g, clear, closes, a))
        });
        #[cfg(any(test, feature = "testing"))]
        {
            self.anchors.retain(|x| x.key() != key);
            self.anchors.push(*a);
            if self.anchors.len() > 64 {
                self.anchors.remove(0);
            }
        }
        // A planted bomb is a new anchor every round: keep the cache small.
        if self.surveys.len() >= 64 {
            self.surveys.remove(0);
        }
        self.surveys.push((key, s.clone()));
        s
    }

    /// The outposts of `a` on `g` in `band` ([`outer`]), made now if new;
    /// cached under the anchor's key with a band other than [`OUT_BAND`]
    /// in [`Key::band`].
    pub fn outer(
        &mut self,
        graph: u64,
        g: &Arc<NavGraph>,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        a: &Anchor,
        band: &Band,
    ) -> Arc<Outer> {
        self.on_graph(graph);
        let key = banded(a.key(), band);
        if let Some((_, s)) = self.outers.iter().find(|(k, _)| *k == key) {
            return s.clone();
        }
        self.made_for = Some(a.key());
        let lanes = self.lanes(key, g, a, band);
        let s = self.with_memo(g, clear, |clear, closes| {
            Arc::new(Outer {
                posts: outposts(g, clear, closes, &lanes, false),
            })
        });
        if self.outers.len() >= 64 {
            self.outers.remove(0);
        }
        self.outers.push((key, s.clone()));
        s
    }

    /// The cover deal's posts round `a` ([`cover_inner`]), made now if new
    /// from its survey `s`.
    pub fn cover_inner(
        &mut self,
        graph: u64,
        g: &Arc<NavGraph>,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        a: &Anchor,
        s: &Survey,
    ) -> Arc<[Post]> {
        self.on_graph(graph);
        let key = a.key();
        self.cover(key, Some(key), g, clear, |clear, _| {
            cover_inner(g, clear, a, s)
        })
    }

    /// The cover deal's outposts of `a` in `band` ([`outposts`] with `cover`), made
    /// now if new.
    pub fn cover_outer(
        &mut self,
        graph: u64,
        g: &Arc<NavGraph>,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        a: &Anchor,
        band: &Band,
    ) -> Arc<[Post]> {
        self.on_graph(graph);
        let key = banded(outer_key(a.key()), band);
        // Asked each tick: a list made already needs no lanes, which the
        // memo may have let go.
        if let Some((_, c)) = self.covers.iter().find(|(k, _)| *k == key) {
            return c.clone();
        }
        let lanes = self.lanes(
            Key {
                hold: Hold::Inner,
                ..key
            },
            g,
            a,
            band,
        );
        self.cover(key, Some(a.key()), g, clear, |clear, closes| {
            outposts(g, clear, closes, &lanes, true)
        })
    }

    /// The circuit round `a` ([`circuit_of`] over [`Self::cover_inner`]'s
    /// posts), made now if new: only once a side with `Bot::patrol` on
    /// walks one.
    pub fn circuit(
        &mut self,
        graph: u64,
        g: &Arc<NavGraph>,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        a: &Anchor,
        s: &Survey,
    ) -> Arc<[Post]> {
        let inner = self.cover_inner(graph, g, clear, a, s);
        self.cover(circuit_key(a.key()), None, g, clear, |_, _| {
            circuit_of(&inner, Vec3::from(a.centre()))
        })
    }

    /// The [`Lanes`] of `a` in `band`, kept in [`Self::memo`] under `key`
    /// (the anchor's and band's, [`Hold::Inner`]) for the other deal's
    /// outposts.
    fn lanes(&mut self, key: Key, g: &NavGraph, a: &Anchor, band: &Band) -> Arc<Lanes> {
        let lanes = &mut self.memo.lanes;
        if let Some((_, l)) = lanes.iter().find(|(k, _)| *k == key) {
            return l.clone();
        }
        let l = Arc::new(lanes_of(g, a, band));
        if lanes.len() >= 64 {
            lanes.remove(0);
        }
        lanes.push((key, l.clone()));
        l
    }

    /// [`Self::covers`]' entry under `key`, made by `make` through
    /// [`Self::with_memo`] if new, for the anchor `of` ([`Self::waits`];
    /// `None` for a build too cheap to take the tick).
    fn cover(
        &mut self,
        key: Key,
        of: Option<Key>,
        g: &NavGraph,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        make: impl FnOnce(&dyn Fn(Vec3, Vec3) -> bool, &dyn Fn(u32) -> bool) -> Vec<Post>,
    ) -> Arc<[Post]> {
        if let Some((_, c)) = self.covers.iter().find(|(k, _)| *k == key) {
            return c.clone();
        }
        if of.is_some() {
            self.made_for = of;
        }
        let c: Arc<[Post]> = self.with_memo(g, clear, make).into();
        if self.covers.len() >= 64 {
            self.covers.remove(0);
        }
        self.covers.push((key, c.clone()));
        c
    }

    /// `make` run with `clear` and [`closes_way`] read through
    /// [`Self::memo`]: the cover deal's outposts, made in the tick today's
    /// of the same anchor are, find most of their traces and ways there,
    /// and a survey the ways a build before it met on the same ground.
    fn with_memo<T>(
        &mut self,
        g: &NavGraph,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        make: impl FnOnce(&dyn Fn(Vec3, Vec3) -> bool, &dyn Fn(u32) -> bool) -> T,
    ) -> T {
        if self.memo.traces.len() > MEMO_TRACES {
            self.memo = Memo::default();
        }
        let memo = std::cell::RefCell::new(std::mem::take(&mut self.memo));
        let traced = |a: Vec3, b: Vec3| {
            let k = [a, b].map(|v| v.to_array().map(f32::to_bits));
            let hit = memo.borrow().traces.get(&k).copied();
            hit.unwrap_or_else(|| {
                let v = clear(a, b);
                memo.borrow_mut().traces.insert(k, v);
                v
            })
        };
        let closes = |n: u32| {
            let hit = memo.borrow().closes.get(&n).copied();
            hit.unwrap_or_else(|| {
                let v = closes_way(g, g.nodes[n as usize]);
                memo.borrow_mut().closes.insert(n, v);
                v
            })
        };
        let out = make(&traced, &closes);
        self.memo = memo.into_inner();
        out
    }
}

/// The shot trace's verdicts by their segment's bits, this tick's only
/// ([`Posts::new_tick`]: the trace meets movers, world copies and vehicles,
/// which move between ticks), and on one graph [`closes_way`]'s by node and
/// the outposts' [`Lanes`], which rest only on the graph. What is read here
/// equals what would be made again, so a build makes the same lists with or
/// without it.
#[derive(Default)]
struct Memo {
    traces: std::collections::HashMap<[[u32; 3]; 2], bool>,
    closes: std::collections::HashMap<u32, bool>,
    lanes: Vec<(Key, Arc<Lanes>)>,
}

/// [`Memo`] starts again past this many traces (a planted bomb is a new
/// anchor each round).
const MEMO_TRACES: usize = 1 << 17;

/// The key outposts are held under: the anchor's marked [`Hold::Outer`],
/// so a guard moving between an outpost and a post round the objective
/// takes a fresh pick.
pub fn outer_key(key: Key) -> Key {
    Key {
        hold: Hold::Outer,
        ..key
    }
}

/// The key the bomb-line post is held under ([`bomb_line`]).
pub fn line_key(key: Key) -> Key {
    Key {
        hold: Hold::Line,
        ..key
    }
}

/// `key` with `band` in [`Key::band`] unless it is [`OUT_BAND`]: what the
/// outposts made in it are cached under.
fn banded(mut key: Key, band: &Band) -> Key {
    if *band != OUT_BAND {
        key.band = band.far_max.to_bits();
    }
    key
}

/// A list [`Posts::waits`] checks is made: an anchor's outposts in a
/// band, the cover deal's posts round it, its cover outposts in a band.
pub enum List<'a> {
    Outer(&'a Band),
    CoverInner,
    CoverOuter(&'a Band),
}

/// The key a circuit ([`Posts::circuit`]) is cached and walked under.
pub fn circuit_key(key: Key) -> Key {
    Key {
        hold: Hold::Circuit,
        ..key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the segment `a` to `b` meets the box `lo` to `hi` (slab test).
    fn meets(a: Vec3, b: Vec3, lo: Vec3, hi: Vec3) -> bool {
        let (d, mut t0, mut t1) = (b - a, 0.0f32, 1.0f32);
        for i in 0..3 {
            if d[i].abs() < 1e-6 {
                if a[i] < lo[i] || a[i] > hi[i] {
                    return false;
                }
                continue;
            }
            let (u, v) = ((lo[i] - a[i]) / d[i], (hi[i] - a[i]) / d[i]);
            t0 = t0.max(u.min(v));
            t1 = t1.min(u.max(v));
        }
        t0 <= t1
    }

    /// Nodes joined by edges in both directions; `pairs` index `nodes`.
    fn graph_of(nodes: &[Vec3], pairs: &[(u32, u32)]) -> NavGraph {
        let mut edges = vec![Vec::new(); nodes.len()];
        for &(a, b) in pairs {
            edges[a as usize].push(b);
            edges[b as usize].push(a);
        }
        NavGraph::from_parts(nodes.to_vec(), edges)
    }

    /// The watched point is the origin; the post stands 200 east of it.
    const LOOK: Vec3 = Vec3::ZERO;
    const POST: Vec3 = Vec3::new(200.0, 0.0, 0.0);

    /// A wall of height `h` right in front of the post blocks a crouched
    /// chest from a standing eye at the point, but not the crouched eye's
    /// line to a standing chest.
    #[test]
    fn a_post_behind_a_low_wall_is_hull_down() {
        let (lo, hi) = (
            Vec3::new(180.0, -1000.0, 0.0),
            Vec3::new(190.0, 1000.0, 35.0),
        );
        let clear = |a, b| !meets(a, b, lo, hi);
        let g = graph_of(&[POST], &[]);
        assert_eq!(classify(&g, &clear, 0, LOOK), PostClass::HullDown);
    }

    /// A tall wall ending short of the post's side hides it standing, and a
    /// level neighbour past the wall's end sees the point: that node is the
    /// step out.
    #[test]
    fn a_post_behind_a_corner_with_a_level_neighbour_is_a_corner() {
        let (lo, hi) = (
            Vec3::new(90.0, -1000.0, 0.0),
            Vec3::new(110.0, 100.0, 200.0),
        );
        let clear = |a, b| !meets(a, b, lo, hi);
        let side = Vec3::new(200.0, 300.0, 10.0);
        let g = graph_of(&[POST, side], &[(0, 1)]);
        assert_eq!(
            classify(&g, &clear, 0, LOOK),
            PostClass::Corner { step_out: side }
        );
        // The same neighbour 30 up is no step out.
        let high = Vec3::new(200.0, 300.0, 30.0);
        let g = graph_of(&[POST, high], &[(0, 1)]);
        assert_eq!(classify(&g, &clear, 0, LOOK), PostClass::Blind);
    }

    #[test]
    fn a_post_in_the_open_is_open() {
        let g = graph_of(&[POST], &[]);
        assert_eq!(classify(&g, &|_, _| true, 0, LOOK), PostClass::Open);
    }

    /// A tall wall across the whole line and no neighbour that gets round it.
    #[test]
    fn a_post_behind_a_tall_wall_with_no_neighbour_is_blind() {
        let (lo, hi) = (
            Vec3::new(90.0, -1000.0, 0.0),
            Vec3::new(110.0, 1000.0, 200.0),
        );
        let clear = |a, b| !meets(a, b, lo, hi);
        let g = graph_of(&[POST, Vec3::new(200.0, 40.0, 0.0)], &[(0, 1)]);
        assert_eq!(classify(&g, &clear, 0, LOOK), PostClass::Blind);
    }

    /// No post covered.
    fn open(_: usize, _: Vec3) -> bool {
        false
    }

    /// Posts in a row 40 apart, every fourth one hidden better.
    fn row() -> Survey {
        let mut posts: Vec<Post> = (0..12)
            .map(|i| Post {
                at: Vec3::new(40.0 * i as f32, 0.0, 0.0),
                score: if i % 4 == 0 { 1.0 } else { 0.5 },
                crouch: i % 4 == 0,
                look: Vec3::ZERO,
                lane: NO_LANE,
                class: None,
            })
            .collect();
        posts.sort_by(|x, y| y.score.total_cmp(&x.score));
        Survey {
            posts,
            ways: vec![Vec3::new(600.0, 500.0, 0.0), Vec3::new(600.0, -500.0, 0.0)],
            ..Survey::default()
        }
    }

    /// Three guards standing together are dealt posts at least `SPREAD`
    /// apart, and keep them tick to tick.
    #[test]
    fn guards_of_one_objective_get_posts_apart() {
        let s = row();
        let guards = [(1, Vec3::ZERO), (2, Vec3::ZERO), (3, Vec3::ZERO)];
        let mut held = BTreeMap::new();
        let a = assign(&s.posts, Key::default(), &guards, &mut held, 0, 1, &open);
        assert_eq!(a.len(), 3);
        for (i, x) in a.iter().enumerate() {
            for y in &a[i + 1..] {
                assert!(x.1.at.distance(y.1.at) >= SPREAD, "{x:?} {y:?}");
            }
        }
        let b = assign(&s.posts, Key::default(), &guards, &mut held, 50, 1, &open);
        assert_eq!(a, b, "kept");
    }

    /// A guard dealt a post near a teammate's, where the posts leave no
    /// room, keeps it tick to tick.
    #[test]
    fn a_guard_sharing_a_post_keeps_it() {
        let s = row();
        let guards = [1, 2, 3, 4].map(|s| (s, Vec3::ZERO));
        let mut held = BTreeMap::new();
        let a = assign(&s.posts, Key::default(), &guards, &mut held, 0, 1, &open);
        assert_eq!(held[&4].spread, 0.0, "the fourth shares");
        let b = assign(&s.posts, Key::default(), &guards, &mut held, 50, 1, &open);
        assert_eq!(a, b, "kept");
        assert_eq!(held[&4].turn, 0);
    }

    /// A guard on its post moves to another once its hold there runs out,
    /// and not before.
    #[test]
    fn a_guard_moves_on_after_its_hold() {
        let s = row();
        let mut held = BTreeMap::new();
        let far = [(1, Vec3::new(0.0, 3000.0, 0.0))];
        let first = assign(&s.posts, Key::default(), &far, &mut held, 0, 1, &open)[0].1;
        let on = [(1, first.at)];
        assign(&s.posts, Key::default(), &on, &mut held, 50, 1, &open);
        assert_eq!(held[&1].reached, Some(50));
        let hold = held[&1].hold;
        assert!((HOLD_MS..HOLD_MS + HOLD_SPREAD_MS).contains(&hold));
        let before = assign(
            &s.posts,
            Key::default(),
            &on,
            &mut held,
            50 + hold - 50,
            1,
            &open,
        )[0]
        .1;
        assert_eq!(before, first);
        let after = assign(
            &s.posts,
            Key::default(),
            &on,
            &mut held,
            50 + hold,
            1,
            &open,
        )[0]
        .1;
        assert!(after.at.distance(first.at) >= SPREAD * 0.5, "moved on");
    }

    /// A post a parked vehicle covers is neither dealt nor kept: the guard
    /// on one when the vehicle parks takes another at once, and with every
    /// post covered he gets none.
    #[test]
    fn a_covered_post_is_neither_dealt_nor_kept() {
        let s = row();
        let guards = [(1, Vec3::ZERO)];
        let mut held = BTreeMap::new();
        let first = assign(&s.posts, Key::default(), &guards, &mut held, 0, 1, &open)[0].1;
        let under = |_: usize, p: Vec3| p == first.at;
        let next = assign(&s.posts, Key::default(), &guards, &mut held, 50, 1, &under)[0].1;
        assert_ne!(next.at, first.at, "let go at once");
        let fresh = assign(
            &s.posts,
            Key::default(),
            &guards,
            &mut BTreeMap::new(),
            0,
            1,
            &under,
        );
        assert_ne!(fresh[0].1.at, first.at, "never dealt");
        let all = |_: usize, _: Vec3| true;
        assert!(assign(&s.posts, Key::default(), &guards, &mut held, 100, 1, &all).is_empty());
    }

    /// The grid cells `keep` takes, 32 apart, each linked both ways to
    /// its four neighbours.
    fn grid(span: i32, keep: impl Fn(i32, i32) -> bool) -> NavGraph {
        let cells: Vec<(i32, i32)> = (-span..=span)
            .flat_map(|j| (-span..=span).map(move |i| (i, j)))
            .filter(|&(i, j)| keep(i, j))
            .collect();
        let at: BTreeMap<(i32, i32), u32> = cells
            .iter()
            .enumerate()
            .map(|(n, &c)| (c, n as u32))
            .collect();
        let nodes = cells
            .iter()
            .map(|&(i, j)| Vec3::new(32.0 * i as f32, 32.0 * j as f32, 0.0))
            .collect();
        let edges = cells
            .iter()
            .map(|&(i, j)| {
                [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .filter_map(|(di, dj)| at.get(&(i + di, j + dj)).copied())
                    .collect()
            })
            .collect();
        NavGraph::from_parts(nodes, edges)
    }

    /// A plus of corridors three nodes wide out to 2400 from the middle.
    fn plus() -> NavGraph {
        grid(75, |i, j| i.abs() <= 1 || j.abs() <= 1)
    }

    /// A body in a corridor one node wide closes it; in one three nodes
    /// wide the way goes round him. Between two rooms joined by a one-node
    /// door, a body in the door closes the way and one in a room does not.
    #[test]
    fn a_body_in_a_narrow_way_closes_it() {
        let row = grid(8, |_, j| j == 0);
        assert!(closes_way(&row, Vec3::ZERO));
        let wide = grid(8, |_, j| j.abs() <= 1);
        assert!(!closes_way(&wide, Vec3::ZERO));
        assert!(!closes_way(&wide, Vec3::new(0.0, 32.0, 0.0)));
        let rooms = grid(8, |i, j| {
            (i.abs() >= 2 && j.abs() <= 3) || (i == 0 && j == 0) || (i.abs() == 1 && j == 0)
        });
        assert!(closes_way(&rooms, Vec3::ZERO), "the door");
        assert!(!closes_way(&rooms, Vec3::new(160.0, 0.0, 0.0)), "a room");
    }

    /// The survey deals no post in a door its ring takes in.
    #[test]
    fn no_post_stands_in_a_door() {
        let rooms = grid(8, |i, j| {
            (i.abs() >= 2 && j.abs() <= 3) || i.abs() <= 1 && j == 0
        });
        let a = Anchor::Ring {
            at: [96.0, 0.0, 0.0],
            inner: 0.0,
            outer: 250.0,
        };
        let s = survey(&rooms, &|_, _| true, &a);
        assert!(!s.posts.is_empty());
        for p in &s.posts {
            assert!(p.at.x.abs() > 40.0, "a post in the door: {p:?}");
        }
    }

    /// A survey goes with the graph generation it was made under, though
    /// the next graph sits where the last one did: CoD1 frees the old graph
    /// before it builds the new one, so an address can repeat (QUAL-019).
    #[test]
    fn surveys_go_with_their_graph_generation() {
        let g = std::sync::Arc::new(plus());
        let a = Anchor::Ring {
            at: [0.0, 0.0, 0.0],
            inner: 48.0,
            outer: 400.0,
        };
        let mut p = Posts::default();
        let first = p.survey(1, &g, &|_, _| true, &a);
        assert!(std::sync::Arc::ptr_eq(
            &first,
            &p.survey(1, &g, &|_, _| true, &a)
        ));
        let again = p.survey(2, &g, &|_, _| true, &a);
        assert!(!std::sync::Arc::ptr_eq(&first, &again), "made again");
        assert_eq!(p.surveys.len(), 1);
    }

    /// Outposts stand out on each corridor between `OUT_NEAR` and the band's
    /// edge, watching further out along it; three guards hold three of
    /// the corridors, `OUT_SPREAD` or more apart.
    #[test]
    fn outposts_hold_the_ways_in_apart() {
        let g = plus();
        let a = Anchor::Ring {
            at: [0.0, 0.0, 0.0],
            inner: 48.0,
            outer: 400.0,
        };
        let o = outer(&g, &|_, _| true, &a, &OUT_BAND);
        let lanes: std::collections::BTreeSet<u8> = o.posts.iter().map(|p| p.lane).collect();
        assert_eq!(lanes.len(), 4, "a lane per corridor");
        for p in &o.posts {
            let d = p.at.length();
            assert!((OUT_NEAR * 0.75..=OUT_FAR_MAX).contains(&d), "{p:?}");
            assert!(
                p.look.length() > d + WATCH_AHEAD * 0.5,
                "watches further out: {p:?}"
            );
        }
        let guards = [(1, Vec3::ZERO), (2, Vec3::ZERO), (3, Vec3::ZERO)];
        let mut held = BTreeMap::new();
        let dealt = assign_by(
            &o.posts,
            &OUTER,
            outer_key(Key::default()),
            &guards,
            &mut held,
            0,
            1,
            &open,
        );
        assert_eq!(dealt.len(), 3);
        let lanes: std::collections::BTreeSet<u8> = dealt.iter().map(|p| p.1.lane).collect();
        assert_eq!(lanes.len(), 3, "one lane each: {dealt:?}");
        for (i, x) in dealt.iter().enumerate() {
            for y in &dealt[i + 1..] {
                assert!(x.1.at.distance(y.1.at) >= OUT_SPREAD, "{x:?} {y:?}");
            }
        }
    }

    /// A guard whose post is burnt takes one at least `BURN_NEAR` off it.
    #[test]
    fn a_burnt_post_is_passed_over() {
        let s = row();
        let mut held = BTreeMap::new();
        let guards = [(1, Vec3::ZERO)];
        let first = assign(&s.posts, Key::default(), &guards, &mut held, 0, 1, &open)[0].1;
        let h = held.get_mut(&1).unwrap();
        h.burnt = Some((first.at, BURN_MS));
        h.reached = Some(-h.hold);
        let next = assign(&s.posts, Key::default(), &guards, &mut held, 50, 1, &open)[0].1;
        assert!(
            next.at.distance(first.at) >= BURN_NEAR,
            "{first:?} {next:?}"
        );
    }

    /// Two bots far off get different ways in; a third near the objective
    /// gets none.
    #[test]
    fn bots_far_off_take_different_lanes() {
        let s = row();
        let centre = Vec3::ZERO;
        let bots = [
            (1, Vec3::new(3000.0, 0.0, 0.0)),
            (2, Vec3::new(3000.0, 50.0, 0.0)),
            (3, Vec3::new(300.0, 0.0, 0.0)),
        ];
        let mut kept = BTreeMap::new();
        let l = lanes(&s, Key::default(), centre, &bots, &mut kept, 0, LANE_FAR);
        assert_eq!(l.len(), 2);
        assert_ne!(l[0].1, l[1].1);
        // Once nearer the objective than its way in, the lane is passed.
        let on = [(1, Vec3::new(100.0, 0.0, 0.0))];
        assert!(lanes(&s, Key::default(), centre, &on, &mut kept, 50, LANE_FAR).is_empty());
    }

    #[test]
    fn ring_outposts_are_the_rings_at_the_point_in_every_band() {
        let at = [10.0, 20.0, 30.0];
        let ring = Anchor::Ring {
            at,
            inner: 0.0,
            outer: 300.0,
        };
        let zone = Anchor::Zone {
            mins: at,
            maxs: [40.0, 50.0, 60.0],
            stand: at,
        };
        let far = Key {
            band: 900.0f32.to_bits(),
            ..ring.key()
        };
        let outer = |x: f32| {
            Arc::new(Outer {
                posts: row()
                    .posts
                    .into_iter()
                    .take(1)
                    .map(|p| Post {
                        at: Vec3::splat(x),
                        ..p
                    })
                    .collect(),
            })
        };
        let p = Posts {
            outers: vec![
                (ring.key(), outer(1.0)),
                (zone.key(), outer(2.0)),
                (far, outer(3.0)),
            ],
            ..Posts::default()
        };
        let got: Vec<f32> = p.ring_outposts(at).map(|o| o.posts[0].at.x).collect();
        assert_eq!(got, [1.0, 3.0]);
        assert_eq!(p.ring_outposts([10.0, 20.0, 31.0]).count(), 0);
        assert_ne!(outer_key(ring.key()), ring.key());
        assert_ne!(far, ring.key());
    }

    /// A box from `lo` to `hi` the shot trace stops in.
    fn walled(lo: Vec3, hi: Vec3) -> impl Fn(Vec3, Vec3) -> bool {
        move |a, b| !meets(a, b, lo, hi)
    }

    /// The plus's ring round its middle.
    fn ring(outer: f32) -> Anchor {
        Anchor::Ring {
            at: [0.0, 0.0, 0.0],
            inner: 48.0,
            outer,
        }
    }

    /// A wall 50 high across the east corridor: outposts short of it watch
    /// a lane point past it, hidden crouched (today's crouch) though their
    /// crouched eye sees nothing over it. In the cover deal they stand:
    /// only a hull-down post crouches.
    #[test]
    fn with_posts_a_guard_crouches_only_hull_down() {
        let clear = walled(Vec3::new(700.0, -100.0, 0.0), Vec3::new(710.0, 100.0, 50.0));
        let o = outer(&plus(), &clear, &ring(400.0), &OUT_BAND);
        let cover = cover_outer(&plus(), &clear, &ring(400.0), &OUT_BAND);
        assert_eq!(cover.len(), o.posts.len());
        let hid: Vec<&Post> = o.posts.iter().filter(|p| p.crouch).collect();
        assert!(!hid.is_empty(), "a post crouches today");
        for p in &hid {
            let c = cover.iter().find(|c| c.at == p.at).unwrap();
            assert_eq!(c.class, Some(PostClass::Open), "{c:?}");
            assert!(!c.crouch, "{c:?}");
        }
        for c in &cover {
            assert_eq!(c.crouch, c.class == Some(PostClass::HullDown), "{c:?}");
        }
    }

    /// In the cover deal a post round the objective watches the nearest
    /// way in, not the centre.
    #[test]
    fn with_posts_an_inner_post_looks_at_a_way_in() {
        let (g, a) = (plus(), ring(400.0));
        let s = survey(&g, &|_, _| true, &a);
        let cover = cover_inner(&g, &|_, _| true, &a, &s);
        assert_eq!(cover.len(), s.posts.len());
        assert!(!s.ways.is_empty());
        for p in &cover {
            let nearest = s
                .ways
                .iter()
                .min_by(|a, b| a.distance(p.at).total_cmp(&b.distance(p.at)))
                .unwrap();
            assert_eq!(p.look, *nearest, "{p:?}");
        }
        assert!(s.posts.iter().all(|p| p.look == Vec3::ZERO), "today's look");
    }

    /// A wall 35 high just past the ring on the east corridor makes the
    /// posts by it hull down against the east way in; every one scores
    /// over every open post, and leads the cover deal.
    #[test]
    fn with_posts_hull_down_outscores_open() {
        let clear = walled(Vec3::new(270.0, -100.0, 0.0), Vec3::new(280.0, 100.0, 35.0));
        let (g, a) = (plus(), ring(250.0));
        let s = survey(&g, &clear, &a);
        let cover = cover_inner(&g, &clear, &a, &s);
        let of = |c: PostClass| cover.iter().filter(move |p| p.class == Some(c));
        let hull = of(PostClass::HullDown)
            .map(|p| p.score)
            .fold(f32::INFINITY, f32::min);
        let open = of(PostClass::Open)
            .map(|p| p.score)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(hull.is_finite() && open.is_finite(), "{cover:?}");
        assert!(hull > open, "{hull} {open}");
        assert_eq!(cover[0].class, Some(PostClass::HullDown));
    }

    /// A graph that ends inside the band the ways in are looked for in:
    /// no way in, posts all the same, each watching the centre.
    #[test]
    fn an_objective_with_no_ways_in_still_gets_posts() {
        let a = Anchor::Ring {
            at: [0.0, 0.0, 0.0],
            inner: 0.0,
            outer: 250.0,
        };
        let g = grid(4, |_, _| true);
        let s = survey(&g, &|_, _| true, &a);
        assert!(s.ways.is_empty());
        assert!(!s.posts.is_empty());
        let cover = cover_inner(&g, &|_, _| true, &a, &s);
        assert_eq!(cover.len(), s.posts.len());
        for p in &cover {
            assert_eq!(p.look, Vec3::ZERO, "{p:?}");
            assert_eq!(p.crouch, p.class == Some(PostClass::HullDown), "{p:?}");
        }
    }

    /// A guard dealt a corner post stands on it, then by turns steps out
    /// for 1-3 s and back for 1-3 s, each hold from reaching the spot; the
    /// draws differ spell to spell.
    #[test]
    fn a_corner_guard_steps_out_and_back() {
        let (at, step_out) = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(32.0, 0.0, 0.0));
        let post = Post {
            at,
            score: 1.0,
            crouch: false,
            look: Vec3::new(500.0, 0.0, 0.0),
            lane: NO_LANE,
            class: Some(PostClass::Corner { step_out }),
        };
        let mut held = BTreeMap::new();
        let far = Vec3::new(0.0, 600.0, 0.0);
        assign_by(
            &[post],
            &INNER,
            Key::default(),
            &[(5, far)],
            &mut held,
            0,
            1,
            &open,
        );
        let h = held.get_mut(&5).unwrap();
        assert_eq!(peek(h, 5, 1, far, 50), at, "walks to the post first");
        // On it from here: the body reaches each spot the tick after it is
        // named.
        h.reached = Some(100);
        let (mut feet, mut spells) = (at, Vec::new());
        let (mut was, mut from) = (at, 100);
        for tick in 2..2400 {
            let now = tick * 50;
            let spot = peek(h, 5, 1, feet, now);
            if spot != was {
                spells.push((was, now - from));
                (was, from) = (spot, now);
            }
            feet = spot;
        }
        assert!(spells.len() >= 20, "{spells:?}");
        // The first spell on the post began before the test's clock.
        for (i, &(spot, ms)) in spells.iter().enumerate().skip(1) {
            let ((lo, hi), want) = if i % 2 == 0 {
                (PEEK_BACK_MS, at)
            } else {
                (PEEK_OUT_MS, step_out)
            };
            assert_eq!(spot, want, "spell {i}: {spells:?}");
            // One tick's walk onto the spot, then the hold.
            assert!((lo..hi + 100).contains(&ms), "spell {i}: {ms} ms");
        }
        let outs: std::collections::BTreeSet<i32> =
            spells.iter().skip(1).step_by(2).map(|s| s.1).collect();
        assert!(outs.len() > 3, "drawn, not fixed: {outs:?}");
    }

    /// Off a corner post the guard stands where it was dealt.
    #[test]
    fn only_a_corner_post_is_peeked_from() {
        let mut held = BTreeMap::new();
        let s = row();
        assign(
            &s.posts,
            Key::default(),
            &[(1, Vec3::ZERO)],
            &mut held,
            0,
            1,
            &open,
        );
        let h = held.get_mut(&1).unwrap();
        h.reached = Some(0);
        let at = h.post.at;
        for tick in 1..400 {
            assert_eq!(peek(h, 1, 1, at, tick * 50), at);
        }
    }

    /// A post hidden from its only way in by a wall whose end a level
    /// neighbour sees past watches that way in the cover deal, as a corner
    /// stepping out to that neighbour.
    #[test]
    fn an_inner_post_hidden_from_every_way_watches_one_round_its_corner() {
        let clear = walled(
            Vec3::new(90.0, -1000.0, 0.0),
            Vec3::new(110.0, 100.0, 200.0),
        );
        let side = Vec3::new(200.0, 300.0, 10.0);
        let g = graph_of(&[POST, side], &[(0, 1)]);
        let post = Post {
            at: POST,
            score: 1.0,
            crouch: true,
            look: Vec3::splat(1000.0),
            lane: NO_LANE,
            class: None,
        };
        let s = Survey {
            posts: vec![post],
            ways: vec![LOOK],
            approaches: vec![LOOK + Vec3::Z * EYE_STAND],
        };
        let a = Anchor::Ring {
            at: [1000.0, 1000.0, 0.0],
            inner: 0.0,
            outer: 2000.0,
        };
        let cover = cover_inner(&g, &clear, &a, &s);
        assert_eq!(cover[0].look, LOOK);
        assert_eq!(cover[0].class, Some(PostClass::Corner { step_out: side }));
        assert!(!cover[0].crouch);
    }

    /// A pillar on the east corridor hides the outposts on its middle row
    /// from their lane point, and their neighbours a row up see past it:
    /// today's outposts leave them out, the cover deal takes them as
    /// corners.
    #[test]
    fn an_outpost_round_a_corner_joins_only_the_cover_deal() {
        let clear = walled(Vec3::new(700.0, -40.0, 0.0), Vec3::new(710.0, 8.0, 200.0));
        let (g, a) = (plus(), ring(400.0));
        let today = outer(&g, &clear, &a, &OUT_BAND).posts;
        let cover = cover_outer(&g, &clear, &a, &OUT_BAND);
        assert!(today.iter().all(|p| p.class.is_none()));
        let corners: Vec<&Post> = cover
            .iter()
            .filter(|p| matches!(p.class, Some(PostClass::Corner { .. })))
            .collect();
        assert!(!corners.is_empty(), "{cover:?}");
        for c in corners {
            assert!(today.iter().all(|t| t.at != c.at), "{c:?}");
        }
    }

    /// `closes_way` as it was before its walk round stopped at the last
    /// end met.
    fn closes_way_uncut(g: &NavGraph, p: Vec3) -> bool {
        use vcod_common::pmove::{HALF_WIDTH, HEIGHT_STAND};
        let half = 2.0 * HALF_WIDTH;
        let under = |n: u32| {
            let d = g.nodes[n as usize] - p;
            d.x.abs() < half && d.y.abs() < half && d.z.abs() < HEIGHT_STAND
        };
        let meets = |a: u32, b: u32| {
            let (a, b) = (g.nodes[a as usize], g.nodes[b as usize]);
            (a.z - p.z).abs().min((b.z - p.z).abs()) < HEIGHT_STAND
                && seg_meets_square(a.truncate(), b.truncate(), p.truncate(), half)
        };
        let near = g.nodes_in_box(p, half + 2.0 * g.spacing, HEIGHT_STAND + g.spacing);
        let (mut cut, mut ends) = (Vec::new(), Vec::new());
        for &a in &near {
            for b in g.next(a) {
                if under(a) || under(b) || meets(a, b) {
                    cut.push((a, b));
                    ends.extend([a, b].into_iter().filter(|&n| !under(n)));
                }
            }
        }
        ends.sort_unstable();
        ends.dedup();
        let Some(&first) = ends.first() else {
            return false;
        };
        let mut seen = std::collections::BTreeSet::from([first]);
        let mut ring = vec![first];
        for _ in 0..DETOUR_HOPS {
            let mut next = Vec::new();
            for &a in &ring {
                for b in g.next(a) {
                    if !under(b) && !cut.contains(&(a, b)) && seen.insert(b) {
                        next.push(b);
                    }
                }
            }
            ring = next;
        }
        !ends.iter().all(|e| seen.contains(e))
    }

    /// The outposts' candidate loop as it was before the cheap tests went
    /// first: `closes_way` on every candidate, then the trace, then
    /// `classify` on every candidate of the cover deal.
    fn outposts_uncut(
        g: &NavGraph,
        clear: &dyn Fn(Vec3, Vec3) -> bool,
        lanes: &Lanes,
        cover: bool,
    ) -> Vec<Post> {
        let (mut kept, mut posts) = (Vec::<Vec3>::new(), Vec::new());
        for (l, (path, near)) in lanes.paths.iter().zip(&lanes.candidates).enumerate() {
            let mut lane_posts: Vec<Post> = Vec::new();
            for &(off, c, n) in near {
                if lane_posts.len() >= OUT_PER_LANE {
                    break;
                }
                let p = g.nodes[n as usize];
                if kept.iter().any(|k| k.distance(p) < OUT_THIN) || closes_way_uncut(g, p) {
                    continue;
                }
                let want = c + WATCH_AHEAD;
                let Some(w) = path
                    .iter()
                    .filter(|(_, pc)| *pc >= c + WATCH_AHEAD * 0.5)
                    .min_by(|x, y| (x.1 - want).abs().total_cmp(&(y.1 - want).abs()))
                    .map(|x| x.0)
                else {
                    continue;
                };
                let sees = clear(p + Vec3::Z * EYE_STAND, w + Vec3::Z * CHEST_STAND);
                if !sees && !cover {
                    continue;
                }
                let class = cover.then(|| classify(g, clear, n, w));
                if !sees && !matches!(class, Some(PostClass::Corner { .. })) {
                    continue;
                }
                kept.push(p);
                let eye = w + Vec3::Z * EYE_STAND;
                let hid = !clear(eye, p + Vec3::Z * EYE_CROUCH)
                    && !clear(eye, p + Vec3::Z * CHEST_CROUCH);
                let beside = if off > 48.0 { OUT_BESIDE } else { 0.0 };
                let post = Post {
                    at: p,
                    score: if hid { OUT_HIDDEN } else { OUT_OPEN } + beside,
                    crouch: hid,
                    look: w,
                    lane: l as u8,
                    class: None,
                };
                lane_posts.push(match class {
                    Some(c) => covered(&post, w, c),
                    None => post,
                });
            }
            lane_posts.sort_by(|x, y| y.score.total_cmp(&x.score));
            posts.extend(lane_posts);
        }
        posts
    }

    /// The cut builds make the lists the uncut ones did. On a plus whose
    /// corridors hold a pillar (corners), a low wall (hull down) and a
    /// wall right across (blind), and a single-file corridor off it (a
    /// way a body closes): every node's `closes_way` is the uncut walk's,
    /// every `corner` verdict is `classify`'s, and both deals' outposts in
    /// both bands, read through one `Posts` (its memo and shared lanes),
    /// equal the uncut loop's.
    #[test]
    fn the_cut_builds_make_the_uncut_lists() {
        let walls = [
            (Vec3::new(700.0, -40.0, 0.0), Vec3::new(710.0, 8.0, 200.0)),
            (Vec3::new(-100.0, 650.0, 0.0), Vec3::new(100.0, 660.0, 35.0)),
            (
                Vec3::new(-910.0, -100.0, 0.0),
                Vec3::new(-900.0, 100.0, 200.0),
            ),
        ];
        let clear = |a, b| walls.iter().all(|&(lo, hi)| !meets(a, b, lo, hi));
        let g = Arc::new(grid(75, |i, j| {
            i.abs() <= 1 || j.abs() <= 1 || (j == -30 && (1..=40).contains(&i))
        }));
        for (n, &p) in g.nodes.iter().enumerate() {
            assert_eq!(
                closes_way(&g, p),
                closes_way_uncut(&g, p),
                "node {n} at {p}"
            );
        }
        let looks = [
            Vec3::new(1200.0, 0.0, 0.0),
            Vec3::new(0.0, 1100.0, 0.0),
            Vec3::new(-1300.0, 0.0, 0.0),
        ];
        let mut corners = 0;
        for n in 0..g.nodes.len() as u32 {
            for &look in &looks {
                let want = match classify(&g, &clear, n, look) {
                    c @ PostClass::Corner { .. } => Some(c),
                    _ => None,
                };
                corners += usize::from(want.is_some());
                assert_eq!(
                    corner(&g, &clear, n, look),
                    want,
                    "node {n} watching {look}"
                );
            }
        }
        assert!(corners > 0, "no corner to test");
        let a = ring(400.0);
        let mut p = Posts::default();
        for band in [OUT_BAND, CTF_NEAR_BAND] {
            let lanes = lanes_of(&g, &a, &band);
            let today = p.outer(1, &g, &clear, &a, &band);
            let cover = p.cover_outer(1, &g, &clear, &a, &band);
            assert_eq!(today.posts, outposts_uncut(&g, &clear, &lanes, false));
            assert_eq!(*cover, *outposts_uncut(&g, &clear, &lanes, true));
            assert!(
                cover
                    .iter()
                    .any(|c| matches!(c.class, Some(PostClass::Corner { .. })))
            );
        }
    }

    /// A tick makes one anchor's post lists: the first build takes it,
    /// another anchor's deal waits for the lists it lacks, never for those
    /// made, and a survey takes no tick.
    #[test]
    fn a_tick_builds_one_anchors_lists() {
        let g = Arc::new(plus());
        let clear = |_, _| true;
        let a = ring(400.0);
        let b = Anchor::Ring {
            at: [32.0, 0.0, 0.0],
            inner: 48.0,
            outer: 400.0,
        };
        let out = [List::Outer(&OUT_BAND)];
        let mut p = Posts::default();
        p.new_tick();
        let s = p.survey(1, &g, &clear, &a);
        p.survey(1, &g, &clear, &b);
        assert!(!p.waits(&b, &out), "a survey takes no tick");
        p.outer(1, &g, &clear, &a, &OUT_BAND);
        assert!(p.waits(&b, &out));
        assert!(!p.waits(&a, &[List::Outer(&OUT_BAND), List::CoverInner]));
        p.new_tick();
        p.outer(1, &g, &clear, &b, &OUT_BAND);
        assert!(!p.waits(&a, &out), "made");
        assert!(p.waits(&a, &[List::CoverInner]));
        assert!(p.waits(&a, &[List::CoverOuter(&OUT_BAND)]));
        p.new_tick();
        p.cover_inner(1, &g, &clear, &a, &s);
        p.cover_outer(1, &g, &clear, &a, &OUT_BAND);
        p.outer(1, &g, &clear, &ring(200.0), &OUT_BAND);
        assert!(!p.waits(&a, &[List::CoverInner, List::CoverOuter(&OUT_BAND)]));
    }

    /// A cover deal's outposts made already are read back without their
    /// lanes, though the memo let them go.
    #[test]
    fn kept_cover_outposts_need_no_lanes() {
        let g = Arc::new(plus());
        let (a, clear) = (ring(400.0), |_, _| true);
        let mut p = Posts::default();
        p.outer(1, &g, &clear, &a, &OUT_BAND);
        let first = p.cover_outer(1, &g, &clear, &a, &OUT_BAND);
        assert_eq!(p.memo.lanes.len(), 1);
        p.memo = Memo::default();
        let again = p.cover_outer(1, &g, &clear, &a, &OUT_BAND);
        assert!(Arc::ptr_eq(&first, &again));
        assert!(p.memo.lanes.is_empty(), "lanes made again");
    }

    /// The cover deal's posts are made only once a side asks, then kept.
    #[test]
    fn cover_posts_wait_for_a_side_that_asks() {
        let g = Arc::new(plus());
        let a = ring(400.0);
        let mut p = Posts::default();
        let s = p.survey(1, &g, &|_, _| true, &a);
        p.outer(1, &g, &|_, _| true, &a, &OUT_BAND);
        assert!(p.covers.is_empty(), "today's deal makes none");
        let first = p.cover_inner(1, &g, &|_, _| true, &a, &s);
        let out = p.cover_outer(1, &g, &|_, _| true, &a, &OUT_BAND);
        assert_eq!(p.covers.len(), 2);
        assert!(Arc::ptr_eq(
            &first,
            &p.cover_inner(1, &g, &|_, _| true, &a, &s)
        ));
        assert!(!Arc::ptr_eq(&first, &out));
    }

    /// A trace kept on one tick is not read on the next: a wall that moved
    /// in between (a mover, a world copy, a vehicle) is traced afresh.
    #[test]
    fn a_new_tick_traces_again() {
        let g = Arc::new(plus());
        let a = ring(400.0);
        let wall = walled(Vec3::new(700.0, -100.0, 0.0), Vec3::new(710.0, 100.0, 50.0));
        let fresh = cover_outer(&g, &wall, &a, &OUT_BAND);
        let mut p = Posts::default();
        p.outer(1, &g, &|_, _| true, &a, &OUT_BAND);
        p.new_tick();
        assert_eq!(*p.cover_outer(1, &g, &wall, &a, &OUT_BAND), *fresh);
    }

    /// The pre-aim spots are the chests of the best hull-down and corner
    /// posts, crouched on hull down, at most [`PREAIM_POSTS`] in the deal's
    /// order; open and blind posts and today's unclassed ones give none.
    #[test]
    fn preaim_spots_are_hull_down_and_corner_posts() {
        let post = |x: f32, class: Option<PostClass>| Post {
            at: Vec3::new(x, 0.0, 0.0),
            score: 1.0,
            crouch: class == Some(PostClass::HullDown),
            look: Vec3::ZERO,
            lane: NO_LANE,
            class,
        };
        let corner = Some(PostClass::Corner {
            step_out: Vec3::new(0.0, 40.0, 0.0),
        });
        let inner = [
            post(0.0, Some(PostClass::HullDown)),
            post(1.0, Some(PostClass::Open)),
            post(2.0, corner),
            post(3.0, Some(PostClass::Blind)),
            post(4.0, None),
        ];
        assert_eq!(
            preaim_spots(&inner),
            [Vec3::new(0.0, 0.0, CHEST_CROUCH), Vec3::new(2.0, 0.0, 40.0)]
        );
        let many: Vec<Post> = (0..12)
            .map(|i| post(i as f32, Some(PostClass::HullDown)))
            .collect();
        let spots = preaim_spots(&many);
        assert_eq!(spots.len(), PREAIM_POSTS);
        assert_eq!(spots[7].x, 7.0, "the deal's order");
        assert!(preaim_spots(&[post(0.0, None)]).is_empty());
    }

    /// A post at (`x`, `y`) on `lane`, watching 400 further along x.
    fn laned(x: f32, y: f32, lane: u8, score: f32) -> Post {
        Post {
            at: Vec3::new(x, y, 0.0),
            score,
            crouch: false,
            look: Vec3::new(x + 400.0, y, 0.0),
            lane,
            class: None,
        }
    }

    /// Walks `slot`'s guard onto its post and past its hold; the post it is
    /// dealt next.
    fn next_post(
        posts: &[Post],
        rules: &Rules,
        held: &mut BTreeMap<usize, Held>,
        now: &mut i32,
    ) -> Post {
        let feet = held[&1].post.at;
        *now += 50;
        assign_by(
            posts,
            rules,
            Key::default(),
            &[(1, feet)],
            held,
            *now,
            1,
            &open,
        );
        *now += held[&1].hold;
        assign_by(
            posts,
            rules,
            Key::default(),
            &[(1, feet)],
            held,
            *now,
            1,
            &open,
        )[0]
        .1
    }

    /// Patrol holds: never under 3 s or over 20 s, the median about 4 s,
    /// and a tail past 7 s.
    #[test]
    fn patrol_holds_follow_a_long_tail() {
        let mut h: Vec<i32> = (0..1000).map(|t| patrol_hold(draw(3, 7, t))).collect();
        assert!(
            h.iter()
                .all(|x| (PATROL_HOLD_MIN_MS..=PATROL_HOLD_MAX_MS).contains(x))
        );
        h.sort();
        assert!((3800..=4400).contains(&h[500]), "median {}", h[500]);
        assert!(h[950] > 7000, "95th {}", h[950]);
        // Guards dealt their first posts together leave them apart.
        let posts = [laned(0.0, 0.0, NO_LANE, 1.0)];
        let rules = Rules {
            patrol: true,
            ..INNER
        };
        let mut held = BTreeMap::new();
        let guards: Vec<(usize, Vec3)> = (1..=8).map(|s| (s, Vec3::ZERO)).collect();
        assign_by(
            &posts,
            &rules,
            Key::default(),
            &guards,
            &mut held,
            0,
            1,
            &open,
        );
        let mut first: Vec<i32> = held.values().map(|h| h.hold).collect();
        first.dedup();
        assert!(first.len() > 4, "{first:?}");
    }

    /// On patrol the next post keeps the lane, stands within reach of the
    /// last and is never the last, whatever scores better on another lane
    /// or out of reach; off, the guard takes the best post anywhere.
    #[test]
    fn patrol_keeps_the_lane() {
        let lane0 = [
            laned(0.0, 0.0, 0, 0.5),
            laned(200.0, 0.0, 0, 0.5),
            laned(400.0, 0.0, 0, 0.5),
        ];
        let mut all = lane0.to_vec();
        all.extend([
            laned(1100.0, 0.0, 0, 3.0),
            laned(0.0, 300.0, 1, 3.0),
            laned(300.0, 300.0, 1, 3.0),
        ]);
        for patrol in [true, false] {
            let rules = Rules { patrol, ..INNER };
            let mut held = BTreeMap::new();
            assign_by(
                &lane0,
                &rules,
                Key::default(),
                &[(1, Vec3::ZERO)],
                &mut held,
                0,
                1,
                &open,
            );
            let mut now = 0;
            for turn in 0..40 {
                let last = held[&1].post;
                let next = next_post(&all, &rules, &mut held, &mut now);
                if !patrol {
                    assert_eq!(next.score, 3.0, "off: the best post anywhere");
                    break;
                }
                assert_eq!(next.lane, 0, "turn {turn}");
                assert!(next.at.distance(last.at) <= PATROL_REACH, "turn {turn}");
                assert_ne!(next.at, last.at, "turn {turn}");
                assert!(held[&1].hop, "walked on from a post reached");
            }
        }
    }

    /// A guard listening to a heard step (`Held::waits`) keeps its post
    /// past its hold, on a lane and on the circuit, and hops on once it
    /// stops listening.
    #[test]
    fn a_heard_step_holds_a_patrolling_guard() {
        let lane0 = [laned(0.0, 0.0, 0, 0.5), laned(200.0, 0.0, 0, 0.5)];
        let rules = Rules {
            patrol: true,
            ..INNER
        };
        let mut held = BTreeMap::new();
        let deal = |held: &mut BTreeMap<usize, Held>, now| {
            assign_by(
                &lane0,
                &rules,
                Key::default(),
                &[(1, Vec3::ZERO)],
                held,
                now,
                1,
                &open,
            )[0]
            .1
        };
        let first = deal(&mut held, 0);
        let hold = held[&1].hold;
        held.get_mut(&1).unwrap().waits = true;
        for now in [hold, 3 * hold, 10 * hold] {
            assert_eq!(deal(&mut held, now).at, first.at, "listening at {now}");
            assert_eq!(held[&1].turn, 0);
        }
        held.get_mut(&1).unwrap().waits = false;
        assert_ne!(deal(&mut held, 10 * hold).at, first.at, "the hop");
        let circuit = [laned(0.0, 0.0, 0, 1.0), laned(300.0, 0.0, 0, 1.0)];
        let key = circuit_key(Key::default());
        let mut held = BTreeMap::new();
        let ring = |held: &mut BTreeMap<usize, Held>, now| {
            deal_circuit(&circuit, key, &[(1, Vec3::ZERO)], held, now, 1, &open)[0].1
        };
        let first = ring(&mut held, 0);
        held.get_mut(&1).unwrap().waits = true;
        assert_eq!(ring(&mut held, 60_000).at, first.at, "the circuit waits");
        held.get_mut(&1).unwrap().waits = false;
        assert_ne!(ring(&mut held, 60_000).at, first.at);
    }

    /// A lane with one post: its patrolling guard holds it hold after
    /// hold, and a circuit of one post is held the same way.
    #[test]
    fn a_lane_with_one_post_holds_it() {
        let lone = [laned(0.0, 0.0, 0, 1.0)];
        let posts = [
            lone[0],
            laned(0.0, 400.0, 1, 3.0),
            laned(200.0, 400.0, 1, 3.0),
        ];
        let rules = Rules {
            patrol: true,
            ..OUTER
        };
        let mut held = BTreeMap::new();
        assign_by(
            &lone,
            &rules,
            Key::default(),
            &[(1, Vec3::ZERO)],
            &mut held,
            0,
            1,
            &open,
        );
        let mut now = 0;
        for turn in 0..5 {
            let next = next_post(&posts, &rules, &mut held, &mut now);
            assert_eq!(next.at, lone[0].at, "turn {turn}");
            let h = held[&1];
            assert_eq!((h.turn, h.reached, h.hop), (turn + 1, Some(now), false));
            assert!(h.hold >= PATROL_HOLD_MIN_MS);
        }
        let key = circuit_key(Key::default());
        let mut held = BTreeMap::new();
        for t in [0, 50, 10_000] {
            let d = deal_circuit(&lone, key, &[(1, Vec3::ZERO)], &mut held, t, 1, &open);
            assert_eq!(d, [(1, lone[0])]);
        }
        assert_eq!(held[&1].turn, 1);
        assert!(deal_circuit(&[], key, &[(1, Vec3::ZERO)], &mut held, 0, 1, &open).is_empty());
    }

    /// A survey whose ways in lie 600 off the origin at `degs`.
    fn ways_at(degs: &[f32]) -> Survey {
        let ways: Vec<Vec3> = (degs.iter())
            .map(|d| Vec3::new(d.to_radians().cos(), d.to_radians().sin(), 0.0) * 600.0)
            .collect();
        let approaches = ways.iter().map(|w| *w + Vec3::Z * EYE_STAND).collect();
        Survey {
            posts: Vec::new(),
            ways,
            approaches,
        }
    }

    /// A post round the objective watches the way in its standing eye
    /// sees nearest the bearing to where the enemy comes from, not the
    /// nearest one; one hidden from it is passed over, and with none seen
    /// there is none.
    #[test]
    fn a_post_watches_the_seen_way_in_nearest_the_enemy() {
        let s = ways_at(&[0.0, 90.0, 180.0, 270.0]);
        let (post, from) = (Vec3::new(-100.0, 0.0, 0.0), Vec3::new(2000.0, 300.0, 0.0));
        let all = |_: Vec3, _: Vec3| true;
        assert_eq!(approach(&s, &all, post, from, 1), Some(s.ways[0]));
        // Walled off the east way: the north one is nearer the bearing.
        let wall = walled(
            Vec3::new(300.0, -50.0, -10.0),
            Vec3::new(320.0, 50.0, 200.0),
        );
        assert_eq!(approach(&s, &wall, post, from, 1), Some(s.ways[1]));
        assert_eq!(approach(&s, &|_, _| false, post, from, 1), None);
    }

    /// One draw in [`APPROACH_SWAP`] takes the second nearest way in, only
    /// where it lies within [`APPROACH_TIE_DEG`] of the first.
    #[test]
    fn the_draw_varies_the_way_in_between_two_close_ones() {
        let all = |_: Vec3, _: Vec3| true;
        let from = Vec3::new(2000.0, 175.0, 0.0);
        let close = ways_at(&[0.0, 20.0, 180.0]);
        assert_eq!(
            approach(&close, &all, Vec3::ZERO, from, 1),
            Some(close.ways[0])
        );
        assert_eq!(
            approach(&close, &all, Vec3::ZERO, from, 0),
            Some(close.ways[1])
        );
        let apart = ways_at(&[0.0, 90.0, 180.0]);
        assert_eq!(
            approach(&apart, &all, Vec3::ZERO, from, 0),
            Some(apart.ways[0])
        );
    }

    /// An outpost of `lane` at (`x`, `y`) round the origin, watching its
    /// lane 400 further out.
    fn out_at(x: f32, y: f32, lane: u8, score: f32) -> Post {
        let at = Vec3::new(x, y, 0.0);
        Post {
            at,
            score,
            crouch: false,
            look: at + at.normalize() * 400.0,
            lane,
            class: None,
        }
    }

    /// Lanes east (0), north (1) and west (2) of the origin, two posts
    /// each, in that order.
    fn three_lanes() -> Vec<Post> {
        vec![
            out_at(600.0, 0.0, 0, 1.0),
            out_at(900.0, 0.0, 0, 0.5),
            out_at(0.0, 600.0, 1, 1.0),
            out_at(0.0, 900.0, 1, 0.5),
            out_at(-600.0, 0.0, 2, 1.0),
            out_at(-900.0, 0.0, 2, 0.5),
        ]
    }

    fn lanes_of_list(posts: &[Post]) -> Vec<u8> {
        posts.iter().map(|p| p.lane).collect()
    }

    /// The lane looking toward the defenders' spawn comes first, then the
    /// rest by how far off it they look; each lane keeps its own order.
    #[test]
    fn retake_order_puts_the_spawn_lane_first() {
        let posts = three_lanes();
        let spawn = Vec3::new(200.0, 3000.0, 0.0);
        let order = retake_order(&posts, Vec3::ZERO, &[spawn]);
        assert_eq!(lanes_of_list(&order), [1, 1, 0, 0, 2, 2]);
        assert_eq!((order[0], order[1]), (posts[2], posts[3]));
        assert_eq!(retake_order(&posts, Vec3::ZERO, &[]), posts, "no source");
    }

    /// With the other site west, the west lane follows the spawn's.
    #[test]
    fn the_other_sites_lane_comes_next() {
        let sources = [Vec3::new(0.0, 3000.0, 0.0), Vec3::new(-2500.0, 300.0, 0.0)];
        let order = retake_order(&three_lanes(), Vec3::ZERO, &sources);
        assert_eq!(lanes_of_list(&order), [1, 1, 2, 2, 0, 0]);
    }

    /// Under `Rules::ranked` a guard takes the earliest lane in the list
    /// no teammate holds, over a better post on a later lane; once every
    /// lane is held, the pick is today's.
    #[test]
    fn ranked_takes_the_first_unheld_retake_lane() {
        let posts = [
            out_at(0.0, 600.0, 1, 0.2),
            out_at(-600.0, 0.0, 2, 0.2),
            out_at(600.0, 0.0, 0, 1.4),
            out_at(1200.0, 0.0, 0, 1.0),
        ];
        let guards = [1, 2, 3, 4].map(|s| (s, Vec3::ZERO));
        let deal = |ranked: bool| {
            let rules = Rules {
                ranked: ranked.then_some(&[]),
                ..OUTER
            };
            let mut held = BTreeMap::new();
            let dealt = assign_by(
                &posts,
                &rules,
                Key::default(),
                &guards,
                &mut held,
                0,
                1,
                &open,
            );
            dealt.iter().map(|(_, p)| p.lane).collect::<Vec<_>>()
        };
        assert_eq!(deal(true), [1, 2, 0, 0]);
        assert_eq!(deal(false)[0], 0, "today's: the best post first");
    }

    /// Under `Rules::ranked` a later slot's hold counts as held: an earlier
    /// slot re-picking leaves its lane and its post, and the later one
    /// keeps it. A post held outside the deal (the bomb line's) counts too.
    #[test]
    fn ranked_counts_a_later_slots_hold() {
        let posts = [
            out_at(0.0, 600.0, 1, 0.2),
            out_at(-600.0, 0.0, 2, 0.2),
            out_at(600.0, 0.0, 0, 1.4),
        ];
        let hold = |post: Post, reached: i32| Held {
            key: Key::default(),
            post,
            since: 0,
            reached: Some(reached),
            hold: 10_000,
            turn: 0,
            spread: OUT_SPREAD,
            burnt: None,
            peek: Peek::default(),
            hop: false,
            glance: None,
            waits: false,
            approach: None,
        };
        let guards = [(1, posts[2].at), (2, posts[0].at)];
        let rules = Rules {
            ranked: Some(&[]),
            ..OUTER
        };
        let mut held = BTreeMap::from([(1, hold(posts[2], -20_000)), (2, hold(posts[0], 0))]);
        let dealt = assign_by(
            &posts,
            &rules,
            Key::default(),
            &guards,
            &mut held,
            5000,
            1,
            &open,
        );
        assert_eq!(dealt, [(1, posts[1]), (2, posts[0])]);
        // The bomb line's post on lane 1 holds it the same way.
        let line = [out_at(0.0, 700.0, 1, 0.0)];
        let rules = Rules {
            ranked: Some(&line),
            ..OUTER
        };
        let mut held = BTreeMap::from([(1, hold(posts[2], -20_000))]);
        let dealt = assign_by(
            &posts,
            &rules,
            Key::default(),
            &guards[..1],
            &mut held,
            5000,
            1,
            &open,
        );
        assert_eq!(dealt, [(1, posts[1])]);
    }

    /// A post round the objective never holds the bomb line, however good:
    /// only outposts do.
    #[test]
    fn bomb_line_reads_outposts_only() {
        let aim = Vec3::new(0.0, 0.0, 10.0);
        let inner = laned(500.0, 0.0, NO_LANE, 3.0);
        let outpost = out_at(0.0, 500.0, 1, 0.5);
        let found = bomb_line(&[inner, outpost], aim, &|_, _| true);
        assert_eq!(found, Some(outpost));
        assert_eq!(bomb_line(&[inner], aim, &|_, _| true), None);
    }

    /// The first outpost by score 200 to 600 from the bomb whose eye, the
    /// crouched one where it crouches, has a clear line to the aim point.
    #[test]
    fn bomb_line_needs_200_units_and_a_line() {
        let aim = Vec3::new(0.0, 0.0, 10.0);
        let near = out_at(0.0, 190.0, 1, 2.0);
        let far = out_at(0.0, 610.0, 1, 2.0);
        let low = out_at(500.0, 0.0, 0, 0.5);
        let high = out_at(-500.0, 0.0, 2, 1.0);
        let all = [near, far, low, high];
        assert_eq!(
            bomb_line(&all, aim, &|_, _| true),
            Some(high),
            "best score first"
        );
        assert_eq!(bomb_line(&all, aim, &|_, _| false), None, "no line");
        let crouched = Post {
            crouch: true,
            ..low
        };
        let eyes = std::cell::RefCell::new(Vec::new());
        let seen = |e: Vec3, b: Vec3| {
            assert_eq!(b, aim);
            eyes.borrow_mut().push(e);
            e.z < EYE_STAND
        };
        assert_eq!(bomb_line(&[high, crouched], aim, &seen), Some(crouched));
        assert_eq!(
            *eyes.borrow(),
            [
                high.at + Vec3::Z * EYE_STAND,
                crouched.at + Vec3::Z * EYE_CROUCH
            ]
        );
    }

    /// At most `BOMB_LINE_TRIES` traces: the 33rd post in score order is
    /// never tried.
    #[test]
    fn bomb_line_stops_at_32_traces() {
        let aim = Vec3::ZERO;
        let posts: Vec<Post> = (0..34)
            .map(|i| out_at(500.0, 10.0 * i as f32, 0, 40.0 - i as f32))
            .collect();
        let traces = std::cell::Cell::new(0);
        let only_33rd = |e: Vec3, _: Vec3| {
            traces.set(traces.get() + 1);
            e.y == 320.0
        };
        assert_eq!(bomb_line(&posts, aim, &only_33rd), None);
        assert_eq!(traces.get(), BOMB_LINE_TRIES);
    }
}
