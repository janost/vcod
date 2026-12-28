//! `SV_MasterHeartbeat` (0x808ba0c), the `heartbeat COD-1` and `flatline` of a
//! `dedicated 2` server, and `SV_MasterGameCompleteStatus` (0x808bbc4;
//! cod11-server-handshake.md, "Master heartbeat"). vcod lists on cod.pm's
//! master ([`vcod_common::net::master::MASTER_HOST`]) instead of retail's and
//! sends each host at most one packet a second ([`RateLimiter`]).

use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use vcod_common::net::connectionless::build_oob;
use vcod_common::net::master::{COD1_MASTER, MASTER_INTERVAL_MS, Master, RateLimiter, parse_ip};

/// `HEARTBEAT_MSEC` (`add eax,0x2bf20` at 0x808ba3d).
pub const HEARTBEAT_MS: i32 = 180_000;
/// CoD2's status interval: `SV_MasterHeartbeat` (cod2_lnxded 0x8096ed6)
/// sends `SVC_Status` to the master each 600000 ms. VERIFIED.
pub const STATUS_MS: i32 = 600_000;
/// `sv_master1`'s default until the protocol's (`Transport::master`,
/// `Server::set_protocol`). Retail's is `codmaster.activision.com` on
/// `PORT_MASTER` 20510 (0x808baff).
pub const DEFAULT_MASTER: Master = COD1_MASTER;
pub const HEARTBEAT_GAME: &str = "COD-1";
/// CoD2's `SV_MasterHeartbeat("COD-2")` (cod2_lnxded 0x8096ed6).
pub const HEARTBEAT_GAME_COD2: &str = "COD-2";
/// CoD4's `SV_MasterHeartbeat("COD-4")` (cod4_lnxded 0x81780e4).
pub const HEARTBEAT_GAME_COD4: &str = "COD-4";
pub const FLATLINE: &str = "flatline";
pub const MAX_MASTERS: usize = 5;

/// [`resolve`], or a test's.
pub type Resolver = fn(&str) -> Option<SocketAddr>;

/// A `sv_masterN` cvar as `SV_MasterGameCompleteStatus` reads it.
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    /// `cvar->modified`: the command looks it up.
    Modified,
    Read,
    /// The command's lookup failed and emptied it.
    Cleared,
}

/// A lookup on its own thread.
struct Lookup {
    answer: Receiver<Option<SocketAddr>>,
    /// It took [`Mark::Modified`], and a failure gives it back.
    took_mark: bool,
}

/// `sv_master1..5`, their resolved addresses and `svs.nextHeartbeatTime`.
pub struct Masters {
    names: [String; MAX_MASTERS],
    /// The next beat looks the name up again. Retail has one flag for this
    /// and [`Mark::Modified`].
    stale: [bool; MAX_MASTERS],
    /// The beat that started a lookup goes out when it ends.
    pending: [Option<Lookup>; MAX_MASTERS],
    addrs: [Option<SocketAddr>; MAX_MASTERS],
    marks: [Mark; MAX_MASTERS],
    /// `SV_MasterGameCompleteStatus`'s own address table (0x8160b20, the
    /// heartbeat's is 0x8160aa0): only names it looked up itself.
    status_addrs: [Option<SocketAddr>; MAX_MASTERS],
    timers: Timers,
    /// The port every master gets, the protocol's: retail's
    /// `strstr(":", name)` has its arguments swapped, so a port in the cvar
    /// is parsed and then overwritten.
    port: u16,
}

/// What [`Masters`] keeps on `svs.time`.
#[derive(Default)]
struct Timers {
    next_ms: i32,
    /// CoD2's status timer (`DAT_084230d8`), and the masters a due status
    /// still owes because the one-a-second limit held it back.
    status_next_ms: i32,
    status_owed: [bool; MAX_MASTERS],
    limit: RateLimiter,
}

