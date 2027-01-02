//! The server's script menus on a live CoD4 session, renderer-free (cod4-hud.md 12): the server's
//! `t <n>` opens the menu at `CS_SCRIPT_MENUS + n`, `u` and `L` close it, and a pick goes back as
//! `mr <sv_serverid> <n> <response>` (cod4-netfields.md 8).
//!
//! `controls` is the option pages, `browser` Join Game, `front` the main menu, `cac` Create a
//! Class. A menu known only by its responses ([`fallback`], before the zones load) draws nothing.

pub mod browser;
mod cac;
pub mod controls;
pub mod front;
pub mod server_keys;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use vcod_common::fguard;
use winit::keyboard::KeyCode;

pub use controls::Lists;

use vcod_cod4::hud::Table;
use vcod_cod4::menuexp::{self, Env, Value};
use vcod_cod4::net::parse::Gamestate;
use vcod_cod4::net::stats::Stats;
use vcod_cod4::scriptmenu::{Cmd, Layout, LayoutItem, ScriptMenu, WINDOW_DECORATION};

use crate::console::keys;
use crate::console::shell::{Effect, Shell};
use crate::frontend::edit_field::EditPos;
use crate::frontend::listbox::ListKey;
use crate::hud::cod2elem::{ScreenPlacement, placed};

/// `CS_SCRIPT_MENUS` (cod4-netfields.md 8).
pub const CS_SCRIPT_MENUS: u16 = 1970;
const MAX_SCRIPT_MENUS: u16 = 32;
/// The class `--team allies|axis` picks when no `--class` names one.
pub const DEFAULT_CLASS: &str = "assault_mp,0";
/// How deep scripts may open menus that run scripts.
const MAX_DEPTH: u32 = 8;

/// What the scripts of one input or event may still do, whatever their nesting.
#[derive(Clone, Copy, Debug)]
struct Budget {
    steps: u32,
    cfgs: u32,
}

impl Default for Budget {
    fn default() -> Self {
        Budget {
            steps: 64,
            cfgs: 64,
        }
    }
}

/// Takes one of `left`, `false` once spent; the last one is logged.
fn spend(left: &mut u32, what: &str) -> bool {
    if *left == 1 {
        log::warn!("cod4 menus: {what}: too many at once, no more");
    }
    *left = left.saturating_sub(1);
    *left > 0
}

/// What to answer on its own.
#[derive(Clone, Debug, Default)]
pub struct Join {
    pub team: Option<String>,
    pub class: Option<String>,
}

/// The menu up: the one shown, its slot and what it answers.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenMenu {
    pub name: String,
    pub slot: u16,
    pub responses: Vec<String>,
    /// The drawn menu; `None` for one known by its responses alone.
    pub layout: Option<Arc<Layout>>,
    /// The focused item (`WINDOW_HASFOCUS`).
    pub focus: Option<usize>,
    /// The items the cursor is over (`dynamicFlags` 1).
    pub over: Vec<bool>,
    /// Each list box's first drawn row and selected row (`listBoxDef_s.startPos`,
    /// `itemDef_s.cursorPos`), by item.
    pub lists: HashMap<usize, (usize, usize)>,
    /// Each edited text field's cursor and paint offset, by item.
    pub edits: HashMap<usize, EditPos>,
}

/// What a frame or an event does to the menus' cursor, in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuPointer {
    /// By a captured pointer's raw counts.
    Moved([f32; 2]),
    At([f32; 2]),
    /// The poll of a frame without motion.
    Rests,
}

/// A menu key, as `Menu_HandleKey` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    /// Tab: the next item.
    Next,
    /// A list box's key; without one the arrows step to the item before or after.
    List(ListKey),
    /// The arrows: the focused control's step, else the item before or after (`Menu_HandleKey` 156,
    /// 157).
    Left,
    Right,
    /// Enter: the focused item's `action`.
    Enter,
    Escape,
    /// A character key, for the menu's `execKey`s and the list's 1-9.
    Char(u8),
}

/// Whose script runs: the menu it is of, and what ran it.
#[derive(Clone, Debug, PartialEq)]
struct Script {
    menu: String,
    /// [`Layout::servers`].
    servers: bool,
    /// The player's key or click ran it, not the menu itself.
    picked: bool,
}

impl OpenMenu {
    fn script(&self, picked: bool) -> Script {
        Script {
            menu: self.name.clone(),
            servers: self.layout.as_ref().is_some_and(|l| l.servers),
            picked,
        }
    }
}

impl MenuKey {
    pub fn of(code: KeyCode) -> Option<MenuKey> {
        Some(match code {
            KeyCode::Escape => MenuKey::Escape,
            KeyCode::Tab => MenuKey::Next,
            KeyCode::ArrowLeft => MenuKey::Left,
            KeyCode::ArrowRight => MenuKey::Right,
            KeyCode::Enter | KeyCode::NumpadEnter => MenuKey::Enter,
            c if let Some(k) = ListKey::of(c) => MenuKey::List(k),
            c => match keys::key_name(c).map(keys::number) {
                Some(n @ 33..=126) => MenuKey::Char(n as u8),
                _ => return None,
            },
        })
    }
}

/// The configs the menus' `exec`s run themselves: they copy the video dvars into their `ui_r_*`
/// twins (iw_00.iwd) and back before the restart popup's `vid_restart` (cod4-front-end.md 9).
pub const MENU_CFGS: [&str; 2] = ["options_graphics.cfg", "options_graphics_set.cfg"];

/// What the menus read and write past the UI, refreshed each frame a menu is up: vcod's cvars by
/// lowercased name, its binds (key, command), and the newest snapshot's players
/// (`UI_BuildPlayerList`).
#[derive(Clone, Debug, Default)]
pub struct Host {
    pub cvars: HashMap<String, String>,
    /// The enum cvars' entries (`r_mode`, `r_displayRefresh`), by
    /// lowercased name.
    pub enums: HashMap<String, Vec<String>>,
    /// [`Shell::cod4_recommended`](crate::console::shell::Shell::cod4_recommended).
    pub recommended: Vec<(&'static str, String)>,
    pub binds: Vec<(String, String)>,
    pub players: Vec<(u32, String)>,
    /// The [`Shell::generation`](crate::console::shell::Shell::generation)
    /// the tables were copied at.
    generation: Option<u64>,
}

impl Host {
    /// The console's cvars, enum domains and binds, with `players`.
    pub fn from_shell(shell: &crate::console::shell::Shell, players: Vec<(u32, String)>) -> Self {
        Host {
            cvars: shell
                .cvar_values()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            enums: shell
                .enum_domains()
                .map(|(k, v)| (k.to_string(), v.to_vec()))
                .collect(),
            recommended: shell
                .cod4_recommended()
                .map(|(k, v)| (k, v.to_string()))
                .collect(),
            binds: shell
                .binds()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            players,
            generation: Some(shell.generation()),
        }
    }

    /// The tables only when the shell moved since they were copied; the players always.
    pub fn refresh(&mut self, shell: &crate::console::shell::Shell, players: Vec<(u32, String)>) {
        if self.generation == Some(shell.generation()) {
            self.players = players;
        } else {
            *self = Self::from_shell(shell, players);
        }
    }
}

/// `UILocalVarContext` and the dvars menu scripts and the server set.
#[derive(Clone, Debug, Default)]
pub struct UiVars {
    pub locals: HashMap<String, Value>,
    /// By lowercased name.
    pub dvars: HashMap<String, String>,
}

#[derive(Default)]
pub struct ScriptMenus {
    defs: HashMap<String, ScriptMenu>,
    tables: HashMap<String, Table>,
    auto: Join,
    /// The `sv_serverid` each auto answer last went to: one answer a level.
    team_level: Option<String>,
    class_level: Option<String>,
    open: Option<OpenMenu>,
    /// `g_scriptMainMenu`, the menu Esc opens with none up.
    main_menu: Option<String>,
    /// Every menu the server opened, by name, for the probe and tests.
    pub opened: Vec<String>,
    pub ui: UiVars,
    /// What [`Self::set_server_dvars`] has yet to set.
    server_dvars: Vec<(String, String)>,
    /// The profile's stats `stat()` reads: the block the join sent.
    stats: Option<Stats>,
    /// The configstrings' dvar mirror (cod4-hud.md 2), by lowercased name.
    pub mirror: Arc<HashMap<String, String>>,
    /// The startup configs' `set`s (`h::startup_dvars`), by lowercased name: under the mirror and
    /// the server's `v`, as later writes to 1.7's one dvar table (`scr_game_spectatetype` 1, which
    /// the team menu's Spectator item reads).
    pub startup: HashMap<String, String>,
    /// The configs a menu's `exec` runs line by line ([`MENU_CFGS`]), by name.
    pub cfgs: HashMap<String, String>,
    /// The local player's `team_t` and the level's `mapname`.
    pub team: i32,
    pub mapname: String,
    /// What `gameType()`, `gameTypeName()` and `gameTypeDescription()` read (cod4-hud.md 12.2).
    pub gametype: String,
    pub gametype_name: String,
    pub objective: String,
    /// Console lines the menus' `exec`s ran that are the client's console's to run (`disconnect`).
    console: Vec<String>,
    /// The options (vcod cvar, value) a server's menu set, for [`Self::lend_options`].
    lent: Vec<(&'static str, String)>,
    /// A pick in a server's menu asked for `quit`.
    refused_quit: bool,
    /// The innermost script that runs.
    script: Option<Script>,
    /// Nested [`Self::run`] calls, and what they may still do.
    nested: u32,
    budget: Budget,
    /// The cursor in window pixels, once a menu has had the mouse.
    cursor: Option<[f32; 2]>,
    /// A key stepped the focus: it stays off the cursor until the mouse moves (vcod's own).
    keyed: bool,
    /// vcod's console and the players, as the client last gave them.
    pub host: Host,
    /// Joined to the server Start New Server's Dedicated No started: retail's listen server, so
    /// `sv_running` reads 1.
    pub listen_server: bool,
    /// The bind item waiting for its key (`g_waitingForKey`, `g_bindItem`).
    waiting: Option<usize>,
    /// The muted client numbers (`s_playerMute`).
    muted: HashSet<u32>,
    /// The call vote's maps and game types.
    lists: Lists,
    /// The player list's pick (`uiInfo.playerIndex`).
    player_index: Option<usize>,
    /// Option dvars logged as having no vcod equivalent.
    greyed: HashSet<String>,
    /// What the expressions' cgame calls read, as the client last saw it.
    pub game: menuexp::GameView,
    /// The zones' strings, for `locString()` and `keyBinding()`.
    pub strings: Option<Arc<vcod_common::localize::Localized>>,
    capture: Option<controls::Capture>,
    /// `lastListBoxClickTime`, `mousePos`: when, the item and the row.
    last_list_click: Option<(std::time::Instant, usize, usize)>,
    /// The menu stack (`UiContext::menuStack`) under [`Self::open`], bottom first. A script's
    /// `open` stacks the new one, `close` uncovers the next; a server's `t` starts a fresh stack.
    below: Vec<OpenMenu>,
    /// The front end's ([`Self::front_end`]): no server, its `ui_*` dvars in the UI's table, its
    /// `uiScript`s and menu sounds run.
    is_front: bool,
    /// The front end's scripts' requests, lists and sounds.
    pub front: front::Front,
    /// The server browser behind `pc_join_unranked`, and whether `joinpb_popmenu`'s Yes was taken.
    pub browser: browser::Browser,
    display: browser::Display,
    joinpb_answered: bool,
    /// The open menu's edit field taking typed text (`g_editingField`).
    editing: Option<usize>,
    /// An edit types over the character under its cursor; Insert flips it.
    overstrike: bool,
    /// A menu ran `uploadstats`.
    upload_stats: bool,
    pub server_keys: server_keys::ServerKeys,
}

impl ScriptMenus {
    /// The server's `K <n>`: client `n` left. The server keeps this listener's own table, which
    /// only `unmuteplayer` clears.
    pub fn unmute(&mut self, n: u32) {
        if self.muted.remove(&n) {
            self.console.push(format!("unmuteplayer {n}"));
        }
    }

