//! A waypoint hudelem with an offscreen material in the 2D hudelem pass (`iw3mp.exe`
//! 0x439a40..0x439c50, docs/research/cod4-hud.md 16.3).

use crate::hud::HudQuad;
use glam::{Vec2, Vec3};

/// The `waypoint*` dvars at 1.7's defaults (cod4-hud.md 16.3), in 480-line units.
pub(crate) mod dvar {
    pub const ICON_SIZE: [f32; 2] = [36.0, 36.0];
    pub const POINTER_SIZE: [f32; 2] = [25.0, 12.0];
    /// `default_mp_gamesettings.cfg`'s; 30 without it.
    pub const POINTER_DISTANCE: f32 = 20.0;
    pub const DISTANCE_THRESHOLD_ALPHA: f32 = 30.0;
    /// Left, right, top, bottom.
    pub const PAD: [f32; 4] = [103.0, 0.0, 0.0, 30.0];
    pub const CORNER_RADIUS: f32 = 105.0;
    pub const SCALE_LENGTH: f32 = 500.0;
    pub const SCALE_SMALLEST: f32 = 1.0;
    pub const DIST_SCALE_RANGE: [f32; 2] = [1000.0, 3000.0];
    pub const DIST_SCALE_SMALLEST: f32 = 0.8;
    pub const TWEAK_Y: f32 = -17.0;
    /// Above a player's origin: prone, crouched, standing.
    pub const PLAYER_OFFSET: [f32; 3] = [30.0, 56.0, 74.0];
}

/// The pointer's material (`cgMedia.offscreenObjectivePointer`, the name
/// at `iw3mp.exe` 0x6cbe5c).
pub(crate) const POINTER: &str = "hud_offscreenobjectivepointer";

/// The drawn view (`cg.refdef`): the eye, its axes and the window.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Eye {
    pub origin: Vec3,
    pub forward: Vec3,
    pub left: Vec3,
    pub up: Vec3,
    /// `tanHalfFovX`, `tanHalfFovY`.
    pub tan: [f32; 2],
    /// Real pixels.
    pub size: [f32; 2],
}

impl Eye {
    /// `iw3mp.exe` 0x439320. A point behind the eye gives its sideways direction, grown past the
    /// window so the edge clamp catches it.
    fn screen(&self, at: Vec3) -> Vec2 {
        let d = at - self.origin;
        let depth = d.dot(self.forward);
        let across = Vec2::new(d.dot(self.left), d.dot(self.up));
        let size = Vec2::from(self.size);
        if depth >= 0.0 {
            let ndc = across / Vec2::from(self.tan) / depth;
            return size * 0.5 * (Vec2::ONE - ndc);
        }
        past_the_window(-across, size)
    }

    /// `None` behind the eye (`iw3mp.exe` 0x42d6d0, the overhead names' projection).
    pub(crate) fn project(&self, at: Vec3) -> Option<Vec2> {
        ((at - self.origin).dot(self.forward) >= 0.0).then(|| self.screen(at))
    }
}

/// Pushes a behind-the-eye direction `v` off a `size` window: an axis under 0.001 (the float at
/// 0x70b278) reads 0.001, both under it point straight down two windows.
fn past_the_window(v: Vec2, size: Vec2) -> Vec2 {
    const TINY: f32 = 0.001;
    let tiny = v.abs().cmplt(Vec2::splat(TINY));
    if tiny.all() {
        return Vec2::new(v.x, size.y * 2.0);
    }
    let mut v = Vec2::select(tiny, Vec2::splat(TINY), v);
    for k in 0..2 {
        while v[k].abs() < size[k] {
            v *= size[k];
        }
    }
    v
}

