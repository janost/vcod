//! The CoD4 profile's stats across runs: the active profile's
//! `players/profiles/<profile>/[<fs_game>/]vcod_mpdata`, the stats block
//! stored plain, read at the join, sent in the `stats` packets, and
//! written back once the server's `N` commands have changed it and at
//! the disconnect, as `CL_Disconnect` uploads them (`iw3mp.exe` 0x4698bc).
//! The front end reads the same file for its menus' `stat()` and writes
//! their `statset`s back. Retail's own `mpdata` beside it is never read or
//! written.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use vcod_cod4::net::stats::{STATS_BYTES, Stats};
use vcod_common::files;

/// The install root and `fs_game` the next join reads its profile under.
static CONTEXT: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// The install root (where `players/` sits) and `fs_game`, as the client
/// starts or changes mod.
pub fn set_context(root: &Path, fs_game: &str) {
    *CONTEXT.lock().unwrap() = Some((root.to_path_buf(), fs_game.to_string()));
}

/// Writes wait this long after a change, so a burst of `N`s is one write.
const SETTLE_SECS: u64 = 2;

/// The file's name in the profile (or its `fs_game`) directory.
const FILE: &str = "vcod_mpdata";

pub struct ProfileStats {
    /// The profile's directory: once deleted, nothing is written.
    dir: PathBuf,
    path: PathBuf,
    saved: Stats,
    changed_at: Option<Instant>,
    /// Writes failed since the last one that worked: only the first warns.
    failures: u32,
    /// The file was there: no `LiveStorage_StatsInit` for this profile.
    found: bool,
    /// The file is there and could not be read: nothing is written.
    read_only: bool,
    /// The file is no stats block: the first save moves it to
    /// `vcod_mpdata.bad`.
    bad: bool,
}

/// `bytes` as a stats block; `Err` says what is wrong with them. 1.7 too
/// starts fresh on a `stat 299` other than `stat_version` 10 (0x579ac9).
fn parse(bytes: Vec<u8>) -> Result<Stats, &'static str> {
    let block = <[u8; STATS_BYTES]>::try_from(bytes).map_err(|_| "wrong length")?;
    let stats = Stats(Box::new(block));
    if stats.get(299) != Some(10) {
        return Err("wrong stat version");
    }
    if !stats.sealed() {
        return Err("wrong checksum");
    }
    Ok(stats)
}

impl ProfileStats {
    /// The active profile's stats under [`set_context`]'s root: the file's,
    /// else a fresh profile's. A file that is no stats block ([`parse`]) is
    /// kept as `vcod_mpdata.bad`, one that cannot be read is left alone.
    /// `None` with no context or no active profile.
    pub fn load() -> Option<(ProfileStats, Stats)> {
        let (root, fs_game) = CONTEXT.lock().unwrap().clone()?;
        Self::load_from(&root, &fs_game)
    }

    /// [`Self::load`] under `root` and `fs_game`; `None` too for an
    /// `fs_game` that would leave the profile's directory.
    pub(crate) fn load_from(root: &Path, fs_game: &str) -> Option<(ProfileStats, Stats)> {
        let name = super::cod4_menus::front::active_profile(root)?;
        let dir = super::cod4_menus::front::profile_dir(root, &name)?;
        Self::at(dir, fs_game)
    }

    /// The stats of the profile in `dir` under `fs_game`: what a server's
    /// `connectResponse <fs_game>` loads before the stats go out
    /// (cod4-front-end.md 6).
    pub(crate) fn in_dir(dir: &Path, fs_game: &str) -> Option<(ProfileStats, Stats)> {
        Self::at(dir.to_path_buf(), fs_game)
    }

    fn at(dir: PathBuf, fs_game: &str) -> Option<(ProfileStats, Stats)> {
        let path = if fs_game.is_empty() {
            dir.join(FILE)
        } else {
            vcod_common::game_dir::confined(&dir, fs_game)?.join(FILE)
        };
        let (mut read_only, mut bad) = (false, false);
        let read = match files::read_if_any(&path) {
            Ok(None) => None,
            Ok(Some(bytes)) => match parse(bytes) {
                Ok(stats) => Some(stats),
                Err(why) => {
                    log::warn!(
                        "cod4: {}: {why}; a fresh profile, the file kept as {FILE}.bad",
                        path.display()
                    );
                    bad = true;
                    None
                }
            },
            Err(e) => {
                crate::console::log::print(&format!(
                    "cannot read {}: {e}. It is left alone: this session's stats are not kept.",
                    path.display()
                ));
                read_only = true;
                None
            }
        };
        // An unread file has a profile in it: no `LiveStorage_StatsInit`.
        let found = read.is_some() || read_only;
        let stats = read.unwrap_or_else(Stats::fresh);
        log::info!("cod4: profile stats from {}", path.display());
        let p = ProfileStats {
            dir,
            path,
            saved: stats.clone(),
            changed_at: None,
            failures: 0,
            found,
            read_only,
            bad,
        };
        Some((p, stats))
    }

    /// The file the stats are read from and written to.
    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The profile's directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether the stats came from the file, not a fresh profile's.
    pub(crate) fn found(&self) -> bool {
        self.found
    }

