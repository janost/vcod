//! The CoD4 map sweep and the soaks' harness: per map, an in-process
//! vcod-server with six shooting bots rotates through the gametypes (the first
//! one again last) while one client plays it into a headless renderer
//! (docs/dev/testing.md, "CoD4 map sweep", "Soaks"). A level that does not end
//! is forced on after `VCOD_SWEEP_LEVEL_SECS` (180). `VCOD_SWEEP_JOBS` maps run
//! at once (3); one map a process keeps a run near 3 GB, inside eight cores
//! under `taskset -c 0-7`.

#![allow(unsafe_code)]

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glam::Vec3;
use vcod_server::cod2::NetNow;
use vcod_server::cod4::{Cod4Config, Cod4Game, Cod4Server};
use vcod_server::engine::bots::BotGame;
use vcod_server::engine::conn::ConnGame;
use vcod_server::engine::{Engine, GameModule};

use crate::console::shell::Effect;
use crate::play::cod1_soak::SoakRng;
use crate::play::input::Action;
use crate::play::rig::{Rig, SOAKER, warm_counts};

const STOCK_GAMETYPES: [&str; 6] = ["war", "dm", "sd", "sab", "dom", "koth"];
pub(crate) const BOTS: usize = 6;
/// bot_match's stall rule: a window of 240 50 ms ticks inside 150 units.
const STALL_WINDOW: usize = 240;
const STALL_RADIUS: f32 = 150.0;

/// Every warning and error logged: the logging thread's name and the line.
pub(crate) static LOG: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// Each map's gametype under way, by map, so a line lands on its pair.
static CURRENT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The soak (`cod4_soak`) also keeps vcod's own debug lines that name a
/// problem (an unknown alias, a missing tag, a menu item not found).
pub(crate) static NOTES: AtomicBool = AtomicBool::new(false);

struct Collect;

impl log::Log for Collect {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
            || (NOTES.load(Ordering::Relaxed)
                && m.level() <= log::Level::Debug
                && m.target().starts_with("vcod"))
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = format!("{} {}: {}", r.level(), r.target(), r.args());
        if r.level() > log::Level::Warn && !names_a_problem(&r.args().to_string()) {
            return;
        }
        let thread = std::thread::current().name().unwrap_or("").to_string();
        LOG.lock().unwrap().push((thread, line));
    }
    fn flush(&self) {}
}

/// A server command's echo names its strings (`mc_mission_fail`) and a game log
/// line its players: neither is a problem.
fn names_a_problem(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    // A server command's echo, a chat line, or a count of none.
    if l.contains("server command")
        || l.contains(" cmd ")
        || l.contains("script: ")
        || l.contains("errors 0")
        || l.contains(" 0 errors")
    {
        return false;
    }
    [
        "unknown",
        "missing",
        "not found",
        "no such",
        "fail",
        "error",
        "invalid",
        "cannot",
        "not in the",
        "no alias",
    ]
    .iter()
    .any(|k| l.contains(k))
}
static COLLECT: Collect = Collect;

/// One (map, gametype).
#[derive(Default, Clone)]
pub(crate) struct Pair {
    pub(crate) loaded: bool,
    /// `postgame` seen.
    pub(crate) ended: bool,
    /// The next level loaded without the sweep forcing it.
    pub(crate) rotated: bool,
    pub(crate) forced: bool,
    pub(crate) secs: f32,
    /// Script errors by place, and how many went past the VM's record cap.
    pub(crate) errors: BTreeMap<String, u32>,
    pub(crate) errors_past_cap: u32,
    pub(crate) playing: u64,
    pub(crate) stalled: u64,
    pub(crate) client_spawned: bool,
    pub(crate) client_warn: BTreeMap<String, u32>,
    pub(crate) server_warn: BTreeMap<String, u32>,
    pub(crate) panics: Vec<String>,
    pub(crate) soak: SoakPair,
}

#[derive(Default, Clone)]
pub(crate) struct SoakPair {
    /// The debug lines that name a problem ([`names_a_problem`]).
    pub(crate) client_notes: BTreeMap<String, u32>,
    pub(crate) server_notes: BTreeMap<String, u32>,
    /// wgpu validation errors, by text.
    pub(crate) wgpu: BTreeMap<String, u32>,
    pub(crate) spawns: u32,
    pub(crate) deaths: u32,
    pub(crate) frags: u32,
    pub(crate) scores: u32,
    pub(crate) menus: u32,
    /// Nav paths set out on, and the waypoints reached.
    pub(crate) paths: u32,
    pub(crate) reached: u32,
    pub(crate) frames: u64,
    pub(crate) renders: u64,
    /// Client frames whose CPU side passed [`STALL_MS`], by the part that
    /// took longest, and the worst.
    pub(crate) stalls: BTreeMap<String, u32>,
    pub(crate) worst_ms: f32,
    /// The renderer's own `render` past [`STALL_MS`] (lavapipe: slow by
    /// nature, so reported apart).
    pub(crate) render_stalls: u32,
    /// Audio cues whose alias is not in the table (the soak's audio has
    /// no output, so nothing counts as played).
    pub(crate) audio_miss: u64,
    /// Server ticks past [`STALL_MS`] (a load excluded), those of them
    /// past it on a CPU, the worst, and the seconds into the level it came.
    pub(crate) server_stalls: u32,
    pub(crate) server_cpu_stalls: u32,
    pub(crate) server_worst_ms: f32,
    pub(crate) server_worst_at: f32,
    /// Frames past the level's first 5 s that built a mark material or
    /// loaded an fx image (first use in play), and the worst such frame.
    pub(crate) builds: u32,
    pub(crate) build_worst_ms: f32,
    /// The process's resident set at the pair's first and last sample, MB.
    pub(crate) rss: Option<(u64, u64)>,
}

/// A frame or tick past this is a stall a player sees.
pub(crate) const STALL_MS: f32 = 100.0;

/// Stamps the lines past `VCOD_SOAK_TICK_LOG_MS`, so a server tick lines up
/// with the client frame beside it.
static RUN_START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

/// `VCOD_SOAK_CLIENT_LOG_MS`: each client frame whose CPU side or render
/// passed it goes to the log with its parts (off by default).
static CLIENT_LOG_MS: std::sync::LazyLock<f32> = std::sync::LazyLock::new(|| {
    std::env::var("VCOD_SOAK_CLIENT_LOG_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(f32::INFINITY)
});

/// The run's knobs: the sweep's, and the soak's on top.
#[derive(Clone, Copy)]
pub(crate) struct Opts {
    /// The wall seconds a level gets before the run forces `map_rotate`.
    pub(crate) level_secs: u64,
    pub(crate) soak: Option<SoakOpts>,
}

#[derive(Clone, Copy)]
pub(crate) struct SoakOpts {
    /// The level's time limit in minutes.
    pub(crate) minutes: f32,
    /// Renders a second (`VCOD_SOAK_RENDER_HZ`): the rest of the frame runs
    /// every frame.
    pub(crate) render_hz: f32,
}

/// The process's resident set in MB.
pub(crate) fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map_or(0, |pages| pages * 4096 / (1 << 20))
}

