//! What a connection may ask of a server and what it is held to, on the CoD1,
//! CoD2 and CoD4 servers alike; no level runs. A rule is one test over the
//! three, a guard against a hostile client a row of [`hostile_rows`], what only
//! one game does a constant of [`Bare`]. The refusals' texts are each game's
//! own tests.

use std::cell::RefCell;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use super::bans::guid_of;
use super::clock_tests::{Cod1Player, Cod2Player, Player};
use super::conn::FrameOf;
use super::console::ConsoleGame;
use super::link::{Lan, PER_IP_CVAR, PER_IP_REFUSAL};
use super::ratelimit::{
    ADDR_BURST, ADDR_PERIOD, GLOBAL_BURST, GLOBAL_PERIOD, REPLY_BURST, REPLY_PERIOD,
};
use super::slot::{Link, NO_NETCHAN_TIMEOUT_S};
use super::{Engine, GameModule, StatusQuery};
use crate::cod2::{Cod2Config, Cod2Game, Cod2Server};
use crate::cod4::test_harness::Probe;
use crate::cod4::{Cod4Config, Cod4Game, Cod4Server};
use crate::rcon;
use crate::server::{Server, ServerConfig};
use vcod_common::net::connectionless::MAX_INFO_STRING;
use vcod_common::net::connectionless::{build_connect, build_oob};
use vcod_common::net::protocol::WireGame;
use vcod_common::net::{info_pairs, info_value_for_key, voice};

type Client<P> = <<P as Player>::Game as GameModule>::Client;

