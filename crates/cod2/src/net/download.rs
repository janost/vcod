//! Downloads on the CoD2 wire (docs/research/cod2-protocol.md 11.5, 17.5):
//! the `svc_download` (5) shapes, `FS_iwIwd`'s stock test, `FS_CompareIwds`'
//! list of what to fetch, and the client's side of a UDP transfer
//! (`CL_BeginDownload`, `CL_ParseDownload`, `CL_NextDownload`; Mac 0x14d668,
//! 0x1d59c8, 0x14d784).

use std::collections::HashSet;
use std::net::IpAddr;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};

use vcod_common::game::Game;
use vcod_common::game_dir::{Home, plain_component, resolve_ci};
use vcod_common::net::codec::{MsgReader, MsgWriter};
pub use vcod_common::net::download::queue::Progress;
use vcod_common::net::download::queue::{Answer, BadFile, Current, Queue, QueueWire, Step, Wanted};
use vcod_common::net::download::{DownloadBudget, MAX_DOWNLOAD_SIZE, WrongChecksum, full_block};
use vcod_common::net::http::Fetch;
pub use vcod_common::pak_checksum::fs_iw_iwd;
use vcod_common::pk3::sent::DownloadList;

use super::ops::Svc;

/// `FS_svrIwd` (0x8065450): a name holding `_svr_`, any case.
pub fn fs_svr_iwd(name: &str) -> bool {
    name.to_ascii_lowercase().contains("_svr_")
}

