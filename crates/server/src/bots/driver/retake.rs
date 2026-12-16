//! The S&D retake (`Bot::retake`). On the first tick a side's defenders
//! see the bomb down, [`retake_in`] fixes the round's retake: up to two
//! ways in off the survey of the bomb's guard ring, the retakers split over
//! them, a gather node behind each and the defuser. The retakers gather
//! while the fuse allows, go in staggered, and the defuser goes second.

use std::collections::BTreeMap;

use glam::Vec3;

use super::super::board::{Board, ContactKind};
use super::super::objective::{BAS_RUN_SPEED, RETAKE_NEAR, at_gather};
use super::super::posts::{Anchor, draw};
use super::super::{BombView, Bot, BotView, ObjRole, RetakeView};
use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
use crate::nav::NavGraph;
use crate::server::FRAME_MS;

/// Way 2 lies at least this far round the bomb from way 1, degrees.
const TWO_WAYS_DEG: f32 = 60.0;
/// A way with a `Seen`, `Heard` or `Hurt` contact on the defuser's board
/// read within this of it and under [`CONTACT_MS`] old costs
/// [`CONTACT_COST`] more, units.
const CONTACT_NEAR: f32 = 400.0;
const CONTACT_MS: i32 = 10_000;
const CONTACT_COST: f32 = 1000.0;
/// A gather node lies at least this many path units back from its way
/// node, and the search stops [`GATHER_BACK`] back.
const GATHER_MIN: f32 = 200.0;
const GATHER_BACK: f32 = 800.0;
/// The side goes at most this long after its first retaker arrived, ms.
const GATHER_MAX_MS: i32 = 3000;
/// The latest go leaves the defuse and this to spare, ms.
const GO_SPARE_MS: i32 = 500;
/// Ticks a retaker waits before it turns to its gather, least and most.
const TURN_TICKS: (u32, u32) = (4, 20);
/// Ticks a retaker's go trails the side's at most; way 2's trail way 1's by
/// [`WAY2_TICKS`] more.
const GO_TICKS: u32 = 15;
const WAY2_TICKS: u32 = 15;
/// The defuser goes this long past its own go at the latest, ms, drawn.
const DEFUSER_MS: (i32, i32) = (500, 1500);
/// Salts the turn, the go and the defuser's draws apart from the others.
const SALT: [u32; 3] = [0x7265_7401, 0x7265_7402, 0x7265_7403];

/// A side's retake of one bomb, fixed on the first tick its defenders saw
/// it down ([`fix`]).
#[derive(Clone, Debug)]
pub(crate) struct Retake {
    /// The round (`sv_serverid`) it was fixed in, and where the bomb lay
    /// then. A bomb that moves after keeps the retake: CoD4's planted
    /// model goes back to its home 50 ms on when it lands in a minefield
    /// or a `trigger_hurt`, its defuse trigger staying.
    round: i32,
    bomb: [f32; 3],
    /// The tick it was fixed, ms.
    at: i32,
    /// Way 1 and way 2's nodes, and per way its gather node; `None` goes
    /// at once. No way in leaves one way with no node.
    ways: Vec<Vec3>,
    gathers: Vec<Option<Vec3>>,
    retakers: Vec<Retaker>,
    defuser: Option<usize>,
    /// The defuser's own go to the bomb came.
    defusing: bool,
    /// The latest go, ms; `None` with the bomb's time or the defuse
    /// unknown.
    latest: Option<i32>,
    /// The latest go lay ahead at the plant: the retakers gather.
    gathering: bool,
    /// The first arrival at a gather, ms.
    first_in: Option<i32>,
    /// The side's go, ms, once it came.
    go: Option<i32>,
}

#[derive(Clone, Copy, Debug)]
struct Retaker {
    slot: usize,
    way: usize,
    /// Nearer the bomb than its way's gather node: plays as before, but as
    /// the defuser it holds at [`Self::hold`] until it goes.
    inside: bool,
    /// It turns to its gather from this, ms.
    turn: i32,
    /// Its go past the side's, ms.
    after: i32,
    /// Its feet at the plant: where it holds with no gather node, or as an
    /// inside defuser.
    hold: Vec3,
    arrived: bool,
    /// Came within [`RETAKE_NEAR`] of the bomb on its go: its part is over.
    near: bool,
}

impl Retake {
    /// What the tests read of it.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn probe(&self) -> super::super::RetakeProbe {
        let mut retakers: Vec<(usize, usize)> =
            self.retakers.iter().map(|r| (r.slot, r.way)).collect();
        retakers.sort_unstable();
        super::super::RetakeProbe {
            at: self.at,
            defuser: self.defuser,
            ways: self.ways.iter().map(|w| (*w).into()).collect(),
            gathers: self.gathers.iter().map(|g| g.map(Into::into)).collect(),
            retakers,
            inside: self
                .retakers
                .iter()
                .filter(|r| r.inside)
                .map(|r| r.slot)
                .collect(),
            first_in: self.first_in,
            go: self.go,
            defusing: self.defusing,
        }
    }

    /// `slot` is one of its retakers and the side's go came.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn went(&self, slot: usize) -> bool {
        self.go.is_some() && self.retakers.iter().any(|r| r.slot == slot)
    }

    /// `r` waits at its way's gather node for the side's go.
    fn gathers(&self, r: &Retaker) -> bool {
        self.gathering && !r.inside && self.gathers[r.way].is_some()
    }

    /// `r`'s go, ms: at once unless it gathers, else once the side's came.
    fn go_of(&self, r: &Retaker) -> Option<i32> {
        match self.gathers(r) {
            true => self.go.map(|g| g.wrapping_add(r.after)),
            false => Some(self.at),
        }
    }

    /// The `go` of `r`'s view at `now`.
    fn gone(&self, r: &Retaker, now: i32) -> bool {
        self.go_of(r).is_some_and(|g| now.wrapping_sub(g) >= 0)
    }
}

