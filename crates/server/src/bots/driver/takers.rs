//! The takers' deal: per side, only so many bots take each objective its
//! mode wants, nearest first and kept while they live, and every other
//! bot holds a far post round it ([`BotView::take_part`]). Each mode's arm
//! says which bots are dealt (`Bot::hq_take`); the rest play as before.

use super::super::{BotView, TakePart, UoView, dist_sq, posts};
use super::BotWorld;
use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};

/// Takers per `hq` or `koth` radio. The script needs one; the second
/// covers him and keeps the take going when he is shot off it.
pub(crate) const HQ_TAKERS: u8 = 2;
/// Takers per CoD4 `koth` zone, whose capture runs as fast as the side
/// has bodies in it.
pub(crate) const KOTH_TAKERS: u8 = 4;
/// The least and most a bot waits after its part changes before it plays
/// the new one, ms ([`delay`]).
pub(crate) const TAKE_DELAY_MS: (i32, i32) = (200, 1000);
/// Salts the part delay apart from the other `posts::draw`s.
const TAKE_SALT: u32 = 0x7461_6b65;

/// What a side's mode asks this tick: per objective its index, point and
/// takers, and the point the others hold far posts round.
pub(crate) struct Want {
    pub objectives: Vec<(usize, [f32; 3], u8)>,
    pub post: Option<[f32; 3]>,
}

/// `hq` and CoD4 `koth`, off one bot's view of its side: a radio up that
/// is not the side's wants [`HQ_TAKERS`] ([`KOTH_TAKERS`] on `koth`), the
/// post at the radio. A radio the side holds, or none up (a `koth` zone not
/// live reads as held), wants nothing.
pub(crate) fn want_hq(view: &BotView) -> Option<Want> {
    let (at, takers) = match view.uo.as_ref()? {
        UoView::Hq(h) => (h.radio.filter(|r| !r.ours)?.at, HQ_TAKERS),
        UoView::Dom(d) if d.koth => (d.flags.first().filter(|f| !f.ours)?.site.stand, KOTH_TAKERS),
        _ => return None,
    };
    Some(Want {
        objectives: vec![(0, at, takers)],
        post: Some(at),
    })
}

/// A dealt bot's part, the ms it was dealt, and the part it plays until
/// its [`delay`] from then passes (`None`: as before).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dealt {
    slot: usize,
    part: TakePart,
    at: i32,
    was: Option<TakePart>,
}

impl Dealt {
    /// The part it plays at `now`.
    fn plays(&self, now: i32) -> Option<TakePart> {
        if now.wrapping_sub(self.at) >= delay(self.slot, self.at) {
            Some(self.part)
        } else {
            self.was
        }
    }
}

/// One side's deal: the round (`sv_serverid`) it holds, each wanted
/// objective's point last tick, and each dealt bot's part.
#[derive(Clone, Debug, Default)]
pub(crate) struct Takers {
    round: i32,
    wanted: Vec<(usize, [f32; 3])>,
    parts: Vec<Dealt>,
}

impl Takers {
    /// Drops `slot`'s part: a bot that joins in its slot starts afresh.
    pub(super) fn forget(&mut self, slot: usize) {
        self.parts.retain(|d| d.slot != slot);
    }
}

/// How long `slot` waits after a part change dealt at `at` before it plays
/// it, ms, within [`TAKE_DELAY_MS`]: a hash of the two, so a side never
/// turns at once.
fn delay(slot: usize, at: i32) -> i32 {
    let (lo, hi) = TAKE_DELAY_MS;
    lo + (posts::draw(slot, at as u32, TAKE_SALT) % (hi - lo + 1) as u64) as i32
}

/// The deal over the world: each side's bots with their mode's arm on
/// ([`takers_in`]). While none has it on nothing runs and nothing is kept.
pub(super) fn deal_takers<W: BotWorld>(w: &mut W, views: &mut [(usize, BotView)], teams: &[i32]) {
    if !w.driver().bots.values().any(|b| b.hq_take) {
        if w.driver().takers.iter().any(|k| !k.parts.is_empty()) {
            w.driver_mut().takers = Default::default();
            #[cfg(any(test, feature = "testing"))]
            w.driver_mut().takers_seen.clear();
        }
        return;
    }
    let (now, round) = (w.now(), w.server_id());
    let mut kept = std::mem::take(&mut w.driver_mut().takers);
    let bots = &w.driver().bots;
    let arm = |s: usize| bots.get(&s).is_some_and(|b| b.hq_take);
    takers_in(&mut kept, now, round, &arm, views, teams);
    #[cfg(any(test, feature = "testing"))]
    {
        w.driver_mut().takers_seen = (views.iter())
            .filter(|(_, v)| matches!(v.take_part, Some(TakePart::Taker(_))))
            .map(|(s, _)| *s)
            .collect();
    }
    w.driver_mut().takers = kept;
}

