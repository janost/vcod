//! The list boxes the UI feeds (`FEEDER_*`): one click, key, wheel and paint
//! path over what each list holds. [`listbox`] has the geometry.

use std::ops::{Index, IndexMut, Range};
use std::time::Instant;

use vcod_common::localize::Localized;
use vcod_common::ui_menu::{
    Column, FEEDER_ALLMAPS, FEEDER_MODS, FEEDER_MUTELIST, FEEDER_PLAYER_LIST,
    FEEDER_PLAYER_PROFILES, FEEDER_SERVERS, FEEDER_SERVERSTATUS, ITEM_TYPE_LISTBOX, UiItem,
};
use winit::keyboard::KeyCode;

use super::browser::Cell;
use super::lists::{ModRow, visible_rows};
use super::paint::{Painter, truncate_visible};
use super::script::Trigger;
use super::{DOUBLE_CLICK, SCROLLBAR_SIZE, Ui, UiEffect, listbox};
use crate::console::shell::Shell;
use crate::hud::HudQuad;

/// A list box's feeder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum List {
    Maps,
    Servers,
    Mods,
    Players,
    /// CoD2's; the player list's rows, pick and scroll (`UI_FeederCount`, Mac 0x156946).
    Mutes,
    Profiles,
    /// The server info popup's, which has no pick (`notselectable`).
    Status,
}

impl List {
    pub(super) fn of(item: &UiItem) -> Option<List> {
        if item.kind != ITEM_TYPE_LISTBOX {
            return None;
        }
        Some(match item.feeder? {
            FEEDER_ALLMAPS => List::Maps,
            FEEDER_SERVERS => List::Servers,
            FEEDER_MODS => List::Mods,
            FEEDER_PLAYER_LIST => List::Players,
            FEEDER_MUTELIST => List::Mutes,
            FEEDER_PLAYER_PROFILES => List::Profiles,
            FEEDER_SERVERSTATUS => List::Status,
            _ => return None,
        })
    }
}

/// The first row each list draws.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Tops([usize; 7]);

impl Tops {
    fn slot(list: List) -> usize {
        match list {
            List::Mutes => List::Players as usize,
            l => l as usize,
        }
    }
}

impl Index<List> for Tops {
    type Output = usize;
    fn index(&self, list: List) -> &usize {
        &self.0[Self::slot(list)]
    }
}

impl IndexMut<List> for Tops {
    fn index_mut(&mut self, list: List) -> &mut usize {
        &mut self.0[Self::slot(list)]
    }
}

/// A row to paint: its cells from column 0, and whether it is the picked one.
struct Row {
    cells: Vec<Cell>,
    picked: bool,
}

impl Ui {
    pub(super) fn list_len(&self, list: List) -> usize {
        match list {
            List::Maps => self.active_maps().len(),
            List::Servers => self.browser.row_count(),
            List::Mods => self.mods.len(),
            List::Players | List::Mutes => self.players.len(),
            List::Profiles => self.profiles.len(),
            List::Status => self.status.as_ref().map_or(0, |q| q.rows.len()),
        }
    }

    /// The picked row.
    fn list_row(&self, list: List) -> Option<usize> {
        match list {
            List::Maps => Some(self.map_row),
            List::Servers => {
                let picked = self.selected?;
                self.browser.rows().iter().position(|s| s.addr == picked)
            }
            List::Mods => self.mod_selected,
            List::Players | List::Mutes => Some(self.player_row),
            List::Profiles => Some(self.profiles.row),
            List::Status => None,
        }
    }

    /// `UI_FeederSelection` for a click or a key on `row`.
    fn select_row(&mut self, list: List, row: usize, out: &mut Vec<UiEffect>) {
        match list {
            List::Maps => self.map_row = row,
            List::Servers => self.selected = self.browser.rows().get(row).map(|s| s.addr),
            List::Mods => self.mod_selected = Some(row),
            List::Players | List::Mutes => self.player_row = row,
            List::Profiles => self.select_profile(row, out),
            List::Status => {}
        }
    }