/// A server with no level, and what its game does its own way.
trait Bare: Player<Game: ConsoleGame> + 'static {
    type Frame;
    /// The version a client of another protocol is told.
    const VERSION: &'static str;
    /// Byte 0x92 of a command: a CoD1 client sends none past 127.
    const BYTE_92: char = '\'';
    /// `getinfo`'s `clients` and `sv_maxclients` with two of two public and
    /// one of two private slots held.
    const INFO_COUNTS: [&'static str; 2];
    /// Whether a reconnect `g_password` refuses keeps the old slot: 1.1 asks
    /// before it frees the slot, CoD2 and CoD4 after (`SV_FreeClient`).
    const REFUSED_KEEPS_SLOT: bool;
    /// The cvar of rcon's password, the replies with none set and to a
    /// wrong one.
    const RCON: [&'static str; 3];
    const BANNED: &'static str;
    /// How long a client that connects and says nothing more keeps his slot.
    const NO_MESSAGE_S: i32;
    /// The `disconnect`s a flood from no client draws: CoD2 alone sends any.
    const STRAY_REPLIES: u32;
    /// Whether a client that timed out leaves a zombie: CoD4's does
    /// (cod4-server-frame.md 3), the others free the slot at once.
    const TIMEOUT_ZOMBIE: bool = false;
    /// CoD1's protocols carry no voice.
    const VOICE: bool = true;

    fn bare(slots: usize) -> Engine<Self::Game>;
    fn set(sv: &mut Engine<Self::Game>, name: &str, value: &str);
    /// A game write of configstring `i`.
    fn write(sv: &mut Engine<Self::Game>, i: usize, value: &str);
    fn link(c: &Client<Self>) -> &Link<Self::Frame>;
    fn connect_packet(userinfo: &str) -> Vec<u8> {
        build_oob(&format!("connect \"{userinfo}\""))
    }
    /// The cmds that wait for the next frame: none where a cmd is thought
    /// as it arrives (CoD2, CoD4).
    fn waiting(_c: &Client<Self>) -> usize {
        0
    }
}

impl Bare for Cod1Player {
    type Frame = vcod_common::net::snapshot::SentSnapshot;
    const VERSION: &'static str = "1.1";
    const BYTE_92: char = '.';
    const INFO_COUNTS: [&'static str; 2] = ["2", "2"];
    const REFUSED_KEEPS_SLOT: bool = true;
    const RCON: [&'static str; 3] = ["rconPassword", rcon::NO_PASSWORD, rcon::BAD_PASSWORD];
    const BANNED: &'static str = "error\nEXE_ERR_BAD_CDKEY";
    const NO_MESSAGE_S: i32 = NO_NETCHAN_TIMEOUT_S;
    const STRAY_REPLIES: u32 = 0;
    const VOICE: bool = false;

    fn bare(slots: usize) -> Server {
        let cfg = ServerConfig {
            map: "mp_carentan".into(),
            hostname: "bare".into(),
            max_clients: slots,
            gametype: "dm".into(),
            trace: false,
            bots: 0,
            bots_shoot: false,
        };
        Server::new(cfg, Instant::now())
    }
    fn set(sv: &mut Server, name: &str, value: &str) {
        sv.set_cvar(name, value);
    }
    fn write(sv: &mut Server, i: usize, value: &str) {
        sv.core.configstrings[i] = value.into();
    }
    fn link(c: &Client<Self>) -> &Link<Self::Frame> {
        &c.link
    }
    fn connect_packet(userinfo: &str) -> Vec<u8> {
        build_connect(userinfo)
    }
    fn waiting(c: &Client<Self>) -> usize {
        c.pending.len()
    }
}

impl Bare for Cod2Player {
    type Frame = (i32, FrameOf<Cod2Game>);
    const VERSION: &'static str = "1.3";
    const INFO_COUNTS: [&'static str; 2] = ["3", "3"];
    const REFUSED_KEEPS_SLOT: bool = false;
    const RCON: [&'static str; 3] = [
        "rcon_password",
        rcon::LOGIN_NO_PASSWORD,
        rcon::LOGIN_INVALID,
    ];
    const BANNED: &'static str = "error\n\u{15}You are permanently banned from this server";
    const NO_MESSAGE_S: i32 = NO_NETCHAN_TIMEOUT_S;
    const STRAY_REPLIES: u32 = REPLY_BURST;

    fn bare(slots: usize) -> Cod2Server {
        let cfg = Cod2Config {
            map: "mp_toujane".into(),
            gametype: "dm".into(),
            hostname: "bare".into(),
            max_clients: slots,
            gametype_script: None,
        };
        let mut sv = Cod2Server::new(cfg, 7, Instant::now());
        sv.set_cvar("sv_pure", "0");
        sv.load(None).unwrap();
        sv
    }
    fn set(sv: &mut Cod2Server, name: &str, value: &str) {
        sv.set_cvar(name, value);
    }
    fn write(sv: &mut Cod2Server, i: usize, value: &str) {
        sv.set_configstring(i, value.into());
    }
    fn link(c: &Client<Self>) -> &Link<Self::Frame> {
        &c.link
    }
}

impl Bare for Probe {
    type Frame = (i32, FrameOf<Cod4Game>);
    const VERSION: &'static str = "1.7";
    const INFO_COUNTS: [&'static str; 2] = Cod2Player::INFO_COUNTS;
    const REFUSED_KEEPS_SLOT: bool = false;
    const RCON: [&'static str; 3] = Cod2Player::RCON;
    const BANNED: &'static str = Cod2Player::BANNED;
    /// `sv_connectTimeout`'s default.
    const NO_MESSAGE_S: i32 = 45;
    const STRAY_REPLIES: u32 = 0;
    const TIMEOUT_ZOMBIE: bool = true;

    fn bare(slots: usize) -> Cod4Server {
        let cfg = Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "bare".into(),
            max_clients: slots,
        };
        let mut sv = Cod4Server::new(cfg, 7);
        sv.set_cvar("sv_pure", "0");
        sv.load(None).unwrap();
        sv
    }
    fn set(sv: &mut Cod4Server, name: &str, value: &str) {
        sv.set_cvar(name, value);
    }
    fn write(sv: &mut Cod4Server, i: usize, value: &str) {
        sv.set_configstring(i, value.into());
    }
    fn link(c: &Client<Self>) -> &Link<Self::Frame> {
        &c.link
    }
}

type Case = (&'static str, Box<dyn FnOnce()>);

/// Runs every case, however many fail, and names those that did.
fn all_hold(cases: Vec<Case>) {
    let failed: Vec<&str> = cases
        .into_iter()
        .filter_map(|(name, run)| catch_unwind(AssertUnwindSafe(run)).is_err().then_some(name))
        .collect();
    assert!(failed.is_empty(), "broken: {failed:?}");
}

macro_rules! on_every_server {
    ($($(#[$doc:meta])* $test:ident: $rule:ident;)*) => {$(
        $(#[$doc])*
        #[test]
        fn $test() {
            all_hold(vec![
                ("CoD1", Box::new($rule::<Cod1Player>)),
                ("CoD2", Box::new($rule::<Cod2Player>)),
                ("CoD4", Box::new($rule::<Probe>)),
            ]);
        }
    )*};
}

on_every_server! {
    status_queries_have_a_burst_and_a_rate: queries;
    one_address_holds_its_share_of_the_slots: slots_of_an_address;
    a_connect_needs_its_protocol_and_its_own_challenge: protocol_and_challenge;
    a_connect_needs_g_password: password;
    private_slots_wait_for_their_password: private_slots;
    ping_limits_hold_off_the_lan: ping_limits;
    a_live_clients_slot_is_his_until_he_falls_silent: reconnects;
    a_loaded_players_first_snapshot_goes_at_once: entry;
    a_silent_client_times_out: timeouts;
    a_zombie_off_the_lan_hears_once_a_second: zombies;
    a_challenge_argument_adds_no_keys: challenge_argument;
    rcon_needs_its_password_and_has_a_window: rcon_window;
    rcon_runs_the_commands_every_console_has: console;
    a_long_configstring_arrives_whole: long_configstring;
    a_long_client_message_arrives_whole: long_client_message;
    a_client_between_levels_gets_his_gamestate: between_levels;
    a_hostile_client_costs_the_server_little_and_the_others_nothing: hostile;
}

const FRAME_MS: u64 = 50;
const IN: &str = "connectResponse";
const FULL: &str = "error\nEXE_SERVERISFULL";
const BAD_CHALLENGE: &str = "error\nEXE_BAD_CHALLENGE";
const BAD_PASSWORD: &str = "error\nGAME_INVALIDPASSWORD";

fn lan(host: u8, port: u16) -> SocketAddr {
    ([127, 0, 0, host], port).into()
}

fn wan(host: u8, port: u16) -> SocketAddr {
    ([198, 51, 100, host], port).into()
}

/// A bare server on a pinned clock, and the clients that play on it.
struct Rig<P: Bare> {
    sv: Engine<P::Game>,
    now: Instant,
    players: Vec<(SocketAddr, P)>,
}

impl<P: Bare> Rig<P> {
    fn new(slots: usize, sets: &[(&str, &str)]) -> Self {
        let mut sv = P::bare(slots);
        for (name, value) in sets {
            P::set(&mut sv, name, value);
        }
        let mut rig = Rig {
            sv,
            now: Instant::now(),
            players: Vec::new(),
        };
        // Off the clock's 0, where an unwritten challenge slot stands.
        rig.idle(100);
        rig
    }

    fn set(&mut self, name: &str, value: &str) {
        P::set(&mut self.sv, name, value);
    }

    /// One frame, the clients reading what it sent them: its packets.
    fn tick(&mut self) -> Vec<(SocketAddr, Vec<u8>)> {
        self.now += Duration::from_millis(FRAME_MS);
        self.sv.exec_console(self.now);
        self.sv.tick_frames(self.now, 1);
        let sent = self.sv.take_outgoing();
        for (to, pkt) in &sent {
            if let Some((_, p)) = self.players.iter_mut().find(|(from, _)| from == to) {
                p.receive(pkt, self.sv.core.sv_time_ms, self.now);
            }
        }
        sent
    }

    /// `ms` in which nobody says a word.
    fn idle(&mut self, ms: u64) {
        for _ in 0..ms / FRAME_MS {
            self.tick();
        }
    }

    /// `ms` in which every client sends a message a frame.
    fn play(&mut self, ms: u64) -> Vec<(SocketAddr, Vec<u8>)> {
        let mut sent = Vec::new();
        for _ in 0..ms / FRAME_MS {
            for i in 0..self.players.len() {
                self.speak(i);
            }
            sent.extend(self.tick());
        }
        sent
    }

    /// Client `i`'s next message.
    fn speak(&mut self, i: usize) {
        let (from, p) = &mut self.players[i];
        let from = *from;
        for pkt in p.packets(self.sv.core.sv_time_ms, self.now) {
            self.send(from, &pkt);
        }
    }

    /// A client in the world from `from`.
    fn join(&mut self, from: SocketAddr) {
        let p = P::join(&mut self.sv, from, self.now);
        self.players.push((from, p));
        self.play(4000);
        let seen = self.player(from).snapshot();
        assert!(seen.is_some(), "{from} is not in the world");
    }

    fn player(&mut self, from: SocketAddr) -> &mut P {
        let p = self.players.iter_mut().find(|(f, _)| *f == from);
        &mut p.unwrap().1
    }

    fn send(&mut self, from: SocketAddr, pkt: &[u8]) {
        self.sv.handle_packet(from, pkt, self.now);
    }

    /// The connectionless replies `pkt` draws, their last newline cut.
    fn replies(&mut self, from: SocketAddr, pkt: &[u8]) -> Vec<String> {
        self.sv.take_outgoing();
        self.send(from, pkt);
        let sent = self.sv.take_outgoing().into_iter();
        sent.filter(|(to, _)| *to == from)
            .filter_map(|(_, p)| p.strip_prefix(&[0xff; 4]).map(vcod_common::text::latin1))
            .map(|t| t.trim_end().to_string())
            .collect()
    }

    fn ask(&mut self, from: SocketAddr, line: &str) -> String {
        self.replies(from, &build_oob(line)).concat()
    }

    /// `getchallenge`'s answer, a frame after the last one: two on one clock
    /// share the table's oldest slot.
    fn challenge(&mut self, from: SocketAddr) -> String {
        self.tick();
        let reply = self.ask(from, "getchallenge");
        reply.trim_start_matches("challengeResponse ").to_string()
    }

    fn connect_on(&mut self, from: SocketAddr, qport: u16, challenge: &str, keys: &str) -> String {
        let protocol = <P::Game as GameModule>::wire(&self.sv).id().version;
        let ui = format!("\\protocol\\{protocol}\\qport\\{qport}\\challenge\\{challenge}{keys}");
        self.replies(from, &P::connect_packet(&ui)).concat()
    }

    /// `getchallenge` and `connect`, the qport off the port.
    fn connect(&mut self, from: SocketAddr, keys: &str) -> String {
        let challenge = self.challenge(from);
        self.connect_on(from, from.port(), &challenge, keys)
    }

    /// `SV_DropClient` for the client on `from`.
    fn drop_client(&mut self, from: SocketAddr, reason: &str) {
        let mut pkt = vec![0; 4];
        pkt.extend(self.link(from).netchan.qport.to_le_bytes());
        P::Game::drop_sender(&mut self.sv, from, &pkt, reason);
        self.sv.take_outgoing();
    }

    fn client(&self, from: SocketAddr) -> &Client<P> {
        let mut held = self.sv.core.clients.iter().flatten();
        let held = held.find(|c| P::link(c).addr == from);
        held.unwrap_or_else(|| panic!("no client on {from}"))
    }

    fn link(&self, from: SocketAddr) -> &Link<P::Frame> {
        P::link(self.client(from))
    }

    /// A query's reply past its first line, no limiter asked.
    fn status(&mut self, query: StatusQuery) -> String {
        let reply = P::Game::status(&mut self.sv, query, "x").unwrap();
        reply.split_once('\n').unwrap().1.to_string()
    }

    /// The names `getstatus` lists.
    fn names(&mut self) -> Vec<String> {
        let status = self.status(StatusQuery::Status);
        let line = |l: &str| {
            l.splitn(3, ' ')
                .nth(2)
                .unwrap_or(l)
                .trim_matches('"')
                .to_string()
        };
        status.lines().skip(1).map(line).collect()
    }
}

fn queries<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[]);
    let start = r.now;
    let a = wan(2, 5000);
    let ask = |r: &mut Rig<P>, from, i: u32| {
        let line = ["getstatus x", "getinfo x"][i as usize % 2];
        u32::from(!r.ask(from, line).is_empty())
    };
    let answered: u32 = (0..ADDR_BURST + 5).map(|i| ask(&mut r, a, i)).sum();
    assert_eq!(answered, ADDR_BURST, "one address");
    r.now += ADDR_PERIOD;
    assert_eq!(
        [ask(&mut r, a, 0), ask(&mut r, a, 1)],
        [1, 0],
        "a period on"
    );
    r.now = start + ADDR_PERIOD * 20;
    let many = |i: u32| SocketAddr::from(([10, 1, 0, i as u8], 5));
    let answered: u32 = (0..GLOBAL_BURST + 5).map(|i| ask(&mut r, many(i), i)).sum();
    assert_eq!(answered, GLOBAL_BURST, "many addresses");
    let challenge = r.ask(wan(3, 5), "getchallenge");
    assert!(challenge.starts_with("challengeResponse "), "{challenge:?}");
    r.now += GLOBAL_PERIOD;
    assert_eq!(ask(&mut r, wan(4, 5), 0), 1, "the global bucket drains");
}

fn slots_of_an_address<P: Bare>() {
    let at = |n: u16| wan(2, 5000 + n);
    let mut r = Rig::<P>::new(8, &[]);
    let challenges: Vec<String> = (0..5).map(|n| r.challenge(at(n))).collect();
    for (n, c) in (0..).zip(&challenges) {
        let want = if n < 4 { IN } else { PER_IP_REFUSAL };
        assert_eq!(r.connect_on(at(n), n, c, ""), want, "connect {n}");
    }
    assert_eq!(r.challenge(at(9)), PER_IP_REFUSAL);
    let held = r.challenge(at(0)).parse::<i32>();
    assert!(held.is_ok(), "a held socket asks again");
    assert_eq!(r.connect(wan(3, 1), ""), IN, "another address");
    r.set(PER_IP_CVAR, "0");
    assert_eq!(r.connect(at(9), ""), IN, "with the cap off");

    // One who connects and leaves on port after port.
    for (slots, share) in [(8, 4), (16, 8)] {
        let mut r = Rig::<P>::new(slots, &[]);
        for n in 0..share {
            assert_eq!(r.connect(at(n), ""), IN, "{slots} slots, connect {n}");
            r.drop_client(at(n), "EXE_DISCONNECTED");
        }
        assert_eq!(r.challenge(at(share)), PER_IP_REFUSAL, "{slots} slots");
        assert_eq!(
            r.connect(wan(3, 1), ""),
            IN,
            "{slots} slots, another address"
        );
        r.idle(2100);
        assert_eq!(r.connect(at(share), ""), IN, "{slots} slots, zombies gone");
    }
}

fn protocol_and_challenge<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[]);
    let (from, other) = (lan(1, 5000), lan(1, 5001));
    let c = r.challenge(from);
    let old = P::connect_packet(&format!("\\protocol\\99\\qport\\1\\challenge\\{c}"));
    let refusal = format!("error\nEXE_SERVER_IS_DIFFERENT_VER\u{15}{}", P::VERSION);
    assert_eq!(r.replies(from, &old), [refusal]);
    let never = c.parse::<i32>().unwrap().wrapping_add(1).to_string();
    assert_eq!(
        r.connect_on(from, 1, &never, ""),
        BAD_CHALLENGE,
        "never sent"
    );
    assert_eq!(
        r.connect_on(other, 1, &c, ""),
        BAD_CHALLENGE,
        "another port's"
    );
    assert!(r.names().is_empty());
    r.now += Duration::from_secs(3600);
    assert_eq!(r.connect_on(from, 1, &c, ""), IN, "an hour on");
}

fn password<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[("g_password", "secret")]);
    let from = lan(1, 5000);
    for keys in ["", "\\password\\wrong", "\\password\\Secret"] {
        assert_eq!(r.connect(from, keys), BAD_PASSWORD, "{keys:?}");
    }
    assert!(r.names().is_empty());
    assert_eq!(r.connect(from, "\\password\\secret"), IN);
    r.idle(3100);
    assert_eq!(r.connect(from, ""), BAD_PASSWORD, "a reconnect");
    assert_eq!(!r.names().is_empty(), P::REFUSED_KEEPS_SLOT);
}

fn private_slots<P: Bare>() {
    let sets = [("sv_privateClients", "2"), ("sv_privatePassword", "pp")];
    let mut r = Rig::<P>::new(4, &sets);
    let at = |n: u16| lan(n as u8, 5000 + n);
    assert_eq!(r.connect(at(1), ""), IN);
    assert_eq!(r.connect(at(2), "\\password\\wrong"), IN);
    assert_eq!(r.connect(at(3), ""), FULL, "the public slots are held");
    assert_eq!(r.connect(at(4), "\\password\\pp"), IN);
    let info = r.status(StatusQuery::Info);
    let count = |k| info_value_for_key(&info, k).unwrap_or("");
    let counts = ["clients", "sv_maxclients"].map(count);
    assert_eq!(counts, P::INFO_COUNTS, "clients and sv_maxclients");
    r.idle(3100);
    assert_eq!(r.connect(at(4), ""), IN, "a reconnect keeps a private slot");
    assert_eq!(r.names().len(), 3);
    r.set("sv_privatePassword", "");
    assert_eq!(r.connect(at(5), ""), IN, "no password matches an empty one");
    assert_eq!(r.connect(at(6), ""), FULL, "every slot is held");
}

fn ping_limits<P: Bare>() {
    let mut r = Rig::<P>::new(8, &[("sv_minPing", "100"), ("sv_maxPing", "250")]);
    let info = r.status(StatusQuery::Info);
    let shown = ["minPing", "maxPing"].map(|k| info_value_for_key(&info, k));
    assert_eq!(shown, [Some("100"), Some("250")]);
    for (from, ms, want) in [
        (wan(2, 1), 50, "error\nEXE_ERR_HIGH_PING_ONLY"),
        (lan(1, 1), 50, IN),
        (wan(3, 1), 400, "error\nEXE_ERR_LOW_PING_ONLY"),
        (wan(4, 1), 150, IN),
    ] {
        let c = r.challenge(from);
        r.idle(ms);
        assert_eq!(r.connect_on(from, 1, &c, ""), want, "{from} at {ms} ms");
    }
}

/// vcod's guard on retail's rule: a neighbour behind the player's address
/// who knows his qport gets the slot only once the player is silent.
fn reconnects<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[]);
    let (from, neighbour) = (lan(1, 5000), lan(1, 5001));
    r.join(from);
    let chan = &r.link(from).netchan;
    let (qport, own) = (chan.qport, chan.challenge.to_string());
    let foreign = r.challenge(neighbour);
    for password in ["", "secret"] {
        r.set("g_password", password);
        r.play(FRAME_MS);
        let reply = r.connect_on(neighbour, qport, &foreign, "");
        assert_eq!(reply, "", "a live player's slot, g_password {password:?}");
        let before = r.link(from).netchan.incoming_sequence;
        r.play(FRAME_MS);
        assert_eq!(r.link(from).netchan.incoming_sequence, before + 1);
    }
    r.set("g_password", "");
    assert_eq!(r.connect_on(from, qport, &own, ""), IN, "his own again");
    r.set("sv_reconnectlimit", "0");
    assert_eq!(r.connect_on(from, qport, &own, ""), IN, "no limit");
    r.set("sv_reconnectlimit", "3");
    assert_eq!(r.connect_on(from, qport, &own, ""), "", "too soon");
    r.idle(2500);
    assert_eq!(r.connect_on(neighbour, qport, &foreign, ""), "", "too soon");
    r.idle(700);
    assert_eq!(r.connect_on(neighbour, qport, &foreign, ""), IN, "silent");
    assert_eq!(r.names().len(), 1);
    assert_eq!(r.link(neighbour).netchan.challenge.to_string(), foreign);
}