impl Default for Masters {
    fn default() -> Self {
        Masters {
            names: [
                DEFAULT_MASTER.host.to_string(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            ],
            stale: [true; MAX_MASTERS],
            pending: Default::default(),
            addrs: [None; MAX_MASTERS],
            marks: [Mark::Modified; MAX_MASTERS],
            status_addrs: [None; MAX_MASTERS],
            timers: Timers::default(),
            port: DEFAULT_MASTER.port,
        }
    }
}

impl Masters {
    /// The masters a server with only `master` in `sv_master1` heartbeats.
    pub fn new(master: Master) -> Masters {
        let mut m = Masters::default();
        m.set_master(master);
        m
    }

    /// The protocol's master: `sv_master1`'s host and every master's port.
    pub fn set_master(&mut self, master: Master) {
        self.set(0, master.host);
        self.set_port(master.port);
    }

    /// Every master's port; each resolves again.
    pub fn set_port(&mut self, port: u16) {
        if self.port != port {
            self.port = port;
            self.stale = [true; MAX_MASTERS];
            self.pending = Default::default();
            for mark in &mut self.marks {
                if *mark == Mark::Read {
                    *mark = Mark::Modified;
                }
            }
        }
    }

    /// `svs.time` starts again at 0: a beat as soon as the flatline's second
    /// is over.
    pub fn restart_clock(&mut self) {
        let mut limit = std::mem::take(&mut self.timers.limit);
        limit.restart_clock();
        self.timers = Timers {
            next_ms: MASTER_INTERVAL_MS as i32,
            limit,
            ..Default::default()
        };
    }

    /// Whether a packet to `to` may go now, at most one a second to a host.
    fn allow(&mut self, to: SocketAddr, now_ms: i32) -> bool {
        let ok = self.timers.limit.allow(to.ip(), now_ms.max(0) as u64);
        if !ok {
            log::info!("master {to}: held to one packet a second, dropped");
        }
        ok
    }

    /// `sv_master<n>` for `n` in 1..=5; anything else is not one of them.
    pub fn index(cvar: &str) -> Option<usize> {
        let n = cvar
            .to_ascii_lowercase()
            .strip_prefix("sv_master")?
            .parse::<usize>()
            .ok()?;
        (1..=MAX_MASTERS).contains(&n).then(|| n - 1)
    }

    /// `sv_master<i + 1>`'s host.
    #[cfg(test)]
    pub(crate) fn name(&self, i: usize) -> &str {
        &self.names[i]
    }

    /// An unchanged name keeps its resolved address, as an unchanged cvar
    /// stays unmodified.
    pub fn set(&mut self, i: usize, name: &str) {
        if self.names[i] != name {
            self.names[i] = name.to_string();
            self.stale[i] = true;
            self.pending[i] = None;
            self.marks[i] = Mark::Modified;
        } else if self.marks[i] == Mark::Cleared {
            self.marks[i] = Mark::Modified;
        }
    }

    /// CoD2 and CoD4, whose retail servers have no `sv_master` dvars: reads
    /// `sv_master1..5` through `get` before each beat, an empty `sv_master1`
    /// standing for `default`.
    pub fn sync_cvars<'a>(&mut self, default: &str, get: impl Fn(&str) -> &'a str) {
        const NAMES: [&str; MAX_MASTERS] = [
            "sv_master1",
            "sv_master2",
            "sv_master3",
            "sv_master4",
            "sv_master5",
        ];
        for (i, name) in NAMES.into_iter().enumerate() {
            match get(name) {
                "" if i == 0 => self.set(i, default),
                v => self.set(i, v),
            }
        }
    }

    /// `SV_Heartbeat_f` (0x8084bd0): the next frame sends.
    pub fn force(&mut self) {
        self.timers.next_ms = -9_999_999;
    }

