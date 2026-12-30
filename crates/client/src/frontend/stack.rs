//! Contains routines ported from the RTCW-MP GPL source, Copyright (C) 1999-2010 id Software LLC, a ZeniMax Media company.
//! See NOTICE.
//!
//! The menu stack: which menus are open, opening and closing them by name
//! and the main, in-game, error and script menus.

use std::collections::HashMap;

use vcod_common::game::GameFlag;
use winit::keyboard::KeyCode;

use super::input::exec_key;
use super::script::{Trigger, refusal, unsupported};
use super::{
    UIMENU_INGAME, UIMENU_MAIN, UIMENU_NONE, UIMENU_QUICKMAP, UIMENU_SCRIPT_POPUP,
    UIMENU_WM_QUICKMESSAGE, Ui, UiEffect,
};
use crate::console::shell::Shell;

/// How deep menus open menus, and how many one input or event opens. Retail
/// recurses forever on a menu that opens itself.
const MAX_OPENING: u32 = 16;
const MAX_OPENS: u32 = 64;

/// The popup that shows `com_errorMessage`.
const ERROR_POPUP: &str = "error_popmenu";

impl Ui {
    /// Whether a menu is up and taking input.
    pub fn active(&self) -> bool {
        !self.open.is_empty() && !self.down
    }

    /// `UI_IS_FULLSCREEN` (ui_mp_x86.dll 0x40016ab0): a menu on the stack
    /// flagged visible and fullscreen, a UI taken down by a key included.
    pub fn fullscreen(&self) -> bool {
        self.open.iter().any(|&m| self.menus[m].fullscreen)
    }

    /// The open menus `Menu_PaintAll` paints, bottom first: the stack from
    /// its topmost fullscreen menu up, a hidden one counting (1.1
    /// 0x40018a00..0x40018a46, cod11-front-end.md 18.4.1).
    pub(super) fn painted(&self) -> &[usize] {
        let open = self.open.iter().rposition(|&m| self.menus[m].fullscreen);
        let hidden = self
            .hidden
            .iter()
            .filter(|&&(m, _)| self.menus[m].fullscreen);
        let from = open
            .into_iter()
            .chain(hidden.map(|&(_, below)| below))
            .max();
        &self.open[from.unwrap_or(0)..]
    }

    /// `CG_AreHudMenusHidden` (CoD2MP_s.exe 0x4c37d0, cod2-hud.md 1.1): every menu but the quick
    /// message one and those it opens.
    pub fn hides_hud(&self) -> bool {
        self.active() && self.active_type != UIMENU_WM_QUICKMESSAGE
    }

    /// `CL_GetMenuBlurRadius` (CoD2 Mac 0x00172970): the painted menus'
    /// `blurWorld`s added in quadrature, in 480-high virtual units. The caller
    /// drops it on a demo (cod2-materials.md 9.12).
    pub fn blur_world(&self) -> f32 {
        if !self.active() {
            return 0.0;
        }
        self.open
            .iter()
            .map(|&m| self.menus[m].blur_world.powi(2))
            .sum::<f32>()
            .sqrt()
    }

    /// `_UI_KeyEvent` (0x4000d6f0) with no focused menu, for a key, a button or
    /// a release: takes the UI down and leaves the menus where they are. True
    /// when the key went that way.
    pub(super) fn unfocused_key(&mut self) -> bool {
        if self.active() && self.focused_menu().is_none() {
            self.down = true;
            return true;
        }
        false
    }

    /// The main menu, as retail shows it with no game up. While connecting
    /// or loading this is also what Esc opens (`UIMENU_MAIN`).
    pub fn open_main(&mut self, shell: &Shell, out: &mut Vec<UiEffect>) {
        self.server_cvars.clear();
        self.in_game = false;
        self.active_type = UIMENU_MAIN;
        self.open_menu("main", shell, out);
    }

    /// `UI_SetActiveMenu` 1 (ui_mp_x86.dll 0x4000d8a9): `main`, then
    /// `error_popmenu` while `com_errorMessage` holds anything but `;`
    /// (0x4000d8ef). Nothing closes first.
    pub fn set_active_main(&mut self, shell: &Shell, out: &mut Vec<UiEffect>) {
        self.open_main(shell, out);
        if !self.error.is_empty() && !self.error.eq_ignore_ascii_case(";") {
            self.open_menu(ERROR_POPUP, shell, out);
        }
    }

    /// The main menu over a game: `cl_ingame` 1 swaps Join a Game and Start
    /// New Server for Back to Game and Disconnect, and its Esc closes it.
    pub fn open_ingame(&mut self, shell: &Shell, out: &mut Vec<UiEffect>) {
        self.open.clear();
        self.hidden.clear();
        self.in_game = true;
        self.active_type = UIMENU_INGAME;
        self.open_menu("main", shell, out);
    }

    /// Everything closes when a game starts.
    pub fn close_all(&mut self) {
        self.open.clear();
        self.hidden.clear();
        self.down = false;
        self.active_type = UIMENU_NONE;
        self.focus_menu = None;
        self.hover = None;
        self.options.clear();
        self.status = None;
        self.browser.stop();
        self.in_game = false;
        self.key_fields = Default::default();
    }

    /// A drop or a failed connect: the main menu with the error popup over
    /// it, as `Com_Error` leaves retail.
    pub fn show_error(&mut self, message: &str, shell: &Shell, out: &mut Vec<UiEffect>) {
        self.error = message.to_string();
        self.told = false;
        self.server_cvars.clear();
        self.in_game = false;
        self.active_type = UIMENU_MAIN;
        self.open_menu("main", shell, out);
        self.open_menu(ERROR_POPUP, shell, out);
    }

    /// Asks over the main menu whether to start `game`, titled `title`, on `server`.
    pub fn offer_other_game(
        &mut self,
        (game, title): (GameFlag, &str),
        server: String,
        shell: &Shell,
        out: &mut Vec<UiEffect>,
    ) {
        const POPUP: &str = "start_game_popmenu";
        self.other_game = Some((game, server));
        if let Some(menu) = self.find(POPUP)
            && let Some(question) = self.menus[menu]
                .items
                .iter_mut()
                .find(|i| i.name == "question")
        {
            question.text = format!("This server runs {title}. Start {title} now?");
        }
        self.open_menu(POPUP, shell, out);
    }

