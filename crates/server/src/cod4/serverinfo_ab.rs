//! A script's `setDvar` and `makeDvarServerInfo` mid-level against
//! `getstatus`, the console's `serverinfo` and `systeminfo` and a client's
//! configstrings 0, 1 and the dvar mirror: retail 1.7's take
//! (`net/serverinfo-1.7.txt`, cod4-handshake.md 2.1) replayed on the same
//! probe, one in-process client joined. Needs `COD4_DIR`.

use std::time::Instant;

use super::test_harness::Probe;
use super::vote_tests::{run_ms, step};
use super::*;
use crate::rcon::Redirect;

static PROBE: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/serverinfo");
const TAKE: &str = include_str!("../../../cod4/tests/fixtures/net/serverinfo-1.7.txt");

/// The value of `<name>='...'` on the take's `made by:` line.
fn made_by(name: &str) -> &'static str {
    let line = TAKE.lines().nth(1).expect("the made by line");
    let from = line.find(&format!("{name}='")).expect(name) + name.len() + 2;
    let len = line[from..].find('\'').expect("closing quote");
    &line[from..from + len]
}

/// The take's replies, one per item that is not a `sleep:`: whether it
/// was an `oob:`, the command, the reply's text.
fn blocks() -> Vec<(bool, &'static str, String)> {
    let mut out: Vec<(bool, &str, String)> = Vec::new();
    for l in TAKE.lines() {
        if let Some(c) = l.strip_prefix("# oob ") {
            out.push((true, c, String::new()));
        } else if let Some(c) = l.strip_prefix("# rcon ") {
            out.push((false, c, String::new()));
        } else if let (Some(r), Some(b)) = (l.strip_prefix("< "), out.last_mut()) {
            b.2.push_str(r);
            b.2.push('\n');
        }
    }
    out
}

/// `info` without the pairs the runs differ in by setup: retail's
/// `fs_game` (the probe's mod) and `getstatus`' `mod`.
fn bare(info: &str) -> String {
    let mut out = vcod_common::net::connectionless::Info::new();
    let fields: Vec<&str> = info.split('\\').skip(1).collect();
    for kv in fields.chunks(2) {
        if let [k, v] = kv
            && !matches!(*k, "fs_game" | "mod")
        {
            out.set(k, v);
        }
    }
    out.to_string()
}

/// A console reply without the lines the runs differ in by setup: the
/// mod, the iwds and fastfiles referenced, the server id.
fn bare_lines(reply: &str) -> String {
    reply
        .lines()
        .filter(|l| {
            !["fs_game", "sv_referenced", "sv_serverid"]
                .iter()
                .any(|k| l.starts_with(k))
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

/// The `d` commands: 0 without the setup's pairs, 1 as its index alone,
/// the ambient's 821 without its time (the level time `ambientPlay` ran
/// at, which the runs differ in by how long the server had been up), the
/// rest as they are.
fn info_commands<'a>(cmds: impl Iterator<Item = &'a str>) -> Vec<String> {
    cmds.filter_map(|c| {
        let (i, v) = c.strip_prefix("d ")?.split_once(' ')?;
        match i.parse::<usize>().ok()? {
            0 => Some(format!("d 0 {}", bare(v))),
            1 => Some("d 1".into()),
            821 => Some(format!("d 821 {}", v.split("\\t\\").next()?)),
            i => Some(format!("d {i} {v}")),
        }
    })
    .collect()
}

/// The take's gamestate mirror (its `G` lines): slots 20..275 by index,
/// empty where it has none.
fn retail_mirror() -> Vec<String> {
    let mut block = vec![String::new(); 256];
    for l in TAKE.lines() {
        if let Some((i, v)) = l.strip_prefix("G ").and_then(|g| g.split_once(' ')) {
            block[i.parse::<usize>().unwrap() - 20] = v.to_string();
        }
    }
    block
}

/// The engine's mirror at a spawn whose scripts made no mirrored dvar is
/// retail's on the probe level slot for slot: the 90 engine dvars sorted
/// at their defaults, 110 on empty (cod4-handshake.md 2.1.2).
#[test]
fn a_bare_levels_mirror_is_the_engines_like_retail() {
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "CoD4Host".into(),
            max_clients: 24,
        },
        7,
    );
    sv.load(None).unwrap();
    assert_eq!(sv.core.configstrings[20..276], retail_mirror()[..]);
}

