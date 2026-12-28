//! A vertical list box's scroll bar, as `ui_mp_x86.dll` 1.1 draws and works
//! it (docs/research/cod11-front-end.md, section 19): the
//! arrows, the bar and the thumb on the right edge, a click on each part,
//! the thumb's drag, a held arrow's repeat and the keys over the list. CoD4's
//! menus (`play::cod4_menus`) work theirs through it too ([`ListRule`]).

use std::time::{Duration, Instant};

use vcod_common::ui_menu::UiItem;
use winit::keyboard::KeyCode;

use super::SCROLLBAR_SIZE;
use super::paint::Painter;
use crate::hud::HudQuad;

const ARROW_UP: &str = "ui/assets/scrollbar_arrow_up_a.tga";
const ARROW_DOWN: &str = "ui/assets/scrollbar_arrow_dwn_a.tga";
const BAR: &str = "ui/assets/scrollbar.tga";
const THUMB: &str = "ui/assets/scrollbar_thumb.tga";

/// Whose list box it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListRule {
    /// And UO's and CoD2's.
    Cod1,
    /// iw3mp.exe 0x54eea0 (cod4-hud.md 12.6.1). vcod's last first row fills the page, where
    /// CoD1's is one past it.
    Cod4,
}

/// A list box on the menu grid.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ListGeom {
    pub(crate) rect: [f32; 4],
    pub(crate) row_h: f32,
    /// Rows a page holds.
    pub(crate) page: usize,
    pub(crate) rule: ListRule,
}

impl From<&UiItem> for ListGeom {
    /// `rect.h / elementHeight` truncated (0x40011e1b).
    fn from(item: &UiItem) -> ListGeom {
        let row_h = item.element_height.max(1.0);
        ListGeom {
            rect: item.rect,
            row_h,
            page: (item.rect[3] / row_h).max(0.0) as usize,
            rule: ListRule::Cod1,
        }
    }
}

/// A key a list box takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

impl ListKey {
    pub(crate) fn of(code: KeyCode) -> Option<ListKey> {
        Some(match code {
            KeyCode::ArrowUp | KeyCode::Numpad8 => ListKey::Up,
            KeyCode::ArrowDown | KeyCode::Numpad2 => ListKey::Down,
            KeyCode::PageUp | KeyCode::Numpad9 => ListKey::PageUp,
            KeyCode::PageDown | KeyCode::Numpad3 => ListKey::PageDown,
            KeyCode::Home | KeyCode::Numpad7 => ListKey::Home,
            KeyCode::End | KeyCode::Numpad1 => ListKey::End,
            _ => return None,
        })
    }
}

/// The part of the bar under a point (`Item_ListBox_OverLB`, 0x40011840:
/// the window flags 0x800, 0x1000, 0x2000, 0x4000, 0x8000).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Up,
    Down,
    Thumb,
    PageUp,
    PageDown,
}

/// `Item_ListBox_MaxScroll` (0x400115a0): the last first row, one past a
/// full last page.
pub(crate) fn max_scroll(list: impl Into<ListGeom>, len: usize) -> usize {
    let list = list.into();
    let past = match list.rule {
        ListRule::Cod1 => 1,
        ListRule::Cod4 => 0,
    };
    (len + past).saturating_sub(list.page)
}

/// `Item_ListBox_ThumbPosition` (0x400115f0, iw3mp.exe 0x54e2e0): the thumb's
/// top. CoD1's is an int.
pub(crate) fn thumb_y(list: impl Into<ListGeom>, len: usize, top: usize) -> f32 {
    let list = list.into();
    let max = max_scroll(list, len);
    let step = if max > 0 {
        (list.rect[3] - 2.0 * SCROLLBAR_SIZE - 2.0 - SCROLLBAR_SIZE) / max as f32
    } else {
        0.0
    };
    let y = list.rect[1] + 1.0 + SCROLLBAR_SIZE + step * top as f32;
    match list.rule {
        ListRule::Cod1 => y.trunc(),
        ListRule::Cod4 => y,
    }
}

fn inside(r: [f32; 4], p: [f32; 2]) -> bool {
    super::contains(r, p)
}

