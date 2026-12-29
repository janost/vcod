//! `vcod-server`, the dedicated server for CoD1 1.1 and 1.5, United
//! Offensive, CoD2 1.3 and CoD4 1.7. Answers browsers, accepts retail
//! clients, runs the stock gametype scripts on the gsc VM and sends
//! delta-compressed snapshots.

mod config;

use anyhow::{Context, Result, bail};
use clap::parser::ValueSource;
use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser};
use std::collections::BTreeSet;
use std::net::UdpSocket;
use std::path::Path;
use std::time::{Duration, Instant};
use vcod_common::game::Game;
use vcod_common::game_dir::{Home, no_such_map};
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::pk3::Pk3Fs;
use vcod_server::engine::bans::BanFile;
use vcod_server::engine::console::ConsoleGame;
use vcod_server::engine::rotation::{End, Keywords, Walk, Words, rotate};
use vcod_server::engine::{Arrival, Engine, GameModule};
use vcod_server::{Server, ServerConfig};

#[derive(Parser)]
#[command(about = env!("CARGO_PKG_DESCRIPTION"), version = env!("VCOD_VERSION"))]
struct Args {
    /// Map name, e.g. mp_carentan. Default: the first of `sv_mapRotation`
    #[arg(default_value = "", hide_default_value = true)]
    map: String,
    /// Game install; defaults to $COD_DIR, else the executable's directory
    #[arg(long, default_value_os_t = vcod_common::game_dir::default_game_dir())]
    game_dir: std::path::PathBuf,
    /// Write the logs, bans and kept nav graphs into this folder, and read
    /// mods there too, over the install's. Default: a folder of your own when
    /// the install takes no file
    #[arg(long)]
    home: Option<std::path::PathBuf>,
    /// CoD1 and CoD2: the data directory under the install, main by default
    #[arg(long, default_value = "main")]
    mod_dir: String,
    /// Which game to run: cod1 (1.1 and 1.5), uo, cod2 or cod4. Defaults to
    /// what the game dir holds, or to uo when the program's name contains uo
    #[arg(long)]
    game: Option<vcod_common::game::GameFlag>,
    /// UDP port
    #[arg(long, default_value_t = 28960)]
    port: u16,
    /// sv_hostname
    #[arg(long, default_value = "vcod")]
    hostname: String,
    /// sv_maxclients, 1 to 64; bots count
    #[arg(long, default_value_t = 8,
          value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=64))]
    max_clients: usize,
    /// Game type: dm, tdm, sd, ... Default dm, war on CoD4
    #[arg(long)]
    gametype: Option<String>,
    /// CoD1, UO and CoD2: run a .gsc file from disk as the game type
    #[arg(long, value_name = "FILE")]
    gametype_script: Option<std::path::PathBuf>,
    /// CoD4: a directory of loose .gsc files that replace the game's own
    #[arg(long, value_name = "DIR")]
    script_dir: Option<std::path::PathBuf>,
    /// CoD1: scripted entities that exercise the packet-entity wire path.
    /// 0 is off.
    #[arg(long, default_value_t = 0, help_heading = "Developer")]
    test_entities: usize,
    /// Bots to add at start. Each takes a client slot; 0 is off. They fight
    /// unless --bots-peaceful (docs/bots.md).
    #[arg(long, default_value_t = 0)]
    bots: usize,
    /// The bots walk and play objectives but do not shoot
    #[arg(long)]
    bots_peaceful: bool,
    /// A cvar to set, retail's `+set name value`; repeatable, e.g.
    /// `--set scr_friendlyfire=1`. Every one is set before the scripts load;
    /// one placed after the map is set again once the level has loaded, over
    /// what the scripts wrote, as retail runs `+map x +set ...`.
    #[arg(long = "set", value_name = "NAME=VALUE")]
    set: Vec<String>,
    /// A server config, retail's `+exec server.cfg`, read before the first
    /// level loads; repeatable. Looked for in the working directory, then in
    /// the folder of the mod and of the game. `--set` and the other flags
    /// outrank it.
    #[arg(long, value_name = "FILE")]
    config: Vec<std::path::PathBuf>,
    /// File that keeps `banUser`/`banClient` bans: retail's `ban.txt`, a
    /// guid and the banned name a line, the guid an off-LAN client's IPv4
    /// address as an integer (CoD4: the client's GUID). A list in vcod's
    /// older `<ip> <name>` lines is rewritten on load. Default: `ban.txt`
    /// beside `games_mp.log`.
    #[arg(long)]
    ban_file: Option<std::path::PathBuf>,
    /// Where the bots' navigation graphs are kept between runs, keyed by
    /// the map file and this binary. Default: navcache/ beside the binary,
    /// unless that is inside the game dir, where none is kept.
    #[arg(long)]
    nav_cache: Option<std::path::PathBuf>,
    /// CoD1 and UO: load only the install's stock retail paks (the patch's numbered paks,
    /// their `localized_*` ones, UO's map pack) and ignore every other pk3:
    /// third-party maps, `zzz_*` mods, downloads. Refuses `fs_game`.
    #[arg(long)]
    vanilla: bool,
    /// Leave stdin alone. By default each line on stdin runs as a server
    /// command, as on retail's dedicated servers.
    #[arg(long)]
    no_console: bool,
    /// stdin is the pipe of the client that started this server (Start New
    /// Server): its end, the client gone, runs `quit`.
    #[arg(long, hide = true, conflicts_with = "no_console")]
    quit_on_eof: bool,

    /// Log one line per snapshot per client: send interval, the serverTime and
    /// commandTime a client predicts from, the usercmds consumed, and whether
    /// the frame went out as a delta. Also one `tick:` line per second: the
    /// slowest tick and how far the loop ran behind its schedule.
    #[arg(long, help_heading = "Developer")]
    trace: bool,
    /// CoD1 and UO: write every player's input and the snapshots sent to
    /// this file
    #[arg(long, value_name = "PATH", help_heading = "Developer")]
    client_log: Option<std::path::PathBuf>,

    /// The `--set`s written after the map.
    #[arg(skip)]
    after_map: Vec<(String, String)>,
    /// What the `--config` files hold, their sets moved to `set`.
    #[arg(skip)]
    file: config::Config,
    /// The walk over `sv_mapRotation` that named the map, without a `<map>`.
    #[arg(skip)]
    rotated: Option<Walk>,
}

impl Args {
    /// The install and, once [`main`] chose it, the folder over it.
    fn files(&self) -> Home {
        Home::new(&self.game_dir, self.home.as_deref())
    }
}

/// `--nav-cache`, else `navcache/` in the home folder, else beside the
/// binary when that is not inside the game install.
fn nav_cache_dir(args: &Args) -> Option<std::path::PathBuf> {
    if let Some(dir) = &args.nav_cache {
        return Some(dir.clone());
    }
    if let Some(home) = &args.home {
        return Some(home.join("navcache"));
    }
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = exe.parent()?;
    let game = args.game_dir.canonicalize().ok()?;
    (!dir.starts_with(&game)).then(|| dir.join("navcache"))
}

/// `sv_fps 20`, the loop's slot until the game names another
/// (`GameModule::wall_frame_ms`).
const FRAME: Duration = Duration::from_millis(50);

/// How far behind the schedule one tick still catches up before the loop
/// resynchronises instead: a dedicated `Com_Frame` hands `SV_Frame` at
/// most 5000 ms (cod_lnxded 0x806d0c5).
const MAX_CATCH_UP: Duration = Duration::from_secs(5);

/// Without a bound a flood keeps the socket readable, `tick` never runs and
/// the outbox is never flushed.
const MAX_PACKETS_PER_FRAME: usize = 256;

/// Packets the reader thread holds for the tick; past this it blocks and the
/// socket's own buffer drops the excess.
const PACKET_QUEUE: usize = 4 * MAX_PACKETS_PER_FRAME;

/// The longest datagram kept: CoD1's `MAX_MSGLEN` (protocol-1.1.md), past
/// anything a client sends. vcod's bound; CoD2's `Sys_GetPacket` drops only one
/// that fills its 0x20000 buffer (0x80d5437).
const MAX_DATAGRAM: usize = 32768;