    /// One `SV_MasterHeartbeat(text)`: nothing unless `dedicated` is 2 and the
    /// timer is due or a lookup has ended. A name that fails to resolve is
    /// looked up again at the next beat, where retail clears it.
    pub fn heartbeat(
        &mut self,
        dedicated: i32,
        now_ms: i32,
        text: &str,
        resolve: Resolver,
    ) -> Vec<(SocketAddr, Vec<u8>)> {
        let mut out = Vec::new();
        if dedicated != 2 {
            return out;
        }
        let due = now_ms >= self.timers.next_ms;
        if due {
            self.timers.next_ms = now_ms.saturating_add(HEARTBEAT_MS);
        }
        for i in 0..MAX_MASTERS {
            let found = self.poll_lookup(i);
            if due && self.stale[i] && !self.names[i].is_empty() {
                self.look_up(i, resolve);
            }
            if due || found {
                out.extend(self.beat(i, now_ms, text));
            }
        }
        out
    }

    /// `text` to master `i`, if its address is known.
    fn beat(&mut self, i: usize, now_ms: i32, text: &str) -> Option<(SocketAddr, Vec<u8>)> {
        let to = self.addrs[i].filter(|_| !self.names[i].is_empty())?;
        if !self.allow(to, now_ms) {
            return None;
        }
        log::info!("Sending heartbeat to {}", self.names[i]);
        Some((to, build_oob(&format!("heartbeat {text}\n"))))
    }

    /// An IPv4 address resolves here, a host name on a thread of its own.
    fn look_up(&mut self, i: usize, resolve: Resolver) {
        self.stale[i] = false;
        self.addrs[i] = None;
        let took_mark = self.marks[i] == Mark::Modified;
        if took_mark {
            self.marks[i] = Mark::Read;
        }
        log::info!("Resolving {}", self.names[i]);
        if let Some(a) = parse_ip(&self.names[i]) {
            self.resolved(i, Some(a.into()));
            return;
        }
        let (tx, answer) = channel();
        let name = self.names[i].clone();
        let thread = std::thread::Builder::new().name("master lookup".into());
        // One that does not start drops `tx`, which reads as a failed lookup.
        if let Err(e) = thread.spawn(move || tx.send(resolve(&name))) {
            log::warn!("master lookup: no thread: {e}");
        }
        self.pending[i] = Some(Lookup { answer, took_mark });
    }

