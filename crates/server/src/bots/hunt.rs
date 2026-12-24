//! Going after a lost enemy. A wary bot
//! does not walk onto the spot a seen enemy was lost at: the server picks a
//! graph node near it whose eye sees the spot ([`vantage`]), the bot walks
//! there with its view on the spot, and gives up on the spot sooner the
//! better it plays ([`HUNT_TICKS`]).

use super::{Bot, BotView, arrived};
use crate::nav::NavGraph;
use glam::Vec3;
use vcod_common::pmove;

/// A vantage is at least this far across from the spot: past
/// `ARRIVE_RADIUS`, so standing on it is not standing on the spot.
const VANTAGE_MIN: f32 = 160.0;
/// And no further than this across, nor `STEPSIZE` times this many rings of
/// climb.
const VANTAGE_REACH: f32 = 480.0;
/// Edge rings walked out from the spot's node.
const RINGS: usize = 14;
/// Candidates nearest the bot whose sight of the spot is traced.
const TRIES: usize = 12;
/// Ticks after the enemy was lost past which a wary bot stops walking to
/// the spot, per `vc_bot_skill` level, never past `Skill::memory_ticks`:
/// a better player reads a stale spot as a trap sooner.
const HUNT_TICKS: [u32; 4] = [70, 70, 60, 50];
/// The least and most of [`Bot::hunt_ticks`] a bot whose roam reads the
/// board hunts a lost enemy for, on a level that roams by it: its own share,
/// hashed from its slot and its clock as it last saw him, so teammates who
/// lose one enemy together give up on him at different moments. The most is
/// `Skill::memory_ticks` where that is less, as it is on easy.
pub(super) const SEARCH_SPREAD: (f32, f32) = (0.6, 1.4);
/// Salts the search draw apart from the other `posts::draw`s.
const SEARCH_SALT: u32 = 0x7365_6172;

/// The node within [`VANTAGE_REACH`] of `spot` (a chest-high point) but not
/// within [`VANTAGE_MIN`], walked to along edges with no jump or risky
/// step, nearest `from`, from whose feet `sees` reports a line to the
/// spot. `None` where no node near it sees it.
pub fn vantage(g: &NavGraph, from: Vec3, spot: Vec3, sees: &dyn Fn(Vec3) -> bool) -> Option<Vec3> {
    let start = g.nearest(spot.into())?;
    let near = |p: Vec3| (p - spot).truncate().length();
    // The nodes reached, in the order reached; `marked` holds them too, so
    // an edge back into the rings costs no hash.
    let mut marked = vec![false; g.nodes.len()];
    marked[start as usize] = true;
    let mut seen = vec![start];
    let mut ring = vec![start];
    for _ in 0..RINGS {
        let mut next = Vec::new();
        for &a in &ring {
            for b in g.next(a) {
                if !marked[b as usize]
                    && near(g.nodes[b as usize]) <= VANTAGE_REACH
                    && !g.has(a, b, |k| k.jump)
                    && !g.has(a, b, |k| k.risky)
                {
                    marked[b as usize] = true;
                    seen.push(b);
                    next.push(b);
                }
            }
        }
        ring = next;
    }
    let mut spots: Vec<Vec3> = seen
        .into_iter()
        .map(|n| g.nodes[n as usize])
        .filter(|&p| near(p) >= VANTAGE_MIN)
        .collect();
    spots.sort_by(|a, b| {
        a.distance_squared(from)
            .total_cmp(&b.distance_squared(from))
    });
    spots.into_iter().take(TRIES).find(|&p| sees(p))
}

/// The eye over a vantage's feet that [`vantage`]'s `sees` traces from.
pub fn eye(feet: Vec3) -> Vec3 {
    feet + Vec3::Z * pmove::VIEW_STAND
}

impl Bot {
    /// Ticks a lost enemy's spot is walked to: [`HUNT_TICKS`] for a wary
    /// bot, else as long as it is remembered.
    fn hunt_ticks(&self) -> u32 {
        let memory = self.skill.memory_ticks;
        if self.wary {
            super::skill::by_level(&HUNT_TICKS, self.skill.level).min(memory)
        } else {
            memory
        }
    }

