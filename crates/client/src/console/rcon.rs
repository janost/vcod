//! `rcon` (CoDMP.exe 0x40f880; 1.5 0x410490, UO 0x4111c0): the console
//! line sent to a server as the OOB `rcon <rconPassword> <args>`, and the
//! `print` packets it answers with (docs/research/cod11-console.md 7).

use std::collections::{HashSet, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};

use vcod_common::game::Game;
use vcod_common::net::connectionless;
use vcod_common::net::master::{is_host_name, parse_ip};
use vcod_common::text::{latin1, latin1_bytes};

use crate::frontend::scan::Lookup;

/// Retail's message buffer, the four 0xff bytes included.
const MESSAGE_MAX: usize = 0x400;

/// CoD1's refusal (CoDMP.exe 0x567388, three lines as retail prints it);
/// CoD2 and CoD4 hold no such string.
pub const NOT_CONNECTED: &str =
    "You must either be connected,\nor set the 'rconAddress' cvar\nto issue rcon commands";
pub const TOO_LONG: &str = "rcon command too long";
const TOO_MANY_WAIT: &str = "Too many rcon commands wait for the address, this one is not sent";
/// The lines one looked-up name holds at most.
const HELD_MAX: usize = 32;

/// The datagram for `rcon <args>` with [`password`], an empty one as it stands, and a
/// terminating NUL. `None` when it fills retail's buffer.
pub fn packet(
    typed: &str,
    own: Option<&OwnRcon>,
    to: Option<SocketAddr>,
    args: &[String],
) -> Option<Vec<u8>> {
    let mut p = connectionless::build_oob("rcon ");
    p.extend(latin1_bytes(password(typed, own, to)));
    push_args(&mut p, args);
    if p.len() >= MESSAGE_MAX {
        return None;
    }
    p.push(0);
    Some(p)
}

/// Each argument after a space, quoted when empty or holding a byte at or
/// below a space.
fn push_args(p: &mut Vec<u8>, args: &[String]) {
    for a in args {
        p.push(b' ');
        let quote = a.is_empty() || a.bytes().any(|b| b <= b' ');
        if quote {
            p.push(b'"');
        }
        p.extend(latin1_bytes(a));
        if quote {
            p.push(b'"');
        }
    }
}

/// The password of the server this client started. No cvar holds it: a cvar can be printed,
/// saved, sent or read by a server's menu.
pub struct OwnRcon {
    server: SocketAddr,
    password: String,
}

impl OwnRcon {
    /// For the server on this machine's `port`, drawn from the OS's random keys.
    pub fn new(port: u16) -> OwnRcon {
        OwnRcon {
            server: (Ipv4Addr::LOCALHOST, port).into(),
            password: format!("{:016x}", RandomState::new().hash_one(port)),
        }
    }

    /// The server's console line that sets it.
    pub fn set_line(&self, game: Game) -> String {
        let cvar = match game {
            Game::Cod1 => "rconPassword",
            Game::Cod2 | Game::Cod4 => "rcon_password",
        };
        format!("set {cvar} {}\n", self.password)
    }
}

/// The password for a packet `to` a server: what the player `typed`, else `own`'s when the
/// packet goes to that server.
fn password<'a>(typed: &'a str, own: Option<&'a OwnRcon>, to: Option<SocketAddr>) -> &'a str {
    match own {
        Some(own) if typed.is_empty() && to == Some(own.server) => &own.password,
        _ => typed,
    }
}

/// A line and the password typed before it.
type Line = (String, Vec<String>);

/// Lines for servers whose names a helper thread looks up, in the order typed.
#[derive(Default)]
pub struct Waiting(VecDeque<(Lookup, Vec<Line>)>);

/// A name's answer, `to` its address, and the lines that waited for it.
pub struct Answer {
    pub name: String,
    pub to: Option<SocketAddrV4>,
    pub lines: Vec<Line>,
}

