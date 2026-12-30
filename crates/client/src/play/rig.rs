//! The client the soaks, the CoD2 census (`vcod::tools`) and the live gates play through: a joined
//! session, its loaded level, a headless renderer and the app's frame (`session::run_frame`).

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anyhow::Context;
use glam::Vec3;
use vcod_common::game::Game;
use vcod_common::game_dir::Home;
use vcod_common::localize::Localized;
use vcod_common::mapworld::MapWorld;
use vcod_common::pk3::Pk3Fs;

use super::cod4_menus::DEFAULT_CLASS;
use super::input::Action;
use crate::audio::{AudioOpts, AudioSystem, bank};
use crate::camera::FlyCamera;
use crate::cod2_client::Cod2Client;
use crate::cod4_client::Cod4Client;
use crate::console::shell::{Effect, Shell};
use crate::frontend::{Ui, UiEffect};
use crate::fx::sim::FxSystem;
use crate::harness::{clk_now, clk_sleep, since};
use crate::renderer::{CullMode, Frame, Renderer, VmDraw, headless::Errors};
use crate::session::{ClientFrame, Session, run_frame};

/// The client and what it draws and plays through, joined and loaded.
pub(crate) struct Rig {
    /// CoD2's or CoD4's.
    pub(crate) sess: Session,
    pub(crate) fs: Pk3Fs,
    home: Home,
    pub(crate) r: Renderer,
    pub(crate) errors: Errors,
    pub(crate) shell: Shell,
    localized: Localized,
    ui: Ui,
    pub(crate) audio: AudioSystem,
    pub(crate) fx: FxSystem,
    pub(crate) cam: FlyCamera,
    /// The front end's effects, dropped.
    pending: Vec<UiEffect>,
    /// When the menu now up came up.
    menu_since: Option<Instant>,
    start: Instant,
    last: Instant,
    /// The last frame's seconds since the rig was ready.
    pub(crate) time: f64,
    /// The last frame's CPU side in ms by part.
    pub(crate) parts: Vec<(&'static str, f32)>,
    /// The last frame's 2D images, the lowest first.
    #[cfg(test)]
    pub(crate) hud: Vec<std::sync::Arc<str>>,
    #[cfg(test)]
    fov_x: f32,
    #[cfg(test)]
    pub(crate) bsp: MapWorld,
}

/// How a CoD4 rig joins and what it draws into.
pub(crate) struct Cod4Opts {
    pub(crate) team: &'static str,
    pub(crate) class: &'static str,
    /// The level loads once we spawned, else behind the gamestate as the app's does.
    pub(crate) spawned: bool,
    pub(crate) samples: u32,
    pub(crate) size: (u32, u32),
}

/// Either team, drawn small.
pub(crate) const SOAKER: Cod4Opts = Cod4Opts {
    team: "autoassign",
    class: DEFAULT_CLASS,
    spawned: false,
    samples: 1,
    size: SIZE,
};

pub(crate) const SIZE: (u32, u32) = (320, 240);

impl Rig {
    /// Joins `addr` through the stock menus and loads `map`. Waits on the thread's `sim` clock
    /// under `run_held`, else the wall.
    pub(crate) fn cod4(
        root: &std::path::Path,
        map: &str,
        addr: SocketAddr,
        opts: &Cod4Opts,
    ) -> anyhow::Result<Rig> {
        use super::cod4::{Cod4Session, Connect};
        let join = super::cod4_menus::Join {
            team: Some(opts.team.into()),
            class: Some(opts.class.into()),
        };
        let mut s = Cod4Session::connect(addr, Connect::new("rig", join))?;
        let t0 = clk_now();
        let joined = |s: &Cod4Session| match opts.spawned {
            true => s.spawn().is_some(),
            false => s.gamestate().is_some(),
        };
        while !joined(&s) && since(t0) < Duration::from_secs(90) {
            s.step(since(t0).as_secs_f64() * 1000.0)?;
            s.take_commands();
            clk_sleep(Duration::from_millis(16));
        }
        anyhow::ensure!(joined(&s), "no gamestate, or never spawned");
        let home = Home::from(root);
        let mut m = crate::cod4_fly::load(&home, None, map, &s.entity_assets())?;
        let mut fs = crate::cod4_fly::open_fs(&home, None, Some(map))?;
        for (p, w) in std::mem::take(&mut m.sound_files) {
            fs.overlay(&p, w);
        }
        let mut gpu = headless(&fs, opts.samples, opts.size)?;
        gpu.0.set_material_lib(m.materials);
        let sess = Session::Cod4(Box::new(Cod4Client::new(s, m.level)));
        let mut shell = Shell::cod4();
        shell.use_stock_binds(Game::Cod4, false, false);
        let mut rig = Rig::new(sess, fs, home, gpu, shell, map, m.bsp)?;
        rig.prewarm();
        Ok(rig)
    }

