//! The transport the browsers of all games and the server info popup share: a
//! non-blocking broadcast socket, the master's name resolved on a helper
//! thread, the LAN broadcast and the replies sorted by kind (cod11-front-end.md
//! "Master query", "Local servers"; cod4-handshake.md 12).

use std::net::{SocketAddr, SocketAddrV4, UdpSocket};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use vcod_common::files;
use vcod_common::net::connectionless::{build_oob, parse_oob};
use vcod_common::net::master::{
    GETINFO, LAN_ROUNDS, getservers, master_send_allowed, resolve_blocking,
};
use vcod_common::net::server_cache::{self, Layout};

/// How long the master gets before a refresh stops waiting on it. vcod's
/// own: retail waits for as long as the refresh runs.
pub const MASTER_TIMEOUT: Duration = Duration::from_secs(5);

/// What the player is told (`App::tell_player`) when no list came back.
pub const NO_MASTER: &str = "The server list did not answer. Check your internet connection and \
                             refresh again. Your favourites and a server's address still work.";
pub const NO_SOCKET: &str = "The server browser cannot use the network. Check that your firewall \
                             lets vcod through and refresh again.";

/// The refresh line after a refresh that got no answer.
pub const REFRESH_FAILED: &str = "No answer. Check your connection, then refresh again.";
/// The refresh line of a Local refresh that nobody answers.
pub const NOBODY_LOCAL: &str = "No server on your network. Click Source for Internet.";

/// What the player is told when a changed favourites list was not written.
pub fn unsaved_favourites(why: &str) -> String {
    format!("Your favourites are not saved and stay only until you quit. {why}")
}

fn read_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    files::read_if_any(path).map_err(|e| {
        format!(
            "vcod cannot read {}: {e}. Check that you may read it, then start vcod again.",
            path.display()
        )
    })
}

fn foreign(path: &Path) -> String {
    format!(
        "{} is damaged or not from this game. Move it away, then start vcod again.",
        path.display()
    )
}

/// The server cache at `path`, `None` when there is none. For a file that must stay as it is the
/// error says why, then what the player can do.
pub fn read_cache(path: &Path, layout: Layout) -> Result<Option<Vec<u8>>, String> {
    let file = read_file(path)?;
    match &file {
        Some(f) if server_cache::read_favorites(layout, f).is_none() => Err(foreign(path)),
        _ => Ok(file),
    }
}

/// `update` takes what the file holds and gives the new bytes, or `None` for a file that is no
/// cache; that one stays as it is, with an error as [`read_cache`]'s.
pub fn write_cache(
    path: &Path,
    update: impl FnOnce(Option<&[u8]>) -> Option<Vec<u8>>,
) -> Result<(), String> {
    let new = update(read_file(path)?.as_deref()).ok_or_else(|| foreign(path))?;
    files::write_whole(path, &new).map_err(|e| {
        format!(
            "vcod cannot write {}: {e}. Check that the file can be written.",
            path.display()
        )
    })
}

/// A server's name looked up on a helper thread, as a slow name server
/// would stop the window.
pub struct Lookup {
    /// The address as it was typed.
    pub name: String,
    found: mpsc::Receiver<Option<SocketAddrV4>>,
}

impl Lookup {
    pub fn start(name: &str) -> Lookup {
        let (tx, found) = mpsc::channel();
        let name = name.to_string();
        let asked = name.clone();
        std::thread::spawn(move || {
            let _ = tx.send(resolve_blocking(&asked).ok());
        });
        Lookup { name, found }
    }

    /// The answer once it came: the address, or `None` for an unknown name.
    pub fn poll(&self) -> Option<Option<SocketAddrV4>> {
        match self.found.try_recv() {
            Ok(to) => Some(to),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        }
    }

    /// What the player reads meanwhile.
    pub fn line(&self) -> String {
        format!("Looking up {}...", self.name.trim())
    }
}

