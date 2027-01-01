//! `cg_drawFPS` (`iw3mp.exe` 0x42b890, cod4-hud.md 28): the frame rate and frame times of the last 32
//! frames in the screen's upper right corner, over the menus and whatever `cg_draw2D` says.

use std::time::Instant;
use vcod_common::fguard;

use super::Cod4Hud;
use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::font::{self, Font, TextStyle};

const FRAMES: usize = 32;
const LABEL: [f32; 4] = [1.0, 1.0, 1.0, 0.75];
const HEADER: [f32; 4] = [0.0, 1.0, 0.0, 0.75];
/// The label whose width sets the column the numbers end at.
const WIDEST: &str = " cg ms/frame";

/// The last frames' lengths in whole ms (0x42b6b0).
#[derive(Clone, Debug, Default)]
pub(crate) struct FrameTimes {
    ms: [i32; FRAMES],
    count: usize,
    /// The first frame, and the ms from it to the last.
    clock: Option<(Instant, i32)>,
}

impl FrameTimes {
    pub(crate) fn push(&mut self, now: Instant) {
        let Some((first, last)) = &mut self.clock else {
            self.clock = Some((now, 0));
            return;
        };
        let at = now.saturating_duration_since(*first).as_millis() as i32;
        self.ms[self.count % FRAMES] = at - *last;
        *last = at;
        self.count += 1;
    }

    /// The text and colour of the frame rate and of the frame time, once 32 frames are known.
    fn lines(&self) -> Option<[(String, [f32; 4]); 2]> {
        if self.count < FRAMES {
            return None;
        }
        let sum: i32 = self.ms.iter().sum();
        let mean = sum as f32 / FRAMES as f32;
        let off: f32 = self.ms.iter().map(|&m| (m as f32 - mean).abs()).sum();
        let (shortest, longest) = self
            .ms
            .iter()
            .fold((i32::MAX, 0), |(lo, hi), &m| (lo.min(m), hi.max(m)));
        let shortest = shortest.max(1);
        let rate = |ms: i32, of: f32| (of / ms.max(1) as f32).round_ties_even() as i32;
        let fps = rate(sum, 1000.0 * FRAMES as f32);
        // red up to 55 frames a second, white from 65
        let pale = fguard::clamp((fps - 55) as f32 / 10.0, 0.0, 1.0);
        Some([
            (
                format!(
                    "({}-{}, {}) {fps}",
                    rate(longest, 1000.0),
                    rate(shortest, 1000.0),
                    (off / FRAMES as f32).round_ties_even()
                ),
                [1.0, pale, pale, 1.0],
            ),
            (format!("({shortest}-{longest}) {mean:.2}"), [1.0; 4]),
        ])
    }
}

impl Cod4Hud {
    /// `entry` is the dvar's. The scene's and the level's numbers are 0 on 1.7 itself.
    pub(crate) fn frame_rate(
        &self,
        entry: &str,
        times: &FrameTimes,
        size: (f32, f32),
    ) -> Vec<HudQuad> {
        let mut out = Vec::new();
        let font = self.loaded.as_ref().and_then(|l| l.fonts.dev.as_ref());
        let (Some(f), Some([fps, ms])) = (font.filter(|_| entry != "Off"), times.lines()) else {
            return out;
        };
        let mut c = Corner::new(f, &ScreenPlacement::cod4(size.0, size.1), &mut out);
        c.number(&fps.0, fps.1, " FPS");
        c.number(&ms.0, ms.1, WIDEST);
        if entry != "Simple" {
            c.header("-Scene-");
            for label in [" view tris", " raw geo tris", " raw fx tris", " prim"] {
                c.number("0", [1.0; 4], label);
            }
            c.header("-Level-");
            for label in [" tex", " min pc tex"] {
                c.number("0", [1.0; 4], label);
            }
        }
        out
    }
}

/// The corner's lines from the top down, in the grid's units.
struct Corner<'a> {
    font: &'a Font,
    grid: [f32; 2],
    /// Where the numbers end and the labels start.
    column: f32,
    y: f32,
    out: &'a mut Vec<HudQuad>,
}

impl<'a> Corner<'a> {
    fn new(font: &'a Font, sp: &ScreenPlacement, out: &'a mut Vec<HudQuad>) -> Self {
        let mut c = Corner {
            font,
            grid: sp.virtual_to_real,
            column: 0.0,
            y: 0.0,
            out,
        };
        c.column = sp.real_size[0] / c.grid[0] - c.width(WIDEST);
        c
    }

    /// The font's texels, a grid unit each.
    fn width(&self, text: &str) -> f32 {
        font::measure(self.font, text, self.texel())
    }

    /// The scale at which [`font::layout`] draws a texel a unit.
    fn texel(&self) -> f32 {
        1.0 / (self.font.glyph_scale * self.font.unit_scale())
    }

    fn height(&self) -> f32 {
        self.font.line_height(self.texel())
    }

    /// `CG_DrawDevString` (0x4319d0): one wide and 1.1 high, its top at the line's.
    fn text(&mut self, text: &str, x: f32, rgba: [f32; 4]) {
        let from = self.out.len();
        let style = TextStyle::cod4(0, rgba[3], false);
        let base = [0.0, 0.0];
        font::layout_on(
            self.font,
            text,
            base,
            self.texel(),
            rgba,
            style,
            1.0,
            self.out,
        );
        let top = self.y + self.height() * 1.1;
        let [sx, sy] = self.grid;
        for q in &mut self.out[from..] {
            q.verts = q
                .verts
                .map(|[vx, vy]| [(vx + x) * sx, (vy * 1.1 + top) * sy]);
        }
    }

    fn number(&mut self, value: &str, rgba: [f32; 4], label: &str) {
        self.text(value, self.column - self.width(value), rgba);
        self.text(label, self.column, LABEL);
        self.y += self.height() * 0.75;
    }

    fn header(&mut self, text: &str) {
        self.text(text, self.column - self.width(text) * 0.5, HEADER);
        self.y += self.height() * 0.75;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Read as retail's own line of a demo at 20 frames a second.
    #[test]
    fn the_rate_and_the_time_of_the_last_32_frames() {
        let mut t = FrameTimes::default();
        let mut now = Instant::now();
        t.push(now);
        for (i, ms) in [500, 40, 60].into_iter().cycle().take(3).enumerate() {
            now += Duration::from_millis(ms);
            t.push(now);
            assert!(t.lines().is_none(), "{i} frames");
        }
        for ms in [40, 60].into_iter().cycle().take(32) {
            now += Duration::from_millis(ms);
            t.push(now);
        }
        let [(fps, red), (ms, white)] = t.lines().unwrap();
        assert_eq!(
            (fps.as_str(), red),
            ("(17-25, 10) 20", [1.0, 0.0, 0.0, 1.0])
        );
        assert_eq!((ms.as_str(), white), ("(40-60) 50.00", [1.0; 4]));
        for _ in 0..32 {
            now += Duration::from_millis(16);
            t.push(now);
        }
        let [(fps, half), _] = t.lines().unwrap();
        assert_eq!(
            (fps.as_str(), half),
            ("(62-62, 0) 62", [1.0, 0.7, 0.7, 1.0])
        );
    }
}