    /// [`Bot::search_ticks`] for this tick's sight of an enemy: with
    /// `Bot::roam_board` on a level that roams by the board, its own share
    /// of [`Bot::hunt_ticks`] in [`SEARCH_SPREAD`], drawn from no more than
    /// `Skill::memory_ticks` (cut off at it after the draw, half the easy
    /// bots' shares were one number); else 0.
    pub(super) fn search_draw(&self, view: &BotView) -> u32 {
        if !(self.roam_board && view.board_roams) {
            return 0;
        }
        let hunt = self.hunt_ticks() as f32;
        let (lo, hi) = SEARCH_SPREAD;
        let hi = hi.min(self.skill.memory_ticks as f32 / hunt);
        let d = super::posts::draw(self.slot, self.clock, SEARCH_SALT);
        let f = lo + (hi - lo) * (d % 1024) as f32 / 1023.0;
        ((hunt * f).round() as u32).max(1)
    }

    /// Ticks the enemy last lost is hunted: [`Bot::search_ticks`] where
    /// drawn, else [`Bot::hunt_ticks`].
    fn hunt_limit(&self) -> u32 {
        match self.search_ticks {
            0 => self.hunt_ticks(),
            n => n,
        }
    }

    /// A wary bot on foot hunts from a vantage; a vehicle driver (seat 1) heads for the spot itself.
    fn hunts_vantage(&self, view: &BotView) -> bool {
        self.wary && !view.seat.is_some_and(|s| s.seat == 1)
    }

    /// The spot of a seen enemy a wary bot on foot still goes after, for
    /// the server to find its vantage ([`BotView::hunt`]).
    pub fn hunt_query(&self, view: &BotView) -> Option<[f32; 3]> {
        let r = self.recall.filter(|r| r.seen && self.hunts_vantage(view))?;
        (self.skill.memory_ticks.saturating_sub(r.ticks) <= self.hunt_limit()).then_some(r.at)
    }

    /// Where the remembered spot is walked to: a seen enemy's spot past
    /// [`Bot::hunt_ticks`] is not, and a wary bot heads for the vantage
    /// over it when the server found one.
    pub(super) fn hunt_goal(&self, view: &BotView) -> Option<[f32; 3]> {
        let r = self.recall?;
        if r.seen && self.skill.memory_ticks.saturating_sub(r.ticks) > self.hunt_limit() {
            return None;
        }
        let to = (view.hunt)
            .filter(|_| r.seen && self.hunts_vantage(view))
            .unwrap_or(r.at);
        (!arrived(view.origin, to)).then_some(to)
    }