impl Waiting {
    /// Looks `name` up; what the console prints meanwhile.
    fn look_up(&mut self, name: &str) -> String {
        let lookup = Lookup::start(name);
        let line = lookup.line();
        self.0.push_back((lookup, Vec::new()));
        line
    }

    /// `line` goes once the newest name has its address; what the console prints when too
    /// many lines wait for it.
    fn hold(&mut self, line: Line) -> Option<String> {
        let (_, lines) = self.0.back_mut()?;
        if lines.len() >= HELD_MAX {
            return Some(TOO_MANY_WAIT.to_string());
        }
        lines.push(line);
        None
    }

    /// `line` for the server `name`; what the console prints when that starts a lookup, or
    /// [`Self::hold`] does.
    pub fn send_to(&mut self, name: &str, line: Line) -> Option<String> {
        let asked = self.0.back().is_some_and(|(l, _)| l.name == name);
        let told = (!asked).then(|| self.look_up(name));
        let full = self.hold(line);
        told.or(full)
    }

    /// The oldest name's answer once it came.
    pub fn poll(&mut self) -> Option<Answer> {
        let to = self.0.front()?.0.poll()?;
        let (lookup, lines) = self.0.pop_front()?;
        Some(Answer {
            name: lookup.name,
            to,
            lines,
        })
    }
}

/// The text of an OOB `print` packet, as `CL_ConnectionlessPacket` prints
/// it (0x410db1), its trailing newlines dropped for the console's lines.
pub fn print_text(pkt: &[u8]) -> Option<String> {
    let (cmd, rest) = connectionless::parse_oob(pkt)?;
    (cmd == "print").then(|| latin1(rest).trim_end_matches(['\n', '\0']).to_string())
}

/// The socket an rcon goes out on while not connected (to `rconAddress`);
/// connected, the connection's own carries it and its replies.
#[derive(Default)]
pub struct RconSocket {
    sock: Option<UdpSocket>,
    /// Whose `print`s are answers. The port is left out: a relay may answer from another.
    asked: HashSet<IpAddr>,
}

impl RconSocket {
    pub fn send(&mut self, to: SocketAddrV4, packet: &[u8]) {
        if self.sock.is_none() {
            self.sock = UdpSocket::bind("0.0.0.0:0")
                .and_then(|s| s.set_nonblocking(true).map(|()| s))
                .map_err(|e| log::warn!("rcon: cannot open a socket: {e}"))
                .ok();
        }
        self.asked.insert(IpAddr::V4(*to.ip()));
        if let Some(s) = &self.sock
            && let Err(e) = s.send_to(packet, to)
        {
            log::warn!("rcon: sending to {to}: {e}");
        }
    }

    /// The `print`s that arrived from the servers asked, at most
    /// `vcod_common::net::MAX_PACKETS_PER_PUMP` datagrams a call.
    pub fn poll(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        let Some(s) = &self.sock else { return out };
        let mut buf = [0u8; 0x4000];
        vcod_common::net::recv_each(s, &mut buf, |d, from| {
            if self.asked.contains(&from.ip()) {
                out.extend(print_text(d).filter(|t| !t.is_empty()));
            }
        });
        out
    }
}

/// CoD4 1.7's `rcon` (`iw3mp.exe` 0x471af0; docs/research/cod4-handshake.md 14.2) and
/// CoD2 1.3's (`CoD2MP_s.exe` 0x4b41d0; cod2-protocol.md 1.6): `login`, `logout` and
/// `host`, no password dvar. Any other line goes to the server joined, else to the host.
#[derive(Default)]
pub struct Cod4Rcon {
    /// `rcon login`'s password (0xe11558).
    password: String,
    /// `rcon host`'s address (0xe11570).
    host: Option<SocketAddrV4>,
    /// The lines for a host whose name is being looked up.
    waiting: Waiting,
    /// The newest name in `waiting` is `rcon host`'s last.
    naming: bool,
}

