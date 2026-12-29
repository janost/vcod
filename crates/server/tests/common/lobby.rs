//! The one frame loop of the client-driven tests, for any number of clients.

use super::{
    ADDR, ClientEnd, CmdInput, Cmds, FRAME_MS, Join, ProbeHold, Queues, SentPackets, echo_weapon,
    holding,
};
use std::cell::RefCell;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vcod_common::net::msg::{PlayerState, UserCmd};
use vcod_common::net::snapshot::Snapshot;
use vcod_common::net::{NetClient, NetEvent, NetState};
use vcod_server::Server;

/// One server frame's packets: the peers' queues handed in `order` (indices into `peers`),
/// a tick, and each reply queued for the address it is for. Returns what the server sent.
pub fn exchange(
    sv: &mut Server,
    peers: &[(SocketAddr, &Rc<RefCell<Queues>>)],
    order: impl IntoIterator<Item = usize>,
    now: Instant,
) -> SentPackets {
    let packets = order.into_iter().flat_map(|i| queued(peers[i])).collect();
    deliver(sv, peers, packets, now)
}

/// The packets a peer has sent and the server not yet read.
fn queued((addr, q): (SocketAddr, &Rc<RefCell<Queues>>)) -> Vec<(SocketAddr, Vec<u8>)> {
    q.borrow_mut()
        .to_server
        .drain(..)
        .map(|p| (addr, p))
        .collect()
}

/// [`exchange`] with the packets already in the order the server reads them.
fn deliver(
    sv: &mut Server,
    peers: &[(SocketAddr, &Rc<RefCell<Queues>>)],
    packets: SentPackets,
    now: Instant,
) -> SentPackets {
    for (addr, p) in packets {
        sv.handle_packet(addr, &p, now);
    }
    sv.tick(now);
    let sent = sv.take_outgoing();
    for (to, p) in &sent {
        let (_, q) = peers
            .iter()
            .find(|peer| peer.0 == *to)
            .unwrap_or_else(|| panic!("a reply for {to}, which is no client's"));
        q.borrow_mut().to_client.push_back(p.clone());
    }
    sent
}

/// The probes' direct input (`--probe-uo-weapon direct`): the last `f "PROBE_IN <buttons>
/// <wbuttons> <up> [<forward> <right>]"`, and the weapon of the last `a <weapon>`.
#[derive(Default, Clone, Copy)]
pub struct DirectInput {
    pub buttons: u8,
    pub wbuttons: u8,
    pub up: i8,
    pub forward: i8,
    pub right: i8,
    pub weapon: Option<u8>,
}

impl DirectInput {
    pub fn command(&mut self, tokens: &[String]) {
        match tokens.first().map(String::as_str) {
            Some("a") => self.weapon = tokens.get(1).and_then(|w| w.parse().ok()),
            Some("f") => {
                let Some(rest) = tokens.get(1).and_then(|t| t.strip_prefix("PROBE_IN ")) else {
                    return;
                };
                let mut n = rest.split_whitespace().map(|v| v.parse::<i32>().ok());
                let mut next = || n.next().flatten();
                let (Some(buttons), Some(wbuttons), Some(up)) = (next(), next(), next()) else {
                    return;
                };
                (self.buttons, self.wbuttons, self.up) = (buttons as u8, wbuttons as u8, up as i8);
                self.forward = next().unwrap_or(0) as i8;
                self.right = next().unwrap_or(0) as i8;
            }
            _ => {}
        }
    }

    pub fn apply(&self, cmds: &mut [UserCmd]) {
        for c in cmds {
            (c.buttons, c.wbuttons) = (self.buttons, self.wbuttons);
            (c.forward, c.right, c.up) = (self.forward, self.right, self.up);
            if let Some(w) = self.weapon {
                c.weapon = w;
            }
        }
    }
}

/// One client of a [`Lobby`].
pub struct Peer {
    pub addr: SocketAddr,
    pub q: Rc<RefCell<Queues>>,
    pub cl: NetClient<ClientEnd>,
    /// `None` for a client that never answers a menu and stays the spectator the connect made.
    pub join: Option<Join>,
    pub hold: ProbeHold,
    pub input: DirectInput,
    /// A capture's logged inputs ([`super::Cmds::inputs`]), which override the script's once
    /// there are any.
    pub pressed: Vec<(i32, CmdInput)>,
    spawned: bool,
}

