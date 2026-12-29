//! What CoD2's grenade indicators (`CoD2MP_s.exe` 0x4ca030, docs/research/cod2-hud.md 20) and
//! CoD4's (`CG_DrawGrenadeIndicators`, `iw3mp.exe` 0x42ce90, docs/research/cod4-hud.md 21) have in
//! common: the reach, the pulse and the geometry, by the defaults both games register.

use glam::Vec3;
use vcod_common::fguard;

use super::cod2elem::ScreenPlacement;
use super::{HudQuad, angle_normalize_360};

const REACH: f32 = 250.0;
const HEIGHT_REACH: f32 = 104.0;
/// Grid units from the centre to the pointer's pivot and the icon's middle.
pub const RING_RADIUS: f32 = 50.0;
const ICON_SIDE: f32 = 25.0;
const POINTER_SIZE: [f32; 2] = [25.0, 12.0];
const POINTER_PIVOT: [f32; 2] = [12.0, 27.0];
const PULSE_HZ: f32 = 1.7;
const PULSE_RANGE: [f32; 2] = [0.3, 1.85];
pub const ICON: &str = "hud_grenadeicon";
pub const POINTER: &str = "hud_grenadepointer";

/// Whether a grenade `offset` from the feet shows: within 250, or `radius` when larger, at most 104
/// under the feet, and above them under 104 plus the eye's height or the `ceiling`, whichever is
/// lower.
pub fn in_range(offset: Vec3, radius: i32, view_height: f32, ceiling: f32) -> bool {
    let reach = REACH.max(radius as f32);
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
        let (w, h) = (sx * ICON_SIDE, sy * ICON_SIDE);
        let rect = [at[0] - 0.5 * w, at[1] - 0.5 * h, w, h];
        out.push(HudQuad::rect_uv(rect, [0.0, 0.0, 1.0, 1.0], rgba, texture));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cod4_hud::tests::{close, middle};

    /// 250 out, or the blast radius when larger.
    #[test]
    fn the_range_and_height_checks() {
        let v = 60.0;
        let far = f32::MAX;
        assert!(in_range(Vec3::new(249.0, 0.0, 0.0), 0, v, far));
        assert!(!in_range(Vec3::new(251.0, 0.0, 0.0), 0, v, far));
        assert!(in_range(Vec3::new(255.0, 0.0, 0.0), 256, v, far));
        assert!(in_range(Vec3::new(0.0, 0.0, 164.0), 0, v, far));
        assert!(!in_range(Vec3::new(0.0, 0.0, 165.0), 0, v, far));
        assert!(!in_range(Vec3::new(0.0, 0.0, 50.0), 0, v, 40.0));
        assert!(in_range(Vec3::new(0.0, 0.0, -104.0), 0, v, far));
        assert!(!in_range(Vec3::new(0.0, 0.0, -105.0), 0, v, far));
    }

    /// cod4-hud.md 21, "Geometry".
    #[test]
    fn an_indicator_stands_toward_its_frag() {
        let sp = ScreenPlacement::scr_place(1280.0, 720.0, 1.0);
        let ring = sp.virtual_to_real.map(|s| s * RING_RADIUS);
        // The pointer's middle is 21 up and half a unit right of its pivot.
        for (frag, view_yaw, icon, pointer) in [
            (Vec3::X, 0.0, [0.0, -50.0], [0.5, -71.0]),
            (Vec3::Y, 0.0, [-50.0, 0.0], [-71.0, -0.5]),
            (Vec3::Y, 90.0, [0.0, -50.0], [0.5, -71.0]),
        ] {
            let mut q = Vec::new();
            let images = ["pointer", "icon"].map(|m| Some(m.to_string()));
            draw_indicator(&sp, ring, frag, view_yaw, [1.0; 4], images, &mut q);
            close(middle(&q[0], &sp), pointer);
            close(middle(&q[1], &sp), icon);
        }
        // Three quarters into the pulse's 588 ms.
        close([pulse_alpha(0), pulse_alpha(441)], [1.0, 0.3]);
    }
}