/// What a CoD4 `rcon` line does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cod4RconOut {
    /// Console lines, nothing sent.
    Lines(Vec<String>),
    /// The out-of-band text (NUL included, no 0xff header) for the server
    /// joined (`cls.state` at or past `CA_CONNECTED`, 0x471cb7) ...
    Server(Vec<u8>),
    /// ... or for `rcon host`'s address.
    Host(SocketAddrV4, Vec<u8>),
}

fn lines(l: &[&str]) -> Cod4RconOut {
    Cod4RconOut::Lines(l.iter().map(|s| s.to_string()).collect())
}

/// `rcon login`'s cap: a password of 24 bytes or more is refused (0x471a4b).
const COD4_PASSWORD_MAX: usize = 0x18;
/// The message buffer; a line that fills it is refused (0x471c91).
const COD4_MESSAGE_MAX: usize = 0x400;

impl Cod4Rcon {
    /// `args` are the tokens after `rcon`; `joined` is the server a connection is up to.
    pub fn command(
        &mut self,
        args: &[String],
        joined: Option<SocketAddr>,
        own: Option<&OwnRcon>,
    ) -> Cod4RconOut {
        use Cod4RconOut::*;
        let Some(first) = args.first() else {
            return lines(&["USAGE: rcon <command> <options...>"]);
        };
        match first.to_ascii_lowercase().as_str() {
            // `CL_RconLogin` (0x471a10).
            "login" => match args {
                [_, pw] if pw.len() < COD4_PASSWORD_MAX => {
                    self.password = pw.clone();
                    Lines(Vec::new())
                }
                [_, _] => Lines(vec![format!(
                    "rcon password must be {COD4_PASSWORD_MAX} characters or less"
                )]),
                _ => lines(&["USAGE: rcon login <password>"]),
            },
            "logout" if self.password.is_empty() => lines(&["Not logged in"]),
            "logout" => {
                self.password.clear();
                Lines(Vec::new())
            }
            // `CL_RconHost` (0x471a80): port 28960 when it names none.
            "host" => match args {
                [_, name] if is_host_name(name) => {
                    (self.host, self.naming) = (None, true);
                    Lines(vec![self.waiting.look_up(name)])
                }
                [_, addr] => {
                    (self.host, self.naming) = (parse_ip(addr), false);
                    match self.host {
                        Some(_) => Lines(Vec::new()),
                        None => lines(&["bad host address"]),
                    }
                }
                _ => lines(&["USAGE: rcon host <address>"]),
            },
            _ if joined.is_none() && self.naming => {
                let full = self.waiting.hold((self.password.clone(), args.to_vec()));
                Lines(full.into_iter().collect())
            }
            _ => cod4_line(&self.password, args, joined, self.host, own),
        }
    }

    /// The oldest name's answer once it came, and what its lines do now.
    pub fn poll(&mut self, own: Option<&OwnRcon>) -> Option<(Answer, Vec<Cod4RconOut>)> {
        let a = self.waiting.poll()?;
        if self.naming && self.waiting.0.is_empty() {
            (self.host, self.naming) = (a.to, false);
        }
        let line = |(typed, args): &Line| cod4_line(typed, args, None, a.to, own);
        let outs = match a.to {
            Some(_) => a.lines.iter().map(line).collect(),
            None => Vec::new(),
        };
        Some((a, outs))
    }
}

