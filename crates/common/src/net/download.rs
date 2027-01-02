//! pk3 downloads over the Q3/RTCW UDP download protocol (docs/protocol-1.1.md,
//! svc_download). Pak bookkeeping, the file spool every game's client writes
//! into, and CoD2's and CoD4's block step and [`queue`]; CoD1's wire handling is
//! on `NetClient`.

use anyhow::{Context, bail};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub mod queue;

use super::JoinError;
use super::codec::{MsgReader, MsgWriter};
use super::protocol::Cod1Wire;
use super::wire::Transport;
use crate::game_dir::plain_component;
use crate::pk3::sent::DownloadList;
use crate::text::{latin1, latin1_bytes};

/// Pak names from `sv_referencedPakNames`, e.g. `main/bellicourt_v1_1`.
pub fn referenced_pak_names(systeminfo: &str) -> Vec<String> {
    super::info_value_for_key(systeminfo, "sv_referencedPakNames")
        .map(|v| v.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

/// `FS_idPak` (CoDMP.exe 1.1 0x43b6b0, 1.5 0x43e310) under the protocol's
/// [`crate::net::wire::PakRules`], without case: a stock pak's name, or a `localized_*` one that
/// ends in `_` and such a name.
pub fn is_stock_pak(name: &str, t: &Transport) -> bool {
    let lower = name.to_ascii_lowercase().replace('\\', "/");
    let Some(base) = t
        .paks
        .id_pak_dirs
        .iter()
        .find_map(|d| lower.strip_prefix(d)?.strip_prefix('/'))
    else {
        return false;
    };
    if base == "mp_bin" {
        return true;
    }
    let numbered = |prefix: &&str| {
        base.strip_prefix(*prefix)
            .is_some_and(|n| t.paks.id_pak_numbers.contains(&n))
    };
    if t.paks.id_pak_prefixes.iter().any(numbered) {
        return true;
    }
    base.strip_prefix("localized_").is_some_and(|rest| {
        t.paks.id_pak_prefixes.iter().any(|prefix| {
            t.paks
                .id_pak_numbers
                .iter()
                .any(|n| rest.contains(&format!("_{prefix}{n}")))
        })
    })
}

/// What `FS_ComparePaks` passes over without asking for it: a stock pak, and
/// on 1.5 one whose name holds `_svr_` (1.5 CoDMP.exe 0x43e510, 0x43e490).
fn compare_skips(name: &str, t: &Transport) -> bool {
    is_stock_pak(name, t) || (t.paks.skips_svr_paks && name.to_ascii_lowercase().contains("_svr_"))
}

/// A name a server may give: it cannot climb out of its parent, and Windows reads it as given
/// ([`plain_component`]).
fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && plain_component(s)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

/// A server's pak name as `<dir>/<file>.pk3`. `dir` must be one of `dirs` (the client's base dir
/// and the connection's `fs_game`) and takes its spelling, so nothing lands elsewhere under the
/// install.
pub fn safe_rel_path(name: &str, dirs: &[&str]) -> Option<PathBuf> {
    let (dir, file) = name.rsplit_once('/')?;
    let ours = dirs.iter().find(|d| d.eq_ignore_ascii_case(dir))?;
    safe_name(file).then(|| PathBuf::from(ours).join(format!("{file}.pk3")))
}

/// The systeminfo's `fs_game` (docs/research/cod11-front-end.md, section 16). `None` when unset,
/// when it is `base`, or when [`mod_dir`] refuses it.
pub fn fs_game(systeminfo: &str, base: &str) -> Option<String> {
    mod_dir(super::info_value_for_key(systeminfo, "fs_game")?, base)
}

/// An `fs_game` value (`mymod`, `mods/x`) as the directory layered over `base`: `None` when empty,
/// `base` itself, or with a part that is no [`safe_name`].
pub fn mod_dir(value: &str, base: &str) -> Option<String> {
    (value.split('/').all(safe_name) && !value.eq_ignore_ascii_case(base))
        .then(|| value.to_string())
}

/// One `sv_referencedPakNames` entry with its `sv_referencedPaks` checksum
/// (`None` when the server's lists don't pair up).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferencedPak {
    pub name: String,
    pub checksum: Option<i32>,
}

/// The systeminfo's referenced paks, names paired with checksums.
pub fn referenced_paks(systeminfo: &str) -> Vec<ReferencedPak> {
    let sums = checksum_list(systeminfo, "sv_referencedPaks");
    let names = referenced_pak_names(systeminfo);
    let paired = sums.len() == names.len();
    names
        .into_iter()
        .enumerate()
        .map(|(i, name)| ReferencedPak {
            name,
            checksum: paired.then(|| sums[i]),
        })
        .collect()
}

/// A space-separated list of signed checksums (`"%i "` each).
pub fn checksum_list(systeminfo: &str, key: &str) -> Vec<i32> {
    super::info_value_for_key(systeminfo, key)
        .map(|v| {
            v.split_whitespace()
                .map(|t| t.parse::<i64>().map_or(0, |n| n as i32))
                .collect()
        })
        .unwrap_or_default()
}

/// `None` when the client has the pak, else where the download lands: `<name>.<checksum>.pk3` when
/// a file of that name has another checksum (`FS_ComparePaks`, CoDMP.exe 0x43b830). A checksum
/// counts whatever the pak's name; lists that do not pair up match by name.
fn lacking(
    pak: &ReferencedPak,
    proto: &Cod1Wire,
    dirs: &[&str],
    have: &impl Fn(i32) -> bool,
    exists: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if compare_skips(&pak.name, &proto.transport) {
        return None;
    }
    let rel = safe_rel_path(&pak.name, dirs)?;
    match pak.checksum {
        Some(c) if have(c) => None,
        Some(c) if exists(&rel) => {
            let file = pak.name.rsplit('/').next().unwrap_or(&pak.name);
            Some(rel.with_file_name(format!("{file}.{:08x}.pk3", c as u32)))
        }
        Some(_) => Some(rel),
        None => (!exists(&rel)).then_some(rel),
    }
}

/// Referenced non-stock paks the client lacks, for retail's "You are missing some files" warning. A
/// pak in a directory the client won't write to counts as missing.
pub fn missing_paks(
    systeminfo: &str,
    proto: &Cod1Wire,
    dirs: &[&str],
    have: impl Fn(i32) -> bool,
    exists: impl Fn(&Path) -> bool,
) -> Vec<String> {
    referenced_paks(systeminfo)
        .into_iter()
        .filter(|p| !compare_skips(&p.name, &proto.transport))
        .filter(|p| {
            safe_rel_path(&p.name, dirs).is_none()
                || lacking(p, proto, dirs, &have, &exists).is_some()
        })
        .map(|p| format!("{}.pk3", p.name))
        .collect()
}

/// Referenced stock paks no local pak has the checksum of; nothing fetches them
/// (docs/research/cod15-protocol-diff.md, "Paks").
pub fn missing_stock_paks(
    systeminfo: &str,
    proto: &Cod1Wire,
    have: impl Fn(i32) -> bool,
) -> Vec<String> {
    referenced_paks(systeminfo)
        .into_iter()
        .filter(|p| is_stock_pak(&p.name, &proto.transport) && p.checksum.is_some_and(|c| !have(c)))
        .map(|p| p.name)
        .collect()
}

/// Referenced paks worth downloading for `map`, those that share a name token with it first, each
/// with its landing path ([`lacking`]). Of a name listed twice the first counts: the server sends
/// that file for both.
pub fn candidates_for_map(
    systeminfo: &str,
    proto: &Cod1Wire,
    map: &str,
    dirs: &[&str],
    have: impl Fn(i32) -> bool,
    exists: impl Fn(&Path) -> bool,
) -> Vec<(String, PathBuf)> {
    // A pak rarely has the map's exact name: match on a shared `_`-separated token, or on both
    // names without separators.
    let map = map.to_lowercase();
    let map_tokens: Vec<&str> = map.split('_').filter(|t| t.len() >= 4).collect();
    let squash = |s: &str| s.replace(['_', '-'], "");
    let map_flat = squash(map.strip_prefix("mp_").unwrap_or(&map));
    let mut like_map = Vec::new();
    let mut rest = Vec::new();
    let mut seen = HashSet::new();
    for pak in referenced_paks(systeminfo) {
        if !seen.insert(pak.name.to_lowercase()) {
            continue;
        }
        let Some(dest) = lacking(&pak, proto, dirs, &have, &exists) else {
            continue;
        };
        let name = pak.name;
        let base = name.rsplit('/').next().unwrap_or(&name).to_lowercase();
        let base_flat = squash(&base);
        let entry = (name.clone(), dest);
        if base
            .split('_')
            .any(|t| t.len() >= 4 && map_tokens.contains(&t))
            || (map_flat.len() >= 4 && base_flat.contains(&map_flat))
        {
            like_map.push(entry);
        } else {
            rest.push(entry);
        }
    }
    like_map.extend(rest);
    like_map
}

/// A finished download whose checksum is not the one the server lists.
#[derive(Debug)]
pub struct WrongChecksum {
    pub remote: String,
    pub got: i32,
    pub want: i32,
}

impl std::fmt::Display for WrongChecksum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} has checksum {}, the server lists {}",
            self.remote, self.got, self.want
        )
    }
}

