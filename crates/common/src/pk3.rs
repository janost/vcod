//! The file system over an install: the search path of paks and loose files, the reads off it
//! and the pak lists a server and a client compare.

use crate::game_dir::Home;
use crate::text::utf8_or_latin1;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

mod loose;
pub mod sent;

/// One open archive file read at a cursor of its own: clones share the
/// handle and read with positioned reads, so no clone moves another's.
#[derive(Clone)]
struct SharedFile {
    file: std::sync::Arc<File>,
    pos: u64,
}

impl SharedFile {
    fn open(path: &Path) -> std::io::Result<Self> {
        Ok(SharedFile {
            file: std::sync::Arc::new(File::open(path)?),
            pos: 0,
        })
    }
}

impl Read for SharedFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(&*self.file, buf, self.pos)?;
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(&*self.file, buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl std::io::Seek for SharedFile {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let pos = match to {
            std::io::SeekFrom::Start(p) => Some(p),
            std::io::SeekFrom::End(d) => self.file.metadata()?.len().checked_add_signed(d),
            std::io::SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = pos.ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before the start")
        })?;
        Ok(self.pos)
    }
}

thread_local! {
    /// The [`ReadLog`] this thread's flagged reads go to, if any.
    static READ_LOG: std::cell::RefCell<Option<ReadLog>> = const { std::cell::RefCell::new(None) };
}

/// The paths whose reads (or [`Pk3Fs::touch`]es) marked a pak while it was installed on a thread: a
/// later load that reuses the part touches them, so the referenced lists come out the same.
/// [`crate::laps::par_map`] carries the caller's log into its workers.
#[derive(Clone, Default)]
pub struct ReadLog(std::sync::Arc<Mutex<Vec<String>>>);

impl ReadLog {
    /// The log installed on this thread.
    pub fn current() -> Option<ReadLog> {
        READ_LOG.with(|l| l.borrow().clone())
    }

    /// Installs `log` (or none) on this thread until the guard drops.
    pub fn install(log: Option<ReadLog>) -> ReadLogGuard {
        ReadLogGuard(READ_LOG.with(|l| l.replace(log)))
    }

    /// `f` with this log installed on the calling thread.
    pub fn record<R>(&self, f: impl FnOnce() -> R) -> R {
        let _g = Self::install(Some(self.clone()));
        f()
    }

    /// The paths logged so far, each once, in first-read order.
    pub fn paths(&self) -> Vec<String> {
        let v = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut seen = std::collections::HashSet::new();
        v.iter()
            .filter(|p| seen.insert(p.as_str()))
            .cloned()
            .collect()
    }

    /// Logs `paths`, each a key another log took, as read.
    pub fn note_all(&self, paths: &[String]) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(paths.iter().cloned());
    }

    fn note(key: &str) {
        READ_LOG.with(|l| {
            if let Some(log) = l.borrow().as_ref() {
                log.0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(key.to_string());
            }
        });
    }
}

/// Puts back the thread's previous [`ReadLog`] on drop.
pub struct ReadLogGuard(Option<ReadLog>);

impl Drop for ReadLogGuard {
    fn drop(&mut self) {
        let prev = self.0.take();
        READ_LOG.with(|l| *l.borrow_mut() = prev);
    }
}

/// Where a lookup lands: an archive and its entry's index, or a loose
/// file on disk.
enum Hit<'a> {
    Pak(usize, usize),
    Loose(&'a Path),
}

/// An overlaid file: `head`, then `body`'s first `len` bytes, which another
/// owner may share.
#[derive(Clone)]
pub struct Overlay {
    pub head: Vec<u8>,
    pub body: Arc<Vec<u8>>,
    pub len: usize,
}

impl From<Vec<u8>> for Overlay {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            head: Vec::new(),
            len: bytes.len(),
            body: Arc::new(bytes),
        }
    }
}

impl Overlay {
    /// The whole file's length.
    pub fn size(&self) -> usize {
        self.head.len() + self.len
    }

    /// Its first `n` bytes, all of a shorter file.
    pub fn first(&self, n: usize) -> Vec<u8> {
        let n = n.min(self.size());
        let h = n.min(self.head.len());
        [&self.head[..h], &self.body[..n - h]].concat()
    }
}

/// A file the search path has, not read yet: it reads on any thread, whatever becomes of the
/// search path meanwhile.
pub struct FoundFile {
    path: String,
    at: FoundAt,
}

enum FoundAt {
    Overlay(Overlay),
    Loose(PathBuf),
    /// The pak's index, a clone of its open archive, the entry's index.
    Pak(usize, zip::ZipArchive<SharedFile>, usize),
}

impl FoundFile {
    /// `path` with its bytes at hand.
    pub fn of_bytes(path: &str, bytes: Vec<u8>) -> FoundFile {
        FoundFile {
            path: path.to_string(),
            at: FoundAt::Overlay(bytes.into()),
        }
    }

    /// The whole file, `None` when it does not read.
    pub fn read(self) -> Option<Vec<u8>> {
        let limit = entry_limit(&self.path);
        self.read_limited(limit)
    }

    fn read_limited(self, limit: u64) -> Option<Vec<u8>> {
        let path = &self.path;
        let (mut zip, entry) = match self.at {
            FoundAt::Overlay(file) => {
                return (file.size() as u64 <= limit).then(|| file.first(file.size()));
            }
            FoundAt::Loose(file) => return read_loose(&file, limit),
            FoundAt::Pak(_, zip, entry) => (zip, entry),
        };
        let f = zip.by_index(entry).ok()?;
        if f.size() > limit {
            log::warn!("{path}: declared size {} exceeds {limit} bytes", f.size());
            return None;
        }
        let mut buf = Vec::with_capacity(f.size() as usize);
        // One byte past the limit is read on purpose: it tells "exactly
        // limit" from "more than limit".
        f.take(limit + 1).read_to_end(&mut buf).ok()?;
        if buf.len() as u64 > limit {
            log::warn!("{path}: entry inflates past {limit} bytes");
            return None;
        }
        Some(buf)
    }

    /// Its first `len` bytes, all of a shorter file.
    pub fn head(&mut self, len: usize) -> Option<Vec<u8>> {
        let mut head = Vec::new();
        match &mut self.at {
            FoundAt::Overlay(file) => return Some(file.first(len)),
            FoundAt::Loose(file) => {
                let f = File::open(file).ok()?;
                f.take(len as u64).read_to_end(&mut head).ok()?;
            }
            FoundAt::Pak(_, zip, entry) => {
                let f = zip.by_index(*entry).ok()?;
                f.take(len as u64).read_to_end(&mut head).ok()?;
            }
        }
        Some(head)
    }
}

/// A loose file's bytes, `None` past `limit` as an archive entry is.
fn read_loose(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > limit {
        log::warn!("{}: past {limit} bytes", path.display());
        return None;
    }
    log::trace!("read {}", path.display());
    Some(buf)
}

/// `rand() + 1`, the Windows CRT's range: never 0.
fn fake_rand() -> i32 {
    use std::hash::{BuildHasher, Hasher};
    let h = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    (h % 0x8000) as i32 + 1
}

/// Largest entry `Pk3Fs::read` will inflate. The biggest stock asset is a
/// lightmapped BSP under 32 MiB; anything past this is a corrupt or hostile pak.
pub const MAX_ENTRY_BYTES: u64 = 64 << 20;

/// How much of `path` a read takes: text costs its reader up to 56 times the file, and many names
/// may lead to one. Behind each limit under 64 MB, the largest file of an install, a mod or a map.
pub fn entry_limit(path: &str) -> u64 {
    const LIMITS: [(&str, u64); 21] = [
        (".bsp", MAX_ENTRY_BYTES),
        (".d3dbsp", MAX_ENTRY_BYTES),
        (".dds", MAX_ENTRY_BYTES),
        (".tga", MAX_ENTRY_BYTES),
        (".jpg", MAX_ENTRY_BYTES),
        (".iwi", MAX_ENTRY_BYTES),
        (".wav", MAX_ENTRY_BYTES),
        (".mp3", MAX_ENTRY_BYTES),
        (".csv", 16 << 20),     // 2.5 MB
        (".atr", 1 << 20),      // 116,497 bytes
        (".script", 512 << 10), // 41,196
        (".efx", 512 << 10),    // 44,967
        (".arena", 64 << 10),   // 3,595
        (".shock", 64 << 10),   // 1,976
        (".techset", 64 << 10), // 1,288
        (".vision", 64 << 10),  // 928
        (".sm", 64 << 10),      // 859
        (".sun", 64 << 10),     // 648
        (".tech", 64 << 10),    // 601
        (".vfcurve", 64 << 10), // 90
        (".stype", 16 << 10),   // 522
    ];
    let path = path.trim_start_matches(['/', '\\']).as_bytes();
    // 9,666 bytes
    if (path.get(..8)).is_some_and(|p| p.eq_ignore_ascii_case(b"weapons/")) {
        return 64 << 10;
    }
    let limit = LIMITS.iter().find(|(ext, _)| {
        let at = path.len().saturating_sub(ext.len());
        path[at..].eq_ignore_ascii_case(ext.as_bytes())
    });
    // a UO anim of 1.2 MB
    limit.map_or(8 << 20, |&(_, limit)| limit)
}

/// Case-insensitive virtual filesystem over the *.pk3 (CoD2: *.iwd) archives of one mod
/// directory and the loose files beside them. Later archives override earlier ones, as
/// the game layers paks; a directory's archives sit over its loose files.
pub struct Pk3Fs {
    /// The directories searched, lowest priority first.
    dirs: Vec<GameDir>,
    /// The paks in `dirs` before `lists` left any out.
    found: Vec<PakInfo>,
    lists: ServerPaks,
    /// The archives searched, lowest priority first; the other per-archive lists follow it.
    paks: Vec<PakInfo>,
    /// Parallel to `paks`: the pak's index in `dirs`, `None` for a
    /// `localized_*` one, which sits under every directory.
    pak_dir: Vec<Option<usize>>,
    /// The directories' own files.
    loose: Arc<loose::Loose>,
    /// `pack->referenced`, set by a read (see `referenced_paks`).
    referenced: Vec<AtomicBool>,
    /// [`Self::set_surfs_unflagged`]: an `xmodelsurfs/` read flags nothing.
    surfs_unflagged: AtomicBool,
    /// `fs_fakeChkSum`, 0 unset (docs/research/cod11-server-handshake.md,
    /// "Loose files").
    fake_checksum: AtomicI32,
    // lowercased entry path -> (archive index, entry index in that zip)
    index: Arc<HashMap<String, (usize, usize)>>,
    // Same with '@' normalized to '_'; BSP material names sometimes spell the
    // '@' surface-type separator as '_'. Consulted when the exact lookup misses.
    alias_index: Arc<HashMap<String, (usize, usize)>>,
    /// `index` without the paks of `distrusted`, for the paths where one of them is on top.
    trusted_index: Arc<HashMap<String, (usize, usize)>>,
    /// Parallel to `paks`: a server sent it and `lists` do not use it.
    distrusted: Vec<bool>,
    sent: sent::SentPaks,
    // Parallel to `paks`, each file held open. A read takes a clone
    // (shared directory, own cursor), so several threads read side by side.
    open: Vec<zip::ZipArchive<SharedFile>>,
    // lowercased path -> bytes `read` returns ahead of every archive.
    overlay: HashMap<String, Overlay>,
    /// `--vanilla`: only [`is_vanilla_pak`]s are on the search path.
    vanilla: bool,
    game: crate::game::Game,
    assets: crate::asset_source::AssetCache,
}

/// One pak on the search path, as the pure-server lists name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PakInfo {
    pub path: PathBuf,
    /// Its directory below the install root (`main`, `mods/x`), the
    /// `<game>/` of `sv_referencedPakNames`.
    pub game: String,
    /// The file name without `.pk3` or `.iwd`.
    pub name: String,
    /// `localized_*`: never in `sv_paks`, searched after every other pak.
    pub localized: bool,
    /// `FS_LoadZipFile`'s checksum (`crate::pak_checksum`), or the one
    /// [`Pk3Fs::open_iwd_dirs_on`] was given.
    pub checksum: i32,
    /// The entry CRCs it came from, which the keyed (pure) checksum reuses.
    pub crcs: Vec<u32>,
}

impl PakInfo {
    /// `<game>/<name>`, as `sv_referencedPakNames` spells it.
    pub fn qualified_name(&self) -> String {
        format!("{}/{}", self.game, self.name)
    }

    /// The checksum keyed with a map load's `checksumFeed`.
    pub fn pure_checksum(&self, checksum_feed: i32) -> i32 {
        crate::pak_checksum::checksums_of(&self.crcs, checksum_feed).pure
    }
}

/// The pak checksums in a server's systeminfo, which narrow a client's search
/// path; empty off a server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerPaks {
    pure: Vec<i32>,
    /// The paks the server's level uses.
    referenced: Vec<i32>,
    /// The server's mod directory, whose paks it uses too.
    fs_game: Option<String>,
}

