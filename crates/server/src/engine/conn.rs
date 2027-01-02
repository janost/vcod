//! What CoD2's and CoD4's servers do alike between a datagram and the level,
//! over their [`Conn`] slots (cod2-protocol.md 2, 3.4, 17; cod4-handshake.md
//! 3, 15): packet acceptance, commands, moves, drops and timeouts, message
//! pacing and fragments, snapshot deltas, the connectionless requests up to
//! `ClientConnect`, the console queue and voice. What differs is a
//! [`ConnGame`] hook. CoD1's server keeps its own.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::Instant;

use vcod_common::net::codec::MsgWriter;
use vcod_common::net::configstring::{PIECE, configstring_commands};
use vcod_common::net::netchan::{ClientMessage, NetchanParams, ServerNetchan};
use vcod_common::net::protocol::{SnapshotHead, WireGame};

use super::commands;
use super::console::{Adr, ConsoleGame, Ping, Seat};
use super::download::{DownloadWire, Www};
use super::link;
use super::slot::{Conn, Link, PACKET_BACKUP, SentGamestate, State};
use super::{Engine, EngineCore, GameModule};
use crate::cvars::Cvars;
use crate::game::say::{SayMode, concat_args};
use crate::game::vote::Sends;
use crate::rcon::{Redirect, Verdict};

/// A game whose slots are [`Conn`]s: what the shared routines ask of it.
pub trait ConnGame: ConsoleGame + DownloadWire + GameModule<Client = Conn<Self>> {
    /// The game's half of a slot.
    type Extra;
    /// The most characters `cl->name` holds.
    const NAME_MAX: usize;

    /// The one dvar table, the level's while one runs.
    fn dvars(&self) -> &Cvars;
    fn dvars_mut(&mut self) -> &mut Cvars;
    /// `SV_MasterHeartbeat`'s text.
    const HEARTBEAT_GAME: &'static str;
    /// Whether an `SVC_Status` goes to the masters too, each 600 s.
    const PUSHES_STATUS: bool = false;
    /// Configstring 1, which is what the console's `systeminfo` prints but on CoD4.
    fn configstring_1(e: &Engine<Self>) -> String {
        Self::systeminfo(e)
    }
    /// The writes that put the mirrored dvars into their block of the table,
    /// each into the slot the game's rule gives it.
    fn mirror_writes(e: &Engine<Self>) -> Result<Vec<(usize, String)>, &'static str>;
    /// A write no flag holds, and what the engine keeps of it.
    fn set_dvar(e: &mut Engine<Self>, name: &str, value: &str);
    /// `type 0` of `SV_AddServerCommand`, read off a command's letter.
    fn ignorable(text: &str) -> bool;
    /// Whether `SV_AddServerCommand` adds to this client's ring.
    fn takes_commands(_c: &Self::Client) -> bool {
        true
    }
    /// The longest piece of configstring `i` one command carries.
    fn configstring_piece(_i: usize) -> usize {
        PIECE
    }
    /// The iwd sums `SV_VerifyIwds_f` accepts, keyed with the feed.
    fn keyed_iwds(e: &Engine<Self>) -> &[i32];
    /// What `SV_UserinfoChanged` takes out of a userinfo, and `sendVoice`; `lan` of an address.
    fn rates(e: &Engine<Self>, userinfo: &str, lan: bool) -> (link::Rates, bool);
    /// Whether the flood rule leaves the command alone. `args` are none for a blank one.
    fn flood_exempt(text: &str, args: &[String]) -> bool;
    /// `SV_ClientCommand`'s flood rule at `protect`, its dvar: whether the command may reach
    /// the game.
    fn flood_ok(c: &mut Conn<Self>, protect: i32, svs: i32, exempt: bool) -> bool;
    /// `donedl` closes the transfer too (CoD4 0x816fd00).
    const DONEDL_CLOSES: bool = false;
    /// What a drop says: to everyone the reason and the slot's letter, to the client his `w`.
    /// `was` is the state he was dropped from.
    fn tell_dropped(e: &mut Engine<Self>, slot: usize, was: State, name: &str, reason: &str);
    /// The ms without a packet that `SV_CheckTimeouts` gives a client past `CS_ZOMBIE`.
    fn timeout_ms(e: &Engine<Self>, c: &Conn<Self>) -> i32;
    /// A client that timed out stays a zombie (CoD4 0x8175830), not free at once.
    const TIMED_OUT_ZOMBIE: bool = false;
    fn server_id(e: &Engine<Self>) -> i32;
    /// A bot's ping.
    const BOT_PING: i32;
    /// `ClientBegin`.
    fn begin(e: &mut Engine<Self>, slot: usize);
    type Cmd;
    /// The level's `ClientThink` for one cmd; false when `g_inactivity` drops the client.
    fn think(e: &mut Engine<Self>, slot: usize, cmd: &Self::Cmd) -> bool;
    /// How far past `svs.time` `SV_ClientThink` still takes a cmd.
    const CMD_AHEAD_MS: i32 = i32::MAX;
    fn at_intermission(e: &Engine<Self>, slot: usize) -> bool;
    /// `ClientCommand` past `say`, `score` and `mr`, `cmd` in lower case: what it sends.
    fn level_command(e: &mut Engine<Self>, slot: usize, cmd: &str, args: &[String]) -> Sends;
    /// The gamestate `slot` loads, its last server command `sequence`.
    fn write_gamestate(e: &Engine<Self>, w: &mut MsgWriter, slot: usize, sequence: i32);
    /// After [`Engine::flush_game_commands`] took the level's.
    fn flushed(_e: &mut Engine<Self>) {}
    /// One `svc_serverCommand`.
    fn write_server_command(w: &mut MsgWriter, seq: i32, text: &str);
    /// The message through the netchan: its packets, the first one first.
    fn netchan_out(e: &mut Engine<Self>, slot: usize, ops: Vec<u8>) -> Vec<Vec<u8>>;
    /// A pacing of the game's own ahead of the rate's, for the message
    /// that went out as `sequence`; true when it set `nextSnapshotTime`.
    fn back_off(_e: &mut Engine<Self>, _slot: usize, _sequence: i32) -> bool {
        false
    }
    /// The client's next message now, outside the pacing.
    fn send_now(e: &mut Engine<Self>, slot: usize);
    /// `SV_Map_f` with a name, `devmap` for its cheats.
    fn map_command(
        e: &mut Engine<Self>,
        name: &str,
        devmap: bool,
        out: &mut Redirect,
    ) -> anyhow::Result<()>;
    /// `SV_MapRotate_f`, `SV_MapRestart(0)`, `SV_MapRestart(1)` and
    /// `SV_SpawnServer`.
    fn map_rotate(e: &mut Engine<Self>, out: &mut Redirect) -> anyhow::Result<()>;
    fn map_restart(e: &mut Engine<Self>, out: &mut Redirect) -> anyhow::Result<()>;
    fn fast_restart(e: &mut Engine<Self>, out: &mut Redirect) -> anyhow::Result<()>;
    fn spawn_server(e: &mut Engine<Self>, map: &str, out: &mut Redirect) -> anyhow::Result<()>;

