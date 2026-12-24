//! A fatal error or panic also goes to `vcod-error.log` beside the
//! executable: a double-clicked vcod whose console closes with it, or a
//! launcher entry with none, still leaves the message to read. A panic that
//! costs only the game (`App::guarded`, [`contained`]) goes there too.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The log's name, beside the executable.
const NAME: &str = "vcod-error.log";

/// Writes `msg` under `title` (the version line) to the log in `dir`, and
/// returns the path written: over the last run's, or after what this run
/// wrote (`append`).
fn write_in(dir: &Path, title: &str, msg: &str, append: bool) -> Option<PathBuf> {
    use std::io::Write;
    let path = dir.join(NAME);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(&path)
        .ok()?;
    file.write_all(format!("{title}\n{msg}\n").as_bytes())
        .ok()?;
    Some(path)
}

/// Records a fatal `msg` beside the executable and says where on stderr.
/// A directory it cannot write to (an install under Program Files) leaves
/// stderr alone.
pub fn record(title: &str, msg: &str) {
    static WROTE: AtomicBool = AtomicBool::new(false);
    let append = WROTE.swap(true, Ordering::Relaxed);
    let dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    if let Some(path) = dir.and_then(|d| write_in(&d, title, msg, append)) {
        eprintln!("(also written to {})", path.display());
    }
}

/// A caught panic's message for the error popup: its first line, the
/// characters the localizer reads as marks left out.
pub fn popup_text(panic: &str) -> String {
    let line = panic.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line: String = line.chars().filter(|c| !c.is_control()).take(200).collect();
    format!("{line}, see {NAME}")
}

/// `f`, a load of `what` off files a server or a pak brought: a panic in it
/// is an error like any other, which ends the game and not the client.
pub fn contained<T>(what: &str, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        inject::fire(inject::Site::Load);
        f()
    }))
    .unwrap_or_else(|p| {
        let why = popup_text(&vcod_common::contain::message(&*p));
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
    fn the_log_holds_the_version_and_the_message() {
        let dir = std::env::temp_dir().join(format!("vcod-fatal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = super::write_in(&dir, "vcod 0.1.0", "Error: no GPU adapter found", false);
        let path = path.unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        assert_eq!(read(), "vcod 0.1.0\nError: no GPU adapter found\n");
        super::write_in(&dir, "vcod 0.1.0", "a second one", true).unwrap();
        assert!(read().starts_with("vcod 0.1.0\nError: no GPU"), "both kept");
        assert!(read().ends_with("a second one\n"));
        super::write_in(&dir, "vcod 0.1.0", "the next run", false).unwrap();
        assert_eq!(read(), "vcod 0.1.0\nthe next run\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
