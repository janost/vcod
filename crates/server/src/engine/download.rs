//! Serving a file to a client, as the three games' `SV_WriteDownloadToClient`
//! do alike (cod_lnxded 0x8086290, cod2_lnxded 0x808fdc2, cod4_lnxded
//! 0x816f774): 0x800-byte blocks in an 8-block window resent after 1000 ms
//! without an ack, `nextdl`, `retransdl`, and `wwwdl` after a redirect
//! (`SV_WWWDownload`, UO 0x808c298, CoD2 0x808f97c, CoD4 0x8170ffa). A game's
//! first write for a name (refusals, redirect, their order) is its own.

use std::io::{Read, Seek, SeekFrom};
use std::marker::PhantomData;
use std::path::Path;

use vcod_common::net::codec::MsgWriter;
use vcod_common::net::download::DownloadMsg;

/// All three servers read their blocks 0x800 bytes at a time.
pub const BLOCK: usize = 2048;
/// Blocks in flight before an ack (CoD4's `cmp 7`s at 0x816f8e7).
const WINDOW: u32 = 8;
/// Unacked blocks go again after this long (CoD2 `< 0x3e9`, CoD4 `cmp 0x3e8`
/// at 0x816fb5f).
const RETRANSMIT_MS: i32 = 1000;

/// What the engine asks of a game: its `svc_download`'s shape and its `wwwdl`
/// drop reasons.
pub trait DownloadWire {
    /// The drop for a `wwwdl` before the redirect, before the ack, or unknown.
    const UNEXPECTED: &'static str;
    /// The drop for `wwwdl bbl8r`.
    const DISCONNECTED: &'static str;
    /// `wwwdl done`, `fail` and `chkfail` clear the redirect mark too (CoD4
    /// 0x817110a, 0x8171184); CoD1 and CoD2 keep it until blocks start.
    const END_CLEARS_REDIRECT: bool = false;
    /// The redirect goes ahead of the refusals, and a failed www transfer's blocks start at once
    /// (CoD2 0x808fdc2); CoD4 lets a message go by first (0x816fc72).
    const REDIRECT_FIRST: bool = false;
    /// `svc_download`, and whether a block's number is a long.
    const OP: u8;
    const LONG_BLOCK: bool = false;
    /// A message's text as the game's `MSG_WriteString` sends it.
    fn text(s: String) -> String {
        s
    }

    /// The refusal, `<key>\x15<name>`.
    fn write_refusal(w: &mut MsgWriter, key: &str, name: &str) {
        let text = Self::text(format!("{key}\x15{name}"));
        DownloadMsg::Refused(text).write(w, Self::OP, Self::LONG_BLOCK);
    }
    /// The www redirect to `<sv_wwwBaseURL>/<name>` (UO 0x808c559, CoD2 0x808fc0c, CoD4 0x816f674).
    fn write_redirect(w: &mut MsgWriter, base: &str, name: &str, size: i32, disconnected: bool) {
        let url = Self::text(format!("{base}/{name}"));
        let flags = i32::from(disconnected);
        DownloadMsg::Redirect { url, size, flags }.write(w, Self::OP, Self::LONG_BLOCK);
    }
}

trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}

/// A file a transfer serves: its length and the open handle each 0x800-byte
/// block is read from as it goes out. The block past the last byte is the empty
/// one that ends a transfer.
pub struct DownloadFile {
    src: Box<dyn Source>,
    len: u64,
}

impl DownloadFile {
    /// The regular file at `path`; `None` when it does not open, or when it
    /// is past the `i32` size block 0 and a redirect carry.
    pub fn open(path: &Path) -> Option<Self> {
        let file = std::fs::File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        (meta.is_file() && meta.len() <= i32::MAX as u64).then(|| DownloadFile {
            src: Box::new(file),
            len: meta.len(),
        })
    }

    #[cfg(test)]
    pub fn from_reader(src: impl Read + Seek + Send + 'static, len: u64) -> Self {
        DownloadFile {
            src: Box::new(src),
            len,
        }
    }

