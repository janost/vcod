//! The compass ticker: the heading tape.

use crate::hud::HudQuad;

/// The heading tape over the pixels of a rect, the view turned `turn` degrees from north
/// (cod4-hud.md 22; `iw3mp.exe` 0x428310, the objectives left out).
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