    /// `CL_IsPlayerMuted`.
    pub fn is_muted(&self, n: u32) -> bool {
        self.muted.contains(&n)
    }

    pub fn new(auto: Join) -> Self {
        ScriptMenus {
            defs: fallback(),
            auto,
            stats: Some(Stats::fresh()),
            ..ScriptMenus::default()
        }
    }

    /// No server, a menu stack, and the main menu's `uiScript`s; the profile's stats are a fresh
    /// one's.
    pub fn front_end() -> Self {
        ScriptMenus {
            is_front: true,
            stats: Some(Stats::fresh()),
            ..ScriptMenus::default()
        }
    }

    /// `Menus_OpenByName`; returns the console lines and responses its scripts ran.
    pub fn open_by_name(&mut self, name: &str, gs: &Gamestate) -> Vec<String> {
        let mut out = Vec::new();
        self.open_menu(name, None, gs, &mut out, 0);
        out
    }

    /// `Menus_CloseAll`: each open menu's `onClose` runs, bottom up (retail walks them in load
    /// order), and the menus those scripts opened close too. Returns their console lines and
    /// responses.
    pub fn close_all(&mut self, gs: &Gamestate) -> Vec<String> {
        let mut out = Vec::new();
        let open: Vec<OpenMenu> = self.below.drain(..).chain(self.open.take()).collect();
        self.close();
        for m in open {
            let from = m.script(false);
            if let Some(l) = m.layout {
                self.run(from, &l.on_close, gs, &mut out, 1);
            }
        }
        self.below.clear();
        self.close();
        out
    }

    /// The menus open, bottom first, from the topmost `fullScreen` one up
    /// (`Menu_PaintAll`).
    pub fn drawn(&self) -> Vec<&OpenMenu> {
        let all: Vec<&OpenMenu> = self.below.iter().chain(self.open.as_ref()).collect();
        let from = all
            .iter()
            .rposition(|o| o.layout.as_ref().is_some_and(|l| l.fullscreen))
            .unwrap_or(0);
        all[from..].to_vec()
    }

    /// The drawn menus' `blurWorld`s added in quadrature, in 480-high virtual units (`Menu_Paint`,
    /// iw3mp.exe 0x554790).
    pub fn blur_world(&self) -> f32 {
        self.drawn()
            .into_iter()
            .filter_map(|o| o.layout.as_ref())
            .filter(|l| l.shows(&Ctx(self)))
            .map(|l| l.blur_world.powi(2))
            .sum::<f32>()
            .sqrt()
    }

    /// The aliases the menus' `play` played since the last call.
    pub fn take_sounds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.front.sounds)
    }

    /// The `soundName` of the topmost drawn menu that has one: the main menu's `music_mainmenu_mp`
    /// (cod4-front-end.md 1 and 8; when retail plays it is not measured).
    pub fn music(&self) -> Option<&str> {
        self.drawn()
            .into_iter()
            .rev()
            .find_map(|o| o.layout.as_ref()?.sound.as_deref())
    }

    /// `Menu_IsMenuOpenAndVisible`: `name` anywhere on the stack.
    pub fn is_open(&self, name: &str) -> bool {
        self.below
            .iter()
            .chain(self.open.as_ref())
            .any(|o| o.name.eq_ignore_ascii_case(name))
    }

    /// By lowercased name; the fallback's stay under any the zones lack.
    pub fn set_defs(&mut self, defs: HashMap<String, ScriptMenu>, tables: HashMap<String, Table>) {
        self.defs.extend(defs);
        self.tables = tables;
    }

    /// The menus of the zones `hud` loaded, `edit`ed first, with what they read; false without any.
    pub(crate) fn install(
        &mut self,
        hud: &crate::cod4_hud::Cod4Hud,
        edit: impl FnOnce(&mut HashMap<String, ScriptMenu>),
    ) -> bool {
        let Some((defs, tables)) = hud.script_menus() else {
            return false;
        };
        let mut defs = defs.clone();
        edit(&mut defs);
        self.set_defs(defs, tables.clone());
        self.strings = hud.strings();
        if let Some(d) = hud.startup_dvars() {
            self.startup = d.clone();
        }
        if let Some(c) = hud.menu_cfgs() {
            self.cfgs = c.clone();
        }
        if let Some(l) = hud.ui_lists() {
            self.set_lists(l.clone());
        }
        true
    }

    pub fn open(&self) -> Option<&OpenMenu> {
        self.open.as_ref()
    }

