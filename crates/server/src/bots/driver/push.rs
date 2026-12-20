//! The S&D attackers' push (`Bot::push`). An attacker that reaches its
//! lane's way in, the site's entry by the survey's making, holds there
//! while a teammate's entry through the same way is under way
//! ([`entry_in`], `BotView::entry_hold`), so the side goes in a few
//! seconds apart. Near its site it is dealt the spots a
//! defender may hold ([`preaim_for`], `BotView::preaim`), which its walk
//! looks at on the way in (`Bot::reads_preaim`).

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::Vec3;

use super::super::BotView;
use super::super::posts::{self, Key};
use crate::server::FRAME_MS;

/// A teammate's entry through the same way holds the bot for a hash of its
/// slot and the round of these ticks, least and most.
const ENTRY_GAP_TICKS: (u32, u32) = (60, 100);
/// The most ticks a life holds for entries (`Bot::entry_held`).
pub(crate) const ENTRY_MOST_TICKS: u32 = 100;
/// Salts [`gap_ms`]'s draw apart from the other `posts::draw`s.
const ENTRY_SALT: u32 = 0x656e_7472;
/// An attacker within this of its site's stand is dealt its pre-aim spots.
pub const PREAIM_NEAR: f32 = 1200.0;
/// A side's `Seen` contacts within this of the site and under
/// [`PREAIM_SEEN_MS`] old come before the site's posts.
const PREAIM_SEEN_NEAR: f32 = 800.0;
const PREAIM_SEEN_MS: i32 = 10_000;
/// The most pre-aim spots a view holds.
pub const PREAIM_MOST: usize = 8;

/// What the driver keeps for the push.
#[derive(Default)]
pub(crate) struct Push {
    /// The round (`sv_serverid`) [`Self::entries`] and [`Self::bots`] hold.
    round: i32,
    /// Per side and way in (its feet's bits), the last entry through it:
    /// the level time and the slot.
    entries: BTreeMap<(i32, [u32; 3]), (i32, usize)>,
    /// Per pushing attacker, its way in.
    bots: BTreeMap<usize, Entry>,
    /// Per site anchor on the graph generation they were made on, its
    /// pre-aim spots ([`posts::preaim_spots`]).
    spots: Vec<(Key, u64, Arc<[Vec3]>)>,
}

/// One attacker's way in.
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    /// The way in dealt last tick.
    lane: Option<[f32; 3]>,
    /// The last way in dealt and not yet passed. Kept once `posts::lanes`
    /// drops it unpassed (`posts::LANE_MS`), so its pass is still an entry
    /// for teammates.
    via: Option<[f32; 3]>,
    /// The way in it holds at.
    hold: Option<[f32; 3]>,
}

/// A living attacker with `Bot::push` on, making for a site.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pusher {
    pub slot: usize,
    pub team: i32,
    pub feet: [f32; 3],
    /// Its site's stand.
    pub site: [f32; 3],
    /// It holds for entries at all (`Bot::push_entry`).
    pub entry: bool,
    /// It may hold for an entry this tick (`Bot::entry_free`).
    pub free: bool,
    /// Ticks it held for entries this life (`Bot::entry_held`).
    pub held: u32,
}

impl Push {
    /// Drops what the push keeps for `slot`'s bot.
    pub(crate) fn forget(&mut self, slot: usize) {
        self.bots.remove(&slot);
    }

    /// Whether nothing is kept: no push ran since the last reset.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.bots.is_empty() && self.spots.is_empty()
    }

    /// The pre-aim spots of the site anchored by `key` on graph generation
    /// `graph`, `make` building them the first time.
    pub(crate) fn spots(
        &mut self,
        key: Key,
        graph: u64,
        make: impl FnOnce() -> Vec<Vec3>,
    ) -> Arc<[Vec3]> {
        self.spots.retain(|s| s.1 == graph);
        if let Some((_, _, s)) = self.spots.iter().find(|s| s.0 == key) {
            return s.clone();
        }
        let s: Arc<[Vec3]> = make().into();
        self.spots.push((key, graph, s.clone()));
        s
    }
}