    /// `PROTOCOL_VERSION`, and the version a refused `connect` names.
    const PROTOCOL: i32;
    const VERSION: &'static str;
    /// The dvars `getinfo`'s `ff` and `kc` read.
    const FF_KC: [&'static str; 2];
    /// The host name, map and gametype `getinfo` names.
    fn names(e: &Engine<Self>) -> [&str; 3];
    fn pure(e: &Engine<Self>) -> bool;
    /// `getinfo`'s and `getstatus`' `mod`.
    fn modded(e: &Engine<Self>) -> bool;
    /// The score of `getstatus`' line for `slot`.
    fn status_score(_e: &mut Engine<Self>, _slot: usize) -> i32 {
        0
    }
    /// The config `name` that `exec` runs, and what its line adds to the name.
    fn read_config(e: &Engine<Self>, name: &str) -> Option<(Vec<u8>, &'static str)> {
        Some((e.read_disk(name)?, ""))
    }
    /// `exec`'s line for a config `name` that is not there, `typed` by the user.
    fn no_config(_name: &str, typed: &str) -> String {
        format!("couldn't exec {typed}\n")
    }
    /// The home path's folder `writeconfig` writes to.
    fn config_dir(e: &Engine<Self>) -> &str {
        match e.game.dvars().get("fs_game") {
            "" => "main",
            g => g,
        }
    }
    /// What `writeconfig` puts behind the archived dvars.
    const CONFIG_TAIL: &str = "";
    /// Whether rcon's output goes back (CoD4's `killserver` ends it).
    fn answers(_e: &Engine<Self>) -> bool {
        true
    }
    /// CoD2 reads a voice packet's qport as a signed short, so a client on
    /// 0x8000 or more is never heard (cod2-voice.md 3).
    const VOICE_QPORT_SIGNED: bool = false;
    /// `slot` as a voice listener where he stands in the level, the rest of
    /// the row the caller's; `None` when he is not in it.
    fn voicer(e: &Engine<Self>, slot: usize) -> Option<crate::voice::Voicer>;
    /// `ClientConnect`'s `g_password` refusal.
    fn password_refused(e: &Engine<Self>, password: &str) -> bool;
    /// `SV_FreeClient`'s game half: `ClientDisconnect` for `slot`.
    fn free_level_slot(e: &mut Engine<Self>, slot: usize);
}

/// The game's snapshot frame.
pub type FrameOf<G> = <<G as GameModule>::Wire as WireGame>::Frame;

/// How long a live slot must have been silent before a connect with
/// another challenge may take it ([`Engine::connect_slot`]).
pub(crate) const RECONNECT_SILENCE_MS: i32 = 3000;

/// `SV_CheckTimeouts` drops a client on its sixth stale frame.
const TIMEOUT_FRAMES: u32 = 5;

/// The `sv_maxRate` below which the log names the cap.
const RATE_CAP_HINT: i32 = 25000;

/// A `connect` [`Engine::connect_slot`] let into a slot, for the game's
/// `ClientConnect`.
pub struct Admit {
    pub slot: usize,
    pub qport: u16,
    pub challenge: i32,
    /// The challenge slot, `taken` once the client is in.
    pub ci: usize,
}

/// `c` as the console reads it, `hex` the GUID its challenge kept.
pub fn seat<'a, G: ConnGame>(c: &'a Conn<G>, hex: &str) -> Seat<'a> {
    let zombie = c.state == State::Zombie;
    Seat {
        name: if zombie { "" } else { &c.name },
        userinfo: if zombie { "" } else { &c.link.userinfo },
        active: c.state == State::Active,
        ping: match c.state {
            State::Zombie => Ping::Zombie,
            State::Connected => Ping::Connecting,
            _ => Ping::Ms(c.link.ping),
        },
        last_packet_ms: c.link.last_packet_ms,
        // `NET_AdrToString` of a bot's address reads the IPX form (VERIFIED
        // live, a test client in CoD2's `status`).
        addr: if c.bot {
            Adr::Bot(0)
        } else {
            Adr::Ip(c.link.addr)
        },
        qport: c.link.netchan.qport,
        rate: c.rates.rate,
        guid: G::guid(c.link.addr, hex),
    }
}

/// A client's userinfo as the server keeps it: retail's 1024 bytes (CoD4
/// 0x8170536), and no quote or control character, with which a name could
/// forge a line of games_mp.log. 0x80 to 0x9f are letters.
pub fn kept_userinfo(sent: &str) -> String {
    let typed = sent.chars().filter(|&c| c != '"' && !c.is_ascii_control());
    typed.take(commands::CLIENT_STRING).collect()
}

/// What [`incoming`] made of a netchan packet.
pub enum Incoming {
    /// No slot holds the address and qport.
    NoSlot,
    /// Short, out of order, a fragment short of its message, or acknowledging
    /// what was never sent.
    Dropped,
    /// The slot's next message, not yet committed ([`commit`]).
    Message(usize, ClientMessage),
}

/// The slot holding `from`'s address and `qport`.
pub fn slot_of<G: ConnGame>(
    core: &EngineCore<Conn<G>>,
    from: SocketAddr,
    qport: u16,
) -> Option<usize> {
    core.clients.iter().position(|c| {
        c.as_ref()
            .is_some_and(|c| c.link.addr.ip() == from.ip() && c.link.netchan.qport == qport)
    })
}

/// The slot a netchan packet from `from` is for, by its qport.
pub fn sender_slot<G: ConnGame>(
    core: &EngineCore<Conn<G>>,
    from: SocketAddr,
    pkt: &[u8],
) -> Option<usize> {
    let q = pkt.get(4..6)?;
    slot_of(core, from, u16::from_le_bytes([q[0], q[1]]))
}

/// `SV_PacketEvent`'s slot by address and qport, the acknowledges checked (cod2-protocol.md 2.2);
/// one of a message never sent is dropped too (vcod's). Nothing is committed yet but retail's
/// clamp: a forged message moves neither the sequence nor the address ([`commit`]).
pub fn incoming<G: ConnGame>(
    core: &mut EngineCore<Conn<G>>,
    from: SocketAddr,
    pkt: &[u8],
) -> Incoming {
    if pkt.len() < 6 {
        return Incoming::Dropped;
    }
    let qport = u16::from_le_bytes([pkt[4], pkt[5]]);
    let Some(slot) = slot_of(core, from, qport) else {
        return Incoming::NoSlot;
    };
    let c = core.clients[slot].as_mut().unwrap();
    let Some(m) = c.link.netchan.process_in(pkt) else {
        return Incoming::Dropped;
    };
    let sent = i64::from(c.link.netchan.outgoing_sequence);
    if m.message_ack < 0 || i64::from(m.message_ack) >= sent {
        return Incoming::Dropped;
    }
    if c.link.reliable_ack_behind(m.reliable_ack) {
        c.link.take_ack_clamp(&m);
        return Incoming::Dropped;
    }
    Incoming::Message(slot, m)
}

/// `Netchan_Process`'s commit: the sequence, the address (NAT may move its port; the qport is
/// its identity), the acknowledge and, but for a zombie, `lastPacketTime`. A message not
/// `read` to its end moves nothing past `Link::in_window`, though its answer goes out.
pub fn commit<G: ConnGame>(
    c: &mut Conn<G>,
    from: SocketAddr,
    m: &ClientMessage,
    read: bool,
    svs: i32,
) {
    if !read && !c.link.in_window(m) {
        return;
    }
    c.link.netchan.accept(m);
    c.link.addr = from;
    c.link.reliable_ack = m.reliable_ack;
    if c.state != State::Zombie {
        c.link.last_packet_ms = svs;
    }
    if read && c.state > State::Connected {
        c.link.read_under = Some((m.server_id, svs));
    }
}

