//! The script's hudelems (playerstate block 5) laid out on retail's 640x480
//! virtual screen. How the cgame draws one: docs/research/cod11-hud-protocol.md,
//! section 8.

use std::collections::BTreeSet;
use std::sync::Mutex;
use vcod_common::fguard;

use super::HudQuad;
use super::cod2elem::ScreenPlacement;
use super::font::{self, Font, Slot, TextStyle, UiFonts};
use vcod_common::localize::Localized;
use vcod_common::net::msg::{HudElem, hud_field as f};

use vcod_common::net::protocol::CsLayout;

/// Retail's 640x480 virtual screen, scaled to fit the window and centred. `spread` is how
/// far an edge-anchored element may move past the box: the pillarbox's width, 0 with
/// `vc_widescreen 0` (docs/research/cod11-hud-protocol.md, "vcod: wide windows").
#[derive(Clone, Copy, Debug)]
pub struct Virtual {
    pub scale: f32,
    /// [`grid_yscale`], unless the window's width limits `scale`.
    yscale: f32,
    pub x0: f32,
    pub y0: f32,
    /// The window's width in px, what a full-width element stretches over.
    pub w: f32,
    spread: f32,
    /// What every quad's and text's alpha is multiplied by.
    alpha: f32,
}

/// Which window edge a HUD element keeps to on a window wider than 4:3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Left,
    Centre,
    Right,
}

impl Anchor {
    /// vcod's rule for an element with no fixed side (a hud elem, a mod's
    /// `hud.menu` item): by where its span `x0..x1` on the 640 grid has its
    /// middle, the left third, the middle third or the right third.
    pub fn of_span(x0: f32, x1: f32) -> Anchor {
        let mid = (x0 + x1) * 0.5;
        if mid < 640.0 / 3.0 {
            Anchor::Left
        } else if mid > 1280.0 / 3.0 {
            Anchor::Right
        } else {
            Anchor::Centre
        }
    }
}

/// Whether a span on the 640 grid covers the whole width: a fade, a
/// backdrop, a killcam bar. Such an element stretches over the window.
pub fn full_width(x: f32, w: f32) -> bool {
    x <= 0.0 && x + w >= 640.0
}

/// One axis of [`Virtual::quad_fill`]: the span `at..at + len` of a grid
/// `grid` long, placed at `offset` px with `scale`, or, when it covers the
/// whole grid, stretched over the window's `window` px, overhang kept.
fn stretch(at: f32, len: f32, grid: f32, offset: f32, window: f32, scale: f32) -> (f32, f32) {
    if at <= 0.0 && at + len >= grid {
        (at * scale, window + (at + len - grid) * scale)
    } else {
        (offset + at * scale, offset + (at + len) * scale)
    }
}

/// Window px to a grid unit down the window, as CoD1, UO and CoD2 build it: the height times the
/// float 1/480 (CoD2MP_s.exe 0x44bbfe). At 600, 720 and 1440 lines that is an ulp over `h / 480`.
pub fn grid_yscale(h: f32) -> f32 {
    h * (1.0 / 480.0)
}

impl Virtual {
    /// The grid on a `w` x `h` window, edge anchoring on.
    pub fn new((w, h): (f32, f32)) -> Virtual {
        let scale = (h / 480.0).min(w / 640.0);
        let x0 = (w - 640.0 * scale) / 2.0;
        Virtual {
            scale,
            yscale: match scale < h / 480.0 {
                true => scale,
                false => grid_yscale(h),
            },
            x0,
            y0: (h - 480.0 * scale) / 2.0,
            w,
            spread: x0.max(0.0),
            alpha: 1.0,
        }
    }

    /// The grid where CoD2's `SUBLEFT` has it ([`ScreenPlacement::new`]).
    pub fn cod2((w, h): (f32, f32)) -> Virtual {
        let x0 = ScreenPlacement::new(w, h).axis(0, 0.0, 0.0, 0).0;
        Virtual {
            x0,
            spread: x0.max(0.0),
            ..Virtual::new((w, h))
        }
    }

    /// The same grid with every element kept inside the 4:3 box.
    pub fn boxed(self) -> Virtual {
        Virtual {
            spread: 0.0,
            ..self
        }
    }

    /// [`Virtual::new`], boxed unless `edges`.
    pub fn with_edges(screen: (f32, f32), edges: bool) -> Virtual {
        let v = Virtual::new(screen);
        if edges { v } else { v.boxed() }
    }

    /// The grid moved to keep to `anchor`'s window edge: a left element
    /// draws as far left of the box as the window allows, a right one as
    /// far right.
    pub fn at(self, anchor: Anchor) -> Virtual {
        let x0 = match anchor {
            Anchor::Left => self.x0 - self.spread,
            Anchor::Centre => self.x0,
            Anchor::Right => self.x0 + self.spread,
        };
        Virtual {
            x0,
            spread: 0.0,
            ..self
        }
    }

    pub fn left(self) -> Virtual {
        self.at(Anchor::Left)
    }

    pub fn right(self) -> Virtual {
        self.at(Anchor::Right)
    }

    /// The same grid, what it draws at `alpha` of its own.
    pub fn faded(self, alpha: f32) -> Virtual {
        Virtual {
            alpha: self.alpha * alpha,
            ..self
        }
    }

    pub(super) fn tint(&self, [r, g, b, a]: [f32; 4]) -> [f32; 4] {
        [r, g, b, a * self.alpha]
    }

