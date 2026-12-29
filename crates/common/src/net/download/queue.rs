//! The client's queue after a gamestate (`CL_InitDownloads`, `CL_NextDownload`): one file at a
//! time, over UDP or the HTTP fetch a redirect starts, then `donedl`, which brings the gamestate
//! again. A game is a [`QueueWire`]: its words, where a file lands and how it is checked.

use std::collections::VecDeque;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use super::{
    Block, Download, DownloadBudget, MAX_DOWNLOAD_SIZE, OverBudget, UdpFile, cannot_write,
};
use crate::net::http::Fetch;

/// `sv_wwwDlDisconnected`'s bit in a redirect's flags (`test 0x1` at iw3mp.exe 0x474413): fetch
/// with the server left behind, then reconnect.
const DL_FLAG_DISCON: i32 = 1;
/// The redirect's other bit (`test 0x2` at 0x474308): the URL is for a browser, and the client
/// quits.
const DL_FLAG_URL: i32 = 2;

/// A file a client fetches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    /// As requested: `<dir>/<name>.iwd` or `.ff`.
    pub remote: String,
    /// The iwd's checksum as the server lists it; `None` for a fastfile.
    pub checksum: Option<i32>,
    /// A CoD4 fastfile's size (`sv_referencedFFCheckSums`).
    pub size: Option<i64>,
}

/// One thing the queue asks or tells, put in its game's words by [`QueueWire::say`].
#[derive(Debug)]
pub enum Step<'a> {
    Download(&'a str),
    Next(i32),
    Retransmit(i32),
    Stop,
    Done,
    WwwAck,
    WwwDone,
    WwwFail,
    WwwChecksumFail,
    WwwDisconnect,
    /// A file's empty block came.
    Flush,
    /// The referenced name, where it landed and the size the server gave.
    Landed(String, PathBuf, u64),
    /// A file could not be written and the queue goes on without it.
    PassedOver(String),
    /// The queue ended; the reason.
    Failed(String),
    /// A disconnected fetch landed: join the server again.
    Reconnect,
}

/// What an HTTP file that fails its check gets; over UDP, and disconnected, every one ends the
/// queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// `wwwdl done`, and the queue ends.
    End,
    /// `wwwdl fail`, and the file again over UDP.
    Fail,
    /// `wwwdl chkfail`, and the file again over UDP.
    ChecksumFail,
}

/// Why a spool did not land.
#[derive(Debug)]
pub struct BadFile {
    pub why: String,
    pub answer: Answer,
}

pub trait QueueWire {
    /// What the game's caller is handed.
    type Event;
    /// Whether a file that cannot be created is passed over, else the queue ends.
    const PASSES_OVER: bool;

    /// `None` for a step the game has no word for.
    fn say(&self, step: Step) -> Option<Self::Event>;

    /// Where `wanted` lands under `root`, or why it cannot.
    fn dest(&self, root: &Path, wanted: &Wanted) -> Result<PathBuf, String>;

    /// The HTTP transfer of `url` into the file in flight.
    fn fetch(&self, url: &str, current: &Current, server: Option<IpAddr>) -> anyhow::Result<Fetch>;

    /// The spool of `current` checked and renamed into place.
    fn land(&self, current: Current) -> Result<(), BadFile>;
}

/// The file in flight for the connect screen: its referenced name, the bytes landed and its size
/// (0 until block 0 or the redirect named it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub file: String,
    pub bytes: u64,
    pub total: u64,
}

pub struct Current {
    pub wanted: Wanted,
    /// The spool, `clc.downloadBlock` (0xc5b28c) and the announced size.
    pub udp: UdpFile,
    /// The HTTP fetch after a redirect (the client's www download flag, 0xc5b6a4).
    www: Option<Fetch>,
    /// CoD4x: the whole file's CRC-32 off the server's checksum record.
    pub crc: Option<u32>,
}

pub struct Queue<W: QueueWire> {
    pub wire: W,
    root: PathBuf,
    queue: VecDeque<Wanted>,
    current: Option<Current>,
    /// Whether anything was asked for: `donedl` is owed at the end.
    started: bool,
    /// `cl_wwwDownload`; off, a redirect is answered `wwwdl fail` at once.
    pub www: bool,
    /// The www disconnect flag (0xc5b6a0): `wwwdl bbl8r` went out and the fetch runs with the
    /// server gone.
    disconnected: bool,
    /// `wwwdl fail` or `chkfail` went out: this file is asked for again over UDP once the
    /// gamestate the server answers with comes.
    refetch: Option<Wanted>,
    /// The game server's address: only one on a private network may redirect to such an address
    /// (`http::Fetch::spawn`).
    pub server: Option<IpAddr>,
    /// What the join may still download, over every queue it builds.
    pub budget: DownloadBudget,
}

impl<W: QueueWire> Queue<W> {
    pub fn new(wire: W, root: &Path, wanted: Vec<Wanted>, www: bool) -> Self {
        Queue {
            wire,
            root: root.to_path_buf(),
            queue: wanted.into(),
            current: None,
            started: false,
            www,
            disconnected: false,
            refetch: None,
            server: None,
            budget: DownloadBudget::default(),
        }
    }

