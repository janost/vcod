//! How loud each side plays a voice (docs/research/cod11-sound-system.md 3,
//! cod2-sound.md 3.1, cod4-sound.md 4.2).

use std::f32::consts::PI;

use glam::Vec3;
use vcod_common::fguard;

use crate::audio::voices::VoiceUpdate;

pub struct Listener {
    pub pos: Vec3,
    /// The three are the ridden body's frame for its tag voices.
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl Default for Listener {
    /// Matches `camera::basis(0.0, 0.0)`, +X forward, -Y right, +Z up.
    fn default() -> Self {
        Listener {
            pos: Vec3::ZERO,
            forward: Vec3::X,
            right: -Vec3::Y,
            up: Vec3::Z,
        }
    }
}

/// 1 inside `dist_min`, linear in amplitude to 0 at `dist_max` (CoDMP.exe
/// 0x44cb90; research doc, section 3).
pub fn falloff(dist: f32, dist_min: f32, dist_max: f32) -> f32 {
    // A NaN wire position; keep it out of the gain.
    if !dist.is_finite() {
        return 0.0;
    }
    if dist_max <= 0.0 || dist <= dist_min {
        return 1.0;
    }
    if dist >= dist_max {
        return 0.0;
    }
    1.0 - (dist - dist_min) / (dist_max - dist_min)
}

/// The cosines of a voice's direction to the listener's right and forward axes; 0 on the
/// listener.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Toward {
    pub right: f32,
    pub ahead: f32,
}

pub fn toward(listener: &Listener, emitter: Vec3) -> Toward {
    let d = emitter - listener.pos;
    let len = d.length();
    // On the listener, or non-finite: a NaN pan poisons kira's mix.
    let u = if len.is_finite() && len > 1e-3 {
        d / len
    } else {
        Vec3::ZERO
    };
    Toward {
        right: fguard::clamp(u.dot(listener.right), -1.0, 1.0),
        ahead: u.dot(listener.forward),
    }
}

/// Each game's calls into its own Miles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miles {
    /// 1.1, 1.5 and United Offensive.
    Cod1,
    Cod2,
    Cod4,
}