    /// Joins `addr` as `--connect --game cod2 --team autoassign` does and loads `map` with the
    /// session on its pump, drawn at `size`.
    pub(crate) fn cod2(map: &str, addr: SocketAddr, size: (u32, u32)) -> anyhow::Result<Rig> {
        use super::cod2::{Cod2Session, ConnectOpts, Join};
        let fs = vcod_common::testing::cod2_fs().context("COD2_DIR")?;
        let home = vcod_common::testing::home_of(&fs);
        let mut shell = Shell::new();
        shell.use_cod2_cvars();
        shell.use_stock_binds(Game::Cod2, false, false);
        shell.apply_latched();
        shell.execute("set name soaker");
        let opts = ConnectOpts {
            home: None,
            ..crate::cod2_front::connect_opts(&shell, &home)
        };
        let mut s = Cod2Session::connect(&addr.to_string(), &opts, Duration::from_secs(60))?;
        s.join = Some(Join {
            team: "autoassign".into(),
            weapon: None,
        });
        let named = s.map_name().unwrap_or_default().to_string();
        anyhow::ensure!(named == map, "the gamestate is for {named:?}");
        let pump = Box::new(s).pump();
        let path = format!("maps/mp/{map}.d3dbsp");
        let data = fs.read(&path).context("no .d3dbsp")?;
        let (file, bsp) = crate::cod2_front::parse_map(&data, &path)?;
        let outdoor = crate::cod2_front::outdoor_source(map, &file, &bsp);
        let gpu = headless(&fs, 1, size)?;
        let sess = Session::Cod2(Box::new(Cod2Client::new(Some(pump))));
        let (origin, yaw) = vcod_common::bsp::find_spawn(&bsp.entities).unwrap_or_default();
        let mut rig = Rig::new(sess, fs, home, gpu, shell, map, bsp)?;
        rig.r.set_outdoor_source(outdoor);
        rig.cam = FlyCamera::new(Vec3::from(origin) + Vec3::Z * 60.0, yaw);
        Ok(rig)
    }

    fn new(
        sess: Session,
        fs: Pk3Fs,
        home: Home,
        (mut r, errors): (Renderer, Errors),
        shell: Shell,
        map: &str,
        bsp: MapWorld,
    ) -> anyhow::Result<Rig> {
        r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
        r.load_world(&bsp, &fs)?;
        let opts = AudioOpts {
            enabled: false,
            volume: shell.cvar_f32("mss_volume"),
            rate: bank::mixer_rate(shell.cvar_i32("mss_khz")),
        };
        let (ui, mut audio) = match fs.game() {
            Game::Cod4 => (
                Ui::without_menus(&fs),
                AudioSystem::with_aliases(&fs, opts, Default::default()),
            ),
            _ => (
                Ui::new(&fs, shell.cvar("cl_language").unwrap_or("")),
                AudioSystem::new(&fs, opts),
            ),
        };
        audio.on_gamestate(map);
        // the sounds start, play out and reap as on a device
        audio.mock_mixer();
        let start = clk_now();
        Ok(Rig {
            sess,
            localized: Localized::load(&fs, "english"),
            fs,
            home,
            r,
            errors,
            shell,
            ui,
            audio,
            fx: FxSystem::new(),
            cam: FlyCamera::new(Vec3::ZERO, 0.0),
            pending: Vec::new(),
            menu_since: None,
            start,
            last: start,
            time: 0.0,
            parts: Vec::new(),
            #[cfg(test)]
            hud: Vec::new(),
            #[cfg(test)]
            fov_x: 0.0,
            #[cfg(test)]
            bsp,
        })
    }

    /// The level's first-use builds behind the load (`App::cod4_prewarm`).
    fn prewarm(&mut self) {
        let Session::Cod4(c) = &mut self.sess else {
            return;
        };
        c.prewarm(&mut ClientFrame {
            fs: &self.fs,
            home: &self.home,
            shell: &self.shell,
            localized: &self.localized,
            audio: &mut self.audio,
            fx: &mut self.fx,
            ui: &self.ui,
            r: &mut self.r,
            console_open: false,
            time: self.time,
            dt: 0.0,
        });
    }

