//! CoD4's main menu and the screens behind it, with no game up (docs/research/cod4-front-end.md):
//! the `ui_mp` zone's menus, run by `play::cod4_menus` and drawn by `cod4_menu`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use vcod_cod4::net::parse::Gamestate;
use vcod_cod4::net::stats::Stats;
use vcod_common::game_dir::Home;
use winit::keyboard::KeyCode;

use crate::cod4_hud::Cod4Hud;
use crate::cod4_loading::{JoinArgs, Loader};
use crate::console::shell::Shell;
use crate::hud::HudQuad;
use crate::play::cod4_menus::browser::{Browser, JoinRequest};
use crate::play::cod4_menus::front::{Request, active_profile, add_bot_rows};
use crate::play::cod4_menus::{MenuKey, MenuPointer, ScriptMenus};
use crate::play::cod4_profile::ProfileStats;
use crate::session::Session;
use crate::{App, Mode, cod4_fly};

/// The menu `UI_SetActiveMenu(UIMENU_MAIN)` opens, and the one over it when `com_errorMessage` is
/// set.
const MAIN: &str = "main";
pub(crate) const ERROR_POPUP: &str = "error_popmenu";

pub(crate) struct Cod4Front {
    /// Where `main/`, `zone/`, `mods/` and `players/` are.
    home: Home,
    /// The zones' fonts, images, strings and menus.
    hud: Cod4Hud,
    pub(crate) menus: ScriptMenus,
    /// The server the menus never have: an empty gamestate.
    gs: Gamestate,
    start: Instant,
    /// The `fs_game` the zones loaded under, once loaded.
    loaded: Option<Option<String>>,
    /// Whose stats the menus show: the last server's mod too, whose menus they never are.
    stats_game: Option<String>,
    /// The zones' sounds, and whether the audio system and the search path hold them (a game
    /// replaces both).
    sounds: Option<Arc<vcod_cod4::sound::SoundSet>>,
    sounds_installed: bool,
    profile: Option<ProfileStats>,
    /// The profile whose custom classes a fresh block named last.
    named: Option<PathBuf>,
}

impl Cod4Front {
    pub(crate) fn new(home: Home) -> Self {
        let mut menus = ScriptMenus::front_end();
        menus.front.home = Some(home.clone());
        menus.front.players_root = Some(home.root().to_path_buf());
        // `LAN_LoadCachedServers` at the UI's start (cod4-handshake.md 12.5).
        menus.browser = Browser::with_cache(home.adopt(vcod_cod4::net::browser::CACHE_FILE));
        Cod4Front {
            home,
            hud: Cod4Hud::default(),
            menus,
            gs: Gamestate::default(),
            start: Instant::now(),
            loaded: None,
            stats_game: None,
            sounds: None,
            sounds_installed: false,
            profile: None,
            named: None,
        }
    }

    /// A fresh profile's without a file or a profile. A game's `N`s reach the file before the menu
    /// comes back (cod4-front-end.md 4).
    pub(crate) fn reload_stats(&mut self) {
        self.save_stats(true);
        let fs_game = self.stats_game.clone().unwrap_or_default();
        let loaded = self
            .menus
            .front
            .players_root
            .as_deref()
            .and_then(|root| ProfileStats::load_from(root, &fs_game));
        let (profile, stats) = match loaded {
            Some((p, s)) => (Some(p), s),
            None => (None, Stats::fresh()),
        };
        // `LiveStorage_StatsInit` names the five custom classes for a
        // profile with no stats yet, once as it loads (0x4fc5b3 on).
        let fresh = profile.as_ref().filter(|p| !p.found()).map(|p| p.dir());
        if let Some(dir) = fresh
            && self.named.as_deref() != Some(dir)
        {
            self.named = Some(dir.to_path_buf());
            for n in 1..=5 {
                let name = self.translate(&format!("CLASS_SLOT{n}"));
                self.menus.set_class_name(n, &name);
            }
        }
        self.profile = profile;
        self.menus.set_stats(stats);
    }

    /// Once settled, or at once with `now`.
    pub(crate) fn save_stats(&mut self, now: bool) {
        if let (Some(p), Some(stats)) = (self.profile.as_mut(), self.menus.stats()) {
            p.save(stats, now);
        }
    }

    /// Loads on first use and again when the mod changes; false when the zones did not load
    /// (warned).
    pub(crate) fn load(&mut self, fs_game: Option<&str>) -> bool {
        let want = fs_game.map(str::to_string);
        if self.loaded.as_ref() != Some(&want) {
            let sounds = self.hud.load_front(&self.home, fs_game);
            self.sounds = sounds.map(Arc::new);
            self.loaded = Some(want);
            self.sounds_installed = false;
            self.menus.install(&self.hud, add_bot_rows);
        }
        self.hud.menu_assets().is_some()
    }

    /// For the connect screen.
    pub(crate) fn loaded_hud(&self) -> Option<&Cod4Hud> {
        self.hud.menu_assets().is_some().then_some(&self.hud)
    }

    /// `UI_SetActiveMenu(UIMENU_MAIN)`. `error` is why the last game ended, and whether the server
    /// ended it, which titles the popup `MENU_NOTICE`, anything else `MENU_ERROR`
    /// (`Com_SetErrorMessage`).
    pub(crate) fn open_main(&mut self, shell: &Shell, error: Option<(&str, bool)>) {
        self.sync(shell);
        let mut out = self.menus.close_all(&self.gs);
        self.set_profile();
        self.reload_stats();
        if let Some((message, notice)) = error {
            let key = if notice { "MENU_NOTICE" } else { "MENU_ERROR" };
            let title = self.translate(key);
            let ui = &mut self.menus.ui.dvars;
            ui.insert("com_errortitle".into(), title);
            ui.insert("com_errormessage".into(), message.to_string());
        }
        out.extend(self.menus.open_by_name(MAIN, &self.gs));
        let message = self.menus.ui.dvars.get("com_errormessage");
        if message.is_some_and(|m| !m.is_empty() && m != ";") {
            out.extend(self.menus.open_by_name(ERROR_POPUP, &self.gs));
        }
        log_unsent(out);
    }

    /// `Com_InitPlayerProfiles`: `active.txt`'s profile, else empty, on which `main`'s `onOpen`
    /// opens the profile pick (cod4-front-end.md 3).
    fn set_profile(&mut self) {
        let dvars = &mut self.menus.ui.dvars;
        if dvars.contains_key("com_playerprofile") {
            return;
        }
        let players = self.menus.front.players_root.as_deref();
        let profile = players.and_then(active_profile).unwrap_or_default();
        dvars.insert("com_playerprofile".into(), profile);
    }

    /// Over the menu that is up; false when it cannot show now.
    pub(crate) fn tell(&mut self, text: &str) -> bool {
        let title = self.translate("MENU_ERROR");
        let mut out = Vec::new();
        let shown = self.menus.tell(title, text, &self.gs, &mut out);
        log_unsent(out);
        shown
    }

    fn translate(&self, key: &str) -> String {
        self.hud
            .strings()
            .and_then(|l| l.get(key).map(str::to_string))
            .unwrap_or_else(|| key.to_string())
    }

    /// `Menus_CloseAll`: a join's connect screen takes the window.
    pub(crate) fn close(&mut self) {
        let out = self.menus.close_all(&self.gs);
        log_unsent(out);
        // The join reads the file next.
        self.save_stats(true);
    }

    pub(crate) fn active(&self) -> bool {
        self.menus.open().is_some()
    }

    /// The console's cvars and binds, as the option pages read them.
    pub(crate) fn sync(&mut self, shell: &Shell) {
        self.menus.host.refresh(shell, Vec::new());
    }

    /// False when the menu does nothing with the key; an edit field takes the typed `text`.
    pub(crate) fn key(&mut self, code: KeyCode, text: Option<&str>) -> bool {
        if !self.active() {
            return false;
        }
        if self.menus.editing() {
            let mut out = Vec::new();
            self.menus.edit_key(code, text, &self.gs, &mut out);
            log_unsent(out);
            return true;
        }
        if self.menus.waiting_for_key() {
            if let Some(name) = crate::console::keys::key_name(code) {
                self.menus.bind_key(name);
            }
            return true;
        }
        let Some(key) = MenuKey::of(code) else {
            return false;
        };
        let mut out = Vec::new();
        let taken = self.menus.key(key, &self.gs, &mut out);
        log_unsent(out);
        taken || key == MenuKey::Escape
    }

    /// [`ScriptMenus::mouse_move`].
    pub(crate) fn mouse(&mut self, p: MenuPointer, size: (f32, f32)) {
        let out = self.menus.mouse_move(p, size, &self.gs);
        log_unsent(out);
    }

    /// `key` is the button's or wheel notch's key name.
    pub(crate) fn button(&mut self, key: &str, size: (f32, f32)) {
        let out = self.menus.button(key, size, &self.gs);
        log_unsent(out);
    }

    /// MOUSE1 up: a drag ends.
    pub(crate) fn release(&mut self) {
        self.menus.release();
    }

    /// On black: a popup that covers part of the screen (`error_popmenu`) shows black around it.
    pub(crate) fn quads(&self, size: (f32, f32)) -> Vec<HudQuad> {
        let Some(a) = self.hud.menu_assets() else {
            return Vec::new();
        };
        let now = self.start.elapsed().as_millis() as i32;
        let (w, h) = size;
        let mut out = vec![HudQuad {
            verts: [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
            uvs: HudQuad::UNIT_UVS,
            rgba: [0.0, 0.0, 0.0, 1.0],
            texture: "white".into(),
        }];
        out.extend(crate::cod4_menu::quads(&self.menus, &a, size, now, true));
        out
    }

    /// The texts the open menus draw and each one's baseline, for tests.
    #[cfg(test)]
    pub(crate) fn texts(&self, size: (f32, f32)) -> Vec<(String, [f32; 2])> {
        let Some(a) = self.hud.menu_assets() else {
            return Vec::new();
        };
        crate::cod4_menu::paint(&self.menus, &a, size, 0, true).1
    }

    /// What the menus asked the client for.
    pub(crate) fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.menus.front.requests)
    }

    /// The aliases the menus played.
    pub(crate) fn take_sounds(&mut self) -> Vec<String> {
        std::mem::take(&mut self.menus.front.sounds)
    }

    /// One frame of the browser and a held scroll arrow; returns the join its Join Server asked for.
    pub(crate) fn frame(&mut self, now: Instant) -> Option<JoinRequest> {
        let upload = self.menus.take_upload_stats();
        self.save_stats(upload);
        self.menus.pump_browser(now);
        self.menus.repeat_arrow(now);
        self.menus.take_join()
    }

    /// Once each time the front end comes up over a fresh audio table and search path.
    fn sounds_to_install(&mut self) -> Option<Arc<vcod_cod4::sound::SoundSet>> {
        if self.sounds_installed {
            return None;
        }
        self.sounds_installed = true;
        self.sounds.clone()
    }

    /// The material a HUD texture name draws, for tests.
    #[cfg(test)]
    pub(crate) fn texture_of(&self, material: &str) -> Option<String> {
        self.hud.texture_of(material)
    }
}

impl App {
    /// `error` is why the last game ended, `notice` when the server ended it. False when the
    /// session is no CoD4 front end.
    pub(crate) fn enter_cod4_menu(&mut self, error: Option<(&str, bool)>) -> bool {
        let (menus, stats_game) = (self.cod4_menu_mod(), self.cod4_fs_game());
        let Some(f) = self.session.cod4_front_mut() else {
            return false;
        };
        if !f.load(menus.as_deref()) {
            log::error!("cod4 front end: the zones' menus did not load");
        }
        f.stats_game = stats_game;
        f.open_main(&self.shell, error);
        true
    }

