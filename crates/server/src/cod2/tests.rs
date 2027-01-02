//! vcod's own CoD2 client (`vcod_cod2::net::Client`, what `vcod
//! --net-probe --game cod2` and `examples/spectate.rs` run) against the
//! server in process: challenge, connect, gamestate, then a minute of delta
//! snapshots, every message through the client's parser.

use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vcod_common::text::latin1;

use vcod_cod2::es;
use vcod_cod2::net::oob::{self, Reply};
use vcod_cod2::net::{Client, UserCmd2};

use super::*;

pub(super) fn cfg(map: &str) -> Cod2Config {
    Cod2Config {
        map: map.into(),
        gametype: "dm".into(),
        hostname: "vcod cod2".into(),
        max_clients: 4,
        gametype_script: None,
    }
}

pub(super) fn addr() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 28961))
}

/// The one out-of-band reply `pkt` gets.
fn ask(sv: &mut Cod2Server, pkt: &[u8], now: Instant) -> Reply {
    ask_from(sv, addr(), pkt, now)
}

fn ask_from(sv: &mut Cod2Server, from: SocketAddr, pkt: &[u8], now: Instant) -> Reply {
    sv.handle_packet(from, pkt, now);
    let out = sv.take_outgoing();
    assert_eq!(out.len(), 1, "{out:?}");
    oob::parse_reply(oob::payload(&out[0].1).expect("an oob reply"))
}

pub(super) fn connect(sv: &mut Cod2Server, now: Instant) -> Client {
    connect_from(sv, addr(), now)
}

pub(crate) fn connect_from(sv: &mut Cod2Server, from: SocketAddr, now: Instant) -> Client {
    let Reply::Challenge(c) = ask_from(sv, from, &oob::getchallenge(None), now) else {
        panic!("no challenge");
    };
    let qport = 4660;
    let ui = "\\name\\vcodsp\u{f6}c\\rate\\25000\\snaps\\20\\cl_punkbuster\\0";
    let reply = ask_from(sv, from, &oob::connect(ui, c, qport), now);
    assert_eq!(reply, Reply::Connect);
    Client::new(qport, c)
}

#[derive(Default, Debug)]
struct Seen {
    messages: usize,
    snapshots: usize,
    deltas: usize,
    parse_errors: usize,
    gamestates: usize,
}