/// A connectionless reply the scan's socket read.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// `getserversResponse` from the master the scan asked: the body, for
    /// the game's own parser.
    Servers(Vec<u8>),
    /// `infoResponse`, as Latin-1 text (the font indexes glyphs by byte).
    Info(SocketAddrV4, String),
    /// `statusResponse`, as Latin-1 text.
    Status(SocketAddrV4, String),
}

pub struct ServerScan {
    /// The log lines' prefix.
    tag: &'static str,
    /// Opens the socket on the first send (CoD4's browser keeps one for the
    /// session); else only [`Self::reopen`] opens it (CoD1's opens one a
    /// refresh and closes it when the refresh ends).
    lazy: bool,
    socket: Option<UdpSocket>,
    resolve: Option<Lookup>,
    /// The master's resolved address, waiting on the rate limit until its
    /// `getservers` goes.
    due: Option<SocketAddr>,
    /// The address the `getservers` went to; its answers are taken.
    master: Option<SocketAddr>,
}

fn open_socket(tag: &str) -> Option<UdpSocket> {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.set_nonblocking(true)?;
            s.set_broadcast(true)?;
            Ok(s)
        })
        .map_err(|e| log::warn!("{tag}: cannot open a socket: {e}"))
        .ok()
}

impl ServerScan {
    /// A scan whose socket only [`Self::reopen`] opens.
    pub fn new(tag: &'static str) -> ServerScan {
        ServerScan {
            tag,
            lazy: false,
            socket: None,
            resolve: None,
            due: None,
            master: None,
        }
    }

    /// A scan that opens its socket when it first sends.
    pub fn lazy(tag: &'static str) -> ServerScan {
        ServerScan {
            lazy: true,
            ..ServerScan::new(tag)
        }
    }

    /// The old socket stays when none opens.
    pub fn reopen(&mut self) -> bool {
        match open_socket(self.tag) {
            Some(s) => {
                self.socket = Some(s);
                true
            }
            None => false,
        }
    }

    /// Opens a socket unless one is open.
    pub fn ensure(&mut self) -> bool {
        if self.socket.is_none() {
            self.socket = open_socket(self.tag);
        }
        self.socket.is_some()
    }

    pub fn close(&mut self) {
        self.socket = None;
    }

    pub fn is_open(&self) -> bool {
        self.socket.is_some()
    }

    fn sender(&mut self) -> Option<&UdpSocket> {
        if self.lazy {
            self.ensure();
        }
        self.socket.as_ref()
    }

    /// `cmd` out of band to `to`; a failed send is dropped, as a lost
    /// packet would be.
    pub fn send(&mut self, cmd: &str, to: SocketAddrV4) {
        if let Some(s) = self.sender() {
            let _ = s.send_to(&build_oob(cmd), to);
        }
    }

    /// `CL_LocalServers_f`'s broadcast: `getinfo xxx` to each target,
    /// [`LAN_ROUNDS`] times; a failed send is logged at `level`.
    pub fn broadcast(&mut self, targets: &[SocketAddrV4], level: log::Level) {
        let tag = self.tag;
        let Some(s) = self.sender() else {
            return;
        };
        for _ in 0..LAN_ROUNDS {
            for &to in targets {
                if let Err(e) = s.send_to(&build_oob(GETINFO), to) {
                    log::log!(level, "{tag}: broadcast to {to}: {e}");
                }
            }
        }
    }

    /// The last master's answers are no longer taken.
    pub fn ask_master(&mut self, host: &str, port: u16) {
        self.resolve = Some(Lookup::start(&format!("{host}:{port}")));
        self.master = None;
    }

    /// Stops resolving and holds back a `getservers` not sent yet.
    pub fn stop_master(&mut self) {
        self.resolve = None;
        self.due = None;
    }

    /// [`Self::stop_master`], and the last master's answers are no longer
    /// taken.
    pub fn forget_master(&mut self) {
        self.stop_master();
        self.master = None;
    }