    fn say(&self, step: Step) -> Option<W::Event> {
        self.wire.say(step)
    }

    /// Whether `wwwdl bbl8r` went out: the server drops us and the fetch ends in
    /// [`Step::Reconnect`] or a failure.
    pub fn is_disconnected(&self) -> bool {
        self.disconnected
    }

    pub fn is_done(&self) -> bool {
        self.queue.is_empty() && self.current.is_none() && self.refetch.is_none()
    }

    /// A file is in flight (`clc.downloadName` set, 0xc5b088).
    pub fn in_flight(&self) -> bool {
        self.current.is_some()
    }

    pub fn current_mut(&mut self) -> Option<&mut Current> {
        self.current.as_mut()
    }

    /// The block expected next, what a 16-bit wire number counts from.
    pub fn block_due(&self) -> i32 {
        self.current.as_ref().map_or(0, |c| c.udp.block)
    }

    pub fn progress(&self) -> Option<Progress> {
        let c = self.current.as_ref()?;
        Some(Progress {
            file: c.wanted.remote.clone(),
            bytes: c.www.as_ref().map_or(c.udp.spool.received, Fetch::received),
            total: c.udp.size,
        })
    }

    /// `CL_NextDownload`: the next file's `download`, or `donedl` once every file came (only
    /// when one was asked for).
    pub fn next_download(&mut self) -> Vec<W::Event> {
        let mut out = Vec::new();
        if self.refetch.is_some() {
            return out;
        }
        while let Some(wanted) = self.queue.pop_front() {
            let spool = self
                .wire
                .dest(&self.root, &wanted)
                .map_err(|why| (why, false));
            let spool = spool.and_then(|dest| {
                Download::replacing(&wanted.remote, &dest, &self.budget)
                    .map_err(|e| (cannot_write(&wanted.remote, &e), e.is::<OverBudget>()))
            });
            match spool {
                Ok(spool) => {
                    out.extend(self.say(Step::Download(&wanted.remote)));
                    self.current = Some(Current {
                        wanted,
                        udp: UdpFile::new(spool),
                        www: None,
                        crc: None,
                    });
                    self.started = true;
                    return out;
                }
                Err((why, false)) if W::PASSES_OVER => {
                    out.extend(self.say(Step::PassedOver(why)));
                }
                Err((why, _)) => {
                    out.extend(self.abandon(why));
                    return out;
                }
            }
        }
        if std::mem::take(&mut self.started) {
            out.extend(self.say(Step::Done));
        }
        out
    }

    /// A gamestate came: after `wwwdl fail` the file is asked for again, and the server, its www
    /// transfer marked failed, sends it over UDP (0x816fc72).
    pub fn on_gamestate(&mut self) -> Vec<W::Event> {
        let Some(wanted) = self.refetch.take() else {
            return Vec::new();
        };
        self.queue.push_front(wanted);
        self.next_download()
    }

    /// One block of the file in flight (`CL_ParseDownload`, iw3mp.exe 0x474440, Mac 0x1d59c8).
    /// The cap on the announced size is vcod's.
    pub fn block(&mut self, block: i32, size: Option<i32>, data: &[u8]) -> Vec<W::Event> {
        let Some(cur) = self.current.as_mut() else {
            // 0x474545: blocks nobody asked for are stopped.
            return self.say(Step::Stop).into_iter().collect();
        };
        // 0x4744fb: a block past the one due asks for it again, an older one is a resend.
        match cur
            .udp
            .take(block, size, data, u64::from(MAX_DOWNLOAD_SIZE))
        {
            Block::Old => Vec::new(),
            Block::Ahead(due) => self.say(Step::Retransmit(due)).into_iter().collect(),
            Block::TooBig(why) | Block::Unwritable(why) => self.stop(why),
            Block::Took { block, eof } => {
                let mut out: Vec<_> = self.say(Step::Next(block)).into_iter().collect();
                if eof {
                    out.extend(self.say(Step::Flush));
                    out.extend(self.land());
                }
                out
            }
        }
    }

    /// The file in flight renamed into place and the next one asked for; a file that fails its
    /// check ends the queue.
    pub fn land(&mut self) -> Vec<W::Event> {
        let Some(cur) = self.current.take() else {
            return Vec::new();
        };
        let landed = landed_step(&cur);
        match self.wire.land(cur) {
            Ok(()) => {
                let mut out: Vec<_> = self.say(landed).into_iter().collect();
                out.extend(self.next_download());
                out
            }
            Err(bad) => self.abandon(bad.why).into_iter().collect(),
        }
    }

    /// The server refused the file: the queue ends with its reason.
    pub fn refused(&mut self, reason: &str) -> Vec<W::Event> {
        if self.current.is_none() {
            return Vec::new();
        }
        self.abandon(reason.to_string()).into_iter().collect()
    }