impl std::error::Error for WrongChecksum {}

/// `remote`'s (`main/foo.pk3`) checksum in the systeminfo's
/// `sv_referencedPaks`, when the lists pair up.
pub fn listed_checksum(systeminfo: &str, remote: &str) -> Option<i32> {
    let name = remote.strip_suffix(".pk3").unwrap_or(remote);
    referenced_paks(systeminfo)
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
        .and_then(|p| p.checksum)
}

/// Largest file a server may send, any game and either transport: vcod's cap, past any mod's file.
pub const MAX_DOWNLOAD_SIZE: u32 = 1 << 30;

/// What one join may land and spool, vcod's bound on every game: a gamestate after `donedl` may name
/// other files without end.
const JOIN_FILES: u64 = 64;
const JOIN_GIB: u64 = 4;

/// What the server may still send before the player is in its world; a clone counts on the same
/// one. A new one starts with the connect and with each entry into the world.
#[derive(Clone, Debug)]
pub struct DownloadBudget(Arc<Left>);

#[derive(Debug)]
struct Left {
    /// Files that may still land.
    files: AtomicU64,
    /// Bytes that may still arrive, those of a transfer that fails too.
    bytes: AtomicU64,
}

impl Default for DownloadBudget {
    fn default() -> Self {
        DownloadBudget(Arc::new(Left {
            files: AtomicU64::new(JOIN_FILES),
            bytes: AtomicU64::new(JOIN_GIB << 30),
        }))
    }
}