fn main() -> Result<()> {
    vcod_common::laps::steady_heap();
    // Only tests and gates read the script log.
    vcod_server::game::host::KEEP_SCRIPT_LOG.store(false, std::sync::atomic::Ordering::Relaxed);
    let matches = Args::command().get_matches();
    let mut args = Args::from_arg_matches(&matches)?;
    let chosen = vcod_common::game_dir::chosen_by(from_command_line(&matches, "game_dir"));
    let mod_dir = from_command_line(&matches, "mod_dir").then_some(args.mod_dir.as_str());
    let program = std::env::args_os().next().unwrap_or_default();
    let (game, mod_dir) =
        vcod_common::game::pick(args.game, mod_dir, &program, &args.game_dir, chosen)?;
    args.mod_dir = vcod_common::game_dir::spelled(&args.game_dir, &mod_dir);
    // Everything that can fail without the game's data fails here, before
    // a level loads for seconds.
    vcod_common::game::check_flags(&GAME_FLAGS, game, given(&matches))?;
    // A restricted (demo) install reads `demomain`, which `cod1_server` checks.
    if last_set(&args.set, "fs_restrict").is_none() {
        vcod_common::game_dir::check_install(&args.game_dir, game, &args.mod_dir, chosen)?;
    }
    let home = Home::choose(&args.game_dir, game, &args.mod_dir, args.home.as_deref())?;
    args.home = home.folder().map(Path::to_path_buf);
    read_config(&mut args, &matches, game)?;
    set_max_clients(&mut args)?;
    set_port(&mut args, from_command_line(&matches, "port"))?;
    check_args(&args)?;
    vcod_server::nav::keep_running_maps_memo_only();
    first_map(&mut args, game)?;
    vcod_server::nav::set_disk_cache(nav_cache_dir(&args));
    let mod_folder = resolve_fs_game(&mut args)?;
    if game != Game::Cod1 {
        // As `map` and `map_rotate` do there (`map_command`).
        args.map.make_ascii_lowercase();
        for pair in &mut args.set {
            if let Some((name, value)) = pair.split_once('=') {
                *pair = format!("{}={value}", vcod_server::rcon::login_cvar_name(name));
            }
        }
    }
    args.after_map = sets_after_map(&matches, &args.set);
    let tty = tty_console_wanted(&args, game);
    init_log(tty);
    let _console = vcod_common::os::no_quick_edit();
    let sock = bind(last_set(&args.set, "net_ip"), args.port)?;
    log::info!(
        "vcod-server {}{}",
        vcod_server::VERSION,
        if args.vanilla { " (vanilla)" } else { "" }
    );
    log::info!("{home}");
    for file in &args.file.files {
        log::info!("execing {}", file.display());
    }
    if let Some(line) = mod_folder {
        log::info!("{line}");
    }
    let main = std::thread::current().id();
    let default_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let on_main = thread.id() == main;
        if !ends_console(vcod_common::contain::catching(), on_main, thread.name()) {
            if vcod_common::contain::loud() {
                let who = match thread.name() {
                    _ if on_main => String::new(),
                    name => format!("{}: ", name.unwrap_or("a helper thread")),
                };
                log::error!("{who}{info}\n{}", vcod_common::contain::stack());
            }
            return;
        }
        #[cfg(unix)]
        vcod_server::tty_console::restore();
        eprintln!("vcod-server {} panicked", vcod_server::VERSION);
        default_panic(info);
        eprintln!("{}", vcod_common::contain::stack());
    }));
    let trace = args.trace;
    // Ahead of the console, which may put the terminal in raw mode.
    let interrupt = Interrupt::install()?;
    let console = (!args.no_console).then(|| {
        if args.quit_on_eof {
            vcod_server::stdin_console::StdinConsole::spawn_child(std::io::BufReader::new(
                std::io::stdin(),
            ))
        } else {
            stdin_console(tty)
        }
    });
    if game == Game::Cod2 {
        let (mut server, net) = cod2_server(args, sock)?;
        return serve(&mut server, net, console, trace, interrupt);
    }
    if game == Game::Cod4 {
        let (mut server, net) = cod4_server(args, sock)?;
        return serve(&mut server, net, console, trace, interrupt);
    }
    // On this thread, which runs the loop.
    if let Some(path) = &args.client_log {
        let header = format!(
            "vcod-server {} client log, map {}",
            vcod_server::VERSION,
            args.map
        );
        vcod_server::client_log::install(path, &header)
            .with_context(|| format!("opening --client-log {}", path.display()))?;
    }
    let (mut server, net) = cod1_server(args, sock)?;
    serve(&mut server, net, console, trace, interrupt)
}

/// Whether a panic takes the console with it: one that unwinds the main thread
/// ends the process, and the tty console's reader may hold the lock the log
/// writer takes. A boundary (`engine::contain`) or the thread's owner has the rest.
fn ends_console(catching: bool, on_main: bool, thread: Option<&str>) -> bool {
    !catching && (on_main || thread == Some(vcod_server::tty_console::THREAD))
}

/// Ctrl-C, SIGTERM, the console window's X on Windows: before the frame
/// loop one restores the terminal and exits; in it the first runs `quit`,
/// for the masters' flatline, and a second exits at once.
struct Interrupt {
    hit: std::sync::Arc<std::sync::atomic::AtomicBool>,
    serving: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Interrupt {
    fn install() -> Result<Self> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let hit = std::sync::Arc::new(AtomicBool::new(false));
        let serving = std::sync::Arc::new(AtomicBool::new(false));
        let (h, s) = (hit.clone(), serving.clone());
        let on_signal = move || {
            if !s.load(Ordering::Relaxed) || h.swap(true, Ordering::Relaxed) {
                #[cfg(unix)]
                vcod_server::tty_console::restore();
                vcod_common::os::exit(130);
            }
        };
        vcod_common::os::keep_ignored_hangup(|| ctrlc::set_handler(on_signal))
            .context("installing the Ctrl-C handler")?;
        // A load has nothing to save: false lets Windows end it.
        let (h, s) = (hit.clone(), serving.clone());
        vcod_common::os::on_console_close(move || {
            s.load(Ordering::Relaxed) && {
                h.store(true, Ordering::Relaxed);
                true
            }
        })
        .context("installing the console close handler")?;
        Ok(Interrupt { hit, serving })
    }
}

/// Whether `id` was given on the command line rather than defaulted.
fn from_command_line(matches: &ArgMatches, id: &str) -> bool {
    matches.value_source(id) == Some(ValueSource::CommandLine)
}

/// The flags only some games read, by clap id, and those games.
const GAME_FLAGS: [(&str, &[Game]); 6] = [
    ("vanilla", &[Game::Cod1]),
    ("client_log", &[Game::Cod1]),
    ("mod_dir", &[Game::Cod1, Game::Cod2]),
    ("gametype_script", &[Game::Cod1, Game::Cod2]),
    ("test_entities", &[Game::Cod1]),
    ("script_dir", &[Game::Cod4]),
];

/// The flags given, for `check_flags`: `--mod-dir main` names the default,
/// which every game reads.
fn given(matches: &ArgMatches) -> impl Fn(&str) -> bool {
    |id| {
        from_command_line(matches, id)
            && !(id == "mod_dir"
                && matches.get_one::<String>(id).map(String::as_str) == Some("main"))
    }
}

/// The pairs of `sets` written after the map: `Com_AddStartupCommands`
/// queues the command line in order, so the last of each name runs again
/// once the level is up (map-cycle doc 4.5).
fn sets_after_map(matches: &ArgMatches, sets: &[String]) -> Vec<(String, String)> {
    let at: Vec<usize> = matches.indices_of("set").into_iter().flatten().collect();
    let map = matches.index_of("map").unwrap_or(0);
    // Behind the config's.
    let sets = &sets[sets.len() - at.len()..];
    let mut after: Vec<(String, String)> = Vec::new();
    for (_, pair) in at.iter().zip(sets).filter(|(i, _)| **i > map) {
        if let Some((name, value)) = pair.split_once('=') {
            after.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            after.push((name.to_string(), value.to_string()));
        }
    }
    after
}

/// The cvars that a flag sets too, by clap id: the flag given, a config's
/// value does not count.
const FLAG_CVARS: [(&str, &str); 8] = [
    ("port", "net_port"),
    ("hostname", "sv_hostname"),
    ("max_clients", "sv_maxclients"),
    ("gametype", "g_gametype"),
    ("gametype_script", "g_gametype"),
    ("bots_peaceful", "vc_bot_shoot"),
    ("game_dir", "fs_basepath"),
    ("home", "fs_homepath"),
];

/// Reads the `--config` files, their sets in front of the command line's.
fn read_config(args: &mut Args, matches: &ArgMatches, game: Game) -> Result<()> {
    if args.config.is_empty() {
        return Ok(());
    }
    let fs_game = last_set(&args.set, "fs_game").filter(|v| !v.is_empty());
    let mut folders: Vec<&str> = (fs_game.into_iter())
        .chain([args.mod_dir.as_str(), "main"])
        .collect();
    folders.dedup();
    let from = config::Source {
        game,
        home: &args.files(),
        folders,
        cvars: config::engine_cvars(game),
    };
    let mut file = config::Config::default();
    for name in &args.config {
        file.read(name, &from)?;
    }
    let by_flag = |name: &str| {
        let mut flags = FLAG_CVARS.iter();
        flags.any(|(id, cvar)| cvar.eq_ignore_ascii_case(name) && from_command_line(matches, id))
    };
    let sets = std::mem::take(&mut file.sets).into_iter();
    let sets = sets.filter(|(name, _)| !by_flag(name));
    let sets: Vec<String> = sets.map(|(n, v)| format!("{n}={v}")).collect();
    args.set.splice(0..0, sets);
    args.file = file;
    Ok(())
}

/// Without a `<map>`: the config's `map`, else what `map_rotate` finds first in
/// `sv_mapRotation`. A `gametype` before it counts over every set, as there.
fn first_map(args: &mut Args, game: Game) -> Result<()> {
    let wire = match game {
        Game::Cod1 => set_protocol(&args.set)?,
        _ => None,
    };
    if !args.map.is_empty() {
        return Ok(());
    }
    if let Some(map) = args.file.map.take() {
        args.map = map;
        return Ok(());
    }
    let uo = wire.map_or(args.mod_dir.eq_ignore_ascii_case("uo"), Cod1Wire::is_uo);
    let words = match game {
        Game::Cod1 => Words::Cod1,
        _ => Words::Cod2,
    };
    let keywords = if uo { Keywords::Uo } else { Keywords::Base };
    let rotation = last_set(&args.set, "sv_mapRotation").unwrap_or_default();
    let mut current = last_set(&args.set, "sv_mapRotationCurrent")
        .unwrap_or_default()
        .to_string();
    let walk = rotate(rotation, &mut current, words, keywords);
    let End::Map(map) = &walk.end else {
        let file = match args.config.last() {
            Some(file) => file.display().to_string(),
            None => "a --config file".into(),
        };
        bail!(
            "no map to start with: name one (vcod-server mp_carentan), or put a line such as \
             set sv_mapRotation \"map mp_carentan\" into {file}"
        );
    };
    args.map = map.clone();
    if let Some(g) = &walk.gametype {
        args.set.push(format!("g_gametype={g}"));
    }
    args.set.push(format!("sv_mapRotationCurrent={current}"));
    args.rotated = Some(walk);
    Ok(())
}

/// What the command line sets before the first load, in order: `--set`
/// outranks the game folder and `--bots-peaceful`, the bound port outranks
/// `--set`.
fn seed_cvars(args: &Args) -> Vec<(String, String)> {
    let home = args.files();
    let mut seeds = vec![
        (
            "fs_basepath".to_string(),
            home.install().display().to_string(),
        ),
        ("fs_homepath".to_string(), home.root().display().to_string()),
    ];
    if args.bots_peaceful {
        seeds.push(("vc_bot_shoot".to_string(), "0".to_string()));
    }
    let sets = args.set.iter().filter_map(|p| p.split_once('='));
    seeds.extend(sets.map(|(n, v)| (n.to_string(), v.to_string())));
    seeds.push(("net_port".to_string(), args.port.to_string()));
    seeds
}