    /// The window's size in px.
    pub fn screen(&self) -> (f32, f32) {
        (self.w, 2.0 * self.y0 + 480.0 * self.scale)
    }

    pub fn point(&self, x: f32, y: f32) -> [f32; 2] {
        [self.x0 + x * self.scale, self.y0 + y * self.yscale]
    }

    /// Window px back to the grid, clamped to it: the menu cursor's map.
    pub fn grid_point(&self, px: f32, py: f32) -> [f32; 2] {
        [
            fguard::clamp((px - self.x0) / self.scale, 0.0, 640.0),
            fguard::clamp((py - self.y0) / self.scale, 0.0, 480.0),
        ]
    }

    /// A rect on the grid; one that spans the whole width ([`full_width`])
    /// spans the whole window's width instead, and one that spans the whole
    /// height its height.
    pub fn quad_fill(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        rgba: [f32; 4],
        texture: &str,
    ) -> HudQuad {
        let (left, right) = stretch(x, w, 640.0, self.x0, self.w, self.scale);
        let (top, bottom) = stretch(
            y,
            h,
            480.0,
            self.y0,
            2.0 * self.y0 + 480.0 * self.scale,
            self.scale,
        );
        HudQuad {
            verts: [[left, top], [right, top], [right, bottom], [left, bottom]],
            uvs: HudQuad::UNIT_UVS,
            rgba: self.tint(rgba),
            texture: texture.into(),
        }
    }

    pub fn quad(&self, x: f32, y: f32, w: f32, h: f32, rgba: [f32; 4], texture: &str) -> HudQuad {
        self.quad_uv(x, y, w, h, HudQuad::UNIT_UVS, rgba, texture)
    }

    /// `uvs` in the quad's ring order: TL, TR, BR, BL.
    pub fn quad_uv(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uvs: [[f32; 2]; 4],
        rgba: [f32; 4],
        texture: &str,
    ) -> HudQuad {
        HudQuad {
            verts: [
                self.point(x, y),
                self.point(x + w, y),
                self.point(x + w, y + h),
                self.point(x, y + h),
            ],
            uvs,
            rgba: self.tint(rgba),
            texture: texture.into(),
        }
    }

    /// `rect` turned `deg` degrees clockwise about its middle (cgame 0x30019330).
    pub fn turned(
        &self,
        [x, y, w, h]: [f32; 4],
        deg: f32,
        rgba: [f32; 4],
        texture: &str,
    ) -> HudQuad {
        let (hw, hh) = (w / 2.0, h / 2.0);
        let corners = [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]];
        self.rotated((x + hw, y + hh), corners, deg, rgba, texture)
    }

    /// `corners` (TL, TR, BR, BL) relative to the virtual point `(cx, cy)`,
    /// turned `deg` degrees clockwise on screen about it.
    pub fn rotated(
        &self,
        (cx, cy): (f32, f32),
        corners: [[f32; 2]; 4],
        deg: f32,
        rgba: [f32; 4],
        texture: &str,
    ) -> HudQuad {
        let (sin, cos) = deg.to_radians().sin_cos();
        let verts =
            corners.map(|[x, y]| self.point(cx + x * cos - y * sin, cy + x * sin + y * cos));
        HudQuad {
            verts,
            uvs: HudQuad::UNIT_UVS,
            rgba: self.tint(rgba),
            texture: texture.into(),
        }
    }
}

/// Retail's text scale for a font slot (`0.25 * fontScale` for `default`,
/// `fontScale / 3` for the two fixed ones), the height alignment uses, and the
/// fixed slots' cell width in virtual units.
struct TextFont<'a> {
    font: &'a Font,
    retail_scale: f32,
    height: f32,
    cell: Option<f32>,
}