    /// Whether master `i`'s lookup has ended with an address since the last call.
    fn poll_lookup(&mut self, i: usize) -> bool {
        let Some(lookup) = &self.pending[i] else {
            return false;
        };
        let found = match lookup.answer.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(found) => found,
            Err(TryRecvError::Disconnected) => None,
        };
        if lookup.took_mark && found.is_none() {
            self.marks[i] = Mark::Modified;
        }
        self.pending[i] = None;
        self.resolved(i, found);
        found.is_some()
    }

    fn resolved(&mut self, i: usize, found: Option<SocketAddr>) {
        let name = &self.names[i];
        self.addrs[i] = found.map(|a| SocketAddr::new(a.ip(), self.port));
        self.stale[i] = found.is_none();
        match self.addrs[i] {
            Some(a) => log::info!("{name} resolved to {a}"),
            None => log::warn!(
                "sv_master{} {name}: no address, trying again in {} min",
                i + 1,
                HEARTBEAT_MS / 60_000
            ),
        }
    }

    /// Waits for the lookups that run; the next heartbeat reads them.
    #[cfg(test)]
    pub(crate) fn settle(&mut self) {
        for lookup in self.pending.iter_mut().flatten() {
            let (tx, ended) = channel();
            tx.send(lookup.answer.recv().unwrap()).unwrap();
            lookup.answer = ended;
        }
    }

    /// CoD2's second arm of `SV_MasterHeartbeat` (0x8096ed6): each [`STATUS_MS`] a
    /// `statusResponse` to every master the heartbeat resolved. Where the heartbeat took
    /// the master's one packet that second, the status waits for the next.
    pub fn status(&mut self, dedicated: i32, now_ms: i32) -> Vec<SocketAddr> {
        if dedicated != 2 {
            return Vec::new();
        }
        if now_ms >= self.timers.status_next_ms {
            self.timers.status_next_ms = now_ms.saturating_add(STATUS_MS);
            self.timers.status_owed = [true; MAX_MASTERS];
        }
        let mut out = Vec::new();
        for i in 0..MAX_MASTERS {
            if !self.timers.status_owed[i] {
                continue;
            }
            match self.addrs[i] {
                Some(a) if !self.names[i].is_empty() => {
                    if self.timers.limit.allow(a.ip(), now_ms.max(0) as u64) {
                        log::info!("Sending status to {}", self.names[i]);
                        out.push(a);
                        self.timers.status_owed[i] = false;
                    }
                }
                _ if self.pending[i].is_some() => {}
                // `SV_MasterAddress` reads `NA_BAD`: nothing goes.
                _ => self.timers.status_owed[i] = false,
            }
        }
        out
    }

    /// `SV_MasterGameCompleteStatus` (0x808bbc4): what it prints and the masters to send
    /// the `gameCompleteStatus` packet to. One the heartbeat resolved first has no address
    /// in this table: it is named and sent nothing.
    pub fn game_complete_status(
        &mut self,
        dedicated: i32,
        now_ms: i32,
        resolve: Resolver,
    ) -> (String, Vec<SocketAddr>) {
        let (mut text, mut out) = (String::new(), Vec::new());
        if dedicated != 2 {
            return (text, out);
        }
        for i in 0..MAX_MASTERS {
            if self.names[i].is_empty() || self.marks[i] == Mark::Cleared {
                continue;
            }
            if self.marks[i] == Mark::Modified {
                self.marks[i] = Mark::Read;
                text.push_str(&format!("Resolving {}\n", self.names[i]));
                match resolve(&self.names[i]) {
                    Some(mut a) => {
                        a.set_port(self.port);
                        text.push_str(&format!("{} resolved to {a}\n", self.names[i]));
                        self.status_addrs[i] = Some(a);
                    }
                    None => {
                        text.push_str(&format!("Couldn't resolve address: {}\n", self.names[i]));
                        self.marks[i] = Mark::Cleared;
                        self.status_addrs[i] = None;
                        continue;
                    }
                }
            }
            text.push_str(&format!(
                "Sending gameCompleteStatus to {}\n",
                self.names[i]
            ));
            if let Some(a) = self.status_addrs[i]
                && self.allow(a, now_ms)
            {
                out.push(a);
            }
        }
        (text, out)
    }

    /// `SV_MasterShutdown` (0x808d268): one `flatline`, sent at once to the
    /// addresses already known.
    pub fn shutdown(&mut self, dedicated: i32, now_ms: i32) -> Vec<(SocketAddr, Vec<u8>)> {
        self.timers.next_ms = -9999;
        if dedicated != 2 {
            return Vec::new();
        }
        self.timers.next_ms = now_ms.saturating_add(HEARTBEAT_MS);
        (0..MAX_MASTERS)
            .filter_map(|i| self.beat(i, now_ms, FLATLINE))
            .collect()
    }
}

