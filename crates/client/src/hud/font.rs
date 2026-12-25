//! Q3-style bitmap font loader and CPU text layout for the HUD.
//! File layout: docs/research/cod11-hud-protocol.md, section 6. A glyph's
//! quad top sits `top` (+8) above the baseline, so descenders hang below it.

use super::HudQuad;
use vcod_common::asset_source::AssetSource;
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
    /// Max `height` over 0x20..=0x7e. A line's baseline sits `max_height`
    /// below its top-left y, as retail's text callers place it.
    pub max_height: i32,
    pub page: String, // "fonts/fontImage_0_<size>"
    /// Every atlas image the glyphs use, [`Font::page`] first.
    pub pages: Vec<String>,
}

impl Font {
    /// Design units to window px, so the tallest printable glyph is `size` px
    /// at `scale == 1.0`. Raw `glyph_scale` alone renders about 3x too big.
    pub fn unit_scale(&self) -> f32 {
        self.size as f32 / (self.max_height as f32 * self.glyph_scale)
    }

    /// The atlas image `g` sits on.
    pub fn glyph_page(&self, g: &Glyph) -> &str {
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

    let i32_at = |o: usize| i32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let f32_at = |o: usize| f32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());

    let mut pages = vec![format!("fonts/fontImage_0_{size}")];
    let mut glyphs = Vec::with_capacity(GLYPH_COUNT);
    for i in 0..GLYPH_COUNT {
        let o = i * RECORD_SIZE;
        let name = &bytes[o + 48..o + 80];
        let name =
            String::from_utf8_lossy(&name[..name.iter().position(|&b| b == 0).unwrap_or(32)]);
        let name = name.trim_end_matches(".tga");
        let page = if name.is_empty() {
            0
        } else {
            match pages.iter().position(|p| p.eq_ignore_ascii_case(name)) {
                Some(p) => p,
                None => {
                    pages.push(name.to_string());
                    pages.len() - 1
                }
            }
        };
        let page = u8::try_from(page)
            .map_err(|_| format!("bad fontImage_{size}.dat: more than 256 pages"))?;
        glyphs.push(Glyph {
            height: i32_at(o),
            width: i32_at(o + 4),
            top: f32_at(o + 8),
            bearing: f32_at(o + 12),
            advance: f32_at(o + 16),
            image_width: i32_at(o + 20),
            image_height: i32_at(o + 24),
            s: f32_at(o + 28),
            t: f32_at(o + 32),
            s2: f32_at(o + 36),
            t2: f32_at(o + 40),
            // +44 glyph handle: skipped.
            page,
        });
    }

    // `unit_scale` divides by both, so they are kept positive as `to_font`
    // keeps CoD4's; a broken scale takes Q3's `48 / pointSize`.
    let glyph_scale = Some(f32_at(GLYPH_BLOCK))
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(48.0 / size.max(1) as f32);
    let line_advance = f32_at(GLYPH_BLOCK + 4);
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

/// CoD2's font for `size` ([`vcod_cod2::font::name_for_size`]) as a [`Font`]:
/// glyph pixels scaled by `48 / pixel_height` (`R_NormalizedTextScale`),
/// `max_height` the tallest ascent, so a caller's top-of-text lands the
/// baseline where retail's draw puts it (docs/research/cod2-fonts-menus.md).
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
    let max_height = (0x20u8..=0x7e)
        .map(|b| glyphs[b as usize].top as i32)
        .max()
        .unwrap_or(0)
        .max(1);
    let glyph_scale = 48.0 / f.pixel_height.max(1) as f32;
    Font {
        size,
        glyphs,
        glyph_scale,
        line_advance: f.pixel_height as f32 * glyph_scale,
        max_height,
        page: f.material.clone(),
        pages: vec![f.material.clone()],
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
        })
    }

    /// The font the UI module picks for `slot` drawn at retail text `scale`
    /// on a screen `screen_h` pixels tall: the scale is passed as whole
    /// hundredths and read against the screen's height over 480.
    pub fn pick(&self, slot: Slot, scale: f32, screen_h: f32) -> &Font {
        let s = (scale * 100.0) as i32 as f32 * 0.01 * (screen_h / 480.0);
        match slot {
            Slot::SmallFixed => &self.console,
            Slot::BigFixed if s <= UI_SMALL_FONT => &self.small,
            Slot::BigFixed if s < UI_BIG_FONT => &self.normal,
            Slot::BigFixed => &self.bold,
            Slot::Default if s <= UI_SMALL_FONT => &self.small,
            Slot::Default if s >= UI_EXTRA_BIG_FONT => &self.extra_big,
            Slot::Default if s >= UI_BIG_FONT => &self.big,
            Slot::Default => &self.normal,
        }
    }
}