/// `secs` of 50 ms frames: the client sends a packet every frame (a cmd
/// holding forward once it has a gamestate and has queued its `cp`) and
/// reads everything the server sent.
fn run(sv: &mut Cod2Server, cl: &mut Client, fs: Option<&Pk3Fs>, secs: u32) -> Seen {
    let mut seen = Seen::default();
    let mut now = Instant::now();
    for _ in 0..secs * 20 {
        let pkt = if cl.parser.gamestate.is_some() {
            let base = cl.parser.snapshot().map_or(0, |s| s.server_time.raw());
            let mut cmd: UserCmd2 = cl.idle_cmd(base + FRAME_MS);
            cmd.forward_move = 127;
            cl.build_packets(&[cmd]).unwrap().concat()
        } else {
            cl.build_packets(&[]).unwrap().concat()
        };
        sv.handle_packet(addr(), &pkt, now);
        now += Duration::from_millis(FRAME_MS as u64);
        sv.tick_frames(now, 1);
        for (to, p) in sv.take_outgoing() {
            assert_eq!(to, addr());
            match cl.receive(&p) {
                Ok(Some(parsed)) => {
                    seen.messages += 1;
                    if parsed.gamestate {
                        seen.gamestates += 1;
                        let gs = cl.parser.gamestate.as_ref().unwrap();
                        let si = gs.configstring(1).to_string();
                        let cp = match fs {
                            Some(fs) => {
                                fs.clear_references();
                                fs.touch(&format!("maps/mp/{}.d3dbsp", sv.game.cfg.map));
                                vcod_cod2::net::pure::pure_command(fs, gs.checksum_feed, &si)
                            }
                            None => vcod_cod2::net::pure::cp_command(&[], gs.checksum_feed),
                        };
                        cl.add_reliable(&cp);
                    }
                    if let Some(n) = parsed.snapshot {
                        seen.snapshots += 1;
                        if cl.parser.frame(n).is_some_and(|f| f.delta_num >= 0) {
                            seen.deltas += 1;
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("parse error: {e:#}");
                    seen.parse_errors += 1;
                }
            }
        }
    }
    seen
}

/// The gamestate the client parsed is the server's table, byte for byte
/// through the Latin-1 strings, and its systeminfo carries the serverid
/// the client keys its header on.
fn check_gamestate(sv: &Cod2Server, cl: &Client) {
    let gs = cl.parser.gamestate.as_ref().unwrap();
    for (i, s) in sv.core.configstrings.iter().enumerate() {
        assert_eq!(gs.configstring(i as u16), s, "configstring {i}");
    }
    assert_eq!(gs.server_id(), Some(sv.server_id()));
    assert_eq!(gs.checksum_feed, sv.core.checksum_feed);
    assert_eq!(gs.client_num, 0);
}

/// A server with no game data: the wire alone, as CI runs it.
#[test]
fn a_cod2_spectator_joins_a_bare_server_and_takes_delta_snapshots() {
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(None).unwrap();
    let Reply::Info(info) = ask(&mut sv, &oob::getinfo("xyz"), now) else {
        panic!("no infoResponse");
    };
    assert_eq!(
        info,
        "\\challenge\\xyz\\protocol\\118\\hostname\\vcod cod2\\mapname\\mp_toujane\
         \\sv_maxclients\\4\\gametype\\dm\\pure\\1\\kc\\1\\hw\\1\\mod\\0\\voice\\0\\pb\\0"
    );
    let mut cl = connect(&mut sv, now);
    let seen = run(&mut sv, &mut cl, None, 10);
    assert_eq!(seen.parse_errors, 0, "{seen:?}");
    assert_eq!(seen.gamestates, 1, "{seen:?}");
    check_gamestate(&sv, &cl);
    // Every frame after the gamestate is a snapshot, all but the first few
    // deltas from the frame the client acknowledged.
    assert!(seen.snapshots > 180, "{seen:?}");
    assert!(seen.deltas > 170, "{seen:?}");
    let snap = cl.parser.snapshot().unwrap();
    assert_eq!(snap.snap_flags, 4);
    assert_eq!(snap.ps.i32("pm_type"), 4);
    assert_eq!(snap.ps.i32("clientNum"), 0);
    assert_eq!(snap.clients.len(), 1);
    assert_eq!(snap.clients[0].name(), "vcodsp\u{f6}c");
    // No world: the cmds advance the clock and nothing else.
    assert_eq!(snap.ps.i32("commandTime"), snap.server_time.raw());

    let Reply::Status { info, players } = ask(&mut sv, &oob::getstatus("s"), now) else {
        panic!("no statusResponse");
    };
    assert!(info.contains("\\challenge\\s\\pswrd\\0\\mod\\0"), "{info}");
    assert_eq!(players, vec![(0, 0, "vcodsp\u{f6}c".to_string())]);

    cl.add_reliable("disconnect");
    sv.handle_packet(addr(), &cl.build_packets(&[]).unwrap().concat(), now);
    assert_eq!(sv.client_count(), 0);
}

/// A `clc_move` of one idle cmd under the header's `message_ack` and
/// `reliable_ack`, keyed as the client keys it.
fn move_packet(cl: &mut Client, sv: &Cod2Server, message_ack: i32, reliable_ack: i32) -> Vec<u8> {
    let t = (cl.parser.snapshot().unwrap().server_time + FRAME_MS).raw();
    moves_packet(cl, sv, message_ack, reliable_ack, &[t])
}

/// [`move_packet`] with one idle cmd per stamp, in order.
fn moves_packet(
    cl: &mut Client,
    sv: &Cod2Server,
    message_ack: i32,
    reliable_ack: i32,
    stamps: &[i32],
) -> Vec<u8> {
    use vcod_cod2::net::usercmd::write_delta_usercmd;
    use vcod_common::net::huffman::Huffman;
    let huff = Huffman::new();
    let server_cmd = cl
        .parser
        .server_command(cl.parser.server_command_sequence)
        .to_vec();
    let key = (sv.core.checksum_feed ^ message_ack ^ com_hash_key_bytes(&server_cmd, 32)) as u32;
    let mut from = default_usercmd(&cl.parser.snapshot().unwrap().ps);
    let mut w = MsgWriter::new();
    w.write_bits(Clc::Move as i32, CLC_BITS);
    w.write_byte(stamps.len() as u8);
    for &t in stamps {
        let cmd = cl.idle_cmd(t);
        write_delta_usercmd(&mut w, key, &from, &cmd);
        from = cmd;
    }
    w.write_bits(Clc::Eof as i32, CLC_BITS);
    let ops = w.into_ops();
    cl.netchan
        .build_out_keyed(
            sv.server_id(),
            message_ack,
            reliable_ack,
            &server_cmd,
            &ops,
            &huff,
        )
        .unwrap()
        .concat()
}

/// The client keys its messages on its copy of the last server command, in
/// which a 0x92 (a Windows apostrophe in a name) reads `'`.
#[test]
fn a_cod2_clients_moves_read_after_a_command_with_byte_0x92() {
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(None).unwrap();
    let mut cl = connect(&mut sv, now);
    run(&mut sv, &mut cl, None, 2);
    let last_cmd = |sv: &Cod2Server| sv.core.clients[0].as_ref().unwrap().gamestate.last_cmd_time;

    let other = SocketAddr::from(([127, 0, 0, 1], 28999));
    sv.handle_packet(other, &oob::getchallenge(None), now);
    let challenge = sv.core.challenges.open(other).unwrap();
    sv.handle_packet(other, &oob::connect("\\name\\a\u{92}b", challenge, 77), now);
    sv.take_outgoing();
    let ui = &sv.core.clients[1].as_ref().unwrap().link.userinfo;
    assert!(ui.starts_with("\\name\\a'b\\"), "the connect line: {ui:?}");
    // `run` does not know the second client's messages.
    sv.core.clients[1] = None;
    // A packet is short: the byte sits where its key walk still gets to.
    sv.send_to_all("e \"\u{92}\"");
    let before = last_cmd(&sv);
    run(&mut sv, &mut cl, None, 1);
    assert_eq!(cl.parser.server_command_sequence, 1);
    assert_eq!(last_cmd(&sv) - before, 20 * FRAME_MS);
    // The other way the client's sent bytes are the key: U+00D2 holds a
    // 0x92 in UTF-8.
    cl.add_reliable("userinfo \"\\name\\\u{d2}\u{92}s\\rate\\25000\"");
    let seen = run(&mut sv, &mut cl, None, 1);
    assert_eq!(seen.parse_errors, 0, "messages after a name past ASCII");
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!(c.name, "\u{d2}'s");
}

/// `SV_ClientThink` (0x8090dac): a move from a client sent back to connected is
/// stored only (cod2-protocol.md 14.1).
#[test]
fn a_cod2_move_from_a_client_not_active_is_not_thought() {
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(None).unwrap();
    let mut cl = connect(&mut sv, now);
    run(&mut sv, &mut cl, None, 2);
    let good_ack = cl.netchan.incoming_sequence as i32;
    let rel_ack = cl.parser.server_command_sequence;
    let thought = |sv: &Cod2Server| sv.core.clients[0].as_ref().unwrap().extra.ps.command_time;
    sv.core.clients[0].as_mut().unwrap().state = State::Connected;
    let before = thought(&sv);
    let pkt = move_packet(&mut cl, &sv, good_ack, rel_ack);
    sv.handle_packet(addr(), &pkt, Instant::now() + Duration::from_secs(1));
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!(c.gamestate.delta_message, good_ack, "the move was read");
    assert_eq!(thought(&sv), before);
}

/// `SV_ClientEnterWorld(cl, &cmds[0])` (0x809105d, 0x808f6a6..0x808f6d4;
/// cod2-protocol.md 4.4), however far the last level's ran.
#[test]
fn a_primed_cod2_clients_first_cmd_is_its_last_thought() {
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(None).unwrap();
    let mut cl = connect(&mut sv, now);
    run(&mut sv, &mut cl, None, 2);
    let good_ack = cl.netchan.incoming_sequence as i32;
    let rel_ack = cl.parser.server_command_sequence;
    let t0 = sv.core.sv_time_ms;
    let last = |sv: &Cod2Server| sv.core.clients[0].as_ref().unwrap().gamestate.last_cmd_time;
    let c = sv.core.clients[0].as_mut().unwrap();
    c.state = State::Primed;
    c.gamestate.last_cmd_time = t0 + 5000;
    let later = Instant::now() + Duration::from_secs(1);
    let pkt = moves_packet(&mut cl, &sv, good_ack, rel_ack, &[0, 0]);
    sv.handle_packet(addr(), &pkt, later);
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!((c.state, c.gamestate.last_cmd_time), (State::Active, 0));
    let pkt = moves_packet(&mut cl, &sv, good_ack, rel_ack, &[t0 - FRAME_MS, t0]);
    sv.handle_packet(addr(), &pkt, later);
    assert_eq!(last(&sv), t0);

    // A message forged under the new level's id before its gamestate went out proves nothing.
    let c = sv.core.clients[0].as_mut().unwrap();
    (c.state, c.link.read_under) = (State::Connected, None);
    let pkt = cl.build_packets(&[]).unwrap().concat();
    sv.handle_packet(addr(), &pkt, later);
    let c = sv.core.clients[0].as_mut().unwrap();
    assert_eq!(c.link.read_under, None, "with no gamestate");

    // A `fast_restart` whose new id he has not read lets him in too.
    c.state = State::Primed;
    let pkt = cl.build_packets(&[]).unwrap().concat();
    sv.handle_packet(addr(), &pkt, later);
    let c = sv.core.clients[0].as_mut().unwrap();
    c.state = State::Primed;
    assert!(
        c.link
            .reads_under(sv.game.server_id as u8, sv.core.sv_time_ms)
    );
    sv.game.server_id = crate::engine::conn::restart_server_id(sv.game.server_id as u8).into();
    let pkt = cl.build_packets(&[]).unwrap().concat();
    sv.handle_packet(addr(), &pkt, later);
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!(c.state, State::Active, "under the id before a restart");
}

/// Twice the 128-slot ring: the netchan does not take it either.
#[test]
fn a_cod2_message_past_the_command_cap_runs_nothing() {
    use vcod_common::net::huffman::Huffman;
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(None).unwrap();
    let mut cl = connect(&mut sv, now);
    run(&mut sv, &mut cl, None, 2);
    let last = |sv: &Cod2Server| {
        sv.core.clients[0]
            .as_ref()
            .unwrap()
            .link
            .last_client_command
    };
    let (first, sid) = (last(&sv) + 1, sv.server_id());
    let packet = |cl: &mut Client, n: i32| {
        let huff = Huffman::new();
        let mut w = MsgWriter::new();
        for seq in first..first + n {
            w.write_bits(Clc::ClientCommand as i32, CLC_BITS);
            w.write_long(seq);
            w.write_string("x");
        }
        w.write_bits(Clc::Eof as i32, CLC_BITS);
        let rel_ack = cl.parser.server_command_sequence;
        let key = cl.parser.server_command(rel_ack).to_vec();
        let ack = cl.netchan.incoming_sequence as i32;
        cl.netchan
            .build_out_keyed(sid, ack, rel_ack, &key, &w.into_ops(), &huff)
            .unwrap()
            .concat()
    };
    let over = packet(&mut cl, 257);
    sv.handle_packet(addr(), &over, now);
    assert_eq!(last(&sv), first - 1);
    let at = packet(&mut cl, 256);
    sv.handle_packet(addr(), &at, now);
    assert_eq!(last(&sv), first + 255);
}

/// cod2-protocol.md 17.6: every three minutes, at once on a first client
/// (`SV_Heartbeat_f`), and the flatline on `quit`, to a loopback fake.
#[test]
fn a_cod2_server_heartbeats_only_at_dedicated_2() {
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.set_cvar("sv_master1", "127.0.0.1");
    sv.load(None).unwrap();
    let master = SocketAddr::from(([127, 0, 0, 1], 20710));
    let beats = |sv: &mut Cod2Server, frames: u32| -> Vec<String> {
        sv.tick_frames(now, frames);
        sv.take_outgoing()
            .into_iter()
            .filter(|(to, _)| *to == master)
            .map(|(_, p)| latin1(&p[4..]))
            .collect()
    };
    assert!(beats(&mut sv, 1).is_empty(), "dedicated 1 stays quiet");
    sv.set_cvar("dedicated", "2");
    assert_eq!(beats(&mut sv, 1), ["heartbeat COD-2\n"]);
    assert!(beats(&mut sv, 1).is_empty());
    // A forced beat inside a second of the last packet is dropped.
    sv.push_console("heartbeat");
    sv.drain_console();
    assert!(beats(&mut sv, 1).is_empty());
    // The status goes a second after the beat, no other beat does.
    for _ in 0..40 {
        assert!(!(beats(&mut sv, 1).iter()).any(|b| b.starts_with("heartbeat")));
    }
    connect(&mut sv, now);
    assert_eq!(beats(&mut sv, 1), ["heartbeat COD-2\n"]);
    let frames = (crate::master::HEARTBEAT_MS / FRAME_MS) as u32;
    assert_eq!(beats(&mut sv, frames), ["heartbeat COD-2\n"]);
    sv.push_console("quit");
    sv.drain_console();
    let out: Vec<String> = sv
        .take_outgoing()
        .into_iter()
        .filter(|(to, _)| *to == master)
        .map(|(_, p)| latin1(&p[4..]))
        .collect();
    assert!(
        out.is_empty(),
        "the flatline waits out the last beat's second"
    );
    assert!(sv.quit_requested());
}

/// The `cp` the pure server checks too.
#[test]
fn a_cod2_spectator_flies_a_minute_over_mp_toujane() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(Some(fs.clone())).unwrap();
    let si = sv.configstring(1).to_string();
    let sums = vcod_common::net::download::checksum_list(&si, "sv_iwds");
    assert_eq!(sums.len(), 16, "{si}");
    assert!(
        vcod_common::net::info_value_for_key(&si, "sv_referencedIwdNames")
            .is_some_and(|n| n.contains("main/iw_04")),
        "{si}"
    );
    let mut cl = connect(&mut sv, now);
    let start = sv.game.spot.0;
    let seen = run(&mut sv, &mut cl, Some(&fs), 60);
    assert_eq!(seen.parse_errors, 0, "{seen:?}");
    assert_eq!(seen.gamestates, 1, "{seen:?}");
    assert!(seen.snapshots >= 60 * 20 - 5, "{seen:?}");
    assert!(seen.deltas >= 60 * 20 - 10, "{seen:?}");
    check_gamestate(&sv, &cl);
    let snap = cl.parser.snapshot().unwrap();
    let o = Vec3::from_array(snap.ps.origin());
    assert!(o.distance(start) > 100.0, "{start} to {o}");
    assert!(o.is_finite());
    eprintln!("{seen:?}, from {start} to {o}");
}

/// 4 or 8, so that a write rewrites configstring 0 or 1 at the next frame
/// (cod2-protocol.md 15.4.1.5).
#[test]
fn the_info_dvars_carry_their_flags() {
    use crate::cvars::flag;
    let sv = Cod2Server::new(cfg("mp_toujane"), 7, Instant::now());
    let lists = [
        (super::oob::SERVERINFO, flag::SERVERINFO),
        (super::oob::SYSTEMINFO, flag::SYSTEMINFO),
    ];
    for (names, bit) in lists {
        for name in names {
            let flags = sv.game.cvars().flags(name);
            assert!(flags.is_some_and(|f| f & bit != 0), "{name}: {flags:?}");
        }
    }
}

/// 1.3's refusal with none given (0x8097188).
#[test]
fn cod2_rcon_answers_under_rcon_password() {
    let t0 = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, t0);
    sv.load(None).unwrap();
    let rcon = |sv: &mut Cod2Server, line: &str, at: Instant| {
        ask(sv, &oob::packet(&format!("rcon {line}")), at)
    };
    sv.set_cvar("rcon_password", "pw");
    let now = t0 + Duration::from_secs(1);
    assert_eq!(
        rcon(&mut sv, "\"\" status", now),
        Reply::Print("You must log in with 'rcon login <password>' before using 'rcon'.\n".into())
    );
    let later = now + Duration::from_secs(1);
    let Reply::Print(text) = rcon(&mut sv, "pw serverinfo", later) else {
        panic!();
    };
    assert!(text.contains("sv_hostname         vcod cod2\n"), "{text}");
    rcon(
        &mut sv,
        "pw sv_hostname renamed",
        later + Duration::from_secs(1),
    );
    sv.tick_frames(later + Duration::from_secs(2), 1);
    assert_eq!(
        vcod_common::net::info_value_for_key(sv.configstring(0), "sv_hostname"),
        Some("renamed")
    );
}

