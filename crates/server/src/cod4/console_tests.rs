//! The server console on [`Cod4Server`] (cod4-handshake.md 14): `status`
//! and `getstatus`' player lines with the script's scores, `say`, `tell`
//! `kick all` and the bans, and the off-LAN admission (`sv_minPing`, the
//! idle client's second). Two in-process clients, on mp_crash `war`
//! (`vote_tests::two_playing`, which needs `COD4_DIR`) where the scripts
//! or a bot take part, else on a server with no level
//! (`test_harness::bare_joined`).

use super::test_harness::{Probe, bare_joined, test_cfg};
use super::vote_tests::{run_ms, two_playing};
use super::*;
use crate::rcon::Redirect;

/// The console's output for `line`, its `print\n` heads stripped.
fn console(sv: &mut Cod4Server, line: &str) -> String {
    let mut out = Redirect::default();
    sv.run_line(line, &mut out);
    out.finish()
        .iter()
        .map(|t| t.strip_prefix("print\n").unwrap_or(t).to_string())
        .collect()
}

/// `status` prints 1.7's separator line and each client's script score,
/// its name closed by `^7` and padded to 16; `getstatus` carries the
/// score too.
#[test]
fn cod4_status_lines_carry_the_script_score() {
    let Some((mut sv, _, _)) = two_playing() else {
        return;
    };
    let level = sv.game.level.as_mut().unwrap();
    level
        .rt
        .set_client_field_for_test(0, "score", vcod_gsc::Value::Int(7));
    let text = console(&mut sv, "status");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "map: mp_crash", "{text}");
    assert!(lines[1].starts_with("num score ping guid"), "{text}");
    assert_eq!(
        lines[2],
        "--- ----- ---- -------------------------------- --------------- ------- --------------------- ----- -----"
    );
    let row = lines.iter().find(|l| l.starts_with("  0 ")).expect(&text);
    assert!(row.starts_with("  0     7 "), "{row}");
    assert!(row.contains(" target^7          "), "{row}");
    assert!(lines.iter().any(|l| l.starts_with("  1     0 ")), "{text}");
    let status = sv.svc_status("x");
    assert!(
        status
            .lines()
            .any(|l| l.starts_with("7 ") && l.ends_with(" \"target\"")),
        "{status}"
    );
}

/// `status`'s `lastmsg` is `svs.time` less the client's `lastPacketTime`
/// (`SV_Status_f` 0x816c824), the server's clock, not the wall clock: a
/// client last heard 4321 ms of server time ago reads 4321 however little
/// wall time passed.
#[test]
fn cod4_status_lastmsg_reads_the_server_clock() {
    let (mut sv, _, _) = bare_joined(2);
    let svs = sv.core.sv_time_ms;
    sv.core.clients[1].as_mut().unwrap().link.last_packet_ms = svs - 4321;
    let text = console(&mut sv, "status");
    let row = text.lines().find(|l| l.starts_with("  1 ")).expect(&text);
    // lastmsg is the first column after the name's `^7` and its padding.
    let after = &row[row.find("^7").unwrap() + 2..];
    assert_eq!(after.split_whitespace().next(), Some("4321"), "{row}");
}

/// A `userinfo` past 0x400 bytes keeps 1023 of them, the game's name is
/// cleaned to 15 characters and the drop print carries the engine's 15
/// (cod4-gsc.md 12).
#[test]
fn cod4_a_long_userinfo_is_cut_and_its_name_cleaned() {
    let Some((mut sv, mut probes, mut now)) = two_playing() else {
        return;
    };
    let long = "x".repeat(100_000);
    let text = format!("userinfo \"\\name\\   {long}\"");
    let seq = sv.core.clients[0]
        .as_ref()
        .unwrap()
        .link
        .last_client_command
        + 1;
    assert!(sv.client_command(0, seq, text.as_bytes(), false));
    // The probe never sent it: it stops here, its acks out of step.
    probes[0].joined = false;
    probes[0].connect_at = i32::MAX;
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!(c.link.userinfo.len(), 1023);
    assert_eq!(
        client_name(&c.link.userinfo),
        format!("   {}", "x".repeat(12))
    );
    let level = sv.game.level.as_ref().unwrap();
    assert_eq!(level.rt.host.clients[0].name, "x".repeat(15));
    assert_eq!(game_name("\\name\\  "), "UnnamedPlayer");
    sv.drop_client(0, "EXE_DISCONNECTED");
    run_ms(&mut sv, &mut probes, &mut now, 300);
    let seen = probes[1].server_commands();
    let left = seen
        .iter()
        .find(|c| c.starts_with("e \""))
        .expect("the drop print");
    assert!(left.len() < 64, "{left}");
}