/// The engine's `colorTable` for `^0`..`^7` (doc section 7, CoDMP.exe
/// `0x004d7f13`). `^7` restores the caller's colour rather than reading
/// entry 7; [`split_color_codes`] does the same. 1.5 and UO add `^8` and
/// `^9` ([`set_team_colours`]).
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

thread_local! {
    /// `^8` and `^9`'s colours, `None` while the codes are literal (1.1).
    /// Retail keeps them in two globals the client frame refreshes; vcod's
    /// HUD build does ([`set_team_colours`]).
    static TEAM_COLOURS: std::cell::Cell<Option<[[f32; 3]; 2]>> =
        const { std::cell::Cell::new(None) };
}

/// The client frame's team colour refresh (CoDMP.exe 1.5 0x405440, UO
/// 0x405cb0, from 0x412762 and 0x4138bf): on a protocol whose renderer
/// takes `^8`/`^9`, each reads `g_TeamColor_Allies` / `g_TeamColor_Axis`
/// as `"%f %f %f"` (a component the scan stops before keeps its last
/// value), white when the cvar is unset or empty, each clamped to 0..1
/// (cod11-hud-protocol.md 7).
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

/// The front end's codes, before any game and after one: the install's
/// exe decides, so a 1.5 or UO install takes `^8`/`^9` and a 1.1 one
/// leaves them literal whatever the last game spoke. Their colours read
/// the client's cvars, which a game's mirror leaves behind, white before
/// any (cod11-hud-protocol.md 7).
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

/// Splits `"^1Bob^7: hi"` into `[("Bob", red), (": hi", default)]`. `^7`
/// restores `default`, not `COLORS[7]`; any other code replaces the RGB
/// and keeps `default`'s alpha. `^^`, a lone `^` and a code
/// [`is_colour_code`] refuses are literal (doc section 7).
pub fn split_color_codes(text: &str, default: [f32; 4]) -> Vec<(String, [f32; 4])> {
    let team = TEAM_COLOURS.get();
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut color = default;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '^' {
            match chars.peek() {
                Some(&d) if is_colour_code(d) => {
                    chars.next();
                    if !buf.is_empty() {
                        out.push((std::mem::take(&mut buf), color));
                    }
                    let rgb = match (d, team) {
                        ('7', _) => None,
                        ('8', Some(t)) => Some(t[0]),
                        ('9', Some(t)) => Some(t[1]),
                        _ => {
                            let [r, g, b, _] = COLORS[d as usize - '0' as usize];
                            Some([r, g, b])
                        }
                    };
                    color = rgb.map_or(default, |[r, g, b]| [r, g, b, default[3]]);
                    continue;
                }
                Some('^') => {
                    buf.push('^');
                    chars.next();
                    continue;
                }
                _ => {
                    buf.push('^');
                    continue;
                }
            }
        }
        buf.push(c);
    }
    if !buf.is_empty() {
        out.push((buf, color));
    }
    out
}

/// `text` with its `^N` codes removed.
fn strip_color_codes(text: &str) -> String {
    split_color_codes(text, [0.0; 4])
        .into_iter()
        .map(|(s, _)| s)
        .collect()
}

/// Width of `text` in window px at `scale`, colour codes excluded.
pub fn measure(font: &Font, text: &str, scale: f32) -> f32 {
    let s = font.glyph_scale * font.unit_scale() * scale;
    strip_color_codes(text)
        .chars()
        .map(|c| font.glyphs[glyph_index(c)].advance * s)
        .sum()
}

/// `R_TextWidth` (CoDMP.exe 0x4df310), the int the UI's (syscall 0x43)
/// and the cgame's (trap 0x34) width traps return: the widest
/// `\n`-separated line's advances, summed as floats, times `scale` and the
/// font's glyph scale, truncated (0x538be0). Colour codes count nothing,
/// and a glyph with no advance measures as `.` (0x4dec50). `scale` is the
/// trap's (cod11-hud-protocol.md 6).
pub fn trap_width(font: &Font, text: &str, scale: f32) -> f32 {
    let dot = font.glyphs[b'.' as usize].advance;
    let widest = strip_color_codes(text)
        .split('\n')
        .map(|line| {
            line.chars().fold(0.0f32, |x, c| {
                let a = font.glyphs[glyph_index(c)].advance;
                x + if a == 0.0 { dot } else { a }
            })
        })
        .fold(0.0f32, f32::max);
    let use_scale = scale * font.glyph_scale;
    (f64::from(widest) * f64::from(use_scale)).trunc() as f32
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
    texture: &str,
) {
    out.push(HudQuad::rect_uv(
        [x, y, w, h],
        [g.s, g.t, g.s2, g.t2],
        rgba,
        texture,
    ));
}