impl Miles {
    /// The gains on the left and the right, 0..=1 (Miles 6 0x2112bdde, Miles 7 0x2112d07d).
    pub fn sides(self, v: &VoiceUpdate) -> (f32, f32) {
        if !v.gain.is_finite() || v.gain <= 0.0 {
            return (0.0, 0.0);
        }
        let right = v.toward.map_or(0.0, |t| t.right);
        // 0 on the left axis, 1 on the right one.
        let arc = 1.0 - right.acos() / PI;
        let line = (1.0 + right) / 2.0;
        let whole = if v.stereo { 1.0 } else { 0.5 };
        // `AIL_set_sample_volume_pan`'s (0x2114bd50); CoD2's exe undoes it (0x5c41b0).
        let power = match self {
            Miles::Cod1 => 5.0 / 3.0,
            Miles::Cod2 | Miles::Cod4 => 1.0,
        };
        let (l, r) = match (self, v.toward) {
            (Miles::Cod4, None) => (whole, whole),
            (Miles::Cod4, Some(_)) => {
                let side = |q: f32| whole * (PI / 3f32.sqrt() * q.powf(1.5)).min(1.0);
                (side(1.0 - arc), side(arc))
            }
            (_, Some(t)) if !v.streamed => {
                let behind = if t.ahead < 0.0 { 0.75 } else { 1.0 };
                (behind * (1.0 - arc), behind * arc)
            }
            (Miles::Cod1, _) => ((1.0 - line).powf(0.3), line.powf(0.3)),
            (Miles::Cod2, None) => (whole, whole),
            (Miles::Cod2, Some(_)) => (1.0 - line, line),
        };
        let gain = v.gain.powf(power);
        ((gain * l).min(1.0), (gain * r).min(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::handle;
    use kira::Frame;

    #[test]
    fn falloff_worked_examples() {
        // Defaults, 120 / 600 (research doc, section 3 table).
        assert_eq!(falloff(0.0, 120.0, 600.0), 1.0);
        assert_eq!(falloff(120.0, 120.0, 600.0), 1.0);
        assert!((falloff(360.0, 120.0, 600.0) - 0.5).abs() < 1e-5);
        assert_eq!(falloff(600.0, 120.0, 600.0), 0.0);
        assert_eq!(falloff(5000.0, 120.0, 600.0), 0.0);

        // step_run_dirt, 50 / 1000.
        assert!((falloff(525.0, 50.0, 1000.0) - 0.5).abs() < 1e-5);

        // bullet_small_dirt, 150 / 700.
        assert!((falloff(425.0, 150.0, 700.0) - 0.5).abs() < 1e-5);

        // land_dirt, 80 / 120.
        assert!((falloff(100.0, 80.0, 120.0) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn falloff_without_cutoff_is_full_everywhere() {
        assert_eq!(falloff(99999.0, 120.0, 0.0), 1.0);
    }

    #[test]
    fn falloff_degenerate_range() {
        assert_eq!(falloff(50.0, 100.0, 100.0), 1.0);
        assert_eq!(falloff(150.0, 100.0, 100.0), 0.0);
    }

    #[test]
    fn non_finite_positions_are_silenced_and_centered() {
        assert_eq!(falloff(f32::NAN, 120.0, 600.0), 0.0);
        assert_eq!(falloff(f32::INFINITY, 120.0, 600.0), 0.0);
        assert_eq!(falloff(f32::NAN, 120.0, 0.0), 0.0); // before the no-cutoff branch
        let l = Listener::default();
        let on = toward(&l, l.pos);
        assert_eq!(toward(&l, Vec3::NAN), on);
        assert_eq!(toward(&l, Vec3::new(f32::INFINITY, 0.0, 0.0)), on);
        assert_eq!(toward(&l, l.right * 9.0).right, 1.0);
    }

    /// Each side in dB, as the games' own recordings and instructions have it (research docs).
    #[test]
    fn each_game_plays_a_voice_at_its_miles_gains() {
        const S: f32 = -60.0;
        // The degrees from ahead to the right, `None` a 2D voice.
        let check = |m: Miles, gain, at: Option<f32>, streamed, stereo, want: [f32; 2]| {
            let toward = at.map(|deg| Toward {
                right: deg.to_radians().sin(),
                ahead: deg.to_radians().cos(),
            });
            let v = VoiceUpdate {
                id: 0,
                gain,
                toward,
                streamed,
                stereo,
            };
            let (volume, pan) = handle::kira_place(m.sides(&v));
            let heard = Frame::from_mono(volume.as_amplitude()).panned(pan);
            let db = [heard.left, heard.right].map(|g| (20.0 * g.log10()).max(S));
            let near = (0..2).all(|i| (db[i] - want[i]).abs() < 0.05);
            assert!(near, "{m:?} {v:?}: {db:?}, not {want:?}");
        };
        use Miles::{Cod1, Cod2, Cod4};
        for stereo in [false, true] {
            check(Cod1, 1.0, None, false, stereo, [-1.81, -1.81]);
            check(Cod1, 0.5, None, true, stereo, [-11.84, -11.84]);
        }
        check(Cod1, 1.0, Some(0.0), false, false, [-6.02, -6.02]);
        check(Cod1, 0.5, Some(0.0), false, false, [-16.05, -16.05]);
        check(Cod1, 1.0, Some(45.0), false, false, [-12.04, -2.50]);
        check(Cod1, 1.0, Some(89.9), false, false, [S, 0.0]);
        check(Cod1, 1.0, Some(180.0), false, false, [-8.52, -8.52]);
        check(Cod1, 1.0, Some(90.0), true, false, [S, 0.0]);
        check(Cod1, 1.0, Some(180.0), true, false, [-1.81, -1.81]);
        check(Cod2, 0.5, None, false, false, [-12.04, -12.04]);
        check(Cod2, 0.5, None, true, true, [-6.02, -6.02]);
        check(Cod2, 0.5, Some(0.0), false, false, [-12.04, -12.04]);
        check(Cod2, 1.0, Some(135.0), false, false, [-14.54, -5.0]);
        check(Cod2, 1.0, Some(30.0), true, false, [-12.04, -2.50]);
        check(Cod4, 0.5, None, false, false, [-12.04, -12.04]);
        check(Cod4, 0.5, None, true, true, [-6.02, -6.02]);
        check(Cod4, 1.0, Some(0.0), false, false, [-9.88, -9.88]);
        check(Cod4, 1.0, Some(45.0), false, false, [-18.91, -6.02]);
        check(Cod4, 1.0, Some(180.0), false, true, [-3.86, -3.86]);
        for m in [Cod1, Cod2, Cod4] {
            check(m, 1000.0, None, false, false, [0.0, 0.0]);
            for silent in [f32::INFINITY, f32::NAN, f32::NEG_INFINITY, -1.0, 0.0] {
                check(m, silent, None, false, false, [S, S]);
            }
        }
    }
}
