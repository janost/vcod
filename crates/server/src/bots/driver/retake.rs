//! The S&D retake (`Bot::retake`). On the first tick a side's defenders
//! see the bomb down, [`retake_in`] fixes the round's retake: up to two
//! ways in off the survey of the bomb's guard ring, the retakers split over
//! them, a gather node behind each off the attackers' path to the bomb and
//! out of sight of it and of the posts attackers hold round the bomb, and
//! the defuser. The retakers gather while the fuse allows, go in
//! staggered, and the defuser goes second. One retaker per way throws a
//! frag from its gather before its go. With fewer than [`MIN_ALIVE`]
//! defenders alive at the fix, the side plays as with the arm off.

use std::collections::BTreeMap;
use vcod_common::fguard;

use glam::Vec3;

#[cfg(any(test, feature = "testing"))]
use super::super::FragBlock;
use super::super::board::{Board, ContactKind};
use super::super::grenade::{GRENADE_MIN, GRENADE_RANGE, RetakeHand};
use super::super::objective::{BAS_RUN_SPEED, RETAKE_NEAR, at_gather};
use super::super::posts::{Anchor, draw};
use super::super::{BombView, Bot, BotView, ObjRole, RetakeView};
use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
use crate::nav::NavGraph;
use crate::server::FRAME_MS;

/// The side retakes with at least this many defenders alive at the fix,
/// any player: with fewer a gather has too few to go in with.
const MIN_ALIVE: usize = 3;
/// A gather node lies at least this far from the attackers' path, the
/// graph's from their spawns' mean to the bomb, units.
const PATH_CLEAR: f32 = 300.0;
/// The eyes a gather node hides from keep at least this far apart
/// ([`thin`]), units: nearer ones see much the same.
const SIGHT_THIN: f32 = 128.0;
/// An outpost sees this far either side of its lane's look, degrees.
const LANE_CONE_DEG: f32 = 60.0;
/// Way 2 lies at least this far round the bomb from way 1, degrees.
const TWO_WAYS_DEG: f32 = 60.0;
/// A way with a `Seen`, `Heard` or `Hurt` contact on the defuser's board
/// read within this of it and under [`CONTACT_MS`] old costs
/// [`CONTACT_COST`] more, units.
const CONTACT_NEAR: f32 = 400.0;
/// The longest life of those kinds (`ContactKind::life_ms`): in play the
/// board evicts first, so the filter only holds a board read unevicted.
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
/// A way's frag goes at a contact, else a fallen teammate's spot, this near
/// the bomb, units.
const FRAG_NEAR: f32 = 600.0;
/// A thrower's go waits for its frag to leave the hand this long past the
/// side's go at most, ms.
const FRAG_HOLD_MS: i32 = 1500;
/// No frag is dealt with the latest go nearer than this, ms: the cook and
/// the flight would run into it.
const FRAG_LEAD_MS: i32 = 4000;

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
    /// What brought the go: 1 no gather, 2 all arrived, 3 the cap after
    /// the first arrival, 4 the latest go; 0 before it or with no retaker.
    #[cfg(any(test, feature = "testing"))]
    go_by: u8,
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
    /// Its feet at the plant: where the defuser holds, inside or with no
    /// gather node. Any other with no gather node goes at once.
    hold: Vec3,
    arrived: bool,
    /// Came within [`RETAKE_NEAR`] of the bomb on its go: its part is over.
    near: bool,
    /// Its way's frag is its to throw from the gather.
    thrower: bool,
    /// A thrower away from its gather at the side's go: no frag, and it
    /// goes with its way.
    dropped: bool,
    /// A thrower's go stopped waiting on its frag at this, ms.
    freed: Option<i32>,
    /// A thrower was dealt its frag, its throw of it started, and the
    /// frag left the hand.
    dealt: bool,
    started: bool,
    threw: bool,
    /// The diagnosis of a thrower dealt a frag that never started its
    /// throw ([`diagnose`]).
    #[cfg(any(test, feature = "testing"))]
    why: Why,
}

/// How a dealt frag's window ended with no throw started, and what held
/// the thrower on each tick of it ([`FragBlock`], then no point).
#[cfg(any(test, feature = "testing"))]
#[derive(Clone, Copy, Debug, Default)]
struct Why {
    end: Option<FragEnd>,
    /// [`FragBlock::ALL`], then no point, then off the node after it had
    /// arrived at it.
    blocks: [u32; 11],
    /// The frag was dealt on the last tick.
    last: bool,
}