impl Peer {
    /// Whether the newest snapshot has him playing.
    pub fn live(&self) -> bool {
        self.cl
            .snapshots()
            .newest()
            .is_some_and(|s| s.ps.field_i32(self.cl.protocol(), "pm_type") == 0)
    }

    pub fn ps(&self) -> &PlayerState {
        &self.cl.snapshots().newest().expect("a snapshot").ps
    }

    pub fn num(&self) -> usize {
        self.ps().field_i32(self.cl.protocol(), "clientNum") as usize
    }

    /// Whether his join, if he has one, has settled.
    pub fn settled(&self, now: Instant) -> bool {
        self.join.as_ref().is_none_or(|j| j.settled(now))
    }

    /// Whether he has played yet, dead or alive since.
    pub fn spawned(&mut self) -> bool {
        self.spawned |= self.live();
        self.spawned
    }

    /// The empty cmd of a client that does not play yet.
    pub fn send_idle(&mut self) {
        if let Some(c) = self.cl.send_frame(&UserCmd::default()) {
            self.hold.last = c.server_time;
        }
    }

    /// A net probe's frame, unsent: [`ProbeHold`]'s cmds under the direct input or the logged
    /// one while he plays, else `None` with the empty cmd sent.
    pub fn probe_cmds(&mut self) -> Option<Vec<UserCmd>> {
        if !self.live() {
            self.send_idle();
            return None;
        }
        let mut cmds = self.hold.cmds(&self.cl, self.input.buttons);
        self.input.apply(&mut cmds);
        self.press(&mut cmds);
        Some(cmds)
    }

    /// The logged inputs on `cmds`, once there are any.
    pub fn press(&self, cmds: &mut [UserCmd]) {
        if !self.pressed.is_empty() {
            for c in cmds {
                let i = self.pressed.partition_point(|e| e.0 <= c.server_time);
                (c.buttons, c.wbuttons, c.up) =
                    i.checked_sub(1).map_or((0, 0, 0), |i| self.pressed[i].1);
            }
        }
    }

    /// Takes the cmd times and inputs of `who`'s `CMDS` lines in `capture`.
    pub fn replay(&mut self, capture: &str, who: &str) {
        let cmds = Cmds::parse(capture, who);
        (self.hold.framed, self.hold.times, self.hold.ran) = (true, cmds.times(), cmds.ran());
        self.pressed = cmds.inputs();
    }

    /// [`Peer::probe_cmds`] for a probe that holds the view its placement gave
    /// ([`ProbeHold::base`]) and sends the empty cmd until it has one.
    pub fn placed_cmds(&mut self) -> Option<Vec<UserCmd>> {
        if self.hold.base.is_none() || self.cl.state() != NetState::Active {
            self.send_idle();
            return None;
        }
        let mut cmds = self.hold.cmds(&self.cl, 0);
        self.press(&mut cmds);
        Some(cmds)
    }

    pub fn send_probe(&mut self) {
        if let Some(cmds) = self.probe_cmds() {
            self.cl.send_cmds(&cmds);
        }
    }

    /// One cmd a snapshot, stamped with its time and at its view, from the spawn on. It keeps
    /// the weapon in hand: an `a` line is not answered.
    pub fn send_snap(&mut self) {
        if !self.spawned() {
            self.cl.send_frame(&UserCmd::default());
            return;
        }
        let p = self.cl.protocol();
        let Some(s) = self.cl.snapshots().newest() else {
            return;
        };
        let t = s.server_time.raw();
        if t <= self.hold.last {
            return;
        }
        let view = s.ps.viewangles(p);
        let angles = std::array::from_fn(|i| {
            let da = s.ps.field_i32(p, &format!("delta_angles[{i}]"));
            (super::angle_to_short(view[i]) - da) & 0xffff
        });
        let cmd = UserCmd {
            server_time: t,
            angles,
            buttons: self.input.buttons,
            wbuttons: self.input.wbuttons,
            up: self.input.up,
            weapon: s.ps.field_i32(p, "weapon") as u8,
            ..UserCmd::default()
        };
        self.cl.send_cmds(&[cmd]);
        self.hold.last = t;
    }
}

