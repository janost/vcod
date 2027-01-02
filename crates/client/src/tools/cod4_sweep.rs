//! The soaks' harness, and the CoD4 map sweep, a soak of every gametype in short: per map, an
//! in-process vcod-server with six shooting bots rotates through the gametypes (the first one again
//! last) while one client plays it into a headless renderer (docs/dev/testing.md, "CoD4 map sweep",
//! "Soaks"). A level lasts `VCOD_SOAK_MINUTES`; one that does not end is forced on after
//! `VCOD_SWEEP_LEVEL_SECS`, 150 past it. `VCOD_SOAK_RENDER_HZ` frames a second are drawn.
//! `VCOD_SWEEP_JOBS` maps run at once (3), up to 5 GB each. A run with a bad pair ([`Pair::bad`])
//! exits 1.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glam::Vec3;
use vcod_server::bots::{Still, StillWindow};
use vcod_server::cod4::{Cod4Config, Cod4Game, Cod4Server};
use vcod_server::engine::NetNow;
use vcod_server::engine::bots::BotGame;
use vcod_server::engine::conn::ConnGame;
use vcod_server::engine::{Engine, GameModule};

use crate::console::shell::Effect;
use crate::play::cod1_soak::{SoakRng, rss_mb};
use crate::play::input::Action;
use crate::play::rig::{Rig, SOAKER, warm_counts};

const STOCK_GAMETYPES: [&str; 6] = ["war", "dm", "sd", "sab", "dom", "koth"];
pub(crate) const BOTS: usize = 6;
/// bot_match's stall window: 240 ticks of 50 ms.
const STALL_WINDOW: usize = 240;

/// The warnings and errors of threads with no map's log: the thread's name and the line.
pub(crate) static LOG: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// A line logged on a map's server or client thread.
struct Line {
    client: bool,
    /// The server's level when it was logged.
    level: usize,
    text: String,
}

#[derive(Default)]
struct MapLog {
    /// The server's level under way.
    level: AtomicUsize,
    lines: Mutex<Vec<Line>>,
}

thread_local! {
    /// The map's log and whether this thread is its client's.
    static SINK: RefCell<Option<(Arc<MapLog>, bool)>> = const { RefCell::new(None) };
}

struct Collect;

