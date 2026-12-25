//! What a bot's eyes catch: whether an enemy at the edge of its view, or
//! far off in the central view of a moving looker, is spotted on a sight
//! refresh, and how much later it reacts to one that is
//! small, far or seen only by its head. And where a walking bot's eyes may
//! turn off its path.

use vcod_common::fguard;

/// Off the view this far, degrees: the central view, where an enemy in the
/// sight cone is spotted at once, unless the looker moves ([`spot`]).
pub const CENTRAL_DEG: f32 = 40.0;
/// Nearer than this, units, an enemy anywhere in the sight cone is spotted
/// at once.
pub(crate) const NEAR_SPOT: f32 = 250.0;
/// A looker at this flat speed or more, units/s, spots any target in its
/// central view past [`MOVING_REACH`] by chance, as its edge does.
pub(crate) const MOVING_PACE: f32 = 100.0;
/// Past this range, units, a moving looker's central view rolls
/// ([`MOVING_PACE`]).
const MOVING_REACH: f32 = 600.0;
/// Motion across the view, degrees a second, that doubles the chance.
const OMEGA_REF: f32 = 5.0;
/// The most motion multiplies the chance by.
const MOTION_CAP: f32 = 6.0;
/// View heights at and over which a body reads standing, then crouched;
/// under the second, prone.
const STANDING_VIEW: f32 = 50.0;
const CROUCHED_VIEW: f32 = 40.0;
/// Out to this range, units, a body's size counts whole; it falls
/// linearly to [`FAR_SIZE`] at [`FAR_REACH`].
const NEAR_REACH: f32 = 600.0;
const FAR_REACH: f32 = 1500.0;
const FAR_SIZE: f32 = 0.5;
/// The most a small body or a head alone adds to the reaction, ticks.
const SLOW_TICKS: f32 = 4.0;
const HEAD_ONLY_TICKS: u8 = 4;
/// Thinks a fight's target is held before a newcomer in the central view
/// may take the fight ([`super::sight::pick_enemy`]): a target just taken
/// is not dropped for one walking in, and two newcomers at like range
/// trade the fight at most once a hold. Enemies in sight at the take never
/// take it ([`super::sight::Switch::known`]).
pub(crate) const SWITCH_HOLD_TICKS: u32 = 20;
/// A newcomer in the central view takes the fight from a held target
/// when nearer than this multiple of the target's range: past 1, one a
/// little farther than the target takes it too. An enemy under
/// [`super::sight::RETARGET_RATIO`] of that range comes before it.
pub(crate) const SWITCH_RATIO: f32 = 1.5;

/// The parts of [`super::Bot::eyes`], each acting only with the arm on
/// ([`super::Bot::sees`]). `bot_match`'s `EYES_*` knobs set them one by one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    /// Spotting by chance ([`spot`]) in `sight_enemy`.
    pub spot: bool,
    /// A moving looker's central view rolls ([`MOVING_PACE`]); off, the
    /// looker reads still.
    pub roll: bool,
    /// A walker's watch on the openings beside its path ([`Openings`]).
    pub sides: bool,
    /// A guard round the objective watches a way in
    /// ([`super::GuardPost::approach`]).
    pub guard: bool,
    /// Where a still bot looks: toward where its side met the enemy
    /// ([`super::BotView::contact`], [`StillLook`]), and off a post toward
    /// where the enemy comes from ([`super::BotView::enemy_from`]). Its
    /// side's board is written in every mode for it.
    pub look: bool,
    /// A fight switching to a newcomer in the central view
    /// ([`SWITCH_RATIO`]). With it on, `Eyes::of` gives an aware looker its
    /// eyes even with `spot` off.
    pub switch: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Parts {
            spot: true,
            roll: true,
            sides: true,
            guard: true,
            look: true,
            switch: true,
        }
    }
}

/// One of [`Parts`], in its knobs' order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Spot,
    Roll,
    Sides,
    Guard,
    Look,
    Switch,
}

impl Parts {
    pub const NONE: Parts = Parts {
        spot: false,
        roll: false,
        sides: false,
        guard: false,
        look: false,
        switch: false,
    };

    pub fn has(&self, p: Part) -> bool {
        match p {
            Part::Spot => self.spot,
            Part::Roll => self.roll,
            Part::Sides => self.sides,
            Part::Guard => self.guard,
            Part::Look => self.look,
            Part::Switch => self.switch,
        }
    }

    /// These parts with each `Some` of `given` (in [`Part`]'s order) set,
    /// the rest kept.
    pub fn with(self, given: [Option<bool>; 6]) -> Parts {
        let [spot, roll, sides, guard, look, switch] = given;
        Parts {
            spot: spot.unwrap_or(self.spot),
            roll: roll.unwrap_or(self.roll),
            sides: sides.unwrap_or(self.sides),
            guard: guard.unwrap_or(self.guard),
            look: look.unwrap_or(self.look),
            switch: switch.unwrap_or(self.switch),
        }
    }
}