/// One `svc_download`, as `CL_ParseDownload` reads it after the op.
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
    /// Reads one after its op byte, `due` the block expected next
    /// ([`full_block`]).
    pub fn read(r: &mut MsgReader, due: i32) -> DownloadMsg {
        let block = full_block(r.read_short(), due);
        if block < 0 {
            let url = super::latin1(&r.read_string_bytes());
            let size = r.read_long();
            let flags = r.read_long();
            return DownloadMsg::Redirect { url, size, flags };
        }
        let mut size = None;
        if block == 0 {
            let s = r.read_long();
            if s < 0 {
                return DownloadMsg::Refused(super::latin1(&r.read_string_bytes()));
            }
            size = Some(s);
        }
        let len = r.read_short().max(0) as usize;
        let data = (0..len).map(|_| r.read_byte()).collect();
        DownloadMsg::Block { block, size, data }
    }

    /// Writes it with its op: `SV_WriteDownloadToClient`'s blocks,
    /// `SV_WWWRedirectClient` and the refusal (0x808fd64).
    pub fn write(&self, w: &mut MsgWriter) {
        w.write_byte(Svc::Download as u8);
        match self {
            DownloadMsg::Redirect { url, size, flags } => {
                w.write_short(-1);
                w.write_string_bytes(&super::write::latin1_bytes(url));
                w.write_long(*size);
                w.write_long(*flags);
            }
            DownloadMsg::Refused(reason) => {
                w.write_short(0);
                w.write_long(-1);
                w.write_string_bytes(&super::write::latin1_bytes(reason));
            }
            DownloadMsg::Block { block, size, data } => {
                w.write_short(*block as i16);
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

/// `sv_referencedIwds` and `sv_referencedIwdNames` paired up.
pub fn referenced_iwds(systeminfo: &str) -> Vec<(String, i32)> {
    let key = |k: &str| super::oob::info_value_for_key(systeminfo, k).unwrap_or("");
    let names = key("sv_referencedIwdNames").split_whitespace();
    let sums = key("sv_referencedIwds").split_whitespace();
    names
        .zip(sums)
        .filter_map(|(n, s)| Some((n.to_string(), s.parse().ok()?)))
        .collect()
}

/// `FS_CompareIwds` (0x80654a0) with its download flag: every referenced iwd that is neither a
/// stock one (`FS_iwIwd`, base `main`) nor a `_svr_` one and whose checksum `have` does not hold,
/// as the `<name>.iwd` the client asks for. A name's first entry counts: `download` brings it.
pub fn missing_iwds(systeminfo: &str, have: impl Fn(i32) -> bool) -> Vec<String> {
    let mut seen = HashSet::new();
    referenced_iwds(systeminfo)
        .into_iter()
        .filter(|(name, _)| seen.insert(name.to_lowercase()))
        .filter(|(name, sum)| {
            !name.is_empty() && !fs_iw_iwd(name, "main") && !fs_svr_iwd(name) && !have(*sum)
        })
        .map(|(name, _)| format!("{name}.iwd"))
        .collect()
}

/// `<game>/<file>.iwd` as a path under the homepath, `<game>` one directory or more; `None` for a
/// name that would leave it or that Windows reads as another ([`plain_component`]). Retail checks
/// nothing (`FS_SV_FOpenFileWrite`, Mac 0x46304).
pub fn safe_iwd_path(remote: &str) -> Option<PathBuf> {
    remote.strip_suffix(".iwd")?;
    let parts: Vec<&str> = remote.split('/').collect();
    let ok = |c: &str| {
        !c.is_empty()
            && plain_component(c)
            && !c
                .bytes()
                .any(|b| b < b' ' || b == 0x7f || matches!(b, b'\\' | b':'))
    };
    (parts.len() > 1 && parts.iter().all(|c| ok(c))).then(|| parts.iter().collect())
}

/// `FS_CompareIwds`' local name (Mac 0x47b14): `<name>.iwd`, or `<name>.<checksum %08x>.iwd` when a
/// file of that name already sits in the homepath, one with the wrong checksum.
pub fn local_iwd_name(root: &Path, remote: &str, sum: i32) -> String {
    match resolve_ci(root, Path::new(remote)).exists() {
        false => remote.to_string(),
        true => {
            let stem = remote.strip_suffix(".iwd").unwrap_or(remote);
            format!("{stem}.{sum:08x}.iwd")
        }
    }
}

/// The checksums of every iwd in `home`'s `main/` and its `fs_game` directory: what
/// `FS_CompareIwds` finds on the search path once `FS_ConditionalRestart` reopened it.
pub fn held_checksums(home: &Home, fs_game: Option<&str>) -> Vec<i32> {
    let dirs = home.search(Game::Cod2, "main", fs_game);
    vcod_common::pk3::search_archives(&dirs, vcod_common::pk3::ArchiveKind::Iwd)
        .into_iter()
        .map(|p| p.checksum)
        .collect()
}

/// The systeminfo's `fs_game` as a directory beside `main`: `None` when
/// unset, `main` itself, or no path below the install.
pub fn fs_game(systeminfo: &str) -> Option<String> {
    let g = super::oob::info_value_for_key(systeminfo, "fs_game")?;
    safe_iwd_path(&format!("{g}/x.iwd"))
        .filter(|_| !g.eq_ignore_ascii_case("main"))
        .map(|_| g.to_string())
}

/// What a download step asks of the caller.
#[derive(Debug, PartialEq, Eq)]
pub enum DownloadEvent {
    /// A client command to queue (`download`, `nextdl`, `retransdl`,
    /// `stopdl`, `donedl`, `wwwdl ...`).
    Command(String),
    /// A file landed at this path; the caller adds it to its search path.
    Finished(PathBuf),
    /// A file could not be written and was passed over, as `CL_ParseDownload`
    /// does with `Could not create %s` (Mac 0x1d59c8): the join goes on
    /// without it.
    Skipped(String),
    /// The server refused, or the transfer failed or brought a file that
    /// is not the listed one; the message says why.
    /// Retail ends the connection with it (`Com_Error`).
    Failed(String),
}

/// The queue's words on 1.3.
pub struct Cod2Wire {
    list: Option<DownloadList>,
}

impl QueueWire for Cod2Wire {
    type Event = DownloadEvent;
    const PASSES_OVER: bool = true;

    fn say(&self, step: Step) -> Option<DownloadEvent> {
        Some(DownloadEvent::Command(match step {
            Step::Download(name) => format!("download {name}"),
            Step::Next(block) => format!("nextdl {block}"),
            Step::Retransmit(block) => format!("retransdl {block}"),
            Step::Stop => "stopdl".into(),
            Step::Done => "donedl".into(),
            Step::WwwAck => "wwwdl ack".into(),
            Step::WwwDone => "wwwdl done".into(),
            Step::WwwFail => "wwwdl fail".into(),
            Step::WwwChecksumFail => "wwwdl chkfail".into(),
            Step::WwwDisconnect => "wwwdl bbl8r".into(),
            Step::Landed(_, path, _) => return Some(DownloadEvent::Finished(path)),
            Step::PassedOver(why) => return Some(DownloadEvent::Skipped(why)),
            Step::Failed(why) => return Some(DownloadEvent::Failed(why)),
            // The caller sees [`Queue::is_disconnected`] with the queue done.
            Step::Flush | Step::Reconnect => return None,
        }))
    }

    fn dest(&self, root: &Path, wanted: &Wanted) -> Result<PathBuf, String> {
        let local = local_iwd_name(root, &wanted.remote, wanted.checksum.unwrap_or(0));
        match safe_iwd_path(&local) {
            Some(rel) => Ok(resolve_ci(root, &rel)),
            None => Err(format!("Could not create {local}")),
        }
    }

    /// The announced size is not held against the body: a repacked iwd keeps its checksum.
    fn fetch(&self, url: &str, current: &Current, server: Option<IpAddr>) -> anyhow::Result<Fetch> {
        let out = current.udp.spool.spool()?;
        Fetch::spawn(url, out, u64::from(MAX_DOWNLOAD_SIZE), server)
    }

    /// Retail renames it unchecked and never says `chkfail`; vcod keeps no file the server does
    /// not list, and tells it as CoD1's client does (cod15-protocol-diff.md 14.3).
    fn land(&self, current: Current) -> Result<(), BadFile> {
        let done = current
            .udp
            .spool
            .finish(current.wanted.checksum, self.list.as_ref());
        done.map_err(|e| BadFile {
            answer: match e.is::<WrongChecksum>() {
                true => Answer::ChecksumFail,
                false => Answer::Fail,
            },
            why: format!("{e:#}"),
        })
    }
}

/// The download queue after a gamestate (`CL_InitDownloads`): one file at a time, `donedl` once it
/// is empty. A www redirect goes over HTTP under [`Self::with_www`]; after `wwwdl fail` or
/// `chkfail` the server resends the gamestate: build a new queue on it.
pub struct Downloads(Queue<Cod2Wire>);

impl Deref for Downloads {
    type Target = Queue<Cod2Wire>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Downloads {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Downloads {
    /// The queue for `missing` (`<game>/<file>.iwd`), files landing under
    /// `root` (the homepath, `main/` and the mod directories inside it).
    pub fn new(root: &Path, systeminfo: &str, missing: Vec<String>) -> Self {
        let listed = referenced_iwds(systeminfo);
        let wanted = missing
            .into_iter()
            .map(|remote| {
                let stem = remote.strip_suffix(".iwd").unwrap_or(&remote);
                let checksum = listed
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(stem))
                    .map(|(_, s)| *s);
                Wanted {
                    remote,
                    checksum,
                    size: None,
                }
            })
            .collect();
        Downloads(Queue::new(Cod2Wire { list: None }, root, wanted, false))
    }

    /// [`Queue::server`].
    pub fn with_server(mut self, server: Option<IpAddr>) -> Self {
        self.0.server = server;
        self
    }

    /// [`Queue::budget`].
    pub fn with_budget(mut self, budget: DownloadBudget) -> Self {
        self.0.budget = budget;
        self
    }

    /// Where the files that land are put down.
    pub fn with_list(mut self, list: DownloadList) -> Self {
        self.0.wire.list = Some(list);
        self
    }

    /// Fetch a www redirect over HTTP (`cl_wwwDownload`).
    pub fn with_www(mut self, www: bool) -> Self {
        self.0.www = www;
        self
    }

    /// `CL_ParseDownload` for one message.
    pub fn on_message(&mut self, msg: &DownloadMsg) -> Vec<DownloadEvent> {
        match msg {
            DownloadMsg::Redirect { url, size, flags } => self.0.redirect(url, *size, *flags),
            DownloadMsg::Refused(reason) => self.0.refused(reason),
            DownloadMsg::Block { block, size, data } => self.0.block(*block, *size, data),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_iwds_skips_stock_svr_and_held_ones() {
        let si = "\\sv_referencedIwds\\1 2 3 4 \\sv_referencedIwdNames\\main/iw_15 main/zzz_a main/x_svr_y main/zzz_b";
        assert_eq!(missing_iwds(si, |s| s == 4), vec!["main/zzz_a.iwd"]);
        let si = "\\sv_referencedIwds\\1 1 2 \\sv_referencedIwdNames\\main/z main/z MAIN/Z";
        let one = missing_iwds(si, |_| false);
        assert_eq!(one, ["main/z.iwd"], "an iwd listed twice is one download");
        let none = missing_iwds(si, |s| s == 1);
        assert!(
            none.is_empty(),
            "the server sends the version it lists first"
        );
    }

    #[test]
    fn iwd_paths_take_mod_dirs_and_tilde_names_but_never_leave_home() {
        let tilde = format!("main/{}.iwd", "~".repeat(54));
        assert_eq!(
            safe_iwd_path(&tilde),
            Some(Path::new("main").join(format!("{}.iwd", "~".repeat(54))))
        );
        assert_eq!(
            safe_iwd_path("veteran/rt.iwd"),
            Some(Path::new("veteran").join("rt.iwd"))
        );
        assert_eq!(
            safe_iwd_path("mods/x/z_x.iwd"),
            Some(Path::new("mods").join("x").join("z_x.iwd"))
        );
        for bad in [
            "main/../x.iwd",
            "../main/x.iwd",
            "x.iwd",
            "mods//x.iwd",
            "mods/../x.iwd",
            "main\\x.iwd",
            "c:/x.iwd",
            "main/x.pk3",
            "/x.iwd",
            "main/.iwd/..",
            "main./x.iwd",
            "main /x.iwd",
            "main/nul.iwd",
        ] {
            assert_eq!(safe_iwd_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_already_on_disk_gets_the_checksum_suffix() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(local_iwd_name(dir.path(), "main/a.iwd", -2), "main/a.iwd");
        std::fs::create_dir(dir.path().join("main")).unwrap();
        std::fs::write(dir.path().join("main/a.iwd"), b"old").unwrap();
        assert_eq!(
            local_iwd_name(dir.path(), "main/a.iwd", -2),
            "main/a.fffffffe.iwd"
        );
    }

    #[test]
    fn fs_game_names_a_directory_below_the_install() {
        assert_eq!(fs_game("\\fs_game\\veteran"), Some("veteran".into()));
        assert_eq!(fs_game("\\fs_game\\mods/x"), Some("mods/x".into()));
        assert_eq!(fs_game("\\fs_game\\MAIN"), None);
        assert_eq!(fs_game("\\fs_game\\main."), None);
        assert_eq!(fs_game("\\fs_game\\"), None);
        assert_eq!(fs_game("\\fs_game\\../x"), None);
        assert_eq!(fs_game("\\sv_pure\\1"), None);
    }

    #[test]
    fn missing_iwds_keeps_mod_and_tilde_names() {
        let t = "~".repeat(54);
        let si = format!(
            "\\sv_referencedIwds\\7 8 9 \\sv_referencedIwdNames\\veteran/rt main/{t} main/iw_07"
        );
        assert_eq!(
            missing_iwds(&si, |_| false),
            vec!["veteran/rt.iwd".to_string(), format!("main/{t}.iwd")]
        );
    }

    fn iwd_sum(iwd: &[u8]) -> i32 {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("probe.iwd");
        std::fs::write(&p, iwd).unwrap();
        vcod_common::pak_checksum::pak_checksums(&p, 0)
            .unwrap()
            .checksum
    }

    fn block(block: i32, size: Option<i32>, data: &[u8]) -> DownloadMsg {
        DownloadMsg::Block {
            block,
            size,
            data: data.to_vec(),
        }
    }

    fn commands(evs: &[DownloadEvent]) -> Vec<&str> {
        evs.iter()
            .filter_map(|e| match e {
                DownloadEvent::Command(c) => Some(c.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_udp_transfer_lands_the_file_in_its_mod_dir_then_says_donedl() {
        let dir = tempfile::tempdir().unwrap();
        let iwd = vcod_common::testing::pk3_with(&[("maps/mp/mp_x.d3dbsp", b"IBSP")]);
        let sum = iwd_sum(&iwd);
        let si = format!("\\sv_referencedIwds\\{sum} \\sv_referencedIwdNames\\veteran/rt");
        let mut dls = Downloads::new(dir.path(), &si, missing_iwds(&si, |_| false));
        assert_eq!(commands(&dls.next_download()), ["download veteran/rt.iwd"]);
        let half = iwd.len() / 2;
        let evs = dls.on_message(&block(0, Some(iwd.len() as i32), &iwd[..half]));
        assert_eq!(commands(&evs), ["nextdl 0"]);
        let p = dls.progress().unwrap();
        assert_eq!((p.bytes, p.total), (half as u64, iwd.len() as u64));
        // A block past the one due asks for it again.
        assert_eq!(
            commands(&dls.on_message(&block(2, None, &[]))),
            ["retransdl 1"]
        );
        dls.on_message(&block(1, None, &iwd[half..]));
        let evs = dls.on_message(&block(2, None, &[]));
        assert_eq!(commands(&evs), ["nextdl 2", "donedl"]);
        let dest = dir.path().join("veteran/rt.iwd");
        assert!(evs.contains(&DownloadEvent::Finished(dest.clone())));
        assert_eq!(std::fs::read(dest).unwrap(), iwd);
        assert!(dls.is_done());
    }

    /// Each name is a server's, and `sv_referencedIwdNames` splits at any space.
    #[test]
    fn no_name_of_an_iwd_breaks_the_list_of_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::from(dir.path());
        let iwd = vcod_common::testing::pk3_with(&[("default_mp.cfg", b"x")]);
        // No file name on Windows holds the quote.
        let quote = if cfg!(windows) { '\'' } else { '"' };
        let names =
            format!("main/{quote}\u{e9}\u{9c} main/a\n1 main/b\u{85}2 main/c\u{a0}3 mods/\u{df}/d");
        let sums = vec![iwd_sum(&iwd).to_string(); 8].join(" ");
        let si = format!("\\sv_referencedIwds\\{sums}\\sv_referencedIwdNames\\{names}");
        let list = DownloadList::new(&home, None, "20261228-120000".into());
        let mut dls =
            Downloads::new(home.root(), &si, missing_iwds(&si, |_| false)).with_list(list);
        dls.next_download();
        while !dls.is_done() {
            dls.on_message(&block(0, Some(iwd.len() as i32), &iwd));
            dls.on_message(&block(1, None, &[]));
        }
        let text = std::fs::read_to_string(dir.path().join("main/vcod_downloads.txt")).unwrap();
        assert_eq!(text.lines().count(), 5, "{text}");
        let dirs = home.search(Game::Cod2, "main", Some("mods/\u{df}"));
        let fs = vcod_common::pk3::Pk3Fs::open_dirs(Game::Cod2, dirs, None, false).unwrap();
        assert_eq!((fs.paks().count(), fs.distrusted()), (5, 5), "{text}");
    }

    #[test]
    fn a_file_off_its_checksum_fails_and_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let si = "\\sv_referencedIwds\\1 2 \\sv_referencedIwdNames\\main/z main/y";
        let mut dls = Downloads::new(dir.path(), si, missing_iwds(si, |_| false));
        dls.next_download();
        let iwd = vcod_common::testing::pk3_bytes();
        dls.on_message(&block(0, Some(iwd.len() as i32), &iwd));
        let evs = dls.on_message(&block(1, None, &[]));
        assert_eq!(commands(&evs), ["nextdl 1"]);
        assert!(
            matches!(evs.last(), Some(DownloadEvent::Failed(w)) if w.contains("main/z.iwd")),
            "{evs:?}"
        );
        let left = std::fs::read_dir(dir.path().join("main")).unwrap();
        assert_eq!(left.count(), 0);
    }

    #[test]
    fn an_oversize_transfer_fails_and_an_abandoned_one_leaves_no_spool() {
        let si = "\\sv_referencedIwds\\1 \\sv_referencedIwdNames\\main/z";
        let empty = |d: &tempfile::TempDir| {
            std::fs::read_dir(d.path().join("main"))
                .unwrap()
                .next()
                .is_none()
        };
        for (announced, first) in [(4, 3), (MAX_DOWNLOAD_SIZE as i32 + 1, 3)] {
            let dir = tempfile::tempdir().unwrap();
            let mut dls = Downloads::new(dir.path(), si, missing_iwds(si, |_| false));
            dls.next_download();
            let mut evs = dls.on_message(&block(0, Some(announced), &vec![7; first]));
            if announced == 4 {
                assert_eq!(commands(&evs), ["nextdl 0"]);
                evs = dls.on_message(&block(1, None, &[7; 2]));
            }
            assert_eq!(commands(&evs), ["stopdl"]);
            assert!(
                matches!(evs.last(), Some(DownloadEvent::Failed(_))),
                "{evs:?}"
            );
            assert!(empty(&dir));
        }
        let dir = tempfile::tempdir().unwrap();
        let mut dls = Downloads::new(dir.path(), si, missing_iwds(si, |_| false));
        dls.next_download();
        dls.on_message(&block(0, Some(100), &[7; 50]));
        assert!(!empty(&dir));
        drop(dls);
        assert!(empty(&dir));
    }

    #[test]
    fn a_refusal_fails_and_an_unwritable_name_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let si = "\\sv_referencedIwds\\1 2 \\sv_referencedIwdNames\\main/../b main/z";
        let mut dls = Downloads::new(dir.path(), si, missing_iwds(si, |_| false));
        let evs = dls.next_download();
        assert!(matches!(&evs[0], DownloadEvent::Skipped(m) if m.contains("main/../b.iwd")));
        assert_eq!(commands(&evs), ["download main/z.iwd"]);
        let why = "EXE_AUTODL_FILENOTONSERVER\x15main/z.iwd";
        assert_eq!(
            dls.on_message(&DownloadMsg::Refused(why.into())),
            vec![DownloadEvent::Failed(why.into())]
        );
        assert!(!dir.path().join("main/z.iwd").exists());
    }

    #[test]
    fn a_redirect_without_www_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let si = "\\sv_referencedIwds\\1 \\sv_referencedIwdNames\\main/z";
        let mut dls = Downloads::new(dir.path(), si, missing_iwds(si, |_| false));
        dls.next_download();
        let evs = dls.on_message(&DownloadMsg::Redirect {
            url: "http://127.0.0.1:1/main/z.iwd".into(),
            size: 10,
            flags: 0,
        });
        assert_eq!(commands(&evs), ["wwwdl ack", "wwwdl fail"]);
        assert!(dls.next_download().is_empty(), "the gamestate comes first");
    }

    #[test]
    fn a_redirect_past_the_cap_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let si = "\\sv_referencedIwds\\1 \\sv_referencedIwdNames\\main/z";
        let mut dls = Downloads::new(dir.path(), si, missing_iwds(si, |_| false)).with_www(true);
        dls.next_download();
        let evs = dls.on_message(&DownloadMsg::Redirect {
            url: "http://127.0.0.1:1/main/z.iwd".into(),
            size: MAX_DOWNLOAD_SIZE as i32 + 1,
            flags: 0,
        });
        assert_eq!(commands(&evs), ["wwwdl ack", "wwwdl fail"]);
        assert!(dls.next_download().is_empty(), "the gamestate comes first");
    }

    /// `CL_WWWDownload`: the HTTP body lands the file, `wwwdl done`, then `donedl` for the empty
    /// queue. Flag 1 says `bbl8r` and nothing after; a file off its checksum says `chkfail`.
    #[test]
    fn a_www_redirect_fetches_over_http() {
        use std::io::{Read, Write};
        let iwd = vcod_common::testing::pk3_with(&[("maps/mp/mp_x.d3dbsp", b"IBSP")]);
        let sum = iwd_sum(&iwd);
        for (flags, listed, asked, answered) in [
            (0, sum, &["wwwdl ack"][..], &["wwwdl done", "donedl"][..]),
            (1, sum, &["wwwdl ack", "wwwdl bbl8r"], &[]),
            (0, 1, &["wwwdl ack"], &["wwwdl chkfail"]),
        ] {
            let case = format!("flags {flags}, checksum {listed}");
            let dir = tempfile::tempdir().unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let body = iwd.clone();
            let server = std::thread::spawn(move || {
                let (mut c, _) = listener.accept().unwrap();
                let mut req = [0u8; 1024];
                let n = c.read(&mut req).unwrap();
                let line = vcod_common::text::latin1(&req[..n])
                    .lines()
                    .next()
                    .unwrap()
                    .to_string();
                write!(
                    c,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                c.write_all(&body).unwrap();
                line
            });
            let si = format!("\\sv_referencedIwds\\{listed} \\sv_referencedIwdNames\\main/z");
            let mut dls = Downloads::new(dir.path(), &si, missing_iwds(&si, |_| false))
                .with_www(true)
                .with_server(Some([127, 0, 0, 1].into()));
            dls.next_download();
            let evs = dls.on_message(&DownloadMsg::Redirect {
                url: format!("http://127.0.0.1:{port}/main/z.iwd"),
                size: iwd.len() as i32,
                flags,
            });
            assert_eq!(commands(&evs), asked, "{case}");
            assert_eq!(server.join().unwrap(), "GET /main/z.iwd HTTP/1.0");
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let evs = loop {
                let evs = dls.poll();
                if !evs.is_empty() || std::time::Instant::now() > until {
                    break evs;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            assert_eq!(commands(&evs), answered, "{case}");
            let dest = dir.path().join("main/z.iwd");
            assert_eq!(dest.exists(), listed == sum, "{case}");
            if listed == sum {
                assert!(evs.contains(&DownloadEvent::Finished(dest.clone())));
                assert_eq!(std::fs::read(dest).unwrap(), iwd);
            } else {
                // The file again, on the gamestate the server answers with.
                assert_eq!(commands(&dls.on_gamestate()), ["download main/z.iwd"]);
            }
        }
    }

    /// The wire's block number is 16 bits; the ack carries the full number.
    #[test]
    fn blocks_count_on_past_16_bits() {
        let si = "\\sv_referencedIwds\\1 \\sv_referencedIwdNames\\main/z";
        for due in [32767, 65534, 65535] {
            let dir = tempfile::tempdir().unwrap();
            let mut dls = Downloads::new(dir.path(), si, missing_iwds(si, |_| false));
            dls.next_download();
            let udp = &mut dls.current_mut().unwrap().udp;
            (udp.block, udp.size) = (due, 100);
            for n in [due, due + 1] {
                let mut w = MsgWriter::new();
                block(n, None, b"abc").write(&mut w);
                let mut r = MsgReader::from_plain(w.into_ops()[1..].to_vec());
                let m = DownloadMsg::read(&mut r, dls.block_due());
                assert_eq!(commands(&dls.on_message(&m)), [format!("nextdl {n}")]);
            }
        }
    }

    #[test]
    fn download_messages_read_back_as_written() {
        for m in [
            DownloadMsg::Redirect {
                url: "http://x/main/a.iwd".into(),
                size: 77,
                flags: 1,
            },
            DownloadMsg::Refused("EXE_AUTODL_FILENOTONSERVER\x15main/a.iwd".into()),
            DownloadMsg::Block {
                block: 0,
                size: Some(3),
                data: vec![1, 2, 3],
            },
            DownloadMsg::Block {
                block: 4,
                size: None,
                data: Vec::new(),
            },
        ] {
            let mut w = MsgWriter::new();
            m.write(&mut w);
            let mut r = MsgReader::from_plain(w.into_ops());
            assert_eq!(r.read_byte(), Svc::Download as u8);
            assert_eq!(DownloadMsg::read(&mut r, 0), m);
        }
    }
}