    /// The file in flight stopped and given up for `why`: the queue ends.
    pub fn stop(&mut self, why: String) -> Vec<W::Event> {
        self.current = None;
        let mut out: Vec<_> = self.say(Step::Stop).into_iter().collect();
        out.extend(self.abandon(why));
        out
    }

    /// The file in flight given up for `why`, its spool gone with it: the queue ended.
    pub fn abandon(&mut self, why: String) -> Option<W::Event> {
        self.end();
        self.say(Step::Failed(why))
    }

    fn end(&mut self) {
        self.current = None;
        self.queue.clear();
        self.started = false;
    }

    /// The redirect in place of block 0 (iw3mp.exe 0x474270..0x474439, `CL_ParseWWWDownload`
    /// Mac 0x1d57c8). One while a transfer runs is read and dropped (Mac 0x1d59c8).
    pub fn redirect(&mut self, url: &str, size: i32, flags: i32) -> Vec<W::Event> {
        let Some(mut cur) = self.current.take_if(|c| c.www.is_none()) else {
            return Vec::new();
        };
        if flags & DL_FLAG_URL != 0 {
            // 0x474311: the URL opened in a browser, `wwwdl bbl8r` and `quit`.
            self.end();
            let mut out: Vec<_> = self.say(Step::WwwDisconnect).into_iter().collect();
            let why = format!("The server sends its files from {url}");
            out.extend(self.say(Step::Failed(why)));
            return out;
        }
        cur.udp.size = size.max(0) as u64;
        log::info!("Server redirected download: {url}");
        let mut out: Vec<_> = self.say(Step::WwwAck).into_iter().collect();
        let fetch = if !self.www {
            Err(anyhow::anyhow!("cl_wwwDownload is off"))
        } else if !(0..=MAX_DOWNLOAD_SIZE as i32).contains(&size) {
            Err(anyhow::anyhow!("{url} announced {size} bytes"))
        } else {
            self.wire.fetch(url, &cur, self.server)
        };
        match fetch {
            Ok(f) => {
                cur.www = Some(f);
                self.current = Some(cur);
            }
            Err(e) => {
                // 0x4743e7: `wwwdl fail` and `Failed to initialize download for '%s'`.
                log::warn!("Failed to initialize download for '{url}': {e:#}");
                out.extend(self.fall_back(cur.wanted, Step::WwwFail));
                return out;
            }
        }
        if flags & DL_FLAG_DISCON != 0 {
            out.extend(self.say(Step::WwwDisconnect));
            self.disconnected = true;
        }
        out
    }

    /// `say` and the file aside for the gamestate the server answers with.
    fn fall_back(&mut self, wanted: Wanted, say: Step) -> Option<W::Event> {
        self.refetch = Some(wanted);
        self.say(say)
    }

    /// `CL_WWWDownload` (iw3mp.exe 0x4729c0, Mac 0x1625cc), once a frame while a fetch runs. At
    /// its end `wwwdl done` or [`Step::Reconnect`]; on a failure `wwwdl fail`, or once
    /// disconnected the end of the join with `Download failure while getting '%s'` (0x6d252c).
    pub fn poll(&mut self) -> Vec<W::Event> {
        let Some(done) = self
            .current
            .as_mut()
            .and_then(|c| c.www.as_mut())
            .and_then(|f| f.poll())
        else {
            return Vec::new();
        };
        let Some(mut cur) = self.current.take() else {
            return Vec::new();
        };
        let got = cur.www.take().map_or(0, |f| f.received());
        if let Err(e) = done {
            let why = format!(
                "Download failure while getting '{}': {e:#}",
                cur.wanted.remote
            );
            log::warn!("{why}");
            if self.disconnected {
                self.end();
                return self.say(Step::Failed(why)).into_iter().collect();
            }
            return self
                .fall_back(cur.wanted, Step::WwwFail)
                .into_iter()
                .collect();
        }
        cur.udp.spool.received = got;
        let wanted = cur.wanted.clone();
        let landed = landed_step(&cur);
        let connected = !self.disconnected;
        match self.wire.land(cur) {
            Ok(()) => {
                let mut out = Vec::new();
                if connected {
                    out.extend(self.say(Step::WwwDone));
                }
                out.extend(self.say(landed));
                if connected {
                    out.extend(self.next_download());
                } else {
                    self.end();
                    out.extend(self.say(Step::Reconnect));
                }
                out
            }
            Err(BadFile { why, answer }) => {
                if connected && answer != Answer::End {
                    log::warn!("{why} over HTTP");
                    let say = match answer {
                        Answer::ChecksumFail => Step::WwwChecksumFail,
                        _ => Step::WwwFail,
                    };
                    return self.fall_back(wanted, say).into_iter().collect();
                }
                let mut out = Vec::new();
                if connected {
                    out.extend(self.say(Step::WwwDone));
                }
                out.extend(self.abandon(why));
                out
            }
        }
    }
}

fn landed_step(cur: &Current) -> Step<'static> {
    Step::Landed(
        cur.wanted.remote.clone(),
        cur.udp.spool.dest().to_path_buf(),
        cur.udp.size,
    )
}