    /// `--fs-game`'s, the Mods menu's pick (`mods/<dir>`) or the last server's. Demos, screenshots
    /// and the profile's stats are written under it.
    pub(crate) fn cod4_fs_game(&self) -> Option<String> {
        cod4_mod_dir(self.shell.cvar("fs_game")?)
    }

    /// The mod whose menus and files the front end takes: one the player picked himself.
    fn cod4_menu_mod(&self) -> Option<String> {
        self.cod4_fs_game()
            .filter(|_| !self.shell.is_servers("fs_game"))
    }

    /// The join and the map's load run behind the connect screen until `cod4_join_frame` hands the
    /// game over or [`Self::cod4_join_ended`] brings the menu back.
    pub(crate) fn connect_cod4(&mut self, addr: String, password: String) {
        self.lookup = None;
        self.leave_cod4_viewer();
        if matches!(self.session, Session::Cod4(_)) {
            self.disconnect(None);
        }
        // A join already in flight is called off for this one.
        if let Some(l) = self.cod4_loading.take() {
            l.cancel();
        }
        if let Some(f) = self.session.cod4_front_mut() {
            f.close();
        }
        log::info!("connecting to {addr}");
        vcod_common::laps::begin_load(format!("cod4 connect {addr}"));
        self.connect_addr = Some(addr.clone());
        // The browser's popup fills the `password` a later change sends too.
        if !password.is_empty() {
            self.shell.set_for_run("password", &password);
        }
        let info = self.shell.userinfo();
        let join = crate::play::cod4_menus::Join {
            team: self.team.clone(),
            class: None,
        };
        let home = self.home.clone();
        // `cl_allowDownload` and `cl_wwwDownload`, on by default as
        // 1.7's (cod4-handshake.md 11).
        let allow_download = self.shell.cvar_bool("cl_allowDownload");
        let www_download = self.shell.cvar_bool("cl_wwwDownload");
        let max_packets = self.shell.cvar_i32("cl_maxpackets");
        let l = Loader::start_named(addr, move |at| JoinArgs {
            addr: at,
            info,
            join,
            home,
            allow_download,
            www_download,
            max_packets,
        });
        self.start_cod4_loading(l);
    }

    /// The map viewer's map ends for the join or the demo that follows.
    fn leave_cod4_viewer(&mut self) {
        if matches!(self.mode, Mode::Fly(_)) {
            self.unload_world();
            self.cod4_fly = None;
            self.mode = Mode::Idle;
            self.set_grab(false);
        }
    }

    /// Reads the connect screen's zones itself when no front end holds them.
    fn start_cod4_loading(&mut self, l: Loader) {
        self.cod4_loading = Some(match self.session.cod4_front_hud() {
            Some(_) => l,
            None => l.with_hud(&self.home),
        });
    }

    /// The mod's `demos/` before `main/`'s (cod4-demos.md 1), the first the one to write to.
    pub(crate) fn cod4_demo_dirs(&self) -> Vec<PathBuf> {
        self.cod4_fs_game()
            .as_deref()
            .into_iter()
            .chain(["main"])
            .flat_map(|g| self.home.dirs(g))
            .map(|d| d.join("demos"))
            .collect()
    }

    /// `CL_PlayDemo_f` (`iw3mp.exe` 0x469120): any game is left first, as retail does. A missing
    /// file is `EXE_ERR_NOT_FOUND`.
    pub(crate) fn play_cod4_demo(&mut self, name: &str, timedemo: bool) {
        self.leave_cod4_viewer();
        if matches!(self.session, Session::Cod4(_)) {
            self.disconnect(None);
        }
        if let Some(l) = self.cod4_loading.take() {
            l.cancel();
        }
        let file = vcod_cod4::net::demo::file_name(name);
        let Some(data) = self
            .cod4_demo_dirs()
            .into_iter()
            .filter_map(|d| vcod_common::game_dir::confined(&d, &file))
            .find_map(|p| std::fs::read(p).ok())
        else {
            // `Com_Error`'s text goes through `SEH_LocalizeTextMessage`.
            let why = format!("EXE_ERR_NOT_FOUND\u{15}demos/{file}");
            let why = crate::play::cod4::localize_drop(&why, self.home.install());
            self.cod4_join_ended(Some(why));
            return;
        };
        if let Some(f) = self.session.cod4_front_mut() {
            f.close();
        }
        log::info!("playing demos/{file}");
        self.connect_addr = None;
        // `timedemo`'s csv goes where `record` writes.
        let csv = (self.cod4_demo_dirs()[0].clone(), self.shell.int("r_mode"));
        let home = self.home.clone();
        let l = Loader::start_demo(data, timedemo, home, csv);
        self.start_cod4_loading(l);
    }

    /// Esc on the connect screen (`CL_Disconnect`): the main menu comes back with no error. False
    /// with no join in flight.
    pub(crate) fn cancel_cod4_join(&mut self) -> bool {
        let Some(l) = self.cod4_loading.take() else {
            return false;
        };
        l.cancel();
        log::info!("cod4: connect cancelled");
        self.cod4_join_ended(None);
        true
    }

    /// A client that started on `--connect` gets its front end here.
    pub(crate) fn cod4_join_ended(&mut self, why: Option<String>) {
        if !matches!(self.session, Session::Cod4(_)) && self.session.cod4_front_mut().is_none() {
            self.show_cod4_front(false);
        }
        self.disconnect(why);
    }

    /// `CL_Disconnect`: the front end comes back on the stock search path.
    pub(crate) fn leave_cod4(&mut self) {
        if !matches!(self.session, Session::Cod4(_)) {
            return;
        }
        self.session.shutdown();
        self.show_cod4_front(true);
    }

    /// The parked front end (or a new one) becomes the session; `reinstall_sounds` has its sounds
    /// installed again.
    fn show_cod4_front(&mut self, reinstall_sounds: bool) {
        let mut front = self
            .cod4_parked
            .take()
            .unwrap_or_else(|| Box::new(Cod4Front::new(self.home.clone())));
        if reinstall_sounds {
            front.sounds_installed = false;
        }
        self.session = Session::Cod4Menu(front);
        let fs_game = self.cod4_menu_mod();
        match cod4_fly::open_fs(&self.home, fs_game.as_deref(), None) {
            Ok(fs) => cod4_fly::swap_fs(&mut self.fs, fs, self.renderer.as_mut()),
            Err(e) => self.tell_player(crate::unopened(&e)),
        }
    }

    pub(crate) fn cod4_front_requests(&mut self) {
        let Some(f) = self.session.cod4_front_mut() else {
            return;
        };
        if let Some(set) = f.sounds_to_install() {
            self.audio.set_cod4_aliases(crate::cod4_audio::table(&set));
            for (path, wav) in crate::cod4_audio::overlay_files(&set) {
                self.fs.overlay(&path, wav);
            }
        }
        for alias in f.take_sounds() {
            self.audio.play_local(&self.fs, &alias);
        }
        // `music_mainmenu_mp` starts again whenever it is not playing while
        // a menu that names it draws.
        match f.active().then(|| f.menus.music()).flatten() {
            Some(m) => self.audio.music_play(&self.fs, m),
            None => self.audio.music_stop(0),
        }
        let join = f.frame(Instant::now());
        if f.active()
            && let Some(r) = &self.renderer
        {
            f.mouse(MenuPointer::Rests, r.screen_size());
        }
        let requests = f.take_requests();
        let failed = f.menus.browser.take_failure();
        if let Some(text) = failed {
            self.tell_player(text);
        }
        if let Some(j) = join {
            self.connect_cod4(j.addr.to_string(), j.password);
        }
        for r in requests {
            match r {
                Request::StartServer {
                    map,
                    gametype,
                    dedicated,
                    cvars,
                } => {
                    let req = crate::frontend::create::StartServer {
                        map,
                        gametype,
                        dedicated,
                        cvars: cvars.iter().map(|(k, _)| k.clone()).collect(),
                        game: vcod_common::game::Game::Cod4,
                    };
                    let value =
                        |n: &str| cvars.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
                    self.start_server(&req, |_, n| value(n));
                }
                Request::RunMod(game) => self.run_cod4_mod(game),
                Request::LoadProfile(name) => self.load_cod4_profile(&name),
                Request::ProfileDeleted(name) => self.cod4_profile_deleted(&name),
                Request::Tell(text) => self.tell_player(text),
            }
        }
    }

    /// `Com_ChangePlayerProfile` (cod4-front-end.md 3); a latched cvar left pending runs
    /// `snd_restart`.
    pub(crate) fn load_cod4_profile(&mut self, name: &str) {
        let Some((snd_restart, unnamed)) = change_profile(
            &self.home,
            &self.mod_dir,
            &self.fs,
            name,
            &mut self.shell,
            &mut self.config,
        ) else {
            self.tell_player(format!(
                "The profile {name} is gone from players/profiles. Pick or create another."
            ));
            return;
        };
        if let Some(why) = unnamed {
            self.tell_player(why);
        }
        if snd_restart {
            self.ui_pending
                .push(crate::frontend::UiEffect::Command("snd_restart".into()));
        }
        if let Some(f) = self.session.cod4_front_mut() {
            f.sync(&self.shell);
            f.reload_stats();
        }
        log::info!("player profile {name}: {}", self.config.path().display());
    }

    /// The config goes back to `main/`'s until another profile is loaded.
    fn cod4_profile_deleted(&mut self, name: &str) {
        if let Some(f) = self.session.cod4_front_mut() {
            f.reload_stats();
        }
        let gone = self
            .config
            .path()
            .parent()
            .and_then(|d| d.file_name())
            .is_some_and(|d| d.to_string_lossy().eq_ignore_ascii_case(name))
            && !self.config.path().exists();
        if gone {
            let main = self.home.write("main").join(crate::CONFIG_FILE);
            self.config.switch(main);
            // Not run, as before: only whether it may be written.
            let _ = self.config.read();
            log::info!(
                "player profile {name} deleted; config {}",
                self.config.path().display()
            );
        }
    }

    /// The Mods menu's `RunMod` / `ClearMods`, a `vid_restart` in retail.
    fn run_cod4_mod(&mut self, game: Option<String>) {
        let value = game.clone().unwrap_or_default();
        let _ = self.shell.force("fs_game", &value);
        crate::play::cod4_profile::set_context(self.home.root(), &value);
        match cod4_fly::open_fs(&self.home, game.as_deref(), None) {
            Ok(fs) => self.fs = fs,
            Err(e) => self.tell_player(crate::unopened(&e)),
        }
        if let Some(r) = &mut self.renderer {
            r.reopen(&self.fs);
        }
        log::info!("fs_game {value:?}");
        self.enter_cod4_menu(None);
    }
}

/// An `fs_game` value as a directory under the install: `None` when empty or when it would leave
/// the install.
fn cod4_mod_dir(value: &str) -> Option<String> {
    vcod_common::game_dir::confined_rel_path(value).map(|_| value.to_string())
}