    #[cfg(test)]
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let len = bytes.len() as u64;
        Self::from_reader(std::io::Cursor::new(bytes), len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The size block 0 and a redirect carry.
    pub fn size(&self) -> i32 {
        self.len as i32
    }

    /// Blocks in the transfer, the empty end block included.
    pub fn blocks(&self) -> u32 {
        self.len.div_ceil(BLOCK as u64) as u32 + 1
    }

    /// Block `i` is the empty one past the last byte.
    pub fn is_end(&self, i: u32) -> bool {
        u64::from(i) * BLOCK as u64 >= self.len
    }

    /// Block `i`'s bytes off the handle; an error when the file came up
    /// short of its length.
    pub fn read_block(&mut self, i: u32) -> std::io::Result<Vec<u8>> {
        let start = (u64::from(i) * BLOCK as u64).min(self.len);
        let mut buf = vec![0; (self.len - start).min(BLOCK as u64) as usize];
        if !buf.is_empty() {
            self.src.seek(SeekFrom::Start(start))?;
            self.src.read_exact(&mut buf)?;
        }
        Ok(buf)
    }
}

/// What a `nextdl` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextDl {
    Acked,
    /// The empty end block was acked; the transfer is over.
    Completed,
    /// Any block but the one due, which retail drops as `broken download`.
    Broken,
}

/// The window over an open file: `downloadClientBlock`,
/// `downloadCurrentBlock`, `downloadSendTime`.
#[derive(Default)]
pub struct Transfer {
    /// `None` until the game opens it.
    file: Option<DownloadFile>,
    /// The next block the client has to ack.
    acked: u32,
    /// The next block to put on the wire.
    current: u32,
    /// The server clock of the last send or ack.
    send_time: i32,
}

impl Transfer {
    pub fn file(&self) -> Option<&DownloadFile> {
        self.file.as_ref()
    }

    /// Blocks from 0 out of `file`.
    pub fn start(&mut self, file: DownloadFile) {
        self.file = Some(file);
        self.acked = 0;
        self.current = 0;
    }

    /// The file closed; the counters stay until the next [`Self::start`].
    pub fn close(&mut self) {
        self.file = None;
    }

    /// Up to `budget` blocks inside the window, the window again from the
    /// acked block once it sat a second unacked. Nothing without a file; an
    /// error when the file failed a read.
    pub fn write<G: DownloadWire>(
        &mut self,
        w: &mut MsgWriter,
        now_ms: i32,
        budget: u32,
    ) -> std::io::Result<()> {
        let Some(file) = self.file.as_mut() else {
            return Ok(());
        };
        let window = (self.acked + WINDOW).min(file.blocks());
        for _ in 0..budget {
            if self.acked == window {
                break;
            }
            if self.current == window {
                if now_ms.wrapping_sub(self.send_time) <= RETRANSMIT_MS {
                    break;
                }
                self.current = self.acked;
            }
            let data = file.read_block(self.current)?;
            let block = self.current as i32;
            let size = (self.current == 0).then(|| file.size());
            DownloadMsg::Block { block, size, data }.write(w, G::OP, G::LONG_BLOCK);
            self.current += 1;
            self.send_time = now_ms;
        }
        Ok(())
    }

    /// `SV_NextDownload_f` for `nextdl <block>`. With no file open the due
    /// block still moves on, as CoD2's and CoD4's do.
    pub fn next_dl(&mut self, block: i32, now_ms: i32) -> NextDl {
        if block != self.acked as i32 {
            return NextDl::Broken;
        }
        if self.file.as_ref().is_some_and(|f| f.is_end(self.acked)) {
            return NextDl::Completed;
        }
        self.acked += 1;
        self.send_time = now_ms;
        NextDl::Acked
    }

    /// `SV_RetransmitDownload_f` for `retransdl <block>`: start over from
    /// the block due.
    pub fn retransmit(&mut self, block: i32) {
        if block == self.acked as i32 {
            self.current = self.acked;
        }
    }
}

/// One client's www state (UO client +0x10c08, CoD2 +0x20e0c, CoD4
/// +0x21448, each with the next two words). Retail keeps it on the client,
/// across transfers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WwwState {
    /// A redirect went out; `wwwdl` is refused before one.
    pub redirected: bool,
    /// `wwwdl ack` came back: nothing more is written for the transfer.
    pub acked: bool,
    /// The last www transfer failed (`wwwdl fail`, `chkfail`): the next one
    /// goes over UDP, or on UO waits a message.
    pub fallback: bool,
}

/// What a `wwwdl` subcommand does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WwwReply {
    /// Nothing more to do.
    None,
    /// The transfer is over; close it.
    Close,
    /// Close it and resend the gamestate (`fail`, `chkfail`).
    CloseAndGamestate,
    /// Drop the client with this reason.
    Drop(&'static str),
}

