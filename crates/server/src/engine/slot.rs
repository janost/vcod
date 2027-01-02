//! The part of a client slot every server keeps under the same rules
//! ([`Link`]): the netchan and the reliable rings' acks, the pings, the message
//! pacing and the timeout clock. CoD2 and CoD4 share the rest of the slot too
//! ([`Conn`]); CoD1's client keeps its own.

use std::collections::VecDeque;
use std::net::SocketAddr;
use vcod_common::net::netchan::{ClientMessage, NetchanParams, ServerNetchan};

use super::conn::{ConnGame, FrameOf};
use super::download::Download;
use super::link::Rates;

/// `PACKET_BACKUP`, the same 32 on every game: the frame and ping rings.
pub const PACKET_BACKUP: usize = 32;

/// How far past `incoming_sequence` a message nobody read to its end may move
/// it ([`Link::in_window`]). vcod's bound: retail commits any sequence
/// (cod2-protocol.md 2.2).
const UNREAD_SEQUENCE_WINDOW: u32 = 32;

/// How long after his last message under the running `serverId` one under another counts as
/// forged ([`Link::reads_under`]): the longest a client can go unanswered for it.
const READ_UNDER_MS: i32 = 3000;

pub struct Link {
    pub addr: SocketAddr,
    pub netchan: ServerNetchan,
    pub userinfo: String,
    /// `lastClientCommand`; goes back out as every message's `reliableAcknowledge`.
    pub last_client_command: i32,
    /// The client's `reliableAcknowledge`, what it has seen of our server commands.
    pub reliable_ack: i32,
    /// `reliableSent`: the last server command a message has carried. Only
    /// the ones past it can still be squashed.
    pub reliable_sent: i32,
    /// `cl->nextReliableTime`: the end of the flood-protection window the
    /// last non-exempt client command opened.
    pub next_reliable_ms: i32,
    /// vcod's own limits on the game commands the flood rule lets through.
    pub game_commands: super::commands::GameCommands,
    /// `frames[].messageSent` and `.messageAcked` by `outgoingSequence & 31`:
    /// the server clock when the message went out, and when the last move
    /// message acking it arrived, -1 until then.
    pub ping_ring: [(i32, i32); PACKET_BACKUP],
    /// `cl->ping`, `SV_CalcPings`' average over [`Self::ping_ring`]; 999
    /// until in the world.
    pub ping: i32,
    /// `nextSnapshotTime`: no message goes out before this server time.
    pub next_message_ms: i32,
    /// `netchan.unsentFragments`: the rest of a fragmented message, one
    /// packet per frame turn.
    pub unsent: VecDeque<Vec<u8>>,
    /// `cl->rateDelayed`: the last off-LAN message's rate interval reached
    /// the snapshot interval; the next snapshot carries it in `snapFlags`.
    pub rate_delayed: bool,
    /// `lastPacketTime` on the server clock: on CoD1 `svs.time` between
    /// frames, the last frame's, when the packet was taken. What frees a
    /// zombie.
    pub last_packet_ms: i32,
    /// The `serverId` and server time of the last message read to its end, once the level's
    /// gamestate went out: before it a forged one would cost the client his answer.
    pub read_under: Option<(u8, i32)>,
    /// `timeoutCount`: consecutive frames past `sv_timeout`; the sixth
    /// drops the client (`SV_CheckTimeouts`, cod_lnxded 0x808cbc0).
    pub timeout_count: u32,
    /// The word at `cl+4` that `SV_WriteSnapshotToClient` (0x808dee0) sets on
    /// an active client's snapshot: a zombie never sent one carries
    /// `SNAPFLAG_NOT_ACTIVE` (protocol-1.1.md, snapFlags).
    pub was_active: bool,
}

