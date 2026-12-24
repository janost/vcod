//! The netchan's acceptance and the `donedl` limit on a bare level, one
//! in-process probe (`test_harness::Probe`); no install needed but for
//! the first cmd's base, which needs `COD4_DIR`.

use std::time::{Duration, Instant};

use super::test_harness::{Probe, bare_joined};
use super::*;

/// [`bare_joined`]'s server and one probe.
fn joined() -> (Cod4Server, Probe, Instant) {
    let (sv, mut probes, now) = bare_joined(1);
    (sv, probes.remove(0), now)
}

/// One probe message, one frame, the probe reads what came.
fn step(sv: &mut Cod4Server, p: &mut Probe, now: &mut Instant) {
    let pkt = p.packet(sv.core.sv_time_ms);
    sv.handle_packet(p.addr, &pkt, *now);
    *now += Duration::from_millis(FRAME_MS as u64);
    sv.tick_frames(*now, 1);
    let svs = sv.core.sv_time_ms;
    for (to, pkt) in sv.take_outgoing() {
        if to == p.addr {
            p.receive(svs, &pkt);
        }
    }
}

/// A message short of `clc_EOF` (no ops at all) under a sequence far
/// ahead, and a whole one acknowledging a message the server never sent,
/// are dropped before the netchan takes them: from another port of the
/// probe's address under its qport they move neither the sequence nor the
/// address, and the probe's own next message is taken.
#[test]
fn a_cod4_message_that_does_not_read_leaves_the_client_untouched() {
    let (mut sv, mut p, mut now) = joined();
    let state = |sv: &Cod4Server| {
        let l = &sv.core.clients[0].as_ref().unwrap().link;
        (l.netchan.incoming_sequence, l.reliable_ack, l.addr)
    };
    let before = state(&sv);
    let forger = SocketAddr::from(([127, 0, 0, 1], 40000));

    let mut pkt = 1_000_000u32.to_le_bytes().to_vec();
    pkt.extend_from_slice(&p.qport.to_le_bytes());
    pkt.push(sv.game.server_id as u8);
    pkt.extend_from_slice(&p.ack.to_le_bytes());
    pkt.extend_from_slice(&before.1.to_le_bytes());
    sv.handle_packet(forger, &pkt, now);
    assert_eq!(state(&sv), before, "a message of no ops");

    let ack = p.ack;
    p.ack = sv.core.clients[0]
        .as_ref()
        .unwrap()
        .link
        .netchan
        .outgoing_sequence as i32;
    let pkt = p.packet(sv.core.sv_time_ms);
    p.ack = ack;
    sv.handle_packet(forger, &pkt, now);
    assert_eq!(state(&sv), before, "an acknowledge of a message never sent");

    step(&mut sv, &mut p, &mut now);
    let l = &sv.core.clients[0].as_ref().unwrap().link;
    assert!(l.netchan.incoming_sequence > before.0);
    assert_eq!(l.addr, p.addr);
}