/// `--set sv_maxclients=` over `--max-clients`, held to the same range.
fn set_max_clients(args: &mut Args) -> Result<()> {
    if let Some(v) = last_set(&args.set, "sv_maxclients") {
        args.max_clients = v
            .trim()
            .parse()
            .ok()
            .filter(|n| (1..=64).contains(n))
            .with_context(|| format!("sv_maxclients {v:?} is not in 1..=64"))?;
    }
    Ok(())
}

/// `--set net_port=` is `--port`; two that differ end the start.
fn set_port(args: &mut Args, flag: bool) -> Result<()> {
    let Some(v) = last_set(&args.set, "net_port") else {
        return Ok(());
    };
    let port = (v.trim().parse().ok()).with_context(|| format!("net_port {v:?} is no UDP port"))?;
    if flag && port != args.port {
        bail!(
            "--port {} and --set net_port={port} disagree; pass one of them",
            args.port
        );
    }
    args.port = port;
    Ok(())
}

/// `--set fs_game=` as its folder is spelled on disk, written back for
/// everything that reads the cvar, and the line the start logs about it.
/// A folder that is not there ends the start.
fn resolve_fs_game(args: &mut Args) -> Result<Option<String>> {
    let Some(name) = last_set(&args.set, "fs_game").filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let name = vcod_common::game_dir::mod_folder(&args.files(), name)?;
    let files: BTreeSet<String> = (args.files().layer(&name).iter())
        .filter_map(|d| std::fs::read_dir(&d.path).ok())
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_ascii_lowercase())
        .collect();
    let (mut paks, mut zone) = (0, "");
    for f in files {
        paks += usize::from(f.ends_with(".pk3") || f.ends_with(".iwd"));
        if f == "mod.ff" {
            zone = " and mod.ff";
        }
    }
    let line = format!("fs_game {name}: {paks} paks{zone}");
    for pair in &mut args.set {
        if last_set(std::slice::from_ref(pair), "fs_game").is_some() {
            *pair = format!("fs_game={name}");
        }
    }
    Ok(Some(line))
}

/// The argument checks that need no game data.
fn check_args(args: &Args) -> Result<()> {
    if let Some(pair) = args.set.iter().find(|p| !p.contains('=')) {
        bail!("--set takes NAME=VALUE, got {pair:?}");
    }
    // No console line could name such a cvar again.
    let mut names = args.set.iter().filter_map(|p| p.split_once('='));
    if let Some((name, _)) = names.find(|(n, _)| !config::names_a_cvar(n)) {
        bail!("--set {name:?}: a cvar's name is one word without quotes, \\ or ;");
    }
    if args.bots > args.max_clients {
        bail!(
            "--bots {} exceeds --max-clients {}; each bot takes a real slot",
            args.bots,
            args.max_clients
        );
    }
    if args.test_entities > vcod_server::world::MAX_TEST_ENTITIES {
        bail!(
            "--test-entities {} exceeds {}, the most that fits below the map's entities",
            args.test_entities,
            vcod_server::world::MAX_TEST_ENTITIES
        );
    }
    let first_test = vcod_server::world::FIRST_TEST_ENT as usize;
    if args.test_entities > 0 && args.max_clients > first_test {
        bail!(
            "--test-entities needs --max-clients {first_test} or fewer: its entities start at {first_test}"
        );
    }
    Ok(())
}

/// Whether stdin gets CoD1's tty line editor: a terminal, `ttycon` not
/// set to 0, and CoD1, as CoD2 1.3 and CoD4 1.7 force `ttycon` off
/// (cod11-server-handshake.md, "The stdin console").
fn tty_console_wanted(args: &Args, game: vcod_common::game::Game) -> bool {
    #[cfg(unix)]
    {
        !args.no_console
            && game == vcod_common::game::Game::Cod1
            && last_set(&args.set, "ttycon")
                .is_none_or(|v| vcod_server::game::builtins::cvar::atof(v) != 0.0)
            && vcod_server::tty_console::is_tty()
    }
    #[cfg(not(unix))]
    {
        let _ = (args, game);
        false
    }
}

/// The log on stderr, control characters escaped. Under the tty console it goes
/// through the writer that takes the typed line down around each record.
fn init_log(tty: bool) {
    let mut b = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    vcod_server::logfmt::escape_controls(&mut b);
    #[cfg(unix)]
    if tty {
        use std::io::IsTerminal;
        b.target(env_logger::Target::Pipe(Box::new(
            vcod_server::tty_console::LogStderr,
        )));
        if std::env::var_os("RUST_LOG_STYLE").is_none() && std::io::stderr().is_terminal() {
            b.write_style(env_logger::WriteStyle::Always);
        }
    }
    let _ = tty;
    b.init();
}

/// The stdin console: the tty editor when [`tty_console_wanted`], else
/// the line reader.
fn stdin_console(tty: bool) -> vcod_server::stdin_console::StdinConsole {
    use vcod_server::stdin_console::StdinConsole;
    #[cfg(unix)]
    if tty {
        match StdinConsole::spawn_tty() {
            Ok(c) => return c,
            Err(e) => log::warn!("tty console: {e}"),
        }
    }
    let _ = tty;
    StdinConsole::spawn(std::io::BufReader::new(std::io::stdin()))
}

/// CoD1 (1.1, 1.5, UO): the install's paks, the map and its scripts
/// loaded, listening.
fn cod1_server(mut args: Args, sock: UdpSocket) -> Result<(Server, Net)> {
    // `FS_SetRestrictions` (0x80713e8, 1.5b 0x8075af8, UO 0x807625a): 1.1 and 1.5 search
    // `demomain` for `main`, and every pak must be the demo's, so a full install refuses to start.
    let restricted = last_set(&args.set, "fs_restrict")
        .is_some_and(|v| vcod_server::game::builtins::cvar::atof(v) != 0.0);
    let base = if restricted && args.mod_dir.eq_ignore_ascii_case("main") {
        "demomain"
    } else {
        args.mod_dir.as_str()
    };
    if restricted {
        log::info!("Running in restricted demo mode.");
    }
    let dir = args.game_dir.join(base);
    // `--set fs_game=<dir>` layers that directory over the base, as
    // retail's `+set fs_game` does; the last one wins, as `--set` does.
    let fs_game = last_set(&args.set, "fs_game").filter(|v| !v.is_empty());
    if args.vanilla
        && let Some(g) = fs_game
    {
        bail!("--vanilla runs no mod, but fs_game is {g}");
    }
    let dirs = args.files().search(Game::Cod1, base, fs_game);
    let fs = std::rc::Rc::new(
        Pk3Fs::open_dirs(Game::Cod1, dirs, None, args.vanilla)
            .with_context(|| format!("opening game data in {}", dir.display()))?,
    );
    if restricted {
        if let Some(p) = fs.paks().find(|p| p.checksum as u32 != DEMO_PAK_CHECKSUM) {
            bail!("Corrupted pak0.pk3: {}", p.checksum as u32);
        }
        if !fs.contains("default_mp.cfg") {
            bail!(
                "Couldn't load default_mp.cfg.  Make sure Call of Duty is run from the correct folder."
            );
        }
    }
    // A missing or corrupt map fails here rather than at first use.
    check_map(&args, &fs)?;
    let bsp = vcod_common::mapworld::find(&*fs, &args.map)
        .with_context(|| format!("loading the map from {}", dir.display()))?;
    let (gametype, overlay) = gametype_overlay(&args)?;
    let stem = overlay.as_ref().map(|(stem, _)| stem.as_str());
    check_gametype(&fs, &args.set, &gametype, stem)?;
    let protocol = protocol(&args.set, &fs)?;
    // Retail drops the load and idles (xmodel-v14-format.md 5.3.2.1); vcod
    // ends a start that would have no level, as on a missing map.
    let uo = protocol.is_uo();
    if let Some(e) = vcod_common::props::static_model_error(&bsp.entities, Game::Cod1, uo) {
        bail!("loading {}: {e}", args.map);
    }
    let map_source = fs.map_checksum(&args.map).unwrap_or(0);

    log::info!(
        "speaking protocol {} (patch {})",
        protocol.transport.version,
        protocol.transport.short_version
    );
    if let Some(w) = vcod_common::net::protocol::patch_warning_of(fs.paks()) {
        log::warn!("{w}");
    }
    let bans = open_bans(&args, base);
    let mut server = Server::with_seed(
        ServerConfig {
            map: args.map.clone(),
            hostname: args.hostname.clone(),
            max_clients: args.max_clients,
            gametype,
            test_entities: args.test_entities,
            bots: args.bots,
            bots_shoot: true,
            trace: args.trace,
        },
        Instant::now(),
        wall_seed(),
    );
    server.set_protocol(protocol);
    server.build_nav_in_background(true);
    let mut world = vcod_server::world::World::try_from_bsp(&bsp, Some(&*fs), protocol)
        .with_context(|| format!("loading {}", args.map))?;
    world.collision.set_source(map_source);
    server.load_world(world);
    if let Some((stem, text)) = &overlay {
        server.overlay_script(&format!("maps/mp/gametypes/{stem}"), text);
    }
    server.core.bans = bans;
    for (name, value) in seed_cvars(&args) {
        server.set_cvar(&name, &value);
    }
    if let Some(walk) = args.rotated.take() {
        server.game.rotation.uo = walk.uo;
    }
    // Fatal: a gamestate without the script's configstrings has no team menu
    // and reads as a protocol bug.
    if let Err(e) = server.load_scripts(fs.clone()) {
        log::error!("loading the map and gametype scripts: {e:#}");
        vcod_common::os::exit(1);
    }
    add_config_flags(&mut server, &args);
    let net = finish(&mut server, &args, "", sock)?;
    Ok((server, net))
}

/// The flags a config's `sets` and kin give, onto cvars that exist.
fn add_config_flags<G: ConsoleGame>(server: &mut Engine<G>, args: &Args) {
    for (name, bits) in &args.file.flags {
        G::add_cvar_flags(server, name, *bits);
    }
}