/// An enemy in the sight cone as a looker's eyes take it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    /// Degrees between the view forward and the line to its chest.
    pub off_deg: f32,
    /// Units from the eye to its chest.
    pub range: f32,
    /// Its eye's height over its feet: its stance.
    pub view_height: f32,
    /// Its speed across the line of sight, units/s.
    pub across: f32,
}

impl Candidate {
    /// The candidate seen from `eye` with the view `forward` (unit) of an
    /// enemy whose chest is `chest`, eye `view_height` over the feet,
    /// moving at `velocity`. With `ahead`, the path's heading (a unit,
    /// flat) while a side watch turns the view off it, the smaller of the
    /// two angles counts: the path ahead is watched too.
    pub fn of(
        eye: glam::Vec3,
        forward: glam::Vec3,
        ahead: Option<glam::Vec3>,
        chest: glam::Vec3,
        view_height: f32,
        velocity: glam::Vec3,
    ) -> Self {
        let line = chest - eye;
        let range = line.length();
        let to = line.normalize_or_zero();
        let off = |f: glam::Vec3| fguard::clamp(to.dot(f), -1.0, 1.0).acos().to_degrees();
        let off_deg = ahead.map_or(off(forward), |a| off(forward).min(off(a)));
        Candidate {
            off_deg,
            range,
            view_height,
            across: (velocity - to * velocity.dot(to)).length(),
        }
    }

    /// Its apparent size, 0.4 to 1: its stance times its range's share.
    fn size(&self) -> f32 {
        let stance = if self.view_height >= STANDING_VIEW {
            1.0
        } else if self.view_height >= CROUCHED_VIEW {
            0.7
        } else {
            0.4
        };
        let far = fguard::clamp(
            (self.range - NEAR_REACH) / (FAR_REACH - NEAR_REACH),
            0.0,
            1.0,
        );
        stance * (1.0 - (1.0 - FAR_SIZE) * far)
    }

    /// Whether it lies outside the central view.
    fn peripheral(&self) -> bool {
        self.off_deg > CENTRAL_DEG
    }
}

/// Whether `c` is spotted on this sight refresh by a looker with the sight
/// cone `fov_deg` across, moving at `pace` (flat units/s), and the
/// spotting chance `base` per mille ([`super::Skill::spot_base`]); `draw`
/// is this refresh's draw for it. Inside [`NEAR_SPOT`] always, past the
/// cone never. Inside [`CENTRAL_DEG`] always too, unless the looker moves
/// at [`MOVING_PACE`] and `c` lies past [`MOVING_REACH`]. Otherwise with the
/// chance `base` times its size times its motion across the view, at most
/// 1. A 360-degree view sees all.
pub fn spot(c: &Candidate, fov_deg: f32, base: u16, draw: u32, pace: f32) -> bool {
    if fov_deg >= 360.0 {
        return true;
    }
    if c.off_deg > fov_deg * 0.5 {
        return false;
    }
    let on_the_move = pace >= MOVING_PACE && c.range > MOVING_REACH;
    if c.range < NEAR_SPOT || !(c.peripheral() || on_the_move) {
        return true;
    }
    let omega = (c.across / c.range).to_degrees();
    let motion = (1.0 + omega / OMEGA_REF).min(MOTION_CAP);
    let chance = (f32::from(base) * c.size() * motion).min(1000.0);
    ((draw % 1000) as f32) < chance
}

/// The ticks `c` adds to the reaction: [`HEAD_ONLY_TICKS`] when only its
/// head is seen, and outside the central view up to [`SLOW_TICKS`] more
/// for its smallness.
pub fn slow(c: &Candidate, head_only: bool) -> u8 {
    let head = if head_only { HEAD_ONLY_TICKS } else { 0 };
    let small = if c.peripheral() {
        (SLOW_TICKS * (1.0 - c.size())).round() as u8
    } else {
        0
    };
    head + small
}

/// How far a walker's view turns off its path's heading at most, degrees,
/// for a sight cone of `fov_deg`: 35, 45, 55 and 65 at skill levels 0 to 3.
/// A heard step past it is not looked at ([`super::Bot::step_look`]).
pub(crate) fn glance_cap(fov_deg: f32) -> f32 {
    fov_deg / 2.0 - 15.0
}

