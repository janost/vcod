//! Contains routines ported from the RTCW-MP GPL source, Copyright (C) 1999-2010 id Software LLC, a ZeniMax Media company.
//! See NOTICE.
//!
//! Menu scripts: the item and menu script commands, `uiScript`, the CD key
//! fields, favourites and the cvars the scripts read.

use std::time::Instant;

use vcod_common::game::{Game, GameFlag};
use vcod_common::menu::Script;
use vcod_common::net::cdkey;
use vcod_common::net::master::is_host_name;
use vcod_common::ui_menu;

use super::browser::{AddFavorite, Source};
use super::feeder::List;
use super::lists::{ModRow, mods_beside};
use super::paint::fill;
use super::scan::Lookup;
use super::status::StatusQuery;
use super::{UIMENU_SCRIPT_POPUP, UNSUPPORTED, Ui, UiEffect, profiles};
use crate::console::shell::{Origin, Shell, is_local};

pub(super) fn unsupported(name: &str) -> bool {
    UNSUPPORTED.iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// What the player reads in place of a menu vcod does not show.
pub(super) fn refusal(menu: &str) -> &'static str {
    match menu.to_ascii_lowercase().as_str() {
        "single_popmenu" | "single_player_menu" => {
            "vcod plays multiplayer only. Start the single player game with the original program."
        }
        "language_restart_popmenu" | "rec_restart_popmenu" => "Restart vcod to use this setting.",
        _ => "vcod does not have this screen.",
    }
}

/// What ran a menu script: the player's click or key, or the UI on its own
/// (`onOpen`, `onClose`, the mouse and focus scripts, a server's Escape).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Trigger {
    Player,
    Event,
}

/// The `uiScript`s a server's menu may run: all that the stock script menus
/// call, and what only reads or shows.
const SERVER_SCRIPTS: &[&str] = &[
    "loadArenas",
    "voteMap",
    "voteTypeMap",
    "voteGame",
    "voteKick",
    "voteTempBan",
    "mutePlayer",
    "update",
    "clearError",
    "openMenuOnDvar",
    "openMenuOnDvarNot",
    "closeMenuOnDvar",
    "closeMenuOnDvarNot",
];

/// The `uiScript`s that write the player's files, start a process or leave
/// the game: only for the player's own click or key.
const PLAYER_SCRIPTS: &[&str] = &[
    "createPlayerProfile",
    "deletePlayerProfile",
    "loadPlayerProfile",
    "startServer",
    "runMod",
    "startOtherGame",
    "quake3",
    "joinServer",
    "addFavorite",
    "createFavorite",
    "deleteFavorite",
];