/// `say` reaches both clients as a console chat line, `tell` only its
/// client; `kick` with no name prints the usage, and `kick all` drops
/// everyone, the bot and both players, each with `SV_DropClient`'s line
/// (retail 1.7 live, cod4-handshake.md 14.1).
#[test]
fn cod4_console_say_tell_and_kick_all() {
    let Some((mut sv, mut probes, mut now)) = two_playing() else {
        return;
    };
    let bot = sv.add_peaceful_bots(1)[0];
    let bot_name = client_name(&sv.core.clients[bot].as_ref().unwrap().link.userinfo);
    console(&mut sv, "say hello there");
    console(&mut sv, "tell 1 just you");
    run_ms(&mut sv, &mut probes, &mut now, 300);
    let said = "h \"\u{15}console: hello there\"";
    let told = "h \"\u{15}console: just you\"";
    for (p, gets_tell) in probes.iter().zip([false, true]) {
        let seen = p.server_commands();
        assert!(seen.iter().any(|c| c == said), "{seen:?}");
        assert_eq!(seen.iter().any(|c| c == told), gets_tell, "{seen:?}");
    }
    assert_eq!(
        console(&mut sv, "kick"),
        "Usage: kick <player name>\nkick all = kick everyone\n"
    );
    assert_eq!(
        console(&mut sv, "kick all"),
        format!(
            "Player all is not on the server\n0:target EXE_PLAYERKICKED\n\
             1:shooter EXE_PLAYERKICKED\n{bot}:{bot_name} EXE_PLAYERKICKED\n"
        )
    );
    // The zombies left behind print nothing a second time.
    assert_eq!(
        console(&mut sv, "kick all"),
        "Player all is not on the server\n"
    );
    run_ms(&mut sv, &mut probes, &mut now, 300);
    for p in &probes {
        let seen = p.server_commands();
        assert!(
            seen.iter().any(|c| c == "w \"EXE_PLAYERKICKED\""),
            "{seen:?}"
        );
    }
}

/// `p`'s `connect` again, on the challenge it joined with.
fn connect_again(sv: &mut Cod4Server, p: &mut Probe, now: std::time::Instant) -> String {
    sv.take_outgoing();
    let (challenge, qport) = (p.challenge, p.qport);
    let ui = format!("\\name\\far\\protocol\\6\\challenge\\{challenge}\\qport\\{qport}");
    let replies = p.oob(sv, format!("connect \"{ui}\"").as_bytes(), now);
    String::from_utf8_lossy(&replies[0][4..]).into_owned()
}

