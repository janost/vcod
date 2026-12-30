//! What a failed start and a crash leave for the player: an entry in
//! `vcod-error.log`, which he can send, and a box when no terminal shows
//! the error ([`end`]). A panic that costs only the game (`App::guarded`,
//! [`contained`]) is an entry too, as its popup names the file; one in a
//! background job (`contain::job`) is only a console line.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use vcod_common::{contain, files};

use crate::{TITLE, console, dialog};

const NAME: &str = "vcod-error.log";

/// The most the log grows to; the oldest text goes first.
const MAX_LOG: usize = 256 * 1024;

/// What an entry says of the game: which it is, the window's title, which
/// names the map, and the last server.
pub struct Playing {
    pub game: &'static str,
    pub title: String,
    pub server: String,
}

static PLAYING: Mutex<Playing> = Mutex::new(Playing {
    game: "",
    title: String::new(),
    server: String::new(),
});

/// The log the last entry went to.
static WRITTEN: Mutex<Option<PathBuf>> = Mutex::new(None);

/// A script or a probe started vcod: no box, which would wait for a click.
static SCRIPTED: AtomicBool = AtomicBool::new(false);

pub fn set_scripted() {
    SCRIPTED.store(true, Ordering::Relaxed);
}

/// Changes what the entries to come say of the game.
pub fn playing(change: impl FnOnce(&mut Playing)) {
    change(&mut PLAYING.lock().unwrap_or_else(|e| e.into_inner()));
}

/// Where the log goes, the first that takes it: beside the executable, then
/// the user's folder (an install under Program Files), then the temp one.
fn dirs() -> Vec<PathBuf> {
    let exe = std::env::current_exe().ok();
    let beside = exe.and_then(|e| e.parent().map(Path::to_path_buf));
    let config = vcod_common::game_dir::user_dir();
    let temp = Some(std::env::temp_dir());
    [beside, config, temp].into_iter().flatten().collect()
}

/// Adds `entry` to the log in the first of `dirs` that takes it.
fn write_in(dirs: &[PathBuf], entry: &str) -> Option<PathBuf> {
    dirs.iter().find_map(|dir| {
        let path = dir.join(NAME);
        let mut log = files::read_if_any(&path).ok()?.unwrap_or_default();
        log.extend_from_slice(entry.as_bytes());
        let over = log.len().saturating_sub(MAX_LOG);
        let cut = log[over..].iter().position(|&b| b == b'\n');
        let from = if over == 0 { 0 } else { over + cut? + 1 };
        std::fs::create_dir_all(dir).ok()?;
        files::write_whole(&path, &log[from..]).ok()?;
        Some(path)
    })
}

/// An entry: when, which vcod, `msg`, and what a bug report needs with it.
/// Locks are only tried, as the panic may hold one.
fn entry(msg: &str) -> String {
    let now = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S %:z");
    let playing = PLAYING.try_lock().map(|p| {
        format!(
            "Game: {}\nWindow: {}\nLast server: {}",
            p.game, p.title, p.server
        )
    });
    let playing = playing.unwrap_or_default();
    let gpu = crate::frontend::GPU_INFO.get();
    let gpu = gpu.map_or("not opened".to_string(), |g| {
        format!("{} ({} {})", g.renderer, g.vendor, g.version)
    });
    let mut s = format!("[{now}] {TITLE}\n{msg}\n{playing}\nGPU: {gpu}\nConsole:\n");
    for line in console::log::last_lines().iter().filter(|l| !secret(l)) {
        s.push_str(&format!("  {}\n", vcod_common::net::strip_colors(line)));
    }
    s.push('\n');
    s
}

/// Whether a console line may show a password or a CD key: the player sends
/// this file to others.
fn secret(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    ["password", "rcon", "cdkey"]
        .iter()
        .any(|w| line.contains(w))
}

/// Writes `msg` to the log and says where on stderr.
fn record(msg: &str) {
    let path = write_in(&dirs(), &entry(msg));
    match &path {
        Some(p) => eprintln!("(also written to {})", p.display()),
        None => eprintln!("({NAME} cannot be written anywhere)"),
    }
    if let Ok(mut w) = WRITTEN.try_lock() {
        *w = path;
    }
}

/// Where the last entry is, as a message names it: the file's name when it
/// is beside the executable.
fn log_name() -> String {
    let written = WRITTEN.try_lock().ok().and_then(|w| w.clone());
    match written {
        Some(p) if Some(&p) != dirs().first().map(|d| d.join(NAME)).as_ref() => {
            p.display().to_string()
        }
        _ => NAME.to_string(),
    }
}

/// kira's device thread, whose panic costs the stream alone: `check_stream` of kira 0.12.6
/// unwraps the start on a new default device, and `watch_device` opens one again.
fn kiras_stream_thread(file: &str) -> bool {
    file.contains("kira") && file.ends_with("stream_manager.rs")
}

/// The panic hook. A panic that a boundary or a thread's `join` takes does
/// not say that vcod crashed.
pub fn install_hook() {
    let main = std::thread::current().id();
    let default_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if contain::in_job() {
            log::error!("a background job failed: {info}");
            return;
        }
        // kira's controller, in the same file, runs on the main thread.
        let thread = std::thread::current().id();
        let file = info.location().map_or("", |l| l.file());
        if thread != main && kiras_stream_thread(file) {
            log::error!("audio: the sound thread stopped: {info}");
            return;
        }
        let entry = format!("{info}\n{}", contain::stack());
        if contain::catching() || thread != main {
            record(&entry);
            log::error!("{info}");
            return;
        }
        eprintln!("{TITLE} panicked");
        default_panic(info);
        record(&entry);
    }));
}