impl ServerPaks {
    pub fn of(systeminfo: &str, game: crate::game::Game) -> Self {
        let (pure, referenced) = match game.uses_iwds() {
            true => ("sv_iwds", "sv_referencedIwds"),
            false => ("sv_paks", "sv_referencedPaks"),
        };
        let list = |key| crate::net::download::checksum_list(systeminfo, key);
        let fs_game = crate::net::info_value_for_key(systeminfo, "fs_game")
            .filter(|g| !["main", "uo"].iter().any(|b| b.eq_ignore_ascii_case(g)));
        ServerPaks {
            pure: list(pure),
            referenced: list(referenced),
            fs_game: fs_game.map(str::to_string),
        }
    }

    /// Whether the server's level or its mod uses `pak`.
    fn uses(&self, pak: &PakInfo) -> bool {
        self.referenced.contains(&pak.checksum)
            || (self.fs_game.as_ref()).is_some_and(|g| g.eq_ignore_ascii_case(&pak.game))
    }

    /// A pure server's list: a pak off it is left out, but for the
    /// `localized_*` ones, and so are most loose files. `None` when the
    /// server is not pure.
    pub fn pure(&self) -> Option<&[i32]> {
        (!self.pure.is_empty()).then_some(&self.pure)
    }

    /// Whether each of `paks` stays on the search path. Of a pak and its copies [`saved_beside`] it
    /// only those referenced do, when one is: the old name sorts over a copy's. A stock pak has no
    /// such copy, whatever a server lists.
    fn keeps(&self, paks: &[PakInfo], kind: ArchiveKind) -> Vec<bool> {
        let family = |p: &PakInfo| {
            let name = saved_beside(&p.name).unwrap_or(&p.name);
            (p.game.to_lowercase(), name.to_lowercase())
        };
        let referenced = |p: &PakInfo| self.referenced.contains(&p.checksum);
        let stock = stock_test(paks, kind);
        let updated: std::collections::HashSet<_> = paks
            .iter()
            .filter(|p| referenced(p) && !stock(p))
            .map(family)
            .collect();
        paks.iter()
            .map(|p| {
                let newest = referenced(p) || stock(p) || !updated.contains(&family(p));
                let listed = |pure: &[i32]| p.localized || pure.contains(&p.checksum);
                newest && self.pure().is_none_or(listed)
            })
            .collect()
    }
}

/// `<name>` of a `<name>.<checksum %08x>`: what a client saves a pak as when
/// it holds a file of that name already.
fn saved_beside(name: &str) -> Option<&str> {
    let (stem, sum) = name.rsplit_once('.')?;
    (!stem.is_empty() && sum.len() == 8 && sum.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(stem)
}

/// An entry's name: the engine's Latin-1 bytes, or a newer packer's UTF-8.
fn entry_name(raw: &[u8]) -> String {
    utf8_or_latin1(raw.to_vec())
}

/// A lookup key: case folded, a backslash as a slash (`FS_HashFileName` coduo_lnxded 0x806077a,
/// `FS_FilenameCompare` 0x806161e), a leading one dropped (`FS_FOpenFileRead`, CoDMP.exe
/// 0x00429a70, CoDUOMP.exe 0x0042d760, coduo_lnxded 0x08061a74). UO's effect files use all three.
fn path_key(path: &str) -> String {
    path.trim_start_matches(['/', '\\'])
        .to_lowercase()
        .replace('\\', "/")
}

/// `FS_AddGameDirectory`'s sort as a key: `paksort` (1.1d 0x80602c0, CoDMP.exe 0x42bbe0; "The
/// compare" in cod11-server-handshake.md) and CoD2's `iwdsort` (cod2mp Mac 1.3 0x34412). Localized
/// and plain archives never meet here.
fn archive_sort_key(file: &str) -> String {
    let upper = file.to_ascii_uppercase().replace(['\\', ':'], "/");
    let foreign = upper.strip_prefix("LOCALIZED_").is_some_and(|rest| {
        let lang: String = rest.chars().take_while(char::is_ascii_alphabetic).collect();
        lang != "ENGLISH"
    });
    format!("{}{upper}", u8::from(foreign))
}

/// The archives a search path is built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    /// CoD1's `*.pk3`.
    Pk3,
    /// CoD2's `*.iwd`, plain zips under another name.
    Iwd,
}

impl ArchiveKind {
    fn of(game: crate::game::Game) -> Self {
        match game.uses_iwds() {
            true => ArchiveKind::Iwd,
            false => ArchiveKind::Pk3,
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            ArchiveKind::Pk3 => "pk3",
            ArchiveKind::Iwd => "iwd",
        }
    }
}

/// `kind`'s archives directly in `dir`, highest priority first: the engine
/// sorts them ascending and pushes each on the head of the search path.
fn archives_in(dir: &Path, kind: ArchiveKind) -> Result<Vec<PathBuf>> {
    let mut archives: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(kind.ext()))
        })
        .collect();
    archives.sort_by_cached_key(|p| {
        std::cmp::Reverse(archive_sort_key(
            &p.file_name().unwrap_or_default().to_string_lossy(),
        ))
    });
    Ok(archives)
}

/// File `name` as `FS_FOpenFileRead` finds it over `dirs`, highest priority first: each directory's
/// archives, then its loose file; then every directory's `localized_*` archives
/// (cod4-handshake.md 14.1). Out of a `main/` a loose file must be one 1.7 reads there.
pub fn read_search(dirs: &[PathBuf], kind: ArchiveKind, name: &str) -> Option<Vec<u8>> {
    read_search_limited(dirs, kind, name, entry_limit(name))
}

fn read_search_limited(
    dirs: &[PathBuf],
    kind: ArchiveKind,
    name: &str,
    limit: u64,
) -> Option<Vec<u8>> {
    let key = path_key(name);
    let loose = crate::game_dir::confined_rel_path(name);
    let member = |pak: &Path| -> Option<Vec<u8>> {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(pak).ok()?).ok()?;
        let entry = zip
            .file_names_raw()
            .position(|n| path_key(&entry_name(n)) == key)?;
        let f = zip.by_index(entry).ok()?;
        let mut out = Vec::new();
        f.take(limit + 1).read_to_end(&mut out).ok()?;
        (out.len() as u64 <= limit).then_some(out)
    };
    let localized = |p: &PathBuf| {
        p.file_name().is_some_and(|n| {
            n.to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("localized_")
        })
    };
    for dir in dirs {
        let paks = archives_in(dir, kind).unwrap_or_default();
        if let Some(data) = paks
            .iter()
            .filter(|p| !localized(p))
            .find_map(|p| member(p))
        {
            return Some(data);
        }
        let main = dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("main"));
        if let Some(rel) = &loose
            && (!main || loose::cod4_main_reads(&key))
            && let Ok(data) = std::fs::read(dir.join(rel))
        {
            return Some(data);
        }
    }
    dirs.iter()
        .flat_map(|d| archives_in(d, kind).unwrap_or_default())
        .filter(|p| localized(p))
        .find_map(|p| member(&p))
}

/// The readable paks of `dirs` (lowest priority first), highest priority first: every directory's
/// paks, the later directory's ahead, then every directory's `localized_*` paks the same way. An
/// unreadable pak is skipped.
pub fn search_paks(dirs: &[GameDir]) -> Vec<PakInfo> {
    search_archives(dirs, ArchiveKind::Pk3)
}

/// A directory of the search path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameDir {
    pub path: PathBuf,
    /// Its [`game_name`].
    pub game: String,
}

impl GameDir {
    /// `dir` beside `base`, the first of a search path in one root.
    fn beside(base: &Path, dir: PathBuf) -> GameDir {
        let game = game_name(base.parent().unwrap_or(Path::new("")), &dir);
        GameDir { path: dir, game }
    }
}