    /// What `App::redraw_frame` does ahead of the mode's frame: `Err` is a drop. A CoD4 map change
    /// loads as in `App::cod4_level`; a CoD2 server's next map is not loaded.
    fn ahead(&mut self) -> anyhow::Result<()> {
        if let Some(new) = self.sess.take_level_change()? {
            log::warn!("rig: the client changed map to {new}");
        }
        self.sess
            .script_menus(&mut self.ui, &self.fs, &mut self.shell, &mut self.pending);
        self.pending.clear();
        if let Some(c) = self.sess.cod4_mut()
            && let Some(map) = c.session.take_map_change()
        {
            self.audio.stop_all();
            c.start_map_load(&self.home, map);
        }
        if let Some(c) = self.sess.cod4_mut()
            && let Some(done) = c.take_map_load()
        {
            done?.enter(c, &mut self.fs, Some(&mut self.r), &mut self.fx)?;
            self.prewarm();
        }
        if let Some(c) = self.sess.cod4_mut() {
            if let Some(why) = c.session.take_dropped() {
                anyhow::bail!("dropped: {why}");
            }
            c.take_server_dvars(&mut self.shell);
        }
        Ok(())
    }

    /// One frame of the app but for its draw, which is the caller's: `Err` when the server dropped
    /// us. The time is the thread's `sim` clock's under `run_held`, else the wall's.
    pub(crate) fn frame(&mut self) -> anyhow::Result<(Frame, Option<VmDraw>)> {
        let now = clk_now();
        let dt = now.saturating_duration_since(self.last).as_secs_f32();
        self.last = now;
        self.time = now.saturating_duration_since(self.start).as_secs_f64();
        self.ahead()?;
        self.audio.pump_mixer(f64::from(dt));
        let mut lap_at = Instant::now();
        let parts = &mut self.parts;
        parts.clear();
        let mut lap = |part| {
            let t = Instant::now();
            parts.push((part, t.duration_since(lap_at).as_secs_f32() * 1000.0));
            lap_at = t;
        };
        let mut quads = Vec::new();
        let mut cx = ClientFrame {
            fs: &self.fs,
            home: &self.home,
            shell: &self.shell,
            localized: &self.localized,
            audio: &mut self.audio,
            fx: &mut self.fx,
            ui: &self.ui,
            r: &mut self.r,
            console_open: false,
            time: self.time,
            dt: dt.min(0.1),
        };
        let out = run_frame(
            &mut self.sess,
            &mut cx,
            &mut self.cam,
            &Default::default(),
            CullMode::On,
            &mut quads,
            &mut lap,
        );
        if self.ui.active() {
            let (w, h) = self.r.screen_size();
            self.ui.frame(now, &self.shell);
            self.ui.set_screen(w, h);
            quads.extend(self.ui.build(w, h, &self.localized, &self.shell));
        }
        #[cfg(test)]
        {
            self.hud = quads.iter().map(|q| q.texture.clone()).collect();
            self.fov_x = out.frame.fov_x;
        }
        self.r.set_hud_quads(&self.fs, quads, self.time);
        lap("hud upload");
        self.r.flush_uploads();
        if !self.menu_open() {
            self.menu_since = None;
        }
        Ok((out.frame, out.vm))
    }
}

/// The mark materials built and fx images loaded so far.
pub(crate) fn warm_counts(r: &Renderer) -> (usize, usize) {
    (r.mark_shaders(), r.fx_images())
}

fn headless(fs: &Pk3Fs, samples: u32, size: (u32, u32)) -> anyhow::Result<(Renderer, Errors)> {
    Renderer::headless_sized(fs, false, samples, size)
        .context("the client draws: no adapter (set VK_DRIVER_FILES for lavapipe)")
}

/// The player's hands on the client, and what he sees of his state.
#[cfg_attr(test, allow(dead_code))]
impl Rig {
    /// The gametype the client's gamestate names.
    pub(crate) fn gametype(&self) -> String {
        let named = match &self.sess {
            Session::Cod4(c) => c.session.gametype(),
            s => s.cod2().and_then(|c| {
                let info = c.session.as_deref()?.configstrings().first()?;
                vcod_cod2::net::oob::info_value_for_key(info, "g_gametype").map(str::to_string)
            }),
        };
        named.unwrap_or_default()
    }