/// What [`retake_in`] reads of the tick.
pub(super) struct RetakeTick<'a> {
    pub now: i32,
    pub round: i32,
    pub teams: &'a [i32],
    /// `BotWorld::defuse_ms`.
    pub defuse_ms: Option<i32>,
}

/// What a fix reads of the map: the graph, the ways in its guard ring's
/// survey holds (`posts::Posts::survey`, shared with `deal_posts`) and the
/// shot trace's verdict.
pub(super) struct RetakeMap<'a> {
    pub g: Option<&'a NavGraph>,
    pub ways: &'a mut dyn FnMut(&Anchor) -> Vec<Vec3>,
    pub clear: &'a dyn Fn(Vec3, Vec3) -> bool,
}

/// Each side's retake over `views`: fixed on the first tick its defenders
/// see a bomb down with a bot of [`Bot::retake`] among them, stepped every
/// tick after, and cleared once no bomb shows, the round changes or no
/// such bot is left. While its defuser lives, it overwrites
/// [`super::super::SdView::lead`] on the side's views. `escort` is a slot
/// answering a "Follow me", no retaker.
pub(super) fn retake_in(
    kept: &mut [Option<Retake>; 2],
    t: &RetakeTick,
    bots: &BTreeMap<usize, Bot>,
    escort: &dyn Fn(usize) -> bool,
    boards: &[Board; 2],
    map: &mut RetakeMap,
    views: &mut [(usize, BotView)],
) {
    for (i, team) in [TEAM_AXIS, TEAM_ALLIES].into_iter().enumerate() {
        let ours = |s: usize| t.teams.get(s) == Some(&team);
        let defends = |v: &BotView| v.sd.as_ref().is_some_and(|sd| sd.role == ObjRole::Defend);
        let bomb = (views.iter())
            .filter(|(s, v)| ours(*s) && defends(v))
            .find_map(|(_, v)| {
                let sd = v.sd.as_ref()?;
                Some((sd.bomb?, sd.bomb_left_ms))
            });
        let on = bots.iter().any(|(s, b)| ours(*s) && b.retake);
        let Some((bomb, left)) = bomb.filter(|_| on) else {
            kept[i] = None;
            continue;
        };
        if (kept[i].as_ref()).is_some_and(|k| k.round != t.round) {
            kept[i] = None;
        }
        // A living defender with the arm on, no escort.
        let retaker = |s: usize, v: &BotView| {
            ours(s)
                && defends(v)
                && v.playing
                && !v.dead
                && !escort(s)
                && bots.get(&s).is_some_and(|b| b.retake)
        };
        let k = kept[i].get_or_insert_with(|| {
            let living: Vec<(usize, Vec3)> = (views.iter())
                .filter(|(s, v)| retaker(*s, v))
                .map(|(s, v)| (*s, Vec3::from(v.origin)))
                .collect();
            let times = (left, t.defuse_ms);
            fix(t, bomb, times, &living, &boards[i], map)
        });
        let feet = |s: usize| {
            (views.iter())
                .find(|(x, v)| *x == s && retaker(s, v))
                .map(|(_, v)| Vec3::from(v.origin))
        };
        step(k, t.now, &feet);
        let parts: Vec<(usize, RetakeView)> = (k.retakers.iter())
            .filter(|r| !r.inside || k.defuser == Some(r.slot))
            .filter(|r| !r.near && t.now.wrapping_sub(r.turn) >= 0)
            .filter(|r| feet(r.slot).is_some())
            .map(|r| {
                let node = k.gathers[r.way].filter(|_| !r.inside);
                let part = RetakeView {
                    gather: node.unwrap_or(r.hold).into(),
                    go: k.gone(r, t.now),
                    defuser: k.defuser == Some(r.slot) && k.defusing,
                    frag: None,
                };
                (r.slot, part)
            })
            .collect();
        for (s, v) in views.iter_mut().filter(|(s, _)| ours(*s)) {
            let Some(sd) = v.sd.as_mut() else { continue };
            // The side's lead is the defuser while one lives; then the
            // game's stands.
            if let Some(d) = k.defuser {
                sd.lead = *s == d;
            }
            if let Some((_, part)) = parts.iter().find(|p| p.0 == *s) {
                sd.retake = Some(*part);
            }
        }
    }
}