/// `SV_ClientEnterWorld` ends the one second a loading client off the LAN is paced at (1.1
/// 0x80877d8, CoD2 0x808f628; CoD4 0x8172888).
fn entry<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[]);
    let from = wan(2, 5000);
    let player = P::join(&mut r.sv, from, r.now);
    r.players.push((from, player));
    let mut frames = 0;
    while r.player(from).snapshot().is_none() {
        r.play(FRAME_MS);
        frames += u32::from(P::Game::seat(&r.sv, 0).is_some_and(|s| s.active));
        assert!(r.sv.core.sv_time_ms < 20_000, "never in the world");
    }
    assert_eq!(frames, 1, "frames in the world without a snapshot");
}

/// `SV_CheckTimeouts`: the sixth frame past `sv_timeout` drops the client
/// (cod2-protocol.md 17.3).
fn timeouts<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[("sv_timeout", "3")]);
    let from = lan(1, 5000);
    r.join(from);
    let last = r.link(from).last_packet_ms;
    while !r.names().is_empty() {
        r.tick();
    }
    assert_eq!(r.sv.core.sv_time_ms - last, 3300, "dropped");
    let held = r.sv.core.clients.iter().flatten().count();
    assert_eq!(held, usize::from(P::TIMEOUT_ZOMBIE), "slots held");

    r.set("sv_timeout", "240");
    assert_eq!(r.connect(lan(2, 5000), ""), IN);
    r.idle(P::NO_MESSAGE_S as u64 * 1000);
    assert_eq!(r.names().len(), 1, "not before the timeout");
    r.idle(500);
    assert!(r.names().is_empty(), "no message ever came");

    let mut r = Rig::<P>::new(1, &[]);
    let (leaver, next) = (lan(3, 5000), lan(4, 5000));
    let challenge = r.challenge(next);
    for (seconds, held) in [("1", 20), ("0", 0)] {
        r.set("sv_zombietime", seconds);
        assert_eq!(r.connect(leaver, ""), IN);
        r.drop_client(leaver, "EXE_DISCONNECTED");
        let full = |_: &i32| {
            r.tick();
            r.connect_on(next, 1, &challenge, "") == FULL
        };
        let frames = (0..100).take_while(full).count();
        assert_eq!(frames, held, "sv_zombietime {seconds}");
        r.drop_client(next, "EXE_DISCONNECTED");
        r.idle(3100);
    }
}

