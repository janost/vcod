//! Contains routines ported from the RTCW-MP GPL source, Copyright (C) 1999-2010 id Software LLC, a ZeniMax Media company.
//! See NOTICE.
//!
//! Netchan framing, fragment reassembly and the XOR scramble, both directions.
//! Port of RTCW net_chan.c, cl_net_chan.c and sv_net_chan.c; wire facts in
//! docs/protocol-1.1.md, "Netchan framing" and "XOR scramble".

use super::huffman::Huffman;
use super::msg::SVC_EOF;
use crate::text::latin1_bytes;

/// `MAX_PACKETLEN`, net_chan.c:57.
pub const MAX_PACKETLEN: usize = 1400;
/// `FRAGMENT_SIZE`, net_chan.c:59.
pub const FRAGMENT_SIZE: usize = MAX_PACKETLEN - 100;
/// `FRAGMENT_BIT`, net_chan.c:62.
const FRAGMENT_BIT: u32 = 1 << 31;

/// `MAX_RELIABLE_COMMANDS`, 64 on CoD 1.1, not RTCW's 256 (CoDExtended
/// shared.h:135; `SV_UserMove` cod_lnxded 0x8086fa4, the mask at 0x8087060).
pub const MAX_RELIABLE_COMMANDS: usize = 64;
/// `SV_ENCODE_START` (qcommon.h:1152): past the plain `reliableAcknowledge`.
const SV_ENCODE_START: usize = 4;

/// The most a client's message may hold once joined: 1.1's and 1.5's `Netchan_Process` bound, vcod's
/// on every game (docs/protocol-1.1.md, "Netchan framing").
const MAX_CLIENT_MSGLEN: usize = 0x4000;

/// A client packet's u32 sequence and u16 qport, ahead of the message.
const CLIENT_PACKET_PREFIX: usize = 4 + 2;
/// Plain client header: u8 `serverId`, i32 `messageAcknowledge`, i32
/// `reliableAcknowledge`.
const CLIENT_HEADER_LEN: usize = 1 + 4 + 4;

/// The netchan facts that differ between games. Every CoD1 protocol takes
/// [`Self::COD1`]; CoD2 1.3's are docs/research/cod2-protocol.md 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetchanParams {
    /// Width of a fragment's start offset: 2 on CoD1, 4 on CoD2. The length
    /// after it is 2 on both.
    pub fragment_start_bytes: usize,
    /// `MAX_MSGLEN`, the cap on a reassembled message.
    pub max_msglen: usize,
    /// `MAX_RELIABLE_COMMANDS`, the size of both command rings.
    pub reliable_commands: usize,
    /// Whether the server-to-client key reads 0x92 as `'` and every other high byte as `.`, as
    /// CoD1's `MSG_ReadString` stored it, or raw (CoD2).
    pub clean_server_key: bool,
}

impl NetchanParams {
    pub const COD1: NetchanParams = NetchanParams {
        fragment_start_bytes: 2,
        max_msglen: 32768,
        reliable_commands: MAX_RELIABLE_COMMANDS,
        clean_server_key: true,
    };
    /// cod2-protocol.md 2.2-2.4: `Netchan_Process` (cod2_lnxded 0x806be8a)
    /// reads a long start, `MAX_MSGLEN` is 0x20000, the rings 128 slots.
    pub const COD2: NetchanParams = NetchanParams {
        fragment_start_bytes: 4,
        max_msglen: 0x20000,
        reliable_commands: 128,
        clean_server_key: false,
    };

    /// `Netchan_Transmit`: `msg` whole, or from [`FRAGMENT_SIZE`] on in pieces under one sequence,
    /// the last one shorter (empty after an exact multiple). Only a client's carry a `qport`.
    pub fn packets(&self, sequence: u32, qport: Option<u16>, msg: &[u8]) -> Vec<Vec<u8>> {
        let head = |raw: u32| {
            let mut pkt = raw.to_le_bytes().to_vec();
            pkt.extend(qport.into_iter().flat_map(u16::to_le_bytes));
            pkt
        };
        if msg.len() < FRAGMENT_SIZE {
            let mut pkt = head(sequence);
            pkt.extend_from_slice(msg);
            return vec![pkt];
        }
        (0..=msg.len() / FRAGMENT_SIZE)
            .map(|i| {
                let start = i * FRAGMENT_SIZE;
                let piece = &msg[start..msg.len().min(start + FRAGMENT_SIZE)];
                let mut pkt = head(sequence | FRAGMENT_BIT);
                pkt.extend_from_slice(&(start as u32).to_le_bytes()[..self.fragment_start_bytes]);
                pkt.extend_from_slice(&(piece.len() as u16).to_le_bytes());
                pkt.extend_from_slice(piece);
                pkt
            })
            .collect()
    }
}

/// `netchan_t`'s fragment buffer: the pieces of one message so far.
#[derive(Default)]
struct Fragments {
    sequence: u32,
    buf: Vec<u8>,
}

impl Fragments {
    /// Takes the piece in `body`, its start offset first: the message once its last piece, the one
    /// under [`FRAGMENT_SIZE`], is in. A piece out of order, cut or past `cap` changes nothing; one
    /// of another sequence starts anew.
    fn join(
        &mut self,
        sequence: u32,
        body: &[u8],
        start_bytes: usize,
        cap: usize,
    ) -> Option<Vec<u8>> {
        let (start, body) = body.split_at_checked(start_bytes)?;
        let (len, data) = body.split_first_chunk::<2>()?;
        if sequence != self.sequence {
            self.sequence = sequence;
            self.buf.clear();
        }
        let start = start.iter().rfold(0, |n, &b| n << 8 | usize::from(b));
        let piece = data.get(..usize::from(u16::from_le_bytes(*len)))?;
        if start != self.buf.len() || start + piece.len() > cap {
            return None;
        }
        self.buf.extend_from_slice(piece);
        (piece.len() != FRAGMENT_SIZE).then(|| std::mem::take(&mut self.buf))
    }
}