/// A 1.7 client writes a move's first cmd off `MSG_SetDefaultUserCmd` of
/// its newest snapshot's playerstate and the server reads it off its own
/// (`SV_UserMove` 0x8172664, cod4-netfields.md 14.5): once a crouching
/// player's snapshot shows the crouch, his cmd that holds it sends only its
/// time, and the server thinks it crouched.
#[test]
fn a_cod4_first_cmd_reads_off_the_servers_playerstate() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 4,
        },
        7,
    );
    sv.set_cvar("sv_pure", "0");
    sv.load(Some(&install)).unwrap();
    let class = "mr {sid} 15 assault_mp,0";
    let mut p = Probe::new(
        "base",
        0,
        28992,
        0,
        &[(1_000, "mr {sid} 8 allies"), (2_500, class)],
    );
    p.replay_from = 0;
    p.natural_moves = true;
    let mut now = Instant::now();
    p.join(&mut sv, now);
    // In the world and past the prematch's freeze.
    let playing = |sv: &Cod4Server| {
        let ps = sv.game.level.as_ref().and_then(|l| l.pm_state(0));
        ps.is_some_and(|ps| ps.pm_type == 0 && ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN == 0)
    };
    while !playing(&sv) && sv.core.sv_time_ms < 40_000 {
        step(&mut sv, &mut p, &mut now);
    }
    assert!(playing(&sv), "playing");
    let crouch = clmsg::buttons::CROUCH;
    let mut base = UserCmd::default();
    for _ in 0..40 {
        let snap = p.snapshots().last().unwrap();
        base = clmsg::default_usercmd(&snap.ps, clmsg::CmdBaseSide::Client);
        let svs = sv.core.sv_time_ms;
        let cmd = UserCmd {
            server_time: svs + 10,
            buttons: crouch,
            ..base
        };
        p.replay.push_back((svs, vec![cmd]));
        step(&mut sv, &mut p, &mut now);
    }
    assert_eq!(base.buttons, crouch, "the snapshot shows the crouch");
    let held = sv.game.level.as_ref().unwrap().players[0]
        .as_ref()
        .unwrap()
        .cmd;
    assert_eq!(held.buttons, crouch, "{held:?}");
}

/// Fifty `donedl`s in one message build one gamestate, not fifty: another
/// waits until a message went out after it.
#[test]
fn a_cod4_donedl_flood_sends_one_gamestate() {
    let (mut sv, mut p, now) = joined();
    let sent = |sv: &Cod4Server| {
        let c = sv.core.clients[0].as_ref().unwrap();
        c.link.netchan.outgoing_sequence
    };
    let before = sent(&sv);
    for _ in 0..50 {
        assert!(p.command("donedl"));
    }
    let pkt = p.packet(sv.core.sv_time_ms);
    sv.handle_packet(p.addr, &pkt, now);
    assert_eq!(sent(&sv), before + 1);
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!(c.gamestate_message, before as i32);
}

/// Frames with no message from the probe, as a client whose game went
/// down.
fn silent(sv: &mut Cod4Server, now: &mut Instant, ms: i32) {
    for _ in 0..ms / FRAME_MS {
        *now += Duration::from_millis(FRAME_MS as u64);
        sv.tick_frames(*now, 1);
        sv.take_outgoing();
    }
}

/// `getchallenge` then `connect` from `from` under `qport`: the replies.
fn connect_from(sv: &mut Cod4Server, from: SocketAddr, qport: u16, now: Instant) -> Vec<Vec<u8>> {
    let mut d = b"\xff\xff\xff\xff".to_vec();
    d.extend_from_slice(
        format!("getchallenge 0 \"{}\"", vcod_cod4::net::conn::KEY_HASH).as_bytes(),
    );
    sv.handle_packet(from, &d, now);
    let reply = sv.take_outgoing();
    let text = String::from_utf8_lossy(&reply[0].1[4..]).into_owned();
    let challenge: i32 = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let ui = format!("\\name\\conn\\protocol\\6\\challenge\\{challenge}\\qport\\{qport}");
    let mut d = b"\xff\xff\xff\xff".to_vec();
    d.extend_from_slice(format!("connect \"{ui}\"").as_bytes());
    sv.handle_packet(from, &d, now);
    sv.take_outgoing()
        .into_iter()
        .filter(|(to, _)| *to == from)
        .map(|(_, p)| p)
        .collect()
}

/// A client connecting again from its address and qport frees its old
/// slot (`SV_FreeClient`, cod4-handshake.md 9); a wrong `g_password` then
/// refuses the connect and leaves the slot free, not held by the old
/// client the level already let go of.
#[test]
fn a_cod4_reconnect_refused_by_g_password_frees_the_slot() {
    let (mut sv, p, mut now) = joined();
    // Past `sv_reconnectlimit`'s 3 s since the first connect, and silent
    // as long: the new challenge may take the slot.
    silent(&mut sv, &mut now, 3_100);
    sv.set_cvar("g_password", "secret");
    let reply = connect_from(&mut sv, p.addr, p.qport, now);
    assert_eq!(reply.len(), 1);
    assert!(reply[0].ends_with(b"error\nGAME_INVALIDPASSWORD"));
    assert!(sv.core.clients[0].is_none());
}