impl DownloadBudget {
    /// Before a file is asked for.
    fn check(&self) -> Result<(), OverBudget> {
        let left = |n: &AtomicU64| n.load(Ordering::Relaxed) > 0;
        (left(&self.0.files) && left(&self.0.bytes))
            .then_some(())
            .ok_or(OverBudget)
    }

    fn take_bytes(&self, n: usize) -> Result<(), OverBudget> {
        let left = self.0.bytes.load(Ordering::Relaxed).checked_sub(n as u64);
        self.0.bytes.store(left.unwrap_or(0), Ordering::Relaxed);
        left.map(|_| ()).ok_or(OverBudget)
    }

    fn take_file(&self) {
        let left = self.0.files.load(Ordering::Relaxed).saturating_sub(1);
        self.0.files.store(left, Ordering::Relaxed);
    }
}

/// The join's [`DownloadBudget`] is used up.
#[derive(Debug)]
pub struct OverBudget;

impl std::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "one join takes at most {JOIN_FILES} files and {JOIN_GIB} GiB. Join again to download \
             the rest, or set cl_allowDownload 0 to download nothing"
        )
    }
}

impl std::error::Error for OverBudget {}

/// The most a downloaded pak may hold inflated. The largest archive of the four games and of 28
/// third-party paks holds 619 MB (CoD1's `pak4.pk3`).
pub const MAX_INFLATED_SIZE: u64 = 4 << 30;

/// Refuses entries that share their compressed bytes, or more than [`MAX_INFLATED_SIZE`] in all by
/// the central directory's sizes, where a read stops too. An entry whose local header does not read
/// cannot be loaded, so it does not count.
pub fn refuse_zip_bomb<R: Read + Seek>(zip: &mut zip::ZipArchive<R>) -> anyhow::Result<()> {
    let mut total = 0u64;
    let mut spans = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let Ok(f) = zip.by_index_raw(i) else {
            continue;
        };
        total = total.saturating_add(f.size());
        if let Some(start) = f.data_start().filter(|_| f.compressed_size() > 0) {
            spans.push((start, start.saturating_add(f.compressed_size())));
        }
    }
    if total > MAX_INFLATED_SIZE {
        bail!("it unpacks to {total} bytes, over {MAX_INFLATED_SIZE}");
    }
    spans.sort_unstable();
    if spans.windows(2).any(|w| w[1].0 < w[0].1) {
        bail!("its files share the same compressed bytes");
    }
    Ok(())
}

/// The zip at `path`, its directory within bounds, opened and past [`refuse_zip_bomb`].
pub fn check_archive(path: &Path) -> anyhow::Result<()> {
    let open = || File::open(path).map(std::io::BufReader::new);
    crate::pak_checksum::entry_crcs(open()?)?;
    refuse_zip_bomb(&mut zip::ZipArchive::new(open()?)?)
}

/// The block a 16-bit wire number names: the one nearest `due`. Below 0 is the www redirect's -1.
pub fn full_block(wire: i16, due: i32) -> i32 {
    due + i32::from(wire.wrapping_sub(due as i16))
}

/// One `svc_download` after its op. CoD1 and CoD2 number a block with a
/// short, CoD4 with a long.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadMsg {
    /// Block -1: `SV_WWWRedirectClient`'s URL, the file's size and the flags
    /// (bit 0 `sv_wwwDlDisconnected`).
    Redirect { url: String, size: i32, flags: i32 },
    /// Block 0 with size -1: the refusal, `EXE_...\x15<name>`.
    Refused(String),
    /// A block of the file; block 0 carries the file's size. The empty
    /// block past the last byte ends the transfer.
    Block {
        block: i32,
        size: Option<i32>,
        data: Vec<u8>,
    },
}

impl DownloadMsg {
    /// Reads what follows the number of `block`, a www `redirect` or the file's.
    pub fn read(r: &mut MsgReader, block: i32, redirect: bool) -> DownloadMsg {
        if redirect {
            let url = latin1(&r.read_string_bytes());
            let size = r.read_long();
            let flags = r.read_long();
            return DownloadMsg::Redirect { url, size, flags };
        }
        let mut size = None;
        if block == 0 {
            let s = r.read_long();
            if s < 0 {
                return DownloadMsg::Refused(latin1(&r.read_string_bytes()));
            }
            size = Some(s);
        }
        let len = r.read_short().max(0) as usize;
        let data = (0..len).map(|_| r.read_byte()).collect();
        DownloadMsg::Block { block, size, data }
    }

    /// Writes it with its `op` (cod_lnxded 0x8086290, cod2_lnxded 0x808fd64, cod4_lnxded
    /// 0x816f774). The refusal's block 0 is a short on CoD4 too (0x816f5f2).
    pub fn write(&self, w: &mut MsgWriter, op: u8, long_block: bool) {
        w.write_byte(op);
        let number = |w: &mut MsgWriter, n: i32| match long_block {
            true => w.write_long(n),
            false => w.write_short(n as i16),
        };
        match self {
            DownloadMsg::Redirect { url, size, flags } => {
                number(w, -1);
                w.write_string_bytes(&latin1_bytes(url));
                w.write_long(*size);
                w.write_long(*flags);
            }
            DownloadMsg::Refused(reason) => {
                w.write_short(0);
                w.write_long(-1);
                w.write_string_bytes(&latin1_bytes(reason));
            }
            DownloadMsg::Block { block, size, data } => {
                number(w, *block);
                if let Some(s) = size {
                    w.write_long(*s);
                }
                w.write_short(data.len() as i16);
                for &b in data {
                    w.write_byte(b);
                }
            }
        }
    }
}