/// Whether the last message sent a slot is its gamestate: another `donedl` then
/// is a flood, each one a whole gamestate built (vcod's limit).
fn gamestate_last<G: ConnGame>(c: &Conn<G>) -> bool {
    c.gamestate.message >= 0
        && i64::from(c.gamestate.message) == i64::from(c.link.netchan.outgoing_sequence) - 1
}

/// What [`Engine::take_client_command`] made of a `clc_clientCommand`'s
/// sequence.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommandSeq {
    /// Already run: skipped.
    Old,
    /// One went missing: the client is dropped.
    Lost,
    /// The next one, recorded: run it.
    Next,
}

/// `sv_serverid` after `SV_SpawnServer` (cod11-map-cycle.md 3, step 16; cod2_lnxded
/// 0x8093520, cod4_lnxded 0x81748da): the high nibble steps, and steps again past a wrap
/// to 0, the low nibble kept. VERIFIED (CoD4's first spawn's 16 live).
pub fn spawn_server_id(id: u8) -> u8 {
    let b = id.wrapping_add(0x10);
    if b & 0xf0 == 0 {
        return b.wrapping_add(0x10);
    }
    b
}

/// `sv_serverid` after a restart in place (`SV_MapRestart`, cod11-map-cycle.md 4, step 5;
/// cod2_lnxded 0x808be3e, cod4_lnxded 0x816c466): the low nibble steps, the high one
/// kept. VERIFIED.
pub fn restart_server_id(id: u8) -> u8 {
    (id & 0xf0) | (id.wrapping_add(1) & 0xf)
}

/// A frame older than this many messages is not deltaed from
/// (cod2-protocol.md 3.3).
pub const MAX_DELTA_AGE: i32 = PACKET_BACKUP as i32 - 3;

/// `SV_WriteSnapshotToClient` (cod2_lnxded 0x80985c8): `to` deltaed from the frame last
/// acknowledged while that is past the gamestate and young enough, else whole. Flags: the
/// count bit, 1 while the rate holds messages back, 2 for a zombie never sent one active.
pub fn write_snapshot<G: ConnGame>(
    wire: &G::Wire,
    w: &mut MsgWriter,
    c: &mut Conn<G>,
    to: FrameOf<G>,
    server_flags: u8,
    baselines: &<G::Wire as WireGame>::Baselines,
) {
    let message = c.link.netchan.outgoing_sequence as i32;
    let from = (c.state == State::Active
        && c.gamestate.delta_message > 0
        && c.gamestate.delta_message > c.gamestate.message
        && message - c.gamestate.delta_message < MAX_DELTA_AGE)
        .then(|| {
            c.gamestate.frames[c.gamestate.delta_message as usize % PACKET_BACKUP]
                .as_ref()
                .filter(|(n, _)| *n == c.gamestate.delta_message)
                .map(|(_, f)| f)
        })
        .flatten();
    if c.state == State::Active {
        c.link.was_active = true;
    }
    let flags =
        server_flags | u8::from(c.link.rate_delayed) | if c.link.was_active { 0 } else { 2 };
    let head = SnapshotHead {
        delta_num: from.map_or(0, |_| (message - c.gamestate.delta_message) as u8),
        snap_flags: u32::from(flags),
    };
    wire.write_snapshot(w, from, &to, head, baselines);
    c.gamestate.frames[message as usize % PACKET_BACKUP] = Some((message, to));
}

/// The unacknowledged server commands, each `svc_serverCommand`; every
/// one of them now sent.
pub fn write_pending_commands<G: ConnGame>(w: &mut MsgWriter, c: &mut Conn<G>) {
    c.link.reliable_sent = c.link.netchan.reliable_sequence as i32;
    let mask = c.link.netchan.reliable.len() - 1;
    // The ack may stand past the sequence (`reliable_ack_behind`).
    for seq in c.link.reliable_ack.saturating_add(1)..=c.link.netchan.reliable_sequence as i32 {
        G::write_server_command(w, seq, &c.link.netchan.reliable[seq as usize & mask]);
    }
}

impl<G: ConnGame> Engine<G> {
    /// An engine dvar as `atoi` reads it.
    pub(crate) fn int(&self, name: &str) -> i32 {
        crate::game::builtins::cvar::atoi(self.game.dvars().get(name))
    }

    /// The slots past `sv_privateClients`.
    pub(crate) fn public_slots(&self) -> std::ops::Range<usize> {
        let n = self.core.clients.len();
        (self.int("sv_privateClients").max(0) as usize).min(n)..n
    }

    /// Whether `from`'s address holds its share of slots
    /// ([`link::per_ip_full`]); bots hold none. A refused address is told
    /// so.
    pub(crate) fn refuse_per_ip(&mut self, from: SocketAddr, exact: bool) -> bool {
        let held = self.core.clients.iter().flatten();
        let held = held.filter(|c| !c.bot).map(|c| link::HeldSlot {
            addr: c.link.addr,
            zombie: c.state == State::Zombie,
        });
        let cap = self.int(link::PER_IP_CVAR);
        if !link::per_ip_full(cap, self.core.clients.len(), from, exact, held) {
            return false;
        }
        log::debug!("{from}: refused, its address holds its share of slots");
        self.send_oob(from, link::PER_IP_REFUSAL);
        true
    }

    /// The refusal of a banned client (CoD2 0x808da2a, CoD4 0x816f3f8): the
    /// line, the answer, the open challenge cleared. vcod's asks at the
    /// connect too: a challenge outlives the ban, and no authorize stands in front.
    pub(crate) fn refuse_banned(&mut self, from: SocketAddr, guid: &str) -> bool {
        let Some(kind) = self.ban_on(from, guid) else {
            return false;
        };
        let guid = G::guid(from, guid).shown();
        log::info!("rejected connection from {kind} banned GUID {guid}");
        self.core.challenges.forget(from);
        self.send_oob(
            from,
            &format!("error\n\u{15}You are {kind} banned from this server"),
        );
        true
    }

    /// `NET_OutOfBandPrint`.
    pub(crate) fn send_oob(&mut self, to: SocketAddr, text: &str) {
        let pkt = G::wire(self).oob_packet(text);
        self.core.outbox.push((to, pkt));
    }

    /// [`Self::send_oob`] to the client in `slot`; a bot has no address (`NA_BOT`).
    pub(crate) fn send_oob_client(&mut self, slot: usize, text: &str) {
        let c = self.core.clients[slot].as_ref().filter(|c| !c.bot);
        if let Some(to) = c.map(|c| c.link.addr) {
            self.send_oob(to, text);
        }
    }

    /// [`Self::send_oob_client`] to every client in the state `from` or above.
    pub(crate) fn send_oob_all(&mut self, from: State, text: &str) {
        for slot in 0..self.core.clients.len() {
            if (self.core.clients[slot].as_ref()).is_some_and(|c| c.state >= from) {
                self.send_oob_client(slot, text);
            }
        }
    }

    /// The slots past `CS_ZOMBIE`.
    pub fn client_count(&self) -> usize {
        self.core
            .clients
            .iter()
            .flatten()
            .filter(|c| c.state >= State::Connected)
            .count()
    }

    /// `SV_ClientCommand`'s sequence: one already run is skipped, one past
    /// the next drops the client (`EXE_LOSTRELIABLECOMMANDS`), the next is
    /// recorded as the last, its text the netchan's key.
    pub(crate) fn take_client_command(&mut self, slot: usize, seq: i32, text: &str) -> CommandSeq {
        let Some(c) = self.core.clients[slot].as_mut() else {
            return CommandSeq::Lost;
        };
        if seq <= c.link.last_client_command {
            return CommandSeq::Old;
        }
        if seq > c.link.last_client_command.wrapping_add(1) {
            self.drop_client(slot, "EXE_LOSTRELIABLECOMMANDS");
            return CommandSeq::Lost;
        }
        c.link.last_client_command = seq;
        c.link.netchan.last_client_command_string = text.to_string();
        CommandSeq::Next
    }

