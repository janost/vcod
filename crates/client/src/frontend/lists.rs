//! Contains routines ported from the RTCW-MP GPL source, Copyright (C) 1999-2010 id Software LLC, a ZeniMax Media company.
//! See NOTICE.
//!
//! The Mods list's rows, the server list's columns, the wheel and the
//! browser's per-frame poll.

use std::time::Instant;

use vcod_common::game::Game;
use vcod_common::game_dir::{Home, has_uo};
use vcod_common::pk3::{ModEntry, mod_list};
use vcod_common::text::atoi_msvc;
use vcod_common::ui_menu::{FEEDER_SERVERS, UiItem, UiMenu};

use super::browser::{Filter, Source, Status};
use super::create::Arena;
use super::feeder::List;
use super::input::exec_key;
use super::script::Trigger;
use super::{K_MWHEELDOWN, K_MWHEELUP, UI_CVARS, Ui, UiEffect, browser};
use crate::console::shell::Shell;

/// A row of the Mods list.
pub(super) enum ModRow {
    Mod(ModEntry),
    /// United Offensive, which vcod starts again for.
    Uo,
}

/// `UI_LoadMods`' rows, at most 64 mods, and United Offensive where its folder would stand.
pub(super) fn mods_beside((home, base): &(Home, String), game: Game) -> Vec<ModRow> {
    let mut mods = mod_list(home, base, game);
    mods.truncate(64);
    let uo_at = mods.partition_point(|m| m.dir.to_ascii_lowercase().as_str() < "uo");
    let mut rows: Vec<ModRow> = mods.into_iter().map(ModRow::Mod).collect();
    if !base.eq_ignore_ascii_case("uo") && has_uo(home.install()) {
        rows.insert(uo_at, ModRow::Uo);
    }
    rows
}

impl Ui {
    /// Under the frame digest the pulses and the edit cursor's blink read
    /// `ms`, a clock a replay repeats, in place of the wall clock; `None`
    /// goes back to the wall clock at the next [`Self::frame`].
    pub fn set_digest_clock(&mut self, ms: Option<i32>) {
        self.digest_clock = ms;
        if let Some(ms) = ms {
            self.real_time = ms;
        }
    }

    /// Once a frame while a menu is up: reads the browser's cvars and runs
    /// the network queries.
    pub fn frame(&mut self, now: Instant, shell: &Shell) {
        let start = *self.clock.get_or_insert(now);
        self.real_time = now.duration_since(start).as_millis() as i32;
        self.real_time = self.digest_clock.unwrap_or(self.real_time);
        self.cvars = UI_CVARS
            .iter()
            .map(|n| {
                (
                    n.to_ascii_lowercase(),
                    shell.cvar(n).unwrap_or("").to_string(),
                )
            })
            .collect();
        let on = |n: &str| atoi_msvc(&self.ui_cvar(n)) != 0;
        // 1.1 has none of these.
        let rule = |n: &str| shell.cvar(n).map_or(-1, atoi_msvc);
        let filter = Filter {
            show_full: on("ui_browserShowFull"),
            show_empty: on("ui_browserShowEmpty"),
            show_password: on("ui_browserShowPassword"),
            show_no_password: on("ui_browserShowNoPassword"),
            pure_only: rule("ui_browserShowPure") > 0,
            dedicated_only: rule("ui_browserShowDedicated") > 0,
            modded: rule("ui_browserMod"),
            friendly_fire: rule("ui_browserFriendlyfire"),
            killcam: rule("ui_browserKillcam"),
            punkbuster: rule("ui_browserShowPunkBuster"),
            jeeps: rule("ui_browserShowJeeps"),
            tanks: rule("ui_browserShowTanks"),
            game_type: self
                .join_game_type()
                .checked_sub(1)
                .map(|i| self.game_types[i].script.clone()),
        };
        if filter != self.browser.filter {
            self.browser.filter = filter;
            self.tops[List::Servers] = 0;
        }
        // A console `set` or the config picked another source.
        let source = Source::from_cvar(&self.ui_cvar("ui_netSource"));
        if source != self.browser.source {
            self.browser.stop();
            self.browser.source = source;
            self.browser.status = Status::Idle;
            self.selected = None;
            self.tops[List::Servers] = 0;
        }
        self.browser.max_ping = shell.cvar_f32("cl_maxPing") as u32;
        self.browser.poll(now);
        self.poll_favorite();
        if let Some(q) = &mut self.status {
            q.poll(now);
        }
        self.clamp_tops(shell);
        self.repeat_arrow(now);
    }

