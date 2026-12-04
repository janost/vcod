//! `probe_engine_dvars.gsc` on ours against retail `cod2_lnxded` 1.3
//! (`crates/cod2/tests/fixtures/dvars/toujane_engine.txt`, cod2-protocol.md
//! 15.4.1.1): engine, `BG_RegisterDvars` and bool dvars set off their
//! domains on the command line and from the script, then queried and set
//! over rcon; and the latch the console's set holds for the next load
//! (`toujane_latch.txt`, 15.4.1.2). Needs `COD2_DIR`.

use std::rc::Rc;
use std::time::{Duration, Instant};

use super::Cod2Server;

const GSC: &str = include_str!("../../../cod2/tests/fixtures/dvars/probe_engine_dvars.gsc");
const RETAIL: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane_engine.txt");
const LATCH: &str = include_str!("../../../cod2/tests/fixtures/dvars/toujane_latch.txt");

/// The rcon commands whose replies vcod does not model yet: a colour
/// dvar's domain line.
const UNMODELLED: &[&str] = &["g_TeamColor_Allies"];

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

/// `capture`'s rcon blocks: `# rcon <command>`, then its reply's lines.
fn rcon_blocks(capture: &str) -> Vec<(&str, String)> {
    let mut blocks: Vec<(&str, String)> = Vec::new();
    for l in capture.lines() {
        if let Some(cmd) = l.strip_prefix("# rcon ") {
            blocks.push((cmd, String::new()));
        } else if let Some(reply) = l.strip_prefix("< ") {
            let b = &mut blocks.last_mut().expect("a command").1;
            b.push_str(reply);
            b.push('\n');
        }
    }
    let sent = made_by(capture, "RCON");
    let sent = sent.split('|').filter(|c| !c.starts_with("sleep:"));
    assert_eq!(blocks.len(), sent.count());
    blocks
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

/// Each `+set` read back after the registrations, each script set read
/// back after it, the console's two lines for each script set refused, and
/// each rcon reply: the domain, flag and latch refusals included.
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
        if UNMODELLED.contains(&cmd) {
            continue;
        }
        assert_eq!(exec(&mut sv, cmd), reply, "rcon {cmd}");
    }
}

/// `sv_maxclients` and `g_gametype` latched over rcon go live at a
/// `fast_restart`, which keeps the running gametype, and at a
/// `map_restart` or `map`, which load the latched one. The restarts'
/// replies (the game's init lines) are not compared.
#[test]
fn a_latched_dvar_waits_for_the_next_load_like_retail() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let mut sv = probe_server(fs, &[]);
    for (cmd, reply) in rcon_blocks(LATCH) {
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
