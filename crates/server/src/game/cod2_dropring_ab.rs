//! Retail's drop ring (`vcod-cod2`'s `dropring/*.txt`,
//! docs/research/cod2-combat.md 6.3.1) replayed through `Cod2Level` under
//! the same `probe_dropring.gsc`: a client drops mp40s from spots along y,
//! and each drop logs which earlier drops `isDefined` still finds. Each
//! capture's `+set`s come from its `made by:` line. Ours must log the same
//! `g_maxDroppedWeapons` reads and the same survivors, and its frame of each
//! drop must hold the drops retail's snapshot of that frame held.
//! Needs `COD2_DIR`.

use std::collections::BTreeSet;
use std::rc::Rc;

use vcod_cod2::net::UserCmd2;

use crate::game::cod2::Cod2Level;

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
    fn line(&mut self, text: &str) {
        let Some(at) = text.find("PROBE ") else {
            return;
        };
        let w: Vec<&str> = text[at + 6..].split_whitespace().collect();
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

struct Capture {
    /// The recipe's `+set name value`s.
    sets: Vec<(String, String)>,
    cmds: Vec<UserCmd2>,
    /// The first snapshot's time: the spawn.
    first: i32,
    snaps: Frames,
    log: Log,
}

fn parse(text: &str) -> Capture {
    let mut c = Capture {
        sets: Vec::new(),
        cmds: Vec::new(),
        first: 0,
        snaps: Vec::new(),
        log: Log::default(),
    };
    let mut present = BTreeSet::new();
    for line in text.lines() {
        if let Some(how) = line.strip_prefix("# made by: ") {
            let mut w = how.split_whitespace().map(|t| t.trim_end_matches(')'));
            while let Some(t) = w.next() {
                if t == "+set" {
                    let (k, v) = (w.next().unwrap(), w.next().unwrap());
                    c.sets.push((k.to_string(), v.to_string()));
                }
            }
            continue;
        }
        if line.starts_with('#') {
            c.log.line(line);
            continue;
        }
        let mut w = line.split_whitespace();
        match w.next() {
            Some("c") => {
                let n: Vec<i64> = w
                    .enumerate()
                    .map(|(k, t)| {
                        if k == 1 {
                            i64::from_str_radix(t, 16).unwrap()
                        } else {
                            t.parse().unwrap()
                        }
                    })
                    .collect();
                c.cmds.push(UserCmd2 {
                    server_time: n[0] as i32,
                    buttons: n[1] as i32,
                    weapon: n[2] as u8,
                    off_hand_index: n[3] as u8,
                    angles: [n[4] as i32, n[5] as i32, n[6] as i32],
                    forward_move: n[7] as i8,
                    right_move: n[8] as i8,
                });
            }
            Some("s") => {
                let time = w.nth(1).unwrap().parse().unwrap();
                if c.snaps.is_empty() {
                    c.first = time;
                }
                c.snaps.push((time, present.clone()));
            }
            Some(kind @ ("e" | "e-")) => {
                let n: u32 = w.next().unwrap().parse().unwrap();
                if kind == "e" {
                    present.insert(n);
                } else {
                    present.remove(&n);
                }
                c.snaps.last_mut().unwrap().1 = present.clone();
            }
            _ => {}
        }
    }
    c
}

/// Ours over the capture's steps: the log, and the entities each frame
/// holds by its time.
fn replay(c: &Capture) -> Option<(Log, Frames)> {
    let fs = vcod_common::testing::cod2_fs()?;
    let mut cvars = crate::cvars::Cvars::new();
    for (k, v) in [
        ("probe_x", "-299"),
        ("probe_y", "997"),
        ("probe_z", "43"),
        ("probe_yaw", "90"),
        ("developer", "1"),
    ] {
        cvars.set(k, v);
    }
    for (k, v) in &c.sets {
        cvars.set(k, v);
    }
    let mut level = Cod2Level::load_with_script(
        Rc::new(fs),
        "mp_toujane",
        "probe_dropring",
        (
            "maps/mp/gametypes/probe_dropring".to_string(),
            GSC.to_string(),
        ),
        cvars,
        c.first - 2000,
    )
    .expect("load probe_dropring");
    level.connect(0, "vcodmoves");
    let mut now = c.first - 1950;
    level.run_frame(now);
    level.begin(0);
    let mut frames = Vec::new();
    let mut ci = 0;
    let done = |level: &Cod2Level| {
        level
            .rt
            .host
            .game_log
            .iter()
            .any(|(_, t)| t.contains("PROBE dropring done"))
    };
    while !done(&level) && now < c.first + 15_000 {
        now += 50;
        while ci < c.cmds.len() && c.cmds[ci].server_time <= now {
            level.client_think(0, &c.cmds[ci]);
            ci += 1;
        }
        level.run_frame(now);
        frames.push((now, level.world_entities(now).into_keys().collect()));
    }
    let mut log = Log::default();
    for (_, t) in &level.rt.host.game_log {
        log.line(t);
    }
    Some((log, frames))
}

/// The diffs between retail's run and ours: the cvar reads, each drop's
/// survivors, and the drops each drop's frame holds.
fn diffs(text: &str) -> Option<Vec<String>> {
    let c = parse(text);
    let (ours, frames) = replay(&c)?;
    let mut out = Vec::new();
    if ours.cvar != c.log.cvar {
        out.push(format!(
            "cvar: ours {:?} retail {:?}",
            ours.cvar, c.log.cvar
        ));
    }
    if ours.drops.len() != c.log.drops.len() {
        out.push(format!(
            "drops: ours {} retail {}",
            ours.drops.len(),
            c.log.drops.len()
        ));
    }
    for (k, (a, r)) in ours.drops.iter().zip(&c.log.drops).enumerate() {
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
        let (a_held, r_held) = (held(&frames, &ours, a.time), held(&c.snaps, &c.log, r.time));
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

/// `g_maxDroppedWeapons 2`: the third drop frees the second, the farther
/// from the client, the fourth the first; each eviction is out of the
/// snapshot of the frame that made the new drop.
#[test]
fn retail_drop_ring_eviction_replays_on_the_cod2_server() {
    let c = parse(CAP2);
    let alive: Vec<&str> = c.log.drops.iter().map(|d| d.alive.as_str()).collect();
    assert_eq!(alive, ["", "1", "10", "001"]);
    let (t, ref snap) = *c
        .snaps
        .iter()
        .find(|(t, _)| *t == c.log.drops[2].time)
        .unwrap();
    assert_eq!(c.log.held(snap), [0, 2], "retail's snapshot at {t}");
    gate(CAP2);
}

/// A command-line `+set` off 1..32 is clamped at the registration: 0 reads
/// back 1, 33 reads back 32.
#[test]
fn a_command_line_drop_ring_size_off_the_domain_is_clamped() {
    gate(CMD0);
    gate(CMD33);
}

/// A script's `setCvar` off 1..32 is refused and the ring keeps 2.
#[test]
fn a_script_drop_ring_size_off_the_domain_is_refused() {
    gate(SET0);
}
