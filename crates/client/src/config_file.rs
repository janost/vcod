//! The player's config on disk: which file it is, whether it may be
//! written, and when. A change only marks it; the app writes it at most
//! once a second and before anything that leaves or reads it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use vcod_common::files;
use vcod_common::game_dir::confined;

use crate::console::shell::{CONFIG_HEADER, Shell};

/// The least time between two writes: a server can ask for hundreds a
/// second (`v` of an archived cvar), and each is synced to the disk.
const WRITE_EVERY: Duration = Duration::from_secs(1);

pub(crate) struct ConfigFile {
    path: PathBuf,
    /// The file is there and could not be read, so it is never written.
    locked: bool,
    dirty: bool,
    /// The last write, whether or not it worked.
    written: Option<Instant>,
    /// A write failed and the player was told, once a run.
    told: bool,
    /// What to tell the player ([`Self::take_failure`]).
    failure: Option<String>,
}

impl ConfigFile {
    pub fn new(path: PathBuf) -> ConfigFile {
        ConfigFile {
            path,
            locked: false,
            dirty: false,
            written: None,
            told: false,
            failure: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The caller flushed the old one first.
    pub fn switch(&mut self, path: PathBuf) {
        self.path = path;
        self.locked = false;
        self.dirty = false;
    }

    /// The file's text, `None` when there is none. One that is there but
    /// cannot be read is `None` too and stays as it is until a read works.
    pub fn read(&mut self) -> Option<String> {
        let read = files::read_if_any(&self.path);
        self.locked = read.is_err();
        match read {
            Ok(bytes) => bytes.map(|b| crate::config_from_bytes(&self.path, b)),
            Err(e) => {
                self.failure = Some(format!(
                    "Your settings cannot be read from {}: {e}. The file is left as it is, and \
                     settings you change now are not saved. Check the file and start vcod again.",
                    self.path.display()
                ));
                None
            }
        }
    }

    /// What to tell the player at the start when the config's folder takes no
    /// file; the writes that fail then say nothing more.
    pub fn check_folder(&mut self) -> Option<String> {
        let why = unwritable(self.path.parent()?)?;
        self.told = true;
        Some(why)
    }

    /// Why the last read or write failed, once, for `App::tell_player`.
    pub fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    /// A saved bind or cvar changed.
    pub fn mark(&mut self) {
        self.dirty = true;
    }

    /// Writes a marked config once [`WRITE_EVERY`] has passed since the
    /// last time.
    pub fn tick(&mut self, shell: &Shell, now: Instant) {
        if self
            .written
            .is_none_or(|t| now.saturating_duration_since(t) >= WRITE_EVERY)
        {
            self.flush_at(shell, now);
        }
    }

    /// Writes a marked config now.
    pub fn flush(&mut self, shell: &Shell) {
        self.flush_at(shell, Instant::now());
    }

    fn flush_at(&mut self, shell: &Shell, now: Instant) {
        if !self.dirty || self.locked {
            return;
        }
        self.written = Some(now);
        match files::write_whole(&self.path, shell.config_text().as_bytes()) {
            Ok(()) => self.dirty = false,
            // Still marked, so the next second tries again.
            Err(e) if !self.told => {
                self.told = true;
                self.failure = Some(format!(
                    "Your settings are not saved, cannot write {}: {e}. Free some disk space or \
                     make that folder writable.",
                    self.path.display()
                ));
            }
            Err(e) => log::debug!("cannot write {}: {e}", self.path.display()),
        }
    }

    /// `writeconfig <name>` (cod11-console.md 12): the whole config into `name` beside this one,
    /// over no file but one of vcod's own copies. The name written, or what to tell the player.
    pub fn write_copy(&self, shell: &Shell, name: &str) -> Result<String, String> {
        let refused = |why: &str| {
            Err(format!(
                "writeconfig cannot write {name}: {why}. Pick another name."
            ))
        };
        let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let name = match last.rsplit_once('.') {
            None if last.is_empty() => return refused("it names no file"),
            None => format!("{name}.cfg"),
            Some((_, ext)) if ext.eq_ignore_ascii_case("cfg") => name.to_string(),
            Some(_) => return refused("a config ends in .cfg"),
        };
        let folder = self.path.parent().unwrap_or(Path::new("."));
        let Some(path) = confined(folder, &name) else {
            return refused("it is no file name in the config's folder");
        };
        if path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(crate::CONFIG_FILE))
        {
            return refused("vcod keeps your settings in that file by itself");
        }
        match files::read_if_any(&path) {
            Ok(Some(old)) if !old.starts_with(CONFIG_HEADER.as_bytes()) => {
                return refused("that file is not one vcod wrote");
            }
            Err(e) => return refused(&e.to_string()),
            Ok(_) => {}
        }
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| files::write_whole(&path, shell.config_text().as_bytes()))
            .map(|()| name)
            .map_err(|e| {
                format!(
                    "writeconfig cannot write {}: {e}. Free some disk space or make that folder \
                     writable.",
                    path.display()
                )
            })
    }
}

/// Names `profile` in `dir/active.txt`, the one the next start loads. An
/// answer is what to tell the player when that failed.
pub(crate) fn name_profile(dir: &Path, profile: &str) -> Option<String> {
    let active = dir.join("active.txt");
    let e = files::write_whole(&active, profile.as_bytes()).err()?;
    Some(format!(
        "The next start will not remember the profile {profile}, cannot write {}: {e}. Make \
         that folder writable and pick the profile again.",
        active.display()
    ))
}

