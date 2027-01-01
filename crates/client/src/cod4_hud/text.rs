//! Text and its glow, a message's lines, and the line of a lost connection.

use std::sync::Arc;

use super::assets::Loaded;
use super::{image_of, quad};
use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::font::{self, Font};

/// `CG_DrawDisconnect` (`iw3mp.exe` 0x42f930, cod4-hud.md 14): the line's baseline at y 100
/// (0x6f9e58), the `net_disconnect` icon at (296, 320), 48 square (0x6c7f44, 0x6c7f48, 0x70bdcc).
pub(super) fn draw_interrupted(l: &Loaded, sp: &ScreenPlacement, now: i32, out: &mut Vec<HudQuad>) {
    let said = l
        .localized
        .get("CGAME_CONNECTIONINTERUPTED")
        .unwrap_or("Connection Interrupted");
    let w = super::text_width(l.fonts.pick(0, 0.5, sp), said, 0.5);
    let at = [((640.0 - w) / 2.0).trunc(), 100.0];
    line(l, sp, (0, 0.5), said, at, [0, 0], [1.0; 4], out);
    if now & 0x200 == 0
        && let Some(tex) = image_of(l, "net_disconnect")
    {
        let (x, w) = sp.axis(0, 296.0, 48.0, 0);
        let (y, h) = sp.axis(1, 320.0, 48.0, 0);
        out.push(quad(x, y, w, h, [1.0; 4], tex, false));
    }
}

/// [`text`] in font `font` at `scale`, its baseline at the grid point `at` placed by `align`.
pub(super) fn line(
    l: &Loaded,
    sp: &ScreenPlacement,
    (font, scale): (i32, f32),
    s: &str,
    at: [f32; 2],
    align: [i32; 2],
    rgba: [f32; 4],
    out: &mut Vec<HudQuad>,
) {
    let f = l.fonts.pick(font, scale, sp);
    let px = scale / f.unit_scale();
    let (x, _) = sp.axis(0, at[0], 0.0, align[0]);
    let (y, _) = sp.axis(1, at[1], 0.0, align[1]);
    text(f, s, x, y, px * sp.virtual_to_real[1], rgba, out);
}

/// `UI_DrawText`: a string with a shadow that fades with it, its baseline at the whole pixel
/// nearest to `(x, y)`.
pub(crate) fn text(
    f: &Font,
    s: &str,
    x: f32,
    y: f32,
    scale: f32,
    rgba: [f32; 4],
    out: &mut Vec<HudQuad>,
) -> f32 {
    let style = font::TextStyle::cod4(3, rgba[3], true);
    font::layout_on(f, s, [x, y], scale, rgba, style, 1.0, out)
}

/// [`text`] with its top-left at `at`, unrounded.
pub(crate) fn styled(
    f: &Font,
    s: &str,
    at: [f32; 2],
    scale: f32,
    rgba: [f32; 4],
    out: &mut Vec<HudQuad>,
) -> f32 {
    let style = font::TextStyle::cod4(3, rgba[3], false);
    font::layout(f, s, at, scale, None, rgba, style, 1.0, out)
}

/// [`styled`] with its glow (`R_AddCmdDrawTextWithEffects`, cod4-hud.md 22; `iw3mp.exe` 0x5f6aa0, the
/// pass at 0x6148d6..0x614aff): each glyph four times more, additive. Nothing more when `glow`'s
/// alpha is 0.
pub(crate) fn glow_text(
    f: &Font,
    s: &str,
    x: f32,
    y: f32,
    scale: f32,
    rgba: [f32; 4],
    glow: [f32; 4],
    out: &mut Vec<HudQuad>,
) -> f32 {
    let from = out.len();
    let w = styled(f, s, [x, y], scale, rgba, out);
    push_glow(f, from, scale, glow, out);
    w
}