/// The side's retake of `bomb` fixed at `t.now`, over its `living`
/// retakers (slot, feet), with the bomb's `(time left, defuse)` ms. Without
/// a graph or a retaker it holds nobody, and the side plays as before.
fn fix(
    t: &RetakeTick,
    bomb: BombView,
    (left, defuse): (Option<i32>, Option<i32>),
    living: &[(usize, Vec3)],
    board: &Board,
    map: &mut RetakeMap,
) -> Retake {
    let mut k = Retake {
        round: t.round,
        bomb: bomb.origin,
        at: t.now,
        ways: Vec::new(),
        gathers: Vec::new(),
        retakers: Vec::new(),
        defuser: None,
        defusing: false,
        latest: None,
        gathering: false,
        first_in: None,
        go: None,
    };
    let (Some(g), false) = (map.g, living.is_empty()) else {
        return k;
    };
    let at = Vec3::from(bomb.origin);
    let near = |p: Vec3| p.distance_squared(at);
    let (defuser, feet) = *(living.iter())
        .min_by(|a, b| near(a.1).total_cmp(&near(b.1)).then(a.0.cmp(&b.0)))
        .expect("a retaker");
    let fresh: Vec<Vec3> = (board.read(defuser, feet.into(), t.now))
        .filter(|c| {
            matches!(
                c.kind,
                ContactKind::Seen | ContactKind::Heard | ContactKind::Hurt
            ) && t.now.wrapping_sub(c.ms) < CONTACT_MS
        })
        .map(|c| Vec3::from(c.at))
        .collect();
    let all = (map.ways)(&Bot::bomb_guard(bomb.origin));
    let feet_all: Vec<Vec3> = living.iter().map(|x| x.1).collect();
    let ways = pick_ways(&all, at, &feet_all, &fresh);
    let way_of = split(&ways, &feet_all);
    k.gathers = (0..ways.len().max(1))
        .map(|w| {
            let node = *ways.get(w)?;
            let mine: Vec<Vec3> = (feet_all.iter().zip(&way_of))
                .filter(|(_, x)| **x == w)
                .map(|(f, _)| *f)
                .collect();
            let mean = mine.iter().sum::<Vec3>() / mine.len().max(1) as f32;
            gather_node(g, map.clear, mean, node, bomb.aim.into())
        })
        .collect();
    k.ways = ways;
    let round = t.round as u32;
    let spread = |slot: usize, salt: u32, (lo, hi): (u32, u32)| {
        let d = draw(slot, round, salt ^ t.now as u32);
        (lo + (d % u64::from(hi - lo + 1)) as u32) as i32 * FRAME_MS
    };
    k.retakers = (living.iter().zip(&way_of))
        .map(|(&(slot, f), &way)| Retaker {
            slot,
            way,
            inside: k.gathers[way].is_some_and(|n| near(f) < near(n)),
            turn: t.now.wrapping_add(spread(slot, SALT[0], TURN_TICKS)),
            after: spread(slot, SALT[1], (0, GO_TICKS))
                + (way as i32) * WAY2_TICKS as i32 * FRAME_MS,
            hold: f,
            arrived: false,
            near: false,
        })
        .collect();
    k.defuser = Some(defuser);
    let d = k
        .retakers
        .iter()
        .find(|r| r.slot == defuser)
        .expect("the defuser");
    let from = match d.inside {
        true => feet,
        false => k.gathers[d.way].unwrap_or(feet),
    };
    let walk_ms = (path_len(g, from, at) / BAS_RUN_SPEED * 1000.0) as i32;
    k.latest = match (left, defuse) {
        (Some(l), Some(d)) => Some(t.now.wrapping_add(l - d - GO_SPARE_MS - walk_ms)),
        _ => None,
    };
    k.gathering = k.latest.is_some_and(|l| l.wrapping_sub(t.now) > 0);
    // A retaker that does not gather turns at once.
    let at_once: Vec<bool> = k.retakers.iter().map(|r| !k.gathers(r)).collect();
    for (r, once) in k.retakers.iter_mut().zip(at_once) {
        if once {
            r.turn = t.now;
        }
    }
    k
}

