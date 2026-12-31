//! CoD4 1.7's laser on the view weapon under `cg_laserForceOn` (`iw3mp.exe` 0x43a590,
//! cod4-effects.md 23): where its beam and the light round it run.
//! `renderer::cod4_laser` draws them.

use crate::cod4_fx::{ShotWorld, first_contact};
use crate::play::cod4_predict::{Solid, SolidKind};
use glam::{Quat, Vec3};

/// `cg_laserRangePlayer`.
const RANGE: f32 = 1500.0;
/// `cg_laserEndOffset`: how far short of the hit the beam ends.
const END_OFFSET: f32 = 0.5;
/// `cg_laserRadius`.
const RADIUS: f32 = 0.8;
/// `cg_laserFlarePct`: percent the beam widens a unit between the eye and its end.
const FLARE_PCT: f32 = 0.2;
/// `cg_laserLightRadius`.
const LIGHT_RADIUS: f32 = 3.0;
/// `cg_laserLightBeginOffset`, from the gun.
const LIGHT_BEGIN: f32 = 13.0;
/// `cg_laserLightEndOffset`: below 0 the light runs past the hit.
const LIGHT_END: f32 = -3.0;
/// `cg_laserLightBodyTweak`: how much farther it runs on a player, whose box is wider than he is.
const LIGHT_BODY: f32 = 15.0;
/// A shorter light is [`LIGHT_LEAST`] long about its middle (0x43a82c).
const LIGHT_LEAST: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Laser {
    pub begin: Vec3,
    pub end: Vec3,
    /// Half the beam's width at `begin` and at `end`.
    pub radius: (f32, f32),
    /// The beam's alpha at `end`; it is 1 at `begin`.
    pub fade: f32,
    /// `None` under `cg_laserLight 0`.
    pub light: Option<Light>,
}

/// It lights what lies within `radius` of the line `begin` to `end`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub begin: Vec3,
    pub end: Vec3,
    pub radius: f32,
}

impl Laser {
    /// Out of the gun's `tag` along its first axis, past the client `own`.
    pub fn new(tag: (Vec3, Quat), eye: Vec3, world: ShotWorld, own: u32, light: bool) -> Laser {
        let (begin, dir) = (tag.0, tag.1 * Vec3::X);
        // `CG_Trace` (0x43a64d), not the rounds' locational one, passes a script model with no
        // `solid`
        let met = |s: &&Solid| !matches!(s.kind, SolidKind::Model { .. });
        let solids: Vec<Solid> = world.solids.iter().filter(met).cloned().collect();
        let world = ShotWorld {
            solids: &solids,
            ..world
        };
        let (at, _, body) = first_contact(world, begin, begin + dir * RANGE, Some(own));
        Laser::to(begin, dir, eye, (at.distance(begin), body), light)
    }

    /// The hit is `dist` along `dir`, on a player when `body`.
    fn to(begin: Vec3, dir: Vec3, eye: Vec3, (dist, body): (f32, bool), light: bool) -> Laser {
        let end = begin + dir * (dist - END_OFFSET);
        let flare = eye.distance(end) * FLARE_PCT * 0.01 + 1.0;
        Laser {
            begin,
            end,
            radius: (RADIUS, RADIUS * flare),
            fade: ((1.0 - dist / RANGE) * 255.0).trunc() / 255.0,
            light: light.then(|| {
                let far = dist - LIGHT_END + if body { LIGHT_BODY } else { 0.0 };
                let (from, to) = match far - LIGHT_BEGIN {
                    d if d < LIGHT_LEAST => {
                        let mid = (LIGHT_BEGIN + far) * 0.5;
                        (mid - LIGHT_LEAST * 0.5, mid + LIGHT_LEAST * 0.5)
                    }
                    _ => (LIGHT_BEGIN, far),
                };
                Light {
                    begin: begin + dir * from,
                    end: begin + dir * to,
                    radius: LIGHT_RADIUS * flare,
                }
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_beam_fades_and_widens_and_its_light_runs_past_the_hit() {
        let gun = Vec3::new(20.0, 0.0, 0.0);
        let to = |dist, body, light| Laser::to(gun, Vec3::X, Vec3::ZERO, (dist, body), light);
        let l = to(750.0, false, true);
        assert_eq!((l.begin, l.end.x), (gun, 769.5));
        assert_eq!(l.fade, 127.0 / 255.0, "half its range");
        assert_eq!(l.radius.0, 0.8);
        // 769.5 units of 0.2 percent each
        assert!((l.radius.1 - 0.8 * 2.539).abs() < 1e-4, "{:?}", l.radius);
        let span = |l: Laser| l.light.map(|s| (s.begin.x, s.end.x));
        assert_eq!(span(l), Some((33.0, 773.0)));
        assert!((l.light.unwrap().radius - 3.0 * 2.539).abs() < 1e-3);
        assert_eq!(span(to(750.0, true, true)), Some((33.0, 788.0)), "a player");
        assert_eq!(
            span(to(5.0, false, true)),
            Some((28.5, 32.5)),
            "a near wall"
        );
        assert_eq!(span(to(750.0, false, false)), None, "cg_laserLight 0");
        assert_eq!(to(1500.0, false, true).fade, 0.0, "a miss");
    }
}