fn listed(list: &[&str], name: &str) -> bool {
    list.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// The CD key field a cvar name stands for: `cdkey1` is 0.
pub(super) fn key_field(name: &str) -> Option<usize> {
    (0..5).find(|i| name.eq_ignore_ascii_case(&format!("cdkey{}", i + 1)))
}

impl Ui {
    /// Whether `menu` is the server's: a script menu it precached, or the
    /// one its `t` opened, which a pak can put into the menu lists too.
    pub(super) fn server_menu(&self, menu: usize) -> bool {
        menu >= self.list_menus
            || (self.active_type == UIMENU_SCRIPT_POPUP && self.popup == Some(menu))
    }

    /// The console's origin for a line a script of `menu` runs.
    pub(super) fn origin(&self, menu: usize, trigger: Trigger) -> Origin {
        match trigger {
            _ if self.server_menu(menu) => Origin::Server,
            Trigger::Player => Origin::Menu,
            Trigger::Event => Origin::Event,
        }
    }

    /// Whether `menu` may run `uiScript <name>`; a refusal is logged once.
    pub(super) fn allowed(&mut self, menu: usize, trigger: Trigger, name: &str) -> bool {
        let ok = match self.origin(menu, trigger) {
            Origin::Server => listed(SERVER_SCRIPTS, name),
            Origin::Event => !listed(PLAYER_SCRIPTS, name),
            _ => true,
        };
        if !ok && self.refused.insert(name.to_ascii_lowercase()) {
            let menu = &self.menus[menu].name;
            log::warn!("menu {menu}: uiScript {name} refused, the player did not ask for it");
        }
        ok
    }

    /// `ui_joinGametype` as an index into "All" and the game types; out of
    /// range reads as All, as `UI_DrawJoinGameType` resets it (0x400088b0).
    pub(super) fn join_game_type(&self) -> usize {
        let v = self.ui_cvar("ui_joinGametype");
        v.trim()
            .parse::<f32>()
            .ok()
            .map(|f| f as i32)
            .and_then(|i| usize::try_from(i).ok())
            .filter(|&i| i <= self.game_types.len())
            .unwrap_or(0)
    }

    /// A [`UI_CVARS`] value: this input's write, else last frame's.
    pub(super) fn ui_cvar(&self, name: &str) -> String {
        if let Some(v) = self.options.pending(name) {
            return v.to_string();
        }
        self.cvars
            .get(&name.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default()
    }

    /// `Item_RunScript` over `script`, with `menu` as the item's parent.
    pub(super) fn run(
        &mut self,
        menu: usize,
        script: &Script,
        trigger: Trigger,
        shell: &Shell,
        out: &mut Vec<UiEffect>,
    ) {
        self.start_budget();
        self.running += 1;
        let origin = self.origin(menu, trigger);
        for cmd in ui_menu::script_commands(script) {
            let arg = |i: usize| cmd.get(i).map(String::as_str).unwrap_or("");
            match cmd[0].to_ascii_lowercase().as_str() {
                "play" => out.push(UiEffect::Sound(arg(1).to_string())),
                "open" if self.keeps_menu(menu, arg(1)) => {}
                "open" => self.open_menu(arg(1), shell, out),
                "close" => self.close_menu(arg(1), shell, out),
                "show" | "hide" => {
                    let visible = cmd[0].eq_ignore_ascii_case("show");
                    for (item, st) in self.menus[menu].items.iter().zip(&mut self.state[menu]) {
                        if item.name.eq_ignore_ascii_case(arg(1))
                            || item.group.eq_ignore_ascii_case(arg(1))
                        {
                            st.visible = visible;
                        }
                    }
                }
                "setitemcolor" => {
                    let c: [f32; 4] = std::array::from_fn(|k| arg(3 + k).parse().unwrap_or(0.0));
                    for (item, st) in self.menus[menu].items.iter().zip(&mut self.state[menu]) {
                        if item.name.eq_ignore_ascii_case(arg(1))
                            || item.group.eq_ignore_ascii_case(arg(1))
                        {
                            match arg(2).to_ascii_lowercase().as_str() {
                                "backcolor" => st.back = c,
                                "bordercolor" => st.border_color = c,
                                _ => {}
                            }
                        }
                    }
                }
                "exec" => out.push(UiEffect::console(arg(1).to_string(), origin)),
                "setcvar" => self.set_cvar_in(menu, arg(1), arg(2), out),
                "uiscript" if !self.allowed(menu, trigger, arg(1)) => {}
                "uiscript" if profiles::is_profile_script(arg(1)) => {
                    self.profile_script(arg(1), shell, out);
                }
                "uiscript" if menu_on_dvar(arg(1)).is_some() => {
                    self.menu_on_dvar(menu, &cmd[1..], shell, out);
                }
                // Nothing in a game, where a server's menus run; typing a
                // key still works there.
                "uiscript" if arg(1).eq_ignore_ascii_case("getCDKey") && self.in_game => {}
                "uiscript" if arg(1).eq_ignore_ascii_case("getCDKey") => {
                    let (key, check) = cdkey::menu_key(self.key_game.0);
                    self.cdkey_fields(&key, &check, out);
                }
                "uiscript" if arg(1).eq_ignore_ascii_case("verifyCDKey") => {
                    self.verify_cdkey(shell, out);
                }
                // `update ui_mousePitch` (0x4000a377): m_pitch 0.022, negated
                // when the toggle is on.
                "uiscript"
                    if arg(1).eq_ignore_ascii_case("update")
                        && arg(2).eq_ignore_ascii_case("ui_mousePitch") =>
                {
                    if let Some(v) = self.options.pending("ui_mousePitch") {
                        let on = vcod_common::text::cvar_float(v) != 0.0;
                        let pitch = if on { "-0.022" } else { "0.022" };
                        self.set_cvar_in(menu, "m_pitch", pitch, out);
                    }
                }
                "uiscript" => self.ui_script(&cmd[1..], out),
                "scriptmenuresponse" => out.push(UiEffect::ScriptMenuResponse {
                    menu: self.menus[menu].name.clone(),
                    response: arg(1).to_string(),
                }),
                // 0x40010770, 0x400107f0: the menu `fmt` names once its `%s`
                // holds the item's cvar
                "openforgametype" | "closeforgametype" => {
                    let value = self
                        .script_cvar
                        .clone()
                        .and_then(|c| self.cvar_in(menu, &c, shell))
                        .unwrap_or_default();
                    let name = fill(arg(1), &[&value]);
                    if cmd[0].eq_ignore_ascii_case("openforgametype") {
                        self.open_menu(&name, shell, out);
                    } else {
                        self.close_menu(&name, shell, out);
                    }
                }
                // `execOnCvarIntValue <cvar> <n> <command>` and its float
                // twin: the command runs when the cvar holds that value.
                "execoncvarintvalue" | "execoncvarfloatvalue" => out.push(UiEffect::ExecOnCvar {
                    cvar: arg(1).to_string(),
                    value: arg(2).trim().parse().unwrap_or(0.0),
                    int: cmd[0].eq_ignore_ascii_case("execoncvarintvalue"),
                    unset: self.server_default(arg(1)).unwrap_or_default(),
                    command: arg(3).to_string(),
                    origin,
                }),
                // Fades are cosmetic; vcod shows the item as it is.
                "fadein" | "fadeout" => {}
                // `main`'s Esc and Back to Game; inert with no game up.
                "ingameclose" if self.in_game => self.close_menu(arg(1), shell, out),
                _ => {}
            }
        }
        self.running -= 1;
    }

    /// CoD2's `openMenuOnDvar` and kin, `<dvar> <value> <menu>` (Mac 0x1548e8),
    /// the value case folded. A dvar that does not exist does nothing, as does
    /// a missing argument.
    fn menu_on_dvar(
        &mut self,
        parent: usize,
        args: &[String],
        shell: &Shell,
        out: &mut Vec<UiEffect>,
    ) {
        let Some((open, equal)) = args.first().and_then(|a| menu_on_dvar(a)) else {
            return;
        };
        let [_, dvar, value, menu, ..] = args else {
            log::debug!("ui: {}: missing arguments", args[0]);
            return;
        };
        let Some(current) = self.cvar_in(parent, dvar, shell) else {
            log::debug!("ui: {}: cannot find dvar {dvar}", args[0]);
            return;
        };
        if current.eq_ignore_ascii_case(value) == equal {
            if open {
                self.open_menu(menu, shell, out);
            } else {
                self.close_menu(menu, shell, out);
            }
        }
    }

    /// `getCDKey` (ui_mp_x86.dll 1.1 0x4000a72c): the five fields cleared,
    /// then the key's four quarters when it has 16 characters and the check
    /// when it has 4.
    fn cdkey_fields(&mut self, key: &str, check: &str, out: &mut Vec<UiEffect>) {
        for i in 1..=5 {
            self.set_cvar(&format!("cdkey{i}"), "", out);
        }
        if key.len() == 16 {
            for i in 0..4 {
                self.set_cvar(&format!("cdkey{}", i + 1), &key[i * 4..][..4], out);
            }
        }
        if check.len() == 4 {
            self.set_cvar("cdkey5", check, out);
        }
    }

    /// `verifyCDKey` (0x4000a87e): the first four fields joined are the key,
    /// the fifth its check; `ui_cdkeyvalid` says whether they pass, and a
    /// valid key is set (`net::cdkey::store`).
    fn verify_cdkey(&mut self, shell: &Shell, out: &mut Vec<UiEffect>) {
        let field = |i: u32| self.cvar(&format!("cdkey{i}"), shell).unwrap_or_default();
        let key: String = (1..=4).map(field).collect();
        let check = field(5);
        let ok = cdkey::valid(&key, &check);
        let text = if ok {
            "@EXE_CDKEYVALID"
        } else {
            "@EXE_CDKEYINVALID"
        };
        self.set_cvar("ui_cdkeyvalid", text, out);
        if ok {
            let saved = cdkey::store(self.key_game.0, &key, &check, self.key_game.1);
            out.extend(saved.err().map(UiEffect::Tell));
        }
    }

    /// `UI_RunMenuScript`, for the scripts the stock browser and main menu
    /// call.
    pub(super) fn ui_script(&mut self, args: &[String], out: &mut Vec<UiEffect>) {
        let Some(name) = args.first() else { return };
        match name.to_ascii_lowercase().as_str() {
            "refreshservers" => {
                self.browser.refresh();
                self.tops[List::Servers] = 0;
            }
            "refreshfilter" => {
                self.browser.requery();
                self.tops[List::Servers] = 0;
            }
            // CoD2's `mutePlayer` (`UI_RunMenuScript`, Mac 0x1548e8): the
            // selected row's client to `CL_MutePlayer`.
            "muteplayer" => {
                if let Some(&c) = self.player_clients.get(self.player_row) {
                    out.push(UiEffect::MutePlayer(c));
                }
            }
            "stoprefresh" | "closejoin" => self.browser.stop(),
            // `UpdateFilter` refreshes a Local list on its own (ui_mp_x86.dll
            // 0x4000ac92); the filter itself applies at every draw.
            "updatefilter" => {
                if self.browser.source == Source::Local {
                    self.browser.refresh();
                }
            }
            "serverstatus" => {
                self.status = self
                    .selected
                    .map(|addr| StatusQuery::start(addr, Instant::now()));
                self.tops[List::Status] = 0;
            }
            "addfavorite" if self.browser.source != Source::Favorites => {
                let rows = self.browser.rows();
                let picked = self
                    .selected
                    .and_then(|a| rows.iter().find(|s| s.addr == a));
                let (name, addr) = picked.map_or((String::new(), String::new()), |s| {
                    let name = s
                        .info
                        .as_ref()
                        .map_or(String::new(), |i| i.hostname.clone());
                    (name, s.addr.to_string())
                });
                self.add_favorite(&name, &addr);
            }
            "createfavorite" if self.browser.source == Source::Favorites => {
                let name = self.ui_cvar("ui_favoriteName");
                let addr = self.ui_cvar("ui_favoriteAddress");
                self.add_favorite(&name, &addr);
            }
            "deletefavorite" if self.browser.source == Source::Favorites => {
                if let Some(addr) = self.selected.take() {
                    self.browser.remove_favorite(addr);
                }
            }
            "serversort" => {
                if let Some(c) = args.get(1).and_then(|c| c.parse().ok()) {
                    self.browser.server_sort(c);
                }
            }
            // 1.5's opens `joinpb_popmenu` on a `pb` server (0x4000b124). vcod runs no
            // PunkBuster and shows the refusal (cod15-protocol-diff.md, "PunkBuster").
            "joinserver" => {
                if let Some(addr) = self.selected {
                    out.push(UiEffect::Command(format!("connect {addr}")));
                }
            }
            "quit" => out.push(UiEffect::Command("quit".into())),
            // `UI_LoadMods` (ui_mp_x86.dll 0x40009e10), at most 64.
            "loadmods" => {
                let game = match self.cod2 {
                    Some(_) => Game::Cod2,
                    None => Game::Cod1,
                };
                let root = self.mod_root.as_ref();
                self.mods = root.map_or(Vec::new(), |r| mods_beside(r, game));
                // CoD2's menu shows Launch from the start, on the first row.
                self.mod_selected = (game == Game::Cod2 && !self.mods.is_empty()).then_some(0);
                self.tops[List::Mods] = 0;
            }
            "runmod" => {
                if let Some(row) = self.mod_selected.and_then(|i| self.mods.get(i)) {
                    out.push(match row {
                        // CoD2's row of the stock game.
                        ModRow::Mod(m) if m.dir.eq_ignore_ascii_case("main") => {
                            UiEffect::RunMod(None)
                        }
                        ModRow::Mod(m) => UiEffect::RunMod(Some(m.dir.clone())),
                        ModRow::Uo => UiEffect::StartGame(GameFlag::Uo, None),
                    });
                }
            }
            // vcod's own popup.
            "startothergame" => {
                let start = |(game, server)| UiEffect::StartGame(game, Some(server));
                out.extend(self.other_game.take().map(start));
            }
            // The base game again; no stock menu calls it.
            "quake3" => out.push(UiEffect::RunMod(None)),
            "clearerror" => self.error.clear(),
            "loadarenas" => self.load_arenas(out),
            "startserver" => self.start_server(out),
            w @ ("votemap" | "votetypemap" | "votegame") => self.vote_script(w, out),
            "votekick" => self.vote_player("kick", out),
            "votetempban" => self.vote_player("tempBanUser", out),
            // vcod reads binds straight from the console, so there is
            // nothing to load; one language is all vcod reads.
            "loadcontrols" | "getlanguage" | "verifylanguage" => {}
            // The rate picker's refresh has nothing to update.
            "update" => {}
            other => log::debug!("ui: no UI script {other}"),
        }
    }

    /// The checks `addFavorite` and `createFavorite` share (ui_mp_x86.dll
    /// 0x4000a4a0), the outcome in `ui_favorite_message`. A host name is looked
    /// up first ([`Self::poll_favorite`]); retail waits for it.
    pub(super) fn add_favorite(&mut self, name: &str, addr: &str) {
        self.fav_lookup = None;
        if !name.is_empty() && is_host_name(addr) {
            let lookup = Lookup::start(addr);
            self.fav_message = lookup.line();
            self.fav_lookup = Some((name.to_string(), lookup));
            return;
        }
        let key = if name.is_empty() {
            "@EXE_FAVORITENAMEEMPTY"
        } else if addr.is_empty() {
            "@EXE_FAVORITEADDRESSEMPTY"
        } else {
            match self.browser.add_favorite(name, addr) {
                AddFavorite::InList => "@EXE_FAVORITEINLIST",
                AddFavorite::Full => "@EXE_FAVORITELISTFULL",
                AddFavorite::BadAddress => "@EXE_BADSERVERADDRESS",
                AddFavorite::Added => "@EXE_FAVORITEADDED",
            }
        };
        self.fav_message = key.to_string();
    }

    /// Adds the favourite whose host name was looked up.
    pub(super) fn poll_favorite(&mut self) {
        let answer = self.fav_lookup.as_ref().and_then(|(_, l)| l.poll());
        let Some(to) = answer else {
            return;
        };
        let (name, _) = self.fav_lookup.take().unwrap();
        match to {
            Some(to) => self.add_favorite(&name, &to.to_string()),
            None => self.fav_message = "@EXE_BADSERVERADDRESS".into(),
        }
    }

    /// Whether `script` opens a menu vcod cannot show, which tells the player
    /// why. Such a script is refused whole but for its sound, as it may close
    /// its own menu first.
    pub(super) fn refused(&self, script: &Script, out: &mut Vec<UiEffect>) -> bool {
        let cmds = ui_menu::script_commands(script);
        let args = |name: &'static str| {
            (cmds.iter())
                .filter(move |c| c.len() > 1 && c[0].eq_ignore_ascii_case(name))
                .map(|c| &c[1])
        };
        let Some(menu) = args("open").find(|n| unsupported(n) || self.find(n).is_none()) else {
            return false;
        };
        out.extend(args("play").map(|s| UiEffect::Sound(s.clone())));
        out.push(UiEffect::Tell(refusal(menu).into()));
        true
    }
}

impl Ui {
    /// [`Self::cvar`] for a script or a control of `menu`: a server's menu
    /// reads no CD key field and no rcon login, whose value a cvar test
    /// could tell it.
    pub(super) fn cvar_in(&self, menu: usize, name: &str, shell: &Shell) -> Option<String> {
        if (key_field(name).is_some() || is_local(name)) && self.server_menu(menu) {
            return None;
        }
        self.cvar(name, shell)
    }

    fn server_default(&self, name: &str) -> Option<String> {
        self.server_defaults
            .get(&name.to_ascii_lowercase())
            .cloned()
    }

    /// The cvars a menu reads: the UI's own (`ui_mousePitch` on when `m_pitch`
    /// is negative, as the UI sets it at load), anything this input set, the
    /// console's, then the server's default.
    pub(crate) fn cvar(&self, name: &str, shell: &Shell) -> Option<String> {
        if let Some(i) = key_field(name) {
            return Some(self.key_fields[i].clone());
        }
        if let Some(v) = self.options.pending(name) {
            return Some(v.to_string());
        }
        match name.to_ascii_lowercase().as_str() {
            "cl_ingame" => Some(if self.in_game { "1" } else { "0" }.into()),
            "com_errormessage" => Some(self.error.clone()),
            "ui_favorite_message" => Some(self.fav_message.clone()),
            "shortversion" => Some(crate::version_tag()),
            "ui_multiplayer" => Some("1".into()),
            "ui_mousepitch" => Some(
                if shell.cvar_f32("m_pitch") < 0.0 {
                    "1"
                } else {
                    "0"
                }
                .into(),
            ),
            lower => match self.server_cvars.get(lower) {
                Some(v) => Some(v.clone()),
                None => {
                    (shell.cvar(name).map(str::to_string)).or_else(|| self.server_default(lower))
                }
            },
        }
    }
}

/// CoD2's `uiScript` menu-on-dvar names: whether it opens, and whether it
/// acts on an equal value.
fn menu_on_dvar(name: &str) -> Option<(bool, bool)> {
    match name.to_ascii_lowercase().as_str() {
        "openmenuondvar" => Some((true, true)),
        "openmenuondvarnot" => Some((true, false)),
        "closemenuondvar" => Some((false, true)),
        "closemenuondvarnot" => Some((false, false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    use vcod_common::pk3::Pk3Fs;
    use winit::keyboard::KeyCode;

    use super::super::ITEM_TYPE_UPREDITFIELD;
    use super::super::tests::{
        apply, click_at, click_item, click_named, top_name, type_text, ui, ui_fixture, ui_with_menu,
    };
    use crate::console::shell::Effect;

    #[test]
    fn a_menu_vcod_does_not_show_is_explained() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "main" fullscreen 1 rect 0 0 640 480
                itemDef { rect 100 100 100 20 type 1 text "sp" visible 1
                    action { play "mouse_click"; close main; open single_popmenu } } }
              menuDef { name "single_popmenu" rect 0 0 100 100 }
              menuDef { name "error_popmenu" rect 0 0 100 100 } }"#,
        );
        let shell = Shell::new();
        ui.open_main(&shell, &mut Vec::new());
        let out = click_item(&mut ui, "main", "sp", &shell);
        let [UiEffect::Sound(click), UiEffect::Tell(why)] = &out[..] else {
            panic!("{out:?}");
        };
        assert_eq!(
            (click.as_str(), why.as_str()),
            ("mouse_click", refusal("single_popmenu"))
        );
        assert!(why.starts_with("vcod plays multiplayer only."));
        assert_eq!(top_name(&ui), "main");
    }

    #[test]
    fn unsupported_menus_stay_shut() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "main" rect 0 0 640 480 }
              menuDef { name "single_popmenu" rect 0 0 640 480 } }"#,
        );
        let mut out = Vec::new();
        ui.open_main(&Shell::new(), &mut out);
        ui.open_menu("single_popmenu", &Shell::new(), &mut out);
        assert_eq!(ui.open.len(), 1);
        assert_eq!(ui.menus[ui.open[0]].name, "main");
    }

    #[test]
    fn the_callvote_menu_scripts_name_the_selection() {
        let Some(mut ui) = ui() else { return };
        let mut out = Vec::new();
        ui.load_arenas(&mut out);
        let map = ui.active_maps()[0].map.clone();
        let gt = ui.game_types[ui.net_gametype()].script.clone();
        for (script, line) in [
            ("voteMap", format!("callvote map {map}")),
            ("voteTypeMap", format!("callvote typemap {gt} {map}")),
            ("voteGame", format!("callvote g_gametype {gt}")),
        ] {
            let mut out = Vec::new();
            ui.ui_script(&[script.to_string()], &mut out);
            assert_eq!(out, [UiEffect::Command(line)]);
        }
    }

    #[test]
    fn the_kick_pick_names_the_selected_player() {
        let mut ui = Ui::new(&Pk3Fs::empty(), "0");
        let t0 = Instant::now();
        ui.offer_players(t0, || vec!["^1Able".into(), "Baker Two".into()]);
        ui.offer_players(t0 + Duration::from_secs(1), || vec!["Charlie".into()]);
        assert_eq!(ui.players, ["Able", "Baker Two"]);
        let mut out = Vec::new();
        ui.ui_script(&["voteKick".to_string()], &mut out);
        assert_eq!(out, [UiEffect::Command("callvote kick \"Able\"".into())]);
        ui.player_row = 1;
        out.clear();
        ui.ui_script(&["voteKick".to_string()], &mut out);
        assert_eq!(
            out,
            [UiEffect::Command("callvote kick \"Baker Two\"".into())]
        );
        ui.offer_players(t0 + Duration::from_secs(4), || vec!["Charlie".into()]);
        out.clear();
        ui.ui_script(&["voteKick".to_string()], &mut out);
        assert!(out.is_empty(), "row 1 is past the rebuilt list");
    }

    #[test]
    fn the_temp_ban_pick_names_the_selected_player() {
        let mut ui = Ui::new(&Pk3Fs::empty(), "0");
        ui.offer_players(Instant::now(), || vec!["Able".into(), "^2Baker".into()]);
        ui.player_row = 1;
        let mut out = Vec::new();
        ui.ui_script(&["voteTempBan".to_string()], &mut out);
        assert_eq!(
            out,
            [UiEffect::Command("callvote tempBanUser \"Baker\"".into())]
        );
    }

    /// Retail's build runs off that listbox's `feederCount`.
    #[test]
    fn the_player_list_counts_only_while_a_menu_shows_it() {
        let mut ui = super::super::tests::ui_with_menu(
            r#"{ menuDef { name "callvote" rect 0 0 640 480
              itemDef { name kicklist rect 0 0 160 120 type 6 feeder 7 visible 1
                elementheight 15 columns 1 2 190 25 }
              itemDef { name hidden rect 0 0 160 120 type 6 feeder 7 visible 0 } }
              menuDef { name "other" rect 0 0 640 480
              itemDef { name hidden rect 0 0 160 120 type 6 feeder 7 visible 0 } } }"#,
        );
        let shell = Shell::new();
        assert!(!ui.player_list_shown(&shell), "no menu open");
        ui.open_menu("other", &shell, &mut Vec::new());
        assert!(!ui.player_list_shown(&shell), "its list is hidden");
        ui.open_menu("callvote", &shell, &mut Vec::new());
        assert!(ui.player_list_shown(&shell));
    }

    #[test]
    fn a_kicked_players_name_runs_no_command_of_its_own() {
        let mut ui = Ui::new(&Pk3Fs::empty(), "0");
        ui.offer_players(Instant::now(), || vec!["\";quit;".into()]);
        let mut out = Vec::new();
        ui.ui_script(&["voteKick".to_string()], &mut out);
        let [UiEffect::Command(line)] = out.as_slice() else {
            panic!("{out:?}");
        };
        assert_eq!(
            Shell::new().execute(line),
            [crate::console::shell::Effect::Unknown {
                word: "callvote".into(),
                line: "callvote kick \";quit;\"".into(),
            }]
        );
    }

    #[test]
    fn max_chars_goto_next_steps_a_full_field_on() {
        let mut ui = ui_fixture();
        let mut shell = Shell::new();
        ui.open_menu("createfavorite_popmenu", &Shell::new(), &mut Vec::new());
        let m = ui.find("createfavorite_popmenu").unwrap();
        let fields: Vec<usize> = (0..ui.menus[m].items.len())
            .filter(|&i| ui.menus[m].items[i].kind == ui_menu::ITEM_TYPE_EDITFIELD)
            .collect();
        let [name, addr] = fields[..] else {
            panic!("two fields")
        };
        ui.menus[m].items[name].max_chars = 2;
        ui.menus[m].items[name].max_chars_goto_next = true;
        click_at(&mut ui, m, name, &mut shell);
        for (code, c) in [(KeyCode::KeyA, "a"), (KeyCode::KeyB, "b")] {
            assert_eq!(ui.options.editing, Some((m, name)));
            let out = ui.edit_key(code, Some(c), &shell);
            apply(&mut shell, &out);
        }
        assert_eq!(ui.options.editing, Some((m, addr)));
        let out = ui.edit_key(KeyCode::KeyC, Some("c"), &shell);
        apply(&mut shell, &out);
        assert_eq!(shell.cvar("ui_favoriteName"), Some("ab"));
        assert_eq!(shell.cvar("ui_favoriteAddress"), Some("c"));
    }

    #[test]
    fn the_cd_key_menu_verifies_what_is_typed() {
        let Some(mut ui) = ui() else { return };
        // UO's key, which nothing else in these tests reads
        ui.key_game = (cdkey::KeyGame::Uo, false);
        let mut shell = Shell::new();
        ui.frame(Instant::now(), &shell);
        let mut out = Vec::new();
        ui.open_menu("cdkey_menu", &shell, &mut out);
        apply(&mut shell, &out);
        assert_eq!(top_name(&ui), "cdkey_menu");
        assert_eq!(ui.key_fields, [""; 5]);
        let m = ui.find("cdkey_menu").unwrap();
        let fields: Vec<usize> = (0..ui.menus[m].items.len())
            .filter(|&i| ui.menus[m].items[i].kind == ITEM_TYPE_UPREDITFIELD)
            .collect();
        assert_eq!(fields.len(), 5);
        let verify = |ui: &mut Ui, shell: &mut Shell, parts: [&str; 5]| {
            for (&i, text) in fields.iter().zip(parts) {
                click_at(ui, m, i, shell);
                let out = ui.edit_key(KeyCode::KeyA, Some(text), shell);
                apply(shell, &out);
                ui.options.editing = None;
            }
            click_named(ui, "cdkey_menu", "verify", shell);
            shell.cvar("ui_cdkeyvalid").map(str::to_string)
        };
        let bad = verify(
            &mut ui,
            &mut shell,
            ["abcd", "2345", "efgh", "6789", "0883"],
        );
        assert_eq!(bad.as_deref(), Some("@EXE_CDKEYINVALID"));
        // typed lower case, kept upper case
        assert_eq!(ui.key_fields[0], "ABCD");
        assert_eq!(shell.cvar("cdkey1"), None, "off the console");
        assert_eq!(cdkey::menu_key(cdkey::KeyGame::Uo).0, "");
        // a full field takes nothing more
        ui.key_fields[4].clear();
        let good = verify(
            &mut ui,
            &mut shell,
            ["abcd", "2345", "efgh", "6789", "0882"],
        );
        assert_eq!(good.as_deref(), Some("@EXE_CDKEYVALID"));
        let (key, check) = cdkey::menu_key(cdkey::KeyGame::Uo);
        assert_eq!((key.as_str(), check.as_str()), ("ABCD2345EFGH6789", "0882"));
        // reopened, the fields show the key
        let mut out = Vec::new();
        ui.open_menu("cdkey_menu", &shell, &mut out);
        apply(&mut shell, &out);
        assert_eq!(ui.key_fields[3..], ["6789", "0882"]);
        cdkey::forget(cdkey::KeyGame::Uo);
    }

    /// A UI over a list menu `main` and the script menu `x` its `t` opened,
    /// each with `onOpen { <script> }`.
    fn opened(script: &str) -> (Ui, Shell, Vec<Effect>) {
        let menu = |name: &str| {
            format!(
                r#"{{ menuDef {{ name "{name}" rect 0 0 640 480 onOpen {{ {script} }}
                itemDef {{ name row rect 0 0 60 20 type 1 visible 1 action {{ {script} }} }} }} }}"#
            )
            .into_bytes()
        };
        let mut fs = Pk3Fs::empty();
        fs.overlay(
            "ui_mp/menus.txt",
            br#"{ loadMenu { "ui_mp/m.menu" } }"#.to_vec(),
        );
        fs.overlay("ui_mp/m.menu", menu("main"));
        fs.overlay("ui_mp/scriptmenus/x.menu", menu("x"));
        let mut ui = Ui::new(&fs, "0");
        assert!(ui.load_script_menus(&fs, &["x".into()], "0").is_empty());
        let (mut shell, mut out) = (Shell::new(), Vec::new());
        assert!(ui.open_script_popup("x", false, &shell, &mut out));
        let ran = run_all(&mut shell, &out);
        (ui, shell, ran)
    }

    fn run_all(shell: &mut Shell, out: &[UiEffect]) -> Vec<Effect> {
        out.iter()
            .filter_map(|e| e.execute(shell))
            .flatten()
            .collect()
    }

    #[test]
    fn a_servers_menu_runs_no_command_that_needs_the_player() {
        for line in [
            "rcon x",
            "exec codkey",
            "bind w quit",
            "UNBINDALL",
            "unbind w",
            "seta name x",
            "connect 1.2.3.4",
            "+talk",
        ] {
            for script in [
                format!(r#"exec "{line}""#),
                format!(r#"exec "echo; {line}""#),
                format!(r#"execOnCvarIntValue ui_unset 0 "{line}""#),
            ] {
                let (mut ui, mut shell, ran) = opened(&script);
                let bad = |ran: &[Effect]| ran.iter().any(|e| !matches!(e, Effect::Print(_)));
                assert!(!bad(&ran), "{script}: {ran:?}");
                ui.mouse_move(5.0, 5.0, 640.0, 480.0, &shell);
                let out = ui.click(Instant::now(), &shell);
                assert!(!out.is_empty(), "{script}: the click ran it");
                let ran = run_all(&mut shell, &out);
                assert!(!bad(&ran), "{script}: {ran:?}");
                assert_eq!(shell.bind("W"), Some("+forward"));
            }
        }
        let (_, _, ran) = opened(r#"exec "cmd callvote map_restart"; exec "disconnect""#);
        assert_eq!(
            ran,
            [
                Effect::Forward("callvote map_restart".into()),
                Effect::Disconnect
            ]
        );
    }

    #[test]
    fn a_front_end_menu_over_a_servers_keeps_the_players_clicks() {
        let (mut ui, mut shell, _) = opened(r#"exec "bind w quit"; exec "exec a.cfg""#);
        ui.close_menu("x", &shell, &mut Vec::new());
        let mut out = Vec::new();
        ui.open_menu("main", &shell, &mut out);
        assert_eq!(
            run_all(&mut shell, &out),
            [Effect::Exec {
                file: "a.cfg".into(),
                origin: Origin::Server
            }]
        );
        assert_eq!(shell.bind("W"), Some("+forward"));
        ui.mouse_move(5.0, 5.0, 640.0, 480.0, &shell);
        let out = ui.click(Instant::now(), &shell);
        run_all(&mut shell, &out);
        assert_eq!(shell.bind("W"), Some("quit"));
    }

    /// A pak can put a script menu's name into the menu lists.
    #[test]
    fn a_list_menu_the_server_opens_is_the_servers() {
        let (mut ui, mut shell, _) = opened(r#"exec "bind w quit""#);
        ui.close_menu("x", &shell, &mut Vec::new());
        assert!(ui.open_script_popup("main", false, &shell, &mut Vec::new()));
        ui.mouse_move(5.0, 5.0, 640.0, 480.0, &shell);
        let out = ui.click(Instant::now(), &shell);
        assert!(!out.is_empty());
        run_all(&mut shell, &out);
        assert_eq!(shell.bind("W"), Some("+forward"));
    }

    #[test]
    fn a_servers_menu_sets_and_tests_no_local_cvar() {
        let (mut ui, mut shell, _) = opened(
            r#"setcvar sensitivity 99; setcvar ui_mousePitch 1; uiScript update ui_mousePitch;
            setcvar cl_avidemo 60; exec "set cl_forceavidemo 1"; setcvar ui_mine 1;
            uiScript openMenuOnDvar rconPassword 1234 main;
            execOnCvarIntValue rconPassword 1234 "set ui_knows 1""#,
        );
        assert_eq!(shell.cvar_f32("cl_avidemo"), 0.0);
        assert_eq!(shell.cvar_f32("cl_forceavidemo"), 0.0);
        assert_eq!(shell.cvar("ui_mine"), Some("1"));
        shell.execute("set rconPassword 1234");
        ui.mouse_move(5.0, 5.0, 640.0, 480.0, &shell);
        let out = ui.click(Instant::now(), &shell);
        run_all(&mut shell, &out);
        assert_eq!(top_name(&ui), "x");
        assert_eq!(shell.cvar("ui_knows"), None);
        for (name, live, own) in [("sensitivity", "99", "5"), ("m_pitch", "-0.022", "0.022")] {
            assert_eq!(shell.cvar(name), Some(live));
            let saved = format!("seta {name} \"{own}\"\n");
            assert!(shell.config_text().contains(&saved), "{name} is his");
        }
    }

    #[test]
    fn a_servers_menu_never_sees_the_cd_key() {
        let script = r#"uiScript getCDKey; setcvar cdkey2 X; exec "setfromcvar name cdkey1";
            uiScript openMenuOnDvar cdkey1 ABCD main"#;
        let (mut ui, mut shell, _) = opened(script);
        assert_eq!(shell.cvar("cdkey1"), None);
        assert_eq!(ui.key_fields, [""; 5]);
        ui.key_fields[0] = "ABCD".into();
        let x = ui.find("x").unwrap();
        let mut out = Vec::new();
        ui.run(
            x,
            &Script::of(["uiScript", "openMenuOnDvar", "cdkey1", "ABCD", "main"]),
            Trigger::Player,
            &shell,
            &mut out,
        );
        assert_eq!(top_name(&ui), "x");
        assert_eq!(ui.cvar_in(x, "CDKEY1", &shell), None);
        let main = ui.find("main").unwrap();
        assert_eq!(ui.cvar_in(main, "cdkey1", &shell).as_deref(), Some("ABCD"));
        run_all(
            &mut shell,
            &[UiEffect::Command("setfromcvar name cdkey1".into())],
        );
        assert_eq!(shell.cvar("name"), Some(""));
        // the next game starts without it
        ui.close_all();
        assert_eq!(ui.key_fields, [""; 5]);
    }

    #[test]
    fn open_for_game_type_reads_the_items_own_cvar() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "main" rect 0 0 640 480
                 itemDef { name b text "b" type 1 rect 0 0 100 20 visible 1 cvar "mod_type"
                   action { openForGameType "settings_%s" } } }
               menuDef { name "settings_ctf" rect 0 0 640 480 } }"#,
        );
        let mut shell = Shell::new();
        shell.execute("set mod_type ctf");
        ui.open_main(&shell, &mut Vec::new());
        ui.frame(Instant::now(), &shell);
        click_named(&mut ui, "main", "b", &mut shell);
        assert_eq!(top_name(&ui), "settings_ctf");
    }

    #[test]
    fn the_password_and_filter_popups_set_their_cvars() {
        let Some(mut ui) = ui() else { return };
        let mut shell = Shell::new();
        ui.frame(Instant::now(), &shell);
        ui.open_menu("joinserver", &Shell::new(), &mut Vec::new());
        click_named(&mut ui, "joinserver", "passwordenter", &mut shell);
        assert_eq!(top_name(&ui), "password_popmenu");
        click_named(&mut ui, "password_popmenu", "passwordEntry", &mut shell);
        type_text(&mut ui, "letmein_and_more", &mut shell);
        // `maxchars 12`.
        assert_eq!(shell.cvar("password"), Some("letmein_and_"));
        assert_eq!(shell.userinfo().password, "letmein_and_");
        click_named(&mut ui, "password_popmenu", "yes", &mut shell);
        assert_eq!(top_name(&ui), "joinserver");

        click_named(&mut ui, "joinserver", "filterServers", &mut shell);
        assert_eq!(top_name(&ui), "filter_popmenu");
        let m = ui.find("filter_popmenu").unwrap();
        let i = ui.menus[m]
            .items
            .iter()
            .position(|i| i.cvar.as_deref() == Some("ui_browserShowEmpty"))
            .unwrap();
        click_at(&mut ui, m, i, &mut shell);
        assert_eq!(shell.cvar("ui_browserShowEmpty"), Some("0"));
        assert!(!ui.browser.filter.show_empty);
    }
}
