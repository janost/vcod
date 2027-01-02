//! The server's half of CoD2's wire: the delta writers `parse` and `delta`
//! read back (docs/research/cod2-protocol.md 3.2, 3.3, 5.3), and the
//! gamestate and snapshot bodies built on them. A retail capture's messages
//! re-encode byte for byte through these (`tests::retail_*`).

use vcod_common::net::Msec;
use vcod_common::net::codec::{MsgWriter, write_delta_struct, write_ps_value};
use vcod_common::net::ps_arrays;

use super::delta::{ClientState2, EntityState2, HudElem2, OBJECTIVE_BITS, PlayerState2};
use super::fields::{
    CLIENT_STATE_FIELDS, ENTITY_STATE_FIELDS, HUDELEM_FIELDS, PLAYER_STATE_FIELDS,
};
use super::ops::{CLIENTNUM_BITS, ENTITYNUM_NONE, GENTITYNUM_BITS, Svc};
use super::parse::Gamestate2;

/// `MSG_WriteDeltaEntity`: the 10-bit number, then the struct delta of `to`
/// against `from`; `None` removes the entity. An unchanged entity writes
/// nothing unless `force` (a baseline, or one new to the frame).
pub fn write_delta_entity(
    w: &mut MsgWriter,
    from: &EntityState2,
    to: Option<&EntityState2>,
    force: bool,
) {
    let Some(to) = to else {
        w.write_bits(from.number as i32, GENTITYNUM_BITS);
        write_delta_struct(w, &ENTITY_STATE_FIELDS, &from.f, None);
        return;
    };
    if !force && from.f == to.f {
        return;
    }
    w.write_bits(to.number as i32, GENTITYNUM_BITS);
    write_delta_struct(w, &ENTITY_STATE_FIELDS, &from.f, Some(&to.f));
}

/// `MSG_WriteDeltaClient` (0x80698e8): a set bit and the 6-bit number ahead
/// of the struct delta; [`write_delta_entity`]'s rules otherwise.
pub fn write_delta_client(
    w: &mut MsgWriter,
    from: &ClientState2,
    to: Option<&ClientState2>,
    force: bool,
) {
    let Some(to) = to else {
        w.write_bits(1, 1);
        w.write_bits(from.number as i32, CLIENTNUM_BITS);
        write_delta_struct(w, &CLIENT_STATE_FIELDS, &from.f, None);
        return;
    };
    if !force && from.f == to.f {
        return;
    }
    w.write_bits(1, 1);
    w.write_bits(to.number as i32, CLIENTNUM_BITS);
    write_delta_struct(w, &CLIENT_STATE_FIELDS, &from.f, Some(&to.f));
}

/// `MSG_WriteDeltaHudElems`: the count of leading elements with a `type`,
/// then per element the index of its last changed field (0 when none) and
/// fields `0..=last`.
fn write_hudelems(w: &mut MsgWriter, from: &[HudElem2], to: &[HudElem2]) {
    let ty = crate::field!(HUDELEM_FIELDS, "type");
    let count = to.iter().take_while(|e| e[ty] != 0).count();
    w.write_bits(count as i32, 5);
    for (e, base) in to.iter().zip(from).take(count) {
        ps_arrays::write_hud_elem(w, base, e, |k| HUDELEM_FIELDS[k].bits);
    }
}

