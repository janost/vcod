//! Q3-style bitmap font loader and CPU text layout for the HUD.
//! File layout: docs/research/cod11-hud-protocol.md, section 6. A glyph's
//! quad top sits `top` (+8) above the baseline, so descenders hang below it.

use super::HudQuad;
use super::hudelem::{Virtual, grid_yscale};
use std::sync::Arc;
use vcod_common::asset_source::AssetSource;
use vcod_common::bytes::{f32_at, i32_at};
use vcod_common::fguard;
use vcod_common::pk3::Pk3Fs;

/// One 80-byte glyph record (doc section 6).
#[derive(Debug, Clone, Copy)]
pub struct Glyph {
    /// +0, px.
    pub height: i32,
    /// +4, px. Q3's `top` slot; not a vertical bearing.
    #[allow(dead_code)]
    pub width: i32,
    /// +8, baseline to glyph top, px. `height - top` is the descent.
    pub top: f32,
    /// +12, horizontal bearing, design units.
    pub bearing: f32,
    /// +16, horizontal advance, design units.
    pub advance: f32,
    pub image_width: i32,
    pub image_height: i32,
    pub s: f32,
    pub t: f32,
    pub s2: f32,
    pub t2: f32,
    /// Index into [`Font::pages`]: the 24, 30 and 32 point atlases span
    /// several images, named per glyph at +48.
    pub page: u8,
}

pub struct Font {
    /// Requested point size; the cap height in window px at `scale == 1.0`.
    pub size: u32,
    pub glyphs: Vec<Glyph>, // 256 entries, indexed by byte
    pub glyph_scale: f32,
    /// Newline advance, design units (the second header float).
    pub line_advance: f32,
    /// Max `height` over 0x20..=0x7e: a line's baseline sits this far below its
    /// top-left y.
    pub max_height: i32,
    pub page: Arc<str>, // "fonts/fontImage_0_<size>"
    /// Every atlas image the glyphs use, [`Font::page`] first.
    pub pages: Vec<Arc<str>>,
    /// The game's `^0`..`^7`.
    pub codes: &'static [[f32; 4]; 8],
}

impl Font {
    /// Design units to window px, so the tallest printable glyph is `size` px
    /// at `scale == 1.0`. Raw `glyph_scale` alone renders about 3x too big.
    pub fn unit_scale(&self) -> f32 {
        self.size as f32 / (self.max_height as f32 * self.glyph_scale)
    }

    /// How far [`layout`] puts the baseline under the text's top, for text at `scale`.
    pub fn ascent(&self, scale: f32) -> f32 {
        self.max_height as f32 * self.glyph_scale * self.unit_scale() * scale
    }

    /// The atlas image `g` sits on.
    pub fn glyph_page(&self, g: &Glyph) -> &Arc<str> {
        self.pages.get(g.page as usize).unwrap_or(&self.page)
    }

    /// Line spacing in window px at `scale`.
    pub fn line_height(&self, scale: f32) -> f32 {
        self.line_advance * self.unit_scale() * scale
    }
}

const RECORD_SIZE: usize = 80;
const GLYPH_COUNT: usize = 256;
const GLYPH_BLOCK: usize = RECORD_SIZE * GLYPH_COUNT; // 20480
const FILE_SIZE: usize = GLYPH_BLOCK + 4 + 4 + 64; // 20552

pub fn parse_font_dat(bytes: &[u8], size: u32) -> Result<Font, String> {
    if bytes.len() != FILE_SIZE {
        return Err(format!(
            "bad fontImage_{size}.dat: {} bytes (want {FILE_SIZE})",
            bytes.len()
        ));
    }

    let mut pages: Vec<Arc<str>> = vec![format!("fonts/fontImage_0_{size}").into()];
    let mut glyphs = Vec::with_capacity(GLYPH_COUNT);
    for i in 0..GLYPH_COUNT {
        let o = i * RECORD_SIZE;
        let name = &bytes[o + 48..o + 80];
        let name =
            vcod_common::text::latin1(&name[..name.iter().position(|&b| b == 0).unwrap_or(32)]);
        let name = name.trim_end_matches(".tga");
        let page = if name.is_empty() {
            0
        } else {
            match pages.iter().position(|p| p.eq_ignore_ascii_case(name)) {
                Some(p) => p,
                None => {
                    pages.push(name.into());
                    pages.len() - 1
                }
            }
        };
        let page = u8::try_from(page)
            .map_err(|_| format!("bad fontImage_{size}.dat: more than 256 pages"))?;
        glyphs.push(Glyph {
            height: i32_at(bytes, o),
            width: i32_at(bytes, o + 4),
            top: f32_at(bytes, o + 8),
            bearing: f32_at(bytes, o + 12),
            advance: f32_at(bytes, o + 16),
            image_width: i32_at(bytes, o + 20),
            image_height: i32_at(bytes, o + 24),
            s: f32_at(bytes, o + 28),
            t: f32_at(bytes, o + 32),
            s2: f32_at(bytes, o + 36),
            t2: f32_at(bytes, o + 40),
            // +44 glyph handle: skipped.
            page,
        });
    }

    // `unit_scale` divides by both, so they are kept positive as `to_font`
    // keeps CoD4's; a broken scale takes Q3's `48 / pointSize`.
    let glyph_scale = Some(f32_at(bytes, GLYPH_BLOCK))
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(48.0 / size.max(1) as f32);
    let line_advance = f32_at(bytes, GLYPH_BLOCK + 4);
    let max_height = (0x20u8..=0x7e)
        .map(|b| glyphs[b as usize].height)
        .max()
        .unwrap_or(0)
        .max(1);

    Ok(Font {
        size,
        glyphs,
        glyph_scale,
        line_advance,
        max_height,
        page: pages[0].clone(),
        pages,
        codes: &COLORS,
    })
}