/// How far a walker's side rays reach, units ([`Openings`]).
pub(crate) const SIDE_RAY: f32 = 600.0;
/// Ticks between a walker's side probes: each lands on its slot's grid of
/// [`SIDE_EVERY`] ticks, one interval after the last, and in open ground
/// [`OPEN_EVERY`] after it ([`Openings::due`]).
pub(crate) const SIDE_EVERY: u32 = 5;
pub(crate) const OPEN_EVERY: u32 = 20;
/// The side rays' least and most angle off the path, degrees, fixed per
/// bot ([`side_deg`]).
const SIDE_DEG: (u32, u32) = (45, 75);
/// An opening's clear distance grows by at least this, units, and at
/// least doubles.
const OPENING_GROWTH: f32 = 300.0;
/// Two probes are compared only when the path's yaw moved less than this
/// between them, degrees.
const PATH_STEADY_DEG: f32 = 20.0;
/// A watch's least and most ticks.
const WATCH_TICKS: (u32, u32) = (6, 14);
/// The watch ends once its point lies this far off the path, degrees.
const WATCH_BEHIND_DEG: f32 = 90.0;
/// On a game whose keys go whole (`BotWorld::WHOLE_KEYS`), the watch's
/// offset off the path, degrees: (127, 127) runs exactly 45 off the view.
/// Under [`WHOLE_FORWARD_DEG`] off, the forward key goes alone.
pub(crate) const WHOLE_WATCH_DEG: f32 = 45.0;
pub(crate) const WHOLE_FORWARD_DEG: f32 = 22.5;
/// Salts [`side_deg`]'s draw apart from the other `posts::draw`s.
const SIDE_SALT: u32 = 0x7369_6400;

/// The angle off the path, degrees, at which the bot in `slot` casts its
/// side rays: 45 to 75, fixed per slot.
pub(crate) fn side_deg(slot: usize) -> f32 {
    let (lo, hi) = SIDE_DEG;
    (lo + (super::posts::draw(slot, 0, SIDE_SALT) % u64::from(hi - lo + 1)) as u32) as f32
}

/// A walker's watch on the openings beside its path ([`Openings::update`]).
/// The driver casts the side rays ([`super::BotView::sides`]); the brain
/// turns the view under `walk_turn`'s gate, within [`glance_cap`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Openings {
    last: Option<Probe>,
    watch: Option<Watch>,
    /// The watch turned the view this think, or its hand-back runs: the
    /// watch may go on through its own hand-back.
    pub(crate) turned: bool,
}

/// One side probe: the left and right clear distances, the path's yaw and
/// the tick it was cast on, and whether both this one and the one an
/// interval before it ran clear to [`SIDE_RAY`] (open ground).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Probe {
    sides: [f32; 2],
    path_yaw: f32,
    tick: u32,
    open: bool,
}

/// A watch under way: the point looked at and the tick it ends on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Watch {
    at: [f32; 3],
    until: u32,
}

impl Openings {
    /// Ticks between this walker's probes: [`OPEN_EVERY`] in open ground,
    /// else [`SIDE_EVERY`].
    pub(crate) fn every(&self) -> u32 {
        if self.last.is_some_and(|p| p.open) {
            OPEN_EVERY
        } else {
            SIDE_EVERY
        }
    }

    /// Another look took the view: the watch is over, its hand-back too.
    pub(crate) fn end(&mut self) {
        self.watch = None;
        self.turned = false;
    }

    /// Whether a probe on `tick` is one interval or more after the last:
    /// on the slot's [`SIDE_EVERY`] grid, an open-ground probe then lands
    /// exactly [`OPEN_EVERY`] after the one before and is read against it.
    pub(crate) fn due(&self, tick: u32) -> bool {
        self.last
            .is_none_or(|p| tick.wrapping_sub(p.tick) >= self.every())
    }

    /// The watch's view yaw on `tick` for an eye at `eye` walking a path
    /// at `path_yaw`, unclamped; none with no watch. `sides`, on a probe
    /// tick, holds the left and right clear distances and the rays' angle
    /// off the path. A side whose distance at least doubled and grew by
    /// [`OPENING_GROWTH`] since the probe one interval before, the path
    /// turned less than [`PATH_STEADY_DEG`] meanwhile, starts a watch on
    /// the ray's end; in open ground `contact` does (the last seen enemy,
    /// else where the enemy comes from). A watch lasts a draw of
    /// [`WATCH_TICKS`] off `draw`, and ends once its point lies
    /// [`WATCH_BEHIND_DEG`] off the path.
    pub(crate) fn update(
        &mut self,
        sides: Option<([f32; 2], f32)>,
        eye: [f32; 3],
        path_yaw: f32,
        tick: u32,
        draw: u32,
        contact: Option<[f32; 3]>,
    ) -> Option<f32> {
        self.watch = self.watch.filter(|w| tick < w.until);
        if let Some((d, deg)) = sides {
            let every = self.every();
            let clear = |d: [f32; 2]| d.iter().all(|&x| x >= SIDE_RAY);
            let before = self.last.filter(|p| p.tick.wrapping_add(every) == tick);
            let open = clear(d) && before.is_some_and(|p| clear(p.sides));
            let steady =
                before.filter(|p| super::yaw_diff(path_yaw, p.path_yaw).abs() < PATH_STEADY_DEG);
            let (lo, hi) = WATCH_TICKS;
            let until = tick + lo + draw % (hi - lo + 1);
            if self.watch.is_none()
                && let Some(p) = steady
            {
                let grew = |i: usize| d[i] - p.sides[i];
                let side = (0..2)
                    .filter(|&i| d[i] >= 2.0 * p.sides[i] && grew(i) >= OPENING_GROWTH)
                    .max_by(|&a, &b| grew(a).total_cmp(&grew(b)));
                self.watch = side.map(|i| {
                    let off = if i == 0 { deg } else { -deg };
                    let ray = glam::Vec2::from_angle((path_yaw + off).to_radians()) * d[i];
                    Watch {
                        at: [eye[0] + ray.x, eye[1] + ray.y, eye[2]],
                        until,
                    }
                });
            }
            if self.watch.is_none() && open {
                self.watch = contact.map(|at| Watch { at, until });
            }
            self.last = Some(Probe {
                sides: d,
                path_yaw,
                tick,
                open,
            });
        }
        let w = self.watch?;
        let yaw = (w.at[1] - eye[1]).atan2(w.at[0] - eye[0]).to_degrees();
        if super::yaw_diff(yaw, path_yaw).abs() > WATCH_BEHIND_DEG {
            self.watch = None;
            return None;
        }
        Some(yaw)
    }
}