/// cod2-protocol.md 3.4.2.
#[test]
fn cod2_console_replies_read_as_retail() {
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(None).unwrap();
    let exec = |sv: &mut Cod2Server, line: &str| {
        let mut out = crate::rcon::Redirect::default();
        sv.exec(line, &mut out);
        out.finish().join("")
    };
    let info = exec(&mut sv, "serverinfo");
    assert!(info.starts_with("print\nServer info settings:\n"), "{info}");
    assert!(
        info.contains("gamename            Call of Duty 2\n"),
        "{info}"
    );
    assert!(info.contains("shortversion        1.3\n"), "{info}");
    for (line, reply) in [
        ("clientkick x", "Bad slot number: x\n"),
        ("clientkick 9", "Bad client slot: 9\n"),
        ("clientkick 2", "Client 2 is not active\n"),
        ("kick nobody", "Player nobody is not on the server\n"),
        (
            "onlykick",
            "Usage: onlykick <player name>\nonlykick all = kick everyone\n",
        ),
        ("dumpuser", "Usage: info <userid>\n"),
        (
            "map mp_nonexist",
            "Can't find map maps/mp/mp_nonexist.d3dbsp\n",
        ),
        ("map", "Usage: map <mapname>\n"),
        ("devmap", "Usage: devmap <mapname>\n"),
        ("tell 0", "Usage: tell <client number> <text>\n"),
        ("set sv_hostname", "USAGE: set <variable> <value>\n"),
        ("seta sv_hostname", "USAGE: seta <variable> <value>\n"),
        ("say \"hi all\"", ""),
        // The registered spelling, live (cod2-protocol.md 15.4.1.2).
        ("set fs_homepath /", "fs_homepath is write protected.\n"),
        ("set FS_BASEPATH /", "fs_basepath is write protected.\n"),
        ("seta fs_game ../x", "fs_game is write protected.\n"),
        (
            "set sv_fps 30",
            "sv_fps has no effect: the server always runs 20 frames a second\n",
        ),
        // Live, cod2-protocol.md 17.9.
        ("set vt 1", ""),
        ("vt 5 6", ""),
        (
            "vt",
            "\"vt\" is: \"5 6^7\" default: \"1^7\"\n  Domain is any text\n",
        ),
        ("reset vt", ""),
        (
            "togglep vt",
            "'toggle' with no arguments makes no sense for dvar 'vt'\n",
        ),
        ("togglep vt 1 2 4", "vt toggled to 2\n"),
        ("togglep vt a b", "vt toggled to a\n"),
        ("togglep vt A b", "vt toggled to b\n"),
        ("togglep sv_maxPing", "sv_maxPing toggled to 1\n"),
        ("set sv_maxPing 120", ""),
        ("togglep sv_maxPing", "sv_maxPing toggled to 0\n"),
        ("dvar_float vf 1 0.5 2", ""),
        ("togglep vf", "vf toggled to 0.5\n"),
        ("togglep vf", "vf toggled to 2\n"),
        ("togglep g_antilag", "g_antilag toggled to 0\n"),
        (
            "togglep dedicated",
            "dedicated is read only.\ndedicated toggled to 1\n",
        ),
        ("toggle nodvar", "toggle failed: dvar 'nodvar' not found.\n"),
        (
            "TogglE",
            "USAGE: TogglE <variable> <optional value sequence>\n",
        ),
        ("reset", "USAGE: reset <variable>\n"),
        ("reset nodvar", ""),
        ("reset version", "version is read only.\n"),
        ("setu", "USAGE: setu <variable> <value>\n"),
        ("setfromdvar vq vt", ""),
        ("setfromdvar vq nodvar", "dvar 'nodvar' doesn't exist\n"),
        ("dvar_bool", "USAGE: dvar_bool <name> <default>\n"),
        ("vstr nodvar", "nodvar doesn't exist\n"),
        ("vstr sv_maxping", "sv_maxPing is not a string-based dvar\n"),
        ("exec", "exec <filename> : execute a script file\n"),
        ("exec nothere", "couldn't exec nothere\n"),
    ] {
        assert_eq!(exec(&mut sv, line), format!("print\n{reply}"), "{line}");
    }
    assert_eq!(sv.cvar("fs_homepath"), "");
    assert_eq!(sv.cvar("fs_game"), "");
    assert_eq!(sv.cvar("sv_fps"), "20");
    connect(&mut sv, now);
    // `lastmsg` on the server's clock, however little wall time passed.
    sv.core.clients[0].as_mut().unwrap().link.last_packet_ms = sv.core.sv_time_ms - 4321;
    let status = exec(&mut sv, "status");
    let row = status.lines().nth(4).unwrap_or_default();
    assert!(
        row.starts_with("  0     0 CNCT      0 vcodsp\u{f6}c^7           4321 "),
        "{row:?}"
    );
    assert!(
        row.ends_with(" 127.0.0.1:28961        4660 99999"),
        "{row:?}"
    );
    let user = exec(&mut sv, "dumpuser \"vcodsp\u{f6}c\"");
    assert!(
        user.starts_with(
            "print\nuserinfo\n--------\nname                vcodsp\u{f6}c\nrate                25000\n"
        ),
        "{user}"
    );
    assert_eq!(
        exec(&mut sv, "clientkick 0"),
        "print\n0:vcodsp\u{f6}c EXE_PLAYERKICKED\n"
    );
    assert_eq!(sv.client_count(), 0);
}

