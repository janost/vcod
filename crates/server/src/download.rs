//! CoD1's first write of a download, `SV_WriteDownloadToClient` (0x8086290;
//! cod11-server-handshake.md, "Serving a download"), and on protocols 6 and 22
//! the www redirect (cod15-protocol-diff.md 14). The window and the `nextdl`,
//! `retransdl` and `wwwdl` handlers are `crate::engine::download`'s.

use vcod_common::net::msg::MsgWriter;

pub use crate::engine::download::DownloadFile;
use crate::engine::download::DownloadWire;
use crate::server::Cod1Game;

/// One client's transfer.
pub type Download = crate::engine::download::Download<Cod1Game>;

/// CoD1's `svc_download` and its `wwwdl` drops (UO 0x808c298; 1.5b has the
/// same strings).
impl DownloadWire for Cod1Game {
    const UNEXPECTED: &'static str = "GMI_EXE_UNEXPECTEDWWWDOWLOADMESSAGE";
    const DISCONNECTED: &'static str = "GMI_EXE_DOWNLOADDISCONNECTED";
    const OP: u8 = vcod_common::net::msg::SVC_DOWNLOAD;

    fn text(s: String) -> String {
        vcod_common::net::codec::wire_string(&s).into_owned()
    }
}

/// `sv_wwwDownload` on, for a protocol that has the redirect: where the
/// paks are (`sv_wwwBaseURL`) and whether the client fetches them off the
/// server (`sv_wwwDlDisconnected`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WwwConfig {
    pub base_url: String,
    pub disconnected: bool,
    /// The request after a failed www transfer goes over UDP (1.5b). UO's
    /// server clears the flag on the next message and redirects again on
    /// the one after (cod15-protocol-diff.md 14).
    pub udp_fallback: bool,
}

impl Download {
    /// `SV_WriteDownloadToClient`: a refusal, or up to `budget` blocks inside the send window, or
    /// with `www` the redirect on every message until `wwwdl ack`. After a failed www transfer
    /// 1.5b sends the blocks, UO the redirect again (cod15-protocol-diff.md 14).
    pub fn write_cod1(
        &mut self,
        w: &mut MsgWriter,
        now_ms: i32,
        budget: u32,
        open: impl Fn(&str) -> Result<DownloadFile, &'static str>,
        www: Option<&WwwConfig>,
        wants_www: bool,
    ) {
        if !self.active() || self.www.acked {
            return;
        }
        if self.transfer.file().is_none() {
            match open(&self.name) {
                Ok(file) => self.transfer.start(file),
                Err(key) => {
                    log::debug!("clientDownload: {:?} refused: {key}", self.name);
                    Cod1Game::write_refusal(w, key, &self.name);
                    return self.close();
                }
            }
        }
        if !self.streaming {
            if let Some(www) = www.filter(|_| wants_www) {
                if !std::mem::take(&mut self.www.fallback) {
                    if !self.www.redirected {
                        log::debug!("Redirecting client to {}/{}", www.base_url, self.name);
                    }
                    self.www.redirected = true;
                    let size = self.transfer.file().map_or(0, DownloadFile::size);
                    let (base, name) = (&www.base_url, &self.name);
                    return Cod1Game::write_redirect(w, base, name, size, www.disconnected);
                }
                if !www.udp_fallback {
                    return;
                }
            }
            log::debug!("clientDownload: beginning {:?}", self.name);
            self.www.redirected = false;
            self.streaming = true;
        }
        self.write_blocks(w, now_ms, budget);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::download::{BLOCK, Www, WwwState, refusal};
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vcod_common::net::huffman::Huffman;
    use vcod_common::net::msg::{MsgReader, SVC_DOWNLOAD};

    fn asked(name: &str) -> Download {
        let mut dl = Download::default();
        dl.begin(name);
        dl
    }

    /// A write with no www redirect; whether the transfer goes on.
    fn udp(
        dl: &mut Download,
        w: &mut MsgWriter,
        now: i32,
        budget: u32,
        open: impl Fn(&str) -> Result<DownloadFile, &'static str>,
    ) -> bool {
        dl.write_cod1(w, now, budget, open, None, false);
        dl.active()
    }

    /// A write with the redirect on.
    fn write(dl: &mut Download, w: &mut MsgWriter, now: i32, cfg: &WwwConfig, wants: bool) {
        let open = |_: &str| Ok(DownloadFile::from_bytes(vec![1; 10]));
        dl.write_cod1(w, now, 4, open, Some(cfg), wants);
    }

    /// A client whose redirect was acknowledged.
    fn redirected(name: &str) -> Download {
        let mut dl = asked(name);
        (dl.www.redirected, dl.www.acked) = (true, true);
        dl
    }

    /// The blocks one write put out, as `(block, size, bytes)`.
    fn blocks(ops: &[u8], huff: &Huffman) -> Vec<(i16, i32, Vec<u8>)> {
        let mut r = MsgReader::new(ops, huff);
        let mut out = Vec::new();
        while r.read_byte() == SVC_DOWNLOAD && !r.is_overflowed() {
            let n = r.read_short();
            let size = if n == 0 { r.read_long() } else { 0 };
            if size < 0 {
                out.push((n, size, r.read_string().into_bytes()));
                break;
            }
            let len = r.read_short();
            out.push((n, size, (0..len).map(|_| r.read_byte()).collect()));
        }
        out
    }

    #[test]
    fn a_file_goes_out_in_blocks_then_an_empty_one() {
        let huff = Huffman::new();
        let file: Vec<u8> = (0..5000).map(|i| i as u8).collect();
        let mut dl = asked("main/foo.pk3");
        let mut w = MsgWriter::new();
        assert!(udp(&mut dl, &mut w, 0, 8, |_| Ok(
            DownloadFile::from_bytes(file.clone())
        )));
        let got = blocks(&w.finish(&huff), &huff);
        assert_eq!(got.len(), 4);
        assert_eq!((got[0].0, got[0].1, got[0].2.len()), (0, 5000, BLOCK));
        assert_eq!(got[2].2.len(), 5000 - 2 * BLOCK);
        assert!(got[3].2.is_empty(), "the end block");
        let joined: Vec<u8> = got.iter().flat_map(|b| b.2.clone()).collect();
        assert_eq!(joined, file);
        for n in 0..3 {
            assert!(dl.next_dl(n, 10) && dl.active());
        }
        assert!(dl.next_dl(3, 10) && !dl.active(), "completed");
    }

    /// A source that counts the bytes read off it.
    struct Counting(
        std::io::Cursor<std::sync::Arc<[u8]>>,
        std::sync::Arc<AtomicUsize>,
    );

    impl Read for Counting {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }

    impl Seek for Counting {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(pos)
        }
    }