/// Retail's 40 and 2 messages in `sv_zombietime` (cod2-protocol.md 17.3). The drop ends his
/// download, which would keep his pace.
fn zombies<P: Bare>() {
    for (commands, from, want) in [
        (&["disconnect"][..], lan(1, 5000), 40),
        (&["disconnect"], wan(2, 5000), 2),
        (&["download main/x.iwd", "disconnect"], wan(2, 5000), 2),
    ] {
        let mut r = Rig::<P>::new(4, &[]);
        r.join(from);
        for line in commands {
            r.player(from).command(line);
        }
        r.speak(0);
        let sent: usize = (0..60).map(|_| r.tick().len()).sum();
        assert_eq!(sent, want, "{commands:?} from {from}");
        assert!(r.player(from).dropped().is_some(), "{from}: no reason");
    }
}

/// `SV_UserMove`'s pure check (cod2-protocol.md 11.4, cod4-handshake.md 8). CoD1's is in
/// `server::client_msg`.
fn pure<P: Bare>() {
    for (commands, why) in [
        (&["vdr"][..], "EXE_CANNOTVALIDATEPURECLIENT"),
        (&["cp @ 1 2"], "EXE_UNPURECLIENTDETECTED"),
        (&["cp @ 1 2", "vdr"], "EXE_CANNOTVALIDATEPURECLIENT"),
    ] {
        let mut r = Rig::<P>::new(4, &[]);
        let from = lan(1, 5000);
        r.join(from);
        r.set("sv_pure", "1");
        for line in commands {
            r.player(from).command(line);
        }
        r.play(200);
        let got = r.player(from).dropped();
        assert_eq!(got, Some(format!("w \"{why}\"")), "{commands:?}");
    }
}