/// One joining player: its address, its client and what it saw of the
/// other player.
struct Player {
    addr: SocketAddr,
    cl: Client,
    team: &'static str,
    asked_team: bool,
    parse_errors: usize,
    /// The other player's body: snapshots carrying it, and the origins it
    /// stood at.
    seen: usize,
    other_origins: Vec<Vec3>,
    /// Each snapshot's own `legsAnim`, `torsoAnim`, `legsTimer`,
    /// `torsoTimer`, `groundEntityNum`, and the other's body's `legsAnim`
    /// and `torsoAnim` when it carried it.
    anims: Vec<([i32; 5], Option<[i32; 2]>)>,
    /// The `b` scoreboards and the `h` chat lines that arrived.
    boards: Vec<String>,
    chat: Vec<String>,
}

/// The weapon menu's answer (`examples/spectate.rs`'s): the class's rifle.
fn weapon_reply(cl: &Client, text: &str) -> Option<String> {
    let n: u16 = text.strip_prefix("t ")?.trim().parse().ok()?;
    let menu = cl.parser.gamestate.as_ref()?.configstring(1246 + n);
    let weapon = match menu.strip_prefix("weapon_")? {
        "german" => "kar98k_mp",
        "british" => "enfield_mp",
        "american" => "m1garand_mp",
        "russian" => "mosin_nagant_mp",
        _ => return None,
    };
    Some(format!("mr {} {n} {weapon}", cl.server_id()))
}

/// 30 s with no script thread dead and every message parsed.
#[test]
fn two_cod2_players_join_spawn_and_see_each_other_on_mp_toujane() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let mut now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.set_cvar("developer", "1");
    sv.load(Some(fs.clone())).unwrap();
    assert!(!sv.game.baselines.is_empty(), "no baselines");
    let mut players: Vec<Player> = [("allies", 28961u16), ("axis", 28962)]
        .into_iter()
        .enumerate()
        .map(|(i, (team, port))| {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            sv.handle_packet(addr, &oob::getchallenge(None), now);
            let out = sv.take_outgoing();
            let Reply::Challenge(c) = oob::parse_reply(oob::payload(&out[0].1).unwrap()) else {
                panic!("no challenge");
            };
            let qport = 4660 + i as u16;
            let ui = format!("\\name\\p{i}\\rate\\25000\\snaps\\20\\cl_punkbuster\\0");
            sv.handle_packet(addr, &oob::connect(&ui, c, qport), now);
            sv.take_outgoing();
            Player {
                addr,
                cl: Client::new(qport, c),
                team,
                asked_team: false,
                parse_errors: 0,
                seen: 0,
                other_origins: Vec::new(),
                anims: Vec::new(),
                boards: Vec::new(),
                chat: Vec::new(),
            }
        })
        .collect();
    for frame in 0..40 * 20 {
        // Late on, player 0 asks for the board and player 1 talks.
        if frame == 700 {
            players[0].cl.add_reliable("score");
            players[1].cl.add_reliable("say hello there");
        }
        for p in players.iter_mut() {
            let pkt = if p.cl.parser.gamestate.is_some() {
                let base = p.cl.parser.snapshot().map_or(0, |s| s.server_time.raw());
                let mut cmd: UserCmd2 = p.cl.idle_cmd(base + FRAME_MS);
                // Ten seconds to join, then run, turning slowly.
                if frame > 200 {
                    cmd.forward_move = 127;
                    cmd.angles[1] = (cmd.angles[1] + 150) & 0xffff;
                }
                p.cl.build_packets(&[cmd]).unwrap().concat()
            } else {
                p.cl.build_packets(&[]).unwrap().concat()
            };
            sv.handle_packet(p.addr, &pkt, now);
        }
        now += Duration::from_millis(FRAME_MS as u64);
        sv.tick_frames(now, 1);
        for (to, pkt) in sv.take_outgoing() {
            let me = players.iter().position(|p| p.addr == to).unwrap();
            let p = &mut players[me];
            let parsed = match p.cl.receive(&pkt) {
                Ok(Some(parsed)) => parsed,
                Ok(None) => continue,
                Err(e) => {
                    eprintln!("player {me}: parse error: {e:#}");
                    p.parse_errors += 1;
                    continue;
                }
            };
            if parsed.gamestate {
                let gs = p.cl.parser.gamestate.as_ref().unwrap();
                let si = gs.configstring(1).to_string();
                fs.clear_references();
                fs.touch("maps/mp/mp_toujane.d3dbsp");
                let cp = vcod_cod2::net::pure::pure_command(&fs, gs.checksum_feed, &si);
                p.cl.add_reliable(&cp);
            }
            for (_, text) in &parsed.commands {
                let text_s = latin1(text);
                if text_s.starts_with("b ") {
                    p.boards.push(text_s.clone());
                } else if text_s.starts_with("h ") {
                    p.chat.push(text_s.clone());
                }
                if let Some(reply) = weapon_reply(&p.cl, &latin1(text)) {
                    p.cl.add_reliable(&reply);
                }
            }
            if parsed.snapshot.is_some() && !p.asked_team {
                p.asked_team = true;
                let gs = p.cl.parser.gamestate.as_ref().unwrap();
                let menu = (0..32)
                    .find(|&i| gs.configstring(1246 + i).starts_with("team_"))
                    .expect("a team menu");
                let mr = format!("mr {} {menu} {}", p.cl.server_id(), p.team);
                p.cl.add_reliable(&mr);
            }
            if let Some(snap) = p.cl.parser.snapshot() {
                let other = 1 - me as u32;
                let body = snap.entities.iter().find(|e| e.number == other);
                if let Some(e) = body {
                    assert_eq!(e.i32("eType"), 1, "player {me} sees {other} as {e:?}");
                    p.seen += 1;
                    p.other_origins.push(Vec3::from_array(e.origin()));
                }
                if parsed.snapshot.is_some() {
                    let w = |n: &str| snap.ps.i32(n);
                    p.anims.push((
                        [
                            w("legsAnim"),
                            w("torsoAnim"),
                            w("legsTimer"),
                            w("torsoTimer"),
                            w("groundEntityNum"),
                        ],
                        body.map(|e| [e.i32("legsAnim"), e.i32("torsoAnim")]),
                    ));
                }
            }
        }
    }
    let game = sv.game.level.as_ref().unwrap();
    for (i, p) in players.iter().enumerate() {
        let snap = p.cl.parser.snapshot().unwrap();
        assert_eq!(p.parse_errors, 0, "player {i}");
        assert_eq!(snap.ps.i32("pm_type"), 0, "player {i} never spawned");
        assert_eq!(snap.ps.i32("clientNum"), i as i32);
        assert!(game.playing(i));
        // The loadout and the health the script gave, and the HUD it built.
        assert_ne!(snap.ps.i32("weapon"), 0, "player {i}");
        assert_eq!(snap.ps.stats[0], 100, "player {i}");
        assert!(
            snap.ps
                .hud_current
                .iter()
                .any(|h| h.iter().any(|&w| w != 0))
        );
        let moved = p
            .other_origins
            .iter()
            .map(|o| o.distance(p.other_origins[0]))
            .fold(0.0, f32::max);
        eprintln!(
            "player {i}: {} snapshots carried the other, which moved {moved:.0} units",
            p.seen
        );
        assert!(
            p.seen > 20,
            "player {i} saw the other in {} snapshots",
            p.seen
        );
        assert!(moved > 64.0, "player {i} saw the other move {moved} units");
        check_walker_anims(i, &p.anims);
    }
    // `b <rows> <axis> <allies>`, then client, score, ping, deaths and status
    // icon a row.
    assert_eq!(players[0].boards.len(), 1, "{:?}", players[0].boards);
    assert!(players[1].boards.is_empty());
    let b: Vec<i32> = players[0].boards[0]
        .split_whitespace()
        .skip(1)
        .map(|w| w.parse().unwrap())
        .collect();
    assert_eq!(b.len(), 3 + 2 * 5, "{:?}", players[0].boards[0]);
    assert_eq!(&b[..3], &[2, 0, 0]);
    for (row, slot) in b[3..].chunks(5).zip(0..) {
        assert_eq!(row[0], slot);
        assert_eq!((row[1], row[3], row[4]), (0, 0, 0), "{row:?}");
        assert!((0..999).contains(&row[2]), "ping {row:?}");
    }
    // `say` reaches both clients, the speaker too.
    for p in &players {
        assert_eq!(p.chat.len(), 1, "{:?}", p.chat);
        assert!(p.chat[0].contains("p1^7: ^7hello there"), "{:?}", p.chat);
    }
    let aborts = game.rt.aborts();
    assert!(aborts.is_empty(), "{}", aborts.join("\n"));
}

