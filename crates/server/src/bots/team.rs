//! Team play: how a team's bots share out an objective round and the ways
//! to it, and which of a
//! side's bots go to a noise. The server calls
//! these once a frame with the whole team in hand and puts the answers in
//! each bot's view; the brain only reads them.

use super::dist_sq;
use crate::nav::Crowd;
use std::sync::{Arc, OnceLock};

/// A teammate planting within this covers the planter instead of going on
/// to its own site.
pub const COVER_RANGE: f32 = 1500.0;
/// Covering bots keep this far off the planter, as off a planted bomb: a
/// body on the zone stands in a defender's line to him.
pub const COVER_INNER: f32 = 96.0;
/// The attackers nearest a retrieval carrier who escort him; the rest
/// hold the ring round the goal he is making for.
pub const ESCORTS: usize = 1;
/// Teammates who go to a noise: those nearer it than this many others
/// (its shooter not counted). The rest of the team ignores it and keeps to
/// its own way, or the whole side converged on every shot.
pub const ANSWERS: usize = 2;

impl super::Bot {
    /// The bot carries a retrieval objective, CoD4's bomb or, with
    /// `ctf_carry` on, the other `ctf` flag: it keeps running for the
    /// goal, the keys on the path, and fights on the way (as a `bas` bot
    /// clearing a charge's blast does) rather than close on what it sees.
    pub(super) fn carrying(&self, view: &super::BotView) -> bool {
        self.team_play
            && (self.ctf_carry
                && matches!(view.uo.as_ref(), Some(super::UoView::Ctf(c)) if c.carrying)
                || view
                    .re
                    .as_ref()
                    .is_some_and(|r| r.objectives.iter().any(|m| m.mine))
                || view
                    .sd
                    .as_ref()
                    .and_then(|sd| sd.key)
                    .is_some_and(|k| k.mine))
    }
}