/// `R_DrawText`'s `style` argument (`ITEM_TEXTSTYLE_*` in `menudef.h`):
/// 3 and 6 draw a black shadow at the text's alpha under each glyph, 1 and
/// 2 virtual units right and down; every other style draws none
/// (CoDMP.exe 1.1 0x4d803d, cod11-hud-protocol.md 6.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle {
    Retail(i32),
    /// CoD2 1.3's renderer (`gfx_d3d_mp_x86_s.dll` 0x100329c0,
    /// cod2-fonts-menus.md 1.1): 3 and 6 shadow 1 and 2 window px right and
    /// down, black at the text's alpha, and every glyph sits half a texel
    /// up and left. `snap`: `UI_DrawText` (CoD2MP_s.exe 0x5322c0) rounds
    /// the x and the baseline to whole px first; the hudelems' and message
    /// windows' direct draws do not.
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

    /// The same draw in style 0, no shadow.
    pub fn plain(self) -> TextStyle {
        match self {
            TextStyle::Retail(_) => TextStyle::NORMAL,
            TextStyle::Cod2 { snap, .. } => TextStyle::Cod2 { style: 0, snap },
        }
    }

    /// The shadow's offset in window px and its alpha for text at `alpha`,
    /// `unit` px to a virtual unit.
    fn shadow(self, unit: f32, alpha: f32) -> Option<(f32, f32)> {
        match self {
            TextStyle::Retail(3) => Some((unit, alpha)),
            TextStyle::Retail(6) => Some((2.0 * unit, alpha)),
            TextStyle::Retail(_) => None,
            TextStyle::Cod2 { style: 3, .. } => Some((1.0, alpha)),
            TextStyle::Cod2 { style: 6, .. } => Some((2.0, alpha)),
            TextStyle::Cod2 { .. } => None,
        }
    }

    /// Where CoD2's renderer puts text whose top-left `(x, y)` vcod's
    /// callers pass: the snap of `UI_DrawText` (0x5322ee..0x532329, round
    /// to nearest) on x and the baseline, then half a glyph texel up and
    /// left (0x100329c3..0x10032a0d). Other styles keep `(x, y)`.
    fn origin(self, font: &Font, x: f32, y: f32, scale: f32) -> (f32, f32) {
        let TextStyle::Cod2 { snap, .. } = self else {
            return (x, y);
        };
        let s = font.glyph_scale * font.unit_scale() * scale;
        let ascent = font.max_height as f32 * s;
        let (x, y) = match snap {
            true => (snap_px(x), snap_px(y + ascent) - ascent),
            false => (x, y),
        };
        (x - 0.5 * s, y - 0.5 * s)
    }
}

/// `UI_DrawText`'s round: the float plus 2^-30 (CoD2MP_s.exe 0x5c3f20)
/// through `fistp` at the default round-to-nearest.
fn snap_px(v: f32) -> f32 {
    (f64::from(v) + 9.313225746154785e-10).round_ties_even() as f32
}

/// Lays out `text` with its top-left at (x, y) in `style`, `unit` window px
/// to a virtual unit: each glyph's shadow quad, if the style has one, then
/// the glyph's. Returns the advance in window px. Every CoD1 HUD and menu
/// string goes through here or [`layout_fixed_styled`].
#[expect(clippy::too_many_arguments)]
pub fn layout_styled(
    font: &Font,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    color: [f32; 4],
    style: TextStyle,
    unit: f32,
    out: &mut Vec<HudQuad>,
) -> f32 {
    let shadow = style.shadow(unit, color[3]);
    let (x, y) = style.origin(font, x, y, scale);
    lay(font, text, x, y, scale, None, color, shadow, out)
}

