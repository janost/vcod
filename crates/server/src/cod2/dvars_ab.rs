//! The engine dvars of CoD2 against retail (cod2-protocol.md 15.4.1.1 to
//! 15.4.1.8): `probe_engine_dvars.gsc` (domains, flags, latches),
//! `probe_slots.gsc` (a latched or script-set `sv_maxclients` and
//! `g_gametype`), `probe_serverinfo.gsc` (configstrings 0 and 1),
//! `probe_mirror.gsc` (the dvar mirror) and the colour dvars' sets, on the
//! captures' own command and rcon lines (`crates/cod2/tests/fixtures/dvars/`).

use std::rc::Rc;
use std::time::{Duration, Instant};

use super::Cod2Server;

const GSC: &str = include_str!("../../../cod2/tests/fixtures/dvars/probe_engine_dvars.gsc");
const RETAIL: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane_engine.txt");
const COLOUR: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane_colour.txt");
const LATCH: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane_latch.txt");
const SLOTS_GSC: &str = include_str!("../../../cod2/tests/fixtures/dvars/probe_slots.gsc");
const SLOTS: [&str; 7] = [
    include_str!("../../../cod2/tests/fixtures/dvars/toujane_slots_restart.txt"),
    include_str!("../../../cod2/tests/fixtures/dvars/toujane_slots_fast.txt"),
    include_str!("../../../cod2/tests/fixtures/dvars/toujane_slots_gametype.txt"),
    include_str!("../../../cod2/tests/fixtures/dvars/toujane_slots_raise.txt"),
    include_str!("../../../cod2/tests/fixtures/dvars/toujane_slots_script.txt"),
    include_str!("../../../cod2/tests/fixtures/dvars/toujane_slots_setback.txt"),
    include_str!("../../../cod2/tests/fixtures/dvars/toujane_slots_relatch.txt"),
];
const SERVERINFO_GSC: &str =
    include_str!("../../../cod2/tests/fixtures/dvars/probe_serverinfo.gsc");
const SERVERINFO: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane_serverinfo.txt");
const MIRROR_GSC: &str = include_str!("../../../cod2/tests/fixtures/dvars/probe_mirror.gsc");
const MIRROR: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane_mirror.txt");
const SCRIPT_CS_GSC: &str = include_str!("../../../cod2/tests/fixtures/dvars/probe_script_cs.gsc");
const SCRIPT_CS: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane_script_cs.txt");

/// `capture`'s `made by:` line's quoted `name='...'` value.
fn made_by(capture: &str, name: &str) -> String {
    let line = capture
        .lines()
        .find(|l| l.starts_with("# made by:"))
        .expect("a made by line");
    let start = line.find(&format!("{name}='")).expect(name) + name.len() + 2;
    let len = line[start..].find('\'').expect("a closing quote");
    line[start..start + len].to_string()
}

/// `capture`'s blocks: `# rcon <command>` or `# oob <packet>` (the
/// `oob` flag), then its reply's lines.
fn blocks(capture: &str) -> Vec<(bool, &str, String)> {
    let mut blocks: Vec<(bool, &str, String)> = Vec::new();
    for l in capture.lines() {
        if let Some(cmd) = l.strip_prefix("# rcon ") {
            blocks.push((false, cmd, String::new()));
        } else if let Some(packet) = l.strip_prefix("# oob ") {
            blocks.push((true, packet, String::new()));
        } else if let Some(reply) = l.strip_prefix("< ") {
            let b = &mut blocks.last_mut().expect("a command").2;
            b.push_str(reply);
            b.push('\n');
        }
    }
    let sent = made_by(capture, "RCON");
    let sent = sent.split('|').filter(|c| !c.starts_with("sleep:"));
    assert_eq!(blocks.len(), sent.count());
    blocks
}

/// `capture`'s rcon blocks: `# rcon <command>`, then its reply's lines.
fn rcon_blocks(capture: &str) -> Vec<(&str, String)> {
    blocks(capture)
        .into_iter()
        .map(|(oob, cmd, reply)| {
            assert!(!oob, "{cmd}");
            (cmd, reply)
        })
        .collect()
}

