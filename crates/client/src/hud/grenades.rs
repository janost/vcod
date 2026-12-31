//! What CoD2's grenade indicators (`CoD2MP_s.exe` 0x4ca030, docs/research/cod2-hud.md 20) and
//! CoD4's (`CG_DrawGrenadeIndicators`, `iw3mp.exe` 0x42ce90, docs/research/cod4-hud.md 21) have in
//! common: the reach, the pulse and the geometry, by the dvars both games register.

use glam::Vec3;
use vcod_common::fguard;

use super::cod2elem::ScreenPlacement;
use super::{HudQuad, angle_normalize_360};
use crate::console::shell::Shell;

const HEIGHT_REACH: f32 = 104.0;
const POINTER_SIZE: [f32; 2] = [25.0, 12.0];
const POINTER_PIVOT: [f32; 2] = [12.0, 27.0];
const PULSE_HZ: f32 = 1.7;
const PULSE_RANGE: [f32; 2] = [0.3, 1.85];
pub const ICON: &str = "hud_grenadeicon";
pub const POINTER: &str = "hud_grenadepointer";

/// The `cg_hudGrenadeIcon*` dvars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    /// `MaxRange`, CoD4's `MaxRangeFrag`.
    range: f32,
    /// `Offset`: grid units from the centre to the pointer's pivot and the icon's middle.
    pub offset: f32,
    /// `Width` and `Height`.
    size: [f32; 2],
}

impl Default for Marker {
    fn default() -> Self {
        Marker {
            range: 250.0,
            offset: 50.0,
            size: [25.0; 2],
        }
    }
}

impl Marker {
    /// `range` is the game's name of the first.
    pub fn read(shell: &Shell, range: &str) -> Marker {
        Marker {
            range: shell.cvar_f32(range),
            offset: shell.cvar_f32("cg_hudGrenadeIconOffset"),
            size: ["cg_hudGrenadeIconWidth", "cg_hudGrenadeIconHeight"].map(|n| shell.cvar_f32(n)),
        }
    }

    /// CoD4's range is a frag's blast `radius` at least, but for 0, which shows none (0x42cc44).
    pub fn reach(&self, radius: i32) -> f32 {
        match self.range {
            0.0 => 0.0,
            range => range.max(radius as f32),
        }
    }
}

/// Whether a grenade `offset` from the feet shows: within `reach`, at most 104 under the feet, and
/// above them under 104 plus the eye's height or the `ceiling`, whichever is lower.
pub fn in_range(offset: Vec3, reach: f32, view_height: f32, ceiling: f32) -> bool {
    if offset.length_squared() > reach * reach {
        return false;
    }
    let rise = offset.z;
    if rise < 0.0 {
        -rise <= HEIGHT_REACH
    } else {
        rise <= ceiling.min(HEIGHT_REACH + view_height)
    }
}

/// A 1.7 Hz sine between the pulse's two ends, clamped to 0..1.
pub fn pulse_alpha(now: i32) -> f32 {
    let [lo, hi] = PULSE_RANGE;
    let half = (hi - lo) * 0.5;
    let wave = super::wave(now, 0.006_283_185 * PULSE_HZ);
    fguard::clamp(wave * half + lo + half, 0.0, 1.0)
}

