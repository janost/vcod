//! What a bot sees, hears and feels: the sight cone, the enemy pick, the aim point, friends in the
//! line, frags near, gunfire, the hits it takes, noises, and the spots it remembers.

use super::*;
use vcod_common::fguard;

/// A burning UO hull is kept this far off, across and up or down, until
/// its second blast: `tank_death`'s `radiusDamage` of 300 from 25 over its
/// origin meets a body's box 315 off, and 45 more is the walk's slack.
pub(crate) const WRECK_REACH: f32 = 360.0;

/// The nearest of `wrecks` ([`BotView::wrecks`]) with `p` inside its
/// [`WRECK_REACH`].
pub(crate) fn wreck_near(wrecks: &[[f32; 3]], p: [f32; 3]) -> Option<[f32; 3]> {
    let across = |w: &[f32; 3]| (w[0] - p[0]).hypot(w[1] - p[1]);
    wrecks
        .iter()
        .filter(|w| across(w) < WRECK_REACH && (w[2] - p[2]).abs() < WRECK_REACH)
        .min_by(|a, b| across(a).total_cmp(&across(b)))
        .copied()
}
/// Another's frag is run from only once noticed ([`notices_frag`]): in a
/// clear line and within this of the view's yaw either way, or this near.
const FRAG_SEEN_DEG: f32 = 60.0;
const FRAG_HEARD: f32 = 150.0;

/// Whether a bot whose eye is at `eye`, looking along `yaw` (degrees),
/// notices someone else's live frag at `frag`: in a clear line (`clear`)
/// and in front, or close enough to hear it land. Run from wherever it lay,
/// no frag ever went off near a bot (0 kills of 718 throws over the
/// `tdm` table's 16 matches); CoD 1 draws no grenade
/// indicator.
pub(crate) fn notices_frag(
    eye: glam::Vec3,
    yaw: f32,
    frag: glam::Vec3,
    clear: impl Fn(glam::Vec3, glam::Vec3) -> bool,
) -> bool {
    let to = frag - eye;
    let ahead = yaw_diff(to.y.atan2(to.x).to_degrees(), yaw).abs() < FRAG_SEEN_DEG;
    (ahead || to.length() < FRAG_HEARD) && clear(eye, frag)
}
/// How far a bot hears gunfire and a blast, units. The stock aliases carry
/// `dist_max` 7800 for every rifle and gun `_fire` and 6000 for
/// `grenade_explode_*` (`soundaliases/iw_sound.csv`), which covers most of a
/// map; these keep the same ratio at a range that leaves bots roaming.
pub(crate) const HEAR_GUNFIRE: f32 = 2000.0;
pub(crate) const HEAR_BLAST: f32 = 1500.0;
/// How far a bot hears a step and a sprinted one, units: the stock step
/// aliases carry `dist_max` 1000, and these keep about a quarter of it, as
/// the gunfire and blast reaches do.
pub(crate) const HEAR_STEP: f32 = 300.0;
pub const HEAR_SPRINT: f32 = 450.0;
/// How far a bot hears a bomb plant or defuse, units: about a quarter of
/// the stock aliases' reach, as [`HEAR_STEP`] is of the steps'.
pub(crate) const HEAR_OBJECTIVE: f32 = 500.0;
/// A heard step's bearing error at skill levels 0 to 3, degrees either way
/// ([`heard_step`]).
const STEP_ERROR_DEG: [f32; 4] = [30.0, 20.0, 12.0, 6.0];
/// The salt of a heard step's bearing draw.
const STEP_SALT: u32 = 0x7374_6570;

/// A live frag as a bot has it ([`BotView::frags`]): its entity, where the
/// bot last saw it, how far off its blast hurts (`explosionRadius`), and
/// whether the bot knows of it without a look (its own one).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveFrag {
    pub id: vcod_gsc::EntId,
    pub at: glam::Vec3,
    pub blast: f32,
    pub known: bool,
}

/// Those of the level's live `frags` a bot has: one it notices now
/// ([`notices_frag`]) where it is, one of `kept` ([`Bot::frags`]) where it
/// last saw it, and one it knows of where that one was at first.
pub(crate) fn live_frags(
    frags: impl IntoIterator<Item = LiveFrag>,
    kept: &[LiveFrag],
    notices: impl Fn(glam::Vec3) -> bool,
) -> Vec<LiveFrag> {
    let had = |f: &LiveFrag| kept.iter().find(|k| k.id == f.id).copied();
    (frags.into_iter())
        .filter_map(|f| {
            let now = notices(f.at).then_some(f);
            now.or_else(|| had(&f)).or(f.known.then_some(f))
        })
        .collect()
}

/// The nearest of `frags` within `reach` across ([`FLEE_REACH`], or
/// [`FLEE_WAIT`] for [`BotView::frag_wait`]) and [`FLEE_HEIGHT`] up or
/// down of `at`.
pub(crate) fn frag_near<'a>(
    at: glam::Vec3,
    frags: impl IntoIterator<Item = &'a LiveFrag>,
    reach: f32,
) -> Option<[f32; 3]> {
    (frags.into_iter().map(|f| f.at))
        .filter(|o| (o.z - at.z).abs() < FLEE_HEIGHT && (*o - at).truncate().length() < reach)
        .min_by(|a, b| a.distance(at).total_cmp(&b.distance(at)))
        .map(Into::into)
}

/// What the client in `slot` raised since `heard`'s last read of its event
/// ring (`events` at `eventSequence` `seq`), in one scan against one
/// cursor: whether it fired (a shot one of `fire`), and the step `step`
/// names among the events, `Some(true)` if any was sprinted. The read is
/// kept, so each event is heard once.
pub(crate) fn read_ring<E: PartialEq>(
    heard: &mut std::collections::HashMap<usize, i32>,
    slot: usize,
    seq: i32,
    events: &[E; 4],
    fire: &[E],
    step: impl Fn(&E) -> Option<bool>,
) -> (bool, Option<bool>) {
    let prev = heard.insert(slot, seq).unwrap_or(seq);
    let (mut fired, mut stepped) = (false, None::<bool>);
    for k in prev.max(seq - 4)..seq {
        let e = &events[(k & 3) as usize];
        fired |= fire.contains(e);
        if let Some(sprint) = step(e) {
            stepped = Some(stepped.unwrap_or(false) | sprint);
        }
    }
    (fired, stepped)
}

/// A shot's line passing a bot's chest within this is a near miss
/// (`driver`'s `near_miss`).
pub(crate) const NEAR_MISS: f32 = 64.0;
/// How far a CoD2 or CoD4 shot's line runs ([`gunfire`]): both games'
/// `Bullet_Fire` range for a rifle or a gun.
const SHOT_REACH: f32 = 8192.0;

/// How far `chest` lies off a shot's `line`, the eye to its end, where it
/// lies between the two: none for a shot fired away from it or stopped
/// short of it.
pub(crate) fn line_pass(line: ([f32; 3], [f32; 3]), chest: glam::Vec3) -> Option<f32> {
    let eye = glam::Vec3::from(line.0);
    let along = glam::Vec3::from(line.1) - eye;
    let t = (chest - eye).dot(along) / along.length_squared();
    let d = (eye + along * t).distance(chest);
    (t > 0.0 && t < 1.0).then_some(d)
}

/// The gunfire the client in `source` makes, chest high on its body at
/// `origin` with its eye `view_height` over it, its line out along `view`
/// (wire degrees) to [`SHOT_REACH`]. CoD2 and CoD4 hand the bots no
/// round's end, so a line that passes within twice [`NEAR_MISS`] of one of
/// `chests` is cut where `stop`, a shot trace's fraction, says the world
/// stops a round, as CoD1's ends where its round stopped: a shot a wall
/// takes is no near miss. Any other line goes untraced, as no near miss
/// reads it.
pub(crate) fn gunfire(
    source: usize,
    origin: [f32; 3],
    view_height: f32,
    view: [f32; 3],
    chests: impl IntoIterator<Item = glam::Vec3>,
    stop: impl FnOnce(glam::Vec3, glam::Vec3) -> f32,
) -> Noise {
    let eye = glam::Vec3::from(origin) + glam::Vec3::Z * view_height;
    let forward = vcod_common::x87::angle_vectors(view.into())[0];
    let mut end = eye + forward * SHOT_REACH;
    let line = (eye.into(), end.into());
    let near = |c| line_pass(line, c).is_some_and(|d| d < 2.0 * NEAR_MISS);
    if chests.into_iter().any(near) {
        end = eye.lerp(end, fguard::clamp(stop(eye, end), 0.0, 1.0));
    }
    Noise {
        at: chest(origin, view_height),
        source,
        radius: HEAR_GUNFIRE,
        line: Some((eye.into(), end.into())),
        kind: NoiseKind::Gunfire,
    }
}

/// The blast of `source`'s missile going off at `at`.
pub(crate) fn blast(source: usize, at: [f32; 3]) -> Noise {
    Noise {
        at,
        source,
        radius: HEAR_BLAST,
        line: None,
        kind: NoiseKind::Blast,
    }
}

/// A step of `source`'s feet at `feet`, a sprinted one carrying farther.
pub(crate) fn step(feet: [f32; 3], source: usize, sprint: bool) -> Noise {
    Noise {
        at: feet,
        source,
        radius: if sprint { HEAR_SPRINT } else { HEAR_STEP },
        line: None,
        kind: NoiseKind::Step,
    }
}

/// `source`'s bomb plant or defuse sound, played where he stands at `at`.
pub(crate) fn objective_sound(source: usize, at: [f32; 3]) -> Noise {
    Noise {
        at,
        source,
        radius: HEAR_OBJECTIVE,
        line: None,
        kind: NoiseKind::Objective,
    }
}

/// A heard step's bearing error for the bot in `slot` on `tick`, degrees
/// counter-clockwise: a hash of the two, spread evenly over
/// [`STEP_ERROR_DEG`] either way at skill `level`.
pub(crate) fn step_error(slot: usize, tick: i32, level: f32) -> f32 {
    let r = super::posts::draw(slot, tick as u32, STEP_SALT);
    let u = (r >> 40) as f32 / (1u64 << 24) as f32;
    (2.0 * u - 1.0) * super::skill::by_level(&STEP_ERROR_DEG, level)
}

/// The step `listener`, its feet at `at` and its eye `eye_height` over
/// them, hears among `steps` on `tick`: the nearest within its range
/// scaled by `skill`'s hearing, made by a client not on its side
/// (`teams`) and not itself, turned about the feet by [`step_error`] and
/// set level at the eye. `steps` hold playing clients' steps only.
pub(crate) fn heard_step(
    steps: &[Noise],
    listener: usize,
    teams: &[i32],
    at: [f32; 3],
    eye_height: f32,
    skill: &Skill,
    tick: i32,
) -> Option<[f32; 3]> {
    let mine = teams.get(listener).copied();
    let n = steps
        .iter()
        .filter(|n| n.kind == NoiseKind::Step && n.source != listener)
        .filter(|n| !same_team(mine, teams.get(n.source).copied()))
        .map(|n| (dist_sq(at, n.at), n))
        .filter(|(d, n)| *d < (n.radius * skill.hearing).powi(2))
        .min_by(|a, b| a.0.total_cmp(&b.0))?
        .1;
    let (s, c) = step_error(listener, tick, skill.level)
        .to_radians()
        .sin_cos();
    let (x, y) = (n.at[0] - at[0], n.at[1] - at[1]);
    Some([
        at[0] + x * c - y * s,
        at[1] + x * s + y * c,
        at[2] + eye_height,
    ])
}

/// A hit a bot felt: the attacker, the time it was read, the direction it
/// came along.
pub(crate) type HitFelt = (usize, i32, [f32; 3]);