/// `NET_StringToAdr` for a master name: the first IPv4 address it resolves
/// to. [`Masters`] replaces the port with the protocol's either way.
#[expect(
    clippy::disallowed_methods,
    reason = "the master lookup thread; an admin's gameCompleteStatus waits"
)]
pub fn resolve(name: &str) -> Option<SocketAddr> {
    let host = name.rsplit_once(':').map_or(name, |(h, _)| h);
    (host, 0).to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Sender;
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    fn local(_: &str) -> Option<SocketAddr> {
        Some("127.0.0.1:29463".parse().unwrap())
    }

    /// Its address table holds only the names the heartbeat did not look up
    /// first; the heartbeat reaches every master.
    #[test]
    fn game_complete_status_reaches_only_masters_it_resolved_itself() {
        let mut m = Masters::default();
        m.set(0, "127.0.0.1");
        assert_eq!(m.heartbeat(2, 0, HEARTBEAT_GAME, local).len(), 1);
        m.set(1, "127.0.0.2");
        let (text, to) = m.game_complete_status(2, 1000, resolve);
        assert_eq!(
            text,
            "Sending gameCompleteStatus to 127.0.0.1\nResolving 127.0.0.2\n\
             127.0.0.2 resolved to 127.0.0.2:20510\n\
             Sending gameCompleteStatus to 127.0.0.2\n"
        );
        assert_eq!(to, vec!["127.0.0.2:20510".parse().unwrap()]);
        m.force();
        let sent = m.heartbeat(2, 2000, HEARTBEAT_GAME, local);
        assert_eq!(sent.len(), 2, "the command took no address away");
        assert_eq!(
            m.game_complete_status(1, 3000, local),
            (String::new(), vec![])
        );
    }

    #[test]
    fn heartbeats_only_on_dedicated_2_every_three_minutes() {
        let mut m = Masters::default();
        m.set(0, "127.0.0.1");
        assert!(m.heartbeat(1, 50, HEARTBEAT_GAME, local).is_empty());
        let out = m.heartbeat(2, 50, HEARTBEAT_GAME, local);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "127.0.0.1:20510".parse().unwrap());
        assert_eq!(out[0].1, b"\xff\xff\xff\xffheartbeat COD-1\n");
        assert!(
            m.heartbeat(2, 50 + HEARTBEAT_MS - 1, HEARTBEAT_GAME, local)
                .is_empty()
        );
        assert_eq!(
            m.heartbeat(2, 50 + HEARTBEAT_MS, HEARTBEAT_GAME, local)
                .len(),
            1
        );
        m.force();
        assert_eq!(
            m.heartbeat(2, 50 + HEARTBEAT_MS + 1000, HEARTBEAT_GAME, local)
                .len(),
            1
        );
    }

    /// A forced heartbeat is dropped, and the timer still runs from it.
    #[test]
    fn one_packet_a_second_to_a_master() {
        let mut m = Masters::default();
        m.set(0, "127.0.0.1");
        assert_eq!(m.heartbeat(2, 0, HEARTBEAT_GAME, local).len(), 1);
        m.force();
        assert!(m.heartbeat(2, 999, HEARTBEAT_GAME, local).is_empty());
        assert!(m.shutdown(2, 999).is_empty());
        assert!(m.game_complete_status(2, 999, local).1.is_empty());
        assert_eq!(m.shutdown(2, 1000).len(), 1);
        m.restart_clock();
        m.force();
        assert!(m.heartbeat(2, 999, HEARTBEAT_GAME, local).is_empty());
        m.restart_clock();
        assert!(m.heartbeat(2, 999, HEARTBEAT_GAME, local).is_empty());
        assert_eq!(m.heartbeat(2, 1000, HEARTBEAT_GAME, local).len(), 1);
    }

    #[test]
    fn the_protocols_master_sets_every_port() {
        let mut m = Masters::new(vcod_common::net::master::UO_MASTER);
        m.set(1, "127.0.0.2");
        let mut out = m.heartbeat(2, 0, HEARTBEAT_GAME, local);
        m.settle();
        out.extend(m.heartbeat(2, 50, HEARTBEAT_GAME, local));
        let to: Vec<String> = out.iter().map(|(a, _)| a.to_string()).collect();
        assert_eq!(to, ["127.0.0.2:20610", "127.0.0.1:20610"]);
        assert_eq!(m.name(0), "master.cod.pm");
    }

    #[test]
    fn flatline_ignores_the_timer_but_not_dedicated() {
        let mut m = Masters::default();
        m.set(0, "127.0.0.1");
        assert_eq!(m.heartbeat(2, 50, HEARTBEAT_GAME, local).len(), 1);
        let out = m.shutdown(2, 1050);
        assert_eq!(out[0].1, b"\xff\xff\xff\xffheartbeat flatline\n");
        assert!(Masters::default().shutdown(1, 0).is_empty());
    }

    #[test]
    fn a_lookup_holds_up_no_frame_and_a_failed_one_is_tried_again() {
        type Answers = (
            Sender<Option<SocketAddr>>,
            Mutex<Receiver<Option<SocketAddr>>>,
        );
        static ANSWERS: LazyLock<Answers> = LazyLock::new(|| {
            let (tx, rx) = channel();
            (tx, Mutex::new(rx))
        });
        fn slow(_: &str) -> Option<SocketAddr> {
            let rx = ANSWERS.1.lock().unwrap();
            rx.recv_timeout(Duration::from_secs(5)).ok()?
        }
        let mut m = Masters::default();
        let beat = |m: &mut Masters, now| m.heartbeat(2, now, HEARTBEAT_GAME, slow).len();
        assert_eq!(beat(&mut m, 0), 0);
        assert!(m.status(2, 0).is_empty());
        assert_eq!(beat(&mut m, 50), 0, "the lookup still runs");
        ANSWERS.0.send(local("")).unwrap();
        m.settle();
        assert_eq!(beat(&mut m, 100), 1, "the beat waited for the lookup");
        assert_eq!(m.status(2, 1100).len(), 1, "so did the status");

        m.set(0, "down.example");
        assert_eq!(beat(&mut m, HEARTBEAT_MS), 0);
        ANSWERS.0.send(None).unwrap();
        m.settle();
        assert_eq!(beat(&mut m, HEARTBEAT_MS + 50), 0, "a failed lookup");
        let mut ask = |now| m.game_complete_status(2, now, |_| None).0;
        assert_eq!(
            ask(HEARTBEAT_MS + 100),
            "Resolving down.example\nCouldn't resolve address: down.example\n"
        );
        assert_eq!(
            ask(HEARTBEAT_MS + 150),
            "",
            "the command's own name is empty"
        );
        assert_eq!(beat(&mut m, 2 * HEARTBEAT_MS), 0);
        ANSWERS.0.send(local("")).unwrap();
        m.settle();
        assert_eq!(beat(&mut m, 2 * HEARTBEAT_MS + 50), 1, "tried again");
        assert_eq!(m.game_complete_status(2, 3 * HEARTBEAT_MS, local).0, "");

        m.set(0, "old.example");
        let quick = |m: &mut Masters, now| m.heartbeat(2, now, HEARTBEAT_GAME, local).len();
        assert_eq!(quick(&mut m, 3 * HEARTBEAT_MS), 0);
        m.set(0, "new.example");
        m.settle();
        let late = quick(&mut m, 3 * HEARTBEAT_MS + 50);
        assert_eq!(late, 0, "the old name's address is not the new one's");
    }

    #[test]
    fn every_master_slot_is_sent_and_only_a_set_one_resolves_again() {
        static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());
        fn r(n: &str) -> Option<SocketAddr> {
            CALLS.lock().unwrap().push(n.to_string());
            let last = if n == DEFAULT_MASTER.host { 1 } else { 2 };
            Some(SocketAddr::from(([127, 0, 0, last], 29463)))
        }
        let mut m = Masters::default();
        m.set(Masters::index("SV_MASTER3").unwrap(), "other.example:1234");
        assert!(m.heartbeat(2, 0, HEARTBEAT_GAME, r).is_empty());
        m.settle();
        assert_eq!(m.heartbeat(2, 50, HEARTBEAT_GAME, r).len(), 2);
        m.force();
        assert_eq!(m.heartbeat(2, 1050, HEARTBEAT_GAME, r).len(), 2);
        let mut calls = CALLS.lock().unwrap().clone();
        calls.sort();
        assert_eq!(calls, [DEFAULT_MASTER.host, "other.example:1234"]);
        assert_eq!(Masters::index("sv_master6"), None);
        assert_eq!(Masters::index("sv_masterx"), None);
    }
}