/// The end of every game's start, its level up: the config's other lines and
/// the sets written after the map queued, the reader thread, the start line.
fn finish<G: GameModule>(
    server: &mut Engine<G>,
    args: &Args,
    game: &str,
    sock: UdpSocket,
) -> Result<Net> {
    let sets = args.set.iter().filter_map(|p| p.split_once('='));
    let idle: BTreeSet<String> = sets.filter_map(|(n, _)| server.idle_set(n)).collect();
    for line in idle {
        log::warn!("{line}");
    }
    for line in &args.file.lines {
        server.push_console(line);
    }
    server.set_again(&args.after_map);
    let net = listen(sock)?;
    log::info!("vcod-server: {game}{} on udp/{}", args.map, args.port);
    master_hint(&args.set);
    Ok(net)
}

/// The socket and the wait for a command that blocks the loop.
fn net_now(sock: &UdpSocket) -> Result<vcod_server::cod2::NetNow> {
    let out = sock.try_clone().context("cloning the socket")?;
    Ok(vcod_server::cod2::NetNow {
        send: Box::new(move |to, pkt| {
            if let Err(e) = out.send_to(pkt, to) {
                log::debug!("send to {to}: {e}");
            }
        }),
        sleep: Box::new(net_sleep),
    })
}

/// `--ban-file`, else `ban.txt` where retail keeps it: in the `fs_game`
/// folder, else `base`, of the home path.
fn open_bans(args: &Args, base: &str) -> BanFile {
    let set = |name| last_set(&args.set, name);
    let home = args.files();
    let root = set("fs_homepath").map_or(home.root(), Path::new);
    let game = set("fs_game").filter(|g| !g.is_empty()).unwrap_or(base);
    let kept = || {
        let path = vcod_server::engine::gamelog::home_file(root, game, "ban.txt")?;
        // The bans of an install that takes no more of them stay in force.
        if root == home.root() {
            home.adopt(path.strip_prefix(root).ok()?);
        }
        Some(path)
    };
    match args.ban_file.clone().or_else(kept) {
        Some(path) => BanFile::open(path),
        None => {
            log::warn!("bans: no folder {game}/ under the home path, bans last for this run");
            BanFile::default()
        }
    }
}

/// CoD2's search path: `--mod-dir`'s iwds, and over them those of the
/// `fs_game` folder, as retail's `+set fs_game` layers it.
fn cod2_search_path(args: &Args) -> Result<Pk3Fs> {
    let fs_game = last_set(&args.set, "fs_game").filter(|v| !v.is_empty());
    let dirs = args.files().search(Game::Cod2, &args.mod_dir, fs_game);
    Pk3Fs::open_dirs(Game::Cod2, dirs, None, false)
        .with_context(|| format!("opening the iwds in {}", args.game_dir.display()))
}

/// `--game cod2`: the CoD2 engine (`vcod_server::cod2`) over the
/// install's iwds, the level loaded, listening.
fn cod2_server(args: Args, sock: UdpSocket) -> Result<(vcod_server::cod2::Cod2Server, Net)> {
    let fs = std::rc::Rc::new(cod2_search_path(&args)?);
    check_map(&args, &fs)?;
    let seed = wall_seed();
    let (gametype, overlay) = gametype_overlay(&args)?;
    let stem = overlay.as_ref().map(|(stem, _)| stem.as_str());
    check_gametype(&fs, &args.set, &gametype, stem)?;
    let mut server = vcod_server::cod2::Cod2Server::new(
        vcod_server::cod2::Cod2Config {
            map: args.map.clone(),
            gametype,
            hostname: args.hostname.clone(),
            max_clients: args.max_clients,
            gametype_script: overlay
                .map(|(stem, text)| (format!("maps/mp/gametypes/{stem}"), text)),
        },
        seed,
        Instant::now(),
    );
    server.exec_default_cfg(&*fs);
    server.core.bans = open_bans(&args, &args.mod_dir);
    for (name, value) in seed_cvars(&args) {
        server.set_cvar(&name, &value);
    }
    add_config_flags(&mut server, &args);
    server.load(Some(fs)).context("loading the level")?;
    if args.bots > 0 {
        server.add_bots(args.bots);
    }
    server.set_net_now(net_now(&sock)?);
    if let Some(w) = vcod_common::game_dir::patch_warning(&args.game_dir, Game::Cod2) {
        log::warn!("{w}");
    }
    let net = finish(&mut server, &args, "CoD2 1.3 ", sock)?;
    Ok((server, net))
}

/// `--game cod4`: a CoD4 1.7 level (`vcod_server::cod4`) over the
/// install's zones and iwds, listening.
fn cod4_server(args: Args, sock: UdpSocket) -> Result<(vcod_server::cod4::Cod4Server, Net)> {
    let install = vcod_cod4::install::Install::at(args.files())
        .with_context(|| format!("{} has no zone/ directory", args.game_dir.display()))?;
    if install.zone_file("english", &args.map).is_none() {
        let maps = install.mp_maps("english")?;
        return Err(missing_map(&args, maps, None));
    }
    let gametype = args.gametype.clone().unwrap_or_else(|| "war".into());
    let mut server = vcod_server::cod4::Cod4Server::new(
        vcod_server::cod4::Cod4Config {
            map: args.map.clone(),
            gametype: gametype.clone(),
            hostname: args.hostname.clone(),
            max_clients: args.max_clients,
        },
        wall_seed(),
    );
    for (name, value) in seed_cvars(&args) {
        server.set_cvar(&name, &value);
    }
    add_config_flags(&mut server, &args);
    server.core.bans = open_bans(&args, "main");
    if let Some(dir) = &args.script_dir {
        server.set_script_overrides(dir.clone());
    }
    server.load(Some(&install)).context("loading the level")?;
    // The zones that name the gametypes come with the load.
    let gametype = last_set(&args.set, "g_gametype").unwrap_or(&gametype);
    if let Some(have) = server.gametypes_without(gametype) {
        return Err(no_such_gametype(gametype, &have));
    }
    if args.bots > 0 {
        server.add_bots(args.bots);
    }
    server.set_net_now(net_now(&sock)?);
    let net = finish(&mut server, &args, "CoD4 1.7 ", sock)?;
    Ok((server, net))
}

/// The error for a map the install does not have, and where its name is from.
fn missing_map(args: &Args, maps: Vec<String>, hint: Option<&str>) -> anyhow::Error {
    let what = no_such_map(&args.map, maps, hint);
    match args.rotated {
        Some(_) => anyhow::anyhow!(
            "{what}. sv_mapRotation starts with it: correct that, or name a map to start with"
        ),
        None => anyhow::anyhow!(what),
    }
}

/// Refuses a map the paks or iwds do not hold.
fn check_map(args: &Args, fs: &Pk3Fs) -> Result<()> {
    if fs.resolve_map(&args.map).is_none() {
        let hint = vcod_common::game_dir::uo_map_hint(&args.game_dir, &args.mod_dir);
        let mut maps = fs.find_maps();
        maps.retain(|m| fs.resolve_mp_map(m).is_some());
        return Err(missing_map(args, maps, hint));
    }
    Ok(())
}

/// Refuses a start whose `g_gametype` names no script the paks or iwds
/// hold: `--gametype`, or a `--set g_gametype=` over it. A running server
/// falls back to `dm` instead.
fn check_gametype(
    fs: &Pk3Fs,
    sets: &[String],
    gametype: &str,
    overlay: Option<&str>,
) -> Result<()> {
    use vcod_server::engine::gametype::{DIR, is_valid, names};
    let gametype = last_set(sets, "g_gametype").unwrap_or(gametype);
    let valid = is_valid(gametype, |path| {
        overlay.is_some_and(|stem| path.eq_ignore_ascii_case(&format!("{DIR}{stem}")))
            || fs.contains(&format!("{path}.gsc"))
    });
    if !valid {
        return Err(no_such_gametype(
            gametype,
            &names(&fs.file_list(DIR, ".gsc")),
        ));
    }
    Ok(())
}

fn no_such_gametype(gametype: &str, have: &[String]) -> anyhow::Error {
    anyhow::anyhow!(
        "no such gametype {gametype:?}; this install has {}",
        have.join(", ")
    )
}