/// Holds a pixel inside `size` less `pad` (left, right, top, bottom), the corners rounded
/// (0x439510, 0x43966e, 0x439681): it slides toward the window's centre, x's side first. Returns
/// the held point and, when it moved, the unit way out and how far.
fn onto_edge(p: Vec2, size: [f32; 2], pad: [f32; 4], radius: f32) -> (Vec2, Option<(Vec2, f32)>) {
    let half = Vec2::from(size) * 0.5;
    let lo = Vec2::new(pad[0], pad[2]) - half;
    let hi = half - Vec2::new(pad[1], pad[3]);
    let mut c = p - half;
    let mut moved = false;
    for k in 0..2 {
        let side = if c[k] < lo[k] {
            lo[k]
        } else if c[k] > hi[k] {
            hi[k]
        } else {
            continue;
        };
        c *= side / c[k];
        moved = true;
    }
    let low_side = c.cmplt(Vec2::ZERO);
    let arc_centre = Vec2::select(low_side, lo + radius, hi - radius);
    let out = (c - arc_centre).normalize_or_zero();
    let past_arc = Vec2::select(low_side, -out, out).cmpgt(Vec2::ZERO).all();
    if past_arc && arc_centre.distance(c) > radius {
        c = arc_centre + out * radius;
        moved = true;
    }
    let held = c + half;
    (
        held,
        moved.then(|| ((p - held).normalize_or_zero(), held.distance(p))),
    )
}

/// From 1 at `start` down to `smallest` at `start + length`.
struct Shrink {
    start: f32,
    length: f32,
    smallest: f32,
}

impl Shrink {
    fn at(&self, d: f32) -> f32 {
        if d <= self.start {
            1.0
        } else if d >= self.start + self.length {
            self.smallest
        } else {
            let f = (d - self.start) / self.length;
            f * self.smallest + (1.0 - f)
        }
    }
}

/// The icon by its distance from the eye: whole inside 1000 units, 0.8
/// past 3000 (`waypointDistScale*`).
const DISTANCE_SHRINK: Shrink = Shrink {
    start: dvar::DIST_SCALE_RANGE[0],
    length: dvar::DIST_SCALE_RANGE[1] - dvar::DIST_SCALE_RANGE[0],
    smallest: dvar::DIST_SCALE_SMALLEST,
};

/// Pointer first.
pub(crate) fn quads(
    eye: &Eye,
    at: Vec3,
    rgba: [f32; 4],
    icon: &str,
    pointer: Option<&str>,
    out: &mut Vec<HudQuad>,
) {
    use dvar::*;
    // Every dvar is in 480-line units.
    let unit = eye.size[1] / 480.0;
    let pointer_size = Vec2::from(POINTER_SIZE) * unit;
    let pointer_gap = POINTER_DISTANCE * unit;
    let keep_clear = pointer_size.y * 0.5 + pointer_gap;
    let pad = PAD.map(|p| p * unit + keep_clear);
    let projected = eye.screen(at) + Vec2::new(0.0, TWEAK_Y * unit);
    let (spot, moved) = onto_edge(projected, eye.size, pad, CORNER_RADIUS * unit);
    let mut icon_scale = DISTANCE_SHRINK.at(at.distance(eye.origin));
    if let Some((way_out, dist)) = moved.filter(|&(_, d)| d > 0.0) {
        let edge_shrink = Shrink {
            start: 0.0,
            length: SCALE_LENGTH * unit,
            smallest: SCALE_SMALLEST,
        };
        icon_scale *= edge_shrink.at(dist);
        if let Some(tex) = pointer {
            let fade_in = (DISTANCE_THRESHOLD_ALPHA * unit).max(0.1);
            let mut colour = rgba;
            colour[3] *= (dist / fade_in).min(1.0);
            let turn = way_out.x.atan2(-way_out.y);
            let centre = spot + way_out * pointer_gap;
            out.push(turned(centre, pointer_size, turn, colour, tex));
        }
    }
    let icon_size = Vec2::from(ICON_SIZE) * unit * icon_scale;
    out.push(turned(spot, icon_size, 0.0, rgba, icon));
}

