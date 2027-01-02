//! Retail's drop ring (`vcod-cod2`'s `dropring/*.txt`, cod2-combat.md 6.3.1) replayed through
//! `Cod2Level` under the same `probe_dropring.gsc`: each drop logs which earlier drops `isDefined`
//! still finds.

use std::collections::BTreeSet;
use std::rc::Rc;

use crate::game::cod2::Cod2Level;
use crate::game::cod2_replay::{Capture, load_probe, parse};

const GSC: &str = include_str!("../../../cod2/tests/fixtures/dropring/probe_dropring.gsc");
const CAP2: &str = include_str!("../../../cod2/tests/fixtures/dropring/toujane-cap2.txt");
const CMD0: &str = include_str!("../../../cod2/tests/fixtures/dropring/toujane-cmd0.txt");
const CMD33: &str = include_str!("../../../cod2/tests/fixtures/dropring/toujane-cmd33.txt");
const SET0: &str = include_str!("../../../cod2/tests/fixtures/dropring/toujane-set0.txt");

/// One `PROBE drop` line.
#[derive(Debug, PartialEq)]
struct Drop {
    time: i32,
    ent: u32,
    /// `isDefined` of each earlier drop right after this one, `1` or `0`.
    alive: String,
}

/// A log's `PROBE cvar` lines and its drops.
#[derive(Debug, Default, PartialEq)]
struct Log {
    cvar: Vec<String>,
    drops: Vec<Drop>,
}

impl Log {
    /// A log line past its `PROBE `.
    fn line(&mut self, text: &str) {
        let w: Vec<&str> = text.split_whitespace().collect();
        match w.first() {
            Some(&"cvar") => self.cvar.push(w.join(" ")),
            Some(&"drop") => self.drops.push(Drop {
                time: w[2].parse().unwrap(),
                ent: w[4].parse().unwrap(),
                alive: w
                    .iter()
                    .position(|t| *t == "alive")
                    .and_then(|i| w.get(i + 1))
                    .map_or(String::new(), |s| s.to_string()),
            }),
            _ => {}
        }
    }

    /// Which drops (by order) `present` holds.
    fn held(&self, present: &BTreeSet<u32>) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.drops.len())
            .filter(|&k| present.contains(&self.drops[k].ent))
            .collect();
        out.sort();
        out
    }
}

/// Each snapshot's (or frame's) time and the entity numbers it holds.
type Frames = Vec<(i32, BTreeSet<u32>)>;

/// The capture, its drops, and the entities each snapshot holds.
fn capture(text: &str) -> (Capture, Log, Frames) {
    let cap = parse(text);
    let mut log = Log::default();
    for line in &cap.probes {
        log.line(line);
    }
    let snaps = (cap.side.snaps.iter())
        .map(|s| (s.time, s.ents.keys().copied().collect()))
        .collect();
    (cap, log, snaps)
}

/// Ours over the capture's steps: the log, and the entities each frame
/// holds by its time.
fn replay(c: &Capture) -> Option<(Log, Frames)> {
    let fs = vcod_common::testing::cod2_fs()?;
    let first = c.side.snaps[0].time;
    let mut level = load_probe(
        Rc::new(fs),
        "mp_toujane",
        "probe_dropring",
        GSC,
        &c.cvars,
        first - 2000,
    );
    level.connect(0, "vcodmoves");
    let mut now = first - 1950;
    level.run_frame(now);
    level.begin(0);
    let mut frames = Vec::new();
    let cmds = &c.side.cmds;
    let mut ci = 0;
    let done = |level: &Cod2Level| {
        level
            .rt
            .host
            .game_log
            .iter()
            .any(|(_, t)| t.contains("PROBE dropring done"))
    };
    while !done(&level) && now < first + 15_000 {
        now += 50;
        while ci < cmds.len() && cmds[ci].server_time <= now {
            level.client_think(0, &cmds[ci]);
            ci += 1;
        }
        level.run_frame(now);
        frames.push((now, level.world_entities(now).into_keys().collect()));
    }
    let mut log = Log::default();
    for (_, t) in &level.rt.host.game_log {
        if let Some((_, probe)) = t.split_once("PROBE ") {
            log.line(probe);
        }
    }
    Some((log, frames))
}

/// The diffs between retail's run and ours: the cvar reads, each drop's
/// survivors, and the drops each drop's frame holds.
fn diffs(text: &str) -> Option<Vec<String>> {
    let (c, retail, snaps) = capture(text);
    let (ours, frames) = replay(&c)?;
    let mut out = Vec::new();
    if ours.cvar != retail.cvar {
        out.push(format!(
            "cvar: ours {:?} retail {:?}",
            ours.cvar, retail.cvar
        ));
    }
    if ours.drops.len() != retail.drops.len() {
        out.push(format!(
            "drops: ours {} retail {}",
            ours.drops.len(),
            retail.drops.len()
        ));
    }
    for (k, (a, r)) in ours.drops.iter().zip(&retail.drops).enumerate() {
        if a.alive != r.alive {
            out.push(format!(
                "drop {k} alive: ours {:?} retail {:?}",
                a.alive, r.alive
            ));
        }
        let held = |snaps: &[(i32, BTreeSet<u32>)], log: &Log, t: i32| {
            snaps
                .iter()
                .find(|(s, _)| *s == t)
                .map(|(_, p)| log.held(p))
        };
        let (a_held, r_held) = (held(&frames, &ours, a.time), held(&snaps, &retail, r.time));
        if r_held.is_some() && a_held != r_held {
            out.push(format!(
                "drop {k} frame holds: ours {a_held:?} retail {r_held:?}"
            ));
        }
    }
    Some(out)
}

fn gate(text: &str) {
    let Some(d) = diffs(text) else {
        return;
    };
    assert!(d.is_empty(), "{} diffs:\n{}", d.len(), d.join("\n"));
}

/// The third drop frees the second, the farther from the client, the fourth the first.
#[test]
fn retail_drop_ring_eviction_replays_on_the_cod2_server() {
    let (_, log, snaps) = capture(CAP2);
    let alive: Vec<&str> = log.drops.iter().map(|d| d.alive.as_str()).collect();
    assert_eq!(alive, ["", "1", "10", "001"]);
    let (t, ref snap) = *snaps.iter().find(|(t, _)| *t == log.drops[2].time).unwrap();
    assert_eq!(log.held(snap), [0, 2], "retail's snapshot at {t}");
    gate(CAP2);
}

#[test]
fn a_command_line_drop_ring_size_off_the_domain_is_clamped() {
    gate(CMD0);
    gate(CMD33);
}

#[test]
fn a_script_drop_ring_size_off_the_domain_is_refused() {
    gate(SET0);
}