    /// CoD2's `pm_type`, and whether we follow another player.
    fn cod2_ps(&self) -> Option<(u32, bool)> {
        let f = self.sess.cod2()?.session.as_deref()?.frame()?;
        let ps = &f.snap.ps;
        Some((ps.pm_type as u32, ps.followed().is_some()))
    }

    /// The newest snapshot's own `pm_type`.
    pub(crate) fn pm_type(&self) -> u32 {
        match &self.sess {
            Session::Cod4(c) => c
                .session
                .client()
                .snapshots
                .last()
                .map_or(0, |f| f.ps.word(vcod_cod4::ps_word!("pm_type"))),
            _ => self.cod2_ps().map_or(0, |(t, _)| t),
        }
    }

    /// Playing in the world (not dead, spectating or in a menu's team pick).
    pub(crate) fn spawned(&self) -> bool {
        match &self.sess {
            Session::Cod4(c) => c.session.spawn().is_some(),
            _ => self.cod2_ps() == Some((0, false)),
        }
    }

    pub(crate) fn menu_open(&self) -> bool {
        match &self.sess {
            Session::Cod4(c) => c.session.menus.open().is_some(),
            _ => self.ui.active(),
        }
    }

    /// Call each frame with a menu up: 3 s past the join's own answer CoD4's (a new gametype's
    /// team menu) takes auto-assign, or the first class, and CoD2's closes.
    pub(crate) fn answer_menu(&mut self) {
        let now = clk_now();
        let up = *self.menu_since.get_or_insert(now);
        if now.saturating_duration_since(up) <= Duration::from_secs(3) {
            return;
        }
        self.menu_since = Some(now);
        let Some(c) = self.sess.cod4_mut() else {
            self.ui.close_all();
            return;
        };
        let Some(gs) = c.session.gamestate().cloned() else {
            return;
        };
        let Some(open) = c.session.menus.open() else {
            return;
        };
        let pick = ["autoassign", DEFAULT_CLASS]
            .iter()
            .find_map(|r| open.responses.iter().position(|x| x == r))
            .or((!open.responses.is_empty()).then_some(0));
        if let Some(i) = pick
            && let Some(cmd) = c.session.menus.choose(i, &gs)
        {
            c.session.command(&cmd);
        }
    }

    /// What a bind's edge asks of the session.
    pub(crate) fn apply(&mut self, effect: Effect) {
        self.sess.apply(&effect, &self.shell, self.start);
    }

    /// A `+button` bind's edge.
    pub(crate) fn key(&mut self, action: Action, down: bool) {
        self.apply(Effect::Button(action, down));
    }

    /// Esc: true when a menu is up after it.
    pub(crate) fn escape(&mut self) -> bool {
        match &mut self.sess {
            Session::Cod4(c) => {
                c.menu_key(winit::keyboard::KeyCode::Escape, None);
            }
            _ if self.ui.active() => self.ui.close_all(),
            s => {
                s.escape(&mut self.ui, &self.shell, &mut self.pending);
            }
        }
        self.menu_open()
    }
}

/// The live gates' half.
#[cfg(test)]
impl Rig {
    pub(crate) fn cod4_mut(&mut self) -> &mut Cod4Client {
        self.sess.cod4_mut().expect("a CoD4 rig")
    }

    /// Runs `each`, which draws its frame itself, every 16 ms of the clock until it returns false
    /// or `limit` has passed.
    pub(crate) fn play(&mut self, limit: Duration, mut each: impl FnMut(&mut Rig) -> bool) {
        let start = clk_now();
        while since(start) < limit {
            clk_sleep(Duration::from_millis(16));
            if !each(self) {
                break;
            }
        }
    }

    /// The ms the last frame spent in part `name`.
    pub(crate) fn part(&self, name: &str) -> f32 {
        let named = self.parts.iter().filter(|p| p.0 == name);
        named.map(|p| p.1).sum()
    }

    /// CoD4's prematch and a finished match hold our player where he stands.
    pub(crate) fn frozen(&self) -> bool {
        let Session::Cod4(c) = &self.sess else {
            return false;
        };
        let snap = c.session.client().snapshots.last();
        snap.is_none_or(|x| x.ps.word(vcod_cod4::ps_word!("pm_flags")) & 0x800 != 0)
    }