/// The bytes malloc holds for live allocations, MB (glibc's `mallinfo2`;
/// 0 elsewhere): set against [`rss_mb`], what the allocator keeps free.
pub(crate) fn heap_mb() -> u64 {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        #[repr(C)]
        struct Mallinfo2 {
            arena: usize,
            ordblks: usize,
            smblks: usize,
            hblks: usize,
            hblkhd: usize,
            usmblks: usize,
            fsmblks: usize,
            uordblks: usize,
            fordblks: usize,
            keepcost: usize,
        }
        unsafe extern "C" {
            fn mallinfo2() -> Mallinfo2;
        }
        // SAFETY: glibc's mallinfo2 takes nothing and returns by value.
        let m = unsafe { mallinfo2() };
        ((m.uordblks + m.hblkhd) / (1 << 20)) as u64
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    0
}

/// A jemalloc heap profile (`prof.dump`) under `LD_PRELOAD` jemalloc with
/// `MALLOC_CONF=prof:true`, one at each level's load, for `jeprof --base`.
fn jemalloc_dump() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        type Mallctl = unsafe extern "C" fn(
            *const std::ffi::c_char,
            *mut std::ffi::c_void,
            *mut usize,
            *mut std::ffi::c_void,
            usize,
        ) -> i32;
        unsafe extern "C" {
            fn dlsym(
                handle: *mut std::ffi::c_void,
                name: *const std::ffi::c_char,
            ) -> *mut std::ffi::c_void;
        }
        // SAFETY: RTLD_DEFAULT (null) lookup of a C symbol; when present it
        // is jemalloc's `mallctl`, and "prof.dump" with no old or new value
        // writes the profile to `prof_prefix`, failing harmlessly without prof.
        unsafe {
            let f = dlsym(std::ptr::null_mut(), c"mallctl".as_ptr());
            if !f.is_null() {
                let mallctl: Mallctl = std::mem::transmute(f);
                mallctl(
                    c"prof.dump".as_ptr(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                );
            }
        }
    }
}

/// A warning with its numbers taken out, so repeats of one cause count
/// as one row.
pub(crate) fn shape(line: &str) -> String {
    let mut out = String::new();
    let mut digits = false;
    for c in line.chars() {
        if c.is_ascii_digit() {
            if !digits {
                out.push('#');
            }
            digits = true;
        } else {
            digits = false;
            out.push(c);
        }
    }
    out
}

/// The stock MP maps: every `mp_*.ff` but the `_load` screens.
fn stock_maps(install: &vcod_cod4::install::Install) -> Vec<String> {
    let mut maps: Vec<String> = install
        .zones("english")
        .unwrap()
        .iter()
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_string))
        .filter(|n| n.starts_with("mp_") && !n.ends_with("_load"))
        .collect();
    maps.sort();
    maps
}

pub(crate) fn env_list(key: &str) -> Option<Vec<String>> {
    let v = std::env::var(key).ok()?;
    Some(v.split(',').map(|s| s.trim().to_string()).collect())
}

