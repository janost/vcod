use std::cell::RefCell;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vcod_common::net::msg::UserCmd;
use vcod_common::net::{NetClient, NetEvent, NetState};
use vcod_server::Server;

use super::*;

/// Two clients through the stock menus onto one server, stepped together. Each
/// has its own `(team, weapon)`: the weapon menu is per nationality.
pub fn join_pair(
    sv: &mut Server,
    qa: &Rc<RefCell<Queues>>,
    qb: &Rc<RefCell<Queues>>,
    now: &mut Instant,
    a: (&str, &str),
    b: (&str, &str),
) -> (NetClient<ClientEnd>, NetClient<ClientEnd>) {
    let (ca, cb, _, _) = join_pair_logged(sv, qa, qb, now, a, b);
    (ca, cb)
}

/// [`join_pair`] handing back the two [`Join`]s as well, for a test that has
/// to keep answering menus after the join: a new level opens them again.
pub fn join_pair_logged(
    sv: &mut Server,
    qa: &Rc<RefCell<Queues>>,
    qb: &Rc<RefCell<Queues>>,
    now: &mut Instant,
    a: (&str, &str),
    b: (&str, &str),
) -> (NetClient<ClientEnd>, NetClient<ClientEnd>, Join, Join) {
    join_pair_stamped(sv, qa, qb, now, a, b, &[])
}

/// [`join_pair_staggered`] with both clients connecting at once.
pub fn join_pair_stamped(
    sv: &mut Server,
    qa: &Rc<RefCell<Queues>>,
    qb: &Rc<RefCell<Queues>>,
    now: &mut Instant,
    a: (&str, &str),
    b: (&str, &str),
    stamps_a: &[i32],
) -> (NetClient<ClientEnd>, NetClient<ClientEnd>, Join, Join) {
    join_pair_staggered(sv, qa, qb, now, a, b, stamps_a, 0)
}

/// [`join_pair_logged`] with `a`'s cmds in the game stamped `stamps_a`, one a frame if empty. `b`
/// connects `b_after_ms` after `a` and comes back a second after its spawn, not [`SPAWN_SETTLE`],
/// sending a 60 fps probe's cmds ([`probe_cadence`]) so that a fall lands when retail's did.
pub fn join_pair_staggered(
    sv: &mut Server,
    qa: &Rc<RefCell<Queues>>,
    qb: &Rc<RefCell<Queues>>,
    now: &mut Instant,
    a: (&str, &str),
    b: (&str, &str),
    stamps_a: &[i32],
    b_after_ms: i64,
) -> (NetClient<ClientEnd>, NetClient<ClientEnd>, Join, Join) {
    // Distinct qports: the server keys a peer by ip and qport, so the second of
    // two that share one is refused as a reconnect.
    let mut ca = NetClient::start_with_qport(ClientEnd(qa.clone()), *now, 0x2001);
    let (mut ja, mut jb) = (Join::new(a.0, a.1), Join::new(b.0, b.1));
    let mut last_a = i32::MIN;
    let mut waited = 0;
    while waited < b_after_ms {
        *now += Duration::from_millis(50);
        waited += 50;
        match ca.snapshots().newest().filter(|_| !stamps_a.is_empty()) {
            Some(snap) if ca.state() == NetState::Active => {
                let end = snap.server_time.raw() + FRAME_MS as i32;
                let cmds = stamped(&ca, &holding(&ca), stamps_a, last_a, end);
                if let Some(c) = cmds.last() {
                    last_a = c.server_time;
                }
                ca.send_cmds(&cmds);
            }
            _ => {
                ca.send_frame(&holding(&ca));
            }
        }
        step_joining(sv, qa, &mut ca, &mut ja, *now);
    }
    let mut cb = NetClient::start_with_qport(ClientEnd(qb.clone()), *now, 0x2002);
    let mut last_b = i32::MIN;
    let b_wait = if b_after_ms > 0 {
        Duration::from_secs(1)
    } else {
        SPAWN_SETTLE
    };
    for _ in 0..600 {
        *now += Duration::from_millis(50);
        match ca.snapshots().newest().filter(|_| !stamps_a.is_empty()) {
            Some(snap) if ca.state() == NetState::Active => {
                let end = snap.server_time.raw() + FRAME_MS as i32;
                let cmds = stamped(&ca, &holding(&ca), stamps_a, last_a, end);
                if let Some(c) = cmds.last() {
                    last_a = c.server_time;
                }
                ca.send_cmds(&cmds);
            }
            _ => {
                ca.send_frame(&holding(&ca));
            }
        }
        match cb.snapshots().newest().filter(|_| b_after_ms > 0) {
            Some(snap) if cb.state() == NetState::Active => {
                let end = snap.server_time.raw() + FRAME_MS as i32 - PROBE_CMD_LAG_MS;
                let stamps =
                    probe_cadence(last_b.max(snap.server_time.raw() - FRAME_MS as i32), end);
                let cmds = stamped(&cb, &holding(&cb), &stamps, last_b, end);
                if let Some(c) = cmds.last() {
                    last_b = c.server_time;
                }
                cb.send_cmds(&cmds);
            }
            _ => {
                cb.send_frame(&holding(&cb));
            }
        }
        let (ea, eb, _) = step_pair_joining(sv, (qa, &mut ca), (qb, &mut cb), *now);
        for (events, join, cl) in [(ea, &mut ja, &mut ca), (eb, &mut jb, &mut cb)] {
            for e in events {
                match e {
                    NetEvent::ServerCommand(tokens) => join.on_server_command(&tokens, cl, *now),
                    NetEvent::Dropped(r) => panic!("dropped mid-join: {r}"),
                    _ => {}
                }
            }
        }
        if ja.settled(*now) && jb.settled_after(*now, b_wait) {
            break;
        }
    }
    ja.assert_joined(&ca, *now, SPAWN_SETTLE);
    jb.assert_joined(&cb, *now, b_wait);
    (ca, cb, ja, jb)
}

