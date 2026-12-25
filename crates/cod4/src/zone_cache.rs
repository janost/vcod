//! Walked zones kept by file identity: a client's map change reuses the
//! stock zones' walks, and a map loaded again its own (cod4-client-perf.md
//! 34.7); a test run shares the zones most tests load.

use crate::assets::Assets;
use crate::walk::WalkedFile;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

/// A zone file as a walk read it: its path with links followed, length and
/// modification time, and whether the walk kept the bulk arrays.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ZoneId {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    keep_bulk: bool,
}

impl ZoneId {
    fn of(path: &Path, keep_bulk: bool) -> Option<ZoneId> {
        let md = std::fs::metadata(path).ok()?;
        Some(ZoneId {
            path: path.canonicalize().ok()?,
            len: md.len(),
            modified: md.modified().ok(),
            keep_bulk,
        })
    }
}

/// Walked zones by [`ZoneId`]. A load takes each zone through
/// [`ZoneCache::walked`], then keeps only those ([`ZoneCache::keep`]).
pub struct ZoneCache {
    /// Off, every zone is walked and none kept.
    on: bool,
    zones: Mutex<Vec<(ZoneId, WalkedFile)>>,
}

impl ZoneCache {
    /// An empty cache; `on` false walks every zone and keeps none.
    pub const fn new(on: bool) -> Self {
        Self {
            on,
            zones: Mutex::new(Vec::new()),
        }
    }

    /// The zone file at `path` as `walk` walks it, with or without its
    /// bulk arrays (`keep_bulk`, as `walk` passes it); the cached walk
    /// while the file's length and modification time hold. A file that
    /// cannot be read is walked and not kept.
    pub fn walked(
        &self,
        path: &Path,
        keep_bulk: bool,
        walk: impl FnOnce() -> Result<WalkedFile>,
    ) -> Result<WalkedFile> {
        let id = ZoneId::of(path, keep_bulk).filter(|_| self.on);
        if let Some(id) = &id
            && let Some((_, w)) = self.lock().iter().find(|(k, _)| k == id)
        {
            return Ok(w.clone());
        }
        let w = walk()?;
        if let Some(id) = id {
            let mut zones = self.lock();
            zones.retain(|(k, _)| (&k.path, k.keep_bulk) != (&id.path, id.keep_bulk));
            zones.push((id, w.clone()));
        }
        Ok(w)
    }

    /// Drops every zone but `used`, the ones a load just took.
    pub fn keep(&self, used: &[&Arc<Assets>]) {
        self.lock()
            .retain(|(_, w)| used.iter().any(|u| Arc::ptr_eq(u, &w.assets)));
    }

    fn lock(&self) -> MutexGuard<'_, Vec<(ZoneId, WalkedFile)>> {
        self.zones.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zone file is walked once while it stands: again when its length
    /// or its modification time changed, apart with and without its bulk
    /// arrays, after [`ZoneCache::keep`] dropped it, and each time with
    /// the cache off.
    #[test]
    fn a_zone_is_walked_once_until_it_changes_or_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let [a, b] = ["a.ff", "b.ff"].map(|n| dir.path().join(n));
        std::fs::write(&a, "zone").unwrap();
        std::fs::write(&b, "zone").unwrap();
        let walks = std::cell::Cell::new(0);
        let get = |c: &ZoneCache, path: &Path, bulk: bool| {
            let before = walks.get();
            let zone = c
                .walked(path, bulk, || {
                    walks.set(before + 1);
                    Ok(WalkedFile::default())
                })
                .unwrap()
                .assets;
            (zone, walks.get() > before)
        };
        let c = ZoneCache::new(true);
        let (first, walked) = get(&c, &a, true);
        assert!(walked);
        let (again, walked) = get(&c, &a, true);
        assert!(!walked && Arc::ptr_eq(&first, &again));
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let round = dir.path().join("sub/../a.ff");
        assert!(!get(&c, &round, true).1, "the same file by another path");
        assert!(get(&c, &a, false).1, "without the bulk arrays");
        assert!(!get(&c, &a, true).1, "both walks are kept");

        let (other, walked) = get(&c, &b, true);
        assert!(walked, "another file");
        c.keep(&[&other]);
        assert!(!get(&c, &b, true).1);
        assert!(get(&c, &a, true).1, "dropped by the other's load");

        let stamp = |t| {
            let f = std::fs::File::options().write(true).open(&a).unwrap();
            f.set_modified(t).unwrap();
        };
        let written = std::fs::metadata(&a).unwrap().modified().unwrap();
        std::fs::write(&a, "longer").unwrap();
        stamp(written);
        assert!(get(&c, &a, true).1, "another length");
        stamp(SystemTime::UNIX_EPOCH);
        assert!(get(&c, &a, true).1, "another modification time");
        assert!(!get(&c, &a, true).1);

        let off = ZoneCache::new(false);
        assert!(get(&off, &a, true).1 && get(&off, &a, true).1);
    }
}