/// `--gametype-script <file>`: the gametype to run, `<stem>`, and the
/// script overlaid at `maps/mp/gametypes/<stem>`; else `--gametype`.
fn gametype_overlay(args: &Args) -> Result<(String, Option<(String, String)>)> {
    let Some(path) = &args.gametype_script else {
        return Ok((args.gametype.clone().unwrap_or_else(|| "dm".into()), None));
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .context("--gametype-script needs a file name")?
        .to_string();
    let text = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok((stem.clone(), Some((stem, vcod_common::text::latin1(&text)))))
}

/// The wall clock in nanoseconds: the server's seed, as retail seeds off
/// the clock.
fn wall_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

/// Packets the reader thread has read, for a wait that a packet ends
/// (`NET_Sleep`'s `select`).
static ARRIVALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Up to `d`, or until the reader thread reads a packet.
fn net_sleep(d: std::time::Duration) {
    let seen = ARRIVALS.load(std::sync::atomic::Ordering::Relaxed);
    let until = Instant::now() + d;
    while Instant::now() < until && ARRIVALS.load(std::sync::atomic::Ordering::Relaxed) == seen {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Binds `port` on `net_ip`'s address: every interface when unset, empty
/// or `localhost`, as retail's default does. The level loads after this,
/// so a port in use fails at once; nothing reads it until [`listen`].
fn bind(net_ip: Option<&str>, port: u16) -> Result<UdpSocket> {
    let ip = bind_ip(net_ip)?;
    let sock = UdpSocket::bind((ip, port))
        .with_context(|| format!("binding {ip}:{port}: another server may hold it; pass --port"))?;
    if !ip.is_unspecified() {
        log::info!("net_ip: bound {ip}:{port}");
    }
    Ok(sock)
}

/// `net_ip`'s address: an IPv4 address or a name that has one.
fn bind_ip(net_ip: Option<&str>) -> Result<std::net::Ipv4Addr> {
    use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
    let Some(v) = net_ip
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "localhost")
    else {
        return Ok(Ipv4Addr::UNSPECIFIED);
    };
    if let Ok(ip) = v.parse() {
        return Ok(ip);
    }
    #[expect(clippy::disallowed_methods, reason = "before the first tick")]
    let found = (v, 0).to_socket_addrs();
    found
        .ok()
        .and_then(|mut a| {
            a.find_map(|a| match a {
                SocketAddr::V4(a) => Some(*a.ip()),
                SocketAddr::V6(_) => None,
            })
        })
        .with_context(|| format!("net_ip {v:?} is no IPv4 address or host name"))
}

/// Starts the reader thread on the bound socket: each packet carries its
/// arrival time (`engine::Arrival`), and the loop answers it before it moves on
/// (`handle_queued`).
fn listen(sock: UdpSocket) -> Result<Net> {
    let (packet_tx, packets) = std::sync::mpsc::sync_channel(PACKET_QUEUE);
    let reader = sock.try_clone().context("cloning the socket")?;
    let thread = std::thread::Builder::new().name("packet reader".into());
    let read = move || {
        let mut buf = vec![0u8; MAX_DATAGRAM + 1];
        loop {
            #[expect(clippy::disallowed_methods, reason = "the loop goes on after an error")]
            match reader.recv_from(&mut buf) {
                Ok((n, from)) if n > MAX_DATAGRAM => log::debug!("oversize packet from {from}"),
                Ok((n, from)) => {
                    ARRIVALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if packet_tx
                        .send((Instant::now(), from, buf[..n].to_vec()))
                        .is_err()
                    {
                        return;
                    }
                }
                Err(e) => log::debug!("recv: {e}"),
            }
        }
    };
    thread.spawn(read).context("starting the packet reader")?;
    Ok((sock, packets))
}

/// The frame loop, until `quit`. `console` is the stdin console's lines,
/// `None` under `--no-console`.
fn serve<G: GameModule>(
    server: &mut Engine<G>,
    (sock, packets): Net,
    console: Option<vcod_server::stdin_console::StdinConsole>,
    trace: bool,
    interrupt: Interrupt,
) -> Result<()> {
    interrupt
        .serving
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let interrupted = interrupt.hit;
    // `VCOD_TICK_TRACE=<path>`: the tick's step log (`tick_trace`); the
    // loop runs on this thread.
    if let Some(path) = std::env::var_os("VCOD_TICK_TRACE") {
        vcod_server::tick_trace::install(std::path::Path::new(&path))
            .context("opening VCOD_TICK_TRACE")?;
    }
    // `VCOD_TICK_PROFILE_MS=<ms>`: each tick past it logged with its
    // phases and how its wall time split (`tick_profile`).
    let profile_ms: Option<f32> = std::env::var("VCOD_TICK_PROFILE_MS")
        .ok()
        .and_then(|v| v.parse().ok());
    if profile_ms.is_some() {
        vcod_server::tick_profile::enable();
    }
    let mut quit_queued = false;
    vcod_server::engine::contain::enable();
    // A fixed grid, not a sleep after each tick: `svs.time` tracks the wall clock, and the
    // frames owed run in one tick with one round of snapshots (map-cycle doc 4.7).
    let mut schedule = Schedule::new(Instant::now());
    let mut stats = TickStats::default();
    let mut lag = Lag::default();
    // When retail's event loop would be free for the next packet: the end of the last one
    // handled. A tick does not hold it, an rcon `map_restart` does.
    let mut free_at = schedule.next;
    let mut send = |to: std::net::SocketAddr, pkt: &[u8]| {
        if let Err(e) = sock.send_to(pkt, to) {
            log::debug!("send to {to}: {e}");
        }
    };
    loop {
        let now = Instant::now();
        let sched = profile_ms.and_then(|_| vcod_server::tick_profile::sched());
        let late = now.saturating_duration_since(schedule.next);
        let packets_phase = vcod_server::tick_profile::phase("packets");
        for _ in 0..MAX_PACKETS_PER_FRAME {
            let Ok(queued) = packets.try_recv() else {
                break;
            };
            handle_queued(server, queued, now, &mut free_at, &mut send);
        }
        drop(packets_phase);
        if let Some(console) = &console {
            console.queue(server);
        }
        if interrupted.load(std::sync::atomic::Ordering::Relaxed) && !quit_queued {
            quit_queued = true;
            server.push_console("quit");
        }
        // The console first, then the count: this tick's frames owe what it took, as
        // `Com_Frame` charges `Cbuf_Execute` to the next `SV_Frame` (0x806d003, 0x806d0e4).
        server.exec_console(now);
        // CoD4's `sv_fps`, read every `SV_Frame` (cod4-server-frame.md 8).
        schedule.frame = Duration::from_millis(G::wall_frame_ms(server).max(1) as u64);
        let counted = Instant::now();
        let behind = counted.saturating_duration_since(schedule.next);
        let frames = schedule.owed(counted);
        if let Some(line) = lag.hitch(counted, behind, frames) {
            log::warn!("{line}");
        }
        server.tick_frames(now, frames);
        if let Some(min) = profile_ms {
            let ms = now.elapsed().as_secs_f32() * 1000.0;
            let phases = vcod_server::tick_profile::take();
            if ms > min && frames > 0 {
                // the tick's start in unix seconds, to line it up with
                // the client's `VCOD_FRAME_PROFILE` frames
                let at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64())
                    - f64::from(ms) / 1000.0;
                log::warn!(
                    "tick {ms:.1} ms at {at:.3}, {frames} frames ({}): {}",
                    vcod_server::tick_profile::split(sched, ms),
                    vcod_server::tick_profile::format(&phases, 1.0)
                );
            }
        }
        let took = now.elapsed();
        if trace {
            stats.add(took, late, frames);
        }
        if behind <= HITCH {
            lag.stats.add(took, late, frames);
        }
        if lag.stats.due(LAG_WINDOW, schedule.frame) {
            let clients = server.core.clients.iter().flatten();
            let bots = clients.clone().filter(|c| G::is_bot(c)).count();
            if let Some(line) = lag.look(Instant::now(), clients.count(), bots) {
                log::warn!("{line}");
            }
        }
        // No map loads any more, or the level panicked too often to load it
        // again (`engine::contain`): the server is shut down by now.
        let fatal = server.fatal();
        for (to, pkt) in server.take_outgoing() {
            send(to, &pkt);
        }
        G::frame_sent(server, Instant::now());
        if server.quit_requested() {
            let traced = vcod_server::tick_trace::finish().context("writing VCOD_TICK_TRACE");
            if let Some(e) = fatal {
                log::error!("{e:#}");
                vcod_common::os::exit(1);
            }
            return traced;
        }
        schedule.ran(frames);
        if trace && stats.due(Duration::from_secs(1), schedule.frame) {
            stats.log_and_reset();
        }
        // Between frames a packet is answered as it arrives, as in `NET_Sleep`:
        // a client's reply can land before the next frame.
        while let Some(queued) = next_packet(&packets, schedule.next) {
            handle_queued(server, queued, Instant::now(), &mut free_at, &mut send);
        }
    }
}

/// The loop's frame grid: slot `n` starts at `start + n * FRAME` whatever each
/// tick took, so the cadence never accumulates lateness (protocol-1.1.md, "The
/// server's frame cadence").
struct Schedule {
    /// When the next frame's slot starts.
    next: Instant,
    /// A slot's length.
    frame: Duration,
}

impl Schedule {
    fn new(start: Instant) -> Self {
        Self {
            next: start,
            frame: FRAME,
        }
    }

    /// The frames owed at `now`: the slot due plus every whole slot
    /// already past. A stall past `MAX_CATCH_UP` (a debugger, a suspend)
    /// is dropped rather than replayed, and the grid restarts at `now`.
    fn owed(&mut self, now: Instant) -> u32 {
        let behind = now.saturating_duration_since(self.next);
        if behind > MAX_CATCH_UP {
            self.next = now;
            return 1;
        }
        1 + (behind.as_millis() / self.frame.as_millis()) as u32
    }

    /// Moves the grid past the frames a tick ran.
    fn ran(&mut self, frames: u32) {
        self.next += self.frame * frames;
    }
}

/// A loop further behind its slot than this logs the hitch, retail's `msec`
/// above 500 (cod_lnxded 0x806d0a0).
const HITCH: Duration = Duration::from_millis(500);

/// The frames [`Lag::look`] judges at once.
const LAG_WINDOW: Duration = Duration::from_secs(10);

/// What tells the admin that the loop falls behind its schedule.
#[derive(Default)]
struct Lag {
    /// The window's ticks but for the hitches, which have their own line: a
    /// map load or a stalled disk is no overload.
    stats: TickStats,
    hitch_logged: Option<Instant>,
    slow_logged: Option<Instant>,
}

impl Lag {
    /// `Com_Frame`'s hitch line, at most every 10 s.
    fn hitch(&mut self, now: Instant, behind: Duration, frames: u32) -> Option<String> {
        let log = behind > HITCH && log_again(&mut self.hitch_logged, now, Duration::from_secs(10));
        log.then(|| {
            let ms = behind.as_millis();
            format!("Hitch warning: {ms} msec frame time, {frames} frames owed")
        })
    }

    /// Ends the window: a line, at most once a minute, when its ticks are
    /// under 80% of its frames and somebody but the bots is there to notice.
    fn look(&mut self, now: Instant, clients: usize, bots: usize) -> Option<String> {
        let s = std::mem::take(&mut self.stats);
        let log = s.ticks * 100 < s.frames * 80
            && clients > bots
            && log_again(&mut self.slow_logged, now, Duration::from_secs(60));
        log.then(|| {
            format!(
                "server cannot keep up: {} ticks for {} frames, mean {:.0} ms, max {:.0} ms, \
                 {clients} clients of which {bots} bots",
                s.ticks,
                s.frames,
                s.mean_ms(),
                s.max.as_secs_f64() * 1000.0
            )
        })
    }
}

/// Whether a line last logged at `last` may be logged at `now`, which then is
/// its last.
fn log_again(last: &mut Option<Instant>, now: Instant, every: Duration) -> bool {
    let again = last.is_none_or(|t| now.saturating_duration_since(t) >= every);
    if again {
        *last = Some(now);
    }
    again
}

/// A packet off the reader thread: its arrival time, sender and bytes.
type Queued = (Instant, std::net::SocketAddr, Vec<u8>);

/// The bound socket and the reader thread's packets ([`listen`]).
type Net = (UdpSocket, std::sync::mpsc::Receiver<Queued>);

/// How late a wait on a channel can end: Windows wakes it on a system timer of
/// 15.6 ms, after rounding the wait up to a millisecond.
const LATE_WAKE: Duration = Duration::from_millis(if cfg!(windows) { 17 } else { 0 });

/// The next packet to come before `until`. What the channel's wait could
/// overshoot is slept in steps of 1 ms, which Windows keeps.
fn next_packet(packets: &std::sync::mpsc::Receiver<Queued>, until: Instant) -> Option<Queued> {
    loop {
        let left = until.checked_duration_since(Instant::now())?;
        let queued = if left > LATE_WAKE {
            packets.recv_timeout(left - LATE_WAKE).ok()
        } else {
            let queued = packets.try_recv().ok();
            if queued.is_none() {
                std::thread::sleep(left.min(Duration::from_millis(1)));
            }
            queued
        };
        if queued.is_some() {
            return queued;
        }
    }
}

/// One queued packet, handled as `Com_EventLoop` handles it: at the moment
/// retail's loop would be free for it (`free_at`, moved past it), and answered
/// at once through `send`.
fn handle_queued<G: GameModule>(
    server: &mut Engine<G>,
    (arrived, from, pkt): Queued,
    now: Instant,
    free_at: &mut Instant,
    send: &mut impl FnMut(std::net::SocketAddr, &[u8]),
) {
    // vcod reads packets between ticks, so the moment retail would have handled
    // it is rebuilt here.
    let read = arrived.max(*free_at);
    let started = Instant::now();
    server.packet_read(from, &pkt, Arrival { now, arrived, read });
    *free_at = read + started.elapsed();
    for (to, pkt) in server.take_outgoing() {
        send(to, &pkt);
    }
}

/// The CoD demo's `pak0.pk3` checksum, the only pak `fs_restrict` admits
/// (cod_lnxded 0x8071461; 1.5b and UO compare it xor 0x2261994).
const DEMO_PAK_CHECKSUM: u32 = 0xb1f5_95f5;

/// The last `--set name=value`'s value for `name`, as the last `+set` wins.
fn last_set<'a>(sets: &'a [String], name: &str) -> Option<&'a str> {
    sets.iter()
        .filter_map(|p| p.split_once('='))
        .filter(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
        .next_back()
}