#[test]
fn a_pure_server_refuses_a_client_without_a_good_cp() {
    all_hold(vec![
        ("CoD2", Box::new(pure::<Cod2Player>)),
        ("CoD4", Box::new(pure::<Probe>)),
    ]);
}

fn challenge_argument<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[]);
    for query in ["getinfo", "getstatus"] {
        let reply = r.ask(lan(1, 5000), &format!("{query} x\\mapname\\Fake"));
        let info = reply.lines().nth(1).unwrap_or("");
        let key = |k| info_value_for_key(info, k).unwrap_or("");
        assert_eq!(key("challenge"), "xmapnameFake", "{query}: {info}");
        assert!(key("mapname").starts_with("mp_"), "{query}: {info}");
    }
}

/// CoD1's bare server reads no cvar table: `cvars::tests::the_serverinfo_keeps_what_a_browser_reads`
/// is its half.
#[test]
fn a_sets_cvar_is_shown_and_takes_no_pair_from_a_browser() {
    sets_in_the_info::<Cod2Player>();
    sets_in_the_info::<Probe>();
}

fn sets_in_the_info<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[]);
    let status = |r: &mut Rig<P>| r.ask(lan(1, 5000), "getstatus xyz");
    let stock = status(&mut r);
    let stock: Vec<(&str, &str)> = info_pairs(stock.lines().nth(1).unwrap());
    let long = |c: &str| c.repeat(700);
    for (line, shown) in [
        ("sets _Admin Joe".to_string(), Some("Joe")),
        (
            "sets _Admin a\\sv_hostname\\evil".to_string(),
            Some("asv_hostnameevil"),
        ),
        ("sets _Admin \"a;\\b\\c\"".to_string(), Some("abc")),
        ("set _Admin \"a\n0 0 \\\"\"".to_string(), Some("a0 0 ")),
        (format!("sets _Admin {}", long("x")), None),
        (
            format!("sets _Admin {}", &long("x")[..500]),
            Some(&long("x")[..500]),
        ),
    ] {
        let mut out = rcon::Redirect::default();
        r.sv.exec(&line, &mut out);
        let told = out
            .finish()
            .concat()
            .contains("_Admin is not in the server info");
        assert_eq!(told, shown.is_none(), "{line}");
        let reply = status(&mut r);
        let info = reply.lines().nth(1).unwrap();
        assert!(info.len() <= MAX_INFO_STRING, "{line}: {}", info.len());
        assert_eq!(reply.lines().count(), 2, "{line}: {reply}");
        let mut pairs = info_pairs(info);
        let at = pairs.iter().position(|(k, _)| *k == "_Admin");
        assert_eq!(at.map(|i| pairs.remove(i).1), shown, "{line}: {info}");
        assert_eq!(pairs, stock, "{line}");
    }
}

fn rcon_window<P: Bare>() {
    let _ = log::set_logger(&ToThread);
    log::set_max_level(log::LevelFilter::Info);
    let [cvar, unset, wrong] = P::RCON;
    let mut r = Rig::<P>::new(4, &[]);
    let from = lan(1, 5000);
    let answer = |text: &str| format!("print\n{}", text.trim_end());
    assert_eq!(r.ask(from, "rcon pw status"), answer(unset));
    r.set(cvar, "pw");
    r.now += Duration::from_millis(500);
    assert_eq!(r.ask(from, "rcon no bogus_cmd"), answer(wrong));
    r.now += Duration::from_millis(499);
    assert_eq!(r.ask(from, "rcon pw status"), "", "inside the window");
    r.now += Duration::from_millis(1);
    let status = r.ask(from, "rcon pw status");
    assert!(status.starts_with("print\nmap: mp_"), "{status:?}");
    for (line, reply) in [
        ("bogus_cmd x", "Unknown command \"bogus_cmd\""),
        ("say", "Usage: say <text>"),
        ("", ""),
    ] {
        r.now += Duration::from_millis(500);
        assert_eq!(
            r.ask(from, &format!("rcon pw {line}")),
            answer(reply).trim_end(),
            "{line:?}"
        );
    }

    r.join(lan(2, 5001));
    let ui = "userinfo \"\\name\\joe\\password\\s3cret\"";
    r.player(lan(2, 5001)).command(ui);
    r.play(500);
    LOGGED.take();
    let reply = r.ask(from, "rcon pw dumpuser joe");
    assert!(reply.contains("s3cret"), "{reply:?}");
    let log = LOGGED.take();
    assert!(
        log.contains("dumpuser joe") && !log.contains("s3cret"),
        "{log}"
    );
    r.sv.core.console.push_back("dumpuser joe".into());
    r.tick();
    let log = LOGGED.take();
    assert!(log.contains("s3cret"), "the server's own console: {log:?}");
}

/// Each command in capitals: names fold case. The replies go to the asker
/// alone.
fn console<P: Bare>() {
    let [cvar, ..] = P::RCON;
    let mut r = Rig::<P>::new(4, &[(cvar, "pw")]);
    let (from, player) = (lan(1, 5000), lan(2, 5001));
    r.join(player);
    r.player(player)
        .command("userinfo \"\\name\\^1j\\rate\\5000\"");
    r.play(500);
    let ask = |r: &mut Rig<P>, line: &str| {
        r.play(500);
        r.sv.take_outgoing();
        r.send(from, &build_oob(&format!("rcon pw {line}")));
        let mut text = String::new();
        for (to, pkt) in r.sv.take_outgoing() {
            let print = pkt.strip_prefix(&[0xff; 4]).map(vcod_common::text::latin1);
            let print = print.and_then(|t| t.strip_prefix("print\n").map(str::to_string));
            assert!(to == from || print.is_none(), "{line} answers {to}");
            text += &print.unwrap_or_default();
        }
        text
    };
    for (line, start) in [
        ("STATUS", "map: mp_"),
        ("SERVERINFO", "Server info settings:\ng_"),
        ("SYSTEMINFO", "System info settings:\n"),
        (
            "DUMPUSER J",
            "userinfo\n--------\nname                ^1j\n",
        ),
        ("LISTBOTS", "num team"),
        ("REMOVEBOT 0", "usage: removebot"),
        ("KICKBOT 0", "usage: removebot"),
        ("ADDBOT x", "usage: addbot"),
        ("KICK", "Usage: "),
        ("KICK nobody", "Player nobody is not on the server\n"),
        ("CLIENTKICK x", "Bad slot number: x\n"),
        ("CLIENTKICK 9", "Bad client slot: 9\n"),
        ("CLIENTKICK 3", "Client 3 is not active\n"),
        ("BANUSER a b", "Usage: banUser <player name>\n"),
        ("BANCLIENT", "Usage: banClient <client number>\n"),
        ("DUMPUSER", "Usage: info <userid>\n"),
        ("SAY", "Usage: say <text>\n"),
        ("EXEC", "exec <filename> : execute a script file\n"),
        (
            "VSTR a b",
            "vstr <variablename> : execute a variable command\n",
        ),
        ("CMDLIST KILLS", "killserver\n1 commands\n"),
    ] {
        let reply = ask(&mut r, line);
        assert!(reply.starts_with(start), "{line}: {reply:?}");
    }
    for line in ["HEARTBEAT", "SETA vt 5", "SAY hi there"] {
        assert_eq!(ask(&mut r, line), "", "{line}");
    }
    let reply = ask(&mut r, "EXEC ../server");
    assert!(reply.contains("couldn't exec ../server\n"), "{reply:?}");
    assert_eq!(
        ask(&mut r, "KICK all"),
        "Player all is not on the server\n0:^1j EXE_PLAYERKICKED\n"
    );
    assert_eq!(ask(&mut r, "CLIENTKICK 0"), "", "a zombie");
    assert_eq!(ask(&mut r, "KILLSERVER"), "");
    assert!(!r.sv.quit_requested());
    r.sv.push_console("QUIT");
    r.sv.exec_console(r.now);
    assert!(r.sv.quit_requested());
}