impl log::Log for Collect {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
            || (m.level() <= log::Level::Debug && m.target().starts_with("vcod"))
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = format!("{} {}: {}", r.level(), r.target(), r.args());
        if r.level() > log::Level::Warn && !names_a_problem(&r.args().to_string()) {
            return;
        }
        SINK.with_borrow(|sink| match sink {
            Some((map, client)) => map.lines.lock().unwrap().push(Line {
                client: *client,
                level: map.level.load(Ordering::Relaxed),
                text: line,
            }),
            None => {
                let thread = std::thread::current().name().unwrap_or("").to_string();
                LOG.lock().unwrap().push((thread, line));
            }
        });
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

/// Files the log up to `level` in [`LOG`].
pub(super) fn collect_log(level: log::LevelFilter) {
    if log::set_logger(&COLLECT).is_ok() {
        log::set_max_level(level);
    }
}

/// One level of a map's rotation: what each side counted, and its log.
#[derive(Default)]
struct Pair {
    gametype: String,
    server: ServerTally,
    client: ClientTally,
    client_warn: BTreeMap<String, u32>,
    server_warn: BTreeMap<String, u32>,
    /// The debug lines that name a problem ([`names_a_problem`]).
    client_notes: BTreeMap<String, u32>,
    server_notes: BTreeMap<String, u32>,
    panics: Vec<String>,
}

impl Pair {
    /// What fails the run. Warnings and the stall share do not.
    fn bad(&self) -> bool {
        let s = &self.server;
        !s.ended
            || s.forced
            || self.client.spawns == 0
            || !self.panics.is_empty()
            || !s.errors.is_empty()
            || s.errors_past_cap > 0
            || !self.client.wgpu.is_empty()
    }
}

#[derive(Default, Clone)]
struct ServerTally {
    loaded: bool,
    /// `postgame` seen.
    ended: bool,
    /// The next level loaded without the run forcing it.
    rotated: bool,
    forced: bool,
    secs: f32,
    /// Script errors by place, and how many went past the VM's record cap.
    errors: BTreeMap<String, u32>,
    errors_past_cap: u32,
    playing: u64,
    stalled: u64,
    /// Ticks past [`STALL_MS`] (a load excluded), those of them past it on a CPU, the worst, and
    /// the seconds into the level it came.
    stalls: u32,
    cpu_stalls: u32,
    worst_ms: f32,
    worst_at: f32,
    /// The process's resident set at the level's first and last sample, MB.
    rss: Option<(u64, u64)>,
}

/// One frame's counts, or a level's.
#[derive(Default, Clone)]
struct ClientTally {
    /// wgpu validation errors, by text.
    wgpu: BTreeMap<String, u32>,
    spawns: u32,
    deaths: u32,
    frags: u32,
    scores: u32,
    menus: u32,
    /// Nav paths set out on, and the waypoints reached.
    paths: u32,
    reached: u32,
    frames: u64,
    renders: u64,
    /// Frames whose CPU side passed [`STALL_MS`], by the part that took longest, and the worst.
    stalls: BTreeMap<String, u32>,
    worst_ms: f32,
    /// The renderer's own `render` past [`STALL_MS`] (lavapipe: slow by nature, so reported apart).
    render_stalls: u32,
    /// Audio cues whose alias is not in the table (the audio has no output, so nothing counts as
    /// played).
    audio_miss: u64,
    /// Frames past the level's first 5 s that built a mark material or loaded an fx image (first
    /// use in play), and the worst such frame.
    builds: u32,
    build_worst_ms: f32,
}

impl ClientTally {
    fn add(&mut self, f: &ClientTally) {
        for (sum, by) in [(&mut self.wgpu, &f.wgpu), (&mut self.stalls, &f.stalls)] {
            for (k, n) in by {
                *sum.entry(k.clone()).or_default() += n;
            }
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

/// Each map's pairs, by level.
type Results = BTreeMap<String, Vec<Pair>>;

/// A frame or tick past this is a stall a player sees.
pub(crate) const STALL_MS: f32 = 100.0;

/// Stamps the lines past `VCOD_SOAK_TICK_LOG_MS`, so a server tick lines up
/// with the client frame beside it.
static RUN_START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

/// `VCOD_SOAK_CLIENT_LOG_MS`: each client frame whose CPU side or render
/// passed it goes to the log with its parts (off by default).
static CLIENT_LOG_MS: std::sync::LazyLock<f32> =
    std::sync::LazyLock::new(|| env_num("VCOD_SOAK_CLIENT_LOG_MS", f32::INFINITY));

/// The run's knobs.
#[derive(Clone, Copy)]
pub(crate) struct Opts {
    /// A level's time limit.
    pub(crate) minutes: f32,
    /// Renders a second: the rest of the frame runs every frame.
    render_hz: f32,
    /// The wall seconds a level gets before the run forces `map_rotate`.
    level_secs: u64,
    /// A server tick past this goes to the log with its phases.
    tick_log_ms: f32,
    /// A logged tick says what it slept on (`tick_profile::Watch`).
    tick_watch: bool,
}

/// The bytes malloc holds for live allocations, MB (glibc's `mallinfo2`;
/// 0 elsewhere): set against the resident set, what the allocator keeps free.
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

pub(crate) fn env_list(key: &str) -> Option<Vec<String>> {
    let v = std::env::var(key).ok()?;
    Some(v.split(',').map(|s| s.trim().to_string()).collect())
}

/// `key`'s number, `default` when unset; one that does not parse ends the run.
pub(super) fn env_num<T: std::str::FromStr>(key: &str, default: T) -> T {
    match std::env::var(key) {
        Ok(v) => v
            .parse()
            .unwrap_or_else(|_| panic!("{key}={v:?} is no number")),
        Err(_) => default,
    }
}

/// What a level gets past its time limit: the prematch and a full `sab`
/// overtime (cod4-map-sweep.md 6).
const PAST_LIMIT_SECS: u64 = 150;

/// See the module doc.
pub fn cod4_map_sweep() {
    let Some(game) = Cod4::new() else {
        return;
    };
    soak(&game, &STOCK_GAMETYPES, (0.5, 1.0), "cod4-map-sweep");
}

/// The CoD4 soak (docs/dev/testing.md, "Soaks").
pub fn cod4_soak() {
    let Some(game) = Cod4::new() else {
        return;
    };
    soak(&game, &SOAK_GAMETYPES, SOAK, "cod4-soak");
}

const SOAK_GAMETYPES: [&str; 5] = ["war", "dm", "sd", "koth", "sab"];

/// A soak's minutes a level and renders a second.
pub(crate) const SOAK: (f32, f32) = (3.0, 10.0);

/// A game under the run: its stock maps, its server loaded with the bots in, and its client.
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
        minutes: f32,
    ) -> anyhow::Result<(Engine<Self::Module>, Vec<usize>)>;
    /// The client joined to `addr`.
    fn join(&self, map: &str, addr: SocketAddr) -> anyhow::Result<Rig>;
    /// `sv_serverid`: its high nibble steps on a map load.
    fn server_id(sv: &Engine<Self::Module>) -> i32;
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

/// Plays `game`'s maps through `gametypes` and writes `soak.md` and `warnings.txt` under
/// `VCOD_SWEEP_OUT` (default `tmp/<out_dir>`).
pub(crate) fn soak(
    game: &impl Game,
    gametypes: &[&str],
    (minutes, render_hz): (f32, f32),
    out_dir: &str,
) {
    collect_log(log::LevelFilter::Debug);
    std::sync::LazyLock::force(&RUN_START);
    std::sync::LazyLock::force(&CLIENT_LOG_MS);
    let minutes = env_num("VCOD_SOAK_MINUTES", minutes);
    let past_limit = (minutes * 60.0) as u64 + PAST_LIMIT_SECS;
    let opts = Opts {
        minutes,
        render_hz: env_num("VCOD_SOAK_RENDER_HZ", render_hz),
        level_secs: env_num("VCOD_SWEEP_LEVEL_SECS", past_limit),
        tick_log_ms: env_num("VCOD_SOAK_TICK_LOG_MS", STALL_MS),
        tick_watch: env_num("VCOD_SOAK_TICK_WATCH", 0) == 1,
    };
    let maps = env_list("VCOD_SWEEP_MAPS").unwrap_or_else(|| game.stock_maps());
    let gametypes = env_list("VCOD_SWEEP_GAMETYPES")
        .unwrap_or_else(|| gametypes.iter().map(|g| g.to_string()).collect());
    let jobs = env_num("VCOD_SWEEP_JOBS", 3).max(1);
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
    let results = Mutex::new(Results::new());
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
    // The threads of no map: `par_map`'s workers, CoD2's pump.
    let mut workers: BTreeMap<String, u32> = BTreeMap::new();
    for (_, line) in std::mem::take(&mut *LOG.lock().unwrap()) {
        let note = if is_note(&line) { "note " } else { "" };
        *workers
            .entry(format!("{note}{}", shape(&line)))
            .or_default() += 1;
    }
    let report = format!(
        "workers' lines: {} (warnings.txt)\n\n{}",
        sum(&workers),
        report(&results, &gametypes)
    );
    println!("{report}");
    std::fs::write(out.join("soak.md"), &report).unwrap();
    let mut all = String::new();
    for (map, pairs) in &results {
        for p in pairs {
            let g = &p.gametype;
            for (w, n) in p.client_warn.iter().chain(&p.server_warn) {
                let _ = writeln!(all, "{map} {g} {n}x {w}");
            }
            for (w, n) in p.client_notes.iter().chain(&p.server_notes) {
                let _ = writeln!(all, "{map} {g} {n}x note {w}");
            }
            for (w, n) in &p.client.wgpu {
                let _ = writeln!(all, "{map} {g} {n}x wgpu {w}");
            }
            for (e, n) in &p.server.errors {
                let _ = writeln!(all, "{map} {g} {n}x script {e}");
            }
        }
    }
    for (w, n) in &workers {
        let _ = writeln!(all, "workers {n}x {w}");
    }
    std::fs::write(out.join("warnings.txt"), all).unwrap();
    let mut bad = Vec::new();
    for (map, pairs) in &results {
        for (i, g) in gametypes.iter().enumerate() {
            // A level the run never reached is bad too.
            if pairs.get(i).is_none_or(Pair::bad) {
                bad.push(format!("{map}/{g}"));
            }
        }
    }
    if !bad.is_empty() {
        eprintln!("bad: {}", bad.join(" "));
        std::process::exit(1);
    }
}

fn is_note(line: &str) -> bool {
    !(line.starts_with("WARN") || line.starts_with("ERROR"))
}

/// What the server thread tells the client thread.
struct Shared {
    /// The pairs by level, filled by both threads.
    pairs: Mutex<Vec<Pair>>,
    log: Arc<MapLog>,
    /// The server finished its rotation (or gave up): the client leaves.
    done: AtomicBool,
    /// The client left: the server stops.
    client_gone: AtomicBool,
    /// The bots' nav graph once built, which the player walks.
    graph: Mutex<Option<Arc<vcod_server::nav::NavGraph>>>,
}

/// One map: the server and the client on their own threads, the log's
/// lines filed by the level under way.
fn run_map(game: &impl Game, map: &str, gametypes: &[String], opts: Opts) -> Vec<Pair> {
    let shared = Shared {
        pairs: Mutex::new(Vec::new()),
        log: Arc::default(),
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
                SINK.set(Some((shared.log.clone(), false)));
                serve(game, map, gametypes, opts, shared, addr_tx)
            })
            .unwrap();
        let addr = addr_rx.recv_timeout(Duration::from_secs(600));
        let cl = addr.ok().map(|addr| {
            std::thread::Builder::new()
                .name(format!("sweep-cl-{map}"))
                .spawn_scoped(sc, move || {
                    SINK.set(Some((shared.log.clone(), true)));
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        play_soak(game.join(map, addr)?, map, shared, opts.render_hz)
                    }));
                    shared.client_gone.store(true, Ordering::Relaxed);
                    r
                })
                .unwrap()
        });
        (sv.join(), cl.map(|h| h.join()))
    });
    let mut pairs = std::mem::take(&mut *shared.pairs.lock().unwrap());
    use vcod_common::contain::message;
    let failed = [
        sv.err().map(|e| format!("server: {}", message(&*e))),
        cl.and_then(|joined| match joined {
            Ok(Err(e)) | Err(e) => Some(format!("client: {}", message(&*e))),
            Ok(Ok(Err(e))) => Some(format!("client error: {e:#}")),
            Ok(Ok(Ok(()))) => None,
        }),
    ];
    // A server that panicked in its load opened no level.
    if pairs.is_empty() {
        pairs.push(Pair {
            gametype: gametypes[0].clone(),
            ..Pair::default()
        });
    }
    let last = pairs.len() - 1;
    pairs[last].panics.extend(failed.into_iter().flatten());
    for line in std::mem::take(&mut *shared.log.lines.lock().unwrap()) {
        file_line(&mut pairs[line.level], line.client, &line.text);
    }
    pairs
}