/// The legs anims retail's walker plays with no event timer running (the run,
/// the idle, and both unarmed), off `fixtures/cod2/walker-anims.txt`, toggles
/// masked.
fn retail_walker_legs() -> std::collections::BTreeSet<i32> {
    let text = include_str!("../../tests/fixtures/cod2/walker-anims.txt");
    let rows: Vec<[i32; 4]> = text
        .lines()
        .filter_map(|l| l.strip_prefix("w a "))
        .map(|l| {
            let n: Vec<i32> = l
                .split_whitespace()
                .skip(2)
                .map(|t| t.parse().unwrap())
                .collect();
            [n[0], n[1], n[2], n[3]]
        })
        .collect();
    let timed: std::collections::BTreeSet<i32> = rows
        .iter()
        .filter(|r| r[2] != 0)
        .map(|r| r[0] & !ANIM_TOGGLE)
        .collect();
    rows.iter()
        .map(|r| r[0] & !ANIM_TOGGLE)
        .filter(|l| *l != 0 && !timed.contains(l))
        .collect()
}

const ANIM_TOGGLE: i32 = vcod_cod2::pmove::anim::ANIM_TOGGLEBIT;

/// A running, turning player's anims on our wire against retail's walker
/// (cod2-player-anims.md 9): the toggle flips only with the anim or under an
/// event, and the other client's view of the body carries the same words.
fn check_walker_anims(player: usize, anims: &[([i32; 5], Option<[i32; 2]>)]) {
    let retail = retail_walker_legs();
    assert_eq!(
        retail,
        [127, 136, 138, 153].into(),
        "retail's continuous legs: the run, the unarmed run and idle \
         (`playerAnimType none` before the rifle is up), the idle"
    );
    let mut ran = false;
    for (k, &([legs, torso, lt, tt, ground], _)) in anims.iter().enumerate() {
        if legs == 0 {
            continue;
        }
        // In the air the takeoff holds the legs past its timer.
        if lt == 0 && tt == 0 && ground != 1023 {
            assert!(
                retail.contains(&(legs & !ANIM_TOGGLE)),
                "player {player} snapshot {k}: legs {legs} is not one of retail's {retail:?}"
            );
            assert_eq!(torso & !ANIM_TOGGLE, 0, "player {player} snapshot {k}");
        }
        ran |= legs & !ANIM_TOGGLE == 127;
        if let Some(&([prev, ..], _)) = k.checked_sub(1).map(|j| &anims[j])
            && prev != 0
            && (prev ^ legs) == ANIM_TOGGLE
        {
            assert!(
                lt > 0,
                "player {player} snapshot {k}: legs {prev} -> {legs} with no event"
            );
        }
    }
    assert!(ran, "player {player} never ran");
    // Each body as the other client saw it, against that client's own
    // snapshot words: the same set of legs anims.
    let seen: std::collections::BTreeSet<i32> = anims
        .iter()
        .filter_map(|(_, b)| b.map(|[l, _]| l))
        .collect();
    assert!(
        !seen.is_empty() && !seen.contains(&0),
        "player {player} saw {seen:?}"
    );
}

/// Retail on mp_toujane with one spectator; recipe in
/// `crates/server/tests/fixtures/README.md`.
const MAPFX_FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/cod2-mp_toujane-mapfx.bin");

/// The parser after every server message of a spectator capture.
fn replay_capture(bytes: &[u8]) -> vcod_cod2::net::Parser {
    use vcod_cod2::net::capture::{Capture, Dir};
    use vcod_common::net::huffman::Huffman;
    use vcod_common::net::netchan::{Netchan, NetchanParams};
    let cap = Capture::decode(bytes).unwrap();
    let huff = Huffman::new();
    let mut challenge = None;
    let mut nc: Option<Netchan> = None;
    let mut parser = vcod_cod2::net::Parser::new();
    // The client's reliable commands, which key the server's messages.
    let mut commands = vec![Vec::new(); MAX_RELIABLE_COMMANDS];
    for (dir, p) in &cap.packets {
        if let Some(pl) = oob::payload(p) {
            match (dir, oob::parse_reply(pl)) {
                (Dir::FromServer, Reply::Challenge(c)) => challenge = Some(c),
                (Dir::ToServer, _) => {
                    let text = latin1(pl);
                    let qport = text
                        .strip_prefix("connect \"")
                        .and_then(|ui| oob::info_value_for_key(ui.trim_end_matches('"'), "qport"));
                    if let Some(q) = qport {
                        nc = Some(Netchan::with_params(
                            q.parse().unwrap(),
                            challenge.unwrap(),
                            NetchanParams::COD2,
                        ));
                    }
                }
                _ => {}
            }
            continue;
        }
        if *dir == Dir::ToServer {
            // `SV_Netchan_Decode`: the server's command at the ack keys
            // the block; the client commands lead it.
            let challenge = nc.as_ref().unwrap().challenge;
            let msg_ack = i32::from_le_bytes(p[7..11].try_into().unwrap());
            let rel_ack = i32::from_le_bytes(p[11..15].try_into().unwrap());
            let key = parser.server_command(rel_ack).to_vec();
            let mut block = p[15..].to_vec();
            vcod_common::net::netchan::scramble_client_ops(
                (challenge ^ i32::from(p[6]) ^ msg_ack) as u8,
                &key,
                &mut block,
            );
            let mut r = MsgReader::from_plain(huff.decompress_block(&block));
            while r.read_bits(CLC_BITS) == Clc::ClientCommand as i32 {
                let seq = r.read_long();
                commands[seq as usize % MAX_RELIABLE_COMMANDS] = r.read_string_bytes();
            }
            continue;
        }
        if *dir == Dir::FromServer {
            let nc = nc.as_mut().unwrap();
            let Some((seq, mut body)) = nc.frame(p).unwrap() else {
                continue;
            };
            let ack = i32::from_le_bytes(body[0..4].try_into().unwrap());
            let key = commands[ack as usize % MAX_RELIABLE_COMMANDS].clone();
            nc.decode(seq, &key, &mut body);
            let plain = huff.decompress_block(&body[4..]);
            parser.parse(seq as i32, &plain).unwrap();
        }
    }
    parser
}

/// Every `ET_FX` entity's state but its number, in entity-number order.
fn looped_fx(ents: &[vcod_cod2::net::delta::EntityState2]) -> Vec<Vec<u32>> {
    let mut fx: Vec<_> = ents
        .iter()
        .filter(|e| e.i32("eType") == vcod_cod2::net::events::ET_FX)
        .collect();
    fx.sort_by_key(|e| e.number);
    fx.iter().map(|e| e.f.to_vec()).collect()
}