/// `Com_ChangePlayerProfile`'s order (cod4-front-end.md 3), `config` the profile's from now on.
/// Returns whether a latched cvar asks for `snd_restart` and why `active.txt` was not written;
/// `None` when the profile's directory is gone.
fn change_profile(
    home: &Home,
    mod_dir: &str,
    fs: &vcod_common::pk3::Pk3Fs,
    name: &str,
    shell: &mut Shell,
    config: &mut crate::config_file::ConfigFile,
) -> Option<(bool, Option<String>)> {
    use crate::play::cod4_menus::front::{profile_dir, profiles_root};
    let root = home.root();
    let dir = profile_dir(root, name)?;
    let own_path = dir.join(crate::CONFIG_FILE);
    let dirs = crate::exec_dirs(&own_path, home, mod_dir);
    let mut read =
        |file: &str| crate::exec_text(fs, &dirs, file, crate::console::shell::Origin::Config);
    config.flush(shell);
    let unnamed = crate::config_file::name_profile(&profiles_root(root), name);
    let reset = shell.reset_cvars();
    let execs = shell.execute("exec default_mp.cfg\nexec language.cfg");
    for e in reset.into_iter().chain(shell.run_execs(execs, &mut read)) {
        log::debug!("cod4 profile {name}: {e:?}");
    }
    config.switch(own_path);
    let own = config.read();
    let file = match own {
        Some(_) => crate::CONFIG_FILE,
        None => "config_mp.cfg",
    };
    let text = own.or_else(|| crate::read_config(&dir.join("config_mp.cfg")));
    if let Some(t) = &text {
        crate::run_config(shell, file, t, &mut read);
    }
    // the config is written below either way
    let _ = shell.upgrade_config(vcod_common::game::Game::Cod4, false);
    if text.is_none() || shell.cvar("name").is_none_or(str::is_empty) {
        let _ = shell.force("name", name);
    }
    config.mark();
    config.flush(shell);
    Some((shell.latch_pending(), unnamed))
}