/// The key rings hold each command as a Latin-1 `String`, one char a wire byte; the scramble keys
/// on those bytes ([`latin1_bytes`]), never on the UTF-8.
pub struct Netchan {
    pub params: NetchanParams,
    pub qport: u16,
    pub challenge: i32,
    pub incoming_sequence: u32,
    pub outgoing_sequence: u32,
    /// Sent reliables, ring at `sequence & (len - 1)`; keys the decode of
    /// server messages.
    pub reliable: Vec<String>,
    pub reliable_sequence: u32,
    pub reliable_acknowledge: u32,
    /// Received server commands, same ring; keys the encode of ours.
    pub server_commands: Vec<String>,
    pub server_command_sequence: u32,
    /// The sequences skipped between accepted messages.
    pub total_dropped: u64,
    fragments: Fragments,
}

impl Netchan {
    /// A CoD1 netchan ([`NetchanParams::COD1`]).
    pub fn new(qport: u16, challenge: i32) -> Self {
        Self::with_params(qport, challenge, NetchanParams::COD1)
    }

    pub fn with_params(qport: u16, challenge: i32, params: NetchanParams) -> Self {
        Netchan {
            params,
            qport,
            challenge,
            incoming_sequence: 0,
            outgoing_sequence: 1,
            reliable: vec![String::new(); params.reliable_commands],
            reliable_sequence: 0,
            reliable_acknowledge: 0,
            server_commands: vec![String::new(); params.reliable_commands],
            server_command_sequence: 0,
            total_dropped: 0,
            fragments: Fragments::default(),
        }
    }

    /// `Netchan_Process`, then `CL_Netchan_Decode` keyed on [`Self::reliable`]: the payload past
    /// the sequence. `None` for a stale, duplicate or unfinished packet, `Err` for one too short.
    /// The codec is unused (CoD1's acknowledge is plain).
    pub fn process_in(
        &mut self,
        packet: &[u8],
        _huff: &Huffman,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        let ring = |nc: &Self, ack: i32| {
            latin1_bytes(&nc.reliable[ack as usize & (nc.reliable.len() - 1)])
        };
        Ok(self
            .process_keyed(packet, ring)?
            .map(|(_, payload)| payload))
    }

    /// [`Self::process_in`] with the sequence, keyed on `key(self, reliableAcknowledge)`, 0 for a
    /// payload too short to hold one: for a capture's replay.
    pub fn process_keyed(
        &mut self,
        packet: &[u8],
        key: impl FnOnce(&Self, i32) -> Vec<u8>,
    ) -> anyhow::Result<Option<(u32, Vec<u8>)>> {
        let Some((sequence, mut payload)) = self.frame(packet)? else {
            return Ok(None);
        };
        let ack = if payload.len() >= 4 {
            i32::from_le_bytes(payload[..4].try_into().unwrap())
        } else {
            0
        };
        let key = key(self, ack);
        self.decode(sequence, &key, &mut payload);
        Ok(Some((sequence, payload)))
    }

    /// `Netchan_Process` alone: the sequence and the joined payload, still scrambled. `None` and
    /// `Err` as in [`Self::process_in`].
    pub fn frame(&mut self, packet: &[u8]) -> anyhow::Result<Option<(u32, Vec<u8>)>> {
        if packet.len() < 4 {
            anyhow::bail!("netchan packet of {} bytes", packet.len());
        }
        let raw = u32::from_le_bytes(packet[..4].try_into().unwrap());
        let sequence = raw & !FRAGMENT_BIT;
        if sequence <= self.incoming_sequence {
            return Ok(None);
        }
        // No qport on the server-to-client side.
        let body = &packet[4..];
        let msg = if raw & FRAGMENT_BIT == 0 {
            body.to_vec()
        } else {
            let p = &self.params;
            let joined = self
                .fragments
                .join(sequence, body, p.fragment_start_bytes, p.max_msglen);
            match joined {
                Some(msg) => msg,
                None => return Ok(None),
            }
        };
        self.total_dropped += u64::from(sequence - self.incoming_sequence - 1);
        self.incoming_sequence = sequence;
        Ok(Some((sequence, msg)))
    }

    /// `CL_Netchan_Decode`: bytes 4.. unscrambled in place, seeded `challenge ^ sequence`, keyed on
    /// the client command `reliableAcknowledge` names. That one is plain at 0..4
    /// (`SV_Netchan_Transmit` cod_lnxded 0x808f680; docs/protocol-1.1.md, "Message headers").
    pub fn decode(&self, sequence: u32, key: &[u8], payload: &mut [u8]) {
        if payload.len() <= 4 {
            return;
        }
        let seed = (self.challenge as u32 ^ sequence) as u8;
        scramble_server_block(seed, key, self.params.clean_server_key, &mut payload[4..]);
    }

    /// `CL_WritePacket` + `CL_Netchan_Transmit` keyed on
    /// [`Self::server_commands`]; see [`Self::build_out_keyed`].
    pub fn build_out(
        &mut self,
        server_id: i32,
        message_ack: i32,
        reliable_ack: i32,
        ops: &[u8],
        huff: &Huffman,
    ) -> anyhow::Result<Vec<Vec<u8>>> {
        let key = latin1_bytes(
            &self.server_commands[reliable_ack as usize & (self.server_commands.len() - 1)],
        );
        self.build_out_keyed(server_id, message_ack, reliable_ack, &key, ops, huff)
    }

    /// `[u8 serverId][i32 ack][i32 reliableAck][scrambled block]` (cod_lnxded 0x808c9d1, 0x808de60;
    /// docs/protocol-1.1.md, "XOR scramble") in packets, in send order. `Err` past
    /// [`MAX_CLIENT_MSGLEN`], with no sequence taken.
    pub fn build_out_keyed(
        &mut self,
        server_id: i32,
        message_ack: i32,
        reliable_ack: i32,
        key: &[u8],
        ops: &[u8],
        huff: &Huffman,
    ) -> anyhow::Result<Vec<Vec<u8>>> {
        let mut comp = huff.compress_block(ops);
        let len = CLIENT_HEADER_LEN + comp.len();
        anyhow::ensure!(
            len <= MAX_CLIENT_MSGLEN,
            "client message of {len} bytes, at most {MAX_CLIENT_MSGLEN} go"
        );
        let seed = self.challenge as u32 ^ server_id as u32 ^ message_ack as u32;
        scramble_client_ops(seed as u8, key, &mut comp);

        let mut msg = Vec::with_capacity(len);
        msg.push(server_id as u8);
        msg.extend_from_slice(&message_ack.to_le_bytes());
        msg.extend_from_slice(&reliable_ack.to_le_bytes());
        msg.extend_from_slice(&comp);
        let sequence = self.outgoing_sequence;
        self.outgoing_sequence += 1;
        Ok(self.params.packets(sequence, Some(self.qport), &msg))
    }
}

