//! Contains routines ported from the RTCW-MP GPL source, Copyright (C) 1999-2010 id Software LLC, a ZeniMax Media company.
//! See NOTICE.
//!
//! The menu lists and files the UI loads (`UI_LoadMenus`), the levelshots,
//! and building, reloading and re-sizing a [`Ui`] off them.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use vcod_common::asset_source::{Asset, AssetSource};
use vcod_common::game::Game;
use vcod_common::game_dir::Home;
use vcod_common::net::cdkey;
use vcod_common::pk3::Pk3Fs;
use vcod_common::ui_menu;
use vcod_common::ui_menu::{
    ITEM_TYPE_DVARENUM, ITEM_TYPE_MULTI, ITEM_TYPE_SLIDER, ITEM_TYPE_YESNO, Limits, MenuFile,
    UiMenu,
};

use super::browser::Browser;
use super::lists::lay_out;
use super::{
    INGAME_LIST, ItemState, MENU_LIST, UIMENU_NONE, Ui, UiEffect, browser, cod2, create, options,
};
use crate::console::shell::{Shell, unread};
use crate::hud::font::UiFonts;

fn limits(fs: &Pk3Fs) -> Limits {
    match fs.game() {
        Game::Cod2 | Game::Cod4 => Limits::COD2,
        Game::Cod1 if vcod_common::net::protocol::install_protocol(fs).is_uo() => Limits::UO,
        Game::Cod1 => Limits::COD1,
    }
}

/// `UI_LoadMenus` (`ui_mp_x86.dll` 0x400085b0) off [`Pk3Fs::trusted`]: a missing list falls back to
/// [`MENU_LIST`] with retail's warning, and each file is tried under `cl_language`'s directory
/// first. Returns what the files' `assetGlobalDef`s set, the last one winning.
fn load_menus(fs: &Pk3Fs, list: &str, language: &str, menus: &mut Vec<UiMenu>) -> Assets {
    let limits = limits(fs);
    let fs = &fs.trusted();
    let read = |p: &str| fs.read(p).map(|b| vcod_common::text::latin1(&b));
    let text = read(list).or_else(|| {
        crate::console::log::print(&format!("^3menu file not found: {list}, using default"));
        read(MENU_LIST)
    });
    let files = text.map_or_else(Vec::new, |t| ui_menu::menu_list(list, &t));
    if files.is_empty() {
        log::warn!("ui: no menus in {list}");
    }
    let mut assets = Assets::default();
    for path in &files {
        let file = ui_menu::localized_menu_path(path, language)
            .and_then(|p| MenuFile::find(fs, &p).ok())
            .or_else(|| MenuFile::find(fs, path).ok());
        match file {
            Some(file) => {
                limits.add(menus, file.menus);
                assets.item_focus_sound = file.item_focus_sound.or(assets.item_focus_sound);
                assets.cursor = file.cursor.or(assets.cursor);
            }
            // Stock lists name files no pak ships; `UI_ParseMenuInternal` (Mac
            // 0x1acac4) skips one without a warning.
            None => log::trace!("ui: no {path}, skipped"),
        }
    }
    assets
}

/// [`Ui::offer_other_game`]'s menu, on a CoD1 install.
fn other_game_popup(game: Game) -> Vec<UiMenu> {
    match game {
        Game::Cod1 => ui_menu::parse_file(include_str!("start_game.menu"), &|_| None),
        Game::Cod2 | Game::Cod4 => Vec::new(),
    }
}

/// The `assetGlobalDef` keys the UI uses.
#[derive(Default)]
pub(super) struct Assets {
    /// `itemFocusSound`.
    pub(super) item_focus_sound: Option<String>,
    /// `cursor`, drawn at the mouse while a menu is up ([`Ui::build`]).
    pub(super) cursor: Option<String>,
}

impl Assets {
    fn or(self, earlier: Assets) -> Assets {
        Assets {
            item_focus_sound: self.item_focus_sound.or(earlier.item_focus_sound),
            cursor: self.cursor.or(earlier.cursor),
        }
    }
}