impl<'a> TextFont<'a> {
    fn of(fonts: &'a UiFonts, slot: i32, font_scale: f32, v: &Virtual) -> TextFont<'a> {
        let screen_h = 480.0 * v.scale;
        let fixed = |slot, cell| {
            let retail_scale = font_scale / 3.0;
            TextFont {
                font: fonts.pick(slot, retail_scale, screen_h),
                retail_scale,
                height: 16.0,
                cell: Some(cell),
            }
        };
        match slot {
            1 => fixed(Slot::BigFixed, 16.0),
            2 => fixed(Slot::SmallFixed, 8.0),
            _ => {
                let retail_scale = font_scale * 0.25;
                let font = fonts.pick(Slot::Default, retail_scale, screen_h);
                TextFont {
                    font,
                    retail_scale,
                    height: font::trap_height(font, retail_scale),
                    cell: None,
                }
            }
        }
    }

    /// The `scale` [`font::layout`] and [`font::measure`] take for window px.
    fn px_scale(&self, v: &Virtual) -> f32 {
        self.retail_scale * v.scale / self.font.unit_scale()
    }

    fn width(&self, text: &str) -> f32 {
        match self.cell {
            Some(cell) => font::char_count(text) as f32 * cell,
            None => font::trap_width(self.font, text, self.retail_scale),
        }
    }

    /// `0x3001f490`'s text, style 3 (`0x3001f4d6`), its baseline `height` under `y`.
    fn draw(
        &self,
        s: &str,
        (x, y): (f32, f32),
        color: [f32; 4],
        v: &Virtual,
        out: &mut Vec<HudQuad>,
    ) {
        let ascent = self.font.max_height as f32 * self.font.glyph_scale * self.retail_scale;
        let at = v.point(x, y + self.height - ascent);
        let cell = self.cell.map(|c| c * v.scale);
        let (scale, color) = (self.px_scale(v), v.tint(color));
        let style = TextStyle::SHADOWED;
        font::layout(self.font, s, at, scale, cell, color, style, v.scale, out);
    }
}

/// Draws `elems`, the archived array and then the current one, in retail's order.
pub fn build(
    elems: &[HudElem],
    configstrings: &[String],
    layout: &CsLayout,
    loc: &Localized,
    bound: &dyn Fn(&str) -> Option<String>,
    fonts: &UiFonts,
    server_time: i32,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    for e in draw_order(elems) {
        draw(
            e,
            configstrings,
            layout,
            loc,
            bound,
            fonts,
            server_time,
            v,
            out,
        );
    }
}

/// 0x3001f920.
fn draw_order(elems: &[HudElem]) -> Vec<&HudElem> {
    let mut order: Vec<&HudElem> = elems.iter().collect();
    vcod_common::crt::qsort(&mut order, |e| e.get_f32(f::SORT));
    order
}

fn draw(
    e: &HudElem,
    cs: &[String],
    layout: &CsLayout,
    loc: &Localized,
    bound: &dyn Fn(&str) -> Option<String>,
    fonts: &UiFonts,
    now: i32,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let ty = e.get(f::TYPE);
    if !(1..=9).contains(&ty) {
        return;
    }
    let color = fade_color(e, now);
    let tf = TextFont::of(fonts, e.get(f::FONT), e.get_f32(f::FONT_SCALE), v);

    let body = match ty {
        1 => Some(match e.get(f::TEXT) {
            0 => String::new(),
            i => localized(loc, bound, cs, layout.localized() + i as usize),
        }),
        2 => Some(format_g(e.get_f32(f::VALUE))),
        4..=7 => Some(timer_text(ty, e.get(f::TIME), now)),
        _ => None,
    };

    let label = match e.get(f::LABEL) {
        0 => String::new(),
        i => localized(loc, bound, cs, layout.localized() + i as usize),
    };
    if let Some(body) = body {
        let s = merge_label(&label, &body);
        if s.is_empty() {
            return;
        }
        let w = tf.width(&s);
        let pos = place(e, now, w, tf.height);
        let v = v.at(Anchor::of_span(pos.0, pos.0 + w));
        tf.draw(&s, pos, color, &v, out);
        return;
    }

    let size = |w: usize, h: usize| {
        [w, h].map(|n| match e.get(n) {
            0 => tf.height,
            n => n as f32,
        })
    };
    let [w, h] = lerp(
        size(f::FROM_WIDTH, f::FROM_HEIGHT),
        size(f::WIDTH, f::HEIGHT),
        tween(e.get(f::SCALE_START_TIME), e.get(f::SCALE_TIME), now),
    );
    // The label leads the shader in one box; each aligns by its own height.
    let label_w = if label.is_empty() {
        0.0
    } else {
        tf.width(&label)
    };
    let (x, y) = place(e, now, label_w + w, h);
    // A full-width shader (a fade, a killcam bar) covers the window; the
    // rest keep to the edge their span is nearest.
    let stretched = full_width(x + label_w, w);
    let edge = v.at(Anchor::of_span(x, x + label_w + w));
    let v = if stretched { v } else { &edge };
    if label_w > 0.0 {
        let (_, label_y) = place(e, now, label_w + w, tf.height);
        tf.draw(&label, (x, label_y), color, v, out);
    }
    let Some(material) = shader(cs, layout, e.get(f::SHADER)) else {
        return;
    };
    let x = x + label_w;
    let mut quad = v.quad_fill(x, y, w, h, color, material);
    if ty == 3 {
        quad.uvs = shader_uvs(e);
    }
    out.push(quad);
    if ty >= 8 {
        let ms = timer_ms(ty, e.get(f::TIME), now) as f32;
        let turn = match e.get(f::DURATION) {
            0 => ms / 60_000.0,
            d => ms / d as f32,
        };
        let deg = turn.fract() * 360.0;
        let (hw, hh) = (w / 2.0, h / 2.0);
        let corners = [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]];
        let needle = clock_needle(material);
        out.push(v.rotated((x + hw, y + hh), corners, deg, color, &needle));
    }
}

/// The part of its picture UO's `setShader` element shows (uo_cgame 0x3002a1d0): from 0 to
/// `SCOORD` and `TCOORD`, a negative s mirrored. 1.1 and 1.5 send neither: the whole.
fn shader_uvs(e: &HudElem) -> [[f32; 2]; 4] {
    if e.get(f::SCOORD) == 0 && e.get(f::TCOORD) == 0 {
        return HudQuad::UNIT_UVS;
    }
    // off the wire; past the limit no quad's texels can be told apart
    let coord = |n| fguard::clamp(fguard::finite(e.get_f32(n)), -4096.0, 4096.0);
    let (s, t) = (coord(f::SCOORD), coord(f::TCOORD));
    let (left, right) = if s < 0.0 { (-s, 0.0) } else { (0.0, s) };
    [[left, 0.0], [right, 0.0], [right, t], [left, t]]
}

/// The hand a clock element turns over its `material`.
pub fn clock_needle(material: &str) -> String {
    format!("{material}Needle")
}