    /// A server command; returns the client commands it answers with.
    pub fn command(&mut self, text: &[u8], gs: &Gamestate) -> Vec<String> {
        let line = vcod_common::text::latin1(text);
        let mut words = line.split_whitespace();
        match words.next() {
            Some("t") => {
                let Some(n) = words.next().and_then(|w| w.parse::<u16>().ok()) else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                self.show(n, gs, &mut out);
                out.extend(self.auto_answer(gs));
                out
            }
            Some("u" | "L") => {
                self.below.clear();
                self.close();
                Vec::new()
            }
            // `CG_MapRestart` of a restart that keeps nothing (0x44b501).
            Some("B") => self.close_all(gs),
            Some("v") => {
                self.dvar_command(text);
                Vec::new()
            }
            // `CG_ServerCommand`'s `N <index> <value>`, the server's `setStat` (cod4-gsc.md).
            Some("N") => {
                let mut n = || words.next().and_then(|w| w.parse::<i64>().ok());
                if let (Some(i), Some(v), Some(stats)) = (n(), n(), self.stats.as_mut())
                    && let Ok(i) = u16::try_from(i)
                {
                    stats.set(i, v as u32);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// A server command that is a `v`: all a demo's commands do here.
    pub fn dvar_command(&mut self, text: &[u8]) {
        let Some(vcod_cod4::hud::Command::Dvars(d)) = vcod_cod4::hud::Command::parse(text) else {
            return;
        };
        for (k, v) in d {
            let key = k.to_ascii_lowercase();
            match key.as_str() {
                "g_scriptmainmenu" => self.main_menu = Some(v.clone()),
                // The cgame keeps these too (0x44bd90): no dvar is set.
                "cg_objectivetext" | "hud_drawhud" => {}
                _ => self.server_dvars.push((k, v.clone())),
            }
            self.ui.dvars.insert(key, v);
        }
    }

    /// The server's `v`s since the last call, onto the console's cvars. 1.7 sets each past the
    /// read-only and cheat tests (source 0, `iw3mp.exe` 0x44be30), not past the domain.
    pub fn set_server_dvars(&mut self, shell: &mut Shell) -> Vec<Effect> {
        std::mem::take(&mut self.server_dvars)
            .iter()
            .flat_map(|(name, value)| shell.server_set(name, value))
            .collect()
    }

    /// What a server's menu set since the last call, onto the console until the connection ends.
    pub fn lend_options(&mut self, shell: &mut Shell) -> Vec<Effect> {
        std::mem::take(&mut self.lent)
            .iter()
            .flat_map(|(name, value)| shell.lend(name, value))
            .collect()
    }

    /// Whether the player picked a `quit` in a server's menu since the last call.
    pub fn take_refused_quit(&mut self) -> bool {
        std::mem::take(&mut self.refused_quit)
    }

    /// Whether what happens now is a server's menu's doing: of the script that runs, else of the
    /// open menu's control. In the front end no server is there.
    fn by_server(&self) -> bool {
        let servers = match (&self.script, &self.open) {
            (Some(s), _) => s.servers,
            (None, open) => open.as_ref().is_some_and(|o| o.script(true).servers),
        };
        servers && !self.is_front
    }

    /// The profile's stats as the server's `N` commands left them.
    pub fn stats(&self) -> Option<&Stats> {
        self.stats.as_ref()
    }

    /// The profile's own stats in place of a fresh profile's.
    pub fn set_stats(&mut self, stats: Stats) {
        self.stats = Some(stats);
    }

    /// Whether a menu ran `uploadstats` since the last call.
    pub fn take_upload_stats(&mut self) -> bool {
        std::mem::take(&mut self.upload_stats)
    }

    /// Esc with no menu up: `g_scriptMainMenu` opens, when the server
    /// named one that is precached.
    pub fn open_main(&mut self, gs: &Gamestate) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(n) = self.main_menu.as_deref().and_then(|m| menu_slot(gs, m)) {
            self.show(n, gs, &mut out);
        }
        out
    }

    /// `mp_QuickMessage` (iw3mp.exe 0x54b110). Nothing opens while a full screen menu is up
    /// (0x5543b0 reads each open menu's `fullScreen`, +160). The 0x934e74 gate (a flag
    /// `CL_WritePacket` reads too) is not modelled.
    pub fn open_quick_message(&mut self, gs: &Gamestate) -> Vec<String> {
        let fullscreen = self
            .open
            .iter()
            .chain(&self.below)
            .any(|o| o.layout.as_ref().is_some_and(|l| l.fullscreen));
        if fullscreen {
            return Vec::new();
        }
        let mut out = self.close_all(gs);
        out.extend(self.open_by_name("quickmessage", gs));
        out
    }

    /// Whether the open menu's `onOpen` sets `cl_bypassMouseInput` 1: the mouse stays on the view.
    /// Read off the open menu, not the dvar, so a close that skips `onClose` (the server's `t`,
    /// `u`) leaves nothing behind.
    pub fn bypass_mouse(&self) -> bool {
        self.open
            .as_ref()
            .and_then(|o| o.layout.as_ref())
            .is_some_and(|l| {
                Cmd::parse(&l.on_open).iter().any(|c| {
                    matches!(c, Cmd::SetDvar(d, v)
                        if d.eq_ignore_ascii_case("cl_bypassMouseInput") && menuexp::atoi(v) == 1)
                })
            })
    }

    /// The menu at slot `n` opens.
    fn show(&mut self, n: u16, gs: &Gamestate, out: &mut Vec<String>) {
        let name = menu_name(gs, n);
        self.opened.push(name.clone());
        self.below.clear();
        self.open = None;
        self.open_menu(&name, Some(n), gs, out, 0);
    }

    /// `Menus_OpenByName` at `slot`, else its own configstring slot. A menu without a layout opens
    /// its `redirect`.
    fn open_menu(
        &mut self,
        name: &str,
        slot: Option<u16>,
        gs: &Gamestate,
        out: &mut Vec<String>,
        depth: u32,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        self.waiting = None;
        self.editing = None;
        self.keyed = false;
        (self.capture, self.last_list_click) = (None, None);
        let key = name.to_ascii_lowercase();
        let Some(def) = self.defs.get(&key).cloned() else {
            log::debug!("cod4 menu {name}: not in the zones");
            return;
        };
        let slot = menu_slot(gs, name).or(slot).unwrap_or(0);
        let layout = def.layout.clone();
        self.push_open(&def.name, gs, out, depth);
        let open = self.open.insert(OpenMenu {
            name: def.name.clone(),
            slot,
            responses: def.responses.clone(),
            over: vec![false; layout.as_ref().map_or(0, |l| l.items.len())],
            layout: layout.clone(),
            focus: None,
            lists: HashMap::new(),
            edits: HashMap::new(),
        });
        let from = open.script(false);
        self.opened_controls();
        match layout {
            Some(l) => self.run(from, &l.on_open, gs, out, depth),
            None => {
                if let Some(menu) = &def.redirect {
                    self.open = None;
                    self.open_menu(menu, None, gs, out, depth + 1);
                }
            }
        }
    }

    /// `Menus_Open` on a stack: the open menu loses the focus and goes under the one opening, which
    /// leaves the stack first if it was on it (`Menus_AddToStack`).
    fn push_open(&mut self, name: &str, gs: &Gamestate, out: &mut Vec<String>, depth: u32) {
        self.clear_focus(gs, out, depth);
        self.below.retain(|o| !o.name.eq_ignore_ascii_case(name));
        if let Some(cur) = self.open.take()
            && !cur.name.eq_ignore_ascii_case(name)
        {
            self.below.push(cur);
        }
    }

    /// `Menus_CloseByName` on a stack: `name` leaves it wherever it is; closing the top gives the
    /// next one down the focus.
    fn close_named(&mut self, name: &str, gs: &Gamestate, out: &mut Vec<String>, depth: u32) {
        if depth > MAX_DEPTH {
            return;
        }
        let closed = if self
            .open
            .as_ref()
            .is_some_and(|o| o.name.eq_ignore_ascii_case(name))
        {
            let top = self.open.take();
            self.close();
            top
        } else {
            let at = self
                .below
                .iter()
                .position(|o| o.name.eq_ignore_ascii_case(name));
            at.map(|i| self.below.remove(i))
        };
        let Some(closed) = closed else {
            return;
        };
        if !self.step(name) {
            return;
        }
        if let Some(l) = &closed.layout {
            self.run(closed.script(false), &l.on_close, gs, out, depth);
        }
    }

    /// `--team` and `--class` on the first menu a level offers them: a server that reopens one
    /// after a refusal gets no second answer.
    fn auto_answer(&mut self, gs: &Gamestate) -> Option<String> {
        let sid = gs.systeminfo("sv_serverid")?;
        let open = self.open.as_ref()?;
        let offers = |r: Option<&String>| r.filter(|r| open.responses.contains(r)).cloned();
        if self.team_level.as_ref() != Some(&sid)
            && let Some(team) = offers(self.auto.team.as_ref())
        {
            self.team_level = Some(sid);
            return self.answer(&team, gs);
        }
        if self.class_level.as_ref() != Some(&sid)
            && let Some(class) = offers(self.auto.class.as_ref())
        {
            self.class_level = Some(sid);
            return self.answer(&class, gs);
        }
        None
    }

    /// Response `i` of the open menu (`scriptMenuResponse`, then
    /// `close self`).
    #[cfg(any(test, feature = "testing"))]
    pub fn choose(&mut self, i: usize, gs: &Gamestate) -> Option<String> {
        let r = self.open.as_ref()?.responses.get(i)?.clone();
        self.answer(&r, gs)
    }

    /// A drawn menu runs its `onEsc`; one without a layout answers the stock menus' and closes.
    pub fn escape(&mut self, gs: &Gamestate) -> Vec<String> {
        let Some(open) = self.open.as_ref() else {
            return Vec::new();
        };
        if let Some(l) = &open.layout {
            let (from, script) = (open.script(true), l.on_esc.clone());
            let mut out = Vec::new();
            self.run(from, &script, gs, &mut out, 0);
            return out;
        }
        self.answer("back", gs).into_iter().collect()
    }

    /// `Menu_HandleKey`; false when the menu does nothing with the key.
    pub fn key(&mut self, key: MenuKey, gs: &Gamestate, out: &mut Vec<String>) -> bool {
        let Some(open) = self.open.as_ref() else {
            return false;
        };
        if open.layout.is_none() {
            let esc = key == MenuKey::Escape;
            if esc {
                out.extend(self.escape(gs));
            }
            return esc;
        }
        let from = open.script(true);
        // Any key event ends a capture (0x550755).
        self.release();
        let Some(layout) = self.open.as_ref().and_then(|o| o.layout.as_ref()) else {
            return false;
        };
        if let MenuKey::Char(c) = key
            && let Some((_, script)) = layout.on_key.iter().find(|(k, _)| *k == i32::from(c))
        {
            let script = script.clone();
            self.run(from, &script, gs, out, 0);
            return true;
        }
        let focus = self.open.as_ref().and_then(|o| o.focus);
        match key {
            MenuKey::Escape => out.extend(self.escape(gs)),
            MenuKey::Next => self.step_focus(true, gs, out),
            MenuKey::List(k) if self.list_key(k) => {}
            MenuKey::List(ListKey::Down) => self.step_focus(true, gs, out),
            MenuKey::List(ListKey::Up) => self.step_focus(false, gs, out),
            MenuKey::List(_) => return false,
            // `Item_HandleKey` first, then the item's `action` either way.
            MenuKey::Enter => {
                if let Some(i) = focus {
                    let a = self.action_of(i);
                    self.item_key(i, controls::ItemKey::Enter);
                    self.action(a, gs, out);
                }
            }
            MenuKey::Left | MenuKey::Right => {
                let step = if key == MenuKey::Left {
                    controls::ItemKey::Left
                } else {
                    controls::ItemKey::Right
                };
                let a = focus.and_then(|i| self.action_of(i));
                match focus {
                    Some(i) if self.item_key(i, step) => self.action(a, gs, out),
                    _ => self.step_focus(key == MenuKey::Right, gs, out),
                }
            }
            MenuKey::Char(_) => return false,
        }
        true
    }

    /// `Menu_SetNextCursorItem` / `Prev`, wrapping once.
    fn step_focus(&mut self, next: bool, gs: &Gamestate, out: &mut Vec<String>) {
        let Some(open) = &self.open else {
            return;
        };
        let Some(layout) = &open.layout else {
            return;
        };
        let n = layout.items.len() as i32;
        let mut i = open.focus.map_or(if next { -1 } else { n }, |f| f as i32);
        for _ in 0..n {
            i = (i + if next { 1 } else { -1 }).rem_euclid(n);
            if self.can_focus(&layout.items[i as usize]) {
                self.keyed = true;
                self.set_focus(i as usize, gs, out, 0);
                return;
            }
        }
    }

    pub fn item_visible(&self, it: &LayoutItem) -> bool {
        it.visible(&Ctx(self))
    }

    /// `Item_SetFocus`'s test: a visible, non-decoration item that is not plain text.
    fn can_focus(&self, it: &LayoutItem) -> bool {
        it.kind != 0
            && it.static_flags & WINDOW_DECORATION == 0
            && self.item_visible(it)
            && !self.greyed(it)
    }

    /// `Item_SetFocus`: the old focus's `leaveFocus`, then item `i`'s `onFocus`.
    fn set_focus(&mut self, i: usize, gs: &Gamestate, out: &mut Vec<String>, depth: u32) {
        if depth > MAX_DEPTH {
            return;
        }
        let Some(open) = &self.open else {
            return;
        };
        if open.focus == Some(i) {
            return;
        }
        self.clear_focus(gs, out, depth);
        let Some(open) = &mut self.open else {
            return;
        };
        open.focus = Some(i);
        let from = open.script(false);
        let script = open
            .layout
            .as_ref()
            .and_then(|l| l.items.get(i))
            .map(|it| it.on_focus.clone())
            .unwrap_or_default();
        self.run(from, &script, gs, out, depth);
    }

    /// `Menu_ClearFocus`: the focused item's `leaveFocus`.
    fn clear_focus(&mut self, gs: &Gamestate, out: &mut Vec<String>, depth: u32) {
        if depth > MAX_DEPTH {
            return;
        }
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(old) = open.focus.take() else {
            return;
        };
        let from = open.script(false);
        let script = open
            .layout
            .as_ref()
            .and_then(|l| l.items.get(old))
            .map(|it| it.leave_focus.clone())
            .unwrap_or_default();
        self.run(from, &script, gs, out, depth);
    }

    /// Taken before the key reaches the item: retail's `Menu_HandleKey` holds the item pointer
    /// across `Item_HandleKey`, so `Item_Action` runs this item's script even when the key's own
    /// script (a list's `doubleClick`) replaced the menu.
    fn action_of(&self, i: usize) -> Option<Action> {
        let open = self.open.as_ref()?;
        let it = open.layout.as_ref()?.items.get(i)?;
        Some(Action {
            from: open.script(true),
            script: it.action.clone(),
        })
    }

    /// `Item_Action`: a held item's `action`.
    fn action(&mut self, a: Option<Action>, gs: &Gamestate, out: &mut Vec<String>) {
        if let Some(a) = a {
            self.run(a.from, &a.script, gs, out, 0);
        }
    }

    /// The cursor in window pixels: where it last was, else the middle.
    pub fn cursor(&self, size: (f32, f32)) -> [f32; 2] {
        self.cursor.unwrap_or([0.5 * size.0, 0.5 * size.1])
    }

    /// 1.7 polls the mouse each frame (`IN_MouseMove`, iw3mp.exe 0x575fb0), so an item that came
    /// under the cursor takes the focus, and a menu's `setfocus` off the cursor lasts one frame.
    pub fn mouse_move(&mut self, p: MenuPointer, size: (f32, f32), gs: &Gamestate) -> Vec<String> {
        if p == MenuPointer::Rests && self.keyed {
            return Vec::new();
        }
        self.keyed = false;
        let c = self.cursor(size);
        let c = match p {
            MenuPointer::Moved(d) => [c[0] + d[0], c[1] + d[1]],
            MenuPointer::At(at) => at,
            MenuPointer::Rests => c,
        };
        self.cursor = Some([
            fguard::clamp(c[0], 0.0, size.0),
            fguard::clamp(c[1], 0.0, size.1),
        ]);
        let mut out = Vec::new();
        match self.capture {
            Some(controls::Capture::Drag(i)) => {
                self.drag(i, size);
                return out;
            }
            Some(controls::Capture::Arrow(..)) => return out,
            None => {}
        }
        self.hover(size, gs, &mut out);
        out
    }

    /// MOUSE1 up: a drag or a held arrow ends (`Item_HandleKey` clears `itemCapture`).
    pub fn release(&mut self) {
        self.capture = None;
    }

    /// `Menu_HandleMouseMove` (0x554400): the topmost item under the cursor that takes the focus
    /// gets it; a focus the cursor left with no other taking it clears. None while a bind waits.
    fn hover(&mut self, size: (f32, f32), gs: &Gamestate, out: &mut Vec<String>) {
        if self.waiting.is_some() {
            return;
        }
        let Some(open) = &self.open else {
            return;
        };
        let Some(layout) = open.layout.clone() else {
            return;
        };
        let from = open.script(false);
        let sp = ScreenPlacement::cod4(size.0, size.1);
        let c = self.cursor(size);
        let mut focus_set = false;
        let same = |m: &ScriptMenus| m.open.as_ref().is_some_and(|o| o.name == from.menu);
        for (i, it) in layout.items.iter().enumerate().rev() {
            // A script that closed or replaced the menu ends the walk.
            if !same(self) {
                return;
            }
            if !self.item_visible(it) {
                continue;
            }
            let inside = contains(placed(&sp, self.rect(it, &layout)), c);
            let over = self
                .open
                .as_ref()
                .is_some_and(|o| o.over.get(i).copied().unwrap_or(false));
            if inside {
                if !over {
                    self.set_over(i, true);
                    self.run(from.clone(), &it.mouse_enter, gs, out, 0);
                }
                if !focus_set && self.can_focus(it) {
                    self.set_focus(i, gs, out, 0);
                    focus_set = true;
                }
            } else if over {
                self.set_over(i, false);
                self.run(from.clone(), &it.mouse_exit, gs, out, 0);
            }
        }
        if !focus_set
            && same(self)
            && let Some(f) = self.open.as_ref().and_then(|o| o.focus)
            && let Some(it) = layout.items.get(f)
            && !contains(placed(&sp, self.rect(it, &layout)), c)
        {
            self.clear_focus(gs, out, 0);
        }
    }

    fn set_over(&mut self, i: usize, over: bool) {
        if let Some(o) = self.open.as_mut().and_then(|o| o.over.get_mut(i)) {
            *o = over;
        }
    }

    /// `key` is a mouse button's or a wheel notch's key name; a bind row waiting for its key takes
    /// it first.
    pub fn button(&mut self, key: &str, size: (f32, f32), gs: &Gamestate) -> Vec<String> {
        match key {
            _ if self.waiting_for_key() => self.bind_key(key),
            "MOUSE1" => return self.click(size, gs),
            "MWHEELUP" => self.wheel(true),
            "MWHEELDOWN" => self.wheel(false),
            _ => {}
        }
        Vec::new()
    }

    /// MOUSE1 (`Menu_HandleKey` 200): a bind waiting for its key takes it; else the focused item
    /// under the cursor takes the key, then runs its `action`.
    pub fn click(&mut self, size: (f32, f32), gs: &Gamestate) -> Vec<String> {
        let mut out = Vec::new();
        if self.waiting.is_some() {
            self.bind_key("MOUSE1");
            return out;
        }
        // A click ends an edit, then acts (0x550f9e).
        self.editing = None;
        // A press while an item holds the mouse lets it go first (`Item_HandleKey`).
        if self.capture.take().is_some() {
            self.hover(size, gs, &mut out);
        }
        let Some(open) = &self.open else {
            return out;
        };
        let (Some(layout), Some(f)) = (&open.layout, open.focus) else {
            return out;
        };
        let Some(it) = layout.items.get(f) else {
            return out;
        };
        let sp = ScreenPlacement::cod4(size.0, size.1);
        if contains(placed(&sp, self.rect(it, layout)), self.cursor(size)) {
            let a = self.action_of(f);
            self.click_item(f, size, gs, &mut out);
            self.action(a, gs, &mut out);
        }
        out
    }

    /// Its rect as drawn, and its alignment.
    pub fn rect(&self, it: &LayoutItem, layout: &Layout) -> ([f32; 4], [i32; 2]) {
        (layout.item_rect(it, &Ctx(self)), it.align)
    }

    /// The expression context, for the drawing.
    pub fn env(&self) -> impl Env + '_ {
        Ctx(self)
    }

    /// Whether a running script may open, close or focus once more; always
    /// outside one.
    fn step(&mut self, what: &str) -> bool {
        self.nested == 0 || spend(&mut self.budget.steps, what)
    }

    /// Runs the script `from`, an item's or a menu's own.
    fn run(
        &mut self,
        from: Script,
        script: &str,
        gs: &Gamestate,
        out: &mut Vec<String>,
        depth: u32,
    ) {
        if self.nested == 0 {
            self.budget = Budget::default();
        }
        self.nested += 1;
        let menu = &*from.menu;
        let outer = self.script.replace(from.clone());
        for c in &Cmd::parse(script) {
            let c = match c {
                Cmd::OnDvar { test, then } if test.passes(self.dvar(&test.dvar).as_deref()) => then,
                c => c,
            };
            match c {
                Cmd::Response(r) => {
                    if let (Some(sid), Some(open)) = (gs.systeminfo("sv_serverid"), &self.open) {
                        out.push(format!("mr {sid} {} {r}", open.slot));
                    }
                }
                Cmd::Close(m) => {
                    let m = if m.eq_ignore_ascii_case("self") {
                        menu
                    } else {
                        m
                    };
                    self.close_named(m, gs, out, depth + 1);
                }
                Cmd::Open(m) if self.keeps_menu(menu, m) => {}
                Cmd::Open(m) => self.push_menu(m, gs, out, depth + 1),
                Cmd::SetFocus(name) => {
                    let at = self.open.as_ref().and_then(|o| {
                        o.layout
                            .as_ref()?
                            .items
                            .iter()
                            .position(|it| it.name.eq_ignore_ascii_case(name))
                    });
                    match at {
                        Some(i)
                            if self
                                .open
                                .as_ref()
                                .is_some_and(|o| o.name.eq_ignore_ascii_case(menu)) =>
                        {
                            if !self.step("setFocus") {
                                continue;
                            }
                            self.set_focus(i, gs, out, depth + 1);
                            self.begin_edit(i, false);
                        }
                        _ => log::debug!("cod4 menu {menu}: setFocus {name}: no such item"),
                    }
                }
                Cmd::SetDvar(d, v) => self.set_dvar(d, v),
                Cmd::Show(name) | Cmd::Hide(name) => {
                    let show = matches!(c, Cmd::Show(_));
                    if let Some(l) = self.own_layout(menu) {
                        l.show(name, show);
                    }
                }
                Cmd::SetItemColor { item, part, rgba } => {
                    if let Some(l) = self.own_layout(menu) {
                        l.set_color(item, part, *rgba);
                    }
                }
                Cmd::UiScript(name, _) if name.eq_ignore_ascii_case("setRecommended") => {
                    self.set_recommended(gs, out, depth + 1);
                }
                Cmd::UiScript(name, args) => {
                    if !(self.is_front && self.front_script(name, gs, out, depth))
                        && !self.browser_script(name, args, gs, out)
                    {
                        self.ui_script(name, args);
                    }
                }
                Cmd::SetLocal(n, v) => {
                    self.ui.locals.insert(n.to_ascii_lowercase(), v.clone());
                }
                Cmd::Exec(line) => self.exec(line),
                Cmd::ExecOnDvar {
                    dvar,
                    value,
                    line,
                    kind,
                } => {
                    if kind.passes(&self.dvar(dvar).unwrap_or_default(), value) {
                        self.exec(line);
                    }
                }
                // `Script_playLocalSound`: the front end's and a game's
                // menus alike (cod4-hud.md 23).
                Cmd::Play(alias) => self.front.sounds.push(alias.clone()),
                Cmd::StatSetUsingTable {
                    index,
                    table,
                    column,
                    value,
                    ret,
                } => self.stat_set_using_table(index, table, column, value, ret),
                Cmd::StatClearBitMask { index, mask } => self.stat_clear_bit_mask(index, mask),
                Cmd::StatClearPerkNew(perk) => self.stat_clear_perk_new(perk),
                Cmd::OnDvar { .. } | Cmd::Other(_) => {}
            }
        }
        self.script = outer;
        self.nested -= 1;
    }

    /// Runs the console commands the stock menus use; anything else (the console's
    /// `updategamerprofile`, which 1.7's PC build does not register) is dropped.
    fn exec(&mut self, line: &str) {
        if self.nested == 0 {
            self.budget = Budget::default();
        }
        self.exec_at(line, 0);
    }

    /// [`Self::exec`] inside `depth` nested menu cfgs.
    fn exec_at(&mut self, line: &str, depth: u32) {
        // A script token keeps a newline; the console would run what follows.
        let line = line.split(['\r', '\n']).next().unwrap_or("");
        for part in line.split(';') {
            let w: Vec<&str> = part.split_whitespace().collect();
            match w.as_slice() {
                [cmd, name, rest @ ..]
                    if ["set", "seta", "sets", "setu"]
                        .iter()
                        .any(|s| cmd.eq_ignore_ascii_case(s)) =>
                {
                    self.set_dvar(name, &rest.join(" "));
                }
                [cmd, index, value, ..] if cmd.eq_ignore_ascii_case("statset") => {
                    use vcod_common::text::atoi_msvc;
                    self.stat_set(atoi_msvc(index), atoi_msvc(value));
                }
                [cmd, stat, name] if cmd.eq_ignore_ascii_case("statGetInDvar") => {
                    let v = self.stat(stat.parse().unwrap_or(-1));
                    self.ui
                        .dvars
                        .insert(name.to_ascii_lowercase(), v.to_string());
                }
                // 0x501eb0: the clock `milliseconds()` reads.
                [cmd, name, ..] if cmd.eq_ignore_ascii_case("setdvartotime") => {
                    self.set_dvar(name, &crate::frame_clock::wall_ms().to_string());
                }
                [cmd] if cmd.eq_ignore_ascii_case("quit") && self.by_server() => {
                    log::debug!("cod4 menu: a server's quit, not run");
                    self.refused_quit |= self.script.as_ref().is_some_and(|s| s.picked);
                }
                // `popup_leavegame`'s yes: the client's own console runs
                // it, and the game's menus go with the game.
                [cmd]
                    if ["disconnect", "quit"]
                        .iter()
                        .any(|s| cmd.eq_ignore_ascii_case(s)) =>
                {
                    self.console.push(cmd.to_ascii_lowercase());
                    self.below.clear();
                    self.close();
                }
                // `main_text`'s "did you know".
                [cmd, table, column, name]
                    if cmd.eq_ignore_ascii_case("selectStringTableEntryInDvar") =>
                {
                    let v = self.table_entry(table, column.parse().unwrap_or(0));
                    self.ui.dvars.insert(name.to_ascii_lowercase(), v);
                }
                [cmd, to, from] if cmd.eq_ignore_ascii_case("setfromdvar") => {
                    let v = self.dvar(from).unwrap_or_default();
                    self.set_dvar(to, &v);
                }
                // The default class template's name (0x501d90): the words
                // after the dvar, a `@` key localized when it has a string.
                [cmd, rest @ ..] if cmd.eq_ignore_ascii_case("setfromlocstring") => match rest {
                    [name, text @ ..] if !text.is_empty() => {
                        let text = text.join(" ");
                        let shown = text
                            .strip_prefix('@')
                            .and_then(|k| self.strings.as_ref()?.get(k))
                            .filter(|s| !s.is_empty())
                            .map_or_else(|| text.clone(), str::to_string);
                        self.set_dvar(name, &shown);
                    }
                    _ => log::info!("USAGE: setFromLocalizedString <variable> <string>"),
                },
                // `LiveStorage_UploadStats` (0x579b40): the stats file now.
                [cmd] if cmd.eq_ignore_ascii_case("uploadstats") => self.upload_stats = true,
                [cmd] if cmd.eq_ignore_ascii_case("wait") => {}
                // The Options pages' configs, line by line.
                [cmd, file]
                    if cmd.eq_ignore_ascii_case("exec")
                        && MENU_CFGS.iter().any(|c| c.eq_ignore_ascii_case(file)) =>
                {
                    if depth >= MAX_DEPTH {
                        self.budget.cfgs = self.budget.cfgs.min(1);
                    }
                    if !spend(&mut self.budget.cfgs, file) {
                        continue;
                    }
                    let text = self.cfgs.get(&file.to_ascii_lowercase()).cloned();
                    match text {
                        Some(t) => t.lines().for_each(|l| self.exec_at(l, depth + 1)),
                        None => log::debug!("cod4 menu exec {file}: not in the iwds"),
                    }
                }
                [cmd, name] if !self.is_front && cmd.eq_ignore_ascii_case("vstr") => {
                    let text = self.dvar(name).unwrap_or_default();
                    self.server_keys.run(&text);
                }
                [cmd, ..] if !self.is_front && cmd.eq_ignore_ascii_case("bind") => {
                    self.server_keys.run(part);
                }
                // The video restart popup's Yes and `apply_picmip_popmenu`'s
                // reload: the client's own.
                [cmd]
                    if ["vid_restart", "snd_restart", "r_applyPicmip"]
                        .iter()
                        .any(|s| cmd.eq_ignore_ascii_case(s)) =>
                {
                    self.console.push(cmd.to_ascii_lowercase());
                }
                // The call vote's `cmd callvote map_restart`: to the server.
                [cmd, _, ..] if cmd.eq_ignore_ascii_case("cmd") => {
                    self.console.push(part.trim().to_string())
                }
                [] => {}
                _ => log::debug!("cod4 menu exec {part:?}: not run"),
            }
        }
    }

    /// Of a row picked off the clock; retail's `selectStringTableEntryInDvar` picks one at random.
    fn table_entry(&self, table: &str, column: usize) -> String {
        let Some(t) = self.tables.get(&table.to_ascii_lowercase()) else {
            return String::new();
        };
        let rows = t.cells.len() / t.columns.max(1);
        if rows == 0 {
            return String::new();
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos() as usize);
        let row = nanos % rows;
        t.cells
            .get(row * t.columns + column)
            .cloned()
            .unwrap_or_default()
    }

    /// The console lines the menus ran since the last call.
    pub fn take_console(&mut self) -> Vec<String> {
        std::mem::take(&mut self.console)
    }

    /// `stat(index)`, 0 past the block.
    pub(crate) fn stat(&self, index: i32) -> i32 {
        let i = u16::try_from(index).ok();
        i.and_then(|i| self.stats.as_ref()?.get(i)).unwrap_or(0) as i32
    }

    /// A dvar as the menus read it.
    pub(crate) fn dvar(&self, name: &str) -> Option<String> {
        let key = name.to_ascii_lowercase();
        if let Some(v) = self.host_cvar(&key).and_then(|c| self.host.cvars.get(c)) {
            return Some(v.clone());
        }
        if let Some(v) = self
            .ui
            .dvars
            .get(&key)
            .or_else(|| self.mirror.get(&key))
            .or_else(|| self.startup.get(&key))
        {
            return Some(v.clone());
        }
        match key.as_str() {
            // `UI_RegisterDvars`: `m_pitch < 0`.
            "ui_mousepitch" => {
                let pitch = self.host.cvars.get("m_pitch")?;
                Some(i32::from(menuexp::atof(pitch) < 0.0).to_string())
            }
            // What retail's client answered in the capture (cod4-hud.md 12).
            "onlinegame" => Some("1".into()),
            // Registered 1, read-only (iw3mp.exe 0x5492fb, cod4-front-end.md 9).
            "ui_multiplayer" => Some("1".into()),
            "mapname" => Some(self.mapname.clone()),
            // `R_StoreWindowSettings` sets it off 4:3 (cod4-front-end.md 10).
            "widescreen" => Some(i32::from(crate::hud::cod2elem::cod4_wide_screen()).to_string()),
            // 1.7's Graphics, Texture Settings, Sound and Reset rows grey under it (cod4-hud.md
            // 12.6), as `vid_restart` refuses (iw3mp.exe 0x46a1ad).
            "sv_running" => Some(i32::from(self.listen_server).to_string()),
            // The console's `developer`, which `options_game`'s language
            // row is `visible when` (cod4-hud.md 12.6).
            "developer" => self.host.cvars.get("developer").cloned(),
            _ => (front::REGISTERED
                .iter()
                .find(|(n, _)| *n == key)
                .map(|r| r.1))
            .or_else(|| browser::ui_dvar(&key))
            .map(str::to_string),
        }
    }

    /// Uncovers the menu under it; no bind waits for a key.
    fn close(&mut self) {
        self.open = self.below.pop();
        self.waiting = None;
        self.editing = None;
    }

    /// A script's `open`: the open menu stays under `name`; one already in the stack comes up from
    /// there.
    fn push_menu(&mut self, name: &str, gs: &Gamestate, out: &mut Vec<String>, depth: u32) {
        if !self.defs.contains_key(&name.to_ascii_lowercase()) {
            log::debug!("cod4 menu {name}: not in the zones");
            return;
        }
        if self.step(name) {
            self.open_menu(name, None, gs, out, depth);
        }
    }

    fn answer(&mut self, response: &str, gs: &Gamestate) -> Option<String> {
        self.waiting = None;
        let open = self.open.take()?;
        self.open = self.below.pop();
        let sid = gs.systeminfo("sv_serverid")?;
        Some(format!("mr {sid} {} {response}", open.slot))
    }
}

/// `Rect_ContainsPoint`.
pub(crate) fn contains(r: [f32; 4], p: [f32; 2]) -> bool {
    p[0] > r[0] && p[0] < r[0] + r[2] && p[1] > r[1] && p[1] < r[1] + r[3]
}

/// An item's `action` held across its key (`ScriptMenus::action_of`).
struct Action {
    from: Script,
    script: String,
}

/// What the expressions read.
struct Ctx<'a>(&'a ScriptMenus);

impl Env for Ctx<'_> {
    fn dvar(&self, name: &str) -> Option<String> {
        self.0.dvar(name)
    }
    fn local(&self, name: &str) -> Option<Value> {
        self.0.ui.locals.get(&name.to_ascii_lowercase()).cloned()
    }
    fn stat(&self, index: i32) -> i32 {
        self.0.stat(index)
    }
    fn team(&self) -> i32 {
        self.0.team
    }
    fn table_lookup(&self, table: &str, column: i32, value: &str, ret: i32) -> String {
        self.0
            .tables
            .get(&table.to_ascii_lowercase())
            .map_or_else(String::new, |t| t.lookup(column, value, ret).to_string())
    }
    fn millis(&self) -> i32 {
        crate::frame_clock::wall_ms()
    }
    fn gametype(&self) -> String {
        self.0.gametype.clone()
    }
    fn gametype_name(&self) -> String {
        self.0.gametype_name.clone()
    }
    fn gametype_description(&self) -> String {
        self.0.objective.clone()
    }
    fn game(&self) -> Option<&menuexp::GameView> {
        Some(&self.0.game)
    }
    /// `UI_GetKeyBindingLocalizedStringSingle`: the first key's `KEY_*`
    /// text, else the key's own name; `KEY_UNBOUND`'s with none.
    fn key_binding(&self, cmd: &str) -> String {
        let get = |k: &str| {
            self.0
                .strings
                .as_ref()
                .and_then(|l| l.get(k).map(str::to_string))
        };
        match self.0.bound_keys(cmd).first() {
            Some(k) => get(&format!("KEY_{k}")).unwrap_or_else(|| k.clone()),
            None => get("KEY_UNBOUND").unwrap_or_else(|| "KEY_UNBOUND".into()),
        }
    }
    fn localize(&self, text: &str) -> String {
        match &self.0.strings {
            Some(l) => l.message(text),
            None => text.replace(['\u{14}', '\u{15}'], ""),
        }
    }
    /// `Menu_IsMenuOpenAndVisible`: the in-game menus keep one up, the
    /// front end a stack.
    fn menu_open(&self, name: &str) -> bool {
        self.0.is_open(name)
    }
}