/// What to tell the player at the start when `dir` takes no file.
fn unwritable(dir: &Path) -> Option<String> {
    use std::io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem};
    let e = files::takes_files(dir).err()?;
    let why = match e.kind() {
        PermissionDenied | ReadOnlyFilesystem => "is read-only".to_string(),
        _ => format!("takes no file ({e})"),
    };
    Some(format!(
        "Your settings cannot be saved: {} {why}. Move the game to a folder you can write to.",
        dir.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CONFIG_FILE;
    use crate::console::shell::Effect;
    use crate::play::cvars::ClientCvars;

    fn on_disk(c: &ConfigFile) -> String {
        std::fs::read_to_string(c.path()).unwrap()
    }

    #[test]
    fn a_server_that_sets_cvars_all_frame_makes_one_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = ConfigFile::new(dir.path().join(CONFIG_FILE));
        let mut shell = Shell::new();
        let mut cvars = ClientCvars::default();
        let mut v = |config: &mut ConfigFile, shell: &mut Shell, rate: u32| {
            let cmd = ["v", "rate", &rate.to_string()].map(str::to_string);
            let effects = cvars.on_server_command(&cmd, shell).unwrap();
            assert!(effects.contains(&Effect::SaveConfig));
            crate::save_config_effects(config, &effects);
        };
        let t0 = Instant::now();
        for n in 1..=10 {
            v(&mut config, &mut shell, 1000 * n);
            assert!(!config.path().exists(), "nothing written while it changes");
        }
        config.tick(&shell, t0);
        assert!(on_disk(&config).contains("seta rate \"10000\""));
        v(&mut config, &mut shell, 11000);
        config.tick(&shell, t0 + WRITE_EVERY / 2);
        assert!(on_disk(&config).contains("seta rate \"10000\""));
        config.tick(&shell, t0 + WRITE_EVERY);
        assert!(on_disk(&config).contains("seta rate \"11000\""));
        // The end of the game does not wait.
        v(&mut config, &mut shell, 12000);
        config.flush(&shell);
        assert!(on_disk(&config).contains("seta rate \"12000\""));
    }

    /// A directory in the file's place.
    #[test]
    fn a_config_that_cannot_be_read_is_never_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        std::fs::create_dir(&path).unwrap();
        let mut config = ConfigFile::new(path.clone());
        assert_eq!(config.read(), None);
        assert!(config.locked);
        let told = config.take_failure().unwrap();
        assert!(told.starts_with("Your settings cannot be read"), "{told}");
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "seta name \"Mine\"").unwrap();
        config.mark();
        config.flush(&Shell::new());
        assert_eq!(on_disk(&config), "seta name \"Mine\"");
        config.switch(dir.path().join("other.cfg"));
        assert_eq!(config.read(), None);
        config.mark();
        config.flush(&Shell::new());
        assert!(config.path().exists());
    }

    #[test]
    fn writeconfig_writes_over_nothing_but_its_own_copies() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        std::fs::create_dir(&main).unwrap();
        let mut config = ConfigFile::new(main.join(CONFIG_FILE));
        let mut shell = Shell::new();
        config.mark();
        config.flush(&shell);
        let mine = on_disk(&config);
        std::fs::write(main.join("config_mp.cfg"), "bind W +forward").unwrap();
        shell.execute("name Rob");
        for (name, file) in [("a", "a.cfg"), ("a.CFG", "a.CFG"), ("cfgs/b", "cfgs/b.cfg")] {
            for _ in 0..2 {
                assert_eq!(config.write_copy(&shell, name).as_deref(), Ok(file));
            }
            let copy = std::fs::read_to_string(main.join(file)).unwrap();
            assert_eq!(copy, shell.config_text());
        }
        let abs = root.path().join("out.cfg");
        for bad in [
            CONFIG_FILE,
            "vcod_mp",
            "VCOD_MP.cfg",
            "config_mp",
            "codkey.",
            "a.txt",
            "../out",
            "cfgs/../../out",
            "C:out",
            "",
            abs.to_str().unwrap(),
        ] {
            let told = config.write_copy(&shell, bad).unwrap_err();
            assert!(
                told.starts_with("writeconfig cannot write"),
                "{bad}: {told}"
            );
        }
        assert_eq!(on_disk(&config), mine);
        let retail = std::fs::read_to_string(main.join("config_mp.cfg")).unwrap();
        assert_eq!(retail, "bind W +forward");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_folder_that_takes_no_file_is_told_once() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(unwritable(dir.path()), None);
        let gone = dir.path().join("gone");
        let told = unwritable(&gone).unwrap();
        assert!(
            told.starts_with("Your settings cannot be saved: "),
            "{told}"
        );
        assert!(told.contains(&gone.display().to_string()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro = dir.path().join("ro");
            std::fs::create_dir(&ro).unwrap();
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
            // Root writes there all the same.
            if let Some(told) = unwritable(&ro) {
                assert!(told.contains(" is read-only. "), "{told}");
            }
        }
        let mut config = ConfigFile::new(gone.join(CONFIG_FILE));
        let shell = Shell::new();
        config.mark();
        config.flush(&shell);
        assert!(config.told && config.dirty);
        let told = config.take_failure().unwrap();
        assert!(told.starts_with("Your settings are not saved"), "{told}");
        config.flush(&shell);
        assert_eq!(config.take_failure(), None);
        std::fs::create_dir(&gone).unwrap();
        config.flush(&shell);
        assert!(!config.dirty && config.path().exists(), "tried again");
    }
}