    /// A repeated `download` costs a block a message, and a full window waits
    /// without reading.
    #[test]
    fn a_transfer_reads_only_the_blocks_it_sends() {
        let huff = Huffman::new();
        let bytes: std::sync::Arc<[u8]> = vec![7u8; 1 << 20].into();
        let read = std::sync::Arc::new(AtomicUsize::new(0));
        let open = |_: &str| {
            let src = Counting(std::io::Cursor::new(bytes.clone()), read.clone());
            Ok(DownloadFile::from_reader(src, bytes.len() as u64))
        };
        for n in 0..100 {
            let mut dl = asked("main/big.pk3");
            let mut w = MsgWriter::new();
            assert!(udp(&mut dl, &mut w, n * 50, 1, open));
            assert_eq!(blocks(&w.finish(&huff), &huff).len(), 1);
        }
        assert_eq!(read.swap(0, Ordering::Relaxed), 100 * BLOCK);
        let mut dl = asked("main/big.pk3");
        for now in [0, 50, 100] {
            let mut w = MsgWriter::new();
            assert!(udp(&mut dl, &mut w, now, 20, open));
        }
        assert_eq!(read.load(Ordering::Relaxed), 8 * BLOCK, "one window");
    }

    #[test]
    fn a_refusal_names_the_file() {
        let huff = Huffman::new();
        let mut dl = asked("main/zzz_map.pk3");
        let mut w = MsgWriter::new();
        assert!(!udp(&mut dl, &mut w, 0, 1, |_| Err(refusal::NOT_FOUND)));
        let got = blocks(&w.finish(&huff), &huff);
        assert_eq!(got[0].1, -1);
        assert_eq!(got[0].2, b"EXE_AUTODL_FILENOTONSERVER\x15main/zzz_map.pk3");
    }

    fn www(disconnected: bool) -> WwwConfig {
        WwwConfig {
            base_url: "http://127.0.0.1:31072".into(),
            disconnected,
            udp_fallback: true,
        }
    }