/// One tick of `k` at `now`, `feet` a living retaker's (`None` once dead,
/// gone or escorting): a dead defuser's part goes to the living retaker
/// nearest the bomb, arrivals at the gathers count, the side's go comes,
/// and the defuser's own go.
fn step(k: &mut Retake, now: i32, feet: &dyn Fn(usize) -> Option<Vec3>) {
    let bomb = Vec3::from(k.bomb);
    if k.defuser.is_some_and(|d| feet(d).is_none()) {
        k.defuser = (k.retakers.iter())
            .filter_map(|r| Some((r.slot, feet(r.slot)?.distance_squared(bomb))))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|x| x.0);
    }
    for i in 0..k.retakers.len() {
        let r = k.retakers[i];
        let Some(f) = feet(r.slot) else { continue };
        if k.gathers(&r) && !r.arrived && now.wrapping_sub(r.turn) >= 0 {
            let n = k.gathers[r.way].expect("a gather node");
            if at_gather(f.into(), n.into()) {
                k.retakers[i].arrived = true;
                k.first_in.get_or_insert(now);
            }
        }
    }
    if k.go.is_none() {
        let waiting =
            (k.retakers.iter()).any(|r| k.gathers(r) && !r.arrived && feet(r.slot).is_some());
        let capped = k
            .first_in
            .is_some_and(|f| now.wrapping_sub(f) >= GATHER_MAX_MS);
        let late = k.latest.is_some_and(|l| now.wrapping_sub(l) >= 0);
        if !k.gathering {
            k.go = Some(k.at);
        } else if !waiting || capped || late {
            k.go = Some(now);
        }
    }
    let close =
        |s: usize| feet(s).is_some_and(|f| f.distance_squared(bomb) < RETAKE_NEAR * RETAKE_NEAR);
    for i in 0..k.retakers.len() {
        let r = k.retakers[i];
        let mine = k.defuser == Some(r.slot);
        if !r.near && k.gone(&r, now) && close(r.slot) && (!mine || k.defusing) {
            k.retakers[i].near = true;
        }
    }
    let Some(d) = k.defuser.filter(|_| !k.defusing) else {
        return;
    };
    let others = || k.retakers.iter().filter(|r| r.slot != d);
    let entrant = others().any(|r| (r.inside || k.gone(r, now)) && close(r.slot));
    // Nobody is left to go in first: the others all died, or it is alone.
    let alone = others().all(|r| feet(r.slot).is_none());
    let own = (k.retakers.iter().find(|r| r.slot == d)).and_then(|r| k.go_of(r));
    let drawn = own.is_some_and(|g| {
        let (lo, hi) = DEFUSER_MS;
        let x = draw(d, k.round as u32, SALT[2] ^ k.at as u32);
        now.wrapping_sub(g) >= lo + (x % (hi - lo + 1) as u64) as i32
    });
    let late = k.latest.is_some_and(|l| now.wrapping_sub(l) >= 0);
    k.defusing = entrant || alone || drawn || late;
}

/// Way 1 and way 2 of the bomb at `bomb` out of its `ways` in, for
/// retakers at `feet` with `fresh` board contacts: way 1 the cheapest by
/// the retakers' mean straight distance, [`CONTACT_COST`] more with a fresh
/// contact near it; way 2 the cheapest at least [`TWO_WAYS_DEG`] from it
/// round the bomb. A lone retaker takes way 1 alone.
fn pick_ways(ways: &[Vec3], bomb: Vec3, feet: &[Vec3], fresh: &[Vec3]) -> Vec<Vec3> {
    let cost = |w: Vec3| {
        let mean = feet.iter().map(|f| f.distance(w)).sum::<f32>() / feet.len().max(1) as f32;
        match fresh.iter().any(|c| c.distance(w) < CONTACT_NEAR) {
            true => mean + CONTACT_COST,
            false => mean,
        }
    };
    let cheapest = |keep: &dyn Fn(Vec3) -> bool| {
        (ways.iter().copied())
            .filter(|w| keep(*w))
            .map(|w| (cost(w), w))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|x| x.1)
    };
    let Some(first) = cheapest(&|_| true) else {
        return Vec::new();
    };
    let bearing = |w: Vec3| (w.y - bomb.y).atan2(w.x - bomb.x).to_degrees();
    let apart = |w: Vec3| {
        let d = (bearing(w) - bearing(first)).rem_euclid(360.0);
        d.min(360.0 - d) >= TWO_WAYS_DEG
    };
    let second = (feet.len() > 1).then(|| cheapest(&apart)).flatten();
    std::iter::once(first).chain(second).collect()
}

/// Each retaker's way by its feet: the nearer one. With two ways and two
/// or more retakers each keeps one: the retaker whose distances to the two
/// differ least moves to the empty one.
fn split(ways: &[Vec3], feet: &[Vec3]) -> Vec<usize> {
    if ways.len() < 2 {
        return vec![0; feet.len()];
    }
    let d = |f: Vec3| (f.distance(ways[0]), f.distance(ways[1]));
    let mut way: Vec<usize> = (feet.iter())
        .map(|f| usize::from(d(*f).1 < d(*f).0))
        .collect();
    for empty in [0, 1] {
        if feet.len() >= 2 && !way.contains(&empty) {
            let gap = |i: usize| (d(feet[i]).0 - d(feet[i]).1).abs();
            let i = (0..feet.len())
                .min_by(|a, b| gap(*a).total_cmp(&gap(*b)))
                .expect("a retaker");
            way[i] = empty;
        }
    }
    way
}

/// The gather node of a way at `way` for retakers about `from`: along the
/// graph's path from `from` to the way node, walked back from the way
/// node, the first node at least [`GATHER_MIN`] path units back with no
/// clear line from a standing eye over it to one over the way node, nor to
/// the bomb's `aim`. The search stops [`GATHER_BACK`] back.
fn gather_node(
    g: &NavGraph,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    from: Vec3,
    way: Vec3,
    aim: Vec3,
) -> Option<Vec3> {
    let eye = Vec3::Z * vcod_common::pmove::VIEW_STAND;
    let (a, b) = (g.nearest(from.into())?, g.nearest(way.into())?);
    let path = g.path(a, b)?;
    let node = |n: u32| g.nodes[n as usize];
    let way_eye = node(b) + eye;
    let mut back = 0.0;
    for w in path.windows(2).rev() {
        back += node(w[0]).distance(node(w[1]));
        if back > GATHER_BACK {
            return None;
        }
        let n = node(w[0]);
        if back >= GATHER_MIN && !clear(n + eye, way_eye) && !clear(n + eye, aim) {
            return Some(n);
        }
    }
    None
}