/// The (forward, right) keys of a whole-key game for a body walking its
/// path at `path` with the view at `look`: the whole keys that run nearest
/// the path, a multiple of [`WHOLE_WATCH_DEG`] off the view. The forward
/// key alone under [`WHOLE_FORWARD_DEG`] off, both under 67.5 off; a tie
/// rounds away from the path's own key (22.5 gives both, 67.5 the strafe).
pub(crate) fn whole_keys(path: f32, look: f32) -> (i8, i8) {
    let off = super::yaw_diff(path, look);
    super::walk::full_keys(((off / WHOLE_WATCH_DEG).round() * WHOLE_WATCH_DEG).to_radians())
}

/// The view yaw a look toward `ty` takes from a path at `path` on a
/// whole-key game: the nearest multiple of [`WHOLE_WATCH_DEG`] off the
/// path, where [`whole_keys`] run the path itself.
pub(crate) fn octant_look(path: f32, ty: f32) -> f32 {
    let off = super::yaw_diff(ty, path);
    path + (off / WHOLE_WATCH_DEG).round() * WHOLE_WATCH_DEG
}

/// The view yaw a heard step's look toward `ty` takes from a path at `path`
/// on a whole-key game, for a glance cap `cap`: the path itself under
/// [`WHOLE_FORWARD_DEG`] off, else exactly [`WHOLE_WATCH_DEG`] off toward
/// it, none where the cap is less. Both keep [`whole_keys`] on the path.
pub(crate) fn whole_look(path: f32, ty: f32, cap: f32) -> Option<f32> {
    let off = super::yaw_diff(ty, path);
    if off.abs() < WHOLE_FORWARD_DEG {
        return Some(path);
    }
    (cap >= WHOLE_WATCH_DEG).then(|| path + WHOLE_WATCH_DEG.copysign(off))
}