    /// `UI_FeederItemText` and `UI_FeederItemImage` for `rows`: a map's `longname`
    /// (0x4000c6c0), a mod's description, else its directory (0x4000caa9), the players'
    /// names (0x4000ca50), `MP_MUTED` ahead of them in the mute list (Mac 0x152e8a).
    fn list_rows(&self, list: List, rows: Range<usize>, loc: &Localized) -> Vec<Row> {
        let picked = match list {
            List::Servers => None,
            _ => self.list_row(list),
        };
        let row = |i: usize, cells: Vec<Cell>| Row {
            cells,
            picked: picked == Some(i),
        };
        let text = |s: &str| vec![Cell::Text(s.to_string())];
        match list {
            List::Maps => {
                let maps = self.active_maps();
                rows.map(|i| row(i, text(&maps[i].long_name))).collect()
            }
            List::Servers => (self.browser.rows()[rows].iter())
                .map(|s| Row {
                    cells: (self.browser.columns.iter())
                        .map(|&column| self.list_cell(s, column))
                        .collect(),
                    picked: self.selected == Some(s.addr),
                })
                .collect(),
            List::Mods => rows
                .map(|i| {
                    let name = match &self.mods[i] {
                        ModRow::Uo => "United Offensive",
                        ModRow::Mod(m) if m.description.is_empty() => &m.dir,
                        ModRow::Mod(m) => &m.description,
                    };
                    row(i, text(name))
                })
                .collect(),
            List::Players => rows.map(|i| row(i, text(&self.players[i]))).collect(),
            List::Mutes => {
                let word = loc.message("MP_MUTED");
                rows.map(|i| {
                    let client = self.player_clients.get(i).copied().unwrap_or(u32::MAX);
                    let muted = client < 64 && self.muted >> client & 1 != 0;
                    let mut cells = text(if muted { &word } else { "" });
                    cells.extend(text(&self.players[i]));
                    row(i, cells)
                })
                .collect()
            }
            List::Profiles => rows
                .map(|i| row(i, text(self.profiles.name_at(i).unwrap_or_default())))
                .collect(),
            // A cell holding a localized key prints its text.
            List::Status => (self.status.iter().flat_map(|q| &q.rows[rows.clone()]))
                .map(|r| Row {
                    cells: (r.iter())
                        .map(|c| Cell::Text(loc.translate(c).into_owned()))
                        .collect(),
                    picked: false,
                })
                .collect(),
        }
    }

    /// A list that got shorter keeps a first row its scroll bar can reach. Two lists of
    /// one feeder can share a menu, one of them hidden, so only a shown one counts.
    pub(super) fn clamp_tops(&mut self, shell: &Shell) {
        let mut tops = self.tops;
        for &m in &self.open {
            for (i, item) in self.menus[m].items.iter().enumerate() {
                if let Some(list) = List::of(item)
                    && tops[list] > 0
                    && self.shown(m, i, shell)
                {
                    let max = listbox::max_scroll(item, self.list_len(list));
                    tops[list] = tops[list].min(max);
                }
            }
        }
        self.tops = tops;
    }

    /// A held scroll bar arrow steps its list on `Scroll_ListBox_AutoFunc`'s
    /// clock. The capture freezes the item's part flags, so it keeps
    /// stepping wherever the cursor goes until the button comes up.
    pub(super) fn repeat_arrow(&mut self, now: Instant) {
        let Some(((m, i), part, mut repeat)) = self.arrow_hold else {
            return;
        };
        let due = repeat.due(now);
        self.arrow_hold = Some(((m, i), part, repeat));
        let Some(item) = self.menus.get(m).and_then(|menu| menu.items.get(i)) else {
            return;
        };
        if let Some(list) = List::of(item).filter(|_| due) {
            self.tops[list] = listbox::click(item, self.list_len(list), self.tops[list], part);
        }
    }

    /// `Item_ListBox_HandleKey` (0x40011da0) on `K_MOUSE1` or `K_MOUSE2` in the list
    /// `at`: the bar scrolls, a row is picked, and a second click on it runs `doubleClick`.
    /// `captured`: the press ended a capture and starts none.
    pub(super) fn list_click(
        &mut self,
        list: List,
        at: (usize, usize),
        now: Instant,
        captured: bool,
        shell: &Shell,
        out: &mut Vec<UiEffect>,
    ) {
        let item = self.menus[at.0].items[at.1].clone();
        let (len, top) = (self.list_len(list), self.tops[list]);
        if let Some(part) = listbox::part_at(&item, len, top, self.cursor) {
            // `Item_StartCapture` (0x40012dd0): an arrow repeats, the
            // thumb drags; the page areas step once.
            match part {
                _ if captured => {}
                listbox::Part::Thumb => self.thumb_drag = Some(at),
                listbox::Part::Up | listbox::Part::Down => {
                    self.arrow_hold = Some((at, part, listbox::Repeat::new(now)));
                }
                listbox::Part::PageUp | listbox::Part::PageDown => {}
            }
            self.tops[list] = listbox::click(&item, len, top, part);
            return;
        }
        let row = listbox::row_at(&item, self.cursor[1], top);
        if row >= len {
            return;
        }
        // The rows can move between two clicks: the second one counts on the picked row only.
        let double = self
            .last_list_click
            .is_some_and(|(t, l, r)| (l, r) == (list, row) && now - t < DOUBLE_CLICK)
            && self.list_row(list) == Some(row);
        self.last_list_click = (!double).then_some((now, list, row));
        self.select_row(list, row, out);
        self.item_action(at.0, &item, shell, out);
        if double {
            self.run(at.0, &item.double_click, Trigger::Player, shell, out);
        }
    }

