//! `StuckInClient`: retail's push that separates two overlapping players
//! (docs/research/cod11-player-clip.md, "StuckInClient").

use glam::{Vec2, Vec3};
use vcod_common::movetrace::{CONTENTS_BODY, CONTENTS_CORPSE};

/// One slot's view into the scan: everything `StuckInClient` reads off a
/// client, built fresh per caller so a slot scanned earlier in the same end
/// frame is seen with its post-push contents.
#[derive(Clone, Copy, Debug)]
pub struct StuckView {
    /// `pm_flags & PMF_OWN_VIEW`; a clear one anywhere in the scan aborts it.
    pub own_view: bool,
    /// sessionState 0: playing, not dead.
    pub playing: bool,
    pub health: i32,
    pub contents: u32,
    pub origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub vel_xy: Vec2,
    pub speed: f32,
    /// UO's `EF_IN_VEHICLE`: a seated player is no partner (game.mp.uo
    /// 0x4258c).
    pub seated: bool,
}

/// Which module's scan: 1.1's gives up on any slot without its own view, the others pass over it
/// (cod11-player-clip.md 6.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StuckRules {
    V1_1,
    V1_5,
    /// lnxded 0x80f6e9e (cod2-turrets.md 14.2); `eject` is `g_playerCollisionEjectSpeed`.
    Cod2 {
        eject: f32,
    },
    /// `cod4_lnxded` 0x80a559e (cod4-combat.md 17), `eject` the same dvar.
    Cod4 {
        eject: f32,
    },
}

pub struct Push {
    pub other: usize,
    pub self_vel: Vec2,
    pub other_vel: Vec2,
}

/// Retail's jitter term off the caller's 31-bit `rand()`: 1.1's `-1 -
/// r/2^30`, the others' `r/2^31 + r/2^31 - 1` (cod11-player-clip.md 6.4,
/// 13.4). Both are exact in an `f64`, as on the x87 stack.
fn jitter(rules: StuckRules, rand: &mut impl FnMut() -> u32) -> f64 {
    let r = rand() as f64;
    match rules {
        StuckRules::V1_1 => -1.0 - r / 1073741824.0,
        StuckRules::V1_5 | StuckRules::Cod2 { .. } | StuckRules::Cod4 { .. } => {
            r / 2147483648.0 * 2.0 - 1.0
        }
    }
}

/// The separation plus the jitter, stored, then `VectorNormalize2D`: 1.1d's stores the length, 1.5b's
/// and UO's its square and the reciprocal (player-clip doc 13.4), CoD2's (0x80a44c2) the square,
/// CoD4's (0x81915d8) none of them.
fn push_dir(rules: StuckRules, d: Vec2, jx: f64, jy: f64) -> Vec2 {
    let x = (d.x as f64 + jx) as f32;
    let y = (d.y as f64 + jy) as f32;
    let (xd, yd) = (x as f64, y as f64);
    match rules {
        StuckRules::V1_1 => {
            let len = (xd * xd + yd * yd).sqrt() as f32;
            if len == 0.0 {
                return Vec2::new(x, y);
            }
            let il = 1.0 / len as f64;
            Vec2::new((xd * il) as f32, (yd * il) as f32)
        }
        StuckRules::V1_5 => {
            let len = ((xd * xd + yd * yd) as f32).sqrt();
            if len == 0.0 {
                return Vec2::new(x, y);
            }
            let il = 1.0 / len;
            Vec2::new(x * il, y * il)
        }
        StuckRules::Cod2 { .. } => {
            let len = ((xd * xd + yd * yd) as f32).sqrt();
            if len == 0.0 {
                return Vec2::new(x, y);
            }
            let il = 1.0 / f64::from(len);
            Vec2::new((xd * il) as f32, (yd * il) as f32)
        }
        StuckRules::Cod4 { .. } => {
            let len = (xd * xd + yd * yd).sqrt();
            if len == 0.0 {
                return Vec2::new(x, y);
            }
            let il = 1.0 / len;
            Vec2::new((xd * il) as f32, (yd * il) as f32)
        }
    }
}