/// `Item_ListBox_OverLB` for a vertical list.
pub(crate) fn part_at(
    list: impl Into<ListGeom>,
    len: usize,
    top: usize,
    p: [f32; 2],
) -> Option<Part> {
    let list = list.into();
    let [x, y, w, h] = list.rect;
    let bx = x + w - SCROLLBAR_SIZE;
    let s = SCROLLBAR_SIZE;
    let thumb = thumb_y(list, len, top);
    [
        (Part::Up, [bx, y, s, s]),
        (Part::Down, [bx, y + h - s, s, s]),
        (Part::Thumb, [bx, thumb, s, s]),
        (Part::PageUp, [bx, y + s, s, thumb - (y + s)]),
        (Part::PageDown, [bx, thumb + s, s, y + h - s - (thumb + s)]),
    ]
    .into_iter()
    .find(|&(_, r)| inside(r, p))
    .map(|(part, _)| part)
}

/// A click on `part` (`Item_ListBox_HandleKey`, 0x40011f67): the first row
/// after it. The thumb only starts a drag.
pub(crate) fn click(list: impl Into<ListGeom>, len: usize, top: usize, part: Part) -> usize {
    let list = list.into();
    let (max, page) = (max_scroll(list, len), list.page);
    match part {
        Part::Up => top.saturating_sub(1),
        Part::Down => (top + 1).min(max),
        Part::PageUp => top.saturating_sub(page),
        Part::PageDown => (top + page).min(max),
        Part::Thumb => top,
    }
}

/// The first row for the thumb dragged to `cursor_y`
/// (`Scroll_ListBox_ThumbFunc`, 0x40012b90, run only when the cursor moved).
pub(crate) fn drag(list: impl Into<ListGeom>, len: usize, cursor_y: f32) -> usize {
    let list = list.into();
    let start = list.rect[1] + SCROLLBAR_SIZE + 1.0;
    let span = list.rect[3] - 2.0 * SCROLLBAR_SIZE - 2.0 - SCROLLBAR_SIZE;
    let max = max_scroll(list, len);
    if span <= 0.0 {
        return 0;
    }
    let pos = (cursor_y - start - SCROLLBAR_SIZE / 2.0) * max as f32 / span;
    (pos.max(0.0) as usize).min(max)
}

/// A held scroll bar arrow (`Scroll_ListBox_AutoFunc`, 0x40012b20, armed
/// by `Item_StartCapture`, 0x40012dd0): the press steps once, the next step
/// comes 500 ms on, and the gap shrinks by 40 ms every 150 ms down to 20.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Repeat {
    next_scroll: Instant,
    next_adjust: Instant,
    adjust_ms: u64,
}

impl Repeat {
    pub(crate) fn new(now: Instant) -> Repeat {
        Repeat {
            next_scroll: now + Duration::from_millis(500),
            next_adjust: now + Duration::from_millis(150),
            adjust_ms: 500,
        }
    }

    /// Once a frame while the button is down: true when the arrow steps.
    pub(crate) fn due(&mut self, now: Instant) -> bool {
        let step = now > self.next_scroll;
        if step {
            self.next_scroll = now + Duration::from_millis(self.adjust_ms);
        }
        if now > self.next_adjust {
            self.next_adjust = now + Duration::from_millis(150);
            if self.adjust_ms > 20 {
                self.adjust_ms -= 40;
            }
        }
        step
    }
}

/// A key over a list with `len` rows (`Item_ListBox_HandleKey`'s vertical half,
/// 0x40011da0, iw3mp.exe 0x54f088): the first row and the picked one after it, the first
/// following so the pick stays in view. With none picked an arrow picks the first row.
pub(crate) fn key(
    list: impl Into<ListGeom>,
    len: usize,
    top: usize,
    picked: Option<usize>,
    key: ListKey,
) -> (usize, usize) {
    let list = list.into();
    if len == 0 {
        return (top, 0);
    }
    let last = len - 1;
    let at = picked.unwrap_or(0);
    let row = match key {
        ListKey::Up | ListKey::Down if picked.is_none() => 0,
        ListKey::Up => at.saturating_sub(1),
        ListKey::Down => (at + 1).min(last),
        ListKey::Home => 0,
        ListKey::End => last,
        ListKey::PageUp => at.saturating_sub(list.page),
        ListKey::PageDown => (at + list.page).min(last),
    };
    let top = match key {
        ListKey::Home => 0,
        // CoD4's page keys take the first row along (0x54ed70).
        ListKey::PageUp | ListKey::PageDown if list.rule == ListRule::Cod4 => {
            scroll_key(list, len, top, key)
        }
        _ => top,
    };
    (top.min(row).max((row + 1).saturating_sub(list.page)), row)
}