/// One client's netchan on the server: `SV_Netchan_Decode` (cod_lnxded 0x808de60) and
/// `SV_Netchan_Encode` (RTCW sv_net_chan.c:43).
pub struct ServerNetchan {
    pub params: NetchanParams,
    pub qport: u16,
    pub challenge: i32,
    pub incoming_sequence: u32,
    pub outgoing_sequence: u32,
    /// Packets lost between the last two accepted client sequences.
    pub dropped: u32,
    /// `svc_serverCommand`s sent, ring at `sequence & (len - 1)`; keys the
    /// decode of the client's messages.
    pub reliable: Vec<String>,
    pub reliable_sequence: u32,
    /// `lastClientCommandString`; keys the scramble of our messages.
    pub last_client_command_string: String,
    fragments: Fragments,
}

/// Plain header plus the still-compressed op block.
pub struct ClientMessage {
    /// The packet's sequence; `incoming_sequence` once [`ServerNetchan::accept`] runs.
    pub sequence: u32,
    pub server_id: u8,
    pub message_ack: i32,
    pub reliable_ack: i32,
    pub ops: Vec<u8>,
}

/// A client packet's plain header past its sequence and qport, and its op block unscrambled under
/// `key(reliableAcknowledge)`, the server command it names. `None` for a packet shorter than the
/// header.
pub fn read_client_message(
    packet: &[u8],
    challenge: i32,
    key: impl FnOnce(i32) -> Vec<u8>,
) -> Option<ClientMessage> {
    if packet.len() < CLIENT_PACKET_PREFIX + CLIENT_HEADER_LEN {
        return None;
    }
    let raw = u32::from_le_bytes(packet[..4].try_into().unwrap());
    let body = &packet[CLIENT_PACKET_PREFIX..];
    let server_id = body[0];
    let message_ack = i32::from_le_bytes(body[1..5].try_into().unwrap());
    let reliable_ack = i32::from_le_bytes(body[5..9].try_into().unwrap());
    let mut ops = body[CLIENT_HEADER_LEN..].to_vec();
    let seed = challenge as u32 ^ u32::from(server_id) ^ message_ack as u32;
    scramble_client_ops(seed as u8, &key(reliable_ack), &mut ops);
    Some(ClientMessage {
        sequence: raw,
        server_id,
        message_ack,
        reliable_ack,
        ops,
    })
}

impl ServerNetchan {
    /// A CoD1 netchan ([`NetchanParams::COD1`]).
    pub fn new(qport: u16, challenge: i32) -> Self {
        Self::with_params(qport, challenge, NetchanParams::COD1)
    }

    pub fn with_params(qport: u16, challenge: i32, params: NetchanParams) -> Self {
        ServerNetchan {
            params,
            qport,
            challenge,
            incoming_sequence: 0,
            outgoing_sequence: 1,
            dropped: 0,
            reliable: vec![String::new(); params.reliable_commands],
            reliable_sequence: 0,
            last_client_command_string: String::new(),
            fragments: Fragments::default(),
        }
    }

    /// `None` for a stale packet, one past [`MAX_PACKETLEN`] and a piece short of its message.
    /// Moves no sequence, [`Self::accept`] does: a forged packet would stall the client. A forged
    /// piece spoils the message being joined at most, and the client's next repeats its commands.
    pub fn process_in(&mut self, packet: &[u8]) -> Option<ClientMessage> {
        if !(CLIENT_PACKET_PREFIX..=MAX_PACKETLEN).contains(&packet.len()) {
            return None;
        }
        let raw = u32::from_le_bytes(packet[..4].try_into().unwrap());
        let sequence = raw & !FRAGMENT_BIT;
        if sequence <= self.incoming_sequence {
            return None;
        }
        let whole;
        let packet = if raw & FRAGMENT_BIT == 0 {
            packet
        } else {
            let (head, body) = packet.split_at(CLIENT_PACKET_PREFIX);
            let start_bytes = self.params.fragment_start_bytes;
            let msg = self
                .fragments
                .join(sequence, body, start_bytes, MAX_CLIENT_MSGLEN)?;
            whole = [&sequence.to_le_bytes(), &head[4..], &msg].concat();
            &whole
        };
        let ring =
            |ack: i32| latin1_bytes(&self.reliable[ack as usize & (self.reliable.len() - 1)]);
        read_client_message(packet, self.challenge, ring)
    }

    /// The most `clc_clientCommand`s one message may carry: twice what a client's ring holds
    /// unacknowledged. vcod's bound; retail runs any number.
    pub fn max_commands(&self) -> usize {
        2 * self.params.reliable_commands
    }

    /// The sequence half of `Netchan_Process`, run for a message the caller
    /// has accepted.
    pub fn accept(&mut self, m: &ClientMessage) {
        self.dropped = m
            .sequence
            .wrapping_sub(self.incoming_sequence.wrapping_add(1));
        self.incoming_sequence = m.sequence;
    }

    /// `SV_Netchan_Transmit`: `[reliableAcknowledge][Huff_Compress(ops ++
    /// svc_EOF)]` scrambled from byte 4, fragmented at `FRAGMENT_SIZE` under one sequence, with a
    /// zero-length terminator on an exact multiple. Packets in send order.
    pub fn transmit(&mut self, reliable_ack: i32, ops: &[u8], huff: &Huffman) -> Vec<Vec<u8>> {
        self.transmit_eof(reliable_ack, ops, SVC_EOF, huff)
    }

