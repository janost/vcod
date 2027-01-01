//! The in-game menu's controls on vcod's console (cod4-hud.md 12.6): the bind rows, the option
//! controls, the list boxes and their feeders, the `uiScript`s their buttons run, and the mute. An
//! option whose dvar vcod has no cvar for draws greyed and takes no key.

use vcod_cod4::assets::ui::{EditField, ListBox, MultiDef, TypeData};
use vcod_cod4::menuexp::{Value, atof, atoi};
use vcod_cod4::net::parse::Gamestate;
use vcod_cod4::scriptmenu::{
    Arena, ITEM_TYPE_BIND, ITEM_TYPE_DECIMALFIELD, ITEM_TYPE_DVARENUM, ITEM_TYPE_LISTBOX,
    ITEM_TYPE_MULTI, ITEM_TYPE_NUMERICFIELD, ITEM_TYPE_OWNERDRAW, ITEM_TYPE_SLIDER,
    ITEM_TYPE_UPREDITFIELD, ITEM_TYPE_VALIDFILEFIELD, ITEM_TYPE_YESNO, LayoutItem,
    UI_KEYBINDSTATUS, is_text_field,
};
use vcod_common::fguard;
use vcod_common::game::Game;

use super::ScriptMenus;
use crate::console::keys;
use crate::console::shell::{bare, quotable};
use crate::frontend::edit_field::{EditKey, EditPos, EditRule, Field, Takes, Typed};
use crate::frontend::item_rules::{
    SLIDER_H, SLIDER_W, THUMB_INSET, THUMB_TRAVEL, enum_index, slider_value, step, thumb_x,
};
use crate::frontend::listbox::{self, ListGeom, ListKey, ListRule, Part, Repeat};
use crate::hud::cod2elem::{ScreenPlacement, placed};
use crate::hud::hudelem::format_g;
use std::sync::Arc;
use winit::keyboard::KeyCode;

/// The CoD4 dvars an option control sets and the vcod cvar each is (cod4-front-end.md 9). `m_pitch`
/// is set through `uiScript update ui_mousePitch`, `snd_volume` goes to the master volume
/// ([`ScriptMenus::host_cvar`]).
const VCOD_CVARS: [(&str, &str); 42] = [
    ("customclass1", "customclass1"),
    ("customclass2", "customclass2"),
    ("customclass3", "customclass3"),
    ("customclass4", "customclass4"),
    ("customclass5", "customclass5"),
    ("sensitivity", "sensitivity"),
    ("cl_freelook", "cl_freelook"),
    ("m_filter", "m_filter"),
    ("m_pitch", "m_pitch"),
    ("r_gamma", "r_gamma"),
    ("fx_marks", "cg_marks"),
    ("cg_drawCrosshair", "cg_drawcrosshair"),
    ("sm_enable", "sm_enable"),
    ("cl_allowDownload", "cl_allowdownload"),
    ("name", "name"),
    (super::browser::SHOW_COD4X, super::browser::SHOW_COD4X),
    ("r_mode", "r_mode"),
    ("r_displayRefresh", "r_displayrefresh"),
    ("r_aaSamples", "r_aasamples"),
    ("r_vsync", "r_swapinterval"),
    ("r_glow_allowed", "r_glow_allowed"),
    ("r_zFeather", "r_zfeather"),
    ("r_dof_enable", "r_dof_enable"),
    ("r_specular", "r_specular"),
    ("r_dlightLimit", "r_dlightlimit"),
    ("r_lodScaleRigid", "r_lodscalerigid"),
    ("r_lodBiasRigid", "r_lodbiasrigid"),
    ("r_drawWater", "r_drawwater"),
    ("r_texFilterMipMode", "r_texfiltermipmode"),
    ("cg_blood", "cg_blood"),
    ("monkeytoy", "monkeytoy"),
    ("r_aspectRatio", "r_aspectratio"),
    ("r_picmip_manual", "r_picmip_manual"),
    ("r_picmip", "r_picmip"),
    ("r_picmip_bump", "r_picmip_bump"),
    ("r_picmip_spec", "r_picmip_spec"),
    ("r_texFilterAnisoMin", "r_texfilteranisomin"),
    ("ragdoll_enable", "ragdoll_enable"),
    ("winvoice_mic_reclevel", "winvoice_mic_reclevel"),
    ("winvoice_mic_scaler", "winvoice_mic_scaler"),
    ("vc_bot_minplayers", "vc_bot_minplayers"),
    ("vc_bot_skill", "vc_bot_skill"),
];

/// The graphics pages' `ui_r_*` copies whose dvar vcod has: they live in the UI's table until the
/// video restart popup or `apply_picmip_popmenu` copies them back.
const UI_VIDEO_COPIES: [&str; 10] = [
    "ui_r_mode",
    "ui_r_displayRefresh",
    "ui_r_aasamples",
    "ui_r_vsync",
    "ui_zfeather",
    "ui_r_aspectratio",
    "ui_r_picmip_manual",
    "ui_r_picmip",
    "ui_r_picmip_bump",
    "ui_r_picmip_spec",
];

/// The cvars that wait for a restart, each with its one of [`UI_VIDEO_COPIES`].
const AT_RESTART: [(&str, &str); 3] = [
    ("r_aasamples", "ui_r_aasamples"),
    ("r_aspectratio", "ui_r_aspectratio"),
    ("r_swapinterval", "ui_r_vsync"),
];

/// The Options pages' `ui_*` copies of a video or sound dvar.
fn options_copy(d: &str) -> bool {
    let d = d.to_ascii_lowercase();
    d.starts_with("ui_r_")
        || d.starts_with("ui_snd_")
        || d == "ui_zfeather"
        || d == "ui_outputconfig"
}

/// The owner draw of a call vote's game type: `ui_netGameType`'s display name, which a click steps.
pub const UI_NETGAMETYPE: i32 = 245;
/// The owner draw of Start New Server's map preview (`UI_DrawMapPreview`).
pub const UI_MAPPREVIEW: i32 = 254;
/// The feeders: the maps of `ui_netGameType`, the players and the mute list.
const FEEDER_MAPS: f32 = 4.0;
const FEEDER_PLAYERS: f32 = 7.0;
const FEEDER_MUTELIST: f32 = 20.0;