/// [`key`] on a `notselectable` list (0x40011da0, list box `+0xe4`; iw3mp.exe `+0x124`): the
/// first row after it.
pub(crate) fn scroll_key(list: impl Into<ListGeom>, len: usize, top: usize, key: ListKey) -> usize {
    let list = list.into();
    let part = match key {
        ListKey::Up => Part::Up,
        ListKey::Down => Part::Down,
        ListKey::PageUp => Part::PageUp,
        ListKey::PageDown => Part::PageDown,
        ListKey::Home => return 0,
        ListKey::End => return max_scroll(list, len),
    };
    click(list, len, top, part)
}

/// `Item_ListBox_Paint`'s bar (0x400159b0): the up arrow, the bar, the down
/// arrow, then the thumb, kept above the down arrow.
pub(super) fn paint(
    p: &Painter,
    item: &UiItem,
    len: usize,
    top: usize,
    thumb_at: Option<f32>,
    out: &mut Vec<HudQuad>,
) {
    let [x, y, w, h] = item.rect;
    let s = SCROLLBAR_SIZE;
    let x = x + w - s - 1.0;
    let mut y = y + 1.0;
    p.quad([x, y, s, s], [1.0; 4], ARROW_UP, out);
    y += s - 1.0;
    let size = h - 2.0 * s;
    p.quad([x, y, s, size + 1.0], [1.0; 4], BAR, out);
    y += size - 1.0;
    p.quad([x, y, s, s], [1.0; 4], ARROW_DOWN, out);
    let thumb = thumb_at.map_or_else(|| thumb_y(item, len, top), |t| t.trunc());
    p.quad([x, thumb.min(y - s - 1.0), s, s], [1.0; 4], THUMB, out);
}

pub(crate) fn row_at(list: impl Into<ListGeom>, cursor_y: f32, top: usize) -> usize {
    let list = list.into();
    let row = ((cursor_y - list.rect[1] - 1.0) / list.row_h).floor();
    row.max(0.0) as usize + top
}