fn item_states(menus: &[UiMenu]) -> Vec<Vec<ItemState>> {
    menus
        .iter()
        .map(|m: &UiMenu| {
            m.items
                .iter()
                .map(|i| ItemState {
                    visible: i.visible,
                    back: i.back,
                    border_color: i.border_color,
                    edit: Default::default(),
                })
                .collect()
        })
        .collect()
}

/// The maps `levelshots/` holds an image for.
pub(super) fn levelshots(fs: &Pk3Fs) -> HashSet<String> {
    fs.list_prefix("levelshots/")
        .iter()
        .filter_map(|p| {
            let name = &p["levelshots/".len()..];
            vcod_common::assets::IMAGE_EXTS
                .iter()
                .find_map(|ext| name.strip_suffix(ext))
        })
        .filter(|n| !n.contains('/'))
        .map(str::to_string)
        .collect()
}

impl Ui {
    /// `_UI_Init` sets `ui_menuFiles` back to its default before reading
    /// it (0x4000d324), so the UI always starts off [`MENU_LIST`], then
    /// adds [`INGAME_LIST`]'s. `language` is `cl_language`'s value.
    pub fn new(fs: &Pk3Fs, language: &str) -> Ui {
        Self::open(fs, language, true)
    }

    /// A front end with no menus, fonts, arenas or game types read: a
    /// CoD4 session draws its own (`play::cod4_menus`), and its search
    /// path holds none of CoD1's or CoD2's.
    pub fn without_menus(fs: &Pk3Fs) -> Ui {
        Self::open(fs, "", false)
    }

    pub(super) fn open(fs: &Pk3Fs, language: &str, load: bool) -> Ui {
        let mut menus = Vec::new();
        let popup = other_game_popup(fs.game());
        let limits = limits(fs);
        // vcod's own popup takes no place of the game's.
        let limits = Limits {
            menus: limits.menus + popup.len(),
            ..limits
        };
        let assets = if load {
            let assets = load_menus(fs, MENU_LIST, language, &mut menus);
            let assets = load_menus(fs, INGAME_LIST, language, &mut menus).or(assets);
            create::add_bot_rows(&mut menus);
            menus.extend(popup);
            assets
        } else {
            Assets::default()
        };
        let state = item_states(&menus);
        let arenas = if load {
            create::load_arenas(fs)
        } else {
            Default::default()
        };
        let mut browser = Browser::default();
        lay_out(&mut browser, &menus, &arenas);
        // The install's own protocol only.
        browser.master_query = Some(browser::MasterQuery::of(match fs.game() {
            Game::Cod1 => &vcod_common::net::protocol::install_protocol(fs).transport,
            Game::Cod2 => &vcod_cod2::net::PROTOCOL_118.transport,
            Game::Cod4 => &vcod_cod4::net::wire::PROTOCOL_17.transport,
        }));
        let fonts = load
            .then(|| {
                UiFonts::load(&fs.trusted())
                    .map_err(|e| log::warn!("ui: {e}, drawing no text"))
                    .ok()
            })
            .flatten();
        Ui {
            menus,
            limits,
            state,
            open: Vec::new(),
            hidden: Vec::new(),
            down: false,
            focus_menu: None,
            fonts,
            cursor: [0.0; 2],
            hover: None,
            over: HashSet::new(),
            browser,
            selected: None,
            tops: super::feeder::Tops::default(),
            last_list_click: None,
            error: String::new(),
            told: false,
            options: options::State::default(),
            in_game: false,
            fav_message: String::new(),
            fav_lookup: None,
            status: None,
            cvars: HashMap::new(),
            mod_root: None,
            mods: Vec::new(),
            mod_selected: None,
            other_game: None,
            arenas,
            map_row: 0,
            players: Vec::new(),
            player_clients: Vec::new(),
            muted: 0,
            player_row: 0,
            players_due: None,
            profiles: Default::default(),
            script_cvar: None,
            thumb_drag: None,
            arrow_hold: None,
            cursor_item: HashMap::new(),
            focus: HashMap::new(),
            game_types: if load {
                ui_menu::game_types(fs)
            } else {
                Vec::new()
            },
            levelshots: if load { levelshots(fs) } else { HashSet::new() },
            assets,
            closing: Vec::new(),
            opening: 0,
            running: 0,
            opens_left: 0,
            text_rects: RefCell::default(),
            real_time: 0,
            clock: None,
            digest_clock: None,
            list_menus: 0,
            active_type: UIMENU_NONE,
            popup: None,
            key_fields: Default::default(),
            refused: HashSet::new(),
            server_cvars: HashMap::new(),
            server_defaults: if load {
                create::server_defaults(fs)
            } else {
                HashMap::new()
            },
            cod2: (fs.game() == Game::Cod2).then(cod2::Cod2Rects::default),
            key_game: match fs.game() {
                Game::Cod2 => (cdkey::KeyGame::Cod2, false),
                Game::Cod4 => (cdkey::KeyGame::Cod4, false),
                Game::Cod1 => {
                    let proto = vcod_common::net::protocol::install_protocol(fs);
                    match proto.is_uo() {
                        true => (cdkey::KeyGame::Uo, false),
                        false => (cdkey::KeyGame::Cod1, proto.is_v1()),
                    }
                }
            },
        }
        .with_list_menus()
    }