/// [`layout_styled`] on a fixed pitch, as [`layout_cells`].
#[expect(clippy::too_many_arguments)]
pub fn layout_fixed_styled(
    font: &Font,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    cell: f32,
    color: [f32; 4],
    style: TextStyle,
    unit: f32,
    out: &mut Vec<HudQuad>,
) -> f32 {
    let shadow = style.shadow(unit, color[3]);
    let (x, y) = style.origin(font, x, y, scale);
    lay(font, text, x, y, scale, Some(cell), color, shadow, out)
}

/// Lays out `text` with its top-left at (x, y): a 1px black shadow quad, then
/// the glyph quad, per char. Returns the advance in window px.
pub fn layout(
    font: &Font,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    color: [f32; 4],
    out: &mut Vec<HudQuad>,
) -> f32 {
    layout_shadowed(font, text, x, y, scale, color, 0.8, out)
}

/// [`layout`] with the shadow at `shadow_alpha`.
pub fn layout_shadowed(
    font: &Font,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    color: [f32; 4],
    shadow_alpha: f32,
    out: &mut Vec<HudQuad>,
) -> f32 {
    lay(
        font,
        text,
        x,
        y,
        scale,
        None,
        color,
        Some((1.0, shadow_alpha)),
        out,
    )
}

/// The printable characters in `text`, which a fixed-width slot lays out one
/// per cell.
pub fn char_count(text: &str) -> usize {
    strip_color_codes(text).chars().count()
}

/// [`layout`] on a fixed pitch without the shadow, as the console draws
/// its text: every glyph centred in a `cell`-wide cell, window px, however
/// wide its own advance.
pub fn layout_cells(
    font: &Font,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    cell: f32,
    color: [f32; 4],
    out: &mut Vec<HudQuad>,
) {
    lay(font, text, x, y, scale, Some(cell), color, None, out);
}