/// `Item_ListBox_ThumbDrawPosition` (0x400116a0): while dragged, the thumb
/// sits half its size above the cursor inside the bar's travel; else where
/// the first row puts it.
pub(super) fn drag_thumb(item: &UiItem, cursor_y: f32) -> Option<f32> {
    let min = item.rect[1] + SCROLLBAR_SIZE + 1.0;
    let max = item.rect[1] + item.rect[3] - 2.0 * SCROLLBAR_SIZE - 1.0;
    let half = SCROLLBAR_SIZE / 2.0;
    (cursor_y >= min + half && cursor_y <= max + half).then_some(cursor_y - half)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stock map list: `rect 404 271 192 130` less `origin -405 -135`
    /// inside `createserver_maps` at 404 137, 20 per row.
    fn map_list() -> UiItem {
        UiItem {
            rect: [403.0, 273.0, 192.0, 130.0],
            element_height: 20.0,
            ..UiItem::default()
        }
    }

    #[test]
    fn eleven_maps_scroll_six_rows_one_past_the_last_page() {
        let item = map_list();
        assert_eq!(ListGeom::from(&item).page, 6);
        assert_eq!(max_scroll(&item, 11), 6);
        assert_eq!(max_scroll(&item, 4), 0);
        // Thumb at 273 + 17, travel (130 - 50) / 6 per row.
        assert_eq!(thumb_y(&item, 11, 0), 290.0);
        assert_eq!(thumb_y(&item, 11, 3), 330.0);
    }

    #[test]
    fn the_bar_parts_step_and_page_the_first_row() {
        let item = map_list();
        let bx = 403.0 + 192.0 - 8.0;
        assert_eq!(part_at(&item, 11, 0, [bx, 280.0]), Some(Part::Up));
        assert_eq!(part_at(&item, 11, 0, [bx, 400.0]), Some(Part::Down));
        assert_eq!(part_at(&item, 11, 0, [bx, 295.0]), Some(Part::Thumb));
        assert_eq!(part_at(&item, 11, 3, [bx, 300.0]), Some(Part::PageUp));
        assert_eq!(part_at(&item, 11, 0, [bx, 350.0]), Some(Part::PageDown));
        assert_eq!(part_at(&item, 11, 0, [500.0, 300.0]), None);
        assert_eq!(click(&item, 11, 0, Part::Down), 1);
        assert_eq!(click(&item, 11, 6, Part::Down), 6);
        assert_eq!(click(&item, 11, 0, Part::Up), 0);
        assert_eq!(click(&item, 11, 1, Part::PageDown), 6);
        assert_eq!(click(&item, 11, 5, Part::PageUp), 0);
        assert_eq!(drag(&item, 11, 290.0 + 8.0), 0);
        assert_eq!(drag(&item, 11, 400.0), 6);
    }

    #[test]
    fn a_dragged_thumb_picks_the_row_its_centre_is_over() {
        for rule in [ListRule::Cod1, ListRule::Cod4] {
            // 250 tall: the thumb's top runs 17..217, a row every 20 units.
            let list = ListGeom {
                rect: [0.0, 0.0, 200.0, 250.0],
                row_h: 25.0,
                page: 9,
                rule,
            };
            let len = 10 + list.page - max_scroll(list, list.page);
            assert_eq!(max_scroll(list, len), 10, "{rule:?}");
            let half = 0.5 * SCROLLBAR_SIZE;
            for (y, first) in [
                (17.0, 0),
                (-50.0, 0),
                (117.0, 5),
                (136.0, 5),
                (217.0, 10),
                (400.0, 10),
            ] {
                assert_eq!(drag(list, len, y + half), first, "{rule:?} {y}");
            }
            for first in 0..=10 {
                let y = thumb_y(list, len, first);
                assert_eq!(drag(list, len, y + half), first);
            }
            // A list that fits has nowhere to go.
            assert_eq!(drag(list, 3, 200.0), 0);
        }
    }

    #[test]
    fn a_held_arrow_repeats_after_half_a_second_then_faster() {
        let t0 = Instant::now();
        let mut r = Repeat::new(t0);
        let steps: Vec<u64> = (1..=300)
            .map(|f| f * 10)
            .filter(|&ms| r.due(t0 + Duration::from_millis(ms)))
            .collect();
        // At 510 the gap is 380 (three 40 ms cuts by then), at 900 it is 300.
        assert_eq!(&steps[..3], &[510, 900, 1210]);
        // From 1.8 s on the gap is 20 ms: every third 10 ms frame.
        let tail: Vec<u64> = steps
            .windows(2)
            .rev()
            .take(5)
            .map(|w| w[1] - w[0])
            .collect();
        assert_eq!(tail, vec![30; 5]);
    }

    #[test]
    fn keys_move_the_selection_and_keep_it_in_view() {
        let cod1 = ListGeom::from(&map_list());
        let cod4 = ListGeom {
            rule: ListRule::Cod4,
            ..cod1
        };
        use ListKey::*;
        for (top, picked, k, want) in [
            (0, 5, Down, (1, 6)),
            (1, 1, Up, (0, 0)),
            (0, 0, End, (5, 10)),
            (5, 10, Home, (0, 0)),
            (0, 2, PageDown, (3, 8)),
        ] {
            assert_eq!(key(cod1, 11, top, Some(picked), k), want, "{k:?}");
            // CoD4's page takes the first row along.
            let want = if k == PageDown { (5, 8) } else { want };
            assert_eq!(key(cod4, 11, top, Some(picked), k), want, "CoD4 {k:?}");
        }
        assert_eq!(key(cod4, 11, 5, Some(10), PageUp), (0, 4));
        assert_eq!(key(cod1, 11, 5, Some(10), PageUp), (4, 4));
        assert_eq!(key(cod1, 11, 3, None, Down), (0, 0), "none picked");
        assert_eq!(key(cod1, 0, 0, None, End), (0, 0), "an empty list");
        assert_eq!(max_scroll(cod4, 11), 5, "no empty row after the last");
        assert_eq!(ListKey::of(KeyCode::KeyA), None);
    }
}