pub fn load_font(fs: &dyn AssetSource, size: u32) -> Result<Font, String> {
    if fs.game().uses_iwds() {
        return load_cod2_font(fs, size);
    }
    let name = format!("fonts/fontImage_{size}.dat");
    let bytes = fs.read(&name).ok_or_else(|| format!("missing {name}"))?;
    parse_font_dat(&bytes, size)
}

fn load_cod2_font(fs: &dyn AssetSource, size: u32) -> Result<Font, String> {
    let name =
        vcod_cod2::font::name_for_size(size).ok_or(format!("no CoD2 font of size {size}"))?;
    let bytes = fs.read(name).ok_or_else(|| format!("missing {name}"))?;
    let f = vcod_cod2::font::parse(&bytes).map_err(|e| format!("{name}: {e:#}"))?;
    Ok(cod2_font(&f, size))
}

fn cod2_font(f: &vcod_cod2::font::Font, size: u32) -> Font {
    let glyphs: Vec<Glyph> = (0..GLYPH_COUNT as u32)
        .map(|b| {
            let g = f.glyph(b);
            Glyph {
                height: i32::from(g.pixel_height),
                width: i32::from(g.pixel_width),
                top: -f32::from(g.y0),
                bearing: f32::from(g.x0),
                advance: f32::from(g.dx),
                image_width: i32::from(g.pixel_width),
                image_height: i32::from(g.pixel_height),
                s: g.s0,
                t: g.t0,
                s2: g.s1,
                t2: g.t1,
                page: 0,
            }
        })
        .collect();
    iw_font(glyphs, f.pixel_height, f.material.as_str().into(), size)
}

/// A CoD2 or CoD4 font: glyph pixels scaled by `48 / pixel_height` (`R_NormalizedTextScale`),
/// `max_height` the tallest ascent, so a caller's top-of-text gives retail's baseline
/// (docs/research/cod2-fonts-menus.md).
pub(crate) fn iw_font(glyphs: Vec<Glyph>, pixel_height: i32, page: Arc<str>, size: u32) -> Font {
    let max_height = (0x20u8..=0x7e)
        .map(|b| glyphs[b as usize].top as i32)
        .max()
        .unwrap_or(0)
        .max(1);
    let glyph_scale = 48.0 / pixel_height.max(1) as f32;
    Font {
        size,
        glyphs,
        glyph_scale,
        line_advance: pixel_height as f32 * glyph_scale,
        max_height,
        page: page.clone(),
        pages: vec![page],
        codes: &COLORS,
    }
}

/// The six fonts `ui_mp/main.menu`'s `assetGlobalDef` registers, which the
/// UI module hands the renderer by handle and scale
/// (docs/research/cod11-hud-protocol.md, section 8, "Font slots").
pub struct UiFonts {
    pub small: Font,
    pub normal: Font,
    pub console: Font,
    pub big: Font,
    pub bold: Font,
    pub extra_big: Font,
    /// CoD1's refimport hook hands the scale over as whole hundredths; CoD2's
    /// `UI_GetFontHandle` reads it as it is.
    pub whole_hundredths: bool,
}

/// `ui_smallFont`, `ui_bigFont` and `ui_extraBigFont` at their defaults.
const UI_SMALL_FONT: f32 = 0.25;
const UI_BIG_FONT: f32 = 0.4;
const UI_EXTRA_BIG_FONT: f32 = 0.55;

/// A hudelem `font` slot: 0 `default`, 1 `bigfixed`, 2 `smallfixed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Default,
    BigFixed,
    SmallFixed,
}

impl UiFonts {
    pub fn load(fs: &dyn AssetSource) -> Result<UiFonts, String> {
        Ok(UiFonts {
            small: load_font(fs, 12)?,
            normal: load_font(fs, 16)?,
            console: load_font(fs, 18)?,
            big: load_font(fs, 24)?,
            bold: load_font(fs, 30)?,
            extra_big: load_font(fs, 32)?,
            whole_hundredths: !fs.game().uses_iwds(),
        })
    }

    /// The atlas images of every font.
    pub fn pages(&self) -> impl Iterator<Item = &Arc<str>> {
        [
            &self.small,
            &self.normal,
            &self.console,
            &self.big,
            &self.bold,
            &self.extra_big,
        ]
        .into_iter()
        .flat_map(|f| &f.pages)
    }

    /// The font the UI module picks for `slot` drawn at retail text `scale`
    /// on a screen `screen_h` pixels tall, read against its height over 480.
    pub fn pick(&self, slot: Slot, scale: f32, screen_h: f32) -> &Font {
        let yscale = grid_yscale(screen_h);
        // A scale of 0.2 at 600 lines lands a hair over `ui_smallFont`.
        let s = match self.whole_hundredths {
            // Floats multiplied as the x87 does (ui_mp_x86.dll 0x40007782, 0x4000d355, 0x40007a04).
            true => {
                let hundredths = (f64::from(scale) * 100.0).trunc();
                let scale = (hundredths * f64::from(0.01_f32)) as f32;
                f64::from(scale) * f64::from(yscale)
            }
            false => f64::from(scale * yscale),
        };
        let [small, big, extra_big] =
            [UI_SMALL_FONT, UI_BIG_FONT, UI_EXTRA_BIG_FONT].map(f64::from);
        match slot {
            Slot::SmallFixed => &self.console,
            Slot::BigFixed if s <= small => &self.small,
            Slot::BigFixed if s < big => &self.normal,
            Slot::BigFixed => &self.bold,
            Slot::Default if s <= small => &self.small,
            Slot::Default if s >= extra_big => &self.extra_big,
            Slot::Default if s >= big => &self.big,
            Slot::Default => &self.normal,
        }
    }
}

