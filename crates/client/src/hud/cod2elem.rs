//! CoD2's hudelems on the real screen: an element's `alignOrg` shifts it by
//! its own size on the 640x480 grid, then its `alignScreen` places it
//! against the screen (`CalcScreenPlacement`). CoD2 and CoD4; CoD1's hudelems
//! are [`super::hudelem`]. docs/research/cod2-fonts-menus.md, section 3.

use super::HudQuad;
use super::font;
use super::hudelem::{fade, grid_yscale, lerp, tween};
use std::sync::Arc;
use vcod_cod2::hudelem::HudElem;

/// CoD2's and CoD4's `ScreenPlacement` for the whole window as the safe area: the 4:3 column of
/// the window's height, centred, is the grid's `SUBLEFT` frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenPlacement {
    pub virtual_to_real: [f32; 2],
    virtual_to_full: [f32; 2],
    real_to_virtual: [f32; 2],
    /// What `SUBLEFT` adds ahead of `sub_screen_left`: `640 - 640 / column * column`, which CoD2's
    /// floats do not bring to 0 on a column of 800 (0x44bc5c).
    residue: f32,
    sub_screen_left: f32,
    pub real_size: [f32; 2],
    /// [`crate::camera::Cod4Screen::strip_scale`]: 1 but for CoD4 under
    /// `vc_windowAspect 1`.
    pub strip_scale: f32,
}

/// CoD4's display pixel aspect (0xcc9d100), strip scale and `wideScreen`
/// ([`crate::camera::Cod4Screen`]), a global in 1.7 too. Square pixels, no
/// scale and 4:3 until a CoD4 frame sets them.
#[derive(Clone, Copy)]
struct Cod4Globals {
    pixel_aspect: f32,
    strip_scale: f32,
    wide_screen: bool,
}

const COD4_DEFAULT: Cod4Globals = Cod4Globals {
    pixel_aspect: 1.0,
    strip_scale: 1.0,
    wide_screen: false,
};

#[cfg(not(test))]
static COD4_SCREEN: std::sync::Mutex<Cod4Globals> = std::sync::Mutex::new(COD4_DEFAULT);

// Per thread under test, so a test that sets a screen leaves the others'.
#[cfg(test)]
thread_local! {
    static COD4_SCREEN: std::cell::Cell<Cod4Globals> = const { std::cell::Cell::new(COD4_DEFAULT) };
}

fn cod4_globals() -> Cod4Globals {
    #[cfg(not(test))]
    return *COD4_SCREEN.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(test)]
    COD4_SCREEN.get()
}

pub fn set_cod4_screen(s: &crate::camera::Cod4Screen) {
    let g = Cod4Globals {
        pixel_aspect: s.pixel_aspect,
        strip_scale: s.strip_scale,
        wide_screen: s.wide_screen,
    };
    #[cfg(not(test))]
    {
        *COD4_SCREEN.lock().unwrap_or_else(|e| e.into_inner()) = g;
    }
    #[cfg(test)]
    COD4_SCREEN.set(g);
}

/// The `wideScreen` dvar of the frame's CoD4 screen.
pub fn cod4_wide_screen() -> bool {
    cod4_globals().wide_screen
}

impl ScreenPlacement {
    /// CoD2's (`CoD2MP_s.exe` 0x44bb70, Mac `SetScreenScaling` 0x18eb38) at square pixels, each
    /// scale a product with a float reciprocal. An element that lands on half a pixel is rounded
    /// by their last bit.
    pub fn new(w: f32, h: f32) -> ScreenPlacement {
        const PER_640: f32 = 1.0 / 640.0;
        let column = (h * (4.0 / 3.0)).min(w);
        let (y, to_grid) = (grid_yscale(h), 1.0 / column * 640.0);
        ScreenPlacement {
            virtual_to_real: [column * PER_640, y],
            virtual_to_full: [w * PER_640, y],
            real_to_virtual: [to_grid, 480.0 / h],
            residue: 640.0 - to_grid * column,
            sub_screen_left: 0.5 * (w - column),
            real_size: [w, h],
            strip_scale: 1.0,
        }
    }