fn queues(peers: &[Peer]) -> Vec<(SocketAddr, &Rc<RefCell<Queues>>)> {
    peers.iter().map(|p| (p.addr, &p.q)).collect()
}

/// A server and its clients. [`Lobby::step`] sends nothing: a test sends each peer's cmds
/// itself, then steps.
pub struct Lobby {
    pub sv: Server,
    pub now: Instant,
    pub peers: Vec<Peer>,
    /// The script log's lines [`Lobby::done`] has read.
    read: usize,
    done: bool,
}

impl Lobby {
    pub fn new(sv: Server, now: Instant) -> Lobby {
        Lobby {
            sv,
            now,
            peers: Vec::new(),
            read: 0,
            done: false,
        }
    }

    /// Two clients, each `(team, weapon)`, joined.
    pub fn pair((sv, now): (Server, Instant), a: (&str, &str), b: (&str, &str)) -> Lobby {
        let mut l = Lobby::new(sv, now);
        l.add(a.0, a.1);
        l.add(b.0, b.1);
        l.join_all();
        l
    }

    /// Peer `i`'s newest snapshot.
    pub fn snap(&self, i: usize) -> &Snapshot {
        self.peers[i].cl.snapshots().newest().expect("a snapshot")
    }

    /// Peer 1 40 units along +x of peer 0, which stays where it is, facing `yaw`. Returns
    /// peer 0's spot.
    pub fn together(&mut self, yaw: f32) -> [f32; 3] {
        let spot = self.peers[0].ps().origin(self.peers[0].cl.protocol());
        let [a, b] = [0, 1].map(|i| self.peers[i].num());
        self.sv.place_client(a, spot, 0.0);
        self.sv
            .place_client(b, [spot[0] + 40.0, spot[1], spot[2]], yaw);
        spot
    }

    /// A client at the next address and qport that will join as `team` with `weapon`, at any
    /// time of the run. Returns its index.
    pub fn add(&mut self, team: &str, weapon: &str) -> usize {
        let i = self.peers.len();
        let q = Rc::new(RefCell::new(Queues::default()));
        // The server keys a peer by ip and qport.
        let cl = NetClient::start_with_qport(ClientEnd(q.clone()), self.now, 0x2001 + i as u16);
        self.peers.push(Peer {
            addr: SocketAddr::new(ADDR.ip(), ADDR.port() + i as u16),
            q,
            cl,
            join: Some(Join::new(team, weapon)),
            hold: ProbeHold::default(),
            input: DirectInput::default(),
            pressed: Vec::new(),
            spawned: false,
        });
        i
    }

    pub fn add_spectator(&mut self) -> usize {
        let i = self.add("", "");
        self.peers[i].join = None;
        i
    }

    /// Peer `i`'s handshake, up to its gamestate, in 250 ms frames.
    pub fn connect(&mut self, i: usize) {
        let p = &mut self.peers[i];
        super::run_connect(&mut self.sv, p.addr, &p.q, &mut self.now, &mut p.cl);
    }

    /// One server frame on: each peer sends its cmd of `cmds`, then [`Lobby::step`].
    pub fn frame(&mut self, cmds: &[UserCmd]) -> Vec<Vec<NetEvent>> {
        self.now += Duration::from_millis(FRAME_MS as u64);
        for (p, c) in self.peers.iter_mut().zip(cmds) {
            p.cl.send_frame(c);
        }
        self.step(None)
    }

    /// [`Lobby::frame`] with each weapon byte of 0 filled by [`echo_weapon`].
    pub fn echo(&mut self, cmds: &[UserCmd]) -> Vec<Vec<NetEvent>> {
        let cmds: Vec<UserCmd> = (self.peers.iter().zip(cmds))
            .map(|(p, c)| echo_weapon(&p.cl, c))
            .collect();
        self.frame(&cmds)
    }

    /// `frames` of [`Lobby::echo`].
    pub fn hold(&mut self, frames: usize, cmds: &[UserCmd]) {
        for _ in 0..frames {
            self.echo(cmds);
        }
    }