/// CoD1's and CoD2's `^0`..`^7` (CoDMP.exe 0x4d7f13, doc section 7; cod2-fonts-menus.md 1.1). `^7`
/// restores the caller's colour; 1.5 and UO add `^8` and `^9` ([`set_team_colours`]).
pub const COLORS: [[f32; 4]; 8] = [
    [0.0, 0.0, 0.0, 1.0], // ^0 black
    [1.0, 0.0, 0.0, 1.0], // ^1 red
    [0.0, 1.0, 0.0, 1.0], // ^2 green
    [1.0, 1.0, 0.0, 1.0], // ^3 yellow
    [0.0, 0.0, 1.0, 1.0], // ^4 blue
    [0.0, 1.0, 1.0, 1.0], // ^5 cyan
    [1.0, 0.0, 1.0, 1.0], // ^6 magenta
    [1.0, 1.0, 1.0, 1.0], // ^7 white; the renderer restores the caller's colour instead
];

/// CoD4's (`iw3mp.exe` 0x6bdf78 and 0x700bc0, cod4-hud.md 4.1).
pub const COD4_COLORS: [[f32; 4]; 8] = {
    let mut c = COLORS;
    c[1] = [1.0, 0.36, 0.36, 1.0];
    c[6] = [1.0, 0.36, 1.0, 1.0];
    c
};

thread_local! {
    /// `^8` and `^9`'s colours, `None` while the codes are literal (1.1).
    /// Retail keeps them in two globals the client frame refreshes; vcod's
    /// HUD build does ([`set_team_colours`]).
    static TEAM_COLOURS: std::cell::Cell<Option<[[f32; 3]; 2]>> =
        const { std::cell::Cell::new(None) };
}

/// `^8` and `^9` off `g_TeamColor_Allies` and `g_TeamColor_Axis` (CoDMP.exe 1.5 0x405440,
/// UO 0x405cb0), white when unset; a component the scan stops before keeps its last
/// value. Without `team_codes` they stay literal (cod11-hud-protocol.md 7).
pub fn set_team_colours(team_codes: bool, cvar: &dyn Fn(&str) -> Option<String>) {
    let next = team_codes.then(|| {
        let last = TEAM_COLOURS.get().unwrap_or([[1.0; 3]; 2]);
        let read = |name: &str, mut c: [f32; 3]| {
            match cvar(name).filter(|s| !s.is_empty()) {
                Some(s) => {
                    let floats = s
                        .split_whitespace()
                        .map_while(|f| f.parse::<f32>().ok().filter(|f| f.is_finite()));
                    for (slot, f) in c.iter_mut().zip(floats) {
                        *slot = f;
                    }
                }
                None => c = [1.0; 3],
            }
            c.map(|v| fguard::clamp(v, 0.0, 1.0))
        };
        [
            read("g_TeamColor_Allies", last[0]),
            read("g_TeamColor_Axis", last[1]),
        ]
    });
    TEAM_COLOURS.set(next);
}

/// The front end's codes: the install's exe decides, so a 1.1 install leaves
/// `^8` and `^9` literal whatever the last game spoke. The colours are the
/// client's cvars (cod11-hud-protocol.md 7).
pub fn set_front_end_colours(fs: &Pk3Fs, cvar: &dyn Fn(&str) -> Option<String>) {
    let install = vcod_common::net::protocol::install_protocol(fs);
    set_team_colours(install.team_colour_codes, cvar);
}

/// Whether `^d` is a colour code: `0`..`7`, and on 1.5 and UO `8` and `9`
/// too, for the renderer, the console and message writers and the chat
/// wrap alike (cod11-chat.md 3.3).
pub fn is_colour_code(d: char) -> bool {
    match d {
        '0'..='7' => true,
        '8' | '9' => TEAM_COLOURS.get().is_some(),
        _ => false,
    }
}

/// A text's visible characters, its colour codes skipped. `^^`, a lone `^` and a code
/// [`is_colour_code`] refuses are literal (doc section 7).
struct Visible<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    /// The digit of the last code passed.
    code: Option<char>,
}

fn visible(text: &str) -> Visible<'_> {
    Visible {
        chars: text.chars().peekable(),
        code: None,
    }
}

impl Iterator for Visible<'_> {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        loop {
            let c = self.chars.next()?;
            if c == '^'
                && let Some(&d) = self.chars.peek()
            {
                if is_colour_code(d) {
                    self.chars.next();
                    self.code = Some(d);
                    continue;
                }
                if d == '^' {
                    self.chars.next();
                }
            }
            return Some(c);
        }
    }
}

/// The visible characters of `text`, each in the colour of `font`'s code before it at `default`'s
/// alpha.
pub fn coloured(
    font: &Font,
    text: &str,
    default: [f32; 4],
) -> impl Iterator<Item = (char, [f32; 4])> {
    let codes = font.codes;
    let team = TEAM_COLOURS.get();
    let mut chars = visible(text);
    std::iter::from_fn(move || {
        let c = chars.next()?;
        let rgb = match (chars.code, team) {
            (None | Some('7'), _) => return Some((c, default)),
            (Some('8'), Some(t)) => t[0],
            (Some('9'), Some(t)) => t[1],
            (Some(d), _) => {
                let [r, g, b, _] = codes[d as usize - '0' as usize];
                [r, g, b]
            }
        };
        Some((c, [rgb[0], rgb[1], rgb[2], default[3]]))
    })
}

/// Width of `text`'s widest row in window px at `scale`, colour codes excluded.
pub fn measure(font: &Font, text: &str, scale: f32) -> f32 {
    widest_row(font, text, font.glyph_scale * font.unit_scale() * scale)
}

/// `UI_TextWidth` on the 640 grid before its truncation, for CoD2 and CoD4: the row's texels, an
/// int, times `R_NormalizedTextScale` in one product (cod2-fonts-menus.md 1.3).
pub fn text_units(font: &Font, text: &str, scale: f32) -> f32 {
    on_grid(font, widest_row(font, text, 1.0), scale)
}

fn on_grid(font: &Font, texels: f32, scale: f32) -> f32 {
    let pixel_height = (48.0 / font.glyph_scale).round();
    texels * (48.0 * scale / pixel_height)
}

/// `s` units to a texel.
fn widest_row(font: &Font, text: &str, s: f32) -> f32 {
    let (mut widest, mut row) = (0.0f32, 0.0);
    for c in visible(text) {
        row = match c {
            '\n' | '\r' => 0.0,
            _ => row + font.glyphs[glyph_index(c)].advance * s,
        };
        widest = widest.max(row);
    }
    widest
}