/// A connect from the client's ip under its qport with another challenge
/// is refused while the client is still heard from (vcod's guard,
/// cod4-handshake.md 9, "Reconnects"), with or without `g_password`: the
/// client keeps its slot and its next message is taken.
#[test]
fn a_cod4_connect_with_a_foreign_challenge_leaves_a_live_client() {
    let (mut sv, mut p, mut now) = joined();
    for _ in 0..70 {
        step(&mut sv, &mut p, &mut now);
    }
    let neighbour = SocketAddr::from(([127, 0, 0, 1], 40001));
    for password in ["", "secret"] {
        sv.set_cvar("g_password", password);
        assert!(connect_from(&mut sv, neighbour, p.qport, now).is_empty());
        let c = sv.core.clients[0].as_ref().unwrap();
        assert_eq!((c.state, c.link.addr), (State::Active, p.addr));
    }
    let before = sv.core.clients[0]
        .as_ref()
        .unwrap()
        .link
        .netchan
        .incoming_sequence;
    step(&mut sv, &mut p, &mut now);
    let l = &sv.core.clients[0].as_ref().unwrap().link;
    assert!(l.netchan.incoming_sequence > before);
}

/// `stats` and `v` from another port of the client's address under its
/// qport change nothing: no stats chunk, no keep-alive. A `stats` from the
/// client itself once it is in the world is answered with its mask and
/// leaves the block the scripts read alone.
#[test]
fn a_cod4_stats_or_voice_packet_off_another_port_changes_no_slot() {
    use vcod_cod4::net::stats::{STAT_CHUNK, Stats};
    let (mut sv, mut p, now) = joined();
    let forged = |idx: u8| {
        let mut d = b"\xff\xff\xff\xffstats\0".to_vec();
        d.extend_from_slice(&p.qport.to_le_bytes());
        d.push(idx);
        d.extend_from_slice(&[0xab; STAT_CHUNK]);
        d
    };
    let block = |sv: &Cod4Server| sv.core.clients[0].as_ref().unwrap().extra.stats.0.to_vec();
    let fresh = Stats::fresh().0.to_vec();
    assert_eq!(block(&sv), fresh);
    sv.core.clients[0].as_mut().unwrap().link.last_packet_ms = -5;
    let forger = SocketAddr::from(([127, 0, 0, 1], 40000));
    sv.handle_packet(forger, &forged(0), now);
    let voice = vcod_common::net::voice::client_packet(p.qport, &[vec![1, 2, 3]]);
    sv.handle_packet(forger, &voice, now);
    assert!(sv.take_outgoing().iter().all(|(to, _)| *to != forger));
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!((c.link.last_packet_ms, c.link.addr), (-5, p.addr));
    assert_eq!(block(&sv), fresh);
    let reply = p.oob(&mut sv, &forged(0)[4..], now);
    assert_eq!(reply, [b"\xff\xff\xff\xffstatResponse 0".to_vec()]);
    assert_eq!(block(&sv), fresh);
}

/// `SV_UserMove` refuses a move message of more than 32 cmds or none
/// (0x81725bd `cmdCount < 1`, 0x81725c3 `cmdCount > MAX_PACKET_USERCMDS`)
/// before it reads one (BUG-102).
#[test]
fn a_cod4_move_of_33_cmds_or_none_is_refused() {
    let (mut sv, _p, _now) = joined();
    let last = |sv: &Cod4Server| sv.core.clients[0].as_ref().unwrap().last_cmd_time;
    let t0 = last(&sv);
    let cmds = |n: i32| -> Vec<UserCmd> {
        (1..=n)
            .map(|i| UserCmd {
                server_time: t0 + i,
                ..UserCmd::default()
            })
            .collect()
    };
    sv.user_move(0, -1, false, &cmds(33), ([0.0; 3], 0));
    assert_eq!(last(&sv), t0);
    sv.user_move(0, -1, false, &[], ([0.0; 3], 0));
    assert_eq!(last(&sv), t0);
    sv.user_move(0, -1, false, &cmds(32), ([0.0; 3], 0));
    assert_eq!(last(&sv), t0 + 32);
}