/// The graph's path length from `from` to `to`, straight with no path.
fn path_len(g: &NavGraph, from: Vec3, to: Vec3) -> f32 {
    let walked = || {
        let path = g.path(g.nearest(from.into())?, g.nearest(to.into())?)?;
        let node = |n: u32| g.nodes[n as usize];
        Some(
            path.windows(2)
                .map(|w| node(w[0]).distance(node(w[1])))
                .sum(),
        )
    };
    walked().unwrap_or_else(|| from.distance(to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::SdView;

    const BOMB: [f32; 3] = [0.0; 3];
    const AIM: [f32; 3] = [0.0, 0.0, 40.0];
    /// Ways in east and north of the bomb, and one 9.5 degrees off east.
    const WAY_A: Vec3 = Vec3::new(600.0, 0.0, 0.0);
    const WAY_B: Vec3 = Vec3::new(0.0, 600.0, 0.0);
    const WAY_C: Vec3 = Vec3::new(600.0, 100.0, 0.0);
    const PLANT: i32 = 10_000;

    /// Two streets from the bomb at the origin, east along x and north
    /// along y, a node every 50 units out to 2600.
    fn streets() -> NavGraph {
        let mut nodes = vec![Vec3::ZERO];
        let mut edges: Vec<Vec<u32>> = vec![Vec::new()];
        for dir in [Vec3::X, Vec3::Y] {
            let mut prev = 0u32;
            for k in 1..=52 {
                let i = nodes.len() as u32;
                nodes.push(dir * (50.0 * k as f32));
                edges.push(vec![prev]);
                edges[prev as usize].push(i);
                prev = i;
            }
        }
        NavGraph::from_parts(nodes, edges)
    }

    /// Axis defenders round a bomb at the origin on [`streets`], each with
    /// `Bot::retake` on, and what the deal keeps. A wall across each street
    /// `wall` out from the bomb stops every line over it.
    struct Scene {
        g: NavGraph,
        ways: Vec<Vec3>,
        wall: f32,
        /// Lines to the bomb's aim pass the wall.
        aim_open: bool,
        bots: BTreeMap<usize, Bot>,
        teams: Vec<i32>,
        views: Vec<(usize, BotView)>,
        escorts: Vec<usize>,
        boards: [Board; 2],
        kept: [Option<Retake>; 2],
        round: i32,
        left: Option<i32>,
        defuse: Option<i32>,
        bomb: bool,
        /// The bomb shows here instead of [`BOMB`].
        moved: Option<[f32; 3]>,
    }

    impl Scene {
        fn new(mates: &[(usize, [f32; 3])]) -> Scene {
            let mut s = Scene {
                g: streets(),
                ways: vec![WAY_A],
                wall: 1000.0,
                aim_open: false,
                bots: BTreeMap::new(),
                teams: vec![crate::game::script::TEAM_NONE; 16],
                views: Vec::new(),
                escorts: Vec::new(),
                boards: Default::default(),
                kept: [None, None],
                round: 3,
                left: Some(60_000),
                defuse: Some(10_000),
                bomb: true,
                moved: None,
            };
            for &(slot, at) in mates {
                s.mate(slot, at, true);
            }
            s
        }

        /// A playing axis defender bot in `slot` at `at`.
        fn mate(&mut self, slot: usize, at: [f32; 3], retake: bool) {
            let mut b = Bot::new("axis", true, slot as u64);
            b.retake = retake;
            self.bots.insert(slot, b);
            self.teams[slot] = TEAM_AXIS;
            let mut v = crate::bots::tests::view();
            v.origin = at;
            self.views.push((slot, v));
        }

        fn view(&mut self, slot: usize) -> &mut BotView {
            &mut self.views.iter_mut().find(|v| v.0 == slot).unwrap().1
        }

        fn walk(&mut self, slot: usize, at: [f32; 3]) {
            self.view(slot).origin = at;
        }

        fn kill(&mut self, slot: usize) {
            self.view(slot).dead = true;
        }

        /// One deal at `now`, over views as the game's deal leaves them:
        /// the bomb shown, no part, and the lead on the living bot nearest
        /// the bomb.
        fn tick(&mut self, now: i32) {
            let nearest = (self.views.iter())
                .filter(|(_, v)| !v.dead)
                .min_by(|a, b| {
                    let d = |v: &BotView| Vec3::from(v.origin).length_squared();
                    d(&a.1).total_cmp(&d(&b.1))
                })
                .map(|v| v.0);
            let bomb = self.bomb.then_some(BombView {
                origin: self.moved.unwrap_or(BOMB),
                aim: AIM,
            });
            for (s, v) in self.views.iter_mut() {
                v.sd = Some(SdView {
                    role: ObjRole::Defend,
                    sites: Vec::new(),
                    bomb,
                    bomb_left_ms: bomb.and(self.left),
                    rank: 0,
                    lead: Some(*s) == nearest,
                    cover: None,
                    key: None,
                    hot: None,
                    retake: None,
                });
            }
            let t = RetakeTick {
                now,
                round: self.round,
                teams: &self.teams,
                defuse_ms: self.defuse,
            };
            let (wall, aim_open, ways) = (self.wall, self.aim_open, self.ways.clone());
            let crosses = |a: f32, b: f32| (a - wall) * (b - wall) < 0.0;
            let clear = move |a: Vec3, b: Vec3| {
                let open = aim_open && (a == Vec3::from(AIM) || b == Vec3::from(AIM));
                open || !(crosses(a.x, b.x) || crosses(a.y, b.y))
            };
            let mut survey = |_: &Anchor| ways.clone();
            let mut map = RetakeMap {
                g: Some(&self.g),
                ways: &mut survey,
                clear: &clear,
            };
            let escorts = self.escorts.clone();
            let escort = |s: usize| escorts.contains(&s);
            retake_in(
                &mut self.kept,
                &t,
                &self.bots,
                &escort,
                &self.boards,
                &mut map,
                &mut self.views,
            );
        }

        /// Ticks from `from` to `to` (ms), both in.
        fn run(&mut self, from: i32, to: i32) {
            for now in (from..=to).step_by(FRAME_MS as usize) {
                self.tick(now);
            }
        }

        fn k(&self) -> &Retake {
            self.kept[0].as_ref().expect("the axis retake")
        }

        fn part(&self, slot: usize) -> Option<RetakeView> {
            let v = &self.views.iter().find(|v| v.0 == slot)?.1;
            v.sd.as_ref()?.retake
        }

        fn lead(&self, slot: usize) -> bool {
            let v = &self.views.iter().find(|v| v.0 == slot).unwrap().1;
            v.sd.as_ref().unwrap().lead
        }

        fn way_of(&self, slot: usize) -> usize {
            self.k()
                .retakers
                .iter()
                .find(|r| r.slot == slot)
                .unwrap()
                .way
        }
    }

    /// Two retakers east of the bomb at 2000 and 2400 on way A, one way.
    fn east() -> Scene {
        Scene::new(&[(1, [2000.0, 0.0, 0.0]), (2, [2400.0, 0.0, 0.0])])
    }

    /// The first tick both of `s`'s retakers are turned to their gather.
    fn turned(s: &Scene) -> i32 {
        s.k().retakers.iter().map(|r| r.turn).max().unwrap()
    }

    #[test]
    fn the_retake_takes_two_ways_60_degrees_apart() {
        let mut s = Scene::new(&[
            (1, [1500.0, 0.0, 0.0]),
            (2, [2000.0, 0.0, 0.0]),
            (3, [2200.0, 0.0, 0.0]),
        ]);
        s.ways = vec![WAY_C, WAY_B, WAY_A];
        s.tick(PLANT);
        assert_eq!(s.k().ways, [WAY_A, WAY_B], "C lies 9.5 degrees off A");
    }

    #[test]
    fn a_way_with_a_fresh_board_contact_costs_more() {
        let ways = |age: i32| {
            let mut s = Scene::new(&[(1, [1500.0, 0.0, 0.0]), (2, [2000.0, 0.0, 0.0])]);
            s.ways = vec![WAY_A, WAY_B];
            let ms = PLANT - age;
            s.boards[0].write(crate::bots::board::Contact {
                at: [700.0, 0.0, 0.0],
                kind: ContactKind::Heard,
                enemy: None,
                since: ms,
                ms,
            });
            s.tick(PLANT);
            s.k().ways.clone()
        };
        assert_eq!(ways(2_000), [WAY_B, WAY_A], "heard 2 s ago by way A");
        assert_eq!(ways(11_000), [WAY_A, WAY_B], "11 s old");
    }

    #[test]
    fn a_lone_retaker_or_a_single_way_goes_by_one_way() {
        let mut lone = Scene::new(&[(1, [2000.0, 0.0, 0.0])]);
        lone.ways = vec![WAY_A, WAY_B];
        lone.tick(PLANT);
        assert_eq!(lone.k().ways, [WAY_A]);
        assert!(lone.k().defusing, "nobody to go in first");
        let mut one = Scene::new(&[(1, [2000.0, 0.0, 0.0]), (2, [0.0, 2000.0, 0.0])]);
        one.ways = vec![WAY_A, WAY_C];
        one.tick(PLANT);
        assert_eq!(one.k().ways.len(), 1, "A and C lie 9.5 degrees apart");
        assert_eq!((one.way_of(1), one.way_of(2)), (0, 0));
        let mut none = east();
        none.ways = Vec::new();
        none.tick(PLANT);
        assert_eq!(none.k().gathers, [None], "no way in: one way, no gather");
        assert!(none.part(1).is_some_and(|p| p.go), "goes at once");
    }

    #[test]
    fn each_way_keeps_one_retaker() {
        let mut s = Scene::new(&[
            (1, [1500.0, 0.0, 0.0]),
            (2, [2200.0, 0.0, 0.0]),
            (3, [2000.0, 0.0, 0.0]),
        ]);
        s.ways = vec![WAY_A, WAY_B];
        s.tick(PLANT);
        // All three stand nearer A; the one at 2200 has the least between
        // its two distances.
        assert_eq!([s.way_of(1), s.way_of(2), s.way_of(3)], [0, 1, 0]);
    }

    #[test]
    fn an_escort_is_no_retaker() {
        let mut s = east();
        s.escorts = vec![2];
        s.run(PLANT, PLANT + 1500);
        assert!(s.k().retakers.iter().all(|r| r.slot != 2));
        assert_eq!(s.part(2), None);
        assert!(s.part(1).is_some());
    }

    #[test]
    fn a_retaker_already_in_does_not_gather() {
        let mut s = Scene::new(&[
            (1, [200.0, 0.0, 0.0]),
            (3, [400.0, 0.0, 0.0]),
            (2, [2000.0, 0.0, 0.0]),
            (4, [2600.0, 0.0, 0.0]),
        ]);
        s.run(PLANT, PLANT + 1500);
        assert_eq!(s.k().gathers, [Some(Vec3::new(1050.0, 0.0, 0.0))]);
        assert_eq!(s.part(3), None, "nearer the bomb than the gather");
        assert!(!s.lead(3), "playing as before, not the defuser");
        assert!(s.part(2).is_some_and(|p| !p.go));
    }

    #[test]
    fn an_inside_defuser_holds_at_its_feet_until_an_entrant() {
        let hold = |enter: bool| {
            let mut s = Scene::new(&[
                (1, [200.0, 0.0, 0.0]),
                (3, [600.0, 0.0, 0.0]),
                (2, [2000.0, 0.0, 0.0]),
            ]);
            s.tick(PLANT);
            let p = s.part(1).expect("the defuser holds at once");
            assert_eq!(p.gather, [200.0, 0.0, 0.0], "its feet at the plant");
            assert!(s.lead(1) && !p.defuser);
            s.tick(PLANT + 50);
            assert!(s.part(1).is_some_and(|p| !p.defuser), "no entrant yet");
            if enter {
                s.walk(3, [280.0, 0.0, 0.0]);
            }
            s.tick(PLANT + 100);
            s.part(1).is_some_and(|p| p.defuser)
        };
        assert!(hold(true), "the inside retaker came within 300");
        assert!(!hold(false), "under its drawn 500 ms");
    }

    #[test]
    fn the_gather_node_is_200_path_units_back_with_no_line_to_the_way_or_the_bomb() {
        let gather = |wall: f32, aim_open: bool| {
            let mut s = east();
            (s.wall, s.aim_open) = (wall, aim_open);
            s.tick(PLANT);
            s.k().gathers[0]
        };
        // Past a wall 400 out from the way: the first node behind it.
        assert_eq!(gather(1000.0, false), Some(Vec3::new(1050.0, 0.0, 0.0)));
        // Right behind the way, 150 back, is too near: 200 back.
        assert_eq!(gather(700.0, false), Some(Vec3::new(800.0, 0.0, 0.0)));
        // A line to the bomb rules a node out.
        assert_eq!(gather(1000.0, true), None);
    }

    #[test]
    fn no_gather_node_past_800_path_units_means_no_gather() {
        let mut s = east();
        s.wall = 1500.0;
        s.tick(PLANT);
        assert_eq!(s.k().gathers, [None]);
        for slot in [1, 2] {
            let p = s.part(slot).expect("dealt at once");
            assert!(p.go, "slot {slot} goes at once");
        }
    }

    #[test]
    fn the_overwrite_stops_with_no_living_retaker() {
        let mut s = east();
        s.mate(3, [100.0, 0.0, 0.0], false);
        s.tick(PLANT);
        assert!(s.lead(1) && !s.lead(3), "the defuser leads");
        s.kill(1);
        s.tick(PLANT + 50);
        assert!(s.lead(2) && !s.lead(3), "the next retaker");
        s.kill(2);
        s.tick(PLANT + 100);
        assert!(s.lead(3), "the game's lead stands");
    }

    #[test]
    fn the_gather_ends_when_all_arrive_or_after_3_s() {
        let gather = [1050.0, 0.0, 0.0];
        let mut s = east();
        s.tick(PLANT);
        let t = turned(&s);
        s.run(PLANT + 50, t);
        assert_eq!(s.k().go, None);
        s.walk(1, gather);
        s.tick(t + 50);
        assert_eq!(s.k().go, None, "one arrived");
        s.walk(2, [1040.0, 20.0, 0.0]);
        s.tick(t + 100);
        assert_eq!(s.k().go, Some(t + 100), "both arrived");
        let after = s.k().retakers.iter().map(|r| r.after).max().unwrap();
        s.run(t + 150, t + 100 + after);
        assert!(s.part(2).is_some_and(|p| p.go), "way 1's go");

        let mut s = east();
        s.tick(PLANT);
        let t = turned(&s);
        s.run(PLANT + 50, t);
        s.walk(1, gather);
        s.run(t + 50, t + 50 + GATHER_MAX_MS - 50);
        assert_eq!(s.k().go, None, "under 3 s");
        s.tick(t + 50 + GATHER_MAX_MS);
        assert_eq!(s.k().go, Some(t + 50 + GATHER_MAX_MS), "3 s past the first");
    }

    #[test]
    fn no_gather_without_the_time() {
        // The gather 1150 out walks 1150 units to the bomb: 6.05 s.
        let gathers = |left: i32| {
            let mut s = east();
            (s.wall, s.left) = (1100.0, Some(left));
            s.tick(PLANT);
            assert_eq!(s.k().gathers, [Some(Vec3::new(1150.0, 0.0, 0.0))]);
            (s.k().gathering, s.part(1).is_some_and(|p| p.go))
        };
        assert_eq!(gathers(14_000), (false, true), "14 s left, 6 s walk");
        assert_eq!(gathers(20_000), (true, false));
        let mut s = east();
        s.defuse = None;
        s.tick(PLANT);
        assert!(!s.k().gathering, "no defuse time known");
    }

    #[test]
    fn the_defuser_stays_the_same_bot_past_an_entrant() {
        let mut s = Scene::new(&[(1, [1500.0, 0.0, 0.0]), (2, [2400.0, 0.0, 0.0])]);
        s.left = None;
        s.tick(PLANT);
        assert!(s.lead(1));
        s.walk(2, [250.0, 0.0, 0.0]);
        s.run(PLANT + 50, PLANT + 500);
        assert!(s.lead(1) && !s.lead(2), "the game's nearest is 2");
        assert!(s.part(1).is_some_and(|p| p.defuser));
    }

    #[test]
    fn the_defuser_goes_second() {
        // With no time known nobody gathers: every go is the plant.
        let entrant = |reach: bool| {
            let mut s = Scene::new(&[(1, [1500.0, 0.0, 0.0]), (2, [2400.0, 0.0, 0.0])]);
            s.left = None;
            s.tick(PLANT);
            assert!(s.part(1).is_some_and(|p| p.go && !p.defuser));
            if reach {
                s.walk(2, [250.0, 0.0, 0.0]);
            }
            s.tick(PLANT + 50);
            s.part(1).is_some_and(|p| p.defuser)
        };
        assert!(entrant(true), "an entrant within 300");
        assert!(!entrant(false));
        // Alone at the bomb's side, by its drawn 500 to 1500 ms.
        let mut s = Scene::new(&[(1, [1500.0, 0.0, 0.0]), (2, [2400.0, 0.0, 0.0])]);
        s.left = None;
        s.run(PLANT, PLANT + 450);
        assert!(s.part(1).is_some_and(|p| !p.defuser));
        s.run(PLANT + 500, PLANT + 1500);
        assert!(s.part(1).is_some_and(|p| p.defuser), "by 1.5 s");
        // The latest go: 20 s left, a 6.05 s walk from the gather 1150
        // out, the defuse and 0.5 s leave 3.45 s; nobody walks there.
        let mut s = east();
        (s.wall, s.left) = (1100.0, Some(20_000));
        s.run(PLANT, PLANT + 3400);
        assert!(s.part(1).is_some_and(|p| !p.go && !p.defuser));
        s.tick(PLANT + 3450);
        assert_eq!(s.k().go, Some(PLANT + 3450), "the side goes");
        assert!(s.part(1).is_some_and(|p| p.defuser), "and the defuser");
    }

    #[test]
    fn a_dead_entrant_does_not_hold_the_defuser() {
        let mut s = Scene::new(&[(1, [1500.0, 0.0, 0.0]), (2, [2400.0, 0.0, 0.0])]);
        s.left = None;
        s.tick(PLANT);
        s.kill(2);
        s.tick(PLANT + 50);
        assert!(
            s.part(1).is_some_and(|p| p.defuser),
            "nobody left to go first"
        );
    }

    #[test]
    fn a_dead_defuser_hands_over_to_the_nearest() {
        let mut s = Scene::new(&[
            (1, [1500.0, 0.0, 0.0]),
            (2, [2400.0, 0.0, 0.0]),
            (3, [2000.0, 0.0, 0.0]),
        ]);
        s.tick(PLANT);
        assert_eq!(s.k().defuser, Some(1));
        s.kill(1);
        s.tick(PLANT + 50);
        assert_eq!(s.k().defuser, Some(3));
        assert!(s.lead(3) && !s.lead(2));
        // It keeps the part once 2 stands nearer.
        s.walk(2, [1200.0, 0.0, 0.0]);
        s.tick(PLANT + 100);
        assert!(s.lead(3) && !s.lead(2));
    }

    #[test]
    fn a_bomb_that_moves_keeps_the_retake() {
        let mut s = east();
        s.tick(PLANT);
        let (at, defuser) = (s.k().at, s.k().defuser);
        s.moved = Some([-3000.0, 0.0, 0.0]);
        s.tick(PLANT + 50);
        assert_eq!((s.k().at, s.k().defuser), (at, defuser));
        assert_eq!(s.k().bomb, BOMB, "where it lay at the plant");
    }

    #[test]
    fn the_retake_clears_on_defuse_blast_and_restart() {
        let mut s = east();
        s.tick(PLANT);
        assert!(s.kept[0].is_some());
        s.bomb = false;
        s.tick(PLANT + 50);
        assert!(s.kept[0].is_none(), "defused or blown up");
        assert_eq!(s.part(1), None);
        s.bomb = true;
        s.tick(PLANT + 100);
        s.round += 1;
        s.tick(PLANT + 150);
        assert_eq!((s.k().round, s.k().at), (4, PLANT + 150), "a new round");
        let mut d = super::super::BotDriver::default();
        d.retakes[0] = s.kept[0].take();
        d.new_level(true);
        assert!(d.retakes[0].is_none(), "a new level");
    }
}