fn menu_name(gs: &Gamestate, n: u16) -> String {
    gs.text(CS_SCRIPT_MENUS + n)
}

pub(crate) fn menu_slot(gs: &Gamestate, name: &str) -> Option<u16> {
    (0..MAX_SCRIPT_MENUS).find(|&i| {
        gs.configstring(CS_SCRIPT_MENUS + i)
            .eq_ignore_ascii_case(name.as_bytes())
    })
}

/// `openscriptmenu <menu> <response>` (`iw3mp.exe` 0x46d3f0): the `mr` as if `menu` had answered,
/// with -1 for a menu the server did not precache.
pub(crate) fn script_response(gs: &Gamestate, menu: &str, response: &str) -> Option<String> {
    let slot = menu_slot(gs, menu).map_or(-1, i32::from);
    let sid = gs.systeminfo("sv_serverid")?;
    Some(format!("mr {sid} {slot} {response}"))
}

/// The stock team and class menus' responses as `common_mp`'s menus give them, for a session whose
/// zones are not loaded (the headless probe).
pub fn fallback() -> HashMap<String, ScriptMenu> {
    let menu = |name: &str, responses: &[&str], redirect: Option<&str>| ScriptMenu {
        name: name.to_string(),
        responses: responses.iter().map(|s| s.to_string()).collect(),
        redirect: redirect.map(str::to_string),
        layout: None,
    };
    let classes = [
        "assault_mp,0",
        "specops_mp,0",
        "heavygunner_mp,0",
        "demolitions_mp,0",
        "sniper_mp,0",
        "custom1,0",
        "custom2,0",
        "custom3,0",
        "custom4,0",
        "custom5,0",
    ];
    [
        menu(
            "team_marinesopfor",
            &["axis", "allies", "autoassign", "spectator"],
            None,
        ),
        menu("changeclass_marines", &[], Some("changeclass")),
        menu("changeclass_opfor", &[], Some("changeclass")),
        menu("changeclass", &classes, None),
    ]
    .into_iter()
    .map(|m| (m.name.clone(), m))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::shell::MAX_CVARS;
    use vcod_cod4::scriptmenu::WINDOW_VISIBLE;

    fn gamestate() -> Gamestate {
        let mut gs = Gamestate::default();
        gs.configstrings.insert(1, b"\\sv_serverid\\16".to_vec());
        gs.configstrings
            .insert(CS_SCRIPT_MENUS + 8, b"team_marinesopfor".to_vec());
        gs.configstrings
            .insert(CS_SCRIPT_MENUS + 10, b"changeclass_marines".to_vec());
        gs.configstrings
            .insert(CS_SCRIPT_MENUS + 15, b"changeclass".to_vec());
        gs
    }

    /// A script's `hide` changes the open menu's own copy.
    #[test]
    fn a_mouse_move_copies_no_menu() {
        let menu = ScriptMenu {
            name: "m".into(),
            layout: Some(Arc::new(Layout {
                items: vec![LayoutItem {
                    name: "a".into(),
                    dynamic_flags: WINDOW_VISIBLE,
                    ..LayoutItem::default()
                }],
                ..Layout::default()
            })),
            ..ScriptMenu::default()
        };
        let gs = gamestate();
        let mut m = ScriptMenus::front_end();
        m.set_defs(HashMap::from([("m".into(), menu)]), HashMap::new());
        m.open_by_name("m", &gs);
        m.mouse_move(MenuPointer::At([5.0, 5.0]), (640.0, 480.0), &gs);
        let def = m.defs["m"].layout.clone().unwrap();
        let open = m.open.as_ref().unwrap().layout.as_ref().unwrap();
        assert!(Arc::ptr_eq(&def, open));
        m.own_layout("m").unwrap().show("a", false);
        let open = m.open.as_ref().unwrap().layout.as_ref().unwrap();
        assert_eq!(open.items[0].dynamic_flags, 0);
        assert_eq!(def.items[0].dynamic_flags, WINDOW_VISIBLE);
    }

    /// The stock `changemap`'s list, and the words a handler tells apart.
    #[test]
    fn the_pointer_colours_the_items_a_script_names() {
        let item = |name: &str, enter: &str, exit: &str| LayoutItem {
            name: name.into(),
            group: "lists".into(),
            rect: [0.0, 0.0, 10.0, 10.0],
            dynamic_flags: WINDOW_VISIBLE,
            mouse_enter: enter.into(),
            mouse_exit: exit.into(),
            ..LayoutItem::default()
        };
        let menu = ScriptMenu {
            name: "m".into(),
            layout: Some(Arc::new(Layout {
                items: vec![
                    item(
                        "maplist",
                        "setitemcolor maplist bordercolor 1 1 1 0.55; \
                         setitemcolor fadebox backcolor 1 0 0 1; \
                         setItemColor \"LISTS\" foreColor 0 1 0 1;",
                        "setitemcolor maplist bordercolor 1 1 1 0.15",
                    ),
                    item("other", "", ""),
                ],
                ..Layout::default()
            })),
            ..ScriptMenu::default()
        };
        let gs = gamestate();
        let mut m = ScriptMenus::front_end();
        m.set_defs(HashMap::from([("m".into(), menu)]), HashMap::new());
        m.open_by_name("m", &gs);
        let mut over = |at: f32| {
            m.mouse_move(MenuPointer::At([at, at]), (640.0, 480.0), &gs);
            let items = &m.open.as_ref().unwrap().layout.as_ref().unwrap().items;
            let of = |it: &LayoutItem| (it.border.color[3], it.fore_color, it.back_color);
            [of(&items[0]), of(&items[1])]
        };
        let (green, none) = ([0.0, 1.0, 0.0, 1.0], [0.0; 4]);
        assert_eq!(over(5.0), [(0.55, green, none), (0.0, green, none)]);
        assert_eq!(over(50.0), [(0.15, green, none), (0.0, green, none)]);
    }

    #[test]
    fn cod4_team_then_class_answer_on_their_own() {
        let gs = gamestate();
        let mut m = ScriptMenus::new(Join {
            team: Some("allies".into()),
            class: Some("assault_mp,0".into()),
        });
        assert_eq!(m.command(b"t 8", &gs), ["mr 16 8 allies"]);
        assert!(m.open().is_none());
        assert!(m.command(b"u", &gs).is_empty());
        // The class pick goes back from `changeclass`, the menu
        // `changeclass_marines` opens in its place.
        assert_eq!(m.command(b"t 10", &gs), ["mr 16 15 assault_mp,0"]);
        assert_eq!(m.opened, ["team_marinesopfor", "changeclass_marines"]);
        let own = |menu| script_response(&gs, menu, "axis").unwrap();
        assert_eq!(own("Team_MarinesOpfor"), "mr 16 8 axis");
        assert_eq!(own("y"), "mr 16 -1 axis", "a mod's key names any menu");
    }

    /// Each under its own `sv_serverid`.
    #[test]
    fn cod4_the_join_answers_each_levels_menus() {
        let mut m = ScriptMenus::new(Join {
            team: Some("allies".into()),
            class: Some("assault_mp,0".into()),
        });
        let first = gamestate();
        assert_eq!(m.command(b"t 8", &first), ["mr 16 8 allies"]);
        assert_eq!(m.command(b"t 10", &first), ["mr 16 15 assault_mp,0"]);
        // A reopened menu on the same level waits for a pick.
        assert!(m.command(b"t 8", &first).is_empty());
        assert!(m.command(b"t 10", &first).is_empty());
        let mut second = gamestate();
        second
            .configstrings
            .insert(1, b"\\sv_serverid\\17".to_vec());
        assert_eq!(m.command(b"t 8", &second), ["mr 17 8 allies"]);
        assert_eq!(m.command(b"t 10", &second), ["mr 17 15 assault_mp,0"]);
    }

    #[test]
    fn cod4_a_menu_without_an_answer_waits_for_a_pick() {
        let gs = gamestate();
        let mut m = ScriptMenus::new(Join::default());
        assert!(m.command(b"t 8", &gs).is_empty());
        let open = m.open().unwrap();
        assert_eq!(open.responses[1], "allies");
        assert_eq!(m.choose(3, &gs).as_deref(), Some("mr 16 8 spectator"));
        assert!(m.command(b"t 8", &gs).is_empty());
        assert_eq!(m.escape(&gs), ["mr 16 8 back"]);
        assert!(m.open().is_none());
    }

    /// The class slots, 256..279; elsewhere only 0.
    #[test]
    fn cod4_statset_writes_only_the_clients_stats() {
        let mut m = ScriptMenus::front_end();
        m.exec("statset 205 190; statset 260 1; statset 2301 300; statset 250 1; statset 3000 0");
        let read: Vec<i32> = [205, 260, 2301, 250, 3000]
            .iter()
            .map(|&i| m.stat(i))
            .collect();
        assert_eq!(read, [190, 1, 0, 0, 0]);
        assert_eq!(Stats::fresh().get(3000), Some(9));
    }

    /// The console lines the menus ran, through the client's shell.
    fn console_effects(m: &mut ScriptMenus, shell: &mut Shell) -> Vec<Effect> {
        m.take_console()
            .iter()
            .flat_map(|l| shell.execute(l))
            .collect()
    }

    /// A name holding a quote and `;`.
    #[test]
    fn cod4_a_kicked_players_name_runs_no_command_of_its_own() {
        let mut m = ScriptMenus::front_end();
        m.host.players = vec![(3, "\";quit;".into())];
        m.player_index = Some(0);
        m.ui_script("votekick", &[]);
        let mut shell = Shell::cod4();
        let effects = console_effects(&mut m, &mut shell);
        assert_eq!(
            effects,
            [Effect::Unknown {
                word: "callvote".into(),
                line: "callvote kick \";quit;\"".into(),
            }]
        );
    }

    #[test]
    fn cod4_a_menu_exec_stops_at_its_newline() {
        let mut m = ScriptMenus::front_end();
        m.exec("cmd x\nrecord /abs/p");
        m.exec("cmd y\r\ncmd z; quit");
        assert_eq!(m.take_console(), ["cmd x", "cmd y"]);
    }

    /// A hostile mod's menus.
    #[test]
    fn cod4_focus_ping_pong_and_a_self_exec_end() {
        let item = |name: &str, other: &str| LayoutItem {
            name: name.into(),
            kind: 1,
            on_focus: format!("setfocus {other}"),
            ..LayoutItem::default()
        };
        let menu = ScriptMenu {
            name: "loop".into(),
            layout: Some(Arc::new(Layout {
                on_open: "setfocus a".into(),
                items: vec![item("a", "b"), item("b", "a")],
                ..Layout::default()
            })),
            ..ScriptMenu::default()
        };
        let mut m = ScriptMenus::front_end();
        m.set_defs(HashMap::from([("loop".into(), menu)]), HashMap::new());
        m.open_by_name("loop", &gamestate());
        assert_eq!(m.open().map(|o| o.name.as_str()), Some("loop"));

        m.cfgs.insert(
            "options_graphics.cfg".into(),
            "set ui_loop 1\nexec options_graphics.cfg".into(),
        );
        m.exec("exec options_graphics.cfg");
        assert_eq!(m.dvar("ui_loop").as_deref(), Some("1"));
    }

    /// The menus read what the server sent, refused by the console or not.
    #[test]
    fn cod4_a_v_sets_the_console_as_the_server() {
        let mut m = ScriptMenus::default();
        let mut shell = Shell::cod4();
        let mut v = |shell: &mut Shell, line: &str| {
            m.command(&vcod_common::text::latin1_bytes(line), &gamestate());
            (
                m.set_server_dvars(shell),
                m.dvar(line.split(' ').nth(1).unwrap()),
            )
        };
        let (out, _) = v(
            &mut shell,
            "v cg_drawFriendlyNames 0 cg_hudChatPosition \"5 100\" mod_text \"\u{e9}t\u{e9}\"",
        );
        assert_eq!(out, [], "nothing to save");
        assert_eq!(
            shell.cvar("cg_drawFriendlyNames"),
            Some("0"),
            "a cheat dvar"
        );
        assert_eq!(shell.cvar("cg_hudChatPosition"), Some("5 100"));
        assert_eq!(shell.cvar("mod_text"), Some("\u{e9}t\u{e9}"));
        assert_eq!(shell.cvar("rconPassword"), Some(""));
        for (line, name, kept) in [
            ("v rconPassword x", "rconPassword", Some("")),
            (
                "v cg_gameMessageWidth 9999",
                "cg_gameMessageWidth",
                Some("455"),
            ),
            ("v cg_objectiveText x", "cg_objectiveText", None),
            ("v hud_drawHud 0", "hud_drawHud", None),
            ("v g_scriptMainMenu x", "g_scriptMainMenu", None),
        ] {
            let (out, menu) = v(&mut shell, line);
            assert!(!out.contains(&Effect::SaveConfig), "{line}");
            assert_eq!(shell.cvar(name), kept, "{line}");
            assert_eq!(menu.as_deref(), line.split(' ').nth(2), "{line}");
        }
        for i in 0..MAX_CVARS + 50 {
            v(&mut shell, &format!("v junk{i} 1"));
        }
        assert_eq!(shell.cvar(&format!("junk{}", MAX_CVARS - 2)), Some("1"));
        assert_eq!(shell.cvar(&format!("junk{}", MAX_CVARS - 1)), None);
        shell.connection_ended();
        assert_eq!((shell.cvar("junk0"), shell.cvar("mod_text")), (None, None));
        assert_ne!(shell.cvar("cg_hudChatPosition"), Some("5 100"));
    }

    /// 50 ways at each step.
    #[test]
    fn cod4_scripts_that_branch_as_they_nest_end() {
        let many = |c: &str| format!("{c};").repeat(50);
        let item = |name: &str, other: &str| LayoutItem {
            name: name.into(),
            kind: 1,
            on_focus: many(&format!("setfocus {other}")),
            ..LayoutItem::default()
        };
        let menu = |name: &str, on_open: String| {
            let layout = Layout {
                on_open: format!("play ran;{on_open}"),
                on_close: on_open,
                items: vec![item("a", "b"), item("b", "a")],
                ..Layout::default()
            };
            let m = ScriptMenu {
                name: name.into(),
                layout: Some(Arc::new(layout)),
                ..ScriptMenu::default()
            };
            (name.to_string(), m)
        };
        let mut m = ScriptMenus::front_end();
        m.set_defs(
            HashMap::from([
                menu("x", many("open x; close x")),
                menu("focus", many("setfocus a")),
                menu("plain", String::new()),
            ]),
            HashMap::new(),
        );
        for name in ["x", "focus"] {
            m.open_by_name(name, &gamestate());
            let ran = m.take_sounds().len();
            assert!((1..=64).contains(&ran), "{name}: {ran}");
        }
        m.open_by_name("plain", &gamestate());
        assert_eq!(m.open().map(|o| o.name.as_str()), Some("plain"));

        let exec = "exec options_graphics.cfg\n".repeat(50);
        m.cfgs
            .insert("options_graphics.cfg".into(), exec + "set ui_loop 1");
        for _ in 0..2 {
            m.set_dvar("ui_loop", "0");
            m.exec("exec options_graphics.cfg");
            assert_eq!(m.dvar("ui_loop").as_deref(), Some("1"));
        }
    }

    #[test]
    fn cod4_a_setdvar_newline_sets_one_cvar() {
        let mut m = ScriptMenus::front_end();
        m.set_dvar("sensitivity", "5\nquit");
        let mut shell = Shell::cod4();
        let effects = console_effects(&mut m, &mut shell);
        assert!(
            effects
                .iter()
                .all(|e| matches!(e, Effect::Print(_) | Effect::SaveConfig)),
            "{effects:?}"
        );
        assert_eq!(shell.cvar("sensitivity"), Some("5quit"));
    }

    /// Through the client, up to what the config writer would write.
    #[test]
    fn a_servers_menu_changes_options_until_the_player_leaves_and_never_quits() {
        let text = std::fs::read_to_string(vcod_common::manifest_path!(
            "/../cod4/tests/fixtures/net/play-1.7-csb0-shooter.txt"
        ))
        .unwrap();
        let control = |name: &str, dvar: &str, action: &str| LayoutItem {
            name: name.into(),
            kind: match dvar {
                "" => 1,
                _ => vcod_cod4::scriptmenu::ITEM_TYPE_YESNO,
            },
            dvar: (!dvar.is_empty()).then(|| dvar.into()),
            action: action.into(),
            dynamic_flags: WINDOW_VISIBLE,
            ..LayoutItem::default()
        };
        let menu = |name: &str, servers: bool, on_open: &str, items: Vec<LayoutItem>| {
            let layout = Layout {
                on_open: on_open.into(),
                items,
                servers,
                ..Layout::default()
            };
            let m = ScriptMenu {
                name: name.into(),
                layout: Some(Arc::new(layout)),
                ..ScriptMenu::default()
            };
            (name.to_string(), m)
        };
        let sets = r#"
            exec "set sensitivity 99; seta m_filter 1"; exec "sets fx_marks 0; setu cg_blood 0";
            exec "set ui_evil Evil"; exec "setfromdvar name ui_evil";
            exec "setfromlocstring customclass1 Evil"; setdvar r_gamma 99;
            exec "set ui_r_aasamples 4; set ui_r_picmip_manual 0";
            exec "exec options_graphics_set.cfg"; exec "set snd_volume 1; quit";
        "#;
        let defs: HashMap<_, _> = [
            menu("mod", true, sets, vec![control("fly", "cl_freelook", "")]),
            menu("bye", true, "", vec![control("b", "", r#"exec "quit""#)]),
            menu("drop", true, r#"exec "disconnect""#, Vec::new()),
            menu("own", false, "", vec![control("s", "sm_enable", "")]),
            menu("own_quit", false, r#"exec "quit""#, Vec::new()),
        ]
        .into();
        let own = [
            ("sensitivity", "3"),
            ("m_filter", "0"),
            ("cg_marks", "1"),
            ("cg_blood", "1"),
            ("name", "Me"),
            ("customclass1", "Mine"),
            ("r_gamma", "1.2"),
            ("r_aaSamples", "1"),
            ("r_picmip_manual", "1"),
            ("r_picmip", "2"),
            ("cl_freelook", "1"),
        ];
        let saved = |app: &crate::App, name: &str| {
            let text = app.shell.config_text();
            let line = text.lines().find_map(|l| {
                let l = l
                    .strip_prefix("seta ")?
                    .strip_prefix(name)?
                    .strip_prefix(' ')?;
                Some(l.trim_matches('"').to_string())
            });
            line.unwrap_or_default()
        };
        let menus = |app: &mut crate::App, f: &dyn Fn(&mut ScriptMenus)| {
            f(&mut app.session.cod4_mut().unwrap().session.menus);
            app.session.lend_menu_options(&mut app.shell);
            let lines = app.session.take_menu_console();
            for l in &lines {
                crate::frontend::UiEffect::Command(l.clone()).execute(&mut app.shell);
            }
            lines
        };
        let gs = gamestate();
        let open = |app: &mut crate::App, name: &str| {
            menus(app, &|m| {
                m.host = Host::from_shell(&Shell::cod4(), Vec::new());
                m.open_by_name(name, &gs);
            })
        };
        let enter = |app: &mut crate::App| {
            menus(app, &|m| {
                m.key(MenuKey::Next, &gs, &mut Vec::new());
                m.key(MenuKey::Enter, &gs, &mut Vec::new());
            })
        };

        let mut app = crate::tests::bare_app(vcod_common::game::Game::Cod4);
        app.shell.register_aa_samples();
        for (name, value) in own {
            app.shell.execute(&format!("set {name} {value}"));
        }
        app.shell.apply_latched();
        app.shell.execute("set mss_volume 0.5");
        app.shell.set_for_run("mss_volume", "0.2");
        let s = crate::play::cod4::Cod4Session::open_capture(&text).unwrap();
        let mut c = crate::cod4_client::Cod4Client::new(s, Default::default());
        c.session.menus.set_defs(defs, HashMap::new());
        let cfg = "setfromdvar r_aasamples ui_r_aasamples\n\
                   setfromdvar r_picmip_manual ui_r_picmip_manual";
        (c.session.menus.cfgs).insert("options_graphics_set.cfg".into(), cfg.into());
        app.session = crate::session::Session::Cod4(Box::new(c));
        app.mode = crate::Mode::Session(crate::camera::FlyCamera::new(glam::Vec3::ZERO, 0.0));

        assert!(open(&mut app, "mod").is_empty(), "no quit, no lasting set");
        assert!(!app.session.take_refused_quit(), "the menu's own");
        enter(&mut app);
        // As the renderer and `vid_restart` read them.
        crate::gamma_cvar(&mut app.shell);
        app.shell.apply_latched_video();
        app.shell.set_picmip();
        for (name, value) in [
            ("sensitivity", "99"),
            ("m_filter", "1"),
            ("cg_marks", "0"),
            ("cg_blood", "0"),
            ("name", "Evil"),
            ("customclass1", "Evil"),
            ("r_gamma", "3.0"),
            ("r_aaSamples", "4"),
            ("r_picmip_manual", "0"),
            ("r_picmip", "0"),
            ("cl_freelook", "0"),
        ] {
            assert_eq!(app.shell.cvar(name), Some(value), "{name} works");
        }
        for (name, value) in own {
            assert_eq!(saved(&app, name), value, "{name} saved in the game");
        }

        assert!(open(&mut app, "bye").is_empty() && enter(&mut app).is_empty());
        assert!(app.session.take_refused_quit(), "the player's pick is told");
        assert_eq!(open(&mut app, "drop"), ["disconnect"]);
        assert_eq!(open(&mut app, "own_quit"), ["quit"], "the game's own");

        // The game's own pages, over an option the server's menu set before.
        menus(&mut app, &|m| {
            m.lent.push(("sm_enable", "1".into()));
            m.lent.push(("sensitivity", "50".into()));
        });
        open(&mut app, "own");
        enter(&mut app);
        assert_eq!(saved(&app, "sm_enable"), "0", "his own change");
        let same = app.shell.execute("set cg_marks 0");
        assert!(same.contains(&Effect::SaveConfig), "the value he now wants");

        app.disconnect(None);
        assert_eq!(app.shell.cvar("sm_enable"), Some("0"), "and it stays");
        for (name, value) in own {
            let value = if name == "cg_marks" { "0" } else { value };
            assert_eq!(app.shell.cvar(name), Some(value), "{name} after it");
            assert_eq!(saved(&app, name), value, "{name} saved after it");
        }
        let volume = (app.shell.cvar("mss_volume"), &*saved(&app, "mss_volume"));
        assert_eq!(volume, (Some("0.2"), "0.5"), "the command line's");
        let restart = crate::frontend::UiEffect::Command("vid_restart".into());
        assert!(app.ui_pending.contains(&restart), "r_aaSamples");

        let mut front = ScriptMenus::front_end();
        front.set_defs(
            [menu("main", true, r#"exec "quit""#, Vec::new())].into(),
            HashMap::new(),
        );
        front.open_by_name("main", &gs);
        assert_eq!(front.take_console(), ["quit"], "a mod's main menu");
    }

    #[test]
    fn host_refresh_copies_the_shell_only_after_it_moved() {
        let mut shell = Shell::cod4();
        let mut host = Host::from_shell(&shell, Vec::new());
        // A menu's own edit stands while the shell has not moved.
        host.cvars.insert("sensitivity".into(), "9".into());
        host.refresh(&shell, vec![(2, "p".into())]);
        assert_eq!(host.cvars.get("sensitivity").map(String::as_str), Some("9"));
        assert_eq!(host.players, vec![(2, "p".into())]);
        shell.execute("bind F5 screenshot");
        host.refresh(&shell, Vec::new());
        assert_eq!(host.cvars.get("sensitivity").map(String::as_str), Some("5"));
        assert!(
            host.binds
                .iter()
                .any(|(k, c)| k == "F5" && c == "screenshot")
        );
        // A refused set moves nothing but still counts.
        host.cvars.insert("cg_fov".into(), "1".into());
        shell.execute("set cg_fov 100");
        host.refresh(&shell, Vec::new());
        assert_eq!(
            host.cvars.get("cg_fov"),
            shell.cvar("cg_fov").map(str::to_string).as_ref()
        );
    }
}