    fn with_list_menus(mut self) -> Ui {
        self.list_menus = self.menus.len();
        self.sync_menus(0);
        self
    }

    /// Every menu past the first `keep` is new: CoD2 takes its parsed rects, and its options without
    /// effect go grey.
    fn sync_menus(&mut self, keep: usize) {
        let game = match &mut self.cod2 {
            Some(c) => {
                c.sync(&self.menus, keep);
                Game::Cod2
            }
            None => Game::Cod1,
        };
        grey_unread(game, &mut self.menus[keep..]);
    }

    /// The window is `w` x `h` px. CoD2 places its menus' rects for it
    /// (`CalcScreenPlacement`, [`cod2`]); CoD1's sit on the grid as parsed.
    /// Call before [`Self::build`] and the mouse.
    pub fn set_screen(&mut self, w: f32, h: f32) {
        if let Some(c) = &mut self.cod2
            && c.place(&mut self.menus, w, h)
        {
            // They were measured off the old rects.
            self.text_rects.borrow_mut().clear();
        }
    }

    /// The Mods menu lists the directories of `home` beside `base`.
    pub fn with_mod_root(mut self, home: impl Into<Home>, base: String) -> Ui {
        self.mod_root = Some((home.into(), base));
        self
    }

    /// Favourites live in `path`, a server cache of `layout` beside the
    /// game's executable (`servercache.dat`, UO's `uoservercache.dat`).
    pub fn with_server_cache(
        mut self,
        path: PathBuf,
        layout: vcod_common::net::server_cache::Layout,
    ) -> Ui {
        self.set_browser(Browser::with_cache(path, layout));
        self
    }

    /// Takes `browser`'s lists, laid out by this UI's `joinserver.menu` and
    /// asking this UI's install's master.
    pub fn set_browser(&mut self, browser: Browser) {
        let master_query = self.browser.master_query;
        self.browser = browser;
        lay_out(&mut self.browser, &self.menus, &self.arenas);
        self.browser.master_query = master_query;
    }

    /// `ui_load` (`UI_Load`, 0x400086c0): reloads off the list `ui_menuFiles`
    /// names and reopens the menu that had focus. [`INGAME_LIST`]'s menus are
    /// gone until the next restart, as `UI_Load` loads the one list.
    pub fn reload(
        &mut self,
        fs: &Pk3Fs,
        list: &str,
        language: &str,
        shell: &Shell,
        out: &mut Vec<UiEffect>,
    ) {
        let focused = self.focused_menu().map(|m| self.menus[m].name.clone());
        let list = if list.is_empty() { MENU_LIST } else { list };
        self.menus.clear();
        self.text_rects.borrow_mut().clear();
        self.assets = load_menus(fs, list, language, &mut self.menus);
        create::add_bot_rows(&mut self.menus);
        self.menus.extend(other_game_popup(fs.game()));
        // The script menus go with the rest until the cgame loads them again.
        self.list_menus = self.menus.len();
        self.sync_menus(0);
        // `UI_Load` reloads the game types too (0x4000871d).
        self.game_types = ui_menu::game_types(fs);
        self.state = item_states(&self.menus);
        self.arenas = create::load_arenas(fs);
        lay_out(&mut self.browser, &self.menus, &self.arenas);
        self.open.clear();
        self.hidden.clear();
        self.focus_menu = None;
        self.popup = None;
        self.hover = None;
        self.over.clear();
        self.cursor_item.clear();
        self.focus.clear();
        self.options.clear();
        self.thumb_drag = None;
        self.arrow_hold = None;
        if let Some(name) = focused {
            self.open_menu(&name, shell, out);
        }
    }