impl Link {
    /// A fresh connection: nothing acked or sent, the ring empty, every
    /// clock at 0 (a caller on another clock sets its own).
    pub fn new(addr: SocketAddr, netchan: ServerNetchan, userinfo: String) -> Self {
        Link {
            addr,
            netchan,
            userinfo,
            last_client_command: 0,
            reliable_ack: 0,
            reliable_sent: 0,
            next_reliable_ms: 0,
            game_commands: Default::default(),
            ping_ring: [(0, 0); PACKET_BACKUP],
            ping: 999,
            next_message_ms: 0,
            unsent: VecDeque::new(),
            rate_delayed: false,
            last_packet_ms: 0,
            read_under: None,
            timeout_count: 0,
            was_active: false,
        }
    }

    /// The userinfo's `name` as sent.
    pub fn raw_name(&self) -> &str {
        vcod_common::net::info_value_for_key(&self.userinfo, "name").unwrap_or("")
    }

    /// Whether a client message's `reliableAcknowledge` is a ring or more behind
    /// `reliable_sequence` (cod2-protocol.md 3.4, "Acknowledge"); one past the sequence
    /// passes. In i64: near `i32::MIN` it must not wrap into the window.
    pub fn reliable_ack_behind(&self, ack: i32) -> bool {
        let seq = i64::from(self.netchan.reliable_sequence);
        seq - i64::from(ack) >= self.netchan.reliable.len() as i64
    }

    /// Whether a message not read to its end may move the slot: any forgery can carry a far
    /// sequence, which would stall the client behind it.
    pub fn in_window(&self, m: &ClientMessage) -> bool {
        m.sequence.wrapping_sub(self.netchan.incoming_sequence) <= UNREAD_SEQUENCE_WINDOW
    }

    /// Whether the client plays under `server_id`. His own only moves on and the netchan takes
    /// no older sequence, so a message under another one is forged: vcod's, retail answers it
    /// (cod2-protocol.md 2.2).
    pub fn reads_under(&self, server_id: u8, svs: i32) -> bool {
        self.read_under.is_some_and(|(id, at)| {
            id == server_id && (0..READ_UNDER_MS).contains(&svs.wrapping_sub(at))
        })
    }

    /// Retail's clamp on a message [`Self::reliable_ack_behind`] names: every command taken as
    /// acknowledged, the message dropped, its sequence kept [in the window](Self::in_window).
    pub fn take_ack_clamp(&mut self, m: &ClientMessage) {
        self.reliable_ack = self.netchan.reliable_sequence as i32;
        if self.in_window(m) {
            self.netchan.accept(m);
        }
    }
}

/// Seconds a CoD1 or CoD2 slot without one netchan message keeps it, when
/// `sv_timeout` is longer: vcod's, so that a flood that never answers frees its
/// slots. CoD4's `sv_connectTimeout` covers it there.
pub const NO_NETCHAN_TIMEOUT_S: i32 = 15;

/// The timeout, in ms, `SV_CheckTimeouts` holds a CoD1 or CoD2 slot to:
/// `sv_timeout`, capped at [`NO_NETCHAN_TIMEOUT_S`] until a netchan
/// message from the client has been taken.
pub fn timeout_ms(link: &Link, sv_timeout_s: i32) -> i32 {
    let s = if link.netchan.incoming_sequence == 0 {
        sv_timeout_s.min(NO_NETCHAN_TIMEOUT_S)
    } else {
        sv_timeout_s
    };
    s.wrapping_mul(1000)
}

/// `MAX_RELIABLE_COMMANDS` of CoD2's and CoD4's netchan: the reliable
/// rings' length.
pub const RELIABLE_COMMANDS: usize = NetchanParams::COD2.reliable_commands;

/// A CoD2 or CoD4 slot's `clientState_t`, in order: a zombie is below
/// every live state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// `CS_ZOMBIE`: dropped, still sent its last commands until
    /// `sv_zombietime` passes without a packet.
    Zombie,
    /// `connectResponse` sent; bare messages until the client asks (CoD4:
    /// the stats come in).
    Connected,
    /// The gamestate sent, not yet in the world (`CS_PRIMED`, CoD4's
    /// `CS_CLIENTLOADING`).
    Primed,
    Active,
}