/// Whether `--set dedicated=` asks for 2, the only value that heartbeats.
/// vcod's default is 1 (retail's is 2), so an unset one does not.
fn heartbeats(sets: &[String]) -> bool {
    last_set(sets, "dedicated").is_some_and(|v| vcod_common::text::atoi(v) == 2)
}

/// Says at startup that a server below `dedicated 2` stays off the master list.
fn master_hint(sets: &[String]) {
    if !heartbeats(sets) {
        log::info!("not listed on the master server: --set dedicated=2 sends heartbeats");
    }
}

/// The protocol to host: `--set protocol=<1|6|22>`, else the install's
/// ([`vcod_server::server::install_protocol`]). One per process, as each
/// retail binary speaks one.
fn protocol(sets: &[String], fs: &Pk3Fs) -> Result<&'static Cod1Wire> {
    Ok(set_protocol(sets)?.unwrap_or_else(|| vcod_server::server::install_protocol(fs)))
}

/// CoD1's `--set protocol=`, if given: 1, 6 or 22.
fn set_protocol(sets: &[String]) -> Result<Option<&'static Cod1Wire>> {
    let Some(v) = last_set(sets, "protocol") else {
        return Ok(None);
    };
    v.trim()
        .parse()
        .ok()
        .and_then(|v| Cod1Wire::by_version(Game::Cod1, v))
        .map(Some)
        .with_context(|| format!("protocol {v:?}: vcod speaks 1 (1.1), 6 (1.5) and 22 (UO 1.51)"))
}

/// A stretch of the loop, `--trace`'s second or [`Lag`]'s window: the ticks and
/// the frames they ran, the slowest tick and the worst lag of a tick's start
/// behind its slot.
#[derive(Default)]
struct TickStats {
    ticks: u32,
    frames: u32,
    sum: Duration,
    max: Duration,
    late: Duration,
}

impl TickStats {
    fn add(&mut self, took: Duration, late: Duration, frames: u32) {
        self.ticks += 1;
        self.frames += frames;
        self.sum += took;
        self.max = self.max.max(took);
        self.late = self.late.max(late);
    }

    /// Frames of `slot` worth `span` have run, however many ticks it took.
    fn due(&self, span: Duration, slot: Duration) -> bool {
        slot * self.frames >= span
    }

    fn mean_ms(&self) -> f64 {
        self.sum.as_secs_f64() * 1000.0 / f64::from(self.ticks.max(1))
    }

    fn log_and_reset(&mut self) {
        log::info!(
            "tick: {} ticks {} frames mean {:.2} ms max {:.2} ms late {:.2} ms",
            self.ticks,
            self.frames,
            self.mean_ms(),
            self.max.as_secs_f64() * 1000.0,
            self.late.as_secs_f64() * 1000.0
        );
        *self = TickStats::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::net::SocketAddr;

    #[test]
    fn only_dedicated_2_heartbeats() {
        let sets = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!heartbeats(&sets(&[])));
        assert!(!heartbeats(&sets(&["dedicated=1"])));
        assert!(heartbeats(&sets(&["Dedicated=2"])));
        assert!(!heartbeats(&sets(&["dedicated=2", "dedicated=1"])));
        assert!(!heartbeats(&sets(&["dedicated=yes"])));
        assert!(heartbeats(&sets(&["dedicated=2.0"])));
    }

    /// In the same range and ahead of the bots' check.
    #[test]
    fn a_set_sv_maxclients_is_the_slot_count() {
        let start = |set: &str, bots: &str| {
            let argv = ["x", "--max-clients", "4", "--set", set, "--bots", bots];
            let mut a = parse(&argv).1;
            set_max_clients(&mut a)?;
            check_args(&a).map(|()| a.max_clients)
        };
        assert_eq!(start("sv_maxclients=20", "10").unwrap(), 20);
        assert!(start("sv_maxclients=2", "3").is_err());
        for bad in ["0", "65", "x"] {
            let e = start(&format!("sv_maxclients={bad}"), "0").unwrap_err();
            assert!(e.to_string().contains("not in 1..=64"), "{e}");
        }
    }

    /// An empty one and `main` itself leave `main` alone; one with no folder
    /// ends the start.
    #[test]
    fn cod2_layers_the_fs_game_folder_over_main() {
        let root = tempfile::tempdir().unwrap();
        for (dir, name) in [("main", "iw_00.iwd"), ("Mods/T", "z_t.iwd")] {
            let dir = root.path().join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let iwd = vcod_common::testing::pk3_with(&[("a.gsc", name.as_bytes())]);
            std::fs::write(dir.join(name), iwd).unwrap();
        }
        let own = root.path().join("own");
        std::fs::create_dir_all(own.join("mods/n")).unwrap();
        let iwd = vcod_common::testing::pk3_with(&[("a.gsc", b"n")]);
        std::fs::write(own.join("mods/n/z_n.iwd"), iwd).unwrap();
        let (game_dir, own) = (root.path().to_str().unwrap(), own.to_str().unwrap());
        let paks = |sets: &[&str]| {
            let mut argv = vec!["x", "--game-dir", game_dir, "--home", own];
            argv.extend(sets.iter().flat_map(|s| ["--set", *s]));
            let mut args = parse(&argv).1;
            resolve_fs_game(&mut args)?;
            let fs = cod2_search_path(&args)?;
            Ok::<_, anyhow::Error>(fs.paks().map(|p| p.qualified_name()).collect::<Vec<_>>())
        };
        assert_eq!(
            paks(&["fs_game=mods/t"]).unwrap(),
            ["Mods/T/z_t", "main/iw_00"]
        );
        assert_eq!(
            paks(&["fs_game=mods/N"]).unwrap(),
            ["mods/n/z_n", "main/iw_00"],
            "a mod in the home folder"
        );
        for set in ["a=b", "fs_game=", "fs_game=main"] {
            assert_eq!(paks(&[set]).unwrap(), ["main/iw_00"], "{set}");
        }
        assert!(paks(&["fs_game=../t"]).is_err());
        assert!(paks(&["fs_game=mods/none"]).is_err());
    }