    /// The cgame's script menu precache (cgame_mp_x86.dll 0x3002c060, UI 0x40008330)
    /// after the lists' menus; the ones loaded before go first, closed. Returns the names
    /// with no file, over which retail drops the game.
    pub fn load_script_menus(
        &mut self,
        fs: &dyn AssetSource,
        names: &[String],
        language: &str,
    ) -> Vec<String> {
        let base = self.list_menus;
        self.open.retain(|&m| m < base);
        self.hidden.retain(|&(m, _)| m < base);
        self.focus_menu = self.focus_menu.filter(|&m| m < base);
        self.hover = self.hover.filter(|&(m, _)| m < base);
        self.thumb_drag = self.thumb_drag.filter(|&(m, _)| m < base);
        self.arrow_hold = self.arrow_hold.filter(|&((m, _), ..)| m < base);
        self.over.retain(|&(m, _)| m < base);
        self.cursor_item.retain(|&m, _| m < base);
        self.focus.retain(|&m, _| m < base);
        self.text_rects.borrow_mut().retain(|&(m, _), _| m < base);
        for m in base..self.menus.len() {
            self.options.forget(m);
        }
        self.popup = self.popup.filter(|&m| m < base);
        self.menus.truncate(base);
        self.state.truncate(base);
        let mut missing = Vec::new();
        for name in names.iter().filter(|n| !n.is_empty()) {
            let path = format!("ui_mp/scriptmenus/{name}.menu");
            let file = ui_menu::localized_menu_path(&path, language)
                .and_then(|p| MenuFile::find(fs, &p).ok())
                .or_else(|| MenuFile::find(fs, &path).ok());
            match file {
                // `UI_ParseMenu` (0x40008240) runs `Asset_Parse` on a
                // script menu's `assetGlobalDef` as on a list menu's.
                Some(file) => {
                    let assets = Assets {
                        item_focus_sound: file.item_focus_sound,
                        cursor: file.cursor,
                    };
                    self.assets = assets.or(std::mem::take(&mut self.assets));
                    self.limits.add(&mut self.menus, file.menus);
                }
                None => missing.push(name.clone()),
            }
        }
        self.state.extend(item_states(&self.menus[base..]));
        self.sync_menus(base);
        missing
    }
}

