//! The restart at the clock's limit, played on every game: a client, two
//! bots and a master before it and after it.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::{Engine, GameModule};
use crate::cod2::{Cod2Config, Cod2Game, Cod2Server};
use crate::cod4::test_harness::Probe;
use crate::cod4::{Cod4Config, Cod4Game, Cod4Server};
use crate::server::{Cod1Game, Server, ServerConfig};
use vcod_common::net::configstring::ConfigstringJoin;
use vcod_common::net::msg::{NULL_USERCMD, UserCmd};
use vcod_common::net::netchan::NetchanParams;
use vcod_common::net::{NetClient, NetEvent, Transport};

const ADDR: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 28961);
const MASTER: &str = "127.0.0.2";
const LIMIT_MS: i32 = 0x7000_0000;
const REASON: &str = "EXE_SERVERRESTARTTIMEWRAP";

/// A game's client, in process.
pub(super) trait Player: Sized {
    type Game: GameModule;
    fn join(sv: &mut Engine<Self::Game>, from: SocketAddr, now: Instant) -> Self;
    /// Queues a reliable command for the next message.
    fn command(&mut self, text: &str);
    /// His next message, with a cmd newer than the last once he is in the
    /// world, and what else his client has to send.
    fn packets(&mut self, sv_time: i32, now: Instant) -> Vec<Vec<u8>>;
    fn receive(&mut self, pkt: &[u8], sv_time: i32, now: Instant);
    /// The newest snapshot's `serverTime`.
    fn snapshot(&self) -> Option<i32>;
    fn configstring(&self, i: usize) -> String;
    /// Why the server ended the connection, once it has.
    fn dropped(&self) -> Option<String>;
}

struct Rig<P: Player> {
    sv: Engine<P::Game>,
    now: Instant,
    player: P,
    to_master: Vec<String>,
}

impl<P: Player> Rig<P> {
    /// A turn of the binary's loop.
    fn frame(&mut self) {
        for pkt in self.player.packets(self.sv.core.sv_time_ms, self.now) {
            self.sv.handle_packet(ADDR, &pkt, self.now);
        }
        self.now += Duration::from_millis(50);
        self.sv.exec_console(self.now);
        self.sv.tick_frames(self.now, 1);
        for (to, pkt) in self.sv.take_outgoing() {
            if to == ADDR {
                self.player.receive(&pkt, self.sv.core.sv_time_ms, self.now);
            } else if to.ip().to_string() == MASTER {
                self.to_master.push(vcod_common::text::latin1(&pkt[4..]));
            }
        }
    }

    /// Frames until the player has 20 new snapshots.
    fn play(&mut self, what: &str) {
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..200 {
            self.frame();
            seen.extend(self.player.snapshot());
            if seen.len() == 20 {
                return;
            }
        }
        panic!("{what}: {} snapshots in 10 s", seen.len());
    }

    fn clients(&self) -> usize {
        self.sv.core.clients.iter().flatten().count()
    }
}

/// `sv` has its level up and two bots, its clock a few seconds short of the
/// limit and `dedicated` 2.
fn restarts_at_the_limit<P: Player>(mut sv: Engine<P::Game>) {
    let now = Instant::now();
    let player = P::join(&mut sv, ADDR, now);
    let mut rig = Rig {
        sv,
        now,
        player,
        to_master: Vec::new(),
    };
    rig.play("before the limit");
    assert_eq!(rig.clients(), 3, "the player and the bots");
    let old = rig.sv.core.sv_time_ms;
    rig.sv.core.run.temp_bans.add(vec![7.into()], old);
    rig.sv.core.bans.append(8, "cheat");
    for k in 0..1024 {
        let from = SocketAddr::from(([10, 0, (k >> 8) as u8, k as u8], 28960));
        rig.sv.core.challenges.issue(from, old, || k);
    }
    rig.to_master.clear();

    while rig.player.dropped().is_none() {
        assert!(rig.sv.core.sv_time_ms <= LIMIT_MS + 100, "past the limit");
        rig.frame();
    }
    let why = rig.player.dropped().unwrap();
    assert!(why.contains(REASON), "{why}");
    assert!(rig.to_master[0].contains("flatline"), "{:?}", rig.to_master);
    assert_eq!(rig.sv.core.sv_time_ms, 0);
    assert_eq!(rig.clients(), 0);
    assert!(
        !rig.sv.core.run.temp_bans.banned(&[7.into()], 0, 300.0),
        "banned"
    );
    assert!(rig.sv.core.bans.is_banned(8), "a permanent ban is gone");
    let late: [SocketAddr; 2] = [([10, 1, 0, 1], 1).into(), ([10, 1, 0, 2], 1).into()];
    for from in late {
        rig.sv.core.challenges.issue(from, 1000, || 1);
    }
    let held = late.map(|a| rig.sv.core.challenges.open(a).is_some());
    assert_eq!(held, [true; 2], "two players' challenges");

    rig.to_master.clear();
    rig.frame();
    assert!(P::Game::level_up(&rig.sv), "the map is loaded again");
    rig.player = P::join(&mut rig.sv, ADDR, rig.now);
    rig.play("after the restart");
    assert!(rig.player.snapshot().unwrap() < 20_000);
    assert_eq!(rig.clients(), 3, "the player and the bots again");
    rig.sv.core.sv_time_ms += crate::master::HEARTBEAT_MS;
    rig.frame();
    let beat = rig
        .to_master
        .iter()
        .any(|m| m.starts_with("heartbeat COD-"));
    assert!(beat, "{:?}", rig.to_master);
}

