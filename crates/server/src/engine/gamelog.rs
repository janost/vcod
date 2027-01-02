//! `games_mp.log`: `G_LogPrintf` and the file `G_InitGame` opens, alike on
//! every game (cod11-map-cycle.md 9; CoD4 0x80b43c4, cod4-server-gaps.md 4).
//! Each line is the level clock as `%3i:%i%i ` (minutes, then the seconds' two
//! digits) and the text; the clock is the server's, so the stamps run on across
//! map changes.

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use vcod_common::game_dir::confined_rel_path;

use super::Engine;
use super::console::ConsoleGame;
use crate::log_writer;

/// The separator `G_InitGame` and `G_ShutdownGame` write (0x821ae48).
pub const SEPARATOR: &str = "------------------------------------------------------------\n";

/// The open log: `g_logSync 1` opens it `FS_APPEND_SYNC` (mode 3), each
/// line flushed; 0 `FS_APPEND` (mode 2), buffered until the close.
pub struct GameLog {
    /// Written by [`log_writer`]'s thread alone.
    out: Arc<Mutex<BufWriter<std::fs::File>>>,
    sync: bool,
    /// The writer's errors, logged here: it must not log itself.
    failed: (Sender<std::io::Error>, Receiver<std::io::Error>),
    pub path: PathBuf,
}

/// `name` in the directory retail writes to: the home path's `game`
/// (`fs_game`, else the base game's), `main/` when that is empty. `None`
/// when either would leave `home`.
pub fn home_file(home: &Path, game: &str, name: &str) -> Option<PathBuf> {
    let game = if game.is_empty() { "main" } else { game };
    let (game, rel) = (confined_rel_path(game)?, confined_rel_path(name)?);
    Some(vcod_common::game_dir::resolve_ci(home, &game).join(rel))
}

impl GameLog {
    /// `FS_FOpenFileByMode` of `g_log` at its [`home_file`]. `None`, with
    /// retail's warning, when it has none or cannot be opened.
    pub fn open(home: &Path, game: &str, name: &str, sync: bool) -> Option<GameLog> {
        let Some(path) = home_file(home, game, name) else {
            log::warn!("WARNING: Couldn't open logfile: {name} (outside the home path)");
            return None;
        };
        let file = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
            });
        match file {
            Ok(f) => Some(GameLog {
                out: Arc::new(Mutex::new(BufWriter::new(f))),
                sync,
                failed: channel(),
                path,
            }),
            Err(e) => {
                log::warn!("WARNING: Couldn't open logfile: {name} ({e})");
                None
            }
        }
    }

    /// `G_LogPrintf`: the stamp, then `text` as given (the caller's `\n`),
    /// a byte a char as retail writes it. The line goes to [`log_writer`].
    pub fn print(&mut self, level_time_ms: i32, text: &str) {
        let line = format!("{}{text}", stamp(level_time_ms));
        self.queue(vcod_common::text::latin1_bytes(&line), self.sync);
        self.report();
    }

    fn queue(&self, line: Vec<u8>, flush: bool) {
        let (out, failed) = (self.out.clone(), self.failed.0.clone());
        log_writer::push(line.len(), move || {
            let mut out = out.lock().unwrap();
            let wrote = out.write_all(&line);
            if let Err(e) = wrote.and_then(|()| if flush { out.flush() } else { Ok(()) }) {
                let _ = failed.send(e);
            }
        });
    }

    fn report(&self) {
        for e in self.failed.1.try_iter() {
            log::warn!("{}: {e}", self.path.display());
        }
    }
}

impl Drop for GameLog {
    fn drop(&mut self) {
        self.queue(Vec::new(), true);
        log_writer::wait();
        self.report();
    }
}

/// `G_ShutdownGame`'s line ending a level.
pub const SHUTDOWN: &str = "ShutdownGame:";
/// CoD1's `G_ShutdownGame(1)`, a `map_restart` (1.1, 1.5 and UO game
/// modules; VERIFIED live on 1.1d, cod11-map-cycle.md 9).
pub const RESTART: &str = "RestartGame:";

/// `level.logFile` over a level's life: [`LevelLog::init`] at
/// `G_InitGame`, [`LevelLog::write`] for the game's queued lines and
/// [`LevelLog::shutdown`] at `G_ShutdownGame`.
#[derive(Default)]
pub struct LevelLog {
    file: Option<GameLog>,
}

impl LevelLog {
    /// `G_InitGame`'s open: an empty `g_log` prints `Not logging to disk.`, else the file
    /// under `<fs_homepath>/<game>` takes the separator and `InitGame: <serverinfo>` at
    /// `now`, the new `level.time`. With no home path nothing is written.
    pub fn init(&mut self, cvars: &crate::cvars::Cvars, game: &str, info: &str, now: i32) {
        self.file = None;
        let name = cvars.get("g_log");
        if name.is_empty() {
            log::info!("Not logging to disk.");
            return;
        }
        let home = cvars.get("fs_homepath");
        if home.is_empty() {
            return;
        }
        let sync = cvars.on("g_logSync");
        self.file = GameLog::open(Path::new(home), game, name, sync);
        if let Some(log) = self.file.as_mut() {
            log.print(now, SEPARATOR);
            log.print(now, &format!("InitGame: {info}\n"));
        }
    }

    /// The game's `G_LogPrintf` lines, each at its own clock; without a
    /// file they are dropped, as `G_LogPrintf` returns.
    pub fn write(&mut self, lines: Vec<(i32, String)>) {
        if let Some(log) = self.file.as_mut() {
            for (at, text) in lines {
                log.print(at, &text);
            }
        }
    }