    /// One `clc_clientCommand`: the engine's own, matched case for case (CoD2's `ucmds` 0x817d9e0,
    /// CoD4's 0x826d398), then the game's. False when the client was dropped. One from the last
    /// level (`from_old`) runs only `disconnect` and `userinfo` (Q3's rule, not measured).
    pub(crate) fn client_command(
        &mut self,
        slot: usize,
        seq: i32,
        text: String,
        from_old: bool,
    ) -> bool {
        match self.take_client_command(slot, seq, &text) {
            CommandSeq::Old => return true,
            CommandSeq::Lost => return false,
            CommandSeq::Next => {}
        }
        log::debug!("client {slot} command {seq} {text:?}");
        let args = vcod_common::text::cmd_tokenize(G::wire(self).id().game, &text);
        self.core.argv1 = args.get(1).cloned().unwrap_or_default();
        let (protect, svs) = (self.int("sv_floodProtect"), self.core.sv_time_ms);
        let exempt = G::flood_exempt(&text, &args);
        let c = self.core.clients[slot].as_mut().unwrap();
        let game_ok = G::flood_ok(c, protect, svs, exempt) && !from_old;
        let Some(cmd) = args.first() else {
            return true;
        };
        let arg = args.get(1).map_or("", String::as_str);
        match cmd.as_str() {
            cmd if from_old && cmd != "disconnect" && cmd != "userinfo" => {}
            "cp" => {
                let argv: Vec<&str> = args.iter().map(String::as_str).collect();
                let (keyed, feed) = (G::keyed_iwds(self), self.core.checksum_feed);
                let ok = vcod_common::pak_checksum::verify_iwd_cp(&argv, keyed, feed);
                log::debug!("client {slot} cp {}", if ok { "ok" } else { "bad" });
                self.core.clients[slot].as_mut().unwrap().gamestate.pure = Some(ok);
            }
            "disconnect" => self.drop_client(slot, "EXE_DISCONNECTED"),
            // `SV_UpdateUserinfo_f` (CoD2 0x8090a04, CoD4 0x8170536).
            "userinfo" => {
                c.set_userinfo(arg);
                self.userinfo_changed(slot);
            }
            "vdr" | "download" | "nextdl" | "stopdl" | "donedl" | "retransdl" | "wwwdl" => {
                self.download_command(slot, &args)
            }
            m @ ("muteplayer" | "unmuteplayer") => c.voice.mute_command(arg, m == "muteplayer"),
            cmd => {
                // vcod's limits, a loading client's window included.
                let loading = c.state != State::Active && protect != 0 && !exempt;
                let limits = &mut c.link.game_commands;
                let ok = game_ok
                    && (c.bot
                        || (!loading || limits.take_loading(svs, protect))
                            && limits.take(svs, cmd.eq_ignore_ascii_case("score")));
                if ok {
                    self.game_command(slot, &args, &text);
                } else {
                    log::debug!("client text ignored for {slot}: {text}");
                }
            }
        }
        self.core.clients[slot]
            .as_ref()
            .is_some_and(|c| c.state != State::Zombie)
    }

    /// `ClientCommand` (CoD2 Mac 0x1a7684, cod2-protocol.md 3.4.1; cod4-netfields.md 8): at the
    /// intermission only `say`, `say_team` and `score`.
    fn game_command(&mut self, slot: usize, args: &[String], text: &str) {
        let addr = self.core.clients[slot].as_ref().map(|c| c.link.addr.ip());
        let (game, held) = (G::wire(self).id().game, G::at_intermission(self, slot));
        let server_id = G::server_id(self);
        let Some(rt) = G::script(self) else {
            return;
        };
        rt.host.clients[slot].addr = addr;
        let cmd = args[0].to_ascii_lowercase();
        let mut sends: Sends = Vec::new();
        match cmd.as_str() {
            "say" | "say_team" => {
                let mode = if cmd == "say" {
                    SayMode::All
                } else {
                    SayMode::Team
                };
                let rest = text.trim_start().split_once(char::is_whitespace);
                if let Some(line) = concat_args(game, rest.map_or("", |(_, r)| r)) {
                    for (to, line) in rt.say(slot, None, mode, &line) {
                        self.send_to(to, &line);
                    }
                }
            }
            // `Cmd_Score_f`: the scoreboard to the asker.
            "score" => sends.push((Some(slot), rt.scoreboard())),
            _ if held => {}
            // `mr <serverId> <menu> <response>`, 1.1's shapes (CoD2 0x8100d16).
            "mr" => {
                if let Some((menu, response)) = crate::server::parse_menu_response(text, server_id)
                {
                    rt.menu_response(slot, &menu, &response);
                }
            }
            _ => sends = G::level_command(self, slot, &cmd, args),
        }
        for (to, cmd) in sends {
            match to {
                Some(to) => self.send_server_command(to, &cmd),
                None => self.send_to_all(&cmd),
            }
        }
        self.flush_game_commands();
    }

    /// `SV_DropClient` (CoD2 0x808f02e, cod2-protocol.md 17.3; CoD4 0x817096e, cod4-handshake.md
    /// 2): the slot turns `CS_ZOMBIE` and carries the client's reason.
    pub(crate) fn drop_client(&mut self, slot: usize, reason: &str) {
        let c = self.core.clients.get_mut(slot).and_then(Option::as_mut);
        let Some(c) = c.filter(|c| c.state != State::Zombie) else {
            return;
        };
        let was = std::mem::replace(&mut c.state, State::Zombie);
        c.download.close();
        let name = c.name.clone();
        log::info!("{slot}:{name} {reason}");
        // The first slot with the client's address; a bot has none.
        if !c.bot {
            self.core.challenges.release(c.link.addr);
        }
        G::free_level_slot(self, slot);
        self.flush_game_commands();
        G::tell_dropped(self, slot, was, &name, reason);
    }

    /// `SV_CheckTimeouts` (CoD2 0x809657e, cod2-protocol.md 17.3; CoD4 0x8175830,
    /// cod4-server-frame.md 3): a zombie silent `sv_zombietime` is freed, anyone else dropped on
    /// the sixth frame past his timeout.
    pub(crate) fn check_timeouts(&mut self) {
        let svs = self.core.sv_time_ms;
        let free_before = svs - self.int("sv_zombietime") * 1000;
        for slot in 0..self.core.clients.len() {
            let Some(c) = self.core.clients[slot].as_ref() else {
                continue;
            };
            if c.bot && c.state != State::Zombie {
                continue;
            }
            let drop_before = svs - G::timeout_ms(self, c);
            let c = self.core.clients[slot].as_mut().unwrap();
            c.link.last_packet_ms = c.link.last_packet_ms.min(svs);
            if c.state == State::Zombie {
                if c.link.last_packet_ms < free_before {
                    log::debug!("Going from CS_ZOMBIE to CS_FREE for client #{slot}");
                    self.core.clients[slot] = None;
                }
            } else if c.link.last_packet_ms >= drop_before {
                c.link.timeout_count = 0;
            } else {
                c.link.timeout_count += 1;
                if c.link.timeout_count > TIMEOUT_FRAMES {
                    self.drop_client(slot, "EXE_TIMEDOUT");
                    if !G::TIMED_OUT_ZOMBIE {
                        self.core.clients[slot] = None;
                    }
                }
            }
        }
    }