/// The ms a teammate's entry through `slot`'s way holds it in `round`.
fn gap_ms(slot: usize, round: i32) -> i32 {
    let (lo, hi) = ENTRY_GAP_TICKS;
    let n = lo + (posts::draw(slot, round as u32, ENTRY_SALT) % u64::from(hi - lo + 1)) as u32;
    n as i32 * FRAME_MS
}

/// The entries of a tick at level time `now` in `round`: each pusher's way
/// in ([`BotView::lane`]) passed by `posts::lanes`' rule since last tick is
/// an entry through it, unless the bot holds there first; so is one dropped
/// unpassed, once the bot passes it. A way dealt up to the pass holds the
/// bot where it stands while another's entry through that way is under its
/// gap, free to, and for at most [`ENTRY_MOST_TICKS`] a life; the first
/// through never holds. The hold ends on its gap, the cap, or a tick it is
/// not free (contact, a hit, a seen enemy's recall, a carrier), and is its entry.
/// `push` drops a bot not in `pushers` (dead, off the attack); its life's
/// held ticks stay on the bot.
pub(crate) fn entry_in(
    push: &mut Push,
    now: i32,
    round: i32,
    pushers: &[Pusher],
    views: &mut [(usize, BotView)],
) {
    if round != push.round {
        push.round = round;
        push.entries.clear();
        push.bots.clear();
    }
    push.bots
        .retain(|s, _| pushers.iter().any(|p| p.slot == *s));
    let bits = |v: [f32; 3]| v.map(f32::to_bits);
    for p in pushers {
        let Some((_, v)) = views.iter_mut().find(|(s, _)| *s == p.slot) else {
            continue;
        };
        let e = push.bots.entry(p.slot).or_default();
        let (feet, site) = (Vec3::from(p.feet), Vec3::from(p.site));
        let free = p.free && p.held < ENTRY_MOST_TICKS;
        // Another's entry through `via` is under the bot's gap.
        let waits = |entries: &BTreeMap<_, (i32, usize)>, via: [f32; 3]| {
            entries
                .get(&(p.team, bits(via)))
                .is_some_and(|&(t, s)| s != p.slot && now.wrapping_sub(t) < gap_ms(p.slot, round))
        };
        let lane = v.lane;
        if let Some(via) = e.hold {
            if free && waits(&push.entries, via) {
                v.entry_hold = Some(via);
            } else {
                e.hold = None;
                push.entries.insert((p.team, bits(via)), (now, p.slot));
            }
        } else if let Some(via) = e.via.filter(|w| Some(*w) != lane) {
            let w = Vec3::from(via);
            let passed =
                feet.distance(w) < posts::LANE_PASS || feet.distance(site) < w.distance(site);
            if passed {
                e.via = None;
                let holds = e.lane == Some(via) && p.entry && free && waits(&push.entries, via);
                if holds {
                    e.hold = Some(via);
                    v.entry_hold = Some(via);
                } else {
                    push.entries.insert((p.team, bits(via)), (now, p.slot));
                }
            }
        }
        if lane.is_some() {
            e.via = lane;
        }
        e.lane = lane;
    }
}