/// [`deal_takers`] past its reads of the world: per side (axis 0, allies
/// 1), its playing bots with `arm` on are dealt against the want the first
/// one's view reads ([`want_hq`]), and each one's [`BotView::take_part`]
/// set to the part it plays. A new round, or no want, clears the side.
pub(super) fn takers_in(
    kept: &mut [Takers; 2],
    now: i32,
    round: i32,
    arm: &dyn Fn(usize) -> bool,
    views: &mut [(usize, BotView)],
    teams: &[i32],
) {
    for (k, team) in kept.iter_mut().zip([TEAM_AXIS, TEAM_ALLIES]) {
        if k.round != round {
            *k = Takers {
                round,
                ..Default::default()
            };
        }
        let dealt: Vec<usize> = (0..views.len())
            .filter(|&i| {
                let (s, v) = &views[i];
                teams.get(*s) == Some(&team) && v.playing && !v.dead && arm(*s)
            })
            .collect();
        let Some(want) = dealt.first().and_then(|&i| want_hq(&views[i].1)) else {
            k.wanted.clear();
            k.parts.clear();
            continue;
        };
        let bots: Vec<(usize, [f32; 3])> = dealt
            .iter()
            .map(|&i| (views[i].0, views[i].1.origin))
            .collect();
        for (slot, part) in deal_side(k, &want, now, &bots) {
            if let Some(i) = dealt.iter().copied().find(|&i| views[i].0 == slot) {
                views[i].1.take_part = part;
            }
        }
    }
}