/// `cmd` on the console, its reply's text.
fn exec(sv: &mut Cod2Server, cmd: &str) -> String {
    let mut out = crate::rcon::Redirect::default();
    sv.exec(cmd, &mut out);
    out.finish()
        .iter()
        .map(|p| p.strip_prefix("print\n").unwrap_or(p))
        .collect()
}

/// The probe's server on mp_toujane, retail's 20 slots, with `sets` on its
/// command line, loaded and run until the probe is done.
fn probe_server(fs: vcod_common::pk3::Pk3Fs, sets: &[(&str, &str)]) -> Cod2Server {
    let fs = Rc::new(fs);
    let now = Instant::now();
    let mut cfg = super::tests::cfg("mp_toujane");
    cfg.gametype = "probe_engine_dvars".into();
    cfg.hostname = "CoD2Host".into();
    cfg.max_clients = 20;
    cfg.gametype_script = Some((
        "maps/mp/gametypes/probe_engine_dvars".into(),
        GSC.to_string(),
    ));
    let mut sv = Cod2Server::new(cfg, 7, now);
    sv.exec_default_cfg(&*fs);
    for (k, v) in sets {
        sv.set_cvar(k, v);
    }
    sv.load(Some(fs)).expect("load probe_engine_dvars");
    let mut t = now;
    let done = |sv: &Cod2Server| {
        sv.game
            .level
            .as_ref()
            .is_some_and(|l| l.rt.script_log().iter().any(|l| l.contains("PROBE done")))
    };
    for _ in 0..20 {
        if done(&sv) {
            break;
        }
        t += Duration::from_millis(50);
        sv.tick_frames(t, 1);
    }
    sv
}

/// Each `+set`, script set and rcon reply, the refusals included.
#[test]
fn the_engine_dvars_keep_their_domains_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let srv = made_by(RETAIL, "SRV");
    let w: Vec<&str> = srv.split_whitespace().collect();
    let sets: Vec<(&str, &str)> = w.chunks(3).map(|t| (t[1], t[2])).collect();
    assert_eq!(sets.len(), 15, "{sets:?}");
    let mut sv = probe_server(fs, &sets);
    let level = sv.game.level.as_ref().expect("a level");
    assert!(level.rt.aborts().is_empty(), "{:?}", level.rt.aborts());
    let ours: Vec<&str> = level
        .rt
        .script_log()
        .iter()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("PROBE"))
        .collect();
    let retail: Vec<&str> = RETAIL.lines().filter(|l| l.starts_with("PROBE")).collect();
    assert_eq!(ours, retail);
    let refused: String = retail
        .iter()
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w[1] == "set")
                .then(|| level.rt.host.cvars.refusal(w[2], w[3]))
                .flatten()
        })
        .collect();
    let console: String = RETAIL
        .lines()
        .filter_map(|l| l.strip_prefix("> "))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(refused, console);
    for (cmd, reply) in rcon_blocks(RETAIL) {
        assert_eq!(exec(&mut sv, cmd), reply, "rcon {cmd}");
    }
}

/// As bytes over 255, a missing component 0, a fifth dropped, on the command
/// line and over rcon.
#[test]
fn a_colour_dvar_set_reads_back_quantized_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let srv = made_by(COLOUR, "SRV");
    let sets: Vec<(&str, &str)> = srv
        .split("+set ")
        .filter(|t| !t.is_empty())
        .map(|t| {
            let (name, value) = t.trim().split_once(' ').expect("a name and a value");
            (name, value.trim_matches('"'))
        })
        .collect();
    assert_eq!(sets.len(), 2, "{sets:?}");
    let mut sv = probe_server(fs, &sets);
    let level = sv.game.level.as_ref().expect("a level");
    assert!(level.rt.aborts().is_empty(), "{:?}", level.rt.aborts());
    for (cmd, reply) in rcon_blocks(COLOUR) {
        assert_eq!(exec(&mut sv, cmd), reply, "rcon {cmd}");
    }
}

