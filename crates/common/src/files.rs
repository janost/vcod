//! The files a player would miss (config, CoD4 stats, CD keys, server
//! lists), written so that a full disk or a crash leaves the old one whole.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often and how long apart a rename over the old file is tried on
/// Windows, where it fails while a scanner or an editor holds the file.
const RENAME_TRIES: u32 = if cfg!(windows) { 6 } else { 1 };
const RENAME_WAIT: Duration = Duration::from_millis(15);

/// Replaces `path` with `bytes` whole or not at all: written beside it, synced, then renamed over
/// it. A symlink keeps pointing at the file it names, the file keeps its mode, and a read-only one
/// is refused.
pub fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace(path, false, |f| f.write_all(bytes))
}

/// [`write_whole`] for a secret: no other user can read it, the temp file
/// included.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace(path, true, |f| f.write_all(bytes))
}

fn replace(
    path: &Path,
    private: bool,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mode = match fs::metadata(path) {
        Ok(m) if m.permissions().readonly() => {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "the file is read-only",
            ));
        }
        Ok(m) => Some(m.permissions()),
        Err(_) => None,
    };
    let tmp = beside(path, &format!("{}.tmp", std::process::id()));
    spool(&tmp, mode.filter(|_| !private), private, fill)
        .and_then(|()| retry(RENAME_TRIES, RENAME_WAIT, || fs::rename(&tmp, path)))
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
    // The rename itself is on disk once the directory is; a file system
    // that cannot sync one has the file either way.
    #[cfg(unix)]
    if let Some(Ok(dir)) = path.parent().map(File::open) {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn spool(
    tmp: &Path,
    mode: Option<fs::Permissions>,
    private: bool,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    // Off a crashed run with this process id: its mode is not ours.
    let _ = fs::remove_file(tmp);
    let mut f = create(tmp, private)?;
    // Windows keeps only the read-only bit there, which is clear.
    if cfg!(unix)
        && let Some(mode) = mode
    {
        f.set_permissions(mode)?;
    }
    fill(&mut f)?;
    f.sync_all()
}

fn create(path: &Path, private: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    o.open(path)
}

/// `f` up to `tries` times, `wait` apart, until it works.
fn retry(tries: u32, wait: Duration, mut f: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut left = tries;
    loop {
        left = left.saturating_sub(1);
        match f() {
            Err(_) if left > 0 => std::thread::sleep(wait),
            done => return done,
        }
    }
}

/// `<path>.<ext>`.
fn beside(path: &Path, ext: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".");
    p.push(ext);
    PathBuf::from(p)
}

/// The file's bytes, `None` when there is none. A caller that gets an
/// error must not write the file: what it holds is not known.
pub fn read_if_any(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Moves a file that reads but makes no sense to `<path>.bad`, over an
/// older one there, so that a new one can take its place.
pub fn set_aside(path: &Path) -> io::Result<()> {
    fs::rename(path, beside(path, "bad"))
}

/// Copies the file or folder `from` to `to`, whole or not at all; none is no error. The copies are
/// writable whatever `from` is.
pub fn copy_whole(from: &Path, to: &Path) -> io::Result<()> {
    if !from.exists() {
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = beside(to, &format!("{}.tmp", std::process::id()));
    copy_tree(from, &tmp)
        .and_then(|()| fs::rename(&tmp, to))
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp).or_else(|_| fs::remove_dir_all(&tmp));
        })
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return fs::write(to, fs::read(from)?);
    }
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let name = e?.file_name();
        copy_tree(&from.join(&name), &to.join(&name))?;
    }
    Ok(())
}

/// Whether `e` says that a folder may not be written to.
pub fn refused(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
    )
}

/// Whether `dir` takes a new file: makes one and removes it.
pub fn takes_files(dir: &Path) -> io::Result<()> {
    let probe = dir.join(format!("vcod.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&probe);
    create(&probe, false)?;
    fs::remove_file(&probe)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_write_replaces_the_file_whole_or_leaves_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.cfg");
        write_whole(&path, b"old bytes, longer than the new").unwrap();
        write_whole(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        // A directory in the file's place: the rename fails, the directory
        // stays and the temp file goes.
        let blocked = dir.path().join("blocked");
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("inside"), b"kept").unwrap();
        assert!(write_whole(&blocked, b"new").is_err());
        assert_eq!(fs::read(blocked.join("inside")).unwrap(), b"kept");
        assert_eq!(names(dir.path()), ["a.cfg", "blocked"]);
    }

    #[test]
    fn a_full_disk_leaves_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.cfg");
        fs::write(&path, b"old").unwrap();
        let full = replace(&path, false, |f| {
            f.write_all(b"ne")?;
            Err(ErrorKind::StorageFull.into())
        });
        assert_eq!(full.unwrap_err().kind(), ErrorKind::StorageFull);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(names(dir.path()), ["a.cfg"]);
    }

    #[test]
    fn a_busy_rename_is_tried_again() {
        let mut calls = 0;
        let mut run = |tries, good| {
            calls = 0;
            let r = retry(tries, Duration::ZERO, || {
                calls += 1;
                match calls == good {
                    true => Ok(()),
                    false => Err(ErrorKind::PermissionDenied.into()),
                }
            });
            (r.is_ok(), calls)
        };
        assert_eq!(run(6, 3), (true, 3));
        assert_eq!(run(6, 9), (false, 6));
        assert_eq!(run(1, 2), (false, 1));
    }

    /// A read-only file is the player's lock on it.
    #[test]
    fn a_read_only_file_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.cfg");
        fs::write(&path, b"mine").unwrap();
        let mut p = fs::metadata(&path).unwrap().permissions();
        p.set_readonly(true);
        fs::set_permissions(&path, p).unwrap();
        assert!(write_whole(&path, b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        assert_eq!(names(dir.path()), ["a.cfg"]);
    }

    #[test]
    #[cfg(unix)]
    fn a_write_keeps_the_link_and_the_mode_and_a_secret_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("link"));
        fs::write(&real, b"old").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_whole(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&real).unwrap(), b"new");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&real), 0o640);
        write_private(&real, b"key").unwrap();
        assert_eq!(mode(&real), 0o600);
        // Private from its first byte.
        let keys = dir.path().join("keys");
        let tmp = beside(&keys, &format!("{}.tmp", std::process::id()));
        let mut seen = 0;
        replace(&keys, true, |_| {
            seen = mode(&tmp);
            Ok(())
        })
        .unwrap();
        assert_eq!((seen, mode(&keys)), (0o600, 0o600));
    }

    #[test]
    fn a_missing_file_and_an_unreadable_one_are_not_the_same() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_if_any(&dir.path().join("none")).unwrap().is_none());
        assert!(read_if_any(dir.path()).is_err());
        assert!(takes_files(dir.path()).is_ok());
        assert!(takes_files(&dir.path().join("none")).is_err());
        assert!(names(dir.path()).is_empty());
    }
}