/// `angle` in radians clockwise, the corners in [`HudQuad`]'s ring order.
fn turned(centre: Vec2, size: Vec2, angle: f32, rgba: [f32; 4], tex: &str) -> HudQuad {
    let (sin, cos) = angle.sin_cos();
    let across = Vec2::new(cos, sin) * (size.x * 0.5);
    let down = Vec2::new(-sin, cos) * (size.y * 0.5);
    let at = |a: f32, d: f32| (centre + across * a + down * d).to_array();
    HudQuad {
        verts: [at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0)],
        uvs: HudQuad::UNIT_UVS,
        rgba,
        texture: tex.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1280x960 window (two pixels a 480-line unit) looking down +x.
    fn eye() -> Eye {
        Eye {
            origin: Vec3::ZERO,
            forward: Vec3::X,
            left: Vec3::Y,
            up: Vec3::Z,
            tan: [1.0, 0.75],
            size: [1280.0, 960.0],
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-3 * b.abs().max(1.0)
    }

    fn quads_at(at: Vec3) -> Vec<HudQuad> {
        let mut out = Vec::new();
        quads(
            &eye(),
            at,
            [1.0, 0.5, 0.25, 0.8],
            "icon",
            Some(POINTER),
            &mut out,
        );
        out
    }

    fn assert_quad(q: &HudQuad, verts: [[f32; 2]; 4], alpha: f32, tex: &str) {
        assert_eq!(&*q.texture, tex);
        assert!(close(q.rgba[3], alpha), "alpha {} != {alpha}", q.rgba[3]);
        for (v, w) in q.verts.iter().zip(verts) {
            assert!(
                close(v[0], w[0]) && close(v[1], w[1]),
                "{:?} != {verts:?}",
                q.verts
            );
        }
    }

    /// Straight behind or nearly so, the 0.001 stand-in and the push past the window.
    #[test]
    fn cod4_waypoints_project_points() {
        let e = eye();
        let cases = [
            (Vec3::new(100.0, 10.0, 20.0), Vec2::new(576.0, 352.0)),
            (Vec3::new(-100.0, 30.0, -5.0), Vec2::new(-38400.0, 6400.0)),
            (Vec3::new(-100.0, 0.0, 0.0), Vec2::new(0.0, 1920.0)),
            (Vec3::new(-100.0, 0.0, 0.5), Vec2::new(1638.4001, -819200.0)),
            (
                Vec3::new(-50.0, 0.0002, 2.0),
                Vec2::new(1638.4001, -3276800.0),
            ),
        ];
        for (at, want) in cases {
            let got = e.screen(at);
            assert!(
                close(got.x, want.x) && close(got.y, want.y),
                "{at}: {got} != {want}"
            );
        }
    }

    /// A 1280x960 window with doubled default pads.
    #[test]
    fn cod4_waypoints_clamp_to_the_padded_edge() {
        let size = [1280.0, 960.0];
        let pad = [206.0, 0.0, 0.0, 60.0];
        let cases = [
            (
                Vec2::new(10.0, 10.0),
                Vec2::new(212.56467, 157.90332),
                Some((Vec2::new(-0.8076279, -0.5896925), 250.81435)),
            ),
            (Vec2::new(700.0, 100.0), Vec2::new(700.0, 100.0), None),
            (
                Vec2::new(-300.0, 500.0),
                Vec2::new(206.0, 489.23404),
                Some((Vec2::new(-0.99977374, 0.021271788), 506.11453)),
            ),
            (Vec2::new(640.0, 480.0), Vec2::new(640.0, 480.0), None),
            (
                Vec2::new(1270.0, 950.0),
                Vec2::new(1182.3481, 867.4201),
                Some((Vec2::new(0.7278516, 0.68573457), 120.425446)),
            ),
        ];
        for (p, want, moved) in cases {
            let (got, got_moved) = onto_edge(p, size, pad, 210.0);
            assert!(
                close(got.x, want.x) && close(got.y, want.y),
                "{p}: {got} != {want}"
            );
            match (got_moved, moved) {
                (None, None) => {}
                (Some((d, l)), Some((wd, wl))) => {
                    assert!(
                        close(d.x, wd.x) && close(d.y, wd.y) && close(l, wl),
                        "{p}: {d} {l}"
                    );
                }
                other => panic!("{p}: {other:?}"),
            }
        }
    }

    #[test]
    fn cod4_waypoints_shrink_with_distance() {
        for (d, want) in [
            (0.0, 1.0),
            (1000.0, 1.0),
            (1500.0, 0.95),
            (2999.0, 0.8001),
            (3000.0, 0.8),
            (5000.0, 0.8),
        ] {
            assert!(close(DISTANCE_SHRINK.at(d), want), "{d}");
        }
    }

    #[test]
    fn cod4_waypoints_draw_icons_and_pointers() {
        const ICON: &str = "icon";
        type Drawn<'a> = &'a [([[f32; 2]; 4], &'a str)];
        let cases: [(Vec3, Drawn); 7] = [
            (
                Vec3::new(500.0, 20.0, 10.0),
                &[(
                    [
                        [578.4, 397.2],
                        [650.4, 397.2],
                        [650.4, 469.2],
                        [578.4, 469.2],
                    ],
                    ICON,
                )],
            ),
            (
                Vec3::new(2500.0, 0.0, 0.0),
                &[(
                    [
                        [609.4, 415.4],
                        [670.6, 415.4],
                        [670.6, 476.6],
                        [609.4, 476.6],
                    ],
                    ICON,
                )],
            ),
            (
                Vec3::new(100.0, 300.0, 0.0),
                &[
                    (
                        [
                            [205.5655, 497.3108],
                            [206.4508, 447.3186],
                            [230.447, 447.7436],
                            [229.5618, 497.7357],
                        ],
                        POINTER,
                    ),
                    (
                        [
                            [222.0, 437.2354],
                            [294.0, 437.2354],
                            [294.0, 509.2354],
                            [222.0, 509.2354],
                        ],
                        ICON,
                    ),
                ],
            ),
            (
                Vec3::new(100.0, 0.0, 120.0),
                &[
                    (
                        [[615.0, 0.0], [665.0, 0.0], [665.0, 24.0], [615.0, 24.0]],
                        POINTER,
                    ),
                    (
                        [[604.0, 16.0], [676.0, 16.0], [676.0, 88.0], [604.0, 88.0]],
                        ICON,
                    ),
                ],
            ),
            (
                Vec3::new(-2000.0, 0.0, 64.0),
                &[
                    (
                        [
                            [615.0046, -0.0002],
                            [665.0046, 0.0002],
                            [665.0043, 24.0002],
                            [615.0043, 23.9998],
                        ],
                        POINTER,
                    ),
                    (
                        [
                            [607.6078, 19.6037],
                            [672.4004, 19.6037],
                            [672.4004, 84.3963],
                            [607.6078, 84.3963],
                        ],
                        ICON,
                    ),
                ],
            ),
            (
                Vec3::new(100.0, 150.0, 140.0),
                &[
                    (
                        [
                            [243.0184, 121.0614],
                            [277.5119, 84.8648],
                            [294.8863, 101.4217],
                            [260.3928, 137.6183],
                        ],
                        POINTER,
                    ),
                    (
                        [
                            [261.9097, 102.8364],
                            [333.9097, 102.8364],
                            [333.9097, 174.8364],
                            [261.9097, 174.8364],
                        ],
                        ICON,
                    ),
                ],
            ),
            (
                Vec3::new(100.0, -95.0, -60.0),
                &[
                    (
                        [
                            [1233.6452, 787.1207],
                            [1202.9127, 826.5607],
                            [1183.9815, 811.8091],
                            [1214.714, 772.3691],
                        ],
                        POINTER,
                    ),
                    (
                        [
                            [1141.2613, 738.8789],
                            [1213.2613, 738.8789],
                            [1213.2613, 810.8789],
                            [1141.2613, 810.8789],
                        ],
                        ICON,
                    ),
                ],
            ),
        ];
        for (at, want) in cases {
            let got = quads_at(at);
            assert_eq!(got.len(), want.len(), "{at}");
            for (q, (verts, tex)) in got.iter().zip(want) {
                assert_quad(q, *verts, 0.8, tex);
            }
        }
    }

    /// A point clamped 30 pixels down onto the top edge (52 pixels in: half the pointer's 24 and
    /// its 40) draws at half alpha.
    #[test]
    fn cod4_waypoints_fade_the_pointer_near_the_edge() {
        let mut out = Vec::new();
        quads(
            &eye(),
            Vec3::new(100.0, 0.0, 66.25),
            [1.0; 4],
            "icon",
            Some(POINTER),
            &mut out,
        );
        assert_eq!(out.len(), 2);
        assert_quad(
            &out[0],
            [[615.0, 0.0], [665.0, 0.0], [665.0, 24.0], [615.0, 24.0]],
            0.5,
            POINTER,
        );
        assert_quad(
            &out[1],
            [[604.0, 16.0], [676.0, 16.0], [676.0, 88.0], [604.0, 88.0]],
            1.0,
            "icon",
        );
    }
}