/// How far a probe client's newest cmd trails the frame that runs it: a
/// retail 1.1d gunner's `commandTime` read 16 to 35 ms under each frame's
/// time (cod11-turrets.md 13.9.5.3).
const PROBE_CMD_LAG_MS: i32 = 17;

/// The stamps a probe client running at 60 fps sends from `after` (its
/// last) up to `end`: steps of 16, 17 and 17 ms, as the captures' `CMDS`
/// lines read.
fn probe_cadence(after: i32, end: i32) -> Vec<i32> {
    let mut out = Vec::new();
    let mut t = after;
    let mut i = 0;
    loop {
        t += [16, 17, 17][i % 3];
        i += 1;
        if t >= end {
            return out;
        }
        out.push(t);
    }
}

/// `cmd` once for every stamp in `stamps` past `after` and before `end`, in
/// order, its view rebased on the newest snapshot's `delta_angles` as
/// `send_frame` does.
pub fn stamped(
    cl: &NetClient<ClientEnd>,
    cmd: &UserCmd,
    stamps: &[i32],
    after: i32,
    end: i32,
) -> Vec<UserCmd> {
    let p = cl.protocol();
    let da = cl.snapshots().newest().map_or([0; 3], |s| {
        [0, 1, 2].map(|i| s.ps.field_i32(p, &format!("delta_angles[{i}]")))
    });
    let mut last = after;
    let mut out = Vec::new();
    for &st in stamps {
        if st > last && st < end {
            let mut c = *cmd;
            c.server_time = st;
            c.angles = [0, 1, 2].map(|i| (cmd.angles[i] - da[i]) & 0xffff);
            out.push(c);
            last = st;
        }
    }
    out
}