    /// `Item_ListBox_HandleKey` (0x40011da0) for a key with the cursor over a list;
    /// false when the key is not the list's.
    pub(super) fn list_key(&mut self, code: KeyCode, out: &mut Vec<UiEffect>) -> bool {
        let Some((m, i)) = self.hover else {
            return false;
        };
        let item = &self.menus[m].items[i];
        let Some(list) = List::of(item) else {
            return false;
        };
        let (len, top) = (self.list_len(list), self.tops[list]);
        if list == List::Status {
            let Some(top) = listbox::scroll_key(item, len, top, code) else {
                return false;
            };
            self.tops[list] = top;
            return true;
        }
        let picked = self.list_row(list);
        let Some((top, row)) = listbox::key(item, len, top, picked.unwrap_or(0), code) else {
            return false;
        };
        // vcod's own: with no server picked an arrow picks the first.
        let row = match code {
            KeyCode::ArrowUp | KeyCode::ArrowDown | KeyCode::Numpad8 | KeyCode::Numpad2
                if list == List::Servers && picked.is_none() =>
            {
                0
            }
            _ => row,
        };
        self.tops[list] = top.min(row);
        self.select_row(list, row, out);
        true
    }

    /// The wheel's list scroll: a row of the list under the cursor, half a page in a menu
    /// with the server list; false when no list takes it.
    pub(super) fn wheel_scroll(&mut self, top: usize, up: bool) -> bool {
        if let Some((m, i)) = self.hover.filter(|&(m, _)| m == top) {
            let item = &self.menus[m].items[i];
            if let Some(list) = List::of(item).filter(|&l| l != List::Servers) {
                let part = match up {
                    true => listbox::Part::Up,
                    false => listbox::Part::Down,
                };
                self.tops[list] = listbox::click(item, self.list_len(list), self.tops[list], part);
                return true;
            }
        }
        let servers = (self.menus[top].items.iter()).find(|i| List::of(i) == Some(List::Servers));
        let Some(n) = servers.map(visible_rows) else {
            return false;
        };
        let first = self.tops[List::Servers];
        self.tops[List::Servers] = if up {
            first.saturating_sub(n / 2)
        } else {
            (first + n / 2).min(self.browser.row_count().saturating_sub(n))
        };
        true
    }