    /// `SV_ClientEnterWorld` (CoD2 0x808f628, CoD4 0x8172888): his first snapshot
    /// is due now, not at a loading client's next keepalive.
    pub(crate) fn enter_world(&mut self, slot: usize) {
        let c = self.core.clients[slot].as_mut().unwrap();
        c.state = State::Active;
        c.link.next_message_ms = self.core.sv_time_ms;
        log::info!("client {slot} entered the world");
        G::begin(self, slot);
    }

    /// `SV_UserMove` (CoD2 0x8090e34, CoD4 0x8172560) past its cmds' read: the ping, a primed
    /// client into the world with the `first` cmd as his last thought (cod2-protocol.md 4.4,
    /// cod4-netfields.md 14.3.3), then the pure check. False when that dropped him.
    pub(crate) fn take_move(&mut self, slot: usize, message_ack: i32, first: i32) -> bool {
        let c = self.core.clients[slot].as_mut().unwrap();
        if message_ack >= 0 {
            // `svs.time` steps a frame at a time: a client that answers inside the
            // frame reads 0 (cod2-protocol.md 3.4.1).
            c.link.ping_ring[message_ack as usize % PACKET_BACKUP].1 = self.core.sv_time_ms;
        }
        if c.state == State::Primed {
            c.gamestate.last_cmd_time = first;
            self.enter_world(slot);
        }
        let refusal = match self.core.clients[slot].as_ref().unwrap().gamestate.pure {
            _ if !G::pure(self) => return true,
            Some(true) => return true,
            None => "EXE_CANNOTVALIDATEPURECLIENT",
            Some(false) => "EXE_UNPURECLIENTDETECTED",
        };
        self.drop_client(slot, refusal);
        false
    }

    /// A move's cmds, each by its `serverTime`: one past the packet's newest or at or before the
    /// last thought is skipped, and only an active client's is thought (cod2-protocol.md 14.1).
    pub(crate) fn run_cmds(&mut self, slot: usize, cmds: Vec<(i32, G::Cmd)>) {
        let now = self.core.sv_time_ms;
        let newest = cmds.last().map_or(0, |c| c.0);
        for (time, cmd) in cmds {
            let c = self.core.clients[slot].as_mut().unwrap();
            if time > newest
                || time <= c.gamestate.last_cmd_time
                || time.wrapping_sub(now) > G::CMD_AHEAD_MS
            {
                continue;
            }
            c.gamestate.last_cmd_time = time;
            if c.state == State::Active && !G::think(self, slot, &cmd) {
                return self.drop_client(slot, crate::game::inactivity::DROPPED);
            }
        }
        self.flush_game_commands();
    }

    /// `SV_CalcPings`: each client's ping into the level's roster, 999 for one not yet in the
    /// world.
    pub(crate) fn calc_pings(&mut self) {
        for slot in 0..self.core.clients.len() {
            let Some(c) = self.core.clients[slot].as_mut() else {
                continue;
            };
            c.link.ping = if c.bot {
                G::BOT_PING
            } else if c.state == State::Active {
                link::calc_ping(&c.link.ping_ring)
            } else {
                999
            };
            let ping = c.link.ping;
            if let Some(rt) = G::script(self) {
                rt.set_ping(slot, ping);
            }
        }
    }

    /// A client just let in from `from`, in `CS_CONNECTED`, its first message due now.
    pub(crate) fn new_client(
        &self,
        from: SocketAddr,
        qport: u16,
        challenge: i32,
        userinfo: &str,
        extra: G::Extra,
    ) -> Conn<G> {
        let svs = self.core.sv_time_ms;
        let lan = link::Lan::Cod2.is_lan(from.ip());
        let (rates, voice) = G::rates(self, userinfo, lan);
        let netchan = ServerNetchan::with_params(qport, challenge, NetchanParams::COD2);
        let mut link = Link::new(from, netchan, userinfo.to_string());
        link.next_message_ms = svs;
        link.last_packet_ms = svs;
        let voice = crate::voice::ClientVoice::new(voice);
        Conn::connected(link, svs, rates, lan, voice, extra)
    }

    /// `SV_UserinfoChanged` (CoD2 0x80907cc, CoD4 0x8170320), then the game's
    /// `ClientUserinfoChanged` (CoD2 0x80f8c5e, CoD4 0x80a8068).
    fn userinfo_changed(&mut self, slot: usize) {
        let c = self.core.clients[slot].as_ref().unwrap();
        let (rates, voice) = G::rates(self, &c.link.userinfo, c.lan);
        let c = self.core.clients[slot].as_mut().unwrap();
        (c.rates, c.voice.send) = (rates, voice);
        let (ip, name) = (c.link.addr.ip(), c.link.raw_name().to_string());
        if let Some(rt) = G::script(self) {
            rt.host.clients[slot].addr = Some(ip);
            rt.userinfo_changed(slot, &name);
        }
    }

    /// The engine's `vdr` and download commands (CoD2 0x817d9e0, cod2-protocol.md 17.5; CoD4
    /// 0x826d398, cod4-handshake.md 11).
    pub(crate) fn download_command(&mut self, slot: usize, args: &[String]) {
        let arg = args.get(1).map_or("", String::as_str);
        let atoi = crate::game::builtins::cvar::atoi;
        let svs = self.core.sv_time_ms;
        let Some(c) = self.core.clients[slot].as_mut() else {
            return;
        };
        match args[0].as_str() {
            // The pure verdict back to unknown (CoD2 0x80907ba).
            "vdr" => c.gamestate.pure = None,
            "download" => c.download.begin(arg),
            "nextdl" => {
                if !c.download.next_dl(atoi(arg), svs) {
                    self.drop_client(slot, "broken download");
                }
            }
            "stopdl" => {
                if c.download.active() {
                    log::debug!(
                        "clientDownload: {slot} : file {:?} aborted",
                        c.download.name
                    );
                }
                c.download.close();
            }
            "donedl" => {
                if G::DONEDL_CLOSES {
                    c.download.close();
                }
                // One gamestate a message turn, however many `donedl`s ask.
                if !gamestate_last(c) {
                    self.send_gamestate(slot);
                }
            }
            "retransdl" => c.download.transfer.retransmit(atoi(arg)),
            _ => match c.download.wwwdl(arg, &c.name) {
                Www::None => {}
                Www::Gamestate if gamestate_last(c) => {}
                Www::Gamestate => self.send_gamestate(slot),
                Www::Drop(why) => self.drop_client(slot, why),
            },
        }
    }

    /// `SV_AddServerCommand` for one game or engine command, its type read
    /// off its letter ([`ConnGame::ignorable`]); a full ring drops the
    /// client.
    pub fn send_server_command(&mut self, slot: usize, text: &str) {
        let Some(c) = self.core.clients.get_mut(slot).and_then(Option::as_mut) else {
            return;
        };
        if !G::takes_commands(c) {
            return;
        }
        let text: &str = &commands::client_copy(text);
        log::trace!("to client {slot}: {text:?}");
        let active = c.state == State::Active;
        if !commands::add(
            &mut c.link,
            &mut c.reliable_kept,
            active,
            text,
            !G::ignorable(text),
        ) {
            self.drop_client(slot, "EXE_SERVERCOMMANDOVERFLOW");
        }
    }