/// The pointer (`iw3mp.exe` 0x42c8f0, `CoD2MP_s.exe` 0x4c9c60), then the icon (0x42ca90,
/// 0x4c9dd0), both `ring` pixels from the centre on the grenade's bearing, straight up for one
/// ahead; only the pointer turns.
pub fn draw_indicator(
    sp: &ScreenPlacement,
    marker: &Marker,
    ring: [f32; 2],
    toward: Vec3,
    view_yaw: f32,
    rgba: [f32; 4],
    [pointer, icon]: [Option<String>; 2],
    out: &mut Vec<HudQuad>,
) {
    let mid_x = sp.axis(0, 0.0, 0.0, 2).0;
    let mid_y = sp.axis(1, 0.0, 0.0, 2).0;
    let [sx, sy] = sp.virtual_to_real;
    let bearing = angle_normalize_360(toward.y.atan2(toward.x).to_degrees() - view_yaw);
    let (right, up) = bearing.to_radians().sin_cos();
    let at = [mid_x - ring[0] * right, mid_y - ring[1] * up];
    if let Some(texture) = pointer {
        let (sin, cos) = (-bearing).to_radians().sin_cos();
        let [w, h] = POINTER_SIZE;
        let [px, py] = POINTER_PIVOT;
        let corner = |gx: f32, gy: f32| {
            let (x, y) = (sx * (gx - px), sy * (gy - py));
            [at[0] + x * cos - y * sin, at[1] + x * sin + y * cos]
        };
        out.push(HudQuad {
            verts: [
                corner(0.0, 0.0),
                corner(w, 0.0),
                corner(w, h),
                corner(0.0, h),
            ],
            uvs: HudQuad::UNIT_UVS,
            rgba,
            texture: texture.into(),
        });
    }
    if let Some(texture) = icon {
        let (w, h) = (sx * marker.size[0], sy * marker.size[1]);
        let rect = [at[0] - 0.5 * w, at[1] - 0.5 * h, w, h];
        out.push(HudQuad::rect_uv(rect, [0.0, 0.0, 1.0, 1.0], rgba, texture));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cod4_hud::tests::{close, middle};

    /// 250 out, or the blast radius when larger; a script's range of 0 shows none.
    #[test]
    fn the_range_and_height_checks() {
        let v = 60.0;
        let far = f32::MAX;
        let in_range = |at, radius, v, ceiling| {
            super::in_range(at, Marker::default().reach(radius), v, ceiling)
        };
        assert!(in_range(Vec3::new(249.0, 0.0, 0.0), 0, v, far));
        assert!(!in_range(Vec3::new(251.0, 0.0, 0.0), 0, v, far));
        assert!(in_range(Vec3::new(255.0, 0.0, 0.0), 256, v, far));
        assert!(in_range(Vec3::new(0.0, 0.0, 164.0), 0, v, far));
        assert!(!in_range(Vec3::new(0.0, 0.0, 165.0), 0, v, far));
        assert!(!in_range(Vec3::new(0.0, 0.0, 50.0), 0, v, 40.0));
        assert!(in_range(Vec3::new(0.0, 0.0, -104.0), 0, v, far));
        assert!(!in_range(Vec3::new(0.0, 0.0, -105.0), 0, v, far));
        let mut cod2 = Shell::of(vcod_common::game::Game::Cod2);
        cod2.use_cod2_cvars();
        for (mut shell, name) in [
            (cod2, "cg_hudGrenadeIconMaxRange"),
            (Shell::cod4(), "cg_hudGrenadeIconMaxRangeFrag"),
        ] {
            assert_eq!(Marker::read(&shell, name), Marker::default(), "{name}");
            for (range, reach) in [("0", 0.0), ("100", 256.0), ("600", 600.0)] {
                shell.server_set(name, range);
                assert_eq!(
                    Marker::read(&shell, name).reach(256),
                    reach,
                    "{name} {range}"
                );
            }
        }
    }

    /// cod4-hud.md 21, "Geometry".
    #[test]
    fn an_indicator_stands_toward_its_frag() {
        let sp = ScreenPlacement::scr_place(1280.0, 720.0, 1.0);
        let mut shell = Shell::cod4();
        shell.server_set("cg_hudGrenadeIconHeight", "60");
        shell.server_set("cg_hudGrenadeIconWidth", "20");
        let marker = Marker::read(&shell, "cg_hudGrenadeIconMaxRangeFrag");
        let ring = sp.virtual_to_real.map(|s| s * marker.offset);
        // The pointer's middle is 21 up and half a unit right of its pivot.
        for (frag, view_yaw, icon, pointer) in [
            (Vec3::X, 0.0, [0.0, -50.0], [0.5, -71.0]),
            (Vec3::Y, 0.0, [-50.0, 0.0], [-71.0, -0.5]),
            (Vec3::Y, 90.0, [0.0, -50.0], [0.5, -71.0]),
        ] {
            let mut q = Vec::new();
            let images = ["pointer", "icon"].map(|m| Some(m.to_string()));
            draw_indicator(&sp, &marker, ring, frag, view_yaw, [1.0; 4], images, &mut q);
            close(middle(&q[0], &sp), pointer);
            close(middle(&q[1], &sp), icon);
            let [[x0, y0], _, [x1, y1], _] = q[1].verts;
            let [sx, sy] = sp.virtual_to_real;
            close([(x1 - x0) / sx, (y1 - y0) / sy], [20.0, 60.0]);
        }
        // Three quarters into the pulse's 588 ms.
        close([pulse_alpha(0), pulse_alpha(441)], [1.0, 0.3]);
    }
}