    /// `Item_ListBox_Paint` (0x400159b0): the bar, then from the first row as many as fit
    /// whole, the picked one outlined. A cell's icon is a square of the column's width from
    /// half a row down, and takes no text align.
    pub(super) fn paint_list(
        &self,
        p: &Painter,
        list: List,
        item: &UiItem,
        thumb: Option<f32>,
        loc: &Localized,
        out: &mut Vec<HudQuad>,
    ) {
        let (len, top) = (self.list_len(list), self.tops[list]);
        listbox::paint(p, item, len, top, thumb, out);
        // A list with no `columns` prints its first cell whole.
        let whole = [Column {
            pos: 0.0,
            width: 0.0,
            max_chars: 0,
        }];
        let columns = match item.columns.as_slice() {
            [] => &whole[..],
            c => c,
        };
        let [x, y, w, _] = item.rect;
        let eh = item.element_height.max(1.0);
        let (x, mut y) = (x + 1.0, y + 1.0);
        let end = len.min(top + visible_rows(item));
        for row in self.list_rows(list, top.min(end)..end, loc) {
            for (cell, col) in row.cells.iter().zip(columns) {
                match cell {
                    Cell::Image(shader) => {
                        let r = [x + 4.0 + col.pos, y - 1.0 + eh * 0.5, col.width, col.width];
                        p.quad(r, [1.0; 4], shader, out);
                    }
                    Cell::Text(text) => p.text(
                        &truncate_visible(text, col.max_chars),
                        x + 4.0 + col.pos + item.text_align_x,
                        y + eh + item.text_align_y,
                        item,
                        item.fore,
                        item.text_style,
                        out,
                    ),
                }
            }
            if row.picked {
                let r = [x, y, w - SCROLLBAR_SIZE - 4.0, eh - 1.0];
                p.fill(r, item.outline_color, out);
            }
            y += eh;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::status::StatusQuery;
    use super::super::tests::ui_with_menu;

    impl List {
        fn fed_by(feeder: i32) -> Option<List> {
            List::of(&UiItem {
                kind: ITEM_TYPE_LISTBOX,
                feeder: Some(feeder),
                ..UiItem::default()
            })
        }
    }

    impl Ui {
        /// The row count and the first row drawn of a list box.
        pub(in crate::frontend) fn list_scroll(&self, item: &UiItem) -> Option<(usize, usize)> {
            let list = List::of(item)?;
            Some((self.list_len(list), self.tops[list]))
        }
    }

    /// The list tests name a list by its feeder.
    impl Index<i32> for Tops {
        type Output = usize;
        fn index(&self, feeder: i32) -> &usize {
            &self[List::fed_by(feeder).expect("a list")]
        }
    }

    impl IndexMut<i32> for Tops {
        fn index_mut(&mut self, feeder: i32) -> &mut usize {
            &mut self[List::fed_by(feeder).expect("a list")]
        }
    }

    /// A menu of one list with 14 unit rows on `feeder`.
    fn ui_with_list(feeder: i32) -> Ui {
        let mut ui = ui_with_menu(&format!(
            r#"{{ menuDef {{ name "main" rect 0 0 640 480
              itemDef {{ name list rect 380 150 250 260 type 6 elementheight 14 visible 1
                feeder {feeder} doubleclick {{ play "twice" }} }} }} }}"#
        ));
        ui.open_main(&Shell::new(), &mut Vec::new());
        ui.mouse_move(400.0, 160.0, 640.0, 480.0, &Shell::new());
        ui
    }

    #[test]
    fn the_wheel_the_keys_and_a_double_click_work_on_every_list() {
        let shell = Shell::new();
        let players = tempfile::tempdir().unwrap();
        for n in 0..40 {
            std::fs::create_dir(players.path().join(format!("player{n:02}"))).unwrap();
        }
        let mut ui = ui_with_list(FEEDER_PLAYER_PROFILES);
        ui.set_profiles_dir(players.path().to_path_buf());
        ui.profile_script("addPlayerProfiles", &shell, &mut Vec::new());
        ui.wheel(true, &shell);
        assert_eq!((ui.tops[List::Profiles], ui.profiles.row), (1, 0));
        let (taken, out) = ui.key(KeyCode::End, &shell);
        assert!(taken);
        assert_eq!((ui.tops[List::Profiles], ui.profiles.row), (40 - 18, 39));
        let set = r#"set ui_playerProfileSelected "player39""#;
        assert_eq!(out, [UiEffect::Command(set.into())]);

        let mut ui = ui_with_list(FEEDER_MUTELIST);
        ui.offer_clients(Instant::now(), || {
            (0..40).map(|n| (n, format!("p{n}"))).collect()
        });
        let t0 = Instant::now();
        assert_eq!(ui.click(t0, &shell), []);
        assert_eq!(ui.click(t0, &shell), [UiEffect::Sound("twice".into())]);
        assert_eq!(ui.click(t0, &shell), [], "a third click starts over");

        // The server info list has no pick: its keys scroll.
        let mut ui = ui_with_list(FEEDER_SERVERSTATUS);
        let rows = vec![Default::default(); 40];
        ui.status = Some(StatusQuery::with_rows(rows));
        for (code, top) in [
            (KeyCode::ArrowDown, 1),
            (KeyCode::PageDown, 19),
            (KeyCode::End, 23),
            (KeyCode::ArrowUp, 22),
            (KeyCode::PageUp, 4),
            (KeyCode::Home, 0),
        ] {
            assert!(ui.key(code, &shell).0);
            assert_eq!(ui.tops[List::Status], top, "{code:?}");
        }
    }

    #[test]
    fn the_mute_list_scrolls_with_the_player_list_and_others_apart() {
        let mut t = Tops::default();
        t[FEEDER_MUTELIST] = 3;
        t[FEEDER_MODS] = 5;
        assert_eq!(t[FEEDER_PLAYER_LIST], 3);
        assert_eq!((t[FEEDER_MODS], t[FEEDER_SERVERS]), (5, 0));
        assert_eq!(List::fed_by(1), None, "a feeder vcod does not fill");
    }
}