/// A bot's hit off its `damageEvent` latch (the event last read and the
/// hit it gave): an `event` other than the last is a hit by `attacker`,
/// the client last named with the time he hit, if that was under a second
/// before `now`, along `dir` (zero for none).
pub(crate) fn feel_hit<E: PartialEq>(
    latch: &mut (E, Option<HitFelt>),
    event: E,
    attacker: Option<(usize, i32)>,
    dir: impl FnOnce() -> Option<glam::Vec3>,
    now: i32,
) -> Option<HitFelt> {
    if latch.0 != event {
        latch.0 = event;
        latch.1 = attacker
            .filter(|&(_, t)| (0..1000).contains(&now.wrapping_sub(t)))
            .map(|(a, _)| (a, now, dir().unwrap_or(glam::Vec3::ZERO).to_array()));
    }
    latch.1
}

/// [`BotView::hurt`] off the hit [`feel_hit`] gave: reported for
/// [`HURT_MS`] while `plays` says the attacker still plays.
pub(crate) fn hurt_of(
    hit: Option<HitFelt>,
    now: i32,
    plays: impl Fn(usize) -> bool,
) -> Option<Hurt> {
    let (a, at, dir) = hit?;
    let ago_ms = now.wrapping_sub(at);
    if !(0..HURT_MS).contains(&ago_ms) || !plays(a) {
        return None;
    }
    Some(Hurt {
        slot: a,
        ago_ms,
        dir,
    })
}
/// A lost enemy is remembered this far along its last velocity, seconds.
const MEMORY_LEAD_S: f32 = 0.5;

/// A tracked target in sight is kept over a new one unless the new one
/// stands nearer than this share of its range: picked nearest-first every
/// refresh, a bot between two enemies at like range swapped targets, and
/// paid a fresh reaction and full aim error, at each swap.
pub(crate) const RETARGET_RATIO: f32 = 0.6;

/// Whether `at` lies inside the sight cone `fov` degrees across about the
/// view `view` (wire degrees, pitch down) from `eye`.
pub(crate) fn in_sight_cone(eye: glam::Vec3, view: [f32; 3], at: glam::Vec3, fov: f32) -> bool {
    fov >= 360.0
        || (at - eye).normalize_or_zero().dot(view_forward(view)) >= (fov * 0.5).to_radians().cos()
}

/// The unit forward of the view `view` (wire degrees, pitch down).
fn view_forward(view: [f32; 3]) -> glam::Vec3 {
    let [pitch, yaw, _] = view.map(f32::to_radians);
    glam::Vec3::new(
        pitch.cos() * yaw.cos(),
        pitch.cos() * yaw.sin(),
        -pitch.sin(),
    )
}

/// A fight's switch to a newcomer ([`pick_enemy`]): the thinks the
/// tracked target has been held, whether each candidate lies in the
/// central view ([`eyes::CENTRAL_DEG`]), in the candidates' order, and the
/// enemies in sight when the target was taken, a bit a slot
/// ([`EnemyView::beside`]): those are never newcomers.
#[derive(Clone, Copy)]
pub(crate) struct Switch<'a> {
    pub held: u32,
    pub central: &'a [bool],
    pub known: u64,
}

/// `slot`'s bit in an [`EnemyView::beside`] mask; none past 63.
fn slot_bit(slot: usize) -> u64 {
    1u64.checked_shl(slot as u32).unwrap_or(0)
}

/// The enemy a bot fights from `order`, the candidates' (squared range,
/// slot) nearest first; `sighted(i)` traces the `i`th and gives its view
/// when the eye line reaches it. The `attacker` of a fresh hit in sight
/// comes first, then, while a `tracked` target is in sight, a new one
/// nearer than [`RETARGET_RATIO`] of its range. With `switch`, that
/// target, held [`eyes::SWITCH_HOLD_TICKS`], gives way next to the
/// nearest newcomer (an enemy not in sight when it was taken) in the
/// central view inside [`eyes::SWITCH_RATIO`] of its range. Then the
/// tracked one, then the nearest.
pub(crate) fn pick_enemy(
    order: &[(f32, usize)],
    attacker: Option<usize>,
    tracked: Option<usize>,
    switch: Option<Switch>,
    sighted: impl Fn(usize) -> Option<EnemyView>,
) -> Option<EnemyView> {
    let find = |slot: Option<usize>| {
        let i = order.iter().position(|c| Some(c.1) == slot)?;
        Some((order[i].0, sighted(i)?))
    };
    if let Some((_, e)) = find(attacker) {
        return Some(e);
    }
    let held = find(tracked);
    let new = |i: &usize| Some(order[*i].1) != tracked && Some(order[*i].1) != attacker;
    let reach = held.map_or(f32::INFINITY, |(d, _)| d * RETARGET_RATIO * RETARGET_RATIO);
    // The retarget runs first: a farther central newcomer never beats a
    // much nearer enemy.
    if let Some(e) = (0..order.len())
        .filter(|i| order[*i].0 < reach && new(i))
        .find_map(&sighted)
    {
        return Some(e);
    }
    let switch = switch
        .filter(|s| s.held >= eyes::SWITCH_HOLD_TICKS)
        .zip(held)
        .map(|(s, (d, _))| (s, d * eyes::SWITCH_RATIO * eyes::SWITCH_RATIO));
    // The switch skips the ones the retarget found out of sight.
    (0..order.len())
        .filter(|i| {
            switch.is_some_and(|(s, far)| {
                s.central[*i]
                    && (reach..far).contains(&order[*i].0)
                    && s.known & slot_bit(order[*i].1) == 0
            }) && new(i)
        })
        .find_map(&sighted)
        .or(held.map(|(_, e)| e))
}

/// The point a bot aims at on a body standing at `origin` with its eye
/// `eye_height` over it: two thirds of the way up to the eye, 40 on a
/// standing body, 26.7 crouched, 7.3 prone, so a crouched or prone enemy
/// is not shot over.
pub(crate) fn chest(origin: [f32; 3], eye_height: f32) -> [f32; 3] {
    [origin[0], origin[1], origin[2] + eye_height * (2.0 / 3.0)]
}

/// Where a bot aims at an enemy whose chest is `chest` and eye `eye`, given
/// whether the line from its own eye reaches a point: the chest, or over a
/// wall that covers the chest but not the eye, the head; `None` when the
/// line reaches neither. Aimed at a chest behind cover, every round goes
/// into the cover.
pub(crate) fn aim_point(
    chest: [f32; 3],
    eye: [f32; 3],
    clear: impl Fn([f32; 3]) -> bool,
) -> Option<[f32; 3]> {
    [chest, eye].into_iter().find(|p| clear(*p))
}

/// A client a bot may fight, as its game's playerstate places it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seen {
    pub(crate) slot: usize,
    pub(crate) origin: glam::Vec3,
    pub(crate) eye: glam::Vec3,
    /// The eye's height over `origin`, which places the chest ([`chest`]).
    pub(crate) view_height: f32,
    pub(crate) velocity: [f32; 3],
}

/// The bot looking for an enemy: where it stands, its eye and view (wire
/// degrees), its sight cone, and the target it tracks and the attacker of a
/// fresh hit, both seen wherever they stand.
pub(crate) struct Looker {
    pub(crate) origin: glam::Vec3,
    pub(crate) eye: glam::Vec3,
    pub(crate) view: [f32; 3],
    pub(crate) fov: f32,
    pub(crate) tracked: Option<usize>,
    pub(crate) attacker: Option<usize>,
    /// With [`Bot::eyes`] on, how a new enemy is spotted ([`eyes::spot`]).
    pub(crate) eyes: Option<Eyes>,
}

/// A looker's eyes on: its spotting chance and what each refresh's draw
/// is made of.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Eyes {
    /// [`Skill::spot_base`].
    pub(crate) base: u16,
    /// The looker's slot and the refresh's sv_time, ms.
    pub(crate) slot: usize,
    pub(crate) now: i32,
    /// The path's heading (a flat unit) while a side watch turns the view
    /// off it: an enemy is as near the view as the nearer of the two
    /// ([`Bot::side_ahead`]).
    pub(crate) ahead: Option<glam::Vec3>,
    /// The looker's own flat speed, units/s ([`eyes::spot`]); 0 with
    /// [`eyes::Parts::roll`] off.
    pub(crate) pace: f32,
    /// [`eyes::Parts::spot`]: `sight_enemy` rolls for a new enemy.
    pub(crate) spot: bool,
    /// [`eyes::Parts::switch`]: a fight may switch to a newcomer.
    pub(crate) switch: bool,
    /// With `switch`, the thinks since the tracked target was taken
    /// ([`Switch`]); none with no target.
    pub(crate) held: Option<u32>,
    /// The enemies in sight when the tracked target was taken
    /// ([`Switch::known`]).
    pub(crate) known: u64,
}

/// Salts [`Eyes::draw`] apart from the other `posts::draw`s.
const EYES_SALT: u32 = 0x6579_6500;

impl Eyes {
    /// The eyes of `bot` in `slot` at `now`, its body moving at `velocity`
    /// (units/s): with awareness on and [`Bot::eyes`]' spotting or switch
    /// part, else none, and every enemy in the cone is spotted.
    /// Awareness, because only an aware bot names its target as tracked
    /// ([`tracked_and_fov`]): an unaware one would roll for its own target.
    pub(crate) fn of(bot: Option<&Bot>, slot: usize, now: i32, velocity: [f32; 3]) -> Option<Eyes> {
        use eyes::Part;
        let on = |b: &&Bot| b.aware && (b.sees(Part::Spot) || b.sees(Part::Switch));
        bot.filter(on).map(|b| Eyes {
            base: b.skill.spot_base,
            pace: if b.sees(Part::Roll) {
                glam::Vec2::new(velocity[0], velocity[1]).length()
            } else {
                0.0
            },
            spot: b.sees(Part::Spot),
            switch: b.sees(Part::Switch),
            held: (b.target.as_ref())
                .filter(|_| b.sees(Part::Switch))
                .map(|t| b.clock.wrapping_sub(t.since)),
            known: b.target.as_ref().map_or(0, |t| t.known),
            slot,
            now,
            ahead: b
                .side_ahead
                .map(|y| glam::Vec2::from_angle(y.to_radians()).extend(0.0)),
        })
    }

    /// This refresh's draw for the enemy in `target`: a hash of the
    /// looker, the time and the target, so threads draw as one.
    pub(super) fn draw(&self, target: usize) -> u32 {
        (super::posts::draw(self.slot, self.now as u32, EYES_SALT ^ target as u32) >> 32) as u32
    }
}

/// The target `bot` tracks while aware, and its sight cone; a slot with no
/// brain sees with the default skill.
pub(crate) fn tracked_and_fov(bot: Option<&Bot>) -> (Option<usize>, f32) {
    let tracked = bot
        .and_then(|b| b.target_slot())
        .filter(|_| bot.is_none_or(|b| b.aware));
    let fov = bot.map_or(Skill::default().fov_deg, |b| b.skill.fov_deg);
    (tracked, fov)
}

/// Whether a client on `theirs` is a foe of one on `mine`: everyone in `dm`
/// and to a player on neither side, else only the other side.
pub(crate) fn foe(dm: bool, mine: i32, theirs: i32) -> bool {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    dm || !(mine == TEAM_AXIS || mine == TEAM_ALLIES)
        || (theirs != mine && (theirs == TEAM_AXIS || theirs == TEAM_ALLIES))
}

/// Whether `a` and `b` are on one side, axis or allies.
pub(crate) fn same_team(a: Option<i32>, b: Option<i32>) -> bool {
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
    a.is_some_and(|a| (a == TEAM_AXIS || a == TEAM_ALLIES) && Some(a) == b)
}