/// What a player is told of a file the system would not write or the join's budget does not hold.
pub fn cannot_write(remote: &str, e: &anyhow::Error) -> String {
    if e.is::<OverBudget>() {
        return JoinError::download(remote, e).to_string();
    }
    format!("Cannot write {remote}: {}", e.root_cause())
}

/// One transfer, spooled into `<dest>.tmp` until the EOF block validates it
/// and renames it into place. Dropped unfinished, it removes its spool.
pub struct Download {
    /// As requested, e.g. `main/foo.pk3`.
    pub remote: String,
    dest: PathBuf,
    tmp: PathBuf,
    /// `None` once [`Self::finish`] closed it.
    file: Option<File>,
    /// Next block accepted; retransmits are ignored.
    pub next_block: u32,
    /// From block 0; 0 until then.
    pub size: u32,
    pub received: u64,
    budget: DownloadBudget,
}

/// A [`Download`]'s file for an HTTP transfer's thread.
pub struct Spool {
    file: File,
    budget: DownloadBudget,
}

impl Write for Spool {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.budget
            .take_bytes(buf.len())
            .map_err(std::io::Error::other)?;
        self.file.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Download {
    /// A spool for `dest`, which must not exist yet. [`OverBudget`] when `budget` is used up.
    pub fn create(remote: &str, dest: &Path, budget: &DownloadBudget) -> anyhow::Result<Self> {
        if dest.exists() {
            bail!("{} already exists, refusing to overwrite", dest.display());
        }
        Self::replacing(remote, dest, budget)
    }

    /// A spool whose [`Self::land`] replaces whatever sits at `dest`.
    pub fn replacing(remote: &str, dest: &Path, budget: &DownloadBudget) -> anyhow::Result<Self> {
        budget.check()?;
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let mut tmp = dest.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let file =
            File::create(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
        Ok(Download {
            remote: remote.to_string(),
            dest: dest.to_path_buf(),
            tmp,
            file: Some(file),
            next_block: 0,
            size: 0,
            received: 0,
            budget: budget.clone(),
        })
    }

    pub fn dest(&self) -> &Path {
        &self.dest
    }

    /// The spool file, for a check before [`Self::land`].
    pub fn spooled(&self) -> &Path {
        &self.tmp
    }

    /// A second handle on the spool, for an HTTP transfer's thread.
    pub fn spool(&self) -> std::io::Result<Spool> {
        Ok(Spool {
            file: self.open()?.try_clone()?,
            budget: self.budget.clone(),
        })
    }

    fn open(&self) -> std::io::Result<&File> {
        self.file
            .as_ref()
            .ok_or_else(|| std::io::Error::other("the spool is closed"))
    }

    pub fn accept_block(&mut self, data: &[u8]) -> anyhow::Result<()> {
        self.budget.take_bytes(data.len())?;
        self.open()?
            .write_all(data)
            .with_context(|| format!("cannot write {}", self.tmp.display()))?;
        self.received += data.len() as u64;
        self.next_block += 1;
        Ok(())
    }

    /// Checks the spooled zip ([`check_archive`]) and its checksum against `want`
    /// (`sv_referencedPaks`), then puts it down in `list` and renames it into place. A file that
    /// fails is deleted; a wrong checksum comes back as [`WrongChecksum`].
    pub fn finish(mut self, want: Option<i32>, list: Option<&DownloadList>) -> anyhow::Result<()> {
        self.file = None;
        if let Err(e) = check_archive(&self.tmp) {
            bail!("{} is not a valid pk3: {e}", self.remote);
        }
        let got = crate::pak_checksum::pak_checksums(&self.tmp, 0)?.checksum;
        if let Some(want) = want.filter(|&w| w != got) {
            return Err(WrongChecksum {
                remote: std::mem::take(&mut self.remote),
                got,
                want,
            }
            .into());
        }
        if let Some(list) = list {
            (list.add(&self.dest, got))
                .with_context(|| format!("cannot write {}", crate::pk3::sent::FILE))?;
        }
        self.land()
    }

    /// The spool renamed into place unchecked.
    pub fn land(mut self) -> anyhow::Result<()> {
        self.file = None;
        std::fs::rename(&self.tmp, &self.dest)
            .with_context(|| format!("cannot rename into {}", self.dest.display()))?;
        self.budget.take_file();
        Ok(())
    }

    /// Ends the transfer; the spool goes with it ([`Drop`]).
    pub fn abort(self) {}
}

impl Drop for Download {
    /// Past a successful [`Download::land`] the spool was renamed away and
    /// this finds nothing.
    fn drop(&mut self) {
        self.file = None;
        let _ = std::fs::remove_file(&self.tmp);
    }
}

/// One file coming over UDP into its spool: `clc.downloadBlock` and `clc.downloadSize` (CoD2
/// `CL_ParseDownload` Mac 0x1d59c8, CoD4 iw3mp.exe 0x474440).
pub struct UdpFile {
    pub spool: Download,
    /// The block expected next.
    pub block: i32,
    /// 0 until block 0 or a redirect names it.
    pub size: u64,
}

/// What one block did to a [`UdpFile`].
#[derive(Debug, PartialEq, Eq)]
pub enum Block {
    /// An older block, a resend already written.
    Old,
    /// A block past the one due: `retransdl <due>`.
    Ahead(i32),
    /// Written: `nextdl <block>`, and on the empty block the file is all in.
    Took { block: i32, eof: bool },
    /// More than the announced size, or an announced size past the cap:
    /// `stopdl`, and the transfer fails.
    TooBig(String),
    /// The spool would not take it: `stopdl`, and the transfer fails.
    Unwritable(String),
}

impl UdpFile {
    pub fn new(spool: Download) -> Self {
        UdpFile {
            spool,
            block: 0,
            size: 0,
        }
    }

    /// One `svc_download` block: `size` is block 0's, `cap` vcod's bound on
    /// a file, on top of the announced size.
    pub fn take(&mut self, block: i32, size: Option<i32>, data: &[u8], cap: u64) -> Block {
        if block != self.block {
            return match block > self.block {
                true => Block::Ahead(self.block),
                false => Block::Old,
            };
        }
        if let Some(s) = size {
            self.size = s.max(0) as u64;
        }
        let landed = self.spool.received + data.len() as u64;
        if self.size > cap || landed > self.size {
            return Block::TooBig(format!(
                "{} sent {landed} bytes, {} announced (at most {cap})",
                self.spool.remote, self.size
            ));
        }
        if let Err(e) = self.spool.accept_block(data) {
            return Block::Unwritable(cannot_write(&self.spool.remote, &e));
        }
        self.block += 1;
        Block::Took {
            block,
            eof: data.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::PROTOCOL_V1;

    // Trimmed from a live server.
    const SYSTEMINFO: &str = "\\sv_referencedPakNames\\main/zzz_zfunmod main/shipment \
         main/pak6 main/pak0 main/farm main/bellicourt_v1_1 main/localized_english_pak0\
         \\sv_referencedPaks\\1 2 3 4 5 6 7\\sv_serverid\\225";

    #[test]
    fn parses_referenced_pak_names() {
        let names = referenced_pak_names(SYSTEMINFO);
        assert_eq!(names.len(), 7);
        assert_eq!(names[0], "main/zzz_zfunmod");
        assert_eq!(names[5], "main/bellicourt_v1_1");
        assert!(referenced_pak_names("\\foo\\bar").is_empty());
    }

    #[test]
    fn stock_paks_follow_the_protocols_id_pak_walk() {
        use crate::net::protocol::PROTOCOL_V6;
        for p in [&PROTOCOL_V1, &PROTOCOL_V6] {
            assert!(is_stock_pak("main/pak0", &p.transport));
            assert!(is_stock_pak("Main/PAK8", &p.transport));
            assert!(is_stock_pak("main/mp_pak3", &p.transport));
            assert!(is_stock_pak("main/mp_bin", &p.transport));
            assert!(is_stock_pak("main/localized_english_pak1", &p.transport));
            assert!(!is_stock_pak("main/pak10", &p.transport)); // custom, downloadable
            assert!(!is_stock_pak("main/bellicourt_v1_1", &p.transport));
            assert!(!is_stock_pak("mymod/pak0", &p.transport)); // a mod's own pak0 is fair game
            assert!(!is_stock_pak(
                "main/zzz_localized_english_pak1",
                &p.transport
            ));
        }
        // 1.1 walks `%d` 0..8, 1.5 `%x` 0..f.
        assert!(!is_stock_pak("main/pak9", &PROTOCOL_V1.transport));
        assert!(is_stock_pak("main/pak9", &PROTOCOL_V6.transport));
        assert!(!is_stock_pak("main/pakb", &PROTOCOL_V1.transport));
        assert!(is_stock_pak("main/pakb", &PROTOCOL_V6.transport));
        assert!(is_stock_pak(
            "main/localized_english_pakf",
            &PROTOCOL_V6.transport
        ));
    }

    #[test]
    fn a_15_server_paks_are_never_fetched_over_protocol_6() {
        use crate::net::protocol::PROTOCOL_V6;
        // The 1.5b server's list plus a `_svr_` pak; the install carries pak1, pak4 and pak5 of
        // them.
        let info = "\\sv_referencedPakNames\\main/pakb main/pak9 main/pak8 main/pak5 main/pak4 \
                    main/pak1 main/pak0 main/x_svr_rules\\sv_referencedPaks\\-1730142177 \
                    1622099944 -858314597 77111478 -1825805837 1265884747 1048127331 7 ";
        let have = |c: i32| [77111478, -1825805837, 1265884747].contains(&c);
        let names = |v: Vec<(String, PathBuf)>| v.into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        let got = candidates_for_map(info, &PROTOCOL_V6, "mp_carentan", &["main"], have, |_| {
            false
        });
        assert!(got.is_empty(), "{got:?}");
        let got = candidates_for_map(info, &PROTOCOL_V1, "mp_carentan", &["main"], have, |_| {
            false
        });
        assert_eq!(names(got), ["main/pakb", "main/pak9", "main/x_svr_rules"]);
        assert_eq!(
            missing_stock_paks(info, &PROTOCOL_V6, have),
            ["main/pakb", "main/pak9", "main/pak8", "main/pak0"]
        );
    }

    #[test]
    fn safe_rel_path_accepts_normal_names() {
        assert_eq!(
            safe_rel_path("main/bellicourt_v1_1", &["main"]),
            Some(PathBuf::from("main/bellicourt_v1_1.pk3"))
        );
        assert_eq!(
            safe_rel_path("main/z1.2map", &["main"]),
            Some(PathBuf::from("main/z1.2map.pk3"))
        );
        assert_eq!(
            safe_rel_path("uo/foo", &["uo"]),
            Some(PathBuf::from("uo/foo.pk3"))
        );
    }

    #[test]
    fn safe_rel_path_only_writes_into_the_base_and_game_dirs() {
        assert_eq!(safe_rel_path("uo/foo", &["main"]), None);
        // the server's spelling of a folder, written into ours
        assert_eq!(
            safe_rel_path("Main/foo", &["main"]),
            Some(PathBuf::from("main/foo.pk3"))
        );
        assert_eq!(safe_rel_path("mainx/foo", &["main"]), None);
        assert_eq!(
            safe_rel_path("mymod/zzz_sample", &["main", "mymod"]),
            Some(PathBuf::from("mymod/zzz_sample.pk3"))
        );
        let nested = ["main", "mods/x"];
        assert_eq!(
            safe_rel_path("Mods/X/zzz_sample", &nested),
            Some(PathBuf::from("mods/x/zzz_sample.pk3"))
        );
        for bad in ["mods/z", "mods/y/z", "mods/x/y/z", "x/z", "mods/../z"] {
            assert_eq!(safe_rel_path(bad, &nested), None, "{bad:?}");
        }
    }

    // The shape two public servers sent, trimmed, names changed.
    const MOD_SYSTEMINFO: &str = "\\cl_allowDownload\\0\\fs_game\\mymod\\sv_referencedPakNames\\\
         mymod/zzz_sample main/pak6 main/zzz_mosinfix main/localized_english_pak0";

    #[test]
    fn fs_game_names_a_directory_below_the_install_other_than_the_base() {
        assert_eq!(fs_game(MOD_SYSTEMINFO, "main").as_deref(), Some("mymod"));
        assert_eq!(
            fs_game("\\fs_game\\ABC1XYZ-MOD", "main").as_deref(),
            Some("ABC1XYZ-MOD")
        );
        assert_eq!(
            fs_game("\\fs_game\\mods/x", "main").as_deref(),
            Some("mods/x")
        );
        for v in [
            "",
            "main",
            "Main",
            "main.",
            "nul",
            "..",
            "../x",
            ".hidden",
            "mods/..",
            "mods/../x",
            "mods/./x",
            "mods//x",
            "mods/x/",
            "/mods/x",
            "c:/x",
            "c:x",
            "mods/x.",
            "mods/x ",
            "mods./x",
            "mods /x",
            "mods/nul",
            "com1.a/x",
        ] {
            assert_eq!(fs_game(&format!("\\fs_game\\{v}"), "main"), None, "{v:?}");
        }
        // The cvar can hold what a systeminfo's value cannot.
        assert_eq!(mod_dir("mods\\x", "main"), None);
        assert_eq!(fs_game(SYSTEMINFO, "main"), None);
    }

    #[test]
    fn missing_paks_lists_what_is_absent_in_either_dir() {
        let got = missing_paks(
            MOD_SYSTEMINFO,
            &PROTOCOL_V1,
            &["main", "mymod"],
            |_| false,
            |rel| rel == Path::new("main/zzz_mosinfix.pk3"),
        );
        assert_eq!(got, vec!["mymod/zzz_sample.pk3"]);
        // A directory the client won't write to is missing however it's named.
        let got = missing_paks(MOD_SYSTEMINFO, &PROTOCOL_V1, &["main"], |_| false, |_| true);
        assert_eq!(got, vec!["mymod/zzz_sample.pk3"]);
    }

    #[test]
    fn safe_rel_path_rejects_hostile_names() {
        for bad in [
            "../etc/cron",
            "main/../../etc/cron",
            "/etc/cron",
            "main/..",
            "main/.hidden",
            "main/sub/deep",
            "main\\evil",
            "main/sp ace",
            "main/nul",
            "main/com1.map",
            "main/",
            "/",
            "",
        ] {
            assert_eq!(
                safe_rel_path(bad, &["main"]),
                None,
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn candidates_prefer_the_map_pak_and_skip_stock_and_present() {
        // `farm` (checksum 5) is here under another name; `shipment` (2)
        // is here by name with another checksum.
        let got = candidates_for_map(
            SYSTEMINFO,
            &PROTOCOL_V1,
            "mp_bellicourt_v1_1",
            &["main"],
            |c| c == 5,
            |rel| rel == Path::new("main/shipment.pk3"),
        );
        assert_eq!(
            got,
            vec![
                (
                    "main/bellicourt_v1_1".into(),
                    "main/bellicourt_v1_1.pk3".into()
                ),
                ("main/zzz_zfunmod".into(), "main/zzz_zfunmod.pk3".into()),
                ("main/shipment".into(), "main/shipment.00000002.pk3".into()),
            ]
        );
        // The server's homepath and basepath both hold it, with the basepath's another version.
        let twice = |have: i32| {
            let info = "\\sv_referencedPakNames\\main/z main/z MAIN/Z\\sv_referencedPaks\\1 1 2";
            candidates_for_map(info, &PROTOCOL_V1, "", &["main"], |c| c == have, |_| false)
        };
        let z = ("main/z".to_string(), PathBuf::from("main/z.pk3"));
        assert_eq!(twice(0), [z], "a pak listed twice is one download");
        assert_eq!(twice(1), [], "the server sends the version it lists first");
    }

    #[test]
    fn referenced_paks_pair_names_with_checksums() {
        let paks = referenced_paks(SYSTEMINFO);
        assert_eq!(paks[1].name, "main/shipment");
        assert_eq!(paks[1].checksum, Some(2));
        // Lists of different lengths fall back to the names alone.
        assert!(
            referenced_paks(MOD_SYSTEMINFO)
                .iter()
                .all(|p| p.checksum.is_none())
        );
        // A wrong-checksum file in the way gets retail's hex suffix.
        let pak = ReferencedPak {
            name: "main/foo".into(),
            checksum: Some(-1),
        };
        assert_eq!(
            lacking(&pak, &PROTOCOL_V1, &["main"], &|_| false, &|_| true),
            Some(PathBuf::from("main/foo.ffffffff.pk3"))
        );
    }

    #[test]
    fn candidates_match_on_shared_name_tokens() {
        // Seen live: map `dufresne_final` ships in `main/n_dufresne`.
        let info = "\\sv_referencedPakNames\\main/zzz_zfunmod main/n_degaulle main/n_dufresne";
        let got: Vec<String> = candidates_for_map(
            info,
            &PROTOCOL_V1,
            "dufresne_final",
            &["main"],
            |_| false,
            |_| false,
        )
        .into_iter()
        .map(|(n, _)| n)
        .collect();
        assert_eq!(
            got,
            vec!["main/n_dufresne", "main/zzz_zfunmod", "main/n_degaulle"]
        );
    }

    #[test]
    fn candidates_match_on_names_without_separators() {
        // Seen live on a public server.
        let info = "\\sv_referencedPakNames\\main/zzz_zfunmod main/farm main/BunkerCourt2AvsG";
        let got = candidates_for_map(
            info,
            &PROTOCOL_V1,
            "BunkerCourt2_A_vs_G",
            &["main"],
            |_| false,
            |_| false,
        );
        assert_eq!(got[0].0, "main/BunkerCourt2AvsG");
        let got = candidates_for_map(
            info,
            &PROTOCOL_V1,
            "mp_farm",
            &["main"],
            |_| false,
            |_| false,
        );
        assert_eq!(got[0].0, "main/farm");
    }

    #[test]
    fn download_spools_and_renames() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let dest = dir.join("main/foo.pk3");

        let zip = crate::testing::pk3_bytes();
        let mut dl = Download::create("main/foo.pk3", &dest, &DownloadBudget::default()).unwrap();
        dl.accept_block(&zip[..10]).unwrap();
        dl.accept_block(&zip[10..]).unwrap();
        assert_eq!(dl.next_block, 2);
        assert_eq!(dl.received, zip.len() as u64);
        assert!(!dest.exists(), "must not appear before the EOF block");
        let sum = crate::pak_checksum::checksums_of(
            &crate::pak_checksum::entry_crcs(std::io::Cursor::new(&zip)).unwrap(),
            0,
        )
        .checksum;
        dl.finish(Some(sum), None).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), zip);

        assert!(Download::create("main/foo.pk3", &dest, &DownloadBudget::default()).is_err());
    }

    #[test]
    fn finish_rejects_a_file_that_is_not_a_zip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let dest = dir.join("main/bad.pk3");

        let mut dl = Download::create("main/bad.pk3", &dest, &DownloadBudget::default()).unwrap();
        dl.accept_block(b"<html>not a pk3</html>").unwrap();
        let err = dl.finish(None, None).unwrap_err();
        assert!(err.to_string().contains("not a valid pk3"), "{err:#}");
        assert!(!dest.exists());
        assert!(
            std::fs::read_dir(dir.join("main"))
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[test]
    fn finish_rejects_a_zip_bomb() {
        let finish = |zip: &[u8]| {
            let tmp = tempfile::tempdir().unwrap();
            let mut dl = Download::create(
                "main/b.pk3",
                &tmp.path().join("main/b.pk3"),
                &DownloadBudget::default(),
            )
            .unwrap();
            dl.accept_block(zip).unwrap();
            let done = dl.finish(None, None).map_err(|e| e.to_string());
            let left = std::fs::read_dir(tmp.path().join("main")).unwrap().count();
            (done, left)
        };
        let fair = crate::testing::pk3_with(&[("a.shader", b"x"), ("b.shader", b"x")]);
        assert_eq!(finish(&fair), (Ok(()), 1));
        let mut huge = fair;
        for at in crate::testing::central_entries(&huge) {
            huge[at + 24..at + 28].copy_from_slice(&0x9000_0000u32.to_le_bytes());
        }
        let plain = crate::testing::pk3_bytes();
        let end = plain.len() - 22;
        let mut long = plain.clone();
        long[end + 12..end + 16].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        let mut zip64 = plain[..end].to_vec();
        zip64.extend([b"PK\x06\x07".as_slice(), &[0; 16], &plain[end..]].concat());
        for (bomb, why) in [
            (long, "its directory has 33554432 bytes"),
            (zip64, "a zip64 archive"),
            (
                crate::testing::zip_bomb(),
                "share the same compressed bytes",
            ),
            (huge, "unpacks to"),
        ] {
            let (done, left) = finish(&bomb);
            let e = done.unwrap_err();
            assert!(e.contains("main/b.pk3") && e.contains(why), "{e}");
            assert_eq!(left, 0, "{why}: something was left behind");
        }
    }

    #[test]
    fn finish_rejects_a_pak_whose_checksum_the_server_does_not_list() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let dest = dir.join("main/foo.pk3");
        let mut dl = Download::create("main/foo.pk3", &dest, &DownloadBudget::default()).unwrap();
        dl.accept_block(&crate::testing::pk3_bytes()).unwrap();
        let err = dl.finish(Some(1234), None).unwrap_err();
        let wrong = err
            .downcast_ref::<WrongChecksum>()
            .expect("a WrongChecksum");
        assert_eq!((wrong.remote.as_str(), wrong.want), ("main/foo.pk3", 1234));
        assert!(!dest.exists());
        assert!(!dir.join("main/foo.pk3.tmp").exists());
    }

    #[test]
    fn udp_blocks_land_in_order_and_inside_the_announced_size() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("main/z.iwd");
        let mut f = UdpFile::new(
            Download::create("main/z.iwd", &dest, &DownloadBudget::default()).unwrap(),
        );
        assert_eq!(f.take(1, None, b"x", 10), Block::Ahead(0));
        assert_eq!(
            f.take(0, Some(3), b"ab", 10),
            Block::Took {
                block: 0,
                eof: false
            }
        );
        assert_eq!(f.take(0, Some(3), b"ab", 10), Block::Old);
        assert!(matches!(f.take(1, None, b"cd", 10), Block::TooBig(_)));
        assert_eq!(
            f.take(1, None, b"c", 10),
            Block::Took {
                block: 1,
                eof: false
            }
        );
        assert_eq!(
            f.take(2, None, b"", 10),
            Block::Took {
                block: 2,
                eof: true
            }
        );
        f.spool.land().unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
        let mut f = UdpFile::new(
            Download::create(
                "main/y.iwd",
                &tmp.path().join("main/y.iwd"),
                &DownloadBudget::default(),
            )
            .unwrap(),
        );
        assert!(
            matches!(f.take(0, Some(11), b"", 10), Block::TooBig(_)),
            "past the cap"
        );
    }

    #[test]
    fn a_join_spools_no_more_than_its_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let budget = DownloadBudget(Arc::new(Left {
            files: AtomicU64::new(64),
            bytes: AtomicU64::new(10),
        }));
        let start = |name: &str| Download::create(name, &tmp.path().join(name), &budget);
        let [mut failed, mut udp] =
            ["a.pk3", "b.pk3"].map(|name| UdpFile::new(start(name).unwrap()));
        let www = start("c.pk3").unwrap();
        failed.take(0, Some(6), b"abcdef", 1 << 30);
        drop(failed);
        assert!(
            matches!(
                udp.take(0, Some(1 << 20), b"abcd", 1 << 30),
                Block::Took { .. }
            ),
            "announced bytes counted"
        );
        let e = www.spool().unwrap().write_all(b"x").unwrap_err();
        assert!(e.to_string().contains("64 files and 4 GiB"), "HTTP: {e}");
        let Block::Unwritable(why) = udp.take(1, None, b"x", 1 << 30) else {
            panic!("UDP");
        };
        assert!(
            why.contains("b.pk3") && why.contains("cl_allowDownload"),
            "{why}"
        );
        assert!(start("d.pk3").is_err_and(|e| e.is::<OverBudget>()));
    }

    #[test]
    fn a_block_number_counts_on_past_its_16_bits() {
        for (wire, due, full) in [
            (-1, 0, -1),
            (0, 0, 0),
            (0, 5, 0),
            (i16::MIN, 32768, 32768),
            (32767, 32768, 32767),
            (-1, 65535, 65535),
            (-1, 65534, 65535),
            (0, 65536, 65536),
            (0, 65535, 65536),
            (-1, 65536, 65535),
        ] {
            assert_eq!(full_block(wire, due), full, "{wire} with {due} due");
        }
    }

    #[test]
    fn listed_checksum_pairs_the_name_with_its_checksum() {
        assert_eq!(listed_checksum(SYSTEMINFO, "main/farm.pk3"), Some(5));
        assert_eq!(listed_checksum(SYSTEMINFO, "MAIN/Farm.pk3"), Some(5));
        assert_eq!(listed_checksum(SYSTEMINFO, "main/nope.pk3"), None);
    }

    #[test]
    fn abort_removes_the_partial_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let dest = dir.join("main/bar.pk3");

        let mut dl = Download::create("main/bar.pk3", &dest, &DownloadBudget::default()).unwrap();
        dl.accept_block(b"partial").unwrap();
        dl.abort();
        assert!(
            std::fs::read_dir(dir.join("main"))
                .unwrap()
                .next()
                .is_none()
        );
        // A transfer dropped mid-way, by a session that ended, the same.
        let mut dl = Download::create("main/bar.pk3", &dest, &DownloadBudget::default()).unwrap();
        dl.accept_block(b"partial").unwrap();
        drop(dl);
        assert!(
            std::fs::read_dir(dir.join("main"))
                .unwrap()
                .next()
                .is_none()
        );
    }
}