    /// `G_ShutdownGame`: `lines` first, then `word` (`ShutdownGame:`, or
    /// CoD1's `RestartGame:` for a `map_restart`) and the separator at the
    /// level's last `level.time`, and the file closed.
    pub fn shutdown(&mut self, lines: Vec<(i32, String)>, at: i32, word: &str) {
        self.write(lines);
        if let Some(mut log) = self.file.take() {
            log.print(at, &format!("{word}\n"));
            log.print(at, SEPARATOR);
        }
    }

    /// The open file's path.
    pub fn path(&self) -> Option<&Path> {
        self.file.as_ref().map(|f| f.path.as_path())
    }
}

impl<G: ConsoleGame> Engine<G> {
    /// The level's `G_LogPrintf` lines since the last call into the file.
    pub(crate) fn drain_game_log(&mut self) {
        if let Some(rt) = G::script(self) {
            let lines = std::mem::take(&mut rt.host.game_log);
            let _p = crate::tick_profile::phase("game log");
            self.core.game_log.write(lines);
        }
    }

    /// [`LevelLog::shutdown`] with the level's last lines. A load that
    /// failed leaves no level and its log open.
    pub(crate) fn shutdown_game_log(&mut self, word: &str) {
        let (lines, at) = match G::script(self) {
            Some(rt) => (std::mem::take(&mut rt.host.game_log), rt.host.level_time_ms),
            None => (Vec::new(), self.core.sv_time_ms),
        };
        self.core.game_log.shutdown(lines, at, word);
    }
}

/// `%3i:%i%i `: whole minutes right-aligned in three, the seconds' tens and
/// ones (0x80b4403..0x80b4483, C division: toward zero).
pub fn stamp(level_time_ms: i32) -> String {
    let secs = level_time_ms / 1000;
    let (min, sec) = (secs / 60, secs - secs / 60 * 60);
    format!("{min:3}:{}{} ", sec / 10, sec % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The retail log's stamps: `  0:43`, ` 10:58` (VERIFIED live).
    #[test]
    fn stamps_read_minutes_and_two_second_digits() {
        assert_eq!(stamp(0), "  0:00 ");
        assert_eq!(stamp(43_950), "  0:43 ");
        assert_eq!(stamp(658_000), " 10:58 ");
        assert_eq!(stamp(5_095_000), " 84:55 ");
    }

    #[test]
    fn opens_under_the_mod_or_main_and_appends() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().to_path_buf();
        for _ in 0..2 {
            let mut log = GameLog::open(&home, "", "games_mp.log", false).unwrap();
            log.print(1000, "J\u{f6}rg\n");
        }
        let text = std::fs::read(home.join("main/games_mp.log")).unwrap();
        assert_eq!(text, b"  0:01 J\xf6rg\n  0:01 J\xf6rg\n");
        let log = GameLog::open(&home, "mods/m", "games_mp.log", true).unwrap();
        assert_eq!(log.path, home.join("mods/m/games_mp.log"));
    }

    #[test]
    fn a_blocked_disk_holds_the_game_only_at_the_bound() {
        use std::time::Duration;
        let tmp = tempfile::tempdir().unwrap();
        let (release, blocked) = channel::<()>();
        log_writer::push(0, move || {
            let _ = blocked.recv_timeout(Duration::from_secs(10));
        });
        let mut log = GameLog::open(tmp.path(), "", "games_mp.log", true).unwrap();
        let path = log.path.clone();
        let pad = "x".repeat(1000);
        let mut lines = 0..;
        for n in lines.by_ref().take(100) {
            log.print(0, &format!("{n} {pad}\n"));
        }
        let size = || std::fs::metadata(&path).unwrap().len();
        assert_eq!(size(), 0, "the caller waited for the disk");
        let (tell, told) = channel();
        let game = std::thread::spawn(move || {
            for n in lines.by_ref().take(log_writer::BOUND / 1000) {
                log.print(0, &format!("{n} {pad}\n"));
            }
            tell.send(()).unwrap();
            drop(log);
            lines.next().unwrap()
        });
        let early = told.recv_timeout(Duration::from_millis(200));
        assert!(early.is_err(), "past the bound");
        release.send(()).unwrap();
        let printed: usize = game.join().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let got = text.lines().map(|l| l[7..].split(' ').next().unwrap());
        let want = (0..printed).map(|n| n.to_string());
        assert!(got.eq(want), "a line lost or out of order at the close");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("main/games_mp.log");
        std::fs::create_dir(tmp.path().join("main")).unwrap();
        std::os::unix::fs::symlink("/dev/full", &path).unwrap();
        let log = GameLog::open(tmp.path(), "", "games_mp.log", true).unwrap();
        log.queue(b"x\n".to_vec(), true);
        log_writer::wait();
        let e = log.failed.1.try_recv().unwrap();
        assert_eq!(e.kind(), std::io::ErrorKind::StorageFull);
    }

    /// Set by a script or over rcon.
    #[test]
    fn refuses_a_log_outside_the_home_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("root");
        let home = dir.join("a/b/home");
        let abs = dir.join("abs.log").to_string_lossy().into_owned();
        for name in [
            "../x.log",
            "sub/../../x.log",
            "../../out/esc.log",
            &abs,
            "C:x.log",
        ] {
            assert!(GameLog::open(&home, "", name, false).is_none(), "{name}");
        }
        for game in ["..", "../out", "/tmp", "C:"] {
            assert!(
                GameLog::open(&home, game, "games_mp.log", false).is_none(),
                "{game}"
            );
        }
        // Each refusal comes before any directory is made.
        assert!(!dir.exists());
        let log = GameLog::open(&home, "", "logs/games_mp.log", false).unwrap();
        assert_eq!(log.path, home.join("main/logs/games_mp.log"));
    }
}