    /// [`Self::transmit`] closing the block with `eof`, the game's `svc_EOF`
    /// (CoD2's is 7, cod2-protocol.md 3.1).
    pub fn transmit_eof(
        &mut self,
        reliable_ack: i32,
        ops: &[u8],
        eof: u8,
        huff: &Huffman,
    ) -> Vec<Vec<u8>> {
        // Without it the retail client reads the decompressor's pad symbol as an op and drops
        // (docs/protocol-1.1.md, svc_gamestate).
        let mut body = Vec::with_capacity(ops.len() + 1);
        body.extend_from_slice(ops);
        body.push(eof);
        self.transmit_block(reliable_ack, &huff.compress_block(&body))
    }

    /// A block the caller compressed, its `svc_EOF` inside: CoD4 1.7's Huffman code is not
    /// [`Huffman`]'s (cod4-handshake.md 4).
    pub fn transmit_block(&mut self, reliable_ack: i32, block: &[u8]) -> Vec<Vec<u8>> {
        let mut msg = reliable_ack.to_le_bytes().to_vec();
        msg.extend_from_slice(block);
        let string = latin1_bytes(&self.last_client_command_string);
        let mut key = (self.challenge as u32 ^ self.outgoing_sequence) as u8;
        let mut index = 0;
        // The 4-byte sequence keeps message and packet parity equal, so `i` from
        // SV_ENCODE_START matches the client's decode.
        for (i, byte) in msg.iter_mut().enumerate().skip(SV_ENCODE_START) {
            advance_key(
                &mut key,
                &string,
                &mut index,
                i,
                self.params.clean_server_key,
            );
            *byte ^= key;
        }

        let seq = self.outgoing_sequence;
        self.outgoing_sequence += 1;
        self.params.packets(seq, None, &msg)
    }
}

/// CoD1's `SV_Netchan_Transmit` keys on its own copy of the client command (cod_lnxded 0x808dc74),
/// which `MSG_ReadString` (0x807f320) stored with 0x92 as `'` and other high bytes as `.`, `%`
/// kept: `clean` maps the client's copy alike.
fn advance_key(key: &mut u8, string: &[u8], index: &mut usize, i: usize, clean: bool) {
    if *index >= string.len() {
        *index = 0;
    }
    let c = match string.get(*index).copied().unwrap_or(0) {
        0x92 if clean => b'\'',
        c if clean && c > 127 => b'.',
        c => c,
    };
    *key ^= c << (i & 1);
    *index += 1;
}

/// The server-to-client XOR walk over the bytes past `reliableAcknowledge`, its own inverse. Parity
/// counts from the block's byte 0, packet byte 8, so it matches the C's packet index.
pub fn scramble_server_block(mut key: u8, string: &[u8], clean: bool, block: &mut [u8]) {
    let mut index = 0;
    for (i, b) in block.iter_mut().enumerate() {
        advance_key(&mut key, string, &mut index, i, clean);
        *b ^= key;
    }
}