/// `banUser` writes the GUID and the cleaned name to `ban.txt` and drops
/// the client; the second client's same GUID is refused as already
/// banned; a `getchallenge` from the GUID is refused; `unbanUser` cuts
/// the line.
#[test]
fn cod4_ban_user_refuses_the_guid_until_unbanned() {
    let (mut sv, mut probes, mut now) = bare_joined(2);
    let guid = sv.guid(0).unwrap().to_string();
    assert!(!guid.is_empty());
    for (line, want) in [
        ("banUser", "Usage: banUser <player name>\n"),
        ("clientkick", "Usage: clientkick <client number>\n"),
        ("tempBanClient", "Usage: tempBanClient <client number>\n"),
        ("clientkick John", "Bad slot number: John\n"),
        ("tempBanClient John", "Bad slot number: John\n"),
        ("banClient John", "Bad slot number: John\n"),
        ("clientkick 99", "Bad client slot: 99\n"),
        ("clientkick 5", "Client 5 is not active\n"),
    ] {
        assert_eq!(console(&mut sv, line), want, "{line}");
        assert_eq!(sv.client_count(), 2, "{line}");
        assert!(!sv.temp_banned(&guid, None), "{line}");
        assert!(!sv.core.bans.lists_guid(&guid), "{line}");
    }
    assert_eq!(
        console(&mut sv, "banUser target"),
        "0:target EXE_PLAYERKICKED\n"
    );
    assert!(sv.core.bans.lists_guid(&guid));
    assert_eq!(
        console(&mut sv, "banClient 1"),
        format!("This GUID ({guid}) is already banned\n")
    );
    run_ms(&mut sv, &mut probes, &mut now, 300);
    let seen = probes[0].server_commands();
    assert!(
        seen.iter().any(|c| c == "w \"EXE_PLAYERKICKED\""),
        "{seen:?}"
    );
    sv.set_cvar("sv_reconnectlimit", "0");
    assert_eq!(
        connect_again(&mut sv, &mut probes[0], now),
        "error\n\u{15}You are permanently banned from this server",
        "the banned hex on its old challenge"
    );
    console(&mut sv, "killserver");
    sv.load(None).unwrap();
    // The refusal answers the `getchallenge` itself (0x816f3f8).
    let challenge = format!("getchallenge 0 \"{}\"", vcod_cod4::net::conn::KEY_HASH);
    let replies = probes[0].oob(&mut sv, challenge.as_bytes(), now);
    let oob: Vec<String> = replies
        .iter()
        .filter_map(|p| p.strip_prefix(&[0xff; 4][..]))
        .map(|t| String::from_utf8_lossy(t).into_owned())
        .collect();
    assert_eq!(
        oob,
        ["error\n\u{15}You are permanently banned from this server"],
        "after a shutdown"
    );
    assert_eq!(
        console(&mut sv, "unbanUser target"),
        "unbanned 1 user(s) named target\n"
    );
    assert!(!sv.core.bans.lists_guid(&guid));
}

/// Off the LAN no authorize ties the hex to a key, so `banClient` also
/// writes the address's guid and a `tempBanClient` holds it: the client
/// back with another hex, or none, from another port is refused.
#[test]
fn cod4_an_off_lan_ban_holds_the_address_whatever_the_hex() {
    let (mut sv, _, now) = bare_joined(2);
    let ip = std::net::Ipv4Addr::new(203, 0, 113, 7);
    let addr_guid = (u32::from(ip) as i32).to_string();
    let join = |sv: &mut Cod4Server, slot: u32, port: u16| {
        let mut p = Probe::new("far", slot, port, 0, &[]);
        p.addr = std::net::SocketAddr::from((ip, port));
        p.join(sv, now);
        p
    };
    let challenge = |sv: &mut Cod4Server, p: &mut Probe, hex: &str| {
        let replies = p.oob(sv, format!("getchallenge 0 \"{hex}\"").as_bytes(), now);
        String::from_utf8_lossy(&replies[0][4..]).into_owned()
    };
    sv.set_cvar("sv_reconnectlimit", "0");
    let mut p = join(&mut sv, 2, 28990);
    assert_eq!(console(&mut sv, "clientkick 2"), "2:far EXE_PLAYERKICKED\n");
    let again = connect_again(&mut sv, &mut p, now);
    assert_eq!(again, "connectResponse ", "kicked, not banned");
    assert_eq!(console(&mut sv, "banClient 2"), "2:far EXE_PLAYERKICKED\n");
    for want in [
        "error\n\u{15}You are permanently banned from this server",
        "error\nEXE_BAD_CHALLENGE",
    ] {
        let again = connect_again(&mut sv, &mut p, now);
        assert_eq!(again, want, "the banned address on its old challenge");
    }
    assert!(sv.core.bans.lists_guid(&addr_guid));
    let mut back = Probe::new("far", 2, 28991, 0, &[]);
    back.addr = std::net::SocketAddr::from((ip, 28991));
    for hex in ["0123456789abcdef0123456789abcdef", ""] {
        assert_eq!(
            challenge(&mut sv, &mut back, hex),
            "error\n\u{15}You are permanently banned from this server",
            "{hex:?}"
        );
    }
    assert_eq!(
        console(&mut sv, "unbanUser far"),
        "unbanned 2 user(s) named far\n"
    );
    let mut p = join(&mut sv, 3, 28992);
    assert!(sv.core.clients[3].is_some());
    let out = console(&mut sv, "tempBanClient 3");
    assert!(out.contains("was kicked for cheating"), "{out}");
    assert_eq!(
        connect_again(&mut sv, &mut p, now),
        "error\n\u{15}You are temporarily banned from this server",
        "the held address on its old challenge"
    );
    assert_eq!(
        challenge(&mut sv, &mut back, ""),
        "error\n\u{15}You are temporarily banned from this server"
    );
    console(&mut sv, "killserver");
    sv.load(None).unwrap();
    let text = challenge(&mut sv, &mut back, "");
    assert!(
        text.starts_with("challengeResponse"),
        "after a shutdown: {text}"
    );
}