thread_local! {
    /// What this test's thread logged at `info` and above.
    static LOGGED: RefCell<String> = const { RefCell::new(String::new()) };
}

struct ToThread;

impl log::Log for ToThread {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        LOGGED.with_borrow_mut(|l| *l += &format!("{}\n", record.args()));
    }
    fn flush(&self) {}
}

/// Past 1023 bytes a client's command buffer cuts a `d`, and his messages
/// are keyed on what he read.
fn long_configstring<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[]);
    let from = lan(1, 5000);
    r.join(from);
    let text: String = (0..500).map(|i| format!("{i:5}")).collect();
    P::write(&mut r.sv, 900, &text);
    r.play(500);
    assert_eq!(r.player(from).configstring(900), text);
    let before = r.link(from).netchan.incoming_sequence;
    r.play(500);
    assert_eq!(r.link(from).netchan.incoming_sequence, before + 10);
}

/// Forty commands no acknowledge has come for, in one message.
fn long_client_message<P: Bare>() {
    let mut r = Rig::<P>::new(4, &[]);
    let from = lan(1, 5000);
    r.join(from);
    let ran = r.link(from).last_client_command;
    let mut x = 1;
    for _ in 0..39 {
        let mut letter = || (b'a' + vcod_common::rng::xorshift(&mut x) as u8 % 26) as char;
        let words: String = (0..56).map(|_| letter()).collect();
        r.player(from).command(&format!("say {words}"));
    }
    r.player(from)
        .command("userinfo \"\\name\\last\\rate\\25000\"");
    for (lost, commands) in [(Some(1), 0), (None, 40)] {
        let (time, now) = (r.sv.core.sv_time_ms, r.now);
        let pkts = r.player(from).packets(time, now);
        assert!(pkts.len() > 1, "{} packets", pkts.len());
        for (_, p) in pkts.iter().enumerate().filter(|(i, _)| Some(*i) != lost) {
            r.send(from, p);
        }
        let ran = r.link(from).last_client_command - ran;
        assert_eq!(ran, commands, "piece {lost:?} lost");
        assert_eq!(r.names()[0] == "last", lost.is_none());
    }
}

/// Every message of his is stale until the gamestate arrives, and it goes out
/// only in answer to one. A bare CoD1 server has no `map_restart`.
fn between_levels<P: Bare>() {
    for (lost, port) in [(200, 5000), (0, 5001)] {
        for restart in [false, true] {
            let mut r = Rig::<P>::new(4, &[]);
            let (from, to) = (lan(1, 5000), lan(1, port));
            let p = P::join(&mut r.sv, from, r.now);
            r.players.push((from, p));
            while r.names().is_empty() {
                r.play(FRAME_MS);
            }
            if restart {
                r.play(4000);
                r.sv.core.console.push_back("map_restart".into());
                r.tick();
                // Sent under the old level until the new one's gamestate.
                let ui = "userinfo \"\\name\\late\\rate\\25000\"";
                r.player(from).command(ui);
            }
            let start = r.sv.core.sv_time_ms;
            let mut sent = 0;
            while sent < lost {
                r.now += Duration::from_millis(FRAME_MS);
                let now = r.now;
                sent += r.player(from).packets(start, now).len();
            }
            r.players[0].0 = to;
            r.play(4000);
            let seen = r.player(to).snapshot();
            assert!(
                seen.is_some_and(|t| t - start > 3000),
                "{lost} lost, port {port}, restart {restart}: {start} to {seen:?}"
            );
            assert!(r.link(to).netchan.incoming_sequence as usize > lost);
            if restart {
                assert_eq!(r.names(), ["late"], "{lost} lost, port {port}");
            }
        }
    }
}

const HONEST: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)), 5002);
const HOSTILE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 5001);