/// `SV_UserMove` takes a primed client into the world with its first cmd
/// as the last thought (0x817288e..0x81728a2, cod4-netfields.md 14.3.3):
/// a new level's cmds run from there, however far the last level's ran.
#[test]
fn a_primed_clients_first_cmd_is_its_last_thought() {
    let (mut sv, _p, _now) = joined();
    let t0 = sv.core.sv_time_ms;
    let c = sv.core.clients[0].as_mut().unwrap();
    c.state = State::Primed;
    c.last_cmd_time = t0 + 5000;
    let cmd = |t: i32| UserCmd {
        server_time: t,
        ..UserCmd::default()
    };
    sv.user_move(0, -1, false, &[cmd(0), cmd(0)], ([0.0; 3], 0));
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!((c.state, c.last_cmd_time), (State::Active, 0));
    sv.user_move(0, -1, false, &[cmd(t0 - 50), cmd(t0)], ([0.0; 3], 0));
    assert_eq!(sv.core.clients[0].as_ref().unwrap().last_cmd_time, t0);
}

/// Hostile datagrams on both entry points, connectionless and netchan,
/// from the client's own address and a stranger's: none panics, none takes
/// a slot or moves the client's, and the client's next message is taken.
#[test]
fn a_cod4_server_shrugs_off_malformed_packets() {
    let (mut sv, mut p, mut now) = joined();
    sv.set_cvar("sv_voice", "1");
    sv.set_cvar("rcon_password", "pw");
    let q = p.qport.to_le_bytes();
    let oob = |parts: &[&[u8]]| {
        let mut d = vec![0xff; 4];
        for part in parts {
            d.extend_from_slice(part);
        }
        d
    };
    let mut cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![1, 2, 3],
        vec![0xff; 4],
        oob(&[b"stats\0", &q[..1]]),
        oob(&[b"stats\0", &q]),
        oob(&[b"stats\0", &q, &[7], &[0xab; 64]]),
        oob(&[b"stats\0", &q, &[255], &[0xab; 2000]]),
        oob(&[b"stats\0", &q, &[0], &[0xab; 3]]),
        oob(&[b"v"]),
        oob(&[b"v\0", &q[..1]]),
        oob(&[b"v\0", &q, &[255]]),
        oob(&[b"v\0", &q, &[3, 255, 1]]),
        oob(&[b"rcon"]),
        oob(&[b"rcon pw"]),
        oob(&[b"rcon pw ", &[b'x'; 2000]]),
        oob(&[b"connect"]),
        oob(&[b"connect \"\\protocol\\6\\challenge\\-1\\qport\\0\""]),
        oob(&[b"getchallenge 0 \"", &[b'a'; 2000], b"\""]),
    ];
    // The netchan header's extremes: sequence, then the message and
    // reliable acknowledges, with and without a body.
    for (seq, ack, rack) in [
        (u32::MAX, i32::MIN, i32::MIN),
        (0x8000_0000, -1, -1),
        (p.ack as u32 + 1, i32::MAX, i32::MAX),
        (p.ack as u32 + 1, 0, i32::MIN),
    ] {
        let mut d = seq.to_le_bytes().to_vec();
        d.extend_from_slice(&q);
        d.push(sv.game.server_id as u8);
        d.extend_from_slice(&ack.to_le_bytes());
        d.extend_from_slice(&rack.to_le_bytes());
        cases.push(d.clone());
        d.extend_from_slice(&[0x55; 40]);
        cases.push(d);
    }
    let stranger = SocketAddr::from(([10, 0, 0, 9], 40002));
    let state = |sv: &Cod4Server| {
        let c = sv.core.clients[0].as_ref().unwrap();
        (c.state, c.link.addr, c.link.reliable_ack)
    };
    let before = state(&sv);
    for d in &cases {
        for from in [stranger, p.addr] {
            sv.handle_packet(from, d, now);
            sv.take_outgoing();
        }
    }
    assert_eq!(state(&sv), before);
    assert_eq!(sv.core.clients.iter().flatten().count(), 1);
    let seq = sv.core.clients[0]
        .as_ref()
        .unwrap()
        .link
        .netchan
        .incoming_sequence;
    step(&mut sv, &mut p, &mut now);
    let c = sv.core.clients[0].as_ref().unwrap();
    assert!(c.link.netchan.incoming_sequence > seq);
    assert_eq!(c.state, State::Active);
}