/// splitmix64 over the round, the team and the slot.
fn mix(round: u32, team: i32, slot: usize) -> u64 {
    let mut z = (u64::from(round) << 40) ^ ((team as u64) << 32) ^ slot as u64;
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// A bot's place among its team's bots (`mates`, itself included) this
/// round: the team shuffled by `round` (the level's `sv_serverid`, which
/// every `map_restart` moves on), so the sites and objectives dealt out
/// by rank go to other bots each round.
pub fn round_rank(slot: usize, mates: &[usize], team: i32, round: u32) -> usize {
    let key = |s: usize| (mix(round, team, s), s);
    mates.iter().filter(|&&m| key(m) < key(slot)).count()
}

/// Where a team's dealing starts this round: 0 or 1, so a lone bot, or the
/// odd one out, goes to either site.
pub fn round_shift(team: i32, round: u32) -> usize {
    (mix(round, team, usize::MAX) & 1) as usize
}

/// A playing bot's slot, team and the edges of its path ahead.
pub type TeamPath = (usize, i32, Vec<(u32, u32)>);

/// Edges `(low, high)`, sorted, each with how many paths run along it.
type Counted = Arc<[((u32, u32), u32)]>;

/// The bots' paths on an objective level as a tick's routes start, and each
/// team's edges off them, sorted once a tick and only when a plan reads
/// them.
#[derive(Default)]
pub struct Ways {
    paths: Vec<TeamPath>,
    /// The slots a flanker plans round.
    main: Vec<usize>,
    /// Per team in `paths`, the edges of all its paths and of `main`'s.
    edges: Vec<(i32, [OnceLock<Counted>; 2])>,
}

impl Ways {
    pub fn new(paths: Vec<TeamPath>, main: Vec<usize>) -> Ways {
        let mut edges: Vec<(i32, [OnceLock<Counted>; 2])> = Vec::new();
        for (_, team, _) in &paths {
            if edges.iter().all(|e| e.0 != *team) {
                edges.push((*team, Default::default()));
            }
        }
        Ways { paths, main, edges }
    }
}

/// A path's edges either way round, each once, sorted.
fn edges_of(path: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = path.iter().map(|&(a, b)| (a.min(b), a.max(b))).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The teammates whose ways a bot's plan pays more on.
#[derive(Clone)]
pub struct Mates {
    pub ways: Arc<Ways>,
    /// The bot planning.
    pub slot: usize,
    pub team: i32,
    /// Only the main group's, for a flanker.
    pub main: bool,
}

impl Mates {
    /// The edges every other of these teammates' paths still runs along.
    pub fn crowd(&self) -> Crowd {
        let Mates {
            ways,
            slot,
            team,
            main,
        } = self;
        let Some((_, lists)) = ways.edges.iter().find(|e| e.0 == *team) else {
            return Crowd::default();
        };
        let counts = |s: usize| !main || ways.main.contains(&s);
        let edges = lists[usize::from(*main)].get_or_init(|| {
            let mut all: Vec<(u32, u32)> = (ways.paths.iter())
                .filter(|(s, t, _)| t == team && counts(*s))
                .flat_map(|(_, _, p)| edges_of(p))
                .collect();
            all.sort_unstable();
            all.chunk_by(|a, b| a == b)
                .map(|same| (same[0], same.len() as u32))
                .collect()
        });
        let own = (ways.paths.iter())
            .find(|(s, t, _)| s == slot && t == team && counts(*s))
            .map_or_else(Vec::new, |p| edges_of(&p.2));
        Crowd::new(edges.clone(), own)
    }
}

/// An S&D or `re` attacker's part in its team's push on the round's
/// objective.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Squad {
    /// Plans with the plain crowd cost and leaves within [`START_HOLD`].
    #[default]
    Main,
    /// Plans round the main group's paths at [`crate::nav::FLANK_COST`].
    Flank,
    /// Leaves [`REAR_HOLD`] after the round starts.
    Rear,
}

/// A bot's hold at the start of a one-life round, ticks: drawn from
/// `0..START_HOLD`, from `FLANK_HOLD..START_HOLD` for a flanker (the main
/// group has planned by then, so its paths are there to plan round), and
/// `REAR_HOLD..2 * REAR_HOLD` for the rear guard.
pub const START_HOLD: u32 = 40;
pub const FLANK_HOLD: u32 = 10;
pub const REAR_HOLD: u32 = 40;
/// A teammate ahead within this, across, eases a bot out of a fight to a
/// walk ([`mate_ahead`]): about a frag's blast apart.
pub const SPACING: f32 = 200.0;
/// [`SPACING`] for a bot with `Bot::travel` on.
pub const TRAVEL_SPACING: f32 = 360.0;
/// ... and within this up or down.
pub const SPACING_RISE: f32 = 96.0;
/// A teammate slower than this, across, is not walking the same way: a
/// standing one is the yields' and the give-way's.
pub const SPACING_PACE: f32 = 60.0;

/// The part of the attacker ranked `rank` of `n` this round
/// ([`round_rank`] over the team's attacking bots): one flanker from three
/// up and two from six, and a rear guard from four (the last rank).
pub fn squad(rank: usize, n: usize) -> Squad {
    let flank = match n {
        0..=2 => 0,
        3..=5 => 1,
        _ => 2,
    };
    let rear = usize::from(n >= 4);
    if rank < flank {
        Squad::Flank
    } else if rank + rear >= n {
        Squad::Rear
    } else {
        Squad::Main
    }
}

/// A bot's own route noise seed this round (`nav::Search::noisy`): never 0,
/// which is no noise.
pub fn route_seed(round: u32, team: i32, slot: usize) -> u64 {
    mix(round, team, slot).rotate_left(17) | 1
}

/// Whether a teammate walks the same way within [`SPACING`] ahead of a
/// bot at `at` heading for `toward`: `mates` holds each one's feet and
/// velocity, the bot itself left out.
pub fn mate_ahead(at: [f32; 3], toward: [f32; 3], mates: &[([f32; 3], [f32; 3])]) -> bool {
    mate_within(at, toward, mates, SPACING)
}

/// [`mate_ahead`] within `spacing` across.
pub fn mate_within(
    at: [f32; 3],
    toward: [f32; 3],
    mates: &[([f32; 3], [f32; 3])],
    spacing: f32,
) -> bool {
    let flat = |v: [f32; 3]| glam::Vec2::new(v[0], v[1]);
    let Some(dir) = (flat(toward) - flat(at)).try_normalize() else {
        return false;
    };
    mates.iter().any(|&(p, v)| {
        let to = flat(p) - flat(at);
        let v = flat(v);
        to.length() < spacing
            && (p[2] - at[2]).abs() < SPACING_RISE
            // Inside 45 degrees of the bot's way, and walking along it.
            && to.dot(dir) > std::f32::consts::FRAC_1_SQRT_2 * to.length()
            && v.length() > SPACING_PACE
            && v.dot(dir) > 0.5 * v.length()
    })
}

/// An S&D bot's site rank (`SdView::rank`) this round. The attackers all
/// go for one site, picked per round by [`round_shift`]; the defenders
/// spread over both by [`round_rank`].
pub fn site_rank(attack: bool, slot: usize, mates: &[usize], team: i32, round: u32) -> usize {
    let shift = round_shift(team, round);
    if attack {
        shift
    } else {
        round_rank(slot, mates, team, round) + shift
    }
}

/// Whether a bot at `at` goes to `noise`, gunfire or a blast: fewer than
/// [`ANSWERS`] of its teammates (`mates`, each slot and feet, the bot
/// itself left out) stand nearer it, the one who made it aside. A step is
/// never answered.
pub fn answers(at: [f32; 3], noise: &super::Noise, mates: &[(usize, [f32; 3])]) -> bool {
    if !noise.kind.fight() {
        return false;
    }
    let d = dist_sq(at, noise.at);
    mates
        .iter()
        .filter(|(s, p)| *s != noise.source && dist_sq(*p, noise.at) < d)
        .count()
        < ANSWERS
}

/// The nearest teammate within [`COVER_RANGE`] the script holds at a plant
/// (`linkTo`): `mates` holds each one's slot, feet and whether he is held.
pub fn cover(slot: usize, at: [f32; 3], mates: &[(usize, [f32; 3], bool)]) -> Option<[f32; 3]> {
    mates
        .iter()
        .filter(|(s, p, held)| *s != slot && *held && dist_sq(at, *p) < COVER_RANGE * COVER_RANGE)
        .map(|(_, p, _)| *p)
        .min_by(|a, b| dist_sq(at, *a).total_cmp(&dist_sq(at, *b)))
}

/// The [`ESCORTS`] teammates nearest the carrier at `carrier`, lower slot
/// first on a tie: `mates` holds each playing one's slot and feet, the
/// carrier left out.
pub fn escorts(carrier: [f32; 3], mates: &[(usize, [f32; 3])]) -> Vec<usize> {
    let mut by: Vec<(f32, usize)> = mates
        .iter()
        .map(|(s, p)| (dist_sq(carrier, *p), *s))
        .collect();
    by.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    by.into_iter().take(ESCORTS).map(|(_, s)| s).collect()
}

/// How much nearer a carried `re` objective's goal another defender must
/// stand than the one holding it to take the hold over ([`goal_holder`]).
pub const HOLD_MARGIN: f32 = 512.0;

/// Of the defenders that may hold a carried objective's goal (`open`, each
/// slot and its feet), the nearest `goal`, lower slot first on a tie; but
/// `held`, last tick's holder, keeps it while still open and no more than
/// [`HOLD_MARGIN`] farther. Without the margin two defenders about as far
/// off traded the hold every 15 to 45 ticks, and the one that lost it
/// turned back to sweep (mp_rocket `re` seed 46).
pub fn goal_holder(
    goal: [f32; 3],
    open: &[(usize, [f32; 3])],
    held: Option<usize>,
) -> Option<usize> {
    let far = |p: [f32; 3]| dist_sq(goal, p).sqrt();
    let (near, d) = open
        .iter()
        .map(|&(s, p)| (s, far(p)))
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))?;
    let kept = open
        .iter()
        .find(|(s, _)| Some(*s) == held)
        .filter(|(_, p)| far(*p) <= d + HOLD_MARGIN);
    Some(kept.map_or(near, |k| k.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nearest defender takes the hold; last tick's holder keeps it
    /// until another stands [`HOLD_MARGIN`] nearer, or it drops out.
    #[test]
    fn the_goal_holder_keeps_the_hold_inside_the_margin() {
        let goal = [0.0, 0.0, 0.0];
        let at = |x: f32| [x, 0.0, 0.0];
        let open = [(3, at(1000.0)), (5, at(1100.0))];
        assert_eq!(goal_holder(goal, &open, None), Some(3));
        assert_eq!(goal_holder(goal, &open, Some(5)), Some(5));
        let open = [(3, at(1000.0)), (5, at(1000.0 + HOLD_MARGIN + 1.0))];
        assert_eq!(goal_holder(goal, &open, Some(5)), Some(3));
        assert_eq!(goal_holder(goal, &[(3, at(1000.0))], Some(5)), Some(3));
        assert_eq!(goal_holder(goal, &[], Some(5)), None);
    }

    #[test]
    fn ranks_are_a_permutation_that_changes_with_the_round() {
        let mates = [2, 3, 5, 7];
        let ranks = |round| -> Vec<usize> {
            mates
                .iter()
                .map(|&s| round_rank(s, &mates, 1, round))
                .collect()
        };
        for round in 0..8 {
            let mut r = ranks(round);
            r.sort_unstable();
            assert_eq!(r, [0, 1, 2, 3]);
        }
        assert!((1..8).any(|round| ranks(round) != ranks(0)));
        // And the shift takes both values.
        let shifts: Vec<usize> = (0..16).map(|r| round_shift(2, r)).collect();
        assert!(shifts.contains(&0) && shifts.contains(&1));
    }

    #[test]
    fn attackers_share_a_site_and_defenders_split() {
        let mates = [1, 4, 6];
        for round in 0..8 {
            let att: Vec<usize> = mates
                .iter()
                .map(|&s| site_rank(true, s, &mates, 1, round) % 2)
                .collect();
            assert!(att.iter().all(|&r| r == att[0]));
            let def: Vec<usize> = mates
                .iter()
                .map(|&s| site_rank(false, s, &mates, 2, round) % 2)
                .collect();
            assert!(def.contains(&0) && def.contains(&1));
        }
    }

    #[test]
    fn the_crowd_is_the_other_teammates_edges_either_way_round() {
        let crowd = |ways: &Arc<Ways>, slot, team, main| {
            let ways = ways.clone();
            let c = Mates {
                ways,
                slot,
                team,
                main,
            }
            .crowd();
            let all = (0..10).flat_map(|a| (a..10).map(move |b| (a, b)));
            all.filter(|&e| c.holds(e)).collect::<Vec<_>>()
        };
        let paths = vec![
            (1, 1, vec![(4, 3), (3, 9)]),
            (2, 1, vec![(9, 3)]),
            (3, 2, vec![(7, 8)]),
            (4, 1, vec![(5, 6)]),
        ];
        let ways = Arc::new(Ways::new(paths, vec![2, 3]));
        assert_eq!(crowd(&ways, 4, 1, false), [(3, 4), (3, 9)]);
        // Its own way counts for the others', not for itself.
        assert_eq!(crowd(&ways, 1, 1, false), [(3, 9), (5, 6)]);
        assert_eq!(crowd(&ways, 2, 1, false), [(3, 4), (3, 9), (5, 6)]);
        assert_eq!(crowd(&ways, 3, 2, false), []);
        // A flanker's is the main group's alone.
        assert_eq!(crowd(&ways, 4, 1, true), [(3, 9)]);
        assert_eq!(crowd(&ways, 2, 1, true), []);
        // No path of its team's runs.
        assert_eq!(crowd(&ways, 1, 3, false), []);
    }

    #[test]
    fn the_teammates_nearest_a_noise_answer_it() {
        let noise = super::super::Noise {
            at: [0.0; 3],
            source: 9,
            radius: 2000.0,
            line: None,
            kind: super::super::NoiseKind::Gunfire,
        };
        let mates = [(9, [10.0, 0.0, 0.0]), (2, [100.0, 0.0, 0.0])];
        // The shooter does not count: one nearer, so the second answers.
        assert!(answers([200.0, 0.0, 0.0], &noise, &mates));
        let mates = [(3, [50.0, 0.0, 0.0]), (2, [100.0, 0.0, 0.0])];
        assert!(!answers([200.0, 0.0, 0.0], &noise, &mates));
        assert!(answers([75.0, 0.0, 0.0], &noise, &mates));
    }

    #[test]
    fn a_held_teammate_in_range_is_covered() {
        let mates = [
            (1, [0.0, 0.0, 0.0], false),
            (2, [1000.0, 0.0, 0.0], true),
            (3, [5000.0, 0.0, 0.0], true),
            (4, [10.0, 0.0, 0.0], true),
        ];
        assert_eq!(cover(1, [0.0; 3], &mates), Some([10.0, 0.0, 0.0]));
        assert_eq!(cover(4, [0.0; 3], &mates), Some([1000.0, 0.0, 0.0]));
        assert_eq!(cover(3, [5000.0, 0.0, 0.0], &mates[..2]), None);
    }

    #[test]
    fn an_attack_keeps_a_main_group_with_a_flank_and_a_rear() {
        let parts = |n: usize| -> [usize; 3] {
            let mut c = [0; 3];
            for r in 0..n {
                c[squad(r, n) as usize] += 1;
            }
            c
        };
        // Main, flank, rear.
        assert_eq!(parts(1), [1, 0, 0]);
        assert_eq!(parts(2), [2, 0, 0]);
        assert_eq!(parts(3), [2, 1, 0]);
        assert_eq!(parts(4), [2, 1, 1]);
        assert_eq!(parts(5), [3, 1, 1]);
        assert_eq!(parts(6), [3, 2, 1]);
        assert_eq!(parts(8), [5, 2, 1]);
    }

    #[test]
    fn a_teammate_walking_the_same_way_just_ahead_spaces_a_bot() {
        let at = [0.0, 0.0, 0.0];
        let toward = [500.0, 0.0, 0.0];
        let walking = [190.0, 0.0, 0.0];
        assert!(mate_ahead(at, toward, &[([150.0, 30.0, 0.0], walking)]));
        // Out of reach, behind, aside, a floor up.
        assert!(!mate_ahead(at, toward, &[([250.0, 0.0, 0.0], walking)]));
        assert!(!mate_ahead(at, toward, &[([-150.0, 0.0, 0.0], walking)]));
        assert!(!mate_ahead(at, toward, &[([50.0, 120.0, 0.0], walking)]));
        assert!(!mate_ahead(at, toward, &[([150.0, 0.0, 128.0], walking)]));
        // Standing, or coming back the other way.
        assert!(!mate_ahead(at, toward, &[([150.0, 0.0, 0.0], [0.0; 3])]));
        assert!(!mate_ahead(
            at,
            toward,
            &[([150.0, 0.0, 0.0], [-190.0, 0.0, 0.0])]
        ));
        // No way to go.
        assert!(!mate_ahead(at, at, &[([150.0, 0.0, 0.0], walking)]));
    }

    #[test]
    fn the_nearest_teammates_escort() {
        let mates = [(5, [300.0, 0.0, 0.0]), (2, [100.0, 0.0, 0.0])];
        assert_eq!(escorts([0.0; 3], &mates), vec![2]);
    }
}
