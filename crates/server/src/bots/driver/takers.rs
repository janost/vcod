//! The takers' deal: per side, only so many bots take each objective its
//! mode wants, nearest first and kept while they live, and the others hold
//! posts round it (far, but in a `bas` charge's room), in `dom` and a `bas`
//! plant only so many a point ([`BotView::take_part`]). Each mode's arm says
//! which bots are dealt (`Bot::hq_take`, `Bot::dom_take`, `Bot::ctf_take`,
//! `Bot::sab_take`, `Bot::bas_take`); the rest play as before.

use super::super::objective::{BAS_DEFUSE_NEAR, BAS_DEFUSE_TICKS};
use super::super::{BotView, ObjRole, TakePart, UoView, dist_sq, posts};
use super::BotWorld;
use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};

/// Takers per `hq` or `koth` radio. The script needs one; the second
/// covers him and keeps the take going when he is shot off it.
pub(crate) const HQ_TAKERS: u8 = 2;
/// Takers per CoD4 `koth` zone, whose capture runs as fast as the side
/// has bodies in it.
pub(crate) const KOTH_TAKERS: u8 = 4;
/// The most posts round one `dom` point; the side's bots past the takers
/// and the posts occupy as before.
pub(crate) const DOM_POST_CAP: u8 = 2;
const _: () = assert!(DOM_POST_CAP > 0);
/// Takers of the other side's `ctf` flag, at home or lying out.
pub(crate) const CTF_TAKERS: u8 = 2;
/// Escorts of CoD4 `sab`'s bomb carrier, who plants alone.
pub(crate) const SAB_ESCORTS: u8 = 1;
/// The most posts round the `sab` site; the side's bots past the escort
/// and the posts play as before, on the site's stand.
pub(crate) const SAB_POST_CAP: u8 = 1;
const _: () = assert!(SAB_POST_CAP > 0);
/// The least and most a bot waits after its part changes before it plays
/// the new one, ms ([`delay`]).
pub(crate) const TAKE_DELAY_MS: (i32, i32) = (200, 1000);
/// Salts the part delay apart from the other `posts::draw`s.
const TAKE_SALT: u32 = 0x7461_6b65;

/// What a side's mode asks this tick: per objective its index, point and
/// takers, in the order they are filled, and the points the others hold far
/// posts round, the first `urgent` of them filled first (none: the others
/// play as before). Uncapped (`hq`'s one point), every other bot takes the
/// first. Capped, a post is kept while its point is still wanted and under
/// `post_cap`, and the vacancies are filled by rank, the urgent points to
/// the cap first, then the rest round-robin; those left over play as
/// before. `carried`: the objectives are a carrier's feet, which move, so
/// one still wanted keeps its takers wherever it stands.
pub(crate) struct Want {
    pub objectives: Vec<(usize, [f32; 3], u8)>,
    pub posts: Vec<[f32; 3]>,
    pub urgent: usize,
    pub post_cap: Option<u8>,
    pub carried: bool,
}

/// The mode a side's takers are dealt for: it picks the arm and the want.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TakeMode {
    /// `hq`, and CoD4 `koth`'s zone played as a radio ([`want_hq`]).
    Hq,
    /// `dom`'s flags ([`want_dom`]).
    Dom,
    /// `ctf`'s other flag ([`want_ctf`]).
    Ctf,
    /// CoD4 `sab`'s bomb carrier ([`want_sab`]).
    Sab,
    /// `bas`'s charges ([`want_bas`]).
    Bas,
}

impl TakeMode {
    fn of(view: &BotView) -> Option<Self> {
        if view.sd.as_ref().is_some_and(|sd| sd.sab) {
            return Some(Self::Sab);
        }
        match view.uo.as_ref()? {
            UoView::Hq(_) => Some(Self::Hq),
            UoView::Dom(d) if d.koth => Some(Self::Hq),
            UoView::Dom(_) => Some(Self::Dom),
            UoView::Ctf(_) => Some(Self::Ctf),
            UoView::Bas(_) => Some(Self::Bas),
        }
    }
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
        posts: vec![at],
        urgent: 0,
        post_cap: None,
        carried: false,
    })
}

/// `dom` (not `koth`), off one bot's view of its side and the feet of its
/// dealt bots `side`: each flag the side does not hold wants `takers`
/// (the engine's [`BotWorld::DOM_TAKERS`]), the flag nearest any of `side`
/// first, so a small side takes the near flags. The posts, [`DOM_POST_CAP`] each: the held flags
/// shown `losing` first, then the other held flags; with none held, the
/// wanted flag nearest the side. Every flag held wants nothing.
pub(crate) fn want_dom(view: &BotView, side: &[[f32; 3]], takers: u8) -> Option<Want> {
    let d = match view.uo.as_ref()? {
        UoView::Dom(d) if !d.koth => d,
        _ => return None,
    };
    let near = |at: [f32; 3]| (side.iter()).fold(f32::INFINITY, |m, b| m.min(dist_sq(*b, at)));
    let mut open: Vec<(f32, usize)> = (d.flags.iter().enumerate())
        .filter(|(_, f)| !f.ours)
        .map(|(i, f)| (near(f.site.stand), i))
        .collect();
    open.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let first = open.first()?.1;
    let held = |losing: bool| (d.flags.iter()).filter(move |f| f.ours && f.losing == losing);
    let urgent = held(true).count();
    let mut posts: Vec<[f32; 3]> = held(true)
        .chain(held(false))
        .map(|f| f.site.stand)
        .collect();
    if posts.is_empty() {
        posts = vec![d.flags[first].site.stand];
    }
    Some(Want {
        objectives: (open.iter())
            .map(|&(_, i)| (i, d.flags[i].site.stand, takers))
            .collect(),
        posts,
        urgent,
        post_cap: Some(DOM_POST_CAP),
        carried: false,
    })
}

/// `ctf`, off one bot's view of its side: the other side's flag at home or
/// lying out, carried by nobody on the side, wants [`CTF_TAKERS`], the post
/// at the flag. A flag the side carries wants nothing.
pub(crate) fn want_ctf(view: &BotView) -> Option<Want> {
    let UoView::Ctf(c) = view.uo.as_ref()? else {
        return None;
    };
    if c.theirs.carried {
        return None;
    }
    let at = c.theirs.home.or(c.theirs.dropped)?.stand;
    Some(Want {
        objectives: vec![(0, at, CTF_TAKERS)],
        posts: vec![at],
        urgent: 0,
        post_cap: None,
        carried: false,
    })
}

