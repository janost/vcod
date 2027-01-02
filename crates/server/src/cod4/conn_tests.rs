//! What a CoD4 server makes of one in-process probe's messages
//! (`test_harness::Probe`), on a bare level where no test names `COD4_DIR`.
//! The rules every game's server keeps: `engine::contract_tests`.

use std::time::{Duration, Instant};

use super::test_harness::{Probe, bare_joined};
use super::*;
use crate::engine::conn::ConnGame;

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

/// `MSG_SetDefaultUserCmd` off the newest snapshot (`SV_UserMove` 0x8172664, cod4-netfields.md
/// 14.5): a cmd that holds the crouch the snapshot shows sends only its time.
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

/// One from the client itself once in the world is answered with its mask and
/// leaves the block the scripts read alone.
#[test]
fn a_cod4_stats_packet_off_another_port_changes_no_slot() {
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
    assert!(sv.take_outgoing().iter().all(|(to, _)| *to != forger));
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!((c.link.last_packet_ms, c.link.addr), (-5, p.addr));
    assert_eq!(block(&sv), fresh);
    let reply = p.oob(&mut sv, &forged(0)[4..], now);
    assert_eq!(reply, [b"\xff\xff\xff\xffstatResponse 0".to_vec()]);
    assert_eq!(block(&sv), fresh);
}

/// Twice the 128-slot ring.
#[test]
fn a_cod4_message_past_the_command_cap_runs_nothing() {
    for (sent, run) in [(257, 0), (256, 256)] {
        let (mut sv, mut p, now) = joined();
        let last = |sv: &Cod4Server| {
            let c = sv.core.clients[0].as_ref().unwrap();
            c.link.last_client_command
        };
        let before = last(&sv);
        for _ in 0..sent {
            assert!(p.command("x"));
        }
        let pkt = p.packet(sv.core.sv_time_ms);
        sv.handle_packet(p.addr, &pkt, now);
        assert_eq!(last(&sv) - before, run, "{sent} commands");
    }
}

/// `SV_UserMove` 0x81725bd (`cmdCount < 1`), 0x81725c3 (`cmdCount >
/// MAX_PACKET_USERCMDS`).
#[test]
fn a_cod4_move_of_33_cmds_or_none_is_refused() {
    let (mut sv, _p, _now) = joined();
    let last = |sv: &Cod4Server| sv.core.clients[0].as_ref().unwrap().gamestate.last_cmd_time;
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

/// `SV_UserMove` 0x817288e..0x81728a2 (cod4-netfields.md 14.3.3), however far
/// the last level's ran.
#[test]
fn a_primed_clients_first_cmd_is_its_last_thought() {
    let (mut sv, mut p, now) = joined();
    let t0 = sv.core.sv_time_ms;
    let c = sv.core.clients[0].as_mut().unwrap();
    c.state = State::Primed;
    c.gamestate.last_cmd_time = t0 + 5000;
    let cmd = |t: i32| UserCmd {
        server_time: t,
        ..UserCmd::default()
    };
    sv.user_move(0, -1, false, &[cmd(0), cmd(0)], ([0.0; 3], 0));
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!((c.state, c.gamestate.last_cmd_time), (State::Active, 0));
    sv.user_move(0, -1, false, &[cmd(t0 - 50), cmd(t0)], ([0.0; 3], 0));
    assert_eq!(
        sv.core.clients[0].as_ref().unwrap().gamestate.last_cmd_time,
        t0
    );

    // A `fast_restart` whose new id he has not read lets him in too.
    let c = sv.core.clients[0].as_mut().unwrap();
    c.state = State::Primed;
    assert!(c.link.reads_under(sv.game.server_id as u8, t0));
    sv.game.server_id = crate::engine::conn::restart_server_id(sv.game.server_id as u8).into();
    sv.handle_packet(p.addr, &p.packet(t0), now);
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!(c.state, State::Active, "under the id before a restart");
}

/// `sv_floodprotect` 4 (0x8170c97..0x8170f97): the fifth is refused and moves
/// the window on; `team `, `score` and `mr ` never count.
#[test]
fn cod4_flood_protect_counts_game_commands_in_the_window() {
    let (mut sv, _, _) = joined();
    let c = sv.core.clients[0].as_mut().unwrap();
    c.link.next_reliable_ms = 0;
    let flood_ok = |c: &mut Client, protect, t, text| {
        Cod4Game::flood_ok(c, protect, t, Cod4Game::flood_exempt(text, &[]))
    };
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
        got.push((text, flood_ok(c, 4, t, text)));
    }
    let refused: Vec<&str> = got.iter().filter(|(_, ok)| !ok).map(|(t, _)| *t).collect();
    assert_eq!(refused, ["say e", "Score", "say f"]);
    assert_eq!(c.extra.flood_count, 2, "{got:?}");
    assert!(flood_ok(c, 0, 2607, "say i"), "sv_floodprotect 0");
    c.state = State::Primed;
    assert!(flood_ok(c, 4, 2607, "say j"), "not in the world");
}