/// `MSG_WriteDeltaPlayerstate` (0x806a200), the mirror of `delta::read_delta_playerstate`. `from`
/// `None` is the zero state.
pub fn write_delta_playerstate(w: &mut MsgWriter, from: Option<&PlayerState2>, to: &PlayerState2) {
    let zero;
    let from = match from {
        Some(p) => p,
        None => {
            zero = PlayerState2::default();
            &zero
        }
    };
    let lc = (0..PLAYER_STATE_FIELDS.len())
        .rposition(|i| from.f[i] != to.f[i])
        .map_or(0, |i| i + 1);
    w.write_byte(lc as u8);
    for (i, field) in PLAYER_STATE_FIELDS.iter().enumerate().take(lc) {
        if from.f[i] == to.f[i] {
            w.write_bits(0, 1);
        } else {
            w.write_bits(1, 1);
            write_ps_value(w, to.f[i] as i32, field.bits);
        }
    }

    ps_arrays::write_stats(w, &from.stats, &to.stats);
    if from.ammo == to.ammo {
        w.write_bits(0, 1);
    } else {
        w.write_bits(1, 1);
        ps_arrays::write_short_groups(w, &from.ammo, &to.ammo);
    }
    ps_arrays::write_short_groups(w, &from.ammoclip, &to.ammoclip);
    if from.objectives == to.objectives {
        w.write_bits(0, 1);
    } else {
        w.write_bits(1, 1);
        for (o, base) in to.objectives.iter().zip(&from.objectives) {
            ps_arrays::write_objective(w, o.state as i32, &base.f, &o.f, &OBJECTIVE_BITS);
        }
    }
    if from.hud_archival == to.hud_archival && from.hud_current == to.hud_current {
        w.write_bits(0, 1);
    } else {
        w.write_bits(1, 1);
        write_hudelems(w, &from.hud_archival, &to.hud_archival);
        write_hudelems(w, &from.hud_current, &to.hud_current);
    }
}

pub use vcod_common::text::latin1_bytes;

pub fn write_server_command(w: &mut MsgWriter, seq: i32, text: &[u8]) {
    w.write_byte(Svc::ServerCommand as u8);
    w.write_long(seq);
    w.write_string_bytes(text);
}

/// `SV_SendClientGameState`'s body (3.2) from `svc_gamestate` to the
/// `checksumFeed`: every non-empty configstring ascending, every baseline
/// from the null state. The message's own `svc_EOF` is the netchan's.
pub fn write_gamestate(w: &mut MsgWriter, gs: &Gamestate2) {
    w.write_byte(Svc::Gamestate as u8);
    w.write_long(gs.server_command_sequence);
    for (&i, s) in gs.configstrings.iter().filter(|(_, s)| !s.is_empty()) {
        w.write_byte(Svc::Configstring as u8);
        w.write_short(i as i16);
        w.write_string_bytes(&latin1_bytes(s));
    }
    for (&n, es) in &gs.baselines {
        w.write_byte(Svc::Baseline as u8);
        write_delta_entity(w, &EntityState2::null(n), Some(es), true);
    }
    w.write_byte(Svc::Eof as u8);
    w.write_long(gs.client_num);
    w.write_long(gs.checksum_feed);
}

/// One snapshot frame as the server keeps it for deltas.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame2 {
    pub server_time: Msec,
    pub ps: PlayerState2,
    /// Ascending by number.
    pub entities: Vec<EntityState2>,
    /// Ascending by number.
    pub clients: Vec<ClientState2>,
}