/// A `fast_restart` keeps the running gametype, a `map_restart` or `map` loads
/// the latched one. The restarts' own replies are not compared.
#[test]
fn a_latched_dvar_waits_for_the_next_load_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut sv = probe_server(fs, &[]);
    for (cmd, reply) in rcon_blocks(LATCH) {
        sv.tick_frames(Instant::now(), 1);
        let ours = exec(&mut sv, cmd);
        if cmd == "map_restart" {
            assert_eq!(sv.game.cfg.gametype, "sd", "the latched gametype loads");
        }
        if cmd.contains("restart") || cmd.starts_with("map ") {
            continue;
        }
        assert_eq!(ours, reply, "rcon {cmd}");
    }
}

/// Whether `cmd` loads a level: its reply is the load's lines.
fn loads(cmd: &str) -> bool {
    cmd.contains("restart") || cmd.starts_with("map ")
}

/// `status`'s slots and names.
fn status_slots(reply: &str) -> Vec<(String, String)> {
    reply
        .lines()
        .skip_while(|l| !l.starts_with("---"))
        .skip(1)
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w.len() > 4).then(|| (w[0].to_string(), w[4].to_string()))
        })
        .collect()
}

/// A `getstatus` or `getinfo` reply's keys this gate reads, and the
/// players' names.
fn oob_keys(reply: &str) -> (Vec<(&'static str, String)>, Vec<String>) {
    let mut lines = reply.lines().skip(1);
    let info = lines.next().unwrap_or("");
    let keys = ["sv_maxclients", "g_gametype", "gametype", "clients"]
        .into_iter()
        .map(|k| {
            let v = vcod_common::net::info_value_for_key(info, k).unwrap_or("");
            (k, v.to_string())
        })
        .collect();
    let names = lines
        .filter_map(|l| l.split('"').nth(1))
        .map(str::to_string)
        .collect();
    (keys, names)
}

/// `packet` connectionless, its reply's text past the header.
fn ask(sv: &mut Cod2Server, packet: &str, now: Instant) -> String {
    let from = std::net::SocketAddr::from(([127, 0, 0, 1], 28999));
    sv.core.outbox.clear();
    sv.handle_packet(from, &vcod_cod2::net::oob::packet(packet), now);
    let (_, reply) = sv.core.outbox.drain(..).next().expect("a reply");
    let body = vcod_cod2::net::oob::payload(&reply).expect("an oob reply");
    vcod_common::text::latin1(body)
}

/// The probe's PROBE lines on the level running now.
fn probe_lines(sv: &Cod2Server) -> Vec<String> {
    sv.game.level.as_ref().map_or(Vec::new(), |l| {
        (l.rt.script_log().iter())
            .map(|l| l.trim().to_string())
            .filter(|l| l.starts_with("PROBE"))
            .collect()
    })
}

/// A server on mp_toujane running `gsc` as the gametype `name`, retail's
/// 20 slots, its config executed and not yet loaded.
fn gametype_server(name: &str, gsc: &str, fs: &vcod_common::pk3::Pk3Fs, t: Instant) -> Cod2Server {
    let mut cfg = super::tests::cfg("mp_toujane");
    cfg.gametype = name.into();
    cfg.hostname = "CoD2Host".into();
    cfg.max_clients = 20;
    cfg.gametype_script = Some((format!("maps/mp/gametypes/{name}"), gsc.to_string()));
    let mut sv = Cod2Server::new(cfg, 7, t);
    sv.exec_default_cfg(fs);
    sv
}

/// `sv` run on 50 ms frames for `secs`.
fn run_for(sv: &mut Cod2Server, t: &mut Instant, secs: f32) {
    for _ in 0..(secs * 20.0) as usize {
        *t += Duration::from_millis(50);
        sv.tick_frames(*t, 1);
    }
}

/// cod2-protocol.md 15.4.1.3, 15.4.1.4: a `map_restart` or `map` lifts the count to the
/// test clients, a `fast_restart` cuts the slots and the next one spawns.
#[test]
fn a_latched_sv_maxclients_goes_live_at_each_load_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    for capture in SLOTS {
        let what = capture.lines().nth(2).unwrap_or("");
        let mut t = Instant::now();
        let mut sv = gametype_server("probe_slots", SLOTS_GSC, &fs, t);
        let srv = if capture.lines().nth(1).is_some_and(|l| l.contains("SRV='")) {
            made_by(capture, "SRV")
        } else {
            String::new()
        };
        let w: Vec<&str> = srv.split_whitespace().collect();
        for set in w.chunks(3) {
            sv.set_cvar(set[1], set[2]);
        }
        sv.load(Some(fs.clone())).expect("load probe_slots");
        run_for(&mut sv, &mut t, 2.5);
        let mut ours = Vec::new();
        let rcon = made_by(capture, "RCON");
        let mut blocks = blocks(capture).into_iter();
        for item in rcon.split('|') {
            if let Some(secs) = item.strip_prefix("sleep:") {
                run_for(&mut sv, &mut t, secs.parse().expect("seconds"));
                continue;
            }
            let (oob, cmd, reply) = blocks.next().expect("a block");
            if oob {
                t += Duration::from_millis(50);
                assert_eq!(
                    oob_keys(&ask(&mut sv, cmd, t)),
                    oob_keys(&reply),
                    "{what}: {cmd}"
                );
                continue;
            }
            if loads(cmd) {
                ours.extend(probe_lines(&sv));
                exec(&mut sv, cmd);
                continue;
            }
            let got = exec(&mut sv, cmd);
            if cmd == "status" {
                assert_eq!(status_slots(&got), status_slots(&reply), "{what}: {cmd}");
            } else {
                assert_eq!(got, reply, "{what}: {cmd}");
            }
        }
        ours.extend(probe_lines(&sv));
        let retail: Vec<&str> = capture.lines().filter(|l| l.starts_with("PROBE")).collect();
        assert_eq!(ours, retail, "{what}");
    }
}