/// A bot has no GUID, as 1.7's test clients (`Connecting player #1 has an
/// unknown GUID`): `status` leaves its column blank and `banUser` refuses
/// it with `Can't ban user, GUID is unknown` (retail 1.7 live,
/// cod4-handshake.md 14.2).
#[test]
fn cod4_a_bot_has_no_guid_to_ban() {
    let Some((mut sv, _, _)) = two_playing() else {
        return;
    };
    let bot = sv.add_peaceful_bots(1)[0];
    let name = client_name(&sv.core.clients[bot].as_ref().unwrap().link.userinfo);
    let text = console(&mut sv, "status");
    let row = text
        .lines()
        .find(|l| l.starts_with(&format!("{bot:3} ")))
        .expect(&text);
    // `%3i %5i %4i ` then the GUID right-aligned in 32.
    assert_eq!(&row[15..48], &" ".repeat(33), "{row}");
    for line in [format!("banUser \"{name}\""), format!("banClient {bot}")] {
        assert_eq!(
            console(&mut sv, &line),
            "Can't ban user, GUID is unknown\n",
            "{line}"
        );
    }
    assert!(sv.core.clients[bot].is_some());
}

/// A bare server named and sized as the retail run's (`CoD4Host`, 8
/// slots), its home path a scratch directory.
fn bare(home: &std::path::Path) -> Cod4Server {
    std::fs::create_dir_all(home).unwrap();
    let mut sv = Cod4Server::new(test_cfg("mp_crash", "war"), 7);
    sv.set_cvar("fs_homepath", &home.display().to_string());
    sv
}

/// `writeconfig` writes retail's file under `players/`, line for line
/// (the fixture is the run's `players/vtest.cfg`), and a `seta` adds its
/// dvar, a registered one too.
#[test]
fn cod4_writeconfig_matches_retail() {
    let home = tempfile::tempdir().unwrap();
    let mut sv = bare(home.path());
    assert_eq!(
        console(&mut sv, "writeconfig"),
        "Usage: writeconfig <filename>\n"
    );
    assert_eq!(
        console(&mut sv, "writeconfig vtest.cfg"),
        "Writing vtest.cfg.\n"
    );
    let retail = include_str!("../../../cod4/tests/fixtures/net/writeconfig-1.7.cfg");
    let ours = std::fs::read_to_string(home.path().join("players/vtest.cfg")).unwrap();
    assert_eq!(ours, retail);
    assert_eq!(console(&mut sv, "seta g_inactivity 5"), "");
    assert_eq!(
        console(&mut sv, "set logfile 2"),
        "logfile has no effect: the server logs to stderr, which the shell can send to a file\n"
    );
    console(&mut sv, "seta vnew 7");
    console(&mut sv, "set vplain 3");
    assert_eq!(
        console(&mut sv, "writeconfig sub/vw3"),
        "Writing sub/vw3.cfg.\n"
    );
    let text = std::fs::read_to_string(home.path().join("players/sub/vw3.cfg")).unwrap();
    assert!(
        text.contains("\nseta g_inactivity \"5\"\nseta g_log "),
        "{text}"
    );
    assert!(
        text.contains("\nseta vnew \"7\"\nseta voice_deadChat "),
        "{text}"
    );
    assert!(!text.contains("vplain"), "{text}");
}