/// `line` counted on its level's pair.
fn file_line(p: &mut Pair, client: bool, line: &str) {
    // The VM's lines are counted off its abort list; one raised past the level's last sample is
    // only here, and a repeat's count follows its first line.
    let vm = [
        "gsc: thread aborted in ",
        "gsc: script error, thread runs on, in ",
    ];
    if let Some((_, rest)) = vm.iter().find_map(|m| line.split_once(m)) {
        let error = rest.split("\n*******").next().unwrap_or(rest);
        if !error.contains(" (again ") {
            p.server.errors.entry(error.to_string()).or_insert(1);
        }
        return;
    }
    let w = match (client, is_note(line)) {
        (true, false) => &mut p.client_warn,
        (false, false) => &mut p.server_warn,
        (true, true) => &mut p.client_notes,
        (false, true) => &mut p.server_notes,
    };
    *w.entry(shape(line)).or_default() += 1;
}

/// One level of the rotation as the server plays it.
struct LevelRun<'a> {
    shared: &'a Shared,
    /// Its pair's index in [`Shared::pairs`].
    index: usize,
    gametype: String,
    /// `sv_serverid`.
    id: i32,
    started: Instant,
    ended_at: Option<Instant>,
    /// Each playing bot's stall window, one place a sample.
    places: HashMap<usize, StillWindow>,
    /// Filed under [`Shared::pairs`] at each sample and at the end.
    tally: ServerTally,
}