#[cfg(any(test, feature = "testing"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FragEnd {
    Died,
    Dropped,
    /// Its go came with the point in reach: the hold ran out.
    Go,
    /// Its go came with the point out of reach, or none.
    Far,
    Lead,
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

    /// What brought the side's go ([`Self::go_by`]), and the ms from the
    /// first arrival at a gather to it.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn go_by(&self) -> (u8, Option<i32>) {
        let wait = self.go.zip(self.first_in).map(|(g, f)| g.wrapping_sub(f));
        (self.go_by, wait)
    }

    /// `slot` is one of its retakers and the side's go came.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn went(&self, slot: usize) -> bool {
        self.go.is_some() && self.retakers.iter().any(|r| r.slot == slot)
    }

    /// Its throwers dealt a frag, those that started a throw of it, those
    /// that dropped it, and the frags let go.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn frags(&self) -> [u32; 4] {
        let count = |f: fn(&Retaker) -> bool| self.retakers.iter().filter(|r| f(r)).count() as u32;
        [
            count(|r| r.dealt),
            count(|r| r.started),
            count(|r| r.dropped),
            count(|r| r.threw),
        ]
    }

    /// Of its throwers dealt a frag that ended with no throw started: by
    /// how the window ended ([`FragEnd`]), then by what held each most
    /// ([`Why::blocks`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn frag_whys(&self) -> [u32; 16] {
        let mut out = [0; 16];
        for r in &self.retakers {
            let Some(end) = r.why.end else { continue };
            out[end as usize] += 1;
            let most = (r.why.blocks.iter().enumerate())
                .filter(|b| *b.1 > 0)
                .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(&a.0)));
            if let Some((i, _)) = most {
                out[5 + i] += 1;
            }
        }
        out
    }

    /// `r` waits at its way's gather node for the side's go.
    fn gathers(&self, r: &Retaker) -> bool {
        self.gathering && !r.inside && self.gathers[r.way].is_some()
    }

    /// `r` gathers with its way's frag to throw, so its go waits on it.
    fn holds(&self, r: &Retaker) -> bool {
        self.gathers(r) && r.thrower && !r.dropped
    }

    /// `r`'s go, ms: at once unless it gathers, else once the side's came,
    /// and for a thrower not before its frag freed it.
    fn go_of(&self, r: &Retaker) -> Option<i32> {
        if !self.gathers(r) {
            return Some(self.at);
        }
        let go = self.go?.wrapping_add(r.after);
        match self.holds(r) {
            true => r.freed.map(|f| if f.wrapping_sub(go) > 0 { f } else { go }),
            false => Some(go),
        }
    }

    /// The frag dealt to `r` at `now` with its side's `point`: a thrower
    /// whose go still waits on it and whose life started no throw of it,
    /// with the latest go [`FRAG_LEAD_MS`] or more away.
    fn frag_of(
        &self,
        r: &Retaker,
        now: i32,
        point: Option<Vec3>,
        hand: RetakeHand,
    ) -> Option<Vec3> {
        let lead = self
            .latest
            .is_some_and(|l| l.wrapping_sub(now) >= FRAG_LEAD_MS);
        let open = self.holds(r) && r.freed.is_none() && hand == RetakeHand::Ready;
        point.filter(|_| open && lead)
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
    /// The deaths `posts` keeps (`posts::Posts::fallen`): team, where, ms.
    pub fallen: &'a [(i32, [f32; 3], i32)],
    /// The clients alive on each side (axis, allies), humans too.
    pub alive: [usize; 2],
}

/// What a fix reads of the map: the graph, the bomb's guard ring
/// ([`RetakeRing`]) and the shot trace's verdict.
pub(super) struct RetakeMap<'a> {
    pub g: Option<&'a NavGraph>,
    pub ring: &'a mut dyn FnMut(&Anchor) -> RetakeRing,
    pub clear: &'a dyn Fn(Vec3, Vec3) -> bool,
}

/// A guard ring as a fix reads it, off the lists `deal_posts` shares
/// (`posts::Posts::survey`, `posts::Posts::outer`), where attackers
/// guarding a planted bomb stand: its ways in, a standing eye over each
/// post round it, and over each outpost on its ways in with the point
/// down its lane it watches.
#[derive(Default)]
pub(super) struct RetakeRing {
    pub ways: Vec<Vec3>,
    pub posts: Vec<Vec3>,
    pub lanes: Vec<(Vec3, Vec3)>,
}

/// Each side's retake over `views`: fixed on the first tick its defenders
/// see a bomb down with a bot of [`Bot::retake`] among them, stepped every
/// tick after, and cleared once no bomb shows, the round changes or no
/// such bot is left. Fixed with under [`MIN_ALIVE`] of the side alive, it
/// holds nobody for the round. While its defuser lives, it overwrites
/// [`super::super::SdView::lead`] on the side's views. `escort` is a slot
/// answering a "Follow me", no retaker. A thrower's frag ([`frag_point`])
/// is dealt as [`RetakeView::frag`].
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
            // Its own side's count only: who of the team lives is perceived.
            if t.alive[i] < MIN_ALIVE {
                return Retake::none(t, bomb);
            }
            let living: Vec<(usize, Vec3)> = (views.iter())
                .filter(|(s, v)| retaker(*s, v))
                .map(|(s, v)| (*s, Vec3::from(v.origin)))
                .collect();
            let armed: Vec<usize> = (views.iter())
                .filter(|(s, v)| v.grenade.is_some() && retaker(*s, v))
                .map(|(s, _)| *s)
                .collect();
            // The attackers' spawns, as the side's defenders read them.
            let from = (views.iter())
                .filter(|(s, v)| ours(*s) && defends(v))
                .find_map(|(_, v)| v.enemy_from);
            let times = (left, t.defuse_ms);
            fix(t, bomb, from, times, (&living, &armed), &boards[i], map)
        });
        let feet = |s: usize| {
            (views.iter())
                .find(|(x, v)| *x == s && retaker(s, v))
                .map(|(_, v)| Vec3::from(v.origin))
        };
        let hand = |s: usize| bots.get(&s).map_or(RetakeHand::Ready, Bot::retake_hand);
        step(k, t.now, &feet);
        let point = frag_point(k, t, team, &boards[i], &feet, &hand);
        step_frags(k, t.now, point, &feet, &hand);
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
                    frag: k.frag_of(r, t.now, point, hand(r.slot)).map(Into::into),
                };
                (r.slot, part)
            })
            .collect();
        for (s, part) in &parts {
            if let Some(r) = k.retakers.iter_mut().find(|r| r.slot == *s) {
                r.dealt |= part.frag.is_some();
            }
        }
        #[cfg(any(test, feature = "testing"))]
        {
            let block = |s: usize| bots.get(&s).map_or(FragBlock::Other, Bot::retake_block);
            let dealt = |s: usize| parts.iter().any(|p| p.0 == s && p.1.frag.is_some());
            diagnose(k, t.now, point, &feet, &block, &dealt);
        }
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