/// Three clients through the stock menus, at [`ADDR`], [`ADDR_B`] and
/// [`ADDR_C`]: each frame's packets go in that order until all are in, then in
/// the reverse, so that they spawn in slot order.
pub fn join_trio(
    sv: &mut Server,
    q: [&Rc<RefCell<Queues>>; 3],
    now: &mut Instant,
    picks: [(&str, &str); 3],
) -> [NetClient<ClientEnd>; 3] {
    let mut cl: [NetClient<ClientEnd>; 3] = std::array::from_fn(|i| {
        NetClient::start_with_qport(ClientEnd(q[i].clone()), *now, 0x2001 + i as u16)
    });
    let mut joins: [Join; 3] = std::array::from_fn(|i| Join::new(picks[i].0, picks[i].1));
    for _ in 0..600 {
        *now += Duration::from_millis(50);
        for c in cl.iter_mut() {
            c.send_frame(&holding(c));
        }
        let entered = cl.iter().all(|c| c.state() == NetState::Active);
        let [a, b, c] = &mut cl;
        let events = step_trio_ordered(
            sv,
            (ADDR, q[0], a),
            (ADDR_B, q[1], b),
            (ADDR_C, q[2], c),
            *now,
            if entered { [2, 1, 0] } else { [0, 1, 2] },
        );
        for (i, events) in <[Vec<NetEvent>; 3]>::from(events).into_iter().enumerate() {
            for e in events {
                match e {
                    NetEvent::ServerCommand(tokens) => {
                        joins[i].on_server_command(&tokens, &mut cl[i], *now)
                    }
                    NetEvent::Dropped(r) => panic!("dropped mid-join: {r}"),
                    _ => {}
                }
            }
        }
        if joins.iter().all(|j| j.settled(*now)) {
            break;
        }
    }
    for (j, c) in joins.iter().zip(&cl) {
        j.assert_joined(c, *now, SPAWN_SETTLE);
    }
    cl
}

/// Drives a client through the connect handshake at `addr` until its gamestate
/// lands.
pub(super) fn run_connect(
    sv: &mut Server,
    addr: SocketAddr,
    q: &Rc<RefCell<Queues>>,
    now: &mut Instant,
    cl: &mut NetClient<ClientEnd>,
) {
    for _ in 0..40 {
        *now += Duration::from_millis(250);
        let events = step_at(sv, addr, q, cl, *now);
        if events.contains(&NetEvent::GamestateReady) {
            return;
        }
        assert!(
            !events.iter().any(|e| matches!(e, NetEvent::Dropped(_))),
            "{events:?}"
        );
    }
    panic!(
        "no gamestate within 10 s of simulated time; state {:?}",
        cl.state()
    );
}

pub fn connect(
    sv: &mut Server,
    q: &Rc<RefCell<Queues>>,
    now: &mut Instant,
) -> NetClient<ClientEnd> {
    let mut cl = NetClient::start(ClientEnd(q.clone()), *now);
    run_connect(sv, ADDR, q, now, &mut cl);
    cl
}

/// [`connect`] at an address and qport of the caller's choosing, for a
/// client sharing a process (and so a qport space) with others already
/// connected.
pub fn connect_at(
    sv: &mut Server,
    addr: SocketAddr,
    q: &Rc<RefCell<Queues>>,
    now: &mut Instant,
    qport: u16,
) -> NetClient<ClientEnd> {
    let mut cl = NetClient::start_with_qport(ClientEnd(q.clone()), *now, qport);
    run_connect(sv, addr, q, now, &mut cl);
    cl
}

/// The fixture header's "3 s after the weapon menu was answered".
pub const SPAWN_SETTLE: Duration = Duration::from_secs(3);

/// Answers the stock team and weapon menus. `v g_scriptMainMenu <menu>` names
/// the menu, `t <index>` opens it and `mr <serverId> <index> <response>`
/// answers it (docs/research/cod11-hud-protocol.md, section 0.1).
pub struct Join {
    team: String,
    weapon: String,
    main_menu: String,
    answered: Vec<i32>,
    answered_team: bool,
    answered_weapon_at: Option<Instant>,
    log: Vec<String>,
}