    /// A wheel notch: scrolls the list under the cursor (vcod's own, on purpose), else
    /// runs the menu's `execKey` for the wheel, else steps the focus (cod11-front-end.md
    /// section 19, "The wheel"). An edit field keeps it.
    pub fn wheel(&mut self, down: bool, shell: &Shell) -> Vec<UiEffect> {
        let mut out = Vec::new();
        self.options.new_input();
        if self.editing() {
            return out;
        }
        self.release();
        self.settle_focus(shell, &mut out);
        let Some(top) = self.focused_menu() else {
            return out;
        };
        if self.wheel_scroll(top, !down) {
            return out;
        }
        let key = if down { K_MWHEELDOWN } else { K_MWHEELUP };
        if let Some(script) = exec_key(&self.menus[top], key) {
            self.run(top, &script, Trigger::Player, shell, &mut out);
        } else {
            self.any_key(top, Trigger::Player, shell, &mut out);
            self.step_focus(top, down, shell, &mut out);
        }
        self.settle_focus(shell, &mut out);
        out
    }

    /// A server list cell ([`browser::column_cell`]); the map column prints
    /// [`browser::Browser::map_name`] (`UI_FeederItemText` column 3, Mac
    /// 0x152e8a).
    pub(super) fn list_cell(&self, s: &browser::Server, kind: browser::Column) -> browser::Cell {
        if kind == browser::Column::Map {
            let map = s.info.as_ref().map_or("", |i| &i.mapname);
            return browser::Cell::Text(self.browser.map_name(map).into());
        }
        browser::column_cell(s, kind)
    }
}

/// The server list's layout off its list box (1.5's `joinserver.menu` lists
/// nine columns to 1.1's six), and CoD2's map names off the arenas.
pub(super) fn lay_out(browser: &mut browser::Browser, menus: &[UiMenu], arenas: &[Arena]) {
    browser.columns = (menus.iter().flat_map(|m| &m.items))
        .find(|i| i.feeder == Some(FEEDER_SERVERS) && !i.columns.is_empty())
        .map_or(&browser::COLUMNS_V1, |i| {
            browser::columns_for(i.columns.len())
        });
    browser.map_names.clear();
    if browser.columns.len() == browser::COLUMNS_V118.len() {
        for a in arenas {
            let name = browser.map_names.entry(a.map.to_ascii_lowercase());
            name.or_insert_with(|| a.long_name.clone());
        }
    }
}