/// The gamestate last sent a CoD2 or CoD4 slot and what it starts anew, replaced whole when the
/// next goes out. A new level leaves it: a message that acknowledges past it asks for that one.
pub struct SentGamestate<F> {
    /// The message it went in, -1 before the first; an older acknowledge is
    /// ignored.
    pub message: i32,
    /// The frame the client's last `clc_move` acknowledged, -1 for none.
    pub delta_message: i32,
    /// `lastUsercmd.serverTime`: a cmd at or before it is not thought again.
    pub last_cmd_time: i32,
    /// `pureAuthentic`, `SV_VerifyIwds_f`'s verdict: `None` until a `cp`.
    pub pure: Option<bool>,
    /// The frames sent, each with its message, by that `% PACKET_BACKUP`: a
    /// later frame's delta base is picked from here.
    pub frames: Vec<Option<(i32, F)>>,
}

impl<F> SentGamestate<F> {
    pub fn new(message: i32) -> Self {
        SentGamestate {
            message,
            delta_message: -1,
            last_cmd_time: 0,
            pure: None,
            frames: (0..PACKET_BACKUP).map(|_| None).collect(),
        }
    }
}

/// A CoD2 or CoD4 client slot: the connection both engines keep alike,
/// `extra` the game's own half.
pub struct Conn<G: ConnGame> {
    /// Its userinfo changes through [`Conn::set_userinfo`] only.
    pub link: Link,
    /// `cl->name`, the engine's copy: `status`, `kick`, `getstatus` and the
    /// drop line read it. The game holds its own (`game::netname`).
    pub name: String,
    pub state: State,
    pub gamestate: SentGamestate<FrameOf<G>>,
    /// `SV_UserinfoChanged`'s rate, snapshot interval and www flag.
    pub rates: Rates,
    /// `Sys_IsLANAddress` of the address: its messages go out every frame.
    pub lan: bool,
    /// One of vcod's bots or a test client: no address, no messages.
    pub bot: bool,
    /// `lastConnectTime`, on `svs.time`.
    pub last_connect_ms: i32,
    /// Each reliable ring slot's type: false for type 0
    /// (`SV_CMD_CAN_IGNORE`), the commands a client not ready loses
    /// ([`super::commands::add`]).
    pub reliable_kept: [bool; RELIABLE_COMMANDS],
    /// The file in flight.
    pub download: Download<G>,
    /// Voice chat: the frames queued for the client this frame, its mute
    /// list and `sendVoice`.
    pub voice: crate::voice::ClientVoice,
    pub extra: G::Extra,
}

impl<G: ConnGame> Conn<G> {
    /// The userinfo kept ([`super::conn::kept_userinfo`]) and the name off
    /// it.
    pub fn set_userinfo(&mut self, sent: &str) {
        self.link.userinfo = super::conn::kept_userinfo(sent);
        self.name = self.link.raw_name().chars().take(G::NAME_MAX).collect();
    }

    /// A client `connectResponse` just went to at `svs_ms`: nothing sent
    /// or acknowledged, not pure yet.
    pub fn connected(
        link: Link,
        svs_ms: i32,
        rates: Rates,
        lan: bool,
        voice: crate::voice::ClientVoice,
        extra: G::Extra,
    ) -> Self {
        Conn {
            name: link.raw_name().chars().take(G::NAME_MAX).collect(),
            link,
            state: State::Connected,
            gamestate: SentGamestate::new(-1),
            rates,
            lan,
            bot: false,
            last_connect_ms: svs_ms,
            reliable_kept: [true; RELIABLE_COMMANDS],
            download: Download::default(),
            voice,
            extra,
        }
    }
}
