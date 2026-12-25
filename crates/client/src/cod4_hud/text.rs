//! Text and its glow, a message's lines, and the line of a lost connection.

use super::assets::Loaded;
use super::{image_of, quad, text_height};
use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::font::{self, Font};

/// `CG_DrawDisconnect` (`iw3mp.exe` 0x42f930): `CGAME_CONNECTIONINTERUPTED`
/// at scale 0.5 centred on the 640 grid, its baseline at y 100 (0x6f9e58),
/// white in style 3, and unless `cg.time & 0x200` the `net_disconnect`
/// material at (296, 320), 48 by 48 (0x6c7f44, 0x6c7f48, 0x70bdcc).
/// cod4-hud.md 14.
pub(super) fn draw_interrupted(l: &Loaded, sp: &ScreenPlacement, now: i32, out: &mut Vec<HudQuad>) {
    let line = l
        .localized
        .get("CGAME_CONNECTIONINTERUPTED")
        .unwrap_or("Connection Interrupted");
    let scale = 0.5;
    let f = l.fonts.pick(0, scale, sp);
    let px = scale / f.unit_scale();
    let w = font::measure(f, line, px);
    let h = text_height(scale);
    let (x, _) = sp.axis(0, ((640.0 - w) / 2.0).trunc(), w, 0);
    let (y, _) = sp.axis(1, 100.0 - h, h, 0);
    text(f, line, x, y, px * sp.virtual_to_real[1], [1.0; 4], out);
    if now & 0x200 == 0
        && let Some(tex) = image_of(l, "net_disconnect")
    {
        let (x, w) = sp.axis(0, 296.0, 48.0, 0);
        let (y, h) = sp.axis(1, 320.0, 48.0, 0);
        out.push(quad(x, y, w, h, [1.0; 4], tex, false));
    }
}

/// [`font::layout`] with its shadow faded with the text.
pub(crate) fn text(
    f: &Font,
    s: &str,
    x: f32,
    y: f32,
    scale: f32,
    rgba: [f32; 4],
    out: &mut Vec<HudQuad>,
) -> f32 {
    font::layout_shadowed(f, s, x, y, scale, rgba, 0.8 * rgba[3], out)
}

/// [`text`] with its glow (`R_AddCmdDrawTextWithEffects`): nothing more
/// when `glow`'s alpha is 0, else after the text each glyph again from
/// the font's glow material (`fonts/gamefonts_pc_glow`: the page,
/// `SrcAlpha One`) four times, 1.75 by 1.125 its size, centred on it and
/// pushed two glyph pixels to each corner, in `glow`'s colour times 0.1
/// at the glyph's own alpha (`SetDrawText2DGlowParms` `iw3mp.exe`
/// 0x5f6aa0, the pass at 0x6148d6..0x614aff; cod4-hud.md 22).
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
    let w = text(f, s, x, y, scale, rgba, out);
    if glow[3] == 0.0 {
        return w;
    }
    let px = f.glyph_scale * f.unit_scale() * scale;
    // `font::layout` pushes each glyph after its shadow.
    let glyphs: Vec<([f32; 4], [[f32; 2]; 4], f32)> = out[from..]
        .iter()
        .skip(1)
        .step_by(2)
        .map(|q| {
            let [x0, y0] = q.verts[0];
            let [x1, y1] = q.verts[2];
            ([x0, y0, x1 - x0, y1 - y0], q.uvs, q.rgba[3])
        })
        .collect();
    let page = format!("{}{}", crate::hud::ADDITIVE, f.page);
    for ([gx, gy, gw, gh], uvs, a) in glyphs {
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
    w
}

/// The glow pass's four offsets in glyph pixels times 2 (`iw3mp.exe`
/// 0x700bec).
const GLOW_OFFSETS: [(f32, f32); 4] = [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)];

/// Where the line at the head of `s` stops for `width` grid units
/// (`R_TextLineWrapPosition`, `iw3mp.exe` 0x5f1f80): just past a newline; otherwise, once the text through some
/// character is wider than `width`, before the last whitespace seen by then
/// (never the first character), so a word wider than the line runs on to the
/// next break; else the whole of `s`.
pub(crate) fn line_break(s: &str, width: f32, measure: &impl Fn(&str) -> f32) -> usize {
    let mut last_gap = None;
    for (at, ch) in s.char_indices() {
        let through = at + ch.len_utf8();
        if ch == '\n' {
            return through;
        }
        if ch.is_ascii_whitespace() && at > 0 {
            last_gap = Some(at);
        }
        // A colour code has no width, its caret alone would.
        let code = ch == '^' && s[through..].starts_with(|c: char| c.is_ascii_digit());
        match last_gap {
            Some(gap) if !code && measure(&s[..through]) > width => return gap,
            _ => {}
        }
    }
    s.len()
}

/// The scale `iPrintLn`'s text is measured at, whatever its window draws at.
pub(super) const MESSAGE_SCALE: f32 = 0.25;

/// `iPrintLn`'s and `iPrintLnBold`'s lines, `width` grid units wide
/// (`iw3mp.exe` 0x45eba0, cod4-hud.md 4). A line broken for its width drops
/// the spaces after the break and opens with the running colour; one ended
/// by a newline does neither, and an empty one stays.
pub(super) fn wrap_message(f: &Font, text: &str, width: f32) -> Vec<String> {
    let measure = |t: &str| font::measure(f, t, MESSAGE_SCALE / f.unit_scale());
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut colour = '7';
    let mut rest = text;
    while !rest.is_empty() {
        let (head, tail) = rest.split_at(line_break(rest, width, &measure));
        let ended = head.strip_suffix('\n');
        line.push_str(ended.unwrap_or(head));
        colour = last_colour(head).unwrap_or(colour);
        rest = tail;
        if ended.is_some() {
            lines.push(std::mem::take(&mut line));
        } else if !tail.is_empty() {
            lines.push(std::mem::take(&mut line));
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
    codes
        .filter(|&(at, _)| s[..at].ends_with('^'))
        .map(|(_, c)| c)
        .next()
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