/// The four `loadFx` paths at configstrings 847..850 and the nineteen `loopfx` `ET_FX`
/// entities, `scale` the effect id. vcod numbers every map entity lower.
#[test]
fn mp_toujane_ambient_fx_match_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let retail = replay_capture(MAPFX_FIXTURE);
    let rgs = retail.gamestate.as_ref().unwrap();
    let rsnap = retail.snapshot().unwrap();

    let fs = Rc::new(fs);
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(Some(fs.clone())).unwrap();
    let mut cl = connect(&mut sv, now);
    let seen = run(&mut sv, &mut cl, Some(&fs), 3);
    assert_eq!(seen.parse_errors, 0, "{seen:?}");
    let gs = cl.parser.gamestate.as_ref().unwrap();

    let (first, last) = PROTOCOL_118
        .cs
        .bounds(vcod_common::net::protocol::CsRange::Effect);
    for i in first - 1..=last {
        assert_eq!(
            gs.configstring(i as u16),
            rgs.configstring(i as u16),
            "cs {i}"
        );
    }
    assert_eq!(rgs.configstring(850), "fx/smoke/smoke_plumeBG_toujane.efx");

    let want = looped_fx(&rsnap.entities);
    assert_eq!(want.len(), 19);
    assert_eq!(looped_fx(&cl.parser.snapshot().unwrap().entities), want);
    let bases = |gs: &Gamestate2| -> Vec<_> { gs.baselines.values().cloned().collect() };
    assert_eq!(looped_fx(&bases(gs)), looped_fx(&bases(rgs)));
    assert_eq!(looped_fx(&bases(rgs)), want);
}

/// A recording off retail's server (cod2-protocol.md 14): `playFx` at 0, 200 and 300 ms, the three
/// frames before the baselines.
#[test]
fn an_effect_played_in_the_load_is_a_baseline_as_on_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut cfg = cfg("mp_toujane");
    cfg.gametype_script = Some((
        "maps/mp/gametypes/dm".into(),
        "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
         level.fx = loadfx(\"fx/dust/dust_wind_brown.efx\"); thread play(); }\n\
         play() { for (i = 0; i < 9; i++) { playfx(level.fx, (100 * i, 200, 300)); wait 0.05; } }"
            .into(),
    ));
    let mut sv = Cod2Server::new(cfg, 7, Instant::now());
    sv.load(Some(Rc::new(fs))).unwrap();
    let [x, y, _] = es!(3 "pos.trBase");
    let (etype, parm) = (es!("eType"), es!("eventParm"));
    let played: Vec<_> = (sv.game.baselines.values())
        .filter(|e| f32::from_bits(e.f[y]) == 200.0)
        .map(|e| (f32::from_bits(e.f[x]), e.f[etype], e.f[parm]))
        .collect();
    assert_eq!(played, [(0.0, 204, 1), (100.0, 204, 1), (200.0, 204, 1)]);
}

/// cod2-protocol.md 16.5: active and sending nothing, ping 999 in `status`. `start` has `level` as
/// `self` (cod11-gsc-language.md 9.1.2).
#[test]
fn a_cod2_test_client_joins_and_thinks_on_random_cmds() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut cfg = cfg("mp_toujane");
    cfg.gametype_script = Some((
        "maps/mp/gametypes/dm".into(),
        "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
         level.callbackStartGameType = ::start; \
         level.callbackPlayerConnect = ::connect; \
         level.callbackPlayerDisconnect = ::nop; }\n\
         start() { self thread add(); }\n\
         add() { wait 4; level.bot = addTestClient(); \
         level.botnum = level.bot getEntityNumber(); }\n\
         connect() { iprintln(\"c15\"); self.sessionstate = \"spectator\"; \
         self spawn((0, 0, 0), (0, 0, 0)); }\n\
         nop() {}\n"
            .into(),
    ));
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg, 7, now);
    sv.load(Some(Rc::new(fs))).unwrap();
    sv.tick_frames(now, 100);
    let slot = {
        let game = sv.game.level.as_mut().unwrap();
        game.rt.level_field_str("botnum")
    };
    assert_eq!(slot, "0");
    let c = sv.core.clients[0].as_ref().expect("an engine client");
    assert!(c.extra.test && c.bot && c.state == State::Active);
    // Nothing is queued for it, or its unacked ring would overflow.
    assert_eq!(c.link.netchan.reliable_sequence, 0);
    let origin = |sv: &Cod2Server| {
        sv.game.level.as_ref().unwrap().players[0]
            .as_ref()
            .unwrap()
            .ps
            .origin
    };
    let before = origin(&sv);
    // One cmd a `SV_Frame`, however many frames it owes.
    for _ in 0..60 {
        sv.tick_frames(now, 1);
    }
    assert_ne!(origin(&sv), before, "the random cmds fly the spectator");
    let mut out = crate::rcon::Redirect::default();
    sv.exec("status", &mut out);
    let status = out.finish().join("");
    let row = status.lines().find(|l| l.contains("bot0")).expect(&status);
    assert!(
        row.contains(" 999 ") && row.contains("00000000.000000000000:0"),
        "{row}"
    );
    // `botport` is the engine's: the next level's test client is `bot1`.
    sv.map_command("mp_toujane", false, &mut Default::default())
        .unwrap();
    sv.tick_frames(now, 100);
    let mut out = crate::rcon::Redirect::default();
    sv.exec("status", &mut out);
    let status = out.finish().join("");
    assert!(status.contains("bot1^7"), "{status}");
}

/// Off the home path's `main/` and nowhere above it; the output is the
/// reply's, but what a `wait` holds back runs in the next frame. Two configs
/// that run each other end (cod2-protocol.md 17.9).
#[test]
fn cod2_exec_runs_a_config_of_the_game_folders() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir_all(home.join("main/sub")).unwrap();
    for (name, text) in [
        ("out.cfg", "set esc 1\n"),
        ("home/out.cfg", "set esc 1\n"),
        ("home/main/sub/a.cfg", "set va \"1\nkick nobody\nvstr vb\n"),
        ("home/main/held.cfg", "set w1 1\nwait\nset w2 1\n"),
        ("home/main/ping.cfg", "exec pong\nset ran 1\n"),
        ("home/main/pong.cfg", "vstr again\n"),
    ] {
        std::fs::write(root.path().join(name), text).unwrap();
    }
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, Instant::now());
    sv.set_cvar("fs_homepath", &home.display().to_string());
    let rcon = |sv: &mut Cod2Server, line: &str| {
        let mut out = crate::rcon::Redirect::default();
        sv.run_line(line, &mut out);
        out.finish().join("").replace("print\n", "")
    };
    rcon(&mut sv, "set vb \"set vc 2; set vd 3\"");
    assert_eq!(
        rcon(&mut sv, "exec sub/a"),
        "execing sub/a.cfg\nPlayer nobody is not on the server\n"
    );
    assert_eq!(["va", "vc", "vd"].map(|d| sv.cvar(d)), ["1", "2", "3"]);
    let abs = root.path().join("out.cfg").display().to_string();
    for name in [
        "../out.cfg",
        "../../out",
        "sub\\..\\..\\out.cfg",
        &abs,
        "C:out.cfg",
    ] {
        assert_eq!(
            rcon(&mut sv, &format!("exec {name}")),
            format!("couldn't exec {name}\n")
        );
    }
    assert_eq!(sv.cvar("esc"), "");
    rcon(&mut sv, "exec held");
    assert_eq!((sv.cvar("w1"), sv.cvar("w2")), ("1", ""));
    sv.drain_console();
    assert_eq!(sv.cvar("w2"), "1");
    rcon(&mut sv, "set again \"exec ping\"");
    let text = rcon(&mut sv, "exec ping");
    assert_eq!(text.matches("execing").count(), 43, "{text}");
    assert_eq!(text.matches("skipped").count(), 1, "{text}");
    assert_eq!(sv.cvar("ran"), "1");
}

/// cod2-protocol.md 14.1 (0x80969b0).
#[test]
fn a_cod2_frame_runs_in_retails_order() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(Some(Rc::new(fs))).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("order.trace");
    crate::tick_trace::install(&path).unwrap();
    sv.tick_frames(now, 2);
    crate::tick_trace::finish().unwrap();
    let trace = std::fs::read_to_string(&path).unwrap();
    let steps: Vec<&str> = trace
        .lines()
        .filter_map(|l| {
            [
                "SV_SetConfigstring",
                "SV_BotFrame",
                "SV_CalcPings",
                "G_RunFrame time",
                "CheckVote",
                "SV_CheckTimeouts",
                "SV_SendClientMessages",
                "SV_MasterHeartbeat",
            ]
            .into_iter()
            .find(|s| l.starts_with(s))
        })
        .collect();
    assert_eq!(
        steps,
        [
            "SV_SetConfigstring",
            "SV_BotFrame",
            "SV_CalcPings",
            "G_RunFrame time",
            "CheckVote",
            "G_RunFrame time",
            "CheckVote",
            "SV_CheckTimeouts",
            "SV_SendClientMessages",
            "SV_MasterHeartbeat",
        ],
        "{trace}"
    );
}