    /// CoD4's 2D layer in a `w` x `h` window at the frame's screen
    /// ([`set_cod4_screen`]).
    pub fn cod4(w: f32, h: f32) -> ScreenPlacement {
        let g = cod4_globals();
        ScreenPlacement {
            strip_scale: g.strip_scale,
            ..ScreenPlacement::scr_place(w, h, g.pixel_aspect)
        }
    }

    /// `ScrPlace_SetupFloatViewport` (iw3mp.exe 0x477420): the 4:3 column
    /// is `h * 4/3 / pixel_aspect` wide, no wider than the window, and
    /// centred; `LEFT` and `RIGHT` place against the window's edges.
    pub fn scr_place(w: f32, h: f32, pixel_aspect: f32) -> ScreenPlacement {
        let column = (h * 4.0 / 3.0 / pixel_aspect).min(w);
        ScreenPlacement {
            virtual_to_real: [column / 640.0, h / 480.0],
            virtual_to_full: [w / 640.0, h / 480.0],
            real_to_virtual: [640.0 / column, 480.0 / h],
            residue: 0.0,
            sub_screen_left: 0.5 * (w - column),
            real_size: [w, h],
            strip_scale: 1.0,
        }
    }

    /// The grid's scale on `axis` stretched over the whole window
    /// (`scrPlaceFull`).
    pub fn virtual_to_full(&self, axis: usize) -> f32 {
        self.virtual_to_full[axis]
    }

    /// One axis of `CalcScreenPlacement` (Mac 0x18ed96) to real pixels:
    /// `HORIZONTAL_ALIGN_*` (`axis` 0) or `VERTICAL_ALIGN_*` (1). The safe area
    /// is the window.
    pub fn axis(&self, axis: usize, at: f32, len: f32, align: i32) -> (f32, f32) {
        let s = self.virtual_to_real[axis];
        let size = self.real_size[axis];
        // SUBLEFT shifts into the 4:3 column; SUBTOP has no shift.
        let [residue, sub] = match axis {
            0 => [self.residue, self.sub_screen_left],
            _ => [0.0; 2],
        };
        match align {
            1 => (at * s, len * s),
            2 | 7 => (at * s + 0.5 * size, len * s),
            3 => (at * s + size, len * s),
            4 => (
                at * self.virtual_to_full[axis],
                len * self.virtual_to_full[axis],
            ),
            5 => (at, len),
            6 => (
                at * self.real_to_virtual[axis],
                len * self.real_to_virtual[axis],
            ),
            _ => (at * s + residue + sub, len * s),
        }
    }
}

/// A menu item's rect placed in window pixels: x, y, w, h.
pub fn placed(sp: &ScreenPlacement, (r, align): ([f32; 4], [i32; 2])) -> [f32; 4] {
    let (x, w) = sp.axis(0, r[0], r[2], align[0]);
    let (y, h) = sp.axis(1, r[1], r[3], align[1]);
    [x, y, w, h]
}

/// `CG_AlignHudElemX` / `Y` (Mac 0x1e0178, 0x1e01c2): 1 centres on `at`,
/// 2 ends there, anything else starts there.
fn align_org(align: i32, at: f32, len: f32) -> f32 {
    match align {
        1 => at - 0.5 * len,
        2 => at - len,
        _ => at,
    }
}

/// The real-pixel top-left of an element `w` by `h` grid units placed by
/// `org` and `screen` at grid `(x, y)`.
fn elem_origin(
    sp: &ScreenPlacement,
    (x, y): (f32, f32),
    (w, h): (f32, f32),
    org: i32,
    screen: i32,
) -> [f32; 2] {
    let px = sp
        .axis(0, align_org(org >> 2 & 3, x, w), w, screen >> 3 & 7)
        .0;
    let py = sp.axis(1, align_org(org & 3, y, h), h, screen & 7).0;
    [px, py]
}