/// CoD4 `sab`, off one bot's view of its side: a teammate carrying the
/// bomb wants [`SAB_ESCORTS`] at his feet, [`SAB_POST_CAP`] posts at the
/// site he plants at (`sab` has one a side). No teammate carrying, or the
/// bomb down, wants nothing.
pub(crate) fn want_sab(view: &BotView) -> Option<Want> {
    let sd = (view.sd.as_ref())
        .filter(|sd| sd.sab && sd.role == ObjRole::Attack && sd.bomb.is_none())?;
    let at = sd.key?.carrier?;
    Some(Want {
        objectives: vec![(0, at, SAB_ESCORTS)],
        posts: vec![sd.sites.first()?.stand],
        urgent: 0,
        post_cap: Some(SAB_POST_CAP),
        carried: true,
    })
}

/// Takers of a `bas` charge: one plants or defuses it.
pub(crate) const BAS_TAKERS: u8 = 1;
/// The most posts round a `bas` charge to plant; the attack half past
/// the planter and the posts plays as before.
pub(crate) const BAS_POST_CAP: u8 = 2;
const _: () = assert!(BAS_POST_CAP > 0);

/// What a `bas` side's deal is for, by base index in the view: a charge
/// ticking on one of its bases that a defuse can still beat, else each
/// base of the other side breached with no charge, at their charge spots.
enum BasCase {
    Defuse(usize, [f32; 3]),
    Plant(Vec<(usize, [f32; 3])>),
}

/// [`BasCase`] off one bot's view of its side. A defuse beats the charge
/// with its hold and a second to settle left, the run aside
/// (`Bot::uo_target`'s `fits` adds each bot's).
fn bas_case(view: &BotView) -> Option<BasCase> {
    let Some(UoView::Bas(b)) = view.uo.as_ref() else {
        return None;
    };
    let hold = BAS_DEFUSE_TICKS as f32 / 20.0 + 1.0;
    let ticking = (b.bases.iter().enumerate()).find_map(|(i, x)| {
        let c = x.charge.filter(|_| x.ours && x.planted)?;
        x.blows_in.is_none_or(|s| s > hold).then_some((i, c.origin))
    });
    if let Some((i, at)) = ticking {
        return Some(BasCase::Defuse(i, at));
    }
    let bare: Vec<(usize, [f32; 3])> = (b.bases.iter().enumerate())
        .filter(|(_, x)| !x.ours && x.breached && !x.planted)
        .filter_map(|(i, x)| Some((i, x.charge?.origin)))
        .collect();
    (!bare.is_empty()).then_some(BasCase::Plant(bare))
}

/// `bas`, off one bot's view of its side: a charge ticking on one of its
/// bases that a defuse can still beat wants [`BAS_TAKERS`], every other
/// dealt bot posted in its room; else each base of the other side breached
/// with no charge wants [`BAS_TAKERS`] to plant, [`BAS_POST_CAP`] posts in
/// each one's room. Neither wants nothing.
pub(crate) fn want_bas(view: &BotView) -> Option<Want> {
    let (bases, post_cap) = match bas_case(view)? {
        BasCase::Defuse(i, at) => (vec![(i, at)], None),
        BasCase::Plant(bare) => (bare, Some(BAS_POST_CAP)),
    };
    Some(Want {
        objectives: (bases.iter()).map(|&(i, at)| (i, at, BAS_TAKERS)).collect(),
        posts: bases.iter().map(|b| b.1).collect(),
        urgent: 0,
        post_cap,
        carried: false,
    })
}

/// Whether `takers_in` may deal a bot its mode's arm is on for: on `ctf`
/// only the attack half (even ranks, as `uo_target` deals them), and not
/// one `ctf::deal_take` gave a watch this tick; on a key bomb neither its
/// carrier nor the one sent to take it lying; on `bas` those `uo_target`
/// sends at the charge: for a defuse the defend half, any bot near it, or
/// all with none of the other side's bases left, and for a plant the
/// attack half.
fn dealable(v: &BotView) -> bool {
    if let Some(k) = v.sd.as_ref().and_then(|sd| sd.key) {
        return !k.mine && k.fetch.is_none();
    }
    match v.uo.as_ref() {
        Some(UoView::Ctf(c)) => c.rank % 2 == 0 && c.watch.is_none(),
        Some(UoView::Bas(b)) => match bas_case(v) {
            Some(BasCase::Defuse(_, at)) => {
                b.rank % 2 == 1
                    || dist_sq(v.origin, at) < BAS_DEFUSE_NEAR * BAS_DEFUSE_NEAR
                    || b.bases.iter().all(|x| x.ours)
            }
            Some(BasCase::Plant(_)) => b.rank % 2 == 0,
            None => false,
        },
        _ => true,
    }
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
/// objective's point last tick, each dealt bot's part, and the bots sent
/// off last tick with a lead (`ctf::deal_escort`) or a hunt (`deal_hunt`),
/// both dealt after the takers ([`sent_in`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct Takers {
    round: i32,
    wanted: Vec<(usize, [f32; 3])>,
    parts: Vec<Dealt>,
    sent: Vec<usize>,
}

