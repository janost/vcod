//! A CoD4 join off the window's thread: the handshake, the downloads, the
//! gamestate and the map's load run on a worker while the window draws
//! 1.7's connect screen (`UI_DrawConnectScreen` over the `connect` menu,
//! docs/research/cod4-hud.md 18) off the [`LoadProgress`] the worker
//! writes.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use vcod_common::fguard;

use anyhow::{Context, Result};

use crate::cod4_fly::ServerPath;
use crate::cod4_hud::Cod4Hud;
use crate::hud::HudQuad;
use crate::play::cod4::{Cod4Session, Connect};
use vcod_cod4::net::conn::JoinNote;

/// `connstate_t` as far as the screen tells them apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Stage {
    /// `CA_CHALLENGING`: `getchallenge` and `connect` sent.
    #[default]
    Challenging,
    /// `CA_CONNECTED`: waiting for the gamestate (or downloading).
    AwaitingGamestate,
    /// `CA_LOADING`: the gamestate came; the map loads.
    Loading,
    /// Loaded; the window takes the session.
    Done,
}

/// A file coming down: its name, the bytes so far and of the whole, and
/// when it started (`UI_DisplayDownloadInfo`'s rate and time left).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Download {
    pub name: String,
    pub got: u64,
    pub size: u64,
    pub started: Instant,
}

/// What the connect screen draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Status {
    pub stage: Stage,
    /// The server as given (`cstate.servername`).
    pub server: String,
    /// `g_mapname` and `g_gametype`, once the gamestate names them.
    pub map: Option<String>,
    pub gametype: Option<String>,
    pub download: Option<Download>,
    /// The map's `_load` zone's levelshot image, once the worker walked it.
    pub levelshot: Option<String>,
    /// `DB_GetLoadedFraction`: 0 to 1 over the map's load.
    pub loaded: f32,
    /// `clc.serverMessage`: a `print`'s text or `EXE_AWAITINGCDKEYAUTH`,
    /// drawn in yellow while the join is challenging.
    pub message: String,
}

impl Status {
    /// A join's start: `server` challenging.
    fn named(server: String) -> Status {
        Status {
            server,
            ..Status::default()
        }
    }
}

/// The worker's status, shared with the window. A downloader feeds
/// [`LoadProgress::set_download`] as bytes come.
#[derive(Clone, Debug, Default)]
pub(crate) struct LoadProgress(Arc<Mutex<Status>>);

