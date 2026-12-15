//! What a bot's eyes catch: whether an enemy at the edge of its view is
//! spotted on a sight refresh, and how much later it reacts to one that is
//! small, far or seen only by its head. And where a walking bot's eyes may
//! turn off its path.

/// Off the view this far, degrees, an enemy in the sight cone is spotted
/// at once: the central view.
pub(crate) const CENTRAL_DEG: f32 = 40.0;
/// Nearer than this, units, an enemy anywhere in the sight cone is spotted
/// at once.
pub(crate) const NEAR_SPOT: f32 = 250.0;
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
        let off = |f: glam::Vec3| to.dot(f).clamp(-1.0, 1.0).acos().to_degrees();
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
        let far = ((self.range - NEAR_REACH) / (FAR_REACH - NEAR_REACH)).clamp(0.0, 1.0);
        stance * (1.0 - (1.0 - FAR_SIZE) * far)
    }

    /// Whether it lies outside the central view.
    fn peripheral(&self) -> bool {
        self.off_deg > CENTRAL_DEG
    }
}

/// Whether `c` is spotted on this sight refresh by a looker with the sight
/// cone `fov_deg` across and the spotting chance `base` per mille
/// ([`super::Skill::spot_base`]); `draw` is this refresh's draw for it.
/// Inside [`CENTRAL_DEG`] or [`NEAR_SPOT`] always, past the cone never,
/// and between them with the chance `base` times its size times its motion
/// across the view, at most 1. A 360-degree view sees all.
pub fn spot(c: &Candidate, fov_deg: f32, base: u16, draw: u32) -> bool {
    if fov_deg >= 360.0 {
        return true;
    }
    if c.off_deg > fov_deg * 0.5 {
        return false;
    }
    if !c.peripheral() || c.range < NEAR_SPOT {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::{Bot, Eyes, Looker, Seen, Skill, sight_enemy};

    fn at(off_deg: f32, range: f32, view_height: f32, across: f32) -> Candidate {
        Candidate {
            off_deg,
            range,
            view_height,
            across,
        }
    }

    /// The share of 10000 refreshes, 100 ms apart, on which a looker in
    /// slot 1 at level `level` spots `c` in slot 7, through the draw
    /// `sight_enemy` makes ([`Eyes::draw`]).
    fn rate(c: &Candidate, level: u8) -> f32 {
        let s = Skill::level(level);
        let hits = (0..10_000)
            .filter(|&i| {
                let e = Eyes {
                    base: s.spot_base,
                    slot: 1,
                    now: i * 100,
                    ahead: None,
                };
                spot(c, s.fov_deg, e.base, e.draw(7))
            })
            .count();
        hits as f32 / 10_000.0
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
    fn a_central_target_is_always_spotted() {
        for off in [0.0, 20.0, CENTRAL_DEG] {
            let c = at(off, 1400.0, 11.0, 0.0);
            assert_eq!(rate(&c, 0), 1.0, "{off} degrees off");
        }
    }

    #[test]
    fn a_target_past_the_cone_is_never_spotted() {
        // Level 1's cone is 120 across.
        let c = at(61.0, 100.0, 60.0, 190.0);
        assert_eq!(rate(&c, 1), 0.0);
        assert!(spot(&c, 360.0, 150, 999), "a 360-degree view sees all");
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
        assert!(Eyes::of(Some(&unaware), 0, 0).is_none());
    }

    #[test]
    fn eyes_off_is_todays_sight() {
        let off = Looker {
            eyes: None,
            ..looker(None, None, 120.0)
        };
        assert_eq!(picks(&off, prone(3)), (200, 0));
        assert!(Eyes::of(Some(&Bot::new("axis", true, 1)), 0, 0).is_none());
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

    #[test]
    fn a_peripheral_crouched_target_adds_its_size_term() {
        // Size 0.7: round(4 * 0.3) = 1.
        assert_eq!(slow(&at(50.0, 500.0, 40.0, 0.0), false), 1);
        // Prone at 1500: size 0.2, round(4 * 0.8) = 3, plus the head's 4.
        assert_eq!(slow(&at(50.0, 1500.0, 11.0, 0.0), true), 7);
    }
}