    /// `stats` as the session holds them now: written once they have
    /// settled past a change, or at once with `now` (the disconnect). A
    /// failed write waits the settle time again before the next try.
    pub fn save(&mut self, stats: &Stats, now: bool) {
        if self.read_only || stats.0[4..] == self.saved.0[4..] || !self.dir.is_dir() {
            self.changed_at = None;
            return;
        }
        let since = *self.changed_at.get_or_insert_with(Instant::now);
        if !now && since.elapsed().as_secs() < SETTLE_SECS {
            return;
        }
        let mut sealed = stats.clone();
        sealed.seal();
        match self.write(&sealed) {
            Ok(()) => {
                log::info!("Successfully wrote stats data");
                self.saved = stats.clone();
                self.changed_at = None;
                self.failures = 0;
            }
            Err(e) => {
                if self.failures == 0 {
                    log::warn!("Unable to write stats: {} ({e}).", self.path.display());
                }
                self.failures += 1;
                self.changed_at = Some(Instant::now());
            }
        }
    }

    fn write(&mut self, sealed: &Stats) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if self.bad {
            files::set_aside(&self.path)?;
            self.bad = false;
        }
        files::write_whole(&self.path, &sealed.0[..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A profile with no file joins on a fresh block; a change is written
    /// once settled (or at the disconnect) and read back by the next run.
    #[test]
    fn a_profiles_stats_outlive_the_run() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        std::fs::create_dir_all(root.join("players/profiles/tester")).unwrap();
        std::fs::write(root.join("players/profiles/active.txt"), "tester").unwrap();
        let file = root.join("players/profiles/tester").join(FILE);
        let (mut p, mut stats) = ProfileStats::load_from(root, "").unwrap();
        assert_eq!(stats.0[..], Stats::fresh().0[..]);
        stats.set(2301, 4200);
        p.save(&stats, false);
        assert!(!file.exists());
        p.save(&stats, true);
        let (_, again) = ProfileStats::load_from(root, "").unwrap();
        assert_eq!(again.get(2301), Some(4200));
        // A torn, foreign or altered file reads as a fresh profile and
        // stays until the first save, which moves it aside.
        let whole = std::fs::read(&file).unwrap();
        let mut version = again.clone();
        version.set(299, 9);
        version.seal();
        let mut flipped = whole.clone();
        flipped[5000] ^= 1;
        for bad in [&whole[..STATS_BYTES / 2], &version.0[..], &flipped] {
            std::fs::write(&file, bad).unwrap();
            let (mut p, mut fresh) = ProfileStats::load_from(root, "").unwrap();
            assert_eq!(fresh.0[..], Stats::fresh().0[..]);
            assert!(!p.found());
            p.save(&fresh, true);
            assert_eq!(std::fs::read(&file).unwrap(), bad, "nothing to save yet");
            fresh.set(2301, 7);
            p.save(&fresh, true);
            assert_eq!(std::fs::read(file.with_extension("bad")).unwrap(), bad);
            let (p, again) = ProfileStats::load_from(root, "").unwrap();
            assert!(p.found());
            assert_eq!(again.get(2301), Some(7));
        }
    }

    /// A file that is there but cannot be read (here a directory, as a
    /// sharing violation would be) is left alone for the session, also once
    /// it reads again.
    #[test]
    fn stats_that_cannot_be_read_are_never_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let file = root.join("players/profiles/tester").join(FILE);
        std::fs::create_dir_all(&file).unwrap();
        std::fs::write(root.join("players/profiles/active.txt"), "tester").unwrap();
        let (mut p, mut stats) = ProfileStats::load_from(root, "").unwrap();
        assert_eq!(stats.0[..], Stats::fresh().0[..]);
        assert!(p.found(), "not named as a new profile");
        stats.set(2301, 4200);
        p.save(&stats, true);
        assert!(file.is_dir());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, b"rank 55").unwrap();
        p.save(&stats, true);
        assert_eq!(std::fs::read(&file).unwrap(), b"rank 55");
    }

    /// A write that fails is tried again only once the settle time has
    /// passed again, not on every frame.
    #[test]
    fn a_failed_write_waits_the_settle_time() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let tester = root.join("players/profiles/tester");
        std::fs::create_dir_all(&tester).unwrap();
        std::fs::write(root.join("players/profiles/active.txt"), "tester").unwrap();
        // A file where the mod's directory goes: the write cannot be made.
        std::fs::write(tester.join("m"), b"").unwrap();
        let (mut p, mut stats) = ProfileStats::load_from(root, "m").unwrap();
        stats.set(2301, 4200);
        p.changed_at = Some(Instant::now() - std::time::Duration::from_secs(SETTLE_SECS + 1));
        for _ in 0..50 {
            p.save(&stats, false);
        }
        assert_eq!(p.failures, 1);
    }

    /// A mod's stats sit in the profile's `<fs_game>/`; an `fs_game` that
    /// climbs out, is rooted or names a drive loads no file to write.
    #[test]
    fn a_server_fs_game_cannot_move_the_stats_file() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let tester = root.join("players/profiles/tester");
        std::fs::create_dir_all(&tester).unwrap();
        std::fs::write(root.join("players/profiles/active.txt"), "tester").unwrap();
        let (p, _) = ProfileStats::load_from(root, "mods/x").unwrap();
        assert_eq!(p.path, tester.join("mods/x").join(FILE));
        let abs = root.join("elsewhere");
        for bad in ["../x", "a/../../x", "C:x", abs.to_str().unwrap()] {
            assert!(ProfileStats::load_from(root, bad).is_none(), "{bad}");
        }
    }
}