/// Every game's renderer takes the pen `(cursor, y)` back to `left` on `\n` and `\r`, on `\n` a
/// row down too (CoDMP.exe 0x4d7f74, gfx_d3d_mp_x86_s.dll 0x10032ae7, iw3mp.exe 0x61449b).
pub(crate) fn line_end(font: &Font, c: char, scale: f32, left: f32, pen: &mut [f32; 2]) -> bool {
    if c == '\n' {
        pen[1] += font.line_height(scale);
    }
    let ends = matches!(c, '\n' | '\r');
    if ends {
        pen[0] = left;
    }
    ends
}

/// Every prefix of `text` by its end in bytes, with the [`measure`] of it.
pub fn prefix_widths(font: &Font, text: &str, scale: f32) -> impl Iterator<Item = (usize, f32)> {
    let s = font.glyph_scale * font.unit_scale() * scale;
    prefix_sums(text, move |c| font.glyphs[glyph_index(c)].advance * s)
}

/// [`prefix_widths`] in [`trap_width`]s, or `exact` in whole [`text_units`].
pub fn prefix_units(
    font: &Font,
    text: &str,
    scale: f32,
    exact: bool,
) -> impl Iterator<Item = (usize, f32)> {
    let advance = move |c| match exact {
        false => trap_advance(font, c),
        true => font.glyphs[glyph_index(c)].advance,
    };
    prefix_sums(text, advance).map(move |(end, texels)| {
        let width = match exact {
            false => trap_units(font, texels, scale),
            true => on_grid(font, texels, scale).trunc(),
        };
        (end, width)
    })
}

/// Every prefix of `text` by its end in bytes, with its widest row's sum of `advance`.
fn prefix_sums(text: &str, advance: impl Fn(char) -> f32) -> impl Iterator<Item = (usize, f32)> {
    // A `^` at the end is literal until the next character makes it a code or a pair.
    let (mut widest, mut row, mut caret) = (0.0f32, 0.0, false);
    text.char_indices().map(move |(at, c)| {
        let code = caret && is_colour_code(c);
        let pair = caret && c == '^';
        if caret && !code {
            row += advance('^');
            widest = widest.max(row);
        }
        caret = c == '^' && !pair;
        row = match c {
            '\n' | '\r' => 0.0,
            _ if caret || code || pair => row,
            _ => row + advance(c),
        };
        widest = widest.max(row);
        let open = if caret { row + advance('^') } else { row };
        (at + c.len_utf8(), widest.max(open))
    })
}

/// `R_TextWidth` (CoDMP.exe 0x4df310, traps 0x43 and 0x34): the widest line,
/// truncated to an int. A glyph with no advance measures as `.` (0x4dec50).
/// `scale` is the trap's (cod11-hud-protocol.md 6).
pub fn trap_width(font: &Font, text: &str, scale: f32) -> f32 {
    let (mut widest, mut x) = (0.0f32, 0.0);
    for c in visible(text) {
        if c == '\n' {
            widest = widest.max(x);
            x = 0.0;
            continue;
        }
        x += trap_advance(font, c);
    }
    trap_units(font, widest.max(x), scale)
}

fn trap_advance(font: &Font, c: char) -> f32 {
    match font.glyphs[glyph_index(c)].advance {
        0.0 => font.glyphs[b'.' as usize].advance,
        a => a,
    }
}

fn trap_units(font: &Font, texels: f32, scale: f32) -> f32 {
    (f64::from(texels) * f64::from(scale * font.glyph_scale)).trunc() as f32
}

/// `R_TextHeight` (CoDMP.exe 0x4df540), what the UI's syscall 0x44
/// returns: `scale` times the font's second header float (`+0x5004`,
/// [`Font::line_advance`]), truncated.
pub fn trap_height(font: &Font, scale: f32) -> f32 {
    (f64::from(scale) * f64::from(font.line_advance)).trunc() as f32
}

/// Names decode as latin-1 (`ClientState::name`), so every byte has its own
/// record; anything above 0xFF becomes `?`.
pub(crate) fn glyph_index(c: char) -> usize {
    let cp = c as u32;
    if cp <= 0xFF {
        cp as usize
    } else {
        b'?' as usize
    }
}

fn push_quad(
    out: &mut Vec<HudQuad>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    g: &Glyph,
    rgba: [f32; 4],
    page: &Arc<str>,
) {
    out.push(HudQuad::rect_uv(
        [x, y, w, h],
        [g.s, g.t, g.s2, g.t2],
        rgba,
        page.clone(),
    ));
}

/// `R_DrawText`'s `style` (`ITEM_TEXTSTYLE_*`): 3 and 6 draw a black shadow 1
/// and 2 virtual units right and down, every other style none (CoDMP.exe 1.1
/// 0x4d803d, cod11-hud-protocol.md 6.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextStyle {
    Retail(i32),
    /// CoD4 1.7's renderer (`iw3mp.exe` 0x613ea0, cod4-hud.md 4.1): a black shadow so many window px
    /// right and down, at this alpha, and every glyph half a texel up and left. `snap`:
    /// `UI_DrawText` (0x542f50) rounds the x and the baseline.
    Cod4 {
        shadow: Option<(f32, f32)>,
        snap: bool,
    },
    /// CoD2 1.3's renderer (`gfx_d3d_mp_x86_s.dll` 0x100329c0, cod2-fonts-menus.md 1.1):
    /// every glyph half a texel up and left. `snap`: `UI_DrawText` (0x5322c0) rounds the
    /// x and the baseline; hudelems and message windows do not.
    Cod2 {
        style: i32,
        snap: bool,
    },
}

/// Style 3, which nearly every fixed-style CoD1 HUD draw passes.
impl Default for TextStyle {
    fn default() -> Self {
        TextStyle::SHADOWED
    }
}