/// `args` with the password `typed`, else `own`'s, to the server `joined`, else to `host`.
fn cod4_line(
    typed: &str,
    args: &[String],
    joined: Option<SocketAddr>,
    host: Option<SocketAddrV4>,
    own: Option<&OwnRcon>,
) -> Cod4RconOut {
    let password = password(typed, own, joined.or(host.map(SocketAddr::V4)));
    if password.is_empty() {
        return lines(&["You need to log in with 'rcon login <password>' before using rcon."]);
    }
    let mut p = latin1_bytes(&format!("rcon {password}"));
    push_args(&mut p, args);
    if p.len() >= COD4_MESSAGE_MAX {
        return Cod4RconOut::Lines(vec![format!(
            "rcon commands are limited to {} characters",
            COD4_MESSAGE_MAX - 1
        )]);
    }
    p.push(0);
    match (joined, host) {
        (Some(_), _) => Cod4RconOut::Server(p),
        (None, Some(to)) => Cod4RconOut::Host(to, p),
        (None, None) => lines(&[
            "Can't determine rcon target.  You can fix this by either:",
            "1) Joining the server as a player.",
            "2) Setting the host server with 'rcon host <address>'.",
        ]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::shell::{Effect, Shell};

    fn rcon_args(shell: &mut Shell, line: &str) -> Vec<String> {
        match shell.execute(line).as_slice() {
            [Effect::Rcon(args)] => args.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_packet_carries_the_password_and_the_rebuilt_line() {
        let mut shell = Shell::new();
        shell.execute("rconpassword secret");
        let args = rcon_args(&mut shell, "rcon  set sv_hostname \"a b\" \"\"");
        let pw = shell.cvar("rconPassword").unwrap().to_string();
        assert_eq!(
            packet(&pw, None, None, &args).unwrap(),
            b"\xff\xff\xff\xffrcon secret set sv_hostname \"a b\" \"\"\0"
        );
        assert_eq!(
            packet("p\u{f6}", None, None, &["\u{e9}".into()]).unwrap(),
            b"\xff\xff\xff\xffrcon p\xf6 \xe9\0"
        );
        // Retail sends an empty password as it stands.
        assert_eq!(
            packet("", None, None, &["status".into()]).unwrap(),
            b"\xff\xff\xff\xffrcon  status\0"
        );
        // 4 + 5 + 1015 bytes fills the 1 KB buffer; one fewer fits.
        assert!(packet("", None, None, &["x".repeat(1014)]).is_none());
        assert_eq!(
            packet("", None, None, &["x".repeat(1013)]).unwrap().len(),
            0x400
        );
    }

    /// cod4-handshake.md 14.2.
    #[test]
    fn cod4_rcon_logs_in_and_picks_its_target() {
        let a = |l: &str| -> Vec<String> { l.split(' ').map(str::to_string).collect() };
        let lines = |l: &[&str]| Cod4RconOut::Lines(l.iter().map(|s| s.to_string()).collect());
        let server = Some(SocketAddr::from(([10, 0, 0, 2], 28961)));
        let mut r = Cod4Rcon::default();
        assert_eq!(
            r.command(&[], server, None),
            lines(&["USAGE: rcon <command> <options...>"])
        );
        assert_eq!(
            r.command(&a("logout"), server, None),
            lines(&["Not logged in"])
        );
        assert_eq!(
            r.command(&a("status"), server, None),
            lines(&["You need to log in with 'rcon login <password>' before using rcon."])
        );
        assert_eq!(
            r.command(&a("login"), server, None),
            lines(&["USAGE: rcon login <password>"])
        );
        // 24 bytes is refused, 23 taken.
        assert_eq!(
            r.command(&a(&format!("login {}", "x".repeat(24))), server, None),
            lines(&["rcon password must be 24 characters or less"])
        );
        assert_eq!(r.command(&a("LOGIN pw"), server, None), lines(&[]));
        assert_eq!(
            r.command(&["say".into(), "a b".into()], server, None),
            Cod4RconOut::Server(b"rcon pw say \"a b\"\0".to_vec())
        );
        assert_eq!(
            r.command(&a("status"), None, None),
            lines(&[
                "Can't determine rcon target.  You can fix this by either:",
                "1) Joining the server as a player.",
                "2) Setting the host server with 'rcon host <address>'.",
            ])
        );
        assert_eq!(r.command(&a("host 10.0.0.1"), None, None), lines(&[]));
        assert_eq!(
            r.command(&a("status"), None, None),
            Cod4RconOut::Host(
                "10.0.0.1:28960".parse().unwrap(),
                b"rcon pw status\0".to_vec()
            )
        );
        assert_eq!(r.command(&a("logout"), None, None), lines(&[]));
        assert_eq!(
            r.command(&["x".repeat(1020)], server, None),
            lines(&["You need to log in with 'rcon login <password>' before using rcon."])
        );
        r.command(&a("login pw"), server, None);
        assert_eq!(
            r.command(&["x".repeat(1016)], server, None),
            lines(&["rcon commands are limited to 1023 characters"])
        );

        let own = OwnRcon::new(28961);
        assert_ne!(own.password, OwnRcon::new(28961).password);
        let status = format!("rcon {} status\0", own.password).into_bytes();
        let refused =
            lines(&["You need to log in with 'rcon login <password>' before using rcon."]);
        for (to, is_own) in [
            ("127.0.0.1:28961", true),
            ("127.0.0.1:28960", false),
            ("127.0.0.2:28961", false),
            ("10.0.0.2:28961", false),
        ] {
            let addr: SocketAddrV4 = to.parse().unwrap();
            let joined = Some(addr.into());
            let mut r = Cod4Rcon::default();
            let (server, host) = match is_own {
                true => (
                    Cod4RconOut::Server(status.clone()),
                    Cod4RconOut::Host(addr, status.clone()),
                ),
                false => (refused.clone(), refused.clone()),
            };
            assert_eq!(r.command(&a("status"), joined, Some(&own)), server, "{to}");
            r.command(&a(&format!("host {to}")), None, None);
            assert_eq!(r.command(&a("status"), None, Some(&own)), host, "host {to}");
            r.command(&a("login pw"), None, None);
            assert_eq!(
                r.command(&a("status"), joined, Some(&own)),
                Cod4RconOut::Server(b"rcon pw status\0".to_vec()),
                "logged in, {to}"
            );
        }
    }

    /// `localhost` resolves with no name server, and no name holds a NUL.
    #[test]
    fn cod4_lines_wait_for_the_hosts_name() {
        let a = |l: &str| -> Vec<String> { l.split(' ').map(str::to_string).collect() };
        let lines = |l: &[&str]| Cod4RconOut::Lines(l.iter().map(|s| s.to_string()).collect());
        let answer = |r: &mut Cod4Rcon, own: &OwnRcon| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                if let Some(answer) = r.poll(Some(own)) {
                    break answer;
                }
                assert!(std::time::Instant::now() < end, "no answer");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let own = OwnRcon::new(28961);
        let home = |port| SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let mut r = Cod4Rcon::default();
        assert_eq!(
            r.command(&a("host localhost:28961"), None, Some(&own)),
            lines(&["Looking up localhost:28961..."])
        );
        assert_eq!(r.command(&a("status"), None, Some(&own)), lines(&[]));
        r.command(&a("login pw"), None, Some(&own));
        assert_eq!(r.command(&a("map a"), None, Some(&own)), lines(&[]));
        r.command(&a("login later"), None, Some(&own));
        let joined = Some(SocketAddr::from(([10, 0, 0, 2], 28960)));
        assert_eq!(
            r.command(&a("status"), joined, Some(&own)),
            Cod4RconOut::Server(b"rcon later status\0".to_vec()),
            "a server joined does not wait"
        );
        let status = format!("rcon {} status\0", own.password).into_bytes();
        assert_eq!(
            answer(&mut r, &own).1,
            [
                Cod4RconOut::Host(home(28961), status),
                Cod4RconOut::Host(home(28961), b"rcon pw map a\0".to_vec()),
            ]
        );
        assert_eq!(
            r.command(&a("status"), None, Some(&own)),
            Cod4RconOut::Host(home(28961), b"rcon later status\0".to_vec())
        );

        // Another host's line gets no password of our own server's.
        r.command(&a("logout"), None, Some(&own));
        r.command(&a("host localhost:28962"), None, Some(&own));
        r.command(&a("status"), None, Some(&own));
        assert_eq!(
            answer(&mut r, &own).1,
            [lines(&[
                "You need to log in with 'rcon login <password>' before using rcon."
            ])]
        );

        // The host typed last stays, whichever answer comes later.
        r.command(&a("login pw"), None, Some(&own));
        r.command(&a("host localhost:28963"), None, Some(&own));
        r.command(&a("host 10.0.0.1"), None, Some(&own));
        assert_eq!(answer(&mut r, &own).0.to, Some(home(28963)));
        assert_eq!(r.host, Some("10.0.0.1:28960".parse().unwrap()));

        r.command(&a("host no\0where"), None, Some(&own));
        r.command(&a("status"), None, Some(&own));
        let (failed, sent) = answer(&mut r, &own);
        assert_eq!((failed.to, sent.len()), (None, 0));
        assert_eq!(failed.name, "no\0where");
        assert_eq!(r.host, None);

        r.command(&a("host localhost:28964"), None, Some(&own));
        for _ in 0..HELD_MAX {
            assert_eq!(r.command(&a("status"), None, Some(&own)), lines(&[]));
        }
        assert_eq!(
            r.command(&a("status"), None, Some(&own)),
            lines(&[TOO_MANY_WAIT]),
            "one line more than a name holds"
        );
        assert_eq!(answer(&mut r, &own).1.len(), HELD_MAX);
    }

    /// A closed port would answer the first send with an error on Windows, so `sink` is open.
    #[test]
    fn only_an_address_asked_prints() {
        let bind = || UdpSocket::bind("127.0.0.1:0").unwrap();
        let (server, relay) = (bind(), bind());
        let sink = UdpSocket::bind("0.0.0.0:0").unwrap();
        let sink = sink.local_addr().unwrap().port();
        let mut rcon = RconSocket::default();
        rcon.send(SocketAddrV4::new([127, 0, 0, 2].into(), sink), b"x");
        let port = rcon.sock.as_ref().unwrap().local_addr().unwrap().port();
        let mut polled = |from: &UdpSocket, text: &str, ask: bool| {
            if ask {
                let addr = server.local_addr().unwrap().to_string();
                rcon.send(addr.parse().unwrap(), b"x");
            }
            let print = connectionless::build_oob(&format!("print\n{text}"));
            from.send_to(&print, ("127.0.0.1", port)).unwrap();
            let sock = rcon.sock.as_ref().unwrap();
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while sock.peek_from(&mut [0; 64]).is_err() {
                assert!(std::time::Instant::now() < end, "{text}: never arrived");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            rcon.poll()
        };
        let none: [&str; 0] = [];
        assert_eq!(polled(&server, "a stranger's", false), none);
        assert_eq!(polled(&server, "the answer", true), ["the answer"]);
        assert_eq!(polled(&relay, "another port", false), ["another port"]);
    }

    #[test]
    fn vcod_server_answers_the_packet() {
        let t = std::time::Instant::now();
        let mut sv = vcod_server::Server::new(
            vcod_server::ServerConfig {
                map: "mp_carentan".into(),
                hostname: "vcod test".into(),
                max_clients: 4,
                gametype: "dm".into(),
                test_entities: 0,
                trace: false,
                bots: 0,
                bots_shoot: false,
            },
            t,
        );
        sv.set_cvar("rconPassword", "secret");
        let from = std::net::SocketAddr::from(([127, 0, 0, 1], 9));
        let mut ask = |pw: &str, line: &str, at| {
            let mut shell = Shell::new();
            let args = rcon_args(&mut shell, line);
            sv.handle_packet(from, &packet(pw, None, None, &args).unwrap(), at);
            let out = sv.take_outgoing();
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].0, from);
            print_text(&out[0].1).unwrap()
        };
        assert_eq!(ask("wrong", "rcon status", t), "Bad rconpassword.");
        let t = t + std::time::Duration::from_millis(500);
        let status = ask("secret", "rcon status", t);
        assert!(
            status.starts_with("map: mp_carentan\nnum score ping"),
            "{status}"
        );
    }
}