    /// Routes the peers' packets in `order` (every peer's, in turn, if `None`), ticks, pumps
    /// each client and hands its server commands to its join and direct input.
    pub fn step(&mut self, order: Option<&[usize]>) -> Vec<Vec<NetEvent>> {
        let queues = queues(&self.peers);
        match order {
            Some(o) => exchange(&mut self.sv, &queues, o.iter().copied(), self.now),
            None => exchange(&mut self.sv, &queues, 0..queues.len(), self.now),
        };
        self.pump()
    }

    /// [`Lobby::step`] with `cmds` sent here, one a packet in their order, after what the peers
    /// of `order` had queued and ahead of the rest: the order retail read a frame's cmds in.
    pub fn step_read(
        &mut self,
        order: &[usize],
        cmds: impl IntoIterator<Item = (usize, UserCmd)>,
    ) -> Vec<Vec<NetEvent>> {
        let mut packets: SentPackets = order
            .iter()
            .flat_map(|&i| queued((self.peers[i].addr, &self.peers[i].q)))
            .collect();
        for (i, c) in cmds {
            let p = &mut self.peers[i];
            p.cl.send_cmds(&[c]);
            packets.extend(queued((p.addr, &p.q)));
        }
        packets.extend(self.peers.iter().flat_map(|p| queued((p.addr, &p.q))));
        deliver(&mut self.sv, &queues(&self.peers), packets, self.now);
        self.pump()
    }

    fn pump(&mut self) -> Vec<Vec<NetEvent>> {
        let now = self.now;
        self.peers
            .iter_mut()
            .map(|p| {
                let events = p.cl.pump_at(now);
                for e in &events {
                    if let NetEvent::ServerCommand(tokens) = e {
                        p.input.command(tokens);
                        if let Some(j) = &mut p.join {
                            j.on_server_command(tokens, &mut p.cl, now);
                        }
                    }
                }
                events
            })
            .collect()
    }

    /// Every peer through the stock menus: they go first in order until all are active, for
    /// the slots, then in reverse, since a frame runs the menu threads of its later packet
    /// first.
    pub fn join_all(&mut self) {
        for _ in 0..600 {
            self.now += Duration::from_millis(FRAME_MS as u64);
            for p in &mut self.peers {
                p.cl.send_frame(&holding(&p.cl));
            }
            let mut order: Vec<usize> = (0..self.peers.len()).collect();
            if self.peers.iter().all(|p| p.cl.state() == NetState::Active) {
                order.reverse();
            }
            for e in self.step(Some(&order)).into_iter().flatten() {
                if let NetEvent::Dropped(r) = e {
                    panic!("dropped mid-join: {r}");
                }
            }
            if self.peers.iter().all(|p| p.settled(self.now)) {
                break;
            }
        }
        for p in &self.peers {
            if let Some(j) = &p.join {
                j.assert_joined(&p.cl, self.now, super::SPAWN_SETTLE);
            }
        }
    }

    /// Whether the script has logged that its probe ended.
    pub fn done(&mut self) -> bool {
        let log = self.sv.script_log();
        self.done |= log[self.read..]
            .iter()
            .any(|l| l.contains("PROBE done") || l.contains("PROBE unsupported"));
        self.read = log.len();
        self.done
    }

    /// `each` once a server frame for at most `frames`, until [`Lobby::done`]. The clock
    /// has advanced when it runs; it sends the cmds and steps.
    pub fn run_until_done(&mut self, frames: usize, mut each: impl FnMut(&mut Lobby)) {
        for _ in 0..frames {
            if self.done() {
                break;
            }
            self.now += Duration::from_millis(FRAME_MS as u64);
            each(self);
        }
    }

    /// Every peer a net probe ([`Peer::send_probe`]) until the script's probe ends, at most
    /// `frames`: the log's `PROBE` lines.
    pub fn probe(&mut self, frames: usize) -> Vec<String> {
        self.run_until_done(frames, |l| {
            l.peers.iter_mut().for_each(Peer::send_probe);
            l.step(None);
        });
        self.log()
    }

    /// The script log's `PROBE` lines, trimmed.
    pub fn log(&self) -> Vec<String> {
        self.sv
            .script_log()
            .iter()
            .filter_map(|l| l.find("PROBE ").map(|i| l[i..].trim_end().to_string()))
            .collect()
    }
}