pub(crate) fn env_num(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// What a level gets past its time limit: the prematch and a full `sab`
/// overtime (cod4-map-sweep.md 6).
const PAST_LIMIT_SECS: u64 = 150;

/// See the module doc.
pub fn cod4_map_sweep() {
    let Some(game) = Cod4::new() else {
        return;
    };
    let opts = Opts {
        level_secs: env_num("VCOD_SWEEP_LEVEL_SECS", 30 + PAST_LIMIT_SECS),
        soak: None,
    };
    run(&game, opts, &STOCK_GAMETYPES, "cod4-map-sweep");
}

/// The soak (docs/dev/testing.md, "Soaks"): the sweep's server and client, the
/// client playing as [`Player`] decides. Writes `soak.md` under
/// `VCOD_SWEEP_OUT` (default `tmp/cod4-soak`).
pub fn cod4_soak() {
    let Some(game) = Cod4::new() else {
        return;
    };
    soak(&game, &SOAK_GAMETYPES, "cod4-soak");
}

const SOAK_GAMETYPES: [&str; 5] = ["war", "dm", "sd", "koth", "sab"];

/// The soak's knobs off the environment (`VCOD_SOAK_MINUTES`,
/// `VCOD_SOAK_RENDER_HZ`, `VCOD_SWEEP_LEVEL_SECS`), then [`run`].
pub(crate) fn soak(game: &impl Game, gametypes: &[&str], out_dir: &str) {
    let minutes = std::env::var("VCOD_SOAK_MINUTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3.0f32);
    let opts = Opts {
        level_secs: env_num(
            "VCOD_SWEEP_LEVEL_SECS",
            (minutes * 60.0) as u64 + PAST_LIMIT_SECS,
        ),
        soak: Some(SoakOpts {
            minutes,
            render_hz: std::env::var("VCOD_SOAK_RENDER_HZ")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(10.0),
        }),
    };
    NOTES.store(true, Ordering::Relaxed);
    std::sync::LazyLock::force(&RUN_START);
    run(game, opts, gametypes, out_dir);
}

/// A game the sweep and the soak run: its stock maps, its server loaded with the bots in, and its
/// client's side.
pub(crate) trait Game: Sync {
    type Module: BotGame;
    fn stock_maps(&self) -> Vec<String>;
    /// The server on `map` under `gametypes[0]`, every gametype in
    /// `sv_mapRotation` once (the first again last), its [`BOTS`] in and their
    /// graph built, and the bots' slots.
    fn start(
        &self,
        map: &str,
        gametypes: &[String],
        opts: Opts,
    ) -> anyhow::Result<(Engine<Self::Module>, Vec<usize>)>;
    /// The client's side on `addr` until `shared.done`; `Err` when the
    /// join itself fails.
    fn play(&self, map: &str, addr: SocketAddr, shared: &Shared, opts: Opts) -> anyhow::Result<()>;
    /// `sv_serverid`: its high nibble steps on a map load.
    fn server_id(sv: &Engine<Self::Module>) -> i32;
    /// The socket a map change sends `loadingnewmap` through before its
    /// load, as vcod-server's binary wires it (`set_net_now`).
    fn set_net_now(sv: &mut Engine<Self::Module>, net: NetNow);
    /// The level's state, `None` with no level up; each body with [`holds`]' word on its slot.
    fn sample(
        sv: &mut Engine<Self::Module>,
        slots: &[usize],
        holds: &HashMap<usize, bool>,
    ) -> Option<Sample>;
}

/// Whether each bot holds still on purpose: engaged, in cover, retreating or on an objective.
fn holds<G: BotGame>(sv: &Engine<G>) -> HashMap<usize, bool> {
    let bots = sv.game.bots().into_iter().flat_map(|b| b.bots());
    bots.map(|(slot, b)| {
        let still = b.engaged() || b.holds_cover() || b.retreating() != 0 || b.on_objective();
        (*slot, still)
    })
    .collect()
}

/// The bots' nav graph once built.
fn graph<G: BotGame>(sv: &Engine<G>) -> Option<Arc<vcod_server::nav::NavGraph>> {
    sv.game.bots()?.graph().cloned()
}

/// One server frame: the console's lines, then the frame.
fn tick<G: BotGame>(sv: &mut Engine<G>, now: Instant) {
    G::drain_console(sv);
    sv.tick_frames(now, 1);
}

/// One look at the level, once a second.
pub(crate) struct Sample {
    /// The match's state as the log names it.
    pub(crate) state: String,
    /// The match is over (CoD4's `postgame`, CoD2's `level.mapended`).
    pub(crate) ended: bool,
    /// The VM's abort list (`... and N more` past its cap).
    pub(crate) errors: Vec<String>,
    /// Each bot slot: its origin while it plays, and whether it [`holds`].
    pub(crate) bodies: Vec<(usize, Option<Vec3>, bool)>,
}

fn run(game: &impl Game, opts: Opts, default_gametypes: &[&str], out_dir: &str) {
    if log::set_logger(&COLLECT).is_ok() {
        log::set_max_level(match opts.soak {
            Some(_) => log::LevelFilter::Debug,
            None => log::LevelFilter::Warn,
        });
    }
    let maps = env_list("VCOD_SWEEP_MAPS").unwrap_or_else(|| game.stock_maps());
    let gametypes = env_list("VCOD_SWEEP_GAMETYPES")
        .unwrap_or_else(|| default_gametypes.iter().map(|g| g.to_string()).collect());
    let jobs = env_num("VCOD_SWEEP_JOBS", 3).max(1) as usize;
    let out = std::env::var_os("VCOD_SWEEP_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(vcod_common::manifest_dir!())
                .join("../../tmp")
                .join(out_dir)
        });
    std::fs::create_dir_all(&out).unwrap();
    let started = Instant::now();
    let queue = Mutex::new(maps.iter().rev().cloned().collect::<Vec<_>>());
    let results: Mutex<BTreeMap<String, BTreeMap<String, Pair>>> = Mutex::new(BTreeMap::new());
    std::thread::scope(|sc| {
        for _ in 0..jobs {
            sc.spawn(|| {
                loop {
                    let Some(map) = queue.lock().unwrap().pop() else {
                        return;
                    };
                    let pairs = run_map(game, &map, &gametypes, opts);
                    eprintln!(
                        "sweep: {map} done at {:.0} s",
                        started.elapsed().as_secs_f32()
                    );
                    results.lock().unwrap().insert(map, pairs);
                }
            });
        }
    });
    let results = results.into_inner().unwrap();
    let report = report(&results, &gametypes);
    let (name, report) = match opts.soak {
        Some(_) => (
            "soak.md",
            format!("{}\n{report}", soak_report(&results, &gametypes)),
        ),
        None => ("summary.md", report),
    };
    println!("{report}");
    std::fs::write(out.join(name), &report).unwrap();
    let mut all = String::new();
    for (map, pairs) in &results {
        for (g, p) in pairs {
            for (w, n) in p.client_warn.iter().chain(&p.server_warn) {
                let _ = writeln!(all, "{map} {g} {n}x {w}");
            }
            for (w, n) in p.soak.client_notes.iter().chain(&p.soak.server_notes) {
                let _ = writeln!(all, "{map} {g} {n}x note {w}");
            }
            for (w, n) in &p.soak.wgpu {
                let _ = writeln!(all, "{map} {g} {n}x wgpu {w}");
            }
            for (e, n) in &p.errors {
                let _ = writeln!(all, "{map} {g} {n}x script {e}");
            }
        }
    }
    std::fs::write(out.join("warnings.txt"), all).unwrap();
    // A side that failed measured nothing: the runner lists the map.
    let failed: Vec<String> = results
        .iter()
        .flat_map(|(map, pairs)| {
            let panics = pairs.values().flat_map(|p| &p.panics);
            panics.map(move |e| format!("{map}: {e}"))
        })
        .collect();
    assert!(failed.is_empty(), "{}", failed.join("; "));
}

/// What the server thread tells the client thread.
pub(crate) struct Shared {
    /// The pairs, filled by both threads.
    pub(crate) pairs: Mutex<BTreeMap<String, Pair>>,
    /// The server finished its rotation (or gave up): the client leaves.
    pub(crate) done: AtomicBool,
    /// The client left: the server stops.
    pub(crate) client_gone: AtomicBool,
    /// The bots' nav graph once built, which the soak's player walks.
    pub(crate) graph: Mutex<Option<Arc<vcod_server::nav::NavGraph>>>,
}

/// One map: the server and the client on their own threads, the log's
/// lines filed by the gametype under way.
fn run_map(
    game: &impl Game,
    map: &str,
    gametypes: &[String],
    opts: Opts,
) -> BTreeMap<String, Pair> {
    let shared = Shared {
        pairs: Mutex::new(BTreeMap::new()),
        done: AtomicBool::new(false),
        client_gone: AtomicBool::new(false),
        graph: Mutex::new(None),
    };
    let (addr_tx, addr_rx) = std::sync::mpsc::channel();
    let shared = &shared;
    let (sv, cl) = std::thread::scope(|sc| {
        let sv = std::thread::Builder::new()
            .name(format!("sweep-sv-{map}"))
            .spawn_scoped(sc, move || {
                serve(game, map, gametypes, opts, shared, addr_tx)
            })
            .unwrap();
        let addr = addr_rx.recv_timeout(Duration::from_secs(600));
        let cl = addr.ok().map(|addr| {
            std::thread::Builder::new()
                .name(format!("sweep-cl-{map}"))
                .spawn_scoped(sc, move || {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        game.play(map, addr, shared, opts)
                    }));
                    shared.client_gone.store(true, Ordering::Relaxed);
                    r
                })
                .unwrap()
        });
        (sv.join(), cl.map(|h| h.join()))
    });
    let current = CURRENT
        .lock()
        .unwrap()
        .get(map)
        .cloned()
        .unwrap_or_default();
    let mut pairs = std::mem::take(&mut *shared.pairs.lock().unwrap());
    let panic_text = |e: Box<dyn std::any::Any + Send>| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "panic".into())
    };
    if let Err(e) = sv {
        let t = panic_text(e);
        pairs
            .entry(current.clone())
            .or_default()
            .panics
            .push(format!("server: {t}"));
    }
    match cl {
        Some(Ok(Err(e))) | Some(Err(e)) => {
            let t = panic_text(e);
            pairs
                .entry(current.clone())
                .or_default()
                .panics
                .push(format!("client: {t}"));
        }
        Some(Ok(Ok(Err(e)))) => {
            pairs
                .entry(current.clone())
                .or_default()
                .panics
                .push(format!("client error: {e:#}"));
        }
        _ => {}
    }
    // Log lines carry no pair, so `serve` files its pair change as a marker
    // line.
    let (sv_name, cl_name) = (format!("sweep-sv-{map}"), format!("sweep-cl-{map}"));
    let mut log = LOG.lock().unwrap();
    let mut gametype = String::new();
    log.retain(|(thread, line)| {
        if thread == &sv_name
            && let Some(g) = line.strip_prefix("MARK ")
        {
            gametype = g.to_string();
            return false;
        }
        let side = if thread == &sv_name {
            false
        } else if thread == &cl_name {
            true
        } else {
            return true;
        };
        let p = pairs.entry(gametype.clone()).or_default();
        // The VM's lines are counted off its abort list.
        if line.contains("gsc: thread aborted") || line.contains("gsc: script error") {
            return false;
        }
        let note = !(line.starts_with("WARN") || line.starts_with("ERROR"));
        let w = match (side, note) {
            (true, false) => &mut p.client_warn,
            (false, false) => &mut p.server_warn,
            (true, true) => &mut p.soak.client_notes,
            (false, true) => &mut p.soak.server_notes,
        };
        *w.entry(shape(line)).or_default() += 1;
        false
    });
    pairs
}