/// `dir` below `root`, as `FS_AddGameDirectory` gets it: a nested `fs_game`
/// whole. A directory outside the root goes by its last name.
pub fn game_name(root: &Path, dir: &Path) -> String {
    use std::path::Component;
    let below = dir.strip_prefix(root).ok().and_then(|rel| {
        rel.components()
            .map(|c| match c {
                Component::Normal(n) => Some(n.to_string_lossy()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
    });
    let name = match below {
        Some(parts) => parts.join("/"),
        None => dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    // A copy's `Main/` goes by the engine's own spelling.
    match ["main", "uo"]
        .iter()
        .find(|b| b.eq_ignore_ascii_case(&name))
    {
        Some(base) => base.to_string(),
        None => name,
    }
}

/// [`search_paks`] over `kind`'s archives. CoD2 orders its directories and
/// its `localized_*` iwds the same way (`FS_AddGameDirectory`, cod2mp Mac
/// 1.3 0x34ffe).
pub fn search_archives(dirs: &[GameDir], kind: ArchiveKind) -> Vec<PakInfo> {
    scan_archives(dirs, kind).unwrap_or_else(|e| {
        log::error!("{e:#}");
        Vec::new()
    })
}

/// [`search_archives`], failing when the process may open no more files.
fn scan_archives(dirs: &[GameDir], kind: ArchiveKind) -> Result<Vec<PakInfo>> {
    let mut main = Vec::new();
    let mut localized = Vec::new();
    for GameDir { path: dir, game } in dirs.iter().rev() {
        let paths = archives_in(dir, kind).unwrap_or_default();
        let crcs = crate::laps::par_map(&paths, |path| {
            crate::pak_checksum::entry_crcs(std::io::BufReader::new(File::open(path)?))
        });
        for (path, crcs) in paths.into_iter().zip(crcs) {
            let Some(crcs) = readable(crcs, &path, kind)? else {
                continue;
            };
            let name = path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let info = PakInfo {
                localized: name.to_ascii_lowercase().starts_with("localized_"),
                checksum: crate::pak_checksum::checksums_of(&crcs, 0).checksum,
                crcs,
                game: game.clone(),
                name,
                path,
            };
            if info.localized {
                localized.push(info);
            } else {
                main.push(info);
            }
        }
    }
    main.extend(localized);
    Ok(main)
}

/// `None`, warned about, for an archive that does not read (a half-finished download), so the rest
/// still loads. Out of file handles is an error: every pak after it would go missing.
fn readable<T>(read: Result<T>, path: &Path, kind: ArchiveKind) -> Result<Option<T>> {
    match read {
        Ok(t) => Ok(Some(t)),
        Err(e) if out_of_files(&e) => Err(e).with_context(|| {
            format!(
                "cannot open {}: too many files are open. Raise the limit on open files (ulimit -n)",
                path.display()
            )
        }),
        Err(e) => {
            log::warn!("skipping unreadable {} {}: {e}", kind.ext(), path.display());
            Ok(None)
        }
    }
}

/// `EMFILE` or `ENFILE`; `ERROR_TOO_MANY_OPEN_FILES` on Windows.
fn out_of_files(e: &anyhow::Error) -> bool {
    let code = e
        .downcast_ref::<std::io::Error>()
        .and_then(|e| e.raw_os_error());
    match cfg!(windows) {
        true => code == Some(4),
        false => matches!(code, Some(23 | 24)),
    }
}

/// What `--vanilla` keeps: the stock paks `FS_idPak` names, `localized_*` ones included, and on UO
/// `uo/uomappack00`, which a stock 1.51b server lists in `sv_pakNames`
/// (crates/server/tests/fixtures/configstrings/mp_cassino-dm-uo-pure.txt).
pub fn is_vanilla_pak(pak: &PakInfo, t: &crate::net::wire::Transport) -> bool {
    let name = pak.qualified_name();
    let uo = t.version == crate::net::protocol::PROTOCOL_V22.transport.version;
    crate::net::download::is_stock_pak(&name, t)
        || (uo && name.eq_ignore_ascii_case("uo/uomappack00"))
}

/// A stock iwd by its qualified name (`main/iw_07`): `FS_iwIwd(name, "main")`, the same test in
/// CoD2 1.3 (lnxded 0x8065324) and CoD4 1.7 (0x81286c2).
pub fn is_stock_iwd(qualified: &str) -> bool {
    crate::pak_checksum::fs_iw_iwd(qualified, "main")
}

/// The test for a stock pak of the install that holds `paks`.
fn stock_test(paks: &[PakInfo], kind: ArchiveKind) -> impl Fn(&PakInfo) -> bool + use<> {
    let proto = crate::net::protocol::install_protocol_of(paks);
    move |p| match kind {
        ArchiveKind::Pk3 => is_vanilla_pak(p, &proto.transport),
        ArchiveKind::Iwd => is_stock_iwd(&p.qualified_name()),
    }
}

/// `base` and what sits under it, lowest priority first: a base other than
/// `main` sits over its sibling `main/`, the way United Offensive searches
/// `uo/` then `main/` (docs/research/coduo-diff.md, section 1).
fn base_dirs(base: &Path) -> Vec<PathBuf> {
    let main = base
        .file_name()
        .filter(|n| !n.eq_ignore_ascii_case("main"))
        .and_then(|_| base.parent())
        .and_then(|root| crate::game_dir::resolve_dir(root, "main"));
    main.into_iter().chain([base.to_path_buf()]).collect()
}

/// One entry of the Mods menu: a directory beside the base game and its
/// `description.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModEntry {
    pub dir: String,
    /// Empty when the mod has no description; the menu shows `dir` then.
    pub description: String,
}

/// `FS_GetModList` (CoDMP.exe 0x43b030): the directories of `home` other than `main`, `base` and
/// hidden ones that hold a pak, by name, each with 48 characters of its `description.txt`. CoD2's
/// (Mac 0x47470) lists `main` too. vcod leaves out United Offensive, which is no mod.
pub fn mod_list(home: &Home, base: &str, game: crate::game::Game) -> Vec<ModEntry> {
    let kind = ArchiveKind::of(game);
    let listed = |d: &str| {
        !d.starts_with('.')
            && (kind == ArchiveKind::Iwd
                || !d.eq_ignore_ascii_case("main") && !d.eq_ignore_ascii_case(base))
    };
    // A client of UO downloads into a `uo/` of the home folder without its paks.
    let has_uo = crate::game_dir::has_uo(home.install());
    let mut names: Vec<String> = (home.dirs("").iter())
        .filter_map(|root| Some((root, std::fs::read_dir(root).ok()?)))
        .flat_map(|(root, rd)| rd.flatten().map(move |e| (root, e.file_name())))
        .filter_map(|(root, name)| Some((root, name.into_string().ok()?)))
        .filter(|(_, d)| listed(d))
        .filter(|(_, d)| !(has_uo && d.eq_ignore_ascii_case("uo")))
        .filter(|(root, d)| archives_in(&root.join(d), kind).is_ok_and(|p| !p.is_empty()))
        .map(|(_, name)| name)
        .collect();
    names.sort_by_key(|n| n.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let described = |dir: String| {
        let files = home.dirs(Path::new(&dir).join("description.txt"));
        let text = files.iter().find_map(|f| std::fs::read(f).ok());
        let text: String = utf8_or_latin1(text.unwrap_or_default())
            .chars()
            .take(48)
            .collect();
        let description = match text.trim_end() {
            "" if dir.eq_ignore_ascii_case("main") => "Call of Duty 2 Multiplayer".into(),
            text => text.to_string(),
        };
        ModEntry { dir, description }
    };
    names.into_iter().map(described).collect()
}

impl Pk3Fs {
    pub fn open(mod_dir: &Path) -> Result<Self> {
        Self::open_search(mod_dir, None, None, false)
    }

    /// `base`'s paks, then `game`'s on top of them: the search path a
    /// systeminfo `fs_game` gives (docs/research/cod11-front-end.md, section
    /// 16). A `game` directory that does not exist yet adds nothing. `lists` leave off what
    /// `FS_PakIsPure` hides on a pure server, and the older copy of an updated pak on any.
    /// `vanilla` leaves off `game` and every pak but an [`is_vanilla_pak`].
    pub fn open_search(
        base: &Path,
        game: Option<&Path>,
        lists: Option<&ServerPaks>,
        vanilla: bool,
    ) -> Result<Self> {
        if !base.is_dir() {
            bail!(
                "cannot read mod dir {}: {}",
                base.display(),
                crate::game_dir::INSTALL_HINT
            );
        }
        let mut dirs = base_dirs(base);
        if let Some(g) = game.filter(|g| g.is_dir()) {
            if vanilla {
                log::info!("vanilla: not searching {}", g.display());
            } else {
                dirs.push(g.to_path_buf());
            }
        }
        let dirs = dirs.into_iter().map(|d| GameDir::beside(base, d));
        Self::open_dirs(crate::game::Game::Cod1, dirs.collect(), lists, vanilla)
    }

    /// `game`'s archives in `dirs`, lowest priority first, as [`search_paks`] orders
    /// them; `lists` and `vanilla` as in [`open_search`](Self::open_search).
    pub fn open_dirs(
        game: crate::game::Game,
        dirs: Vec<GameDir>,
        lists: Option<&ServerPaks>,
        vanilla: bool,
    ) -> Result<Self> {
        Self::open_archives(dirs, lists, None, vanilla, game)
    }

    /// A CoD2 search path: `base`'s `.iwd`s, then `game`'s on top of them.
    /// No `--vanilla` yet; that is CoD1's.
    pub fn open_iwd(base: &Path, game: Option<&Path>) -> Result<Self> {
        Self::open_iwd_dirs(base, game, false)
    }

    /// [`Self::open_iwd`] over `base` alone with its [`is_stock_iwd`]s
    /// only: tests that assert the stock assets read it, so a third-party
    /// iwd in `main/` cannot move them.
    pub fn open_iwd_stock(base: &Path) -> Result<Self> {
        Self::open_iwd_dirs(base, None, true)
    }

    fn open_iwd_dirs(base: &Path, game: Option<&Path>, stock: bool) -> Result<Self> {
        if !base.is_dir() {
            bail!(
                "cannot read game dir {}: {}",
                base.display(),
                crate::game_dir::INSTALL_HINT
            );
        }
        let mut dirs = vec![base.to_path_buf()];
        dirs.extend(game.filter(|g| g.is_dir()).map(Path::to_path_buf));
        let dirs = dirs.into_iter().map(|d| GameDir::beside(base, d));
        Self::open_dirs(crate::game::Game::Cod2, dirs.collect(), None, stock)
    }

    /// CoD4's `dirs` on a server; `checksum` is what `lists` hold of an iwd's entry CRCs, `None`
    /// for CoD1's and CoD2's own.
    pub fn open_iwd_dirs_on(
        dirs: Vec<GameDir>,
        lists: &ServerPaks,
        checksum: Option<fn(&[u32]) -> i32>,
    ) -> Result<Self> {
        Self::open_archives(dirs, Some(lists), checksum, false, crate::game::Game::Cod4)
    }

    fn open_archives(
        dirs: Vec<GameDir>,
        lists: Option<&ServerPaks>,
        checksum: Option<fn(&[u32]) -> i32>,
        vanilla: bool,
        game: crate::game::Game,
    ) -> Result<Self> {
        use crate::game::Game;
        let kind = ArchiveKind::of(game);
        let Some(base) = dirs.first().map(|d| d.path.clone()) else {
            bail!("{}", crate::game_dir::INSTALL_HINT);
        };
        let mut paks = scan_archives(&dirs, kind)?;
        let rule = match game {
            _ if vanilla => loose::Rule::Off,
            Game::Cod1 => {
                let proto = crate::net::protocol::install_protocol_of(&paks);
                match proto.transport.version == crate::net::protocol::PROTOCOL_V1.transport.version
                {
                    true => loose::Rule::Cod11,
                    false => loose::Rule::Cod15,
                }
            }
            Game::Cod2 => loose::Rule::Cod2,
            Game::Cod4 => loose::Rule::Cod4,
        };
        if vanilla {
            let stock = stock_test(&paks, kind);
            paks.retain(|p| {
                let keep = stock(p);
                if !keep {
                    log::info!("vanilla: skipping {}", p.path.display());
                }
                keep
            });
        }
        if let Some(checksum) = checksum {
            for p in &mut paks {
                p.checksum = checksum(&p.crcs);
            }
        }
        let lists = lists.cloned().unwrap_or_default();
        let sent = sent::SentPaks::read(&dirs);
        let found = paks;
        let mut paks = Vec::with_capacity(found.len());
        for (p, keep) in found.iter().zip(lists.keeps(&found, kind)) {
            match keep {
                true => paks.push(p.clone()),
                false => log::info!("{}: not the server's", p.path.display()),
            }
        }
        // Override order: the lowest priority first.
        paks.reverse();
        if paks.is_empty() {
            let whose = match lists.pure() {
                Some(_) => " the server lists",
                None => "",
            };
            bail!(
                "no .{} archives{whose} found in {}",
                kind.ext(),
                base.display()
            );
        }
        let mut index = HashMap::new();
        let mut alias_index = HashMap::new();
        let mut trusted_index = HashMap::new();
        let mut distrusted = Vec::with_capacity(paks.len());
        let zips = crate::laps::par_map(&paks, |pak| {
            Ok(zip::ZipArchive::new(SharedFile::open(&pak.path)?)?)
        });
        // Archive indices count the readable ones.
        let mut open = Vec::with_capacity(paks.len());
        let mut readable_paks = Vec::with_capacity(paks.len());
        for (pak, zip) in paks.into_iter().zip(zips) {
            let Some(zip) = readable(zip, &pak.path, kind)? else {
                continue;
            };
            let i = open.len();
            let distrust = sent.holds(&pak) && !lists.uses(&pak);
            // Before its entries: two of them may fold to one path.
            distrusted.push(distrust);
            for (entry, name) in zip.file_names_raw().enumerate() {
                let key = path_key(&entry_name(name));
                if key.contains('@') {
                    alias_index.insert(key.replace('@', "_"), (i, entry));
                }
                if !distrust {
                    index.insert(key, (i, entry));
                } else if let Some(under) = index.insert(key.clone(), (i, entry))
                    && !distrusted[under.0]
                {
                    trusted_index.insert(key, under);
                }
            }
            open.push(zip);
            readable_paks.push(pak);
        }
        let paks = readable_paks;
        if paks.is_empty() {
            bail!("no readable .{} archives in {}", kind.ext(), base.display());
        }
        let referenced = paks.iter().map(|_| AtomicBool::new(false)).collect();
        let pak_dir = paks
            .iter()
            .map(|p| {
                let dir = p.path.parent()?;
                (!p.localized).then(|| dirs.iter().position(|d| d.path == dir))?
            })
            .collect();
        let loose = loose::Loose::scan(&dirs, kind.ext(), rule, lists.pure().is_some());
        Ok(Self {
            dirs,
            found,
            lists,
            pak_dir,
            loose: Arc::new(loose),
            paks,
            referenced,
            surfs_unflagged: AtomicBool::new(false),
            fake_checksum: AtomicI32::new(0),
            index: Arc::new(index),
            alias_index: Arc::new(alias_index),
            trusted_index: Arc::new(trusted_index),
            distrusted,
            sent,
            open,
            overlay: HashMap::new(),
            vanilla,
            game,
            assets: Default::default(),
        })
    }

    /// This search path as its open left it, the parsed paks shared and the disk not read.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn reopened(&self) -> Self {
        Self {
            dirs: self.dirs.clone(),
            found: self.found.clone(),
            lists: self.lists.clone(),
            paks: self.paks.clone(),
            pak_dir: self.pak_dir.clone(),
            loose: self.loose.clone(),
            referenced: self.paks.iter().map(|_| AtomicBool::new(false)).collect(),
            surfs_unflagged: AtomicBool::new(false),
            fake_checksum: AtomicI32::new(0),
            index: self.index.clone(),
            alias_index: self.alias_index.clone(),
            trusted_index: self.trusted_index.clone(),
            distrusted: self.distrusted.clone(),
            sent: self.sent.clone(),
            open: self.open.clone(),
            overlay: HashMap::new(),
            vanilla: self.vanilla,
            game: self.game,
            assets: Default::default(),
        }
    }

    /// Whether the search path was opened `--vanilla`.
    pub fn vanilla(&self) -> bool {
        self.vanilla
    }

    /// The game whose search path was opened.
    pub fn game(&self) -> crate::game::Game {
        self.game
    }

    /// What `Pk3Fs::load` loaded from this search path.
    pub(crate) fn asset_cache(&self) -> &crate::asset_source::AssetCache {
        &self.assets
    }

    /// The directories searched, lowest priority first.
    pub fn dirs(&self) -> &[GameDir] {
        &self.dirs
    }

    /// Every read off disk takes the same file on `other`: the directories,
    /// the paks and the loose files a server's lists leave are the same.
    pub fn reads_same(&self, other: &Pk3Fs) -> bool {
        let sums = |fs: &Pk3Fs| -> Vec<i32> { fs.paks().map(|p| p.checksum).collect() };
        self.dirs == other.dirs && sums(self) == sums(other) && self.loose.reads_same(&other.loose)
    }

    /// Whether a search path opened over the same paks under `lists` would
    /// read as this one does, menus and configs too.
    pub fn reads_same_under(&self, lists: &ServerPaks) -> bool {
        let kind = ArchiveKind::of(self.game);
        let mut sent = self.found.iter().filter(|p| self.sent.holds(p));
        sent.all(|p| self.lists.uses(p) == lists.uses(p))
            && self.lists.pure().is_some() == lists.pure().is_some()
            && self.lists.keeps(&self.found, kind) == lists.keeps(&self.found, kind)
    }

    /// The search path's paks, highest priority first.
    pub fn paks(&self) -> impl Iterator<Item = &PakInfo> {
        self.paks.iter().rev()
    }

    /// The paks a file was read from since the search path opened (retail
    /// clears the flags at each `FS_Restart`), skipping the file types
    /// `FS_FOpenFileRead` leaves unflagged; highest priority first.
    pub fn referenced_paks(&self) -> Vec<&PakInfo> {
        self.paks
            .iter()
            .zip(&self.referenced)
            .rev()
            .filter(|(_, r)| r.load(Ordering::Relaxed))
            .map(|(p, _)| p)
            .collect()
    }

    /// The search path's paks, highest priority first, each with whether a
    /// file was read from it (`pack->referenced`).
    pub fn paks_read(&self) -> impl Iterator<Item = (&PakInfo, bool)> {
        self.paks
            .iter()
            .zip(&self.referenced)
            .rev()
            .map(|(p, r)| (p, r.load(Ordering::Relaxed)))
    }

    /// `FS_ClearPakReferences(0)`: what `SV_SpawnServer` runs before the
    /// map loads, so the referenced lists name what this level read.
    pub fn clear_references(&self) {
        for r in &self.referenced {
            r.store(false, Ordering::Relaxed);
        }
        // A cached asset would skip the reads that mark its paks again.
        self.assets.clear();
    }

    /// What [`Self::read`] of `path` marks, after a [`Self::read_unflagged`]
    /// of it: an overlaid path marks nothing, any other its pak.
    pub fn mark_read(&self, path: &str) {
        if !self.overlay.contains_key(&path_key(path)) {
            self.touch(path);
        }
    }

    /// Marks `path`'s pak referenced as a read would, without reading it.
    pub fn touch(&self, path: &str) {
        let key = path_key(path);
        if let Some(Hit::Pak(ai, _)) = self.hit(&key)
            && self.flags(&key)
        {
            self.referenced[ai].store(true, Ordering::Relaxed);
            ReadLog::note(&key);
        }
    }

    /// Where a read of `key` lands (`FS_FOpenFileRead`): the highest directory's paks, then its
    /// loose files, then the next directory's, the `localized_*` paks under them all. The `@` alias
    /// answers only when no exact name does.
    fn hit(&self, key: &str) -> Option<Hit<'_>> {
        self.hit_over(self.index.get(key), key).or_else(|| {
            let &(ai, entry) = self.alias_index.get(key)?;
            Some(Hit::Pak(ai, entry))
        })
    }

    /// [`Self::hit`] past the paks of `distrusted`.
    fn trusted_hit(&self, key: &str) -> Option<Hit<'_>> {
        let top = self.index.get(key).filter(|(ai, _)| !self.distrusted[*ai]);
        self.hit_over(top.or_else(|| self.trusted_index.get(key)), key)
    }

    /// `pak`, the highest one's entry of `key`, or a loose file over it.
    fn hit_over(&self, pak: Option<&(usize, usize)>, key: &str) -> Option<Hit<'_>> {
        if let Some(f) = self.loose.readable(key) {
            let over = pak.and_then(|(ai, _)| self.pak_dir[*ai]);
            if over.is_none_or(|d| f.dir > d) {
                return Some(Hit::Loose(&f.path));
            }
        }
        pak.map(|&(ai, entry)| Hit::Pak(ai, entry))
    }

    /// The `cp` command after a map load (`crate::pak_checksum::pure_command`), keyed with the
    /// gamestate's `checksumFeed`. `dlls` are the protocol's client game and UI modules; the
    /// general list is every referenced pak but the `localized_*` ones.
    pub fn pure_command(&self, checksum_feed: i32, dlls: [&str; 2]) -> String {
        let dll = |name: &str| {
            self.source_pak(name)
                .map(|p| p.pure_checksum(checksum_feed))
        };
        let general: Vec<i32> = self
            .referenced_paks()
            .iter()
            .filter(|p| !p.localized)
            .map(|p| p.pure_checksum(checksum_feed))
            .collect();
        let fake = self.fake_checksum();
        crate::pak_checksum::pure_command(dll(dlls[0]), dll(dlls[1]), &general, checksum_feed, fake)
    }

    /// `fs_fakeChkSum`: `rand() + 1` from a loose read of a type off the
    /// list, 0 before one.
    pub fn fake_checksum(&self) -> i32 {
        self.fake_checksum.load(Ordering::Relaxed)
    }

    /// Hands the fake checksum to a reopened search path: vcod's reopen is
    /// none of the points that clear retail's.
    pub fn keep_fake_checksum(&self, from: &Pk3Fs) {
        self.fake_checksum
            .store(from.fake_checksum(), Ordering::Relaxed);
    }

    /// `FS_Restart`: 1.1's `FS_Shutdown` clears the fake checksum
    /// (CoDMP.exe 0x42cd68); 1.5's and UO's keep it.
    pub fn restart_fake_checksum(&self) {
        if self.loose.cod11() {
            self.fake_checksum.store(0, Ordering::Relaxed);
        }
    }

    /// `FS_PureServerSetLoadedPaks` taking a new non-empty list: 1.5 and UO
    /// clear the fake checksum (CoDMP.exe 0x43f2ab, CoDUOMP.exe 0x441439);
    /// 1.1 keeps it.
    pub fn pure_list_fake_checksum(&self) {
        if !self.loose.cod11() {
            self.fake_checksum.store(0, Ordering::Relaxed);
        }
    }

    /// The pak `path` comes from, by the same lookup as `read`; `None`
    /// for a loose file.
    pub fn source_pak(&self, path: &str) -> Option<&PakInfo> {
        match self.hit(&path_key(path))? {
            Hit::Pak(ai, _) => Some(&self.paks[ai]),
            Hit::Loose(_) => None,
        }
    }

    /// A filesystem with no archives; every lookup misses. For tests that
    /// need the type but not the game.
    pub fn empty() -> Self {
        Self::empty_of(crate::game::Game::Cod1)
    }

    /// [`Self::empty`] of `game`'s kind.
    pub fn empty_of(game: crate::game::Game) -> Self {
        Self {
            dirs: Vec::new(),
            found: Vec::new(),
            lists: ServerPaks::default(),
            paks: Vec::new(),
            pak_dir: Vec::new(),
            loose: loose::Loose::off().into(),
            referenced: Vec::new(),
            surfs_unflagged: AtomicBool::new(false),
            fake_checksum: AtomicI32::new(0),
            index: Default::default(),
            alias_index: Default::default(),
            trusted_index: Default::default(),
            distrusted: Vec::new(),
            sent: sent::SentPaks::default(),
            open: Vec::new(),
            overlay: HashMap::new(),
            vanilla: false,
            game,
            assets: Default::default(),
        }
    }

    /// Serves `file` for `path` ahead of every archive, the way a later pak
    /// overrides an earlier one: a CoD4 level's loaded sounds, a test's patched asset.
    pub fn overlay(&mut self, path: &str, file: impl Into<Overlay>) {
        self.overlay.insert(path_key(path), file.into());
        self.assets.clear();
    }

    /// Same lookup as `read`, without touching the archive.
    pub fn contains(&self, path: &str) -> bool {
        let key = path_key(path);
        self.overlay.contains_key(&key) || self.hit(&key).is_some()
    }

    /// The archive `read(path)` would hit; `None` for a loose file.
    pub fn source_archive(&self, path: &str) -> Option<&Path> {
        match self.hit(&path_key(path))? {
            Hit::Pak(ai, _) => Some(&self.paks[ai].path),
            Hit::Loose(_) => None,
        }
    }

    /// [`Self::read_limited`] to what a file of its kind may hold ([`entry_limit`]).
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.read_limited(path, entry_limit(path))
    }

    /// For the menus and configs that run on their own: without the paks that servers sent, but
    /// for those the server of [`ServerPaks`] uses.
    pub fn trusted(&self) -> Trusted<'_> {
        Trusted {
            fs: self,
            cache: Default::default(),
        }
    }

    /// How many paks [`Self::trusted`] leaves out.
    pub fn distrusted(&self) -> usize {
        self.distrusted.iter().filter(|d| **d).count()
    }

    /// `None` when the entry is missing, unreadable, or inflates past
    /// `limit` bytes. The zip central directory's size field only sizes the
    /// buffer; the stream itself is bounded, since the field can lie.
    pub fn read_limited(&self, path: &str, limit: u64) -> Option<Vec<u8>> {
        self.read_flagging(path, limit, true, Self::hit)
    }

    /// [`Self::read`] up to the bytes: the lookup and its marks, for a read on another thread.
    pub fn found(&self, path: &str) -> Option<FoundFile> {
        self.found_flagging(path, true, Self::hit)
    }

    /// [`Self::read`] that marks no pak referenced: a read ahead of need
    /// (a load's parallel prefetch), whose user calls [`Self::mark_read`]
    /// on the path if and when it takes the bytes.
    pub fn read_unflagged(&self, path: &str) -> Option<Vec<u8>> {
        self.read_flagging(path, entry_limit(path), false, Self::hit)
    }

    fn read_flagging<'a>(
        &'a self,
        path: &str,
        limit: u64,
        flag: bool,
        find: impl Fn(&'a Self, &str) -> Option<Hit<'a>>,
    ) -> Option<Vec<u8>> {
        self.found_flagging(path, flag, find)?.read_limited(limit)
    }

    fn found_flagging<'a>(
        &'a self,
        path: &str,
        flag: bool,
        find: impl Fn(&'a Self, &str) -> Option<Hit<'a>>,
    ) -> Option<FoundFile> {
        let key = path_key(path);
        let file = self.locate(path, &key, find)?;
        match &file.at {
            FoundAt::Overlay(_) => {}
            FoundAt::Loose(_) => {
                if self.loose.fakes_checksum(&key) {
                    self.fake_checksum.store(fake_rand(), Ordering::Relaxed);
                }
            }
            FoundAt::Pak(ai, ..) => {
                if flag && self.flags(&key) {
                    self.referenced[*ai].store(true, Ordering::Relaxed);
                    ReadLog::note(&key);
                }
                // `fs_debug 1`'s line, for diffing what a load reads against retail.
                log::trace!("read {path} from {}", self.paks[*ai].qualified_name());
            }
        }
        Some(file)
    }

    /// Where `key` is, `path` its name in a warning. Marks no pak referenced.
    fn locate<'a>(
        &'a self,
        path: &str,
        key: &str,
        find: impl Fn(&'a Self, &str) -> Option<Hit<'a>>,
    ) -> Option<FoundFile> {
        let at = match self.overlay.get(key) {
            Some(file) => FoundAt::Overlay(file.clone()),
            None => match find(self, key)? {
                Hit::Pak(ai, entry) => FoundAt::Pak(ai, self.archive(ai), entry),
                Hit::Loose(file) => FoundAt::Loose(file.to_path_buf()),
            },
        };
        Some(FoundFile {
            path: path.to_string(),
            at,
        })
    }

    /// The first `len` bytes of `path`, all of a shorter file: a header
    /// ahead of the read. Marks no pak referenced.
    pub fn read_head(&self, path: &str, len: usize) -> Option<Vec<u8>> {
        self.locate(path, &path_key(path), Self::hit)?.head(len)
    }

    /// `path`'s size and the CRC-32 its archive's central directory keeps
    /// for its bytes, `size << 32 | crc`, read without inflating it; `None`
    /// for an overlaid, loose or missing entry.
    pub fn entry_checksum(&self, path: &str) -> Option<u64> {
        let key = path_key(path);
        if self.overlay.contains_key(&key) {
            return None;
        }
        let Hit::Pak(ai, entry) = self.hit(&key)? else {
            return None;
        };
        let mut zip = self.archive(ai);
        let f = zip.by_index(entry).ok()?;
        Some(f.size() << 32 | u64::from(f.crc32()))
    }

    /// Archive `ai` at a cursor of its own, sharing the open file and the
    /// parsed central directory.
    fn archive(&self, ai: usize) -> zip::ZipArchive<SharedFile> {
        self.open[ai].clone()
    }

    /// The lowercased paths a read finds: every pak entry, then the loose
    /// files a read takes.
    fn keys(&self) -> impl Iterator<Item = &String> {
        self.index.keys().chain(self.loose.keys())
    }

    /// Lowercased entry paths ending in `suffix`, e.g. ".shader", loose
    /// files included.
    pub fn names_with_suffix(&self, suffix: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .keys()
            .filter(|k| k.ends_with(suffix))
            .cloned()
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Lowercased entry paths starting with `prefix`, e.g. "xanim/",
    /// overlaid and loose ones included.
    pub fn list_prefix(&self, prefix: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .keys()
            .chain(self.overlay.keys())
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// `FS_GetFileList(dir, "")` (coduo-vehicles.md 10.1): the names directly under `dir/`, pak by
    /// pak from the highest, a directory's loose files after its paks, each once. A CoD1 pak's are
    /// lower case, as `FS_LoadZipFile` stores them (cod11-items.md 15.1).
    pub fn list_dir_in_search_order(&self, dir: &str) -> Vec<String> {
        self.list_dir_for(dir, "")
    }

    /// [`Self::list_dir_in_search_order`] for a list of `ext` files, whose
    /// extension decides whether a pure path lists the directories.
    fn list_dir_for(&self, dir: &str, ext: &str) -> Vec<String> {
        let prefix = format!("{}/", dir.to_lowercase());
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut add = |name: &str| {
            if !name.is_empty() && !name.contains('/') && seen.insert(name.to_lowercase()) {
                out.push(name.to_string());
            }
        };
        let lists = self.loose.lists(ext);
        // The directories not listed yet are `0..next_dir`.
        let mut next_dir = self.dirs.len();
        let mut loose_above = |d: usize, add: &mut dyn FnMut(&str)| {
            while next_dir > d {
                next_dir -= 1;
                if lists {
                    for name in self.loose.in_dir(next_dir, &prefix) {
                        add(name);
                    }
                }
            }
        };
        for ai in (0..self.paks.len()).rev() {
            // Each directory's files come after its paks, before the next
            // directory's; the localized paks come after them all.
            loose_above(self.pak_dir[ai].map_or(0, |d| d + 1), &mut add);
            let zip = &self.open[ai];
            for name in zip.file_names_raw().map(entry_name) {
                if let Some(rest) = name
                    .get(..prefix.len())
                    .filter(|p| p.eq_ignore_ascii_case(&prefix))
                    .map(|_| &name[prefix.len()..])
                {
                    match self.game.uses_iwds() {
                        true => add(rest),
                        false => add(&rest.to_ascii_lowercase()),
                    }
                }
            }
        }
        loose_above(0, &mut add);
        out
    }

    /// `FS_GetFileList(dir, ext)` (CoDMP.exe 0x42b2a0): [`Self::list_dir_in_search_order`] keeping
    /// the names that end in `ext`, the overlay's (sorted) first. Full paths.
    pub fn file_list(&self, dir: &str, ext: &str) -> Vec<String> {
        let dir = dir.trim_end_matches('/');
        let prefix = format!("{}/", dir.to_lowercase());
        let ends = |name: &str| {
            name.len() >= ext.len()
                && name.is_char_boundary(name.len() - ext.len())
                && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
        };
        let mut overlaid: Vec<&String> = self
            .overlay
            .keys()
            .filter(|k| k.strip_prefix(&prefix).is_some_and(|r| !r.contains('/')))
            .collect();
        overlaid.sort();
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let names = overlaid
            .into_iter()
            .map(|k| k[prefix.len()..].to_string())
            .chain(self.list_dir_for(dir, ext));
        for name in names {
            if ends(&name) && seen.insert(name.to_lowercase()) {
                out.push(format!("{dir}/{name}"));
            }
        }
        out
    }

    /// A map file's extension: `.bsp`, or `.d3dbsp` beside iwds.
    fn map_ext(&self) -> &'static str {
        match self.game.uses_iwds() {
            false => ".bsp",
            true => ".d3dbsp",
        }
    }

    pub fn find_maps(&self) -> Vec<String> {
        let ext = self.map_ext();
        let mut maps: Vec<String> = self
            .keys()
            .filter(|k| k.ends_with(ext))
            .filter(|k| {
                let dir = &k[..k.rfind('/').unwrap_or(0)];
                dir == "maps" || dir == "maps/mp"
            })
            .map(|k| k[k.rfind('/').unwrap() + 1..k.len() - ext.len()].to_string())
            .collect();
        maps.sort();
        maps.dedup();
        maps
    }

    /// The multiplayer map `name`, else the single-player one: the game
    /// runs `maps/mp/`, and the viewer and the tools open either.
    pub fn resolve_map(&self, name: &str) -> Option<String> {
        self.resolve_mp_map(name)
            .or_else(|| self.resolve_map_in("maps", name))
    }

    /// The map `name` in `maps/mp/`, the one directory a server's `map`
    /// command and map vote look in (`SV_Map_f`, `trap_MapExists`).
    pub fn resolve_mp_map(&self, name: &str) -> Option<String> {
        self.resolve_map_in("maps/mp", name)
    }

    fn resolve_map_in(&self, dir: &str, name: &str) -> Option<String> {
        let path = format!("{dir}/{}{}", name.to_lowercase(), self.map_ext());
        match self.hit(&path)? {
            Hit::Pak(ai, entry) if self.index.contains_key(&path) => {
                self.open[ai].file_names_raw().nth(entry).map(entry_name)
            }
            Hit::Pak(..) => None,
            Hit::Loose(_) => Some(path),
        }
    }

    /// [`Self::entry_checksum`] of the map [`Self::resolve_map`] finds.
    pub fn map_checksum(&self, name: &str) -> Option<u64> {
        self.entry_checksum(&self.resolve_map(name)?)
    }
}