#[derive(Clone, Default)]
pub(super) struct Queues(Rc<RefCell<[VecDeque<Vec<u8>>; 2]>>);

impl Transport for Queues {
    fn try_recv(&mut self, buf: &mut [u8]) -> Option<usize> {
        let p = self.0.borrow_mut()[0].pop_front()?;
        buf[..p.len()].copy_from_slice(&p);
        Some(p.len())
    }
    fn send(&mut self, data: &[u8]) {
        self.0.borrow_mut()[1].push_back(data.to_vec());
    }
    fn server_addr(&self) -> Option<SocketAddr> {
        Some(ADDR)
    }
}

pub(super) struct Cod1Player {
    cl: NetClient<Queues>,
    queues: Queues,
    cmd_time: i32,
    said: String,
    dropped: Option<String>,
}

impl Cod1Player {
    fn pump(&mut self, now: Instant) {
        for e in self.cl.pump_at(now) {
            match e {
                // 1.1's `w` names no reason: an `e` ahead of it does.
                NetEvent::ServerCommand(c) if c[0] == "e" => self.said = c[1].clone(),
                NetEvent::Dropped(_) => self.dropped = Some(self.said.clone()),
                _ => {}
            }
        }
    }
}

impl Player for Cod1Player {
    type Game = Cod1Game;

    fn join(sv: &mut Server, _: SocketAddr, now: Instant) -> Self {
        let queues = Queues::default();
        let wire = Cod1Game::wire(sv);
        Cod1Player {
            cl: NetClient::start_with_protocol(queues.clone(), now, 0x2001, wire),
            queues,
            cmd_time: 0,
            said: String::new(),
            dropped: None,
        }
    }
    fn command(&mut self, text: &str) {
        self.cl.send_reliable(text);
    }
    fn packets(&mut self, _: i32, now: Instant) -> Vec<Vec<u8>> {
        self.pump(now);
        self.cmd_time = next_cmd(self.cmd_time, self.snapshot());
        self.cl.send_cmds(&[UserCmd {
            server_time: self.cmd_time,
            ..NULL_USERCMD
        }]);
        std::mem::take(&mut self.queues.0.borrow_mut()[1]).into()
    }
    fn receive(&mut self, pkt: &[u8], _: i32, now: Instant) {
        self.queues.0.borrow_mut()[0].push_back(pkt.to_vec());
        self.pump(now);
    }
    fn snapshot(&self) -> Option<i32> {
        Some(self.cl.snapshots().newest()?.server_time.raw())
    }
    fn configstring(&self, i: usize) -> String {
        self.cl.configstring(i).to_string()
    }
    fn dropped(&self) -> Option<String> {
        self.dropped.clone()
    }
}

/// The time of a client's next cmd, his last one's and his newest snapshot's
/// given.
fn next_cmd(last: i32, snapshot: Option<i32>) -> i32 {
    snapshot.map_or(0, |t| (t + 50).max(last + 1))
}

pub(super) struct Cod2Player {
    cl: vcod_cod2::net::Client,
    cmd_time: i32,
    join: ConfigstringJoin,
    changed: HashMap<usize, String>,
}

impl Player for Cod2Player {
    type Game = Cod2Game;