/// Where a `w` by `h` piece of `e` is drawn at `now`, in a box at least `box_h` high. A still
/// element's box stands on a whole pixel (`round`); mid-move it lerps between its two places,
/// unrounded (`CG_GetHudElemInfo`, Mac 0x1e047c; cod2-fonts-menus.md 3).
fn position(
    sp: &ScreenPlacement,
    e: &HudElem,
    (w, h): (f32, f32),
    box_h: f32,
    now: i32,
    round: fn(f32) -> f32,
) -> [f32; 2] {
    let to = |h| elem_origin(sp, (e.x, e.y), (w, h), e.align_org, e.align_screen);
    let t = tween(e.move_start_time, e.move_time, now);
    if t < 1.0 {
        let (org, screen) = (e.from_align_org, e.from_align_screen);
        let from = elem_origin(sp, (e.from_x, e.from_y), (w, h), org, screen);
        return lerp(from, to(h), t);
    }
    let [x, y] = to(h.max(box_h));
    [round(x), round(y) + (to(h)[1] - y)]
}

/// What a clock element's needle has behind its material's name.
pub const NEEDLE: &str = "needle";

/// A clock's needle without a `duration` turns once a minute (Mac
/// 0x326644).
const CLOCK_DEG_PER_MS: f32 = 0.006;

/// A material or clock element's grid size at `now` (`CG_Draw2dHudElems`, Mac 0x1e11b8;
/// `iw3mp.exe` 0x4384a0, 0x438560). A size of 0 reads as the font height `text_h`, so a bar
/// `scaleOverTime`d from `setShader(m, 0, h)` grows from there.
fn scaled_size(e: &HudElem, text_h: f32, now: i32) -> (f32, f32) {
    let size = |w: i32, h: i32| [w, h].map(|v| if v != 0 { v as f32 } else { text_h });
    let [w, h] = lerp(
        size(e.from_width, e.from_height),
        size(e.width, e.height),
        tween(e.scale_start_time, e.scale_time, now),
    );
    (w, h)
}

/// What CoD2 and CoD4 each draw their elements with; `usize` is an element's index.
pub struct Pass<'a> {
    /// A still element's place to a whole pixel.
    pub round: fn(f32) -> f32,
    /// A text's width and height are cut to whole ones of these, so many to a grid unit.
    pub text_unit: f32,
    /// The font and the text scale.
    pub font: &'a dyn Fn(&HudElem) -> (&'a font::Font, f32),
    /// A text kind's label and text.
    pub text: &'a dyn Fn(usize) -> String,
    /// The image of a material by its index, with a suffix on its name.
    pub image: &'a dyn Fn(i32, &str) -> Option<String>,
    /// A text from a real pixel, in the glyph scale and colour given.
    pub draw: &'a DrawText<'a>,
}

type DrawText<'a> =
    dyn Fn(usize, &font::Font, &str, [f32; 2], f32, [f32; 4], &mut Vec<HudQuad>) + 'a;

/// Draws the `foreground` pass of `elems`, which stand in drawing order, but for the waypoints,
/// which stand in the world.
pub fn build(
    pass: &Pass,
    elems: &[HudElem],
    foreground: bool,
    sp: &ScreenPlacement,
    now: i32,
    out: &mut Vec<HudQuad>,
) {
    let pass_elems = (elems.iter().enumerate()).filter(|(_, e)| e.foreground == foreground);
    for (n, e) in pass_elems {
        let t = tween(e.fade_start_time, e.fade_time, now);
        let rgba = fade(e.from_color, e.color, t);
        if rgba[3] == 0.0 {
            continue;
        }
        let (f, scale) = (pass.font)(e);
        let whole = |v: f32| (v * pass.text_unit).trunc() / pass.text_unit;
        // `UI_TextHeight`: the font's em at `scale`.
        let text_h = whole(48.0 * scale);
        // Text, value, player and map names, game type and timers (0x7be), else a material (6) or
        // a clock.
        let picture = match e.kind {
            1..=5 | 7..=10 => None,
            6 | 11 | 12 => Some(scaled_size(e, text_h, now)),
            _ => continue,
        };
        // A picture's label leads it in one box, each at its own height (Mac 0x1e11b8;
        // `iw3mp.exe` 0x439f72). CoD2 adds the label's width unscaled and overlaps the two.
        let s = (pass.text)(n);
        let mut lead = 0.0;
        if !s.is_empty() {
            let px = scale / f.unit_scale();
            let k = sp.virtual_to_real[1];
            let w = whole(font::text_units(f, &s, scale));
            let both = w + picture.map_or(0.0, |(w, _)| w);
            let box_h = picture.map_or(text_h, |(_, h)| h.max(text_h));
            let [x, y] = position(sp, e, (both, text_h), box_h, now, pass.round);
            // The baseline lies `text_h` below the top, `layout`'s the tallest ascent.
            let y = y + (text_h - f.ascent(px)) * k;
            (pass.draw)(n, f, &s, [x, y], px * k, rgba, out);
            lead = w;
        }
        let Some((w, h)) = picture else {
            continue;
        };
        let [x, y] = position(sp, e, (lead + w, h), text_h, now, pass.round);
        let x = x + lead * sp.virtual_to_real[1];
        let align = [e.align_screen >> 3 & 7, e.align_screen & 7];
        let [_, _, rw, rh] = placed(sp, ([0.0, 0.0, w, h], align));
        if let Some(face) = (pass.image)(e.material, "") {
            out.push(HudQuad::rect([x, y, rw, rh], rgba, face));
        }
        if e.kind == 6 {
            continue;
        }
        // A clock's needle turns about the centre, once a minute or once a `duration`
        // (`iw3mp.exe` 0x439000).
        let ms = super::hudelem::timer_ms(e.kind - 3, e.time, now) as f32;
        let angle = if e.duration == 0 {
            ms * CLOCK_DEG_PER_MS
        } else {
            ms * 360.0 / e.duration as f32
        }
        .rem_euclid(360.0);
        if let Some(needle) = (pass.image)(e.material, NEEDLE) {
            out.push(rotated_pic([x, y, rw, rh], angle, rgba, needle));
        }
    }
}