impl TextStyle {
    pub const NORMAL: TextStyle = TextStyle::Retail(0);
    pub const SHADOWED: TextStyle = TextStyle::Retail(3);
    pub const SHADOWED_MORE: TextStyle = TextStyle::Retail(6);
    /// `UI_DrawText` in style 3, which every fixed-style CoD2 HUD draw
    /// passes.
    pub const COD2: TextStyle = TextStyle::Cod2 {
        style: 3,
        snap: true,
    };

    /// CoD4's `style` for text at `alpha`: 3 and 6 shadow it 1 and 2 px off (0x5f6bab, 0x614596).
    pub fn cod4(style: i32, alpha: f32, snap: bool) -> TextStyle {
        let off = match style {
            3 => Some(1.0),
            6 => Some(2.0),
            _ => None,
        };
        TextStyle::Cod4 {
            shadow: off.map(|px| (px, alpha)),
            snap,
        }
    }

    /// The same draw in style 0, no shadow.
    pub fn plain(self) -> TextStyle {
        match self {
            TextStyle::Retail(_) => TextStyle::NORMAL,
            TextStyle::Cod2 { snap, .. } => TextStyle::Cod2 { style: 0, snap },
            TextStyle::Cod4 { snap, .. } => TextStyle::Cod4 { shadow: None, snap },
        }
    }

    /// The shadow's offset in window px and its alpha for text at `alpha`,
    /// `unit` px to a virtual unit.
    fn shadow(self, unit: f32, alpha: f32) -> Option<(f32, f32)> {
        match self {
            TextStyle::Retail(3) => Some((unit, alpha)),
            TextStyle::Retail(6) => Some((2.0 * unit, alpha)),
            TextStyle::Retail(_) => None,
            TextStyle::Cod4 { shadow, .. } => shadow,
            TextStyle::Cod2 { style: 3, .. } => Some((1.0, alpha)),
            TextStyle::Cod2 { style: 6, .. } => Some((2.0, alpha)),
            TextStyle::Cod2 { .. } => None,
        }
    }

    /// The snap (0x5322ee, 0x542f93) of an x or a baseline in window px.
    fn snapped(self, v: f32) -> f32 {
        match self {
            TextStyle::Cod2 { snap: true, .. } => v.round_ties_even(),
            TextStyle::Cod4 { snap: true, .. } => (v + 0.5).floor(),
            _ => v,
        }
    }
}

/// [`layout`] with the text's baseline at `(x, baseline)` window px, which `style` may snap to whole
/// ones (`UI_DrawText`). Take both straight off the grid: half pixels go by the last bit.
pub fn layout_on(
    font: &Font,
    text: &str,
    [x, baseline]: [f32; 2],
    scale: f32,
    color: [f32; 4],
    style: TextStyle,
    unit: f32,
    out: &mut Vec<HudQuad>,
) -> f32 {
    let top = style.snapped(baseline) - font.ascent(scale);
    let at = [style.snapped(x), top];
    layout(font, text, at, scale, None, color, style, unit, out)
}

/// Lays out `text` with its top-left at (x, y) window px, `unit` of them to a virtual unit: per
/// char, `style`'s shadow if any, then the glyph. On a fixed pitch every glyph is centred in a
/// `cell` px wide cell, however wide its own advance. Returns the advance. Snaps nothing.
pub fn layout(
    font: &Font,
    text: &str,
    [x, y]: [f32; 2],
    scale: f32,
    cell: Option<f32>,
    color: [f32; 4],
    style: TextStyle,
    unit: f32,
    out: &mut Vec<HudQuad>,
) -> f32 {
    let shadow = style.shadow(unit, color[3]);
    let s = font.glyph_scale * font.unit_scale() * scale;
    // CoD2's and CoD4's renderers start half a glyph texel up and left (0x100329c3, 0x613f88).
    let shift = match style {
        TextStyle::Cod2 { .. } | TextStyle::Cod4 { .. } => 0.5 * s,
        _ => 0.0,
    };
    let (x, y) = (x - shift, y - shift);
    let mut pen = [x, y];
    for (c, rgba) in coloured(font, text, color) {
        if line_end(font, c, scale, x, &mut pen) {
            continue;
        }
        let [cursor, y] = pen;
        let g = &font.glyphs[glyph_index(c)];
        let w = g.image_width as f32 * s;
        let h = g.image_height as f32 * s;
        let gx = match cell {
            Some(cell) => cursor + (cell - g.advance * s) * 0.5 + g.bearing * s,
            None => cursor + g.bearing * s,
        };
        let gy = y + (font.max_height as f32 - g.top) * s;
        if let Some((off, alpha)) = shadow {
            let black = [0.0, 0.0, 0.0, alpha];
            push_quad(out, gx + off, gy + off, w, h, g, black, font.glyph_page(g));
        }
        push_quad(out, gx, gy, w, h, g, rgba, font.glyph_page(g));
        pen[0] += cell.unwrap_or(g.advance * s);
    }
    pen[0] - x
}

/// The printable characters in `text`, which a fixed-width slot lays out one
/// per cell.
pub fn char_count(text: &str) -> usize {
    visible(text).count()
}

pub(crate) fn text_width(font: &Font, s: &str, textscale: f32) -> f32 {
    measure(font, s, textscale / font.unit_scale())
}

/// Menu text: a virtual baseline and a menu `textscale`.
#[derive(Clone, Copy)]
pub(crate) struct Pen<'a> {
    pub font: &'a Font,
    pub scale: f32,
    pub style: TextStyle,
    pub v: &'a Virtual,
}