/// Configstrings 0 and 1 as a client last got them, and each change since
/// as its `d <index> <value>`.
struct Sent {
    seen: [String; 2],
    commands: Vec<String>,
}

impl Sent {
    fn new(sv: &Cod2Server) -> Self {
        let seen = [0, 1].map(|i| sv.configstring(i).to_string());
        Sent {
            seen,
            commands: Vec::new(),
        }
    }

    fn watch(&mut self, sv: &Cod2Server) {
        for i in 0..2 {
            if sv.configstring(i) != self.seen[i] {
                self.seen[i] = sv.configstring(i).to_string();
                self.commands.push(format!("d {i} {}", self.seen[i]));
            }
        }
    }
}

/// [`run_for`], watching configstrings 0 and 1 after each frame.
fn run_watching(sv: &mut Cod2Server, t: &mut Instant, secs: f32, sent: &mut Sent) {
    for _ in 0..(secs * 20.0) as usize {
        *t += Duration::from_millis(50);
        sv.tick_frames(*t, 1);
        sent.watch(sv);
    }
}

/// cod2-protocol.md 15.4.1.5: a script's mark and the console's `sets`; configstring 0 or 1 is
/// written again at the next frame's head, and only when a write changed a flagged dvar.
#[test]
fn a_marked_dvar_reaches_the_server_info_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut t = Instant::now();
    let mut sv = gametype_server("probe_serverinfo", SERVERINFO_GSC, &fs, t);
    sv.load(Some(Rc::new(fs))).expect("load probe_serverinfo");
    run_for(&mut sv, &mut t, 1.5);
    let mut sent = Sent::new(&sv);
    let mut ours = Vec::new();
    let rcon = made_by(SERVERINFO, "RCON");
    let mut blocks = blocks(SERVERINFO).into_iter();
    for item in rcon.split('|') {
        if let Some(secs) = item.strip_prefix("sleep:") {
            run_watching(&mut sv, &mut t, secs.parse().expect("seconds"), &mut sent);
            continue;
        }
        let (oob, cmd, reply) = blocks.next().expect("a block");
        if oob {
            let got = ask(&mut sv, cmd, t);
            assert_eq!(got.lines().nth(1), reply.lines().nth(1), "{cmd}");
        } else if loads(cmd) {
            ours.extend(probe_lines(&sv));
            exec(&mut sv, cmd);
            // A `map` tells its clients in the next gamestate, not in a `d`.
            if cmd.starts_with("map ") {
                sent.seen = Sent::new(&sv).seen;
            }
        } else {
            assert_eq!(exec(&mut sv, cmd), reply, "rcon {cmd}");
        }
        sent.watch(&sv);
    }
    ours.extend(probe_lines(&sv));
    let retail: Vec<&str> = SERVERINFO
        .lines()
        .filter(|l| l.starts_with("PROBE"))
        .collect();
    assert_eq!(ours, retail);
    let retail: Vec<&str> = (SERVERINFO.lines())
        .filter_map(|l| l.strip_prefix("C ")?.split_once(' ').map(|(_, c)| c))
        .filter(|c| c.starts_with("d 0 ") || c.starts_with("d 1 "))
        .collect();
    assert_eq!(sent.commands, retail);
}