/// Rows a list box shows whole: Q3 stops at the last that fits.
pub(super) fn visible_rows(item: &UiItem) -> usize {
    ((item.rect[3] - 2.0) / item.element_height.max(1.0))
        .floor()
        .max(1.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::net::SocketAddrV4;
    use std::time::Duration;

    use vcod_common::localize::Localized;
    use vcod_common::ui_menu::{
        self, FEEDER_ALLMAPS, FEEDER_MODS, FEEDER_SERVERSTATUS, ITEM_TYPE_LISTBOX,
    };
    use winit::keyboard::KeyCode;

    use super::super::listbox;
    use super::super::status::StatusQuery;
    use super::super::tests::{
        click_at, click_item, click_named, map_list, top_name, type_text, ui, ui_with_menu,
    };

    #[test]
    fn the_server_info_list_scrolls() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "serverinfo" rect 0 0 640 480
              itemDef { rect 100 100 400 100 type 6 feeder 13 visible 1
                elementheight 16 columns 1 0 0 40 } } }"#,
        );
        let shell = Shell::new();
        let (m, i) = ui
            .menus
            .iter()
            .enumerate()
            .find_map(|(m, menu)| {
                let i = menu.items.iter().position(|i| {
                    i.kind == ITEM_TYPE_LISTBOX && i.feeder == Some(FEEDER_SERVERSTATUS)
                })?;
                Some((m, i))
            })
            .expect("the menu lists the server's status");
        let rows = (0..40)
            .map(|n| {
                [
                    format!("key{n}"),
                    n.to_string(),
                    String::new(),
                    String::new(),
                ]
            })
            .collect();
        let name = ui.menus[m].name.clone();
        let mut out = Vec::new();
        // Opening runs the menu's `serverstatus` query; the rows come after.
        ui.open_menu(&name, &shell, &mut out);
        ui.status = Some(StatusQuery::with_rows(rows));
        let r = ui.menus[m].items[i].rect;
        ui.mouse_move(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0, 640.0, 480.0, &shell);
        assert_eq!(ui.hover, Some((m, i)));
        ui.wheel(true, &shell);
        ui.wheel(true, &shell);
        assert_eq!(ui.tops[FEEDER_SERVERSTATUS], 2);
        let item = ui.menus[m].items[i].clone();
        assert_eq!(ui.list_scroll(&item), Some((40, 2)));
    }

    #[test]
    fn the_wheel_ends_an_arrow_hold_and_scrolls_the_list_under_it() {
        let Some(mut ui) = ui() else { return };
        let shell = Shell::new();
        let (_, arrow) = map_list(&mut ui);
        let t0 = Instant::now();
        ui.mouse_move(arrow[0], arrow[1], 640.0, 480.0, &shell);
        ui.click(t0, &shell);
        assert_eq!((ui.tops[FEEDER_ALLMAPS], ui.map_row), (1, 0));
        ui.wheel(true, &shell);
        ui.wheel(true, &shell);
        ui.wheel(false, &shell);
        ui.frame(t0 + Duration::from_millis(700), &shell);
        assert_eq!(
            (ui.tops[FEEDER_ALLMAPS], ui.map_row),
            (2, 0),
            "no repeat after the hold"
        );
    }

    #[test]
    fn the_server_lists_keys_move_its_selection_under_the_cursor_and_left_steps_the_focus() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "joinserver" rect 0 0 640 480
              itemDef { rect 40 100 560 200 type 6 feeder 2 visible 1
                elementheight 16 columns 1 0 0 40 }
              itemDef { rect 40 340 120 24 type 1 text "Back" visible 1 } } }"#,
        );
        let shell = Shell::new();
        ui.open_menu("joinserver", &shell, &mut Vec::new());
        let top = *ui.open.last().unwrap();
        ui.browser.source = browser::Source::Favorites;
        for i in 0..40 {
            ui.browser.add_favorite("", &format!("10.0.0.{i}:28960"));
        }
        let list = (ui.menus[top].items.iter())
            .position(|i| i.feeder == Some(FEEDER_SERVERS))
            .unwrap();
        let item = ui.menus[top].items[list].clone();
        let page = listbox::ListGeom::from(&item).page;
        let row = |ui: &Ui| {
            let rows = ui.browser.rows();
            rows.iter().position(|s| Some(s.addr) == ui.selected)
        };
        // Off the list the arrows step the focus.
        ui.mouse_move(1.0, 1.0, 640.0, 480.0, &shell);
        assert!(ui.key(KeyCode::ArrowDown, &shell).0);
        assert_eq!(row(&ui), None);
        assert!(ui.focus.contains_key(&top), "a focus step");
        let r = item.rect;
        ui.mouse_move(r[0] + 40.0, r[1] + 40.0, 640.0, 480.0, &shell);
        assert!(ui.key(KeyCode::ArrowDown, &shell).0);
        assert_eq!(row(&ui), Some(0), "the first arrow picks the first row");
        ui.key(KeyCode::ArrowDown, &shell);
        assert_eq!(row(&ui), Some(1));
        ui.key(KeyCode::PageDown, &shell);
        assert_eq!(row(&ui), Some(1 + page), "a page moves the selection");
        assert!(
            ui.tops[FEEDER_SERVERS] <= 1 + page
                && 1 + page < ui.tops[FEEDER_SERVERS] + visible_rows(&item)
        );
        ui.key(KeyCode::End, &shell);
        assert_eq!(row(&ui), Some(39));
        ui.key(KeyCode::PageUp, &shell);
        assert_eq!(row(&ui), Some(39 - page));
        assert_eq!(ui.focus.get(&top), Some(&list));
        ui.key(KeyCode::ArrowLeft, &shell);
        assert_ne!(ui.focus.get(&top), Some(&list), "no list takes left");
    }

    #[test]
    fn the_mods_list_scrolls_by_its_bar_and_a_held_arrow_repeats() {
        let ui = ui_with_menu(
            r#"{ menuDef { name "mods_menu" rect 0 0 640 480 onOpen { uiScript loadMods }
              itemDef { rect 100 100 300 160 type 6 feeder 9 visible 1
                elementheight 16 columns 1 0 0 40 } } }"#,
        );
        let root = tempfile::tempdir().unwrap();
        for n in 0..16 {
            let dir = root.path().join(format!("mod{n:02}"));
            std::fs::create_dir_all(&dir).unwrap();
            let mut w = zip::ZipWriter::new(std::fs::File::create(dir.join("z.pk3")).unwrap());
            w.start_file("a.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            w.finish().unwrap();
        }
        let mut ui = ui.with_mod_root(root.path().to_path_buf(), "main".into());
        let shell = Shell::new();
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        assert_eq!(ui.mods.len(), 16);
        let m = ui.find("mods_menu").unwrap();
        let item = ui.menus[m]
            .items
            .iter()
            .find(|i| i.feeder == Some(FEEDER_MODS))
            .unwrap()
            .clone();
        let max = listbox::max_scroll(&item, 16);
        assert!(
            max >= 3,
            "the list holds {} rows",
            listbox::ListGeom::from(&item).page
        );
        let [x, y, w, h] = item.rect;
        // The down arrow steps on the press, again 500 ms on, and stops at
        // the release.
        let t0 = Instant::now();
        ui.mouse_move(x + w - 8.0, y + h - 4.0, 640.0, 480.0, &shell);
        ui.click(t0, &shell);
        assert_eq!(ui.tops[FEEDER_MODS], 1);
        ui.frame(t0 + Duration::from_millis(490), &shell);
        assert_eq!(ui.tops[FEEDER_MODS], 1);
        // Off the arrow the capture still steps it.
        ui.mouse_move(x + 10.0, y + 10.0, 640.0, 480.0, &shell);
        ui.frame(t0 + Duration::from_millis(510), &shell);
        assert_eq!(ui.tops[FEEDER_MODS], 2);
        ui.release();
        ui.frame(t0 + Duration::from_millis(2000), &shell);
        assert_eq!(ui.tops[FEEDER_MODS], 2);
        assert_eq!(ui.mod_selected, None, "the bar picks no row");
        // A row click counts from the first row drawn.
        ui.click(t0 + Duration::from_secs(3), &shell);
        assert_eq!(ui.mod_selected, Some(2));
        assert!(ui.key(KeyCode::End, &shell).0);
        assert_eq!(ui.mod_selected, Some(15));
        assert_eq!(
            ui.tops[FEEDER_MODS],
            16 - listbox::ListGeom::from(&item).page
        );
    }

    #[test]
    fn a_15_server_list_draws_the_hardware_and_punkbuster_icons() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "joinserver" rect 0 0 640 480
              itemDef { name serverlist rect 9 145 620 302 type 6 elementheight 15
                feeder 2 visible 1
                columns 9 2 20 20  22 14 14  41 40 40  306 40 20  420 5 10
                          484 20 10  528 14 14  548 20 10  568 20 20 } } }"#,
        );
        assert_eq!(ui.browser.columns, &browser::COLUMNS_V5[..]);
        let addr: SocketAddrV4 = "10.0.0.1:28960".parse().unwrap();
        let mut s = browser::Server::new(addr);
        s.info = Some(vcod_common::net::master::ServerInfo {
            hostname: "pb".into(),
            protocol: 6,
            punkbuster: true,
            hardware: 1,
            ..Default::default()
        });
        s.ping = Some(30);
        ui.browser.lists[0].push(s);
        let shell = Shell::new();
        ui.open_menu("joinserver", &shell, &mut Vec::new());
        let quads = ui.build(640.0, 480.0, &Localized::default(), &shell);
        let at = |tex: &str| {
            let q = quads.iter().find(|q| *q.texture == *tex).unwrap();
            (q.verts[0], q.verts[2])
        };
        // x 9 + 1 + 4 + pos, y 145 + 1 - 1 + 15 / 2.
        assert_eq!(
            at("ui_mp/assets/server_hardware_linux_dedicated"),
            ([36.0, 152.5], [50.0, 166.5])
        );
        assert_eq!(
            at("ui_mp/assets/punkbusterlogo"),
            ([542.0, 152.5], [556.0, 166.5])
        );
    }

    #[test]
    fn a_shortened_server_list_shows_its_rows() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "joinserver" rect 0 0 640 480
              itemDef { name serverlist rect 9 145 620 302 type 6 elementheight 15
                feeder 2 visible 1
                columns 9 2 20 20  22 14 14  41 40 40  306 40 20  420 5 10
                          484 20 10  528 14 14  548 20 10  568 20 20 } } }"#,
        );
        ui.browser.lan_targets.clear();
        for i in 0..100u8 {
            let mut s = browser::Server::new(SocketAddrV4::new([10, 0, 0, i].into(), 28960));
            s.info = Some(vcod_common::net::master::ServerInfo {
                hostname: format!("host{i}"),
                clients: u32::from(i < 5),
                max_clients: 9,
                ..Default::default()
            });
            s.ping = Some(30);
            ui.browser.lists[0].push(s);
        }
        let mut shell = Shell::new();
        for on in ["Full", "Empty", "Password", "NoPassword"] {
            shell.execute(&format!("set ui_browserShow{on} 1"));
        }
        let now = Instant::now();
        ui.frame(now, &shell);
        ui.open_menu("joinserver", &shell, &mut Vec::new());
        let last = listbox::max_scroll(&ui.menus[0].items[0], 100);
        ui.tops[FEEDER_SERVERS] = last;
        ui.frame(now, &shell);
        assert_eq!(ui.tops[FEEDER_SERVERS], last);
        shell.execute("set ui_browserShowEmpty 0");
        ui.frame(now, &shell);
        assert_eq!((ui.browser.row_count(), ui.tops[FEEDER_SERVERS]), (5, 0));

        shell.execute("set ui_browserShowEmpty 1");
        ui.frame(now, &shell);
        ui.tops[FEEDER_SERVERS] = 80;
        ui.browser.lists[0].truncate(40);
        ui.frame(now, &shell);
        let item = &ui.menus[0].items[0];
        assert_eq!(ui.tops[FEEDER_SERVERS], listbox::max_scroll(item, 40));
        ui.ui_script(&["RefreshFilter".into()], &mut Vec::new());
        assert_eq!(ui.tops[FEEDER_SERVERS], 0);
    }

    #[test]
    fn a_favourite_by_host_name_is_looked_up() {
        let mut ui = ui_with_menu("{ }");
        ui.browser.lan_targets.clear();
        // No name holds a NUL, so no name server is asked.
        for (addr, ends) in [
            ("localhost:29661", "@EXE_FAVORITEADDED"),
            ("no\0where", "@EXE_BADSERVERADDRESS"),
        ] {
            ui.add_favorite("Home", addr);
            assert_eq!(ui.fav_message, format!("Looking up {addr}..."));
            let until = Instant::now() + std::time::Duration::from_secs(20);
            while ui.fav_lookup.is_some() && Instant::now() < until {
                ui.frame(Instant::now(), &Shell::new());
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(ui.fav_message, ends);
        }
        let home = "127.0.0.1:29661".parse().unwrap();
        assert_eq!(ui.browser.listed(Source::Favorites), [home]);
    }

    #[test]
    fn a_favourite_is_added_off_the_list_or_typed_in() {
        let Some(ui) = ui() else { return };
        let dir = tempfile::tempdir().unwrap();
        let mut ui = ui.with_server_cache(
            dir.path().join("servercache.dat"),
            vcod_common::net::server_cache::Layout::Cod11,
        );
        ui.browser.lan_targets.clear();
        let mut shell = Shell::new();
        for show in ["Full", "Empty", "NoPassword"] {
            shell.execute(&format!("set ui_browserShow{show} 1"));
        }
        ui.frame(Instant::now(), &shell);
        ui.open_menu("joinserver", &Shell::new(), &mut Vec::new());
        // Add To Favorites, `visible 0` in the file, adds the picked server of the list.
        for (picked, message) in [
            (None, "@EXE_FAVORITENAMEEMPTY"),
            (Some("10.0.0.9:28960"), "@EXE_FAVORITEADDED"),
        ] {
            ui.selected = picked.map(|a| a.parse().unwrap());
            if let Some(addr) = ui.selected {
                let mut lan = browser::Server::new(addr);
                lan.info = Some(vcod_common::net::master::ServerInfo {
                    hostname: "Lan".into(),
                    ..Default::default()
                });
                ui.browser.lists[Source::Local as usize].push(lan);
            }
            click_named(&mut ui, "joinserver", "addFavorite", &mut shell);
            assert_eq!(top_name(&ui), "fav_message_popmenu");
            assert_eq!(ui.fav_message, message);
            // Its action opens the browser again, which empties and asks the LAN anew.
            click_named(&mut ui, "fav_message_popmenu", "fav_msg_ok", &mut shell);
        }
        // Local, then Internet, then Favorites; New Favorite shows on the last.
        click_named(&mut ui, "joinserver", "sourcefield", &mut shell);
        assert_eq!(ui.browser.source, Source::Internet);
        click_named(&mut ui, "joinserver", "sourcefield", &mut shell);
        assert_eq!(shell.cvar("ui_netSource"), Some("2"));
        let join = ui.find("joinserver").unwrap();
        let shown = ["addFavorite", "delfavorite"].map(|name| {
            let items = &ui.menus[join].items;
            let i = items.iter().position(|it| it.name == name).unwrap();
            ui.shown(join, i, &shell)
        });
        assert_eq!(shown, [false, true], "on Favorites");
        click_named(&mut ui, "joinserver", "createFavorite", &mut shell);
        assert_eq!(top_name(&ui), "createfavorite_popmenu");
        let m = ui.find("createfavorite_popmenu").unwrap();
        let fields: Vec<usize> = (0..ui.menus[m].items.len())
            .filter(|&i| ui.menus[m].items[i].kind == ui_menu::ITEM_TYPE_EDITFIELD)
            .collect();
        for (&i, text) in fields.iter().zip(["Home", "10.0.0.7:29661"]) {
            click_at(&mut ui, m, i, &mut shell);
            type_text(&mut ui, text, &mut shell);
        }
        assert_eq!(shell.cvar("ui_favoriteAddress"), Some("10.0.0.7:29661"));
        ui.frame(Instant::now(), &shell);
        click_named(&mut ui, "createfavorite_popmenu", "yes", &mut shell);
        assert_eq!(top_name(&ui), "fav_message_popmenu");
        assert_eq!(ui.fav_message, "@EXE_FAVORITEADDED");
        let mut rows: Vec<String> = ui
            .browser
            .rows()
            .iter()
            .map(|s| s.addr.to_string())
            .collect();
        rows.sort();
        assert_eq!(rows, ["10.0.0.7:29661", "10.0.0.9:28960"]);
    }

    #[test]
    fn the_game_type_owner_draw_cycles_the_filter_through_all_and_the_scripts() {
        let Some(mut ui) = ui() else { return };
        let mut shell = Shell::new();
        let mut out = Vec::new();
        ui.open_menu("joinserver", &Shell::new(), &mut out);
        ui.frame(Instant::now(), &shell);
        assert_eq!(ui.browser.filter.game_type, None);
        let out = click_item(&mut ui, "joinserver", "@MENU_GAME_TYPE", &shell);
        assert!(out.contains(&UiEffect::Command("set ui_joinGametype \"1\"".into())));
        shell.execute("set ui_joinGametype 1");
        ui.mouse_move(0.0, 0.0, 640.0, 480.0, &shell);
        ui.frame(Instant::now(), &shell);
        assert_eq!(ui.browser.filter.game_type.as_deref(), Some("bel"));
        // Past the last script wraps to All.
        shell.execute("set ui_joinGametype 5");
        ui.mouse_move(0.0, 0.0, 640.0, 480.0, &shell);
        ui.frame(Instant::now(), &shell);
        assert_eq!(ui.browser.filter.game_type.as_deref(), Some("tdm"));
        let out = click_item(&mut ui, "joinserver", "@MENU_GAME_TYPE", &shell);
        assert!(out.contains(&UiEffect::Command("set ui_joinGametype \"0\"".into())));
    }
}