    /// Resolving the master or holding its `getservers`.
    pub fn master_pending(&self) -> bool {
        self.resolve.is_some() || self.due.is_some()
    }

    /// Whether a `getservers` went out since the last forget.
    pub fn asked_master(&self) -> bool {
        self.master.is_some()
    }

    /// Once a frame. `None` holds the `getservers`; a list in several packets
    /// is not asked again. False when the name did not resolve.
    pub fn poll_master(&mut self, protocol: Option<u32>) -> bool {
        if let Some(lookup) = &self.resolve
            && let Some(addr) = lookup.poll()
        {
            if addr.is_none() {
                log::debug!("{}: cannot resolve {}", self.tag, lookup.name);
            }
            self.resolve = None;
            self.due = addr.map(SocketAddr::V4);
            if addr.is_none() {
                return false;
            }
        }
        // A lazy scan consults the rate limit before it opens a socket; the
        // other sends only on the socket its refresh opened.
        let tag = self.tag;
        if let Some(addr) = self.due
            && let Some(protocol) = protocol
            && (self.lazy || self.socket.is_some())
            && master_send_allowed(addr.ip())
            && let Some(s) = self.sender()
        {
            log::info!("{tag}: requesting protocol {protocol} servers from {addr}");
            let _ = s.send_to(&build_oob(&getservers(protocol)), addr);
            self.due = None;
            self.master = Some(addr);
        }
        true
    }

    /// The replies waiting on the socket, in arrival order: the master's
    /// list (from the master asked only), `infoResponse`s and
    /// `statusResponse`s. Anything else is dropped.
    pub fn recv(&self) -> Vec<Reply> {
        let mut out = Vec::new();
        let Some(s) = &self.socket else {
            return out;
        };
        let mut buf = [0u8; 16384];
        vcod_common::net::recv_each(s, &mut buf, |d, from| {
            let SocketAddr::V4(from4) = from else {
                return;
            };
            let Some((cmd, rest)) = parse_oob(d) else {
                return;
            };
            out.push(match cmd {
                "getserversResponse" if Some(from) == self.master => Reply::Servers(rest.to_vec()),
                "infoResponse" => Reply::Info(from4, vcod_common::text::latin1(rest)),
                "statusResponse" => Reply::Status(from4, vcod_common::text::latin1(rest)),
                _ => return,
            });
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_sort_by_kind_and_the_master_list_needs_the_master() {
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(peer_addr) = peer.local_addr().unwrap() else {
            unreachable!()
        };
        let mut scan = ServerScan::new("test");
        assert!(scan.reopen());
        let me = scan.socket.as_ref().unwrap().local_addr().unwrap().port();
        let me = SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, me);
        let send = |cmd: &str, body: &[u8]| {
            let mut p = build_oob(cmd);
            p.extend_from_slice(body);
            peer.send_to(&p, me).unwrap();
        };
        let drain = |scan: &ServerScan, n: usize| {
            let mut got = Vec::new();
            for _ in 0..100 {
                got.extend(scan.recv());
                if got.len() >= n {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            got
        };
        send("getserversResponse\n", b"\\abcdef\\EOT");
        send("infoResponse\n", b"\\hostname\\a");
        send("print\n", b"ignored");
        send("statusResponse\n", b"\\sv_hostname\\b\n");
        assert_eq!(
            drain(&scan, 2),
            [
                Reply::Info(peer_addr, "\\hostname\\a".into()),
                Reply::Status(peer_addr, "\\sv_hostname\\b\n".into()),
            ]
        );
        scan.master = Some(SocketAddr::V4(peer_addr));
        send("getserversResponse\n", b"\\abcdef\\EOT");
        assert_eq!(drain(&scan, 1), [Reply::Servers(b"\\abcdef\\EOT".to_vec())]);
    }
}