/// [`run_for`] with a spectator: one packet a frame, a cmd once it holds a
/// gamestate (its `cp` queued then), and each server command it parsed.
fn run_client(
    sv: &mut Cod2Server,
    cl: &mut vcod_cod2::net::Client,
    fs: &vcod_common::pk3::Pk3Fs,
    t: &mut Instant,
    secs: f32,
    got: &mut Vec<String>,
) {
    for _ in 0..(secs * 20.0) as usize {
        let pkt = if cl.parser.gamestate.is_some() {
            let base = cl.parser.snapshot().map_or(0, |s| s.server_time.raw());
            let cmd = cl.idle_cmd(base + super::FRAME_MS);
            cl.build_packets(&[cmd]).unwrap().concat()
        } else {
            cl.build_packets(&[]).unwrap().concat()
        };
        sv.handle_packet(super::tests::addr(), &pkt, *t);
        *t += Duration::from_millis(50);
        sv.tick_frames(*t, 1);
        for (_, p) in sv.take_outgoing() {
            let Ok(Some(parsed)) = cl.receive(&p) else {
                continue;
            };
            if parsed.gamestate {
                let gs = cl.parser.gamestate.as_ref().unwrap();
                fs.clear_references();
                fs.touch("maps/mp/mp_toujane.d3dbsp");
                let cp =
                    vcod_cod2::net::pure::pure_command(fs, gs.checksum_feed, gs.configstring(1));
                cl.add_reliable(&cp);
            }
            got.extend(
                parsed
                    .commands
                    .iter()
                    .map(|(_, c)| vcod_common::text::latin1(c)),
            );
        }
    }
}

/// cod2-protocol.md 15.4.1.7: until a write changes a mirrored dvar. The PROBE
/// lines and every mirror `d`, in order.
#[test]
fn a_fresh_mirrored_dvar_waits_then_takes_the_first_empty_slot_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let mut t = Instant::now();
    let mut sv = gametype_server("probe_mirror", MIRROR_GSC, &fs, t);
    sv.load(Some(fs.clone())).expect("load probe_mirror");
    let mut cl = super::tests::connect(&mut sv, t);
    let mut got = Vec::new();
    let rcon = made_by(MIRROR, "RCON");
    let mut blocks = rcon_blocks(MIRROR).into_iter();
    for item in rcon.split('|') {
        if let Some(secs) = item.strip_prefix("sleep:") {
            let secs = secs.parse().expect("seconds");
            run_client(&mut sv, &mut cl, &fs, &mut t, secs, &mut got);
            continue;
        }
        let (cmd, reply) = blocks.next().expect("a block");
        assert_eq!(exec(&mut sv, cmd), reply, "rcon {cmd}");
    }
    let retail: Vec<&str> = MIRROR.lines().filter(|l| l.starts_with("PROBE")).collect();
    assert_eq!(probe_lines(&sv), retail);
    let (first, last) = vcod_cod2::net::PROTOCOL_118.cs.cvar_names;
    let mirror = first..=vcod_cod2::net::PROTOCOL_118.cs.cvar_values + last - first;
    let in_mirror = |c: &&str| {
        let i = c.strip_prefix("d ").and_then(|c| c.split_once(' '));
        i.and_then(|(i, _)| i.parse().ok())
            .is_some_and(|i| mirror.contains(&i))
    };
    let ours: Vec<&str> = got.iter().map(String::as_str).filter(in_mirror).collect();
    let retail: Vec<&str> = (MIRROR.lines())
        .filter_map(|l| l.strip_prefix("C ")?.split_once(' ').map(|(_, c)| c))
        .filter(in_mirror)
        .collect();
    assert_eq!(ours, retail);
}