/// One scoreboard for however many `score`s, and `sv_floodprotect` (4) lines a
/// window from a client yet to move.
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
            assert!(sv.client_command(0, seq, text.to_string(), false));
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

/// `SV_ArchiveSnapshot` runs once a frame (cod4-combat.md 7.2), whoever's message is due.
#[test]
fn a_frame_with_no_client_due_is_archived_for_the_killcams() {
    let Some((mut sv, _probes, mut now)) = super::vote_tests::two_playing() else {
        return;
    };
    let mut frames = |sv: &mut Cod4Server, n: usize| -> (Vec<i32>, Vec<i32>) {
        let ran = (0..n)
            .map(|_| {
                now += Duration::from_millis(FRAME_MS as u64);
                sv.tick_frames(now, 1);
                sv.core.sv_time_ms
            })
            .collect();
        let kept = sv.game.level.as_ref().unwrap().archived_rounds();
        (ran, kept.into_iter().rev().take(n).rev().collect())
    };
    for c in sv.core.clients.iter_mut().flatten() {
        c.link.next_message_ms = i32::MAX;
    }
    sv.take_outgoing();
    let (ran, kept) = frames(&mut sv, 4);
    assert!(sv.take_outgoing().is_empty(), "nobody was due");
    assert_eq!(kept, ran);
    // Bots watch no killcam.
    for c in sv.core.clients.iter_mut().flatten() {
        c.bot = true;
    }
    let (_, still) = frames(&mut sv, 4);
    assert_eq!(still, kept, "a server of bots archived a world");
}

/// `MSG_WriteDeltaPlayerstate` (0x813f5b5..0x813f615): within 0.1 of the
/// playerstate's at its own `commandTime`.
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

/// `Probe::echo_origin`, a client that predicts nothing: it reads the origin
/// back off its own archive (cod4-netfields.md 13).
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

/// Whoever holds the slot from another address has his own.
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

/// A quoted `userinfo` may hold a newline.
#[test]
fn a_cod4_name_cannot_start_a_line_of_the_log() {
    let (mut sv, _, _) = joined();
    let c = sv.core.clients[0].as_ref().unwrap();
    let seq = c.link.last_client_command + 1;
    let text = "userinfo \"\\name\\a\nK;0\r\u{1b}\\rate\\9000\"";
    assert!(sv.client_command(0, seq, text.to_string(), false));
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!(c.link.userinfo, "\\name\\aK;0\\rate\\9000");
}

/// `SV_Shutdown` (0x81743a8): one whose next message is a second away reads all
/// of its last one. After it nothing answers or beats.
#[test]
fn a_cod4_shutdown_reaches_every_client_and_the_master() {
    for (line, reason) in [
        ("quit", "EXE_SERVERQUIT"),
        ("killserver", "EXE_SERVERKILLED"),
    ] {
        let (mut sv, mut p, mut now) = joined();
        sv.set_cvar("sv_master1", "127.0.0.1");
        sv.set_cvar("dedicated", "2");
        for _ in 0..25 {
            step(&mut sv, &mut p, &mut now);
        }
        for i in 0..8 {
            sv.send_server_command(0, &format!("v probe_{i} \"{}\"", "x".repeat(700)));
        }
        let svs = sv.core.sv_time_ms;
        let c = sv.core.clients[0].as_mut().unwrap();
        c.lan = false;
        c.link.next_message_ms = svs + 1000;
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

/// It counts as a level panic.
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