/// One side's deal against `want` among its dealt `bots` (slot, feet), in
/// slot order: each one's part it plays at `now`.
fn deal_side(
    k: &mut Takers,
    want: &Want,
    now: i32,
    bots: &[(usize, [f32; 3])],
) -> Vec<(usize, Option<TakePart>)> {
    // An objective still wanted where it stood last tick keeps its takers.
    let same: Vec<usize> = (want.objectives.iter())
        .filter(|(i, at, _)| k.wanted.iter().any(|w| w == &(*i, *at)))
        .map(|o| o.0)
        .collect();
    let old = std::mem::take(&mut k.parts);
    let mut parts: Vec<(usize, Option<TakePart>)> = bots.iter().map(|b| (b.0, None)).collect();
    for (slot, part) in parts.iter_mut() {
        *part = (old.iter())
            .find(|d| d.slot == *slot)
            .map(|d| d.part)
            .filter(|p| matches!(p, TakePart::Taker(i) if same.contains(i)));
    }
    for &(i, at, n) in &want.objectives {
        let have = (parts.iter())
            .filter(|p| p.1 == Some(TakePart::Taker(i)))
            .count();
        let mut free: Vec<(f32, usize, usize)> = (bots.iter().enumerate())
            .filter(|(j, _)| !matches!(parts[*j].1, Some(TakePart::Taker(_))))
            .map(|(j, b)| (dist_sq(b.1, at), b.0, j))
            .collect();
        free.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for &(_, _, j) in free.iter().take((n as usize).saturating_sub(have)) {
            parts[j].1 = Some(TakePart::Taker(i));
        }
    }
    let mut out = Vec::with_capacity(parts.len());
    for (slot, part) in parts {
        let part = part.or(want.post.map(TakePart::Post));
        let was = old.iter().find(|d| d.slot == slot);
        let d = match (part, was) {
            (None, _) => {
                out.push((slot, None));
                continue;
            }
            (Some(p), Some(d)) if d.part == p => *d,
            (Some(p), _) => Dealt {
                slot,
                part: p,
                at: now,
                was: was.and_then(|d| d.plays(now)),
            },
        };
        out.push((slot, d.plays(now)));
        k.parts.push(d);
    }
    k.wanted = (want.objectives.iter()).map(|o| (o.0, o.1)).collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::{DomFlagView, DomView, HqRadioView, HqView, SiteView};

    const AXIS: i32 = TEAM_AXIS;
    const ALLIES: i32 = TEAM_ALLIES;
    const RADIO: [f32; 3] = [0.0; 3];
    /// Past every part's delay from a change at 0.
    const LATE: i32 = TAKE_DELAY_MS.1;

    /// A playing bot at `x` along the x axis, an `hq` radio at `radio`.
    fn hq(x: f32, radio: [f32; 3], ours: bool) -> BotView {
        BotView {
            origin: [x, 0.0, 0.0],
            playing: true,
            uo: Some(UoView::Hq(HqView {
                radio: Some(HqRadioView {
                    at: radio,
                    radius: 120.0,
                    height: 60.0,
                    stand: radio,
                    ours,
                    losing: false,
                }),
                next: None,
                rank: 0,
            })),
            ..Default::default()
        }
    }

    /// Axis bots in slots 1.. at these distances from the radio.
    fn side(xs: &[f32]) -> (Vec<(usize, BotView)>, Vec<i32>) {
        let views = (xs.iter().enumerate())
            .map(|(i, x)| (i + 1, hq(*x, RADIO, false)))
            .collect();
        let mut teams = vec![0];
        teams.extend(xs.iter().map(|_| AXIS));
        (views, teams)
    }

    /// One tick at `now` in round 1, every bot's arm on: each slot's part.
    fn tick(
        kept: &mut [Takers; 2],
        now: i32,
        views: &mut [(usize, BotView)],
        teams: &[i32],
    ) -> Vec<(usize, Option<TakePart>)> {
        tick_in(kept, now, 1, &|_| true, views, teams)
    }

    fn tick_in(
        kept: &mut [Takers; 2],
        now: i32,
        round: i32,
        arm: &dyn Fn(usize) -> bool,
        views: &mut [(usize, BotView)],
        teams: &[i32],
    ) -> Vec<(usize, Option<TakePart>)> {
        for (_, v) in views.iter_mut() {
            v.take_part = None;
        }
        takers_in(kept, now, round, arm, views, teams);
        views.iter().map(|(s, v)| (*s, v.take_part)).collect()
    }

    const TAKE: Option<TakePart> = Some(TakePart::Taker(0));
    const POST: Option<TakePart> = Some(TakePart::Post(RADIO));

    #[test]
    fn two_nearest_bots_take_the_radio_and_the_rest_hold_posts() {
        let (mut views, mut teams) = side(&[300.0, 100.0, 400.0, 200.0]);
        // A lone allies bot far off takes for its own side.
        views.push((5, hq(900.0, RADIO, false)));
        teams.push(ALLIES);
        let mut kept = <[Takers; 2]>::default();
        let first = tick(&mut kept, 0, &mut views, &teams);
        assert!(first.iter().all(|p| p.1.is_none()), "each waits its delay");
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![(1, POST), (2, TAKE), (3, POST), (4, TAKE), (5, TAKE)]
        );
    }

    #[test]
    fn a_taker_is_kept_while_it_lives() {
        let (mut views, teams) = side(&[300.0, 100.0, 400.0, 200.0]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        let dealt = tick(&mut kept, LATE, &mut views, &teams);
        views[2].1.origin = [10.0, 0.0, 0.0];
        assert_eq!(tick(&mut kept, LATE + 50, &mut views, &teams), dealt);
    }

    #[test]
    fn a_taker_that_dies_is_replaced_by_the_next_nearest() {
        let (mut views, teams) = side(&[300.0, 100.0, 400.0, 200.0]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        tick(&mut kept, LATE, &mut views, &teams);
        views[1].1.dead = true;
        let t = 2000;
        tick(&mut kept, t, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, t + LATE, &mut views, &teams),
            vec![(1, TAKE), (2, None), (3, POST), (4, TAKE)]
        );
        // Back from the dead it holds a post: the takers are kept.
        views[1].1.dead = false;
        let t = 5000;
        tick(&mut kept, t, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, t + LATE, &mut views, &teams),
            vec![(1, TAKE), (2, POST), (3, POST), (4, TAKE)]
        );
    }

    #[test]
    fn a_new_part_waits_its_hashed_delay() {
        let (mut views, teams) = side(&[300.0, 100.0, 400.0, 200.0]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        tick(&mut kept, LATE, &mut views, &teams);
        // Slot 2 dies at t: slot 1 turns from its post to the radio.
        views[1].1.dead = true;
        let t = 2000;
        let d = delay(1, t);
        assert!((TAKE_DELAY_MS.0..=TAKE_DELAY_MS.1).contains(&d));
        assert_eq!(tick(&mut kept, t, &mut views, &teams)[0], (1, POST));
        assert_eq!(tick(&mut kept, t + d - 1, &mut views, &teams)[0], (1, POST));
        assert_eq!(tick(&mut kept, t + d, &mut views, &teams)[0], (1, TAKE));
    }

    #[test]
    fn two_bots_change_parts_on_different_ticks() {
        let differ = (0..100usize)
            .filter(|&s| {
                let t = 1000 + 50 * s as i32;
                delay(2 * s, t) / 50 != delay(2 * s + 1, t) / 50
            })
            .count();
        assert!(differ >= 85, "{differ} of 100 pairs differ");
    }

    #[test]
    fn fewer_bots_than_takers_all_take() {
        let want = Want {
            objectives: vec![(0, RADIO, 3)],
            post: Some(RADIO),
        };
        let mut k = Takers::default();
        let bots = [(1, [100.0, 0.0, 0.0]), (2, [200.0, 0.0, 0.0])];
        deal_side(&mut k, &want, 0, &bots);
        assert_eq!(
            deal_side(&mut k, &want, LATE, &bots),
            vec![(1, TAKE), (2, TAKE)]
        );
    }

    #[test]
    fn a_lone_bot_takes() {
        let (mut views, teams) = side(&[700.0]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(tick(&mut kept, LATE, &mut views, &teams), vec![(1, TAKE)]);
    }

    #[test]
    fn a_held_radio_deals_nothing() {
        let (mut views, teams) = side(&[300.0, 100.0, 400.0]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        tick(&mut kept, LATE, &mut views, &teams);
        for (_, v) in views.iter_mut() {
            *v = hq(v.origin[0], RADIO, true);
        }
        let held = tick(&mut kept, 2000, &mut views, &teams);
        assert!(held.iter().all(|p| p.1.is_none()), "{held:?}");
        // Lost again: a fresh deal, each part after its delay.
        for (_, v) in views.iter_mut() {
            *v = hq(v.origin[0], RADIO, false);
        }
        let lost = tick(&mut kept, 3000, &mut views, &teams);
        assert!(lost.iter().all(|p| p.1.is_none()), "{lost:?}");
    }

    #[test]
    fn a_moved_radio_redeals() {
        let (mut views, teams) = side(&[100.0, 200.0, 1000.0, 1100.0]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        tick(&mut kept, LATE, &mut views, &teams);
        let moved = [1050.0, 0.0, 0.0];
        for (_, v) in views.iter_mut() {
            *v = hq(v.origin[0], moved, false);
        }
        let t = 2000;
        tick(&mut kept, t, &mut views, &teams);
        let post = Some(TakePart::Post(moved));
        assert_eq!(
            tick(&mut kept, t + LATE, &mut views, &teams),
            vec![(1, post), (2, post), (3, TAKE), (4, TAKE)]
        );
    }

    #[test]
    fn a_restart_clears_the_deal() {
        let (mut views, teams) = side(&[300.0, 100.0, 400.0]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        tick(&mut kept, LATE, &mut views, &teams);
        let t = 2000;
        let fresh = tick_in(&mut kept, t, 2, &|_| true, &mut views, &teams);
        assert!(fresh.iter().all(|p| p.1.is_none()), "{fresh:?}");
        assert_eq!(
            tick_in(&mut kept, t + LATE, 2, &|_| true, &mut views, &teams),
            vec![(1, TAKE), (2, TAKE), (3, POST)]
        );
    }

    #[test]
    fn humans_and_arm_off_bots_are_not_dealt() {
        // Slot 2, nearest, has its arm off (or is a human).
        let (mut views, teams) = side(&[300.0, 100.0, 400.0, 200.0]);
        let mut kept = <[Takers; 2]>::default();
        let arm = |s: usize| s != 2;
        tick_in(&mut kept, 0, 1, &arm, &mut views, &teams);
        assert_eq!(
            tick_in(&mut kept, LATE, 1, &arm, &mut views, &teams),
            vec![(1, TAKE), (2, None), (3, POST), (4, TAKE)]
        );
    }

    #[test]
    fn koth_reads_as_a_radio_and_dom_does_not() {
        let stand = [200.0, 100.0, 0.0];
        let zone = |koth: bool, ours: bool| BotView {
            playing: true,
            uo: Some(UoView::Dom(DomView {
                flags: vec![DomFlagView {
                    site: SiteView {
                        mins: [0.0; 3],
                        maxs: [400.0, 200.0, 128.0],
                        stand,
                    },
                    ours,
                    contested: false,
                    losing: false,
                }],
                rank: 0,
                koth,
            })),
            ..Default::default()
        };
        let w = want_hq(&zone(true, false)).expect("koth's radio up, not ours");
        assert_eq!(
            (w.objectives, w.post),
            (vec![(0, stand, KOTH_TAKERS)], Some(stand))
        );
        assert!(want_hq(&zone(true, true)).is_none(), "held, or not up");
        assert!(want_hq(&zone(false, false)).is_none(), "a dom flag");
    }
}