/// vcod ends on `msg`: the log gets it, and the player reads `shown` in a
/// box when he started vcod with no terminal to read it in.
pub fn end(msg: &str, shown: &str) {
    record(msg);
    if !SCRIPTED.load(Ordering::Relaxed) && dialog::wanted() {
        dialog::show(&format!("{shown}\n\nThis is also in {}", log_name()));
    }
}

/// A caught panic's message for the error popup: its first line, the
/// characters the localizer reads as marks left out.
pub fn popup_text(panic: &str) -> String {
    let line = panic.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line: String = line.chars().filter(|c| !c.is_control()).take(200).collect();
    format!("{line}, see {}", log_name())
}

/// `f`, a load of `what` off files a server or a pak brought: a panic in it
/// is an error like any other, which ends the game and not the client.
pub fn contained<T>(what: &str, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    contain::caught_scope(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            inject::fire(inject::Site::Load);
            f()
        }))
    })
    .unwrap_or_else(|p| {
        let why = popup_text(&contain::message(&*p));
        Err(anyhow::anyhow!("loading {what} failed: {why}"))
    })
}

/// Panics on purpose, to see what a contained one costs: armed by a test,
/// or by `VCOD_PANIC` for a look by hand.
pub mod inject {
    use std::cell::Cell;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Site {
        /// The end of a frame in a game.
        Frame,
        /// The renderer, its frame begun.
        Draw,
        /// A map load ([`super::contained`]).
        Load,
    }

    thread_local! {
        static ARMED: Cell<Option<Site>> = const { Cell::new(None) };
    }

    /// The next time `site` runs on this thread it panics, once.
    pub fn arm(site: Site) {
        ARMED.set(Some(site));
    }

    /// Arms what `VCOD_PANIC` names: `frame`, `draw` or `load`.
    pub fn arm_from_env() {
        match std::env::var("VCOD_PANIC").as_deref() {
            Ok("frame") => arm(Site::Frame),
            Ok("draw") => arm(Site::Draw),
            Ok("load") => arm(Site::Load),
            Ok(s) => log::warn!("VCOD_PANIC: {s:?} is not frame, draw or load"),
            Err(_) => {}
        }
    }

    pub fn fire(site: Site) {
        if ARMED.get() == Some(site) {
            ARMED.set(None);
            panic!("injected panic at {site:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::inject::{Site, arm};

    #[test]
    fn a_panic_in_a_load_is_the_loads_error() {
        let e = super::contained("mp_x", || -> anyhow::Result<()> {
            panic!("a \u{14}lump\npast the end")
        });
        let e = e.expect_err("the load panicked").to_string();
        assert_eq!(e, "loading mp_x failed: a lump, see vcod-error.log");
        arm(Site::Load);
        assert!(super::contained("mp_x", || Ok(())).is_err());
        assert!(super::contained("mp_x", || Ok(())).is_ok(), "once");
    }

    #[test]
    fn only_kiras_stream_thread_leaves_no_entry() {
        for (file, stream) in [
            (
                "/r/kira-0.12.6/src/backend/cpal/desktop/stream_manager.rs",
                true,
            ),
            (
                "C:\\r\\kira-0.12.6\\src\\backend/cpal/desktop\\stream_manager.rs",
                true,
            ),
            ("/r/kira-0.12.6/src/backend/cpal/desktop.rs", false),
            ("crates/client/src/audio/stream.rs", false),
        ] {
            assert_eq!(super::kiras_stream_thread(file), stream, "{file}");
        }
    }

    #[test]
    fn the_log_keeps_its_entries_and_finds_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        // A file in the folder's place: no file goes in, for root too.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "").unwrap();
        let config = dir.path().join("config/vcod");
        let dirs = [blocked.clone(), config.clone(), dir.path().to_path_buf()];
        let path = super::write_in(&dirs, "first\n").unwrap();
        assert_eq!(path, config.join(super::NAME), "made, and written to");
        super::write_in(&dirs, "second\n").unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        assert_eq!(read(), "first\nsecond\n");
        super::write_in(&dirs, &"0123456789abcde\n".repeat(20_000)).unwrap();
        let log = read();
        assert!(log.len() <= super::MAX_LOG && log.len() > super::MAX_LOG - 32);
        assert!(log.starts_with("0123") && log.ends_with("abcde\n"));
        assert_eq!(super::write_in(&[blocked], "x"), None);
    }

    #[test]
    fn an_entry_has_its_context_and_no_password() {
        super::playing(|p| p.game = "Call of Duty 2");
        for line in [
            "]rcon login hunter2",
            "]set g_Password hunter2",
            "^1loaded it",
        ] {
            crate::console::log::print(line);
        }
        let e = super::entry("Error: a lump");
        assert!(
            e.contains("Error: a lump\nGame: Call of Duty 2\nWindow: "),
            "{e}"
        );
        assert!(
            e.contains(crate::TITLE) && e.contains("\n  loaded it\n"),
            "{e}"
        );
        assert!(!e.contains("hunter2"), "{e}");
    }
}