/// cod11-map-cycle.md 9: a restart closes with `ShutdownGame:` too, CoD2 has no
/// `RestartGame:`.
#[test]
fn a_cod2_server_writes_games_mp_log() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.set_cvar("fs_homepath", &home.display().to_string());
    sv.load(Some(Rc::new(fs))).unwrap();
    for line in ["map_restart", "map mp_carentan", "quit"] {
        sv.tick_frames(now, 1);
        sv.push_console(line);
        sv.drain_console();
    }
    let text = std::fs::read_to_string(home.join("main/games_mp.log")).unwrap();
    let sep = "-".repeat(60);
    let lines: Vec<&str> = text
        .lines()
        .map(|l| {
            let rest = &l[7..];
            rest.split_once(" \\").map_or(rest, |(w, _)| w)
        })
        .collect();
    let mut want = Vec::new();
    for _ in 0..3 {
        want.extend([sep.as_str(), "InitGame:", "ShutdownGame:", &sep]);
    }
    assert_eq!(lines, want, "{text}");
}

#[test]
fn a_cod2_map_that_does_not_load_keeps_the_level() {
    let Some(mut fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let whole = fs.read("maps/mp/mp_toujane.d3dbsp").unwrap();
    let mut broken = whole.clone();
    broken.truncate(broken.len() / 2);
    fs.overlay("maps/mp/mp_broken.d3dbsp", broken);
    fs.overlay("maps/mp/mp_broken.gsc", b"main() {}".to_vec());
    // One more `misc_model`, flat on z, in an entity lump at the end of the file.
    let dir = 8 + 8 * vcod_cod2::d3dbsp::lump::ENTITIES;
    let word = |at: usize| u32::from_le_bytes(whole[at..at + 4].try_into().unwrap()) as usize;
    let ents = &whole[word(dir + 4)..][..word(dir)];
    let mut flat = whole.clone();
    flat.extend(ents.strip_suffix(b"\0").unwrap_or(ents));
    flat.extend(
        b"{\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/a\"\n\"modelscale_vec\" \"1 1 0\"\n}\n\0",
    );
    let len = (flat.len() - whole.len()) as u32;
    flat[dir..dir + 4].copy_from_slice(&len.to_le_bytes());
    flat[dir + 4..dir + 8].copy_from_slice(&(whole.len() as u32).to_le_bytes());
    fs.overlay("maps/mp/mp_flat.d3dbsp", flat);
    fs.overlay("maps/mp/mp_flat.gsc", b"main() {}".to_vec());
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(Some(Rc::new(fs))).unwrap();
    let id = sv.game.server_id;
    let mut said = crate::rcon::Redirect::default();
    for map in ["mp_broken", "mp_flat"] {
        sv.exec(&format!("map {map}"), &mut said);
        assert!(sv.core.fatal.is_none() && sv.game.level.is_some(), "{map}");
        assert_eq!(
            (sv.game.cfg.map.as_str(), sv.game.server_id),
            ("mp_toujane", id),
            "{map}"
        );
    }
    let said = said.finish().concat();
    assert!(
        said.contains("Static model [a] has z scale of 0.0"),
        "{said}"
    );
    sv.push_console("map mp_carentan");
    sv.drain_console();
    assert_eq!(sv.game.cfg.map, "mp_carentan");
}

/// One scoreboard for however many `score `s, and one `say` a flood window from
/// a client yet to move.
#[test]
fn a_cod2_command_flood_runs_a_command_a_frame() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let tmp = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.set_cvar("fs_homepath", &tmp.path().display().to_string());
    sv.load(Some(fs.clone())).unwrap();
    let mut cl = connect(&mut sv, now);
    run(&mut sv, &mut cl, Some(&fs), 2);
    let flood = |sv: &mut Cod2Server, text: &str| {
        for _ in 0..1000 {
            let seq = sv.core.clients[0]
                .as_ref()
                .unwrap()
                .link
                .last_client_command
                + 1;
            assert!(sv.client_command(0, seq, text.into(), false));
        }
    };
    let built = crate::game::scoreboard::built;
    let before = built();
    flood(&mut sv, "score ");
    assert_eq!(built() - before, 1);
    let c = sv.core.clients[0].as_mut().unwrap();
    assert_eq!(c.state, State::Active);
    c.state = State::Primed;
    flood(&mut sv, "say x");
    sv.push_console("quit");
    sv.drain_console();
    let log = std::fs::read(tmp.path().join("main/games_mp.log")).unwrap();
    let log = latin1(&log);
    assert_eq!(log.matches("say;").count(), 1, "{log}");
}

/// `ClientEndFrame`'s 0x80f72f8 (cod2-player-anims.md 1): every snapshot that
/// carries the flag hangs it off `j_spine4`.
#[test]
fn a_cod2_attachments_tag_reaches_the_client_before_its_snapshot() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut cfg = cfg("mp_toujane");
    cfg.gametype_script = Some((
        "maps/mp/gametypes/dm".into(),
        "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
         level.callbackStartGameType = ::start; \
         level.callbackPlayerConnect = ::connect; \
         level.callbackPlayerDisconnect = ::nop; \
         level.callbackPlayerDamage = ::nop; level.callbackPlayerKilled = ::nop; }\n\
         start() { precacheModel(\"xmodel/playerbody_german_africa01\"); \
         precacheModel(\"xmodel/prop_flag_american_carry\"); }\n\
         connect() { self.sessionstate = \"playing\"; \
         self spawn((0, 0, 0), (0, 0, 0)); \
         self setModel(\"xmodel/playerbody_german_africa01\"); \
         wait 2; self attach(\"xmodel/prop_flag_american_carry\", \"J_Spine4\", true); }\n\
         nop() {}\n"
            .into(),
    ));
    let mut now = Instant::now();
    let mut sv = Cod2Server::new(cfg, 7, now);
    sv.set_cvar("developer", "1");
    let fs = Rc::new(fs);
    sv.load(Some(fs.clone())).unwrap();
    let mut cl = connect(&mut sv, now);
    let mut view = vcod_cod2::net::NetView::default();
    let mut carried = 0;
    for _ in 0..6 * 20 {
        let pkt = if cl.parser.gamestate.is_some() {
            let base = cl.parser.snapshot().map_or(0, |s| s.server_time.raw());
            cl.build_packets(&[cl.idle_cmd(base + FRAME_MS)])
                .unwrap()
                .concat()
        } else {
            cl.build_packets(&[]).unwrap().concat()
        };
        sv.handle_packet(addr(), &pkt, now);
        now += Duration::from_millis(FRAME_MS as u64);
        sv.tick_frames(now, 1);
        for (_, p) in sv.take_outgoing() {
            let Some(parsed) = cl.receive(&p).unwrap() else {
                continue;
            };
            if parsed.gamestate {
                let gs = cl.parser.gamestate.as_ref().unwrap();
                let si = gs.configstring(1).to_string();
                fs.clear_references();
                fs.touch("maps/mp/mp_toujane.d3dbsp");
                let cp = vcod_cod2::net::pure::pure_command(&fs, gs.checksum_feed, &si);
                cl.add_reliable(&cp);
            }
            view.update(&cl.parser, &parsed);
            if parsed.snapshot.is_none() {
                continue;
            }
            let snap = view.snap.as_ref().unwrap();
            let Some(c) = snap.clients.iter().find(|c| c.number == 0) else {
                continue;
            };
            let cs = &view.configstrings;
            let Some(ch) =
                vcod_cod2::player::Character::from_client_state(c, |i| Some(cs.get(i.into())))
            else {
                continue;
            };
            if let Some((_, tag)) = ch.attachments.iter().find(|(m, _)| m.ends_with("_carry")) {
                assert_eq!(
                    tag.as_deref(),
                    Some("j_spine4"),
                    "snapshot {}",
                    snap.message_num
                );
                carried += 1;
            }
        }
    }
    assert!(carried > 20, "{carried} snapshots carried the flag");
    let aborts = sv.game.level.as_ref().unwrap().rt.aborts();
    assert!(aborts.is_empty(), "{}", aborts.join("\n"));
}