/// `writeconfig` and `exec` names stay under the home path: `..`, an
/// absolute name and a drive prefix write and read nothing, and the
/// console cannot move the home path (cod4-handshake.md 14.1).
#[test]
fn cod4_file_commands_stay_under_the_home_path() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("a/home");
    let mut sv = bare(&home);
    let abs = root.path().join("abs.cfg").display().to_string();
    for (name, shown) in [
        ("../x.cfg", "../x.cfg"),
        ("../../x", "../../x.cfg"),
        ("sub/../../x.cfg", "sub/../../x.cfg"),
        (&abs, &abs),
        ("C:x.cfg", "C:x.cfg"),
    ] {
        assert_eq!(
            console(&mut sv, &format!("writeconfig {name}")),
            format!("Writing {shown}.\nCouldn't write {shown}.\n"),
            "{name}"
        );
    }
    let mut written = Vec::new();
    let mut stack = vec![root.path().to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                written.push(e.path());
            }
        }
    }
    assert!(written.is_empty(), "{written:?}");
    std::fs::create_dir_all(home.join("main")).unwrap();
    std::fs::write(root.path().join("a/out.cfg"), "set vesc 1\n").unwrap();
    std::fs::write(root.path().join("abs.cfg"), "set vesc 1\n").unwrap();
    for name in ["../../out.cfg", "..\\..\\out.cfg", &abs] {
        assert_eq!(
            console(&mut sv, &format!("exec {name}")),
            format!("^1Error: couldn't exec {name}\n")
        );
    }
    assert_eq!(sv.cvar("vesc"), "");
    let before = sv.cvar("fs_homepath").to_string();
    for line in ["set fs_homepath /", "seta FS_HOMEPATH /", "fs_homepath /"] {
        assert_eq!(console(&mut sv, line), "fs_homepath is write protected.\n");
    }
    assert_eq!(
        console(&mut sv, "set fs_game ../x"),
        "fs_game is write protected.\n"
    );
    assert_eq!(sv.cvar("fs_homepath"), before);
    assert_eq!(sv.cvar("fs_game"), "");
    assert_eq!(
        console(&mut sv, "writeconfig sub/ok"),
        "Writing sub/ok.cfg.\n"
    );
    assert!(home.join("players/sub/ok.cfg").is_file());
}

/// `dvar_bool`, `dvar_int` and `dvar_float` make a dvar the query prints
/// with its domain; `setdvartotime` and `touchFile` print their usage
/// (VERIFIED live).
#[test]
fn cod4_typed_dvar_commands() {
    let home = tempfile::tempdir().unwrap();
    let mut sv = bare(home.path());
    assert_eq!(
        console(&mut sv, "dvar_bool vb2 0 extra"),
        "USAGE: dvar_bool <name> <default>\n"
    );
    assert_eq!(
        console(&mut sv, "dvar_int vi 5"),
        "USAGE: dvar_int <name> <default> <min> <max>\n"
    );
    assert_eq!(console(&mut sv, "dvar_bool vb 1"), "");
    assert_eq!(
        console(&mut sv, "vb"),
        "\"vb\" is: \"1^7\" default: \"1^7\"\n  Domain is 0 or 1\n"
    );
    console(&mut sv, "dvar_int vi 5 0 10");
    assert_eq!(
        console(&mut sv, "vi"),
        "\"vi\" is: \"5^7\" default: \"5^7\"\n  Domain is any integer from 0 to 10\n"
    );
    console(&mut sv, "dvar_float vf 0.5 0 1");
    assert_eq!(
        console(&mut sv, "vf"),
        "\"vf\" is: \"0.5^7\" default: \"0.5^7\"\n  Domain is any number from 0 to 1\n"
    );
    assert_eq!(console(&mut sv, "setdvartotime"), "USAGE: set <variable>\n");
    assert_eq!(console(&mut sv, "setdvartotime vtime"), "");
    assert_eq!(console(&mut sv, "touchFile"), "Usage: touchFile <file>\n");
    assert_eq!(console(&mut sv, "touchFile vtouch.txt"), "");
}