impl Retake {
    /// A retake of `bomb` fixed at `t.now` that holds nobody: the side
    /// plays as before.
    fn none(t: &RetakeTick, bomb: BombView) -> Retake {
        Retake {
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
            #[cfg(any(test, feature = "testing"))]
            go_by: 0,
        }
    }
}

/// The side's retake of `bomb` fixed at `t.now`, over its `living`
/// retakers (slot, feet), with the bomb's `(time left, defuse)` ms and the
/// attackers' spawns' mean `from`. Each way's thrower is its gathering
/// retaker nearest its gather node by path, the defuser aside, that is
/// `armed` with a frag. A gather node is hidden: no clear line to it from
/// a standing eye over the attackers' path or over the ring's posts, nor
/// from one over an outpost within [`LANE_CONE_DEG`] of its lane's look
/// ([`RetakeRing`]). That is a shot trace an eye ([`thin`]) per node the
/// search tries, once a fix. Without a graph or a retaker it holds nobody,
/// and the side plays as before.
fn fix(
    t: &RetakeTick,
    bomb: BombView,
    from: Option<[f32; 3]>,
    (left, defuse): (Option<i32>, Option<i32>),
    (living, armed): (&[(usize, Vec3)], &[usize]),
    board: &Board,
    map: &mut RetakeMap,
) -> Retake {
    let mut k = Retake::none(t, bomb);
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
    let ring = (map.ring)(&Bot::bomb_guard(bomb.origin));
    let feet_all: Vec<Vec3> = living.iter().map(|x| x.1).collect();
    let ways = pick_ways(&ring.ways, at, &feet_all, &fresh);
    let way_of = split(&ways, &feet_all);
    let attack = from.map_or_else(Vec::new, |f| graph_path(g, f.into(), at));
    let eye = Vec3::Z * vcod_common::pmove::VIEW_STAND;
    // Eyes that see all round first: thinning keeps them over a lane's.
    let all_round = (attack.iter().map(|p| *p + eye)).chain(ring.posts);
    let eyes = thin(
        all_round
            .map(|e| (e, None))
            .chain(ring.lanes.into_iter().map(|(e, l)| (e, Some(l)))),
    );
    let cone = LANE_CONE_DEG.to_radians().cos();
    let faces = |e: Vec3, look: Vec3, n: Vec3| {
        let dir = |p: Vec3| (p - e).truncate().normalize_or_zero();
        dir(look).dot(dir(n)) >= cone
    };
    let clear = map.clear;
    let seen = |n: Vec3| {
        (eyes.iter()).any(|&(e, look)| look.is_none_or(|l| faces(e, l, n)) && clear(e, n + eye))
    };
    let hidden = |n: Vec3| off_path(&attack, n) && !seen(n);
    k.gathers = (0..ways.len().max(1))
        .map(|w| {
            let node = *ways.get(w)?;
            let mine: Vec<Vec3> = (feet_all.iter().zip(&way_of))
                .filter(|(_, x)| **x == w)
                .map(|(f, _)| *f)
                .collect();
            let mean = mine.iter().sum::<Vec3>() / mine.len().max(1) as f32;
            gather_node(g, clear, &hidden, mean, node, bomb.aim.into())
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
            thrower: false,
            dropped: false,
            freed: None,
            dealt: false,
            started: false,
            threw: false,
            #[cfg(any(test, feature = "testing"))]
            why: Why::default(),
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
    for way in 0..k.ways.len() {
        // The nearest gets there soonest: the lowest slot died on the way
        // or came in after the go in two of three dealt frags.
        let thrower = (k.retakers.iter())
            .filter(|r| r.way == way && k.gathers(r) && armed.contains(&r.slot))
            // The defuser can start its walk in before its go.
            .filter(|r| k.defuser != Some(r.slot))
            .filter_map(|r| Some((r.slot, path_len(g, r.hold, k.gathers[way]?))))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|x| x.0);
        for r in k.retakers.iter_mut() {
            r.thrower |= Some(r.slot) == thrower;
        }
    }
    k
}

/// Where the side's frags go at this tick: the freshest `Seen`, `Heard` or
/// `Hurt` contact under [`CONTACT_MS`] old in the defuser's board read
/// within [`FRAG_NEAR`] of the bomb, else the side's latest death that
/// near since the plant. `None` while no living thrower still has its frag to throw.
fn frag_point(
    k: &Retake,
    t: &RetakeTick,
    team: i32,
    board: &Board,
    feet: &dyn Fn(usize) -> Option<Vec3>,
    hand: &dyn Fn(usize) -> RetakeHand,
) -> Option<Vec3> {
    let wanted = (k.retakers.iter()).any(|r| {
        k.holds(r)
            && r.freed.is_none()
            && hand(r.slot) == RetakeHand::Ready
            && feet(r.slot).is_some()
    });
    let d = k.defuser.filter(|_| wanted)?;
    let bomb = Vec3::from(k.bomb);
    let near = |p: [f32; 3]| Vec3::from(p).distance_squared(bomb) < FRAG_NEAR * FRAG_NEAR;
    let contact = (board.read(d, feet(d)?.into(), t.now))
        .filter(|c| {
            matches!(
                c.kind,
                ContactKind::Seen | ContactKind::Heard | ContactKind::Hurt
            ) && t.now.wrapping_sub(c.ms) < CONTACT_MS
                && near(c.at)
        })
        .max_by_key(|c| c.ms)
        .map(|c| c.at);
    let fallen = || {
        (t.fallen.iter())
            .filter(|f| f.0 == team && f.2.wrapping_sub(k.at) >= 0 && near(f.1))
            .max_by_key(|f| f.2)
            .map(|f| f.1)
    };
    contact.or_else(fallen).map(Vec3::from)
}

/// One tick of the diagnosis of each thrower dealt a frag that has not
/// started its throw: its window ends on its death, a drop, its go or the
/// latest go under [`FRAG_LEAD_MS`] away; until then each tick counts what
/// held the last think (`block`) on a frag dealt the tick before, or no
/// point.
#[cfg(any(test, feature = "testing"))]
fn diagnose(
    k: &mut Retake,
    now: i32,
    point: Option<Vec3>,
    feet: &dyn Fn(usize) -> Option<Vec3>,
    block: &dyn Fn(usize) -> FragBlock,
    dealt: &dyn Fn(usize) -> bool,
) {
    let lead = k.latest.is_some_and(|l| l.wrapping_sub(now) < FRAG_LEAD_MS);
    for r in k.retakers.iter_mut() {
        if !r.thrower || !r.dealt || r.started || r.why.end.is_some() {
            continue;
        }
        r.why.end = if feet(r.slot).is_none() {
            Some(FragEnd::Died)
        } else if r.dropped {
            Some(FragEnd::Dropped)
        } else if let Some(f) = feet(r.slot).filter(|_| r.freed.is_some()) {
            let reach = |p: Vec3| (GRENADE_MIN..GRENADE_RANGE).contains(&p.distance(f));
            match point.is_some_and(reach) {
                true => Some(FragEnd::Go),
                false => Some(FragEnd::Far),
            }
        } else if lead {
            Some(FragEnd::Lead)
        } else {
            None
        };
        if r.why.end.is_some() {
            continue;
        }
        if r.why.last {
            let b = block(r.slot);
            let i = match FragBlock::ALL.iter().position(|x| *x == b) {
                Some(_) if b == FragBlock::Away && r.arrived => 10,
                i => i.expect("a block"),
            };
            r.why.blocks[i] += 1;
        } else if point.is_none() {
            r.why.blocks[9] += 1;
        }
        r.why.last = dealt(r.slot);
    }
}

/// The throwers' part of a tick at `now`, after [`step`], with the side's
/// frag `point`: a frag let go counts; at the side's go a thrower away from
/// its gather drops its frag, and any other's go waits while its frag is
/// in the hand or still dealt and in range, at most [`FRAG_HOLD_MS`] past
/// the side's go and never past the latest go.
fn step_frags(
    k: &mut Retake,
    now: i32,
    point: Option<Vec3>,
    feet: &dyn Fn(usize) -> Option<Vec3>,
    hand: &dyn Fn(usize) -> RetakeHand,
) {
    for r in k.retakers.iter_mut().filter(|r| r.thrower) {
        let h = hand(r.slot);
        r.started |= h != RetakeHand::Ready;
        r.threw |= h == RetakeHand::Out;
    }
    let Some(go) = k.go else { return };
    let cap = go.wrapping_add(FRAG_HOLD_MS);
    let cap = match k.latest {
        Some(l) if l.wrapping_sub(cap) < 0 => l,
        _ => cap,
    };
    for i in 0..k.retakers.len() {
        let r = k.retakers[i];
        let Some(f) = feet(r.slot).filter(|_| k.holds(&r) && r.freed.is_none()) else {
            continue;
        };
        let node = k.gathers[r.way].expect("a gather node");
        if now == go && !at_gather(f.into(), node.into()) {
            k.retakers[i].dropped = true;
            continue;
        }
        let h = hand(r.slot);
        let reach = |p: Vec3| (GRENADE_MIN..GRENADE_RANGE).contains(&p.distance(f));
        let dealt = k.frag_of(&r, now, point, h).is_some_and(reach);
        if !(h == RetakeHand::Held || dealt) || now.wrapping_sub(cap) >= 0 {
            k.retakers[i].freed = Some(now);
        }
    }
}

/// One tick of `k` at `now`, `feet` a living retaker's (`None` once dead,
/// gone or escorting): a dead defuser's part goes to the living retaker
/// nearest the bomb, arrivals at the gathers count, the side's go comes,
/// and the defuser's own go.
fn step(k: &mut Retake, now: i32, feet: &dyn Fn(usize) -> Option<Vec3>) {
    if k.retakers.is_empty() {
        return;
    }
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
        #[cfg(any(test, feature = "testing"))]
        if k.go.is_some() {
            k.go_by = match (k.gathering, waiting, capped) {
                (false, _, _) => 1,
                (true, false, _) => 2,
                (true, true, true) => 3,
                (true, true, false) => 4,
            };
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
/// the bomb's `aim`, and `hidden` from the attackers ([`fix`]). The search
/// stops [`GATHER_BACK`] back.
fn gather_node(
    g: &NavGraph,
    clear: &dyn Fn(Vec3, Vec3) -> bool,
    hidden: &dyn Fn(Vec3) -> bool,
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
        if back >= GATHER_MIN && !clear(n + eye, way_eye) && !clear(n + eye, aim) && hidden(n) {
            return Some(n);
        }
    }
    None
}

/// The graph's path from `from` to `to`, its nodes; empty with none.
fn graph_path(g: &NavGraph, from: Vec3, to: Vec3) -> Vec<Vec3> {
    let path = || g.path(g.nearest(from.into())?, g.nearest(to.into())?);
    (path().unwrap_or_default().into_iter())
        .map(|n| g.nodes[n as usize])
        .collect()
}

/// `n` lies [`PATH_CLEAR`] or more from every leg of `path`.
fn off_path(path: &[Vec3], n: Vec3) -> bool {
    let near = |a: Vec3, b: Vec3| {
        let ab = b - a;
        let s = (n - a).dot(ab) / ab.length_squared().max(1e-6);
        (a + ab * fguard::clamp(s, 0.0, 1.0)).distance_squared(n) < PATH_CLEAR * PATH_CLEAR
    };
    match path {
        [] => true,
        [p] => p.distance_squared(n) >= PATH_CLEAR * PATH_CLEAR,
        _ => !path.windows(2).any(|w| near(w[0], w[1])),
    }
}

/// An eye a gather node hides from, and the look it sees about
/// ([`LANE_CONE_DEG`]) when it does not see all round.
type Eye = (Vec3, Option<Vec3>);

/// `eyes` in order, each kept [`SIGHT_THIN`] or more from those kept.
fn thin(eyes: impl Iterator<Item = Eye>) -> Vec<Eye> {
    let mut kept: Vec<Eye> = Vec::new();
    for e in eyes {
        if (kept.iter()).all(|k| k.0.distance_squared(e.0) >= SIGHT_THIN * SIGHT_THIN) {
            kept.push(e);
        }
    }
    kept
}

/// The graph's path length from `from` to `to`, straight with no path.
fn path_len(g: &NavGraph, from: Vec3, to: Vec3) -> f32 {
    let path = graph_path(g, from, to);
    match path.len() {
        0 => from.distance(to),
        _ => path.windows(2).map(|w| w[0].distance(w[1])).sum(),
    }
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
        /// The deaths `posts` keeps: team, where, ms.
        fallen: Vec<(i32, [f32; 3], i32)>,
        /// Living axis players besides the bots: humans, far off.
        others: usize,
        /// The attackers' spawns' mean, as the defenders' views read it.
        enemy_from: Option<[f32; 3]>,
        /// The ring's [`RetakeRing::posts`] and [`RetakeRing::lanes`].
        posts: Vec<Vec3>,
        lanes: Vec<(Vec3, Vec3)>,
        /// A spot whose lines pass the wall to any point out to this x: a
        /// window.
        window: Option<(Vec3, f32)>,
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
                fallen: Vec::new(),
                others: 2,
                enemy_from: None,
                posts: Vec::new(),
                lanes: Vec::new(),
                window: None,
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
                v.enemy_from = self.enemy_from;
            }
            let living = self.views.iter().filter(|(_, v)| !v.dead).count();
            let t = RetakeTick {
                now,
                round: self.round,
                teams: &self.teams,
                defuse_ms: self.defuse,
                fallen: &self.fallen,
                alive: [living + self.others, 0],
            };
            let (wall, aim_open, window) = (self.wall, self.aim_open, self.window);
            let crosses = |a: f32, b: f32| (a - wall) * (b - wall) < 0.0;
            let through = |a: Vec3, b: Vec3| {
                window.is_some_and(|(w, x)| a.truncate().distance(w.truncate()) < 60.0 && b.x <= x)
            };
            let clear = move |a: Vec3, b: Vec3| {
                let open = aim_open && (a == Vec3::from(AIM) || b == Vec3::from(AIM));
                open || through(a, b) || through(b, a) || !(crosses(a.x, b.x) || crosses(a.y, b.y))
            };
            let mut survey = |_: &Anchor| RetakeRing {
                ways: self.ways.clone(),
                posts: self.posts.clone(),
                lanes: self.lanes.clone(),
            };
            let mut map = RetakeMap {
                g: Some(&self.g),
                ring: &mut survey,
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

        /// A contact of `kind` at `at` on the axis board, last written at
        /// `ms`.
        fn contact(&mut self, at: [f32; 3], kind: ContactKind, ms: i32) {
            self.boards[0].write(crate::bots::board::Contact {
                at,
                kind,
                enemy: None,
                since: ms,
                ms,
            });
        }

        fn frag(&self, slot: usize) -> Option<[f32; 3]> {
            self.part(slot)?.frag
        }

        /// `slot`'s bot starts its throw of the retake frag at `at`.
        fn hold_frag(&mut self, slot: usize, at: [f32; 3]) {
            let b = self.bots.get_mut(&slot).unwrap();
            (b.retake_thrown, b.throw_at) = (Some(at), Some(at));
            b.stage = super::super::super::Stage::Cook { left: 5, spoon: 0 };
        }

        /// `slot`'s bot lets its retake frag go.
        fn let_go(&mut self, slot: usize) {
            let b = self.bots.get_mut(&slot).unwrap();
            (b.retake_out, b.throw_at) = (true, None);
            b.stage = super::super::super::Stage::BackToRifle { weapon: 1 };
        }

        fn retaker(&self, slot: usize) -> Retaker {
            *self.k().retakers.iter().find(|r| r.slot == slot).unwrap()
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
    fn the_side_retakes_only_with_three_alive_at_the_plant() {
        // Retake bots, other living players on the side, and one bot dead
        // at the plant: the retakers fixed and whether slot 1 got a part.
        let fixed = |bots: usize, others: usize| {
            let mut s = east();
            s.mate(3, [2200.0, 0.0, 0.0], true);
            if bots == 2 {
                s.kill(3);
            }
            s.others = others;
            s.tick(PLANT);
            // Living players after the fix do not count.
            s.others += 1;
            s.run(PLANT + 50, PLANT + 1500);
            (s.k().retakers.len(), s.part(1).is_some())
        };
        assert_eq!(fixed(3, 0), (3, true), "three retake bots");
        assert_eq!(fixed(2, 1), (2, true), "two bots and a human");
        assert_eq!(fixed(2, 0), (0, false), "two alive: as with the arm off");
        let mut s = east();
        (s.others, s.wall) = (0, 1000.0);
        s.run(PLANT, PLANT + 1500);
        assert!(s.k().defuser.is_none() && !s.k().gathering);
        assert!((s.views.iter()).all(|(_, v)| v.sd.as_ref().unwrap().retake.is_none()));
    }

    #[test]
    fn the_gather_node_keeps_off_the_attackers_path() {
        let gather = |from: Option<[f32; 3]>| {
            let mut s = east();
            s.enemy_from = from;
            s.tick(PLANT);
            s.k().gathers[0]
        };
        let at = Some(Vec3::new(1050.0, 0.0, 0.0));
        assert_eq!(gather(None), at, "no spawns known");
        assert_eq!(
            gather(Some([0.0, 2600.0, 0.0])),
            at,
            "they come down the north street"
        );
        assert_eq!(
            gather(Some([2600.0, 0.0, 0.0])),
            None,
            "the east street is theirs"
        );
        let path = [Vec3::ZERO, Vec3::new(1000.0, 0.0, 0.0)];
        let c = PATH_CLEAR;
        assert!(!off_path(&path, Vec3::new(500.0, c - 1.0, 0.0)));
        assert!(off_path(&path, Vec3::new(500.0, c + 1.0, 0.0)));
        let past = |d: f32| off_path(&path, Vec3::new(1000.0 + c + d, 0.0, 0.0));
        assert!(!past(-1.0) && past(1.0), "past its end");
        assert!(off_path(&[], Vec3::ZERO), "no path");
    }

    #[test]
    fn the_gather_node_hides_from_the_attackers_path_and_posts() {
        // A window at a spot up the north street sees the east street out
        // to `reach`; the attackers stand at the spot as `by`.
        enum By {
            Nobody,
            Path,
            Post,
            Lane([f32; 3]),
        }
        let gather = |by: By, reach: f32| {
            let mut s = east();
            let spot = Vec3::new(0.0, 1500.0, 60.0);
            match by {
                By::Nobody => {}
                By::Path => s.enemy_from = Some([0.0, 2600.0, 0.0]),
                By::Post => s.posts = vec![spot],
                By::Lane(look) => s.lanes = vec![(spot, look.into())],
            }
            s.window = Some((spot, reach));
            s.tick(PLANT);
            s.k().gathers[0]
        };
        let x = |x: f32| Some(Vec3::new(x, 0.0, 0.0));
        assert_eq!(gather(By::Nobody, 1200.0), x(1050.0));
        assert_eq!(gather(By::Path, 1200.0), x(1250.0), "their path passes it");
        assert_eq!(gather(By::Post, 1200.0), x(1250.0), "a post at it");
        assert_eq!(gather(By::Post, 2600.0), None, "it sees the whole street");
        let street = By::Lane([1500.0, 0.0, 60.0]);
        assert_eq!(gather(street, 1200.0), x(1250.0), "an outpost watching it");
        let north = By::Lane([0.0, 3000.0, 60.0]);
        assert_eq!(
            gather(north, 1200.0),
            x(1050.0),
            "one watching up the north street"
        );
        let two = [Vec3::new(0.0, 2000.0, 60.0), Vec3::new(0.0, 2050.0, 60.0)];
        assert_eq!(thin(two.into_iter().map(|e| (e, None))).len(), 1);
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

    /// Two retakers a way, east on way A and north on way B, a fresh heard
    /// contact by the bomb and one gather node a way, 1050 out. Slot 1 is
    /// the defuser.
    fn two_ways() -> Scene {
        let mut s = Scene::new(&[
            (1, [1500.0, 0.0, 0.0]),
            (2, [2000.0, 0.0, 0.0]),
            (3, [0.0, 1500.0, 0.0]),
            (4, [0.0, 2000.0, 0.0]),
        ]);
        s.ways = vec![WAY_A, WAY_B];
        s.contact([300.0, 300.0, 0.0], ContactKind::Heard, PLANT - 2000);
        s
    }

    #[test]
    fn one_retaker_per_way_gets_the_frag() {
        let mut s = two_ways();
        s.view(3).grenade = None;
        s.run(PLANT, PLANT + 1000);
        assert_eq!(s.way_of(1), s.way_of(2));
        assert_eq!(s.way_of(3), s.way_of(4));
        assert_ne!(s.way_of(1), s.way_of(3));
        assert_eq!(s.k().defuser, Some(1));
        let at = Some([300.0, 300.0, 0.0]);
        assert_eq!(s.frag(1), None, "the defuser");
        assert_eq!(s.frag(2), at, "way A's one past the defuser");
        assert_eq!(s.frag(3), None, "no frag in the kit");
        assert_eq!(s.frag(4), at, "way B's one armed");
    }

    #[test]
    fn the_armed_retaker_nearest_its_gather_throws() {
        // The gather 1050 out; slot 1 is the defuser.
        let frags = |armed3: bool| {
            let mut s = Scene::new(&[
                (1, [1300.0, 0.0, 0.0]),
                (2, [2600.0, 0.0, 0.0]),
                (3, [1800.0, 0.0, 0.0]),
            ]);
            s.view(3).grenade = armed3.then_some(6);
            s.fallen = vec![(TEAM_AXIS, [300.0, 0.0, 0.0], PLANT)];
            s.run(PLANT, PLANT + 1000);
            assert_eq!(s.k().defuser, Some(1));
            [1, 2, 3].map(|slot| s.frag(slot).is_some())
        };
        assert_eq!(
            frags(true),
            [false, false, true],
            "750 to its gather, not 1550"
        );
        assert_eq!(frags(false), [false, true, false], "the nearest armed");
    }

    // In `east`, slot 1 is the defuser and slot 2 the thrower.

    #[test]
    fn the_frag_goes_at_the_freshest_contact_near_the_bomb() {
        let frag = |contacts: &[([f32; 3], ContactKind, i32)]| {
            let mut s = east();
            for &(at, kind, ago) in contacts {
                s.contact(at, kind, PLANT - ago);
            }
            s.run(PLANT, PLANT + 1000);
            assert_eq!(s.frag(1), None, "the defuser");
            s.frag(2)
        };
        let seen = ([200.0, -200.0, 0.0], ContactKind::Seen, 1500);
        let heard = ([300.0, 300.0, 0.0], ContactKind::Heard, 3000);
        let hurt = ([-300.0, 0.0, 0.0], ContactKind::Hurt, 2500);
        assert_eq!(frag(&[heard, seen, hurt]), Some(seen.0), "the freshest");
        assert_eq!(frag(&[heard, hurt]), Some(hurt.0));
        // A death is no contact, nor is one 700 from the bomb, nor one
        // written 10.5 s before the read.
        let death = ([100.0, 0.0, 0.0], ContactKind::Death, 500);
        let far = ([0.0, -700.0, 0.0], ContactKind::Seen, 500);
        let old = ([0.0, -200.0, 0.0], ContactKind::Seen, 9500);
        assert_eq!(frag(&[heard, death, far]), Some(heard.0));
        assert_eq!(frag(&[death, far, old]), None);
    }

    #[test]
    fn a_fallen_teammate_draws_the_frag_with_no_contact() {
        let mut s = east();
        s.fallen = vec![
            (TEAM_AXIS, [250.0, 0.0, 0.0], PLANT + 100),
            (TEAM_AXIS, [0.0, -200.0, 0.0], PLANT + 300),
            (TEAM_ALLIES, [100.0, 0.0, 0.0], PLANT + 500),
            (TEAM_AXIS, [0.0, -900.0, 0.0], PLANT + 600),
        ];
        s.run(PLANT, PLANT + 1000);
        assert_eq!(
            s.frag(2),
            Some([0.0, -200.0, 0.0]),
            "the latest axis death within 600"
        );
        s.contact([300.0, 300.0, 0.0], ContactKind::Heard, PLANT - 2000);
        s.tick(PLANT + 1050);
        assert_eq!(
            s.frag(2),
            Some([300.0, 300.0, 0.0]),
            "a contact comes first"
        );
        // A death before the plant was another round's, or before the bomb.
        let mut old = east();
        old.fallen = vec![(TEAM_AXIS, [250.0, 0.0, 0.0], PLANT - 50)];
        old.run(PLANT, PLANT + 1000);
        assert!(
            old.part(2).is_some_and(|p| p.frag.is_none()),
            "nothing to throw at"
        );
    }

    #[test]
    fn no_frag_with_the_go_under_4_s_away() {
        let scene = |left: i32| {
            let mut s = east();
            (s.wall, s.left) = (1100.0, Some(left));
            s.fallen = vec![(TEAM_AXIS, [250.0, 0.0, 0.0], PLANT)];
            s.tick(PLANT);
            let last = s.k().latest.unwrap() - FRAG_LEAD_MS;
            // The last tick with the latest go 4 s or more away.
            (s, PLANT + (last - PLANT).div_euclid(FRAME_MS) * FRAME_MS)
        };
        let (mut s, last) = scene(20_000);
        assert!(last < PLANT, "under 4 s at the plant");
        s.run(PLANT + 50, PLANT + 1000);
        assert!(s.part(2).is_some_and(|p| !p.go && p.frag.is_none()));
        let (mut s, last) = scene(30_000);
        s.run(PLANT + 50, last);
        assert!(s.part(2).is_some_and(|p| !p.go && p.frag.is_some()));
        s.tick(last + FRAME_MS);
        assert!(s.part(2).is_some_and(|p| !p.go && p.frag.is_none()));
    }

    #[test]
    fn the_frag_leaves_before_the_go() {
        let gather = [1050.0, 0.0, 0.0];
        let point = [300.0, 0.0, 0.0];
        // Both at the gather and the side's go; slot 2 throws.
        let gathered = || {
            let mut s = east();
            s.fallen = vec![(TEAM_AXIS, point, PLANT)];
            s.tick(PLANT);
            let t = turned(&s);
            s.run(PLANT + 50, t);
            assert_eq!(s.frag(2), Some(point));
            assert_eq!(s.frag(1), None);
            s.walk(2, gather);
            s.walk(1, [1040.0, 20.0, 0.0]);
            (s, t + 50)
        };
        // Its frag in the hand at the go: its go waits for the release.
        let (mut s, go) = gathered();
        s.hold_frag(2, point);
        s.tick(go);
        assert_eq!(s.k().go, Some(go));
        let after = s.retaker(2).after;
        s.run(go + 50, go + after.max(500));
        assert!(s.part(2).is_some_and(|p| !p.go && p.frag.is_none()), "held");
        s.let_go(2);
        s.tick(go + after.max(500) + 50);
        assert!(s.part(2).is_some_and(|p| p.go), "the frag is out");
        assert_eq!(s.k().frags(), [1, 1, 0, 1]);
        // Never out: the go comes 1.5 s past the side's.
        let (mut s, go) = gathered();
        s.hold_frag(2, point);
        s.run(go, go + FRAG_HOLD_MS - 50);
        assert!(s.part(2).is_some_and(|p| !p.go));
        s.tick(go + FRAG_HOLD_MS);
        assert!(s.part(2).is_some_and(|p| p.go), "1.5 s past the side's go");
        assert_eq!(s.k().frags(), [1, 1, 0, 0]);
        // Still dealt and in reach but not yet thrown: it waits as well.
        let (mut s, go) = gathered();
        s.run(go, go + 1000);
        assert!(s.part(2).is_some_and(|p| !p.go && p.frag == Some(point)));
        // Out of reach, it goes with its way.
        let (mut s, go) = gathered();
        s.fallen = vec![(TEAM_AXIS, [0.0, -250.0, 0.0], PLANT)];
        s.tick(go);
        assert_eq!(s.retaker(2).freed, Some(go), "1079 from the gather");
        // The latest go ends the hold: slot 1 never gathers, and the go
        // comes 3.45 s on.
        let mut s = east();
        (s.wall, s.left) = (1100.0, Some(20_000));
        s.tick(PLANT);
        let t = turned(&s);
        s.run(PLANT + 50, t);
        s.walk(2, [1150.0, 0.0, 0.0]);
        s.hold_frag(2, point);
        s.run(t + 50, PLANT + 3450);
        assert_eq!(s.k().go, Some(PLANT + 3450));
        assert_eq!(s.retaker(2).freed, Some(PLANT + 3450));
    }

    #[test]
    fn a_thrower_late_to_its_gather_drops_the_frag() {
        let mut s = east();
        s.fallen = vec![(TEAM_AXIS, [300.0, 0.0, 0.0], PLANT)];
        s.tick(PLANT);
        let t = turned(&s);
        s.run(PLANT + 50, t);
        s.walk(1, [1050.0, 0.0, 0.0]);
        s.run(t + 50, t + GATHER_MAX_MS);
        assert!(s.frag(2).is_some(), "dealt while it walks");
        assert_eq!(s.k().go, None);
        let go = t + 50 + GATHER_MAX_MS;
        s.tick(go);
        assert_eq!(s.k().go, Some(go), "3 s past slot 1's arrival");
        assert!(s.retaker(2).dropped);
        assert_eq!(s.frag(2), None);
        assert_eq!(s.k().frags(), [1, 0, 1, 0]);
        let after = s.retaker(2).after;
        s.run(go + 50, go + after);
        assert!(s.part(2).is_some_and(|p| p.go), "with its way");
    }

    #[test]
    fn a_dealt_frag_that_never_starts_says_why() {
        // Index of a cause in `frag_whys`: the ends, then the blocks.
        let (died, far, away) = (0, 3, 5 + 2);
        let mut s = east();
        s.fallen = vec![(TEAM_AXIS, [300.0, 0.0, 0.0], PLANT)];
        s.tick(PLANT);
        let t = turned(&s);
        s.bots.get_mut(&2).unwrap().retake_block = FragBlock::Away;
        s.run(PLANT + 50, t + 200);
        assert_eq!(s.k().frag_whys(), [0; 16], "still open");
        s.kill(2);
        s.tick(t + 250);
        let why = s.k().frag_whys();
        assert_eq!((why[died], why[away], why.iter().sum::<u32>()), (1, 1, 2));
        // Both gather, the point 1079 from the thrower's node.
        let mut s = east();
        s.fallen = vec![(TEAM_AXIS, [0.0, -250.0, 0.0], PLANT)];
        s.tick(PLANT);
        let t = turned(&s);
        s.run(PLANT + 50, t);
        s.walk(2, [1050.0, 0.0, 0.0]);
        s.walk(1, [1040.0, 20.0, 0.0]);
        s.tick(t + 50);
        assert_eq!(s.k().go, Some(t + 50));
        assert_eq!(s.k().frag_whys()[far], 1, "the go, out of reach");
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