impl Pk3Fs {
    /// A CoD2 dedicated server's xmodel surface loader (cod2_lnxded 0x80c7436) reads nothing, so
    /// the meshes vcod loads leave their iwds out of `sv_referencedIwds` (cod2-protocol.md 11.3).
    pub fn set_surfs_unflagged(&self, on: bool) {
        self.surfs_unflagged.store(on, Ordering::Relaxed);
    }

    fn flags(&self, key: &str) -> bool {
        flags_reference(key)
            && !(key.starts_with("xmodelsurfs/") && self.surfs_unflagged.load(Ordering::Relaxed))
    }
}

/// [`Pk3Fs::trusted`].
pub struct Trusted<'a> {
    fs: &'a Pk3Fs,
    cache: crate::asset_source::AssetCache,
}

impl crate::asset_source::AssetSource for Trusted<'_> {
    fn game(&self) -> crate::game::Game {
        self.fs.game
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        (self.fs).read_flagging(path, entry_limit(path), true, Pk3Fs::trusted_hit)
    }

    fn exists(&self, path: &str) -> bool {
        let key = path_key(path);
        self.fs.overlay.contains_key(&key) || self.fs.trusted_hit(&key).is_some()
    }

    fn list(&self, dir: &str, ext: &str) -> Vec<String> {
        let mut names = crate::asset_source::AssetSource::list(self.fs, dir, ext);
        names.retain(|n| self.exists(n));
        names
    }

    fn cache(&self) -> &crate::asset_source::AssetCache {
        &self.cache
    }
}