impl<'a> LevelRun<'a> {
    fn open(shared: &'a Shared, gametype: String, id: i32) -> LevelRun<'a> {
        let tally = ServerTally {
            loaded: true,
            ..ServerTally::default()
        };
        let mut pairs = shared.pairs.lock().unwrap();
        pairs.push(Pair {
            gametype: gametype.clone(),
            server: tally.clone(),
            ..Pair::default()
        });
        LevelRun {
            shared,
            index: pairs.len() - 1,
            tally,
            gametype,
            id,
            started: Instant::now(),
            ended_at: None,
            places: HashMap::new(),
        }
    }

    fn file(&self) {
        self.shared.pairs.lock().unwrap()[self.index].server = self.tally.clone();
    }

    /// The next map loaded.
    fn close(&mut self) {
        self.tally.rotated = !self.tally.forced && self.tally.ended;
        self.tally.secs = self.started.elapsed().as_secs_f32();
        self.file();
    }

    /// A tick's time, a load's aside.
    fn timed(&mut self, tick_ms: f32, split: Option<vcod_server::tick_profile::Split>) {
        if tick_ms <= STALL_MS {
            return;
        }
        let t = &mut self.tally;
        t.stalls += 1;
        // Past it on a CPU: the server's own work, not a wait on the
        // client and lavapipe that share its process and cores.
        t.cpu_stalls += u32::from(split.is_some_and(|s| s.run_ms > STALL_MS));
        if tick_ms > t.worst_ms {
            t.worst_ms = tick_ms;
            t.worst_at = self.started.elapsed().as_secs_f32();
        }
    }

    /// The level a second on. True when it is to be moved on: it never ends, or it ended and never
    /// rotates.
    fn sample(&mut self, level: &Sample, level_secs: u64) -> bool {
        let t = &mut self.tally;
        // The script errors so far this level.
        (t.errors, t.errors_past_cap) = (BTreeMap::new(), 0);
        for e in &level.errors {
            match e.strip_prefix("... and ") {
                Some(rest) => {
                    let n = rest.split_whitespace().next();
                    t.errors_past_cap = n.and_then(|n| n.parse().ok()).unwrap_or(0);
                }
                None => *t.errors.entry(e.clone()).or_default() += 1,
            }
        }
        // Bots holding still without a reason.
        for &(slot, at, holds) in &level.bodies {
            let Some(at) = at else {
                self.places.remove(&slot);
                continue;
            };
            t.playing += SAMPLE_TICKS;
            let window = self
                .places
                .entry(slot)
                .or_insert_with(|| StillWindow::new(STALL_WINDOW / SAMPLE_TICKS as usize));
            if window.push(at, holds) == Still::Stalled {
                t.stalled += SAMPLE_TICKS;
            }
        }
        let mb = rss_mb();
        t.rss = Some((t.rss.map_or(mb, |r| r.0), mb));
        if level.ended && !t.ended {
            t.ended = true;
            self.ended_at = Some(Instant::now());
        }
        let stuck = match self.ended_at {
            Some(t) => t.elapsed() > Duration::from_secs(60),
            None => self.started.elapsed() > Duration::from_secs(level_secs),
        };
        let force = stuck && !t.forced;
        t.forced |= force;
        self.file();
        force
    }
}

/// Ticks between two looks at the level.
const SAMPLE_TICKS: u64 = 20;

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
    use vcod_server::tick_profile;
    let first = &gametypes[0];
    let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        game.start(map, gametypes, opts.minutes)
    }));
    let (mut sv, slots) = match started {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            shared.pairs.lock().unwrap().push(Pair {
                gametype: first.clone(),
                panics: vec![format!("load: {e:#}")],
                ..Pair::default()
            });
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
    sv.core.net_now = Some(NetNow {
        send: Box::new(move |to, pkt| {
            let _ = out.send_to(pkt, to);
        }),
        sleep: Box::new(std::thread::sleep),
    });

    let mut level = LevelRun::open(shared, first.clone(), S::server_id(&sv));
    let mut levels = 1;
    let mut ticks = 0u64;
    let mut next = Instant::now();
    let mut buf = [0u8; 4096];
    tick_profile::enable();
    // `VCOD_SOAK_TICK_WATCH=1`: what a logged tick slept on, and what the
    // process's other threads did meanwhile (`tick_profile::Watch`).
    let watch = opts.tick_watch.then(tick_profile::Watch::start).flatten();
    let deadline = Instant::now()
        + Duration::from_secs((opts.level_secs + 60) * (gametypes.len() as u64 + 1) + 120);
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
        next = (next + frame).max(now);
        // The log's end before a load the console or the frame may run.
        let log_at = shared.log.lines.lock().unwrap().len();
        // The tick that builds the bots' graph blocks on it by design
        // (`wait_for_graph`); a live server builds it in the background.
        let graph_ready = shared.graph.lock().unwrap().is_some();
        let sched = tick_profile::sched();
        if let Some(w) = &watch {
            w.begin();
        }
        let t0 = Instant::now();
        tick(&mut sv, now);
        let tick_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let phases = tick_profile::take();
        let waits = watch.as_ref().map(|w| w.end()).unwrap_or_default();
        let split = tick_profile::Split::since(sched, tick_ms);
        for (to, p) in sv.take_outgoing() {
            let _ = sock.send_to(&p, to);
        }
        ticks += 1;
        let id = S::server_id(&sv);
        if graph_ready && id == level.id {
            if tick_ms > opts.tick_log_ms {
                eprintln!(
                    "server tick {map} {} at {:.1} s (run {:.1} s): {tick_ms:.1} ms ({}): {}",
                    level.gametype,
                    level.started.elapsed().as_secs_f32(),
                    RUN_START.elapsed().as_secs_f32(),
                    split.map_or_else(|| "no schedstat".into(), |s| s.to_string()),
                    tick_profile::format(&phases, 1.0)
                );
                if !waits.is_empty() {
                    eprintln!("  waits: {waits}");
                }
            }
            level.timed(tick_ms, split);
        }
        // The high nibble steps on a map load, the low one on a restart.
        if id & 0xf0 != level.id & 0xf0 {
            level.close();
            levels += 1;
            // The resident set level by level, a repeated gametype too.
            eprintln!(
                "soak rss: {map} level {levels} after {}: {} MB, malloc in use {} MB",
                level.gametype,
                rss_mb(),
                heap_mb()
            );
            jemalloc_dump();
            let gametype = S::Module::cvar(&sv, "g_gametype").to_string();
            // A level logs its load before it is seen here: those lines are its own. The
            // closing load's are the first level's, the same map and gametype.
            let next = if levels > gametypes.len() {
                0
            } else {
                levels - 1
            };
            for line in &mut shared.log.lines.lock().unwrap()[log_at..] {
                if !line.client {
                    line.level = next;
                }
            }
            if levels > gametypes.len() {
                // Back to the first: the rotation ran round.
                break;
            }
            shared.log.level.store(next, Ordering::Relaxed);
            level = LevelRun::open(shared, gametype, id);
        }
        level.id = id;
        if ticks.is_multiple_of(SAMPLE_TICKS) {
            if let Some(g) = graph(&sv) {
                *shared.graph.lock().unwrap() = Some(g);
            }
            let still = holds(&sv);
            if let Some(now) = S::sample(&mut sv, &slots, &still)
                && level.sample(&now, opts.level_secs)
            {
                log::warn!("soak: {map} {} forced on ({})", level.gametype, now.state);
                sv.push_console("map_rotate");
            }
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
        vcod_cod4::testing::stock_maps(&self.install)
    }

    fn start(
        &self,
        map: &str,
        gametypes: &[String],
        minutes: f32,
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

    fn join(&self, map: &str, addr: SocketAddr) -> anyhow::Result<Rig> {
        Rig::cod4(self.install.root(), map, addr, &SOAKER)
    }

    fn server_id(sv: &Cod4Server) -> i32 {
        sv.server_id()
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
                // Frozen by the script: still on purpose.
                let frozen = ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN != 0;
                Some((
                    slot,
                    at,
                    frozen || holds.get(&slot).copied().unwrap_or(false),
                ))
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

/// The player: the inputs a person sends, decided once a frame before the pump.
struct Player {
    rng: SoakRng,
    gametype: String,
    /// Since the gamestate's gametype changed: a load's frames are
    /// stalls of their own.
    level_at: f32,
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
    fn level_at(&self, gametype: &str, now: f32) -> f32 {
        match gametype == self.gametype {
            true => self.level_at,
            false => now,
        }
    }

    fn new(seed: u64) -> Player {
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
    fn act(
        &mut self,
        rig: &mut Rig,
        graph: Option<&vcod_server::nav::NavGraph>,
        p: &mut ClientTally,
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
fn play_soak(mut rig: Rig, map: &str, shared: &Shared, render_hz: f32) -> anyhow::Result<()> {
    // `VCOD_FRAME_PROFILE=<path>` profiles the frames by stage, one map a run.
    crate::frame_prof::init();
    let seed = map.bytes().fold(0x9e37_79b9_7f4a_7c15u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    });
    let mut me = Player::new(seed);
    let every = Duration::from_secs_f32(1.0 / render_hz.max(0.1));
    let mut next_render = Instant::now();
    let mut audio_was = rig.audio.stats();
    while !shared.done.load(Ordering::Relaxed) {
        let now = Instant::now();
        let graph = shared.graph.lock().unwrap().clone();
        let mut frame = ClientTally::default();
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

/// One frame's cost and what it raised, added to its pair.
struct Tally<'a> {
    /// The frame's CPU parts by name, in ms; the render apart.
    parts: &'a [(&'static str, f32)],
    render_ms: f32,
    time: f32,
    /// When the client's gametype last changed: [`Player::level_at`],
    /// or the frame's own time when the frame brought a new one.
    level_at: f32,
    errors: &'a crate::renderer::headless::Errors,
    audio: &'a crate::audio::AudioSystem,
    /// The renderer's mark materials and fx images before and after the
    /// frame ([`warm_counts`]).
    warm: [(usize, usize); 2],
}

impl Tally<'_> {
    /// `frame` (what the player did this frame) closed and added to
    /// `gametype`'s pair; `audio_was` the audio's counts a frame ago.
    fn add(
        &self,
        frame: &mut ClientTally,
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
        let mut pairs = shared.pairs.lock().unwrap();
        if let Some(p) = pairs.iter_mut().rfind(|p| p.gametype == gametype) {
            p.client.add(frame);
        }
    }
}

/// What the player met, then how each level went, then every distinct error, warning and stall ranked
/// by count over the whole run with the pairs it came on.
fn report(results: &Results, gametypes: &[String]) -> String {
    let empty = Pair::default();
    let mut rows = Vec::new();
    for (map, pairs) in results {
        for (i, g) in gametypes.iter().enumerate() {
            let p = pairs.get(i).unwrap_or(&empty);
            rows.push((format!("| {map} | {g} |"), p));
        }
    }
    let mut o = String::new();
    let _ = writeln!(
        o,
        "| map | gametype | secs | spawns | deaths | frags | board | esc | paths (wp) | frames | stalls | worst ms | renders (slow) | wgpu | audio miss | notes c/s | server stalls, on CPU (worst ms at s) | RSS MB | first-use builds (worst ms) |"
    );
    let _ = writeln!(o, "|{}", "---|".repeat(19));
    for (name, p) in &rows {
        let (c, s) = (&p.client, &p.server);
        let rss = s
            .rss
            .map_or("-".to_string(), |(a, b)| format!("{a} -> {b}"));
        let _ = writeln!(
            o,
            "{name} {:.0} | {} | {} | {} | {} | {} | {} ({}) | {} | {} | {:.0} | {} ({}) | {} | {} | {}/{} | {}, {} ({:.0} at {:.0}) | {rss} | {} ({:.0}) |",
            s.secs,
            c.spawns,
            c.deaths,
            c.frags,
            c.scores,
            c.menus,
            c.paths,
            c.reached,
            c.frames,
            sum(&c.stalls),
            c.worst_ms,
            c.renders,
            c.render_stalls,
            sum(&c.wgpu),
            c.audio_miss,
            sum(&p.client_notes),
            sum(&p.server_notes),
            s.stalls,
            s.cpu_stalls,
            s.worst_ms,
            s.worst_at,
            c.builds,
            c.build_worst_ms,
        );
    }
    let _ = writeln!(
        o,
        "\n| map | gametype | load | end | rotate | client spawn | script errors | stall % | client warn | server warn | panic |"
    );
    let _ = writeln!(o, "|{}", "---|".repeat(11));
    let yn = |b: bool| if b { "yes" } else { "**no**" };
    for (name, p) in &rows {
        let s = &p.server;
        let _ = writeln!(
            o,
            "{name} {} | {} | {}{} | {} | {} ({} distinct) | {:.1} | {} | {} | {} |",
            yn(s.loaded),
            yn(s.ended),
            yn(s.rotated),
            if s.forced { " (forced)" } else { "" },
            yn(p.client.spawns > 0),
            sum(&s.errors) + s.errors_past_cap,
            s.errors.len(),
            100.0 * s.stalled as f64 / s.playing.max(1) as f64,
            sum(&p.client_warn),
            sum(&p.server_warn),
            p.panics.join("; ").replace('|', "/"),
        );
    }
    rank(&mut o, results, "wgpu validation errors", |p| {
        &p.client.wgpu
    });
    rank(&mut o, results, "Client notes", |p| &p.client_notes);
    rank(&mut o, results, "Server notes", |p| &p.server_notes);
    rank(&mut o, results, "Client stalls, by part", |p| {
        &p.client.stalls
    });
    rank(&mut o, results, "Script errors", |p| &p.server.errors);
    rank(&mut o, results, "Client warnings", |p| &p.client_warn);
    rank(&mut o, results, "Server warnings", |p| &p.server_warn);
    o
}

fn sum(counts: &BTreeMap<String, u32>) -> u32 {
    counts.values().sum()
}

/// What `pick` counts, summed over the pairs and the most first.
fn rank(
    o: &mut String,
    results: &Results,
    title: &str,
    pick: impl Fn(&Pair) -> &BTreeMap<String, u32>,
) {
    let mut all: BTreeMap<&str, (u32, Vec<String>)> = BTreeMap::new();
    for (map, pairs) in results {
        for p in pairs {
            let g = &p.gametype;
            for (k, n) in pick(p) {
                let e = all.entry(k).or_default();
                e.0 += n;
                e.1.push(format!("{map}/{g}"));
            }
        }
    }
    let mut v: Vec<_> = all.into_iter().collect();
    v.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
    let _ = writeln!(o, "\n## {title}\n");
    for (k, (n, at)) in v {
        let pairs = match at.len() {
            7.. => format!("{} pairs", at.len()),
            _ => at.join(", "),
        };
        let _ = writeln!(o, "- {n} x `{k}` ({pairs})");
    }
}