    /// `message` in `error_popmenu` over the menu that is up, else over the
    /// main menu. False with no such menu loaded, or while it shows another
    /// message.
    pub fn tell(&mut self, message: &str, shell: &Shell, out: &mut Vec<UiEffect>) -> bool {
        let Some(popup) = self.find(ERROR_POPUP).filter(|&m| !self.on_stack(m)) else {
            return false;
        };
        if !self.active() {
            self.open_main(shell, out);
        }
        self.error = message.to_string();
        self.told = self.active();
        self.open_menu(&self.menus[popup].name.clone(), shell, out);
        true
    }

    /// The popup's `open main` (its Exit and Esc) after a [`Self::tell`]:
    /// left out, once, so that the menu under it stays.
    pub(super) fn keeps_menu(&mut self, from: usize, opens: &str) -> bool {
        self.menus[from].name.eq_ignore_ascii_case(ERROR_POPUP)
            && opens.eq_ignore_ascii_case("main")
            && std::mem::take(&mut self.told)
    }

    /// The main menu with its pages is up, over a game or with none; not a
    /// server's script menu.
    pub fn players_menu(&self) -> bool {
        self.active() && matches!(self.active_type, UIMENU_MAIN | UIMENU_INGAME)
    }

    /// The server's client cvars (`v` and the 140/204 mirror) the script
    /// menus read, keyed by name in any case.
    pub fn set_server_cvars(&mut self, cvars: HashMap<String, String>) {
        self.server_cvars = cvars
            .into_iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v))
            .collect();
    }

    /// `UI_SetActiveMenu` 10 and 11 (0x4000da8b), a `t`: false while a menu that is no
    /// script popup has the focus; the caller offers it again each frame (0x3002dd10).
    /// `no_mouse` parks the cursor in the bottom-right corner.
    pub fn open_script_popup(
        &mut self,
        name: &str,
        no_mouse: bool,
        shell: &Shell,
        out: &mut Vec<UiEffect>,
    ) -> bool {
        if let Some(f) = self.focused_menu() {
            if self.active_type != UIMENU_SCRIPT_POPUP {
                return false;
            }
            if self.menus[f].name.eq_ignore_ascii_case(name) {
                return true;
            }
        }
        self.active_type = UIMENU_SCRIPT_POPUP;
        self.cursor = if no_mouse {
            [639.0, 479.0]
        } else {
            [320.0, 240.0]
        };
        self.in_game = true;
        self.close_every_menu(shell, out);
        self.popup = self.find(name);
        self.open_menu(name, shell, out);
        true
    }

    /// `UI_SetActiveMenu` case 2 (0x4000d9c3), Esc in a live game: every
    /// menu closes and the one `g_scriptMainMenu` names opens. The cursor
    /// stays where it is.
    pub fn open_script_main(&mut self, name: &str, shell: &Shell, out: &mut Vec<UiEffect>) {
        self.active_type = UIMENU_INGAME;
        self.in_game = true;
        self.close_every_menu(shell, out);
        self.open_menu(name, shell, out);
    }

    /// `UI_SetActiveMenu` 8 (0x4000da11), `mp_QuickMessage`. False when no
    /// `quickmessage` is loaded (after a `ui_load`): the menus still close and
    /// nothing opens.
    pub fn open_quick_message(&mut self, shell: &Shell, out: &mut Vec<UiEffect>) -> bool {
        let name = crate::play::join::QUICK_MESSAGE_MENU;
        self.open_in_corner(UIMENU_WM_QUICKMESSAGE, name, shell, out)
    }

    /// `UI_SetActiveMenu` 12 (uo ui 0x40010142), UO's `mp_quickmap`: the menu `map` names, the
    /// main menu when there is none.
    pub fn open_quick_map(&mut self, map: Option<&str>, shell: &Shell, out: &mut Vec<UiEffect>) {
        if !map.is_some_and(|m| self.open_in_corner(UIMENU_QUICKMAP, m, shell, out)) {
            self.open_ingame(shell, out);
        }
    }

    fn open_in_corner(
        &mut self,
        menu_type: i32,
        name: &str,
        shell: &Shell,
        out: &mut Vec<UiEffect>,
    ) -> bool {
        self.active_type = menu_type;
        self.cursor = [639.0, 479.0];
        self.in_game = true;
        self.close_every_menu(shell, out);
        if !self.has_menu(name) {
            return false;
        }
        self.open_menu(name, shell, out);
        true
    }

    /// `u`: the cgame's close (0x3002de60, CoDMP.exe 0x4035d5) sends the UI
    /// an Esc when its active menu type is a script popup.
    pub fn close_script_popup(&mut self, shell: &Shell) -> Vec<UiEffect> {
        if self.active_type != UIMENU_SCRIPT_POPUP {
            return Vec::new();
        }
        self.key_as(KeyCode::Escape, Trigger::Event, shell).1
    }

    /// `CG_MapRestart`'s closes (events doc 9.8), the popups' responses dropped
    /// (0x40011110), then three Escapes, skipped under `UIMENU_MAIN` on 1.1 and
    /// under a fullscreen menu on 1.5 and UO.
    pub fn map_restart(
        &mut self,
        closes: crate::play::join::RestartCloses,
        shell: &Shell,
    ) -> Vec<UiEffect> {
        let mut out = Vec::new();
        if closes.popups {
            for _ in 0..2 {
                out.extend(self.close_script_popup(shell));
            }
            out.retain(|e| !matches!(e, UiEffect::ScriptMenuResponse { .. }));
        }
        for _ in 0..closes.escapes {
            let skip = if closes.skip_on_main {
                self.active_type == UIMENU_MAIN
            } else {
                self.fullscreen()
            };
            if !skip {
                for _ in 0..3 {
                    out.extend(self.key_as(KeyCode::Escape, Trigger::Event, shell).1);
                }
            }
        }
        out
    }

    /// CoD2's `K` (`CL_CloseInGameMenu`, Mac 0x17afbe): closes every menu when the one
    /// Esc opened is up, unless a fullscreen one is shown. It comes ahead of the `t` that
    /// answers an `ingame` button, which would be refused otherwise.
    pub fn close_in_game_menu(&mut self, shell: &Shell) -> Vec<UiEffect> {
        let mut out = Vec::new();
        if self.active_type == UIMENU_INGAME && self.focused_menu().is_some() && !self.fullscreen()
        {
            self.close_every_menu(shell, &mut out);
        }
        out
    }

    /// Whether a key goes to the menus while `cl_bypassMouseInput` lets the
    /// rest through (UI `vmMain` 14, 0x4000a170).
    pub fn wants_key(&self, code: KeyCode) -> bool {
        if self.editing() || self.waiting_for_key() {
            return true;
        }
        let Some(m) = self.focused_menu() else {
            return false;
        };
        crate::console::keys::key_name(code)
            .map(crate::console::keys::number)
            .and_then(|n| exec_key(&self.menus[m], n))
            .is_some()
    }

    /// `Menus_CloseAll` (0x40010660): every open menu closes in load order,
    /// its `onClose` running.
    pub(super) fn close_every_menu(&mut self, shell: &Shell, out: &mut Vec<UiEffect>) {
        for m in 0..self.menus.len() {
            if self.on_stack(m) {
                self.close_at(m, shell, out);
            }
        }
    }

    /// Whether the loaded menus hold `name`, as `Menus_ActivateByName`
    /// looks it up (0x400134b0).
    pub fn has_menu(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    pub(super) fn find(&self, name: &str) -> Option<usize> {
        self.menus
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// `Menus_Activate` (0x40013400): the menu goes on top of the stack and
    /// takes the focus, its `onOpen` runs, then `Display_MouseMove` at the
    /// cursor.
    pub(super) fn open_menu(&mut self, name: &str, shell: &Shell, out: &mut Vec<UiEffect>) {
        self.start_budget();
        let Some(m) = self.find(name).filter(|_| !unsupported(name)) else {
            crate::console::log::print(&format!("menu {name}: {}", refusal(name)));
            return;
        };
        if self.opens_left == 0 {
            return;
        }
        self.opens_left -= 1;
        if self.opens_left == 0 || self.opening >= MAX_OPENING {
            log::warn!("menu {name}: too many menus opened at once, no more");
            self.opens_left = 0;
            return;
        }
        self.opening += 1;
        self.open_menu_at(m, shell, out);
        self.opening -= 1;
    }

    /// The state a panic out of a script leaves, its count of opens used up.
    #[cfg(test)]
    pub(crate) fn cut_short(&mut self) {
        (self.running, self.opens_left) = (1, 0);
    }

    /// A new count of opens, unless a menu or a script is running already.
    pub(super) fn start_budget(&mut self) {
        if self.opening == 0 && self.running == 0 {
            self.opens_left = MAX_OPENS;
        }
    }

    fn open_menu_at(&mut self, m: usize, shell: &Shell, out: &mut Vec<UiEffect>) {
        self.down = false;
        self.leave_stack(m);
        self.open.push(m);
        self.focus_menu = Some(m);
        self.hover = None;
        let script = self.menus[m].on_open.clone();
        self.run(m, &script, Trigger::Event, shell, out);
        self.track_cursor(shell, out);
    }

    /// `Menus_Close` (0x40010600): `onClose` runs while the menu is still open
    /// (0x400105c0); then the new top takes the focus if the menu had it.
    pub(super) fn close_menu(&mut self, name: &str, shell: &Shell, out: &mut Vec<UiEffect>) {
        if let Some(m) = self.find(name) {
            self.close_at(m, shell, out);
        }
    }

    fn close_at(&mut self, m: usize, shell: &Shell, out: &mut Vec<UiEffect>) {
        // A `close` of itself inside its own `onClose` would recurse forever
        // in retail; vcod lets the inner one do nothing.
        if !self.on_stack(m) || self.closing.contains(&m) {
            return;
        }
        // `onClose` runs only for a visible menu (0x400105c0).
        if self.open.contains(&m) {
            self.closing.push(m);
            let script = self.menus[m].on_close.clone();
            self.run(m, &script, Trigger::Event, shell, out);
            self.closing.retain(|&c| c != m);
        }
        self.leave_stack(m);
        if self.focus_menu == Some(m) {
            self.focus_menu = self.stack_top();
        }
        self.hover = None;
        self.options.forget(m);
    }

    fn on_stack(&self, m: usize) -> bool {
        self.open.contains(&m) || self.hidden.iter().any(|&(h, _)| h == m)
    }

    /// `m` off the stack (0x400104a0), shown or hidden.
    pub(super) fn leave_stack(&mut self, m: usize) {
        self.hidden.retain(|&(h, _)| h != m);
        if let Some(i) = self.open.iter().position(|&o| o == m) {
            self.open.remove(i);
            for (_, below) in &mut self.hidden {
                if *below > i {
                    *below -= 1;
                }
            }
        }
    }

    /// The stack's top menu, which `Menus_Close` hands the focus to: a
    /// hidden one when nothing shown was opened over it.
    fn stack_top(&self) -> Option<usize> {
        match self.hidden.last() {
            Some(&(h, below)) if below == self.open.len() => Some(h),
            _ => self.open.last().copied(),
        }
    }

    /// The open menu that takes the keys (`Menu_GetFocused`, 0x40016970).
    pub(super) fn focused_menu(&self) -> Option<usize> {
        self.focus_menu.filter(|m| self.open.contains(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Instant;

    use vcod_common::localize::Localized;
    use vcod_common::pk3::Pk3Fs;

    use super::super::input::contains;
    use super::super::tests::{
        click_item, response, top_name, ui, ui_fixture, ui_with_menu, ui_with_team_menu,
    };

    #[test]
    fn set_active_main_reopens_main_and_a_waiting_error() {
        let Some(mut ui) = ui() else { return };
        let shell = Shell::new();
        let names = |ui: &Ui| -> Vec<String> {
            ui.open.iter().map(|&m| ui.menus[m].name.clone()).collect()
        };
        ui.set_active_main(&shell, &mut Vec::new());
        assert_eq!(names(&ui), ["main"]);
        ui.close_all();
        ui.error = "Server timed out".into();
        ui.set_active_main(&shell, &mut Vec::new());
        assert_eq!(names(&ui), ["main", "error_popmenu"]);
        ui.close_all();
        ui.error = ";".into();
        ui.set_active_main(&shell, &mut Vec::new());
        assert_eq!(names(&ui), ["main"]);
    }

    #[test]
    fn a_menu_that_opens_itself_over_and_over_ends() {
        let opens = "open a; play x; open a; open b; open b; close b; open a";
        let mut ui = ui_with_menu(&format!(
            r#"{{ menuDef {{ name "a" rect 0 0 640 480 onOpen {{ {opens} }} onClose {{ {opens} }}
            itemDef {{ name i rect 0 0 640 480 type 0 visible 1
                mouseEnter {{ {opens} }} mouseExit {{ {opens} }} }} }}
            menuDef {{ name "b" rect 0 0 640 480 onOpen {{ {opens} }} onClose {{ {opens} }} }} }}"#
        ));
        let shell = Shell::new();
        let mut out = Vec::new();
        ui.open_menu("a", &shell, &mut out);
        let plays = out.len();
        assert!((1..=2 * MAX_OPENS as usize).contains(&plays), "{plays}");
        // the next event has a count of its own
        out.clear();
        ui.close_every_menu(&shell, &mut out);
        ui.open_menu("a", &shell, &mut out);
        assert!(out.len() >= plays, "{}", out.len());
        assert!(ui.open.contains(&ui.find("a").unwrap()));
    }

    #[test]
    fn the_in_game_main_menu_swaps_its_buttons_and_closes_on_esc() {
        let Some(mut ui) = ui() else { return };
        let shell = Shell::new();
        ui.open_ingame(&Shell::new(), &mut Vec::new());
        assert_eq!(ui.cvar("cl_ingame", &shell).as_deref(), Some("1"));
        let main = ui.find("main").unwrap();
        let shown: Vec<&str> = (0..ui.menus[main].items.len())
            .filter(|&i| ui.shown(main, i, &shell))
            .map(|i| ui.menus[main].items[i].text.as_str())
            .collect();
        assert!(shown.contains(&"@MENU_BACKTOGAME"));
        assert!(shown.contains(&"@MENU_DISCONNECT"));
        assert!(!shown.contains(&"@MENU_JOIN_GAME"));
        assert!(!shown.contains(&"@MENU_START_NEW_SERVER"));

        // Quit's No reopens main, still over the game.
        click_item(&mut ui, "main", "@MENU_QUIT", &shell);
        click_item(&mut ui, "quit_popmenu", "@MENU_NO", &shell);
        assert_eq!(ui.menus[*ui.open.last().unwrap()].name, "main");
        assert_eq!(ui.cvar("cl_ingame", &shell).as_deref(), Some("1"));

        let out = click_item(&mut ui, "main", "@MENU_DISCONNECT", &shell);
        assert!(out.contains(&UiEffect::Command("disconnect".into())));

        // `onEsc` runs `ingameclose main`.
        let (used, _) = ui.key(KeyCode::Escape, &shell);
        assert!(used);
        assert!(!ui.active());

        ui.open_ingame(&Shell::new(), &mut Vec::new());
        click_item(&mut ui, "main", "@MENU_BACKTOGAME", &shell);
        assert!(!ui.active());

        // With no game up the same Esc leaves main open.
        ui.open_main(&Shell::new(), &mut Vec::new());
        assert_eq!(ui.cvar("cl_ingame", &shell).as_deref(), Some("0"));
        ui.key(KeyCode::Escape, &shell);
        assert!(ui.active());
    }

    /// A mod or the console can reach credits; the stock button is commented
    /// out.
    #[test]
    fn the_driver_info_and_credits_pages_open() {
        let Some(mut ui) = ui() else { return };
        let shell = Shell::new();
        let mut out = Vec::new();
        ui.open_main(&shell, &mut out);
        for name in ["options_credits", "options_driverinfo"] {
            ui.open_menu(name, &shell, &mut out);
            assert!(ui.open.iter().any(|&m| ui.menus[m].name == name), "{name}");
        }
        assert!(
            !ui.build(640.0, 480.0, &Localized::default(), &shell)
                .is_empty()
        );
    }

    #[test]
    fn an_off_menu_click_focuses_the_menu_under_it_in_place() {
        let mut ui = ui_fixture();
        let shell = Shell::new();
        ui.open_main(&shell, &mut Vec::new());
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        let (main, mods) = (ui.find("main").unwrap(), ui.find("mods_menu").unwrap());
        assert!(!ui.menus[mods].popup);
        let play = |s: &str| vec!["play".to_string(), s.to_string()];
        let join = (ui.menus[main].items.iter())
            .position(|i| i.text == "@MENU_JOIN_GAME")
            .unwrap();
        ui.menus[main].items[join].action = play("join");
        ui.menus[main].on_esc = play("main esc");
        ui.menus[mods].on_esc = play("mods esc");
        let r = ui.menus[main].items[join].rect;
        ui.mouse_move(r[0] + 2.0, r[1] + 2.0, 640.0, 480.0, &shell);
        assert_eq!(ui.focused_menu(), Some(mods));
        let out = ui.click(Instant::now(), &shell);
        assert!(out.contains(&UiEffect::Sound("join".into())), "{out:?}");
        // `main` takes the keys; the stack keeps its order.
        assert_eq!(ui.focused_menu(), Some(main));
        assert_eq!(ui.open, vec![main, mods]);
        let (_, out) = ui.key(KeyCode::Escape, &shell);
        assert_eq!(out, vec![UiEffect::Sound("main esc".into())]);
        // Opening a menu gives it the focus back.
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        let (_, out) = ui.key(KeyCode::Escape, &shell);
        assert_eq!(out, vec![UiEffect::Sound("mods esc".into())]);
        // Closing the focused menu hands the focus to the new top.
        ui.close_menu("mods_menu", &shell, &mut Vec::new());
        assert_eq!(ui.focused_menu(), Some(main));
    }

    #[test]
    fn on_close_runs_before_the_menu_leaves_the_stack() {
        let mut ui = ui_fixture();
        let shell = Shell::new();
        ui.open_main(&shell, &mut Vec::new());
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        let (main, mods) = (ui.find("main").unwrap(), ui.find("mods_menu").unwrap());
        // A spot on an item of mods_menu where no item of main takes the mouse.
        let free = |ui: &Ui, p: [f32; 2]| {
            !(0..ui.menus[main].items.len()).any(|i| {
                !ui.menus[main].items[i].decoration
                    && ui.shown(main, i, &shell)
                    && contains(ui.menus[main].items[i].rect, p)
            })
        };
        let (i, at) = (0..ui.menus[mods].items.len())
            .filter(|&i| !ui.menus[mods].items[i].decoration && ui.shown(mods, i, &shell))
            .map(|i| {
                let r = ui.menus[mods].items[i].rect;
                (i, [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0])
            })
            .find(|&(_, p)| free(&ui, p))
            .unwrap();
        ui.mouse_move(at[0], at[1], 640.0, 480.0, &shell);
        ui.over.clear();
        ui.menus[mods].items[i].mouse_enter = vec!["play".into(), "mods enter".into()];
        // `open main` in the onClose runs `Display_MouseMove` with the
        // closing menu still up; a `close` of itself there does nothing.
        ui.menus[mods].on_close = ["open", "main", ";", "close", "mods_menu", ";", "play", "c"]
            .map(String::from)
            .to_vec();
        let mut out = Vec::new();
        ui.close_menu("mods_menu", &shell, &mut out);
        let sounds: Vec<_> = (out.iter())
            .filter(|e| matches!(e, UiEffect::Sound(s) if s == "c" || s == "mods enter"))
            .cloned()
            .collect();
        assert_eq!(
            sounds,
            vec![
                UiEffect::Sound("mods enter".into()),
                UiEffect::Sound("c".into())
            ]
        );
        assert_eq!(ui.open, vec![main]);
        assert_eq!(ui.focused_menu(), Some(main));
    }

    #[test]
    fn an_out_of_bounds_click_closes_the_focused_menu_first() {
        let mut ui = ui_fixture();
        let shell = Shell::new();
        ui.open_main(&shell, &mut Vec::new());
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        let (main, mods) = (ui.find("main").unwrap(), ui.find("mods_menu").unwrap());
        ui.menus[mods].out_of_bounds_click = true;
        ui.menus[mods].on_close = vec!["play".into(), "mods close".into()];
        let join = (ui.menus[main].items.iter())
            .position(|i| i.text == "@MENU_JOIN_GAME")
            .unwrap();
        ui.menus[main].items[join].action = vec!["play".into(), "join".into()];
        let r = ui.menus[main].items[join].rect;
        // A click inside the menu leaves it open.
        let mr = ui.menus[mods].rect;
        ui.mouse_move(mr[0] + 1.0, mr[1] + 1.0, 640.0, 480.0, &shell);
        ui.click(Instant::now(), &shell);
        assert_eq!(ui.open, vec![main, mods]);
        ui.mouse_move(r[0] + 2.0, r[1] + 2.0, 640.0, 480.0, &shell);
        let out = ui.click(Instant::now(), &shell);
        let at = |s: &str| out.iter().position(|e| *e == UiEffect::Sound(s.into()));
        assert!(at("mods close").unwrap() < at("join").unwrap(), "{out:?}");
        assert_eq!(ui.open, vec![main]);
        assert_eq!(ui.focused_menu(), Some(main));
    }

    /// A menu opened over it and closed hands the focus to it, so no menu has
    /// the keys.
    #[test]
    fn an_out_of_bounds_closed_menu_stays_on_the_stack_hidden() {
        let mut ui = ui_fixture();
        let shell = Shell::new();
        ui.open_main(&shell, &mut Vec::new());
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        let (main, mods) = (ui.find("main").unwrap(), ui.find("mods_menu").unwrap());
        ui.menus[mods].out_of_bounds_click = true;
        ui.menus[mods].on_close = vec!["play".into(), "mods close".into()];
        let quit = ui.find("quit_popmenu").unwrap();
        let mr = ui.menus[mods].rect;
        ui.mouse_move(
            mr[0] + mr[2] + 5.0,
            mr[1] + mr[3] + 5.0,
            640.0,
            480.0,
            &shell,
        );
        ui.click(Instant::now(), &shell);
        assert_eq!(ui.open, vec![main]);
        assert_eq!(ui.hidden, vec![(mods, 1)]);

        // Opened over the hidden menu and closed, the popup hands the
        // focus to the stack's top: the hidden menu, so nothing has it.
        ui.open_menu("quit_popmenu", &shell, &mut Vec::new());
        ui.close_menu("quit_popmenu", &shell, &mut Vec::new());
        assert_eq!(ui.open, vec![main]);
        assert_eq!(ui.focused_menu(), None);
        // A shown menu under it closing hands it on the same way.
        ui.open_menu("quit_popmenu", &shell, &mut Vec::new());
        assert_eq!(ui.stack_top(), Some(quit));
        ui.focus_menu = Some(main);
        ui.close_menu("main", &shell, &mut Vec::new());
        assert_eq!(ui.focus_menu, Some(quit));

        let mut out = Vec::new();
        ui.close_every_menu(&shell, &mut out);
        assert!(
            !out.contains(&UiEffect::Sound("mods close".into())),
            "{out:?}"
        );
        assert!(ui.hidden.is_empty() && ui.open.is_empty());

        ui.open_main(&shell, &mut Vec::new());
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        ui.mouse_move(
            mr[0] + mr[2] + 5.0,
            mr[1] + mr[3] + 5.0,
            640.0,
            480.0,
            &shell,
        );
        ui.click(Instant::now(), &shell);
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        assert_eq!(ui.open, vec![main, mods]);
        assert!(ui.hidden.is_empty());
        assert_eq!(ui.focused_menu(), Some(mods));
    }

    #[test]
    fn a_key_with_no_focused_menu_takes_the_ui_down() {
        let mut ui = ui_fixture();
        let shell = Shell::new();
        ui.open_main(&shell, &mut Vec::new());
        ui.open_menu("mods_menu", &shell, &mut Vec::new());
        let (main, mods) = (ui.find("main").unwrap(), ui.find("mods_menu").unwrap());
        ui.menus[mods].out_of_bounds_click = true;
        let mr = ui.menus[mods].rect;
        ui.mouse_move(
            mr[0] + mr[2] + 5.0,
            mr[1] + mr[3] + 5.0,
            640.0,
            480.0,
            &shell,
        );
        ui.click(Instant::now(), &shell);
        ui.open_menu("quit_popmenu", &shell, &mut Vec::new());
        ui.close_menu("quit_popmenu", &shell, &mut Vec::new());
        assert_eq!(ui.focused_menu(), None);
        assert!(ui.active());

        let (used, out) = ui.key(KeyCode::Tab, &shell);
        assert!(used && out.is_empty(), "the key goes nowhere: {out:?}");
        assert!(!ui.active(), "the UI is down");
        assert_eq!(ui.open, vec![main], "the menus stay flagged visible");
        assert_eq!(ui.hidden, vec![(mods, 1)]);

        ui.open_menu("quit_popmenu", &shell, &mut Vec::new());
        assert!(ui.active());
        assert_eq!(ui.open, vec![main, ui.find("quit_popmenu").unwrap()]);

        // A release reaches `_UI_KeyEvent` too.
        ui.focus_menu = None;
        ui.key_up(&shell);
        assert!(!ui.active());
    }

    #[test]
    fn an_out_of_bounds_click_off_the_last_menu_leaves_the_ui_down() {
        let mut ui = ui_fixture();
        let shell = Shell::new();
        ui.open_main(&shell, &mut Vec::new());
        let m = ui.find("main").unwrap();
        ui.menus[m].out_of_bounds_click = true;
        ui.menus[m].rect = [100.0, 100.0, 10.0, 10.0];
        ui.mouse_move(300.0, 300.0, 640.0, 480.0, &shell);
        ui.click(Instant::now(), &shell);
        // No menu is visible, so `UI_Pause(0)` drops the UI key catcher;
        // the app takes the mouse back on an inactive UI.
        assert!(!ui.active());
    }

    #[test]
    fn a_menu_opening_itself_ends() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "main" rect 0 0 640 480 onOpen { open main } }
            menuDef { name "a" rect 0 0 640 480 onOpen { open b } }
            menuDef { name "b" rect 0 0 640 480 onOpen { open a } }
            menuDef { name "c" rect 0 0 640 480
              itemDef { rect 0 0 640 480 visible 1 type 1 mouseEnter { open c } } } }"#,
        );
        let shell = Shell::new();
        ui.open_main(&shell, &mut Vec::new());
        ui.open_menu("a", &shell, &mut Vec::new());
        ui.mouse_move(320.0, 240.0, 640.0, 480.0, &shell);
        ui.open_menu("c", &shell, &mut Vec::new());
        assert_eq!(ui.opening, 0);
        assert_eq!(ui.focused_menu(), ui.find("c"));
    }

    #[test]
    fn the_server_cvars_go_with_the_game() {
        let mut ui = ui_with_menu(r#"{ menuDef { name "main" rect 0 0 640 480 } }"#);
        let mut shell = Shell::new();
        shell.execute("set scr_allow_panzerfaust 1");
        let server = || HashMap::from([("scr_allow_panzerfaust".into(), "0".into())]);
        ui.set_server_cvars(server());
        assert_eq!(
            ui.cvar("scr_allow_panzerfaust", &shell).as_deref(),
            Some("0")
        );
        ui.show_error("dropped", &shell, &mut Vec::new());
        assert_eq!(
            ui.cvar("scr_allow_panzerfaust", &shell).as_deref(),
            Some("1")
        );
        ui.set_server_cvars(server());
        ui.open_main(&shell, &mut Vec::new());
        assert_eq!(
            ui.cvar("scr_allow_panzerfaust", &shell).as_deref(),
            Some("1")
        );
    }

    /// `viewmap`'s layout image.
    #[test]
    fn a_cvar_shader_item_paints_its_window_with_the_cvars_shader() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "main" rect 0 0 640 480
            itemDef { visible 1 rect 64 32 512 416 style 6
              cvar "scr_layoutimage" border 1 bordersize 2 bordercolor 1 0 0 1 decoration } } }"#,
        );
        let shell = Shell::new();
        let loc = Localized::default();
        ui.open_main(&shell, &mut Vec::new());
        let borders = ui.build(640.0, 480.0, &loc, &shell);
        assert_eq!(borders.len(), 4);
        ui.set_server_cvars(HashMap::from([(
            "scr_layoutimage".into(),
            "levelshots/layouts/x".into(),
        )]));
        let quads = ui.build(640.0, 480.0, &loc, &shell);
        assert_eq!(quads.len(), 5);
        assert_eq!(&*quads[0].texture, "levelshots/layouts/x");
        assert_eq!(quads[0].verts[0], [68.0, 36.0]);
    }

    #[test]
    fn a_t_opens_the_script_menu_and_a_click_sends_its_response() {
        let mut ui = ui_with_team_menu();
        let shell = Shell::new();
        let mut out = Vec::new();
        assert!(ui.open_script_popup("team_x", false, &shell, &mut out));
        assert_eq!(out, [response("team_x", "open")]);
        assert_eq!(ui.cursor, [320.0, 240.0]);
        assert_eq!(top_name(&ui), "team_x");
        // The button's rect, offset by its origin.
        ui.mouse_move(120.0, 130.0, 640.0, 480.0, &shell);
        let out = ui.click(Instant::now(), &shell);
        assert_eq!(
            out,
            [
                UiEffect::Sound("mouse_click".into()),
                response("team_x", "allies"),
                response("team_x", "close"),
            ]
        );
        assert!(!ui.active());
        // The no-mouse form parks the cursor in the corner.
        ui.open_script_popup("team_x", true, &shell, &mut Vec::new());
        assert_eq!(ui.cursor, [639.0, 479.0]);
        // `u` is an Esc; a script menu is no fullscreen menu, so every menu
        // closes through its `onClose`, not its `onEsc`.
        assert_eq!(ui.close_script_popup(&shell), [response("team_x", "close")]);
        assert!(!ui.active());
    }

    #[test]
    fn a_map_restart_closes_the_menus_as_each_build_does() {
        use crate::play::join::RestartCloses;
        let shell = Shell::new();
        let restart = |cmd: &str, v1, uo| RestartCloses::for_command(&[cmd.to_string()], v1, uo);
        // the popup's `close` stays home under `ui_scriptMenuAllowResponse` 0
        let mut ui = ui_with_team_menu();
        ui.open_script_popup("team_x", false, &shell, &mut Vec::new());
        assert!(ui.map_restart(restart("n", true, false), &shell).is_empty());
        assert!(!ui.active());
        // a menu Esc opened: 1.5's `n` leaves it, 1.1's Escs close it, and
        // its `close` goes out, the cvar back at 1
        ui.open_script_main("team_x", &shell, &mut Vec::new());
        assert!(
            ui.map_restart(restart("n", false, false), &shell)
                .is_empty()
        );
        assert!(ui.active());
        assert_eq!(
            ui.map_restart(restart("n", true, false), &shell),
            [response("team_x", "close")]
        );
        assert!(!ui.active());
        // 1.1 sends no Esc while the main menu's type is active
        ui.open_script_main("team_x", &shell, &mut Vec::new());
        ui.active_type = UIMENU_MAIN;
        assert!(ui.map_restart(restart("n", true, false), &shell).is_empty());
        assert!(ui.active());
        // UO's `n` sends its one set whatever the type
        assert_eq!(
            ui.map_restart(restart("n", false, true), &shell),
            [response("team_x", "close")]
        );
        assert!(!ui.active());
    }

    /// The press goes on to the item under it, as retail's does: its `close` finds nothing open.
    #[test]
    fn the_quick_map_opens_the_servers_menu_and_any_key_closes_it() {
        let mut ui = ui_with_menu(
            r#"{ menuDef { name "main" rect 0 0 640 480 }
            menuDef { name "viewmap" rect 0 0 640 480
              onOpen { scriptMenuResponse "open"; }
              onAnyKey { scriptMenuResponse "any"; close viewmap; }
              execKey "1" { scriptMenuResponse "1"; }
              itemDef { visible 1 rect 0 0 640 480 type 1 action { close viewmap; } } } }"#,
        );
        let shell = Shell::new();
        type Press<'a> = &'a dyn Fn(&mut Ui) -> Vec<UiEffect>;
        let presses: [(&str, Press); 4] = [
            ("G", &|ui| ui.key(KeyCode::KeyG, &shell).1),
            ("Enter", &|ui| ui.key(KeyCode::Enter, &shell).1),
            ("a click", &|ui| ui.click(Instant::now(), &shell)),
            ("the wheel", &|ui| ui.wheel(true, &shell)),
        ];
        for (case, press) in presses {
            let mut out = Vec::new();
            ui.open_quick_map(Some("viewmap"), &shell, &mut out);
            assert_eq!(out, [response("viewmap", "open")], "{case}");
            assert_eq!(ui.cursor, [639.0, 479.0]);
            let (_, out) = ui.key(KeyCode::Digit1, &shell);
            assert_eq!(out, [response("viewmap", "1")], "an `execKey` goes first");
            assert_eq!(press(&mut ui), [response("viewmap", "any")], "{case}");
            assert!(!ui.active(), "{case}");
        }
        ui.open_quick_map(Some("not_loaded"), &shell, &mut Vec::new());
        assert_eq!(top_name(&ui), "main");
    }

    #[test]
    fn a_t_waits_while_a_menu_esc_opened_has_the_focus() {
        let mut ui = ui_with_team_menu();
        let shell = Shell::new();
        // Esc in a live game opened it as `UIMENU_INGAME`: the `t` is refused.
        ui.open_script_main("team_x", &shell, &mut Vec::new());
        assert!(!ui.open_script_popup("team_x", false, &shell, &mut Vec::new()));
        // An exec key answers it as a click does.
        let (used, out) = ui.key(KeyCode::Digit1, &shell);
        assert!(used);
        assert!(out.contains(&response("team_x", "allies")));
        // With nothing up the `t` opens, and the same `t` again changes
        // nothing.
        assert!(ui.open_script_popup("team_x", false, &shell, &mut Vec::new()));
        let mut out = Vec::new();
        assert!(ui.open_script_popup("team_x", false, &shell, &mut out));
        assert!(out.is_empty());
    }

    #[test]
    fn the_stock_weapon_menu_hides_a_disallowed_weapon() {
        let Some(fs) = vcod_common::testing::stock_fs_11() else {
            return;
        };
        let mut ui = Ui::new(&fs, "0");
        let names = ["team_americangerman".into(), "weapon_american".into()];
        assert!(ui.load_script_menus(&fs, &names, "0").is_empty());
        let shell = Shell::new();
        ui.set_server_cvars(HashMap::from([("scr_allow_m1carbine".into(), "0".into())]));
        ui.open_script_popup("weapon_american", false, &shell, &mut Vec::new());
        let m = ui.find("weapon_american").unwrap();
        let item = |name: &str| ui.menus[m].items.iter().position(|i| i.name == name);
        let carbine = item("button_m1carbine").unwrap();
        assert!(!ui.shown(m, carbine, &shell));
        assert!(ui.shown(m, item("button_m1garand").unwrap(), &shell));
        // Its window and the M1 Carbine's picture (onOpen's `show`) draw.
        let quads = ui.build(640.0, 480.0, &Localized::default(), &shell);
        let drawn = |t: &str| {
            let style3 = crate::hud::default_if_missing(t);
            quads
                .iter()
                .any(|q| *q.texture == *t || *q.texture == *style3)
        };
        assert!(drawn("ui_mp/assets/hud@window_background.tga"));
        assert!(drawn("ui_mp/assets/hud@m1carbine.tga"));
        click_item(&mut ui, "weapon_american", "@MPMENU_MAIN_MENU", &shell);
        assert_eq!(top_name(&ui), "main");
        assert_eq!(ui.cvar("cl_ingame", &shell).as_deref(), Some("1"));
    }

    /// A retail `--save-configstrings` capture, one `<index> <value>` line
    /// per slot, as a gamestate's table.
    fn capture_configstrings(name: &str) -> Vec<String> {
        let path = std::path::Path::new(vcod_common::manifest_dir!())
            .join("../server/tests/fixtures/configstrings")
            .join(name);
        let text = std::fs::read_to_string(&path).unwrap();
        let mut cs = vec![String::new(); 2048];
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let (i, v) = line.split_once(' ').unwrap_or((line, ""));
            cs[i.parse::<usize>().unwrap()] = v.to_string();
        }
        cs
    }

    /// `scr_motd` in 1.1's team menu, `ui_motd` in 1.5's and UO's
    /// `serverinfo_<gametype>`, both off the 140/204 mirror. `g_motd`'s
    /// configstring (14, UO 15) reaches no menu.
    fn shows_the_mirrors_motd(
        fs: &Pk3Fs,
        proto: &vcod_common::net::protocol::Cod1Wire,
        capture: &str,
        menu: &str,
    ) {
        let cs = capture_configstrings(capture);
        assert_eq!(cs[proto.cs.motd], "Welcome to vcod");
        let mut cvars = crate::play::cvars::ClientCvars::default();
        cvars.set_layout(proto.cs);
        let mut ui = Ui::new(fs, "0");
        assert!(ui.load_script_menus(fs, &[menu.into()], "0").is_empty());
        let shell = Shell::new();
        ui.set_server_cvars(cvars.all(&cs, &shell));
        assert!(ui.open_script_popup(menu, false, &shell, &mut Vec::new()));
        let m = ui.find(menu).unwrap();
        let i = (ui.menus[m].items.iter())
            .position(|i| i.name == "text_motd")
            .unwrap();
        let loc = Localized::default();
        let item = &ui.menus[m].items[i];
        assert!(item.autowrap && item.decoration, "{menu}");
        assert_eq!(ui.label(m, item, &loc, &shell), "scr motd text", "{menu}");
        ui.build(640.0, 480.0, &loc, &shell);
        assert!(ui.text_rect(m, i).is_some(), "{menu}: not painted");
    }

    #[test]
    fn the_team_menu_shows_scr_motd_on_1_1() {
        let Some(fs) = vcod_common::testing::stock_fs_11() else {
            return;
        };
        use vcod_common::net::protocol::PROTOCOL_V1;
        for menu in [
            "team_americangerman",
            "team_britishgerman",
            "team_russiangerman",
            "team_germanonly",
        ] {
            shows_the_mirrors_motd(&fs, &PROTOCOL_V1, "mp_carentan-dm-motd.txt", menu);
        }
    }

    #[test]
    fn the_quick_message_menu_opens_the_quick_commands_and_lets_other_keys_by() {
        let Some(fs) = vcod_common::testing::stock_fs() else {
            return;
        };
        let mut ui = Ui::new(&fs, "0");
        assert!(
            ui.load_script_menus(&fs, &["quickcommands".into()], "0")
                .is_empty()
        );
        let shell = Shell::new();
        let mut out = Vec::new();
        assert!(ui.open_quick_message(&shell, &mut out));
        assert!(!ui.hides_hud(), "the quick message menu");
        assert!(out.contains(&UiEffect::Command("set cl_bypassMouseInput \"1\"".into())));
        assert!(ui.wants_key(KeyCode::Digit1));
        assert!(!ui.wants_key(KeyCode::KeyW));
        ui.key(KeyCode::Digit1, &shell);
        assert_eq!(top_name(&ui), "quickcommands");
        assert!(!ui.hides_hud(), "a menu the quick message menu opened");
        let (_, out) = ui.key(KeyCode::Digit1, &shell);
        assert_eq!(out[0], response("quickcommands", "1"));
        assert!(!ui.active());
        assert!(ui.open_script_popup("quickcommands", true, &shell, &mut Vec::new()));
        assert!(ui.hides_hud(), "the same menu from a script");
        ui.key(KeyCode::Escape, &shell);
        assert!(!ui.hides_hud(), "no menu");
    }

    mod uo {
        use super::*;

        #[test]
        fn the_serverinfo_menu_shows_ui_motd_on_1_5_and_uo() {
            use vcod_common::net::protocol::{PROTOCOL_V6, PROTOCOL_V22};
            if let Some(fs) = vcod_common::testing::game_fs_15() {
                for gt in ["dm", "tdm", "sd", "re", "bel", "hq"] {
                    let menu = format!("serverinfo_{gt}");
                    shows_the_mirrors_motd(&fs, &PROTOCOL_V6, "mp_carentan-dm-motd-15.txt", &menu);
                }
            }
            if let Some(fs) = vcod_common::testing::uo_fs() {
                for gt in ["dm", "tdm", "sd", "re", "bel", "hq", "ctf", "dom", "bas"] {
                    let menu = format!("serverinfo_{gt}");
                    shows_the_mirrors_motd(&fs, &PROTOCOL_V22, "mp_cassino-dm-motd-uo.txt", &menu);
                }
            }
        }
    }
}