/// Whether a read of `path` marks its pak referenced: `FS_FOpenFileRead`
/// (CoDMP.exe 0x429e3e) skips these types and anything under `levelshots`.
fn flags_reference(path: &str) -> bool {
    const SKIP: [&str; 7] = [
        ".shader", ".txt", ".cfg", ".config", ".bot", ".arena", ".menu",
    ];
    !SKIP.iter().any(|e| path.ends_with(e)) && !path.contains("levelshots")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::make_pk3;

    /// An install and a mod copied with other cases: found, searched, and a
    /// download for the server's spelling lands in the folder that is there.
    #[test]
    fn folders_in_another_case_are_found() {
        use crate::game_dir::{check_install, mod_folder, resolve_ci, spelled};
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        for (dir, file) in [("Main", "PAK0.PK3"), ("MyMod", "z.pk3")] {
            std::fs::create_dir(root.join(dir)).unwrap();
            make_pk3(&root.join(dir), file, &[("a.cfg", dir)]);
        }
        check_install(root, crate::game::Game::Cod1, "main", "x").unwrap();
        let base = spelled(root, "main");
        assert_eq!(base, "Main");
        assert_eq!(mod_folder(&root.into(), "mymod").unwrap(), "MyMod");
        let game = resolve_ci(root, Path::new("mymod"));
        let fs = Pk3Fs::open_search(&root.join(&base), Some(&game), None, false).unwrap();
        let names: Vec<_> = fs.paks().map(|p| p.qualified_name()).collect();
        assert_eq!(names, ["MyMod/z", "main/PAK0"]);
        // a base beside `main/`, as `uo/` is
        assert_eq!(base_dirs(&game), [root.join("Main"), root.join("MyMod")]);
        let rel = crate::net::download::safe_rel_path("mymod/new", &["Main", "mymod"]).unwrap();
        assert_eq!(resolve_ci(root, &rel), root.join("MyMod/new.pk3"));
        let rel = crate::net::download::safe_rel_path("main/new", &["Main"]).unwrap();
        assert_eq!(root.join(rel), root.join("Main/new.pk3"));
    }

    /// Out of file handles ends the open with what to do; a broken pak is
    /// only left out.
    #[test]
    fn a_pak_that_no_file_handle_is_left_for_ends_the_open() {
        let code = if cfg!(windows) { 4 } else { 24 };
        let path = Path::new("main/pak3.pk3");
        let full = std::io::Error::from_raw_os_error(code).into();
        let e = readable::<()>(Err(full), path, ArchiveKind::Pk3).unwrap_err();
        let e = e.to_string();
        assert!(e.contains("pak3.pk3") && e.contains("open files"), "{e}");
        let broken = std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into();
        let left_out = readable::<()>(Err(broken), path, ArchiveKind::Pk3).unwrap();
        assert!(left_out.is_none());
    }

    #[test]
    fn a_nested_mods_paks_carry_the_whole_folder() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = ["g/main", "g/mods/T", "other/mods/x"].map(|d| dir.path().join(d));
        for d in &dirs {
            std::fs::create_dir_all(d).unwrap();
            make_pk3(d, "z_t.iwd", &[("a.gsc", "")]);
        }
        let dirs = dirs.clone().map(|d| GameDir::beside(&dirs[0], d));
        let names: Vec<String> = search_archives(&dirs, ArchiveKind::Iwd)
            .iter()
            .map(PakInfo::qualified_name)
            .collect();
        assert_eq!(names, ["x/z_t", "mods/T/z_t", "main/z_t"]);
    }

    /// CoD4 1.7's `exec` off the disk (cod4-handshake.md 14.1).
    #[test]
    fn read_search_takes_each_dirs_iwds_then_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home/main");
        let base = dir.path().join("base/main");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&base).unwrap();
        make_pk3(
            &home,
            "zz_vtest.iwd",
            &[("vt_both.cfg", "iwd"), ("VT_IWD.cfg", "iwd")],
        );
        std::fs::write(home.join("vt_both.cfg"), "loose").unwrap();
        std::fs::write(home.join("vt_loose.cfg"), "loose").unwrap();
        make_pk3(
            &base,
            "iw_00.iwd",
            &[("vt_loose.cfg", "base"), ("b.cfg", "base iwd")],
        );
        make_pk3(
            &base,
            "localized_english_iw00.iwd",
            &[("b.cfg", "en"), ("c.cfg", "en")],
        );
        std::fs::write(base.join("c.cfg"), "base loose").unwrap();
        let dirs = [home, base];
        let read = |p: &str| {
            read_search(&dirs, ArchiveKind::Iwd, p).map(|b| String::from_utf8(b).unwrap())
        };
        assert_eq!(read("vt_both.cfg").as_deref(), Some("iwd"));
        assert_eq!(read("vt_iwd.cfg").as_deref(), Some("iwd"));
        assert_eq!(read("vt_loose.cfg").as_deref(), Some("loose"));
        assert_eq!(read("b.cfg").as_deref(), Some("base iwd"));
        assert_eq!(read("c.cfg").as_deref(), Some("base loose"));
        assert_eq!(read("nothere.cfg"), None);
        // `main/` gives only its configs and `ban.txt`; a mod's anything.
        let game = dir.path().join("home/mods/m");
        std::fs::create_dir_all(&game).unwrap();
        for d in [&dirs[0], &game] {
            std::fs::write(d.join("x.txt"), "loose").unwrap();
            std::fs::write(d.join("ban.txt"), "loose").unwrap();
        }
        assert_eq!(read("x.txt"), None);
        assert_eq!(read("ban.txt").as_deref(), Some("loose"));
        let dirs = [game, dirs[0].clone()];
        assert!(read_search(&dirs, ArchiveKind::Iwd, "x.txt").is_some());
    }

    #[test]
    fn read_search_reads_no_loose_file_outside_its_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home/main");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(dir.path().join("secret.cfg"), "outside").unwrap();
        std::fs::write(home.join("ok.cfg"), "inside").unwrap();
        let dirs = [home];
        let read = |p: &str| read_search(&dirs, ArchiveKind::Iwd, p);
        assert_eq!(read("ok.cfg").as_deref(), Some(&b"inside"[..]));
        assert_eq!(read("../../secret.cfg"), None);
        let abs = dir.path().join("secret.cfg");
        assert_eq!(read(&abs.to_string_lossy()), None);
    }

    /// The stream is bounded, not the declared size.
    #[test]
    fn read_search_drops_a_member_past_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("main");
        std::fs::create_dir_all(&home).unwrap();
        make_pk3(&home, "a.iwd", &[("big.cfg", "12345"), ("ok.cfg", "1234")]);
        let dirs = [home];
        let read = |p: &str| read_search_limited(&dirs, ArchiveKind::Iwd, p, 4);
        assert_eq!(read("ok.cfg").as_deref(), Some(&b"1234"[..]));
        assert_eq!(read("big.cfg"), None);
    }

    #[test]
    fn iwd_search_order() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        let game = dir.path().join("mod");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        make_pk3(&main, "iw_00.iwd", &[("a.txt", "00"), ("b.txt", "00")]);
        make_pk3(&main, "iw_15.iwd", &[("a.txt", "15")]);
        make_pk3(&main, "IW_06.IWD", &[("a.txt", "06"), ("e.txt", "06")]);
        make_pk3(
            &main,
            "localized_english_iw00.iwd",
            &[("b.txt", "en"), ("c.txt", "en")],
        );
        make_pk3(&main, "localized_french_iw00.iwd", &[("c.txt", "fr")]);
        make_pk3(&main, "pak0.pk3", &[("d.txt", "pk3")]);
        make_pk3(&game, "z.iwd", &[("e.txt", "mod")]);
        let fs = Pk3Fs::open_iwd(&main, Some(&game)).unwrap();
        let read = |p: &str| fs.read(p).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(read("a.txt").as_deref(), Some("15"));
        // localized iwds sit under every plain one
        assert_eq!(read("b.txt").as_deref(), Some("00"));
        // an English one sorts first, so any other language overrides it
        assert_eq!(read("c.txt").as_deref(), Some("fr"));
        assert_eq!(read("d.txt"), None);
        assert_eq!(read("e.txt").as_deref(), Some("mod"));
        let names: Vec<&str> = fs.paks().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "z",
                "iw_15",
                "IW_06",
                "iw_00",
                "localized_french_iw00",
                "localized_english_iw00"
            ]
        );
    }

    #[test]
    fn the_stock_iwd_search_leaves_a_map_pack_off() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        make_pk3(&main, "iw_00.iwd", &[("maps/mp/gametypes/dm.gsc", "stock")]);
        make_pk3(&main, "localized_english_iw11.iwd", &[("l.txt", "en")]);
        make_pk3(
            &main,
            "mp_pack.iwd",
            &[("maps/mp/gametypes/dm.gsc", "pack")],
        );
        make_pk3(&main, "~~~.iwd", &[("maps/mp/toujane_fx.gsc", "pack")]);
        let read = |fs: &Pk3Fs, p: &str| fs.read(p).map(|b| String::from_utf8(b).unwrap());
        let all = Pk3Fs::open_iwd(&main, None).unwrap();
        assert_eq!(
            read(&all, "maps/mp/gametypes/dm.gsc").as_deref(),
            Some("pack")
        );
        let stock = Pk3Fs::open_iwd_stock(&main).unwrap();
        assert_eq!(
            read(&stock, "maps/mp/gametypes/dm.gsc").as_deref(),
            Some("stock")
        );
        assert_eq!(read(&stock, "maps/mp/toujane_fx.gsc"), None);
        let names: Vec<&str> = stock.paks().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["iw_00", "localized_english_iw11"]);
        assert!(is_stock_iwd("MAIN\\IW_24"));
        assert!(!is_stock_iwd("main/iw_25"));
        assert!(!is_stock_iwd("mod/iw_00"));
    }

    #[test]
    fn iwd_maps_are_d3dbsp() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(
            dir.path(),
            "iw_04.iwd",
            &[
                ("maps/mp/mp_toujane.d3dbsp", "data"),
                ("maps/mp/old.bsp", "x"),
            ],
        );
        let fs = Pk3Fs::open_iwd(dir.path(), None).unwrap();
        assert_eq!(fs.find_maps(), ["mp_toujane"]);
        assert_eq!(
            fs.resolve_map("MP_Toujane").as_deref(),
            Some("maps/mp/mp_toujane.d3dbsp")
        );
        assert_eq!(fs.resolve_map("old"), None);
    }

    #[test]
    fn a_latin1_or_utf8_entry_name_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let entries = [("maps/mp/mp_tQr.bsp", "latin1"), ("m\u{f6}.txt", "utf8")];
        make_pk3(dir.path(), "pak0.pk3", &entries);
        let pak = dir.path().join("pak0.pk3");
        let mut zip = std::fs::read(&pak).unwrap();
        for i in 0..zip.len() - 3 {
            if zip[i..].starts_with(b"tQr") {
                zip[i + 1] = 0xfc;
            }
        }
        std::fs::write(&pak, zip).unwrap();
        let name = "maps/mp/mp_t\u{fc}r.bsp";
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert_eq!(fs.read(name).as_deref(), Some(&b"latin1"[..]));
        assert_eq!(fs.read("m\u{f6}.txt").as_deref(), Some(&b"utf8"[..]));
        assert_eq!(fs.resolve_map("mp_t\u{fc}r").as_deref(), Some(name));
        assert_eq!(fs.file_list("maps/mp", ".bsp"), [name]);
        assert!(fs.entry_checksum(name).is_some());
        let dirs = [dir.path().to_path_buf()];
        assert!(read_search(&dirs, ArchiveKind::Pk3, name).is_some());
    }

    #[test]
    fn a_file_list_runs_in_search_order() {
        let dir = tempfile::tempdir().unwrap();
        let gt = |f: &str| format!("maps/mp/gametypes/{f}");
        let (sd, dm, tdm, bel) = (gt("sd.gsc"), gt("dm.gsc"), gt("tdm.GSC"), gt("bel.gsc"));
        let (txt, sub) = (gt("dm.txt"), gt("x/ctf.gsc"));
        make_pk3(dir.path(), "pak5.pk3", &[(&sd, ""), (&dm, ""), (&txt, "")]);
        make_pk3(
            dir.path(),
            "zzz_mod.pk3",
            &[
                (&tdm, ""),
                (&sub, ""),
                ("maps/MP/gametypes/SD.gsc", ""),
                (&bel, ""),
            ],
        );
        let fs = Pk3Fs::open(dir.path()).unwrap();
        let got = fs.file_list("maps/mp/gametypes", ".gsc");
        let want = ["tdm.gsc", "sd.gsc", "bel.gsc", "dm.gsc"].map(gt);
        assert_eq!(got, want);
    }

    /// UO's impact table names its explodes with backslashes.
    #[test]
    fn a_backslash_reads_as_a_slash() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(
            dir.path(),
            "pakuo00.pk3",
            &[("fx/weapon/explosions/tank_dirt.efx", "data")],
        );
        let fs = Pk3Fs::open(dir.path()).unwrap();
        let path = r"fx\weapon\explosions\tank_dirt.efx";
        assert_eq!(fs.read(path).unwrap(), b"data");
        assert!(fs.contains(path));
        assert_eq!(
            fs.read("/fx/weapon/explosions/tank_dirt.efx").unwrap(),
            b"data"
        );
    }

    /// A UO `cp` opens with the paks of UO's own client modules
    /// (coduo-diff.md 23), which sit beside 1.5's in a UO install.
    #[test]
    fn the_cp_opens_with_the_protocols_client_module_paks() {
        use crate::net::protocol::{PROTOCOL_V6, PROTOCOL_V22};
        let root = tempfile::tempdir().unwrap();
        let [main, uo] = ["main", "uo"].map(|d| root.path().join(d));
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&uo).unwrap();
        let dlls = [("cgame_mp_x86.dll", "c"), ("ui_mp_x86.dll", "u")];
        make_pk3(&main, "pakb.pk3", &dlls);
        let uo_dlls = [("uo_cgame_mp_x86.dll", "C"), ("uo_ui_mp_x86.dll", "U")];
        make_pk3(&uo, "pakuo07.pk3", &uo_dlls);
        let fs = Pk3Fs::open(&uo).unwrap();
        let opens = |p: &crate::net::protocol::Cod1Wire, pak: &str| {
            let sum = fs.paks().find(|i| i.name == pak).unwrap().pure_checksum(5);
            fs.pure_command(5, p.pure_dlls)
                .starts_with(&format!("cp {sum} {sum} @"))
        };
        assert!(opens(&PROTOCOL_V22, "pakuo07"));
        assert!(opens(&PROTOCOL_V6, "pakb"));
    }

    #[test]
    fn vanilla_searches_only_the_stock_paks() {
        let root = tempfile::tempdir().unwrap();
        let [main, game] = ["main", "mymod"].map(|d| root.path().join(d));
        for d in [&main, &game] {
            std::fs::create_dir_all(d).unwrap();
        }
        make_pk3(&main, "pak0.pk3", &[("a.txt", "stock"), ("b.txt", "stock")]);
        make_pk3(&main, "localized_english_pak0.pk3", &[("c.txt", "stock")]);
        make_pk3(&main, "zzz_mod.pk3", &[("a.txt", "zzz")]);
        make_pk3(&main, "mp_custom.pk3", &[("maps/mp/mp_custom.bsp", "x")]);
        // 1.5's pak9 is not 1.1's: this install's pak0 is 1.1's.
        make_pk3(&main, "pak9.pk3", &[("b.txt", "pak9")]);
        make_pk3(&game, "mod.pk3", &[("c.txt", "mod")]);

        let all = Pk3Fs::open_search(&main, Some(&game), None, false).unwrap();
        assert_eq!(all.read("a.txt").unwrap(), b"zzz");
        assert!(!all.vanilla());

        let fs = Pk3Fs::open_search(&main, Some(&game), None, true).unwrap();
        assert!(fs.vanilla());
        assert_eq!(fs.read("a.txt").unwrap(), b"stock");
        assert_eq!(fs.read("b.txt").unwrap(), b"stock");
        assert_eq!(fs.read("c.txt").unwrap(), b"stock");
        assert!(!fs.contains("maps/mp/mp_custom.bsp"));
        let names: Vec<String> = fs.paks().map(PakInfo::qualified_name).collect();
        assert_eq!(names, ["main/pak0", "main/localized_english_pak0"]);
    }

    /// 1.5's paks under it have hex numbers.
    #[test]
    fn vanilla_keeps_uos_paks_and_its_map_pack() {
        let root = tempfile::tempdir().unwrap();
        let [main, uo] = ["main", "uo"].map(|d| root.path().join(d));
        for d in [&main, &uo] {
            std::fs::create_dir_all(d).unwrap();
        }
        make_pk3(&main, "pakb.pk3", &[("a.txt", "main")]);
        make_pk3(&main, "zzz_main.pk3", &[("a.txt", "zzz")]);
        make_pk3(&uo, "pakuo00.pk3", &[("b.txt", "uo")]);
        make_pk3(&uo, "localized_english_pakuo00.pk3", &[("c.txt", "uo")]);
        make_pk3(&uo, "uomappack00.pk3", &[("d.txt", "uo")]);
        make_pk3(&uo, "nsf_mp_j5outpost.pk3", &[("d.txt", "custom")]);
        let fs = Pk3Fs::open_search(&uo, None, None, true).unwrap();
        let names: Vec<String> = fs.paks().map(PakInfo::qualified_name).collect();
        assert_eq!(
            names,
            [
                "uo/uomappack00",
                "uo/pakuo00",
                "main/pakb",
                "uo/localized_english_pakuo00"
            ]
        );
        assert_eq!(fs.read("a.txt").unwrap(), b"main");
        assert_eq!(fs.read("d.txt").unwrap(), b"uo");
    }

    #[test]
    fn a_base_other_than_main_sits_over_main() {
        let root = tempfile::tempdir().unwrap();
        let [main, uo, game] = ["main", "uo", "mymod"].map(|d| root.path().join(d));
        for d in [&main, &uo, &game] {
            std::fs::create_dir_all(d).unwrap();
        }
        make_pk3(
            &main,
            "pak0.pk3",
            &[("a.txt", "main"), ("b.txt", "main"), ("c.txt", "main")],
        );
        make_pk3(&uo, "pakuo00.pk3", &[("a.txt", "uo"), ("b.txt", "uo")]);
        make_pk3(&game, "mod.pk3", &[("a.txt", "mod")]);
        let fs = Pk3Fs::open_search(&uo, Some(&game), None, false).unwrap();
        assert_eq!(fs.read("a.txt").unwrap(), b"mod");
        assert_eq!(fs.read("b.txt").unwrap(), b"uo");
        assert_eq!(fs.read("c.txt").unwrap(), b"main");
        let names: Vec<String> = fs.paks().map(PakInfo::qualified_name).collect();
        assert_eq!(names, ["mymod/mod", "uo/pakuo00", "main/pak0"]);
    }

    #[test]
    fn a_game_dir_overrides_the_base_whatever_the_pak_names() {
        let root = tempfile::tempdir().unwrap();
        let (main, game) = (root.path().join("main"), root.path().join("mymod"));
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        make_pk3(
            &main,
            "zzz_late.pk3",
            &[("a.txt", "main"), ("b.txt", "main")],
        );
        make_pk3(&game, "aaa_early.pk3", &[("a.txt", "mod")]);
        let fs = Pk3Fs::open_search(&main, Some(&game), None, false).unwrap();
        assert_eq!(fs.read("a.txt").unwrap(), b"mod");
        assert_eq!(fs.read("b.txt").unwrap(), b"main");
        let missing = root.path().join("nothere");
        let fs = Pk3Fs::open_search(&main, Some(&missing), None, false).unwrap();
        assert_eq!(fs.read("a.txt").unwrap(), b"main");
    }

    #[test]
    fn underscore_matches_at_sign_in_entry_names() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(
            dir.path(),
            "pak0.pk3",
            &[("textures/x/snow@1024fill.dds", "tex")],
        );
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert_eq!(fs.read("textures/x/snow_1024fill.dds").unwrap(), b"tex");
        assert_eq!(fs.read("textures/x/snow@1024fill.dds").unwrap(), b"tex");
        assert!(fs.contains("textures/x/SNOW@1024fill.dds"));
        assert!(fs.contains("textures/x/snow_1024fill.dds"));
        assert!(!fs.contains("textures/x/missing.dds"));
    }

    #[test]
    fn exact_entry_beats_alias() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(
            dir.path(),
            "pak0.pk3",
            &[("a/b@c.txt", "aliased"), ("a/b_c.txt", "exact")],
        );
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert_eq!(fs.read("a/b_c.txt").unwrap(), b"exact");
    }

    #[test]
    fn finds_and_resolves_maps() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(
            dir.path(),
            "pak0.pk3",
            &[
                ("maps/MP/mp_test.bsp", "x"),
                ("maps/training.bsp", "x"),
                ("maps/ship.bsp", "x"),
                ("maps/MP/ship.bsp", "x"),
                ("maps/MP/readme.txt", "x"),
            ],
        );
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert_eq!(fs.find_maps(), ["mp_test", "ship", "training"]);
        assert_eq!(fs.resolve_map("ship").unwrap(), "maps/MP/ship.bsp");
        assert_eq!(fs.resolve_mp_map("Ship").unwrap(), "maps/MP/ship.bsp");
        assert_eq!(fs.resolve_mp_map("training"), None);
        assert_eq!(fs.resolve_map("MP_TEST").unwrap(), "maps/MP/mp_test.bsp");
        assert_eq!(fs.resolve_map("training").unwrap(), "maps/training.bsp");
        assert!(fs.resolve_map("nope").is_none());
    }

    /// Overwrites the uncompressed-size field of the single central
    /// directory entry so `size()` lies about the payload.
    fn patch_central_size(path: &std::path::Path, size: u32) {
        let mut d = std::fs::read(path).unwrap();
        let cd = d
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("central directory");
        d[cd + 24..cd + 28].copy_from_slice(&size.to_le_bytes());
        std::fs::write(path, d).unwrap();
    }

    #[test]
    fn read_refuses_entries_over_the_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let body = "x".repeat(100);
        make_pk3(dir.path(), "pak0.pk3", &[("big.txt", &body)]);
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert_eq!(fs.read_limited("big.txt", 100).unwrap().len(), 100);
        // declared size beyond the limit: refused before allocating
        assert!(fs.read_limited("big.txt", 99).is_none());
        assert!(fs.read("big.txt").is_some());
        let body = vec![b' '; (8 << 20) + 1];
        let names = ["a.menu", "a", "A.CSV", "a.wav"];
        make_pk3(dir.path(), "pak1.pk3", &names.map(|n| (n, &body)));
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert_eq!(
            names.map(|n| fs.read(n).is_some()),
            [false, false, true, true]
        );
        assert!(entry_limit("Weapons/mp/a") < entry_limit("x/weapons/mp/a"));
    }

    #[test]
    fn huge_declared_size_does_not_preallocate() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(dir.path(), "pak0.pk3", &[("lie.txt", "tiny")]);
        patch_central_size(&dir.path().join("pak0.pk3"), u32::MAX - 1);
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert!(fs.read("lie.txt").is_none());
    }

    #[test]
    fn read_refuses_a_stream_longer_than_its_declared_size() {
        let dir = tempfile::tempdir().unwrap();
        let body = "x".repeat(100);
        make_pk3(dir.path(), "pak0.pk3", &[("lie.txt", &body)]);
        // central directory claims 10 bytes; the stream holds 100
        patch_central_size(&dir.path().join("pak0.pk3"), 10);
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert!(fs.read_limited("lie.txt", 50).is_none());
        // zip stops the stream one byte past the declared size, whatever our limit
        assert!(fs.read_limited("lie.txt", 100).is_none());
    }

    #[test]
    fn corrupt_archive_is_skipped_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(dir.path(), "pak0.pk3", &[("a.txt", "ok")]);
        std::fs::write(dir.path().join("pak1.pk3"), b"not a zip at all").unwrap();
        make_pk3(dir.path(), "pak2.pk3", &[("b.txt", "also ok")]);
        let fs = Pk3Fs::open(dir.path()).unwrap();
        assert_eq!(fs.read("a.txt").unwrap(), b"ok");
        assert_eq!(fs.read("b.txt").unwrap(), b"also ok");
        assert_eq!(
            fs.source_archive("b.txt").unwrap(),
            dir.path().join("pak2.pk3")
        );
    }

    #[test]
    fn only_corrupt_archives_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pak0.pk3"), b"garbage").unwrap();
        assert!(Pk3Fs::open(dir.path()).is_err());
        assert!(Pk3Fs::open(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn search_order_is_retails() {
        let root = tempfile::tempdir().unwrap();
        let (main, game) = (root.path().join("main"), root.path().join("mymod"));
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        for f in [
            "pak0.pk3",
            "pak6.pk3",
            "bonneville.pk3",
            "mp_x.pk3",
            "localized_english_pak0.pk3",
            "localized_english_pak1.pk3",
        ] {
            make_pk3(&main, f, &[("a.txt", f)]);
        }
        for f in [
            "___CoDaM__CoD1.1__.pk3",
            "___CoDaM_HamGoodies__CoD1.1__.pk3",
            "___CoDaM_PowerServer__.pk3",
            "zza.pk3",
            "a_c.pk3",
            "aB.pk3",
            "localized_french_c.pk3",
            "localized_english_mod.pk3",
        ] {
            make_pk3(&game, f, &[("a.txt", f)]);
        }
        let names: Vec<String> = search_paks(&Home::from(root.path()).search(
            crate::game::Game::Cod1,
            "main",
            Some("mymod"),
        ))
        .iter()
        .map(PakInfo::qualified_name)
        .collect();
        // `sv_referencedPakNames` of 1.1d, 1.5b and UO, `_` between the capitals and `~`. A server
        // mounts no French pak; the client's order for one is the compare's.
        assert_eq!(
            names,
            [
                "mymod/___CoDaM__CoD1.1__",
                "mymod/___CoDaM_PowerServer__",
                "mymod/___CoDaM_HamGoodies__CoD1.1__",
                "mymod/zza",
                "mymod/a_c",
                "mymod/aB",
                "main/pak6",
                "main/pak0",
                "main/mp_x",
                "main/bonneville",
                "mymod/localized_french_c",
                "mymod/localized_english_mod",
                "main/localized_english_pak1",
                "main/localized_english_pak0",
            ]
        );
        let fs = Pk3Fs::open_search(&main, Some(&game), None, false).unwrap();
        assert_eq!(fs.read("a.txt").unwrap(), b"___CoDaM__CoD1.1__.pk3");
        let fs = Pk3Fs::open(&main).unwrap();
        assert_eq!(fs.read("a.txt").unwrap(), b"pak6.pk3");
    }

    /// A pure server's list of one pak.
    fn pure(sum: i32) -> ServerPaks {
        ServerPaks::of(&format!("\\sv_paks\\{sum}"), crate::game::Game::Cod1)
    }

    #[test]
    fn a_pure_list_hides_other_paks_but_not_localized_ones() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(dir.path(), "pak0.pk3", &[("a.txt", "pak0")]);
        make_pk3(dir.path(), "zzz.pk3", &[("a.txt", "zzz")]);
        make_pk3(dir.path(), "localized_x.pk3", &[("b.txt", "loc")]);
        let paks = search_paks(&[GameDir::beside(dir.path(), dir.path().into())]);
        let pak0 = paks.iter().find(|p| p.name == "pak0").unwrap().checksum;
        let fs = Pk3Fs::open_search(dir.path(), None, Some(&pure(pak0)), false).unwrap();
        assert_eq!(fs.read("a.txt").unwrap(), b"pak0");
        assert_eq!(fs.read("b.txt").unwrap(), b"loc");
    }

    /// UO's loose `ui/options_sound.menu` replaces `localized_english_pakuo00`'s.
    #[test]
    fn a_loose_file_sits_under_its_dirs_paks_and_over_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let (main, uo) = (dir.path().join("main"), dir.path().join("uo"));
        for (d, f) in [
            (&main, "a.txt"),
            (&main, "b.txt"),
            (&uo, "c.txt"),
            (&uo, "ui/x.menu"),
        ] {
            let path = d.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                path,
                format!("loose {}", d.file_name().unwrap().to_string_lossy()),
            )
            .unwrap();
        }
        make_pk3(&main, "pak0.pk3", &[("a.txt", "pak0"), ("b.txt", "pak0")]);
        make_pk3(
            &uo,
            "pakuo00.pk3",
            &[("c.txt", "pakuo00"), ("D.txt", "pakuo00")],
        );
        make_pk3(
            &uo,
            "localized_english_pakuo00.pk3",
            &[("ui/X.menu", "loc")],
        );
        let fs = Pk3Fs::open(&uo).unwrap();
        let read = |p: &str| fs.read(p).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(read("a.txt").as_deref(), Some("pak0"));
        assert_eq!(read("c.txt").as_deref(), Some("pakuo00"));
        assert_eq!(read("UI/x.MENU").as_deref(), Some("loose uo"));
        assert!(fs.source_archive("ui/x.menu").is_none());
        assert!(fs.contains("ui/x.menu"));
        assert_eq!(fs.list_prefix("ui/"), ["ui/x.menu"]);
        // A pak beside it, not the file, is the one a read references.
        assert!(fs.read("ui/x.menu").is_some() && fs.referenced_paks().is_empty());
        std::fs::write(uo.join("a.txt"), "loose uo").unwrap();
        let fs = Pk3Fs::open(&uo).unwrap();
        assert_eq!(fs.read("a.txt").unwrap(), b"loose uo");
        assert_eq!(fs.read("b.txt").unwrap(), b"pak0");
    }

    /// 1.1's suffixes, 1.5's and UO's extensions; no directory is listed but for saved games.
    #[test]
    fn a_pure_path_reads_only_its_games_loose_types() {
        for (pak, version) in [("pak0.pk3", "1.1"), ("uo/pakuo00.pk3", "uo")] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(pak);
            let base = path.parent().unwrap();
            std::fs::create_dir_all(base).unwrap();
            make_pk3(
                base,
                &path.file_name().unwrap().to_string_lossy(),
                &[("p.txt", "")],
            );
            for f in [
                "a.cfg",
                "b.gsc",
                "save/c.svg",
                "d.dat",
                "e.game",
                "ui/f.menu",
            ] {
                let path = base.join(f);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, f).unwrap();
            }
            let all = Pk3Fs::open(base).unwrap();
            let sum = all.paks().next().unwrap().checksum;
            let fs = Pk3Fs::open_search(base, None, Some(&pure(sum)), false).unwrap();
            let read: Vec<&str> = [
                "a.cfg",
                "b.gsc",
                "save/c.svg",
                "d.dat",
                "e.game",
                "ui/f.menu",
            ]
            .into_iter()
            .filter(|f| fs.read(f).is_some())
            .collect();
            let want: &[&str] = match version {
                "1.1" => &["a.cfg", "save/c.svg", "d.dat", "e.game", "ui/f.menu"],
                _ => &["a.cfg", "d.dat", "ui/f.menu"],
            };
            assert_eq!(read, want, "{version}");
            assert!(all.read("b.gsc").is_some(), "{version}");
            assert!(fs.file_list("ui", ".menu").is_empty(), "{version}");
            assert_eq!(fs.file_list("save", "svg"), ["save/c.svg"], "{version}");
            assert_eq!(all.file_list("ui", ".menu"), ["ui/f.menu"], "{version}");
        }
    }

    /// 1.1 clears it at a restart, 1.5 and UO at a new pure list; a 1.1 pure path still sets it off
    /// a saved game.
    #[test]
    fn a_loose_read_off_the_list_fakes_the_checksum_until_its_clear() {
        for (pak, version) in [("pak0.pk3", "1.1"), ("uo/pakuo00.pk3", "uo")] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(pak);
            let base = path.parent().unwrap();
            std::fs::create_dir_all(base.join("save")).unwrap();
            make_pk3(
                base,
                &path.file_name().unwrap().to_string_lossy(),
                &[("p.txt", "")],
            );
            for f in ["a.cfg", "b.tga", "save/c.svg"] {
                std::fs::write(base.join(f), f).unwrap();
            }
            let fs = Pk3Fs::open(base).unwrap();
            fs.read("a.cfg").unwrap();
            assert_eq!(fs.fake_checksum(), 0, "{version}");
            assert!(fs.pure_command(9, ["x", "y"]).starts_with("cp @ "));
            fs.read("b.tga").unwrap();
            let fake = fs.fake_checksum();
            assert!((1..=0x8000).contains(&fake), "{version}: {fake}");
            assert_eq!(
                fs.pure_command(9, ["x", "y"]),
                format!("cp {fake} {fake} @ {fake} 9 "),
                "{version}"
            );
            let sum = fs.paks().next().unwrap().checksum;
            let pure = Pk3Fs::open_search(base, None, Some(&pure(sum)), false).unwrap();
            pure.keep_fake_checksum(&fs);
            assert_eq!(pure.fake_checksum(), fake, "{version}");
            let cod11 = version == "1.1";
            match cod11 {
                true => pure.pure_list_fake_checksum(),
                false => pure.restart_fake_checksum(),
            }
            assert_eq!(pure.fake_checksum(), fake, "{version}");
            match cod11 {
                true => pure.restart_fake_checksum(),
                false => pure.pure_list_fake_checksum(),
            }
            assert_eq!(pure.fake_checksum(), 0, "{version}");
            let svg = pure.read("save/c.svg").is_some();
            assert_eq!(svg, cod11);
            assert_eq!(pure.fake_checksum() != 0, svg, "{version}");
        }
    }

    #[test]
    fn the_stock_trees_read_no_loose_file() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main");
        std::fs::create_dir_all(&main).unwrap();
        make_pk3(&main, "pak0.pk3", &[("a.txt", "")]);
        make_pk3(&main, "iw_00.iwd", &[("a.txt", "")]);
        std::fs::write(main.join("b.cfg"), "").unwrap();
        assert!(Pk3Fs::open(&main).unwrap().contains("b.cfg"));
        assert!(
            !Pk3Fs::open_search(&main, None, None, true)
                .unwrap()
                .contains("b.cfg")
        );
        assert!(Pk3Fs::open_iwd(&main, None).unwrap().contains("b.cfg"));
        assert!(!Pk3Fs::open_iwd_stock(&main).unwrap().contains("b.cfg"));
    }

    /// Loose files are sorted case-blind.
    #[test]
    fn a_file_list_takes_each_dirs_loose_files_after_its_paks() {
        let dir = tempfile::tempdir().unwrap();
        let (main, game) = (dir.path().join("main"), dir.path().join("mod"));
        let gt = "maps/mp/gametypes";
        for (d, f) in [
            (&main, "m2.gsc"),
            (&main, "M1.gsc"),
            (&game, "g.gsc"),
            (&main, "x/s.gsc"),
        ] {
            let path = d.join(gt).join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        make_pk3(&main, "pak5.pk3", &[(&format!("{gt}/dm.gsc"), "")]);
        make_pk3(&main, "localized_x.pk3", &[(&format!("{gt}/loc.gsc"), "")]);
        make_pk3(&game, "z.pk3", &[(&format!("{gt}/zm.gsc"), "")]);
        let fs = Pk3Fs::open_search(&main, Some(&game), None, false).unwrap();
        let want = ["zm.gsc", "g.gsc", "dm.gsc", "M1.gsc", "m2.gsc", "loc.gsc"]
            .map(|f| format!("{gt}/{f}"));
        assert_eq!(fs.file_list(gt, ".gsc"), want);
    }

    /// CoD4 1.7 reads only `ban.txt` and `.cfg` loose out of `main/`, on
    /// any path, and anything out of a mod's directory.
    #[test]
    fn cod4s_main_reads_only_its_configs_loose() {
        let dir = tempfile::tempdir().unwrap();
        let (main, m) = (dir.path().join("main"), dir.path().join("mods/m"));
        std::fs::create_dir_all(dir.path().join("zone")).unwrap();
        for d in [&main, &m] {
            std::fs::create_dir_all(d.join("images")).unwrap();
            make_pk3(d, "iw_00.iwd", &[("a.txt", "")]);
        }
        for f in ["x.cfg", "ban.txt", "images/main.iwi"] {
            std::fs::write(main.join(f), "").unwrap();
        }
        std::fs::write(m.join("images/mod.iwi"), "").unwrap();
        let game = crate::game::Game::Cod4;
        let dirs = Home::from(dir.path()).search(game, "main", Some("mods/m"));
        let fs = Pk3Fs::open_dirs(game, dirs, None, false).unwrap();
        assert_eq!(fs.game(), crate::game::Game::Cod4);
        assert!(fs.contains("x.cfg") && fs.contains("ban.txt"));
        assert!(!fs.contains("images/main.iwi"));
        assert!(fs.contains("images/mod.iwi"));
    }

    /// By its pure list or by its referenced one; with no list the old name wins, as retail sorts
    /// them. A pure path reads no loose image.
    #[test]
    fn the_pak_the_server_lists_wins_over_its_older_copy() {
        use crate::game::Game;
        // Not the MD4: CoD4's lists hold the game's own sum.
        fn sum(crcs: &[u32]) -> i32 {
            crcs.iter().fold(1, |a, &c| a ^ c as i32)
        }
        for (game, ext, stock, localized) in [
            (Game::Cod1, "pk3", "pak0", "localized_english_pak0"),
            (Game::Cod2, "iwd", "iw_00", "localized_english_iw00"),
            (Game::Cod4, "iwd", "iw_00", "localized_english_iw00"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (main, m) = (dir.path().join("main"), dir.path().join("mods/x"));
            std::fs::create_dir_all(&m).unwrap();
            std::fs::create_dir_all(&main).unwrap();
            let pak = |dir: &Path, name: &str, file: &str, text: &str| {
                make_pk3(dir, &format!("{name}.{ext}"), &[(file, text)]);
                let file = std::fs::File::open(dir.join(format!("{name}.{ext}"))).unwrap();
                let crcs = crate::pak_checksum::entry_crcs(file).unwrap();
                match game {
                    Game::Cod4 => sum(&crcs),
                    _ => crate::pak_checksum::checksums_of(&crcs, 0).checksum,
                }
            };
            let first = pak(&main, stock, "b", "stock");
            pak(&main, localized, "c", "words");
            let old = pak(&m, "z_x", "a", "old");
            let new = pak(&m, "z_x.0000beef", "a", "new");
            pak(&m, "z_x.00c0ffee", "a", "older");
            pak(&m, "own", "d", "the player's");
            let copy = pak(
                &main,
                &format!("{stock}.0badf00d"),
                "b",
                "a stock pak's copy",
            );
            std::fs::write(m.join("e.iwi"), "loose").unwrap();
            let lists = |pure: &str, referenced: &str| {
                let info = match game {
                    Game::Cod1 => format!("\\sv_paks\\{pure}\\sv_referencedPaks\\{referenced}"),
                    _ => format!("\\sv_iwds\\{pure}\\sv_referencedIwds\\{referenced}"),
                };
                ServerPaks::of(&info, game)
            };
            let own = dir.path().join("own");
            std::fs::create_dir_all(own.join("mods/x")).unwrap();
            pak(&m, "z_y", "o", "the install's older one");
            let fetched = pak(&own.join("mods/x"), "z_y", "n", "the home folder's");
            let home = Home::new(dir.path(), Some(&own));
            let dirs = || home.search(game, "main", Some("mods/x"));
            let open = |lists: &ServerPaks| {
                match game {
                    Game::Cod1 | Game::Cod2 => Pk3Fs::open_dirs(game, dirs(), Some(lists), false),
                    Game::Cod4 => Pk3Fs::open_iwd_dirs_on(dirs(), lists, Some(sum)),
                }
                .unwrap()
            };
            let read = |lists: &ServerPaks| {
                let fs = open(lists);
                ["a", "b", "c", "d", "e.iwi"].map(|f| {
                    fs.read(f)
                        .map_or("".into(), |b| String::from_utf8(b).unwrap())
                })
            };
            let unpure = |a| [a, "stock", "words", "the player's", "loose"];
            let none = lists("", "");
            assert_eq!(read(&none), unpure("old"), "{game:?}: no list");
            let listed = lists("", &new.to_string());
            assert_eq!(read(&listed), unpure("new"), "{game:?}: referenced");
            let odd = lists("", &format!("x 99999999999999999999 -7 {new} {new} {copy}"));
            assert_eq!(read(&odd), unpure("new"), "{game:?}: odd entries");
            let pure = lists(&format!("{first} {new}"), &new.to_string());
            let want = ["new", "stock", "words", "", ""];
            assert_eq!(read(&pure), want, "{game:?}: pure");

            let fs = open(&lists("", &fetched.to_string()));
            assert!(
                fs.contains("n") && !fs.contains("o"),
                "{game:?}: over an install"
            );

            let fs = open(&listed);
            let level = lists("", &format!("{first} {new}"));
            assert!(fs.reads_same_under(&level), "{game:?}: another level");
            let back = lists("", &old.to_string());
            for (other, why) in [(&none, "left"), (&back, "the old file"), (&pure, "pure")] {
                assert!(!fs.reads_same_under(other), "{game:?}: {why}");
            }
        }
    }

    #[test]
    fn a_read_log_replays_the_reads_that_flagged() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(dir.path(), "pak0.pk3", &[("a.bsp", "x"), ("b.menu", "y")]);
        make_pk3(dir.path(), "pak1.pk3", &[("c.bsp", "z")]);
        make_pk3(dir.path(), "pak2.pk3", &[("d.bsp", "w")]);
        let fs = Pk3Fs::open(dir.path()).unwrap();
        let log = ReadLog::default();
        log.record(|| {
            fs.read("b.menu").unwrap();
            crate::laps::par_map(&["a.bsp", "c.bsp"], |p| fs.read(p));
        });
        fs.read("d.bsp").unwrap();
        let mut paths = log.paths();
        paths.sort();
        assert_eq!(paths, ["a.bsp", "c.bsp"]);
        let named = |fs: &Pk3Fs| {
            let mut v: Vec<String> = fs
                .referenced_paks()
                .iter()
                .map(|p| p.name.clone())
                .collect();
            v.sort();
            v
        };
        fs.clear_references();
        for p in &paths {
            fs.touch(p);
        }
        assert_eq!(named(&fs), ["pak0", "pak1"]);
    }

    #[test]
    fn reads_mark_their_pak_referenced() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(dir.path(), "pak0.pk3", &[("a.bsp", "x"), ("b.menu", "y")]);
        make_pk3(dir.path(), "pak1.pk3", &[("c.shader", "z")]);
        let fs = Pk3Fs::open(dir.path()).unwrap();
        fs.read("c.shader").unwrap();
        fs.read("b.menu").unwrap();
        assert!(
            fs.referenced_paks().is_empty(),
            "shaders and menus do not count"
        );
        fs.read("a.bsp").unwrap();
        let refs: Vec<&str> = fs
            .referenced_paks()
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(refs, ["pak0"]);
        fs.touch("c.shader");
        assert_eq!(fs.referenced_paks().len(), 1);
        assert!(
            fs.reopened().referenced_paks().is_empty(),
            "a reopened path starts unreferenced"
        );
    }

    #[test]
    fn mods_are_directories_with_paks() {
        let root = tempfile::tempdir().unwrap();
        for d in ["main", "uo", "zmod", "Amod", "Bmod", "empty", ".hidden"] {
            std::fs::create_dir_all(root.path().join(d)).unwrap();
        }
        for d in ["main", "uo", "zmod", "Amod", "Bmod", ".hidden"] {
            make_pk3(&root.path().join(d), "x.pk3", &[("a.txt", "a")]);
        }
        std::fs::write(
            root.path().join("zmod/description.txt"),
            "Zombie mod, a description longer than forty-eight bytes\n",
        )
        .unwrap();
        // 48 characters in both; the 48th byte of the UTF-8 one is half a letter.
        let accents = format!("x{}", "\u{fc}".repeat(60));
        let latin1 = crate::text::latin1_bytes(&accents);
        std::fs::write(root.path().join("Amod/description.txt"), latin1).unwrap();
        std::fs::write(root.path().join("Bmod/description.txt"), &accents).unwrap();
        let own = tempfile::tempdir().unwrap();
        std::fs::create_dir(own.path().join("uo")).unwrap();
        make_pk3(&own.path().join("uo"), "fetched.pk3", &[("a.txt", "a")]);
        let home = Home::new(root.path(), Some(own.path()));
        use crate::game::Game::{Cod1, Cod2};
        let lists_uo = || mod_list(&home, "main", Cod1).iter().any(|m| m.dir == "uo");
        assert!(lists_uo(), "a mod of that name");
        make_pk3(&root.path().join("uo"), "PakUO00.pk3", &[("a.txt", "a")]);
        assert!(!lists_uo(), "United Offensive");
        let shown = format!("x{}", "\u{fc}".repeat(47));
        let mods = mod_list(&root.path().into(), "uo", Cod1);
        assert_eq!(
            mods,
            [
                ModEntry {
                    dir: "Amod".into(),
                    description: shown.clone()
                },
                ModEntry {
                    dir: "Bmod".into(),
                    description: shown
                },
                ModEntry {
                    dir: "zmod".into(),
                    description: "Zombie mod, a description longer than forty-eigh".into(),
                },
            ]
        );
        for d in ["main", "zmod"] {
            make_pk3(&root.path().join(d), "x.iwd", &[("a.txt", "a")]);
        }
        let cod2 = || mod_list(&root.path().into(), "main", Cod2);
        assert_eq!(cod2().len(), 2, "{:?}", cod2());
        assert_eq!(cod2()[0].description, "Call of Duty 2 Multiplayer");
        std::fs::write(root.path().join("main/description.txt"), "Ours").unwrap();
        assert_eq!((&*cod2()[0].dir, &*cod2()[0].description), ("main", "Ours"));
    }
}