/// A pusher's pre-aim spots ([`BotView::preaim`]), at most [`PREAIM_MOST`]:
/// the `seen` spots (its side's `Seen` contacts it read, with their last
/// write ms) within [`PREAIM_SEEN_NEAR`] of `site` and under
/// [`PREAIM_SEEN_MS`] old at `now`, then the site's `spots` within
/// [`PREAIM_NEAR`] of it; each group nearest `path` (the feet and the
/// nodes ahead) first.
pub(crate) fn preaim_for(
    site: Vec3,
    path: &[Vec3],
    seen: &[(Vec3, i32)],
    spots: &[Vec3],
    now: i32,
) -> Vec<[f32; 3]> {
    let off = |p: Vec3| {
        (path.iter())
            .map(|q| q.distance_squared(p))
            .fold(f32::INFINITY, f32::min)
    };
    let by_path = |mut v: Vec<Vec3>| {
        v.sort_by(|a, b| off(*a).total_cmp(&off(*b)));
        v
    };
    let seen = by_path(
        (seen.iter())
            .filter(|(at, ms)| {
                at.distance(site) < PREAIM_SEEN_NEAR && now.wrapping_sub(*ms) < PREAIM_SEEN_MS
            })
            .map(|(at, _)| *at)
            .collect(),
    );
    let mapped = by_path(
        (spots.iter())
            .filter(|s| s.distance(site) < PREAIM_NEAR)
            .copied()
            .collect(),
    );
    (seen.into_iter())
        .chain(mapped)
        .take(PREAIM_MOST)
        .map(|v| v.to_array())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SITE: [f32; 3] = [0.0, 0.0, 0.0];
    /// A way in 800 east of the site, where the survey makes them.
    const VIA: [f32; 3] = [800.0, 0.0, 0.0];
    const ROUND: i32 = 7;
    const AXIS: i32 = 1;

    /// A pusher on axis at `x` east of the site, free to hold.
    fn pusher(slot: usize, x: f32) -> Pusher {
        Pusher {
            slot,
            team: AXIS,
            feet: [x, 0.0, 0.0],
            site: SITE,
            entry: true,
            free: true,
            held: 0,
        }
    }

    /// The driver's push and each bot's held ticks this life, as its brain
    /// counts them (`Bot::entry_held`).
    #[derive(Default)]
    struct Run {
        push: Push,
        held: BTreeMap<usize, u32>,
    }

    /// `posts::lanes`' deal: the way in while the feet stand short of
    /// [`posts::LANE_PASS`] of it and farther from the site than it.
    fn dealt(p: &Pusher) -> Option<[f32; 3]> {
        let (feet, via) = (Vec3::from(p.feet), Vec3::from(VIA));
        (feet.distance(via) >= posts::LANE_PASS && feet.distance(Vec3::from(SITE)) >= via.length())
            .then_some(VIA)
    }

    /// One tick at `tick`, each pusher's way in dealt by `deal`; the entry
    /// holds dealt, each counted on its bot as its brain does.
    fn tick_by(
        run: &mut Run,
        tick: i32,
        pushers: &[Pusher],
        deal: fn(&Pusher) -> Option<[f32; 3]>,
    ) -> Vec<Option<[f32; 3]>> {
        let pushers: Vec<Pusher> = (pushers.iter())
            .map(|p| Pusher {
                held: run.held.get(&p.slot).copied().unwrap_or(0),
                ..*p
            })
            .collect();
        let mut views: Vec<(usize, BotView)> = (pushers.iter())
            .map(|p| {
                let v = BotView {
                    lane: deal(p),
                    ..Default::default()
                };
                (p.slot, v)
            })
            .collect();
        entry_in(&mut run.push, tick * FRAME_MS, ROUND, &pushers, &mut views);
        for (s, v) in &views {
            if v.entry_hold.is_some() {
                *run.held.entry(*s).or_default() += 1;
            }
        }
        views.iter().map(|(_, v)| v.entry_hold).collect()
    }

    /// [`tick_by`] with `posts::lanes`' deal.
    fn tick(run: &mut Run, tick: i32, pushers: &[Pusher]) -> Vec<Option<[f32; 3]>> {
        tick_by(run, tick, pushers, dealt)
    }

    /// Bot 1 goes through the way at tick 1; bot 2 reaches it at tick 6
    /// and holds until its gap since bot 1's entry runs out, then goes.
    #[test]
    fn the_second_through_a_way_waits_its_gap() {
        let mut run = Run::default();
        let gap = gap_ms(2, ROUND) / FRAME_MS;
        let (lo, hi) = ENTRY_GAP_TICKS;
        assert!((lo as i32..=hi as i32).contains(&gap), "{gap}");
        tick(&mut run, 0, &[pusher(1, 1000.0), pusher(2, 1300.0)]);
        assert_eq!(
            tick(&mut run, 1, &[pusher(1, 850.0), pusher(2, 1200.0)]),
            [None, None]
        );
        for t in 2..6 {
            tick(&mut run, t, &[pusher(1, 700.0), pusher(2, 1000.0)]);
        }
        let mut held = Vec::new();
        for t in 6..hi as i32 + 20 {
            let h = tick(&mut run, t, &[pusher(1, 600.0), pusher(2, 850.0)]);
            assert_eq!(h[0], None, "the first through");
            if h[1].is_some() {
                held.push(t);
            }
        }
        assert_eq!(held, (6..1 + gap).collect::<Vec<_>>(), "gap {gap}");
        assert_eq!(
            (run.push.entries)
                .get(&(AXIS, VIA.map(f32::to_bits)))
                .map(|e| e.1),
            Some(2)
        );
    }

    /// The first through a way never holds, nor does a carrier (not free),
    /// one off the entry part, or one whose way an enemy, not a teammate,
    /// went through. A teammate whose way was dropped unpassed still
    /// enters by it.
    #[test]
    fn the_first_through_and_a_carrier_never_wait() {
        let through = |second: Pusher, first_team: i32| {
            let mut run = Run::default();
            let first = Pusher {
                team: first_team,
                ..pusher(1, 1000.0)
            };
            let at = |p: Pusher, x: f32| Pusher {
                feet: [x, 0.0, 0.0],
                ..p
            };
            tick(&mut run, 0, &[first, at(second, 1300.0)]);
            tick(&mut run, 1, &[at(first, 850.0), at(second, 1200.0)]);
            tick(&mut run, 2, &[at(first, 700.0), at(second, 1000.0)]);
            (3..10)
                .map(|t| tick(&mut run, t, &[at(first, 700.0), second])[1])
                .collect::<Vec<_>>()
        };
        let held = |v: Vec<Option<[f32; 3]>>| v.iter().any(Option::is_some);
        assert!(
            held(through(pusher(2, 850.0), AXIS)),
            "a teammate went first"
        );
        assert!(
            !held(through(
                Pusher {
                    free: false,
                    ..pusher(2, 850.0)
                },
                AXIS
            )),
            "a carrier"
        );
        assert!(
            !held(through(
                Pusher {
                    entry: false,
                    ..pusher(2, 850.0)
                },
                AXIS
            )),
            "entry off"
        );
        assert!(
            !held(through(pusher(2, 850.0), AXIS + 1)),
            "an enemy went first"
        );
        // Bot 1's way, dealt at tick 0, dropped unpassed at tick 1
        // (`posts::LANE_MS`): its pass at tick 2 is its entry still, and
        // bot 2 holds for it.
        let dropped = |p: &Pusher| if p.slot == 1 { None } else { dealt(p) };
        let mut run = Run::default();
        tick(&mut run, 0, &[pusher(1, 1000.0), pusher(2, 1300.0)]);
        tick_by(
            &mut run,
            1,
            &[pusher(1, 1000.0), pusher(2, 1200.0)],
            dropped,
        );
        tick_by(&mut run, 2, &[pusher(1, 850.0), pusher(2, 1000.0)], dropped);
        assert_eq!(
            (run.push.entries)
                .get(&(AXIS, VIA.map(f32::to_bits)))
                .map(|e| e.1),
            Some(1),
            "a dropped way's pass"
        );
        let h: Vec<_> = (3..10)
            .map(|t| tick(&mut run, t, &[pusher(1, 700.0), pusher(2, 850.0)])[1])
            .collect();
        assert!(held(h), "a teammate went first on a dropped way");
        let mut run = Run::default();
        tick(&mut run, 0, &[pusher(1, 1000.0)]);
        let h: Vec<_> = (1..10)
            .map(|t| tick(&mut run, t, &[pusher(1, 850.0)])[0])
            .collect();
        assert!(h.iter().all(Option::is_none), "the first through");
    }

    /// A hold ends the tick its bot is not free (contact, a hit, a recall),
    /// and after [`ENTRY_MOST_TICKS`] a life however long teammates keep
    /// going through, a tick off the push between included; a new life
    /// holds again.
    #[test]
    fn an_entry_hold_ends_on_contact_or_at_its_cap() {
        let start = |run: &mut Run| {
            tick(run, 0, &[pusher(1, 1000.0), pusher(2, 1300.0)]);
            tick(run, 1, &[pusher(1, 850.0), pusher(2, 1000.0)]);
            let h = tick(run, 2, &[pusher(1, 700.0), pusher(2, 850.0)]);
            assert!(h[1].is_some(), "holds");
        };
        let mut run = Run::default();
        start(&mut run);
        let h = tick(
            &mut run,
            3,
            &[
                pusher(1, 700.0),
                Pusher {
                    free: false,
                    ..pusher(2, 850.0)
                },
            ],
        );
        assert_eq!(h[1], None, "contact");
        assert!(
            tick(&mut run, 4, &[pusher(1, 700.0), pusher(2, 850.0)])[1].is_none(),
            "over"
        );
        // Teammates (entry off) go through every 10 ticks.
        let mut run = Run::default();
        start(&mut run);
        let mate = |t: i32| Pusher {
            entry: false,
            ..pusher(
                10 + (t as usize - 1) / 10,
                if t % 10 == 0 { 850.0 } else { 1000.0 },
            )
        };
        let mut held = 1;
        for t in 3..200 {
            let h = tick(&mut run, t, &[pusher(1, 700.0), pusher(2, 850.0), mate(t)]);
            held += usize::from(h[1].is_some());
        }
        assert_eq!(held, ENTRY_MOST_TICKS as usize);
        // A tick off the push (a cover guard) and a fresh pass: the life's
        // count stands.
        tick(&mut run, 200, &[pusher(1, 700.0)]);
        tick(
            &mut run,
            201,
            &[pusher(1, 700.0), pusher(2, 1000.0), mate(201)],
        );
        let h = (202..230)
            .map(|t| tick(&mut run, t, &[pusher(1, 700.0), pusher(2, 850.0), mate(t)])[1]);
        assert!(h.into_iter().all(|h| h.is_none()), "the life's cap");
        // Dead (its brain's count gone with its life) and alive again: a
        // new life's hold.
        tick(&mut run, 230, &[pusher(1, 700.0)]);
        run.held.remove(&2);
        tick(&mut run, 231, &[pusher(1, 1000.0), pusher(2, 1300.0)]);
        tick(&mut run, 232, &[pusher(1, 850.0), pusher(2, 1000.0)]);
        assert!(tick(&mut run, 233, &[pusher(1, 700.0), pusher(2, 850.0)])[1].is_some());
    }

    /// The side's sightings by the site come first, the site's posts
    /// after, each nearest the path; an old or far sighting and a post
    /// past [`PREAIM_NEAR`] are left out, and at most [`PREAIM_MOST`].
    #[test]
    fn seen_spots_come_before_map_spots() {
        let now = 100_000;
        let path = [Vec3::new(-1500.0, 0.0, 0.0), Vec3::new(-1000.0, 0.0, 0.0)];
        let seen = [
            (Vec3::new(300.0, 300.0, 40.0), now - 1000),
            (Vec3::new(-400.0, 0.0, 40.0), now - 9000),
            (Vec3::new(900.0, 0.0, 40.0), now - 1000),
            (Vec3::new(-300.0, 0.0, 40.0), now - 11_000),
        ];
        let spots = [
            Vec3::new(200.0, 0.0, 40.0),
            Vec3::new(-600.0, 100.0, 40.0),
            Vec3::new(-1300.0, 0.0, 40.0),
            Vec3::new(0.0, 500.0, 40.0),
        ];
        let got = preaim_for(Vec3::ZERO, &path, &seen, &spots, now);
        let all = [
            [-400.0, 0.0, 40.0],
            [300.0, 300.0, 40.0],
            [-600.0, 100.0, 40.0],
            [0.0, 500.0, 40.0],
            [200.0, 0.0, 40.0],
        ];
        assert_eq!(got, all[..PREAIM_MOST.min(all.len())]);
        assert!(preaim_for(Vec3::ZERO, &path, &[], &[], now).is_empty());
    }
}