impl Join {
    pub fn new(team: &str, weapon: &str) -> Self {
        Join {
            team: team.to_string(),
            weapon: weapon.to_string(),
            main_menu: String::new(),
            answered: Vec::new(),
            answered_team: false,
            answered_weapon_at: None,
            log: Vec::new(),
        }
    }

    fn send_answer(
        &mut self,
        cl: &mut NetClient<ClientEnd>,
        now: Instant,
        idx: i32,
        reply: &str,
        weapon_menu: bool,
    ) {
        cl.send_reliable(&format!("mr {} {idx} {reply}", cl.server_id()));
        if weapon_menu {
            self.answered_weapon_at = Some(now);
        } else {
            self.answered_team = true;
        }
    }

    pub fn on_server_command(
        &mut self,
        tokens: &[String],
        cl: &mut NetClient<ClientEnd>,
        now: Instant,
    ) {
        match tokens.first().map(String::as_str) {
            Some("v") if tokens.get(1).map(String::as_str) == Some("g_scriptMainMenu") => {
                self.main_menu = tokens.get(2).cloned().unwrap_or_default();
            }
            Some("t") => {
                let Some(idx) = tokens.get(1).and_then(|t| t.parse::<i32>().ok()) else {
                    return;
                };
                if self.answered.contains(&idx) {
                    return;
                }
                // 1.5's stock gametypes open `serverinfo_<gametype>` first and the team
                // menu once it answers `close` (cod15-protocol-diff.md 7).
                let first = cl
                    .protocol()
                    .cs
                    .bounds(vcod_common::net::protocol::CsRange::Menu)
                    .0;
                if usize::try_from(idx)
                    .is_ok_and(|i| cl.configstring(first + i).starts_with("serverinfo_"))
                {
                    cl.send_reliable(&format!("mr {} {idx} close", cl.server_id()));
                    self.answered.push(idx);
                    return;
                }
                // UO sends the weapon menu's `t` ahead of the
                // `g_scriptMainMenu` that names it: go by the configstring.
                let named = usize::try_from(idx)
                    .map(|i| cl.configstring(first + i).to_string())
                    .unwrap_or_default();
                let menu = if named.is_empty() {
                    self.main_menu.clone()
                } else {
                    named
                };
                let reply = if menu.starts_with("team_") {
                    self.team.clone()
                } else if menu.starts_with("weapon_") {
                    self.weapon.clone()
                } else {
                    self.log.push(format!("menu {idx} ({menu:?}) has no reply"));
                    return;
                };
                let weapon_menu = menu.starts_with("weapon_");
                self.send_answer(cl, now, idx, &reply, weapon_menu);
                self.answered.push(idx);
                self.log
                    .push(format!("answered menu {idx} ({menu}) with {reply}"));
            }
            _ => {}
        }
    }

    /// A new level offers the stock menus again under the indices the last
    /// one already answered, so a client that crosses a gamestate has to
    /// forget what it answered or it sits on the team menu for the whole map.
    pub fn reset_menus(&mut self) {
        self.main_menu.clear();
        self.answered.clear();
        self.answered_team = false;
        self.answered_weapon_at = None;
    }

    pub fn settled(&self, now: Instant) -> bool {
        self.settled_after(now, SPAWN_SETTLE)
    }

    /// Whether the weapon menu was answered `wait` ago or more.
    pub fn settled_after(&self, now: Instant, wait: Duration) -> bool {
        self.answered_weapon_at
            .is_some_and(|t| now.duration_since(t) >= wait)
    }

    /// What the join did, for a failure message.
    pub fn summary(&self) -> String {
        let log = match self.log.is_empty() {
            true => "the server opened no script menu at all".to_string(),
            false => self.log.join("; "),
        };
        format!("join: entered the world, {log}")
    }

