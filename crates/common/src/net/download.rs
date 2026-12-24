//! pk3 downloads over the Q3/RTCW UDP download protocol (docs/protocol-1.1.md,
//! svc_download). Pak bookkeeping, the file spool every game's client writes
//! into, and the block step CoD2's and CoD4's share; CoD1's wire handling is
//! on `NetClient`.

use anyhow::{Context, bail};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use super::protocol::Cod1Wire;
use super::wire::Transport;
use crate::game_dir::plain_component;

/// Pak names from `sv_referencedPakNames`, e.g. `main/bellicourt_v1_1`.
pub fn referenced_pak_names(systeminfo: &str) -> Vec<String> {
    super::info_value_for_key(systeminfo, "sv_referencedPakNames")
        .map(|v| v.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

/// `FS_idPak` under the protocol's [`crate::net::wire::PakRules::id_pak_dirs`] (`main`, and
/// `uo` for United Offensive): `mp_bin`, one of its
/// [`crate::net::wire::PakRules::id_pak_prefixes`] then one of its
/// [`crate::net::wire::PakRules::id_pak_numbers`], and a `localized_*` whose rest holds `_`
/// and such a name (CoDMP.exe 1.1 0x43b6b0, 1.5 0x43e310). Names compare
/// without case.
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

/// A directory or file name a server may name: ASCII letters, digits, `_`,
/// `-` and `.`, not empty and not hidden, so it cannot climb out of its
/// parent, and one Windows reads as given ([`plain_component`]).
fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && plain_component(s)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

/// Validate a server-supplied pak name into `<dir>/<file>.pk3`. The name gets
/// joined onto a local directory, so traversal and odd characters are
/// rejected, and the directory must be one of `dirs` (the client's base dir
/// and the connection's `fs_game`), whose spelling the path takes, so a
/// server cannot drop files anywhere else under the install.
pub fn safe_rel_path(name: &str, dirs: &[&str]) -> Option<PathBuf> {
    let (dir, file) = name.split_once('/')?;
    let ours = dirs.iter().find(|d| d.eq_ignore_ascii_case(dir))?;
    safe_name(file).then(|| PathBuf::from(ours).join(format!("{file}.pk3")))
}

/// The systeminfo's `fs_game`, which `CL_SystemInfoChanged` sets on the
/// client (docs/research/cod11-front-end.md, section 16). `None` when unset,
/// when it names `base` itself, or when it is not a plain directory name.
pub fn fs_game(systeminfo: &str, base: &str) -> Option<String> {
    mod_dir(super::info_value_for_key(systeminfo, "fs_game")?, base)
}

/// An `fs_game` value as the directory layered over `base`: `None` when
/// empty, `base` itself, or not a plain directory name.
pub fn mod_dir(value: &str, base: &str) -> Option<String> {
    (safe_name(value) && !value.eq_ignore_ascii_case(base)).then(|| value.to_string())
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

/// `sv_paks`, the checksums a pure server lets the client load; `None` when
/// the server is not pure (the list is empty or absent).
pub fn pure_paks(systeminfo: &str) -> Option<Vec<i32>> {
    let sums = checksum_list(systeminfo, "sv_paks");
    (!sums.is_empty()).then_some(sums)
}

/// A space-separated list of signed checksums (`"%i "` each).
fn checksum_list(systeminfo: &str, key: &str) -> Vec<i32> {
    super::info_value_for_key(systeminfo, key)
        .map(|v| {
            v.split_whitespace()
                .map(|t| t.parse::<i64>().map_or(0, |n| n as i32))
                .collect()
        })
        .unwrap_or_default()
}

/// What a client lacks of one referenced pak: `None` when it has it, else the
/// relative path the download lands in.
///
/// `FS_ComparePaks` (CoDMP.exe 0x43b830) skips stock paks and calls a pak
/// present when any loaded pak has its checksum, whatever the name. When a
/// file of that name exists with another checksum, the download is saved as
/// `<name>.<checksum %08x>.pk3` instead. `have` asks whether a local pak has
/// a checksum, `exists` whether a relative path exists. A server whose lists
/// don't pair up is matched by name.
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

/// Referenced non-stock paks the client lacks, `name.pk3` each: what
/// retail's "You are missing some files" warning lists when it may not
/// download them. A pak in a directory the client won't write to counts as
/// missing.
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

/// Referenced stock paks no local pak carries the checksum of. Nothing
/// fetches them; a 1.1 install on a 1.5 server lacks `pak8` and up and has
/// another `pak0` (docs/research/cod15-protocol-diff.md, "Paks").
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

/// Referenced paks worth downloading for `map`, most likely first, each with
/// the relative path it lands in (see `lacking`); paks sharing a name token
/// with the map sort ahead of the rest.
pub fn candidates_for_map(
    systeminfo: &str,
    proto: &Cod1Wire,
    map: &str,
    dirs: &[&str],
    have: impl Fn(i32) -> bool,
    exists: impl Fn(&Path) -> bool,
) -> Vec<(String, PathBuf)> {
    // Pak names rarely match the map exactly (`main/n_dufresne` holds
    // `dufresne_final`, `main/BunkerCourt2AvsG` holds `BunkerCourt2_A_vs_G`),
    // so match on a shared `_`-separated token or on the names with their
    // separators dropped.
    let map = map.to_lowercase();
    let map_tokens: Vec<&str> = map.split('_').filter(|t| t.len() >= 4).collect();
    let squash = |s: &str| s.replace(['_', '-'], "");
    let map_flat = squash(map.strip_prefix("mp_").unwrap_or(&map));
    let mut like_map = Vec::new();
    let mut rest = Vec::new();
    for pak in referenced_paks(systeminfo) {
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

/// Largest file a server may announce over UDP, any game; the biggest stock
/// pak is under 300 MiB.
pub const MAX_DOWNLOAD_SIZE: u32 = 512 << 20;

/// The most a downloaded pak may hold inflated. The largest archive of the
/// four games and of 28 third-party paks holds 619 MB (CoD1's `pak4.pk3`,
/// 3.7 times its packed size).
pub const MAX_INFLATED_SIZE: u64 = 4 << 30;

/// Refuses a downloaded pak made to inflate without end: entries that share
/// their compressed bytes, or more than [`MAX_INFLATED_SIZE`] in all. The
/// sizes are the central directory's (local headers may leave them to a data
/// descriptor), and a read stops an entry at its size there. An entry whose
/// local header does not read is no entry a load can read, so it counts for
/// nothing.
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

/// The zip at `path`, opened and past [`refuse_zip_bomb`].
pub fn check_archive(path: &Path) -> anyhow::Result<()> {
    refuse_zip_bomb(&mut zip::ZipArchive::new(std::io::BufReader::new(
        File::open(path)?,
    ))?)
}

/// The block a 16-bit wire number names: the one nearest `due`, the block
/// expected next. Below 0 it is the www redirect's -1, which no server sends
/// once blocks run.
pub fn full_block(wire: i16, due: i32) -> i32 {
    due + i32::from(wire.wrapping_sub(due as i16))
}

/// What a player is told of a file the system would not write.
pub fn cannot_write(remote: &str, e: &anyhow::Error) -> String {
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
}

impl Download {
    /// A spool for `dest`, which must not exist yet.
    pub fn create(remote: &str, dest: &Path) -> anyhow::Result<Self> {
        if dest.exists() {
            bail!("{} already exists, refusing to overwrite", dest.display());
        }
        Self::replacing(remote, dest)
    }

    /// A spool whose [`Self::land`] replaces whatever sits at `dest`.
    pub fn replacing(remote: &str, dest: &Path) -> anyhow::Result<Self> {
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
    pub fn spool(&self) -> std::io::Result<File> {
        self.open()?.try_clone()
    }

    fn open(&self) -> std::io::Result<&File> {
        self.file
            .as_ref()
            .ok_or_else(|| std::io::Error::other("the spool is closed"))
    }

    pub fn accept_block(&mut self, data: &[u8]) -> anyhow::Result<()> {
        self.open()?
            .write_all(data)
            .with_context(|| format!("cannot write {}", self.tmp.display()))?;
        self.received += data.len() as u64;
        self.next_block += 1;
        Ok(())
    }

    /// Validate the spooled file as a zip ([`check_archive`]) and, when the server lists one,
    /// its checksum against `want` (`sv_referencedPaks`), then rename it into
    /// place. A file that fails is deleted so a bad transfer never poisons
    /// the search path; a wrong checksum comes back as [`WrongChecksum`].
    pub fn finish(mut self, want: Option<i32>) -> anyhow::Result<()> {
        self.file = None;
        if let Err(e) = check_archive(&self.tmp) {
            bail!("{} is not a valid pk3: {e}", self.remote);
        }
        if let Some(want) = want {
            let got = crate::pak_checksum::pak_checksums(&self.tmp, 0)?.checksum;
            if got != want {
                return Err(WrongChecksum {
                    remote: std::mem::take(&mut self.remote),
                    got,
                    want,
                }
                .into());
            }
        }
        self.land()
    }

    /// The spool renamed into place unchecked.
    pub fn land(mut self) -> anyhow::Result<()> {
        self.file = None;
        std::fs::rename(&self.tmp, &self.dest)
            .with_context(|| format!("cannot rename into {}", self.dest.display()))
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

/// One file coming over UDP into its spool: `clc.downloadBlock`, the block
/// due, and `clc.downloadSize`, block 0's announced size (CoD2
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
        // The 1.5b server on mp_carentan tdm, 2026-10-13, plus a `_svr_`
        // pak; the install carries pak1, pak4 and pak5 of them.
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
    }

    // The shape two public servers sent, trimmed, names changed.
    const MOD_SYSTEMINFO: &str = "\\cl_allowDownload\\0\\fs_game\\mymod\\sv_referencedPakNames\\\
         mymod/zzz_sample main/pak6 main/zzz_mosinfix main/localized_english_pak0";

    #[test]
    fn fs_game_names_a_plain_directory_other_than_the_base() {
        assert_eq!(fs_game(MOD_SYSTEMINFO, "main").as_deref(), Some("mymod"));
        assert_eq!(
            fs_game("\\fs_game\\ABC1XYZ-MOD", "main").as_deref(),
            Some("ABC1XYZ-MOD")
        );
        for v in [
            "", "main", "Main", "main.", "nul", "..", "../x", "a/b", ".hidden",
        ] {
            assert_eq!(fs_game(&format!("\\fs_game\\{v}"), "main"), None, "{v:?}");
        }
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
        assert_eq!(pure_paks("\\sv_paks\\-5 7 \\sv_pure\\1"), Some(vec![-5, 7]));
        assert_eq!(pure_paks("\\sv_paks\\\\sv_pure\\0"), None);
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
        let mut dl = Download::create("main/foo.pk3", &dest).unwrap();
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
        dl.finish(Some(sum)).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), zip);

        assert!(Download::create("main/foo.pk3", &dest).is_err());
    }

    #[test]
    fn finish_rejects_a_file_that_is_not_a_zip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let dest = dir.join("main/bad.pk3");

        let mut dl = Download::create("main/bad.pk3", &dest).unwrap();
        dl.accept_block(b"<html>not a pk3</html>").unwrap();
        let err = dl.finish(None).unwrap_err();
        assert!(err.to_string().contains("not a valid pk3"), "{err:#}");
        assert!(!dest.exists());
        assert!(
            std::fs::read_dir(dir.join("main"))
                .unwrap()
                .next()
                .is_none()
        );
    }

    /// A pak that names one compressed block twice, or declares more than
    /// the cap, is refused and its spool goes; the same pak without the
    /// trick lands.
    #[test]
    fn finish_rejects_a_zip_bomb() {
        let finish = |zip: &[u8]| {
            let tmp = tempfile::tempdir().unwrap();
            let mut dl = Download::create("main/b.pk3", &tmp.path().join("main/b.pk3")).unwrap();
            dl.accept_block(zip).unwrap();
            let done = dl.finish(None).map_err(|e| e.to_string());
            let left = std::fs::read_dir(tmp.path().join("main")).unwrap().count();
            (done, left)
        };
        let fair = crate::testing::pk3_with(&[("a.shader", b"x"), ("b.shader", b"x")]);
        assert_eq!(finish(&fair), (Ok(()), 1));
        let mut huge = fair;
        for at in crate::testing::central_entries(&huge) {
            huge[at + 24..at + 28].copy_from_slice(&0x9000_0000u32.to_le_bytes());
        }
        for (bomb, why) in [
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
        let mut dl = Download::create("main/foo.pk3", &dest).unwrap();
        dl.accept_block(&crate::testing::pk3_bytes()).unwrap();
        let err = dl.finish(Some(1234)).unwrap_err();
        let wrong = err
            .downcast_ref::<WrongChecksum>()
            .expect("a WrongChecksum");
        assert_eq!((wrong.remote.as_str(), wrong.want), ("main/foo.pk3", 1234));
        assert!(!dest.exists());
        assert!(!dir.join("main/foo.pk3.tmp").exists());
    }

    /// The block step: a resend is ignored, a block ahead asks again, the
    /// announced size and the cap bound the bytes, the empty block ends it.
    #[test]
    fn udp_blocks_land_in_order_and_inside_the_announced_size() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("main/z.iwd");
        let mut f = UdpFile::new(Download::create("main/z.iwd", &dest).unwrap());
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
        let mut f =
            UdpFile::new(Download::create("main/y.iwd", &tmp.path().join("main/y.iwd")).unwrap());
        assert!(
            matches!(f.take(0, Some(11), b"", 10), Block::TooBig(_)),
            "past the cap"
        );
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

        let mut dl = Download::create("main/bar.pk3", &dest).unwrap();
        dl.accept_block(b"partial").unwrap();
        dl.abort();
        assert!(
            std::fs::read_dir(dir.join("main"))
                .unwrap()
                .next()
                .is_none()
        );
        // A transfer dropped mid-way, by a session that ended, the same.
        let mut dl = Download::create("main/bar.pk3", &dest).unwrap();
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