/// cod2-protocol.md 15.4.1.8: the `H` command at each call, changed or not.
#[test]
fn a_script_team_score_sends_its_command_and_no_configstring_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let mut t = Instant::now();
    let mut sv = gametype_server("probe_script_cs", SCRIPT_CS_GSC, &fs, t);
    sv.load(Some(fs.clone())).expect("load probe_script_cs");
    let mut cl = super::tests::connect(&mut sv, t);
    let mut got = Vec::new();
    let rcon = made_by(SCRIPT_CS, "RCON");
    for item in rcon.split('|') {
        if let Some(secs) = item.strip_prefix("sleep:") {
            let secs = secs.parse().expect("seconds");
            run_client(&mut sv, &mut cl, &fs, &mut t, secs, &mut got);
        } else {
            exec(&mut sv, item);
        }
    }
    let retail: Vec<&str> = SCRIPT_CS
        .lines()
        .filter(|l| l.starts_with("PROBE"))
        .collect();
    assert_eq!(probe_lines(&sv), retail);
    let ours: Vec<&str> = got
        .iter()
        .map(String::as_str)
        .filter(|c| c.starts_with("H ") || c.starts_with("d "))
        .collect();
    let retail: Vec<&str> = (SCRIPT_CS.lines())
        .filter_map(|l| l.strip_prefix("C ")?.split_once(' ').map(|(_, c)| c))
        .filter(|c| c.starts_with("H ") || c.starts_with("d "))
        .collect();
    assert_eq!(ours, retail);
}

/// Retail's `main/vtest.cfg` and a second run's latched `sv_maxclients`, its `fs_game mods/x`
/// (cod2-protocol.md 17.9).
#[test]
fn writeconfig_matches_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let retail = include_str!("../../../cod2/tests/fixtures/dvars/writeconfig.cfg");
    const BARE: &str = "main() { level.callbackStartGameType = ::start; \
        maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); } start() {}";
    let mut sv = gametype_server("probe_bare", BARE, &fs, Instant::now());
    sv.load(Some(Rc::new(fs))).unwrap();
    let home = tempfile::tempdir().unwrap();
    sv.set_cvar("fs_homepath", &home.path().display().to_string());
    sv.set_cvar("g_logSync", "1");
    let wrote = |file: &str| std::fs::read_to_string(home.path().join(file)).unwrap();
    assert_eq!(
        exec(&mut sv, "writeconfig"),
        "Usage: writeconfig <filename>\n"
    );
    assert_eq!(exec(&mut sv, "writeconfig vtest"), "Writing vtest.cfg.\n");
    assert_eq!(wrote("main/vtest.cfg"), retail);
    assert_eq!(
        exec(&mut sv, "writeconfig ../../esc"),
        "Writing ../../esc.cfg.\nCouldn't write ../../esc.cfg.\n"
    );
    exec(&mut sv, "sv_maxclients 12");
    exec(&mut sv, "seta zz_empty \"\"");
    sv.set_cvar("fs_game", "mods/x");
    exec(&mut sv, "writeconfig sub/mod.txt");
    let waiting = retail.replace("sv_maxclients \"20\"", "sv_maxclients \"12\"");
    assert_eq!(
        wrote("mods/x/sub/mod.txt"),
        waiting + "seta zz_empty \"\"\n"
    );
}