    /// cod15-protocol-diff.md 14: each fixture is the message's reliable
    /// acknowledge, then its Huffman block.
    #[test]
    fn the_redirect_is_retails_byte_for_byte() {
        let huff = Huffman::new();
        for (file, disconnected) in [
            ("net/www-redirect-uo.bin", false),
            ("net/www-redirect-uo-discon.bin", true),
            ("net/www-redirect-1.5.bin", false),
        ] {
            let retail = vcod_common::testing::fixture(file);
            let mut dl = asked("main/nsf_mp_j5outpost.pk3");
            let mut w = MsgWriter::new();
            let open = |_: &str| Ok(DownloadFile::from_bytes(vec![0; 953499]));
            dl.write_cod1(&mut w, 0, 4, open, Some(&www(disconnected)), true);
            w.write_byte(vcod_common::net::msg::SVC_EOF);
            assert_eq!(w.finish(&huff), retail[4..], "{file}");
            assert!(dl.active() && dl.www.redirected && !dl.www.acked);
        }
    }

    #[test]
    fn the_redirect_repeats_until_the_ack_and_then_nothing_goes_out() {
        let huff = Huffman::new();
        let cfg = www(false);
        let mut dl = asked("main/foo.pk3");
        for _ in 0..2 {
            let mut w = MsgWriter::new();
            write(&mut dl, &mut w, 0, &cfg, true);
            let mut r = MsgReader::new(&w.finish(&huff), &huff);
            assert_eq!((r.read_byte(), r.read_short()), (SVC_DOWNLOAD, -1));
            assert_eq!(r.read_string(), "http://127.0.0.1:31072/main/foo.pk3");
            assert_eq!((r.read_long(), r.read_long()), (10, 0));
        }
        assert_eq!(dl.wwwdl("ACK", "vcod"), Www::None);
        let mut w = MsgWriter::new();
        write(&mut dl, &mut w, 0, &cfg, true);
        assert!(dl.active());
        assert_eq!(w.bits_written(), 0);
        assert_eq!(dl.wwwdl("done", "vcod"), Www::None);
        assert!(!dl.active() && !dl.www.acked && !dl.www.fallback);
    }

    #[test]
    fn a_client_without_cl_wwwdownload_or_after_a_failure_gets_blocks() {
        let huff = Huffman::new();
        let cfg = www(false);
        let mut dl = asked("main/foo.pk3");
        let mut w = MsgWriter::new();
        write(&mut dl, &mut w, 0, &cfg, false);
        assert_eq!(
            blocks(&w.finish(&huff), &huff)[0].1,
            10,
            "block 0 with the size"
        );

        // `fail` after the ack: the gamestate again, and the next request
        // streams.
        let mut dl = redirected("main/foo.pk3");
        assert_eq!(dl.wwwdl("chkfail", "vcod"), Www::Gamestate);
        assert!(dl.www.fallback);
        dl.begin("main/foo.pk3");
        let mut w = MsgWriter::new();
        write(&mut dl, &mut w, 0, &cfg, true);
        assert_eq!(blocks(&w.finish(&huff), &huff)[0].1, 10);
        assert_eq!(dl.www, WwwState::default());
    }

    /// The next request's first message carries nothing, the one after
    /// redirects again (cod15-protocol-diff.md 14).
    #[test]
    fn uo_redirects_again_after_a_failed_www_transfer() {
        let huff = Huffman::new();
        let cfg = WwwConfig {
            udp_fallback: false,
            ..www(false)
        };
        let mut dl = redirected("main/foo.pk3");
        assert_eq!(dl.wwwdl("chkfail", "vcod"), Www::Gamestate);
        dl.begin("main/foo.pk3");
        let first_op = |w: MsgWriter| {
            let ops = w.finish(&huff);
            let mut r = MsgReader::new(&ops, &huff);
            (r.read_byte(), r.read_short())
        };
        let mut w = MsgWriter::new();
        write(&mut dl, &mut w, 0, &cfg, true);
        assert_ne!(first_op(w).0, SVC_DOWNLOAD, "the first message is empty");
        let mut w = MsgWriter::new();
        write(&mut dl, &mut w, 50, &cfg, true);
        assert_eq!(first_op(w), (SVC_DOWNLOAD, -1), "the redirect again");
        assert!(dl.www.redirected && !dl.www.fallback && !dl.www.acked);
    }
}