    /// Panics unless `cl` went through both stock menus, its spawn settled and it plays.
    pub fn assert_joined(&self, cl: &NetClient<ClientEnd>, now: Instant, wait: Duration) {
        let findings = self.findings();
        let pm_type = cl
            .snapshots()
            .newest()
            .map(|s| s.ps.field_i32(cl.protocol(), "pm_type"));
        assert!(
            self.settled_after(now, wait) && findings.is_empty() && pm_type == Some(0),
            "{}, pm_type {pm_type:?}\n{}",
            self.summary(),
            findings.join("\n")
        );
    }

    /// The path, not the state it ended in: a player that reached the
    /// playerstate without being asked which team and which weapon did not
    /// join through the stock menus, whatever its 103 fields say.
    fn findings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.answered_team {
            out.push("no team menu opened, so the client never answered one".to_string());
        }
        if self.answered_weapon_at.is_none() {
            out.push("no weapon menu opened, so the client never spawned".to_string());
        }
        out
    }
}

/// A client that connects and leaves again, as earlier probes did on the capture's server:
/// `G_FreeEntity`'s sweep reads 1023 into every `groundEntityNum` still at `G_Spawn`'s 0
/// (protocol doc, "The static fields").
pub fn connect_and_leave(sv: &mut Server, q: &Rc<RefCell<Queues>>, now: &mut Instant) {
    let mut cl = connect(sv, q, now);
    cl.disconnect();
    for _ in 0..5 {
        *now += Duration::from_millis(50);
        step(sv, q, &mut cl, *now);
    }
}

/// Connects a client, answers both stock menus and runs on until the spawn has
/// settled, at most 20 s of game time. The first usercmd enters the world and
/// releases `Callback_PlayerConnect`'s `waittill`.
pub fn join(
    sv: &mut Server,
    q: &Rc<RefCell<Queues>>,
    now: &mut Instant,
    team: &str,
    weapon: &str,
) -> (NetClient<ClientEnd>, Join) {
    let mut cl = connect(sv, q, now);
    let mut j = Join::new(team, weapon);
    for _ in 0..400 {
        *now += Duration::from_millis(50);
        cl.send_frame(&holding(&cl));
        step_joining(sv, q, &mut cl, &mut j, *now);
        if j.settled(*now) {
            break;
        }
    }
    j.assert_joined(&cl, *now, SPAWN_SETTLE);
    (cl, j)
}

/// [`step`] for a client that may still be in the menus: `join` answers them.
pub fn step_joining(
    sv: &mut Server,
    q: &Rc<RefCell<Queues>>,
    cl: &mut NetClient<ClientEnd>,
    join: &mut Join,
    now: Instant,
) {
    for e in step(sv, q, cl, now) {
        match e {
            NetEvent::ServerCommand(tokens) => join.on_server_command(&tokens, cl, now),
            NetEvent::Dropped(r) => panic!("dropped: {r}"),
            _ => {}
        }
    }
}

/// The frames left to a loop that waits on the snapshots' clock, which stands still
/// once the server drops the client or stops sending.
pub struct Budget(i32);

impl Budget {
    /// The frames up to the capture's `end` from `cl`'s newest snapshot, and 20 s more.
    pub fn until(cl: &NetClient<ClientEnd>, end: i32) -> Self {
        let now = cl.snapshots().newest().map_or(0, |s| s.server_time.raw());
        Budget(((end - now).max(0) + 20_000) / FRAME_MS as i32)
    }

    pub fn frame(&mut self, cl: &NetClient<ClientEnd>) {
        assert!(
            self.0 > 0,
            "the loop outran its capture: client {:?}, newest snapshot at {:?}",
            cl.state(),
            cl.snapshots().newest().map(|s| s.server_time.raw())
        );
        self.0 -= 1;
    }
}

/// `sv_serverid` off a `d 1 \...\sv_serverid\17\...` configstring update.
pub fn serverid_of(cmd: &str) -> Option<i32> {
    let info = cmd.strip_prefix("d 1 ")?;
    vcod_common::net::info_value_for_key(info, "sv_serverid")?
        .parse()
        .ok()
}