/// An enemy in range and in the cone (or known) as [`sight_enemy`] lines
/// them up: its squared range, its eye, its chest's degrees off the view
/// (0 with the looker's eyes off), its view aimed at the chest, and how
/// the looker's eyes took it (none when they skip it).
struct InView {
    range_sq: f32,
    eye: glam::Vec3,
    off_deg: f32,
    view: EnemyView,
    eyes: Option<eyes::Candidate>,
}

/// The enemy in sight `me` fights of `foes` ([`pick_enemy`]): those within
/// [`SHOOT_RANGE`], the tracked one and the attacker wherever they stand
/// and the rest inside the sight cone, nearest first and by slot on a tie,
/// each aimed at where `clear` says the eye line reaches ([`aim_point`]).
/// With `me.eyes` spotting, one of the rest is a candidate only when spotted on this
/// refresh ([`eyes::spot`], before its trace), and the one picked carries
/// its reaction stretch ([`eyes::slow`]); a 360-degree view skips both.
/// With `me.eyes` holding a target ([`Eyes::held`]), the fight may switch
/// to a newcomer in the central view ([`Switch`]). With the switch on, a
/// new target carries the other enemies in sight as it is picked
/// ([`EnemyView::beside`]), each traced once more.
pub(crate) fn sight_enemy(
    me: &Looker,
    foes: impl IntoIterator<Item = Seen>,
    clear: impl Fn([f32; 3]) -> bool,
) -> Option<EnemyView> {
    let looks = me.eyes.filter(|_| me.fov < 360.0);
    let forward = me.eyes.map(|_| view_forward(me.view));
    let mut candidates: Vec<InView> = Vec::new();
    for s in foes {
        let d = dist_sq(me.origin.into(), s.origin.into());
        if d > SHOOT_RANGE * SHOOT_RANGE {
            continue;
        }
        let chest = chest(s.origin.into(), s.view_height);
        let known = Some(s.slot) == me.tracked || Some(s.slot) == me.attacker;
        if !known && !in_sight_cone(me.eye, me.view, chest.into(), me.fov) {
            continue;
        }
        let off_deg = forward.map_or(0.0, |f| {
            let line = (glam::Vec3::from(chest) - me.eye).normalize_or_zero();
            fguard::clamp(line.dot(f), -1.0, 1.0).acos().to_degrees()
        });
        let spotted = match (looks.filter(|e| e.spot && !known), forward) {
            (Some(e), Some(f)) => {
                let c = eyes::Candidate::of(
                    me.eye,
                    f,
                    e.ahead,
                    chest.into(),
                    s.view_height,
                    s.velocity.into(),
                );
                if !eyes::spot(&c, me.fov, e.base, e.draw(s.slot), e.pace) {
                    continue;
                }
                Some(c)
            }
            _ => None,
        };
        candidates.push(InView {
            range_sq: d,
            eye: s.eye,
            off_deg,
            view: EnemyView {
                slot: s.slot,
                origin: chest,
                eye: (s.origin + glam::Vec3::Z * s.view_height).into(),
                velocity: s.velocity,
                slow: 0,
                beside: 0,
            },
            eyes: spotted,
        });
    }
    candidates
        .sort_by(|a, b| (a.range_sq.total_cmp(&b.range_sq)).then(a.view.slot.cmp(&b.view.slot)));
    let sighted = |i: usize| {
        let c = &candidates[i];
        let origin = aim_point(c.view.origin, c.eye.into(), &clear)?;
        Some(EnemyView { origin, ..c.view })
    };
    let order: Vec<(f32, usize)> = (candidates.iter())
        .map(|c| (c.range_sq, c.view.slot))
        .collect();
    let held = me.eyes.and_then(|e| e.held);
    let central: Vec<bool> = match held {
        Some(_) => (candidates.iter())
            .map(|c| c.off_deg <= eyes::CENTRAL_DEG)
            .collect(),
        None => Vec::new(),
    };
    let switch = held.map(|held| Switch {
        held,
        central: &central,
        known: me.eyes.map_or(0, |e| e.known),
    });
    let picked = pick_enemy(&order, me.attacker, me.tracked, switch, sighted)?;
    let taken = me.eyes.is_some_and(|e| e.switch) && Some(picked.slot) != me.tracked;
    let beside = if taken {
        (0..order.len())
            .filter(|&i| order[i].1 != picked.slot && sighted(i).is_some())
            .fold(0, |m, i| m | slot_bit(order[i].1))
    } else {
        0
    };
    // Only its head is seen when the aim point is not its chest.
    let slow = (candidates.iter())
        .find(|c| c.view.slot == picked.slot)
        .and_then(|c| Some(eyes::slow(c.eyes.as_ref()?, picked.origin != c.view.origin)))
        .unwrap_or(0);
    Some(EnemyView {
        slow,
        beside,
        ..picked
    })
}

/// How long a bot keeps walking to one sidestep before it picks again.
const SIDESTEP_HOLD_MS: i32 = 3000;
/// A sidestep this near across is reached: the bot picks again if the line
/// is still blocked from there.
const SIDESTEP_REACHED: f32 = 16.0;

/// The sidestep a bot at `at` keeps walking to: `held`, the spot and the
/// sv_time it was picked, while it is not yet reached, not
/// [`SIDESTEP_HOLD_MS`] old and `clear` still passes it. Picked afresh
/// every tick, the nearest spot moves with the body and a moving
/// teammate's line, and the bot jitters between spots.
pub(crate) fn held_sidestep(
    held: Option<([f32; 3], i32)>,
    now_ms: i32,
    at: glam::Vec3,
    clear: impl Fn(glam::Vec3) -> bool,
) -> Option<[f32; 3]> {
    let (p, since) = held?;
    let v = glam::Vec3::from(p);
    (now_ms.wrapping_sub(since) < SIDESTEP_HOLD_MS
        && (v - at).truncate().length() > SIDESTEP_REACHED
        && clear(v))
    .then_some(p)
}

/// How far round a teammate's box a shot is held, units: aim error and
/// spread put a round a few units off the line.
const FRIEND_MARGIN: f32 = 8.0;

/// Whether the line from `eye` to `target` crosses any of `friends`' boxes
/// (`(mins, maxs)`, world), each grown by [`FRIEND_MARGIN`], short of the
/// target: a round fired at the target would strike a teammate first.
pub(crate) fn friend_in_line(
    eye: glam::Vec3,
    target: glam::Vec3,
    friends: &[(glam::Vec3, glam::Vec3)],
) -> bool {
    let m = glam::Vec3::splat(FRIEND_MARGIN);
    friends
        .iter()
        .any(|(lo, hi)| crate::game::combat::ray_box(eye, target, *lo - m, *hi + m).is_some())
}

/// Whether any of `friends` (origins) stands within `radius` of a shell's
/// path from `from` to `to`: wherever along it the shell bursts, its splash
/// reaches him. `G_RadiusDamage` measures a client from the blast to his
/// origin (combat doc 14.1).
pub(crate) fn friend_in_splash(
    from: glam::Vec3,
    to: glam::Vec3,
    radius: f32,
    friends: impl IntoIterator<Item = glam::Vec3>,
) -> bool {
    let path = to - from;
    friends.into_iter().any(|f| {
        let t = fguard::clamp(
            (f - from).dot(path) / path.length_squared().max(1e-6),
            0.0,
            1.0,
        );
        (from + path * t).distance(f) < radius
    })
}

/// The gunfire or blast `listener` hears loudest from `at`: the one nearest
/// relative to its range scaled by `hearing` ([`Skill::hearing`]), first
/// in recorded order on a tie. A step is never one. Teammates' fights count
/// too: a friend shooting means an enemy close to him. The server leaves
/// out those its teammates nearer the noise answer instead
/// (`team::answers`).
pub(crate) fn loudest(
    noises: &[Noise],
    listener: usize,
    at: [f32; 3],
    hearing: f32,
) -> Option<[f32; 3]> {
    noises
        .iter()
        .filter(|n| n.kind.fight() && n.source != listener)
        .map(|n| (dist_sq(at, n.at).sqrt() / (n.radius * hearing), n.at))
        .filter(|(f, _)| *f < 1.0)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, p)| p)
}

/// A spot worth a look: where a seen enemy was lost, or a noise.
#[derive(Clone, Copy, Debug)]
pub(super) struct Recall {
    pub(super) at: [f32; 3],
    /// Where the walk's look at it aims: a seen enemy's eye there (its
    /// feet plus the view height it had), a noise's own point.
    pub(super) eye: [f32; 3],
    /// Ticks before it is dropped.
    pub(super) ticks: u32,
    /// A seen enemy's spot; a noise does not replace it.
    pub(super) seen: bool,
    /// Ticks left of the walk's look at it, drawn from
    /// [`RECALL_LOOK_TICKS`] when the look starts: the memory and its
    /// chase outlast it.
    pub(super) look: Option<u32>,
}

/// The ticks a walk's look at one remembered or heard spot lasts, least
/// and most (2 to 4 s). Held for the whole memory, the view rested on a
/// spot through walls for up to 15 s.
pub(super) const RECALL_LOOK_TICKS: (u32, u32) = (40, 80);

/// A walker's look round at a heard fight it does not go to
/// ([`Bot::glance_at`]), in the bot's thinks.
#[derive(Clone, Copy, Debug)]
pub(super) struct Glance {
    /// The fight's last noise.
    at: [f32; 3],
    /// The think the view turns on, and the one the look ends on.
    from: u32,
    until: u32,
}

/// The ticks a [`Glance`] lasts past the turn's delay, least and most (1.5
/// to 2.5 s, up to half a second of it the turn), and the least ticks from
/// its end to the next.
const GLANCE_TICKS: (u32, u32) = (30, 50);
const GLANCE_REST: u32 = 40;

/// A bot on its way to a heard spot whose body stays within
/// [`HEADWAY_REACH`] of one place for [`HEADWAY_TICKS`] (5 s) gives the
/// fight up and passes over its noises for [`QUIT_TICKS`] (10 s).
const HEADWAY_REACH: f32 = 96.0;
const HEADWAY_TICKS: u32 = 100;
const QUIT_TICKS: u32 = 200;

impl Bot {
    /// The remembered spot not yet reached, else this tick's noise. The same
    /// rule [`Bot::remember`] applies a tick later, so the two agree.
    pub(super) fn recall_goal(&self, view: &BotView) -> Option<[f32; 3]> {
        self.hunt_goal(view).or_else(|| {
            view.noise
                .filter(|n| !arrived(view.origin, *n) && self.heeds(*n, view))
        })
    }

    /// Whether a noise at `at` counts: not at a spot the bot passes over,
    /// nor from a fight it just gave up ([`Bot::track_headway`]), but for
    /// a man in it who hits the bot.
    fn heeds(&self, at: [f32; 3], view: &BotView) -> bool {
        !self.passes_over(at)
            && (hit_from(view, at)
                || !self.quit_fight.is_some_and(|(p, until)| {
                    self.clock < until && dist_sq(p, at) < SAME_FIGHT * SAME_FIGHT
                }))
    }

    /// Gives up a heard fight the bot gets nowhere toward
    /// ([`HEADWAY_TICKS`]). Held for as long as it shoots, it kept a bot
    /// pressed against a step on mp_ship at (5201, 4, 414) for 17 s.
    pub(super) fn track_headway(&mut self, view: &BotView) {
        let Some(r) = (self.recall).filter(|r| !r.seen && self.goal(view) == Goal::To(r.at)) else {
            self.headway = None;
            return;
        };
        let (from, ticks) = match self.headway {
            Some((from, n)) if dist_sq(view.origin, from) < HEADWAY_REACH * HEADWAY_REACH => {
                (from, n + 1)
            }
            _ => (view.origin, 0),
        };
        self.headway = Some((from, ticks));
        if ticks >= HEADWAY_TICKS {
            self.quit_fight = Some((r.at, self.clock + QUIT_TICKS));
            self.recall = None;
            self.headway = None;
        }
    }