/// `SV_WWWDownload`: any subcommand before a redirect, an unknown one, or
/// anything but `ack` and `bbl8r` before the ack drops the client. `client`
/// and `download` name them in the log.
pub fn wwwdl<G: DownloadWire>(
    state: &mut WwwState,
    sub: &str,
    client: &str,
    download: &str,
) -> WwwReply {
    if !state.redirected {
        log::warn!("SV_WWWDownload: unexpected wwwdl '{sub}' for client '{client}'");
        return WwwReply::Drop(G::UNEXPECTED);
    }
    let is = |s: &str| sub.eq_ignore_ascii_case(s);
    if is("ack") {
        if state.acked {
            log::debug!("WARNING: dupe wwwdl ack from client '{client}'");
        }
        state.acked = true;
        return WwwReply::None;
    }
    if is("bbl8r") {
        return WwwReply::Drop(G::DISCONNECTED);
    }
    if !state.acked {
        log::warn!("SV_WWWDownload: unexpected wwwdl '{sub}' for client '{client}'");
        return WwwReply::Drop(G::UNEXPECTED);
    }
    let failed = if is("done") {
        false
    } else if is("chkfail") {
        log::warn!(
            "WARNING: client '{client}' reports that the redirect download for '{download}' \
             had wrong checksum.\n         you should check your download redirect configuration."
        );
        true
    } else if is("fail") {
        true
    } else {
        log::warn!("SV_WWWDownload: unknown wwwdl subcommand '{sub}' for client '{client}'");
        return WwwReply::Drop(G::UNEXPECTED);
    };
    state.acked = false;
    if G::END_CLEARS_REDIRECT {
        state.redirected = false;
    }
    if failed {
        state.fallback = true;
        WwwReply::CloseAndGamestate
    } else {
        WwwReply::Close
    }
}

/// What a CoD2 or CoD4 `wwwdl` asks of the server once [`Download::wwwdl`]
/// closed what it ends.
#[derive(Debug, PartialEq, Eq)]
pub enum Www {
    None,
    /// `fail` / `chkfail`: the gamestate again.
    Gamestate,
    Drop(&'static str),
}

/// One CoD2 or CoD4 client's transfer, kept on the client (CoD2 +0x20c68 ..
/// +0x20e14, CoD4 +0x212a0 .. +0x21450).
pub struct Download<G> {
    /// `downloadName`; empty when none.
    pub name: String,
    pub(crate) transfer: Transfer,
    pub(crate) www: WwwState,
    game: PhantomData<fn() -> G>,
}

impl<G> Default for Download<G> {
    fn default() -> Self {
        Download {
            name: String::new(),
            transfer: Transfer::default(),
            www: WwwState::default(),
            game: PhantomData,
        }
    }
}

impl<G: DownloadWire> Download<G> {
    pub fn active(&self) -> bool {
        !self.name.is_empty()
    }

    /// `SV_CloseDownload`.
    pub fn close(&mut self) {
        self.name.clear();
        self.transfer.close();
    }

    /// `download <name>`: the old transfer closed, the name kept to 63
    /// characters.
    pub fn begin(&mut self, name: &str) {
        self.close();
        self.name = name.chars().take(63).collect();
    }

    /// `nextdl <n>`. False for any block but the one due: the caller drops
    /// the client with `broken download`.
    pub fn next_dl(&mut self, block: i32, svs_ms: i32) -> bool {
        match self.transfer.next_dl(block, svs_ms) {
            NextDl::Broken => return false,
            NextDl::Completed => {
                log::info!("clientDownload: file {:?} completed", self.name);
                self.close();
            }
            NextDl::Acked => {}
        }
        true
    }

    /// `wwwdl <sub>` from the client named `client`.
    pub fn wwwdl(&mut self, sub: &str, client: &str) -> Www {
        match wwwdl::<G>(&mut self.www, sub, client, &self.name) {
            WwwReply::None => Www::None,
            WwwReply::Close => {
                self.close();
                Www::None
            }
            WwwReply::CloseAndGamestate => {
                self.close();
                Www::Gamestate
            }
            WwwReply::Drop(why) => Www::Drop(why),
        }
    }