/// The console's set follows `SV_Init`'s flags and domains
/// (cod4-handshake.md 14.5): `g_gametype` and `sv_maxclients` wait for the
/// next spawn, which takes both and keeps every client's slot; read-only,
/// write-protected and off-domain writes print and change nothing. The map
/// cycle's own writes are forced.
#[test]
fn cod4_the_console_latches_until_the_spawn() {
    let Some((mut sv, mut probes, mut now)) = two_playing() else {
        return;
    };
    let gametypes = |sv: &mut Cod4Server| {
        let of = |s: String, key: &str| {
            vcod_common::net::info_value_for_key(s.lines().nth(1).unwrap_or(&s), key)
                .unwrap()
                .to_string()
        };
        let cs0 = sv.configstring(0).to_string();
        [
            of(sv.svc_info("x"), "gametype"),
            of(sv.svc_status("x"), "g_gametype"),
            of(cs0, "g_gametype"),
        ]
    };
    let later = |name: &str| format!("{name} will be changed upon restarting.\n");
    assert_eq!(console(&mut sv, "g_gametype SD"), later("g_gametype"));
    assert_eq!(
        console(&mut sv, "set sv_maxclients 16"),
        later("sv_maxclients")
    );
    run_ms(&mut sv, &mut probes, &mut now, 200);
    assert_eq!(gametypes(&mut sv), ["war", "war", "war"]);
    assert_eq!(sv.core.clients.len(), 8);
    assert_eq!(
        console(&mut sv, "sv_maxclients"),
        "\"sv_maxclients\" is: \"8^7\" default: \"32^7\"\nlatched: \"16\"\n  \
         Domain is any integer from 1 to 64\n"
    );
    console(&mut sv, "map_restart");
    assert_eq!(gametypes(&mut sv), ["sd", "sd", "sd"]);
    assert_eq!((sv.core.clients.len(), sv.client_count()), (16, 2));
    assert!(sv.svc_info("x").contains("\\sv_maxclients\\16"));

    // One under the highest slot in use keeps it; a `fast_restart` spawns.
    let id = sv.server_id();
    console(&mut sv, "sv_maxclients 1");
    console(&mut sv, "fast_restart");
    assert_eq!(sv.server_id() & 0xf0, (id & 0xf0) + 0x10);
    assert_eq!((sv.core.clients.len(), sv.cvar("sv_maxclients")), (2, "2"));

    // A round restart (`savePersist`) stays in place: it drops a waiting
    // gametype, and a waiting slot count waits on.
    console(&mut sv, "g_gametype war");
    console(&mut sv, "sv_maxclients 12");
    let level = sv.game.level.as_mut().unwrap();
    level.rt.host.save_persist = true;
    sv.game.start_frame = None;
    let id = sv.server_id();
    console(&mut sv, "fast_restart");
    assert_eq!(sv.server_id(), id + 1);
    assert_eq!(sv.core.clients.len(), 2);
    console(&mut sv, "map_restart");
    assert_eq!(gametypes(&mut sv), ["sd", "sd", "sd"]);
    assert_eq!(sv.core.clients.len(), 12);

    // The rotation's gametype outranks one that waits.
    console(&mut sv, "g_gametype koth");
    console(&mut sv, "set sv_mapRotation \"gametype war map mp_crash\"");
    console(&mut sv, "map_rotate");
    assert_eq!(gametypes(&mut sv), ["war", "war", "war"]);

    for (line, says) in [
        ("set sv_cheats 1", "sv_cheats is write protected.\n"),
        ("set mapname x", "mapname is read only.\n"),
        (
            "set sv_fps 5",
            "'5' is not a valid value for dvar 'sv_fps'\n  \
             Domain is any integer from 10 to 1000\n",
        ),
    ] {
        let name = line.split(' ').nth(1).unwrap();
        let before = sv.cvar(name).to_string();
        assert_eq!(console(&mut sv, line), says);
        assert_eq!(sv.cvar(name), before);
    }
}