/// `SV_WriteSnapshotToClient` (0x80985c8) from `svc_snapshot` on: `from` went out `delta_num`
/// messages back (`None` and 0 for a full frame); an entity new to the frame deltas from its
/// `baseline`, a new client state from zero. `nops` is `sv_padPackets`.
pub fn write_snapshot(
    w: &mut MsgWriter,
    from: Option<&Frame2>,
    delta_num: u8,
    snap_flags: u8,
    to: &Frame2,
    baseline: impl Fn(u32) -> Option<EntityState2>,
    nops: usize,
) {
    w.write_byte(Svc::Snapshot as u8);
    w.write_long(to.server_time.raw());
    w.write_byte(if from.is_some() { delta_num } else { 0 });
    w.write_byte(snap_flags);
    write_delta_playerstate(w, from.map(|f| &f.ps), &to.ps);

    let old: &[EntityState2] = from.map_or(&[], |f| &f.entities);
    let (mut oi, mut ni) = (0, 0);
    while oi < old.len() || ni < to.entities.len() {
        let o = old.get(oi);
        let n = to.entities.get(ni);
        match (o, n) {
            (Some(o), Some(n)) if o.number == n.number => {
                write_delta_entity(w, o, Some(n), false);
                oi += 1;
                ni += 1;
            }
            (Some(o), Some(n)) if n.number < o.number => {
                let base = baseline(n.number).unwrap_or(EntityState2::null(n.number));
                write_delta_entity(w, &base, Some(n), true);
                ni += 1;
            }
            (None, Some(n)) => {
                let base = baseline(n.number).unwrap_or(EntityState2::null(n.number));
                write_delta_entity(w, &base, Some(n), true);
                ni += 1;
            }
            (Some(o), _) => {
                write_delta_entity(w, o, None, true);
                oi += 1;
            }
            (None, None) => unreachable!(),
        }
    }
    w.write_bits(ENTITYNUM_NONE as i32, GENTITYNUM_BITS);

    let old: &[ClientState2] = from.map_or(&[], |f| &f.clients);
    let (mut oi, mut ni) = (0, 0);
    while oi < old.len() || ni < to.clients.len() {
        match (old.get(oi), to.clients.get(ni)) {
            (Some(o), Some(n)) if o.number == n.number => {
                write_delta_client(w, o, Some(n), false);
                oi += 1;
                ni += 1;
            }
            (Some(o), Some(n)) if n.number < o.number => {
                write_delta_client(w, &ClientState2::null(n.number), Some(n), true);
                ni += 1;
            }
            (None, Some(n)) => {
                write_delta_client(w, &ClientState2::null(n.number), Some(n), true);
                ni += 1;
            }
            (Some(o), _) => {
                write_delta_client(w, o, None, true);
                oi += 1;
            }
            (None, None) => unreachable!(),
        }
    }
    w.write_bits(0, 1);
    for _ in 0..nops {
        w.write_byte(Svc::Nop as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::capture::{Capture, replay};
    use crate::net::delta::{HUD_FIELDS, field_index};
    use crate::net::{Parsed, Parser};
    use vcod_common::net::huffman::Huffman;

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/mp_toujane-spectate.bin");

    fn gamestate() -> Gamestate2 {
        Gamestate2 {
            server_command_sequence: 0,
            configstrings: Default::default(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        }
    }

    /// A parser that read `gs` as message 1.
    fn joined(gs: &Gamestate2) -> Parser {
        let mut parser = Parser::new();
        send(&mut parser, 1, |w| write_gamestate(w, gs)).unwrap();
        parser
    }

    fn frame(time: i32, ps: PlayerState2) -> Frame2 {
        Frame2 {
            server_time: Msec::from_raw(time),
            ps,
            entities: vec![],
            clients: vec![],
        }
    }

    /// Message `n` of what `write` puts in, `svc_EOF` after it.
    fn send(
        parser: &mut Parser,
        n: i32,
        write: impl FnOnce(&mut MsgWriter),
    ) -> anyhow::Result<Parsed> {
        let mut w = MsgWriter::new();
        write(&mut w);
        w.write_byte(Svc::Eof as u8);
        parser.parse(n, &w.into_ops())
    }

    /// A playerstate that differs from the zeroed one.
    fn dead() -> PlayerState2 {
        let mut ps = PlayerState2::default();
        ps.f[field_index(&PLAYER_STATE_FIELDS, "pm_type")] = 4;
        ps
    }

    /// Re-encode one retail message from what the parser decoded: the
    /// reliable acknowledge is the netchan's, so the ops start at byte 0.
    #[test]
    fn retail_gamestate_and_snapshots_re_encode_byte_for_byte() {
        let msgs = replay(&Capture::decode(FIXTURE).unwrap()).unwrap().messages;
        let huff = Huffman::new();
        let mut parser = Parser::new();
        let mut frames: std::collections::BTreeMap<i32, Frame2> = Default::default();
        let (mut gamestates, mut snapshots) = (0, 0);
        for (seq, body) in &msgs {
            let plain = huff.decompress_block(&body[4..]);
            let p = parser.parse(*seq, &plain).unwrap();
            let consumed = p.consumed;
            let mut w = MsgWriter::new();
            for (s, text) in &p.commands {
                write_server_command(&mut w, *s, text);
            }
            if p.gamestate {
                gamestates += 1;
                write_gamestate(&mut w, parser.gamestate.as_ref().unwrap());
            }
            if let Some(n) = p.snapshot {
                snapshots += 1;
                let s = parser.frame(n).unwrap();
                let to = Frame2 {
                    server_time: s.server_time,
                    ps: s.ps.clone(),
                    entities: s.entities.clone(),
                    clients: s.clients.clone(),
                };
                let from = (s.delta_num >= 0).then(|| &frames[&s.delta_num]);
                let gs = parser.gamestate.as_ref().unwrap();
                write_snapshot(
                    &mut w,
                    from,
                    (n - s.delta_num) as u8,
                    s.snap_flags,
                    &to,
                    |num| gs.baselines.get(&num).copied(),
                    p.nops,
                );
                frames.insert(n, to);
            }
            w.write_byte(Svc::Eof as u8);
            let ours = w.into_ops();
            // The parse reads one Huffman symbol of the pad past `svc_EOF`.
            assert_eq!(
                &ours[..],
                &plain[..ours.len()],
                "message {seq} differs (retail consumed {consumed})"
            );
            assert!(consumed <= ours.len() + 1, "message {seq}");
        }
        assert_eq!((gamestates, snapshots), (1, 23));
    }

    #[test]
    fn a_frame_round_trips_through_the_parser() {
        let mut gs = Gamestate2 {
            server_command_sequence: 3,
            configstrings: Default::default(),
            baselines: Default::default(),
            client_num: 2,
            checksum_feed: -5,
        };
        gs.configstrings.insert(0, "\\mapname\\mp_toujane".into());
        gs.configstrings
            .insert(1, "\\sv_serverid\\16\\x\\\u{e9}".into());
        let mut b = EntityState2::null(70);
        b.f[0] = 3;
        gs.baselines.insert(70, b);
        let mut ps = PlayerState2::default();
        ps.f[field_index(&PLAYER_STATE_FIELDS, "pm_type")] = 4;
        ps.f[field_index(&PLAYER_STATE_FIELDS, "origin[2]")] = 456f32.to_bits();
        ps.stats[3] = 63;
        ps.stats[5] = 1;
        ps.ammo[17] = 9;
        ps.hud_current[0][field_index(&HUDELEM_FIELDS, "type")] = 1;
        ps.hud_current[0][field_index(&HUDELEM_FIELDS, "y")] = 28f32.to_bits();
        let mut cs = ClientState2::null(2);
        cs.f[0] = 3;
        let mut e = b;
        e.f[1] = 7;
        let f1 = Frame2 {
            server_time: Msec::from_raw(1000),
            ps: ps.clone(),
            entities: vec![e],
            clients: vec![cs],
        };
        let mut ps2 = ps.clone();
        ps2.f[field_index(&PLAYER_STATE_FIELDS, "origin[0]")] = (-12.5f32).to_bits();
        ps2.hud_current[0] = [0; HUD_FIELDS];
        let f2 = Frame2 {
            server_time: Msec::from_raw(1050),
            ps: ps2,
            entities: vec![],
            clients: vec![cs],
        };

        let mut parser = Parser::new();
        let mut w = MsgWriter::new();
        write_server_command(&mut w, 3, b"v x \"1\"");
        write_gamestate(&mut w, &gs);
        w.write_byte(Svc::Eof as u8);
        parser.parse(1, &w.into_ops()).unwrap();
        assert_eq!(parser.gamestate.as_ref().unwrap(), &gs);

        let mut w = MsgWriter::new();
        write_snapshot(
            &mut w,
            None,
            0,
            4,
            &f1,
            |n| gs.baselines.get(&n).copied(),
            0,
        );
        w.write_byte(Svc::Eof as u8);
        parser.parse(2, &w.into_ops()).unwrap();
        let s = parser.frame(2).unwrap();
        assert_eq!(
            (&s.ps, &s.entities, &s.clients),
            (&f1.ps, &f1.entities, &f1.clients)
        );

        let mut w = MsgWriter::new();
        write_snapshot(&mut w, Some(&f1), 1, 4, &f2, |_| None, 2);
        w.write_byte(Svc::Eof as u8);
        let p = parser.parse(3, &w.into_ops()).unwrap();
        assert_eq!(p.nops, 2);
        let s = parser.frame(3).unwrap();
        assert_eq!(s.delta_num, 2);
        assert_eq!(
            (&s.ps, &s.entities, &s.clients),
            (&f2.ps, &f2.entities, &f2.clients)
        );
    }

    #[test]
    fn frames_at_the_ends_of_int_round_trip() {
        let mut parser = joined(&gamestate());
        let f1 = frame(Msec::MAX.raw(), dead());
        let f2 = Frame2 {
            server_time: Msec::MAX + 50,
            ..f1.clone()
        };
        assert_eq!(f2.server_time, Msec::MIN + 49);
        let mut prev = None;
        for (n, f) in [(2, &f1), (3, &f2)] {
            let mut w = MsgWriter::new();
            write_snapshot(&mut w, prev, 1, 4, f, |_| None, 0);
            w.write_byte(Svc::Eof as u8);
            let ops = w.into_ops();
            parser.parse(n, &ops).unwrap();
            let s = parser.frame(n).unwrap();
            assert_eq!(s.server_time, f.server_time);
            let back = Frame2 {
                server_time: s.server_time,
                ps: s.ps.clone(),
                entities: s.entities.clone(),
                clients: s.clients.clone(),
            };
            let mut w = MsgWriter::new();
            write_snapshot(&mut w, prev, 1, 4, &back, |_| None, 0);
            w.write_byte(Svc::Eof as u8);
            assert_eq!(w.into_ops(), ops);
            prev = Some(f);
        }
    }

    /// A demo's sequence is any word: retail's `int` subtraction wraps (CoD2MP_s.exe 0x413751).
    #[test]
    fn a_delta_across_the_sign_bit_resolves_its_base() {
        let mut parser = joined(&gamestate());
        let f = frame(1000, dead());
        send(&mut parser, i32::MAX, |w| {
            write_snapshot(w, None, 0, 4, &f, |_| None, 0)
        })
        .unwrap();
        send(&mut parser, i32::MIN, |w| {
            write_snapshot(w, Some(&f), 1, 4, &f, |_| None, 0)
        })
        .unwrap();
        let s = parser.frame(i32::MIN).unwrap();
        assert!(s.valid);
        assert_eq!(s.delta_num, i32::MAX);
        assert_eq!(s.ps, f.ps);
    }

    /// `jg` at CoD2MP_s.exe 0x41377c: ring slot 0 is never looked at.
    #[test]
    fn a_delta_base_of_zero_or_less_reads_from_nothing() {
        let f = frame(1000, dead());
        // Written against an empty frame, which reads as one from nothing.
        let empty = frame(0, PlayerState2::default());
        for (n, back) in [(3, 3), (2, 5)] {
            let mut parser = joined(&gamestate());
            send(&mut parser, n, |w| {
                write_snapshot(w, Some(&empty), back, 4, &f, |_| None, 0)
            })
            .unwrap();
            let s = parser.frame(n).unwrap();
            assert!(s.valid, "{n} - {back}");
            assert_eq!(s.delta_num, n - i32::from(back));
            assert_eq!(s.ps, f.ps);
        }
    }

    /// `Delta from invalid frame`, CoD2MP_s.exe 0x4137d4: the slot reads as the zeroed one the
    /// gamestate left.
    #[test]
    fn a_delta_from_an_empty_slot_reads_from_zero_and_is_invalid() {
        let f = frame(1000, dead());
        let empty = frame(0, PlayerState2::default());
        let mut parser = joined(&gamestate());
        send(&mut parser, 5, |w| {
            write_snapshot(w, Some(&empty), 2, 4, &f, |_| None, 0)
        })
        .unwrap();
        let s = parser.frame(5).unwrap();
        assert!(!s.valid);
        assert_eq!(s.delta_num, 3);
        assert_eq!(s.ps, f.ps);
    }

    /// The ring-age print at CoD2MP_s.exe 0x413815: frame 2 stays a base while at most 1920 entities
    /// were read since it began. A message that fails fills nothing.
    #[test]
    fn a_base_the_parse_ring_overwrote_is_invalid() {
        let crowd = Frame2 {
            entities: (0..480).map(EntityState2::null).collect(),
            ..frame(1000, dead())
        };
        let mut parser = joined(&gamestate());
        send(&mut parser, 2, |w| {
            write_snapshot(w, None, 0, 4, &crowd, |_| None, 0)
        })
        .unwrap();
        for (n, valid) in [(3, true), (4, true), (5, true), (6, true), (7, false)] {
            let mut w = MsgWriter::new();
            write_snapshot(&mut w, Some(&crowd), n as u8 - 2, 4, &crowd, |_| None, 0);
            let mut late = w.into_ops();
            late.push(0xee);
            assert!(parser.parse(n, &late).is_err());
            send(&mut parser, n, |w| {
                write_snapshot(w, Some(&crowd), n as u8 - 2, 4, &crowd, |_| None, 0)
            })
            .unwrap();
            let s = parser.frame(n).unwrap();
            assert_eq!((s.entities.len(), s.valid), (480, valid), "{n}");
        }
        assert_eq!(parser.last_snapshot, Some(6));
    }

    #[test]
    fn a_message_that_fails_late_changes_nothing() {
        let gs = Gamestate2 {
            server_command_sequence: 4,
            ..gamestate()
        };
        let frame = frame(1000, PlayerState2::default());
        let mut parser = Parser::new();
        send(&mut parser, 1, |w| write_server_command(w, 1, b"first")).unwrap();

        let mut w = MsgWriter::new();
        write_server_command(&mut w, 2, b"lost");
        write_gamestate(&mut w, &gs);
        write_snapshot(&mut w, None, 0, 0, &frame, |_| None, 0);
        w.write_byte(0xee);
        assert!(parser.parse(2, &w.into_ops()).is_err());
        assert_eq!(parser.server_command_sequence, 1);
        assert_eq!(parser.server_command(2), b"");
        assert_eq!(parser.server_command(1), b"first");
        assert!(parser.gamestate.is_none());
        assert!(parser.frame(2).is_none() && parser.last_snapshot.is_none());

        // A snapshot under the kept gamestate rolls back the same way.
        send(&mut parser, 3, |w| write_gamestate(w, &gs)).unwrap();
        let mut w = MsgWriter::new();
        write_snapshot(&mut w, None, 0, 0, &frame, |_| None, 0);
        w.write_byte(0xee);
        assert!(parser.parse(4, &w.into_ops()).is_err());
        assert!(parser.frame(4).is_none() && parser.last_snapshot.is_none());
        assert_eq!(parser.server_command_sequence, 4);
    }

    /// A packet entity or client list that repeats or goes back a number
    /// is refused: a stock server writes them ascending (3.3).
    #[test]
    fn a_list_out_of_order_is_refused() {
        let mut e = EntityState2::null(5);
        e.f[1] = 7;
        let mut f = e;
        f.number = 4;
        let cs = ClientState2::null(3);
        let frames = [
            (vec![e, e], vec![]),
            (vec![e, f], vec![]),
            (vec![e], vec![cs, cs]),
        ];
        for (entities, clients) in frames {
            let mut parser = joined(&gamestate());
            let to = Frame2 {
                entities,
                clients,
                ..frame(1000, PlayerState2::default())
            };
            let got = send(&mut parser, 2, |w| {
                write_snapshot(w, None, 0, 0, &to, |_| None, 0)
            });
            assert!(got.is_err());
            assert!(parser.frame(2).is_none());
        }
    }
}