impl Takers {
    /// Drops `slot`'s part: a bot that joins in its slot starts afresh.
    pub(super) fn forget(&mut self, slot: usize) {
        self.parts.retain(|d| d.slot != slot);
        self.sent.retain(|s| *s != slot);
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
    if !w
        .driver()
        .bots
        .values()
        .any(|b| b.hq_take || b.dom_take || b.ctf_take || b.sab_take || b.bas_take)
    {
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
    let arm = |s: usize, m: TakeMode| {
        bots.get(&s).is_some_and(|b| match m {
            TakeMode::Hq => b.hq_take,
            TakeMode::Dom => b.dom_take,
            TakeMode::Ctf => b.ctf_take,
            TakeMode::Sab => b.sab_take,
            TakeMode::Bas => b.bas_take,
        })
    };
    takers_in(&mut kept, now, round, &arm, W::DOM_TAKERS, views, teams);
    #[cfg(any(test, feature = "testing"))]
    {
        w.driver_mut().takers_seen = (views.iter())
            .filter(|(_, v)| matches!(v.take_part, Some(TakePart::Taker(_))))
            .map(|(s, _)| *s)
            .collect();
    }
    w.driver_mut().takers = kept;
}

/// Keeps, per side, the bots given a `ctf` lead or hunt this tick, for the
/// next tick's deal ([`sent_in`]); while no bot has `Bot::ctf_take` on,
/// nothing.
pub(super) fn note_sent<W: BotWorld>(w: &mut W, views: &[(usize, BotView)], teams: &[i32]) {
    if w.driver().bots.values().any(|b| b.ctf_take) {
        sent_in(&mut w.driver_mut().takers, views, teams);
    }
}

/// [`note_sent`] past its reads of the world.
fn sent_in(kept: &mut [Takers; 2], views: &[(usize, BotView)], teams: &[i32]) {
    for (k, team) in kept.iter_mut().zip([TEAM_AXIS, TEAM_ALLIES]) {
        k.sent = (views.iter())
            .filter(|(s, v)| {
                teams.get(*s) == Some(&team)
                    && matches!(v.uo.as_ref(), Some(UoView::Ctf(c))
                        if c.lead.is_some() || c.hunt.is_some())
            })
            .map(|(s, _)| *s)
            .collect();
    }
}

/// [`deal_takers`] past its reads of the world: per side (axis 0, allies
/// 1), its playing bots with `arm` on for their view's [`TakeMode`] that it
/// may deal ([`dealable`]), less those sent off last tick ([`sent_in`]),
/// are dealt against the want the first one's view reads ([`want_hq`],
/// [`want_dom`] with `dom_takers` a flag, [`want_ctf`], [`want_sab`],
/// [`want_bas`]), and each one's
/// [`BotView::take_part`] set to the part it plays. A new round, or no
/// want, clears the side.
pub(super) fn takers_in(
    kept: &mut [Takers; 2],
    now: i32,
    round: i32,
    arm: &dyn Fn(usize, TakeMode) -> bool,
    dom_takers: u8,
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
                teams.get(*s) == Some(&team)
                    && v.playing
                    && !v.dead
                    && TakeMode::of(v).is_some_and(|m| arm(*s, m))
                    && dealable(v)
                    && !k.sent.contains(s)
            })
            .collect();
        let feet: Vec<[f32; 3]> = dealt.iter().map(|&i| views[i].1.origin).collect();
        let want = dealt.first().and_then(|&i| {
            let v = &views[i].1;
            match TakeMode::of(v)? {
                TakeMode::Hq => want_hq(v),
                TakeMode::Dom => want_dom(v, &feet, dom_takers),
                TakeMode::Ctf => want_ctf(v),
                TakeMode::Sab => want_sab(v),
                TakeMode::Bas => want_bas(v),
            }
        });
        let Some(want) = want else {
            k.wanted.clear();
            k.parts.clear();
            continue;
        };
        let bots: Vec<Dealable> = (dealt.iter())
            .map(|&i| {
                let (slot, v) = &views[i];
                let rank = v.uo.as_ref().map_or(0, |u| u.rank());
                (*slot, v.origin, rank)
            })
            .collect();
        for (slot, part) in deal_side(k, &want, now, &bots) {
            if let Some(i) = dealt.iter().copied().find(|&i| views[i].0 == slot) {
                views[i].1.take_part = part;
            }
        }
    }
}

/// A dealt bot: its slot, feet and rank on its side.
type Dealable = (usize, [f32; 3], usize);