/// The client op block's XOR walk, its own inverse: bare NUL wrap, no substitution, parity from the
/// block's first byte (`SV_Netchan_Decode` cod_lnxded 0x808de60, cod2-protocol.md 2.4).
pub fn scramble_client_ops(mut key: u8, string: &[u8], ops: &mut [u8]) {
    let mut index = 0usize;
    for (i, byte) in ops.iter_mut().enumerate() {
        if index >= string.len() {
            index = 0;
        }
        let c = string.get(index).copied().unwrap_or(0);
        key ^= c << (i & 1);
        index += 1;
        *byte ^= key;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::huffman::Huffman;
    /// `CL_DECODE_START` (qcommon.h:1155): payload byte 4, packet byte 8.
    const CL_DECODE_START: usize = 4;

    fn server_packet(seq: u32, payload: &[u8]) -> Vec<u8> {
        let mut p = seq.to_le_bytes().to_vec();
        p.extend_from_slice(payload);
        p
    }

    /// With an empty ring and challenge 0 the decode key is `seq as u8`; applied beforehand, the
    /// tests see the exact payload.
    fn scramble(seq: u32, payload: &mut [u8]) {
        let key = seq as u8;
        for b in payload.iter_mut().skip(CL_DECODE_START) {
            *b ^= key;
        }
    }

    #[test]
    fn in_order_sequences_pass_stale_dropped() {
        let h = Huffman::new();
        let mut nc = Netchan::new(1234, 0);
        // 2-byte payloads sit entirely inside the unscrambled prefix.
        assert!(
            nc.process_in(&server_packet(1, b"aa"), &h)
                .unwrap()
                .is_some()
        );
        assert!(
            nc.process_in(&server_packet(1, b"bb"), &h)
                .unwrap()
                .is_none()
        ); // dup
        assert!(
            nc.process_in(&server_packet(3, b"cc"), &h)
                .unwrap()
                .is_some()
        ); // gap ok
        assert_eq!(nc.total_dropped, 1);
        assert!(
            nc.process_in(&server_packet(2, b"dd"), &h)
                .unwrap()
                .is_none()
        ); // stale
        assert_eq!(nc.incoming_sequence, 3);
    }

    #[test]
    fn fragments_reassemble() {
        let h = Huffman::new();
        let mut nc = Netchan::new(1234, 0);
        let big = vec![7u8; FRAGMENT_SIZE + 100];
        let mut wire = big.clone();
        scramble(10, &mut wire);
        // frag 1: full size
        let mut p1 = (10u32 | FRAGMENT_BIT).to_le_bytes().to_vec();
        p1.extend_from_slice(&0u16.to_le_bytes());
        p1.extend_from_slice(&(FRAGMENT_SIZE as u16).to_le_bytes());
        p1.extend_from_slice(&wire[..FRAGMENT_SIZE]);
        // frag 2: short = terminal
        let mut p2 = (10u32 | FRAGMENT_BIT).to_le_bytes().to_vec();
        p2.extend_from_slice(&(FRAGMENT_SIZE as u16).to_le_bytes());
        p2.extend_from_slice(&100u16.to_le_bytes());
        p2.extend_from_slice(&wire[FRAGMENT_SIZE..]);
        assert!(nc.process_in(&p1, &h).unwrap().is_none());
        let out = nc.process_in(&p2, &h).unwrap().unwrap();
        assert_eq!(out, big);
        assert_eq!(nc.incoming_sequence, 10);
        assert_eq!(nc.total_dropped, 9, "the gap counts once, not once a piece");
        // 12's last piece never comes: 11 and 12 are lost.
        p1[..4].copy_from_slice(&(12u32 | FRAGMENT_BIT).to_le_bytes());
        assert!(nc.process_in(&p1, &h).unwrap().is_none());
        assert!(
            nc.process_in(&server_packet(13, b"aa"), &h)
                .unwrap()
                .is_some()
        );
        assert_eq!(nc.total_dropped, 11);
    }

    /// CoD2's fragments carry a long start (cod2-protocol.md 2.2), and its
    /// key string reads raw where CoD1's maps high bytes.
    #[test]
    fn cod2_fragments_take_long_starts_and_a_raw_key() {
        let mut nc = Netchan::with_params(1, 0x55, NetchanParams::COD2);
        assert_eq!(nc.reliable.len(), 128);
        let frag = |start: u32, data: &[u8]| {
            let mut p = (5u32 | FRAGMENT_BIT).to_le_bytes().to_vec();
            p.extend_from_slice(&start.to_le_bytes());
            p.extend_from_slice(&(data.len() as u16).to_le_bytes());
            p.extend_from_slice(data);
            p
        };
        let a = vec![1u8; FRAGMENT_SIZE];
        assert!(nc.frame(&frag(0, &a)).unwrap().is_none());
        let (seq, mut body) = nc
            .frame(&frag(FRAGMENT_SIZE as u32, &[2; 7]))
            .unwrap()
            .unwrap();
        assert_eq!((seq, body.len()), (5, FRAGMENT_SIZE + 7));
        let plain = body.clone();
        let key = b"say \xe9";
        nc.decode(seq, key, &mut body);
        let mut raw = plain[4..].to_vec();
        scramble_server_block((0x55 ^ 5) as u8, key, false, &mut raw);
        assert_eq!(body[4..], raw[..]);
        let mut cleaned = plain[4..].to_vec();
        scramble_server_block((0x55 ^ 5) as u8, key, true, &mut cleaned);
        assert_ne!(raw, cleaned);
        assert!(nc.frame(&6u32.to_le_bytes()).unwrap().is_some());
        assert!(nc.frame(&6u32.to_le_bytes()).unwrap().is_none());
    }

    #[test]
    fn zero_length_terminal_fragment() {
        let h = Huffman::new();
        let mut nc = Netchan::new(1234, 0);
        let big = vec![0u8; FRAGMENT_SIZE];
        let mut wire = big.clone();
        scramble(4, &mut wire);
        let mut p1 = (4u32 | FRAGMENT_BIT).to_le_bytes().to_vec();
        p1.extend_from_slice(&0u16.to_le_bytes());
        p1.extend_from_slice(&(FRAGMENT_SIZE as u16).to_le_bytes());
        p1.extend_from_slice(&wire);
        let mut p2 = (4u32 | FRAGMENT_BIT).to_le_bytes().to_vec();
        p2.extend_from_slice(&(FRAGMENT_SIZE as u16).to_le_bytes());
        p2.extend_from_slice(&0u16.to_le_bytes());
        assert!(nc.process_in(&p1, &h).unwrap().is_none());
        assert_eq!(nc.process_in(&p2, &h).unwrap().unwrap(), big);
    }

    #[test]
    fn out_of_order_fragment_dropped() {
        let h = Huffman::new();
        let mut nc = Netchan::new(1234, 0);
        let mut p = (10u32 | FRAGMENT_BIT).to_le_bytes().to_vec();
        p.extend_from_slice(&(FRAGMENT_SIZE as u16).to_le_bytes()); // start != 0
        p.extend_from_slice(&10u16.to_le_bytes());
        p.extend_from_slice(&[1u8; 10]);
        assert!(nc.process_in(&p, &h).unwrap().is_none());
    }

    #[test]
    fn truncated_packets_rejected() {
        let h = Huffman::new();
        let mut nc = Netchan::new(1234, 0);
        for n in 0..4 {
            assert!(nc.process_in(&vec![0u8; n], &h).is_err(), "len {n}");
        }
        // Fragment header claims more bytes than the packet carries.
        let mut p = (1u32 | FRAGMENT_BIT).to_le_bytes().to_vec();
        p.extend_from_slice(&0u16.to_le_bytes());
        p.extend_from_slice(&500u16.to_le_bytes());
        p.extend_from_slice(&[0u8; 4]);
        assert!(nc.process_in(&p, &h).unwrap().is_none());
        // Fragment bit set but no fragment header.
        let p = (2u32 | FRAGMENT_BIT).to_le_bytes().to_vec();
        assert!(nc.process_in(&p, &h).unwrap().is_none());
    }

    /// Retail's `SV_Netchan_Transmit` scramble (cod_lnxded 0x808dc74)
    /// transcribed: a raw walk over the server's copy of the command.
    fn reference_encode(challenge: i32, seq: u32, server_copy: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut pkt = seq.to_le_bytes().to_vec();
        pkt.extend_from_slice(payload);
        let mut key = (challenge as u32 ^ seq) as u8;
        let mut index = 0;
        for (i, b) in pkt.iter_mut().enumerate().skip(4 + CL_DECODE_START) {
            if index >= server_copy.len() {
                index = 0;
            }
            // An empty ring slot is a bare NUL in the C, so it contributes 0.
            let c = server_copy.get(index).copied().unwrap_or(0);
            key ^= c << (i & 1);
            index += 1;
            *b ^= key;
        }
        pkt
    }

    /// `MSG_ReadString`'s byte map (cod_lnxded 0x8083394), which is what the
    /// server's copy of a client command went through.
    fn server_read(raw: &[u8]) -> Vec<u8> {
        raw.iter()
            .map(|&c| match c {
                0x92 => b'\'',
                c if c > 127 => b'.',
                c => c,
            })
            .collect()
    }

    #[test]
    fn decode_matches_hand_rolled_encode() {
        let h = Huffman::new();
        // A chat line with a `%` once desynced every later message.
        for key_string in [
            "vstr nextmap",
            "",
            "say ^1x",
            "say 100% sure",
            "say caf\u{e9}",
        ] {
            let mut nc = Netchan::new(1234, 0x1234_5678);
            nc.reliable[3] = key_string.to_string();

            // Payload: reliableAcknowledge = 3 as a plain long, then filler.
            let mut payload = 3i32.to_le_bytes().to_vec();
            payload.extend((0..200u32).map(|i| (i * 7) as u8));

            let seq = 42u32;
            let copy = server_read(&latin1_bytes(key_string));
            let pkt = reference_encode(nc.challenge, seq, &copy, &payload);
            let out = nc.process_in(&pkt, &h).unwrap().unwrap();
            assert_eq!(out, payload, "key string {key_string:?}");
        }
    }

    /// The server's receive path transcribed; must return exactly the ops handed
    /// to [`Netchan::build_out`].
    fn server_receives(nc: &Netchan, huff: &Huffman, pkt: &[u8]) -> (i32, i32, i32, Vec<u8>) {
        assert_eq!(u16::from_le_bytes(pkt[4..6].try_into().unwrap()), nc.qport);
        let body = &pkt[6..];
        let server_id = body[0] as i32;
        let message_ack = i32::from_le_bytes(body[1..5].try_into().unwrap());
        let reliable_ack = i32::from_le_bytes(body[5..9].try_into().unwrap());
        let mut comp = body[9..].to_vec();
        let string = nc.server_commands[reliable_ack as usize & (MAX_RELIABLE_COMMANDS - 1)]
            .as_bytes()
            .to_vec();
        let mut key = (nc.challenge as u32 ^ server_id as u32 ^ message_ack as u32) as u8;
        let mut index = 0usize;
        for (i, byte) in comp.iter_mut().enumerate() {
            if index >= string.len() {
                index = 0;
            }
            let c = string.get(index).copied().unwrap_or(0);
            key ^= c << (i & 1);
            index += 1;
            *byte ^= key;
        }
        (
            server_id,
            message_ack,
            reliable_ack,
            huff.decompress_block(&comp),
        )
    }

    #[test]
    fn build_out_frames_and_round_trips_through_server_decode() {
        let h = Huffman::new();
        let mut nc = Netchan::new(0xbeef, 0x1234_5678);
        let ops = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let pkt = nc.build_out(16, 7, 0, &ops, &h).unwrap().concat();
        assert_eq!(u32::from_le_bytes(pkt[..4].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(pkt[4..6].try_into().unwrap()), 0xbeef);
        assert_eq!(nc.outgoing_sequence, 2);
        let (sid, mack, rack, got) = server_receives(&nc, &h, &pkt);
        assert_eq!((sid, mack, rack), (16, 7, 0));
        // Block decompression appends one padding byte the reader never reaches.
        assert_eq!(
            got[..ops.len()],
            ops,
            "server decode did not recover the ops"
        );
    }

    #[test]
    fn build_out_scrambles_with_the_command_ring() {
        let h = Huffman::new();
        let ops: Vec<u8> = (0..40u8).collect();

        let mut plain = Netchan::new(1, 0x0bad_f00du32 as i32);
        let clear = plain.build_out(16, 7, 2, &ops, &h).unwrap().concat();

        let mut keyed = Netchan::new(1, 0x0bad_f00du32 as i32);
        keyed.server_commands[2] = "cs 5 \"x\"".to_string();
        let scrambled = keyed.build_out(16, 7, 2, &ops, &h).unwrap().concat();

        assert_ne!(clear[6..], scrambled[6..], "the command ring did nothing");
        let (_, _, _, got) = server_receives(&keyed, &h, &scrambled);
        assert_eq!(got[..ops.len()], ops);
    }

    /// Bytes Huffman does not shrink.
    fn noise(len: u32) -> Vec<u8> {
        (0..len)
            .map(|i| i.wrapping_mul(2_654_435_761) as u8)
            .collect()
    }

    /// The packets of a 3000-byte op block and more, on both framings.
    #[test]
    fn a_long_client_message_goes_in_pieces_the_server_joins() {
        let h = Huffman::new();
        for params in [NetchanParams::COD1, NetchanParams::COD2] {
            let mut cl = Netchan::with_params(0xbeef, -77, params);
            let mut sv = ServerNetchan::with_params(0xbeef, -77, params);
            cl.server_commands[5] = "d 1 x".into();
            sv.reliable[5] = "d 1 x".into();
            let ops = noise(3000);
            let send = |cl: &mut Netchan| cl.build_out(16, 9, 5, &ops, &h).unwrap();
            let read = |m: &ClientMessage| h.decompress_block(&m.ops)[..ops.len()] == ops[..];

            // `[seq | bit][qport][start][length]`.
            let pkts = send(&mut cl);
            assert!(pkts.len() >= 3);
            let start = &(FRAGMENT_SIZE as u32).to_le_bytes()[..params.fragment_start_bytes];
            let head = [&[1, 0, 0, 0x80, 0xef, 0xbe], start, &[0x14, 0x05]].concat();
            assert_eq!(pkts[1][..head.len()], head);
            assert_eq!(pkts[1].len(), head.len() + FRAGMENT_SIZE);

            let (last, first) = pkts.split_last().unwrap();
            assert!(first.iter().all(|p| sv.process_in(p).is_none()));
            let m = sv.process_in(last).unwrap();
            assert_eq!((m.sequence, m.server_id, m.message_ack), (1, 16, 9));
            assert!(read(&m), "the op block, byte for byte");
            assert_eq!(sv.incoming_sequence, 0, "nothing moves before the accept");
            sv.accept(&m);

            let pkts = send(&mut cl);
            for (i, p) in pkts.iter().enumerate().filter(|(i, _)| *i != 1) {
                assert!(sv.process_in(p).is_none(), "piece {i} without piece 1");
            }
            let joined: Vec<_> = send(&mut cl)
                .iter()
                .filter_map(|p| sv.process_in(p))
                .collect();
            assert!(matches!(&joined[..], [m] if m.sequence == 3 && read(m)));

            let err = cl.build_out(16, 9, 5, &noise(20_000), &h).unwrap_err();
            assert!(err.to_string().contains("at most 16384 go"), "{err}");
            assert_eq!(cl.outgoing_sequence, 4, "no sequence taken");
        }
    }

    /// What a stranger who knows a client's address and qport, or the client himself, may send.
    #[test]
    fn hostile_pieces_cost_the_server_one_message_and_16_kb() {
        let h = Huffman::new();
        let mut cl = Netchan::new(7, 0);
        let mut sv = ServerNetchan::new(7, 0);
        let piece = |seq: u32, start: usize, len: usize, data: usize| {
            let mut p = (seq | FRAGMENT_BIT).to_le_bytes().to_vec();
            p.extend([7, 0]);
            p.extend((start as u16).to_le_bytes());
            p.extend((len as u16).to_le_bytes());
            p.extend(vec![0x55; data]);
            p
        };
        let full = FRAGMENT_SIZE;
        let first = cl.build_out(0, 0, 0, &[3], &h).unwrap().concat();
        let m = sv.process_in(&first).unwrap();
        sv.accept(&m);

        // The message being joined arrives past each of these.
        for (what, bad) in [
            ("an old sequence", piece(1, 0, full, full)),
            (
                "its own sequence, a start past the end",
                piece(2, 9 * full, 8, 8),
            ),
            ("its own sequence, a start again", piece(2, 0, full, full)),
            ("a length past the packet", piece(2, full, full, 20)),
            ("no length", piece(2, full, 0, 0)[..9].to_vec()),
            ("a packet past MAX_PACKETLEN", piece(2, full, 1400, 1400)),
        ] {
            cl.outgoing_sequence = 2;
            let pkts = cl.build_out(0, 0, 0, &noise(3000), &h).unwrap();
            assert!(sv.process_in(&pkts[0]).is_none());
            assert!(sv.process_in(&bad).is_none(), "{what}");
            let rest: Vec<_> = pkts[1..].iter().filter_map(|p| sv.process_in(p)).collect();
            assert_eq!(rest.len(), 1, "{what}");
        }
        // This one spoils it, and the client's next message arrives.
        cl.outgoing_sequence = 2;
        for (forged, joined) in [(true, 0), (false, 1)] {
            let pkts = cl.build_out(0, 0, 0, &noise(3000), &h).unwrap();
            assert!(sv.process_in(&pkts[0]).is_none());
            if forged {
                assert!(sv.process_in(&piece(0x7fff_fff0, 0, full, full)).is_none());
            }
            let rest = pkts[1..].iter().filter_map(|p| sv.process_in(p));
            assert_eq!(rest.count(), joined, "forged {forged}");
        }
        assert_eq!(sv.incoming_sequence, 1);

        // One buffer grown to its cap: the message never comes.
        for i in 0..100 {
            assert!(sv.process_in(&piece(9, i * full, full, full)).is_none());
        }
        let held = sv.fragments.buf.len();
        assert_eq!(held, 12 * full);
        assert!(
            sv.process_in(&piece(9, held, 900, 900)).is_none(),
            "past the cap"
        );
        // A new sequence each time: one piece is held.
        for seq in 10..200 {
            assert!(sv.process_in(&piece(seq, 0, full, full)).is_none());
        }
        assert_eq!(sv.fragments.buf.len(), full);
        // Pieces that end short of a header.
        assert!(sv.process_in(&piece(300, 0, 0, 0)).is_none());
        assert!(sv.process_in(&piece(301, 0, 8, 8)).is_none());
    }

    #[test]
    fn server_transmit_reaches_client_process_in() {
        let h = Huffman::new();
        let (qport, challenge) = (0x2abc, 0x1357_9bdf);
        let mut sv = ServerNetchan::new(qport, challenge);
        let mut cl = Netchan::new(qport, challenge);
        cl.reliable[1] = "userinfo \"\\name\\vcod\"".into();
        sv.last_client_command_string = cl.reliable[1].clone();
        let ops: Vec<u8> = (0..6900u32).map(|i| (i * 31 + 7) as u8).collect();

        let pkts = sv.transmit(1, &ops, &h);
        assert!(pkts.len() >= 2, "expected fragments, got {}", pkts.len());
        assert_eq!(sv.outgoing_sequence, 2);
        let mut got = None;
        for p in &pkts {
            if let Some(m) = cl.process_in(p, &h).unwrap() {
                got = Some(m);
            }
        }
        let m = got.expect("client never completed the message");
        assert_eq!(i32::from_le_bytes(m[..4].try_into().unwrap()), 1);
        let plain = h.decompress_block(&m[4..]);
        assert_eq!(&plain[..ops.len()], &ops[..]);
        assert_eq!(plain[ops.len()], SVC_EOF, "the netchan terminator");
    }

    /// 4-byte fragment starts, a raw key with a high byte in it, the game's `svc_EOF`, and a
    /// 128-slot ring keying the client's messages.
    #[test]
    fn cod2_server_transmit_reaches_the_cod2_client() {
        let h = Huffman::new();
        let (qport, challenge) = (0x2abc, 0x1357_9bdf);
        let mut sv = ServerNetchan::with_params(qport, challenge, NetchanParams::COD2);
        let mut cl = Netchan::with_params(qport, challenge, NetchanParams::COD2);
        let key = "say \u{e9}t\u{e9}";
        cl.reliable[100] = key.into();
        sv.last_client_command_string = key.into();
        let ops: Vec<u8> = (0..6900u32).map(|i| (i * 31 + 7) as u8).collect();
        let pkts = sv.transmit_eof(100, &ops, 7, &h);
        assert!(pkts.len() >= 2);
        // `[seq][u32 start][u16 len]`: the second fragment starts at 1300.
        assert_eq!(
            u32::from_le_bytes(pkts[1][4..8].try_into().unwrap()) as usize,
            FRAGMENT_SIZE
        );
        let m = pkts
            .iter()
            .filter_map(|p| cl.process_in(p, &h).unwrap())
            .next()
            .expect("message");
        let plain = h.decompress_block(&m[4..]);
        assert_eq!(&plain[..ops.len()], &ops[..]);
        assert_eq!(plain[ops.len()], 7);

        sv.reliable[100] = "t 4".into();
        cl.server_commands[100] = "t 4".into();
        let pkt = cl.build_out(16, 9, 100, &[1, 2, 3], &h).unwrap().concat();
        let m = sv.process_in(&pkt).unwrap();
        assert_eq!(&h.decompress_block(&m.ops)[..3], &[1, 2, 3]);
    }

    /// Latin-1 `String`s: the key is their wire bytes, not their UTF-8.
    #[test]
    fn server_keys_on_the_wire_bytes_of_a_latin1_command() {
        let h = Huffman::new();
        let (qport, challenge) = (0x2abc, 0x1357_9bdf);
        let mut sv = ServerNetchan::with_params(qport, challenge, NetchanParams::COD2);
        let mut cl = Netchan::with_params(qport, challenge, NetchanParams::COD2);
        let said: &[u8] = b"say caf\xe9 \xe9t\xe9";
        sv.last_client_command_string = crate::text::latin1(said);
        let ops: Vec<u8> = (0..40u8).collect();
        let pkts = sv.transmit_eof(3, &ops, 7, &h);
        let (seq, mut m) = cl.frame(&pkts[0]).unwrap().unwrap();
        cl.decode(seq, said, &mut m);
        assert_eq!(&h.decompress_block(&m[4..])[..ops.len()], &ops[..]);

        let cmd: &[u8] = b"h \"caf\xe9\"";
        sv.reliable[9] = crate::text::latin1(cmd);
        let pkt = cl
            .build_out_keyed(16, 9, 9, cmd, &ops, &h)
            .unwrap()
            .concat();
        let m = sv.process_in(&pkt).unwrap();
        assert_eq!(&h.decompress_block(&m.ops)[..ops.len()], &ops[..]);
    }

    #[test]
    fn server_transmit_fragment_shapes() {
        let h = Huffman::new();
        let mut sv = ServerNetchan::new(1, 0);
        let one = sv.transmit(0, &[8u8, 8, 8], &h);
        assert_eq!(one.len(), 1);
        assert_eq!(
            u32::from_le_bytes(one[0][..4].try_into().unwrap()) & FRAGMENT_BIT,
            0
        );

        // Find an ops length whose compressed message is exactly 2 * FRAGMENT_SIZE.
        let mut n = 2 * FRAGMENT_SIZE;
        let ops = loop {
            let ops: Vec<u8> = (0..n as u32)
                .map(|i| i.wrapping_mul(2654435761) as u8)
                .collect();
            // Mirror `transmit`: the terminator is part of the compressed body.
            let mut body = ops.clone();
            body.push(SVC_EOF);
            let len = 4 + h.compress_block(&body).len();
            if len == 2 * FRAGMENT_SIZE {
                break ops;
            }
            n = if len > 2 * FRAGMENT_SIZE {
                n - 1
            } else {
                n + 1
            };
        };
        let pkts = sv.transmit(0, &ops, &h);
        assert_eq!(pkts.len(), 3);
        let last = &pkts[2];
        assert_eq!(
            u16::from_le_bytes(last[4..6].try_into().unwrap()) as usize,
            2 * FRAGMENT_SIZE
        );
        assert_eq!(u16::from_le_bytes(last[6..8].try_into().unwrap()), 0);
        assert_eq!(last.len(), 8);
        let mut cl = Netchan::new(1, 0);
        let mut got = None;
        for p in &pkts {
            if let Some(m) = cl.process_in(p, &h).unwrap() {
                got = Some(m);
            }
        }
        assert_eq!(got.unwrap().len(), 2 * FRAGMENT_SIZE);
    }

    #[test]
    fn client_build_out_reaches_server_process_in() {
        let h = Huffman::new();
        let (qport, challenge) = (0x2001, -77);
        let mut cl = Netchan::new(qport, challenge);
        let mut sv = ServerNetchan::new(qport, challenge);
        sv.reliable[5] = "d 1 \\sv_serverid\\16".into();
        sv.reliable_sequence = 5;
        cl.server_commands[5] = sv.reliable[5].clone();
        let ops: Vec<u8> = (0..60u8).collect();
        let pkt = cl.build_out(16, 9, 5, &ops, &h).unwrap().concat();
        let m = sv.process_in(&pkt).unwrap();
        assert_eq!((m.server_id, m.message_ack, m.reliable_ack), (16, 9, 5));
        assert_eq!(&h.decompress_block(&m.ops)[..ops.len()], &ops[..]);
        // Nothing moves until the caller accepts the message.
        assert_eq!(sv.incoming_sequence, 0);
        assert!(sv.process_in(&pkt).is_some());
        sv.accept(&m);
        assert_eq!(sv.incoming_sequence, 1);
        // Replay and stale sequences are dropped.
        assert!(sv.process_in(&pkt).is_none());
        assert!(sv.process_in(&pkt[..8]).is_none());
    }

    #[test]
    fn server_process_in_refuses_a_packet_past_max_packetlen() {
        let h = Huffman::new();
        let mut cl = Netchan::new(7, 0);
        let mut sv = ServerNetchan::new(7, 0);
        let mut pkt = cl.build_out(0, 0, 0, &[3], &h).unwrap().concat();
        pkt.resize(MAX_PACKETLEN, 0);
        assert!(sv.process_in(&pkt).is_some());
        pkt.push(0);
        assert!(sv.process_in(&pkt).is_none());
    }

    #[test]
    fn server_accept_counts_the_gap() {
        let h = Huffman::new();
        let mut cl = Netchan::new(7, 0);
        let mut sv = ServerNetchan::new(7, 0);
        let first = cl.build_out(0, 0, 0, &[3], &h).unwrap().concat();
        cl.outgoing_sequence = 5;
        let fifth = cl.build_out(0, 0, 0, &[3], &h).unwrap().concat();
        let m = sv.process_in(&first).unwrap();
        sv.accept(&m);
        let m = sv.process_in(&fifth).unwrap();
        sv.accept(&m);
        assert_eq!((sv.incoming_sequence, sv.dropped), (5, 3));
    }
}