/// 300 ms of frame time (cod2-protocol.md 15.7), however long the server took
/// to start.
#[test]
fn a_cod2_broadcast_stamp_expires_on_the_frame_clock() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut cfg = cfg("mp_toujane");
    cfg.gametype_script = Some((
        "maps/mp/gametypes/dm".into(),
        "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
         level.callbackStartGameType = ::start; }\n\
         start() { level.o = spawn(\"script_origin\", (0, 0, 0)); \
         level.onum = level.o getEntityNumber(); }\n"
            .into(),
    ));
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg, 7, now);
    sv.load(Some(Rc::new(fs))).unwrap();
    sv.tick_frames(now, 2);
    // A slow start: the wall clock is a minute ahead of the frame clock.
    sv.game.start = now - Duration::from_secs(60);
    let level = sv.game.level.as_mut().unwrap();
    let n: u32 = level.rt.level_field_str("onum").parse().unwrap();
    let id = level.rt.host.ents.handle(n).unwrap();
    let stamp = level.rt.host.level_time_ms + 300;
    level.rt.host.ents.get_mut(id).unwrap().broadcast_time = stamp;
    for _ in 0..6 {
        assert!(
            sv.world_entities().contains_key(&n),
            "at {}",
            sv.core.sv_time_ms
        );
        sv.tick_frames(now, 1);
    }
    assert_eq!(sv.core.sv_time_ms, stamp);
    assert!(sv.world_entities().contains_key(&n));
    sv.tick_frames(now, 1);
    assert!(!sv.world_entities().contains_key(&n));
}

/// With only bots connected none are kept, and a passed broadcast stamp still
/// clears.
#[test]
fn a_cod2_archive_keeps_entities_once_a_client_is_there() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(Some(Rc::new(fs))).unwrap();
    let level = sv.game.level.as_mut().unwrap();
    level.rt.host.archive_on = true;
    let (id, _) = level.rt.host.ents.iter_inuse().next().unwrap();
    level.rt.host.ents.get_mut(id).unwrap().broadcast_time = 1;
    let archived = |sv: &mut Cod2Server| {
        sv.tick_frames(now, 1);
        let archive = &sv.game.level.as_ref().unwrap().archive;
        let f = archive
            .frame(archive.lookup(&mut 50, false).unwrap())
            .unwrap();
        f.entities.len()
    };
    assert_eq!(archived(&mut sv), 0);
    let ents = &sv.game.level.as_ref().unwrap().rt.host.ents;
    assert_eq!(ents.get(id).unwrap().broadcast_time, 0);
    let from = SocketAddr::from(([192, 0, 2, 1], 1));
    sv.core.clients[0] = Some(sv.new_spectator(0, from, 0, 0, "\\name\\a"));
    assert_ne!(archived(&mut sv), 0);
}

/// It searches `sv_maxclients` slots, not the level's 64.
#[test]
fn a_cod2_test_client_past_sv_maxclients_is_undefined() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut cfg = cfg("mp_toujane");
    cfg.max_clients = 2;
    cfg.gametype_script = Some((
        "maps/mp/gametypes/dm".into(),
        "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
         level.callbackStartGameType = ::start; \
         level.callbackPlayerConnect = ::nop; \
         level.callbackPlayerDisconnect = ::nop; }\n\
         start() { level thread add(); }\n\
         add() { wait 4; a = addTestClient(); b = addTestClient(); \
         c = addTestClient(); level.third = isDefined(c); \
         level.second = isDefined(b); }\n\
         nop() {}\n"
            .into(),
    ));
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg, 7, now);
    sv.load(Some(Rc::new(fs))).unwrap();
    sv.tick_frames(now, 100);
    let level = sv.game.level.as_mut().unwrap();
    assert_eq!(level.rt.level_field_str("second"), "1");
    assert_eq!(level.rt.level_field_str("third"), "0");
    assert!(sv.core.clients.iter().all(Option::is_some));
}

/// Whoever holds the slot from another address has his own.
#[test]
fn a_cod2_spent_string_budget_stays_with_its_address() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let mut now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.load(Some(fs.clone())).unwrap();
    let mut cl = connect(&mut sv, now);
    run(&mut sv, &mut cl, Some(&fs), 1);
    now += Duration::from_secs(1);
    let mr = |sv: &mut Cod2Server, text: &str| {
        let c = sv.core.clients[0].as_ref().unwrap();
        let (seq, sid) = (c.link.last_client_command + 1, sv.game.server_id);
        assert!(sv.client_command(0, seq, format!("mr {sid} 0 {text}"), false));
        let level = sv.game.level.as_ref().unwrap();
        level.rt.interned_for_test(text)
    };
    let mut taken = 0;
    for i in 0..80 {
        if i % 16 == 0 {
            now += Duration::from_millis(50);
            sv.tick_frames(now, 1);
        }
        taken += usize::from(mr(&mut sv, &format!("{i:0>1000}")));
    }
    assert!((60..70).contains(&taken), "{taken} answers of 1000 bytes");
    now += Duration::from_millis(50);
    sv.tick_frames(now, 1);
    let text = |c: &str| c.repeat(1000);
    assert!(!mr(&mut sv, &text("a")));
    let link = &mut sv.core.clients[0].as_mut().unwrap().link;
    link.addr = SocketAddr::from(([203, 0, 113, 2], 28960));
    assert!(mr(&mut sv, &text("b")));
}

/// A client whose next message is a second away reads all of its last one,
/// fragments too. After `killserver` nothing answers or beats.
#[test]
fn a_cod2_shutdown_reaches_every_client_and_the_master() {
    for (line, reason) in [
        ("quit", "EXE_SERVERQUIT"),
        ("killserver", "EXE_SERVERKILLED"),
    ] {
        let now = Instant::now();
        let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
        sv.load(None).unwrap();
        sv.set_cvar("sv_master1", "127.0.0.1");
        sv.set_cvar("dedicated", "2");
        sv.tick_frames(now, 1);
        sv.take_outgoing();
        sv.set_cvar("dedicated", "1");
        let mut cl = connect(&mut sv, now);
        run(&mut sv, &mut cl, None, 2);
        for i in 0..8 {
            sv.send_server_command(0, &format!("v probe_{i} \"{}\"", "x".repeat(700)));
        }
        let svs = sv.core.sv_time_ms;
        let c = sv.core.clients[0].as_mut().unwrap();
        c.lan = false;
        c.link.next_message_ms = svs + 1000;
        sv.set_cvar("dedicated", "2");
        sv.push_console(line);
        sv.drain_console();
        assert_eq!(sv.quit_requested(), line == "quit");
        let (to_client, rest): (Vec<_>, Vec<_>) =
            (sv.take_outgoing().into_iter()).partition(|(to, _)| *to == addr());
        assert!(to_client.len() > 1, "{line}: one packet, no fragments");
        for (_, pkt) in to_client {
            cl.receive(&pkt).unwrap();
        }
        let last = cl.parser.server_command(cl.parser.server_command_sequence);
        assert_eq!(last, format!("w \"{reason}\"").as_bytes());
        assert_eq!(rest.len(), 1, "{line}");
        assert!(rest[0].1.ends_with(b"heartbeat flatline\n"), "{line}");
        sv.push_console("heartbeat");
        sv.drain_console();
        sv.tick_frames(now, 40);
        sv.handle_packet(addr(), &oob::getinfo("x"), now);
        assert!(sv.take_outgoing().is_empty(), "{line}: still talking");
    }
}

/// It counts as a level panic (`engine::contain`); one inside a load loads the
/// last map that ran.
#[test]
fn a_panic_over_cod2_rcon_loads_the_map_again() {
    use crate::engine::contain::{self, inject};
    let now = Instant::now();
    let mut sv = Cod2Server::new(cfg("mp_toujane"), 7, now);
    sv.set_cvar("rcon_password", "pw");
    sv.load(None).unwrap();
    contain::enable();
    inject::arm(inject::Site::Console);
    let rcon = oob::packet("rcon pw map_restart");
    sv.handle_packet(addr(), &rcon, now);
    assert_eq!(sv.take_outgoing().len(), 1, "an answer");
    assert_eq!(sv.core.console, ["map mp_toujane"]);
    assert_eq!(sv.core.panics.recent.count(), 1);
    sv.core.console.clear();
    sv.core.loads.up("mp_carentan", "tdm");
    inject::arm(inject::Site::Console);
    sv.handle_packet(addr(), &rcon, now + Duration::from_secs(1));
    assert_eq!(sv.core.console, ["g_gametype tdm", "map mp_carentan"]);
    assert!(sv.fatal().is_none());
}