/// An `exec` or a `vstr` that runs itself ends with a line and leaves the
/// server up; the lines around it still run, and so does the next drain's.
/// A `wait` holds what follows for a frame.
#[test]
fn cod4_a_config_that_runs_itself_ends() {
    let home = tempfile::tempdir().unwrap();
    let mut sv = bare(home.path());
    let main = home.path().join("main");
    std::fs::create_dir_all(&main).unwrap();
    std::fs::write(main.join("loop.cfg"), "exec loop\nexec loop\nset ran 1\n").unwrap();
    std::fs::write(main.join("held.cfg"), "set a1 1\nwait\nset a2 1\n").unwrap();
    console(&mut sv, "set again \"vstr again; vstr again\"");
    for _ in 0..2 {
        let text = console(&mut sv, "vstr again");
        assert_eq!(text.matches("skipped").count(), 1, "{text}");
        sv.set_cvar("ran", "0");
        let text = console(&mut sv, "exec loop");
        assert_eq!(text.matches("exec loop: skipped").count(), 1, "{text}");
        assert_eq!(text.matches("execing").count(), 64, "{text}");
        assert_eq!(sv.cvar("ran"), "1");
    }
    sv.push_console("exec loop; set after 1");
    sv.push_console("exec held; set a3 1");
    sv.run_console();
    assert_eq!((sv.cvar("after"), sv.cvar("a1")), ("1", ""));
    sv.set_cvar("a3", "");
    sv.push_console("exec held; set a3 1");
    sv.run_console();
    assert_eq!((sv.cvar("a1"), sv.cvar("a2"), sv.cvar("a3")), ("1", "", ""));
    sv.run_console();
    assert_eq!((sv.cvar("a2"), sv.cvar("a3")), ("1", "1"));
}

/// `exec` (`Cmd_Exec_f` 0x81121a2): a zone's rawfile before the disk,
/// `config_mp.cfg` off the disk
/// alone, a miss printed as typed (the retail run's answers).
#[test]
fn cod4_exec_reads_fastfiles_then_the_disk() {
    let home = tempfile::tempdir().unwrap();
    let mut sv = bare(home.path());
    let main = home.path().join("main");
    std::fs::create_dir_all(&main).unwrap();
    std::fs::write(main.join("vt_loose.cfg"), "set vtl loose\n").unwrap();
    std::fs::write(main.join("ragdoll.cfg"), "set vtr loose\n").unwrap();
    assert_eq!(
        console(&mut sv, "exec vt_loose"),
        "execing vt_loose.cfg from disk\n"
    );
    assert_eq!(sv.cvar("vtl"), "loose");
    // An iwd beside a loose file wins (`pk3::read_search`'s test).
    assert_eq!(
        console(&mut sv, "exec nothere"),
        "^1Error: couldn't exec nothere\n"
    );
    assert_eq!(console(&mut sv, "exec config_mp"), "");
    assert_eq!(
        console(&mut sv, "exec a b"),
        "exec <filename> : execute a script file\n"
    );
    // The zones' rawfile beats the loose `ragdoll.cfg`.
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    sv.set_cvar("sv_pure", "0");
    sv.load(Some(&install)).unwrap();
    assert_eq!(
        console(&mut sv, "exec ragdoll"),
        "execing ragdoll.cfg from fastfile\n"
    );
    assert_eq!(sv.cvar("vtr"), "");
    assert_eq!(
        console(&mut sv, "exec hardcore_settings"),
        "execing hardcore_settings.cfg from fastfile\n"
    );
}

/// `sv_minPing` and `sv_maxPing` hold an off-LAN connect only: the
/// in-process challenge ping is 0, under a `sv_minPing` of 100
/// (`SV_DirectConnect`, 0x8171847).
#[test]
fn cod4_min_ping_refuses_only_off_the_lan() {
    let (mut sv, mut probes, now) = bare_joined(2);
    sv.set_cvar("sv_minPing", "100");
    let connect = |p: &mut Probe, sv: &mut Cod4Server| {
        let challenge = format!("getchallenge 0 \"{}\"", vcod_cod4::net::conn::KEY_HASH);
        let reply = p.oob(sv, challenge.as_bytes(), now);
        let text = String::from_utf8_lossy(&reply[0][4..]).into_owned();
        let c: i32 = text.split_whitespace().nth(1).unwrap().parse().unwrap();
        let line = format!(
            "connect \"\\name\\far\\protocol\\6\\challenge\\{c}\\qport\\{}\"",
            p.qport
        );
        let replies = p.oob(sv, line.as_bytes(), now);
        String::from_utf8_lossy(&replies[0][4..]).into_owned()
    };
    // 203.0.113.0/24 is no private range and none of the host's.
    probes[0].addr = std::net::SocketAddr::from(([203, 0, 113, 7], 28970));
    assert_eq!(
        connect(&mut probes[0], &mut sv),
        "error\nEXE_ERR_HIGH_PING_ONLY"
    );
    // A qport of its own: under the live client's, another challenge is
    // refused while he is heard from (vcod's guard, cod4-handshake.md 9).
    probes[0].addr = std::net::SocketAddr::from(([127, 0, 0, 1], 28970));
    probes[0].qport = 4970;
    assert!(connect(&mut probes[0], &mut sv).starts_with("connectResponse"));
}