/// Retail's take on the same probe: `getstatus` and the console read the
/// dvars at once, a script's mark included; configstrings 0, 1 and the
/// mirror go out again at the next frame's head only when a write changed
/// a dvar with that bit, the mirror one dvar's name then its value; a
/// fresh dvar's registration changes none, and at the next mirrored write
/// it takes the first empty slot; a value that is a constant configstring's
/// text writes past that slot; a `fast_restart` clears every mark and
/// writes neither configstring, its new server id going out in `d 1` at the
/// head after, and of the level's own slots sends only the two its
/// `G_InitGame` changed, fog 9 and the ambient 821: not 11, which only
/// `setGameEndTime` writes, nor the weapon list 2258 and items 2314, which
/// keep their text (cod4-handshake.md 2.1.3).
#[test]
fn a_scripts_serverinfo_dvar_reaches_getstatus_and_configstrings_like_retail() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "CoD4Host".into(),
            max_clients: 24,
        },
        7,
    );
    sv.set_cvar("sv_pure", "0");
    sv.set_script_overrides(std::path::PathBuf::from(&*PROBE));
    sv.load(Some(&install)).unwrap();
    let mut now = Instant::now();
    let mut probes = vec![Probe::new("vcodprobe", 0, 28961, 0, &[])];
    probes[0].connect_at = sv.core.sv_time_ms + 1000;
    while probes[0].snapshots().is_empty() {
        assert!(
            sv.core.sv_time_ms < 60_000,
            "the client never got a snapshot"
        );
        step(&mut sv, &mut probes, &mut now);
    }
    assert_eq!(sv.core.configstrings[20..276], retail_mirror()[..]);
    let asker: SocketAddr = "127.0.0.1:28999".parse().unwrap();
    let mut blocks = blocks().into_iter();
    for item in made_by("RCON").split('|') {
        if let Some(secs) = item.strip_prefix("sleep:") {
            let ms = (secs.parse::<f32>().unwrap() * 1000.0) as i32;
            run_ms(&mut sv, &mut probes, &mut now, ms);
            continue;
        }
        let (oob, cmd, reply) = blocks.next().expect("a reply block");
        if oob {
            let d = [&[0xff; 4][..], cmd.as_bytes()].concat();
            sv.handle_packet(asker, &d, now);
            let got: Vec<String> = sv
                .take_outgoing()
                .into_iter()
                .filter(|(to, _)| *to == asker)
                .map(|(_, p)| String::from_utf8_lossy(&p[4..]).into_owned())
                .collect();
            let ours = got.first().and_then(|g| g.lines().nth(1)).map(bare);
            assert_eq!(ours, reply.lines().nth(1).map(bare), "{cmd}");
            continue;
        }
        let mut out = Redirect::default();
        sv.exec(cmd, &mut out);
        let ours: String = out
            .finish()
            .iter()
            .map(|t| t.strip_prefix("print\n").unwrap_or(t).to_string())
            .collect();
        if matches!(cmd, "serverinfo" | "systeminfo") {
            assert_eq!(bare_lines(&ours), bare_lines(&reply), "rcon {cmd}");
        }
    }
    let ours = probes[0].server_commands();
    let retail: Vec<&str> = TAKE
        .lines()
        .filter_map(|l| l.strip_prefix("C ")?.split_once(' ').map(|(_, c)| c))
        .collect();
    assert_eq!(
        info_commands(ours.iter().map(String::as_str)),
        info_commands(retail.into_iter()),
        "{ours:#?}"
    );
}