/// `sv_floodprotect` 4 (`cod4_lnxded` 0x8170c97..0x8170f97): an active
/// client's fifth game command inside the window reaches no game; `team `,
/// `score` and `mr ` never count, case for case; a refused one moves the
/// window on, and one 800 ms past the last counted one refills the count.
#[test]
fn cod4_flood_protect_counts_game_commands_in_the_window() {
    let (mut sv, _, _) = joined();
    let c = sv.core.clients[0].as_mut().unwrap();
    c.link.next_reliable_ms = 0;
    let mut got = Vec::new();
    for (t, text) in [
        (1000, "say a"),
        (1001, "say b"),
        (1002, "say c"),
        (1003, "say d"),
        (1004, "say e"),
        (1005, "score"),
        (1005, "mr 3 1 x"),
        (1005, "team axis"),
        (1006, "Score"),
        (1805, "say f"),
        (2605, "say g"),
        (2606, "say h"),
    ] {
        got.push((text, flood_check(c, 4, t, text)));
    }
    let refused: Vec<&str> = got.iter().filter(|(_, ok)| !ok).map(|(t, _)| *t).collect();
    assert_eq!(refused, ["say e", "Score", "say f"]);
    assert_eq!(c.extra.flood_count, 2, "{got:?}");
    assert!(flood_check(c, 0, 2607, "say i"), "sv_floodprotect 0");
    c.state = State::Primed;
    assert!(flood_check(c, 4, 2607, "say j"), "not in the world");
}

/// However many `score`s come in a frame, one scoreboard is built; and a
/// client that has yet to send a move says `sv_floodprotect` (4) lines a
/// window. Needs `COD4_DIR`.
#[test]
fn a_cod4_command_flood_runs_a_command_a_frame() {
    let Some((mut sv, _probes, _)) = super::vote_tests::two_playing() else {
        return;
    };
    let flood = |sv: &mut Cod4Server, text: &str| {
        for _ in 0..1000 {
            let seq = sv.core.clients[0]
                .as_ref()
                .unwrap()
                .link
                .last_client_command
                + 1;
            assert!(sv.client_command(0, seq, text.as_bytes(), false));
        }
    };
    let built = crate::game::scoreboard::built;
    let before = built();
    flood(&mut sv, "score");
    assert_eq!(built() - before, 1);
    let heard = |sv: &Cod4Server| {
        let link = &sv.core.clients[1].as_ref().unwrap().link;
        link.netchan.reliable_sequence
    };
    sv.core.clients[0].as_mut().unwrap().state = State::Primed;
    let before = heard(&sv);
    flood(&mut sv, "say x");
    assert_eq!(heard(&sv) - before, 4);
}

/// `MSG_WriteDeltaPlayerstate` leaves origin out only for a move's
/// predicted origin within 0.1 of the playerstate's at its own
/// `commandTime` (`cod4_lnxded` 0x813f5b5..0x813f615).
#[test]
fn origin_goes_out_unless_the_move_predicted_it() {
    let mut ps = PlayerState::default();
    ps.words[vcod_cod4::ps_word!("commandTime")] = 5000;
    let at = vcod_cod4::ps_word!(3 "origin");
    for (w, v) in at.into_iter().zip([100.0f32, -200.0, 30.0]) {
        ps.words[w] = v.to_bits();
    }
    assert!(origin_echoed(&ps, ([100.0, -200.0, 30.0], 5000)));
    assert!(origin_echoed(&ps, ([100.05, -200.05, 30.05], 5000)));
    assert!(!origin_echoed(&ps, ([100.0, -200.0, 30.11], 5000)));
    assert!(!origin_echoed(&ps, ([100.0, -200.0, 30.0], 4999)));
    assert!(!origin_echoed(&ps, ([f32::NAN, -200.0, 30.0], 5000)));
}