    /// The hunt ended where it was headed this tick: on a seen enemy's
    /// spot, or on the vantage over it.
    pub(super) fn hunt_arrived(&self, view: &BotView) -> bool {
        self.recall.is_some_and(|r| {
            r.seen
                && (arrived(view.origin, r.at)
                    || view
                        .hunt
                        .is_some_and(|v| self.hunts_vantage(view) && arrived(view.origin, v)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::Skill;
    use crate::bots::skill::DEFAULT_LEVEL;

    /// A row of nodes along +x, 40 apart, a wall at x 200..210 hiding the
    /// spot past it from all but the nodes at y 120 and over.
    fn graph() -> NavGraph {
        let mut nodes = Vec::new();
        for y in 0..5 {
            for x in 0..10 {
                nodes.push(Vec3::new(40.0 * x as f32, 40.0 * y as f32, 0.0));
            }
        }
        let n = nodes.len();
        let edges = (0..n)
            .map(|i| {
                let (x, y) = (i % 10, i / 10);
                let mut e = Vec::new();
                if x > 0 {
                    e.push(i as u32 - 1);
                }
                if x < 9 {
                    e.push(i as u32 + 1);
                }
                if y > 0 {
                    e.push(i as u32 - 10);
                }
                if y < 4 {
                    e.push(i as u32 + 10);
                }
                e
            })
            .collect();
        NavGraph::from_parts(nodes, edges)
    }

    #[test]
    fn the_vantage_sees_the_spot_off_the_spot_itself() {
        let g = graph();
        let spot = Vec3::new(360.0, 0.0, 40.0);
        let sees = |p: Vec3| p.y >= 120.0;
        let v = vantage(&g, Vec3::ZERO, spot, &sees).unwrap();
        assert!(v.y >= 120.0, "{v}");
        assert!((v - spot).truncate().length() >= VANTAGE_MIN, "{v}");
        // Nearest the bot of those that see it.
        assert_eq!(v, Vec3::new(0.0, 120.0, 0.0));
    }

    /// Bot `slot` with its roam on the board, as it sees an enemy, its
    /// clock at `clock`, on a level that roams by the board or not.
    fn searcher(slot: usize, clock: u32, roam: bool, board_roams: bool) -> Bot {
        searcher_at(DEFAULT_LEVEL, slot, clock, roam, board_roams)
    }

    /// [`searcher`] at `level` of `vc_bot_skill`.
    fn searcher_at(level: u8, slot: usize, clock: u32, roam: bool, board_roams: bool) -> Bot {
        let mut b = Bot::new("axis", true, slot as u64);
        b.skill = Skill::level(level);
        (b.slot, b.clock, b.roam_board) = (slot, clock, roam);
        let mut v = crate::bots::tests::view();
        v.board_roams = board_roams;
        v.enemy = Some(super::super::EnemyView {
            slot: 9,
            origin: [500.0, 0.0, 0.0],
            eye: [500.0, 0.0, 60.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        b.remember(&v);
        b
    }

    /// Teammates who lose one enemy together hunt him for their own
    /// shares of `hunt_ticks`, within `SEARCH_SPREAD`; with the board's
    /// roam off, or on a level that does not roam by it, all hunt for
    /// `hunt_ticks` as before.
    #[test]
    fn each_roamer_hunts_a_lost_enemy_for_its_own_time() {
        let base = searcher(1, 100, false, true).hunt_ticks();
        let (lo, hi) = SEARCH_SPREAD;
        let limits: Vec<u32> = (1..=8)
            .map(|s| searcher(s, 100, true, true).hunt_limit())
            .collect();
        for &l in &limits {
            assert!(
                l >= (base as f32 * lo).floor() as u32 && l <= (base as f32 * hi).ceil() as u32,
                "{limits:?}"
            );
        }
        let mut distinct = limits.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert!(distinct.len() > 4, "{limits:?}");
        assert_ne!(
            searcher(1, 100, true, true).hunt_limit(),
            searcher(1, 200, true, true).hunt_limit()
        );
        for (roam, board_roams) in [(false, true), (true, false)] {
            let b = searcher(1, 100, roam, board_roams);
            assert_eq!((b.search_ticks, b.hunt_limit()), (0, base));
        }
    }

    /// An easy bot forgets an enemy as its `hunt_ticks` end, so its share
    /// is drawn below that and few land on one time. The other levels
    /// remember him past the whole of `SEARCH_SPREAD`: their shares, as
    /// drawn before the memory bounded the draw, stand.
    #[test]
    fn easy_roamers_hunts_spread_under_their_memory() {
        let limits = |level: u8, slots: std::ops::RangeInclusive<usize>| -> Vec<u32> {
            slots
                .map(|s| searcher_at(level, s, 100, true, true).hunt_limit())
                .collect()
        };
        let easy = limits(0, 1..=64);
        assert!(easy.iter().all(|l| (42..=70).contains(l)), "{easy:?}");
        let most = (42..=70)
            .map(|t| easy.iter().filter(|l| **l == t).count())
            .max()
            .unwrap();
        assert!(most <= 8, "{most} of 64 hunt for one time: {easy:?}");
        assert_eq!(limits(1, 1..=8), [58, 42, 63, 53, 95, 46, 44, 73]);
        assert_eq!(limits(2, 1..=8), [49, 36, 54, 45, 81, 40, 37, 63]);
        assert_eq!(limits(3, 1..=8), [41, 30, 45, 38, 68, 33, 31, 52]);
    }

    #[test]
    fn no_node_that_sees_the_spot_is_no_vantage() {
        let g = graph();
        let sees = |_: Vec3| false;
        assert_eq!(
            vantage(&g, Vec3::ZERO, Vec3::new(360.0, 0.0, 40.0), &sees),
            None
        );
    }
}