    /// The last frame's view, from `eye` along the yaw and pitch (radians).
    pub(crate) fn view_from(&self, eye: Vec3, angles: (f32, f32)) -> Frame {
        Frame::new(eye, angles, self.fov_x, self.r.aspect(), self.time)
    }

    /// `view` drawn without the gun and the 2D layer, its BGRA bytes ([`Renderer::shot`]).
    pub(crate) fn shot(&mut self, view: Frame, name: &str) -> Vec<u8> {
        self.r.set_hud_quads(&self.fs, Vec::new(), 0.0);
        self.r.render(view, None);
        self.r.shot(name)
    }

    /// The yaw of the 16 around that sees farthest from `eye`, up to `reach`.
    pub(crate) fn open_yaw(&mut self, eye: Vec3, reach: f32) -> f32 {
        let world = self
            .cod4_mut()
            .session
            .world()
            .expect("the session's world");
        let open = |k: i32| {
            let yaw = (k as f32 * 22.5).to_radians();
            let (fwd, _, _) = crate::camera::basis(yaw, 0.0);
            let to = eye + fwd * reach;
            (
                world
                    .clip
                    .trace(eye, to, Vec3::ZERO, Vec3::ZERO, 1)
                    .fraction,
                yaw,
            )
        };
        let widest = (0..16).map(open).max_by(|a, b| a.0.total_cmp(&b.0));
        widest.unwrap().1
    }
}

/// A CoD4 live gate: vcod-server's war on one `sim` clock with a rig joined to it.
#[cfg(test)]
pub(crate) struct War {
    pub(crate) map: &'static str,
    pub(crate) sets: &'static [(&'static str, &'static str)],
    /// The loose scripts of `crates/cod4/tests/fixtures/gsc/<name>`, read over the zones'.
    pub(crate) gsc: Option<&'static str>,
    /// Bots that hold their fire.
    pub(crate) bots: usize,
    pub(crate) rig: Cod4Opts,
}

/// An assault soldier of the allies on mp_crash, drawn at four samples.
#[cfg(test)]
pub(crate) const WAR: War = War {
    map: "mp_crash",
    sets: &[],
    gsc: None,
    bots: 0,
    rig: Cod4Opts {
        team: "allies",
        class: "assault_mp,0",
        spawned: true,
        samples: 4,
        size: (640, 384),
    },
};

#[cfg(test)]
impl War {
    /// `client` plays its rig, `tick` runs ahead of each server frame (`harness::serve`). `None`
    /// without `COD4_DIR` or an adapter; a validation error of the client's device fails the test.
    pub(crate) fn play<T: Send + 'static>(
        self,
        client: impl FnOnce(&mut Rig) -> T + Send + 'static,
        mut tick: impl FnMut(&mut vcod_server::cod4::Cod4Server, Instant, &mut Instant) -> bool,
    ) -> Option<T> {
        use vcod_server::cod4::{Cod4Config, Cod4Game, Cod4Server};
        use vcod_server::engine::GameModule;
        let install = vcod_cod4::testing::cod4_install()?;
        let root = install.root().to_path_buf();
        let _slot = crate::renderer::pipeline_check::live_session_slot()?;
        let mut sv = Cod4Server::new(
            Cod4Config {
                map: self.map.into(),
                gametype: "war".into(),
                hostname: "vcod".into(),
                max_clients: 4,
            },
            7,
        );
        sv.set_cvar("scr_game_playerwaittime", "1");
        sv.set_cvar("scr_game_matchstarttime", "1");
        for (k, v) in self.sets {
            sv.set_cvar(k, v);
        }
        if let Some(name) = self.gsc {
            let dir = vcod_common::manifest_path!("/../cod4/tests/fixtures/gsc");
            sv.set_script_overrides(std::path::Path::new(&dir).join(name));
        }
        sv.load(Some(&install)).unwrap();
        if self.bots > 0 {
            sv.add_peaceful_bots(self.bots);
        }
        let out = crate::harness::run_held(
            &mut sv,
            move |addr| {
                let mut rig = Rig::cod4(&root, self.map, addr, &self.rig).unwrap();
                let out = client(&mut rig);
                rig.sess.shutdown();
                let errors = rig.errors.lock().unwrap();
                assert!(errors.is_empty(), "{errors:?}");
                out
            },
            |sv, now, next| {
                // as the dedicated server's loop does
                Cod4Game::drain_console(sv);
                tick(sv, now, next)
            },
        );
        Some(out)
    }
}