/// A `scriptMenuResponse` in a front-end menu goes nowhere, as retail's does with no connection.
fn log_unsent(out: Vec<String>) {
    for line in out {
        log::debug!("cod4 front end: {line} not sent, no server");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config_file::ConfigFile;
    use glam::Vec3;
    use vcod_cod4::scriptmenu::Cmd;
    use vcod_common::pk3::Pk3Fs;

    #[test]
    fn cod4_fs_game_from_a_server_stays_in_the_install() {
        assert_eq!(cod4_mod_dir("mods/x").as_deref(), Some("mods/x"));
        for bad in ["", "../x", "mods/../../x", "/abs", "C:\\x"] {
            assert_eq!(cod4_mod_dir(bad), None, "{bad}");
        }
    }

    /// `fs_homepath/<fs_gamedir>` (cod4-demos.md 10) holds a mod's shots and its demos. The main
    /// menu is the mod's only when the player picked it.
    #[test]
    fn a_mods_screenshots_go_where_its_demos_do_and_a_servers_mod_has_no_main_menu() {
        let root = tempfile::tempdir().unwrap();
        let (install, own) = (&*root.path().join("i"), std::path::Path::new("/h"));
        for (iwd, text) in [
            ("main/iw_00.iwd", "own"),
            ("mods/x/z.iwd", "x"),
            ("mods/y/z.iwd", "y"),
        ] {
            let path = install.join(iwd);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let files = [("menu.txt", text.as_bytes())];
            std::fs::write(path, vcod_common::testing::pk3_with(&files)).unwrap();
        }
        std::fs::create_dir(install.join("zone")).unwrap();
        let started = |flags: &[&str]| {
            let fs = vcod_common::pk3::Pk3Fs::empty_of(vcod_common::game::Game::Cod4);
            let mut app = crate::tests::bare_app_with(fs, flags);
            app.home = Home::new(install, Some(own));
            app.show_cod4_front(false);
            app
        };
        // The mod of the zones and of the files, as they load after a game.
        let menus = |app: &mut App| {
            app.disconnect(Some("kicked".into()));
            app.cod4_parked = None;
            app.show_cod4_front(true);
            app.enter_cod4_menu(None);
            let text = app.fs.read("menu.txt").unwrap();
            let loaded = app.session.cod4_front_mut().unwrap().loaded.clone();
            (loaded.flatten(), String::from_utf8(text).unwrap())
        };
        let shows = |game: &str, text: &str| {
            let game = Some(game.to_string()).filter(|g| !g.is_empty());
            (game, text.to_string())
        };
        let dirs = |app: &App| (app.gamedir(), app.cod4_demo_dirs()[0].clone());
        let of = |g: &str| (own.join(g), own.join(g).join("demos"));
        let flag = started(&["--fs-game", "mods/z"]);
        assert_eq!(dirs(&flag), of("mods/z"), "--fs-game's mod");
        let mut app = started(&[]);
        assert_eq!(dirs(&app), of("main"));
        app.run_cod4_mod(Some("mods/x".into()));
        assert_eq!(dirs(&app), of("mods/x"), "the Mods menu's mod");
        assert_eq!(menus(&mut app), shows("mods/x", "x"), "his pick");
        app.shell.apply_systeminfo(r"\fs_game\mods/X");
        assert_eq!(menus(&mut app).1, "x", "his pick on a server with it");
        app.shell.apply_systeminfo(r"\fs_game\mods/y");
        assert_eq!(menus(&mut app), shows("", "own"), "the server's");
        app.run_cod4_mod(Some("mods/y".into()));
        assert_eq!(menus(&mut app), shows("mods/y", "y"), "picked after it");
        app.run_cod4_mod(None);
        app.shell.apply_systeminfo(r"\fs_game\mods/y");
        assert_eq!(menus(&mut app), shows("", "own"), "a first join");
        assert_eq!(dirs(&app), of("mods/y"), "a server's mod");
        app.shell.apply_systeminfo(r"\fs_game\../y");
        assert_eq!(dirs(&app), of("main"), "a server's path out of the install");
    }

    /// Its main menu up, and a profile directory that goes on drop.
    pub(crate) fn front() -> Option<(Cod4Front, Shell, tempfile::TempDir)> {
        let install = vcod_cod4::testing::cod4_install()?;
        let mut f = Cod4Front::new(install.home().clone());
        // A profile of the test's own, active, so `main` opens over no
        // profile pick and nothing is written into the install.
        let tmp = tempfile::tempdir().unwrap();
        let players = tmp.path().to_path_buf();
        std::fs::create_dir_all(players.join("players/profiles/tester")).unwrap();
        std::fs::write(players.join("players/profiles/active.txt"), "tester").unwrap();
        f.menus.front.players_root = Some(players);
        // No `servercache.dat` of the install's: its servers are not
        // pinged, and nothing is written into it.
        f.menus.browser = Browser::default();
        f.menus.browser.lan_targets.clear();
        assert!(f.load(None), "the front end's zones load");
        let mut shell = Shell::cod4();
        shell.use_stock_binds(vcod_common::game::Game::Cod4, false, false);
        f.open_main(&shell, None);
        // The fresh profile's class names.
        for line in f.menus.take_console() {
            shell.execute(&line);
        }
        Some((f, shell, tmp))
    }

    fn names(f: &Cod4Front) -> Vec<String> {
        f.texts(SIZE).into_iter().map(|(s, _)| s).collect()
    }

    const SIZE: (f32, f32) = (640.0, 480.0);

    fn click(f: &mut Cod4Front, label: &str) {
        let texts = f.texts(SIZE);
        let Some(p) = texts.iter().find(|(s, _)| s == label).map(|(_, p)| *p) else {
            panic!("no {label:?} in {:?}", names(f));
        };
        f.mouse(MenuPointer::At([p[0] + 2.0, p[1] - 4.0]), SIZE);
        f.button("MOUSE1", SIZE);
    }

    /// Clicks the middle of the open menu's first item `pick` names.
    fn click_item(f: &mut Cod4Front, pick: impl Fn(&vcod_cod4::scriptmenu::LayoutItem) -> bool) {
        let open = f.menus.open().unwrap();
        let layout = open.layout.as_ref().unwrap();
        let Some(it) = layout.items.iter().find(|it| pick(it)) else {
            panic!(
                "no such item in {}: {:?}",
                open.name,
                layout.items.iter().map(|i| &i.action).collect::<Vec<_>>()
            );
        };
        let sp = crate::hud::cod2elem::ScreenPlacement::new(SIZE.0, SIZE.1);
        let [x, y, w, h] = crate::hud::cod2elem::placed(&sp, f.menus.rect(it, layout));
        f.mouse(MenuPointer::At([x + 0.5 * w, y + 0.5 * h]), SIZE);
        f.button("MOUSE1", SIZE);
    }

    fn stack(f: &Cod4Front) -> Vec<String> {
        f.menus.drawn().iter().map(|o| o.name.clone()).collect()
    }

    /// Ten rows from `ui_mp`; the background's animated layers draw their materials.
    /// `VCOD_FRONT_PPM=<path>` saves the frame.
    #[test]
    fn cod4_front_main_menu_draws_from_ui_mp() {
        let Some((f, _, _players)) = front() else {
            return;
        };
        assert_eq!(stack(&f), ["main_text"]);
        let n = names(&f);
        for t in [
            "Join Game",
            "Start New Server",
            "Select Profile",
            "Create a Class",
            "Rank & Challenges",
            "Controls",
            "Options",
            "Mods",
            "Single Player",
            "Quit",
        ] {
            assert!(n.iter().any(|s| s == t), "{t} in {n:?}");
        }
        let quads = f.quads(SIZE);
        for m in ["animbg_back", "animbg_fogscroll", "ui_cursor"] {
            let tex = f.texture_of(m).unwrap_or_else(|| panic!("{m}"));
            assert!(quads.iter().any(|q| *q.texture == *tex), "{m} drawn");
        }
        let Some(bgra) = render(&f, (640, 384)) else {
            return;
        };
        let lum: Vec<u32> = bgra
            .chunks(4)
            .map(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]))
            .collect();
        let black = lum.iter().filter(|&&l| l < 6).count();
        let bright = lum.iter().filter(|&&l| l > 450).count();
        assert!(
            black < lum.len() / 10,
            "{black} of {} pixels black",
            lum.len()
        );
        assert!(bright > 200, "{bright} bright pixels: the rows' text");
    }

    /// Stat 260 is `feature_cac`, 2 when the rank scripts unlock it.
    #[test]
    fn cod4_front_create_a_class_unlocks_off_the_profiles_stats() {
        let Some((mut f, shell, _players)) = front() else {
            return;
        };
        click(&mut f, "Create a Class");
        assert_eq!(stack(&f), ["main_text"], "locked on a fresh profile");
        let file = f.menus.front.players_root.clone().unwrap();
        let file = file.join("players/profiles/tester/vcod_mpdata");
        let mut earned = Stats::fresh();
        earned.set(260, 2);
        earned.seal();
        std::fs::write(&file, &earned.0[..]).unwrap();
        f.open_main(&shell, None);
        assert_eq!(f.menus.stat(260), 2);
        click(&mut f, "Create a Class");
        assert_eq!(stack(&f), ["main_text", "pc_cac_popup"]);
        f.close();
        let saved = std::fs::read(&file).unwrap();
        assert_eq!(saved[4 + 260], 1);
        // Quitting at once keeps it too.
        std::fs::write(&file, &earned.0[..]).unwrap();
        f.open_main(&shell, None);
        click(&mut f, "Create a Class");
        assert_eq!(std::fs::read(&file).unwrap()[4 + 260], 2);
        Session::Cod4Menu(Box::new(f)).shutdown();
        assert_eq!(std::fs::read(&file).unwrap()[4 + 260], 1);
    }

    /// Clicks the first visible item whose action holds a command `pick` takes.
    fn pick(f: &mut Cod4Front, pick: impl Fn(&Cmd) -> bool) {
        let open = f.menus.open().unwrap();
        let layout = open.layout.as_ref().unwrap();
        let at = layout.items.iter().position(|it| {
            f.menus.item_visible(it)
                && vcod_cod4::scriptmenu::Cmd::parse(&it.action)
                    .iter()
                    .any(&pick)
        });
        let Some(at) = at else {
            panic!("no such visible item in {}", open.name);
        };
        let sp = crate::hud::cod2elem::ScreenPlacement::new(SIZE.0, SIZE.1);
        let r = f.menus.rect(&layout.items[at], layout);
        let [x, y, w, h] = crate::hud::cod2elem::placed(&sp, r);
        f.mouse(MenuPointer::At([x + 0.5 * w, y + 0.5 * h]), SIZE);
        f.button("MOUSE1", SIZE);
    }

    fn opens(menu: &'static str) -> impl Fn(&Cmd) -> bool {
        move |c| matches!(c, Cmd::Open(m) if m.eq_ignore_ascii_case(menu))
    }

    /// A `statsetusingtable` of stat `stat` off the row named `name`.
    fn sets(stat: &'static str, name: &str) -> impl Fn(&Cmd) -> bool {
        let name = name.to_string();
        move |c| {
            matches!(c, Cmd::StatSetUsingTable { index, value, .. }
                if index == stat && value.eq_ignore_ascii_case(&name))
        }
    }

    /// By its name (column 4) or, for a perk, its stat (column 1).
    fn stats_row(f: &Cod4Front, column: i32, key: &str, ret: i32) -> String {
        use vcod_cod4::menuexp::Env;
        f.menus
            .env()
            .table_lookup("mp/statstable.csv", column, key, ret)
    }

    /// The primary's and the special grenade's numbers, the perk 2's stat and name.
    struct Picks {
        primary: i32,
        perk: i32,
        perk_name: String,
        grenade: i32,
    }

    /// On a rank 3 profile, in the first custom class: the AK-47 with no attachment and no camo, a
    /// perk 2 of a fresh profile other than the class's, and the flash grenade.
    fn edit_custom_class(f: &mut Cod4Front, shell: &Shell, file: &std::path::Path) -> Picks {
        let atoi = vcod_cod4::menuexp::atoi;
        let primary = atoi(&stats_row(f, 4, "ak47", 0));
        let mut earned = Stats::fresh();
        earned.set(260, 2);
        earned.set(2301, 300);
        earned.set(3000 + primary as u16, 0x10001);
        earned.seal();
        std::fs::write(file, &earned.0[..]).unwrap();
        f.open_main(shell, None);
        click(f, "Create a Class");
        pick(f, opens("menu_cac_assault"));
        pick(f, opens("assault_popup_cac_primary"));
        pick(f, opens("assault_popup_cac_assault"));
        pick(f, sets("201", "ak47"));
        assert_eq!(stack(f).last().unwrap(), "assault_attachment_popup_assault");
        pick(f, sets("202", "none"));
        if stack(f).last().unwrap() == "assault_popup_cac_camo" {
            pick(f, sets("209", "camo_none"));
        }
        assert_eq!(stack(f).last().unwrap(), "menu_cac_assault");
        // Fresh profiles hold perk 2's 156, 160 and 167; the class has 160.
        let perk = [156, 167]
            .into_iter()
            .find(|&p| p != f.menus.stat(206))
            .unwrap();
        let perk_name = stats_row(f, 1, &perk.to_string(), 4);
        pick(f, opens("assault_popup_cac_perk2"));
        pick(f, sets("206", &perk_name));
        pick(f, opens("assault_popup_cac_extra"));
        pick(f, sets("208", "flash_grenade"));
        let grenade = atoi(&stats_row(f, 4, "flash_grenade", 0));
        assert!(f.key(KeyCode::Escape, None));
        Picks {
            primary,
            perk,
            perk_name,
            grenade,
        }
    }

    /// cod4-front-end.md 4.1: the pick clears the AK-47's `new` bit, and Esc runs `uploadstats`.
    #[test]
    fn cod4_front_create_a_class_picks_reach_the_profile() {
        let Some((mut f, shell, _players)) = front() else {
            return;
        };
        let players = f.menus.front.players_root.clone().unwrap();
        let file = players.join("players/profiles/tester/vcod_mpdata");
        let p = edit_custom_class(&mut f, &shell, &file);
        let read = |f: &Cod4Front| [201, 202, 206, 208, 209].map(|i| f.menus.stat(i));
        let want = [p.primary, 0, p.perk, p.grenade, 0];
        assert_eq!(read(&f), want);
        assert_eq!(
            f.menus.stat(3000 + p.primary),
            1,
            "the AK-47 is no longer new"
        );
        assert_eq!(f.menus.stat(p.perk), 1, "an earned perk stays earned");
        assert_eq!(stack(&f), ["main_text"]);
        f.frame(Instant::now());
        let saved = Stats(Box::new(std::fs::read(&file).unwrap().try_into().unwrap()));
        assert_eq!(
            [201, 202, 206, 208, 209].map(|i| saved.get(i).unwrap() as i32),
            want
        );
        click(&mut f, "Create a Class");
        // A fresh profile's classes took `CLASS_SLOT<n>`'s names.
        let slot = f.translate("CLASS_SLOT1");
        assert!(names(&f).contains(&slot), "{slot} in {:?}", names(&f));
        pick(&mut f, opens("menu_cac_assault"));
        // The perk's row names its string in one of its columns.
        let perk_key = (0..10)
            .map(|c| stats_row(&f, 1, &p.perk.to_string(), c))
            .find_map(|v| {
                v.trim_start_matches('@')
                    .strip_prefix("PERKS_")
                    .map(str::to_string)
            })
            .expect("the perk's string");
        let n = names(&f);
        for key in ["WEAPON_AK47".to_string(), format!("PERKS_{perk_key}")] {
            let shown = f.translate(&key);
            assert!(n.contains(&shown), "{shown} in {n:?}");
        }
    }

    /// vcod-server's `custom1`, off the stats the join sent from the profile's file.
    #[test]
    fn cod4_front_create_a_class_spawns_with_its_picks() {
        let Some((mut f, shell, _players)) = front() else {
            return;
        };
        let players = f.menus.front.players_root.clone().unwrap();
        let file = players.join("players/profiles/tester/vcod_mpdata");
        let p = edit_custom_class(&mut f, &shell, &file);
        f.close();
        let (spawned, perks, weapons) =
            crate::play::cod4::live::live_join_profile(players, "custom1,0", |s, spawned| {
                let gs = s.gamestate().unwrap();
                let names = crate::play::cod4::weapon_list(gs).to_vec();
                let ps = &s.client().snapshots.last().unwrap().ps;
                let held: Vec<String> = crate::play::cod4_input::held_weapons(ps)
                    .map(|w| names[usize::from(w) - 1].clone())
                    .collect();
                (spawned, ps.word(vcod_cod4::ps_word!("perks")), held)
            })
            .expect("the install front() found");
        assert!(spawned.ends_with("ak47_mp"), "{spawned}");
        assert!(
            weapons.iter().any(|w| w == "flash_grenade_mp"),
            "{weapons:?}"
        );
        let bit = PERK_NAMES
            .iter()
            .position(|n| *n == p.perk_name)
            .unwrap_or_else(|| panic!("{} is a perk", p.perk_name));
        assert_ne!(perks & (1 << bit), 0, "{} in {perks:#x}", p.perk_name);
    }

    /// `bg_perkNames`, the `perks` bit order (cod4-gsc.md 7.4).
    const PERK_NAMES: [&str; 20] = [
        "specialty_gpsjammer",
        "specialty_bulletaccuracy",
        "specialty_fastreload",
        "specialty_rof",
        "specialty_holdbreath",
        "specialty_bulletpenetration",
        "specialty_grenadepulldeath",
        "specialty_pistoldeath",
        "specialty_quieter",
        "specialty_parabolic",
        "specialty_longersprint",
        "specialty_detectexplosive",
        "specialty_explosivedamage",
        "specialty_exposeenemy",
        "specialty_bulletdamage",
        "specialty_extraammo",
        "specialty_twoprimaries",
        "specialty_armorvest",
        "specialty_fraggrenade",
        "specialty_specialgrenade",
    ];

    #[test]
    fn cod4_front_quit_asks_first() {
        let Some((mut f, _, _players)) = front() else {
            return;
        };
        click(&mut f, "Quit");
        assert_eq!(stack(&f), ["main_text", "quit_popmenu"]);
        assert!(
            names(&f).iter().any(|s| s == "Join Game"),
            "the menu under it draws"
        );
        click(&mut f, "No");
        assert_eq!(stack(&f), ["main_text"]);
        assert!(f.menus.take_console().is_empty());
        click(&mut f, "Quit");
        assert!(f.key(KeyCode::Escape, None));
        assert_eq!(stack(&f), ["main_text"]);
        click(&mut f, "Quit");
        click(&mut f, "Yes");
        assert_eq!(f.menus.take_console(), ["quit"]);
    }

    /// Back runs `createserver`'s `onClose`. Retail rows: `UI_OwnerDraw`, `Item_TextField_Paint`;
    /// `VCOD_FRONT_PPM=<path>` saves the frame.
    #[test]
    fn cod4_front_start_new_server_asks_for_its_server() {
        let Some((mut f, _, _players)) = front() else {
            return;
        };
        click(&mut f, "Start New Server");
        assert_eq!(stack(&f), ["createserver"]);
        let n = names(&f);
        for t in [
            "Free-for-all",
            "Ambush",
            "Backlot",
            "Crash",
            "Start",
            "Back",
        ] {
            assert!(n.iter().any(|s| s == t), "{t} in {n:?}");
        }
        // The map preview draws the picked map's level shot.
        let shot = f.menus.map_preview().and_then(|m| f.texture_of(&m));
        assert!(shot.is_some(), "the level shot loads");
        assert!(
            f.quads(SIZE)
                .iter()
                .any(|q| Some(&*q.texture) == shot.as_deref())
        );
        let (w, h) = (640u32, 480u32);
        if let Some(bgra) = render(&f, (w, h)) {
            let lit = |x0: u32, x1: u32, y0: u32, y1: u32| {
                (y0..y1)
                    .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                    .filter(|&(x, y)| {
                        bgra[((y * w + x) * 4) as usize..][..3]
                            .iter()
                            .any(|&c| c > 150)
                    })
                    .count()
            };
            // On the 640x480 grid the Game Mode row is y 34..56 and Server Name's 58..80; the
            // Password row is empty right of x 240.
            let layout = f.menus.open().unwrap().layout.as_ref().unwrap();
            let row = |d: &str| (layout.items.iter()).find(|i| i.dvar.as_deref() == Some(d));
            let y = |d: &str| row(d).unwrap().rect[1];
            let top = 62 + (y("g_password") - y("sv_hostname")) as u32;
            let (game, password) = (lit(240, 330, 38, 56), lit(240, 330, top, top + 18));
            assert!(game > 40 && password < game / 4, "{game} {password}");
        }
        assert!(values_in_their_rects(&f) >= 6);
        let gametypes = f.hud.ui_lists().unwrap().gametypes.clone();
        let a = f.hud.menu_assets().unwrap();
        let (first, second) = (
            a.translate(&gametypes[0].1).to_string(),
            a.translate(&gametypes[1].1).to_string(),
        );
        let label = baseline(&f, "Game Mode:  ");
        let at = baseline(&f, &first);
        assert!(
            (at[1] - label[1]).abs() <= 1.0,
            "{first} at {at:?}, label {label:?}"
        );
        assert!(at[0] > label[0]);
        click_item(&mut f, |it| it.owner_draw == 245);
        assert!((baseline(&f, &second)[1] - label[1]).abs() <= 1.0);
        assert!(!names(&f).contains(&first));
        // The Dedicated row steps on a click.
        click(&mut f, "Dedicated:  ");
        assert!(names(&f).iter().any(|s| s == "LAN"), "{:?}", names(&f));
        // vcod's rows.
        click(&mut f, "Fill With Bots:  ");
        click(&mut f, "Bot Skill:  ");
        for t in ["2 Players", "Hard"] {
            assert!(names(&f).iter().any(|s| s == t), "{t} in {:?}", names(&f));
        }
        let gametype = gametypes[1].0.clone();
        click(&mut f, "Backlot");
        click(&mut f, "Start");
        assert_eq!(
            f.take_requests(),
            [Request::StartServer {
                map: "mp_backlot".into(),
                gametype,
                dedicated: 1,
                // What the form shows: 1.7's registered values and the
                // startup configs' `sv_maxclients 24`.
                cvars: vec![
                    ("sv_hostname".into(), "CoD4Host".into()),
                    ("sv_maxclients".into(), "24".into()),
                    ("sv_minping".into(), "0".into()),
                    ("sv_maxping".into(), "0".into()),
                    ("sv_voice".into(), "0".into()),
                    ("g_allowvote".into(), "1".into()),
                    ("vc_bot_minplayers".into(), "2".into()),
                    ("vc_bot_skill".into(), "2".into()),
                ],
            }]
        );
        click_item(&mut f, |it| it.dvar.as_deref() == Some("sv_maxclients"));
        assert!(f.menus.editing(), "a numeric field edits");
        // The field opens on the startup configs' 24.
        while f.menus.dvar("sv_maxclients").is_some_and(|v| !v.is_empty()) {
            assert!(f.key(KeyCode::Backspace, None));
        }
        assert!(f.key(KeyCode::Digit1, Some("18a9")));
        assert!(!f.menus.editing(), "a letter ends a numeric field's edit");
        assert_eq!(f.menus.dvar("sv_maxclients").as_deref(), Some("18"));
        let label = baseline(&f, "Maximum Players:  ");
        let at = baseline(&f, "18");
        assert!(
            (at[1] - label[1]).abs() <= 1.0,
            "18 at {at:?}, label {label:?}"
        );
        assert!(values_in_their_rects(&f) >= 7);
        // The quads at `now`: the edit cursor shows in the even 256 ms steps.
        let drawn = |f: &Cod4Front, now: i32| {
            let a = f.hud.menu_assets().unwrap();
            crate::cod4_menu::paint(&f.menus, &a, SIZE, now, true).0
        };
        let blink = |f: &Cod4Front| (drawn(f, 0).len(), drawn(f, 256).len());
        for (dvar, typed) in [("sv_hostname", "my server"), ("g_password", "pw")] {
            click_item(&mut f, |it| it.dvar.as_deref() == Some(dvar));
            assert!(f.menus.editing(), "{dvar} edits");
            let (on, off) = blink(&f);
            assert_eq!(on, off + 1, "{dvar}'s cursor blinks");
            if dvar == "sv_hostname" {
                for _ in 0.."CoD4Host".len() {
                    f.key(KeyCode::Backspace, None);
                }
                assert!(f.key(KeyCode::KeyA, Some("my sevef")));
                f.key(KeyCode::Backspace, None);
                f.key(KeyCode::KeyA, Some("r"));
                for _ in 0..3 {
                    f.key(KeyCode::ArrowLeft, None);
                }
                f.key(KeyCode::Insert, None);
                assert!(f.key(KeyCode::KeyA, Some("r")), "typed at the cursor");
            } else {
                assert!(f.key(KeyCode::KeyA, Some(typed)));
            }
            assert!(f.key(KeyCode::Enter, None));
            let (on, off) = blink(&f);
            assert_eq!(on, off, "no cursor after the edit");
            assert!(!f.menus.editing());
            assert!(names(&f).iter().any(|s| s == typed), "{typed} drawn");
        }
        click(&mut f, "Start");
        let requests = f.take_requests();
        let [Request::StartServer { cvars, .. }] = requests.as_slice() else {
            panic!("Start asks for one server");
        };
        assert!(
            cvars.contains(&("sv_hostname".into(), "my server".into())),
            "{cvars:?}"
        );
        assert!(
            cvars.contains(&("g_password".into(), "pw".into())),
            "{cvars:?}"
        );
        assert!(f.key(KeyCode::Escape, None));
        assert_eq!(stack(&f), ["main_text"]);
    }

    /// `Item_Paint`'s value paints: the text's middle inside the item's rect, its start in the
    /// rect's width. Returns how many it checked.
    fn values_in_their_rects(f: &Cod4Front) -> usize {
        let open = f.menus.open().unwrap();
        let layout = open.layout.as_ref().unwrap();
        let sp = crate::hud::cod2elem::ScreenPlacement::new(SIZE.0, SIZE.1);
        let a = f.hud.menu_assets().unwrap();
        let texts = f.texts(SIZE);
        let mut checked = 0;
        for it in layout.items.iter().filter(|it| f.menus.item_visible(it)) {
            if !matches!(it.kind, 4 | 8 | 9 | 11 | 12 | 14) {
                continue;
            }
            let Some(raw) = f.menus.control_text(usize::MAX, it) else {
                continue;
            };
            let value = crate::cod4_menu::localize(&a, &raw);
            if value.is_empty() {
                continue;
            }
            let [x, y, w, h] = crate::hud::cod2elem::placed(&sp, f.menus.rect(it, layout));
            let half = 0.5 * (48.0 * it.text_scale) as i32 as f32 * sp.virtual_to_real[1];
            assert!(
                texts.iter().any(|(s, p)| *s == value
                    && (x..=x + w).contains(&p[0])
                    && (y..=y + h).contains(&(p[1] - half))),
                "{}: {value:?} for {:?} in {:?}: {texts:?}",
                open.name,
                it.dvar,
                [x, y, w, h]
            );
            checked += 1;
        }
        checked
    }

    fn baseline(f: &Cod4Front, label: &str) -> [f32; 2] {
        let texts = f.texts(SIZE);
        texts
            .iter()
            .find(|(s, _)| s == label)
            .unwrap_or_else(|| panic!("no {label:?} in {texts:?}"))
            .1
    }

    /// No expression vcod cannot evaluate. `ui_multiplayer` 1 hides single player's subtitles and crosshair rows.
    #[test]
    fn cod4_front_option_pages_draw_their_values() {
        let Some((mut f, shell, _players)) = front() else {
            return;
        };
        for (path, menu, at_least) in [
            (&["Select Profile"][..], Some("player_profile"), 0),
            (&["Rank & Challenges"], Some("menu_challenges"), 0),
            (&["Single Player"], Some("single_popmenu"), 0),
            (&["Controls"], Some("main_controls"), 0),
            (&["Options"], Some("main_options"), 0),
            (&["Options", "Graphics..."], Some("options_graphics"), 10),
            (&["Options", "Texture Settings..."], None, 1),
            (&["Options", "Sound..."], None, 1),
            (&["Options", "Game Options..."], None, 2),
            (&["Controls", "Look..."], None, 5),
            (&["Controls", "Move..."], None, 5),
            (&["Controls", "Combat..."], None, 5),
            (&["Join Game"], Some("pc_join_unranked"), 2),
        ] {
            f.open_main(&shell, None);
            for row in path {
                click(&mut f, row);
            }
            let open = f.menus.open().unwrap();
            if let Some(menu) = menu {
                assert_eq!(open.name, menu, "{path:?}");
            }
            let layout = open.layout.as_ref();
            assert!(layout.is_some(), "{path:?} evaluates");
            // `ui_mp`'s page covers the main menu; `common_mp`'s is the one a game opens
            if menu == Some("menu_challenges") {
                assert!(layout.unwrap().fullscreen, "{path:?} is ui_mp's");
            }
            assert!(!names(&f).is_empty(), "{path:?} draws");
            let n = values_in_their_rects(&f);
            assert!(n >= at_least, "{path:?}: {n}");
        }
        let label = baseline(&f, "Game Mode:  ");
        let all = baseline(&f, "All");
        assert!(all[0] > label[0] + 8.0 && (all[1] - label[1]).abs() <= 1.0);

        f.open_main(&shell, None);
        click(&mut f, "Options");
        click(&mut f, "Game Options...");
        let n = names(&f);
        assert!(n.iter().any(|s| s == "Show Blood"), "{n:?}");
        assert!(!n.iter().any(|s| s == "Enable Crosshair"), "{n:?}");
    }

    /// `options_graphics.cfg` copies `r_mode` into `ui_r_mode`, the restart popup's
    /// `options_graphics_set.cfg` back.
    #[test]
    fn cod4_graphics_page_applies_the_video_mode() {
        let Some((mut f, mut shell, _players)) = front() else {
            return;
        };
        shell.set_enum_domain(
            "r_mode",
            vec!["640x480".into(), "800x600".into(), "1920x1080".into()],
        );
        shell.set_enum_domain("r_displayRefresh", vec!["60 Hz".into(), "144 Hz".into()]);
        shell.execute("set r_mode 800x600");
        f.open_main(&shell, None);
        click(&mut f, "Options");
        click(&mut f, "Graphics...");
        assert_eq!(f.menus.dvar("ui_r_mode").as_deref(), Some("800x600"));
        let items = f
            .menus
            .open()
            .unwrap()
            .layout
            .as_ref()
            .unwrap()
            .items
            .clone();
        let greyed = |f: &Cod4Front, d: &str| {
            let it = items
                .iter()
                .find(|it| it.dvar.as_deref() == Some(d))
                .unwrap();
            f.menus.greyed(it)
        };
        for d in [
            "ui_r_mode",
            "ui_r_displayRefresh",
            "ui_r_aasamples",
            "ui_r_vsync",
            "r_specular",
            "r_glow_allowed",
            "r_dlightlimit",
            "r_lodScaleRigid",
            "r_drawWater",
            "r_dof_enable",
            "ui_zfeather",
            "ragdoll_enable",
        ] {
            assert!(!greyed(&f, d), "{d} takes keys");
        }
        assert!(greyed(&f, "r_multiGpu"), "r_multiGpu stays greyed");
        // Soften Smoke Edges copies r_zFeather in on open and back on close
        assert_eq!(f.menus.dvar("ui_zfeather").as_deref(), Some("1"));
        click_item(&mut f, |it| it.dvar.as_deref() == Some("ui_zfeather"));
        assert_eq!(f.menus.dvar("ui_zfeather").as_deref(), Some("0"));
        click_item(&mut f, |it| it.dvar.as_deref() == Some("ui_r_mode"));
        assert_eq!(f.menus.dvar("ui_r_mode").as_deref(), Some("2"));
        assert!(
            names(&f).iter().any(|s| s == "1920x1080"),
            "{:?}",
            names(&f)
        );
        let opens_popup = |it: &vcod_cod4::scriptmenu::LayoutItem| {
            vcod_cod4::scriptmenu::Cmd::parse(&it.action).iter().any(
                |c| matches!(c, vcod_cod4::scriptmenu::Cmd::Open(m) if m == "vid_restart_popmenu"),
            )
        };
        click_item(&mut f, opens_popup);
        assert_eq!(f.menus.open().unwrap().name, "vid_restart_popmenu");
        click_item(&mut f, |it| {
            vcod_cod4::scriptmenu::Cmd::parse(&it.action)
                .iter()
                .any(|c| matches!(c, vcod_cod4::scriptmenu::Cmd::Exec(l) if l == "vid_restart"))
        });
        let lines = f.menus.take_console();
        assert!(lines.contains(&"set r_mode \"2\"".to_string()), "{lines:?}");
        assert_eq!(lines.last().map(String::as_str), Some("vid_restart"));
        for l in &lines {
            shell.execute(l);
        }
        assert_eq!(shell.cvar("r_mode"), Some("1920x1080"));
        // leaving the page sets Soften Smoke Edges' No (its `onClose`)
        while stack(&f).iter().any(|m| m == "options_graphics") {
            assert!(f.key(KeyCode::Escape, None));
        }
        let lines = f.menus.take_console();
        assert!(
            lines.contains(&"set r_zfeather \"0\"".to_string()),
            "{lines:?}"
        );
        for l in &lines {
            shell.execute(l);
        }
        assert_eq!(shell.cvar("r_zFeather"), Some("0"));
    }

    /// cod4-front-end.md 9.5: Yes on the page's defaults tab.
    #[test]
    fn cod4_restore_defaults_puts_the_graphics_dvars_back() {
        use vcod_cod4::scriptmenu::{Cmd, LayoutItem};
        let Some((mut f, mut shell, _players)) = front() else {
            return;
        };
        shell.register_aa_samples();
        let runs = |it: &LayoutItem, want: &Cmd| Cmd::parse(&it.action).contains(want);
        let yes = Cmd::UiScript("setRecommended".into(), Vec::new());
        let mut restore = |shell: &mut Shell, sets: &str| {
            shell.execute(sets);
            shell.apply_latched_video();
            f.open_main(shell, None);
            click(&mut f, "Options");
            click(&mut f, "Graphics...");
            let tab = Cmd::Open("options_graphics_defaults".into());
            click_item(&mut f, |it| runs(it, &tab));
            click_item(&mut f, |it| runs(it, &yes));
            let now = stack(&f);
            let restart = now.last().is_some_and(|m| m == "vid_restart_popmenu");
            if restart {
                let restart = Cmd::Exec("vid_restart".into());
                click_item(&mut f, |it| runs(it, &restart));
            }
            for l in f.menus.take_console() {
                shell.execute(&l);
            }
            (now, f.menus.dvar("ui_r_aasamples"))
        };
        let live =
            "r_gamma 2; r_specular 0; cg_marks 0; r_picmip_manual 1; sensitivity 9; r_mode 1";
        let (now, _) = restore(&mut shell, live);
        assert_eq!(now.last().unwrap(), "options_graphics", "nothing waits");
        for (d, want) in [
            ("r_gamma", "1.0"),
            ("r_specular", "1"),
            ("cg_marks", "1"),
            ("r_picmip_manual", "0"),
            ("sensitivity", "9"),
            ("r_mode", "1"),
        ] {
            assert_eq!(shell.cvar(d), Some(want), "{d}");
        }
        let (now, shown) = restore(&mut shell, "r_aaSamples 4; r_aspectRatio standard");
        assert!(now.ends_with(&["options_graphics".into(), "vid_restart_popmenu".into()]));
        assert_eq!(shown.as_deref(), Some("1"), "on the page");
        assert_eq!(shell.cvar("r_aaSamples"), Some("4"), "until the restart");
        shell.apply_latched_video();
        assert_eq!(shell.cvar("r_aaSamples"), Some("1"));
        assert_eq!(shell.cvar("r_aspectRatio"), Some("auto"));
    }

    /// Number of Corpses is single player's (`!ui_multiplayer`) and Dual Video Cards stays greyed.
    #[test]
    fn cod4_graphics_pages_apply_the_aspect_and_the_picmip() {
        use crate::console::shell::Effect;
        let Some((mut f, mut shell, _players)) = front() else {
            return;
        };
        f.open_main(&shell, None);
        click(&mut f, "Options");
        click(&mut f, "Graphics...");
        let item = |f: &Cod4Front, d: &str| {
            let layout = f.menus.open().unwrap().layout.clone().unwrap();
            layout
                .items
                .iter()
                .find(|it| {
                    it.dvar
                        .as_deref()
                        .is_some_and(|x| x.eq_ignore_ascii_case(d))
                })
                .cloned()
                .unwrap_or_else(|| panic!("no {d} row"))
        };
        assert_eq!(f.menus.dvar("ui_r_aspectratio").as_deref(), Some("auto"));
        assert!(!f.menus.greyed(&item(&f, "ui_r_aspectratio")));
        assert!(f.menus.greyed(&item(&f, "r_multiGpu")));
        assert!(!f.menus.item_visible(&item(&f, "ai_corpsecount")));
        click_item(&mut f, |it| it.dvar.as_deref() == Some("ui_r_aspectratio"));
        assert_eq!(
            f.menus.dvar("ui_r_aspectratio").as_deref(),
            Some("standard")
        );
        click_item(&mut f, |it| {
            vcod_cod4::scriptmenu::Cmd::parse(&it.action).iter().any(
                |c| matches!(c, vcod_cod4::scriptmenu::Cmd::Open(m) if m == "vid_restart_popmenu"),
            )
        });
        click_item(&mut f, |it| {
            vcod_cod4::scriptmenu::Cmd::parse(&it.action)
                .iter()
                .any(|c| matches!(c, vcod_cod4::scriptmenu::Cmd::Exec(l) if l == "vid_restart"))
        });
        let lines = f.menus.take_console();
        assert!(
            lines.contains(&"set r_aspectratio \"standard\"".to_string()),
            "{lines:?}"
        );
        for l in &lines {
            shell.execute(l);
        }
        // latched until the restart (flags 0x21)
        assert_eq!(shell.cvar("r_aspectRatio"), Some("auto"));
        shell.apply_latched_video();
        assert_eq!(shell.cvar("r_aspectRatio"), Some("standard"));
        let aspect =
            crate::camera::cod4_aspect(shell.cvar("r_aspectRatio").unwrap(), 1920.0, 1080.0);
        assert_eq!(aspect, 4.0 / 3.0);

        // the texture page, its rows on copies of the dvars
        shell.execute("set r_picmip_manual 0; set r_texFilterAnisoMin 1");
        f.open_main(&shell, None);
        click(&mut f, "Options");
        click(&mut f, "Graphics...");
        click_item(&mut f, |it| {
            vcod_cod4::scriptmenu::Cmd::parse(&it.action).iter().any(
                |c| matches!(c, vcod_cod4::scriptmenu::Cmd::Open(m) if m == "options_graphics_texture"),
            )
        });
        assert_eq!(f.menus.open().unwrap().name, "options_graphics_texture");
        assert_eq!(f.menus.dvar("ui_r_picmip_manual").as_deref(), Some("0"));
        assert!(!f.menus.greyed(&item(&f, "ui_r_picmip_manual")));
        assert!(!f.menus.greyed(&item(&f, "r_texFilterAnisoMin")));
        let rows = ["ui_r_picmip", "ui_r_picmip_bump", "ui_r_picmip_spec"];
        // 1.7's MP rows carry no `dvarTest`: they take keys under
        // Automatic too, which `R_SetPicmip` then overrides
        for d in rows {
            assert!(!f.menus.greyed(&item(&f, d)), "{d} takes keys");
        }
        click_item(&mut f, |it| {
            it.dvar.as_deref() == Some("ui_r_picmip_manual")
        });
        assert_eq!(f.menus.dvar("ui_r_picmip_manual").as_deref(), Some("1"));
        // Extra (0) steps round to Low (3)
        click_item(&mut f, |it| it.dvar.as_deref() == Some("ui_r_picmip"));
        assert_eq!(f.menus.dvar("ui_r_picmip").as_deref(), Some("3"));
        assert_eq!(shell.cvar("r_picmip"), Some("0"), "a copy until applied");
        click_item(&mut f, |it| {
            vcod_cod4::scriptmenu::Cmd::parse(&it.action).iter().any(
                |c| matches!(c, vcod_cod4::scriptmenu::Cmd::Open(m) if m == "apply_picmip_popmenu"),
            )
        });
        assert_eq!(f.menus.open().unwrap().name, "options_graphics");
        let lines = f.menus.take_console();
        assert!(
            lines.contains(&"set r_picmip \"3\"".to_string()),
            "{lines:?}"
        );
        assert!(
            lines.contains(&"set r_picmip_manual \"1\"".to_string()),
            "{lines:?}"
        );
        assert_eq!(lines.last().map(String::as_str), Some("r_applypicmip"));
        let mut effects = Vec::new();
        for l in &lines {
            effects.extend(shell.execute(l));
        }
        assert!(effects.contains(&Effect::ApplyPicmip), "{effects:?}");
        shell.set_picmip();
        let t = crate::texture_cvars(
            &shell,
            crate::texture_settings::TextureSettings::default().filter,
        );
        assert_eq!((t.picmip, t.picmip_bump, t.picmip_spec), (3, 0, 0));
        // Automatic writes the levels back, 0 on any machine vcod runs on
        shell.execute("set r_picmip_manual 0");
        shell.set_picmip();
        assert_eq!(shell.cvar("r_picmip"), Some("0"));
        // the anisotropy slider sets its dvar, which the samplers read live
        shell.execute("set r_texFilterAnisoMin 8; set r_texFilterMipMode \"Force Trilinear\"");
        let t = crate::texture_cvars(&shell, t.filter);
        let d = t.filter.0[0].sampler("t", wgpu::AddressMode::Repeat);
        assert_eq!(d.anisotropy_clamp, 8);
        assert_eq!(d.mipmap_filter, wgpu::MipmapFilterMode::Linear);
        // a mode the player names stands over the textures' own, its default does not
        shell.execute("set r_texFilterAnisoMin 1; set r_texFilterMipMode Unchanged");
        let mips = |shell: &Shell| crate::texture_cvars(shell, t.filter).filter.0[1].mip;
        assert_eq!(mips(&shell), Some(wgpu::MipmapFilterMode::Linear));
        // Promod's texture switch, over the pair
        let key = crate::texture_mode_key(&shell).map(str::to_string);
        shell.server_set("r_texFilterDisable", "1");
        assert_ne!(crate::texture_mode_key(&shell), key, "seen live");
        assert_eq!(mips(&shell), Some(wgpu::MipmapFilterMode::Linear), "probe");
        let row = crate::texture_cvars(&shell, t.filter).filter.0[0];
        let d = row.sampler("t", wgpu::AddressMode::Repeat);
        assert_eq!(d.min_filter, wgpu::FilterMode::Nearest);
        assert_eq!((row.mip, d.anisotropy_clamp), (None, 1));
        shell.server_set("r_texFilterDisable", "0");
        shell.execute("set r_textureMode GL_LINEAR");
        assert_eq!(mips(&shell), None);
    }

    #[test]
    fn cod4_front_mods_lists_the_mods_directory() {
        let Some((mut f, _, _players)) = front() else {
            return;
        };
        let mods = crate::play::cod4_menus::front::mod_list(&f.home);
        click(&mut f, "Mods");
        assert_eq!(stack(&f).last().map(String::as_str), Some("mods_menu"));
        let n = names(&f);
        for (_, desc) in &mods {
            assert!(n.contains(desc), "{desc} in {n:?}");
        }
        if let Some((dir, desc)) = mods.first() {
            click(&mut f, desc);
            click(&mut f, "Launch");
            assert_eq!(
                f.take_requests(),
                [Request::RunMod(Some(format!("mods/{dir}")))]
            );
        }
        assert!(f.key(KeyCode::Escape, None));
        assert_eq!(stack(&f), ["main_text"]);
    }

    /// The server's notice is titled so.
    #[test]
    fn cod4_front_error_popup_says_why() {
        let Some((mut f, shell, _players)) = front() else {
            return;
        };
        f.open_main(&shell, Some(("Server disconnected", true)));
        assert_eq!(stack(&f).last().map(String::as_str), Some("error_popmenu"));
        let n = names(&f);
        assert!(n.iter().any(|s| s == "Server disconnected"), "{n:?}");
        assert!(n.iter().any(|s| s == "NOTICE" || s == "Notice"), "{n:?}");
        assert!(f.key(KeyCode::Escape, None));
        assert_eq!(stack(&f), ["main_text"]);
        assert_eq!(
            f.menus.ui.dvars.get("com_errormessage").map(String::as_str),
            Some("")
        );
    }

    #[test]
    fn cod4_front_popup_of_a_failure_keeps_the_menu_under_it() {
        let Some((mut f, _, _players)) = front() else {
            return;
        };
        let gs = Gamestate::default();
        f.menus.open_by_name("pc_join_unranked", &gs);
        let under = stack(&f);
        assert!(f.tell("no list"));
        assert!(!f.tell("another"), "one at a time");
        assert_eq!(stack(&f).last().map(String::as_str), Some("error_popmenu"));
        assert!(f.key(KeyCode::Escape, None));
        assert_eq!(stack(&f), under);
    }

    /// Headless, off the install's search path: the frame's BGRA bytes, after asserting no
    /// validation error. `None` with no adapter.
    fn render(f: &Cod4Front, (w, h): (u32, u32)) -> Option<Vec<u8>> {
        use crate::renderer::{Frame, Renderer};
        let fs = cod4_fly::open_fs(&f.home, None, None).unwrap();
        let (mut r, errors) = Renderer::headless_sized(&fs, false, 1, (w, h))?;
        r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
        r.set_hud_quads(&fs, f.quads((w as f32, h as f32)), 0.0);
        r.render(
            Frame::new(Vec3::ZERO, (0.0, 0.0), 80.0, r.aspect(), 0.0),
            None,
        );
        let (_, _, bgra) = r.read_offscreen().unwrap();
        assert!(
            errors.lock().unwrap().is_empty(),
            "{:?}",
            errors.lock().unwrap()
        );
        if let Ok(path) = std::env::var("VCOD_FRONT_PPM") {
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            ppm.extend(bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0]]));
            std::fs::write(path, ppm).unwrap();
        }
        Some(bgra)
    }

    fn click_at(f: &mut Cod4Front, p: [f32; 2]) {
        f.mouse(MenuPointer::At(p), SIZE);
        f.button("MOUSE1", SIZE);
    }

    /// 5 s on the [`TestServer`](crate::play::cod4_menus::browser::TestServer)'s clock. Sleeps
    /// first: a reply in the broadcast's own millisecond pings 0, which the list hides.
    fn frames_until(f: &mut Cod4Front, done: impl Fn(&Cod4Front) -> bool) -> bool {
        use crate::harness::{clk_now, clk_sleep};
        let t0 = clk_now();
        while clk_now() - t0 < std::time::Duration::from_secs(5) {
            clk_sleep(std::time::Duration::from_millis(16));
            assert!(f.frame(clk_now()).is_none());
            if done(f) {
                return true;
            }
        }
        false
    }

    /// With the source stepped to Local, whose broadcast goes to `server`.
    fn join_game_lists(f: &mut Cod4Front, server: std::net::SocketAddrV4) {
        f.menus.browser.lan_targets = vec![server];
        click(f, "Join Game");
        assert_eq!(f.menus.open().unwrap().name, "pc_join_unranked");
        // Internet is 1.7's default source; nothing asks the master until
        // its Refresh List.
        assert_eq!(f.menus.dvar("ui_netSource").as_deref(), Some("1"));
        assert!(!f.menus.browser.refreshing && !f.menus.browser.waiting_master());
        // Internet -> Favorites -> Local.
        for _ in 0..2 {
            let t = f.texts(SIZE);
            let p = t.iter().find(|(s, _)| s.starts_with("Source")).unwrap().1;
            click_at(f, [p[0] + 2.0, p[1] - 4.0]);
        }
        assert_eq!(f.menus.dvar("ui_netSource").as_deref(), Some("0"));
        assert!(
            frames_until(f, |f| !f.menus.shown_servers().is_empty()
                && !f.menus.browser.refreshing),
            "Local found no server"
        );
        assert_eq!(f.menus.shown_servers()[0].rec.addr, server);
    }

    /// The join runs behind the connect screen (`cod4_loading::Loader`) with the password in the
    /// userinfo; the server's `w` drops the session. `VCOD_FRONT_PPM=<path>` saves the row's frame.
    #[test]
    fn cod4_front_join_game_joins_a_lan_server_and_drops_back_to_the_menu() {
        use crate::harness::{clk_now, clk_sleep};
        use std::time::Duration;
        let Some((mut f, shell, _players)) = front() else {
            return;
        };
        let _level = crate::harness::level_load();
        let Some(server) = crate::play::cod4_menus::browser::TestServer::start("secret") else {
            return;
        };
        join_game_lists(&mut f, server.addr);
        // What the HUD pass gets: the row's host name and its icon.
        assert!(names(&f).iter().any(|s| s == "^1vcod ^7browser"));
        let icon = f.texture_of("server_hardware_linux_dedicated").unwrap();
        assert!(f.quads(SIZE).iter().any(|q| *q.texture == *icon));
        let (w, h) = (640u32, 480u32);
        if let Some(bgra) = render(&f, (w, h)) {
            let lit = |x0: u32, x1: u32, y0: u32, y1: u32| {
                (y0..y1)
                    .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                    .filter(|&(x, y)| {
                        bgra[((y * w + x) * 4) as usize..][..3]
                            .iter()
                            .any(|&c| c > 96)
                    })
                    .count()
            };
            // The first row: y 81..97 on the 640x480 grid; the host name from
            // x 52, the hardware icon in x 27..43.
            let (text, icon, below) = (
                lit(52, 250, 81, 97),
                lit(27, 43, 81, 97),
                lit(52, 250, 120, 136),
            );
            assert!(
                text > 40 && icon > 10 && below < text / 4,
                "{text} {icon} {below}"
            );
        }
        click_at(&mut f, [100.0, 89.0]);
        click(&mut f, "Password");
        assert_eq!(f.menus.open().unwrap().name, "password_popmenu");
        assert!(f.key(KeyCode::KeyS, Some("secrex")));
        assert!(f.key(KeyCode::Backspace, None));
        assert!(f.key(KeyCode::KeyT, Some("t")));
        assert!(f.key(KeyCode::Enter, None));
        assert_eq!(f.menus.open().unwrap().name, "pc_join_unranked");
        click(&mut f, "Join Server");
        let join = f.frame(clk_now()).expect("Join Server asks for a join");
        assert_eq!((join.addr, join.password.as_str()), (server.addr, "secret"));

        let mut loader = Loader::start(JoinArgs {
            addr: std::net::SocketAddr::V4(join.addr),
            info: vcod_common::net::Userinfo {
                name: "frontjoin".into(),
                password: join.password,
                ..Default::default()
            },
            join: crate::play::cod4_menus::Join::default(),
            home: f.home.clone(),
            allow_download: false,
            www_download: false,
            max_packets: vcod_cod4::net::conn::MAX_PACKETS,
        });
        // The join's worker moves the clock; this thread waits off it.
        let t0 = clk_now();
        let joined = loop {
            assert!(clk_now() - t0 < Duration::from_secs(60), "no join");
            if let Some(j) = loader.poll() {
                break j;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut s = joined
            .expect("the join with the password lands in the game")
            .session;
        assert_eq!(s.map_name().as_deref(), Some("mp_crash"));
        server.command("w \"EXE_SERVERQUIT\"");
        // The `w` rides the next snapshot: five seconds of the server's
        // snapshots (20 a second).
        let (sent, snaps) = (clk_now(), s.client().total_snapshots());
        let why = loop {
            assert!(
                s.client().total_snapshots() < snaps + 100
                    && clk_now() - sent < Duration::from_secs(60),
                "no drop"
            );
            s.step((clk_now() - t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            if let Some(why) = s.take_dropped() {
                break why;
            }
            clk_sleep(Duration::from_millis(16));
        };
        let why = crate::play::cod4::localize_drop(&why, f.home.install());
        f.open_main(&shell, Some((&why, true)));
        assert_eq!(stack(&f).last().map(String::as_str), Some("error_popmenu"));
        assert!(names(&f).contains(&why), "{why:?} in {:?}", names(&f));
    }

    /// The connect screen draws from the first frame, with the zones the menu holds.
    #[test]
    fn cod4_connect_starts_from_the_viewer_and_the_menu() {
        use crate::tests::bare_app;
        use vcod_common::game::Game;
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = silent.local_addr().unwrap().to_string();
        let mut app = bare_app(Game::Cod4);
        app.mode = Mode::Fly(crate::camera::FlyCamera::new(glam::Vec3::ZERO, 0.0));
        app.connect(addr.clone());
        assert!(app.cod4_loading.is_some(), "a join from the viewer");
        assert!(matches!(app.mode, Mode::Idle), "the viewer's map ended");
        assert!(app.cancel_cod4_join());
        assert!(matches!(app.session, Session::Cod4Menu(_)), "Esc: the menu");

        let Some((f, _, _players)) = front() else {
            return;
        };
        let mut app = bare_app(Game::Cod4);
        app.session = Session::Cod4Menu(Box::new(f));
        app.connect(addr);
        let l = app.cod4_loading.as_mut().expect("a join");
        let quads = l.quads(app.session.cod4_front_hud(), (1280.0, 960.0), 0);
        assert!(!quads.is_empty(), "the first frame");
    }

    /// The code zones' `mouse_over`, `mouse_click` and `music_mainmenu_mp`.
    #[test]
    fn cod4_front_plays_its_menu_sounds_and_music() {
        let Some((mut f, _, _players)) = front() else {
            return;
        };
        let set = f.sounds_to_install().expect("the front end's sounds load");
        assert!(f.sounds_to_install().is_none(), "installed once");
        assert_eq!(f.menus.music(), Some("music_mainmenu_mp"));
        f.take_sounds();
        click(&mut f, "Quit");
        assert!(f.take_sounds().iter().any(|s| s == "mouse_click"));
        let mut fs = cod4_fly::open_fs(&f.home, None, None).unwrap();
        for (path, wav) in crate::cod4_audio::overlay_files(&set) {
            fs.overlay(&path, wav);
        }
        let opts = crate::audio::AudioOpts {
            enabled: false,
            volume: 1.0,
            rate: 0,
        };
        let table = crate::cod4_audio::table(&set);
        // Each alias's file is on the search path or its overlay.
        for alias in ["mouse_over", "mouse_click", "music_mainmenu_mp"] {
            let rows = table.get(alias).unwrap_or_else(|| panic!("{alias}"));
            for r in rows {
                let path = crate::audio::bank::sound_path(&r.file);
                assert!(fs.read(&path).is_some(), "{alias}: {path}");
            }
        }
        let mut a = crate::audio::AudioSystem::with_aliases(opts, Default::default());
        a.set_cod4_aliases(table);
        for alias in ["mouse_over", "mouse_click"] {
            assert!(a.play_local(&fs, alias).is_some(), "{alias}");
        }
        a.music_play(&fs, "music_mainmenu_mp");
        assert_eq!(a.stats().misses, 0);
    }

    /// `cdkey_menu` (cod4-front-end.md 7).
    #[test]
    fn cod4_front_cd_key_menu_verifies_the_key() {
        let Some((mut f, _shell, _players)) = front() else {
            return;
        };
        let gs = f.gs.clone();
        f.menus.open_by_name("cdkey_menu", &gs);
        assert_eq!(stack(&f).last().map(String::as_str), Some("cdkey_menu"));
        assert_eq!(f.menus.dvar("cdkey1").as_deref(), Some(""));
        for (i, part) in ["abcd", "2345", "efgh", "6789", "0882"].iter().enumerate() {
            let dvar = format!("cdkey{}", i + 1);
            click_item(&mut f, |it| {
                it.dvar
                    .as_deref()
                    .is_some_and(|d| d.eq_ignore_ascii_case(&dvar))
            });
            assert!(f.menus.editing(), "{dvar} takes the keys");
            assert!(f.key(KeyCode::KeyA, Some(part)), "{part}");
        }
        assert_eq!(f.menus.dvar("cdkey1").as_deref(), Some("ABCD"));
        assert_eq!(f.menus.dvar("cdkey5").as_deref(), Some("0882"));
        // the check's `onAccept` runs `verifyCDKey`
        assert!(f.key(KeyCode::Enter, None));
        let valid = f.menus.dvar("ui_cdkeyvalid").unwrap_or_default();
        assert!(valid.to_ascii_lowercase().contains("valid"), "{valid}");
        assert!(!valid.to_ascii_lowercase().contains("not"), "{valid}");
        let (key, check) =
            vcod_common::net::cdkey::menu_key(vcod_common::net::cdkey::KeyGame::Cod4);
        assert_eq!((key.as_str(), check.as_str()), ("ABCD2345EFGH6789", "0882"));
        f.menus.open_by_name("cdkey_menu", &gs);
        assert_eq!(f.menus.dvar("cdkey3").as_deref(), Some("EFGH"));
        vcod_common::net::cdkey::forget(vcod_common::net::cdkey::KeyGame::Cod4);
    }

    /// Clicks the open menu's item whose action runs `uiScript <script>`.
    fn click_script(f: &mut Cod4Front, script: &str) {
        use vcod_cod4::scriptmenu::Cmd;
        click_item(f, |it| {
            vcod_cod4::scriptmenu::Cmd::parse(&it.action)
                .iter()
                .any(|c| matches!(c, Cmd::UiScript(n, _) if n.eq_ignore_ascii_case(script)))
        });
    }

    /// cod4-front-end.md 3: with no profile `main` opens the pick and its create popup.
    #[test]
    fn cod4_front_profiles_are_created_loaded_and_deleted() {
        let Some((mut f, shell, _players)) = front() else {
            return;
        };
        let players = tempfile::tempdir().unwrap();
        let profiles = players.path().join("players/profiles");
        f.menus.front.players_root = Some(players.path().to_path_buf());
        f.menus.ui.dvars.remove("com_playerprofile");
        f.open_main(&shell, None);
        assert_eq!(
            stack(&f),
            ["player_profile", "profile_create_popmenu"],
            "no profile: the pick (which closes `main_text`) and its create popup"
        );
        assert!(f.menus.editing(), "the name field takes the keys");
        f.key(KeyCode::Escape, None);
        assert!(!f.menus.editing());
        assert_eq!(stack(&f).len(), 2, "Escape ends the edit alone");
        f.key(KeyCode::Enter, None);
        assert!(f.menus.editing(), "Enter edits the focused field");
        assert!(f.key(KeyCode::KeyA, Some("Alpha")));
        // The field's `onAccept`: `createPlayerProfile`, `close self`.
        assert!(f.key(KeyCode::Enter, None));
        assert!(profiles.join("Alpha").is_dir(), "the profile's directory");
        assert_eq!(stack(&f), ["player_profile"]);
        assert_eq!(f.menus.dvar("ui_playerProfileCount").as_deref(), Some("1"));
        assert_eq!(
            f.menus.dvar("ui_playerProfileSelected").as_deref(),
            Some("Alpha")
        );
        assert!(names(&f).iter().any(|s| s == "Alpha"), "listed");
        // A second profile of the same name, in any case, is refused.
        click(&mut f, "New");
        assert!(f.key(KeyCode::KeyA, Some("alpha")));
        // The field's `onAccept`: `createPlayerProfile`, `close self`.
        assert!(f.key(KeyCode::Enter, None));
        assert_eq!(
            stack(&f).last().map(String::as_str),
            Some("profile_exists_popmenu")
        );
        assert!(f.key(KeyCode::Escape, None));
        assert_eq!(stack(&f), ["player_profile"]);
        click_script(&mut f, "loadPlayerProfile");
        assert_eq!(f.take_requests(), [Request::LoadProfile("Alpha".into())]);
        assert_eq!(f.menus.dvar("com_playerProfile").as_deref(), Some("Alpha"));
        assert_eq!(stack(&f), ["main_text"]);
        // Delete it from Select Profile.
        click(&mut f, "Select Profile");
        assert_eq!(stack(&f), ["player_profile"]);
        click(&mut f, "Delete");
        assert_eq!(
            stack(&f).last().map(String::as_str),
            Some("profile_del_sure_popmenu")
        );
        click_script(&mut f, "deletePlayerProfile");
        assert!(!profiles.join("Alpha").exists(), "the directory goes");
        assert_eq!(f.take_requests(), [Request::ProfileDeleted("Alpha".into())]);
        assert_eq!(f.menus.dvar("com_playerProfile").as_deref(), Some(""));
        assert_eq!(f.menus.dvar("ui_playerProfileCount").as_deref(), Some("0"));
        assert_eq!(
            stack(&f).last().map(String::as_str),
            Some("profile_must_create_popmenu"),
            "{:?}",
            stack(&f)
        );
    }

    /// A profile with 1.7's `config_mp.cfg` runs it.
    #[test]
    fn cod4_profile_change_writes_active_and_the_config() {
        let root = tempfile::tempdir().unwrap();
        let profiles = root.path().join("players/profiles");
        std::fs::create_dir_all(profiles.join("Fresh")).unwrap();
        std::fs::create_dir_all(profiles.join("Retail")).unwrap();
        std::fs::write(
            profiles.join("Retail/config_mp.cfg"),
            "seta name \"Old Hand\"\nseta sensitivity \"7\"\n",
        )
        .unwrap();
        let mut shell = Shell::cod4();
        let mut config = ConfigFile::new(root.path().join("vcod_mp.cfg"));
        let home = Home::new(root.path(), None);
        let fs = Pk3Fs::empty();
        let change = |name: &str, shell: &mut Shell, config: &mut ConfigFile| {
            change_profile(&home, "main", &fs, name, shell, config)
        };
        change("Fresh", &mut shell, &mut config).unwrap();
        assert_eq!(
            config.path(),
            profiles.join("Fresh").join(crate::CONFIG_FILE)
        );
        assert_eq!(
            std::fs::read_to_string(profiles.join("active.txt")).unwrap(),
            "Fresh"
        );
        assert_eq!(shell.cvar("name"), Some("Fresh"));
        assert!(
            std::fs::read_to_string(config.path())
                .unwrap()
                .contains("Fresh")
        );
        // A change not yet written goes into the profile it was made in.
        shell.execute("seta sensitivity 3");
        config.mark();
        change("retail", &mut shell, &mut config).unwrap();
        let fresh = std::fs::read_to_string(profiles.join("Fresh").join(crate::CONFIG_FILE));
        assert!(fresh.unwrap().contains("seta sensitivity \"3\""));
        assert_eq!(
            config.path(),
            profiles.join("Retail").join(crate::CONFIG_FILE)
        );
        assert_eq!(shell.cvar("name"), Some("Old Hand"));
        assert_eq!(shell.cvar("sensitivity"), Some("7"));
        assert!(change("gone", &mut shell, &mut config).is_none());
    }

    /// `config_mp.cfg`'s bytes run as Latin-1.
    #[test]
    fn cod4_profile_change_runs_a_config_that_is_not_utf8() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("players/profiles/Retail");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config_mp.cfg"), b"seta name \"J\xf6rg\"\n").unwrap();
        let mut shell = Shell::cod4();
        let mut config = ConfigFile::new(root.path().join("vcod_mp.cfg"));
        let home = Home::new(root.path(), None);
        let fs = Pk3Fs::empty();
        change_profile(&home, "main", &fs, "Retail", &mut shell, &mut config).unwrap();
        assert_eq!(shell.cvar("name"), Some("J\u{f6}rg"));
        let vcod = std::fs::read_to_string(dir.join(crate::CONFIG_FILE)).unwrap();
        assert!(vcod.contains("seta name \"J\u{f6}rg\""), "{vcod}");
    }

    /// `iw3mp.exe` 0x4fad7e, 0x4ff130: `default_mp.cfg` and `language.cfg` run before the profile's
    /// config, whose `exec`s find what the start's do (cod4-front-end.md 3).
    #[test]
    fn cod4_profile_change_resets_then_runs_the_default_configs() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("players/profiles/Retail");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config_mp.cfg"),
            "unbindall\nbind w \"+forward\"\nseta name \"Old Hand\"\nseta m_pitch \"0.03\"\n\
             exec gone.cfg\nexec extra.cfg\nexec mine\nexec ../../../secret.cfg\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.path().join("main")).unwrap();
        for (file, text) in [
            ("players/profiles/Retail/extra.cfg", "seta m_yaw 0.05"),
            ("main/mine.cfg", "seta rate 9000"),
            ("secret.cfg", "seta rate 1000"),
        ] {
            std::fs::write(root.path().join(file), text).unwrap();
        }
        let mut shell = Shell::cod4();
        shell.execute("seta sensitivity 9; seta cl_run 0");
        let mut fs = Pk3Fs::empty();
        let default = b"set ui_buildLocation -60 460\nseta m_pitch 0.022\nseta cl_run 1\n";
        fs.overlay("default_mp.cfg", default.to_vec());
        fs.overlay("language.cfg", b"seta cl_run 0\n".to_vec());
        let home = Home::new(root.path(), None);
        let mut config = ConfigFile::new(root.path().join("vcod_mp.cfg"));
        change_profile(&home, "main", &fs, "Retail", &mut shell, &mut config).unwrap();
        assert_eq!(shell.cvar("sensitivity"), Some("5"), "back to its default");
        assert_eq!(shell.cvar("cl_run"), Some("0"), "language.cfg's");
        assert_eq!(shell.cvar("ui_buildLocation"), Some("-60 460"));
        assert_eq!(shell.cvar("m_pitch"), Some("0.03"), "the profile's");
        assert_eq!(shell.cvar("name"), Some("Old Hand"));
        assert_eq!(shell.cvar("m_yaw"), Some("0.05"), "beside the config");
        assert_eq!(
            shell.cvar("rate"),
            Some("9000"),
            "main/'s after a missing one, none above it"
        );
    }
}