/// A still client whose moves carry the newest snapshot's origin at its
/// newest cmd's time (`Probe::echo_origin`, a 1.7 client predicting
/// nothing) gets its playerstate without origin and reads it back off its
/// own archive; one sending the far origin always gets it
/// (cod4-netfields.md 13).
#[test]
fn a_still_client_echoing_its_origin_gets_playerstates_without_it() {
    let (mut sv, mut p, mut now) = joined();
    let origin = |s: &vcod_cod4::net::parse::Snapshot| {
        vcod_cod4::ps_word!(3 "origin").map(|w| f32::from_bits(s.ps.word(w)))
    };
    for _ in 0..10 {
        step(&mut sv, &mut p, &mut now);
    }
    let held = p.snapshots().last().unwrap();
    assert!(held.ps.origin_sent, "left out against the far origin");
    let at = origin(held);
    p.echo_origin = true;
    for _ in 0..10 {
        step(&mut sv, &mut p, &mut now);
    }
    let snaps = p.snapshots();
    let tail = &snaps[snaps.len() - 5..];
    assert!(tail.iter().all(|s| !s.ps.origin_sent), "origin still sent");
    assert!(
        tail.iter().all(|s| origin(s) == at),
        "the archive's origin is off"
    );
}

/// The script strings one address may add in a level go with it, not with
/// the slot: whoever holds the slot from another address has his own.
/// Needs `COD4_DIR`.
#[test]
fn a_cod4_spent_string_budget_stays_with_its_address() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 4,
        },
        7,
    );
    sv.set_cvar("sv_pure", "0");
    sv.load(Some(&install)).unwrap();
    let mut now = Instant::now();
    let mut p = Probe::new("strings", 0, 28993, 0, &[]);
    p.join(&mut sv, now);
    for _ in 0..20 {
        step(&mut sv, &mut p, &mut now);
    }
    let mr = |sv: &mut Cod4Server, text: &str| {
        let c = sv.core.clients[0].as_ref().unwrap();
        let (seq, sid) = (c.link.last_client_command + 1, sv.game.server_id);
        assert!(sv.client_command(0, seq, format!("mr {sid} 0 {text}").as_bytes(), false));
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

/// A quoted `userinfo` may hold a newline: it stays out of the name, which
/// the scripts write into games_mp.log and the server into its own.
#[test]
fn a_cod4_name_cannot_start_a_line_of_the_log() {
    let (mut sv, _, _) = joined();
    let c = sv.core.clients[0].as_ref().unwrap();
    let seq = c.link.last_client_command + 1;
    let text = "userinfo \"\\name\\a\nK;0\r\u{1b}\\rate\\9000\"";
    assert!(sv.client_command(0, seq, text.as_bytes(), false));
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!(c.link.userinfo, "\\name\\aK;0\\rate\\9000");
}

/// `SV_Shutdown` (0x81743a8): a client off the LAN whose next message is a
/// second away reads all of its last one, fragments too, and a server at
/// `dedicated 2` flatlines. After it nothing answers or beats.
#[test]
fn a_cod4_shutdown_reaches_every_client_and_the_master() {
    for (line, reason) in [
        ("quit", "EXE_SERVERQUIT"),
        ("killserver", "EXE_SERVERKILLED"),
    ] {
        let (mut sv, mut p, now) = joined();
        for i in 0..8 {
            sv.send_server_command(0, &format!("v probe_{i} \"{}\"", "x".repeat(700)));
        }
        let svs = sv.core.sv_time_ms;
        let c = sv.core.clients[0].as_mut().unwrap();
        c.lan = false;
        c.link.next_message_ms = svs + 1000;
        sv.set_master_resolver(|_| Some(SocketAddr::from(([127, 0, 0, 1], 0))));
        sv.set_cvar("dedicated", "2");
        sv.push_console(line);
        sv.run_console();
        assert_eq!(sv.quit_requested(), line == "quit");
        let (to_probe, rest): (Vec<_>, Vec<_>) =
            (sv.take_outgoing().into_iter()).partition(|(to, _)| *to == p.addr);
        assert!(to_probe.len() > 1, "{line}: one packet, no fragments");
        for (_, pkt) in to_probe {
            p.receive(svs, &pkt);
        }
        assert_eq!(
            p.server_commands().last(),
            Some(&format!("w \"{reason}\"")),
            "{line}"
        );
        assert_eq!(rest.len(), 1, "{line}");
        assert!(rest[0].1.ends_with(b"heartbeat flatline\n"), "{line}");
        sv.push_console("heartbeat");
        sv.run_console();
        sv.tick_frames(now, 40);
        assert!(p.oob(&mut sv, b"getinfo x", now).is_empty(), "{line}");
        assert!(sv.take_outgoing().is_empty(), "{line}: still talking");
    }
}

/// A panic in a command run over rcon counts as a level panic: it is
/// answered, and the map loads again through the console.
#[test]
fn a_panic_over_cod4_rcon_loads_the_map_again() {
    use crate::engine::contain::{self, inject};
    let (mut sv, mut p, now) = joined();
    sv.set_cvar("rcon_password", "pw");
    contain::enable();
    inject::arm(inject::Site::Console);
    assert_eq!(p.oob(&mut sv, b"rcon pw map_restart", now).len(), 1);
    assert_eq!(sv.core.console, ["map mp_crash"]);
    assert_eq!(sv.core.panics.recent.count(), 1);
    assert!(sv.fatal().is_none());
}

/// A message whose reliableAcknowledge is i32::MIN, or a `clc_move` whose
/// messageAcknowledge is, is dropped on a bare level: the server takes
/// neither ack nor a delta base from it and its next frames go out as
/// before. The first is retail's clamp, which keeps the sequence
/// (cod2-protocol.md 2.2).
#[test]
fn cod4_a_message_with_an_acknowledge_near_i32_min_is_ignored() {
    let (mut sv, mut p, mut now) = joined();
    let state = |sv: &Cod4Server| {
        let c = sv.core.clients[0].as_ref().unwrap();
        (
            c.link.netchan.incoming_sequence,
            c.link.reliable_ack,
            c.delta_message,
        )
    };
    let c = sv.core.clients[0].as_ref().unwrap();
    assert!(c.state == State::Active && c.delta_message > 0);

    let mut want = state(&sv);
    // reliableAcknowledge is the plain header's last long.
    let mut pkt = p.packet(sv.core.sv_time_ms);
    pkt[11..15].copy_from_slice(&i32::MIN.to_le_bytes());
    want.0 = u32::from_le_bytes(pkt[..4].try_into().unwrap());
    sv.handle_packet(p.addr, &pkt, now);
    assert_eq!(state(&sv), want, "reliableAcknowledge i32::MIN");
    now += Duration::from_millis(FRAME_MS as u64);
    sv.tick_frames(now, 1);
    assert!(!sv.take_outgoing().is_empty());

    // The move is keyed and scrambled under the bad messageAcknowledge, as
    // a client sending it would.
    let ack = std::mem::replace(&mut p.ack, i32::MIN);
    let pkt = p.packet(sv.core.sv_time_ms);
    p.ack = ack;
    let before = state(&sv);
    sv.handle_packet(p.addr, &pkt, now);
    assert_eq!(state(&sv), before, "messageAcknowledge i32::MIN");
    now += Duration::from_millis(FRAME_MS as u64);
    sv.tick_frames(now, 1);
    assert!(!sv.take_outgoing().is_empty());

    // The same move under good acks is taken.
    let pkt = p.packet(sv.core.sv_time_ms);
    sv.handle_packet(p.addr, &pkt, now);
    assert_eq!(state(&sv).2, ack);
}