/// One side's deal against `want` among its dealt `bots`, in slot order:
/// each one's part it plays at `now`.
fn deal_side(
    k: &mut Takers,
    want: &Want,
    now: i32,
    bots: &[Dealable],
) -> Vec<(usize, Option<TakePart>)> {
    // An objective still wanted where it stood last tick, or carried
    // anywhere, keeps its takers.
    let same: Vec<usize> = (want.objectives.iter())
        .filter(|(i, at, _)| (k.wanted.iter()).any(|w| w.0 == *i && (want.carried || w.1 == *at)))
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
    // The others, in rank order (slot on ties), to the posts.
    let mut others: Vec<usize> = (0..parts.len()).filter(|&j| parts[j].1.is_none()).collect();
    others.sort_by_key(|&j| (bots[j].2, bots[j].0));
    match want.post_cap {
        None => {
            for &j in &others {
                parts[j].1 = want.posts.first().copied().map(TakePart::Post);
            }
        }
        Some(cap) => {
            let mut held = vec![0u8; want.posts.len()];
            // A post still wanted and under the cap is kept.
            others.retain(|&j| {
                let kept = (old.iter().find(|d| d.slot == bots[j].0))
                    .and_then(|d| match d.part {
                        TakePart::Post(at) => want.posts.iter().position(|p| *p == at),
                        TakePart::Taker(_) => None,
                    })
                    .filter(|&p| held[p] < cap);
                if let Some(p) = kept {
                    held[p] += 1;
                    parts[j].1 = Some(TakePart::Post(want.posts[p]));
                }
                kept.is_none()
            });
            // The vacancies by rank: the urgent points to the cap first,
            // then the rest a level at a time.
            let mut free = others.into_iter();
            let urgent = want.urgent.min(want.posts.len());
            'fill: for points in [0..urgent, urgent..want.posts.len()] {
                for level in 1..=cap {
                    for p in points.clone() {
                        if held[p] < level {
                            let Some(j) = free.next() else { break 'fill };
                            held[p] += 1;
                            parts[j].1 = Some(TakePart::Post(want.posts[p]));
                        }
                    }
                }
            }
        }
    }
    for (slot, part) in parts {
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
    use crate::bots::{
        BasBaseView, BasView, BombView, CtfFlagView, CtfView, DomFlagView, DomView, GuardPost,
        HqRadioView, HqView, KeyBomb, SdView, SiteView,
    };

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

    /// UO's `dom` takers a flag.
    const DOM_TAKERS: u8 = <crate::server::Server as BotWorld>::DOM_TAKERS;

    /// One tick at `now` in round 1, every bot's arm on: each slot's part.
    fn tick(
        kept: &mut [Takers; 2],
        now: i32,
        views: &mut [(usize, BotView)],
        teams: &[i32],
    ) -> Vec<(usize, Option<TakePart>)> {
        tick_n(kept, now, DOM_TAKERS, views, teams)
    }

    /// [`tick`] with `dom_takers` a `dom` flag.
    fn tick_n(
        kept: &mut [Takers; 2],
        now: i32,
        dom_takers: u8,
        views: &mut [(usize, BotView)],
        teams: &[i32],
    ) -> Vec<(usize, Option<TakePart>)> {
        for (_, v) in views.iter_mut() {
            v.take_part = None;
        }
        takers_in(kept, now, 1, &|_, _| true, dom_takers, views, teams);
        views.iter().map(|(s, v)| (*s, v.take_part)).collect()
    }

    fn tick_in(
        kept: &mut [Takers; 2],
        now: i32,
        round: i32,
        arm: &dyn Fn(usize, TakeMode) -> bool,
        views: &mut [(usize, BotView)],
        teams: &[i32],
    ) -> Vec<(usize, Option<TakePart>)> {
        for (_, v) in views.iter_mut() {
            v.take_part = None;
        }
        takers_in(kept, now, round, arm, DOM_TAKERS, views, teams);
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
            posts: vec![RADIO],
            urgent: 0,
            post_cap: None,
            carried: false,
        };
        let mut k = Takers::default();
        let bots = [(1, [100.0, 0.0, 0.0], 0), (2, [200.0, 0.0, 0.0], 1)];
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
        let fresh = tick_in(&mut kept, t, 2, &|_, _| true, &mut views, &teams);
        assert!(fresh.iter().all(|p| p.1.is_none()), "{fresh:?}");
        assert_eq!(
            tick_in(&mut kept, t + LATE, 2, &|_, _| true, &mut views, &teams),
            vec![(1, TAKE), (2, TAKE), (3, POST)]
        );
    }

    #[test]
    fn humans_and_arm_off_bots_are_not_dealt() {
        // Slot 2, nearest, has its arm off (or is a human).
        let (mut views, teams) = side(&[300.0, 100.0, 400.0, 200.0]);
        let mut kept = <[Takers; 2]>::default();
        let arm = |s: usize, _| s != 2;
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
            (w.objectives, w.posts),
            (vec![(0, stand, KOTH_TAKERS)], vec![stand])
        );
        assert!(want_hq(&zone(true, true)).is_none(), "held, or not up");
        assert!(want_hq(&zone(false, false)).is_none(), "a dom flag");
    }

    /// `dom` flag `i`'s stand, along the x axis 1000 apart.
    fn flag(i: usize) -> [f32; 3] {
        [1000.0 * i as f32, 0.0, 0.0]
    }

    /// A playing bot at `x` of this `rank`, `dom` flags (ours, losing) at
    /// [`flag`]'s points.
    fn dom(x: f32, rank: usize, flags: &[(bool, bool)], koth: bool) -> BotView {
        let flags = (flags.iter().enumerate())
            .map(|(i, &(ours, losing))| {
                let at = flag(i);
                DomFlagView {
                    site: SiteView {
                        mins: [at[0] - 100.0, -100.0, 0.0],
                        maxs: [at[0] + 100.0, 100.0, 128.0],
                        stand: at,
                    },
                    ours,
                    contested: false,
                    losing,
                }
            })
            .collect();
        BotView {
            origin: [x, 0.0, 0.0],
            playing: true,
            uo: Some(UoView::Dom(DomView { flags, rank, koth })),
            ..Default::default()
        }
    }

    /// Axis bots in slots 1.. at these x, ranked in slot order, over these
    /// flags.
    fn dom_side(xs: &[f32], flags: &[(bool, bool)]) -> (Vec<(usize, BotView)>, Vec<i32>) {
        let views = (xs.iter().enumerate())
            .map(|(i, x)| (i + 1, dom(*x, i, flags, false)))
            .collect();
        let mut teams = vec![0];
        teams.extend(xs.iter().map(|_| AXIS));
        (views, teams)
    }

    /// Each view's flags set to `flags`.
    fn set_flags(views: &mut [(usize, BotView)], flags: &[(bool, bool)]) {
        for (_, v) in views.iter_mut() {
            let Some(UoView::Dom(d)) = v.uo.as_ref() else {
                unreachable!()
            };
            *v = dom(v.origin[0], d.rank, flags, d.koth);
        }
    }

    const OPEN: (bool, bool) = (false, false);
    const HELD: (bool, bool) = (true, false);
    const LOSING: (bool, bool) = (true, true);

    fn taker(i: usize) -> Option<TakePart> {
        Some(TakePart::Taker(i))
    }

    fn post(i: usize) -> Option<TakePart> {
        Some(TakePart::Post(flag(i)))
    }

    #[test]
    fn two_takers_per_open_flag_nearest_first() {
        let flags = [OPEN; 3];
        // The nearest flag to any bot of the side first.
        let w = want_dom(
            &dom(0.0, 0, &flags, false),
            &[[2100.0, 0.0, 0.0]],
            DOM_TAKERS,
        )
        .unwrap();
        let order: Vec<(usize, u8)> = w.objectives.iter().map(|o| (o.0, o.2)).collect();
        assert_eq!(order, [(2, DOM_TAKERS), (1, DOM_TAKERS), (0, DOM_TAKERS)]);
        let xs = [2100.0, 1900.0, 50.0, -40.0, 1100.0, 950.0, 2500.0];
        let (mut views, teams) = dom_side(&xs, &flags);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![
                (1, taker(2)),
                (2, taker(2)),
                (3, taker(0)),
                (4, taker(0)),
                (5, taker(1)),
                (6, taker(1)),
                (7, post(0)),
            ]
        );
    }

    #[test]
    fn a_small_side_takes_the_near_flags() {
        // Flag 1 is 50 off the side, flag 2 100, flag 0 950.
        let (mut views, teams) = dom_side(&[1900.0, 2200.0, 950.0], &[OPEN; 3]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![(1, taker(1)), (2, taker(2)), (3, taker(1))]
        );
    }

    #[test]
    fn the_rest_guard_a_losing_flag_first() {
        let losing = [HELD, LOSING, OPEN];
        let (mut views, teams) = dom_side(&[1900.0, 2100.0, 0.0, 100.0, 1000.0], &losing);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![
                (1, taker(2)),
                (2, taker(2)),
                (3, post(1)),
                (4, post(1)),
                (5, post(0))
            ]
        );
        // Not losing any more: each keeps its post, still wanted and
        // under the cap.
        set_flags(&mut views, &[HELD, HELD, OPEN]);
        let t = 2000;
        tick(&mut kept, t, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, t + LATE, &mut views, &teams),
            vec![
                (1, taker(2)),
                (2, taker(2)),
                (3, post(1)),
                (4, post(1)),
                (5, post(0))
            ]
        );
    }

    #[test]
    fn two_posters_with_two_held_flags_go_one_to_each() {
        let (mut views, teams) = dom_side(&[2000.0, 2050.0, 100.0, 200.0], &[HELD, HELD, OPEN]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![(1, taker(2)), (2, taker(2)), (3, post(0)), (4, post(1))]
        );
    }

    #[test]
    fn a_death_below_a_poster_leaves_its_post() {
        let xs = [2000.0, 2050.0, 100.0, 200.0, 300.0, 400.0, 500.0];
        let (mut views, teams) = dom_side(&xs, &[HELD, HELD, OPEN]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![
                (1, taker(2)),
                (2, taker(2)),
                (3, post(0)),
                (4, post(1)),
                (5, post(0)),
                (6, post(1)),
                (7, None)
            ]
        );
        // Slot 3, the lowest-ranked poster, dies: the others keep their
        // posts and slot 7 fills its place.
        views[2].1.dead = true;
        let t = 2000;
        tick(&mut kept, t, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, t + LATE, &mut views, &teams),
            vec![
                (1, taker(2)),
                (2, taker(2)),
                (3, None),
                (4, post(1)),
                (5, post(0)),
                (6, post(1)),
                (7, post(0))
            ]
        );
    }

    #[test]
    fn with_nothing_held_the_rest_cover_the_nearest_open_flag() {
        let xs = [1100.0, 1200.0, 1300.0, 1400.0, 1500.0];
        let (mut views, teams) = dom_side(&xs, &[OPEN; 2]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![
                (1, taker(1)),
                (2, taker(1)),
                (3, taker(0)),
                (4, taker(0)),
                (5, post(1))
            ]
        );
    }

    #[test]
    fn a_flag_taken_redeals_its_takers() {
        let (mut views, teams) = dom_side(&[0.0, 100.0, 1000.0, 1100.0], &[OPEN; 3]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![(1, taker(0)), (2, taker(0)), (3, taker(1)), (4, taker(1))]
        );
        set_flags(&mut views, &[HELD, OPEN, OPEN]);
        let t = 2000;
        tick(&mut kept, t, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, t + LATE, &mut views, &teams),
            vec![(1, taker(2)), (2, taker(2)), (3, taker(1)), (4, taker(1))]
        );
        // Every flag held: no deal, today's play.
        set_flags(&mut views, &[HELD; 3]);
        let held = tick(&mut kept, 5000, &mut views, &teams);
        assert!(held.iter().all(|p| p.1.is_none()), "{held:?}");
    }

    #[test]
    fn koth_is_not_dealt_by_dom() {
        assert!(want_dom(&dom(0.0, 0, &[OPEN], true), &[[0.0; 3]], DOM_TAKERS).is_none());
        let dom_arm = |_: usize, m: TakeMode| m == TakeMode::Dom;
        let (mut views, teams) = dom_side(&[300.0, 100.0, 400.0], &[OPEN]);
        for (_, v) in views.iter_mut() {
            *v = dom(v.origin[0], 0, &[OPEN], true);
        }
        let mut kept = <[Takers; 2]>::default();
        for now in [0, LATE, 2 * LATE] {
            let parts = tick_in(&mut kept, now, 1, &dom_arm, &mut views, &teams);
            assert!(parts.iter().all(|p| p.1.is_none()), "{parts:?}");
        }
        // Nor is `dom` dealt by `hq`'s arm.
        let hq_arm = |_: usize, m: TakeMode| m == TakeMode::Hq;
        let (mut views, teams) = dom_side(&[300.0, 100.0, 400.0], &[OPEN]);
        for now in [0, LATE, 2 * LATE] {
            let parts = tick_in(&mut kept, now, 1, &hq_arm, &mut views, &teams);
            assert!(parts.iter().all(|p| p.1.is_none()), "{parts:?}");
        }
    }

    #[test]
    fn each_engine_deals_its_own_dom_takers() {
        assert_eq!(<crate::server::Server as BotWorld>::DOM_TAKERS, 2, "UO");
        assert_eq!(<crate::cod4::Cod4Server as BotWorld>::DOM_TAKERS, 3, "CoD4");
        // CoD4's count: three take the one open flag, two cover it.
        let xs = [100.0, 200.0, 300.0, 400.0, 500.0, 600.0];
        let (mut views, teams) = dom_side(&xs, &[OPEN]);
        let mut kept = <[Takers; 2]>::default();
        let cod4 = <crate::cod4::Cod4Server as BotWorld>::DOM_TAKERS;
        tick_n(&mut kept, 0, cod4, &mut views, &teams);
        assert_eq!(
            tick_n(&mut kept, LATE, cod4, &mut views, &teams),
            vec![
                (1, taker(0)),
                (2, taker(0)),
                (3, taker(0)),
                (4, post(0)),
                (5, post(0)),
                (6, None),
            ]
        );
    }

    #[test]
    fn posts_round_one_point_are_capped() {
        // Nothing held, one flag open: two take it, two cover it, and the
        // rest play as today.
        let xs = [100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0];
        let (mut views, teams) = dom_side(&xs, &[OPEN]);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        let dealt = tick(&mut kept, LATE, &mut views, &teams);
        let posted = dealt.iter().filter(|p| p.1 == post(0)).count();
        assert_eq!(posted, DOM_POST_CAP as usize, "{dealt:?}");
    }

    #[test]
    fn extras_past_the_capped_posts_get_no_part() {
        // Two held, two open, ten bots: four take, two cover each held
        // flag, and the two highest ranks have no part (`uo.rs` then picks
        // an open flag by rank as before).
        let flags = [HELD, HELD, OPEN, OPEN];
        let xs = [
            0.0, 50.0, 100.0, 150.0, 1000.0, 1050.0, 2000.0, 2050.0, 3000.0, 3050.0,
        ];
        let (mut views, teams) = dom_side(&xs, &flags);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![
                (1, post(0)),
                (2, post(1)),
                (3, post(0)),
                (4, post(1)),
                (5, None),
                (6, None),
                (7, taker(2)),
                (8, taker(2)),
                (9, taker(3)),
                (10, taker(3)),
            ]
        );
    }

    /// The other side's `ctf` flag's spot, along the x axis.
    const FLAG: [f32; 3] = [1000.0, 0.0, 0.0];

    /// Where the other side's flag is.
    #[derive(Clone, Copy)]
    enum Theirs {
        Home,
        Dropped([f32; 3]),
        Carried,
    }

    /// A playing `ctf` bot at `x` of this `rank`, the other flag as `theirs`.
    fn ctf(x: f32, rank: usize, theirs: Theirs) -> BotView {
        let site = |at: [f32; 3]| SiteView {
            mins: [at[0] - 50.0, -50.0, 0.0],
            maxs: [at[0] + 50.0, 50.0, 100.0],
            stand: at,
        };
        let (home, dropped) = match theirs {
            Theirs::Home => (Some(site(FLAG)), None),
            Theirs::Dropped(at) => (None, Some(site(at))),
            Theirs::Carried => (None, None),
        };
        let carried = matches!(theirs, Theirs::Carried);
        BotView {
            origin: [x, 0.0, 0.0],
            playing: true,
            uo: Some(UoView::Ctf(Box::new(CtfView {
                ours: CtfFlagView {
                    home: Some(site([-3000.0, 0.0, 0.0])),
                    dropped: None,
                    goal: site([-3000.0, 0.0, 0.0]),
                    carried: false,
                    carrier: None,
                },
                theirs: CtfFlagView {
                    home,
                    dropped,
                    goal: site(FLAG),
                    carried,
                    carrier: carried.then_some(1),
                },
                carrying: false,
                escort: None,
                rank,
                hunt: None,
                lead: None,
                watch: None,
                alone: false,
            }))),
            ..Default::default()
        }
    }

    /// Axis bots in slots 1.. at these x, of these ranks, the other flag as
    /// `theirs`.
    fn ctf_side(bots: &[(f32, usize)], theirs: Theirs) -> (Vec<(usize, BotView)>, Vec<i32>) {
        let views = (bots.iter().enumerate())
            .map(|(i, &(x, rank))| (i + 1, ctf(x, rank, theirs)))
            .collect();
        let mut teams = vec![0];
        teams.extend(bots.iter().map(|_| AXIS));
        (views, teams)
    }

    fn ctf_mut(v: &mut BotView) -> &mut CtfView {
        match v.uo.as_mut() {
            Some(UoView::Ctf(c)) => c,
            _ => unreachable!(),
        }
    }

    const FLAG_POST: Option<TakePart> = Some(TakePart::Post(FLAG));

    #[test]
    fn two_attackers_take_the_flag_and_the_rest_hold_its_ways_out() {
        let w = want_ctf(&ctf(0.0, 0, Theirs::Home)).expect("their flag at home");
        assert_eq!(
            (w.objectives, w.posts, w.post_cap),
            (vec![(0, FLAG, CTF_TAKERS)], vec![FLAG], None)
        );
        let bots = [(0.0, 0), (700.0, 2), (200.0, 4), (900.0, 6), (400.0, 8)];
        let (mut views, teams) = ctf_side(&bots, Theirs::Home);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![
                (1, FLAG_POST),
                (2, TAKE),
                (3, FLAG_POST),
                (4, TAKE),
                (5, FLAG_POST)
            ]
        );
    }

    #[test]
    fn the_defend_half_is_not_dealt() {
        // Odd ranks keep their own flag: the nearest are passed over.
        let bots = [(950.0, 1), (100.0, 0), (900.0, 3), (200.0, 2), (300.0, 4)];
        let (mut views, teams) = ctf_side(&bots, Theirs::Home);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![(1, None), (2, FLAG_POST), (3, None), (4, TAKE), (5, TAKE)]
        );
    }

    #[test]
    fn a_watcher_or_last_ticks_escort_is_not_dealt() {
        // Slot 1, nearest, holds a watch this tick; slot 2, next, had a
        // lead last tick, which `deal_escort` deals after the takers.
        let bots = [(900.0, 0), (800.0, 2), (600.0, 4), (500.0, 6)];
        let (mut views, teams) = ctf_side(&bots, Theirs::Home);
        ctf_mut(&mut views[0].1).watch = Some(GuardPost {
            at: [850.0, 100.0, 0.0],
            crouch: false,
            look: FLAG,
            careful: None,
            exact: false,
            patrol: None,
            approach: None,
        });
        let mut kept = <[Takers; 2]>::default();
        let mut last = Vec::new();
        for now in [0, LATE, 2 * LATE] {
            last = tick(&mut kept, now, &mut views, &teams);
            ctf_mut(&mut views[1].1).lead = Some([0.0; 3]);
            sent_in(&mut kept, &views, &teams);
            ctf_mut(&mut views[1].1).lead = None;
        }
        assert_eq!(last, vec![(1, None), (2, None), (3, TAKE), (4, TAKE)]);
    }

    #[test]
    fn last_ticks_hunter_is_not_dealt() {
        // Slots 1 and 2, nearest, were sent after their carrier last tick,
        // which `deal_hunt` deals after the takers.
        let bots = [(900.0, 0), (800.0, 2), (600.0, 4), (500.0, 6)];
        let (mut views, teams) = ctf_side(&bots, Theirs::Home);
        let mut kept = <[Takers; 2]>::default();
        let mut last = Vec::new();
        for now in [0, LATE, 2 * LATE] {
            last = tick(&mut kept, now, &mut views, &teams);
            for (_, v) in &mut views[..2] {
                ctf_mut(v).hunt = Some([0.0; 3]);
            }
            sent_in(&mut kept, &views, &teams);
            for (_, v) in &mut views[..2] {
                ctf_mut(v).hunt = None;
            }
        }
        assert_eq!(last, vec![(1, None), (2, None), (3, TAKE), (4, TAKE)]);
    }

    #[test]
    fn a_carried_flag_deals_nothing() {
        assert!(want_ctf(&ctf(0.0, 0, Theirs::Carried)).is_none());
        let bots = [(100.0, 0), (200.0, 2), (300.0, 4)];
        let (mut views, teams) = ctf_side(&bots, Theirs::Home);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        tick(&mut kept, LATE, &mut views, &teams);
        let (mut views, teams) = ctf_side(&bots, Theirs::Carried);
        let carried = tick(&mut kept, 2000, &mut views, &teams);
        assert!(carried.iter().all(|p| p.1.is_none()), "{carried:?}");
    }

    #[test]
    fn a_dropped_flag_is_taken_where_it_lies() {
        let lies = [3000.0, 500.0, 0.0];
        let w = want_ctf(&ctf(0.0, 0, Theirs::Dropped(lies))).expect("lying out");
        assert_eq!(
            (w.objectives, w.posts),
            (vec![(0, lies, CTF_TAKERS)], vec![lies])
        );
        // The two nearest where it lies, not its home, take it.
        let bots = [(1000.0, 0), (2900.0, 2), (1100.0, 4), (3100.0, 6)];
        let (mut views, teams) = ctf_side(&bots, Theirs::Dropped(lies));
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        let post = Some(TakePart::Post(lies));
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![(1, post), (2, TAKE), (3, post), (4, TAKE)]
        );
    }

    /// `sab`'s site the carrier's side plants at.
    const SAB_SITE: [f32; 3] = [3000.0, 0.0, 0.0];

    /// A CoD4 bomb game's attacker at `x`, `sab` or `sd`: carrying the
    /// bomb (`mine`), or its teammate carrying it at `carrier`.
    fn bomb(x: f32, carrier: [f32; 3], mine: bool, sab: bool) -> BotView {
        BotView {
            origin: [x, 0.0, 0.0],
            playing: true,
            sd: Some(SdView {
                role: ObjRole::Attack,
                sites: vec![SiteView {
                    mins: [2950.0, -50.0, 0.0],
                    maxs: [3050.0, 50.0, 100.0],
                    stand: SAB_SITE,
                }],
                bomb: None,
                bomb_left_ms: None,
                rank: 0,
                lead: false,
                cover: None,
                key: Some(KeyBomb {
                    fetch: None,
                    mine,
                    carrier: (!mine).then_some(carrier),
                    plant_ticks: 100,
                    defuse_ticks: 100,
                }),
                hot: None,
                retake: None,
                sab,
            }),
            ..Default::default()
        }
    }

    /// Axis bots in slots 1.., the first carrying the bomb, at these x.
    fn bomb_side(xs: &[f32], sab: bool) -> (Vec<(usize, BotView)>, Vec<i32>) {
        let carrier = [xs[0], 0.0, 0.0];
        let views = (xs.iter().enumerate())
            .map(|(i, x)| (i + 1, bomb(*x, carrier, i == 0, sab)))
            .collect();
        let mut teams = vec![0];
        teams.extend(xs.iter().map(|_| AXIS));
        (views, teams)
    }

    /// The carrier walks to `x`: his feet and his teammates' sight of him.
    fn carry_to(views: &mut [(usize, BotView)], x: f32) {
        let at = [x, 0.0, 0.0];
        views[0].1.origin = at;
        for (_, v) in &mut views[1..] {
            if let Some(k) = v.sd.as_mut().and_then(|sd| sd.key.as_mut()) {
                k.carrier = Some(at);
            }
        }
    }

    const SITE_POST: Option<TakePart> = Some(TakePart::Post(SAB_SITE));

    #[test]
    fn one_bot_escorts_the_carrier_one_holds_the_sites_ways_in_and_the_rest_play_as_before() {
        let w = want_sab(&bomb(900.0, [0.0; 3], false, true)).expect("a teammate carries");
        assert_eq!(
            (w.objectives, w.posts, w.post_cap, w.carried),
            (
                vec![(0, [0.0; 3], SAB_ESCORTS)],
                vec![SAB_SITE],
                Some(SAB_POST_CAP),
                true
            )
        );
        let (mut views, teams) = bomb_side(&[0.0, 900.0, 200.0, 600.0, 450.0], true);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        let dealt = vec![(1, None), (2, SITE_POST), (3, TAKE), (4, None), (5, None)];
        assert_eq!(tick(&mut kept, LATE, &mut views, &teams), dealt);
        // He walks on past the others: his escort stays his escort.
        carry_to(&mut views, 500.0);
        assert_eq!(tick(&mut kept, 2 * LATE, &mut views, &teams), dealt);
        // His escort falls: the next nearest him takes its place.
        views[2].1.dead = true;
        let after = tick(&mut kept, 3 * LATE, &mut views, &teams);
        assert_eq!(after[4], (5, None), "still waits");
        assert_eq!(
            tick(&mut kept, 4 * LATE, &mut views, &teams),
            vec![(1, None), (2, SITE_POST), (3, None), (4, None), (5, TAKE)]
        );
    }

    #[test]
    fn sd_is_never_dealt_by_sab() {
        let (mut views, teams) = bomb_side(&[0.0, 900.0, 200.0, 600.0], false);
        assert!(want_sab(&views[1].1).is_none());
        let mut kept = <[Takers; 2]>::default();
        for now in [0, LATE] {
            let parts = tick(&mut kept, now, &mut views, &teams);
            assert!(parts.iter().all(|p| p.1.is_none()), "{parts:?}");
        }
    }

    #[test]
    fn the_fetcher_and_the_carrier_keep_their_play() {
        // The carrier is never dealt, nearest his own feet as he is.
        let (mut views, teams) = bomb_side(&[0.0, 900.0, 200.0], true);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![(1, None), (2, SITE_POST), (3, TAKE)]
        );
        // The bomb lying, its fetcher sent to take it: nobody carries, and
        // the fetcher is not dealt.
        for (s, v) in &mut views {
            let k = v.sd.as_mut().unwrap().key.as_mut().unwrap();
            (k.mine, k.carrier) = (false, None);
            k.fetch = (*s == 1).then_some([100.0, 0.0, 0.0]);
        }
        assert!(!dealable(&views[0].1), "the fetcher");
        assert!(want_sab(&views[1].1).is_none());
        let parts = tick(&mut kept, 2 * LATE, &mut views, &teams);
        assert!(parts.iter().all(|p| p.1.is_none()), "{parts:?}");
    }

    #[test]
    fn a_planted_bomb_deals_nothing() {
        let (mut views, teams) = bomb_side(&[0.0, 900.0, 200.0, 600.0], true);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        tick(&mut kept, LATE, &mut views, &teams);
        assert!(!kept[0].parts.is_empty());
        let bomb_down = BombView {
            origin: SAB_SITE,
            aim: SAB_SITE,
        };
        for (_, v) in &mut views {
            v.sd.as_mut().unwrap().bomb = Some(bomb_down);
        }
        assert!(want_sab(&views[1].1).is_none());
        let parts = tick(&mut kept, 2 * LATE, &mut views, &teams);
        assert!(parts.iter().all(|p| p.1.is_none()), "{parts:?}");
        assert!(kept[0].parts.is_empty(), "the deal is dropped");
    }

    /// A `bas` charge spot along the x axis: the other side's base at
    /// 3000, ours at -3000.
    const THEIR_CHARGE: [f32; 3] = [3000.0, 0.0, -100.0];
    const OUR_CHARGE: [f32; 3] = [-3000.0, 0.0, -100.0];

    /// A playing `bas` bot at `x` of this `rank`: the other side's base
    /// breached with no charge (`open`), and ours with a charge ticking
    /// `blows_in` seconds (`None`: standing).
    fn bas(x: f32, rank: usize, open: bool, blows_in: Option<f32>) -> BotView {
        let base = |at: [f32; 3], ours: bool, breached: bool, blows_in: Option<f32>| BasBaseView {
            at: [at[0], 0.0, 0.0],
            ours,
            breached,
            hit: false,
            planted: blows_in.is_some(),
            blows_in,
            charge: breached.then_some(BombView {
                origin: at,
                aim: [at[0], 0.0, -84.0],
            }),
            shot: None,
            stands: Vec::new(),
            laid: false,
        };
        BotView {
            origin: [x, 0.0, 0.0],
            playing: true,
            uo: Some(UoView::Bas(BasView {
                bases: vec![
                    base(OUR_CHARGE, true, blows_in.is_some(), blows_in),
                    base(THEIR_CHARGE, false, open, None),
                ],
                launchers: Vec::new(),
                guns: Vec::new(),
                rank,
            })),
            ..Default::default()
        }
    }

    /// Axis `bas` bots in slots 1.., ranked in slot order, at these x.
    fn bas_side(
        xs: &[f32],
        open: bool,
        blows_in: Option<f32>,
    ) -> (Vec<(usize, BotView)>, Vec<i32>) {
        let views = (xs.iter().enumerate())
            .map(|(i, x)| (i + 1, bas(*x, i, open, blows_in)))
            .collect();
        let mut teams = vec![0];
        teams.extend(xs.iter().map(|_| AXIS));
        (views, teams)
    }

    #[test]
    fn one_bot_plants_a_breached_base_and_the_rest_hold_its_room() {
        let w = want_bas(&bas(0.0, 0, true, None)).expect("their base bare");
        assert_eq!(
            (w.objectives, w.posts, w.post_cap),
            (
                vec![(1, THEIR_CHARGE, BAS_TAKERS)],
                vec![THEIR_CHARGE],
                Some(BAS_POST_CAP)
            )
        );
        // The attack half (even ranks: slots 1, 3, 5, 7) is dealt; slot 5,
        // nearest the charge, plants and two more hold its room. The
        // defend half and the attacker past the cap play as before.
        let xs = [0.0, 2900.0, 1000.0, 2800.0, 2500.0, 2950.0, 500.0];
        let (mut views, teams) = bas_side(&xs, true, None);
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        let room = Some(TakePart::Post(THEIR_CHARGE));
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![
                (1, room),
                (2, None),
                (3, room),
                (4, None),
                (5, taker(1)),
                (6, None),
                (7, None)
            ]
        );
        // Planted: nothing is dealt, and today's play holds the room.
        let (mut views, teams) = bas_side(&xs, false, None);
        for (_, v) in &mut views {
            if let Some(UoView::Bas(b)) = v.uo.as_mut() {
                b.bases[1].breached = true;
                b.bases[1].planted = true;
            }
        }
        assert!(want_bas(&views[0].1).is_none());
        let parts = tick(&mut kept, 2 * LATE, &mut views, &teams);
        assert!(parts.iter().all(|p| p.1.is_none()), "{parts:?}");
    }

    #[test]
    fn one_bot_defuses_and_the_rest_hold_the_room() {
        let w = want_bas(&bas(0.0, 1, true, Some(40.0))).expect("ours ticks");
        assert_eq!(
            (w.objectives, w.posts, w.post_cap),
            (vec![(0, OUR_CHARGE, BAS_TAKERS)], vec![OUR_CHARGE], None)
        );
        // The defend half (slots 2, 4, 6) and the attackers near the charge
        // (slot 3) are dealt: slot 4, nearest, defuses and the rest hold
        // the room. Slots 1 and 5, attackers far off, play as before.
        let xs = [2000.0, -500.0, -2000.0, -2900.0, 1500.0, 0.0];
        let (mut views, teams) = bas_side(&xs, true, Some(40.0));
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        let room = Some(TakePart::Post(OUR_CHARGE));
        assert_eq!(
            tick(&mut kept, LATE, &mut views, &teams),
            vec![
                (1, None),
                (2, room),
                (3, room),
                (4, taker(0)),
                (5, None),
                (6, room)
            ]
        );
    }

    #[test]
    fn a_charge_that_cannot_be_beaten_deals_nothing() {
        // The defuse's 10.5 s and a second to settle do not fit in 11.
        assert!(want_bas(&bas(-2900.0, 1, false, Some(11.0))).is_none());
        let xs = [2000.0, -500.0, -2000.0, -2900.0];
        let (mut views, teams) = bas_side(&xs, false, Some(40.0));
        let mut kept = <[Takers; 2]>::default();
        tick(&mut kept, 0, &mut views, &teams);
        tick(&mut kept, LATE, &mut views, &teams);
        assert!(!kept[0].parts.is_empty());
        let (mut views, teams) = bas_side(&xs, false, Some(11.0));
        let parts = tick(&mut kept, 2 * LATE, &mut views, &teams);
        assert!(parts.iter().all(|p| p.1.is_none()), "{parts:?}");
        // Their base bare beside it: the attack half is dealt its plant.
        let (mut views, teams) = bas_side(&xs, true, Some(11.0));
        let w = want_bas(&views[0].1).expect("the plant");
        assert_eq!(w.objectives, vec![(1, THEIR_CHARGE, BAS_TAKERS)]);
        tick(&mut kept, 3 * LATE, &mut views, &teams);
        let parts = tick(&mut kept, 4 * LATE, &mut views, &teams);
        assert_eq!(parts[1], (2, None), "the defend half: {parts:?}");
    }
}