type Row<P> = (&'static str, fn(&mut Rig<P>));

/// What [`HOSTILE`] does. A row asserts the bound on its cost; [`hostile`]
/// checks the honest player after each. A flood of `score ` is not here: its
/// scoreboard needs a level (each game's own flood test).
fn hostile_rows<P: Bare>() -> [Row<P>; 12] {
    [
        ("console commands sent as his own and as chat", |r| {
            let name = r.status(StatusQuery::Info);
            for line in [
                "quit",
                "killserver",
                "sv_hostname owned",
                "set sv_hostname owned",
                "toggle sv_hostname",
                "vstr sv_hostname",
                "wait 9",
                "exec server",
                "kick all",
                "say \";quit;set sv_hostname owned\"",
                "say \";toggle sv_hostname\"",
                "say a\nquit\nset sv_hostname owned",
                "say_team \"\";quit",
                "tell 0 ;killserver",
            ] {
                r.player(HOSTILE).command(line);
                r.play(500);
                assert!(!r.sv.quit_requested(), "{line:?}");
                assert_eq!(r.status(StatusQuery::Info), name, "{line:?}");
                assert_eq!(r.sv.core.console.len(), 0, "{line:?}");
            }
        }),
        ("connects refused, packets of no client", |r| {
            let refused = P::connect_packet("\\protocol\\99");
            let from = wan(2, 5000);
            for (pkt, want) in [(refused, REPLY_BURST), (vec![7; 40], P::STRAY_REPLIES)] {
                let sent: usize = (0..100).map(|_| r.replies(from, &pkt).len()).sum();
                assert_eq!(sent as u32, want, "{} bytes", pkt.len());
            }
            assert_eq!(r.connect(wan(3, 5000), ""), IN, "another address");
            r.now += REPLY_PERIOD;
            assert_eq!(r.connect(from, ""), IN, "the same one later");
        }),
        ("a connect on the challenge from before a ban", |r| {
            let from = wan(2, 5000);
            assert_eq!(r.connect(from, ""), IN);
            let old = r.link(from).netchan.challenge.to_string();
            r.drop_client(from, "EXE_PLAYERKICKED");
            r.play(3100);
            r.sv.core.bans.append(guid_of(Lan::Cod2, from), "");
            assert_eq!(r.connect_on(from, 5000, &old, ""), P::BANNED);
            assert_eq!(r.connect_on(from, 5000, &old, ""), BAD_CHALLENGE);
            assert_eq!(r.challenge(from), P::BANNED);
            assert_eq!(r.connect(wan(3, 5000), ""), IN, "another address");
        }),
        ("fifty donedl in a message", |r| {
            let before = r.link(HOSTILE).netchan.outgoing_sequence;
            for _ in 0..50 {
                r.player(HOSTILE).command("donedl");
            }
            r.speak(1);
            let sent = r.link(HOSTILE).netchan.outgoing_sequence - before;
            assert_eq!(sent, 1, "gamestates");
        }),
        ("a download that names no file", |r| {
            let mut longest = |line: &str| {
                r.player(HOSTILE).command(line);
                let sent = r.play(500).into_iter();
                let his = sent.filter(|(to, _)| *to == HOSTILE);
                his.map(|(_, p)| p.len()).max().unwrap()
            };
            let quiet = longest("stopdl");
            assert_eq!(longest("download"), quiet, "an answer");
            assert!(longest("download main/x") > quiet + 15, "no refusal");
        }),
        ("two hundred cmds in a frame", |r| {
            let before = r.link(HOSTILE).netchan.incoming_sequence;
            for _ in 0..200 {
                r.speak(1);
            }
            let read = r.link(HOSTILE).netchan.incoming_sequence - before;
            assert_eq!(read, 200, "messages");
            let waiting = P::waiting(r.client(HOSTILE));
            assert!(waiting <= 64, "{waiting} cmds wait");
            r.tick();
            let waiting = P::waiting(r.client(HOSTILE));
            assert!(waiting <= 2, "{waiting} cmds wait after a frame");
        }),
        ("a name of control characters", |r| {
            let name = "a\u{92}b\n0 0 \r\u{1b}[2Jc";
            let ui = format!("userinfo \"\\name\\{name}\\rate\\25000\"");
            r.player(HOSTILE).command(&ui);
            r.play(100);
            let names = r.names();
            assert_eq!(names.len(), 2, "{names:?}");
            assert_eq!(names[1], format!("a{}b0 0 [2Jc", P::BYTE_92));
            // The line of his drop is one the others' messages are keyed on.
            r.drop_client(HOSTILE, "EXE_PLAYERKICKED");
        }),
        ("pieces of messages that never end", |r| {
            let seq = r.link(HOSTILE).netchan.incoming_sequence;
            let own = r.link(HOSTILE).netchan.qport;
            let params = r.link(HOSTILE).netchan.params;
            let slots = r.sv.core.clients.iter().flatten().count();
            r.sv.take_outgoing();
            for i in 0..5000 {
                let pieces = params.packets(seq + 1 + i / 20, Some(own), &[0x55; 26_000]);
                r.send(HOSTILE, &pieces[i as usize % 20]);
                let from = wan((i % 250) as u8, 5000 + i as u16);
                r.send(from, &params.packets(1, Some(i as u16), &[0x55; 26_000])[0]);
            }
            let drawn = r.sv.take_outgoing().len() as u32;
            assert!(drawn <= P::STRAY_REPLIES * 250, "{drawn} replies");
            assert_eq!(r.sv.core.clients.iter().flatten().count(), slots);
            assert_eq!(r.link(HOSTILE).netchan.incoming_sequence, seq);
        }),
        ("a voice packet of 255 frames", voice_flood),
        ("datagrams that do not parse", garbage),
        ("messages forged from another port", forged),
        ("messages nobody reads, forged from far ahead", unread),
    ]
}

fn hostile<P: Bare>() {
    let run = |(name, row): Row<P>| -> Case {
        let case = move || {
            let mut r = Rig::<P>::new(8, &[]);
            r.join(HONEST);
            r.join(HOSTILE);
            row(&mut r);
            // The honest player alone from here on.
            r.players.truncate(1);
            let before = r.link(HONEST).netchan.incoming_sequence;
            let seen = r.player(HONEST).snapshot().unwrap();
            r.play(1000);
            let read = r.link(HONEST).netchan.incoming_sequence - before;
            assert_eq!(read, 20, "the honest player's messages");
            let now = r.player(HONEST).snapshot().unwrap();
            assert!(now - seen >= 900, "his snapshots: {seen} to {now}");
        };
        (name, Box::new(case))
    };
    all_hold(hostile_rows::<P>().into_iter().map(run).collect());
}

/// A talker still loading, whose frames go to everybody and carry short
/// lengths; from another port of his nothing is his, his keep-alive neither.
fn voice_flood<P: Bare>(r: &mut Rig<P>) {
    r.set("sv_voice", "1");
    r.player(HONEST)
        .command("userinfo \"\\name\\ears\\rate\\25000\\cl_voice\\1\"");
    let talker = lan(3, 5003);
    assert_eq!(r.connect(talker, ""), IN);
    r.play(100);
    let mut pkt = build_oob("v");
    pkt.extend([0, 0x8b, 0x13, 255]);
    pkt.extend([1, 0, 0x55].repeat(255));
    let last = r.link(talker).last_packet_ms;
    r.send(lan(3, 5004), &pkt);
    let heard = |sent: Vec<(SocketAddr, Vec<u8>)>| -> usize {
        let to_him = sent.iter().filter(|(to, _)| *to == HONEST);
        let voice = to_him.filter_map(|(_, p)| voice::oob_body(p.strip_prefix(&[0xff; 4])?));
        voice.map(|body| voice::parse_server(body).len()).sum()
    };
    assert_eq!(heard(r.play(100)), 0, "off another port");
    assert_eq!(r.link(talker).last_packet_ms, last, "his keep-alive");
    r.send(talker, &pkt);
    let want = if P::VOICE { voice::MAX_QUEUED } else { 0 };
    assert_eq!(heard(r.play(100)), want, "frames heard");
    assert_eq!(r.link(talker).last_packet_ms > last, P::VOICE);
}

/// Off a client still loading, the one CoD4 takes `stats` from.
fn garbage<P: Bare>(r: &mut Rig<P>) {
    r.set(P::RCON[0], "pw");
    r.set("sv_voice", "1");
    let loading = lan(3, 5003);
    assert_eq!(r.connect(loading, ""), IN);
    let q = r.link(loading).netchan.qport.to_le_bytes();
    let long = vec![b'x'; 2000];
    let oob: [&[&[u8]]; 18] = [
        &[],
        &[b"disconnect"],
        &[b"stats\0", &q[..1]],
        &[b"stats\0", &q],
        &[b"stats\0", &q, &[7], &long],
        &[b"stats\0", &q, &[255], &long],
        &[b"stats\0", &q, &[0, 1, 2]],
        &[b"v"],
        &[b"v\0", &q[..1]],
        &[b"v\0", &q, &[255]],
        &[b"v\0", &q, &[3, 255, 1]],
        &[b"rcon"],
        &[b"rcon pw"],
        &[b"rcon pw ", &long],
        &[b"connect"],
        &[b"connect ", &long],
        &[b"connect \"\\protocol\\1\\challenge\\-1\\qport\\0\""],
        &[b"getchallenge 0 \"", &long],
    ];
    let mut pkts: Vec<Vec<u8>> = vec![vec![], vec![1, 2, 3], vec![0xff; 3]];
    pkts.extend(oob.map(|parts| [&[0xff; 4], &*parts.concat()].concat()));
    let state = |r: &Rig<P>| {
        let l = r.link(loading);
        (l.netchan.incoming_sequence, l.reliable_ack)
    };
    let before = state(r);
    for pkt in &pkts {
        for from in [wan(9, 5009), loading] {
            r.send(from, pkt);
        }
        assert_eq!(state(r), before, "{:?}", pkt.escape_ascii().to_string());
    }
    assert_eq!(r.names().len(), 3);
}

/// A client message's packet with no ops, on `to`'s qport.
fn bare_message<P: Bare>(
    r: &Rig<P>,
    to: SocketAddr,
    seq: u32,
    id: u8,
    ack: i32,
    rel: i32,
) -> Vec<u8> {
    let mut p = seq.to_le_bytes().to_vec();
    p.extend(r.link(to).netchan.qport.to_le_bytes());
    p.push(id);
    p.extend(ack.to_le_bytes());
    p.extend(rel.to_le_bytes());
    p
}

fn server_id<P: Bare>(r: &Rig<P>) -> u8 {
    let id = info_value_for_key(&r.sv.core.configstrings[1], "sv_serverid");
    id.unwrap().parse().unwrap()
}

/// Messages off another port of the player's address: the netchan takes one
/// that reads, as NAT may move a port, and any other moves nothing.
fn forged<P: Bare>(r: &mut Rig<P>) {
    // A command he has yet to acknowledge.
    P::write(&mut r.sv, 900, "new");
    r.tick();
    let l = r.link(HOSTILE);
    let (ack, rel) = (
        l.netchan.outgoing_sequence as i32 - 1,
        l.netchan.reliable_sequence as i32,
    );
    assert!(l.reliable_ack < rel);
    let id = server_id(r);
    let state = |r: &Rig<P>| {
        let l = r.link(HOSTILE);
        (l.netchan.incoming_sequence, l.last_packet_ms)
    };
    let before = state(r);
    let forger = lan(1, 5011);
    let far = 0x7fff_fffe;
    for (what, seq, id, ack, rel) in [
        ("no ops", far, id, ack, rel),
        ("a fragment", far | 1 << 31, id, ack, rel),
        ("the level before a restart", far, id ^ 1, ack, rel),
        ("the level before this one", far, id ^ 0x10, 0, rel),
        ("a reliable ack of i32::MIN", far, id, ack, i32::MIN),
    ] {
        r.send(forger, &bare_message(r, HOSTILE, seq, id, ack, rel));
        assert_eq!(state(r), before, "{what}");
    }
    // Off another level a CoD4 client's commands run: one may read as any.
    let mut bytes = 1;
    for n in 0..200 {
        let mut pkt = bare_message(r, HOSTILE, far, id ^ 0x10, 0, rel);
        pkt.extend((0..40).map(|_| vcod_common::rng::xorshift(&mut bytes) as u8));
        r.send(forger, &pkt);
        assert_eq!(state(r), before, "garbage {n}");
    }

    // The scramble takes the acknowledge's low byte: his own message still
    // reads under another one.
    let (time, now) = (r.sv.core.sv_time_ms, r.now);
    let own = r.player(HOSTILE).packets(time, now).pop().unwrap();
    let acked = i32::from_le_bytes(own[7..11].try_into().unwrap());
    for ack in [acked + 0x10000, acked ^ i32::MIN] {
        let mut pkt = own.clone();
        pkt[7..11].copy_from_slice(&ack.to_le_bytes());
        r.send(forger, &pkt);
        assert_eq!(state(r), before, "message {ack} acknowledged");
    }
    r.send(forger, &own);
    let seq = r.link(forger).netchan.incoming_sequence;
    assert_eq!(seq, before.0 + 1, "his own message, his port moved");

    // Retail's clamp, which keeps the sequence.
    P::write(&mut r.sv, 900, "newer");
    r.tick();
    let l = r.link(forger);
    let ack = l.netchan.outgoing_sequence as i32 - 1;
    let rel = l.netchan.reliable_sequence as i32;
    assert!(l.reliable_ack < rel);
    r.send(forger, &bare_message(r, forger, seq + 1, id, ack, i32::MIN));
    let l = r.link(forger);
    let taken = (l.netchan.incoming_sequence, l.reliable_ack);
    assert_eq!(taken, (seq + 1, rel));
    // Another level's message past its gamestate asks for this one's once he is silent; an
    // acknowledge ahead of the server's commands passes, as on retail.
    r.idle(3000);
    let n = &r.link(forger).netchan;
    let (ack, rel) = (n.outgoing_sequence as i32 - 1, n.reliable_sequence as i32);
    r.send(
        forger,
        &bare_message(r, forger, seq + 2, id ^ 0x10, ack, rel + 5),
    );
    let l = r.link(forger);
    let taken = (l.netchan.incoming_sequence, l.reliable_ack);
    assert_eq!(taken, (seq + 2, rel + 5));
    assert_eq!(l.netchan.outgoing_sequence as i32, ack + 2, "a gamestate");
}

/// Another level's, one from before a restart, a loading client's and a zombie's: none moves
/// anything. A player's `serverId` never goes back, so he draws no gamestate either.
fn unread<P: Bare>(r: &mut Rig<P>) {
    const FAR: u32 = 0x7fff_fff0;
    let id = server_id(r);
    let loading = lan(3, 5003);
    assert_eq!(r.connect(loading, ""), IN);
    for (what, to, id) in [
        ("another level's", HONEST, id + 0x20),
        ("another level's", HOSTILE, id + 0x20),
        ("from before a restart", HOSTILE, id ^ 1),
        ("a loading client's", loading, id),
        ("a loading client's of another level", loading, id + 0x20),
    ] {
        let state = |r: &Rig<P>| {
            let l = r.link(to);
            let seq = l.netchan.incoming_sequence;
            let sent = (to != loading).then_some(l.netchan.outgoing_sequence);
            (seq, l.reliable_ack, l.last_packet_ms, sent)
        };
        r.tick();
        let before = state(r);
        let n = &r.link(to).netchan;
        let (ack, rel) = (n.outgoing_sequence as i32 - 1, n.reliable_sequence as i32);
        let pkt = bare_message(r, to, FAR, id, ack, rel + 5);
        r.send(SocketAddr::new(to.ip(), 5011), &pkt);
        assert_eq!(state(r), before, "{what}, to {to}");
    }
    // A CoD4 gamestate goes out at the rate, a piece at a time.
    r.play(2000);

    let n = &r.link(HOSTILE).netchan;
    let (ack, rel) = (n.outgoing_sequence as i32 - 1, n.reliable_sequence as i32);
    let pkt = bare_message(r, HOSTILE, FAR, id, ack, rel + 5);
    r.drop_client(HOSTILE, "EXE_PLAYERKICKED");
    r.send(lan(1, 5011), &pkt);
    r.idle(200);
    let reason = r.player(HOSTILE).dropped();
    assert!(reason.is_some(), "the zombie never read his reason");
}