/// The element's top-left: `x`/`y` after the move tween, less the alignment
/// share of its own `w` x `h`.
fn place(e: &HudElem, now: i32, w: f32, h: f32) -> (f32, f32) {
    let [x, y] = lerp(
        [e.get(f::FROM_X) as f32, e.get(f::FROM_Y) as f32],
        [e.get(f::X) as f32, e.get(f::Y) as f32],
        tween(e.get(f::MOVE_START_TIME), e.get(f::MOVE_TIME), now),
    );
    let share = |align: i32| match align {
        1 => 0.5,
        2 => 1.0,
        _ => 0.0,
    };
    (
        x - w * share(e.get(f::ALIGN_X)),
        y - h * share(e.get(f::ALIGN_Y)),
    )
}

/// How far `now` is into the `length` ms from `start`: 0 before them, 1 past them or without any.
/// Server times wrap the way retail's C ints do.
pub(crate) fn tween(start: i32, length: i32, now: i32) -> f32 {
    let since = now.wrapping_sub(start);
    if length <= 0 || since >= length {
        return 1.0;
    }
    since.max(0) as f32 / length as f32
}

pub(crate) fn lerp<const N: usize>(from: [f32; N], to: [f32; N], t: f32) -> [f32; N] {
    if t >= 1.0 {
        return to;
    }
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * t)
}

/// `fromColor` to `color`, each byte over 255.
pub(crate) fn fade(from: [u8; 4], to: [u8; 4], t: f32) -> [f32; 4] {
    let unit = |c: [u8; 4]| c.map(|b| f32::from(b) / 255.0);
    lerp(unit(from), unit(to), t)
}

/// `color.rgba` has red in the low byte and alpha in the high.
fn fade_color(e: &HudElem, now: i32) -> [f32; 4] {
    fade(
        e.get(f::FROM_COLOR).to_le_bytes(),
        e.get(f::COLOR).to_le_bytes(),
        tween(e.get(f::FADE_START_TIME), e.get(f::FADE_TIME), now),
    )
}

/// A localized-string configstring through the `[{command}]` pass
/// (`hud::bind_keys`); a key the table lacks shows bare.
fn localized(
    loc: &Localized,
    bound: &dyn Fn(&str) -> Option<String>,
    cs: &[String],
    index: usize,
) -> String {
    let key = cs.get(index).map(String::as_str).unwrap_or("");
    if key.is_empty() {
        return String::new();
    }
    let bare = key.strip_prefix('@').unwrap_or(key);
    super::bind_keys(loc.get(bare).unwrap_or(bare), bound)
}

/// `shaderIndex`'s material, or `None` (warned once per index) when its
/// configstring is empty.
fn shader<'a>(cs: &'a [String], layout: &CsLayout, index: i32) -> Option<&'a str> {
    let name = cs
        .get(layout.shaders() + index.max(0) as usize)
        .map(String::as_str)
        .unwrap_or("");
    if name.is_empty() {
        warn_once("shader", index);
        return None;
    }
    Some(name)
}

static WARNED: Mutex<BTreeSet<(&str, i32)>> = Mutex::new(BTreeSet::new());

fn warn_once(what: &'static str, index: i32) {
    let mut warned = WARNED.lock().unwrap_or_else(|p| p.into_inner());
    if warned.insert((what, index)) {
        log::warn!("hudelem: {what} index {index} has no configstring, element skipped");
    }
}

/// The ms a timer or clock element (types 4 to 9; CoD2's 7 to 12 less 3)
/// shows, never below 0.
pub(crate) fn timer_ms(ty: i32, time: i32, now: i32) -> i32 {
    let ms = match ty {
        4 => time.wrapping_sub(now).wrapping_add(999),
        6 => time.wrapping_sub(now).wrapping_add(99),
        8 => time.wrapping_sub(now),
        5 | 7 | 9 => now.wrapping_sub(time),
        _ => 0,
    };
    ms.max(0)
}

/// What a timer element (types 4 to 7) prints `now` against its `time`.
pub fn timer_text(ty: i32, time: i32, now: i32) -> String {
    let ms = timer_ms(ty, time, now);
    if ty >= 6 {
        let tenths = ms / 100;
        let (h, rest) = (tenths / 36_000, tenths % 36_000);
        let (m, s, t) = (rest / 600, rest % 600 / 10, rest % 10);
        return match h {
            0 => format!("{m}:{s:02}.{t}"),
            _ => format!("{h}:{m:02}:{s:02}.{t}"),
        };
    }
    let secs = ms / 1000;
    let (h, rest) = (secs / 3600, secs % 3600);
    match h {
        0 => format!("{}:{:02}", rest / 60, rest % 60),
        _ => format!("{h}:{:02}:{:02}", rest / 60, rest % 60),
    }
}

/// C's `%g` at its default precision of six significant digits.
pub fn format_g(v: f32) -> String {
    let v = v as f64;
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let sci = format!("{v:.5e}");
    let (mantissa, exp) = sci.split_once('e').expect("{:e} always has an exponent");
    let exp: i32 = exp.parse().expect("{:e} exponent is an integer");
    if !(-4..6).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", trim_fraction(mantissa), exp.abs());
    }
    trim_fraction(&format!("{v:.*}", (5 - exp) as usize)).to_string()
}