    /// One the disk does not take holds for the run.
    #[test]
    fn bans_are_kept_in_the_home_path() {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name).to_str().unwrap().to_string();
        std::fs::write(at("full"), "").unwrap();
        let home = format!("fs_homepath={}", at("home"));
        let full = format!("fs_homepath={}", at("full"));
        let (named, own) = (at("named.txt"), at("own"));
        let wan = SocketAddr::from(([203, 0, 113, 7], 28960));
        for (argv, base, file) in [
            (vec![], "main", Some("main/ban.txt")),
            (vec![], "uo", Some("uo/ban.txt")),
            (
                vec!["--set", "fs_game=mods/t"],
                "main",
                Some("mods/t/ban.txt"),
            ),
            (
                vec!["--set", home.as_str()],
                "main",
                Some("home/main/ban.txt"),
            ),
            (
                vec!["--ban-file", named.as_str()],
                "main",
                Some("named.txt"),
            ),
            (
                vec!["--home", own.as_str()],
                "main",
                Some("own/main/ban.txt"),
            ),
            (vec!["--set", full.as_str()], "main", None),
        ] {
            let game_dir = at("");
            let args = [vec!["x", "--game-dir", &game_dir], argv].concat();
            let args = parse(&args).1;
            let mut bans = open_bans(&args, base);
            let old = args.home.is_some();
            assert_eq!(bans.is_banned(-889163513), old, "the install's: {file:?}");
            bans.append(-889163513, "Cheat");
            assert!(bans.is_banned(-889163513), "{file:?}");
            let Some(file) = file else { continue };
            assert!(root.path().join(file).is_file(), "{file}");
            let mut next = bare_server();
            next.core.bans = open_bans(&args, base);
            next.handle_packet(wan, b"\xff\xff\xff\xffgetchallenge", Instant::now());
            let (_, reply) = next.take_outgoing().remove(0);
            assert!(reply.ends_with(b"EXE_ERR_BAD_CDKEY"), "{file}: {reply:?}");
        }
    }

    /// It ends with the names the install has; `--set g_gametype` wins over
    /// `--gametype`.
    #[test]
    fn a_start_with_no_such_gametype_is_refused() {
        let mut fs = Pk3Fs::empty();
        for name in ["dm", "tdm", "_teams"] {
            fs.overlay(&format!("maps/mp/gametypes/{name}.gsc"), Vec::new());
        }
        let set = ["g_gametype=bogus".to_string()];
        assert!(check_gametype(&fs, &[], "TDM", None).is_ok());
        assert!(check_gametype(&fs, &[], "probe", Some("probe")).is_ok());
        let e = check_gametype(&fs, &set, "tdm", None).unwrap_err();
        let want = "no such gametype \"bogus\"; this install has dm, tdm";
        assert_eq!(e.to_string(), want);
        assert!(check_gametype(&fs, &[], "_teams", None).is_err());
    }

    fn parse(argv: &[&str]) -> (ArgMatches, Args) {
        let m = Args::command()
            .try_get_matches_from(std::iter::once("vcod-server").chain(argv.iter().copied()))
            .unwrap();
        let a = Args::from_arg_matches(&m).unwrap();
        (m, a)
    }

    /// By name; a default is not a flag given.
    #[test]
    fn flags_for_another_game_are_refused() {
        let check_game_flags =
            |m: &ArgMatches, g| vcod_common::game::check_flags(&GAME_FLAGS, g, given(m));
        let (m, _) = parse(&["mp_crash", "--vanilla", "--mod-dir", "uo"]);
        assert!(check_game_flags(&m, Game::Cod1).is_ok());
        let e = check_game_flags(&m, Game::Cod4).unwrap_err().to_string();
        assert_eq!(
            e,
            "--vanilla works with Call of Duty 1 and United Offensive only; this folder holds \
             Call of Duty 4."
        );
        let (m, _) = parse(&["mp_crash", "--mod-dir", "uo"]);
        assert!(check_game_flags(&m, Game::Cod2).is_ok());
        let e = check_game_flags(&m, Game::Cod4).unwrap_err().to_string();
        assert_eq!(
            e,
            "--mod-dir works with Call of Duty 1, United Offensive and Call of Duty 2 only; this \
             folder holds Call of Duty 4."
        );
        // Start New Server passes the default on every game.
        let (m, _) = parse(&["mp_crash", "--mod-dir", "main"]);
        assert!(check_game_flags(&m, Game::Cod4).is_ok());
        let (m, _) = parse(&["mp_crash"]);
        for g in [Game::Cod1, Game::Cod2, Game::Cod4] {
            assert!(check_game_flags(&m, g).is_ok());
        }
    }

    /// The checks that need no game data, and clap's slot range.
    #[test]
    fn bad_arguments_fail_before_the_level() {
        let (_, a) = parse(&["mp_crash", "--set", "g_gametype"]);
        assert!(
            check_args(&a)
                .unwrap_err()
                .to_string()
                .contains("NAME=VALUE")
        );
        for bad in ["=1", "g_password = x", "a;b=1", "a\"b=1", "a\\b=1"] {
            let e = check_args(&parse(&["mp_crash", "--set", bad]).1).unwrap_err();
            assert!(e.to_string().contains("one word"), "{bad}: {e}");
        }
        let (_, a) = parse(&["mp_crash", "--bots", "9"]);
        assert!(
            check_args(&a)
                .unwrap_err()
                .to_string()
                .contains("--max-clients 8")
        );
        let (_, a) = parse(&["mp_crash", "--bots", "9", "--max-clients", "12"]);
        assert!(check_args(&a).is_ok());
        let (_, a) = parse(&["mp_crash", "--set", "protocol=5"]);
        assert!(set_protocol(&a.set).is_err());
        let (_, a) = parse(&["mp_crash", "--set", "protocol=22"]);
        assert!(set_protocol(&a.set).unwrap().is_some());
        for n in ["0", "65"] {
            let r = Args::command().try_get_matches_from(["vcod-server", "x", "--max-clients", n]);
            assert!(r.is_err(), "--max-clients {n}");
        }
    }

    /// `--port` and `--set net_port=` are the bound port and what `net_port`
    /// reads.
    #[test]
    fn the_seeded_cvars_are_what_the_start_uses() {
        let seeds = |argv: &[&str]| {
            let (m, mut a) = parse(argv);
            set_port(&mut a, from_command_line(&m, "port"))?;
            let last: BTreeMap<_, _> = seed_cvars(&a).into_iter().collect();
            Ok::<_, anyhow::Error>((a.port, last))
        };
        let port = |argv: &[&str]| seeds(argv).map(|(bound, c)| (bound, c["net_port"].clone()));
        assert_eq!(port(&["x"]).unwrap(), (28960, "28960".into()));
        assert_eq!(port(&["x", "--port", "5"]).unwrap(), (5, "5".into()));
        let set = ["x", "--set", "Net_Port=28970"];
        assert_eq!(port(&set).unwrap(), (28970, "28970".into()));
        let both = |p| [&["x", "--port", p], &set[1..]].concat();
        assert_eq!(port(&both("28970")).unwrap().0, 28970);
        assert!(port(&both("28960")).is_err(), "two ports");
        for bad in ["net_port=x", "net_port=70000", "net_port="] {
            assert!(port(&["x", "--set", bad]).is_err(), "{bad}");
        }
        let dirs = ["x", "--game-dir", "/a", "--set", "fs_basepath=/b"];
        assert_eq!(seeds(&dirs[..3]).unwrap().1["fs_basepath"], "/a");
        assert_eq!(seeds(&dirs).unwrap().1["fs_basepath"], "/b");
        assert_eq!(seeds(&dirs[..3]).unwrap().1["fs_homepath"], "/a");
        let home = seeds(&["x", "--game-dir", "/a", "--home", "/h"]).unwrap().1;
        assert_eq!((&*home["fs_basepath"], &*home["fs_homepath"]), ("/a", "/h"));
        let peaceful = ["x", "--bots-peaceful", "--set", "vc_bot_shoot=1"];
        let shoot = |argv| seeds(argv).unwrap().1.remove("vc_bot_shoot");
        assert_eq!(shoot(&peaceful[..1]), None, "fighting bots");
        assert_eq!(shoot(&peaceful[..2]).as_deref(), Some("0"), "peaceful bots");
        assert_eq!(shoot(&peaceful).as_deref(), Some("1"), "the set wins");
    }

    /// One given before the map is not put back, and the last of two wins.
    #[test]
    fn a_set_after_the_map_outranks_the_load() {
        use vcod_server::{cod2, cod4};
        let argv = "--bots-peaceful --set vc_bot_shoot=1 --set a=1 mp_x --set b=1 --set B=2 --set rconPassword=p";
        let (m, mut args) = parse(&argv.split(' ').collect::<Vec<_>>());
        args.after_map = sets_after_map(&m, &args.set);
        args.file.lines = ["set b file".into(), "set c file".into()].into();
        fn check<G: GameModule>(
            server: &mut Engine<G>,
            args: &Args,
            set: fn(&mut Engine<G>, &str, &str),
        ) {
            for (name, value) in seed_cvars(args) {
                set(server, &name, &value);
            }
            for name in ["a", "b"] {
                set(server, name, "load");
            }
            let sock = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
            finish(server, args, "", sock).unwrap();
            server.exec_console(Instant::now());
            let read = |n| G::cvars(server).unwrap().get(n).to_string();
            assert_eq!([read("a"), read("b")], ["load", "2"]);
            assert_eq!(read("c"), "file", "a config's line for the console");
            assert_eq!(read("vc_bot_shoot"), "1", "over --bots-peaceful");
        }
        let cfg2 = cod2::Cod2Config {
            map: "mp_x".into(),
            gametype: "dm".into(),
            hostname: "x".into(),
            max_clients: 1,
            gametype_script: None,
        };
        let mut two = cod2::Cod2Server::new(cfg2, 1, Instant::now());
        check(&mut two, &args, |s, n, v| s.set_cvar(n, v));
        let cfg4 = cod4::Cod4Config {
            map: "mp_x".into(),
            gametype: "war".into(),
            hostname: "x".into(),
            max_clients: 1,
        };
        let mut four = cod4::Cod4Server::new(cfg4, 1);
        check(&mut four, &args, |s, n, v| s.set_cvar(n, v));
    }

    /// Under each flag and `--set`; the map off its rotation, as `map_rotate`
    /// takes it.
    #[test]
    fn a_config_counts_before_the_level_and_under_the_command_line() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("main");
        std::fs::create_dir(&folder).unwrap();
        let cfg = "set sv_maxclients 20\nset net_port 28970\nset g_gametype sd\n\
                   set sv_hostname file\nset vc_a file\nset sv_mapRotation \"ROT\"\n";
        let start = |rotation: &str, argv: &str| {
            let text = cfg.replace("ROT", rotation);
            std::fs::write(folder.join("vc_test.cfg"), text)?;
            let game_dir = root.path().to_str().unwrap();
            let mut all = vec!["--game-dir", game_dir, "--config", "vc_test.cfg"];
            all.extend(argv.split_whitespace());
            let (m, mut a) = parse(&all);
            read_config(&mut a, &m, Game::Cod1)?;
            set_max_clients(&mut a)?;
            set_port(&mut a, from_command_line(&m, "port"))?;
            first_map(&mut a, Game::Cod1)?;
            a.after_map = sets_after_map(&m, &a.set);
            Ok::<_, anyhow::Error>(a)
        };
        let set = |a: &Args, name| last_set(&a.set, name).map(str::to_string);
        let two = "map mp_a gametype tdm map mp_b";

        let a = start(two, "--set vc_b=1").unwrap();
        assert_eq!((&*a.map, a.max_clients, a.port), ("mp_a", 20, 28970));
        assert_eq!(set(&a, "g_gametype").as_deref(), Some("sd"));
        assert_eq!(set(&a, "sv_hostname").as_deref(), Some("file"));
        let left = set(&a, "sv_mapRotationCurrent");
        assert_eq!(left.as_deref(), Some(" gametype tdm map mp_b"));
        assert!(a.after_map.is_empty(), "no map to be after");

        let flags = "--port 5 --max-clients 4 --hostname x --gametype dm --set vc_a=cli";
        let a = start(two, flags).unwrap();
        assert_eq!((a.max_clients, a.port), (4, 5));
        assert_eq!(set(&a, "g_gametype"), None, "--gametype");
        assert_eq!(set(&a, "sv_hostname"), None, "--hostname");
        assert_eq!(set(&a, "vc_a").as_deref(), Some("cli"));

        let a = start(two, "--set vc_b=1 mp_c --set vc_a=2").unwrap();
        assert_eq!((&*a.map, set(&a, "sv_mapRotationCurrent")), ("mp_c", None));
        assert_eq!(a.after_map, [("vc_a".to_string(), "2".to_string())]);

        let a = start("gametype tdm map mp_a", "--gametype dm").unwrap();
        assert_eq!(set(&a, "g_gametype").as_deref(), Some("tdm"));
        let a = start("exec x map mp_a", "--mod-dir uo").unwrap();
        assert_eq!(a.rotated.unwrap().uo.len(), 1, "UO's words");
        let e = start("gametype tdm", "").err().unwrap().to_string();
        assert!(e.starts_with("no map") && e.contains("vc_test.cfg"), "{e}");
    }

    /// Unset, empty and `localhost` are every interface.
    #[test]
    fn net_ip_picks_the_bound_address() {
        use std::net::Ipv4Addr;
        for v in [None, Some(""), Some("localhost")] {
            assert_eq!(bind_ip(v).unwrap(), Ipv4Addr::UNSPECIFIED, "{v:?}");
        }
        assert_eq!(bind_ip(Some("127.0.0.1")).unwrap(), Ipv4Addr::LOCALHOST);
        // A NUL fails before any lookup, so the test needs no resolver.
        assert!(bind_ip(Some("bad\0ip")).is_err());
        let a = parse(&["x", "--set", "net_ip=1.2.3.4", "--set", "net_ip=127.0.0.1"]).1;
        assert_eq!(last_set(&a.set, "net_ip"), Some("127.0.0.1"));
    }

    /// Ten ticks of two frames are a second's summary, as twenty of one are.
    #[test]
    fn tick_stats_count_frames_not_ticks() {
        let mut stats = TickStats::default();
        let due = |s: &TickStats| s.due(Duration::from_secs(1), FRAME);
        for _ in 0..9 {
            stats.add(Duration::from_millis(3), Duration::ZERO, 2);
        }
        assert!(!due(&stats));
        stats.add(Duration::from_millis(5), Duration::ZERO, 2);
        assert!(due(&stats));
        assert_eq!((stats.ticks, stats.frames), (10, 20));
        stats.log_and_reset();
        assert!(!due(&stats));
    }

    /// On a simulated clock: each wake overshoots by up to 4 ms, each tick
    /// takes up to 8.
    #[test]
    fn the_frame_grid_never_drifts() {
        let start = Instant::now();
        let mut schedule = Schedule::new(start);
        let mut rng = 0x2545_f491_u32;
        let mut draw = |max_us: u32| {
            rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Duration::from_micros(u64::from((rng >> 8) % max_us))
        };
        let mut now = start;
        let mut ran = 0;
        let mut sent = Vec::new();
        for _ in 0..2000 {
            now = now.max(schedule.next) + draw(4000);
            let frames = schedule.owed(now);
            assert_eq!(frames, 1);
            ran += frames;
            now += draw(8000);
            sent.push(now);
            schedule.ran(frames);
        }
        assert_eq!(schedule.next, start + FRAME * ran);
        for (n, at) in sent.iter().enumerate() {
            let off = at.duration_since(start + FRAME * n as u32);
            assert!(off < Duration::from_millis(12), "frame {n} {off:?} late");
        }
    }

    /// A stall past the catch-up bound restarts the grid instead.
    #[test]
    fn an_overrun_is_caught_up_on_the_grid() {
        let start = Instant::now();
        let mut schedule = Schedule::new(start);
        assert_eq!(schedule.owed(start), 1);
        schedule.ran(1);
        // The first tick ran 120 ms: slots 1 and 2 are both owed at once.
        let now = start + Duration::from_millis(120);
        assert_eq!(schedule.owed(now), 2);
        schedule.ran(2);
        assert_eq!(schedule.next, start + FRAME * 3);
        let stalled = start + Duration::from_secs(10);
        assert_eq!(schedule.owed(stalled), 1);
        schedule.ran(1);
        assert_eq!(schedule.next, stalled + FRAME);
    }

    #[test]
    fn a_helper_threads_panic_leaves_the_console() {
        for (catching, on_main, thread, ends) in [
            (false, true, Some("main"), true),
            (true, true, Some("main"), false),
            (false, false, Some("nav build"), false),
            (false, false, None, false),
            (false, false, Some(vcod_server::tty_console::THREAD), true),
        ] {
            let got = ends_console(catching, on_main, thread);
            assert_eq!(got, ends, "{thread:?}, caught {catching}");
        }
    }

    /// On a simulated clock, as [`serve`] runs it.
    #[test]
    fn a_loop_that_falls_behind_says_so() {
        // The lines logged over a minute of ticks, the `n`th `took(n)` ms long.
        let run = |clients: usize, bots: usize, took: &dyn Fn(u32) -> u64| {
            let start = Instant::now();
            let (mut schedule, mut lag) = (Schedule::new(start), Lag::default());
            let (mut now, mut lines) = (start, Vec::new());
            for n in 0.. {
                now = now.max(schedule.next);
                if now >= start + Duration::from_secs(60) {
                    break;
                }
                let behind = now - schedule.next;
                let frames = schedule.owed(now);
                lines.extend(lag.hitch(now, behind, frames));
                let took = Duration::from_millis(took(n));
                now += took;
                if behind <= HITCH {
                    lag.stats.add(took, behind, frames);
                }
                if lag.stats.due(LAG_WINDOW, FRAME) {
                    lines.extend(lag.look(now, clients, bots));
                }
                schedule.ran(frames);
            }
            lines
        };
        let slow = run(9, 8, &|_| 100);
        assert_eq!(slow.len(), 1, "100 ms a tick, once a minute: {slow:?}");
        let want = "server cannot keep up: 101 ticks for 201 frames, mean 100 ms, max 100 ms, \
                    9 clients of which 8 bots";
        assert_eq!(slow[0], want);
        let none: [String; 0] = [];
        assert_eq!(run(9, 8, &|_| 40), none, "40 ms a tick");
        assert_eq!(run(8, 8, &|_| 100), none, "nobody but bots");
        assert_eq!(run(0, 0, &|_| 100), none, "an empty server");
        let once = |n, ms| run(1, 0, &move |k| if k == n { ms } else { 3 });
        let hitch = |ms, frames| {
            [format!(
                "Hitch warning: {ms} msec frame time, {frames} frames owed"
            )]
        };
        assert_eq!(once(100, 600), hitch(550, 12), "one stall");
        assert_eq!(once(100, 4000), hitch(3950, 80), "a map load");
        assert_eq!(once(100, 9000), hitch(8950, 1), "a load past the catch-up");
        let stalls = run(1, 0, &|_| 700);
        assert_eq!(stalls.len(), 6, "700 ms a tick, every 10 s: {stalls:?}");
    }

    fn bare_server() -> Server {
        let cfg = ServerConfig {
            map: "mp_carentan".into(),
            hostname: "vcod test".into(),
            max_clients: 4,
            gametype: "dm".into(),
            test_entities: 0,
            trace: false,
            bots: 0,
            bots_shoot: false,
        };
        Server::new(cfg, Instant::now())
    }

    /// No frame goes between a reply and its request.
    #[test]
    fn a_queued_packet_is_answered_before_the_tick() {
        let now = Instant::now();
        let mut server = bare_server();
        let from = SocketAddr::from(([127, 0, 0, 1], 5));
        let mut pkt = vec![0xff; 4];
        pkt.extend_from_slice(b"getinfo 4242");
        let (tx, packets) = std::sync::mpsc::channel();
        tx.send((now, from, pkt)).unwrap();
        let queued = next_packet(&packets, Instant::now() + FRAME).expect("the packet");
        let slot = Instant::now() + Duration::from_millis(5);
        assert!(next_packet(&packets, slot).is_none());
        assert!(Instant::now() >= slot, "no packet: the wait ended early");
        let mut sent = Vec::new();
        let mut free_at = now;
        handle_queued(&mut server, queued, now, &mut free_at, &mut |to, p| {
            sent.push((to, p.to_vec()))
        });
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, from);
        assert!(sent[0].1.windows(12).any(|w| w == b"infoResponse"));
        assert!(server.take_outgoing().is_empty());
        assert!(free_at >= now);
    }

    /// Runs itself as the server: `ctrlc` takes one handler a process.
    #[cfg(unix)]
    #[expect(unsafe_code)]
    #[test]
    fn a_hangup_quits_unless_the_start_ignored_it() {
        use std::os::unix::process::CommandExt;
        use std::sync::atomic::Ordering;
        let told = |arg: &str| std::env::args().any(|a| a == arg);
        let quits = told("quits");
        if quits || told("stays") {
            let interrupt = Interrupt::install().unwrap();
            interrupt.serving.store(true, Ordering::Relaxed);
            // SAFETY: signals this process.
            unsafe { libc::raise(libc::SIGHUP) };
            let wait = Duration::from_millis(if quits { 10_000 } else { 200 });
            let until = Instant::now() + wait;
            while !interrupt.hit.load(Ordering::Relaxed) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(interrupt.hit.load(Ordering::Relaxed), quits);
            return;
        }
        let test = "tests::a_hangup_quits_unless_the_start_ignored_it";
        for (name, at_start, word) in [
            ("nohup", libc::SIG_IGN, "stays"),
            ("a terminal", libc::SIG_DFL, "quits"),
        ] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args([test, "--exact", "--nocapture", "--", word]);
            // SAFETY: `signal` may run between fork and exec.
            unsafe {
                child.pre_exec(move || {
                    libc::signal(libc::SIGHUP, at_start);
                    Ok(())
                });
            }
            let out = child.output().unwrap();
            let text = vcod_common::text::latin1(&out.stderr);
            assert!(out.status.success(), "{name}: {}, {text}", out.status);
            let ran = vcod_common::text::latin1(&out.stdout);
            assert!(ran.contains("1 passed"), "{name}: {ran}");
        }
    }
}