/// The keys a control takes (`Item_HandleKey`'s 200, 201, 13, 156, 157).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKey {
    Mouse1,
    Enter,
    Left,
    Right,
}

/// `mp/cod2maps.arena`'s maps and the game types (name, display name key) in `_gametypes.txt`'s
/// order.
#[derive(Clone, Debug, Default)]
pub struct Lists {
    pub maps: Vec<Arena>,
    pub gametypes: Vec<(String, String)>,
}

/// In grid units: the bar's left and top, the thumb's centre x (`Item_Slider_Paint`,
/// `Item_Slider_ThumbPosition`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slider {
    pub x: f32,
    pub y: f32,
    pub thumb: f32,
}

/// A list box scroll bar's width, and each arrow's and the thumb's side.
pub const SCROLL: f32 = 16.0;

/// In grid units: the column's left edge, the thumb's top, and the largest first row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBar {
    pub x: f32,
    pub thumb: f32,
    pub max: usize,
}

/// What holds the mouse until MOUSE1 goes up (`itemCapture`): an item it drags, a slider or a
/// list box by its thumb, or a list box's arrow.
#[derive(Clone, Copy, Debug)]
pub(super) enum Capture {
    Drag(usize),
    Arrow(usize, Part, Repeat),
}

/// What a text field's item says of its edits (`Item_TextField_HandleKey`, `iw3mp.exe` 0x54faf0).
pub fn edit_field(it: &LayoutItem) -> Field {
    let n = |f: fn(&EditField) -> i32| match &it.type_data {
        TypeData::Edit(e) => usize::try_from(f(e)).unwrap_or(0),
        _ => 0,
    };
    Field {
        rule: EditRule::Cod4,
        takes: match it.kind {
            ITEM_TYPE_NUMERICFIELD => Takes::Digits,
            ITEM_TYPE_DECIMALFIELD => Takes::Decimal,
            ITEM_TYPE_VALIDFILEFIELD => Takes::FileName,
            ITEM_TYPE_UPREDITFIELD => Takes::Upper,
            _ => Takes::Text,
        },
        max_chars: n(|e| e.max_chars),
        max_paint: n(|e| e.max_paint_chars),
        goto_next: n(|e| e.max_chars_goto_next) != 0,
    }
}

impl ScriptMenus {
    /// The call vote's lists, once the zones load.
    pub fn set_lists(&mut self, lists: Lists) {
        self.lists = lists;
        self.browser.dirty = true;
    }