impl LoadProgress {
    pub fn status(&self) -> Status {
        self.0.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn with(&self, f: impl FnOnce(&mut Status)) {
        if let Ok(mut s) = self.0.lock() {
            f(&mut s);
        }
    }

    pub fn set_stage(&self, stage: Stage) {
        self.with(|s| s.stage = stage);
    }

    /// `name` has `got` of `size` bytes down; a new name starts its clock.
    pub fn set_download(&self, name: &str, got: u64, size: u64) {
        self.with(|s| {
            let started = match &s.download {
                Some(d) if d.name == name => d.started,
                _ => Instant::now(),
            };
            s.download = Some(Download {
                name: name.to_string(),
                got,
                size,
                started,
            });
        });
    }

    pub fn clear_download(&self) {
        self.with(|s| s.download = None);
    }

    pub fn set_level(&self, map: String, gametype: Option<String>) {
        self.with(|s| {
            s.map = Some(map);
            s.gametype = gametype;
            s.stage = Stage::Loading;
        });
    }

    pub fn set_levelshot(&self, image: Option<String>) {
        self.with(|s| s.levelshot = image);
    }

    pub fn set_loaded(&self, f: f32) {
        self.with(|s| s.loaded = fguard::clamp(f, 0.0, 1.0));
    }

    /// What the join tells the screen ([`JoinNote`]): a new join clears
    /// the message, `connectResponse` moves on to the gamestate's wait.
    pub fn note(&self, n: JoinNote) {
        self.with(|s| match n {
            JoinNote::Challenging => {
                s.stage = Stage::Challenging;
                s.message.clear();
            }
            JoinNote::Message(m) => s.message = m,
            JoinNote::Connected => s.stage = Stage::AwaitingGamestate,
        });
    }
}

/// [`Cod4Session::connect`] for the worker: past it the gamestate
/// has come. A download's progress goes to [`LoadProgress::set_download`]
/// through `Fetch::progress`.
fn connect(a: &JoinArgs, p: &LoadProgress, cancel: &Arc<AtomicBool>) -> Result<Cod4Session> {
    p.set_stage(Stage::Challenging);
    let mut report = |d: Option<vcod_cod4::net::download::DownloadProgress>| match d {
        Some(d) => {
            p.set_stage(Stage::AwaitingGamestate);
            p.set_download(&d.file, d.bytes, d.total);
        }
        None => p.clear_download(),
    };
    let s = Cod4Session::connect(
        a.addr,
        Connect {
            info: a.info.clone(),
            downloads: Some(crate::play::cod4::Fetch {
                root: &a.game_dir,
                allow: a.allow_download,
                www: a.www_download,
                progress: Some(&mut report),
                cancel: Some(cancel.clone()),
                notes: Some({
                    let p = p.clone();
                    Arc::new(move |n| p.note(n))
                }),
                max_packets: a.max_packets,
            }),
            cp: vcod_cod4::net::conn::Cp::Iwds(vcod_common::game_dir::main_dir(&a.game_dir)),
            join: a.join.clone(),
            ..Connect::default()
        },
    )
    .map_err(|e| crate::play::cod4::localize_refusal(e, &a.game_dir))?;
    p.clear_download();
    Ok(s)
}

/// What the worker hands the window: the session and its loaded map.
pub(crate) struct Joined {
    pub session: Cod4Session,
    pub map: crate::cod4_fly::Cod4Map,
    pub map_name: String,
    pub at: ServerPath,
    /// The level's HUD zones, read beside the map.
    pub hud: crate::cod4_hud::LevelZones,
}

/// What a map change's worker hands the window ([`Loader::start_map`]):
/// the map, its HUD zones and the search path under the level's
/// `fs_game` and usermap, its sounds overlaid.
pub(crate) struct MapLoaded {
    pub map: crate::cod4_fly::Cod4Map,
    pub name: String,
    pub hud: crate::cod4_hud::LevelZones,
    pub fs: vcod_common::pk3::Pk3Fs,
}

impl MapLoaded {
    /// The window thread's half: the client takes the level's parts, `fs`
    /// its search path and `r` its world, in place of the last level's.
    /// Returns the world and its materials, for a renderer made later.
    /// [`crate::cod4_client::Cod4Client::prewarm`] comes next.
    pub(crate) fn enter(
        self,
        c: &mut crate::cod4_client::Cod4Client,
        fs: &mut vcod_common::pk3::Pk3Fs,
        mut r: Option<&mut crate::renderer::Renderer>,
        fx: &mut crate::fx::sim::FxSystem,
    ) -> Result<(
        vcod_common::mapworld::MapWorld,
        vcod_common::material::MaterialLib,
    )> {
        let m = self.map;
        c.install_hud(self.hud);
        crate::cod4_fly::swap_fs(fs, self.fs, r.as_deref_mut());
        c.new_map(m.level);
        if let Some(r) = r {
            r.set_material_lib(m.materials.clone());
            crate::fatal::contained(&self.name, || r.load_world(&m.bsp, fs))?;
        }
        fx.clear();
        Ok((m.bsp, m.materials))
    }
}

/// The join or map change in flight and the screen's fonts.
pub(crate) struct Loader<T = Joined> {
    pub progress: LoadProgress,
    job: Option<JoinHandle<Result<T>>>,
    hud: Option<JoinHandle<Cod4Hud>>,
    loaded_hud: Option<Cod4Hud>,
    /// The download's time-left estimates.
    time_left: crate::cod4_hud::connect::TimeLeft,
    /// Set by [`Loader::cancel`]; the worker's reads stop on it.
    cancel: Arc<AtomicBool>,
    held: Held,
}

/// The joined session while the worker loads its map, where the window's
/// thread can take it to say `disconnect`.
type Held = Arc<Mutex<Option<Cod4Session>>>;

fn take_held(held: &Held) -> Option<Cod4Session> {
    held.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// How long a quit waits for a connect still on its thread to say
/// `disconnect`.
pub(crate) const LEAVE_WAIT: Duration = Duration::from_secs(1);

/// The join's parameters.
pub(crate) struct JoinArgs {
    pub addr: SocketAddr,
    pub server: String,
    /// The console's userinfo cvars; `password` may be the browser's.
    pub info: vcod_common::net::Userinfo,
    pub join: crate::play::cod4_menus::Join,
    pub game_dir: PathBuf,
    /// `cl_allowDownload` and `cl_wwwDownload`.
    pub allow_download: bool,
    pub www_download: bool,
    /// `cl_maxpackets`.
    pub max_packets: i32,
}

impl Loader {
    /// Starts the join.
    pub fn start(a: JoinArgs) -> Loader {
        Self::start_job(Status::named(a.server.clone()), move |p, flag, held| {
            join(a, p, flag, held)
        })
    }

    /// [`Self::start`] for a typed `host[:port]`, looked up on the worker
    /// (port 28960 when left out, as `master::parse_address` gives), so a
    /// slow name lookup holds the connect screen and not the window.
    pub fn start_named(
        server: String,
        args: impl FnOnce(SocketAddr) -> JoinArgs + Send + 'static,
    ) -> Loader {
        let typed = server.clone();
        Self::start_job(Status::named(server), move |p, flag, held| {
            let at = vcod_common::net::master::resolve(&typed)?;
            join(args(SocketAddr::V4(at)), p, flag, held)
        })
    }

    /// `demo` / `timedemo` (cod4-demos.md 5): the demo read to its
    /// gamestate and its map loaded behind the same screen, `name` in the
    /// server's place; `timedemo`'s csv goes in `csv`'s dir with its
    /// `r_mode`.
    pub fn start_demo(
        name: String,
        data: Vec<u8>,
        timedemo: bool,
        game_dir: PathBuf,
        csv: (PathBuf, i32),
    ) -> Loader {
        Self::start_job(Status::named(name), move |p, flag, held| {
            let mut s = Cod4Session::play_demo(data, timedemo)?;
            s.write_timedemo_csv(csv.0, csv.1);
            load_level(s, &game_dir, p, flag, held, || None)
        })
    }

    /// Esc on the connect screen (`CL_Disconnect`): the worker's next read
    /// fails, and a connection past its gamestate says `disconnect`, the
    /// map's load behind it running out unheard (cod4-front-end.md 7).
    /// [`Loader::poll`] then reads `conn::Cancelled`; the window drops the
    /// loader without waiting.
    pub fn cancel(&self) {
        self.call_off();
    }

    /// [`Self::cancel`]; whether it said `disconnect`.
    fn call_off(&self) -> bool {
        self.cancel.store(true, Ordering::Relaxed);
        take_held(&self.held).map(|mut s| s.disconnect()).is_some()
    }

    /// The quit's [`Self::cancel`]: the process ends next, so a worker
    /// still on the wire, or one just done, gets [`LEAVE_WAIT`].
    pub fn leave(mut self) {
        if self.call_off() {
            return;
        }
        let until = Instant::now() + LEAVE_WAIT;
        while Instant::now() < until {
            if let Some(done) = self.poll() {
                if let Ok(mut j) = done {
                    j.session.disconnect();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Loader<MapLoaded> {
    /// A live session's map change (cod4-map-cycle.md 6): the zones, the
    /// world and the level's search path read on the worker while the
    /// window draws the loading screen over `map`; the GPU half waits for
    /// [`Loader::poll`] on the window's thread.
    pub fn start_map(
        dir: PathBuf,
        map: String,
        gametype: Option<String>,
        at: ServerPath,
        ents: crate::cod4_fly::EntityAssets,
    ) -> Self {
        let status = Status {
            stage: Stage::Loading,
            map: Some(map.clone()),
            gametype,
            ..Status::default()
        };
        Self::start_job(status, move |p, _, _| {
            let t0 = Instant::now();
            let (mut m, hud) = load_zones(&dir, &at, &map, &ents, None, p)?;
            vcod_common::laps::span(t0, || "cod4 map".into());
            // The image search path follows the new level's `fs_game` and
            // usermap, as the zones do (cod4-fastfile.md 13).
            let mut fs = crate::cod4_fly::open_level_fs(&dir, &at, Some(&map))?;
            for (path, wav) in std::mem::take(&mut m.sound_files) {
                fs.overlay(&path, wav);
            }
            p.set_loaded(1.0);
            p.set_stage(Stage::Done);
            Ok(MapLoaded {
                map: m,
                name: map,
                hud,
                fs,
            })
        })
    }
}

impl<T: Send + 'static> Loader<T> {
    fn start_job(
        status: Status,
        f: impl FnOnce(&LoadProgress, &Arc<AtomicBool>, &Held) -> Result<T> + Send + 'static,
    ) -> Self {
        let progress = LoadProgress(Arc::new(Mutex::new(status)));
        let p = progress.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let held = Held::default();
        let (flag, kept) = (cancel.clone(), held.clone());
        // A live test's join runs on its clock (`crate::harness::sim`).
        #[cfg(test)]
        let clock = crate::harness::sim::current();
        #[cfg(test)]
        let hold = test_hold::current();
        let job = std::thread::spawn(move || {
            #[cfg(test)]
            if clock.is_some() {
                crate::harness::sim::install(clock);
            }
            #[cfg(test)]
            test_hold::install(hold);
            f(&p, &flag, &kept)
        });
        Loader {
            progress,
            job: Some(job),
            hud: None,
            loaded_hud: None,
            time_left: Default::default(),
            cancel,
            held,
        }
    }

    /// Reads the connect screen's zones beside the job, for a window that
    /// holds none.
    pub fn with_hud(mut self, game_dir: &std::path::Path) -> Self {
        let dir = vcod_common::game_dir::main_dir(game_dir);
        self.hud = Some(std::thread::spawn(move || {
            vcod_common::contain::job();
            let mut h = Cod4Hud::default();
            h.load_connect(&dir);
            h
        }));
        self
    }

    /// The finished join or load, once.
    pub fn poll(&mut self) -> Option<Result<T>> {
        if !self.job.as_ref()?.is_finished() {
            return None;
        }
        let job = self.job.take()?;
        Some(
            job.join()
                .map_err(|p| {
                    let why = vcod_common::contain::message(&*p);
                    anyhow::anyhow!("vcod error: {}", crate::fatal::popup_text(&why))
                })
                .and_then(|r| r),
        )
    }

    /// The connect screen for a `size` window at wall-clock ms `now`,
    /// drawn with the zones of `hud`, else with [`Self::with_hud`]'s.
    pub fn quads(&mut self, hud: Option<&Cod4Hud>, size: (f32, f32), now: i32) -> Vec<HudQuad> {
        if self.hud.as_ref().is_some_and(|h| h.is_finished())
            && let Some(h) = self.hud.take()
        {
            self.loaded_hud = h.join().ok();
        }
        let st = self.progress.status();
        match hud.or(self.loaded_hud.as_ref()) {
            Some(h) => {
                h.connect_screen(&st, st.levelshot.as_deref(), size, now, &mut self.time_left)
            }
            None => Vec::new(),
        }
    }
}

/// The worker: the handshake and gamestate ([`connect`]), then the map
/// named in it.
/// The stock zones every map loads are walked meanwhile: the gamestate
/// is seconds on the wire (its fragments rate-paced, cod4-handshake.md 3).
fn join(a: JoinArgs, p: &LoadProgress, cancel: &Arc<AtomicBool>, held: &Held) -> Result<Joined> {
    let t0 = std::time::Instant::now();
    let dir = a.game_dir.clone();
    let stock = std::thread::spawn(move || {
        vcod_common::contain::job();
        let t0 = std::time::Instant::now();
        let z = crate::cod4_fly::walk_stock(&dir);
        vcod_common::laps::span(t0, || "cod4 stock zones".into());
        z
    });
    let session = connect(&a, p, cancel)?;
    vcod_common::laps::span(t0, || "cod4 handshake to the gamestate".into());
    // A failed walk walks again inside the load, which says why.
    load_level(session, &a.game_dir, p, cancel, held, || {
        stock.join().ok().and_then(Result::ok)
    })
}

/// The map a session's gamestate names, loaded for it, the session in
/// `held` meanwhile. A load that ends any other way than handing the
/// session over says `disconnect`; one whose session [`Loader::cancel`]
/// took is `Cancelled`.
fn load_level(
    session: Cod4Session,
    game_dir: &std::path::Path,
    p: &LoadProgress,
    cancel: &Arc<AtomicBool>,
    held: &Held,
    stock: impl FnOnce() -> Option<crate::cod4_fly::StockZones>,
) -> Result<Joined> {
    let level = level_of(&session, p);
    *held.lock().unwrap_or_else(|e| e.into_inner()) = Some(session);
    let loaded = level.and_then(|(map_name, at, ents)| {
        let cancelled = || cancel.load(Ordering::Relaxed);
        // Esc before the session was there to take.
        if cancelled() {
            return Err(vcod_cod4::net::conn::Cancelled.into());
        }
        let loaded = load_zones(game_dir, &at, &map_name, &ents, stock(), p);
        if cancelled() {
            return Err(vcod_cod4::net::conn::Cancelled.into());
        }
        Ok((loaded?, map_name, at))
    });
    let session = take_held(held);
    match (loaded, session) {
        (Ok(((map, hud), map_name, at)), Some(session)) => {
            p.set_loaded(1.0);
            p.set_stage(Stage::Done);
            Ok(Joined {
                session,
                map,
                map_name,
                at,
                hud,
            })
        }
        (Ok(_), None) => Err(vcod_cod4::net::conn::Cancelled.into()),
        (Err(e), session) => {
            if let Some(mut s) = session {
                s.disconnect();
            }
            Err(e)
        }
    }
}

/// What [`load_level`] loads by: the map's name, the session's search path
/// and the entities' assets.
fn level_of(
    session: &Cod4Session,
    p: &LoadProgress,
) -> Result<(String, ServerPath, crate::cod4_fly::EntityAssets)> {
    let map_name = session
        .map_name()
        .context("cod4: no mapname in serverinfo")?;
    anyhow::ensure!(
        vcod_cod4::install::is_zone_name(&map_name),
        "cod4: the server's mapname {map_name:?} is no map name"
    );
    p.set_level(map_name.clone(), session.gametype());
    Ok((map_name, session.server_path(), session.entity_assets()))
}

/// `cod4_fly::load_with_hud` with its progress on `p`'s load bar; a
/// panic in the load is an error like any other.
fn load_zones(
    game_dir: &std::path::Path,
    at: &ServerPath,
    map: &str,
    ents: &crate::cod4_fly::EntityAssets,
    stock: Option<crate::cod4_fly::StockZones>,
    p: &LoadProgress,
) -> Result<(crate::cod4_fly::Cod4Map, crate::cod4_hud::LevelZones)> {
    let report = p.clone();
    crate::cod4_fly::set_load_report(Some(Box::new(move |f| report.set_loaded(f))));
    let loaded = crate::fatal::contained("the zones", || {
        // The connect screen's levelshot first; the load takes the walk.
        let load = crate::cod4_fly::walk_load_zone(game_dir, at.fs_game.as_deref(), map);
        p.set_levelshot(load.as_ref().and_then(|l| l.levelshot.clone()));
        #[cfg(test)]
        test_hold::wait();
        crate::cod4_fly::load_with_hud(game_dir, at, map, ents, stock, load)
    })
    .with_context(|| format!("cannot load CoD4 map '{map}'"));
    crate::cod4_fly::set_load_report(None);
    loaded
}

/// A test's hold on the worker: the load waits, levelshot set and bar
/// still at its start, until the test has drawn them. Taken from the
/// thread that starts the [`Loader`], like the sim clock.
#[cfg(test)]
pub(crate) mod test_hold {
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub(crate) type Hold = Arc<AtomicBool>;

    thread_local! {
        static HOLD: RefCell<Option<Hold>> = const { RefCell::new(None) };
    }

    /// Holds the next load this thread starts until the flag is set.
    pub(crate) fn set(h: Hold) {
        HOLD.with(|c| *c.borrow_mut() = Some(h));
    }

    pub(super) fn current() -> Option<Hold> {
        HOLD.with(|c| c.borrow().clone())
    }

    pub(super) fn install(h: Option<Hold>) {
        HOLD.with(|c| *c.borrow_mut() = h);
    }

    /// Waits on wall time: the sim clock only moves with the client.
    pub(super) fn wait() {
        if let Some(h) = current() {
            while !h.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The join against vcod-server's mp_crash war, through [`Loader`] as
    /// the window runs it: the connect screen draws the stage line while
    /// the gamestate is awaited, then the levelshot and a load bar that
    /// fills as the map loads, and the join hands over its session and
    /// map (cod4-hud.md 18).
    #[test]
    fn cod4_live_join_draws_the_connect_screen_then_hands_over() {
        use crate::harness::{clk_now, run_held, since};
        use vcod_server::cod4::{Cod4Config, Cod4Server};
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let _level = crate::harness::level_load();
        let _live = crate::harness::live_slot();
        let mut sv = Cod4Server::new(
            Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "vcod".into(),
                max_clients: 4,
            },
            7,
        );
        sv.load(Some(&install)).unwrap();
        let game_dir = install.root().to_path_buf();
        // The join's worker moves the clock; this thread samples off it.
        let client = move |addr| {
            // The worker waits after the levelshot is set until this
            // thread has drawn it and a bar frame, however slow it runs.
            let hold = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            super::test_hold::set(hold.clone());
            let mut l = Loader::start(JoinArgs {
                addr,
                server: addr.to_string(),
                info: vcod_common::net::Userinfo {
                    name: "loader".into(),
                    ..Default::default()
                },
                join: crate::play::cod4_menus::Join::default(),
                game_dir: game_dir.clone(),
                allow_download: false,
                www_download: false,
                max_packets: vcod_cod4::net::conn::MAX_PACKETS,
            })
            .with_hud(&game_dir);
            let t0 = clk_now();
            let (mut stages, mut fills, mut shot) = (Vec::new(), Vec::new(), false);
            let done = loop {
                assert!(since(t0) < Duration::from_secs(60), "no join in 60 s");
                let q = l.quads(None, (1280.0, 960.0), since(t0).as_millis() as i32);
                let st = l.progress.status();
                if stages.last() != Some(&st.stage) {
                    stages.push(st.stage);
                }
                shot |= q
                    .iter()
                    .any(|q| q.texture == "images/loadscreen_mp_crash.iwi");
                // The load bar: white, `loaded` of its texture across.
                if let Some(b) = q.iter().find(|q| q.texture == "white" && q.uvs[1][0] < 1.0) {
                    fills.push(b.uvs[1][0]);
                }
                if shot && !fills.is_empty() {
                    hold.store(true, std::sync::atomic::Ordering::Release);
                }
                if let Some(done) = l.poll() {
                    break done;
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            (
                done.map(|j| (j.map_name, j.session.is_live())),
                stages,
                fills,
                shot,
            )
        };
        let (done, stages, fills, shot) = run_held(&mut sv, client, |_, _, _| true);
        println!("stages {stages:?}, {} bar frames", fills.len());
        assert_eq!(done.unwrap(), ("mp_crash".to_string(), true));
        assert!(stages.contains(&Stage::Loading), "{stages:?}");
        assert!(shot, "the levelshot never drew");
        assert!(
            fills.windows(2).all(|w| w[0] <= w[1]),
            "the bar ran back: {fills:?}"
        );
        assert!(
            fills.iter().any(|f| *f > 0.0 && *f < 1.0),
            "the bar never filled part way"
        );
    }

    /// A map change's load runs on the worker: `start_map` returns with
    /// the loading screen already naming the map, the bar fills while
    /// this thread watches, and what lands is the load the window's
    /// thread made before (the same map, models, weapons and search path).
    #[test]
    fn cod4_map_change_loads_off_the_window_thread() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let _level = crate::harness::level_load();
        let dir = install.root().to_path_buf();
        let ents = crate::cod4_fly::EntityAssets {
            models: vec!["body_mp_usmc_cqb".into()],
            weapons: vec!["m16_mp".into()],
        };
        let mut l = Loader::start_map(
            dir.clone(),
            "mp_crash".into(),
            Some("war".into()),
            ServerPath::default(),
            ents.clone(),
        );
        assert!(l.poll().is_none(), "start_map returned with the load done");
        let st = l.progress.status();
        assert_eq!(
            (st.stage, st.map.as_deref(), st.gametype.as_deref()),
            (Stage::Loading, Some("mp_crash"), Some("war"))
        );
        let t0 = Instant::now();
        let mut fills = Vec::new();
        let done = loop {
            assert!(t0.elapsed() < Duration::from_secs(120), "no load in 120 s");
            fills.push(l.progress.status().loaded);
            if let Some(done) = l.poll() {
                break done.unwrap();
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!(
            fills.iter().any(|f| *f > 0.0 && *f < 1.0),
            "the bar never filled part way: {fills:?}"
        );
        assert_eq!(l.progress.status().stage, Stage::Done);
        let (want, _) = crate::cod4_fly::load_with_hud(
            &dir,
            &ServerPath::default(),
            "mp_crash",
            &ents,
            None,
            None,
        )
        .unwrap();
        let want_fs = crate::cod4_fly::open_fs(&dir, None, Some("mp_crash")).unwrap();
        let names = |m: &crate::cod4_fly::Cod4Map| {
            let mut v: Vec<String> = m
                .level
                .models
                .keys()
                .chain(m.level.weapons.keys())
                .cloned()
                .collect();
            v.sort();
            v
        };
        assert_eq!(done.name, "mp_crash");
        assert_eq!(names(&done.map), names(&want));
        assert!(!names(&want).is_empty());
        assert_eq!(done.map.spawn, want.spawn);
        assert_eq!(done.map.bsp.materials.len(), want.bsp.materials.len());
        assert_eq!(done.fs.dirs(), want_fs.dirs());
        // The zones' sounds went onto the worker's search path.
        assert!(done.map.sound_files.is_empty());
    }

    fn args(addr: std::net::SocketAddr, game_dir: PathBuf) -> JoinArgs {
        JoinArgs {
            addr,
            server: addr.to_string(),
            info: vcod_common::net::Userinfo {
                name: "canceller".into(),
                ..Default::default()
            },
            join: crate::play::cod4_menus::Join::default(),
            game_dir,
            allow_download: false,
            www_download: false,
            max_packets: vcod_cod4::net::conn::MAX_PACKETS,
        }
    }

    /// The worker's end: what `poll` hands back within `secs` of a live
    /// test's clock, which the worker moves.
    fn finish(l: &mut Loader, secs: u64) -> Option<Result<Joined>> {
        use crate::harness::{clk_now, since};
        let t0 = clk_now();
        while since(t0) < Duration::from_secs(secs) {
            if let Some(done) = l.poll() {
                return Some(done);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    /// `client` against `sv` through `run_held`, then the clock moved on
    /// until the server holds no client or `secs` pass: the client's
    /// result, the most clients the server held, and whether it freed
    /// them.
    fn held_until_freed<T: Send + 'static>(
        sv: &mut vcod_server::cod4::Cod4Server,
        secs: u64,
        client: impl FnOnce(std::net::SocketAddr) -> T + Send + 'static,
    ) -> (T, usize, bool) {
        use crate::harness::{clk_now, clk_sleep, run_held, since};
        use std::sync::atomic::AtomicUsize;
        let (count, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (c, m) = (count.clone(), most.clone());
        let (out, freed) = run_held(
            sv,
            move |addr| {
                let out = client(addr);
                let t0 = clk_now();
                // The disconnect lands in a frame or two; a timeout takes
                // `sv_connectTimeout`'s 45 s.
                while c.load(Ordering::Relaxed) != 0 && since(t0) < Duration::from_secs(secs) {
                    clk_sleep(Duration::from_millis(16));
                }
                (out, c.load(Ordering::Relaxed) == 0)
            },
            move |sv, _, _| {
                count.store(sv.client_count(), Ordering::Relaxed);
                m.fetch_max(sv.client_count(), Ordering::Relaxed);
                true
            },
        );
        (out, most.load(Ordering::Relaxed), freed)
    }

    /// A server's `print` while the challenge is out draws in yellow
    /// under the title, wrapped as 1.7 wraps it; a `needcdkey` puts
    /// `EXE_AWAITINGCDKEYAUTH` there (cod4-hud.md 18). The server here
    /// is a socket answering the join's `getchallenge` by hand.
    #[test]
    fn cod4_connect_screen_draws_a_print_in_yellow() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let addr = server.local_addr().unwrap();
        let mut l =
            Loader::start(args(addr, install.root().to_path_buf())).with_hud(install.root());
        let mut buf = [0u8; 2048];
        let (n, from) = server.recv_from(&mut buf).expect("a getchallenge");
        assert!(buf[4..n].starts_with(b"getchallenge"));
        let text = "This server is for players in the north only, please try another one";
        server
            .send_to(
                &[b"\xff\xff\xff\xffprint\n", format!("{text}\n\0").as_bytes()].concat(),
                from,
            )
            .unwrap();
        let yellow = |q: &HudQuad| q.rgba == [1.0, 1.0, 0.0, 1.0];
        // A hang guard, not a budget: the line waits on the loader thread's
        // font load, 3 s alone and past 20 s under a loaded merge gate.
        let t0 = Instant::now();
        let quads = loop {
            assert!(t0.elapsed() < Duration::from_secs(120), "no yellow line");
            let q = l.quads(None, (1280.0, 960.0), t0.elapsed().as_millis() as i32);
            if q.iter().any(yellow) {
                break q;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(l.progress.status().message, format!("{text}\n"));
        // Two lines, 22 grid units apart (44 pixels at 960 high): the
        // break at the first space past 40 characters.
        // Glyph bottoms: the baselines, give or take a descender.
        let ys: Vec<f32> = quads
            .iter()
            .filter(|q| yellow(q) && q.verts[0][1] != q.verts[2][1])
            .map(|q| q.verts.iter().map(|v| v[1]).fold(f32::MIN, f32::max))
            .collect();
        let (lo, hi) = ys
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), y| (a.min(*y), b.max(*y)));
        assert!(hi - lo > 40.0 && hi - lo < 70.0, "{lo} {hi}");
        server.send_to(b"\xff\xff\xff\xffneedcdkey", from).unwrap();
        let t0 = Instant::now();
        while l.progress.status().message != "EXE_AWAITINGCDKEYAUTH" {
            assert!(t0.elapsed() < Duration::from_secs(120), "no key wait line");
            std::thread::sleep(Duration::from_millis(5));
        }
        l.cancel();
        let _ = finish(&mut l, 20).expect("the join ends");
    }

    /// Esc while the challenge goes unanswered: the join ends at once with
    /// `Cancelled` and its socket closes, where it would have resent the
    /// challenge for 30 s.
    #[test]
    fn cod4_connect_cancel_ends_a_join_to_a_silent_server() {
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = silent.local_addr().unwrap();
        let mut l = Loader::start(args(addr, std::env::temp_dir()));
        let mut buf = [0u8; 2048];
        silent
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (n, from) = silent.recv_from(&mut buf).expect("a getchallenge");
        assert!(buf[4..n].starts_with(b"getchallenge"));
        l.cancel();
        // Well short of the 30 s the challenge would be resent for.
        let done = finish(&mut l, 10).expect("the join ends within 10 s of the cancel");
        let e = done.err().expect("a cancelled join fails");
        assert!(
            e.downcast_ref::<vcod_cod4::net::conn::Cancelled>()
                .is_some(),
            "{e:#}"
        );
        // The client's socket is gone: a datagram to it is refused or
        // dropped, and nothing more comes from it.
        silent
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let _ = silent.send_to(b"\xff\xff\xff\xffping", from);
        assert!(silent.recv_from(&mut buf).is_err(), "the join kept sending");
    }

    /// Esc or a quit once vcod-server has sent the gamestate: the client
    /// says `disconnect` with the map still loading and the server frees
    /// the slot (`CL_Disconnect`), instead of timing it out.
    #[test]
    fn cod4_connect_cancel_after_the_gamestate_frees_the_server_slot() {
        use crate::harness::{clk_now, since};
        use vcod_server::cod4::{Cod4Config, Cod4Server};
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let _level = crate::harness::level_load();
        let _live = crate::harness::live_slot();
        let mut sv = Cod4Server::new(
            Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "vcod".into(),
                max_clients: 4,
            },
            7,
        );
        sv.load(Some(&install)).unwrap();
        for quit in [false, true] {
            let game_dir = install.root().to_path_buf();
            let hold = test_hold::Hold::default();
            let load = hold.clone();
            let (l, most, freed) = held_until_freed(&mut sv, 5, move |addr| {
                test_hold::set(load);
                let l = Loader::start(args(addr, game_dir));
                let t0 = clk_now();
                while l.progress.status().stage != Stage::Loading {
                    assert!(since(t0) < Duration::from_secs(30), "no gamestate");
                    std::thread::sleep(Duration::from_millis(2));
                }
                match quit {
                    false => l.cancel(),
                    true => {
                        l.leave();
                        return None;
                    }
                }
                Some(l)
            });
            assert_eq!(most, 1, "the client was in the slot table");
            assert!(freed, "the server waited for the load (quit: {quit})");
            hold.store(true, Ordering::Relaxed);
            let Some(mut l) = l else { continue };
            let e = finish(&mut l, 60).expect("the join ends").err();
            let e = e.expect("a cancelled join fails");
            assert!(
                e.downcast_ref::<vcod_cod4::net::conn::Cancelled>()
                    .is_some(),
                "{e:#}"
            );
        }
    }

    /// A join whose map fails to load (an install with no `zone/`) says
    /// `disconnect`: the server frees the slot at once instead of timing
    /// it out.
    #[cfg(unix)]
    #[test]
    fn cod4_join_whose_map_load_fails_frees_the_server_slot() {
        use vcod_server::cod4::{Cod4Config, Cod4Server};
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let mut sv = Cod4Server::new(
            Cod4Config {
                map: "mp_crash".into(),
                gametype: "war".into(),
                hostname: "vcod".into(),
                max_clients: 4,
            },
            7,
        );
        sv.load(Some(&install)).unwrap();
        let root = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(install.root().join("main"), root.path().join("main")).unwrap();
        let game_dir = root.path().to_path_buf();
        let (done, most, freed) = held_until_freed(&mut sv, 5, move |addr| {
            let mut l = Loader::start(args(addr, game_dir));
            finish(&mut l, 60).expect("the join ends")
        });
        let e = done.err().expect("the load fails");
        assert!(format!("{e:#}").contains("cannot load CoD4 map"), "{e:#}");
        assert_eq!(most, 1, "the client was in the slot table");
        assert!(freed, "the server kept the client past 5 s");
    }
}