/// A still bot's look toward a contact on its side's board
/// ([`super::Bot::still_yaw`]), in the bot's thinks. Kept once over, so the
/// same contact starts no second look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StillLook {
    /// The contact's spot.
    pub at: [f32; 3],
    /// The contact's first write ([`super::board::Contact::since`]): another
    /// is a new contact.
    pub since: i32,
    /// The think the look ends on.
    pub until: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::{Bot, Eyes, Looker, Seen, Skill, chest, sight_enemy};

    /// Whole keys run the octant nearest the path from any view, and a
    /// look's view stands on the octant nearest its target.
    #[test]
    fn whole_keys_run_the_nearest_octant() {
        for (look, keys) in [
            (90.0, (127, 0)),
            (80.0, (127, 0)),
            (67.5, (127, -127)),
            (50.0, (127, -127)),
            (22.5, (0, -127)),
            (0.0, (0, -127)),
            (270.0, (-127, 0)),
            (300.0, (-127, -127)),
            (130.0, (127, 127)),
            (170.0, (0, 127)),
        ] {
            assert_eq!(whole_keys(90.0, look), keys, "view {look}");
        }
        assert_eq!(octant_look(90.0, 100.0), 90.0);
        assert_eq!(octant_look(90.0, 30.0), 45.0);
        assert_eq!(octant_look(90.0, -45.0), -45.0);
    }

    fn at(off_deg: f32, range: f32, view_height: f32, across: f32) -> Candidate {
        Candidate {
            off_deg,
            range,
            view_height,
            across,
        }
    }

    /// The share of 10000 refreshes, 100 ms apart, on which a still looker
    /// in slot 1 at level `level` spots `c` in slot 7, through the draw
    /// `sight_enemy` makes ([`Eyes::draw`]).
    fn rate(c: &Candidate, level: u8) -> f32 {
        rate_moving(c, level, 0.0)
    }

    /// [`rate`] for a looker moving at `pace`, units/s.
    fn rate_moving(c: &Candidate, level: u8, pace: f32) -> f32 {
        let s = Skill::level(level);
        let hits = (0..10_000)
            .filter(|&i| {
                let e = Eyes {
                    base: s.spot_base,
                    slot: 1,
                    now: i * 100,
                    ahead: None,
                    pace,
                    spot: true,
                    held: None,
                    switch: false,
                    known: 0,
                };
                spot(c, s.fov_deg, e.base, e.draw(7), e.pace)
            })
            .count();
        hits as f32 / 10_000.0
    }

    #[test]
    fn parts_default_on_and_none_is_off() {
        let all = [
            Part::Spot,
            Part::Roll,
            Part::Sides,
            Part::Guard,
            Part::Look,
            Part::Switch,
        ];
        assert!(all.iter().all(|p| Parts::default().has(*p)));
        assert!(all.iter().all(|p| !Parts::NONE.has(*p)));
    }

    #[test]
    fn sees_needs_the_arm_and_the_part() {
        let off = Bot {
            eyes: false,
            ..Bot::new("axis", true, 1)
        };
        assert_eq!(off.eyes_parts, Parts::default());
        assert!(!off.sees(Part::Spot));
        let on = Bot {
            eyes: true,
            eyes_parts: Parts {
                look: false,
                ..Parts::default()
            },
            ..Bot::new("axis", true, 1)
        };
        assert!(!on.sees(Part::Look));
        assert!(on.sees(Part::Spot));
    }

    #[test]
    fn the_glance_cap_grows_with_the_sight_cone() {
        let caps: Vec<f32> = (0..=3)
            .map(|l| glance_cap(Skill::level(l).fov_deg))
            .collect();
        assert_eq!(caps, [35.0, 45.0, 55.0, 65.0]);
    }

    #[test]
    fn the_spot_base_grows_with_the_level() {
        let bases: Vec<u16> = (0..=3).map(|l| Skill::level(l).spot_base).collect();
        assert_eq!(bases, [100, 150, 200, 250]);
        assert_eq!(Skill::at(1.5, 0).spot_base, 175);
    }

    #[test]
    fn a_still_looker_always_spots_a_central_target() {
        for off in [0.0, 20.0, CENTRAL_DEG] {
            let c = at(off, 1400.0, 11.0, 0.0);
            assert_eq!(rate(&c, 0), 1.0, "{off} degrees off");
        }
    }

    /// A moving looker rolls for a far target in its central view: a still
    /// one spots at the base rate, cut by its range, a near one at once.
    #[test]
    fn a_moving_looker_spots_a_far_still_target_ahead_at_the_base_rate() {
        let far = at(20.0, 1000.0, 60.0, 0.0);
        let r = rate_moving(&far, 1, MOVING_PACE);
        assert!((0.10..=0.135).contains(&r), "{r}");
        assert_eq!(rate_moving(&far, 1, MOVING_PACE - 1.0), 1.0);
        assert_eq!(
            rate_moving(&at(20.0, MOVING_REACH, 60.0, 0.0), 1, 190.0),
            1.0
        );
        // 150 per mille, size 0.78, motion 1 + 10.9 / 5: about 0.37.
        let crossing = rate_moving(&at(20.0, 1000.0, 60.0, 190.0), 1, 190.0);
        assert!((0.33..=0.41).contains(&crossing), "{crossing}");
    }

    #[test]
    fn the_pace_is_the_looker_s_flat_speed() {
        let bot = Bot {
            eyes: true,
            ..Bot::new("axis", true, 1)
        };
        let e = Eyes::of(Some(&bot), 0, 0, [60.0, 80.0, -300.0]).unwrap();
        assert_eq!(e.pace, 100.0);
    }

    #[test]
    fn a_target_past_the_cone_is_never_spotted() {
        // Level 1's cone is 120 across.
        let c = at(61.0, 100.0, 60.0, 190.0);
        assert_eq!(rate(&c, 1), 0.0);
        assert!(spot(&c, 360.0, 150, 999, 0.0), "a 360-degree view sees all");
    }

    #[test]
    fn a_near_target_in_the_cone_is_spotted_still_or_moving() {
        for across in [0.0, 190.0] {
            assert_eq!(rate(&at(59.0, 240.0, 11.0, across), 1), 1.0);
        }
    }

    #[test]
    fn a_still_peripheral_target_spots_at_the_base_rate() {
        let r = rate(&at(50.0, 500.0, 60.0, 0.0), 1);
        assert!((0.13..=0.17).contains(&r), "{r}");
    }

    #[test]
    fn a_runner_crossing_the_view_is_seen_fast() {
        let r = rate(&at(50.0, 500.0, 60.0, 190.0), 1);
        assert!((0.75..=0.85).contains(&r), "{r}");
    }

    /// A runner straight at the bot moves nothing across its view: his
    /// chance is the base's, cut by his range.
    #[test]
    fn a_runner_heading_straight_in_is_seen_at_the_base_rate() {
        let eye = glam::Vec3::new(0.0, 0.0, 60.0);
        let chest = glam::Vec3::new(1400.0 * 0.6, 1400.0 * 0.8, 60.0);
        let toward = -(chest - eye).normalize() * 190.0;
        let c = Candidate::of(eye, glam::Vec3::X, None, chest, 60.0, toward);
        assert!(c.across < 1e-3, "{}", c.across);
        assert!((c.off_deg - 53.13).abs() < 0.01, "{}", c.off_deg);
        let r = rate(&c, 1);
        assert!((0.065..=0.10).contains(&r), "{r}");
    }

    #[test]
    fn a_crouch_walker_is_seen_slower_than_a_runner() {
        let walker = rate(&at(50.0, 500.0, 40.0, 60.0), 1);
        let runner = rate(&at(50.0, 500.0, 60.0, 190.0), 1);
        assert!((0.22..=0.28).contains(&walker), "{walker}");
        assert!(walker < runner / 2.0);
    }

    #[test]
    fn a_higher_level_spots_sooner() {
        let c = at(45.0, 700.0, 60.0, 30.0);
        let rates: Vec<f32> = (0..=3).map(|l| rate(&c, l)).collect();
        assert!(rates.windows(2).all(|w| w[0] < w[1]), "{rates:?}");
    }

    #[test]
    fn a_prone_far_target_spots_slower_than_a_standing_near_one() {
        let prone = rate(&at(50.0, 1500.0, 11.0, 0.0), 1);
        let standing = rate(&at(50.0, 400.0, 60.0, 0.0), 1);
        assert!(prone < 0.05 && prone * 4.0 < standing, "{prone} {standing}");
    }

    /// The path ahead counts while a side watch turns the view off it.
    #[test]
    fn the_path_ahead_is_watched_too() {
        let eye = glam::Vec3::ZERO;
        let chest = glam::Vec3::new(500.0, 0.0, 0.0);
        let side = glam::Vec3::Y;
        let off = |ahead| Candidate::of(eye, side, ahead, chest, 60.0, glam::Vec3::ZERO).off_deg;
        assert!((off(None) - 90.0).abs() < 1e-3);
        assert!(off(Some(glam::Vec3::X)) < 1e-3);
    }

    /// A looker at the origin, eye at 60, facing +x with a 120 cone, eyes
    /// on at level 1's base.
    fn looker(tracked: Option<usize>, attacker: Option<usize>, fov: f32) -> Looker {
        Looker {
            origin: glam::Vec3::ZERO,
            eye: glam::Vec3::new(0.0, 0.0, 60.0),
            view: [0.0; 3],
            fov,
            tracked,
            attacker,
            eyes: Some(Eyes {
                base: 150,
                slot: 0,
                now: 0,
                ahead: None,
                pace: 0.0,
                spot: true,
                held: None,
                switch: false,
                known: 0,
            }),
        }
    }

    /// A still, prone enemy 1400 out at 55 degrees off the view, chest
    /// covered: spotted on about 3% of refreshes, 7 ticks slow.
    fn prone(slot: usize) -> Seen {
        let (s, c) = 55f32.to_radians().sin_cos();
        let origin = glam::Vec3::new(1400.0 * c, 1400.0 * s, 0.0);
        Seen {
            slot,
            origin,
            eye: origin + glam::Vec3::Z * 11.0,
            view_height: 11.0,
            velocity: [0.0; 3],
        }
    }

    /// The refreshes out of 200 on which `me` picks `seen`, and the
    /// largest `slow` it carried.
    fn picks(me: &Looker, seen: Seen) -> (usize, u8) {
        let head = |p: [f32; 3]| p[2] > 10.0;
        (0..200).fold((0, 0), |(n, slow), now| {
            let me = Looker {
                eyes: me.eyes.map(|e| Eyes {
                    now: now * 100,
                    ..e
                }),
                ..*me
            };
            match sight_enemy(&me, [seen], head) {
                Some(e) => (n + 1, slow.max(e.slow)),
                None => (n, slow),
            }
        })
    }

    #[test]
    fn the_tracked_target_the_attacker_and_a_seat_bypass_spotting() {
        let (n, slow) = picks(&looker(None, None, 120.0), prone(3));
        assert!((1..20).contains(&n) && slow == 7, "{n} {slow}");
        assert_eq!(picks(&looker(Some(3), None, 120.0), prone(3)), (200, 0));
        assert_eq!(picks(&looker(None, Some(3), 120.0), prone(3)), (200, 0));
        assert_eq!(picks(&looker(None, None, 360.0), prone(3)), (200, 0));
        let unaware = Bot {
            aware: false,
            eyes: true,
            ..Bot::new("axis", true, 1)
        };
        assert!(Eyes::of(Some(&unaware), 0, 0, [0.0; 3]).is_none());
    }

    /// A moving looker rolls for a far prone enemy dead ahead, but never
    /// for its tracked target, its attacker, or from a seat.
    #[test]
    fn a_moving_looker_keeps_the_bypasses() {
        let moving = |tracked, attacker, fov| {
            let l = looker(tracked, attacker, fov);
            Looker {
                eyes: l.eyes.map(|e| Eyes { pace: 190.0, ..e }),
                ..l
            }
        };
        let origin = glam::Vec3::new(1400.0, 0.0, 0.0);
        let ahead = Seen {
            eye: origin + glam::Vec3::Z * 11.0,
            origin,
            ..prone(3)
        };
        let (n, _) = picks(&moving(None, None, 120.0), ahead);
        assert!((1..40).contains(&n), "{n}");
        assert_eq!(picks(&moving(Some(3), None, 120.0), ahead), (200, 0));
        assert_eq!(picks(&moving(None, Some(3), 120.0), ahead), (200, 0));
        assert_eq!(picks(&moving(None, None, 360.0), ahead), (200, 0));
    }

    /// Eyes with only the switch part on roll for nothing: a far, still,
    /// prone enemy at the edge of the view is picked on every refresh,
    /// with no reaction stretch.
    #[test]
    fn a_switch_only_looker_spots_as_today() {
        let bot = Bot {
            eyes: true,
            eyes_parts: Parts {
                switch: true,
                ..Parts::NONE
            },
            ..Bot::new("axis", true, 1)
        };
        let e = Eyes::of(Some(&bot), 0, 0, [190.0, 0.0, 0.0]).unwrap();
        assert!(!e.spot && e.pace == 0.0);
        let l = looker(None, None, 120.0);
        let me = Looker {
            eyes: l.eyes.map(|x| Eyes { spot: false, ..x }),
            ..l
        };
        assert_eq!(picks(&me, prone(3)), (200, 0));
    }

    #[test]
    fn eyes_off_is_todays_sight() {
        let off = Looker {
            eyes: None,
            ..looker(None, None, 120.0)
        };
        assert_eq!(picks(&off, prone(3)), (200, 0));
        let bot = Bot {
            eyes: false,
            ..Bot::new("axis", true, 1)
        };
        assert!(Eyes::of(Some(&bot), 0, 0, [0.0; 3]).is_none());
    }

    /// A still, standing enemy `range` out at `deg` off the view.
    fn standing(slot: usize, range: f32, deg: f32) -> Seen {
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

    /// [`looker`] fighting slot 2, held 40 thinks, spotting or not.
    fn fighting(spot: bool) -> Looker {
        let l = looker(Some(2), None, 120.0);
        Looker {
            eyes: l.eyes.map(|e| Eyes {
                spot,
                held: Some(40),
                ..e
            }),
            ..l
        }
    }

    #[test]
    fn a_peripheral_newcomer_keeps_todays_ratio() {
        let me = fighting(false);
        let pick = |deg: f32, share: f32| {
            let foes = [standing(2, 500.0, 0.0), standing(1, 500.0 * share, deg)];
            sight_enemy(&me, foes, |_| true).map(|e| e.slot)
        };
        assert_eq!(pick(50.0, 0.8), Some(2));
        assert_eq!(pick(30.0, 0.8), Some(1), "central");
        assert_eq!(pick(50.0, 0.5), Some(1), "under 0.6");
    }

    /// A moving looker rolls for a far prone newcomer dead ahead: the
    /// fight switches to it on exactly the refreshes that spot it.
    #[test]
    fn an_unspotted_newcomer_is_never_switched_to() {
        let f = fighting(true);
        let moving = f.eyes.map(|e| Eyes { pace: 190.0, ..e }).unwrap();
        let target = standing(2, 1400.0, 0.0);
        let newcomer = Seen {
            view_height: 11.0,
            eye: glam::Vec3::new(1000.0, 0.0, 11.0),
            ..standing(1, 1000.0, 0.0)
        };
        let c = Candidate::of(
            f.eye,
            glam::Vec3::X,
            None,
            chest(newcomer.origin.into(), 11.0).into(),
            11.0,
            glam::Vec3::ZERO,
        );
        let mut spotted = 0;
        for t in 0..200 {
            let e = Eyes {
                now: t * 100,
                ..moving
            };
            let me = Looker { eyes: Some(e), ..f };
            let hit = spot(&c, me.fov, e.base, e.draw(1), e.pace);
            let pick = sight_enemy(&me, [target, newcomer], |_| true).map(|e| e.slot);
            assert_eq!(pick, Some(if hit { 1 } else { 2 }), "refresh {t}");
            spotted += usize::from(hit);
        }
        assert!((1..200).contains(&spotted), "{spotted}");
    }

    #[test]
    fn a_central_body_target_adds_no_reaction() {
        assert_eq!(slow(&at(0.0, 1400.0, 60.0, 0.0), false), 0);
        assert_eq!(slow(&at(CENTRAL_DEG, 1400.0, 11.0, 0.0), false), 0);
    }

    #[test]
    fn a_head_alone_adds_four_ticks() {
        assert_eq!(slow(&at(0.0, 500.0, 60.0, 0.0), true), 4);
        assert_eq!(slow(&at(50.0, 500.0, 60.0, 0.0), true), 4);
    }

    /// The yaws [`Openings::update`] returns for an eye at the origin, rays
    /// 60 off the path, over `probes` of (tick, left and right distances,
    /// path yaw), each fed on its own tick.
    fn feed(probes: &[(u32, [f32; 2], f32)]) -> Vec<Option<f32>> {
        let mut o = Openings::default();
        probes
            .iter()
            .map(|&(tick, d, path)| o.update(Some((d, 60.0)), [0.0; 3], path, tick, 0, None))
            .collect()
    }

    fn near(a: Option<f32>, b: f32) -> bool {
        a.is_some_and(|a| (crate::bots::yaw_diff(a, b)).abs() < 0.01)
    }

    #[test]
    fn an_opening_beside_the_path_turns_the_watch() {
        // Left: 100 -> 500, the ray 60 left of north.
        let left = feed(&[(5, [100.0, 100.0], 90.0), (10, [500.0, 100.0], 90.0)]);
        assert_eq!(left[0], None);
        assert!(near(left[1], 150.0), "{left:?}");
        // Right: 200 -> 520, at least double and 300 more.
        let right = feed(&[(5, [100.0, 200.0], 90.0), (10, [100.0, 520.0], 90.0)]);
        assert!(near(right[1], 30.0), "{right:?}");
        // Doubled but under 300 more, or neither: none.
        let small = feed(&[(5, [200.0, 400.0], 90.0), (10, [450.0, 600.0], 90.0)]);
        assert_eq!(small[1], None);
        // The watch lasts the draw's 6 ticks on the probe's own.
        let mut o = Openings::default();
        o.update(Some(([100.0, 100.0], 60.0)), [0.0; 3], 90.0, 5, 0, None);
        o.update(Some(([500.0, 100.0], 60.0)), [0.0; 3], 90.0, 10, 0, None);
        let held: Vec<bool> = (11..20)
            .map(|t| o.update(None, [0.0; 3], 90.0, t, 0, None).is_some())
            .collect();
        assert_eq!(
            held,
            [true, true, true, true, true, false, false, false, false]
        );
    }

    #[test]
    fn a_corridor_keeps_the_path_look() {
        let probes: Vec<_> = (1..=20)
            .map(|i| (i * SIDE_EVERY, [120.0, 90.0], 90.0))
            .collect();
        assert!(feed(&probes).iter().all(Option::is_none));
    }

    #[test]
    fn a_path_turn_is_no_opening() {
        let turned = feed(&[(5, [100.0, 100.0], 90.0), (10, [500.0, 100.0], 115.0)]);
        assert_eq!(turned[1], None);
        let steady = feed(&[(5, [100.0, 100.0], 90.0), (10, [500.0, 100.0], 105.0)]);
        assert!(steady[1].is_some(), "15 degrees is steady");
    }

    #[test]
    fn a_stale_probe_is_no_opening() {
        let probes = [
            (5, [100.0, 100.0], 90.0),
            (15, [500.0, 100.0], 90.0),
            (20, [500.0, 100.0], 90.0),
            (25, [500.0, 500.0], 90.0),
        ];
        let yaws = feed(&probes);
        assert_eq!(yaws[1], None, "two intervals: only stored");
        assert_eq!(yaws[2], None, "compared with the stored one");
        assert!(near(yaws[3], 30.0), "{yaws:?}");
    }

    /// The yaw is the point's from the eye each tick, and the watch ends
    /// once the point lies 90 off the path, ahead of its draw.
    #[test]
    fn the_watch_tracks_its_point_as_the_body_passes() {
        let mut o = Openings::default();
        o.update(Some(([100.0, 100.0], 45.0)), [0.0; 3], 90.0, 5, 8, None);
        let first = o.update(Some(([400.0, 100.0], 45.0)), [0.0; 3], 90.0, 10, 8, None);
        assert!(near(first, 135.0), "{first:?}");
        // The point is (-283, 283); the eye runs north 60 a tick.
        let yaws: Vec<Option<f32>> = (1..=6)
            .map(|i| o.update(None, [0.0, 60.0 * i as f32, 0.0], 90.0, 10 + i, 8, None))
            .collect();
        let live: Vec<f32> = yaws.iter().map_while(|y| *y).collect();
        assert_eq!(live.len(), 4, "{yaws:?}");
        assert!(live.windows(2).all(|w| w[1] > w[0]), "{live:?}");
        assert!(yaws[4..].iter().all(Option::is_none), "{yaws:?}");
        assert!(o.watch.is_none(), "ended, not paused");
    }

    #[test]
    fn a_peripheral_crouched_target_adds_its_size_term() {
        // Size 0.7: round(4 * 0.3) = 1.
        assert_eq!(slow(&at(50.0, 500.0, 40.0, 0.0), false), 1);
        // Prone at 1500: size 0.2, round(4 * 0.8) = 3, plus the head's 4.
        assert_eq!(slow(&at(50.0, 1500.0, 11.0, 0.0), true), 7);
    }
}