    /// `None` for a dvar vcod has no cvar for.
    pub(super) fn host_cvar(&self, dvar: &str) -> Option<&'static str> {
        if dvar.eq_ignore_ascii_case("snd_volume") {
            return Some(if self.host.cvars.contains_key("snd_volume") {
                "snd_volume"
            } else {
                "mss_volume"
            });
        }
        VCOD_CVARS
            .iter()
            .find(|(d, _)| d.eq_ignore_ascii_case(dvar))
            .map(|&(_, c)| c)
    }

    /// A vcod cvar goes through the console (archived, so the config keeps it), a server's menu's
    /// for the connection only ([`Self::lend_options`]), any other dvar into the UI's table.
    pub(super) fn set_dvar(&mut self, name: &str, value: &str) {
        match self.host_cvar(name) {
            Some(c) => self.set_cvar(c, value),
            None => {
                self.ui
                    .dvars
                    .insert(name.to_ascii_lowercase(), value.to_string());
            }
        }
    }

    fn set_cvar(&mut self, c: &'static str, value: &str) {
        let value = quotable(value);
        if self.by_server() {
            self.lent.push((c, value.clone()));
        } else {
            self.console.push(format!("set {c} \"{value}\""));
        }
        self.host.cvars.insert(c.to_string(), value);
    }

    /// `uiScript setRecommended` (`iw3mp.exe` 0x4fe7a0). vcod's own: the Graphics page then shows the
    /// defaults, and what needs a restart waits on it for the restart popup's Yes.
    pub(super) fn set_recommended(&mut self, gs: &Gamestate, out: &mut Vec<String>, depth: u32) {
        let mut waiting = Vec::new();
        for (c, default) in self.host.recommended.clone() {
            match AT_RESTART.iter().find(|(n, _)| *n == c) {
                Some(&(_, copy)) if self.host.cvars.get(c) != Some(&default) => {
                    waiting.push((copy, default));
                }
                Some(_) => {}
                None => self.set_cvar(c, &default),
            }
        }
        self.push_menu("options_graphics", gs, out, depth);
        if waiting.is_empty() {
            return;
        }
        for (copy, default) in waiting {
            self.set_dvar(copy, &default);
        }
        self.ui.locals.insert("ui_showapply".into(), Value::Int(1));
        self.push_menu("vid_restart_popmenu", gs, out, depth);
    }

    /// Drawn in the menu's `disableColor`, never focused: no cvar in vcod, or disabled by its
    /// `dvarTest`.
    pub fn greyed(&self, it: &LayoutItem) -> bool {
        if it.dvar_flags & 3 != 0 && !it.dvar_enabled(1, &self.env()) {
            return true;
        }
        // `dvarEnumList` (the video modes and refresh rates): greyed while the window has listed
        // none.
        if it.kind == ITEM_TYPE_DVARENUM {
            return self.enum_entries(it).is_empty();
        }
        let option = is_text_field(it.kind)
            || matches!(
                it.kind,
                ITEM_TYPE_SLIDER | ITEM_TYPE_YESNO | ITEM_TYPE_MULTI
            );
        // The Options pages' `ui_*` copies of video and sound dvars apply through a restart: greyed
        // unless vcod has the dvar. Other `ui_*` dvars live in the UI's table.
        if option && let Some(d) = it.dvar.as_deref().filter(|d| options_copy(d)) {
            return !UI_VIDEO_COPIES.iter().any(|c| c.eq_ignore_ascii_case(d));
        }
        option
            && it.dvar.as_deref().is_none_or(|d| {
                self.host_cvar(d).is_none()
                    && !d.eq_ignore_ascii_case("ui_mousePitch")
                    && !d.eq_ignore_ascii_case("ui_name")
                    && !(self.is_front && super::front::ui_table_dvar(d))
                    && super::browser::ui_dvar(d).is_none()
            })
    }

    /// Logs each greyed option once and picks each list box's first row (`UI_FeederSelection`).
    pub(super) fn opened_controls(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        let Some(layout) = open.layout.clone() else {
            return;
        };
        let name = open.name.clone();
        for (i, it) in layout.items.iter().enumerate() {
            if self.greyed(it) {
                let d = it.dvar.clone().unwrap_or_default();
                if self.greyed.insert(d.to_ascii_lowercase()) {
                    log::info!("cod4 menu {name}: {d:?} has no vcod equivalent; drawn greyed");
                }
            }
            if it.kind == ITEM_TYPE_LISTBOX {
                self.set_list_state(i, (0, 0));
                if self.feeder_count(it.feeder) > 0 {
                    self.feeder_select(it.feeder, 0);
                }
            }
        }
    }

    pub(super) fn show_item(&mut self, menu: &str, name: &str, show: bool) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if !open.name.eq_ignore_ascii_case(menu) {
            return;
        }
        let Some(layout) = open.layout.as_mut() else {
            return;
        };
        Arc::make_mut(layout).show(name, show);
    }

    fn item(&self, i: usize) -> Option<&LayoutItem> {
        self.open.as_ref()?.layout.as_ref()?.items.get(i)
    }

    /// `Item_HandleKey` for the focused item `i`; true when it took the
    /// key. MOUSE1 reaches it only with the cursor on the item.
    pub(super) fn item_key(&mut self, i: usize, key: ItemKey) -> bool {
        let Some(it) = self.item(i).cloned() else {
            return false;
        };
        if self.greyed(&it) {
            return false;
        }
        let dvar = it.dvar.clone().unwrap_or_default();
        match it.kind {
            // `Item_YesNo_HandleKey`: `atoi`, where CoD1's reads the value as a float.
            ITEM_TYPE_YESNO => {
                let on = atoi(&self.dvar(&dvar).unwrap_or_default()) != 0;
                self.set_dvar(&dvar, if on { "0" } else { "1" });
                true
            }
            // `Item_DvarEnum_HandleKey`: the entry after (Left:
            // before) the one the dvar names, wrapping, as `%i`.
            ITEM_TYPE_DVARENUM => {
                let n = self.enum_entries(&it).len();
                let cur = self.enum_index(&it);
                let Some(next) = step(cur, n, key == ItemKey::Left).filter(|&to| to != cur) else {
                    return false;
                };
                self.set_dvar(&dvar, &next.to_string());
                true
            }
            ITEM_TYPE_MULTI => {
                let TypeData::Multi(m) = &it.type_data else {
                    return false;
                };
                let n = m.labels.len();
                let cur = self.multi_index(&dvar, m);
                let Some(next) = step(cur, n, key == ItemKey::Left).filter(|&to| to != cur) else {
                    return false;
                };
                let v = if m.str_def {
                    m.strings[next].clone()
                } else {
                    format_g(m.values[next])
                };
                self.set_dvar(&dvar, &v);
                true
            }
            // `Item_Slider_HandleKey`: the arrows step 5% of the range.
            ITEM_TYPE_SLIDER => {
                let TypeData::Edit(e) = &it.type_data else {
                    return false;
                };
                let v = atof(&self.dvar(&dvar).unwrap_or_default()) as f32;
                let step = (e.max - e.min) * 0.05;
                let v = match key {
                    ItemKey::Left => (v - step).max(e.min),
                    ItemKey::Right => (v + step).min(e.max),
                    _ => return false,
                };
                self.set_dvar(&dvar, &format_g(v));
                true
            }
            // `Item_Bind_HandleKey`: Enter or a click waits for a key.
            ITEM_TYPE_BIND => {
                if matches!(key, ItemKey::Enter | ItemKey::Mouse1) {
                    self.waiting = Some(i);
                    true
                } else {
                    false
                }
            }
            k if is_text_field(k) && matches!(key, ItemKey::Enter | ItemKey::Mouse1) => {
                self.begin_edit(i, key == ItemKey::Enter);
                true
            }
            ITEM_TYPE_OWNERDRAW if it.owner_draw != UI_NETGAMETYPE => {
                self.browser_owner_key(it.owner_draw, key != ItemKey::Left)
            }
            ITEM_TYPE_OWNERDRAW if it.owner_draw == UI_NETGAMETYPE => {
                // `UI_NetGameType_HandleKey`: a click or Enter steps on.
                let n = self.lists.gametypes.len();
                if n == 0 || !matches!(key, ItemKey::Mouse1 | ItemKey::Enter) {
                    return false;
                }
                let cur = usize::try_from(atoi(&self.dvar("ui_netGameType").unwrap_or_default()))
                    .unwrap_or(0)
                    .min(n - 1);
                let next = (cur + 1) % n;
                self.set_dvar("ui_netGameType", &next.to_string());
                self.select_first_map();
                true
            }
            _ => false,
        }
    }

    /// MOUSE1 on the focused item `i`: a slider or a list box's thumb holds the mouse for a drag
    /// (`Item_StartCapture`), and a second click on a row inside 300 ms runs the list's
    /// `doubleClick` (`Item_ListBox_HandleKey`).
    pub(super) fn click_item(
        &mut self,
        i: usize,
        size: (f32, f32),
        gs: &Gamestate,
        out: &mut Vec<String>,
    ) {
        let Some(layout) = self.open.as_ref().and_then(|o| o.layout.clone()) else {
            return;
        };
        let Some(it) = layout.items.get(i) else {
            return;
        };
        match it.kind {
            ITEM_TYPE_SLIDER if !self.greyed(it) => {
                self.drag(i, size);
                self.capture = Some(Capture::Drag(i));
            }
            ITEM_TYPE_LISTBOX => {
                let TypeData::ListBox(lb) = &it.type_data else {
                    return;
                };
                let (Some((list, len)), Some(at)) = (self.list_geom(i), self.grid_cursor(i, size))
                else {
                    return;
                };
                let start = self.list_state(i).0;
                let now = std::time::Instant::now();
                if !lb.no_scroll_bars
                    && let Some(part) = listbox::part_at(list, len, start, at)
                {
                    match part {
                        Part::Thumb => self.capture = Some(Capture::Drag(i)),
                        Part::Up | Part::Down => {
                            self.capture = Some(Capture::Arrow(i, part, Repeat::new(now)));
                        }
                        Part::PageUp | Part::PageDown => {}
                    }
                    self.scroll_list(i, part);
                    return;
                }
                let row = listbox::row_at(list, at[1], start);
                if row < len {
                    let again = self.last_list_click.is_some_and(|(t, li, lr)| {
                        li == i && lr == row && now.duration_since(t).as_millis() < 300
                    });
                    self.last_list_click = Some((now, i, row));
                    self.set_list_state(i, (start, row));
                    self.feeder_select(it.feeder, row);
                    if again && let Some(script) = &lb.double_click {
                        let from = self.open.as_ref().map(|o| o.script(true));
                        if let Some(from) = from {
                            self.run(from, script, gs, out, 0);
                        }
                    }
                }
            }
            _ => {
                self.item_key(i, ItemKey::Mouse1);
            }
        }
    }

    /// The held item follows the cursor: a slider's value, a list's first row (the thumb's centre
    /// under the cursor, cod4-hud.md 12.6).
    pub(super) fn drag(&mut self, i: usize, size: (f32, f32)) {
        let Some(layout) = self.open.as_ref().and_then(|o| o.layout.clone()) else {
            return;
        };
        let Some(it) = layout.items.get(i) else {
            return;
        };
        match it.kind {
            ITEM_TYPE_SLIDER => {
                let (TypeData::Edit(e), Some(s), Some(d)) =
                    (&it.type_data, self.slider(it, &layout), it.dvar.as_deref())
                else {
                    return;
                };
                let [x, _, w, _] = placed(
                    &ScreenPlacement::cod4(size.0, size.1),
                    ([s.x + THUMB_INSET, s.y, THUMB_TRAVEL, SLIDER_H], it.align),
                );
                let frac = fguard::clamp((self.cursor(size)[0] - x) / w, 0.0, 1.0);
                let v = format_g(slider_value(frac, e.min, e.max));
                if self.dvar(d).as_deref() != Some(v.as_str()) {
                    self.set_dvar(d, &v);
                }
            }
            ITEM_TYPE_LISTBOX => {
                let (Some((list, len)), Some(at)) = (self.list_geom(i), self.grid_cursor(i, size))
                else {
                    return;
                };
                let first = listbox::drag(list, len, at[1]);
                self.set_list_state(i, (first, self.list_state(i).1));
            }
            _ => {}
        }
    }

    /// The cursor in the grid units of item `i`'s rect.
    fn grid_cursor(&self, i: usize, size: (f32, f32)) -> Option<[f32; 2]> {
        let (r, align) = self.rect(self.item(i)?, self.open.as_ref()?.layout.as_ref()?);
        let sp = ScreenPlacement::cod4(size.0, size.1);
        let [x, y, w, h] = placed(&sp, (r, align));
        let c = self.cursor(size);
        (w > 0.0 && h > 0.0).then(|| [r[0] + r[2] * (c[0] - x) / w, r[1] + r[3] * (c[1] - y) / h])
    }

    /// List box `i` and its row count.
    fn list_geom(&self, i: usize) -> Option<(ListGeom, usize)> {
        let it = self.item(i)?;
        let TypeData::ListBox(lb) = &it.type_data else {
            return None;
        };
        let (rect, _) = self.rect(it, self.open.as_ref()?.layout.as_ref()?);
        let list = ListGeom {
            rect,
            row_h: lb.element_height.max(1.0),
            page: list_rows(lb, rect[3]),
            rule: ListRule::Cod4,
        };
        Some((list, self.feeder_count(it.feeder)))
    }

    /// `None` for a list box with `noScrollBars`.
    pub fn scroll_bar(&self, i: usize) -> Option<ScrollBar> {
        let (list, len) = self.list_geom(i)?;
        if matches!(&self.item(i)?.type_data, TypeData::ListBox(lb) if lb.no_scroll_bars) {
            return None;
        }
        let max = listbox::max_scroll(list, len);
        Some(ScrollBar {
            x: list.rect[0] + list.rect[2] - SCROLL,
            thumb: listbox::thumb_y(list, len, self.list_state(i).0.min(max)),
            max,
        })
    }

    fn scroll_list(&mut self, i: usize, part: Part) {
        if let Some((list, len)) = self.list_geom(i) {
            let (start, picked) = self.list_state(i);
            self.set_list_state(i, (listbox::click(list, len, start, part), picked));
        }
    }

    /// A held scroll bar arrow steps its list, wherever the cursor is
    /// (`Scroll_ListBox_AutoFunc`, 0x550170); once a frame.
    pub fn repeat_arrow(&mut self, now: std::time::Instant) {
        if let Some(Capture::Arrow(i, part, repeat)) = &mut self.capture
            && repeat.due(now)
        {
            let (i, part) = (*i, *part);
            self.scroll_list(i, part);
        }
    }

    /// The wheel over the open menu scrolls the focused list box a row, else the one under the
    /// cursor. vcod's own: retail's moves the pick (`Item_ListBox_HandleKey` 205, 206).
    pub fn wheel(&mut self, up: bool) {
        self.release();
        let Some(open) = &self.open else {
            return;
        };
        let is_list = |&i: &usize| self.item(i).is_some_and(|it| it.kind == ITEM_TYPE_LISTBOX);
        let under = || {
            (0..open.over.len()).rev().find(|i| {
                open.over[*i] && is_list(i) && self.item(*i).is_some_and(|it| self.item_visible(it))
            })
        };
        if let Some(i) = open.focus.filter(is_list).or_else(under) {
            self.scroll_list(i, if up { Part::Up } else { Part::Down });
        }
    }

    /// `Item_ListBox_HandleKey` (0x54eea0) for the focused list box with the cursor over it; false
    /// when there is none.
    pub(super) fn list_key(&mut self, key: ListKey) -> bool {
        let over = |i: &usize| (self.open.as_ref()).is_some_and(|o| o.over.get(*i) == Some(&true));
        let Some(i) = self.open.as_ref().and_then(|o| o.focus).filter(over) else {
            return false;
        };
        let (Some((list, len)), Some(it)) = (self.list_geom(i), self.item(i)) else {
            return false;
        };
        let feeder = it.feeder;
        let fixed = matches!(&it.type_data, TypeData::ListBox(lb) if lb.not_selectable);
        let (start, picked) = self.list_state(i);
        if fixed {
            self.set_list_state(i, (listbox::scroll_key(list, len, start, key), picked));
            return true;
        }
        let picked = Some(picked).filter(|&p| p != super::browser::NO_ROW);
        let (start, row) = listbox::key(list, len, start, picked, key);
        if row < len {
            self.set_list_state(i, (start, row));
            self.feeder_select(feeder, row);
        }
        true
    }

    fn set_list_state(&mut self, i: usize, state: (usize, usize)) {
        if let Some(o) = self.open.as_mut() {
            o.lists.insert(i, state);
        }
    }

    /// A list box's first drawn row and picked row.
    pub fn list_state(&self, i: usize) -> (usize, usize) {
        self.open
            .as_ref()
            .and_then(|o| o.lists.get(&i).copied())
            .unwrap_or((0, 0))
    }

    /// `Item_TextField_BeginEdit` (0x54f9e0): an edit field of the open menu takes the typed text,
    /// in overstrike with the cursor at its end. Enter's edit (0x5512f9) starts at the front and
    /// keeps the paint offset.
    pub(super) fn begin_edit(&mut self, i: usize, enter: bool) {
        let Some(it) = (self.item(i)).filter(|it| is_text_field(it.kind) && !self.greyed(it))
        else {
            return;
        };
        let value = it.dvar.as_deref().and_then(|d| self.dvar(d));
        let len = value.map_or(0, |v| v.chars().count());
        if let Some(o) = self.open.as_mut() {
            let pos = o.edits.entry(i).or_default();
            *pos = match enter {
                true => EditPos { cursor: 0, ..*pos },
                false => EditPos {
                    cursor: len,
                    offset: 0,
                },
            };
        }
        (self.editing, self.overstrike) = (Some(i), true);
    }

    /// The edit cursor of item `i` when it is being edited ([`EditPos::drawn`]).
    pub(crate) fn edit_cursor(&self, i: usize) -> Option<(usize, char)> {
        let pos = self.open.as_ref()?.edits.get(&i)?;
        pos.drawn(self.overstrike)
            .filter(|_| self.editing == Some(i))
    }

    /// Whether an edit field takes the typed text.
    pub fn editing(&self) -> bool {
        self.editing.is_some()
    }

    /// `Item_TextField_HandleKey` (0x54faf0) for the field being edited, which keeps every key.
    /// Escape only ends the edit; Tab and the arrows up and down take it along to a text field.
    pub fn edit_key(
        &mut self,
        code: KeyCode,
        text: Option<&str>,
        gs: &Gamestate,
        out: &mut Vec<String>,
    ) {
        let Some((i, it)) = self.editing.and_then(|i| Some((i, self.item(i)?.clone()))) else {
            self.editing = None;
            return;
        };
        let Some(dvar) = it.dvar.as_deref() else {
            return;
        };
        match EditKey::of(code, text) {
            Some(EditKey::Accept) => {
                self.editing = None;
                if let Some(from) = self.open.as_ref().map(|o| o.script(true)) {
                    self.run(from, &it.on_accept, gs, out, 0);
                }
            }
            Some(EditKey::Cancel) => self.editing = None,
            Some(EditKey::Next) => self.edit_step(true, gs, out),
            Some(EditKey::Prev) => self.edit_step(false, gs, out),
            Some(EditKey::Edit(edit)) => {
                let value = self.dvar(dvar).unwrap_or_default();
                let mut pos = self.edit_pos(i);
                let set = edit_field(&it).edit(&value, &mut pos, &mut self.overstrike, edit);
                self.set_edit_pos(i, pos);
                if let Some(v) = set {
                    self.set_dvar(dvar, &v);
                }
            }
            None => {
                for c in text.unwrap_or("").chars() {
                    if !self.edit_char(c, gs, out) {
                        break;
                    }
                }
            }
        }
    }

    /// One typed character for the field being edited; false once the edit has ended.
    fn edit_char(&mut self, c: char, gs: &Gamestate, out: &mut Vec<String>) -> bool {
        if !crate::console::typed(c, Game::Cod4) {
            return true;
        }
        let Some((i, it)) = self.editing.and_then(|i| Some((i, self.item(i)?))) else {
            return false;
        };
        let Some(dvar) = it.dvar.clone() else {
            return true;
        };
        let field = edit_field(it);
        let value = self.dvar(&dvar).unwrap_or_default();
        let mut pos = self.edit_pos(i);
        let typed = field.type_char(&value, &mut pos, self.overstrike, c);
        self.set_edit_pos(i, pos);
        let Typed::Stays { text, next } = typed else {
            self.editing = None;
            return false;
        };
        let written = text.is_some();
        if let Some(v) = text {
            self.set_dvar(&dvar, &v);
        }
        if next {
            self.edit_step(true, gs, out);
            // The next item starts at its front (0x54fe45).
            if written && let Some(to) = self.open.as_ref().and_then(|o| o.focus) {
                let pos = self.edit_pos(to);
                self.set_edit_pos(to, EditPos { cursor: 0, ..pos });
            }
        }
        true
    }

    /// Steps the focus; the edit moves along to a text field and stays where it is otherwise
    /// (0x54fe83..0x54fffc).
    fn edit_step(&mut self, next: bool, gs: &Gamestate, out: &mut Vec<String>) {
        self.step_focus(next, gs, out);
        let to = self.open.as_ref().and_then(|o| o.focus);
        if let Some(i) = to.filter(|&i| self.item(i).is_some_and(|it| is_text_field(it.kind))) {
            self.editing = Some(i);
        }
    }

    fn edit_pos(&self, i: usize) -> EditPos {
        let edits = self.open.as_ref().map(|o| &o.edits);
        edits.and_then(|e| e.get(&i).copied()).unwrap_or_default()
    }

    fn set_edit_pos(&mut self, i: usize, pos: EditPos) {
        if let Some(o) = self.open.as_mut() {
            o.edits.insert(i, pos);
        }
    }

    pub fn waiting_for_key(&self) -> bool {
        self.waiting.is_some()
    }

    /// `Item_Bind_HandleKey` while waiting: a command that already has two keys loses them first.
    /// CoD1's takes the pressed key off the two before it counts.
    pub fn bind_key(&mut self, key: &str) {
        let Some(i) = self.waiting.take() else {
            return;
        };
        let Some(cmd) = self.item(i).and_then(|it| it.dvar.clone()) else {
            return;
        };
        if key == "ESCAPE" {
            return;
        }
        let bound = self.bound_keys(&cmd);
        if key == "BACKSPACE" || bound.len() == 2 {
            for k in bound {
                self.console.push(format!("unbind {k}"));
                self.host.binds.retain(|(b, _)| *b != k);
            }
        }
        if key != "BACKSPACE" {
            let cmd = quotable(&cmd);
            self.console.push(format!("bind {key} \"{cmd}\""));
            self.host.binds.retain(|(b, _)| b != key);
            self.host.binds.push((key.to_string(), cmd));
        }
    }

    /// `Key_GetCommandAssignment`: the first two keys bound to `cmd` in key
    /// number order.
    pub fn bound_keys(&self, cmd: &str) -> Vec<String> {
        let mut k: Vec<&str> = self
            .host
            .binds
            .iter()
            .filter(|(_, c)| c.eq_ignore_ascii_case(cmd))
            .map(|(k, _)| k.as_str())
            .collect();
        k.sort_by_key(|k| keys::number(k));
        k.into_iter().take(2).map(str::to_string).collect()
    }

    /// The text a control draws in place of its own, `@`-keys for the caller to localize; a bind
    /// row's keys come as `KEY_*` names joined by `@KEY_OR`, or `@KEY_UNBOUND`.
    pub fn control_text(&self, i: usize, it: &LayoutItem) -> Option<String> {
        let value = || {
            it.dvar
                .as_deref()
                .and_then(|d| self.dvar(d))
                .unwrap_or_default()
        };
        Some(match it.kind {
            ITEM_TYPE_YESNO => {
                if atof(&value()) == 0.0 {
                    "@EXE_NO".into()
                } else {
                    "@EXE_YES".into()
                }
            }
            ITEM_TYPE_MULTI => match &it.type_data {
                TypeData::Multi(m) if !m.labels.is_empty() => {
                    m.labels[self.multi_index(it.dvar.as_deref()?, m)].clone()
                }
                _ => String::new(),
            },
            // `Item_DvarEnum_Setting`.
            ITEM_TYPE_DVARENUM => self
                .enum_entries(it)
                .get(self.enum_index(it))
                .cloned()
                .unwrap_or_default(),
            // `Item_TextField_Paint`: a decimal field's float to two places;
            // unlike CoD2's, a value that is no float shows as typed.
            ITEM_TYPE_DECIMALFIELD => {
                let v = value();
                match v.trim().parse::<f32>() {
                    Ok(f) => format!("{f:.2}"),
                    Err(_) => v,
                }
            }
            k if is_text_field(k) => value(),
            ITEM_TYPE_BIND => {
                if self.waiting == Some(i) {
                    return Some("@MENU_BIND_KEY_PENDING".into());
                }
                match self.bound_keys(it.dvar.as_deref()?).as_slice() {
                    [] => "@KEY_UNBOUND".into(),
                    [a] => format!("@KEY_{a}"),
                    [a, b, ..] => format!("@KEY_{a}\u{1}@KEY_OR\u{1}@KEY_{b}"),
                }
            }
            ITEM_TYPE_OWNERDRAW if it.owner_draw == UI_KEYBINDSTATUS => {
                if self.waiting.is_some() {
                    "@EXE_KEYWAIT".into()
                } else {
                    "@EXE_KEYCHANGE".into()
                }
            }
            ITEM_TYPE_OWNERDRAW if it.owner_draw != UI_NETGAMETYPE => {
                return self.browser_owner_text(it.owner_draw);
            }
            ITEM_TYPE_OWNERDRAW if it.owner_draw == UI_NETGAMETYPE => {
                let at = atoi(&self.dvar("ui_netGameType").unwrap_or_default());
                let (_, key) = self.lists.gametypes.get(usize::try_from(at).ok()?)?;
                format!("@{key}")
            }
            _ => return None,
        })
    }

    /// None for an item that is no `ITEM_TYPE_DVARENUM`.
    fn enum_entries(&self, it: &LayoutItem) -> &[String] {
        match &it.type_data {
            TypeData::Enum(name) => self
                .host
                .enums
                .get(&name.to_ascii_lowercase())
                .map_or(&[], Vec::as_slice),
            _ => &[],
        }
    }

    /// `Item_DvarEnum_EnumIndex`: the item's dvar as an index
    /// in range, else the entry it names in any case, else 0.
    fn enum_index(&self, it: &LayoutItem) -> usize {
        let v = it
            .dvar
            .as_deref()
            .and_then(|d| self.dvar(d))
            .unwrap_or_default();
        enum_index(self.enum_entries(it), &v, atoi)
    }

    /// `Item_Multi_FindDvarByValue`: the entry the dvar holds, else 0. CoD1's reads a float list
    /// without `atof` and paints no match blank.
    fn multi_index(&self, dvar: &str, m: &MultiDef) -> usize {
        let v = self.dvar(dvar).unwrap_or_default();
        if m.str_def {
            m.strings.iter().position(|s| s.eq_ignore_ascii_case(&v))
        } else {
            let f = atof(&v) as f32;
            m.values.iter().position(|x| *x == f)
        }
        .unwrap_or(0)
    }

    /// On the grid: the bar 96 x 16 placed in the rect by `textAlignMode`, the thumb 6 in plus 84
    /// times the clamped value's fraction.
    pub fn slider(
        &self,
        it: &LayoutItem,
        layout: &vcod_cod4::scriptmenu::Layout,
    ) -> Option<Slider> {
        let TypeData::Edit(e) = &it.type_data else {
            return None;
        };
        let (r, _) = self.rect(it, layout);
        let x0 = r[0] + it.text_offset[0];
        let x = match it.text_align & 3 {
            1 => x0 + 0.5 * (r[2] - SLIDER_W),
            2 => x0 + r[2] - SLIDER_W,
            _ => x0,
        };
        let y0 = r[1] + it.text_offset[1];
        let y = match it.text_align & 0xc {
            8 => y0 + 0.5 * (r[3] - SLIDER_H),
            12 => y0 + r[3] - SLIDER_H,
            _ => y0,
        };
        let v = it.dvar.as_deref().and_then(|d| self.dvar(d));
        let v = v.map_or(0.0, |v| atof(&v) as f32);
        let v = fguard::clamp(v, e.min.min(e.max), e.max.max(e.min));
        let span = e.max - e.min;
        // A reversed range moves the thumb too; CoD1's pins it at the inset.
        let frac = if span != 0.0 {
            fguard::finite((v - e.min) / span)
        } else {
            0.0
        };
        Some(Slider {
            x,
            y,
            thumb: thumb_x(x, frac),
        })
    }

    /// `UI_DrawMapPreview`'s level shot: `loadscreen_<map>` of
    /// `ui_currentNetMap` (`UI_LoadArenas`, `iw3mp.exe` 0x5412b4).
    pub fn map_preview(&self) -> Option<String> {
        let at = atoi(&self.dvar("ui_currentNetMap").unwrap_or_default());
        let maps = &self.lists.maps;
        let m = usize::try_from(at)
            .ok()
            .filter(|&m| m < maps.len())
            .unwrap_or(0);
        Some(format!("loadscreen_{}", maps.get(m)?.map))
    }

    /// `UI_FeederCount`.
    pub fn feeder_count(&self, feeder: f32) -> usize {
        if let Some(n) = self
            .front_feeder_count(feeder)
            .or_else(|| self.browser_feeder_count(feeder))
        {
            return n;
        }
        if feeder == FEEDER_MAPS {
            self.active_maps().len()
        } else if feeder == FEEDER_PLAYERS || feeder == FEEDER_MUTELIST {
            self.host.players.len()
        } else {
            0
        }
    }

    /// `UI_FeederItemText`: a map's long name key, a player's cleaned name, or the mute list's
    /// first column.
    pub fn feeder_text(&self, feeder: f32, row: usize, column: usize) -> String {
        if let Some(t) = self
            .front_feeder_text(feeder, row)
            .or_else(|| self.browser_feeder_text(feeder, row, column))
        {
            return t;
        }
        if feeder == FEEDER_MAPS {
            return self.active_maps().get(row).map_or(String::new(), |&m| {
                format!("@{}", self.lists.maps[m].longname)
            });
        }
        let Some((client, name)) = self.host.players.get(row) else {
            return String::new();
        };
        if feeder == FEEDER_MUTELIST && column == 0 {
            if self.muted.contains(client) {
                "@MP_MUTED".into()
            } else {
                String::new()
            }
        } else if feeder == FEEDER_PLAYERS || feeder == FEEDER_MUTELIST {
            clean(name)
        } else {
            String::new()
        }
    }

    /// `UI_FeederSelection`: a map sets `ui_currentNetMap` to its index in the arena list.
    fn feeder_select(&mut self, feeder: f32, row: usize) {
        if self.front_feeder_select(feeder, row) || self.browser_feeder_select(feeder, row) {
            return;
        }
        if feeder == FEEDER_MAPS {
            if let Some(&m) = self.active_maps().get(row) {
                self.set_dvar("ui_currentNetMap", &m.to_string());
            }
        } else if feeder == FEEDER_PLAYERS || feeder == FEEDER_MUTELIST {
            self.player_index = Some(row);
        }
    }

    /// The maps whose game types hold `ui_netGameType`'s
    /// (`UI_MapCountByGameType`), as indexes into the arena list.
    fn active_maps(&self) -> Vec<usize> {
        let at = atoi(&self.dvar("ui_netGameType").unwrap_or_default());
        let gt = usize::try_from(at)
            .ok()
            .and_then(|i| self.lists.gametypes.get(i));
        (0..self.lists.maps.len())
            .filter(|&m| {
                let a = &self.lists.maps[m];
                a.gametypes.is_empty()
                    || gt.is_none_or(|(g, _)| a.gametypes.iter().any(|x| x.eq_ignore_ascii_case(g)))
            })
            .collect()
    }

    /// After a game type step: the first map of the new list.
    fn select_first_map(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        let lists: Vec<usize> = open.lists.keys().copied().collect();
        for i in lists {
            if self.item(i).is_some_and(|it| it.feeder == FEEDER_MAPS) {
                if let Some(o) = self.open.as_mut() {
                    o.lists.insert(i, (0, 0));
                }
                self.feeder_select(FEEDER_MAPS, 0);
            }
        }
    }

    /// The `uiScript`s the in-game pages run (`iw3mp.exe` strings `callvote map %s` 0x6eaffc,
    /// `callvote typemap %s %s` 0x6eafdc, `callvote g_gametype %s` 0x6eb01c, `callvote kick "%s"`
    /// 0x6eb1d8, `callvote tempBanUser "%s"` 0x6eb1f8).
    pub(super) fn ui_script(&mut self, name: &str, args: &[String]) {
        let map = || {
            let at = atoi(&self.dvar("ui_currentNetMap").unwrap_or_default());
            usize::try_from(at)
                .ok()
                .and_then(|m| self.lists.maps.get(m))
                .map(|a| bare(&a.map))
        };
        let gametype = || {
            let at = atoi(&self.dvar("ui_netGameType").unwrap_or_default());
            usize::try_from(at)
                .ok()
                .and_then(|g| self.lists.gametypes.get(g))
                .map(|(g, _)| bare(g))
        };
        let player = || {
            self.player_index
                .and_then(|i| self.host.players.get(i))
                .map(|(n, name)| (*n, quotable(&clean(name))))
        };
        let line = match name.to_ascii_lowercase().as_str() {
            "update" => {
                if args
                    .first()
                    .is_some_and(|a| a.eq_ignore_ascii_case("ui_mousePitch"))
                {
                    let inverted = atoi(&self.dvar("ui_mousePitch").unwrap_or_default()) != 0;
                    self.set_dvar("m_pitch", if inverted { "-0.022" } else { "0.022" });
                }
                None
            }
            "votemap" => map().map(|m| format!("callvote map {m}")),
            "votetypemap" => gametype()
                .zip(map())
                .map(|(g, m)| format!("callvote typemap {g} {m}")),
            "votegame" => gametype().map(|g| format!("callvote g_gametype {g}")),
            "votekick" => player().map(|(_, n)| format!("callvote kick \"{n}\"")),
            "votetempban" => player().map(|(_, n)| format!("callvote tempBanUser \"{n}\"")),
            // `CL_MutePlayer`: the toggle, and the server told.
            "muteplayer" => player().map(|(n, _)| {
                if self.muted.insert(n) {
                    format!("muteplayer {n}")
                } else {
                    self.muted.remove(&n);
                    format!("unmuteplayer {n}")
                }
            }),
            _ => {
                log::debug!("cod4 menu uiScript {name} {args:?}: not run");
                None
            }
        };
        self.console.extend(line);
    }

    /// Whether the line's speaker, the text before the first `": "` less any team or dead prefix,
    /// is a muted player's whole cleaned name. vcod's own rule: retail's mute holds the voice back
    /// only. `players` are the newest snapshot's.
    pub fn chat_muted(&self, line: &str, players: &[(u32, String)]) -> bool {
        if self.muted.is_empty() {
            return false;
        }
        let line = clean(line);
        let Some((speaker, _)) = line.split_once(": ") else {
            return false;
        };
        let names: Vec<(u32, String)> = (players.iter())
            .map(|(n, name)| (*n, clean(name)))
            .collect();
        if let Some((n, _)) = names.iter().find(|(_, name)| name == speaker) {
            return self.muted.contains(n);
        }
        names.iter().any(|(n, name)| {
            self.muted.contains(n)
                && !name.is_empty()
                && speaker
                    .strip_suffix(name.as_str())
                    .is_some_and(|before| before.ends_with([' ', ')', ']']))
        })
    }
}