fn trim_fraction(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// A `label` holding `%s` takes the text in its place; any other label
/// prefixes it. Either alone prints as it is.
pub fn merge_label(label: &str, text: &str) -> String {
    if label.is_empty() || text.is_empty() {
        return format!("{label}{text}");
    }
    match label.find("%s") {
        Some(i) => format!("{}{text}{}", &label[..i], &label[i + 2..]),
        None => format!("{label}{text}"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hud::font::Glyph;
    use vcod_common::net::protocol::CS_LAYOUT_V1;

    /// Every glyph 8 wide and 10 tall at `glyph_scale` 3, so at the default
    /// slot's 0.25 a glyph advances 6 virtual units and stands 7.5 tall.
    pub(crate) fn test_font() -> Font {
        let g = Glyph {
            height: 10,
            width: 8,
            top: 10.0,
            bearing: 0.0,
            advance: 8.0,
            image_width: 8,
            image_height: 10,
            s: 0.0,
            t: 0.0,
            s2: 1.0,
            t2: 1.0,
            page: 0,
        };
        Font {
            size: 16,
            glyphs: vec![g; 256],
            glyph_scale: 3.0,
            line_advance: 30.0,
            max_height: 10,
            page: "fonts/test".into(),
            pages: vec!["fonts/test".into()],
            codes: &super::font::COLORS,
        }
    }

    pub(crate) fn test_fonts() -> UiFonts {
        UiFonts {
            small: test_font(),
            normal: test_font(),
            console: test_font(),
            big: test_font(),
            bold: test_font(),
            extra_big: test_font(),
            whole_hundredths: true,
        }
    }

    fn elem(fields: &[(usize, i32)]) -> HudElem {
        let mut e = HudElem::default();
        e.set(f::COLOR, -1);
        e.set_f32(f::FONT_SCALE, 1.0);
        for &(k, v) in fields {
            e.set(k, v);
        }
        e
    }

    fn cs_with(entries: &[(usize, &str)]) -> Vec<String> {
        let mut cs = vec![String::new(); 2048];
        for &(i, s) in entries {
            cs[i] = s.to_string();
        }
        cs
    }

    fn run(elems: &[HudElem], cs: &[String], now: i32, screen: (f32, f32)) -> Vec<HudQuad> {
        let fonts = test_fonts();
        let mut out = Vec::new();
        build(
            elems,
            cs,
            &vcod_common::net::protocol::CS_LAYOUT_V1,
            &Localized::default(),
            &|_| None,
            &fonts,
            now,
            &Virtual::new(screen),
            &mut out,
        );
        out
    }

    /// (min x, min y, max x, max y) over the glyph quads, shadows skipped.
    fn glyph_bounds(quads: &[HudQuad]) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for q in quads.iter().skip(1).step_by(2) {
            for [x, y] in q.verts {
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        }
        b
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn a_nan_sort_key_draws_every_element_once() {
        let keyed = |k: f32| {
            let mut e = elem(&[(f::TYPE, 1)]);
            e.set_f32(f::SORT, k);
            e
        };
        let mut keys = vec![6.0];
        keys.extend([5.0; 10]);
        keys.push(f32::NAN);
        keys.extend([1.0; 12]);
        keys.extend([f32::NAN, -0.0, 2.0, f32::NAN, 0.0].repeat(4));
        let elems: Vec<HudElem> = keys.iter().map(|&k| keyed(k)).collect();
        let mut drawn: Vec<*const HudElem> = (draw_order(&elems).into_iter())
            .map(std::ptr::from_ref)
            .collect();
        drawn.sort();
        let all: Vec<*const HudElem> = elems.iter().map(std::ptr::from_ref).collect();
        assert_eq!(drawn, all);
        run(&elems, &cs_with(&[]), 0, (640.0, 480.0));
    }

    #[test]
    fn text_centres_on_its_point_both_ways() {
        let cs = cs_with(&[(CS_LAYOUT_V1.localized() + 1, "HELLO")]);
        let e = elem(&[
            (f::TYPE, 1),
            (f::TEXT, 1),
            (f::X, 320),
            (f::Y, 240),
            (f::ALIGN_X, 1),
            (f::ALIGN_Y, 1),
        ]);
        // Five glyphs of 6 make 30 wide. 7.5 tall counts as 7, so they stand on 243.5.
        let b = glyph_bounds(&run(&[e], &cs, 0, (640.0, 480.0)));
        assert!(close(b[0], 305.0) && close(b[2], 335.0), "{b:?}");
        assert!(close(b[1], 236.0) && close(b[3], 243.5), "{b:?}");
        // 37.5 wide counts as 37, 9.375 tall as 9.
        let mut large = e;
        large.set_f32(f::FONT_SCALE, 1.25);
        let b = glyph_bounds(&run(&[large], &cs, 0, (640.0, 480.0)));
        assert!(close(b[0], 301.5) && close(b[2], 339.0), "{b:?}");
        assert!(close(b[1], 235.125) && close(b[3], 244.5), "{b:?}");

        // A 16:9 window twice as tall: scaled by 2 and centred.
        let b = glyph_bounds(&run(&[e], &cs, 0, (1706.0, 960.0)));
        let x0 = (1706.0 - 1280.0) / 2.0;
        assert!(close(b[0], x0 + 610.0) && close(b[2], x0 + 670.0), "{b:?}");
    }

    #[test]
    fn a_fixed_slot_centres_each_glyph_in_its_cell() {
        let cs = cs_with(&[(CS_LAYOUT_V1.localized() + 1, "^1AB")]);
        let fixed = |font: i32| {
            elem(&[
                (f::TYPE, 1),
                (f::TEXT, 1),
                (f::FONT, font),
                (f::X, 320),
                (f::ALIGN_X, 1),
            ])
        };
        // bigfixed: two 16-wide cells from 304. A glyph advances 8
        // design units at 1/3 x 3, so 8 virtual, centred in its cell.
        let out = run(&[fixed(1)], &cs, 0, (640.0, 480.0));
        let glyphs: Vec<f32> = out
            .iter()
            .skip(1)
            .step_by(2)
            .map(|q| q.verts[0][0])
            .collect();
        assert_eq!(glyphs, [308.0, 324.0]);
        // smallfixed: 8-wide cells, the glyph filling each.
        let out = run(&[fixed(2)], &cs, 0, (640.0, 480.0));
        let glyphs: Vec<f32> = out
            .iter()
            .skip(1)
            .step_by(2)
            .map(|q| q.verts[0][0])
            .collect();
        assert_eq!(glyphs, [312.0, 320.0]);
    }

    #[test]
    fn the_ui_picks_a_font_by_slot_and_drawn_size() {
        let mut fonts = test_fonts();
        for (font, size) in [
            (&mut fonts.small, 12),
            (&mut fonts.normal, 16),
            (&mut fonts.console, 18),
            (&mut fonts.big, 24),
            (&mut fonts.bold, 30),
            (&mut fonts.extra_big, 32),
        ] {
            font.size = size;
        }
        let size = |slot, scale, h| fonts.pick(slot, scale, h).size;
        // The default slot at fontScale 1 is 0.25: small at 480 lines.
        assert_eq!(size(Slot::Default, 0.25, 480.0), 12);
        assert_eq!(size(Slot::Default, 0.25, 720.0), 16);
        assert_eq!(size(Slot::Default, 0.25, 768.0), 24);
        assert_eq!(size(Slot::Default, 0.25, 1080.0), 32);
        // bigfixed tops out at the bold font; smallfixed is always the console's.
        assert_eq!(size(Slot::BigFixed, 1.0 / 3.0, 480.0), 16);
        assert_eq!(size(Slot::BigFixed, 1.0 / 3.0, 1080.0), 30);
        assert_eq!(size(Slot::BigFixed, 0.2, 480.0), 12);
        assert_eq!(size(Slot::SmallFixed, 1.0 / 3.0, 1080.0), 18);
        assert_eq!(size(Slot::Default, 0.208_333_33, 600.0), 16, "the chat");
        // The follow line at 590 lines: 0.256 of the scale as it is, 0.246 of its hundredths.
        let follow = |fonts: &UiFonts| fonts.pick(Slot::Default, 0.208_333_33, 590.0).size;
        assert_eq!(follow(&fonts), 12, "CoD1");
        fonts.whole_hundredths = false;
        assert_eq!(follow(&fonts), 16, "CoD2");
        // 0.25 of `ui_smallFont` and an ulp
        let footer = fonts.pick(Slot::Default, 0.2, 600.0).size;
        assert_eq!(footer, 16, "CoD2's board footer");
    }

    #[test]
    fn shader_element_fills_its_rect() {
        let cs = cs_with(&[(CS_LAYOUT_V1.shaders() + 5, "white")]);
        let e = elem(&[
            (f::TYPE, 3),
            (f::SHADER, 5),
            (f::X, 100),
            (f::Y, 50),
            (f::WIDTH, 64),
            (f::HEIGHT, 32),
        ]);
        let out = run(&[e], &cs, 0, (1280.0, 960.0));
        assert_eq!(out.len(), 1);
        assert_eq!(&*out[0].texture, "white");
        assert_eq!(
            out[0].verts,
            [
                [200.0, 100.0],
                [328.0, 100.0],
                [328.0, 164.0],
                [200.0, 164.0]
            ]
        );
        // left, right and lower coordinate; 1.1 and 1.5 send none
        let limit = 4096.0;
        for (ty, s, t, want) in [
            (3, 0.0, 0.0, [0.0, 1.0, 1.0]),
            (3, 1.0, 1.0, [0.0, 1.0, 1.0]),
            (3, 1.0, 0.25, [0.0, 1.0, 0.25]),
            (3, -0.5, 1.0, [0.5, 0.0, 1.0]),
            (3, f32::MAX, f32::NEG_INFINITY, [0.0, limit, 0.0]),
            (3, f32::NAN, f32::MIN, [0.0, 0.0, -limit]),
            (8, 1.0, 0.25, [0.0, 1.0, 1.0]),
        ] {
            let mut e = e;
            e.set(f::TYPE, ty);
            e.set_f32(f::SCOORD, s);
            e.set_f32(f::TCOORD, t);
            let uvs = run(&[e], &cs, 0, (1280.0, 960.0))[0].uvs;
            let [l, r, b] = want;
            assert_eq!(uvs, [[l, 0.0], [r, 0.0], [r, b], [l, b]], "{ty} {s} {t}");
        }
    }

    #[test]
    fn a_shader_shorter_than_its_font_aligns_by_its_own_height() {
        let cs = cs_with(&[(CS_LAYOUT_V1.shaders() + 5, "white")]);
        let e = elem(&[
            (f::TYPE, 3),
            (f::SHADER, 5),
            (f::FONT, 1),
            (f::Y, 100),
            (f::ALIGN_Y, 2),
            (f::WIDTH, 64),
            (f::HEIGHT, 4),
        ]);
        let q = &run(&[e], &cs, 0, (640.0, 480.0))[0];
        assert_eq!((q.verts[0][1], q.verts[2][1]), (96.0, 100.0));
    }

    #[test]
    fn a_shader_label_leads_it_inside_the_aligned_box() {
        let cs = cs_with(&[
            (CS_LAYOUT_V1.shaders() + 5, "white"),
            (CS_LAYOUT_V1.localized() + 2, "AB"),
        ]);
        let e = elem(&[
            (f::TYPE, 3),
            (f::SHADER, 5),
            (f::LABEL, 2),
            (f::X, 100),
            (f::Y, 50),
            (f::ALIGN_X, 2),
            (f::WIDTH, 20),
            (f::HEIGHT, 20),
        ]);
        let out = run(&[e], &cs, 0, (640.0, 480.0));
        // Two glyphs of 6: the label spans 68..80 and the shader 80..100.
        let label = glyph_bounds(&out[..4]);
        assert!(close(label[0], 68.0) && close(label[2], 80.0), "{label:?}");
        let shader = out.last().expect("shader");
        assert_eq!((shader.verts[0][0], shader.verts[1][0]), (80.0, 100.0));
    }

    #[test]
    fn empty_shader_configstring_skips_the_element() {
        let cs = cs_with(&[]);
        let e = elem(&[(f::TYPE, 3), (f::SHADER, 9), (f::WIDTH, 8), (f::HEIGHT, 8)]);
        assert!(run(&[e, e], &cs, 0, (640.0, 480.0)).is_empty());
    }

    /// Retail's ints wrap.
    #[test]
    fn timers_and_tweens_wrap_at_the_i32_limits() {
        assert_eq!(timer_ms(4, i32::MAX, i32::MIN), 998);
        assert_eq!(timer_ms(5, i32::MIN, i32::MAX), 0);
        assert_eq!(timer_ms(8, i32::MIN, i32::MAX), 1);
        assert_eq!(tween(i32::MAX, 100, i32::MIN), 0.01);
        assert_eq!(tween(i32::MIN, 100, i32::MAX), 0.0);
    }

    #[test]
    fn countdown_reads_whole_seconds_and_stops_at_zero() {
        let now = 100_000;
        assert_eq!(timer_text(4, now + 65_000, now), "1:05");
        assert_eq!(timer_text(4, now - 3_000, now), "0:00");
        assert_eq!(timer_text(5, now - 3_723_000, now), "1:02:03");
        assert_eq!(timer_text(6, now + 1_250, now), "0:01.3");
        assert_eq!(timer_text(7, now + 10, now), "0:00.0");
    }

    #[test]
    fn progress_bar_scale_tween_is_halfway_at_half_time() {
        let cs = cs_with(&[(CS_LAYOUT_V1.shaders() + 2, "white")]);
        let bar = |from_w: i32| {
            elem(&[
                (f::TYPE, 3),
                (f::SHADER, 2),
                (f::WIDTH, 192),
                (f::HEIGHT, 8),
                (f::FROM_WIDTH, from_w),
                (f::FROM_HEIGHT, 8),
                (f::SCALE_START_TIME, 9_000),
                (f::SCALE_TIME, 2_000),
            ])
        };
        let width = |q: &HudQuad| q.verts[1][0] - q.verts[0][0];
        assert!(close(
            width(&run(&[bar(32)], &cs, 10_000, (640.0, 480.0))[0]),
            112.0
        ));
        // A zero width reads as the font's height, 7 here, so the stock
        // `setShader("white", 0, 8)` bar starts there.
        let w = width(&run(&[bar(0)], &cs, 10_000, (640.0, 480.0))[0]);
        assert!(close(w, (7.0 + 192.0) / 2.0), "{w}");
        // Past the tween: the target width.
        assert!(close(
            width(&run(&[bar(0)], &cs, 12_000, (640.0, 480.0))[0]),
            192.0
        ));
    }

    #[test]
    fn fade_tween_is_halfway_at_half_time() {
        let cs = cs_with(&[(CS_LAYOUT_V1.shaders() + 2, "white")]);
        let e = elem(&[
            (f::TYPE, 3),
            (f::SHADER, 2),
            (f::WIDTH, 8),
            (f::HEIGHT, 8),
            (f::FROM_COLOR, 0),
            (f::FADE_START_TIME, 1_000),
            (f::FADE_TIME, 1_000),
        ]);
        let rgba = run(&[e], &cs, 1_500, (640.0, 480.0))[0].rgba;
        assert!(rgba.iter().all(|c| close(*c, 127.5 / 255.0)), "{rgba:?}");
        let rgba = run(&[e], &cs, 2_000, (640.0, 480.0))[0].rgba;
        assert_eq!(rgba, [1.0; 4]);
    }

    #[test]
    fn alpha_is_the_high_byte() {
        let colour = |rgba: u32| fade_color(&elem(&[(f::COLOR, rgba as i32)]), 0);
        assert_eq!(colour(0x80FF_0000), [0.0, 0.0, 1.0, 128.0 / 255.0]);
        assert_eq!(colour(0x0000_00FF), [1.0, 0.0, 0.0, 0.0]);
    }

    /// The killcam: the round clock is archived, its bars and lines are not, and all have `sort` 0.
    #[test]
    fn elements_of_one_sort_draw_as_retails_qsort_leaves_them() {
        let cs = cs_with(&[
            (CS_LAYOUT_V1.shaders() + 1, "a"),
            (CS_LAYOUT_V1.shaders() + 2, "b"),
            (CS_LAYOUT_V1.shaders() + 3, "c"),
        ]);
        let sh = |shader: i32, sort: f32| {
            let mut e = elem(&[
                (f::TYPE, 3),
                (f::SHADER, shader),
                (f::WIDTH, 8),
                (f::HEIGHT, 8),
            ]);
            e.set_f32(f::SORT, sort);
            e
        };
        // Archived `a`, then current `b` and `c`.
        for (sort, want, case) in [
            ([0.0; 3], ["b", "c", "a"], "the clock over the bars"),
            ([1.0, 0.0, 1.0], ["b", "c", "a"], "b below"),
            ([0.0, 1.0, 1.0], ["a", "c", "b"], "a below"),
        ] {
            let elems = [sh(1, sort[0]), sh(2, sort[1]), sh(3, sort[2])];
            let out = run(&elems, &cs, 0, (640.0, 480.0));
            let order: Vec<&str> = out.iter().map(|q| &*q.texture).collect();
            assert_eq!(order, want, "{case}");
        }
    }

    #[test]
    fn value_prints_like_percent_g() {
        assert_eq!(format_g(5.0), "5");
        assert_eq!(format_g(0.5), "0.5");
        assert_eq!(format_g(-12.25), "-12.25");
        assert_eq!(format_g(100.0), "100");
        assert_eq!(format_g(1_234_567.0), "1.23457e+06");
        assert_eq!(format_g(0.0001), "0.0001");
        assert_eq!(format_g(0.00001), "1e-05");
        assert_eq!(format_g(0.0), "0");
    }

    #[test]
    fn label_substitutes_or_prefixes() {
        assert_eq!(merge_label("Time: %s left", "1:00"), "Time: 1:00 left");
        assert_eq!(merge_label("Score: ", "5"), "Score: 5");
        assert_eq!(merge_label("", "5"), "5");
        assert_eq!(merge_label("Score: %s", ""), "Score: %s");
    }

    #[test]
    fn a_wide_window_centres_the_grid_and_anchors_the_edges() {
        let v = Virtual::new((2520.0, 1080.0));
        assert!(close(v.scale, 2.25) && close(v.x0, 540.0) && v.y0 == 0.0);
        assert_eq!(v.point(0.0, 0.0), [540.0, 0.0]);
        assert_eq!(v.left().point(0.0, 480.0), [0.0, 1080.0]);
        assert_eq!(v.right().point(640.0, 0.0), [2520.0, 0.0]);
        assert_eq!(v.at(Anchor::Centre).point(320.0, 0.0), [1260.0, 0.0]);
        let boxed = v.boxed();
        assert_eq!(boxed.left().point(0.0, 0.0), [540.0, 0.0]);
        assert_eq!(boxed.right().point(640.0, 0.0), [1980.0, 0.0]);
        // A 5:4 window letterboxes: scaled by the width, centred down.
        let v = Virtual::new((1280.0, 1024.0));
        assert!(close(v.scale, 2.0) && v.x0 == 0.0 && close(v.y0, 32.0));
        assert_eq!(v.left().point(0.0, 0.0), [0.0, 32.0]);
        assert_eq!(v.screen(), (1280.0, 1024.0));
    }

    #[test]
    fn the_cursor_maps_through_the_box_and_clamps_to_it() {
        let v = Virtual::new((1920.0, 1080.0));
        assert_eq!(v.grid_point(960.0, 540.0), [320.0, 240.0]);
        assert_eq!(v.grid_point(240.0, 0.0), [0.0, 0.0]);
        assert_eq!(v.grid_point(10.0, 1080.0), [0.0, 480.0], "left of the box");
        assert_eq!(v.grid_point(1910.0, 2.25), [640.0, 1.0]);
        for (px, py) in [(500.0, 100.0), (1500.0, 900.0)] {
            let [x, y] = v.grid_point(px, py);
            let [bx, by] = v.point(x, y);
            assert!(close(bx, px) && close(by, py));
        }
    }

    #[test]
    fn a_span_anchors_by_its_middle_third() {
        assert_eq!(Anchor::of_span(6.0, 120.0), Anchor::Left);
        assert_eq!(
            Anchor::of_span(192.0, 448.0),
            Anchor::Centre,
            "a progress bar"
        );
        assert_eq!(Anchor::of_span(505.0, 635.0), Anchor::Right);
        assert_eq!(Anchor::of_span(0.0, 640.0), Anchor::Centre);
    }

    #[test]
    fn hud_elems_stretch_full_width_and_keep_to_their_edge() {
        let cs = cs_with(&[
            (CS_LAYOUT_V1.shaders() + 1, "black"),
            (CS_LAYOUT_V1.localized() + 1, "9"),
        ]);
        let bar = elem(&[
            (f::TYPE, 3),
            (f::SHADER, 1),
            (f::WIDTH, 640),
            (f::HEIGHT, 50),
        ]);
        let out = run(&[bar], &cs, 0, (2520.0, 1080.0));
        assert_eq!(out[0].verts[0], [0.0, 0.0]);
        assert_eq!(out[0].verts[2], [2520.0, 112.5]);
        let clock = elem(&[(f::TYPE, 1), (f::TEXT, 1), (f::X, 520), (f::Y, 100)]);
        let b = glyph_bounds(&run(&[clock], &cs, 0, (2520.0, 1080.0)));
        assert!(close(b[0], 540.0 * 2.0 + 520.0 * 2.25), "{b:?}");
        let progress = elem(&[
            (f::TYPE, 3),
            (f::SHADER, 1),
            (f::X, 192),
            (f::WIDTH, 256),
            (f::HEIGHT, 8),
        ]);
        let out = run(&[progress], &cs, 0, (2520.0, 1080.0));
        assert_eq!(out[0].verts[0][0], 540.0 + 192.0 * 2.25);
    }
}