    /// A noise at `at` from a fight that does not take the heard spot
    /// `held`: nearer the bot than that, or behind it on the way there, it
    /// draws the walk's look for [`GLANCE_TICKS`]. With the look left on the
    /// way, bots died to shots from behind a sixth more often. Within
    /// [`SAME_FIGHT`] of the spot the bot stands between the two: there the
    /// look goes to whichever shot last, at once ([`Bot::remember`] ends it
    /// at the held fight's next shot). Held to its glance there, it was shot
    /// from the fight it walked to instead.
    fn glance_at(&mut self, at: [f32; 3], held: [f32; 3], view: &BotView) {
        let o = view.origin;
        let behind = (at[0] - o[0]) * (held[0] - o[0]) + (at[1] - o[1]) * (held[1] - o[1]) < 0.0;
        if !behind && dist_sq(o, at) >= dist_sq(o, held) {
            return;
        }
        let (lo, hi) = GLANCE_TICKS;
        if dist_sq(o, held) < SAME_FIGHT * SAME_FIGHT {
            self.glance = Some(Glance {
                at,
                from: self.clock,
                until: self.clock + lo,
            });
            return;
        }
        match self.glance.as_mut() {
            Some(g) if self.clock < g.until => {
                if dist_sq(g.at, at) < SAME_FIGHT * SAME_FIGHT {
                    g.at = at;
                }
            }
            Some(g) if self.clock < g.until + GLANCE_REST => {}
            _ => {
                let from = self.clock + self.skill.noise_turn_ticks;
                let until = from + lo + self.rand_below(hi - lo + 1);
                self.glance = Some(Glance { at, from, until });
            }
        }
    }

    /// Where a glance under way on the think `clock` looks.
    pub(super) fn glancing(&self, clock: u32) -> Option<[f32; 3]> {
        self.glance
            .filter(|g| (g.from..g.until).contains(&clock))
            .map(|g| g.at)
    }

    /// Gives up a remembered or heard spot the bot cannot close on: its
    /// follower walked out the plan to it ([`Bot::walked_to`]) and the body
    /// came no [`super::SHORT_GAIN`] nearer in [`super::SHORT_TICKS`]. The
    /// spot is passed over for [`super::SHUN_TICKS`], a noise heard there
    /// again included. A tank's shells struck a wall 272 units over the
    /// floor of mp_cassino's (2950, -2892), the plan to each blast ended on
    /// that floor, and a bot pressed the wall under it for 12 s, every shell
    /// renewing the spot.
    pub(super) fn track_recall(&mut self, view: &BotView) {
        let spot = self.recall.map(|r| r.at).or(view.noise);
        let Some(p) = spot.filter(|p| self.walked_to == Some(*p)) else {
            self.recall_short = None;
            return;
        };
        let d = dist_sq(view.origin, p).sqrt();
        let (best, ticks) = match self.recall_short {
            Some((at, best, ticks)) if at == p && d > best - super::SHORT_GAIN => (best, ticks + 1),
            _ => (d, 0),
        };
        if ticks >= super::SHORT_TICKS {
            self.shunned.push((p, super::SHUN_TICKS));
            self.recall = None;
            self.recall_short = None;
        } else {
            self.recall_short = Some((p, best, ticks));
        }
    }

    /// A driver whose route ran out on its goal, or found none from a node
    /// on it, is as near as the hull goes: a remembered or heard spot that
    /// goal looks at counts as looked at, and is passed over as one the
    /// walk gave up on ([`Bot::track_recall`]). Kept, the hull sat idle
    /// 80 to 180 units off it, out of [`arrived`]'s reach, until a roam's
    /// swap reset the idle wait.
    pub(super) fn hull_at_recall(&mut self, view: &BotView) {
        if let Goal::To(p) = self.goal(view)
            && self.recall_goal(view) == Some(p)
        {
            self.shunned.push((p, super::SHUN_TICKS));
            self.recall = None;
            self.recall_short = None;
        }
    }

    /// Keeps [`Bot::recall`] current: a visible enemy is remembered where it
    /// is headed; out of sight the memory runs down and is dropped on
    /// arrival or inside a burning hull's reach; a noise replaces anything
    /// but a seen enemy's spot or a heard one it does not retune
    /// ([`Bot::retunes`]), which draws a glance ([`Bot::glance_at`]), and
    /// one inside a hull's reach is not kept.
    /// Kept, a hull's first blast was a point goal the hull's reach holds
    /// the bot short of ([`Bot::goal`]) for the noise's whole memory, 9 s
    /// on mp_cassino at (4377, -1450, 144).
    pub(super) fn remember(&mut self, view: &BotView) {
        if let Some(e) = view.enemy {
            #[cfg(any(test, feature = "testing"))]
            {
                self.seen_slot = Some(e.slot);
            }
            let lead = |i: usize| e.origin[i] + e.velocity[i] * MEMORY_LEAD_S;
            self.search_ticks = self.search_draw(view);
            // Once he is lost the look goes to his spot, not on to a noise.
            self.glance = None;
            self.recall = Some(Recall {
                at: [lead(0), lead(1), e.origin[2]],
                eye: [lead(0), lead(1), e.eye[2]],
                ticks: self.skill.memory_ticks,
                seen: true,
                look: None,
            });
            return;
        }
        if let Some(r) = self.recall.as_mut() {
            r.ticks = r.ticks.saturating_sub(1);
            r.look = r.look.map(|n| n.saturating_sub(1));
        }
        let hunted = self.hunt_arrived(view);
        self.hunts += u32::from(hunted);
        if hunted
            || self.recall.is_some_and(|r| {
                r.ticks == 0
                    || arrived(view.origin, r.at)
                    || wreck_near(&view.wrecks, r.at).is_some()
            })
        {
            self.recall = None;
        }
        let Some(at) = view
            .noise
            .filter(|&n| self.heeds(n, view) && wreck_near(&view.wrecks, n).is_none())
        else {
            return;
        };
        let mut to = at;
        if let Some(r) = self.recall {
            if r.seen {
                return;
            }
            if !self.retunes(r, at, view) {
                self.glance_at(at, r.at, view);
                return;
            }
            // Its own fight's shots renew a spot this near, and turn the
            // look, but do not move it: two men 361 apart, one on either
            // side, sent a bot to and fro on mp_toujane's ledge for 7 s.
            let near = |a, b| dist_sq(a, b) < SAME_FIGHT * SAME_FIGHT;
            if near(at, r.at) && near(view.origin, r.at) {
                to = r.at;
                self.glance = None;
            }
        }
        self.recall = Some(Recall {
            at: to,
            eye: at,
            ticks: self.skill.noise_ticks,
            seen: false,
            look: None,
        });
    }

    /// Whether a noise at `at` takes the place of the heard spot `r`: one
    /// from the same fight, one well nearer the bot ([`RETARGET_RATIO`], as
    /// a new enemy must be), one from the side a hit just came from, or any
    /// once `r` has gone [`QUIET_TICKS`] without a noise of its own fight.
    /// Kept to the newest, two fights shooting in turns flipped the goal: a
    /// bot's at a ledge on mp_toujane 40 times in 12 s, a climber's on the
    /// rungs, and a tank driver's every tick or two on mp_cassino. Freed by
    /// a hit for any noise, a bot shot from behind turned back to the fight
    /// ahead at each of its shots.
    fn retunes(&self, r: Recall, at: [f32; 3], view: &BotView) -> bool {
        self.skill.noise_ticks.saturating_sub(r.ticks) >= QUIET_TICKS
            || dist_sq(at, r.at) < SAME_FIGHT * SAME_FIGHT
            || dist_sq(view.origin, at)
                < RETARGET_RATIO * RETARGET_RATIO * dist_sq(view.origin, r.at)
            || hit_from(view, at)
    }
}

/// Whether `at` lies, seen flat, within 45 degrees of the side a hit in the
/// last [`super::fight::HURT_LOOK_MS`] came from.
fn hit_from(view: &BotView, at: [f32; 3]) -> bool {
    view.hurt.is_some_and(|h| {
        let to = glam::Vec2::new(at[0] - view.origin[0], at[1] - view.origin[1]);
        let back = -glam::Vec2::new(h.dir[0], h.dir[1]);
        h.ago_ms < super::fight::HURT_LOOK_MS
            && to.dot(back) > std::f32::consts::FRAC_1_SQRT_2 * to.length() * back.length()
    })
}

/// Ticks a heard spot holds against another fight's noise after its own was
/// last the noise the bot was given ([`loudest`], one a tick), 2 s. A fight
/// that goes on under a louder one, or that two nearer teammates answer,
/// runs them out too.
const QUIET_TICKS: u32 = 40;