/// Inclusive overlap of the two boxes, then the capsule radius test on x/y. 1.1 adds the boxes up
/// itself; the others read `r.absmin` and `r.absmax`, which the link grew a unit a side
/// (cod11-player-clip.md 6.3).
fn overlaps(rules: StuckRules, me: &StuckView, other: &StuckView) -> bool {
    let grown = match rules {
        StuckRules::V1_1 => Vec3::ZERO,
        StuckRules::V1_5 | StuckRules::Cod2 { .. } | StuckRules::Cod4 { .. } => Vec3::ONE,
    };
    let bounds = |v: &StuckView| (v.origin + v.mins - grown, v.origin + v.maxs + grown);
    let ((my_min, my_max), (o_min, o_max)) = (bounds(me), bounds(other));
    if my_min.x > o_max.x
        || my_max.x < o_min.x
        || my_min.y > o_max.y
        || my_max.y < o_min.y
        || my_min.z > o_max.z
        || my_max.z < o_min.z
    {
        return false;
    }
    let d = (other.origin - me.origin).truncate();
    let r = me.maxs.x + other.maxs.x;
    d.length_squared() <= r * r
}

/// `StuckInClient` (1.1 0x40934, 1.5 0x3a449, UO 0x4258c, CoD2 0x80f6e9e, CoD4 0x80a559e) for
/// `me`; `None` in a slot is a free slot.
pub fn stuck_in_client(
    me: usize,
    views: &[Option<StuckView>],
    rules: StuckRules,
    mut rand: impl FnMut() -> u32,
) -> Option<Push> {
    let my = views.get(me).copied().flatten()?;
    let self_body = my.contents == CONTENTS_BODY || my.contents == CONTENTS_CORPSE;
    if !my.own_view || !my.playing || !self_body {
        return None;
    }
    for (i, slot) in views.iter().enumerate() {
        let Some(other) = slot else { continue };
        if !other.own_view {
            if rules == StuckRules::V1_1 {
                return None;
            }
            continue;
        }
        let other_body = other.contents == CONTENTS_BODY || other.contents == CONTENTS_CORPSE;
        if !other.playing || i == me || other.health <= 0 || !other_body || other.seated {
            continue;
        }
        if !overlaps(rules, &my, other) {
            continue;
        }
        let d = (other.origin - my.origin).truncate();
        let jx = jitter(rules, &mut rand);
        let jy = jitter(rules, &mut rand);
        let dir = push_dir(rules, d, jx, jy);
        let pushed = |v: &StuckView| match rules {
            _ if v.vel_xy.length_squared() <= 0.0 => 0.0,
            StuckRules::Cod2 { eject } | StuckRules::Cod4 { eject } => eject,
            _ => v.speed,
        };
        let (mut s_me, mut s_other) = (pushed(&my), pushed(other));
        if s_me < 1e-4 && s_other < 1e-4 {
            s_me = my.speed;
            s_other = other.speed;
        }
        return Some(Push {
            other: i,
            self_vel: -dir * s_me,
            other_vel: dir * s_other,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(x: f32, vx: f32) -> StuckView {
        StuckView {
            own_view: true,
            playing: true,
            health: 100,
            contents: CONTENTS_BODY,
            origin: Vec3::new(x, 0.0, 0.0),
            mins: Vec3::new(-15.0, -15.0, 0.0),
            maxs: Vec3::new(15.0, 15.0, 70.0),
            vel_xy: Vec2::new(vx, 0.0),
            speed: 190.0,
            seated: false,
        }
    }
    const MID: u32 = 1 << 30; // j = -1 - 2^30 / 2^30 = -2

    #[test]
    fn both_still_both_take_speed() {
        let views = [Some(view(0.0, 0.0)), Some(view(10.0, 0.0))];
        let p = stuck_in_client(0, &views, StuckRules::V1_1, || MID).unwrap();
        assert_eq!(p.other, 1);
        // dir = normalize((10, 0) + (-2, -2)) = normalize(8, -2)
        let d = Vec2::new(8.0, -2.0).normalize();
        assert!(
            (p.other_vel - d * 190.0).length() < 1e-3 && (p.self_vel + d * 190.0).length() < 1e-3
        );
    }

    #[test]
    fn only_the_mover_is_pushed() {
        let views = [Some(view(0.0, 100.0)), Some(view(10.0, 0.0))];
        let p = stuck_in_client(0, &views, StuckRules::V1_1, || MID).unwrap();
        assert_eq!(p.other_vel, Vec2::ZERO);
        assert!((p.self_vel.length() - 190.0).abs() < 1e-3);
    }

    #[test]
    fn apart_is_not_stuck() {
        let cod2 = StuckRules::Cod2 { eject: 25.0 };
        let cod4 = StuckRules::Cod4 { eject: 25.0 };
        for rules in [StuckRules::V1_1, StuckRules::V1_5, cod2, cod4] {
            let stuck = |other| {
                let views = [Some(view(0.0, 0.0)), Some(other)];
                stuck_in_client(0, &views, rules, || MID).is_some()
            };
            // The two radii, inclusive.
            assert!(stuck(view(30.0, 0.0)) && !stuck(view(31.0, 0.0)));
            // At rest on a head he stands 0.125 over it, inside the linked boxes alone.
            let above = |z: f32| {
                let mut v = view(0.0, 0.0);
                v.origin.z = z;
                stuck(v)
            };
            let linked = rules != StuckRules::V1_1;
            assert!(above(70.0) && !above(72.5), "{rules:?}");
            assert_eq!((above(70.125), above(71.5)), (linked, linked), "{rules:?}");
        }
    }

    #[test]
    fn a_slot_without_own_view_ends_the_scan() {
        let spec = StuckView {
            own_view: false,
            ..view(500.0, 0.0)
        };
        let views = [Some(spec), Some(view(0.0, 0.0)), Some(view(10.0, 0.0))];
        assert!(stuck_in_client(1, &views, StuckRules::V1_1, || MID).is_none());
        let views = [Some(view(0.0, 0.0)), Some(view(10.0, 0.0)), Some(spec)];
        assert!(
            stuck_in_client(0, &views, StuckRules::V1_1, || MID).is_some(),
            "the hit in slot 1 returns before slot 2"
        );
    }

    #[test]
    fn on_15_a_slot_without_own_view_is_passed_over() {
        let spec = StuckView {
            own_view: false,
            ..view(500.0, 0.0)
        };
        let views = [Some(spec), Some(view(0.0, 0.0)), Some(view(0.0, 0.0))];
        // r = 2^30 is a jitter of 0 on 1.5; r = 2^30 * 3/2 is 0.5.
        let mut r = [1u32 << 30, 3 << 29].into_iter();
        let p = stuck_in_client(1, &views, StuckRules::V1_5, || r.next().unwrap()).unwrap();
        assert_eq!(p.other, 2);
        assert_eq!(p.other_vel, Vec2::new(0.0, 190.0));
        let seated = StuckView {
            seated: true,
            ..view(0.0, 0.0)
        };
        let views = [Some(view(0.0, 0.0)), Some(seated)];
        assert!(stuck_in_client(0, &views, StuckRules::V1_5, || MID).is_none());
    }

    #[test]
    fn a_corpse_marked_player_still_counts() {
        let views = [
            Some(view(0.0, 0.0)),
            Some(StuckView {
                contents: CONTENTS_CORPSE,
                ..view(10.0, 0.0)
            }),
        ];
        assert!(stuck_in_client(0, &views, StuckRules::V1_1, || MID).is_some());
        let mut out = views;
        out[1].as_mut().unwrap().contents = 0;
        assert!(stuck_in_client(0, &out, StuckRules::V1_1, || MID).is_none());
    }

    /// One end frame of a capture's pair: each slot's origin and whether it
    /// moved, and the higher slot's velocity after its push.
    struct CapturedPush {
        lo: [f32; 3],
        hi: [f32; 3],
        lo_moving: bool,
        hi_moving: bool,
        hi_vel: [f32; 2],
        /// The origins are a capture's three-decimal print, so the push
        /// reads to that, not to the bit.
        rounded: bool,
    }

    /// Replays a capture's push frames on glibc's `rand()` from `seed` after `skip` draws: per
    /// frame the lower slot scans and draws, then the higher one, whose push both velocities keep.
    fn replay(rules: StuckRules, seed: u32, skip: usize, lo_slot: usize, frames: &[CapturedPush]) {
        let mut g = vcod_common::rng::GlibcRand::new(seed);
        for _ in 0..skip {
            g.next_u31();
        }
        for (n, f) in frames.iter().enumerate() {
            let at = |o: [f32; 3], moving: bool| StuckView {
                origin: Vec3::from(o),
                vel_xy: if moving { Vec2::X } else { Vec2::ZERO },
                ..view(0.0, 0.0)
            };
            let spec = StuckView {
                own_view: false,
                ..view(500.0, 0.0)
            };
            let mut views = vec![Some(spec); lo_slot];
            views.push(Some(at(f.lo, f.lo_moving)));
            views.push(Some(at(f.hi, f.hi_moving)));
            stuck_in_client(lo_slot, &views, rules, || g.next_u31()).expect("the lower slot");
            let p = stuck_in_client(lo_slot + 1, &views, rules, || g.next_u31())
                .expect("the higher slot");
            let want = Vec2::from(f.hi_vel);
            if f.rounded {
                assert!((p.self_vel - want).length() < 0.05, "push {n}: {p:?}");
            } else {
                assert_eq!(p.self_vel, want, "push {n}");
                let lo_want = if f.lo_moving == f.hi_moving {
                    -want
                } else {
                    Vec2::ZERO
                };
                assert_eq!(p.other_vel, lo_want, "push {n}");
            }
        }
    }

    impl std::fmt::Debug for Push {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{} {:?} {:?}", self.other, self.self_vel, self.other_vel)
        }
    }

    /// `mp_carentan-dm-bump-overlap-*`: target slot 0, walker slot 1 (player-clip doc 13.4).
    #[test]
    fn the_11_overlap_capture_replays_from_its_seed() {
        let still = |hi: [f32; 3], hi_vel: [f32; 2]| CapturedPush {
            lo: [1145.3181, -330.0834, -151.64139],
            hi,
            lo_moving: false,
            hi_moving: true,
            hi_vel,
            rounded: false,
        };
        let frames = [
            CapturedPush {
                lo: [932.0, -376.0, -150.875],
                hi: [932.0, -376.0, -151.875],
                lo_moving: false,
                hi_moving: false,
                hi_vel: [126.06007, 142.15787],
                rounded: false,
            },
            CapturedPush {
                lo: [925.825, -382.9607, -151.8514],
                hi: [937.8682, -369.41397, -151.875],
                lo_moving: true,
                hi_moving: true,
                hi_vel: [128.05652, 140.36215],
                rounded: false,
            },
            CapturedPush {
                lo: [1145.3181, -330.0834, -150.875],
                ..still([1145.3181, -330.0834, -151.875], [79.05528, 172.7723])
            },
            still([1149.8934, -321.8941, -151.875], [99.19997, 162.04741]),
            still([1155.3969, -314.23483, -151.875], [111.7774, 153.64183]),
            still([1161.658, -306.8345, -151.875], [111.84219, 153.59467]),
        ];
        replay(StuckRules::V1_1, 631, 6, 0, &frames);
    }

    /// The `RIDE` pushes of `mp_carentan-dm-pushcand-1.5.txt` and `-uo.txt`, a spectator in slot 0.
    /// Origins are printed to three decimals.
    #[test]
    fn the_15_and_uo_pushcand_captures_replay_from_their_seeds() {
        let push = |lo: [f32; 3], hi: [f32; 3], vel: [f32; 2], rounded: bool| CapturedPush {
            lo,
            hi,
            lo_moving: rounded,
            hi_moving: rounded,
            // The capture logs p1's, the lower slot's: the higher's is
            // its reverse.
            hi_vel: [-vel[0], -vel[1]],
            rounded,
        };
        let stack = [-215.0, 2430.0, -30.0];
        let half = [-200.0, 2430.0, -30.0];
        replay(
            StuckRules::V1_5,
            428,
            8,
            1,
            &[
                push(stack, stack, [-170.53241, -83.77766], false),
                push(
                    [-223.542, 2425.804, -30.99],
                    [-203.551, 2435.624, -31.792],
                    [-166.98854, -90.635666],
                    true,
                ),
                push(stack, half, [-189.8796, -6.762784], false),
            ],
        );
        replay(
            StuckRules::V1_5,
            439,
            8,
            1,
            &[
                push(stack, stack, [179.16396, 63.247704], false),
                push(
                    [-206.047, 2433.155, -30.99],
                    [-229.684, 2424.825, -31.874],
                    [178.51088, 65.068146],
                    true,
                ),
                push(stack, half, [-189.5686, -12.796347], false),
            ],
        );
    }

    /// 1.5b's pushes in `mp_carentan-dm-bump-overlap-spectator-15-*` (a spectator in slot 0, the
    /// target in 1, the walker in 2). Origins are the walker's snapshots and the target's own
    /// `BUMPT` lines.
    fn overlap_spectator_15() -> [CapturedPush; 6] {
        let still = [932.0, -376.0, -151.875];
        let target = [1139.3832, -419.7399, -151.8062];
        let walk = |hi: [f32; 3], hi_vel: [f32; 2]| CapturedPush {
            lo: target,
            hi,
            lo_moving: false,
            hi_moving: true,
            hi_vel,
            rounded: false,
        };
        [
            CapturedPush {
                lo: [932.0, -376.0, -150.875],
                hi: still,
                lo_moving: false,
                hi_moving: false,
                hi_vel: [133.40303, -135.29092],
                rounded: false,
            },
            CapturedPush {
                lo: [925.3428, -369.24475, -151.86539],
                hi: [934.205, -378.23804, -151.875],
                lo_moving: true,
                hi_moving: true,
                hi_vel: [118.81112, -148.26973],
                rounded: false,
            },
            CapturedPush {
                lo: [1139.3832, -419.7399, -150.875],
                ..walk([1139.3832, -419.7399, -151.875], [-182.67647, -52.242794])
            },
            walk([1131.446, -422.27084, -151.875], [-185.24553, -42.238518]),
            walk([1123.5167, -424.26804, -151.875], [-178.96811, -63.799778]),
            walk([1116.0023, -427.2191, -151.875], [-180.4835, -59.377632]),
        ]
    }

    #[test]
    fn the_15_overlap_spectator_capture_replays_from_its_seed() {
        replay(StuckRules::V1_5, 1252, 8, 1, &overlap_spectator_15());
    }

    /// 1.1d's `-1 - r/2^30`, 1.5b's `2r/2^31 - 1`.
    #[test]
    fn the_jitter_spans_each_modules_band() {
        let j = |rules, r: u32| jitter(rules, &mut || r);
        assert_eq!(j(StuckRules::V1_1, 0), -1.0);
        assert_eq!(j(StuckRules::V1_1, 1 << 30), -2.0);
        assert_eq!(j(StuckRules::V1_1, i32::MAX as u32), -3.0 + 2f64.powi(-30));
        assert_eq!(j(StuckRules::V1_5, 0), -1.0);
        assert_eq!(j(StuckRules::V1_5, 1 << 30), 0.0);
        assert_eq!(j(StuckRules::V1_5, i32::MAX as u32), 1.0 - 2f64.powi(-30));
    }

    /// CoD2's 0x80f6e9e, CoD4's 0x80a559e.
    #[test]
    fn cod2_and_cod4_push_overlapping_players_apart_at_the_eject_speed() {
        for rules in [
            StuckRules::Cod2 { eject: 25.0 },
            StuckRules::Cod4 { eject: 25.0 },
        ] {
            let push = |vx: f32| {
                let views = [Some(view(0.0, 0.0)), Some(view(20.0, vx))];
                let p = stuck_in_client(0, &views, rules, || 1 << 30).unwrap();
                (p.self_vel, p.other_vel)
            };
            let x = |v: f32| Vec2::new(v, 0.0);
            assert_eq!(push(0.0), (x(-190.0), x(190.0)));
            assert_eq!(push(50.0), (Vec2::ZERO, x(25.0)));
        }
    }
}