    /// `SV_WriteDownloadToClient` (CoD2 0x808fdc2, CoD4 0x816f774): a refusal or, with both sides
    /// for it, the www redirect, else up to `budget` blocks inside the window. `open` opens a
    /// file, `None` when there is none to serve.
    pub fn write(
        &mut self,
        w: &mut MsgWriter,
        svs_ms: i32,
        budget: u32,
        cvars: &DownloadCvars,
        wants_www: bool,
        open: &dyn Fn(&str) -> Option<DownloadFile>,
    ) {
        if !self.active() || self.www.acked {
            return;
        }
        if self.transfer.file().is_none() {
            let www = cvars.www && wants_www;
            if G::REDIRECT_FIRST {
                // Only when the file opens. No stock iwd is vcod's.
                if www
                    && !std::mem::take(&mut self.www.fallback)
                    && !stock_iwd(&self.name)
                    && let Some(file) = open(&self.name)
                {
                    return self.redirect(w, cvars, &file);
                }
                self.www.redirected = false;
            }
            let Some(file) = self.open_checked(w, cvars, open) else {
                return;
            };
            let skips = !G::REDIRECT_FIRST && www;
            if skips && !std::mem::take(&mut self.www.fallback) {
                return self.redirect(w, cvars, &file);
            }
            log::debug!("clientDownload: beginning {:?}", self.name);
            self.www.redirected = false;
            self.transfer.start(file);
            if skips {
                return;
            }
        }
        // A failed read closes the transfer.
        if let Err(e) = self.transfer.write::<G>(w, svs_ms, budget) {
            log::warn!("clientDownload: {:?} read failed: {e}", self.name);
            self.close();
        }
    }

    /// The refusals both games test on a first write, in this order: `sv_allowDownload` off
    /// (`_PURE` with `sv_pure`), a stock iwd, a file that does not open or is empty. `None`
    /// with the refusal written and the name cleared.
    fn open_checked(
        &mut self,
        w: &mut MsgWriter,
        cvars: &DownloadCvars,
        open: &dyn Fn(&str) -> Option<DownloadFile>,
    ) -> Option<DownloadFile> {
        let key = if !cvars.allow {
            log::debug!("clientDownload: {:?} download disabled", self.name);
            if cvars.pure {
                "EXE_AUTODL_SERVERDISABLED_PURE"
            } else {
                "EXE_AUTODL_SERVERDISABLED"
            }
        } else if stock_iwd(&self.name) {
            log::debug!(
                "clientDownload: {:?} cannot download IW iwd files",
                self.name
            );
            "EXE_CANTAUTODLGAMEPAK"
        } else if let Some(file) = open(&self.name).filter(|f| !f.is_empty()) {
            return Some(file);
        } else {
            log::debug!("clientDownload: {:?} file not found on server", self.name);
            "EXE_AUTODL_FILENOTONSERVER"
        };
        G::write_refusal(w, key, &self.name);
        self.name.clear();
        None
    }