/// The layouts' one loop: per char, the shadow `(offset px, alpha)` if any,
/// then the glyph; on `cell`'s fixed pitch when given.
#[expect(clippy::too_many_arguments)]
fn lay(
    font: &Font,
    text: &str,
    x: f32,
    y: f32,
    scale: f32,
    cell: Option<f32>,
    color: [f32; 4],
    shadow: Option<(f32, f32)>,
    out: &mut Vec<HudQuad>,
) -> f32 {
    let s = font.glyph_scale * font.unit_scale() * scale;
    let mut cursor = x;
    for (seg, seg_color) in split_color_codes(text, color) {
        for c in seg.chars() {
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
            push_quad(out, gx, gy, w, h, g, seg_color, font.glyph_page(g));
            cursor += cell.unwrap_or(g.advance * s);
        }
    }
    cursor - x
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CoD2's text (cod2-fonts-menus.md 1.1): `UI_DrawText` rounds x and the
    /// baseline, the renderer takes half a texel off both, and style 3's
    /// shadow sits one window px right and down at the text's alpha.
    #[test]
    fn cod2_text_snaps_and_shifts_half_a_texel() {
        let f = crate::hud::hudelem::tests::test_font();
        // A texel is 2 px at this scale; the ascent 20.
        let draw = |snap| {
            let mut out = Vec::new();
            let style = TextStyle::Cod2 { style: 3, snap };
            layout_styled(
                &f,
                "a",
                10.3,
                5.6,
                1.25,
                [1.0, 1.0, 1.0, 0.5],
                style,
                2.0,
                &mut out,
            );
            out
        };
        let near =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
        let q = draw(true);
        assert_eq!(q.len(), 2);
        assert!(near(q[1].verts[0], [9.0, 5.0]), "{:?}", q[1].verts[0]);
        assert!(near(q[0].verts[0], [10.0, 6.0]), "{:?}", q[0].verts[0]);
        assert_eq!(q[0].rgba, [0.0, 0.0, 0.0, 0.5]);
        let q = draw(false);
        assert!(near(q[1].verts[0], [9.3, 4.6]), "{:?}", q[1].verts[0]);
        assert_eq!(
            TextStyle::COD2.plain(),
            TextStyle::Cod2 {
                style: 0,
                snap: true
            }
        );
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
        assert_eq!(split_color_codes("a^", default)[0].0, "a^");
        assert_eq!(split_color_codes("^8x", default)[0].0, "^8x");
    }

    /// A `.dat` of zeros keeps a finite unit scale; one whose glyphs name
    /// more atlases than a byte indexes is refused.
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
    fn a_code_keeps_the_callers_alpha() {
        let out = split_color_codes("^1a", [1.0, 1.0, 1.0, 0.25]);
        assert_eq!(out[0].1, [1.0, 0.0, 0.0, 0.25]);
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

    /// A 1.1 install's front end reads `^8` literally even after a UO game
    /// left the codes on.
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

    /// CoD2's fonts draw a glyph at `48 * scale / pixelHeight` times its
    /// pixels, its top `y0` above the baseline (RB_DrawTextCmd).
    #[test]
    fn cod2_fonts_draw_at_retails_scale() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let fonts = UiFonts::load(&fs).unwrap();
        let raw = vcod_cod2::font::parse(&fs.read("fonts/normalFont").unwrap()).unwrap();
        let w = raw.glyph('W' as u32);
        let f = &fonts.normal;
        assert_eq!(f.page, "fonts/gamefonts");
        let scale = 0.5;
        let want = f32::from(w.dx) * 48.0 * scale / raw.pixel_height as f32;
        assert!((measure(f, "W", scale / f.unit_scale()) - want).abs() < 1e-4);
        // Top-of-text at 0: the baseline sits `max_height` scaled below it.
        let mut out = Vec::new();
        let s = scale / f.unit_scale();
        layout(f, "W", 0.0, 0.0, s, [1.0; 4], &mut out);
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
        assert_eq!(f.page, "fonts/fontImage_0_16");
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
            f.glyph_page(&f.glyphs[b'A' as usize]),
            "fonts/fontImage_0_32"
        );
        assert_eq!(
            f.glyph_page(&f.glyphs[b'U' as usize]),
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
            layout(&f, text, 0.0, 0.0, 1.0, COLORS[7], &mut out);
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
    fn unit_scale_normalizes_cap_height_to_font_size() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let f = load_font(&fs, 16).unwrap();
        // 16 / (15 * 3), this file's values.
        assert!(
            (f.unit_scale() - (16.0 / 45.0)).abs() < 1e-6,
            "{}",
            f.unit_scale()
        );

        // '(' (height 15) is this font's tallest printable glyph, not 'W' (11).
        assert_eq!(
            f.glyphs[b'(' as usize].height, f.max_height,
            "test assumes '(' is this baked font's tallest printable glyph"
        );
        let mut out = Vec::new();
        layout(&f, "(", 0.0, 0.0, 1.0, COLORS[7], &mut out);
        let cap_height = out[1].verts[2][1] - out[1].verts[0][1]; // glyph quad (index 1) BR.y - TL.y
        assert!((cap_height - 16.0).abs() < 0.01, "{cap_height}");

        // line_advance(45) * unit_scale(16/45) == 16.0.
        assert!(
            (f.line_height(1.0) - 16.0).abs() < 0.01,
            "{}",
            f.line_height(1.0)
        );
        assert!(
            (f.line_height(2.0) - 32.0).abs() < 0.02,
            "{}",
            f.line_height(2.0)
        );
    }

    /// Styles 3 and 6 put a black shadow at the text's alpha 1 and 2 units
    /// off; 0 and every other style draw the glyphs alone, whatever `^N`.
    #[test]
    fn retail_styles_shadow_only_3_and_6() {
        let f = crate::hud::hudelem::tests::test_font();
        let rgba = [1.0, 1.0, 1.0, 0.5];
        let quads = |style| {
            let mut out = Vec::new();
            layout_styled(&f, "a^1b", 10.0, 20.0, 1.0, rgba, style, 2.0, &mut out);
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
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let f = load_font(&fs, 16).unwrap();
        let mut out = Vec::new();
        let adv = layout(&f, "Hi", 10.0, 20.0, 1.0, COLORS[7], &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].rgba, [0.0, 0.0, 0.0, 0.8]);
        assert_eq!(out[1].rgba, COLORS[7]);
        assert!(out[1].verts[0][0] >= 10.0 && out[1].verts[0][1] >= 20.0);
        assert!((adv - measure(&f, "Hi", 1.0)).abs() < 1e-3);
        assert!(out.iter().all(|q| q.texture == f.page));

        // '.' and 'W' at the same y must share a bottom edge, not a top edge.
        let mut dot = Vec::new();
        layout(&f, ".", 0.0, 0.0, 1.0, COLORS[7], &mut dot);
        let mut w = Vec::new();
        layout(&f, "W", 0.0, 0.0, 1.0, COLORS[7], &mut w);
        let dot_bottom = dot[1].verts[2][1]; // glyph quad (index 1), BR corner
        let w_bottom = w[1].verts[2][1];
        assert!(
            (dot_bottom - w_bottom).abs() < 1e-3,
            "{dot_bottom} vs {w_bottom}"
        );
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