    /// `SV_GameSendServerCommand`: `cmd` to one client or to every one.
    pub(crate) fn send_to(&mut self, to: crate::game::commands::Recipient, cmd: &str) {
        match to {
            crate::game::commands::Recipient::All => self.send_to_all(cmd),
            crate::game::commands::Recipient::One(slot) => {
                self.send_server_command(slot.index(), cmd)
            }
        }
    }

    /// `SV_SendServerCommand(NULL, ..)`: every client past `CS_CONNECTED`,
    /// zombies left out.
    pub(crate) fn send_to_all(&mut self, cmd: &str) {
        for slot in 0..self.core.clients.len() {
            if self.core.clients[slot]
                .as_ref()
                .is_some_and(|c| c.state > State::Connected)
            {
                self.send_server_command(slot, cmd);
            }
        }
    }

    /// `SV_SetConfigstring` (cod2_lnxded 0x8092780, cod4_lnxded 0x8173e54):
    /// nothing when the table holds the value, else the table, and `d` or
    /// its `x`/`y`/`z` pieces to every client past `CS_CONNECTED`.
    pub(crate) fn set_configstring(&mut self, i: usize, value: String) {
        if self.core.configstrings[i] == value {
            return;
        }
        let cmds = configstring_commands(i, &value, G::configstring_piece(i));
        self.core.configstrings[i] = value;
        for cmd in &cmds {
            self.send_to_all(cmd);
        }
    }

    /// [`Self::set_configstring`] of a game write: 0 and 1 are the engine's
    /// (cod2-protocol.md 15.4.1.8).
    fn write_configstring(&mut self, i: usize, value: String) {
        if (2..self.core.configstrings.len()).contains(&i) {
            self.set_configstring(i, value);
        }
    }

    /// The script's configstrings, server commands and console lines out to their clients
    /// in the order they were written, as retail sends each at once (cod2-map-cycle.md 3).
    /// The dvar mirror's changes wait for the next `SV_Frame`'s head.
    pub(crate) fn flush_game_commands(&mut self) {
        let Some(rt) = G::script(self) else {
            return;
        };
        let writes = rt.host.configstrings.take_writes_stamped();
        let commands = rt.host.client_commands.take_stamped();
        let console = std::mem::take(&mut rt.host.console);
        let mut writes = writes.into_iter().peekable();
        for (seq, to, cmd) in commands {
            while let Some((_, i, v)) = writes.next_if(|w| w.0 < seq) {
                self.write_configstring(i, v);
            }
            self.send_to(to, &cmd);
        }
        for (_, i, v) in writes {
            self.write_configstring(i, v);
        }
        self.core.console.extend(console);
        G::flushed(self);
    }

    /// `SV_SendMessageToClient` (cod2_lnxded 0x809aba2, cod4_lnxded 0x8178b3e): the
    /// message's first packet now, the rest a turn each ([`super::send_messages`]), then
    /// `nextSnapshotTime` ([`link::pace`]; cod2-protocol.md 17.2, cod4-handshake.md 15).
    pub(crate) fn transmit(&mut self, slot: usize, ops: Vec<u8>) {
        let svs = self.core.sv_time_ms;
        let max_rate = self.int("sv_maxRate");
        let Some(c) = self.core.clients[slot].as_ref() else {
            return;
        };
        let sequence = c.link.netchan.outgoing_sequence as i32;
        let mut pkts = G::netchan_out(self, slot, ops);
        // The compressed message with its acknowledge: one packet less its
        // sequence, or each fragment less its 10-byte header.
        let bytes = match pkts.as_slice() {
            [one] => one.len() - 4,
            many => many.iter().map(|p| p.len() - 10).sum(),
        };
        if !G::back_off(self, slot, sequence) {
            let c = self.core.clients[slot].as_mut().unwrap();
            let idle = c.state != State::Active && !c.download.active();
            match link::pace(
                svs,
                bytes,
                c.lan,
                c.rates.send_rate(max_rate),
                c.rates.snapshot_msec,
                idle,
            ) {
                link::Pace::Lan => c.link.next_message_ms = svs - 1,
                link::Pace::At { next, delayed } => {
                    c.link.next_message_ms = next;
                    c.link.rate_delayed = delayed;
                    // Off a delta: the first whole snapshot is no measure.
                    if (1..RATE_CAP_HINT).contains(&max_rate)
                        && delayed
                        && c.state == State::Active
                        && c.gamestate.delta_message > c.gamestate.message
                        && !std::mem::replace(&mut self.core.rate_cap_told, true)
                    {
                        log::info!(
                            "sv_maxRate {max_rate} limits internet players to about {} snapshots \
                             a second; --set sv_maxRate={RATE_CAP_HINT} lifts it",
                            1000 / link::rate_msec(bytes, max_rate).max(1)
                        );
                    }
                }
            }
        }
        let c = self.core.clients[slot].as_mut().unwrap();
        let to = c.link.addr;
        if !pkts.is_empty() {
            self.core.outbox.push((to, pkts.remove(0)));
        }
        c.link.unsent = pkts.into();
    }

    /// `SV_SendClientGameState`: the unacknowledged commands and the gamestate, its message
    /// marked, the client `CS_PRIMED` with no delta base and no pure verdict.
    pub(crate) fn send_gamestate(&mut self, slot: usize) {
        let mut w = MsgWriter::new();
        let c = self.core.clients[slot].as_mut().unwrap();
        write_pending_commands(&mut w, c);
        let sequence = c.link.netchan.reliable_sequence as i32;
        G::write_gamestate(self, &mut w, slot, sequence);
        let c = self.core.clients[slot].as_mut().unwrap();
        let message = c.link.netchan.outgoing_sequence as i32;
        c.gamestate = SentGamestate::new(message);
        c.state = State::Primed;
        log::info!("client {slot} gamestate, message {message}");
        self.transmit(slot, w.into_ops());
    }

    /// Whether `slot` takes a turn in `SV_SendClientMessages`
    /// ([`super::send_messages`]): a client with a socket whose
    /// `nextSnapshotTime` came.
    pub(crate) fn message_due(&self, slot: usize) -> bool {
        let svs = self.core.sv_time_ms;
        self.core.clients[slot]
            .as_ref()
            .is_some_and(|c| !c.bot && c.link.next_message_ms <= svs)
    }

    /// The turn's next fragment, paced on the bytes left.
    pub(crate) fn next_fragment(&mut self, slot: usize) -> Option<(SocketAddr, Vec<u8>)> {
        let svs = self.core.sv_time_ms;
        let max_rate = self.int("sv_maxRate");
        let c = self.core.clients[slot].as_mut()?;
        let pkt = c.link.unsent.pop_front()?;
        let left = pkt.len() - 10 + c.link.unsent.iter().map(|p| p.len() - 10).sum::<usize>();
        c.link.next_message_ms = svs + link::rate_msec(left, c.rates.send_rate(max_rate));
        Some((c.link.addr, pkt))
    }

    /// The clients' half of `SV_Shutdown`: everyone dropped with `reason`,
    /// his last message in the outbox to its last fragment, every slot and
    /// challenge free.
    pub(crate) fn final_messages(&mut self, reason: &str) {
        for slot in 0..self.core.clients.len() {
            self.drop_client(slot, reason);
        }
        for slot in 0..self.core.clients.len() {
            if self.core.clients[slot].as_ref().is_some_and(|c| !c.bot) {
                G::send_now(self, slot);
            }
            if let Some(c) = self.core.clients[slot].take() {
                let rest = c.link.unsent.into_iter().map(|p| (c.link.addr, p));
                self.core.outbox.extend(rest);
            }
        }
        self.core.challenges.clear();
    }