/// The options vcod reads nothing of, by the dvar or the one its `ui_` copy is applied to: their
/// value in grey, out of reach of the mouse and the keys, as on CoD4's pages.
fn grey_unread(game: Game, menus: &mut [UiMenu]) {
    const GREY: [f32; 4] = [0.5, 0.5, 0.5, 1.0];
    for item in menus.iter_mut().flat_map(|m| &mut m.items) {
        let option = matches!(
            item.kind,
            ITEM_TYPE_SLIDER | ITEM_TYPE_YESNO | ITEM_TYPE_MULTI | ITEM_TYPE_DVARENUM
        );
        let dvar = item.cvar.as_deref().filter(|_| option).unwrap_or_default();
        let dvar = dvar.strip_prefix("ui_").unwrap_or(dvar);
        if unread(game, dvar).is_some() {
            item.decoration = true;
            item.fore = GREY;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    use vcod_common::localize::Localized;
    use winit::keyboard::KeyCode;

    use super::super::tests::{click_item, top_name, ui, ui_with_menu};
    use crate::console::shell::Origin;

    /// What a list menu's `onOpen { exec "<line>" }` asks for.
    fn ran(line: &str) -> UiEffect {
        UiEffect::console(line.into(), Origin::Event)
    }

    #[test]
    fn join_a_game_opens_the_browser_and_quit_asks_first() {
        let Some(mut ui) = ui() else { return };
        let shell = Shell::new();
        let mut out = Vec::new();
        ui.open_main(&Shell::new(), &mut out);
        assert!(out.contains(&UiEffect::Sound("music_mainmenu".into())));
        let out = click_item(&mut ui, "main", "@MENU_JOIN_GAME", &shell);
        assert_eq!(out, vec![UiEffect::Sound("mouse_click".into())]);
        let top = *ui.open.last().unwrap();
        assert_eq!(ui.menus[top].name, "joinserver");
        assert_eq!(ui.open.len(), 1, "main closed behind it");

        // Esc goes back to main.
        let (used, _) = ui.key(KeyCode::Escape, &shell);
        assert!(used);
        assert_eq!(ui.menus[*ui.open.last().unwrap()].name, "main");

        click_item(&mut ui, "main", "@MENU_QUIT", &shell);
        assert_eq!(ui.menus[*ui.open.last().unwrap()].name, "quit_popmenu");
        let out = click_item(&mut ui, "quit_popmenu", "@MENU_YES", &shell);
        assert!(out.contains(&UiEffect::Command("quit".into())));
    }

    /// `main`, a menu over it and the stock error popup's way out.
    const ERROR_MENUS: &str = r#"{
        menuDef { name "main" fullscreen 1 rect 0 0 640 480 }
        menuDef { name "joinserver" rect 0 0 640 480 }
        menuDef { name "error_popmenu" popup rect 200 160 240 160
          onEsc { close error_popmenu ; open main } }
    }"#;

    #[test]
    fn a_told_failure_keeps_the_menu_under_it() {
        let mut ui = ui_with_menu(ERROR_MENUS);
        let shell = Shell::new();
        let names = |ui: &Ui| -> Vec<String> {
            ui.open.iter().map(|&m| ui.menus[m].name.clone()).collect()
        };
        let mut out = Vec::new();
        ui.open_main(&shell, &mut out);
        ui.open_menu("joinserver", &shell, &mut out);
        let under = names(&ui);
        assert!(ui.tell("no list", &shell, &mut out));
        assert!(!ui.tell("another", &shell, &mut out), "one at a time");
        assert_eq!(names(&ui).last().unwrap(), "error_popmenu");
        ui.key(KeyCode::Escape, &shell);
        assert_eq!(names(&ui), under);
        assert!(ui.tell("no list", &shell, &mut out));
        ui.show_error("Server timed out", &shell, &mut out);
        ui.key(KeyCode::Escape, &shell);
        assert_eq!(names(&ui).last().unwrap(), "main");
    }

    #[test]
    fn a_drop_shows_its_reason_over_the_main_menu() {
        let mut ui = ui_with_menu(ERROR_MENUS);
        let shell = Shell::new();
        ui.show_error("Server timed out", &Shell::new(), &mut Vec::new());
        let names: Vec<_> = ui.open.iter().map(|&m| ui.menus[m].name.as_str()).collect();
        assert_eq!(names, ["main", "error_popmenu"]);
        assert_eq!(
            ui.cvar("com_errorMessage", &shell).as_deref(),
            Some("Server timed out")
        );
        let (_, _) = ui.key(KeyCode::Escape, &shell);
        assert_eq!(ui.menus[*ui.open.last().unwrap()].name, "main");
    }

    #[test]
    fn a_mods_menu_list_loads_and_opens_its_own_menus() {
        if vcod_common::testing::game_fs().is_none() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let mut w = zip::ZipWriter::new(std::fs::File::create(root.path().join("z.pk3")).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("ui_mp/menus.txt", opts).unwrap();
        std::io::Write::write_all(
            &mut w,
            br#"{ loadMenu { "ui_mp/main.menu" } loadMenu { "ui_mp/zmenu.menu" } }"#,
        )
        .unwrap();
        w.start_file("ui_mp/zmenu.menu", opts).unwrap();
        std::io::Write::write_all(
            &mut w,
            br#"{ menuDef { name "zmenu" rect 0 0 640 480 onOpen { exec "zmod_opened" } } }"#,
        )
        .unwrap();
        w.finish().unwrap();
        let base = vcod_common::testing::game_dir().join("main");
        let fs = Pk3Fs::open_search(&base, Some(root.path()), None, false).unwrap();
        let mut ui = Ui::new(&fs, "0");
        // Only what the mod's list names: the stock browser is gone.
        assert!(ui.find("joinserver").is_none());
        assert!(ui.find("main").is_some());
        let mut out = Vec::new();
        ui.open_menu("zmenu", &Shell::new(), &mut out);
        assert_eq!(top_name(&ui), "zmenu");
        assert_eq!(out, [ran("zmod_opened")]);
    }

    /// `_UI_Init` adds `ingame.txt`'s menus after `menus.txt`'s; `ui_load`
    /// loads only the one list.
    #[test]
    fn the_ui_loads_ingame_txt_and_the_language_directory_first() {
        let mut fs = Pk3Fs::empty();
        let menu = |name: &str, opened: &str| {
            format!(
                r#"{{ menuDef {{ name "{name}" rect 0 0 640 480 onOpen {{ exec "{opened}" }} }} }}"#
            )
            .into_bytes()
        };
        fs.overlay(
            "ui_mp/menus.txt",
            br#"{ loadMenu { "ui_mp/a.menu" } }"#.to_vec(),
        );
        fs.overlay(
            "ui_mp/ingame.txt",
            br#"{ loadMenu { "ui_mp/ingame.menu" "ui_mp/q.menu" } }"#.to_vec(),
        );
        fs.overlay("ui_mp/a.menu", menu("a", "plain_a"));
        fs.overlay("ui_mp/german/a.menu", menu("a", "german_a"));
        fs.overlay("ui_mp/q.menu", menu("quickmessage", "q"));
        let opened = |ui: &mut Ui| {
            let mut out = Vec::new();
            ui.open_menu("a", &Shell::new(), &mut out);
            out
        };
        let mut ui = Ui::new(&fs, "0");
        assert!(ui.has_menu("quickmessage"));
        assert_eq!(opened(&mut ui), [ran("plain_a")]);
        let mut ui = Ui::new(&fs, "2");
        assert_eq!(opened(&mut ui), [ran("german_a")]);
        ui.reload(&fs, "", "2", &Shell::new(), &mut Vec::new());
        assert!(
            !ui.has_menu("quickmessage"),
            "ui_load drops ingame.txt, so mp_QuickMessage opens nothing"
        );
    }

    #[test]
    fn ui_load_reloads_off_the_named_list_and_reopens_the_focused_menu() {
        let mut fs = Pk3Fs::empty();
        let menu = |name: &str, opened: &str| {
            format!(
                r#"{{ menuDef {{ name "{name}" rect 0 0 640 480 onOpen {{ exec "{opened}" }} }} }}"#
            )
            .into_bytes()
        };
        fs.overlay(
            "ui_mp/menus.txt",
            br#"{ loadMenu { "ui_mp/a.menu" } }"#.to_vec(),
        );
        fs.overlay("ui_mp/a.menu", menu("a", "stock_a"));
        fs.overlay(
            "ui_mp/alt.txt",
            br#"{ loadMenu { "ui_mp/a2.menu" "ui_mp/b.menu" } }"#.to_vec(),
        );
        fs.overlay("ui_mp/a2.menu", menu("a", "alt_a"));
        fs.overlay("ui_mp/b.menu", menu("b", "alt_b"));
        let mut ui = Ui::new(&fs, "0");
        assert!(ui.find("b").is_none());
        ui.open_menu("a", &Shell::new(), &mut Vec::new());
        let mut out = Vec::new();
        ui.reload(&fs, "ui_mp/alt.txt", "0", &Shell::new(), &mut out);
        assert!(ui.find("b").is_some());
        assert_eq!(top_name(&ui), "a");
        assert_eq!(out, [ran("alt_a")]);
        out.clear();
        ui.reload(&fs, "ui_mp/missing.txt", "0", &Shell::new(), &mut out);
        assert!(ui.find("b").is_none(), "back on the stock list");
        assert_eq!(out, [ran("stock_a")]);
    }

    #[test]
    fn a_new_server_cache_or_carried_lists_keep_the_menus_columns() {
        let menu = r#"{ menuDef { name "joinserver" rect 0 0 640 480
              itemDef { name serverlist rect 9 145 620 302 type 6 elementheight 15
                feeder 2 visible 1
                columns 9 2 20 20  22 14 14  41 40 40  306 40 20  420 5 10
                          484 20 10  528 14 14  548 20 10  568 20 20 } } }"#;
        let mut ui = ui_with_menu(menu).with_server_cache(
            PathBuf::from("/nonexistent/servercache.dat"),
            vcod_common::net::server_cache::Layout::Cod11,
        );
        assert_eq!(ui.browser.columns, &browser::COLUMNS_V5[..]);
        ui.set_browser(Browser::default());
        assert_eq!(ui.browser.columns, &browser::COLUMNS_V5[..]);
    }

    #[test]
    fn a_script_menu_draws_its_own_images_and_cursor() {
        let mut fs = Pk3Fs::empty();
        fs.overlay(
            "ui_mp/scriptmenus/team_x.menu",
            br#"{ assetGlobalDef { cursor "ui/assets/mod_cursor" }
      menuDef { name "team_x" rect 0 0 640 480 style 1 background "ui_mp/assets/back"
        itemDef { name "a" visible 1 rect 0 0 90 32 style 3 background "ui_mp/assets/pic" }
        itemDef { name "b" visible 1 rect 0 40 90 32 style 6 cvar "ui_pic" } } }"#
                .to_vec(),
        );
        let mut ui = Ui::new(&fs, "0");
        assert!(
            ui.load_script_menus(&fs, &["team_x".into()], "0")
                .is_empty()
        );
        let mut shell = Shell::new();
        shell.execute("set ui_pic ui_mp/assets/by_cvar");
        ui.open_script_popup("team_x", false, &shell, &mut Vec::new());
        let quads = ui.build(640.0, 480.0, &Localized::default(), &shell);
        assert_eq!(&*quads.last().unwrap().texture, "ui/assets/mod_cursor");
        // What loads with the level is what the open menu draws.
        let drawn: BTreeSet<String> = quads.into_iter().map(|q| q.texture.to_string()).collect();
        assert_eq!(drawn.len(), 4, "{drawn:?}");
        assert_eq!(ui.script_menu_images(&shell), drawn);
    }

    #[test]
    fn a_ui_holds_64_menus_of_128_items_beside_vcods_own() {
        let own = other_game_popup(Game::Cod1).len();
        let names: Vec<String> = (0..32).map(|i| format!("s{i}")).collect();
        for (listed, scripts) in [(1000, 0), (45, 19)] {
            let mut fs = Pk3Fs::empty();
            let list = "\"ui_mp/a.menu\" ".repeat(listed);
            fs.overlay(
                MENU_LIST,
                format!("{{ loadMenu {{ {list} }} }}").into_bytes(),
            );
            fs.overlay(INGAME_LIST, b"{ }".to_vec());
            let items = "itemDef { } ".repeat(200);
            let menu = |name: &str| format!("menuDef {{ name {name} {items} }}").into_bytes();
            fs.overlay("ui_mp/a.menu", menu("a"));
            for n in &names {
                fs.overlay(&format!("ui_mp/scriptmenus/{n}.menu"), menu(n));
            }
            let mut ui = Ui::new(&fs, "0");
            assert_eq!(ui.menus[0].items.len(), 128);
            assert!(ui.load_script_menus(&fs, &names, "0").is_empty());
            assert_eq!(ui.menus.len(), 64 + own, "{listed} listed");
            assert_eq!(ui.state.len(), ui.menus.len());
            let held = names.iter().filter(|n| ui.find(n).is_some()).count();
            assert_eq!(held, scripts, "{listed} listed");
        }
    }

    #[test]
    fn a_held_thumb_lets_go_when_the_script_menus_reload() {
        let Some(fs) = vcod_common::testing::stock_fs_11() else {
            return;
        };
        let mut ui = Ui::new(&fs, "0");
        let names = ["team_americangerman".into(), "weapon_american".into()];
        assert!(ui.load_script_menus(&fs, &names, "0").is_empty());
        let m = ui.find("weapon_american").unwrap();
        ui.thumb_drag = Some((m, 0));
        assert!(ui.load_script_menus(&fs, &[], "0").is_empty());
        assert_eq!(ui.thumb_drag, None);
        ui.mouse_move(10.0, 10.0, 640.0, 480.0, &Shell::new());
    }
}
