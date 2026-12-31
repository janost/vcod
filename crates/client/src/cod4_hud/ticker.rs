//! The compass ticker: the heading tape.

use vcod_cod4::scriptmenu::LayoutItem;
use vcod_common::fguard;

use super::assets::Loaded;
use super::compass::{OBJECTIVE_SIZE, ObjectiveMark};
use super::fullmap::angle_delta;
use super::{image_of, quad, text_width};
use crate::hud::HudQuad;
use crate::hud::cod2elem::{ScreenPlacement, placed};
use crate::hud::font::{TextStyle, layout_on};

/// The heading tape over the pixels of a rect, the view turned `turn` degrees from north
/// (cod4-hud.md 22; `iw3mp.exe` 0x428310).
pub(super) fn draw_ticker(
    [x, y, w, h]: [f32; 4],
    turn: f32,
    rgba: [f32; 4],
    tex: String,
    out: &mut Vec<HudQuad>,
) {
    for (from, to, s0, s1) in ticker_spans(turn / 360.0) {
        let (qx, qw) = (x + from * w, (to - from) * w);
        let st = [s0, 0.0, s1, 1.0];
        out.push(HudQuad::rect_uv([qx, y, qw, h], st, rgba, tex.clone()));
    }
}

/// Each mark's icon on `item`'s tape at `rect` and its distance under the tape's middle (0x428487,
/// 0x428190). One at the world's origin draws nothing.
pub(super) fn draw_tape_marks(
    l: &Loaded,
    marks: &[ObjectiveMark],
    item: &LayoutItem,
    [x, y, w, h]: [f32; 4],
    (eye, yaw): (glam::Vec3, f32),
    sp: &ScreenPlacement,
    out: &mut Vec<HudQuad>,
) {
    let font = l.fonts.pick(item.font, item.text_scale, sp);
    let middle = y + 0.5 * h;
    for mark in marks.iter().filter(|m| m.at != glam::Vec3::ZERO) {
        let (along, label) = on_tape(eye, yaw, mark.at);
        let centre = x + along * w;
        if let Some(tex) = image_of(l, &mark.material) {
            let half = 0.5 * OBJECTIVE_SIZE;
            let icon = [centre - half, middle - half, OBJECTIVE_SIZE, OBJECTIVE_SIZE];
            let [x, y, w, h] = placed(sp, (icon, item.align));
            out.push(quad(x, y, w, h, item.fore_color, tex, false));
        }
        let left = centre - 0.5 * text_width(font, &label, item.text_scale);
        let baseline = middle + OBJECTIVE_SIZE + 2.0;
        let [x, y, ..] = placed(sp, ([left, baseline, 0.0, 0.0], item.align));
        let px = item.text_scale / font.unit_scale() * sp.virtual_to_real[1];
        let rgba = [0.9, 1.0, 0.1, item.fore_color[3]];
        let style = TextStyle::cod4(item.text_style, rgba[3], false);
        layout_on(font, &label, [x, y], px, rgba, style, 1.0, out);
    }
}

/// How far along the tape `at` stands, 0 to 1, for an eye turned `yaw`, and its distance in metres:
/// tenths inside `compassObjectiveDetailDist` 10.
fn on_tape(eye: glam::Vec3, yaw: f32, at: glam::Vec3) -> (f32, String) {
    let d = (at - eye).truncate();
    let half = TAPE_STRETCH * 360.0 * 0.5;
    let turn = angle_delta(yaw, d.y.atan2(d.x).to_degrees());
    let metres = f64::from(d.length()) * 0.0254;
    let label = if metres < 10.0 {
        format!("{:.1}m", (metres * 10.0).trunc() * 0.1)
    } else {
        format!("{}m", metres as i32)
    };
    let along = fguard::clamp((turn + half) / (2.0 * half), 0.0, 1.0);
    (along, label)
}

/// `compassTickertapeStretch` 0.5 (0x42588b): the share of the tape's
/// texture shown at once.
const TAPE_STRETCH: f32 = 0.5;

/// The tape's visible S range around `centre`, as `(x0, x1, s0, s1)` spans of the rect (fractions
/// of its width): two where the range crosses a whole number, so the image never wraps inside a
/// quad.
fn ticker_spans(centre: f32) -> Vec<(f32, f32, f32, f32)> {
    let start = centre - TAPE_STRETCH * 0.5;
    let start = start - start.floor();
    let end = start + TAPE_STRETCH;
    if end <= 1.0 {
        return vec![(0.0, 1.0, start, end)];
    }
    let split = (1.0 - start) / TAPE_STRETCH;
    vec![(0.0, split, start, 1.0), (split, 1.0, 0.0, end - 1.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::tests::close;

    /// cod4-hud.md 22: the eye looks 30 degrees left of east.
    #[test]
    fn an_objective_stands_on_the_tape_by_its_bearing() {
        let eye = glam::Vec3::new(100.0, 0.0, 0.0);
        for (at, along, label) in [
            ([600.0, 288.675, 900.0], 0.5, "14m"),
            ([400.0, 0.0, 0.0], 2.0 / 3.0, "7.6m"),
            ([100.0, 380.0, 0.0], 1.0 / 6.0, "9.6m"),
            ([-900.0, 0.0, 0.0], 0.0, "25m"),
            ([100.0, -400.0, 0.0], 1.0, "10m"),
        ] {
            let (got, said) = on_tape(eye, 30.0, at.into());
            assert!((got - along).abs() < 1e-4, "{at:?}: {got}");
            assert_eq!(said, label, "{at:?}");
        }
    }

    /// cod4-hud.md 22.
    #[test]
    fn the_tape_shows_half_its_image() {
        let spans = [
            (0.1, vec![(0.0, 0.3, 0.85, 1.0), (0.3, 1.0, 0.0, 0.35)]),
            (0.5, vec![(0.0, 1.0, 0.25, 0.75)]),
            (-0.3, vec![(0.0, 1.0, 0.45, 0.95)]),
            (0.9, vec![(0.0, 0.7, 0.65, 1.0), (0.7, 1.0, 0.0, 0.15)]),
            (0.25, vec![(0.0, 1.0, 0.0, 0.5)]),
            (-1.0, vec![(0.0, 0.5, 0.75, 1.0), (0.5, 1.0, 0.0, 0.25)]),
        ];
        for (centre, want) in spans {
            let got = ticker_spans(centre);
            assert_eq!(got.len(), want.len(), "{centre}: {got:?}");
            for (g, w) in got.into_iter().zip(want) {
                close([g.0, g.1, g.2, g.3], [w.0, w.1, w.2, w.3]);
            }
        }
    }
}