    /// A map cycle command's result: after a failure whatever
    /// [`super::rotation::Loads::failed`] says comes next, until a level is
    /// up. The failure that leaves none is [`EngineCore::fatal`].
    pub(super) fn go_on(&mut self, what: &str, mut r: anyhow::Result<()>, out: &mut Redirect) {
        use super::rotation::Next;
        loop {
            let rotating = std::mem::take(&mut self.core.loads.rotating);
            let Some(e) = r.err() else {
                return;
            };
            let [_, map, gametype] = G::names(self).map(str::to_string);
            let up = G::level_up(self);
            let next = self.core.loads.failed(rotating, &map, &gametype, up);
            if next == Next::End {
                self.core.fatal = Some(e.context(what.to_string()));
                return;
            }
            log::error!("{what}: {e:#}; {next}");
            out.print(&format!("{e:#}; {next}\n"));
            r = match next {
                Next::Rotate => G::map_rotate(self, out),
                Next::Restart => G::fast_restart(self, out),
                Next::Map { map, gametype } => {
                    G::set_dvar(self, "g_gametype", &gametype);
                    G::spawn_server(self, &map, out)
                }
                Next::Keep | Next::End => return,
            };
        }
    }

    /// `SV_PreGameUserVoice` (cod2_lnxded 0x809c3c6, cod4_lnxded
    /// 0x817bc58): every other client past `CS_ZOMBIE` that has not muted
    /// the talker and wants voice, no game rule asked.
    pub(crate) fn pre_game_voice(&mut self, talker: usize, frame: &[u8]) {
        for (n, c) in self.core.clients.iter_mut().enumerate() {
            let Some(c) = c.as_mut() else { continue };
            if n != talker && c.state > State::Zombie && !c.voice.muted[talker] && c.voice.send {
                c.voice.queue(talker, frame);
            }
        }
    }

    /// `G_BroadcastVoice`'s loop: `frame` queued for each client the
    /// level's rules let hear `talker` (`voicers` by slot).
    pub(crate) fn queue_voice(
        &mut self,
        talker: usize,
        frame: &[u8],
        rules: &crate::voice::Rules,
        voicers: &[Option<crate::voice::Voicer>],
    ) {
        let Some(t) = voicers.get(talker).copied().flatten() else {
            return;
        };
        for (i, l) in voicers.iter().enumerate() {
            if let Some(l) = l
                && crate::voice::hears(rules, &t, l, i == talker)
            {
                self.core.clients[i]
                    .as_mut()
                    .unwrap()
                    .voice
                    .queue(talker, frame);
            }
        }
    }

    /// `Cbuf_Execute` over the queued console lines, each split on `;` (a
    /// passed `g_gametype` vote queues `g_gametype tdm; map_restart`), their
    /// prints logged. A line queued meanwhile waits for the next frame.
    pub(crate) fn run_console(&mut self) {
        if !self.core.open_drain() {
            return;
        }
        let mut lines: VecDeque<String> = std::mem::take(&mut self.core.console)
            .iter()
            .flat_map(|l| vcod_common::text::split_commands(l))
            .collect();
        while let Some(line) = lines.pop_front() {
            self.exec(&line, &mut Redirect::log());
            self.insert_lines(&mut lines);
        }
    }

    /// One line as rcon runs it: what it execs runs before the redirect
    /// ends, all of it into `out`.
    pub(crate) fn run_line(&mut self, line: &str, out: &mut Redirect) {
        self.core.execs = 0;
        let mut lines = VecDeque::from([line.to_string()]);
        while let Some(line) = lines.pop_front() {
            self.exec(&line, out);
            self.insert_lines(&mut lines);
        }
    }

    /// What the line just run put ahead of `lines`; after a `wait` they
    /// all go back ahead of the console's queue.
    fn insert_lines(&mut self, lines: &mut VecDeque<String>) {
        for l in self.core.inserted.drain(..).rev() {
            lines.push_front(l);
        }
        if self.core.console_waits > 0 {
            for l in lines.drain(..).rev() {
                self.core.console.push_front(l);
            }
        }
    }

    /// A console write of a dvar (CoD2 0x80b2afa, cod2-protocol.md 15.4.1.2; CoD4 0x819ff1e,
    /// cod4-handshake.md 14.5), unless refused ([`Cvars::dvar_refusal`]), as a file root
    /// ([`crate::cvars::FILE_ROOTS`]) always is. A latched value waits for the next load.
    pub(crate) fn console_set(&mut self, name: &str, value: &str, out: &mut Redirect) {
        if let Some(msg) = self.game.dvars().dvar_refusal(name, value) {
            out.print(&msg);
            return;
        }
        if crate::cvars::is_file_root(name) {
            out.print(&format!("{name} is write protected.\n"));
            return;
        }
        match self.game.dvars_mut().dvar_latch(name, value) {
            Some(msg) => out.print(&msg.unwrap_or_default()),
            None => G::set_dvar(self, name, value),
        }
        if let Some(line) = crate::cvars::no_effect_now(G::wire(self).id().game, name) {
            out.print(&format!("{line}\n"));
        }
    }

    /// `SV_ChangeMaxClients` at a spawn (CoD2 0x8092eee, cod2-protocol.md 15.4.1.3): a
    /// latched `sv_maxclients` goes live, raised to the highest slot `held` plus one, so no
    /// client in reach is cut. Returns the slots there are.
    pub(crate) fn change_max_clients(&mut self, held: impl Fn(&G::Client) -> bool) -> usize {
        let count = (self.core.clients.iter())
            .rposition(|c| c.as_ref().is_some_and(&held))
            .map_or(1, |i| i + 1);
        let atoi = vcod_common::text::atoi;
        let dvars = self.game.dvars_mut();
        let old = atoi(dvars.get("sv_maxclients"));
        dvars.apply_latched_of(&["sv_maxclients"]);
        dvars.clear_modified("sv_maxclients");
        if atoi(dvars.get("sv_maxclients")) < count as i32 {
            dvars.set("sv_maxclients", &count.to_string());
        }
        let n = atoi(dvars.get("sv_maxclients"));
        if n != old {
            self.core.clients.truncate(count);
        }
        let n = (n.max(1) as usize).min(crate::server::MAX_CLIENTS);
        self.core.clients.resize_with(n, || None);
        n
    }

    /// `SVC_Info`, its keys in their order (cod2-protocol.md 1.4,
    /// cod4-handshake.md 2; the two engines' are one routine).
    pub(crate) fn svc_info(&mut self, challenge: &str) -> String {
        let mut i = vcod_common::net::connectionless::Info::new();
        i.set("challenge", challenge);
        i.set("protocol", G::PROTOCOL);
        let [hostname, mapname, gametype] = G::names(self);
        i.set("hostname", hostname);
        i.set("mapname", mapname);
        let clients = self.client_count();
        if clients > 0 {
            i.set("clients", clients);
        }
        // A private slot shows while it is in use (cod2-protocol.md 17.1).
        let public = self.public_slots();
        let private = self.core.clients[..public.start].iter().flatten();
        let shown = public.len() + private.filter(|c| c.state >= State::Connected).count();
        if shown > 0 {
            i.set("sv_maxclients", shown);
        }
        i.set("gametype", gametype);
        if G::pure(self) {
            i.set("pure", 1);
        }
        let set_on = |i: &mut vcod_common::net::connectionless::Info, key: &str, v: i32| {
            if v != 0 {
                i.set(key, v);
            }
        };
        set_on(&mut i, "minPing", self.int("sv_minPing"));
        set_on(&mut i, "maxPing", self.int("sv_maxPing"));
        i.set("game", self.game.dvars().get("fs_game"));
        set_on(&mut i, "sv_allowAnonymous", self.int("sv_allowAnonymous"));
        set_on(&mut i, "con_disabled", self.int("sv_disableClientConsole"));
        if !self.game.dvars().get("g_password").is_empty() {
            i.set("pswrd", 1);
        }
        set_on(&mut i, "ff", self.int(G::FF_KC[0]));
        set_on(&mut i, "kc", self.int(G::FF_KC[1]));
        i.set("hw", 1);
        i.set("mod", u8::from(G::modded(self)));
        i.set("voice", self.int("sv_voice"));
        i.set("pb", self.int("sv_punkbuster"));
        format!("infoResponse\n{i}")
    }