impl<'a> Pen<'a> {
    pub fn pick(
        fonts: &'a UiFonts,
        slot: Slot,
        scale: f32,
        style: TextStyle,
        v: &'a Virtual,
    ) -> Pen<'a> {
        Pen {
            font: fonts.pick(slot, scale, 480.0 * v.scale),
            scale,
            style,
            v,
        }
    }

    /// A `^N` code overrides `rgba`, but for its alpha, and `^7` restores it.
    pub fn text(&self, s: &str, (x, baseline): (f32, f32), rgba: [f32; 4], out: &mut Vec<HudQuad>) {
        let Pen { font, style, v, .. } = *self;
        let at = v.point(x, baseline);
        let px_scale = self.scale * v.scale / font.unit_scale();
        layout_on(font, s, at, px_scale, v.tint(rgba), style, v.scale, out);
    }

    /// CoD2's is whole.
    pub fn width(&self, s: &str) -> f32 {
        match self.style {
            TextStyle::Cod2 { .. } => text_units(self.font, s, self.scale).trunc(),
            _ => text_width(self.font, s, self.scale),
        }
    }

    pub fn height(&self) -> f32 {
        self.font.max_height as f32 * self.font.glyph_scale * self.scale
    }

    /// [`trap_width`] at the pen's scale.
    pub fn trap_width(&self, s: &str) -> f32 {
        trap_width(self.font, s, self.scale)
    }

    /// [`trap_height`] at the pen's scale.
    pub fn trap_height(&self) -> f32 {
        trap_height(self.font, self.scale)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::hud::hudelem::tests::test_font;

    /// The test font on an atlas page of its own.
    pub(in crate::hud) fn named(page: &str) -> Font {
        Font {
            page: page.into(),
            pages: vec![page.into()],
            ..test_font()
        }
    }

    /// [`layout`] in white, a window px to a unit.
    fn layout_at(
        font: &Font,
        text: &str,
        at: [f32; 2],
        scale: f32,
        style: TextStyle,
        out: &mut Vec<HudQuad>,
    ) -> f32 {
        layout(font, text, at, scale, None, COLORS[7], style, 1.0, out)
    }

    /// cod2-fonts-menus.md 1.1, cod4-hud.md 4.1.
    #[test]
    fn cod2_and_cod4_text_snaps_and_shifts_half_a_texel() {
        let f = test_font();
        // A texel is 2 px at this scale; the ascent 20.
        let draw_at = |[x, top]: [f32; 2], style| {
            let mut out = Vec::new();
            let rgba = [1.0, 1.0, 1.0, 0.5];
            let at = [x, top + 20.0];
            layout_on(&f, "a", at, 1.25, rgba, style, 2.0, &mut out);
            out
        };
        let draw = |snap| draw_at([10.3, 5.6], TextStyle::Cod2 { style: 3, snap });
        let near =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
        let q = draw(true);
        assert_eq!(q.len(), 2);
        assert!(near(q[1].verts[0], [9.0, 5.0]), "{:?}", q[1].verts[0]);
        assert!(near(q[0].verts[0], [10.0, 6.0]), "{:?}", q[0].verts[0]);
        assert_eq!(q[0].rgba, [0.0, 0.0, 0.0, 0.5]);
        let q = draw(false);
        assert!(near(q[1].verts[0], [9.3, 4.6]), "{:?}", q[1].verts[0]);
        // A half goes to even on CoD2 and up on CoD4.
        for (snap, cod2, cod4) in [
            (true, [9.0, 3.0], [10.0, 4.0]),
            (false, [9.5, 3.5], [9.5, 3.5]),
        ] {
            for (style, want) in [
                (TextStyle::Cod2 { style: 3, snap }, cod2),
                (TextStyle::cod4(3, 0.5, snap), cod4),
            ] {
                let at = draw_at([10.5, 4.5], style)[1].verts[0];
                assert!(near(at, want), "{style:?}: {at:?}");
            }
        }
        // Every row stands where its grid row lands, whatever the font's ascent.
        for h in [600.0, 720.0, 1080.0, 1440.0] {
            let v = Virtual::new((h * 16.0 / 9.0, h));
            for (y, scale) in (1..480).flat_map(|y| [0.25, 0.35, 0.41].map(|s| (y as f32, s))) {
                let pen = |style| Pen {
                    font: &f,
                    scale,
                    style,
                    v: &v,
                };
                let px = scale * v.scale / f.unit_scale();
                let texel = f.glyph_scale * f.unit_scale() * px;
                let baseline = |style| {
                    let mut out = Vec::new();
                    pen(style).text("a", (10.0, y), [1.0; 4], &mut out);
                    out[0].verts[0][1] + 0.5 * texel + f.ascent(px)
                };
                let row = y * (h * (1.0 / 480.0));
                let cod2 = baseline(TextStyle::COD2.plain());
                assert!(
                    (cod2 - row.round_ties_even()).abs() < 1e-3,
                    "{h} {y} {cod2}"
                );
                let cod4 = baseline(TextStyle::cod4(0, 1.0, true));
                assert!((cod4 - (row + 0.5).floor()).abs() < 1e-3, "{h} {y} {cod4}");
            }
        }
        let q = draw_at([10.5, 4.5], TextStyle::cod4(6, 0.5, true));
        assert!(near(q[0].verts[0], [12.0, 6.0]), "{:?}", q[0].verts[0]);
        assert_eq!(
            TextStyle::COD2.plain(),
            TextStyle::Cod2 {
                style: 0,
                snap: true
            }
        );
    }

    #[test]
    fn a_newline_starts_a_row_and_a_return_goes_back_to_its_start() {
        let f = test_font();
        let mut out = Vec::new();
        layout_at(
            &f,
            "aa\na\ra",
            [10.0, 5.0],
            1.0,
            TextStyle::NORMAL,
            &mut out,
        );
        let at: Vec<[f32; 2]> = out.iter().map(|q| q.verts[0]).collect();
        let [first, _, second, back] = at[..] else {
            panic!("{at:?}");
        };
        assert_eq!(second, [first[0], first[1] + 16.0]);
        assert_eq!(back, second);
        assert_eq!(measure(&f, "a\naa\na", 1.0), measure(&f, "aa", 1.0));
    }

    /// [`coloured`]'s runs of one colour.
    fn split_color_codes(text: &str, default: [f32; 4]) -> Vec<(String, [f32; 4])> {
        let mut out: Vec<(String, [f32; 4])> = Vec::new();
        for (c, rgba) in coloured(&test_font(), text, default) {
            match out.last_mut() {
                Some((s, last)) if *last == rgba => s.push(c),
                _ => out.push((c.to_string(), rgba)),
            }
        }
        out
    }

    #[test]
    fn splits_color_codes() {
        // Non-white default, so a ^7 that looked up COLORS[7] would show.
        let default = COLORS[2]; // green
        let out = split_color_codes("^1Bob^7: hi", default);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, "Bob");
        assert_eq!(out[0].1, COLORS[1]);
        assert_eq!(out[1], (": hi".to_string(), default));
        let faint = split_color_codes("^1a", [1.0, 1.0, 1.0, 0.25]);
        assert_eq!(faint[0].1, [1.0, 0.0, 0.0, 0.25], "the caller's alpha");
        assert_eq!(split_color_codes("a^", default)[0].0, "a^");
        assert_eq!(split_color_codes("^8x", default)[0].0, "^8x");
    }

    #[test]
    fn a_font_dat_of_zeros_scales_and_too_many_pages_are_refused() {
        let mut b = vec![0u8; FILE_SIZE];
        let f = parse_font_dat(&b, 16).unwrap();
        assert_eq!((f.glyph_scale, f.max_height), (3.0, 1));
        assert!(f.unit_scale().is_finite() && f.line_height(1.0).is_finite());
        for i in 0..GLYPH_COUNT - 1 {
            let name = format!("p{i}");
            b[i * RECORD_SIZE + 48..][..name.len()].copy_from_slice(name.as_bytes());
        }
        assert_eq!(parse_font_dat(&b, 16).unwrap().pages.len(), 256);
        b[(GLYPH_COUNT - 1) * RECORD_SIZE + 48..][..4].copy_from_slice(b"last");
        assert!(parse_font_dat(&b, 16).is_err());
    }

    #[test]
    fn each_prefix_measures_as_it_does_alone() {
        let f = test_font();
        for text in [
            "",
            "ab c",
            "a^1b^^c^",
            "^^1^x^",
            "^1^2^3",
            "^^^4d^8é",
            "abc\nd^\nef",
        ] {
            let ends: Vec<_> = prefix_widths(&f, text, 0.7).collect();
            assert_eq!(ends.len(), text.chars().count());
            for (end, width) in ends {
                assert_eq!(width, measure(&f, &text[..end], 0.7), "{:?}", &text[..end]);
            }
            for (end, width) in prefix_units(&f, text, 0.7, false) {
                assert_eq!(width, trap_width(&f, &text[..end], 0.7));
            }
            for (end, width) in prefix_units(&f, text, 0.7, true) {
                assert_eq!(width, text_units(&f, &text[..end], 0.7).trunc());
            }
        }
    }

    #[test]
    fn team_codes_follow_the_protocol_and_the_team_cvars() {
        let default = [0.0, 1.0, 0.0, 0.5];
        let cvars = |name: &str| match name {
            "g_TeamColor_Allies" => Some("0.25 0.5 2".to_string()),
            _ => None,
        };
        set_team_colours(false, &cvars);
        assert_eq!(split_color_codes("^8x", default)[0].0, "^8x");
        assert!(!is_colour_code('8'));

        set_team_colours(true, &cvars);
        let out = split_color_codes("^8a^9b^7c", default);
        assert_eq!(
            out,
            vec![
                ("a".to_string(), [0.25, 0.5, 1.0, 0.5]),
                ("b".to_string(), [1.0, 1.0, 1.0, 0.5]),
                ("c".to_string(), default),
            ]
        );
        assert_eq!(char_count("^9ab^8"), 2);

        // A short value keeps the components the scan stopped before.
        set_team_colours(true, &|name: &str| {
            (name == "g_TeamColor_Allies").then(|| "0 x".to_string())
        });
        assert_eq!(split_color_codes("^8a", default)[0].1, [0.0, 0.5, 1.0, 0.5]);
        set_team_colours(false, &cvars);
    }

    #[test]
    fn the_front_end_takes_the_installs_codes() {
        set_team_colours(true, &|_| None);
        assert!(is_colour_code('8'));
        set_front_end_colours(&Pk3Fs::empty(), &|_| None);
        assert!(!is_colour_code('8'));
    }

    #[test]
    fn latin1_char_measures_as_one_glyph_not_two_question_marks() {
        // 0xE9 ('é') arrives as one latin-1 char and must hit record 0xE9.
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let f = load_font(&fs, 16).unwrap();
        let e_acute = '\u{00E9}'; // é
        assert_eq!(glyph_index(e_acute), 0xE9);
        let one_glyph_width = f.glyphs[0xE9].advance;
        let two_q_width = f.glyphs[b'?' as usize].advance * 2.0;
        let s = font_scale_unit(&f);
        assert!((measure(&f, "é", 1.0) - one_glyph_width * s).abs() < 1e-3);
        assert!(
            (measure(&f, "é", 1.0) - two_q_width * s).abs() > 1e-3,
            "should not measure as two '?' glyphs"
        );
        assert_eq!(glyph_index('\u{1F600}'), b'?' as usize);
    }

    /// Summed scaled advances come out under some whole widths.
    #[test]
    fn a_width_is_one_product_of_the_rows_texels() {
        let f = test_font();
        for n in 1..=20 {
            let units = text_units(&f, &"a".repeat(5 * n), 0.4).trunc();
            assert_eq!(units, 48.0 * n as f32, "{n} times 40 texels of 1.2 units");
        }
    }

    /// `48 * scale / pixelHeight` (RB_DrawTextCmd).
    #[test]
    fn cod2_fonts_draw_at_retails_scale() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let fonts = UiFonts::load(&fs).unwrap();
        let raw = vcod_cod2::font::parse(&fs.read("fonts/normalFont").unwrap()).unwrap();
        let w = raw.glyph('W' as u32);
        let f = &fonts.normal;
        assert_eq!(&*f.page, "fonts/gamefonts");
        let scale = 0.5;
        let want = f32::from(w.dx) * 48.0 * scale / raw.pixel_height as f32;
        assert!((measure(f, "W", scale / f.unit_scale()) - want).abs() < 1e-4);
        // Top-of-text at 0: the baseline sits `max_height` scaled below it.
        let mut out = Vec::new();
        let s = scale / f.unit_scale();
        layout_at(f, "W", [0.0; 2], s, TextStyle::SHADOWED, &mut out);
        let baseline = f.max_height as f32 * f.glyph_scale * scale;
        let top = baseline + f32::from(w.y0) * 48.0 * scale / raw.pixel_height as f32;
        assert!((out[1].verts[0][1] - top).abs() < 1e-4);
        assert_eq!(fonts.console.glyph_scale, 3.0);
    }

    fn font_scale_unit(f: &Font) -> f32 {
        f.glyph_scale * f.unit_scale()
    }

    #[test]
    fn real_font_parses_and_measures() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let f = load_font(&fs, 16).unwrap();
        assert_eq!(f.glyphs.len(), 256);
        let a = &f.glyphs[b'A' as usize];
        // Doc section 6's table for 'A'.
        assert_eq!(a.height, 11);
        assert_eq!(a.width, 12);
        assert!((a.advance - 10.667).abs() < 1e-2, "{a:?}");
        assert!((a.bearing - (-0.333)).abs() < 1e-2, "{a:?}");
        assert_eq!(a.image_width, 12);
        assert!(a.s < a.s2 && a.t < a.t2, "{a:?}");
        assert!(measure(&f, "AAA", 1.0) > measure(&f, "A", 1.0));
        assert_eq!(measure(&f, "^1A", 1.0), measure(&f, "A", 1.0));
        assert_eq!(&*f.page, "fonts/fontImage_0_16");
        // 262.578 design units * unit_scale (16/45).
        assert!(
            (measure(&f, "Hello World", 1.0) - 93.361).abs() < 1e-2,
            "{}",
            measure(&f, "Hello World", 1.0)
        );
    }

    #[test]
    fn big_fonts_span_several_atlas_pages() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let f = load_font(&fs, 32).unwrap();
        assert_eq!(
            &**f.glyph_page(&f.glyphs[b'A' as usize]),
            "fonts/fontImage_0_32"
        );
        assert_eq!(
            &**f.glyph_page(&f.glyphs[b'U' as usize]),
            "fonts/fontImage_1_32"
        );
        assert_eq!(f.pages.len(), 3);
    }

    #[test]
    fn descenders_hang_below_the_baseline() {
        // 'p' and 'P' share a height in the 16 pt file; only `top` (9 vs 12)
        // tells the descender, and bottom-aligning on `height` drew 'p' as 'P'.
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let f = load_font(&fs, 16).unwrap();
        let bottom = |text: &str| {
            let mut out = Vec::new();
            layout_at(&f, text, [0.0; 2], 1.0, TextStyle::SHADOWED, &mut out);
            out[1].verts[2][1]
        };
        let s = f.glyph_scale * f.unit_scale();
        for lo in ["p", "y", "g", "q", ","] {
            assert!(
                (bottom(lo) - bottom("P") - 3.0 * s).abs() < 1e-3,
                "{lo:?} should end 3 units below 'P'"
            );
        }
    }

    #[test]
    fn retail_styles_shadow_only_3_and_6() {
        let f = test_font();
        let rgba = [1.0, 1.0, 1.0, 0.5];
        let quads = |style| {
            let mut out = Vec::new();
            layout(
                &f,
                "a^1b",
                [10.0, 20.0],
                1.0,
                None,
                rgba,
                style,
                2.0,
                &mut out,
            );
            out
        };
        for (style, off) in [(TextStyle::SHADOWED, 2.0), (TextStyle::SHADOWED_MORE, 4.0)] {
            let q = quads(style);
            assert_eq!(q.len(), 4, "{style:?}");
            for pair in q.chunks(2) {
                assert_eq!(pair[0].rgba, [0.0, 0.0, 0.0, 0.5], "{style:?}");
                assert_eq!(pair[0].verts[0][0] - pair[1].verts[0][0], off);
                assert_eq!(pair[0].verts[0][1] - pair[1].verts[0][1], off);
            }
            assert_eq!(q[3].rgba[3], 0.5, "a ^N keeps the text's alpha");
        }
        for style in [0, 1, 2, 4, 5, 7] {
            let q = quads(TextStyle::Retail(style));
            assert_eq!(q.len(), 2, "{style}");
            assert_eq!(q[0].rgba, rgba);
        }
    }

    #[test]
    fn layout_emits_shadow_then_glyph_per_char() {
        let f = test_font();
        let mut out = Vec::new();
        let adv = layout_at(&f, "Hi", [10.0, 20.0], 1.0, TextStyle::SHADOWED, &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].rgba, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(out[1].rgba, COLORS[7]);
        assert!(out[1].verts[0][0] >= 10.0 && out[1].verts[0][1] >= 20.0);
        assert!((adv - measure(&f, "Hi", 1.0)).abs() < 1e-3);
        assert!(out.iter().all(|q| *q.texture == *f.page));
    }

    mod uo {
        use super::*;

        #[test]
        fn the_front_end_takes_a_uo_installs_codes() {
            let Some(fs) = vcod_common::testing::uo_fs() else {
                return;
            };
            set_front_end_colours(&fs, &|_| None);
            assert!(is_colour_code('9'));
            assert_eq!(split_color_codes("^9a", [1.0; 4])[0].1, [1.0; 4]);
            // A game's mirrored colour outlives it.
            set_front_end_colours(&fs, &|n: &str| {
                (n == "g_TeamColor_Axis").then(|| "1 0.5 0.5".to_string())
            });
            assert_eq!(
                split_color_codes("^9a", [1.0; 4])[0].1,
                [1.0, 0.5, 0.5, 1.0]
            );
            set_team_colours(false, &|_| None);
        }
    }
}