/// Noises this near a heard spot are its fight: they move the spot.
const SAME_FIGHT: f32 = 400.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::tests::*;
    use vcod_common::pmove::cmd::ANGLE2SHORT;

    /// A bot that saw an enemy 500 east, stood, his chest 40 and his eye
    /// 60 over his feet, and lost him; then runs north under the memory.
    fn ran_on() -> (Bot, BotView) {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.view = [0.0; 3];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [500.0, 0.0, 104.0],
            eye: [500.0, 0.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        bot.think(&v);
        v.enemy = None;
        v.waypoint = Some([0.0, 500.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        (bot, v)
    }

    /// The walk's look at a lost enemy's spot aims at his eye there, level
    /// with the bot's own, not 2 degrees down at the chest.
    #[test]
    fn the_recall_look_aims_at_the_eye() {
        let (mut bot, v) = ran_on();
        let cmd = bot.think(&v);
        let pitch = f32::from(cmd.angles[0] as i16) / ANGLE2SHORT;
        let yaw = f32::from(cmd.angles[1] as i16) / ANGLE2SHORT;
        assert!(yaw.abs() < 0.01, "looks east: {yaw}");
        assert!(pitch.abs() < 0.01, "pitch {pitch}");
        assert_ne!(cmd.right, 0, "the keys keep the path");
    }

    /// The look at the spot lasts its draw of 40 to 80 ticks; the memory,
    /// 100 at level 1, outlives it.
    #[test]
    fn the_recall_look_ends_after_its_draw() {
        for seed in 1..=10u64 {
            let (mut bot, mut v) = ran_on();
            bot.rng = seed;
            let mut looked = 0;
            for _ in 0..90 {
                // The body runs on: no stall spell takes the keys.
                bot.restart_stall(v.origin);
                let cmd = bot.think(&v);
                v.view[1] = f32::from(cmd.angles[1] as i16) / ANGLE2SHORT;
                // Let go, the view turns back north to the path.
                if v.view[1] > 1.0 {
                    break;
                }
                looked += 1;
            }
            let (lo, hi) = RECALL_LOOK_TICKS;
            assert!((lo..=hi).contains(&looked), "seed {seed}: looked {looked}");
            assert!(
                bot.recall.is_some(),
                "seed {seed}: the memory ran out first"
            );
        }
    }

    #[test]
    fn a_lost_enemy_is_looked_for_where_it_was_headed_until_memory_runs_out() {
        let (mut bot, v) = lost([500.0, 0.0, 104.0], [200.0, 0.0, 0.0]);
        bot.wary = false;
        let spot = Goal::To([500.0 + 200.0 * MEMORY_LEAD_S, 0.0, 104.0]);
        assert_eq!(bot.goal(&v), spot);
        for _ in 1..bot.skill.memory_ticks {
            bot.think(&v);
        }
        assert_eq!(bot.goal(&v), spot, "forgotten early");
        bot.think(&v);
        assert_eq!(bot.goal(&v), Goal::Roam, "never forgotten");
    }

    /// A wary bot heads for the server's vantage over the spot, and gives
    /// the spot up before its memory of it runs out.
    #[test]
    fn a_wary_bot_hunts_from_the_vantage_and_gives_up_sooner() {
        let (mut bot, mut v) = lost([500.0, 0.0, 104.0], [0.0; 3]);
        assert_eq!(bot.hunt_query(&v), Some([500.0, 0.0, 104.0]));
        v.hunt = Some([400.0, 150.0, 64.0]);
        assert_eq!(bot.goal(&v), Goal::To([400.0, 150.0, 64.0]));
        let hunt = 70.min(bot.skill.memory_ticks);
        assert!(hunt < bot.skill.memory_ticks);
        for _ in 1..hunt {
            bot.think(&v);
        }
        assert_eq!(bot.goal(&v), Goal::To([400.0, 150.0, 64.0]));
        bot.think(&v);
        bot.think(&v);
        assert_eq!(bot.goal(&v), Goal::Roam, "hunted past its budget");
        assert_eq!(bot.hunt_query(&v), None);
        assert!(bot.recall.is_some(), "the spot is still remembered");
    }

    /// A driver who lost a seen enemy drives for the enemy's spot, not a
    /// vantage 160 to 480 off it: the route swung between the two each time
    /// the enemy came back in sight.
    #[test]
    fn a_driver_hunts_the_spot_itself_not_a_vantage() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = driving(Default::default());
        let spot = [1000.0, 0.0, 104.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: spot,
            eye: spot,
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        bot.think(&v);
        v.enemy = None;
        v.hunt = Some([700.0, 400.0, 64.0]);
        assert_eq!(bot.hunt_query(&v), None);
        assert_eq!(bot.goal(&v), Goal::To(spot));
        v.seat.as_mut().unwrap().seat = 2;
        assert_eq!(bot.hunt_query(&v), Some(spot), "a rider is no driver");
    }

    #[test]
    fn reaching_the_vantage_ends_the_hunt() {
        let (mut bot, mut v) = lost([500.0, 0.0, 104.0], [0.0; 3]);
        v.hunt = Some([400.0, 150.0, 64.0]);
        v.origin = [390.0, 140.0, 64.0];
        bot.think(&v);
        assert!(bot.recall.is_none());
        assert_eq!(bot.tactics()[2], 1);
    }

    #[test]
    fn reaching_the_remembered_spot_with_nothing_there_forgets_it() {
        let (mut bot, mut v) = lost([500.0, 0.0, 104.0], [0.0; 3]);
        v.origin = [470.0, 10.0, 64.0];
        assert_eq!(bot.goal(&v), Goal::Roam);
        bot.think(&v);
        v.origin = [0.0, 0.0, 64.0];
        assert_eq!(bot.goal(&v), Goal::Roam, "the reached spot came back");
    }

    #[test]
    fn a_heard_noise_is_a_goal_that_outlasts_the_tick() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        v.noise = Some([0.0, 900.0, 104.0]);
        assert_eq!(bot.goal(&v), Goal::To([0.0, 900.0, 104.0]));
        bot.think(&v);
        v.noise = None;
        assert_eq!(bot.goal(&v), Goal::To([0.0, 900.0, 104.0]));
    }

    /// Two fights' shots taking turns do not flip the heard spot, on foot,
    /// on the rungs or at the wheel: a bot between two on mp_toujane turned
    /// round at a ledge 40 times in 12 s. The held fight's own shots move
    /// the spot, one well nearer takes it, and any other only once the held
    /// one is quiet.
    #[test]
    fn a_heard_fight_holds_against_another_ones_shots() {
        let on_foot = view();
        let rungs = BotView {
            on_ladder: true,
            ..view()
        };
        let origin = on_foot.origin;
        let wheel = BotView {
            origin,
            ..driving(Default::default())
        };
        let (held, other) = ([0.0, 960.0, 104.0], [0.0, -900.0, 104.0]);
        for (case, mut v) in [("foot", on_foot), ("rungs", rungs), ("wheel", wheel)] {
            let mut bot = Bot::new("allies", false, 1);
            let mut hears = |bot: &mut Bot, at: Option<[f32; 3]>| {
                v.noise = at;
                bot.think(&v);
                bot.recall.map(|r| r.at)
            };
            for noise in [held, other, held, other] {
                assert_eq!(hears(&mut bot, Some(noise)), Some(held), "{case}");
            }
            let moved = [100.0, 960.0, 104.0];
            assert_eq!(hears(&mut bot, Some(moved)), Some(moved), "{case}: its own");
            for _ in 1..QUIET_TICKS {
                hears(&mut bot, None);
            }
            assert_eq!(hears(&mut bot, Some(moved)), Some(moved), "{case}");
            let near = [0.0, -500.0, 104.0];
            assert_eq!(hears(&mut bot, Some(near)), Some(near), "{case}: nearer");
            for _ in 1..QUIET_TICKS {
                hears(&mut bot, None);
            }
            assert_eq!(hears(&mut bot, Some(held)), Some(held), "{case}: quiet");
        }
    }

    /// Shot from behind on its way to a held fight 1000 ahead, by a man 650
    /// off whom it does not see, a bot turns back for his shots and keeps to
    /// them, though the fight ahead goes on and he is not under 0.6 of its
    /// distance. Unhurt, it keeps to the fight ahead.
    #[test]
    fn a_hit_from_behind_frees_a_held_heard_spot() {
        let (ahead, behind) = ([1000.0, 0.0, 104.0], [-650.0, 0.0, 104.0]);
        for hit in [true, false] {
            let mut bot = Bot::new("allies", false, 1);
            let mut v = view();
            v.noise = Some(ahead);
            bot.think(&v);
            for tick in 1..95i32 {
                v.noise = match tick {
                    t if t % 30 == 1 => Some(ahead),
                    t if t % 2 == 0 => Some(behind),
                    _ => None,
                };
                v.hurt = hit.then_some(crate::bots::Hurt {
                    slot: 3,
                    ago_ms: (tick + 19) % 20 * 50,
                    dir: [1.0, 0.0, 0.0],
                });
                bot.think(&v);
                if tick > 2 {
                    let want = if hit { behind } else { ahead };
                    assert_eq!(bot.goal(&v), Goal::To(want), "hit {hit} tick {tick}");
                }
            }
        }
    }

    /// Held to a fight 1000 ahead, a walker looks round at another one
    /// behind it for a second or two, its keys on the path and its goal the
    /// fight ahead, and back to the path. A farther one ahead gets no look.
    #[test]
    fn a_walker_glances_at_a_fight_behind_and_walks_on() {
        let ahead = [1000.0, 0.0, 124.0];
        for (other, looks) in [
            ([-800.0, 0.0, 124.0], true),
            ([1400.0, 700.0, 124.0], false),
        ] {
            let mut bot = Bot::new("allies", true, 1);
            let mut v = view();
            v.view = [0.0; 3];
            v.waypoint = Some([500.0, 0.0, 64.0]);
            v.speed = vcod_common::pmove::SPEED_RUN;
            v.noise = Some(ahead);
            bot.think(&v);
            let mut turned = 0;
            for tick in 0..95u32 {
                bot.restart_stall(v.origin);
                v.noise = Some(if tick % 2 == 0 { other } else { ahead });
                let cmd = bot.think(&v);
                assert_eq!(bot.goal(&v), Goal::To(ahead), "tick {tick}");
                let yaw = f32::from(cmd.angles[1] as i16) / ANGLE2SHORT;
                let run = yaw.to_radians();
                let (f, r) = (f32::from(cmd.forward), f32::from(cmd.right));
                let along = (f * run.cos() + r * run.sin(), f * run.sin() - r * run.cos());
                assert!(
                    along.0 > 100.0 && along.1.abs() < 20.0,
                    "tick {tick}: {along:?}"
                );
                turned += u32::from(yaw.abs() > 150.0);
                v.view[1] = yaw;
            }
            if looks {
                assert!((20..=60).contains(&turned), "looked back {turned} of 95");
            } else {
                assert_eq!(turned, 0);
            }
        }
    }

    /// A bot that looks back at a noise sees an enemy to its side and loses
    /// him: the look goes to where he was, not on to the noise.
    #[test]
    fn a_seen_enemy_ends_a_glance() {
        let mut bot = Bot::new("allies", true, 1);
        bot.wary = false;
        let mut v = view();
        v.view = [0.0; 3];
        v.waypoint = Some([500.0, 0.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        let mut think = |v: &mut BotView, noise: [f32; 3]| {
            v.noise = Some(noise);
            bot.restart_stall(v.origin);
            let cmd = bot.think(v);
            v.view[1] = f32::from(cmd.angles[1] as i16) / ANGLE2SHORT;
        };
        let (ahead, behind) = ([1000.0, 0.0, 124.0], [-800.0, 0.0, 124.0]);
        think(&mut v, ahead);
        for _ in 0..4 {
            think(&mut v, behind);
        }
        let foe = [300.0, 520.0, 64.0];
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: foe,
            eye: [foe[0], foe[1], 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        for _ in 0..4 {
            think(&mut v, behind);
        }
        v.enemy = None;
        for _ in 0..12 {
            think(&mut v, behind);
        }
        assert!(yaw_diff(v.view[1], 60.0).abs() < 1.0, "{}", v.view[1]);
    }

    /// No look back on a jump or a run off an edge: its turned keys break
    /// the edge the walk proved.
    #[test]
    fn a_glance_waits_out_a_jump_edge() {
        for (jump, run_off) in [(false, false), (true, false), (false, true)] {
            let mut bot = Bot::new("allies", true, 1);
            let mut v = view();
            v.view = [0.0; 3];
            v.waypoint = Some([500.0, 0.0, 64.0]);
            v.speed = vcod_common::pmove::SPEED_RUN;
            v.noise = Some([1000.0, 0.0, 124.0]);
            bot.think(&v);
            (v.jump, v.run_off) = (jump, run_off);
            v.noise = Some([-800.0, 0.0, 124.0]);
            for _ in 0..12 {
                bot.restart_stall(v.origin);
                let cmd = bot.think(&v);
                v.view[1] = f32::from(cmd.angles[1] as i16) / ANGLE2SHORT;
            }
            assert_eq!(
                v.view[1].abs() > 90.0,
                !jump && !run_off,
                "{jump} {run_off}"
            );
        }
    }

    /// A fight given up is heard again from the man in it who hits the bot.
    #[test]
    fn a_hit_from_a_given_up_fight_is_heard() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        let fight = [300.0, 0.0, 104.0];
        bot.quit_fight = Some((fight, 1000));
        v.noise = Some(fight);
        bot.think(&v);
        assert!(bot.recall.is_none(), "given up");
        v.hurt = Some(crate::bots::Hurt {
            slot: 3,
            ago_ms: 0,
            dir: [-1.0, 0.0, 0.0],
        });
        bot.think(&v);
        assert_eq!(bot.recall.map(|r| r.at), Some(fight));
    }

    /// Near its heard spot a bot stands between that fight and one behind
    /// it: the view goes to whichever shot last, at once each time, the
    /// goal unmoved.
    #[test]
    fn near_its_heard_spot_the_look_goes_to_the_last_shot() {
        let (ahead, behind) = ([300.0, 0.0, 124.0], [-500.0, 0.0, 124.0]);
        let mut bot = Bot::new("allies", true, 1);
        // The level whose turn to a noise waits longest.
        bot.skill = Skill::level(0);
        let mut v = view();
        v.view = [0.0; 3];
        v.waypoint = Some([200.0, 0.0, 64.0]);
        v.speed = vcod_common::pmove::SPEED_RUN;
        v.noise = Some(ahead);
        bot.think(&v);
        for (noise, yaw) in [(behind, 180.0), (ahead, 0.0), (behind, 180.0)] {
            v.noise = Some(noise);
            for tick in 0..30 {
                let was = yaw_diff(yaw, v.view[1]).abs();
                let cmd = bot.think(&v);
                v.noise = None;
                v.view[1] = f32::from(cmd.angles[1] as i16) / ANGLE2SHORT;
                let off = yaw_diff(yaw, v.view[1]).abs();
                assert!(tick > 0 || off < was, "{noise:?}: not at once");
            }
            assert!(yaw_diff(yaw, v.view[1]).abs() < 1.0, "{noise:?}");
            assert_eq!(bot.goal(&v), Goal::To(ahead));
        }
    }

    /// Within 400 of its spot a bot keeps to it while the fight shoots on
    /// from either side of it: past it, the shots on its other side turned a
    /// bot round and round on mp_toujane's ledge. Farther off the spot moves
    /// with the fight.
    #[test]
    fn a_near_heard_spot_stays_while_its_fight_moves() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        let (far, near) = ([0.0, 700.0, 104.0], [0.0, 600.0, 104.0]);
        v.noise = Some(far);
        bot.think(&v);
        v.noise = Some(near);
        bot.think(&v);
        assert_eq!(bot.goal(&v), Goal::To(near), "600 off, it moves");
        v.origin[1] = 300.0;
        for noise in [
            [0.0, 220.0, 104.0],
            [0.0, 640.0, 104.0],
            [0.0, 230.0, 104.0],
        ] {
            v.noise = Some(noise);
            bot.think(&v);
            assert_eq!(bot.goal(&v), Goal::To(near), "{noise:?}");
        }
        assert_eq!(bot.recall.unwrap().ticks, bot.skill.noise_ticks, "renewed");
    }

    /// A heard fight the bot gets nowhere toward is given up, though its
    /// shots move the spot all the while, and passed over for 10 s; another
    /// fight is not. On mp_ship a bot pressed a step at (5201, 4, 414) for
    /// 17 s with its heard spot held.
    #[test]
    fn a_heard_fight_without_headway_is_given_up() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        let fight = |t: u32| [900.0 + (t % 7) as f32 * 20.0, 0.0, 104.0];
        let mut quit = None;
        for t in 0..400 {
            v.origin[0] = (t % 5) as f32 * 8.0;
            v.noise = Some(fight(t));
            bot.think(&v);
            if quit.is_none() && bot.recall.is_none() {
                quit = Some(t);
            }
            if let Some(q) = quit {
                assert_eq!(bot.recall.is_some(), t >= q + 200, "tick {t}, quit {q}");
                if t >= q + 200 {
                    return;
                }
            }
        }
        panic!("never given up, or never heard again: {quit:?}");
    }

    /// A bot held to a heard fight still turns on an enemy it sees, and
    /// goes after him, not the noise, once he is lost.
    #[test]
    fn a_held_heard_spot_gives_way_to_a_seen_enemy() {
        let mut bot = Bot::new("allies", true, 1);
        bot.wary = false;
        let mut v = view();
        let (heard, foe) = ([0.0, 960.0, 104.0], [0.0, -700.0, 64.0]);
        v.noise = Some(heard);
        bot.think(&v);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: foe,
            eye: [foe[0], foe[1], 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        assert_eq!(bot.goal(&v), Goal::To(foe));
        bot.think(&v);
        v.enemy = None;
        bot.think(&v);
        assert_eq!(bot.goal(&v), Goal::To(foe));
    }

    /// A heard spot whose plan the follower
    /// walked out, the body coming no nearer it, is given up after
    /// `SHORT_TICKS`, and the same noise heard again does not bring it
    /// back. One still walking its plan keeps it.
    #[test]
    fn a_heard_spot_no_body_reaches_is_given_up() {
        let mut bot = Bot::new("allies", false, 1);
        let mut v = view();
        let spot = [0.0, 900.0, 376.0];
        v.noise = Some(spot);
        for _ in 0..=super::super::SHORT_TICKS {
            bot.think(&v);
        }
        assert_eq!(bot.goal(&v), Goal::To(spot), "still walking the plan");
        for _ in 0..=super::super::SHORT_TICKS {
            bot.walked_to = Some(spot);
            bot.think(&v);
        }
        assert_eq!(bot.goal(&v), Goal::Roam, "the noise came back");
        v.noise = None;
        assert_eq!(bot.goal(&v), Goal::Roam, "the spot is still remembered");
    }

    #[test]
    fn a_seen_enemys_spot_beats_a_noise() {
        let (mut bot, mut v) = lost([500.0, 0.0, 104.0], [0.0; 3]);
        v.noise = Some([0.0, 900.0, 104.0]);
        assert_eq!(bot.goal(&v), Goal::To([500.0, 0.0, 104.0]));
        bot.think(&v);
        v.noise = None;
        assert_eq!(bot.goal(&v), Goal::To([500.0, 0.0, 104.0]));
        // Once the spot is reached, the noise is what is left to check.
        v.origin = [500.0, 0.0, 64.0];
        v.noise = Some([0.0, 900.0, 104.0]);
        bot.think(&v);
        v.noise = None;
        assert_eq!(bot.goal(&v), Goal::To([0.0, 900.0, 104.0]));
    }

    #[test]
    fn the_loudest_noise_is_the_nearest_for_its_range_and_never_ones_own() {
        let at = [0.0, 0.0, 0.0];
        let noise = |x: f32, source, radius| Noise {
            at: [x, 0.0, 0.0],
            source,
            radius,
            line: None,
            kind: NoiseKind::Gunfire,
        };
        let heard = |n: &[Noise]| loudest(n, 1, at, 1.0);
        assert_eq!(heard(&[noise(10.0, 1, HEAR_GUNFIRE)]), None, "own shot");
        assert_eq!(heard(&[noise(HEAR_BLAST + 1.0, 2, HEAR_BLAST)]), None);
        // 1800 of 2000 (0.90) is louder than 1400 of 1500 (0.93).
        let far_shot = noise(1800.0, 2, HEAR_GUNFIRE);
        let near_blast = noise(1400.0, 3, HEAR_BLAST);
        assert_eq!(heard(&[near_blast, far_shot]), Some(far_shot.at));
    }

    /// A sidestep is held until reached, blocked or stale, so a teammate
    /// moving across the line does not swing the bot between spots.
    #[test]
    fn a_sidestep_is_held_until_reached_or_blocked() {
        let spot = [64.0, 0.0, 0.0];
        let at = glam::Vec3::ZERO;
        let all = |_: glam::Vec3| true;
        assert_eq!(held_sidestep(Some((spot, 1000)), 1500, at, all), Some(spot));
        assert_eq!(held_sidestep(None, 1500, at, all), None);
        let near = glam::Vec3::new(56.0, 4.0, 18.0);
        assert_eq!(held_sidestep(Some((spot, 1000)), 1500, near, all), None);
        assert_eq!(held_sidestep(Some((spot, 1000)), 1500, at, |_| false), None);
        let stale = 1000 + SIDESTEP_HOLD_MS;
        assert_eq!(held_sidestep(Some((spot, 1000)), stale, at, all), None);
    }

    #[test]
    fn the_attacker_then_the_held_target_then_the_nearest() {
        let e = |slot| EnemyView {
            slot,
            origin: [0.0; 3],
            eye: [0.0; 3],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        };
        // Slots 1, 2, 3 at 100, 200, 300 units; slot 3 out of sight.
        let order = [(1e4, 1), (4e4, 2), (9e4, 3)];
        let seen = |i: usize| (order[i].1 != 3).then(|| e(order[i].1));
        let pick = |a, t| pick_enemy(&order, a, t, None, seen).map(|e| e.slot);
        assert_eq!(pick(None, None), Some(1));
        assert_eq!(pick(Some(2), Some(1)), Some(2));
        // Unseen, the attacker gives way.
        assert_eq!(pick(Some(3), None), Some(1));
        // Slot 1 is under 0.6 of the held slot 2's range; nothing is
        // nearer than 0.6 of slot 1's.
        assert_eq!(pick(None, Some(2)), Some(1));
        let order = [(2e4, 1), (4e4, 2)];
        let seen = |i: usize| Some(e(order[i].1));
        assert_eq!(
            pick_enemy(&order, None, Some(2), None, seen).map(|e| e.slot),
            Some(2)
        );
    }

    fn foe_view(slot: usize) -> EnemyView {
        EnemyView {
            slot,
            origin: [0.0; 3],
            eye: [0.0; 3],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        }
    }

    /// The enemy picked out of the tracked slot 2 at 500 units and slot 1
    /// at `share` of that, in the central view or not, both in sight, with
    /// slot 2 held `held` thinks (`None`: the switch off).
    fn switch_pick(share: f32, central: bool, held: Option<u32>) -> Option<usize> {
        let mut order = [((500.0 * share).powi(2), 1), (500f32.powi(2), 2)];
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let central = order.map(|c| c.1 == 2 || central);
        let switch = held.map(|held| Switch {
            held,
            central: &central,
            known: 0,
        });
        pick_enemy(&order, None, Some(2), switch, |i| {
            Some(foe_view(order[i].1))
        })
        .map(|e| e.slot)
    }

    #[test]
    fn a_nearer_newcomer_in_the_central_view_takes_the_fight() {
        assert_eq!(switch_pick(0.8, true, Some(40)), Some(1));
        assert_eq!(switch_pick(0.8, true, None), Some(2), "today keeps it");
    }

    #[test]
    fn a_farther_newcomer_keeps_the_held_target() {
        assert_eq!(
            switch_pick(1.1 * eyes::SWITCH_RATIO, true, Some(40)),
            Some(2)
        );
    }

    #[test]
    fn a_target_held_under_the_hold_is_kept() {
        assert_eq!(switch_pick(0.8, true, Some(10)), Some(2));
        assert_eq!(switch_pick(0.5, true, Some(10)), Some(1), "under 0.6");
    }

    #[test]
    fn the_attacker_still_comes_first() {
        // Slot 1 central at 0.8 of the held slot 2; slot 3, the attacker,
        // farther than both and off the central view.
        let order = [
            (400f32.powi(2), 1),
            (500f32.powi(2), 2),
            (900f32.powi(2), 3),
        ];
        let central = [true, true, false];
        let switch = || {
            Some(Switch {
                held: 40,
                central: &central,
                known: 0,
            })
        };
        let seen = |i: usize| Some(foe_view(order[i].1));
        let pick = pick_enemy(&order, Some(3), Some(2), switch(), seen);
        assert_eq!(pick.map(|e| e.slot), Some(3));
        let unseen = |i: usize| (order[i].1 != 3).then(|| foe_view(order[i].1));
        let pick = pick_enemy(&order, Some(3), Some(2), switch(), unseen);
        assert_eq!(pick.map(|e| e.slot), Some(1), "unseen, it gives way");
    }

    /// A central newcomer at 1.4 times the held target's range does not take
    /// the fight from an enemy off the central view at 0.3 times it.
    #[test]
    fn a_much_nearer_enemy_beats_a_farther_central_newcomer() {
        let order = [
            (150f32.powi(2), 1),
            (500f32.powi(2), 2),
            (700f32.powi(2), 3),
        ];
        let central = [false, true, true];
        let switch = Switch {
            held: 40,
            central: &central,
            known: 0,
        };
        let seen = |i: usize| Some(foe_view(order[i].1));
        let pick = pick_enemy(&order, None, Some(2), Some(switch), seen);
        assert_eq!(pick.map(|e| e.slot), Some(1));
    }

    /// The tracked slot 1 and slot 2 trade the nearer place by 5% each
    /// think: the target changes at most once a hold.
    #[test]
    fn two_like_targets_do_not_flip_each_refresh() {
        let (mut tracked, mut since) = (1, 0);
        let mut switched = Vec::new();
        for t in 0..60u32 {
            let (near, far) = if t % 2 == 0 { (1, 2) } else { (2, 1) };
            let order = [(500f32.powi(2), near), (525f32.powi(2), far)];
            let central = [true, true];
            let switch = Switch {
                held: t - since,
                central: &central,
                known: 0,
            };
            let seen = |i: usize| Some(foe_view(order[i].1));
            let pick = pick_enemy(&order, None, Some(tracked), Some(switch), seen).unwrap();
            if pick.slot != tracked {
                switched.push(t);
                (tracked, since) = (pick.slot, t);
            }
        }
        assert!(!switched.is_empty(), "the switch never ran");
        assert!(switched[0] >= eyes::SWITCH_HOLD_TICKS, "{switched:?}");
        assert!(
            switched
                .windows(2)
                .all(|w| w[1] - w[0] >= eyes::SWITCH_HOLD_TICKS),
            "{switched:?}"
        );
    }

    /// With the switch off a target is kept unless the new one stands
    /// under [`RETARGET_RATIO`] of its range.
    #[test]
    fn switch_off_is_todays_pick() {
        for share in [0.3, 0.5, 0.59, 0.61, 0.8, 1.2, 2.0] {
            let today = if share < RETARGET_RATIO { 1 } else { 2 };
            for central in [true, false] {
                assert_eq!(switch_pick(share, central, None), Some(today), "{share}");
            }
        }
    }

    /// A still, standing enemy `range` out at `deg` off the +x view.
    fn standing_at(slot: usize, range: f32, deg: f32) -> Seen {
        let (s, c) = deg.to_radians().sin_cos();
        let origin = glam::Vec3::new(range * c, range * s, 0.0);
        Seen {
            slot,
            origin,
            eye: origin + glam::Vec3::Z * 60.0,
            view_height: 60.0,
            velocity: [0.0; 3],
        }
    }

    /// The slot an eyes-on bot at the origin facing +x fights on each of
    /// `thinks` thinks, `foes(t)` in view on think `t`, with a sight
    /// refresh a think as the server runs it: `sight_enemy`, then `track`.
    /// Spotting is off, so every enemy in the cone is in sight.
    fn fight_picks(thinks: u32, foes: impl Fn(u32) -> Vec<Seen>) -> Vec<Option<usize>> {
        let mut bot = Bot {
            eyes: true,
            eyes_parts: eyes::Parts {
                spot: false,
                ..Default::default()
            },
            ..Bot::new("axis", true, 1)
        };
        let mut v = view();
        (0..thinks)
            .map(|t| {
                let (tracked, fov) = tracked_and_fov(Some(&bot));
                let me = Looker {
                    origin: glam::Vec3::ZERO,
                    eye: glam::Vec3::new(0.0, 0.0, 60.0),
                    view: [0.0; 3],
                    fov,
                    tracked,
                    attacker: None,
                    eyes: Eyes::of(Some(&bot), 0, t as i32 * 50, [0.0; 3]),
                };
                v.enemy = sight_enemy(&me, foes(t), |_| true);
                bot.track(&v);
                bot.clock = bot.clock.wrapping_add(1);
                v.enemy.map(|e| e.slot)
            })
            .collect()
    }

    /// Two enemies in the central view from the start, trading the nearer
    /// place by 5% each think: neither is a newcomer, the fight stays on
    /// the first one taken.
    #[test]
    fn two_like_enemies_seen_together_never_trade_the_fight() {
        let picks = fight_picks(200, |t| {
            let (a, b) = if t % 2 == 0 {
                (500.0, 525.0)
            } else {
                (525.0, 500.0)
            };
            vec![standing_at(1, a, 5.0), standing_at(2, b, -5.0)]
        });
        assert!(picks[0].is_some());
        assert!(picks.iter().all(|p| *p == picks[0]), "{picks:?}");
    }

    /// One walking into the central view after the target is taken takes
    /// the fight once the hold runs out; the old target, in sight when it
    /// was taken, never takes it back.
    #[test]
    fn a_newcomer_takes_the_fight_once() {
        let picks = fight_picks(120, |t| {
            let mut foes = vec![standing_at(1, 500.0, 0.0)];
            if t >= 10 {
                foes.push(standing_at(2, 450.0, 10.0));
            }
            foes
        });
        let first = picks.iter().position(|p| *p == Some(2)).unwrap();
        let hold = eyes::SWITCH_HOLD_TICKS as usize;
        assert_eq!(first, hold, "{picks:?}");
        assert!(picks[..first].iter().all(|p| *p == Some(1)), "{picks:?}");
        assert!(picks[first..].iter().all(|p| *p == Some(2)), "{picks:?}");
    }

    /// Each central newcomer in the switch's reach is traced once: the
    /// switch skips the ones the retarget before it found out of sight.
    #[test]
    fn a_switch_traces_each_newcomer_once() {
        let order = [
            (200f32.powi(2), 1),
            (400f32.powi(2), 3),
            (500f32.powi(2), 2),
        ];
        let central = [true, true, true];
        let traced = std::cell::RefCell::new(Vec::new());
        let seen = |i: usize| {
            traced.borrow_mut().push(order[i].1);
            (order[i].1 == 2).then(|| foe_view(2))
        };
        let switch = Switch {
            held: 40,
            central: &central,
            known: 0,
        };
        let pick = pick_enemy(&order, None, Some(2), Some(switch), seen);
        assert_eq!(pick.map(|e| e.slot), Some(2));
        assert_eq!(*traced.borrow(), [2, 1, 3]);
    }

    /// Out of range or behind is not seen unless it just hit the bot; two
    /// at one range go by slot, whatever order the game lists them in.
    #[test]
    fn the_sight_pick_takes_the_nearest_in_the_cone_by_slot_on_a_tie() {
        let seen = |slot, x: f32, y: f32| Seen {
            slot,
            origin: glam::Vec3::new(x, y, 0.0),
            eye: glam::Vec3::new(x, y, 60.0),
            view_height: 60.0,
            velocity: [0.0; 3],
        };
        let me = |attacker| Looker {
            origin: glam::Vec3::ZERO,
            eye: glam::Vec3::new(0.0, 0.0, 60.0),
            view: [0.0; 3],
            fov: 90.0,
            tracked: None,
            attacker,
            eyes: None,
        };
        let pick = |me: &Looker, foes: Vec<Seen>| sight_enemy(me, foes, |_| true).map(|e| e.slot);
        let tie = vec![
            seen(5, 300.0, 0.0),
            seen(2, 0.0, 300.0),
            seen(3, 300.0, 0.0),
        ];
        assert_eq!(pick(&me(None), tie), Some(3));
        let behind = vec![seen(1, -200.0, 0.0), seen(4, SHOOT_RANGE + 10.0, 0.0)];
        assert_eq!(pick(&me(None), behind.clone()), None);
        assert_eq!(pick(&me(Some(1)), behind), Some(1));
        let e = sight_enemy(&me(None), [seen(6, 400.0, 0.0)], |p| p[2] > 50.0).unwrap();
        assert_eq!(
            e.origin,
            [400.0, 0.0, 60.0],
            "the chest is covered: the head"
        );
    }

    /// A shot is heard once, off the events past the last read; a ring
    /// that ran more than 4 past it is read from its oldest.
    #[test]
    fn gunfire_is_heard_once_off_the_ring_past_the_last_read() {
        let mut heard = std::collections::HashMap::new();
        let fire = [7, 8];
        let fired = |heard: &mut _, seq, events: &[i32; 4]| {
            read_ring(heard, 1, seq, events, &fire, |_| None).0
        };
        assert!(!fired(&mut heard, 10, &[7, 7, 7, 7]), "the first read");
        assert!(
            fired(&mut heard, 11, &[0, 0, 7, 0]),
            "event 10 sits at 10 & 3"
        );
        assert!(!fired(&mut heard, 11, &[0, 0, 7, 0]), "read twice");
        assert!(fired(&mut heard, 20, &[8, 0, 0, 0]));
    }

    /// Three steps and a shot in one tick's ring: one scan hears the shot
    /// and the steps, the second read neither. A sprinted step among them
    /// makes the step a sprint.
    #[test]
    fn a_tick_with_fire_and_steps_reads_both_once() {
        use vcod_cod2::pmove::{ev, weapon::ev as wev};
        let fire = [wev::FIRE_WEAPON, wev::FIRE_WEAPON_LASTSHOT];
        let step = |e: &i32| super::super::cod2::step_event(*e);
        let ring = [
            ev::FOOTSTEP_RUN + 3,
            wev::FIRE_WEAPON,
            ev::FOOTSTEP_RUN + 3,
            ev::LANDING + 5,
        ];
        let mut heard = std::collections::HashMap::from([(1, 6)]);
        assert_eq!(
            read_ring(&mut heard, 1, 10, &ring, &fire, step),
            (true, Some(false))
        );
        assert_eq!(
            read_ring(&mut heard, 1, 10, &ring, &fire, step),
            (false, None)
        );
        let sprints = |e: &i32| (*e == 1).then_some(true).or((*e == 2).then_some(false));
        let mut heard = std::collections::HashMap::from([(1, 0)]);
        assert_eq!(
            read_ring(&mut heard, 1, 3, &[2, 1, 2, 0], &[9], sprints),
            (false, Some(true))
        );
    }

    /// A listener at the origin, level 1, its slot 1 on axis; 2 and 3
    /// axis, 4 and 5 allies, 6 a spectator's slot (no side).
    fn steps_heard(steps: &[Noise], level: u8) -> Option<[f32; 3]> {
        use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};
        let teams = [
            0,
            TEAM_AXIS,
            TEAM_AXIS,
            TEAM_AXIS,
            TEAM_ALLIES,
            TEAM_ALLIES,
            0,
        ];
        heard_step(steps, 1, &teams, [0.0; 3], 60.0, &Skill::level(level), 7)
    }

    #[test]
    fn a_teammates_step_is_not_heard() {
        assert_eq!(steps_heard(&[step([100.0, 0.0, 0.0], 2, false)], 1), None);
        assert!(steps_heard(&[step([100.0, 0.0, 0.0], 4, false)], 1).is_some());
    }

    /// Its own step is never heard. A spectator's or a dead body's never
    /// reaches the list: the driver keeps only playing clients' steps
    /// (`driver::pass`), so a step from one with no side is an enemy's in
    /// `dm`.
    #[test]
    fn own_and_spectator_steps_are_not_heard() {
        assert_eq!(steps_heard(&[step([10.0, 0.0, 0.0], 1, true)], 1), None);
        // Nearer, but its own: the enemy's is the one heard.
        let p = steps_heard(
            &[
                step([5.0, 0.0, 0.0], 1, false),
                step([200.0, 0.0, 0.0], 5, false),
            ],
            1,
        )
        .unwrap();
        assert!((glam::Vec2::new(p[0], p[1]).length() - 200.0).abs() < 0.01);
    }

    /// Level 0 hears a step to 225 (300 at 0.75), a sprinted one to 337.5;
    /// gunfire and blasts are no steps.
    #[test]
    fn a_step_beyond_hearing_is_not_heard() {
        assert_eq!(steps_heard(&[step([240.0, 0.0, 0.0], 4, false)], 0), None);
        assert!(steps_heard(&[step([220.0, 0.0, 0.0], 4, false)], 0).is_some());
        assert!(steps_heard(&[step([240.0, 0.0, 0.0], 4, true)], 0).is_some());
        assert!(steps_heard(&[step([0.0, 240.0, 0.0], 4, false)], 1).is_some());
        assert_eq!(steps_heard(&[blast(4, [100.0, 0.0, 0.0])], 1), None);
    }

    /// The point heard is level at the eye, the step's distance off along a
    /// bearing that errs by skill: about 30 degrees either way at level 0,
    /// 6 at level 3, between them at a decimal level.
    #[test]
    fn the_heard_bearing_errs_by_skill() {
        let spread = |level: f32| {
            let e: Vec<f32> = (0..1000).map(|t| step_error(3, t * 50, level)).collect();
            let lo = e.iter().copied().fold(f32::INFINITY, f32::min);
            let hi = e.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            (lo, hi)
        };
        for (level, most) in [(0.0, 30.0), (3.0, 6.0), (1.5, 16.0)] {
            let (lo, hi) = spread(level);
            assert!(lo >= -most && hi <= most, "level {level}: {lo}..{hi}");
            assert!(
                lo < -0.9 * most && hi > 0.9 * most,
                "level {level}: {lo}..{hi}"
            );
        }
        let p = steps_heard(&[step([0.0, 200.0, 0.0], 4, false)], 1).unwrap();
        assert_eq!(p[2], 60.0, "level at the eye");
        let bearing = p[1].atan2(p[0]).to_degrees();
        let off = yaw_diff(bearing, 90.0);
        assert!((off - step_error(1, 7, 1.0)).abs() < 0.01, "{off}");
        assert!((glam::Vec2::new(p[0], p[1]).length() - 200.0).abs() < 0.01);
    }

    /// A step is never the noise a bot goes to, a team answer or a shot's
    /// line, whatever its range.
    #[test]
    fn a_step_is_never_view_noise_a_goal_or_an_answer() {
        let s = step([100.0, 0.0, 0.0], 4, true);
        assert_eq!(loudest(&[s], 1, [0.0; 3], 3.0), None);
        assert!(!crate::bots::team::answers([0.0; 3], &s, &[]));
        assert!(s.line.is_none());
        let mut bot = Bot::new("axis", true, 1);
        bot.steps = true;
        let mut v = view();
        v.step = Some([100.0, 0.0, 60.0]);
        bot.think(&v);
        assert!(bot.recall_goal(&v).is_none() && bot.recall.is_none());
    }

    /// A new `damageEvent` is a hit by the attacker named under a second
    /// before; the same event read again keeps the hit until `HURT_MS`.
    #[test]
    fn a_hit_is_felt_off_a_new_damage_event_for_hurt_ms() {
        let dir = || Some(glam::Vec3::X);
        let mut latch = (0u32, None);
        assert_eq!(feel_hit(&mut latch, 0, Some((3, 900)), dir, 1000), None);
        let hit = feel_hit(&mut latch, 1, Some((3, 900)), dir, 1000);
        assert_eq!(hit, Some((3, 1000, [1.0, 0.0, 0.0])));
        assert_eq!(feel_hit(&mut latch, 1, None, dir, 1500), hit);
        assert_eq!(hurt_of(hit, 1500, |_| true).map(|h| h.ago_ms), Some(500));
        assert_eq!(hurt_of(hit, 1000 + HURT_MS, |_| true), None);
        assert_eq!(hurt_of(hit, 1500, |_| false), None, "the attacker left");
        assert_eq!(
            feel_hit(&mut latch, 2, Some((3, 0)), dir, 1500),
            None,
            "stale"
        );
    }

    #[test]
    fn the_sight_cone_is_about_the_view() {
        let eye = glam::Vec3::ZERO;
        let ahead = glam::Vec3::new(100.0, 0.0, 0.0);
        let side = glam::Vec3::new(0.0, 100.0, 0.0);
        assert!(in_sight_cone(eye, [0.0; 3], ahead, 120.0));
        assert!(!in_sight_cone(eye, [0.0; 3], side, 120.0));
        assert!(in_sight_cone(eye, [0.0, 90.0, 0.0], side, 120.0));
        assert!(in_sight_cone(eye, [0.0; 3], side, 181.0));
        assert!(in_sight_cone(eye, [0.0; 3], -ahead, 360.0));
        // Pitch is down positive: a view 80 down misses a level target.
        assert!(!in_sight_cone(eye, [80.0, 0.0, 0.0], ahead, 120.0));
    }

    /// A wall 50 high between a level bot and a standing enemy covers the
    /// chest (40) but not the eye (60): the bot aims at the head.
    #[test]
    fn a_chest_behind_cover_is_aimed_over() {
        let (chest, eye) = ([500.0, 0.0, 40.0], [500.0, 0.0, 60.0]);
        let over_wall = |p: [f32; 3]| p[2] > 50.0;
        assert_eq!(aim_point(chest, eye, over_wall), Some(eye));
        assert_eq!(aim_point(chest, eye, |_| true), Some(chest));
        assert_eq!(aim_point(chest, eye, |_| false), None);
    }

    /// Another's frag is noticed in front in a clear line, or close by;
    /// one behind or out of the line goes unnoticed.
    #[test]
    fn a_frag_is_noticed_in_front_or_close() {
        let eye = glam::Vec3::new(0.0, 0.0, 60.0);
        let open = |_, _| true;
        let notices = |at: [f32; 3], clear: &dyn Fn(glam::Vec3, glam::Vec3) -> bool| {
            notices_frag(eye, 0.0, at.into(), clear)
        };
        assert!(notices([300.0, 50.0, 0.0], &open));
        assert!(!notices([-300.0, 0.0, 0.0], &open), "seen behind");
        assert!(notices([-100.0, 0.0, 0.0], &open), "not heard close");
        assert!(
            !notices([300.0, 0.0, 0.0], &|_, _| false),
            "seen through a wall"
        );
    }

    /// With `roll` off a moving looker's eyes read still: a far target
    /// ahead is spotted at once, where with it on the chance applies.
    #[test]
    fn roll_off_eyes_read_no_pace() {
        let ahead = eyes::Candidate {
            off_deg: 10.0,
            range: 900.0,
            view_height: 60.0,
            across: 0.0,
        };
        let spotted = |roll: bool| {
            let bot = Bot {
                eyes: true,
                eyes_parts: eyes::Parts {
                    roll,
                    ..Default::default()
                },
                ..Bot::new("axis", true, 1)
            };
            let e = Eyes::of(Some(&bot), 0, 0, [190.0, 0.0, 0.0]).unwrap();
            let hits = (0..200)
                .filter(|&t| {
                    let e = Eyes { now: t * 100, ..e };
                    eyes::spot(&ahead, bot.skill.fov_deg, e.base, e.draw(7), e.pace)
                })
                .count();
            (e.pace, hits)
        };
        assert_eq!(spotted(false), (0.0, 200));
        let (pace, hits) = spotted(true);
        assert_eq!(pace, 190.0);
        assert!(hits < 200, "{hits}");
    }

    /// One tick of a bot's frags as the driver runs it: the level's `live`
    /// ones, of which it notices those `seen` names. Its goal then.
    fn frag_tick(bot: &mut Bot, v: &mut BotView, live: &[LiveFrag], seen: &[u32]) -> Goal {
        let at: Vec<_> = (live.iter().filter(|f| seen.contains(&f.id.0)))
            .map(|f| f.at)
            .collect();
        v.frags = live_frags(live.iter().copied(), bot.frags(), |o| at.contains(&o));
        v.frag_near = frag_near(v.origin.into(), &v.frags, FLEE_REACH);
        bot.keep_frags(v);
        bot.goal(v)
    }

    /// Another's frag, entity `id`, `x` east of the bot [`view`] puts.
    fn frag(id: u32, x: f32) -> LiveFrag {
        LiveFrag {
            id: vcod_gsc::EntId(id, 1),
            at: glam::Vec3::from(view().origin) + glam::Vec3::X * x,
            blast: 256.0,
            known: false,
        }
    }

    /// A bot runs from a frag it noticed until that one has gone off, from
    /// where it last saw it: it never learns where one rolls out of sight,
    /// nor of one it did not notice.
    #[test]
    fn a_noticed_frag_is_remembered_where_it_was_last_seen() {
        let (mut bot, mut v) = (Bot::new("allies", true, 1), view());
        let mut tick = |live: &[LiveFrag], seen: &[u32]| frag_tick(&mut bot, &mut v, live, seen);
        let clear = |f: LiveFrag| Goal::Clear(f.at.into());
        for _ in 0..20 {
            let goal = tick(&[frag(70, 200.0)], &[]);
            assert!(!matches!(goal, Goal::Clear(_)), "never noticed: {goal:?}");
        }
        assert_eq!(tick(&[frag(70, 200.0)], &[70]), clear(frag(70, 200.0)));
        assert_eq!(tick(&[frag(70, 90.0)], &[]), clear(frag(70, 200.0)));
        assert_eq!(tick(&[frag(70, 90.0)], &[70]), clear(frag(70, 90.0)));
        assert_eq!(tick(&[frag(70, 300.0)], &[]), clear(frag(70, 90.0)));
        // Gone off, and the next one thrown takes its entity.
        let next = LiveFrag {
            id: vcod_gsc::EntId(70, 2),
            ..frag(70, 90.0)
        };
        let goal = tick(&[next], &[]);
        assert!(!matches!(goal, Goal::Clear(_)), "gone off: {goal:?}");
    }

    /// The memory of a frag ends out of the bot's reach, with its life and
    /// out of the play, and holds the nearest few. Its own it knew of as it
    /// threw it, and that one's roll no better than another's.
    #[test]
    fn a_remembered_frag_is_forgotten() {
        let (mut bot, mut v) = (Bot::new("allies", true, 1), view());
        let live = [frag(70, 200.0)];
        for end in 0..4 {
            frag_tick(&mut bot, &mut v, &live, &[70]);
            assert_eq!(bot.frags(), live);
            match end {
                0 => v.origin[0] -= FLEE_WAIT,
                1 => v.dead = true,
                2 => v.playing = false,
                _ => {}
            }
            // A new round or map starts with none, and counts anew.
            let after = if end == 3 { &[][..] } else { &live };
            frag_tick(&mut bot, &mut v, after, &[]);
            assert_eq!(bot.frags(), []);
            v = view();
            frag_tick(&mut bot, &mut v, &live, &[]);
            assert_eq!(bot.frags(), []);
        }
        let many: Vec<_> = (0..9)
            .map(|i| frag(70 + i, 300.0 - 10.0 * i as f32))
            .collect();
        frag_tick(
            &mut bot,
            &mut v,
            &many,
            &[70, 71, 72, 73, 74, 75, 76, 77, 78],
        );
        let kept: Vec<u32> = bot.frags().iter().map(|f| f.id.0).collect();
        assert_eq!(kept, [78, 77, 76, 75]);
        let own = |x| LiveFrag {
            known: true,
            ..frag(80, x)
        };
        frag_tick(&mut bot, &mut v, &[own(900.0)], &[]);
        frag_tick(&mut bot, &mut v, &[own(200.0)], &[]);
        assert_eq!(bot.frags(), [own(900.0)]);
    }

    /// A shell's path 1000 east with a 200 splash (`t34_turret_mp`)
    /// reaches a teammate whose origin stands inside it along the way or
    /// round its end, above as beside, and none at the radius or past it.
    #[test]
    fn a_teammate_within_the_splash_of_the_shell_path_is_in_it() {
        use glam::Vec3;
        let (from, to) = (Vec3::ZERO, Vec3::new(1000.0, 0.0, 0.0));
        let near = |f: [f32; 3]| friend_in_splash(from, to, 200.0, [Vec3::from(f)]);
        assert!(near([1150.0, 0.0, 0.0]));
        assert!(near([500.0, 150.0, 0.0]));
        assert!(near([1000.0, 0.0, 199.0]));
        assert!(!near([1200.0, 0.0, 0.0]));
        assert!(!near([500.0, 0.0, -200.0]));
        assert!(!near([-250.0, 0.0, 0.0]));
        assert!(friend_in_splash(
            to,
            to,
            200.0,
            [Vec3::new(1100.0, 0.0, 0.0)]
        ));
        assert!(!friend_in_splash(from, to, 200.0, []));
    }
}