/// A marker line for the log split: the server thread's pair changed to
/// `gametype`, from the log's line `at` on. A level logs its load before the
/// sweep sees it loaded: those lines belong to the new pair.
fn mark(map: &str, gametype: &str, at: Option<usize>) {
    CURRENT
        .lock()
        .unwrap()
        .insert(map.to_string(), gametype.to_string());
    let thread = std::thread::current().name().unwrap_or("").to_string();
    let mut log = LOG.lock().unwrap();
    let at = at.unwrap_or(log.len()).min(log.len());
    log.insert(at, (thread, format!("MARK {gametype}")));
}

/// The server's side: load `map` under the first gametype with the bots
/// in, run every gametype in rotation until it comes back to the first.
fn serve<S: Game>(
    game: &S,
    map: &str,
    gametypes: &[String],
    opts: Opts,
    shared: &Shared,
    addr_tx: std::sync::mpsc::Sender<SocketAddr>,
) {
    let first = gametypes[0].clone();
    mark(map, &first, None);
    let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        game.start(map, gametypes, opts)
    }));
    let (mut sv, slots) = match started {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            let mut pairs = shared.pairs.lock().unwrap();
            let p = pairs.entry(first.clone()).or_default();
            p.panics.push(format!("load: {e:#}"));
            return;
        }
        Err(e) => std::panic::resume_unwind(e),
    };
    // The first frames build the bots' graph on this thread and read no packet,
    // past the 30 s a client's challenge waits, so the client joins after it.
    let built_by = Instant::now() + Duration::from_secs(600);
    let frame = Duration::from_millis(S::Module::wall_frame_ms(&sv) as u64);
    while graph(&sv).is_none() && Instant::now() < built_by {
        tick(&mut sv, Instant::now());
        sv.take_outgoing();
        std::thread::sleep(frame);
    }
    *shared.graph.lock().unwrap() = graph(&sv);
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    addr_tx.send(sock.local_addr().unwrap()).unwrap();
    // `loadingnewmap` goes out ahead of the load, which holds this thread for
    // seconds (cod4-map-sweep.md 7).
    let out = sock.try_clone().unwrap();
    let net = NetNow {
        send: Box::new(move |to, pkt| {
            let _ = out.send_to(pkt, to);
        }),
        sleep: Box::new(std::thread::sleep),
    };
    S::set_net_now(&mut sv, net);

    let mut gametype = first.clone();
    let mut level_id = S::server_id(&sv);
    let mut level_start = Instant::now();
    let mut ended_at: Option<Instant> = None;
    let mut forced = false;
    let mut levels = 1;
    let mut hist: HashMap<usize, Vec<Vec3>> = HashMap::new();
    let mut ticks = 0u64;
    shared
        .pairs
        .lock()
        .unwrap()
        .entry(gametype.clone())
        .or_default()
        .loaded = true;
    let mut next = Instant::now();
    let mut buf = [0u8; 4096];
    let level_secs = opts.level_secs;
    // Each tick past `VCOD_SOAK_TICK_LOG_MS` (the stall line) goes to the
    // log with its phases (`vcod_server::tick_profile`).
    let tick_log_ms = std::env::var("VCOD_SOAK_TICK_LOG_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(STALL_MS);
    if opts.soak.is_some() {
        vcod_server::tick_profile::enable();
    }
    // `VCOD_SOAK_TICK_WATCH=1`: what a logged tick slept on, and what the
    // process's other threads did meanwhile (`tick_profile::Watch`).
    let watch = (opts.soak.is_some()
        && std::env::var("VCOD_SOAK_TICK_WATCH").as_deref() == Ok("1"))
    .then(vcod_server::tick_profile::Watch::start)
    .flatten();
    let deadline = Instant::now()
        + Duration::from_secs((level_secs + 60) * (gametypes.len() as u64 + 1) + 120);
    while !shared.client_gone.load(Ordering::Relaxed) {
        if Instant::now() > deadline {
            shared.done.store(true, Ordering::Relaxed);
        }
        vcod_common::net::recv_each(&sock, &mut buf, |d, from| {
            sv.handle_packet(from, d, Instant::now());
        });
        let now = Instant::now();
        if now < next {
            for (to, p) in sv.take_outgoing() {
                let _ = sock.send_to(&p, to);
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        next += frame;
        if next < now {
            next = now;
        }
        // The log's end before a load the console or the frame may run.
        let log_at = LOG.lock().unwrap().len();
        // The tick that builds the bots' graph blocks on it by design
        // (`wait_for_graph`); a live server builds it in the background.
        let graph_ready = shared.graph.lock().unwrap().is_some();
        let sched = opts.soak.and_then(|_| vcod_server::tick_profile::sched());
        if let Some(w) = &watch {
            w.begin();
        }
        let t0 = Instant::now();
        tick(&mut sv, now);
        let tick_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let phases = vcod_server::tick_profile::take();
        let waits = watch.as_ref().map(|w| w.end()).unwrap_or_default();
        let split = vcod_server::tick_profile::Split::since(sched, tick_ms);
        for (to, p) in sv.take_outgoing() {
            let _ = sock.send_to(&p, to);
        }
        ticks += 1;
        let id = S::server_id(&sv);
        let counted = opts.soak.is_some() && graph_ready && id == level_id;
        if counted && tick_ms > tick_log_ms {
            eprintln!(
                "server tick {map} {gametype} at {:.1} s (run {:.1} s): {tick_ms:.1} ms ({}): {}",
                level_start.elapsed().as_secs_f32(),
                RUN_START.elapsed().as_secs_f32(),
                split.map_or_else(|| "no schedstat".into(), |s| s.to_string()),
                vcod_server::tick_profile::format(&phases, 1.0)
            );
            if !waits.is_empty() {
                eprintln!("  waits: {waits}");
            }
        }
        if counted && tick_ms > STALL_MS {
            let mut pairs = shared.pairs.lock().unwrap();
            let p = &mut pairs.entry(gametype.clone()).or_default().soak;
            p.server_stalls += 1;
            // Past it on a CPU: the server's own work, not a wait on the
            // client and lavapipe that share its process and cores.
            p.server_cpu_stalls += u32::from(split.is_some_and(|s| s.run_ms > STALL_MS));
            if tick_ms > p.server_worst_ms {
                p.server_worst_ms = tick_ms;
                p.server_worst_at = level_start.elapsed().as_secs_f32();
            }
        }
        if id != level_id && id & 0xf0 != level_id & 0xf0 {
            // A map loaded: close the level, open the next.
            {
                let mut pairs = shared.pairs.lock().unwrap();
                let p = pairs.entry(gametype.clone()).or_default();
                p.rotated = !forced && p.ended;
                p.forced = forced;
                p.secs = level_start.elapsed().as_secs_f32();
            }
            level_id = id;
            levels += 1;
            if opts.soak.is_some() {
                // The resident set level by level, a repeated gametype too.
                eprintln!(
                    "soak rss: {map} level {levels} after {gametype}: {} MB, malloc in use {} MB",
                    rss_mb(),
                    heap_mb()
                );
                jemalloc_dump();
            }
            gametype = S::Module::cvar(&sv, "g_gametype").to_string();
            mark(map, &gametype, Some(log_at));
            level_start = Instant::now();
            ended_at = None;
            forced = false;
            hist.clear();
            if levels > gametypes.len() {
                // Back to the first: the rotation ran round.
                shared.done.store(true, Ordering::Relaxed);
            } else {
                shared
                    .pairs
                    .lock()
                    .unwrap()
                    .entry(gametype.clone())
                    .or_default()
                    .loaded = true;
            }
        } else if id != level_id {
            level_id = id;
        }
        if levels > gametypes.len() || !ticks.is_multiple_of(20) {
            continue;
        }
        if opts.soak.is_some()
            && let Some(g) = graph(&sv)
        {
            *shared.graph.lock().unwrap() = Some(g);
        }
        let still = holds(&sv);
        let Some(level) = S::sample(&mut sv, &slots, &still) else {
            continue;
        };
        // The script errors so far this level.
        let mut counts: BTreeMap<String, u32> = BTreeMap::new();
        let mut past = 0;
        for e in &level.errors {
            if let Some(rest) = e.strip_prefix("... and ") {
                past = rest
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                continue;
            }
            *counts.entry(e.clone()).or_default() += 1;
        }
        // Bots holding still without a reason.
        let (mut playing, mut stalled) = (0, 0);
        for &(slot, at, holds) in &level.bodies {
            let h = hist.entry(slot).or_default();
            let Some(at) = at else {
                h.clear();
                continue;
            };
            // One sample per 20 ticks: the window is 12 samples.
            playing += 20;
            h.push(at);
            let w = STALL_WINDOW / 20;
            if h.len() > w {
                h.remove(0);
            }
            if h.len() == w && h.iter().all(|o| o.distance(at) < STALL_RADIUS) && !holds {
                stalled += 20;
            }
        }
        {
            let mut pairs = shared.pairs.lock().unwrap();
            let p = pairs.entry(gametype.clone()).or_default();
            p.errors = counts;
            p.errors_past_cap = past;
            p.playing += playing;
            p.stalled += stalled;
            if opts.soak.is_some() {
                let mb = rss_mb();
                let first = p.soak.rss.map_or(mb, |r| r.0);
                p.soak.rss = Some((first, mb));
            }
            if level.ended && !p.ended {
                p.ended = true;
                ended_at = Some(Instant::now());
            }
        }
        // A level that never ends, or ends and never rotates, is moved on.
        let stuck = ended_at.map_or(
            level_start.elapsed() > Duration::from_secs(level_secs),
            |t| t.elapsed() > Duration::from_secs(60),
        );
        if stuck && !forced {
            forced = true;
            log::warn!("sweep: {map} {gametype} forced on ({})", level.state);
            sv.push_console("map_rotate");
        }
        if shared.done.load(Ordering::Relaxed) {
            break;
        }
    }
    shared.done.store(true, Ordering::Relaxed);
    // Let the client hear its last packets.
    let until = Instant::now() + Duration::from_secs(10);
    while !shared.client_gone.load(Ordering::Relaxed) && Instant::now() < until {
        vcod_common::net::recv_each(&sock, &mut buf, |d, from| {
            sv.handle_packet(from, d, Instant::now());
        });
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// CoD4 1.7 under the run.
struct Cod4 {
    install: vcod_cod4::install::Install,
}

impl Cod4 {
    /// `None` without `COD4_DIR`.
    fn new() -> Option<Cod4> {
        Some(Cod4 {
            install: vcod_cod4::testing::cod4_install()?,
        })
    }
}

impl Game for Cod4 {
    type Module = Cod4Game;

    fn stock_maps(&self) -> Vec<String> {
        stock_maps(&self.install)
    }

    fn start(
        &self,
        map: &str,
        gametypes: &[String],
        opts: Opts,
    ) -> anyhow::Result<(Cod4Server, Vec<usize>)> {
        let first = gametypes[0].clone();
        let mut sv = Cod4Server::new(
            Cod4Config {
                map: map.into(),
                gametype: first.clone(),
                hostname: "sweep".into(),
                max_clients: 12,
            },
            7,
        );
        let mut sets: Vec<(String, String)> = vec![
            ("sv_pure".into(), "0".into()),
            ("scr_game_playerwaittime".into(), "1".into()),
            ("scr_game_matchstarttime".into(), "1".into()),
        ];
        for g in STOCK_GAMETYPES {
            let minutes = opts.soak.map_or(0.5, |s| s.minutes);
            sets.push((format!("scr_{g}_timelimit"), minutes.to_string()));
            sets.push((format!("scr_{g}_roundlimit"), "1".into()));
        }
        sets.push(("sv_mapRotation".into(), rotation(map, gametypes)));
        for (k, v) in &sets {
            sv.set_cvar(k, v);
        }
        sv.load(Some(&self.install))?;
        let slots = sv.add_bots(BOTS);
        if let Some(b) = sv.bots_mut() {
            b.wait_for_graph();
        }
        Ok((sv, slots))
    }

    fn play(&self, map: &str, addr: SocketAddr, shared: &Shared, opts: Opts) -> anyhow::Result<()> {
        let rig = Rig::cod4(self.install.root(), map, addr, &SOAKER)?;
        match opts.soak {
            Some(soak) => play_soak(rig, map, shared, soak),
            None => play(rig, shared),
        }
    }

    fn server_id(sv: &Cod4Server) -> i32 {
        sv.server_id()
    }

    fn set_net_now(sv: &mut Cod4Server, net: NetNow) {
        sv.set_net_now(net);
    }

    fn sample(
        sv: &mut Cod4Server,
        slots: &[usize],
        holds: &HashMap<usize, bool>,
    ) -> Option<Sample> {
        let state = sv.level_mut()?.game_value("state");
        let level = sv.level()?;
        let bodies = slots
            .iter()
            .filter_map(|&slot| {
                let ps = level.pm_state(slot)?;
                let live = ps.pm_type == 0
                    && ps.other_flags & vcod_cod4::pmove::POF_PLAYER != 0
                    && !level.rt.client_vitals(slot).dead
                    && state == "playing";
                let at = live.then(|| Vec3::from(<[f32; 3]>::from(ps.origin)));
                Some((slot, at, holds.get(&slot).copied().unwrap_or(false)))
            })
            .collect();
        Some(Sample {
            ended: state == "postgame",
            errors: level.rt.aborts(),
            state,
            bodies,
        })
    }
}

/// `sv_mapRotation` naming `map` once per gametype after the first, then
/// the first again.
pub(crate) fn rotation(map: &str, gametypes: &[String]) -> String {
    gametypes
        .iter()
        .skip(1)
        .chain(std::iter::once(&gametypes[0]))
        .map(|g| format!("gametype {g} map {map}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The sweep's client, never drawn: it fires in bursts and walks now and then, so the own weapon's
/// events, sounds and effects run, until the server is done.
fn play(mut rig: Rig, shared: &Shared) -> anyhow::Result<()> {
    while !shared.done.load(Ordering::Relaxed) {
        rig.frame()?;
        if rig.spawned() {
            if let Some(p) = shared.pairs.lock().unwrap().get_mut(&rig.gametype()) {
                p.client_spawned = true;
            }
            let ms = (rig.time * 1000.0) as u32;
            rig.key(Action::Attack, ms % 1200 < 300);
            rig.key(Action::Forward, ms % 5000 < 1500);
        } else if rig.menu_open() {
            rig.answer_menu();
        } else {
            rig.sess.release_keys();
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    rig.sess.shutdown();
    for e in rig.errors.lock().unwrap().iter() {
        log::warn!("wgpu: {e}");
    }
    Ok(())
}

/// The soak's player: the inputs a person sends, decided once a frame
/// before the pump.
pub(crate) struct Player {
    rng: SoakRng,
    pub(crate) gametype: String,
    /// Since the gamestate's gametype changed: a load's frames are
    /// stalls of their own.
    pub(crate) level_at: f32,
    alive: bool,
    /// The nav path left to walk, nearest first.
    path: Vec<Vec3>,
    /// Where the feet were when they last moved, and when.
    moved: (Vec3, f32),
    next_frag: f32,
    frag_until: f32,
    next_scores: f32,
    scores_until: f32,
    next_menu: f32,
    menu_until: Option<f32>,
}

/// pmove's standing eye height: the feet under the drawn eye.
const EYE: f32 = 60.0;

impl Player {
    /// When the level `gametype` names began: now when the frame just
    /// run brought it (its gamestate's loads land in that frame).
    pub(crate) fn level_at(&self, gametype: &str, now: f32) -> f32 {
        match gametype == self.gametype {
            true => self.level_at,
            false => now,
        }
    }

    pub(crate) fn new(seed: u64) -> Player {
        Player {
            rng: SoakRng::new(seed),
            gametype: String::new(),
            level_at: 0.0,
            alive: false,
            path: Vec::new(),
            moved: (Vec3::ZERO, 0.0),
            next_frag: 0.0,
            frag_until: 0.0,
            next_scores: 0.0,
            scores_until: 0.0,
            next_menu: 0.0,
            menu_until: None,
        }
    }

    /// A random node's path from the feet, or none off the graph.
    fn plan(&mut self, graph: &vcod_server::nav::NavGraph, feet: Vec3) -> Vec<Vec3> {
        let Some(from) = graph.nearest(feet.into()) else {
            return Vec::new();
        };
        if graph.is_empty() {
            return Vec::new();
        }
        let to = self.rng.next() % graph.len() as u32;
        let mut path: Vec<Vec3> = graph
            .path_toward(from, to)
            .unwrap_or_default()
            .into_iter()
            .map(|n| graph.nodes[n as usize])
            .collect();
        path.reverse();
        path
    }

    /// This frame's keys, view turn, board and menu.
    pub(crate) fn act(
        &mut self,
        rig: &mut Rig,
        graph: Option<&vcod_server::nav::NavGraph>,
        p: &mut SoakPair,
    ) {
        let time = rig.time as f32;
        let gametype = rig.gametype();
        if gametype != self.gametype {
            self.gametype = gametype;
            self.level_at = time;
            self.alive = false;
        }
        let pm_type = rig.pm_type();
        let spawned = rig.spawned();
        // The Esc menu, opened while playing, goes again after two
        // seconds (`onEsc`).
        if let Some(until) = self.menu_until {
            if time >= until {
                self.menu_until = None;
                if rig.menu_open() {
                    rig.escape();
                }
            }
            return;
        }
        if spawned && !self.alive {
            self.alive = true;
            p.spawns += 1;
            self.path.clear();
            self.moved = (rig.cam.pos, time);
            self.next_frag = time + self.rng.secs(4.0, 12.0);
            self.next_scores = time + self.rng.secs(6.0, 20.0);
            self.next_menu = time + self.rng.secs(10.0, 40.0);
        }
        if !spawned {
            if self.alive && matches!(pm_type, 6..=8) {
                p.deaths += 1;
            }
            if self.alive {
                self.alive = false;
                rig.sess.release_keys();
                if self.scores_until > time {
                    rig.apply(Effect::Scores(false));
                    self.scores_until = 0.0;
                }
            }
            if rig.menu_open() {
                rig.answer_menu();
            } else {
                // A dead or spectating player taps fire: a respawn
                // button, a followed player cycled.
                rig.key(Action::Attack, (time * 1000.0) as u32 % 1000 < 100);
            }
            return;
        }
        let feet = rig.cam.pos - Vec3::Z * EYE;
        // The path: the next waypoint once within reach, a new path when
        // it ran out or the feet held still four seconds.
        if feet.distance(self.moved.0) > 16.0 {
            self.moved = (feet, time);
        }
        let still = time - self.moved.1;
        while let Some(w) = self.path.last() {
            if (*w - feet).truncate().length() < 40.0 && (w.z - feet.z).abs() < 72.0 {
                self.path.pop();
                p.reached += 1;
            } else {
                break;
            }
        }
        if (self.path.is_empty() || still > 4.0)
            && let Some(g) = graph
        {
            self.path = self.plan(g, feet);
            self.moved = (feet, time);
            if !self.path.is_empty() {
                p.paths += 1;
            }
        }
        let ms = (time * 1000.0) as u32;
        match self.path.last() {
            Some(w) => {
                let d = *w - feet;
                rig.cam.yaw = d.y.atan2(d.x);
                rig.cam.pitch = 0.0;
            }
            // Off the graph: wander.
            None => rig.cam.yaw += 0.02,
        }
        rig.key(Action::Forward, true);
        rig.key(Action::Jump, still > 1.5 && ms % 700 < 50);
        rig.key(Action::Attack, ms % 1500 < 250);
        // A frag now and then: held 0.4 s and let go.
        if time >= self.next_frag {
            self.next_frag = time + self.rng.secs(10.0, 20.0);
            self.frag_until = time + 0.4;
            p.frags += 1;
        }
        rig.key(Action::Frag, time < self.frag_until);
        // The board for a second and a half.
        if time >= self.next_scores {
            self.next_scores = time + self.rng.secs(15.0, 30.0);
            self.scores_until = time + 1.5;
            rig.apply(Effect::Scores(true));
            p.scores += 1;
        } else if self.scores_until > 0.0 && time >= self.scores_until {
            self.scores_until = 0.0;
            rig.apply(Effect::Scores(false));
        }
        if time >= self.next_menu && !rig.menu_open() {
            self.next_menu = time + self.rng.secs(25.0, 45.0);
            rig.sess.release_keys();
            if rig.escape() {
                p.menus += 1;
                self.menu_until = Some(time + 2.0);
            }
        }
    }
}

/// [`Player`] decides the frame's input, then the rig's frame runs, drawn at most `render_hz` times
/// a second. Each frame's CPU side, the render apart, is timed.
pub(crate) fn play_soak(
    mut rig: Rig,
    map: &str,
    shared: &Shared,
    opts: SoakOpts,
) -> anyhow::Result<()> {
    // `VCOD_FRAME_PROFILE=<path>` profiles the frames by stage, one map a run.
    crate::frame_prof::init();
    let seed = map.bytes().fold(0x9e37_79b9_7f4a_7c15u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    });
    let mut me = Player::new(seed);
    let every = Duration::from_secs_f32(1.0 / opts.render_hz.max(0.1));
    let mut next_render = Instant::now();
    let mut audio_was = rig.audio.stats();
    while !shared.done.load(Ordering::Relaxed) {
        let now = Instant::now();
        let graph = shared.graph.lock().unwrap().clone();
        let mut frame = SoakPair::default();
        me.act(&mut rig, graph.as_deref(), &mut frame);
        let warm = warm_counts(&rig.r);
        let (drawn, vm) = rig.frame()?;
        let mut render_ms = 0.0;
        if now >= next_render {
            let t0 = Instant::now();
            rig.r.render(drawn, vm);
            render_ms = t0.elapsed().as_secs_f32() * 1000.0;
            next_render = now + every;
            frame.renders = 1;
        }
        crate::frame_prof::end_frame();
        let gametype = rig.gametype();
        let time = rig.time as f32;
        let tally = Tally {
            parts: &rig.parts,
            render_ms,
            time,
            level_at: me.level_at(&gametype, time),
            errors: &rig.errors,
            audio: &rig.audio,
            warm: [warm, warm_counts(&rig.r)],
        };
        tally.add(&mut frame, &mut audio_was, shared, &gametype);
        let spent = now.elapsed();
        std::thread::sleep(Duration::from_millis(16).saturating_sub(spent));
    }
    crate::frame_prof::flush();
    rig.sess.shutdown();
    Ok(())
}

impl SoakPair {
    /// A frame's counts added in.
    fn add(&mut self, f: &SoakPair) {
        for (k, n) in &f.wgpu {
            *self.wgpu.entry(k.clone()).or_default() += n;
        }
        for (k, n) in &f.stalls {
            *self.stalls.entry(k.clone()).or_default() += n;
        }
        self.spawns += f.spawns;
        self.deaths += f.deaths;
        self.frags += f.frags;
        self.scores += f.scores;
        self.menus += f.menus;
        self.paths += f.paths;
        self.reached += f.reached;
        self.frames += f.frames;
        self.renders += f.renders;
        self.worst_ms = self.worst_ms.max(f.worst_ms);
        self.render_stalls += f.render_stalls;
        self.audio_miss += f.audio_miss;
        self.builds += f.builds;
        self.build_worst_ms = self.build_worst_ms.max(f.build_worst_ms);
    }
}

/// One soak frame's cost and what it raised, added to its pair.
pub(crate) struct Tally<'a> {
    /// The frame's CPU parts by name, in ms; the render apart.
    pub(crate) parts: &'a [(&'static str, f32)],
    pub(crate) render_ms: f32,
    pub(crate) time: f32,
    /// When the client's gametype last changed: [`Player::level_at`],
    /// or the frame's own time when the frame brought a new one.
    pub(crate) level_at: f32,
    pub(crate) errors: &'a crate::renderer::headless::Errors,
    pub(crate) audio: &'a crate::audio::AudioSystem,
    /// The renderer's mark materials and fx images before and after the
    /// frame ([`warm_counts`]).
    pub(crate) warm: [(usize, usize); 2],
}

impl Tally<'_> {
    /// `frame` (what the player did this frame) closed and added to
    /// `gametype`'s pair; `audio_was` the audio's counts a frame ago.
    pub(crate) fn add(
        &self,
        frame: &mut SoakPair,
        audio_was: &mut crate::audio::AudioStats,
        shared: &Shared,
        gametype: &str,
    ) {
        let cpu: f32 = self.parts.iter().map(|p| p.1).sum();
        if cpu.max(self.render_ms) > *CLIENT_LOG_MS {
            eprintln!(
                "client frame {gametype} (run {:.1} s): cpu {cpu:.1} ms render {:.1} ms: {:?}",
                RUN_START.elapsed().as_secs_f32(),
                self.render_ms,
                self.parts
            );
        }
        frame.frames = 1;
        frame.worst_ms = cpu;
        if cpu > STALL_MS {
            let part = self
                .parts
                .iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap()
                .0;
            // What the player did this frame, when anything.
            let did = [
                (frame.spawns > 0, "spawn"),
                (frame.scores > 0, "board"),
                (frame.menus > 0, "esc"),
                (frame.frags > 0, "frag"),
                (self.time - self.level_at < 5.0, "level start"),
            ]
            .iter()
            .filter(|d| d.0)
            .map(|d| d.1)
            .collect::<Vec<_>>()
            .join(", ");
            let key = match did.is_empty() {
                true => part.to_string(),
                false => format!("{part} ({did})"),
            };
            frame.stalls.insert(key, 1);
        }
        if self.warm[1] != self.warm[0] && self.time - self.level_at > 5.0 {
            frame.builds = 1;
            frame.build_worst_ms = cpu;
        }
        frame.render_stalls = (self.render_ms > STALL_MS) as u32;
        for e in self.errors.lock().unwrap().drain(..) {
            *frame.wgpu.entry(shape(&e)).or_default() += 1;
        }
        let a = self.audio.stats();
        frame.audio_miss = a.misses - audio_was.misses;
        *audio_was = a;
        if let Some(p) = shared.pairs.lock().unwrap().get_mut(gametype) {
            if frame.spawns > 0 {
                p.client_spawned = true;
            }
            p.soak.add(frame);
        }
    }
}

/// The soak's table, then its own findings ranked by count.
fn soak_report(results: &BTreeMap<String, BTreeMap<String, Pair>>, gametypes: &[String]) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "| map | gametype | secs | spawns | deaths | frags | board | esc | paths (wp) | frames | stalls | worst ms | renders (slow) | wgpu | audio miss | notes c/s | server stalls, on CPU (worst ms at s) | RSS MB | first-use builds (worst ms) |"
    );
    let _ = writeln!(o, "|{}", "---|".repeat(19));
    for (map, pairs) in results {
        for g in gametypes {
            let empty = Pair::default();
            let p = pairs.get(g).unwrap_or(&empty);
            let s = &p.soak;
            let rss = s
                .rss
                .map_or("-".to_string(), |(a, b)| format!("{a} -> {b}"));
            let _ = writeln!(
                o,
                "| {map} | {g} | {:.0} | {} | {} | {} | {} | {} | {} ({}) | {} | {} | {:.0} | {} ({}) | {} | {} | {}/{} | {}, {} ({:.0} at {:.0}) | {rss} | {} ({:.0}) |",
                p.secs,
                s.spawns,
                s.deaths,
                s.frags,
                s.scores,
                s.menus,
                s.paths,
                s.reached,
                s.frames,
                s.stalls.values().sum::<u32>(),
                s.worst_ms,
                s.renders,
                s.render_stalls,
                s.wgpu.values().sum::<u32>(),
                s.audio_miss,
                s.client_notes.values().sum::<u32>(),
                s.server_notes.values().sum::<u32>(),
                s.server_stalls,
                s.server_cpu_stalls,
                s.server_worst_ms,
                s.server_worst_at,
                s.builds,
                s.build_worst_ms,
            );
        }
    }
    let mut rank = |title: &str, f: &dyn Fn(&SoakPair) -> Vec<(String, u32)>| {
        let mut all: BTreeMap<String, (u32, Vec<String>)> = BTreeMap::new();
        for (map, pairs) in results {
            for (g, p) in pairs {
                for (k, n) in f(&p.soak) {
                    let e = all.entry(k).or_default();
                    e.0 += n;
                    e.1.push(format!("{map}/{g}"));
                }
            }
        }
        let mut v: Vec<_> = all.into_iter().collect();
        v.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
        let _ = writeln!(o, "\n## {title}\n");
        for (k, (n, at)) in v {
            let pairs = if at.len() > 6 {
                format!("{} pairs", at.len())
            } else {
                at.join(", ")
            };
            let _ = writeln!(o, "- {n} x `{k}` ({pairs})");
        }
    };
    let list = |m: &BTreeMap<String, u32>| m.iter().map(|(k, n)| (k.clone(), *n)).collect();
    rank("wgpu validation errors", &|s| list(&s.wgpu));
    rank("Client notes", &|s| list(&s.client_notes));
    rank("Server notes", &|s| list(&s.server_notes));
    rank("Client stalls, by part", &|s| list(&s.stalls));
    o
}

/// The table, then every distinct script error and warning ranked by
/// count over the whole sweep with the pairs it came on.
fn report(results: &BTreeMap<String, BTreeMap<String, Pair>>, gametypes: &[String]) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "| map | gametype | load | end | rotate | client spawn | script errors | stall % | client warn | server warn | panic |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|---|---|---|");
    let yn = |b: bool| if b { "yes" } else { "**no**" };
    for (map, pairs) in results {
        for g in gametypes {
            let empty = Pair::default();
            let p = pairs.get(g).unwrap_or(&empty);
            let errors: u32 = p.errors.values().sum::<u32>() + p.errors_past_cap;
            let _ = writeln!(
                o,
                "| {map} | {g} | {} | {} | {}{} | {} | {errors} ({} distinct) | {:.1} | {} | {} | {} |",
                yn(p.loaded),
                yn(p.ended),
                yn(p.rotated),
                if p.forced { " (forced)" } else { "" },
                yn(p.client_spawned),
                p.errors.len(),
                100.0 * p.stalled as f64 / p.playing.max(1) as f64,
                p.client_warn.values().sum::<u32>(),
                p.server_warn.values().sum::<u32>(),
                if p.panics.is_empty() {
                    "".to_string()
                } else {
                    p.panics.join("; ").replace('|', "/")
                },
            );
        }
    }
    let mut rank = |title: &str, f: &dyn Fn(&Pair) -> Vec<(String, u32)>| {
        let mut all: BTreeMap<String, (u32, Vec<String>)> = BTreeMap::new();
        for (map, pairs) in results {
            for (g, p) in pairs {
                for (k, n) in f(p) {
                    let e = all.entry(k).or_default();
                    e.0 += n;
                    e.1.push(format!("{map}/{g}"));
                }
            }
        }
        let mut v: Vec<_> = all.into_iter().collect();
        v.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
        let _ = writeln!(o, "\n## {title}\n");
        for (k, (n, at)) in v {
            let pairs = if at.len() > 6 {
                format!("{} pairs", at.len())
            } else {
                at.join(", ")
            };
            let _ = writeln!(o, "- {n} x `{k}` ({pairs})");
        }
    };
    rank("Script errors", &|p| {
        p.errors.iter().map(|(k, n)| (k.clone(), *n)).collect()
    });
    rank("Client warnings", &|p| {
        p.client_warn.iter().map(|(k, n)| (k.clone(), *n)).collect()
    });
    rank("Server warnings", &|p| {
        p.server_warn.iter().map(|(k, n)| (k.clone(), *n)).collect()
    });
    o
}