    /// `SVC_Status`: the serverinfo with `challenge`, `pswrd` and `mod`
    /// appended, then a `score ping "name"` line for each client past
    /// `CS_ZOMBIE` (cod2-protocol.md 1.5, cod4-handshake.md 14).
    pub(crate) fn svc_status(&mut self, challenge: &str) -> String {
        let mut info = G::serverinfo(self);
        info.set_value_for_key("challenge", challenge);
        let password = !self.game.dvars().get("g_password").is_empty();
        info.set_value_for_key("pswrd", u8::from(password));
        info.set_value_for_key("mod", u8::from(G::modded(self)));
        let mut text = format!("statusResponse\n{info}\n");
        for slot in 0..self.core.clients.len() {
            let score = G::status_score(self, slot);
            let Some(c) = self.core.clients[slot].as_ref() else {
                continue;
            };
            if c.state >= State::Connected {
                text.push_str(&format!("{score} {} \"{}\"\n", c.link.ping, c.name));
            }
        }
        text
    }

    /// `SVC_RemoteCommand` (cod2-protocol.md 1.6, cod4-handshake.md 14.2):
    /// `rcon_password`, 1.1's 500 ms window, the log line, 1.7's refusals, the
    /// output back as `print` packets.
    pub(crate) fn remote_command(&mut self, from: SocketAddr, args: &[String], now: Instant) {
        let password = self.game.dvars().get("rcon_password").to_string();
        let mut out = Redirect::default();
        let verdict = self.core.rcon.check(&password, args, from.ip(), now);
        if let Some(line) = crate::rcon::log_line(&verdict, from, args) {
            log::info!("{line}");
        }
        match verdict {
            Verdict::Limited => return,
            Verdict::NoPassword | Verdict::BadPassword => {
                out.print(verdict.login_refusal(args).unwrap_or_default())
            }
            Verdict::Run(None) => {}
            Verdict::Run(Some(line)) => {
                let ran = vcod_common::contain::catch(false, || self.run_line(&line, &mut out));
                if let Err(msg) = ran {
                    self.level_panicked("an rcon command", &msg, now);
                }
            }
        }
        if !G::answers(self) {
            return;
        }
        for text in out.finish() {
            self.send_oob(from, &text);
        }
    }

    /// `SV_DirectConnect` on a plain-text `connect "<userinfo>"` up to `ClientConnect`
    /// (cod2-protocol.md 17.1, cod4-handshake.md 3, 9), with vcod's per-address cap. The
    /// same client again takes its old slot; a refused password leaves it free.
    pub(crate) fn connect_slot(&mut self, from: SocketAddr, userinfo: &str) -> Option<Admit> {
        let svs = self.core.sv_time_ms;
        let key = |k: &str| vcod_common::net::info_value_for_key(userinfo, k).unwrap_or("");
        let atoi = crate::game::builtins::cvar::atoi;
        if atoi(key("protocol")) != G::PROTOCOL {
            let refusal = format!("error\nEXE_SERVER_IS_DIFFERENT_VER\u{15}{}\n", G::VERSION);
            self.send_oob(from, &refusal);
            return None;
        }
        let challenge = atoi(key("challenge"));
        let qport = atoi(key("qport")) as u16;
        let same = |c: &G::Client| {
            c.link.addr.ip() == from.ip()
                && (c.link.netchan.qport == qport || c.link.addr.port() == from.port())
        };
        let limit = self.int("sv_reconnectlimit") * 1000;
        if self
            .core
            .clients
            .iter()
            .flatten()
            .find(|c| same(c))
            .is_some_and(|c| svs - c.last_connect_ms < limit)
        {
            log::debug!("{from}: reconnect rejected: too soon");
            return None;
        }
        let Some((ci, ping)) = self.core.challenges.connect(from, challenge, svs) else {
            self.send_oob(from, "error\nEXE_BAD_CHALLENGE");
            return None;
        };
        let guid = self.core.challenges.guid(ci).to_string();
        if self.refuse_banned(from, &guid) {
            self.core.challenges.clear_slot(ci);
            return None;
        }
        log::debug!("Client {ci} connecting with {ping} challenge ping from {from}");
        if !link::Lan::Cod2.is_lan(from.ip()) {
            let (min, max) = (self.int("sv_minPing"), self.int("sv_maxPing"));
            if min != 0 && ping < min {
                self.send_oob(from, "error\nEXE_ERR_HIGH_PING_ONLY");
                return None;
            }
            if max != 0 && ping > max {
                self.send_oob(from, "error\nEXE_ERR_LOW_PING_ONLY");
                return None;
            }
        }
        let slot = match self
            .core
            .clients
            .iter()
            .position(|c| c.as_ref().is_some_and(same))
        {
            Some(slot) => {
                // vcod's guard, as CoD1's `direct_connect`: retail gives a live slot to any
                // challenge of the ip, a host's behind the same NAT too.
                if self.core.clients[slot].as_ref().is_some_and(|c| {
                    c.state > State::Zombie
                        && c.link.netchan.challenge != challenge
                        && svs.wrapping_sub(c.link.last_packet_ms) < RECONNECT_SILENCE_MS
                }) {
                    log::debug!(
                        "{from}: connect with a foreign challenge refused, client {slot} is live"
                    );
                    return None;
                }
                if self.core.clients[slot]
                    .as_ref()
                    .is_some_and(|c| c.state > State::Zombie)
                {
                    G::free_level_slot(self, slot);
                }
                slot
            }
            None => {
                if self.refuse_per_ip(from, false) {
                    return None;
                }
                // `strcmp`, so an empty one matches an empty one.
                let start = if key("password") == self.game.dvars().get("sv_privatePassword") {
                    0
                } else {
                    self.public_slots().start
                };
                let Some(slot) =
                    (start..self.core.clients.len()).find(|&i| self.core.clients[i].is_none())
                else {
                    self.send_oob(from, "error\nEXE_SERVERISFULL");
                    return None;
                };
                slot
            }
        };
        if G::password_refused(self, key("password")) {
            self.core.clients[slot] = None;
            self.send_oob(from, "error\nGAME_INVALIDPASSWORD");
            return None;
        }
        Some(Admit {
            slot,
            qport,
            challenge,
            ci,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_id_steps_as_retail_s() {
        assert_eq!(spawn_server_id(0), 16);
        assert_eq!(spawn_server_id(17), 33);
        assert_eq!(spawn_server_id(0x1f), 0x2f);
        assert_eq!(spawn_server_id(0xf3), 0x13);
        assert_eq!(restart_server_id(16), 17);
        assert_eq!(restart_server_id(0x1f), 0x10);
    }
}
