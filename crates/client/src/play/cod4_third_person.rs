//! CoD4 1.7's third-person view: `cg.renderingThirdPerson` and
//! `CG_OffsetThirdPersonView` (iw3mp.exe 0x451d70, 0x44fb20;
//! cod4-client-view.md 16).

use glam::Vec3;
use vcod_common::fguard;

/// `cg_thirdPerson`, `cg_thirdPersonRange` and `cg_thirdPersonAngle`
/// (iw3mp.exe 0x43ccb1..0x43cdbf), as the console holds them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dvars {
    pub on: bool,
    pub range: f32,
    pub angle: f32,
}

impl Default for Dvars {
    fn default() -> Self {
        Dvars {
            on: false,
            range: super::third_person::RANGE,
            angle: 0.0,
        }
    }
}

impl Dvars {
    /// Each value held to its registered domain (the range 0..1024, the angle -180..360).
    pub fn read(cvar: impl Fn(&str) -> f32) -> Dvars {
        Dvars {
            on: cvar("cg_thirdPerson") != 0.0,
            range: fguard::clamp(cvar("cg_thirdPersonRange"), 0.0, 1024.0),
            angle: fguard::clamp(cvar("cg_thirdPersonAngle"), -180.0, 360.0),
        }
    }
}

/// A frame drawn in third person.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThirdPerson {
    /// The camera `CG_OffsetThirdPersonView` placed.
    pub origin: Vec3,
    /// Its pitch, yaw and roll, degrees.
    pub angles: Vec3,
    /// A dead playerstate's `stats[1]` (`pm_type` 7 and up).
    pub dead_yaw: Option<f32>,
    /// The `viewHeightCurrent` the camera rose by over the view origin.
    pub view_height: f32,
}

/// `cg.renderingThirdPerson` (0x451d70, cod4-client-view.md 16.2): `cg_thirdPerson`, or a dead
/// playerstate (`pm_type` 7 and up, 0x451d80..0x451d8a). The arms for a vehicle seat and a killcam
/// on an entity reach nothing 1.7's stock MP sends.
pub fn rendering(dvars: Dvars, pm_type: u32) -> bool {
    dvars.on || pm_type >= 7
}

/// The mask [`super::third_person::camera`]'s traces meet (0x44fa1c).
pub const MASK: u32 = 0x811;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dvars_read_within_their_domains() {
        let d = Dvars::read(|n| match n {
            "cg_thirdPerson" => 1.0,
            "cg_thirdPersonRange" => 5000.0,
            "cg_thirdPersonAngle" => -400.0,
            _ => 0.0,
        });
        assert_eq!(
            d,
            Dvars {
                on: true,
                range: 1024.0,
                angle: -180.0
            }
        );
        let mut shell = crate::console::shell::Shell::new();
        shell.register_cod4_options();
        assert_eq!(Dvars::read(|n| shell.cvar_f32(n)), Dvars::default());
        shell.force("cg_thirdPersonRange", "nan");
        assert_eq!(Dvars::read(|n| shell.cvar_f32(n)).range, 0.0);
        assert!(rendering(Dvars::default(), 7));
        assert!(!rendering(Dvars::default(), 6));
    }
}