/// `CG_DrawRotatedPic` (Mac 0x1a242e)'s corners: the real-pixel rect
/// `[x, y, w, h]` turned `degrees` about its centre, each axis scaled by
/// its own half size.
pub fn rotated_pic(
    [x, y, w, h]: [f32; 4],
    degrees: f32,
    rgba: [f32; 4],
    texture: impl Into<Arc<str>>,
) -> HudQuad {
    let (s, c) = degrees.to_radians().sin_cos();
    let (hw, hh) = (0.5 * w, 0.5 * h);
    let (cx, cy) = (x + hw, y + hh);
    let corner = |sx: f32, sy: f32| {
        [
            cx + c * hw * sx - s * hw * sy,
            cy + s * hh * sx + c * hh * sy,
        ]
    };
    HudQuad {
        verts: [
            corner(-1.0, -1.0),
            corner(1.0, -1.0),
            corner(1.0, 1.0),
            corner(-1.0, 1.0),
        ],
        uvs: HudQuad::UNIT_UVS,
        rgba,
        texture: texture.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1920x1080 window: the 4:3 column is 1440 wide, 240 in from the left.
    fn wide() -> ScreenPlacement {
        ScreenPlacement::new(1920.0, 1080.0)
    }

    #[test]
    fn a_bar_scaled_from_no_width_grows_from_the_font_height() {
        // sd's plant bar: `setShader("white", 0, 8)`, then
        // `scaleOverTime(5, 192, 8)` at 1000.
        let e = HudElem {
            width: 192,
            height: 8,
            from_width: 0,
            from_height: 8,
            scale_start_time: 1000,
            scale_time: 5000,
            ..HudElem::default()
        };
        assert_eq!(scaled_size(&e, 12.0, 1000), (12.0, 8.0));
        assert_eq!(scaled_size(&e, 12.0, 3500), (102.0, 8.0));
        assert_eq!(scaled_size(&e, 12.0, 6000), (192.0, 8.0));
    }

    #[test]
    fn each_screen_alignment_places_its_own_frame() {
        let sp = wide();
        // SUBLEFT: the 4:3 column; LEFT: the window's edge.
        assert_eq!(sp.axis(0, 0.0, 640.0, 0), (240.0, 1440.0));
        assert_eq!(sp.axis(0, 10.0, 0.0, 1).0, 22.5);
        assert_eq!(sp.axis(0, 0.0, 0.0, 2).0, 960.0);
        assert_eq!(sp.axis(0, -10.0, 0.0, 3).0, 1920.0 - 22.5);
        // FULLSCREEN stretches the grid over the window, NOSCALE is pixels.
        assert_eq!(sp.axis(0, 640.0, 640.0, 4), (1920.0, 1920.0));
        assert_eq!(sp.axis(0, 7.0, 3.0, 5), (7.0, 3.0));
        assert_eq!(sp.axis(1, 480.0, 0.0, 0).0, 1080.0);
        assert_eq!(sp.axis(1, -20.0, 0.0, 3).0, 1080.0 - 45.0);
        // A 4:3 window: SUBLEFT and LEFT agree.
        let sq = ScreenPlacement::new(640.0, 480.0);
        assert_eq!(sq.axis(0, 5.0, 1.0, 0), sq.axis(0, 5.0, 1.0, 1));
    }

    /// At 3840x1600 fullscreen `auto` (16:9) stretches the 4:3 column to 2880,
    /// windowed keeps it square at 2133, as does `vc_windowAspect 1`.
    #[test]
    fn cod4_placement_follows_the_display_pixel_aspect() {
        let close = |a: f32, b: f32| (a - b).abs() < 0.05;
        let full = ScreenPlacement::scr_place(3840.0, 1600.0, 16.0 / 9.0 * 1600.0 / 3840.0);
        let (x, w) = full.axis(0, 0.0, 640.0, 0);
        assert!(close(x, 480.0) && close(w, 2880.0), "{x} {w}");
        assert_eq!(full.axis(0, 0.0, 0.0, 1).0, 0.0);
        assert_eq!(full.axis(0, 0.0, 0.0, 3).0, 3840.0);
        let square = ScreenPlacement::scr_place(3840.0, 1600.0, 1.0);
        let (x, w) = square.axis(0, 0.0, 640.0, 0);
        assert!(close(x, 853.33) && close(w, 2133.33), "{x} {w}");
        // the compass's -8 and the weapon info's right edge
        assert!(close(square.axis(0, -8.0, 0.0, 1).0, -26.67));
        assert_eq!(square.axis(0, 0.0, 0.0, 3).0, 3840.0);
        // a piece centred on the grid's middle stays on the window's
        let (x, w) = square.axis(0, -250.0, 500.0, 2);
        assert!(close(x + 0.5 * w, 1920.0), "{x} {w}");
        // FULLSCREEN spans the window
        assert_eq!(square.axis(0, 0.0, 640.0, 4), (0.0, 3840.0));
        // 1.7 fullscreen `standard` on a 16:9 screen: the column is the screen
        let std = ScreenPlacement::scr_place(1920.0, 1080.0, 4.0 / 3.0 * 1080.0 / 1920.0);
        assert!(close(std.axis(0, 0.0, 640.0, 0).1, 1920.0));
    }

    #[test]
    fn org_alignment_shifts_by_the_elements_own_size() {
        let sp = ScreenPlacement::new(640.0, 480.0);
        let e = |org, screen| HudElem {
            x: 100.0,
            y: 50.0,
            align_org: org,
            align_screen: screen,
            ..HudElem::default()
        };
        // Centre and right of x, bottom of y.
        assert_eq!(
            position(
                &sp,
                &e(1 << 2 | 2, 0),
                (40.0, 10.0),
                0.0,
                0,
                f32::round_ties_even
            ),
            [80.0, 40.0]
        );
        assert_eq!(
            position(
                &sp,
                &e(2 << 2, 0),
                (40.0, 10.0),
                0.0,
                0,
                f32::round_ties_even
            ),
            [60.0, 50.0]
        );
        // RIGHT / BOTTOM screen alignment with negative offsets.
        let br = HudElem {
            x: -10.0,
            y: -10.0,
            ..e(2 << 2 | 2, 3 << 3 | 3)
        };
        assert_eq!(
            position(&sp, &br, (40.0, 10.0), 0.0, 0, f32::round_ties_even),
            [590.0, 460.0]
        );
    }

    #[test]
    fn a_move_lerps_between_both_placements() {
        let sp = ScreenPlacement::new(640.0, 480.0);
        let e = HudElem {
            x: 100.0,
            from_x: 0.0,
            move_start_time: 1000,
            move_time: 200,
            ..HudElem::default()
        };
        assert_eq!(
            position(&sp, &e, (0.0, 0.0), 0.0, 1000, f32::round_ties_even)[0],
            0.0
        );
        assert_eq!(
            position(&sp, &e, (0.0, 0.0), 0.0, 1100, f32::round_ties_even)[0],
            50.0
        );
        assert_eq!(
            position(&sp, &e, (0.0, 0.0), 0.0, 1200, f32::round_ties_even)[0],
            100.0
        );
        // 1.6 pixels to a grid unit: whole ones only while it stands still.
        let sp = ScreenPlacement::new(1024.0, 768.0);
        let e = HudElem {
            y: 101.0,
            from_y: 101.0,
            align_org: 1,
            from_align_org: 1,
            ..e
        };
        let at = |now| position(&sp, &e, (0.0, 10.0), 20.0, now, f32::round_ties_even);
        assert!((at(1100)[1] - (101.0 - 5.0) * 1.6).abs() < 1e-3, "moving");
        // The box of 20 starts at 145.6, the piece 5 units into it.
        assert_eq!(at(1200), [160.0, 146.0 + 8.0], "its last frame stands");
        // 2.5 and 572.5 px on 600 lines, 4.5 on 1080: a true half goes to even, but CoD2's
        // vertical scale is an ulp over 1.25 and its SUBLEFT adds the residue.
        let at = |sp: ScreenPlacement, align_screen| {
            let e = HudElem {
                x: 458.0,
                y: 2.0,
                align_screen,
                ..HudElem::default()
            };
            position(&sp, &e, (0.0, 0.0), 0.0, 0, f32::round_ties_even)
        };
        let small = ScreenPlacement::new(800.0, 600.0);
        assert_eq!(at(small, 0), [573.0, 3.0], "CoD2 SUBLEFT");
        assert_eq!(at(small, 1 << 3), [572.0, 3.0], "CoD2 LEFT");
        assert_eq!(at(ScreenPlacement::new(1920.0, 1080.0), 0)[1], 4.0);
        let cod4 = ScreenPlacement::scr_place(800.0, 600.0, 1.0);
        assert_eq!(at(cod4, 0), [572.0, 2.0], "CoD4 divides");
    }

    #[test]
    fn foreground_splits_the_passes() {
        let fonts = super::super::hudelem::tests::test_fonts();
        let mat = |material, foreground| HudElem {
            kind: 6,
            width: 10,
            height: 10,
            color: [255; 4],
            foreground,
            material,
            ..HudElem::default()
        };
        let labelled = HudElem {
            label: 1,
            x: 100.0,
            y: 100.0,
            align_org: 1 << 2 | 2,
            ..mat(4, true)
        };
        let elems = [mat(1, false), mat(3, true), mat(2, false), labelled];
        let font = fonts.pick(font::Slot::Default, 0.25, 480.0);
        let pass = Pass {
            round: f32::round_ties_even,
            text_unit: 1.0,
            font: &|_| (font, 0.25),
            text: &|n| ["", "ab"][elems[n].label as usize].into(),
            image: &|i, suffix| Some(format!("m{i}{suffix}")),
            draw: &|_, _, s, [x, y], _, rgba, out| {
                out.push(HudQuad::rect([x, y, 0.0, 0.0], rgba, s));
            },
        };
        let sp = ScreenPlacement::new(1280.0, 960.0);
        let run = |foreground| {
            let mut out = Vec::new();
            build(&pass, &elems, foreground, &sp, 0, &mut out);
            out
        };
        let names = |out: &[HudQuad]| -> Vec<String> {
            out.iter().map(|q| q.texture.to_string()).collect()
        };
        assert_eq!(names(&run(false)), ["m1", "m2"]);
        let front = run(true);
        assert_eq!(names(&front), ["m3", "ab", "m4"]);
        // Centred as one box and each on its own bottom, two pixels to a grid unit.
        let wide = font::measure(font, "ab", 0.25 / font.unit_scale());
        let left = 200.0 - (wide + 10.0);
        assert!(wide > 0.0);
        let ascent = font.ascent(0.5 / font.unit_scale());
        let [x, y] = front[1].verts[0];
        assert_eq!([x, y + ascent], [left, 200.0], "the label's baseline");
        assert_eq!(front[2].verts[0], [left + 2.0 * wide, 180.0], "its picture");
    }
}