/// Past its gamestate an off-LAN client still out of the world is next due
/// a second on (`SV_SendMessageToClient`, 0x8178bd1; retail's second
/// fragment came 957 ms after the first off the LAN), a LAN one the next
/// frame.
#[test]
fn cod4_an_idle_off_lan_client_waits_a_second() {
    let (mut sv, _, now) = bare_joined(2);
    for (slot, ip, next) in [(2u32, [203, 0, 113, 9], 1000), (3, [127, 0, 0, 1], -1)] {
        let mut p = Probe::new("far", slot, 28980 + slot as u16, 0, &[]);
        p.addr = std::net::SocketAddr::from((ip, 28980 + slot as u16));
        p.join(&mut sv, now);
        let svs = sv.core.sv_time_ms;
        let pkt = p.packet(svs);
        sv.handle_packet(p.addr, &pkt, now);
        let c = sv.core.clients[slot as usize].as_ref().unwrap();
        assert_eq!(c.state, State::Primed, "{ip:?}");
        assert_eq!(c.link.next_message_ms - svs, next, "{ip:?}");
    }
    // The hint of the cap: once a delta frame in the world is held back.
    let c = sv.core.clients[2].as_mut().unwrap();
    (c.state, c.delta_message) = (State::Active, c.gamestate_message + 1);
    let ops: Vec<u8> = (0..700u32).map(|i| (i * i) as u8).collect();
    for (rate, bytes, told) in [
        ("25000", 700, false),
        ("5000", 50, false),
        ("5000", 700, true),
    ] {
        sv.set_cvar("sv_maxRate", rate);
        sv.transmit(2, ops[..bytes].to_vec());
        let got = sv.core.rate_cap_told;
        assert_eq!(got, told, "{bytes} bytes at sv_maxRate {rate}");
    }
}

/// A client in the world more than 28 messages past its last acknowledge,
/// LAN or not, is next due `irand(0, 2^n) * snapshotMsec` on, n climbing to
/// 8; one 28 behind, or any other, is paced by its link
/// (`SV_SendMessageToClient`, 0x8178c1a; cod4-server-frame.md 12).
#[test]
fn cod4_an_unacking_client_backs_off() {
    let (mut sv, mut probes, mut now) = bare_joined(2);
    // On past 28 messages: an acknowledge under 0 counts as none.
    run_ms(&mut sv, &mut probes, &mut now, 2_000);
    let svs = sv.core.sv_time_ms;
    let c = sv.core.clients[0].as_mut().unwrap();
    assert_eq!(c.state, State::Active);
    c.delta_message = c.link.netchan.outgoing_sequence as i32 - 28;
    assert!(c.delta_message >= 0);
    sv.transmit(0, Vec::new());
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!((c.link.next_message_ms, c.extra.stall_exp), (svs - 1, 0));
    let msec = c.rates.snapshot_msec;
    let mut longest = 0;
    for n in 0..12u32 {
        sv.transmit(0, Vec::new());
        let c = sv.core.clients[0].as_ref().unwrap();
        let wait = c.link.next_message_ms - svs;
        assert!((0..msec << n.min(8)).contains(&wait), "{n}: {wait}");
        assert_eq!((wait % msec, c.extra.stall_exp), (0, (n + 1).min(8)));
        longest = longest.max(wait);
    }
    assert!(longest >= 2 * msec, "{longest}");
    let c = sv.core.clients[0].as_mut().unwrap();
    c.delta_message = c.link.netchan.outgoing_sequence as i32 - 1;
    sv.transmit(0, Vec::new());
    let c = sv.core.clients[0].as_ref().unwrap();
    assert_eq!((c.link.next_message_ms, c.extra.stall_exp), (svs - 1, 0));
}