/// [`glow_text`]'s glow over the text quads from `from` on.
pub(super) fn push_glow(f: &Font, from: usize, scale: f32, glow: [f32; 4], out: &mut Vec<HudQuad>) {
    if glow[3] == 0.0 {
        return;
    }
    let px = f.glyph_scale * f.unit_scale() * scale;
    // `font::layout` pushes each glyph after its shadow.
    for i in (from + 1..out.len()).step_by(2) {
        let q = &out[i];
        let ([gx, gy], [x1, y1]) = (q.verts[0], q.verts[2]);
        let (gw, gh) = (x1 - gx, y1 - gy);
        let (uvs, a) = (q.uvs, q.rgba[3]);
        let page: Arc<str> = format!("{}{}", crate::hud::ADDITIVE, q.texture).into();
        let (w, h) = (gw * 1.75, gh * 1.125);
        for (ox, oy) in GLOW_OFFSETS {
            let qx = gx - 0.375 * gw + ox * 2.0 * px;
            let qy = gy - 0.0625 * gh + oy * 2.0 * px;
            let rgba = [glow[0] * 0.1, glow[1] * 0.1, glow[2] * 0.1, a];
            out.push(HudQuad {
                uvs,
                ..HudQuad::rect([qx, qy, w, h], rgba, page.clone())
            });
        }
    }
}

/// The glow pass's four offsets in glyph pixels times 2 (`iw3mp.exe`
/// 0x700bec).
const GLOW_OFFSETS: [(f32, f32); 4] = [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)];

/// `R_TextLineWrapPosition` (`iw3mp.exe` 0x5f1f80, cod4-hud.md 4): how much of `s` its first line
/// takes; a word wider than the line runs on to the next break.
/// `widths` gives every prefix's end and width.
pub(crate) fn line_break(s: &str, width: f32, widths: impl Iterator<Item = (usize, f32)>) -> usize {
    let mut last_gap = None;
    for ((at, ch), (through, wide)) in s.char_indices().zip(widths) {
        if ch == '\n' {
            return through;
        }
        if ch.is_ascii_whitespace() && at > 0 {
            last_gap = Some(at);
        }
        // A colour code has no width, its caret alone would.
        let code = ch == '^' && s[through..].starts_with(|c: char| c.is_ascii_digit());
        match last_gap {
            Some(gap) if !code && wide > width => return gap,
            _ => {}
        }
    }
    s.len()
}

/// The scale `iPrintLn`'s text is measured at, whatever its window draws at.
pub(super) const MESSAGE_SCALE: f32 = 0.25;

/// `iw3mp.exe` 0x45eba0, cod4-hud.md 4. Only a line broken for its width drops the next one's
/// leading spaces and carries the colour over.
pub(super) fn wrap_message(f: &Font, text: &str, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut colour = '7';
    let mut rest = text;
    while !rest.is_empty() {
        let (head, tail) = rest.split_at({
            let widths = font::prefix_widths(f, rest, MESSAGE_SCALE / f.unit_scale());
            line_break(rest, width, widths)
        });
        rest = tail;
        colour = last_colour(head).unwrap_or(colour);
        let ended = head.strip_suffix('\n');
        line.push_str(ended.unwrap_or(head));
        if ended.is_none() && tail.is_empty() {
            break;
        }
        lines.push(std::mem::take(&mut line));
        if ended.is_none() {
            rest = tail.trim_start_matches(' ');
            if colour != '7' {
                line = format!("^{colour}");
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The last `^0` to `^9` in `s`.
fn last_colour(s: &str) -> Option<char> {
    let codes = s.char_indices().rev().filter(|&(_, c)| c.is_ascii_digit());
    let mut coded = codes.filter(|&(at, _)| s[..at].ends_with('^'));
    coded.next().map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_wraps_at_its_width() {
        let f = crate::hud::hudelem::tests::test_font();
        let wrap = |t: &str, width| wrap_message(&f, t, width);
        let words = "seven c ".repeat(13);
        for width in [390.0, 455.0] {
            let lines = wrap(&words, width);
            assert!(lines.len() > 1, "{lines:?}");
            for l in &lines {
                let w = font::measure(&f, l, MESSAGE_SCALE / f.unit_scale());
                assert!(w <= width, "{l:?} is {w}");
            }
            // Only the spaces at the breaks went.
            let back = lines.concat().replace(' ', "");
            assert_eq!(back, words.replace(' ', ""));
        }
        assert_eq!(wrap("a\nb", 390.0), ["a", "b"]);
        assert_eq!(wrap("^1a\n\n  b", 390.0), ["^1a", "", "  b"]);
        assert!(wrap("", 390.0).is_empty());
        // The running colour opens the next line, white does not.
        let red = wrap(&format!("^1{words}"), 390.0);
        assert!(red.iter().all(|l| l.starts_with("^1seven")), "{red:?}");
        let white = wrap(&format!("^1red ^7{words}"), 390.0);
        assert!(!white[1].starts_with('^'), "{white:?}");
    }
}