    /// `SV_WWWRedirectClient` (CoD2 0x808fc0c, CoD4 0x816f674):
    /// `<sv_wwwBaseURL>/<name>`, `file`'s size and the disconnected flag,
    /// then the name cleared.
    fn redirect(&mut self, w: &mut MsgWriter, cvars: &DownloadCvars, file: &DownloadFile) {
        log::debug!("Redirecting client to {}/{}", cvars.www_base_url, self.name);
        self.www.redirected = true;
        let (base, disconnected) = (&cvars.www_base_url, cvars.www_disconnected);
        G::write_redirect(w, base, &self.name, file.size(), disconnected);
        self.name.clear();
    }
}

/// Whether `name` opens a stock iwd. Retail's own `FS_iwIwd` test gets the `.iwd` too and lets
/// `main/iw_00.iwd` pass (cod2-protocol.md 11.5).
fn stock_iwd(name: &str) -> bool {
    let rel = vcod_common::game_dir::confined_rel_path(name.trim_start_matches(['/', '\\']));
    rel.is_some_and(|rel| {
        let name = rel.to_string_lossy().to_ascii_lowercase();
        vcod_common::pk3::is_stock_iwd(name.strip_suffix(".iwd").unwrap_or(&name))
    })
}

/// The dvars CoD2's and CoD4's `SV_WriteDownloadToClient` read (CoD4
/// 0x8173319, 0x81738c9..0x817393a).
#[derive(Clone, Debug, Default)]
pub struct DownloadCvars {
    /// `sv_allowDownload`.
    pub allow: bool,
    /// `sv_pure`: the refusal's `_PURE` key.
    pub pure: bool,
    /// `sv_wwwDownload`.
    pub www: bool,
    pub www_base_url: String,
    pub www_disconnected: bool,
}

/// The blocks a message: the rate over one snapshot interval in 2 KiB units,
/// rounded up past a whole one; 1 at rate 0 (CoD1 0x8086290, CoD2 0x808fdc2,
/// CoD4 0x816fa21..0x816fa93).
pub fn blocks_per_message(rate: i32, snapshot_msec: i32) -> u32 {
    if rate == 0 {
        return 1;
    }
    ((rate * snapshot_msec / 1000 + 0x800) >> 11).max(1) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::msg::MsgReader;

    struct Plain;

    impl DownloadWire for Plain {
        const UNEXPECTED: &'static str = "unexpected";
        const DISCONNECTED: &'static str = "disconnected";
        const OP: u8 = 5;
    }

    fn blocks(w: MsgWriter) -> Vec<i32> {
        let mut r = MsgReader::from_plain(w.into_ops());
        let mut out = Vec::new();
        while r.read_byte() == Plain::OP && !r.is_overflowed() {
            let block = i32::from(r.read_short());
            match DownloadMsg::read(&mut r, block, false) {
                DownloadMsg::Block { block, .. } => out.push(block),
                m => panic!("{m:?}"),
            }
        }
        out
    }

    fn started(len: usize) -> Transfer {
        let mut t = Transfer::default();
        t.start(DownloadFile::from_bytes(vec![0; len]));
        t
    }

    #[test]
    fn the_window_waits_for_acks_and_retransmits_after_a_second() {
        let mut t = started(20 * BLOCK);
        let mut w = MsgWriter::new();
        t.write::<Plain>(&mut w, 0, 20).unwrap();
        assert_eq!(blocks(w).len(), 8, "one window");
        let mut w = MsgWriter::new();
        t.write::<Plain>(&mut w, 1000, 20).unwrap();
        assert!(blocks(w).is_empty(), "nothing acked yet");
        let mut w = MsgWriter::new();
        t.write::<Plain>(&mut w, 1001, 2).unwrap();
        assert_eq!(blocks(w), [0, 1]);
        assert_eq!(t.next_dl(5, 1001), NextDl::Broken, "out of order");
        t.retransmit(0);
        let mut w = MsgWriter::new();
        t.write::<Plain>(&mut w, 1002, 1).unwrap();
        assert_eq!(blocks(w), [0], "retransdl rewinds to the due block");
    }

    #[test]
    fn the_resend_clock_wraps() {
        let mut t = started(20 * BLOCK);
        let t0 = i32::MAX - 100;
        t.write::<Plain>(&mut MsgWriter::new(), t0, 20).unwrap();
        let mut w = MsgWriter::new();
        t.write::<Plain>(&mut w, t0.wrapping_add(1500), 2).unwrap();
        assert_eq!(blocks(w), [0, 1]);
    }

    #[test]
    fn a_file_opens_by_length_and_a_short_one_fails_its_read() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let path = dir.join("f.pk3");
        let bytes: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        assert!(DownloadFile::open(&dir).is_none(), "a directory");
        let mut f = DownloadFile::open(&path).unwrap();
        assert_eq!((f.size(), f.blocks()), (5000, 4));
        assert!(!f.is_end(2) && f.is_end(3));
        assert_eq!(f.read_block(2).unwrap(), bytes[2 * BLOCK..]);
        assert!(f.read_block(3).unwrap().is_empty());
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(3000)
            .unwrap();
        assert_eq!(f.read_block(0).unwrap(), bytes[..BLOCK]);
        assert!(f.read_block(1).is_err(), "cut short after the open");
        // Sparse: past 2 GiB the size no longer fits block 0's `i32`.
        let big = std::fs::File::create(dir.join("big.pk3")).unwrap();
        big.set_len(i32::MAX as u64).unwrap();
        assert!(DownloadFile::open(&dir.join("big.pk3")).is_some());
        big.set_len(i32::MAX as u64 + 1).unwrap();
        assert!(DownloadFile::open(&dir.join("big.pk3")).is_none());
    }

    #[test]
    fn wwwdl_out_of_turn_drops_the_client() {
        let unexpected = WwwReply::Drop(Plain::UNEXPECTED);
        let mut state = WwwState::default();
        let www = |state: &mut WwwState, sub| wwwdl::<Plain>(state, sub, "c", "f");
        assert_eq!(www(&mut state, "ack"), unexpected, "no redirect yet");
        state.redirected = true;
        assert_eq!(www(&mut state, "done"), unexpected, "before the ack");
        assert_eq!(
            www(&mut state, "bbl8r"),
            WwwReply::Drop(Plain::DISCONNECTED)
        );
        state.acked = true;
        assert_eq!(www(&mut state, "what"), unexpected, "unknown");
        assert_eq!(www(&mut state, "ACK"), WwwReply::None);
        assert_eq!(www(&mut state, "chkfail"), WwwReply::CloseAndGamestate);
        assert!(state.fallback && !state.acked && state.redirected);
    }

    #[test]
    fn blocks_per_message_rounds_past_a_whole_block() {
        assert_eq!(blocks_per_message(25000, 50), 1);
        assert_eq!(blocks_per_message(90000, 33), 2);
        assert_eq!(blocks_per_message(99999, 50), 3);
        assert_eq!(blocks_per_message(0, 50), 1);
    }
}