    fn join(sv: &mut Cod2Server, from: SocketAddr, now: Instant) -> Self {
        Cod2Player {
            cl: crate::cod2::tests::connect_from(sv, from, now),
            cmd_time: 0,
            join: Default::default(),
            changed: Default::default(),
        }
    }
    fn command(&mut self, text: &str) {
        self.cl.add_reliable(text);
    }
    fn packets(&mut self, _: i32, _: Instant) -> Vec<Vec<u8>> {
        self.cmd_time = next_cmd(self.cmd_time, self.snapshot());
        let cmd = (self.cl.parser.gamestate.is_some()).then(|| self.cl.idle_cmd(self.cmd_time));
        self.cl.build_packets(cmd.as_slice()).unwrap()
    }
    fn receive(&mut self, pkt: &[u8], _: i32, _: Instant) {
        if pkt.starts_with(&[0xff; 4]) {
            return;
        }
        let read = self.cl.receive(pkt).unwrap();
        for (_, text) in read.map_or_else(Vec::new, |r| r.commands) {
            let text = self.join.feed(&text);
            self.changed
                .extend(text.map(|(i, t)| (i, vcod_common::text::latin1(&t))));
        }
    }
    fn snapshot(&self) -> Option<i32> {
        Some(self.cl.parser.snapshot()?.server_time.raw())
    }
    fn configstring(&self, i: usize) -> String {
        let sent = || Some(self.cl.parser.gamestate.as_ref()?.configstring(i as u16));
        let changed = self.changed.get(&i).cloned();
        changed.unwrap_or_else(|| sent().unwrap_or_default().to_string())
    }
    fn dropped(&self) -> Option<String> {
        let p = &self.cl.parser;
        let last = p.server_command(p.server_command_sequence);
        last.starts_with(b"w ")
            .then(|| vcod_common::text::latin1(last))
    }
}

impl Player for Probe {
    type Game = Cod4Game;

    fn join(sv: &mut Cod4Server, from: SocketAddr, now: Instant) -> Self {
        let mut p = Probe::new("clock", 0, from.port(), 0, &[]);
        p.addr = from;
        Probe::join(&mut p, sv, now);
        p
    }
    fn command(&mut self, text: &str) {
        assert!(Probe::command(self, text), "no gamestate yet");
    }
    fn packets(&mut self, sv_time: i32, _: Instant) -> Vec<Vec<u8>> {
        let pkt = self.packet(sv_time);
        let seq = u32::from_le_bytes(pkt[..4].try_into().unwrap());
        let qport = u16::from_le_bytes([pkt[4], pkt[5]]);
        let mut pkts = self.due_stats();
        pkts.extend(NetchanParams::COD2.packets(seq, Some(qport), &pkt[6..]));
        pkts
    }
    fn receive(&mut self, pkt: &[u8], sv_time: i32, _: Instant) {
        Probe::receive(self, sv_time, pkt);
    }
    fn snapshot(&self) -> Option<i32> {
        Some(self.snapshots().last()?.server_time.raw())
    }
    fn configstring(&self, i: usize) -> String {
        Probe::configstring(self, i as u16)
    }
    fn dropped(&self) -> Option<String> {
        let last = self.server_commands().pop()?;
        last.starts_with("w ").then_some(last)
    }
}

#[test]
fn a_cod1_server_restarts_at_the_clocks_limit() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let map = "mp_carentan";
    let mut sv = Server::new(
        ServerConfig {
            map: map.into(),
            hostname: "clock".into(),
            max_clients: 4,
            gametype: "dm".into(),
            test_entities: 0,
            trace: false,
            bots: 2,
            bots_shoot: false,
        },
        Instant::now(),
    );
    let p = crate::server::install_protocol(&fs);
    sv.set_protocol(p);
    sv.set_cvar("dedicated", "2");
    sv.set_cvar("sv_master1", MASTER);
    sv.build_nav_in_background(true);
    sv.core.sv_time_ms = LIMIT_MS - 5000;
    let bsp = vcod_common::mapworld::find(&fs, map).unwrap();
    sv.load_world(crate::world::World::try_from_bsp(&bsp, Some(&fs), p).unwrap());
    sv.load_scripts(Rc::new(fs)).unwrap();
    restarts_at_the_limit::<Cod1Player>(sv);
}

#[test]
fn a_cod2_server_restarts_at_the_clocks_limit() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let cfg = Cod2Config {
        map: "mp_toujane".into(),
        gametype: "dm".into(),
        hostname: "clock".into(),
        max_clients: 4,
        gametype_script: None,
    };
    let mut sv = Cod2Server::new(cfg, 7, Instant::now());
    sv.exec_default_cfg(&fs);
    sv.set_cvar("sv_pure", "0");
    sv.set_cvar("dedicated", "2");
    sv.set_cvar("sv_master1", MASTER);
    sv.core.sv_time_ms = LIMIT_MS - 5000;
    sv.load(Some(Rc::new(fs))).unwrap();
    sv.add_peaceful_bots(2);
    restarts_at_the_limit::<Cod2Player>(sv);
}

#[test]
fn a_cod4_server_restarts_at_the_clocks_limit() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let cfg = Cod4Config {
        map: "mp_crash".into(),
        gametype: "dm".into(),
        hostname: "clock".into(),
        max_clients: 4,
    };
    let mut sv = Cod4Server::new(cfg, 7);
    sv.set_cvar("sv_pure", "0");
    sv.set_cvar("dedicated", "2");
    sv.set_cvar("sv_master1", MASTER);
    sv.core.sv_time_ms = LIMIT_MS - 5000;
    sv.load(Some(&install)).unwrap();
    sv.add_peaceful_bots(2);
    restarts_at_the_limit::<Probe>(sv);
}