/// `Item_ListBox_Paint`: `h - 2` less a row each until a row no longer fits.
pub fn list_rows(lb: &ListBox, h: f32) -> usize {
    // A hostile fastfile's NaN, infinite or tiny height would never end the loop.
    const MAX_ROWS: usize = 1024;
    if lb.element_height.is_nan() || lb.element_height <= 0.0 || !h.is_finite() {
        return 0;
    }
    let mut size = h - 2.0;
    let mut n = 0;
    loop {
        n += 1;
        if n == MAX_ROWS {
            return n;
        }
        size -= lb.element_height;
        if lb.element_height > size {
            return n;
        }
    }
}

/// `I_CleanStr`: the colour codes and the message bytes (0x14, 0x15) out; CoD2's `text::clean_str`
/// drops every non-printable.
pub fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '^' if chars.peek().is_some_and(|n| *n != '^') => {
                chars.next();
            }
            '\u{14}' | '\u{15}' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_print_as_percent_g() {
        assert_eq!(format_g(5.0), "5");
        assert_eq!(format_g(0.8), "0.8");
        assert_eq!(format_g(-0.022), "-0.022");
        assert_eq!(format_g(15.5), "15.5");
        assert_eq!(format_g(65535.0), "65535");
        assert_eq!(format_g(0.00001), "1e-05");
        assert_eq!(format_g(0.012345678), "0.0123457");
        assert_eq!(clean("\u{15}\u{15}^9walker^7: ^7hi"), "walker: hi");
    }

    #[test]
    fn a_slider_takes_any_range_a_zone_holds() {
        use vcod_cod4::assets::ui::EditField;
        let m = crate::play::cod4_menus::ScriptMenus::default();
        let layout = vcod_cod4::scriptmenu::Layout::default();
        let thumb = |min, max| {
            let it = LayoutItem {
                type_data: TypeData::Edit(EditField {
                    min,
                    max,
                    ..EditField::default()
                }),
                ..LayoutItem::default()
            };
            let s = m.slider(&it, &layout).unwrap();
            s.thumb - s.x
        };
        assert_eq!(thumb(-1.0, 1.0), THUMB_INSET + 0.5 * THUMB_TRAVEL);
        assert_eq!(thumb(1.0, -1.0), THUMB_INSET + 0.5 * THUMB_TRAVEL);
        let odd = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::MAX,
            f32::MIN,
            1.0,
        ];
        for (min, max) in odd.iter().flat_map(|&a| odd.map(|b| (a, b))) {
            assert!(thumb(min, max).is_finite(), "{min} {max}");
        }
    }

    /// With or without the server's team or dead prefix.
    #[test]
    fn a_mute_matches_the_whole_name() {
        let mut m = crate::play::cod4_menus::ScriptMenus::default();
        let mut players = vec![(0, "a".into()), (1, "Anna".into()), (2, "^1b^7a".into())];
        m.muted.insert(0);
        assert!(m.chat_muted("a: hi", &players));
        assert!(m.chat_muted("\u{15}\u{15}^9a^7: ^7hi", &players));
        assert!(m.chat_muted("(Team) a: hi", &players));
        assert!(m.chat_muted("[DEAD] a: hi", &players));
        assert!(!m.chat_muted("Anna: hi", &players));
        assert!(
            !m.chat_muted("^1b^7a: hi", &players),
            "another player's whole name"
        );
        players[0].1 = "Zed".into();
        assert!(m.chat_muted("Zed: hi", &players), "a new name stays muted");
        assert!(!m.chat_muted("a: hi", &players));
        // The server's `K`: another client's slot, then the muted one's.
        m.unmute(1);
        assert!(m.is_muted(0) && m.take_console().is_empty());
        m.unmute(0);
        assert!(!m.is_muted(0));
        assert_eq!(m.take_console(), ["unmuteplayer 0"]);
    }

    #[test]
    fn a_list_box_draws_the_rows_that_fit() {
        let lb = ListBox {
            element_height: 24.0,
            ..ListBox::default()
        };
        // 268 units: rows while one still fits after it.
        assert_eq!(list_rows(&lb, 270.0), 11);
        assert_eq!(list_rows(&lb, 300.0), 12);
    }

    /// NaN, infinite and tiny.
    #[test]
    fn a_list_box_with_a_broken_height_ends() {
        let lb = |element_height| ListBox {
            element_height,
            ..ListBox::default()
        };
        assert_eq!(list_rows(&lb(f32::NAN), 300.0), 0);
        assert_eq!(list_rows(&lb(24.0), f32::NAN), 0);
        assert_eq!(list_rows(&lb(24.0), f32::INFINITY), 0);
        assert_eq!(list_rows(&lb(1e-30), 300.0), 1024);
    }
}
