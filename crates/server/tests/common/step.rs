use std::cell::RefCell;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vcod_common::net::msg::{NULL_USERCMD, UserCmd};
use vcod_common::net::{NetClient, NetEvent, NetState, Transport};
use vcod_server::Server;

use super::*;

pub const ADDR: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 31337);

/// A second client's address, for the tests that need two on one server.
pub const ADDR_B: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 31338);

/// A third client's address, for a test that needs a spectator or other
/// third role beside a joined pair.
pub const ADDR_C: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 31339);

#[derive(Default)]
pub struct Queues {
    pub to_server: VecDeque<Vec<u8>>,
    pub to_client: VecDeque<Vec<u8>>,
}

pub struct ClientEnd(pub Rc<RefCell<Queues>>);

impl Transport for ClientEnd {
    // Loopback, so a redirect may go to a test's own web server.
    fn server_addr(&self) -> Option<std::net::SocketAddr> {
        Some(([127, 0, 0, 1], 28960).into())
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Option<usize> {
        let p = self.0.borrow_mut().to_client.pop_front()?;
        buf[..p.len()].copy_from_slice(&p);
        Some(p.len())
    }
    fn send(&mut self, data: &[u8]) {
        self.0.borrow_mut().to_server.push_back(data.to_vec());
    }
}

/// One exchange each way, then one client pump, for a client at `addr`.
/// `step` is this at [`ADDR`]; a test with a client at another address (a
/// spectator alongside a joined pair) calls this directly.
pub fn step_at(
    sv: &mut Server,
    addr: SocketAddr,
    q: &Rc<RefCell<Queues>>,
    cl: &mut NetClient<ClientEnd>,
    now: Instant,
) -> Vec<NetEvent> {
    exchange(sv, &[(addr, q)], [0], now);
    cl.pump_at(now)
}

/// One exchange each way, then one client pump.
pub fn step(
    sv: &mut Server,
    q: &Rc<RefCell<Queues>>,
    cl: &mut NetClient<ClientEnd>,
    now: Instant,
) -> Vec<NetEvent> {
    step_at(sv, ADDR, q, cl, now)
}

/// Like `step`, but the server's reply never reaches the client. The next ack
/// then skips a frame, the only case that shows a server message_num which has
/// drifted from the packet's netchan sequence.
pub fn step_dropping_reply(
    sv: &mut Server,
    q: &Rc<RefCell<Queues>>,
    cl: &mut NetClient<ClientEnd>,
    now: Instant,
) -> Vec<NetEvent> {
    let pending: Vec<Vec<u8>> = q.borrow_mut().to_server.drain(..).collect();
    for p in pending {
        sv.handle_packet(ADDR, &p, now);
    }
    sv.tick(now);
    sv.take_outgoing();
    cl.pump_at(now)
}

/// Steps the server with two clients attached, routing each packet by the
/// address it came from and each reply by the address it is for. `step`
/// cannot: it asserts every reply is for the one client it knows.
pub fn step_pair(
    sv: &mut Server,
    a: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    b: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    now: Instant,
) -> (Vec<NetEvent>, Vec<NetEvent>) {
    let (ea, eb, _) = step_pair_seen(sv, a, b, now);
    (ea, eb)
}

/// What the server put on the wire in one frame, each packet with the
/// address it is for.
pub type SentPackets = Vec<(SocketAddr, Vec<u8>)>;

/// [`step_pair`] handing back every packet the server sent this frame as
/// well. A test about an out-of-band packet needs it: the client answers
/// none of them and raises no event, so the wire is the only witness.
pub fn step_pair_seen(
    sv: &mut Server,
    a: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    b: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    now: Instant,
) -> (Vec<NetEvent>, Vec<NetEvent>, SentPackets) {
    exchange_pair(sv, a, b, now, false)
}

/// [`step_pair`] with `b`'s packets handed to the server ahead of `a`'s.
pub fn step_pair_b_first(
    sv: &mut Server,
    a: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    b: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    now: Instant,
) -> (Vec<NetEvent>, Vec<NetEvent>) {
    let (ea, eb, _) = exchange_pair(sv, a, b, now, true);
    (ea, eb)
}

/// One frame of two clients joining together: `a`'s packets go first while either connects,
/// for the lower slot, then `b`'s, since a frame runs the menu threads of its later packet
/// first and `a` has to spawn first. Returns the packets as [`step_pair_seen`] does.
pub fn step_pair_joining(
    sv: &mut Server,
    a: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    b: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    now: Instant,
) -> (Vec<NetEvent>, Vec<NetEvent>, SentPackets) {
    let entered = a.1.state() == NetState::Active && b.1.state() == NetState::Active;
    exchange_pair(sv, a, b, now, entered)
}

fn exchange_pair(
    sv: &mut Server,
    a: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    b: (&Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    now: Instant,
    b_first: bool,
) -> (Vec<NetEvent>, Vec<NetEvent>, SentPackets) {
    let order = if b_first { [1, 0] } else { [0, 1] };
    let sent = exchange(sv, &[(ADDR, a.0), (ADDR_B, b.0)], order, now);
    (a.1.pump_at(now), b.1.pump_at(now), sent)
}

/// [`step_pair`] extended to a third client, each named by its own address:
/// a spectator or other third role whose packets must not spill into either
/// paired client's queue the way a two-way router would.
pub fn step_trio(
    sv: &mut Server,
    a: (SocketAddr, &Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    b: (SocketAddr, &Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    c: (SocketAddr, &Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    now: Instant,
) -> (Vec<NetEvent>, Vec<NetEvent>, Vec<NetEvent>) {
    step_trio_ordered(sv, a, b, c, now, [0, 1, 2])
}

/// [`step_trio`] with the clients' packets in `order` (indices into `a`, `b`,
/// `c`). A frame runs the menu threads of its later packet first, so they spawn
/// in the reverse of it.
pub fn step_trio_ordered(
    sv: &mut Server,
    a: (SocketAddr, &Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    b: (SocketAddr, &Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    c: (SocketAddr, &Rc<RefCell<Queues>>, &mut NetClient<ClientEnd>),
    now: Instant,
    order: [usize; 3],
) -> (Vec<NetEvent>, Vec<NetEvent>, Vec<NetEvent>) {
    exchange(sv, &[(a.0, a.1), (b.0, b.1), (c.0, c.1)], order, now);
    (a.2.pump_at(now), b.2.pump_at(now), c.2.pump_at(now))
}

/// `sv` alone for `ms`, a frame at a time: the server's clock before a
/// client connects.
pub fn run_alone(sv: &mut Server, now: &mut Instant, ms: i64) {
    for _ in 0..ms / FRAME_MS {
        *now += Duration::from_millis(FRAME_MS as u64);
        sv.tick(*now);
    }
}

/// One server frame, and one usercmd, in ms. The replay sends two a frame: a
/// tap one frame long can land on the frame a semi-automatic's `weaponTime`
/// expires, where the latch swallows it (combat doc 1.4).
pub const FRAME_MS: i64 = 50;

pub const CMD_MS: i64 = 25;

/// How long a `wait_ready` step holds its input before it looks for a ready
/// weapon, as the capture's own did. Without it the wait ends on a snapshot
/// older than the step's first cmd.
pub const WAIT_FLOOR_MS: i64 = 500;

/// An angle in degrees as a usercmd carries it, to the nearest of 65536 a turn.
pub fn angle_to_short(deg: f32) -> i32 {
    (deg * 65536.0 / 360.0).round() as i32 & 0xffff
}

/// A usercmd holding the weapon the playerstate says the client holds. A
/// `cmd.weapon` of 0 is not neutral: it asks for a putaway on every frame
/// (cod11-combat.md 1.8).
pub fn holding(cl: &NetClient<ClientEnd>) -> UserCmd {
    let p = cl.protocol();
    UserCmd {
        weapon: cl
            .snapshots()
            .newest()
            .map_or(0, |s| s.ps.field_i32(p, "weapon") as u8),
        ..NULL_USERCMD
    }
}

/// `cmd` with a weapon byte of 0 filled with the weapon `cl` holds, as a client
/// sends it. A test that means a 0 sends its cmd directly.
pub fn echo_weapon(cl: &NetClient<ClientEnd>, cmd: &UserCmd) -> UserCmd {
    if cmd.weapon != 0 {
        return *cmd;
    }
    UserCmd {
        weapon: holding(cl).weapon,
        ..*cmd
    }
}
