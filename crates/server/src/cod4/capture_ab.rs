//! The capture pairs of cod4-combat.md 15 on ours: retail 1.7 runs of two
//! `cod4_probe`s, `target` and `shooter`, logged into
//! `play-1.7-<name>-target.txt` and `-shooter.txt`, whose headers have the
//! recipes. Both join [`Cod4Server`] in process on retail's level clock and
//! seed, spawn on their twins' spots and send their twins' cmds in the order
//! retail received them. Each gate compares a window of both clients'
//! snapshots, the listed playerstate words and every entity, word for word;
//! `GAPS` is what still differs.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use vcod_cod4::net::capture::{Item, Line, Session};
use vcod_cod4::net::clmsg::ClOp;
use vcod_cod4::net::delta::EntityState;
use vcod_cod4::net::parse::{Op, Snapshot};

use super::test_harness::{Probe, Side, cmd_angles, replay_schedule_timed, retail, side, test_cfg};
use super::*;

/// One retail run of the two probes.
struct Pair {
    /// The captures' prefix: `play-1.7-<name>-target.txt`, `-shooter.txt`.
    name: &'static str,
    /// The run's `srand` seed (`G_InitGame`), recovered off the two
    /// challenges by `wire_ab::recover_game_seed` (cod4-combat.md 10.9).
    seed: u32,
    /// The probe gsc's directory under `crates/cod4/tests/fixtures/gsc`,
    /// which retail ran as a mod's (`+set fs_game`).
    gsc: Option<&'static str>,
    /// Where the comparison stops short of the captures' end.
    until: Option<i32>,
    /// The probes, in the order they joined: `play-1.7-<name>-<probe>.txt`.
    probes: &'static [&'static str],
    /// The ticks whose packets' sends tie to the probes' ms, each with the
    /// probe retail took first (its snapshots show it); a tie otherwise goes
    /// to the probe that joined first.
    ties: &'static [(i32, &'static str)],
    /// Dvars retail's command line set that its serverinfo leaves out.
    cvars: &'static [(&'static str, &'static str)],
}

/// Most runs' two probes.
const TWO: &[&str] = &["target", "shooter"];

/// What a probe's capture fixes for its twin on ours.
struct Twin {
    slot: u32,
    /// The server times of its first snapshot, its spawn (a spectator's
    /// first free snapshot) and its last.
    first: i32,
    spawn: i32,
    last: i32,
    /// The spawn's `pm_type`: 0, or 4 for a spectator.
    pm_type: u32,
    /// Each spawn's spot and yaw, in order (the script's pick is a
    /// `randomInt` off a clock-seeded stream).
    pins: Vec<crate::game::host::SpawnPin>,
    /// Each client command but `cp` (which `Probe` sends itself) by how
    /// far past the first snapshot its newest snapshot was when it went,
    /// an `mr`'s server id as `{sid}`.
    commands: Vec<(i32, &'static str)>,
}

fn twin(lines: &[Line]) -> Twin {
    let mut s = Session::new();
    let (mut newest, mut first) = (0, None);
    let mut commands: BTreeMap<i32, (i32, &'static str)> = BTreeMap::new();
    // Each move's last cmd yaw, by the newest snapshot read when it went.
    let mut yaws: Vec<(i32, u16)> = Vec::new();
    for l in lines.iter().filter(|l| l.dir != "auth") {
        match s.feed(l) {
            Ok(Some(Item::Client { msg, .. })) => {
                for op in &msg.ops {
                    if let ClOp::Move { cmds, .. } = op
                        && let Some((c, _)) = cmds.last()
                    {
                        yaws.push((newest, c.angles[1]));
                    }
                    if let ClOp::Command { sequence, text } = op
                        && !text.starts_with(b"cp ")
                    {
                        let mut t = vcod_common::text::latin1(text);
                        if let Some(rest) = t.strip_prefix("mr ")
                            && let Some((_, menu)) = rest.split_once(' ')
                        {
                            t = format!("mr {{sid}} {menu}");
                        }
                        let at = newest - first.unwrap_or(newest);
                        commands
                            .entry(*sequence)
                            .or_insert_with(|| (at, Box::leak(t.into_boxed_str())));
                    }
                }
            }
            Ok(Some(Item::Server { parsed, .. })) => {
                for op in &parsed.ops {
                    if let Op::Snapshot(i) = op {
                        newest = s.client.snapshots[*i].server_time.raw();
                        first.get_or_insert(newest);
                    }
                }
            }
            _ => {}
        }
    }
    let snaps = &s.client.snapshots;
    let slot = snaps[0].ps.get("clientNum").unwrap();
    let own = |t: u32| {
        snaps
            .iter()
            .find(|f| f.ps.get("pm_type") == Some(t) && f.ps.get("clientNum") == Some(slot))
    };
    // A spectator never spawns: it flies its own cmds from its first free
    // snapshot.
    let (spawn, pm_type) = own(0)
        .map(|f| (f, 0))
        .or_else(|| own(4).map(|f| (f, 4)))
        .expect("a spawn");
    let v = |n: &str| [0, 1, 2].map(|k| spawn.ps.get_f32(&format!("{n}[{k}]")).unwrap_or(0.0));
    // The wire reads a -90 as -89.99451 (`angle16_sent`). The spot's yaw is `delta_angles`
    // plus the yaw of the cmd held at the spawn (cod4-gsc.md 9.2.1).
    let spot_yaw = |f: &Snapshot| {
        let held = yaws
            .iter()
            .rev()
            .find(|&&(seen, _)| seen < f.server_time.raw())
            .map_or(0, |&(_, y)| y);
        let view = f.ps.get_f32("viewangles[1]").unwrap_or(0.0);
        let delta = f.ps.get_f32("delta_angles[1]").unwrap_or(0.0);
        let spot = f64::from(delta) + f64::from(held) * (360.0 / 65536.0);
        let off = (spot - f64::from(view) + 180.0).rem_euclid(360.0) - 180.0;
        (f64::from(view) + off).round() as f32
    };
    let yaw = spot_yaw(spawn);
    // Each later spawn: an own snapshot back at `pm_type` 0 from a dead one
    // (a killcam's frames carry the followed client's number).
    let mut pins = vec![(pm_type == 0).then(|| (v("origin"), [0.0, yaw, 0.0]))];
    let mut last = 0;
    for f in snaps
        .iter()
        .filter(|f| f.server_time > spawn.server_time && f.ps.get("clientNum") == Some(slot))
    {
        let t = f.ps.get("pm_type").unwrap_or(0);
        if t == 0 && last != 0 {
            let at = [0, 1, 2].map(|k| f.ps.get_f32(&format!("origin[{k}]")).unwrap_or(0.0));
            pins.push(Some((at, [0.0, spot_yaw(f), 0.0])));
        }
        last = t;
    }
    Twin {
        slot,
        first: snaps[0].server_time.raw(),
        spawn: spawn.server_time.raw(),
        pm_type,
        last: snaps.last().unwrap().server_time.raw(),
        pins: if pm_type == 0 { pins } else { Vec::new() },
        commands: commands.into_values().collect(),
    }
}

/// The probe clock's time each snapshot first arrived at, by server time.
fn snapshot_arrivals(lines: &[Line]) -> BTreeMap<i32, u64> {
    let mut s = Session::new();
    let mut out = BTreeMap::new();
    for l in lines.iter().filter(|l| l.dir != "auth") {
        if let Ok(Some(Item::Server { parsed, .. })) = s.feed(l) {
            for op in &parsed.ops {
                if let Op::Snapshot(i) = op {
                    out.entry(s.client.snapshots[*i].server_time.raw())
                        .or_insert(l.ms);
                }
            }
        }
    }
    out
}

/// What to add to `b`'s clock to read it on `a`'s: the median gap between
/// the two probes' arrivals of the same snapshot (one frame's messages
/// leave together, cod4-server-frame.md 4).
fn clock_offset(a: &BTreeMap<i32, u64>, b: &BTreeMap<i32, u64>) -> i64 {
    let mut gaps: Vec<i64> = a
        .iter()
        .filter_map(|(t, ma)| Some(*ma as i64 - *b.get(t)? as i64))
        .collect();
    gaps.sort_unstable();
    gaps[gaps.len() / 2]
}

/// A hook run before each tick's packets: the server and the time.
type Hook<'a> = dyn FnMut(&mut Cod4Server, i32) + 'a;

/// What one run of a [`Pair`] gives: retail's two sides, ours, and the
/// script errors of ours.
struct Run {
    retail: Vec<Side>,
    ours: Vec<Side>,
    aborts: Vec<String>,
}

/// The pair's probes against `Cod4Server` to the captures' last snapshot.
fn run(install: &vcod_cod4::install::Install, pair: &Pair, hook: &mut Hook) -> Run {
    let lines: Vec<Vec<Line>> = pair
        .probes
        .iter()
        .map(|w| retail(&format!("{}-{w}", pair.name)))
        .collect();
    let twins: Vec<Twin> = lines.iter().map(|l| twin(l)).collect();
    let retail_sides: Vec<Side> = lines.iter().map(|l| side(l)).collect();
    let cs0 = vcod_common::text::latin1(retail_sides[0].gs.configstring(0));
    let info = vcod_common::net::connectionless::info_pairs(&cs0);
    let get = |key: &str| info.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let mut sv = Cod4Server::new(
        test_cfg(get("mapname").unwrap(), get("g_gametype").unwrap()),
        7,
    );
    for &(k, v) in &info {
        if !matches!(k, "protocol" | "shortversion" | "fs_game") {
            sv.set_cvar(k, v);
        }
    }
    // `+devmap`: cheats on, so `setviewpos` runs.
    sv.set_cvar("sv_cheats", "1");
    for (k, v) in pair.cvars {
        sv.set_cvar(k, v);
    }
    sv.pin_game_seed(pair.seed);
    if let Some(gsc) = pair.gsc {
        sv.set_script_overrides(
            std::path::Path::new(vcod_common::manifest_dir!())
                .join("../cod4/tests/fixtures/gsc")
                .join(gsc),
        );
    }
    sv.load(Some(install)).unwrap();
    let mut pins = vec![VecDeque::new(); crate::server::MAX_CLIENTS];
    for t in &twins {
        pins[t.slot as usize].extend(t.pins.iter().copied());
    }
    sv.game.level.as_mut().unwrap().rt.host.spawn_pins =
        Some(std::rc::Rc::new(std::cell::RefCell::new(pins)));
    let arrivals: Vec<_> = lines.iter().map(|l| snapshot_arrivals(l)).collect();
    let offsets: Vec<i64> = arrivals
        .iter()
        .map(|a| clock_offset(&arrivals[0], a))
        .collect();
    // Each probe's send times on the target's clock, by tick: within a tick in retail's
    // arrival order, as each cmd is thought on arrival (cod4-server-frame.md 2).
    let mut sends: Vec<VecDeque<(i32, i64)>> = Vec::new();
    let mut probes: Vec<Probe> = twins
        .iter()
        .zip(pair.probes)
        .zip(&lines)
        .zip(offsets)
        .map(|(((t, name), l), offset)| {
            let mut p = Probe::new(name, t.slot, 28961 + t.slot as u16, t.first, &t.commands);
            p.replay_pm_type = t.pm_type;
            p.pre_angles = cmd_angles(l);
            let timed = replay_schedule_timed(l, t.spawn);
            sends.push(
                timed
                    .iter()
                    .map(|(at, ms, _)| (*at, *ms as i64 + offset))
                    .collect(),
            );
            p.replay = timed.into_iter().map(|(at, _, c)| (at, c)).collect();
            p.replay_from = t.spawn;
            p
        })
        .collect();
    let run_ms = twins.iter().map(|t| t.last).max().unwrap() + FRAME_MS;
    let mut now = Instant::now();
    while sv.core.sv_time_ms < run_ms {
        let svs = sv.core.sv_time_ms;
        for p in probes.iter_mut() {
            if !p.joined && svs >= p.connect_at {
                p.join(&mut sv, now);
            }
        }
        hook(&mut sv, svs);
        let tie = pair.ties.iter().find(|(at, _)| *at == svs).map(|(_, w)| *w);
        let mut order: Vec<(i64, bool, usize)> = sends
            .iter_mut()
            .enumerate()
            .map(|(k, q)| {
                let mut first = i64::MAX;
                while let Some(&(at, ms)) = q.front()
                    && at <= svs
                {
                    first = first.min(ms);
                    q.pop_front();
                }
                (first, tie != Some(pair.probes[k]), k)
            })
            .collect();
        order.sort();
        for k in order.into_iter().map(|(_, _, k)| k) {
            let p = &mut probes[k];
            if !p.joined {
                continue;
            }
            let pkt = p.packet(svs);
            p.log("c2s", svs, &pkt);
            sv.handle_packet(p.addr, &pkt, now);
        }
        now += Duration::from_millis(FRAME_MS as u64);
        sv.tick_frames(now, 1);
        let svs = sv.core.sv_time_ms;
        for (to, pkt) in sv.take_outgoing() {
            if let Some(p) = probes.iter_mut().find(|p| p.addr == to) {
                p.receive(svs, &pkt);
            }
        }
    }
    let aborts = sv.game.level.as_ref().unwrap().rt.aborts();
    Run {
        retail: retail_sides,
        ours: probes.iter().map(|p| side(&p.lines)).collect(),
        aborts,
    }
}

/// Every difference of `o` from `r` in the snapshots `window` holds: the
/// playerstate's `fields`, then each entity by number, as `<tag> <what> <field>
/// <time>: ours .. retail ..`.
fn diffs(
    tag: &str,
    r: &Side,
    o: &Side,
    window: std::ops::RangeInclusive<i32>,
    fields: &[&str],
) -> Vec<String> {
    let mut out = Vec::new();
    for a in r
        .snaps
        .iter()
        .filter(|f| window.contains(&f.server_time.raw()))
    {
        let t = a.server_time.raw();
        let Some(b) = o.snaps.iter().find(|f| f.server_time.raw() == t) else {
            out.push(format!("{tag} snapshot - {t}: ours none"));
            continue;
        };
        for n in fields {
            let (x, y) = (b.ps.get(n).unwrap_or(0), a.ps.get(n).unwrap_or(0));
            if x != y {
                out.push(format!("{tag} ps {n} {t}: ours {x:#x} retail {y:#x}"));
            }
        }
        out.extend(entity_diffs(tag, a, b));
    }
    out
}

fn entity_diffs(tag: &str, a: &Snapshot, b: &Snapshot) -> Vec<String> {
    let t = a.server_time.raw();
    let mut out = Vec::new();
    let ours: BTreeMap<u32, &EntityState> = b.entities.iter().map(|e| (e.number(), e)).collect();
    let theirs: BTreeMap<u32, &EntityState> = a.entities.iter().map(|e| (e.number(), e)).collect();
    for (n, x) in &theirs {
        let Some(y) = ours.get(n) else {
            out.push(format!(
                "{tag} entity {n} {t}: ours none retail type {}",
                x.etype()
            ));
            continue;
        };
        if x.etype() != y.etype() {
            out.push(format!(
                "{tag} entity {n} {t}: ours type {} retail type {}",
                y.etype(),
                x.etype()
            ));
            continue;
        }
        for f in EntityState::table(x.etype()) {
            let (v, w) = (y.0[f.word()], x.0[f.word()]);
            if v != w {
                out.push(format!(
                    "{tag} entity {n}:{} {} {t}: ours {v:#x} retail {w:#x}",
                    x.etype(),
                    f.name
                ));
            }
        }
    }
    for (n, y) in &ours {
        if !theirs.contains_key(n) {
            out.push(format!(
                "{tag} entity {n} {t}: ours type {} retail none",
                y.etype()
            ));
        }
    }
    out
}

/// Whether `row` is the gap `pattern`: word by word, `*` any word, `*x` a
/// word ending in `x`, else a prefix of the word.
fn gap_matches(pattern: &str, row: &str) -> bool {
    let mut words = row.split_whitespace();
    pattern.split_whitespace().all(|p| {
        words.next().is_some_and(|w| match p.strip_prefix('*') {
            Some(end) => w.ends_with(end),
            None => w.starts_with(p),
        })
    })
}

/// Fails on a script error, a row outside `gaps` ([`gap_matches`]
/// patterns, each with why) or a gap no row matches.
fn check(gate: &str, all: &[String], aborts: &[String], gaps: &[(&str, &str)]) {
    let gap = |d: &str| gaps.iter().any(|(g, _)| gap_matches(g, d));
    let unexplained: Vec<&str> = all.iter().map(String::as_str).filter(|d| !gap(d)).collect();
    eprintln!(
        "{gate}: {} rows differ, {} outside GAPS",
        all.len(),
        unexplained.len()
    );
    assert!(aborts.is_empty(), "script errors:\n{}", aborts.join("\n"));
    assert!(
        unexplained.is_empty(),
        "rows outside GAPS (the first 60):\n{}",
        unexplained[..unexplained.len().min(60)].join("\n")
    );
    let unused: Vec<&str> = gaps
        .iter()
        .filter(|(g, _)| !all.iter().any(|d| gap_matches(g, d)))
        .map(|(g, _)| *g)
        .collect();
    assert!(unused.is_empty(), "GAPS rows matching nothing: {unused:?}");
}

/// Every playerstate word the wire carries.
fn all_fields() -> Vec<&'static str> {
    vcod_cod4::net::fields::PLAYER_STATE
        .iter()
        .map(|f| f.name)
        .collect()
}

/// Every client from the last spawn to the end of the shortest capture (or
/// `until`), every playerstate word, health and ammo, every entity, and the
/// `PROBE` lines a probe gsc printed, with the snapshot each came after.
fn pair_diffs(run: &Run, pair: &Pair) -> Vec<String> {
    let until = pair.until;
    let fields = all_fields();
    let mut out = Vec::new();
    let spawns: Vec<i32> = run
        .retail
        .iter()
        .map(|s| {
            s.snaps
                .iter()
                .find(|f| f.ps.get("pm_type") == Some(0))
                .map_or(0, |f| f.server_time.raw())
        })
        .collect();
    let end = run
        .retail
        .iter()
        .map(|s| s.snaps.last().unwrap().server_time.raw())
        .min()
        .unwrap()
        .min(until.unwrap_or(i32::MAX));
    let window = *spawns.iter().max().unwrap()..=end;
    for (k, tag) in pair.probes.iter().enumerate() {
        let (r, o) = (&run.retail[k], &run.ours[k]);
        out.extend(diffs(tag, r, o, window.clone(), &fields));
        let printed = |s: &Side| -> Vec<(i32, String)> {
            s.commands
                .iter()
                .filter(|(t, c)| c.contains("PROBE") && *t <= end)
                .cloned()
                .collect()
        };
        let (pr, po) = (printed(r), printed(o));
        for i in 0..pr.len().max(po.len()) {
            if pr.get(i) != po.get(i) {
                out.push(format!(
                    "{tag} command {i}: ours {:?} retail {:?}",
                    po.get(i),
                    pr.get(i)
                ));
            }
        }
        for a in r
            .snaps
            .iter()
            .filter(|f| window.contains(&f.server_time.raw()))
        {
            let Some(b) = o.snaps.iter().find(|f| f.server_time == a.server_time) else {
                continue;
            };
            let t = a.server_time.raw();
            if a.ps.stats != b.ps.stats {
                out.push(format!(
                    "{tag} ps stats {t}: ours {:?} retail {:?}",
                    b.ps.stats, a.ps.stats
                ));
            }
            if a.ps.ammo != b.ps.ammo || a.ps.ammoclip != b.ps.ammoclip {
                out.push(format!("{tag} ps ammo {t}: differs"));
            }
        }
    }
    out
}

/// The pairs (`war`, `sv_pure 0`, mp_crash unless named). The probe lines stand
/// in the captures' headers.
const ROCKET: Pair = Pair {
    // Two rockets from 4300 units, one along a clear line, one at the target.
    name: "rocket",
    seed: 3_486_109_213,
    gsc: None,
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[],
};

const STICKY: Pair = Pair {
    // Spec Ops' C4 into a wall, then onto the floor at the target's feet
    // (cod4-combat.md 10.2.1).
    name: "sticky",
    seed: 684_903_687,
    gsc: None,
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[],
};

const CLAYMORE: Pair = Pair {
    // The `claymore` gsc gives the shooter one: off the metal wall onto the
    // floor, then at the target's feet (cod4-combat.md 10.2.1).
    name: "claymore",
    seed: 696_540_408,
    gsc: Some("claymore"),
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[],
};

const THROWBACK: Pair = Pair {
    // The frag lands short of the target, who throws it back onto the shooter's
    // head at 50100 (cod4-gsc.md 9.3).
    name: "throwback",
    seed: 3_487_136_041,
    gsc: None,
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[],
};

const PRONE: Pair = Pair {
    // `+set scr_player_maxhealth 30`; target `--script prone`, shooter
    // `--script shoot --fire-after 3`: the target lies down and dies prone.
    name: "prone",
    seed: 3_485_363_811,
    gsc: None,
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[],
};

const KCENT: Pair = Pair {
    // `+set fs_game mods/vcodkc`, the `killcam_entity` gsc in the mod's
    // iwd.
    name: "kcent",
    seed: 3_485_193_718,
    gsc: Some("killcam_entity"),
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[],
};

fn pair_ab(gate: &str, pair: &Pair, gaps: &[(&str, &str)]) {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let run = run(&install, pair, &mut |_, _| {});
    for p in &run.ours {
        assert!(!p.snaps.is_empty());
    }
    check(gate, &pair_diffs(&run, pair), &run.aborts, gaps);
}

const ROCKET_GAPS: &[(&str, &str)] = &[];

/// cod4-gsc.md 3.2, "Missiles under 1.7".
#[test]
fn cod4_rocket_ab() {
    pair_ab("cod4_rocket_ab", &ROCKET, ROCKET_GAPS);
}

const STICKY_GAPS: &[(&str, &str)] = &[];

/// `G_RunMissile`'s sticky snap and `BounceMissile`'s stick (cod4-combat.md
/// 10.2.1).
#[test]
fn cod4_sticky_ab() {
    pair_ab("cod4_sticky_ab", &STICKY, STICKY_GAPS);
}

const CLAYMORE_GAPS: &[(&str, &str)] = &[];

/// `stickiness` 3: a claymore does not stick to a wall, and lies flat keeping
/// its tumble's yaw (cod4-combat.md 10.2.1).
#[test]
fn cod4_claymore_ab() {
    pair_ab("cod4_claymore_ab", &CLAYMORE, CLAYMORE_GAPS);
}

const THROWBACK_GAPS: &[(&str, &str)] = &[];

/// cod4-gsc.md 9.3, cod4-combat.md 15.
#[test]
fn cod4_throwback_ab() {
    pair_ab("cod4_throwback_ab", &THROWBACK, THROWBACK_GAPS);
}

const PRONE_GAPS: &[(&str, &str)] = &[];

/// A prone body's death and its corpse's torso (cod4-combat.md 5).
#[test]
fn cod4_prone_death_ab() {
    pair_ab("cod4_prone_death_ab", &PRONE, PRONE_GAPS);
}

const KCENT_GAPS: &[(&str, &str)] = &[];

/// The entity rides the archived frames, its trajectory's time moved up by the
/// look back (cod4-combat.md 7).
#[test]
fn cod4_killcam_entity_ab() {
    pair_ab("cod4_killcam_entity_ab", &KCENT, KCENT_GAPS);
}

const NVG: Pair = Pair {
    // The `night_vision` gsc prints each `night_vision_on` and `_off`; one probe presses in the
    // prematch freeze, inside a burst, in the cooldown and mid-reload (cod4-combat.md 10.2.3.1).
    name: "nvg",
    // One challenge leaves some 30 seeds in the run's 6 s; no draw reaches
    // the take, so any reads the same.
    seed: 0,
    gsc: Some("night_vision"),
    until: None,
    probes: &["wearer"],
    ties: &[],
    // The weapon defs off the mod's weapon files, as `TAG_READ`'s.
    cvars: &[("fs_game", "mods/vcodnv")],
};

const NVG_GAPS: &[(&str, &str)] = &[];

/// `weapFlags` 0x40 flips with its event; the frozen and mid-burst presses are
/// lost (cod4-combat.md 10.2.3.1).
#[test]
fn cod4_night_vision_ab() {
    pair_ab("cod4_night_vision_ab", &NVG, NVG_GAPS);
}

const TOUCH: Pair = Pair {
    // The `touch_pass` gsc. `walker` walks into the target, strafes along it
    // and backs off; `flyer`, a spectator, flies free (cod4-pmove.md 15.2).
    name: "touch",
    seed: 3_507_969_338,
    gsc: Some("touch_pass"),
    until: None,
    probes: &["target", "walker", "flyer"],
    ties: &[],
    cvars: &[("scr_game_spectatetype", "2")],
};

const TOUCH_GAPS: &[(&str, &str)] = &[];

/// `ClientImpacts` after each cmd's move: the gsc's count of the `touch`
/// notifies a frame matches (cod4-pmove.md 15.2).
#[test]
fn cod4_touch_and_flight_ab() {
    pair_ab("cod4_touch_and_flight_ab", &TOUCH, TOUCH_GAPS);
}

const CSB0: Pair = Pair {
    // `sv_clientSideBullets 0`: rounds through the room's metal plate over the
    // target's head, so he lives (cod4-effects.md 12.4).
    name: "csb0",
    seed: 3_831_770_694,
    gsc: None,
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[("sv_clientSideBullets", "0")],
};

const CSB0_GAPS: &[(&str, &str)] = &[];

/// The server's `EV_BULLET_HIT`s: the plate's entry and exit (`un1` 4), the
/// asphalt past the target and the flesh hits (cod4-effects.md 12.4).
#[test]
fn cod4_server_side_bullets_ab() {
    pair_ab("cod4_server_side_bullets_ab", &CSB0, CSB0_GAPS);
}

const CSB0_CORPSE: Pair = Pair {
    // `sv_clientSideBullets 0`: the rounds through the plate kill the target, and the shooter
    // fires on into his corpse, which a playerclip holds up (cod4-combat.md 5.2, 5.3).
    name: "csb0corpse",
    seed: 3_840_989_199,
    gsc: None,
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[("sv_clientSideBullets", "0")],
};

const CSB0_CORPSE_GAPS: &[(&str, &str)] = &[];

/// The corpse's fall in solid sweeps again and stays up, and the rounds go on
/// through its flesh (cod4-combat.md 5.2, 5.3).
#[test]
fn cod4_corpse_rounds_ab() {
    pair_ab("cod4_corpse_rounds_ab", &CSB0_CORPSE, CSB0_CORPSE_GAPS);
}

const CSB0_DRAG: Pair = Pair {
    // `sv_clientSideBullets 0`: the target dies on the open floor and the rounds go into
    // his corpse while its death anim drags it (cod4-combat.md 5.3).
    name: "csb0drag",
    seed: 3_839_658_776,
    gsc: None,
    until: None,
    probes: TWO,
    ties: &[],
    cvars: &[("sv_clientSideBullets", "0")],
};

const CSB0_DRAG_GAPS: &[(&str, &str)] = &[];

/// The knockback pushes the body along 1.7's own round direction
/// (cod4-combat.md 5.3).
#[test]
fn cod4_corpse_drag_ab() {
    pair_ab("cod4_corpse_drag_ab", &CSB0_DRAG, CSB0_DRAG_GAPS);
}

const TAG_READ: Pair = Pair {
    // The `tag_read` gsc prints each player's `j_head` every frame and the shooter's
    // `tag_weapon_right` after each `weapon_fired` (cod4-combat.md 6.1).
    name: "tagread",
    seed: 3_862_047_845,
    gsc: Some("tag_read"),
    // The target's probe left before the last frame's print reached it.
    until: Some(63650),
    probes: TWO,
    ties: &[],
    // The weapon defs come off the weapon files under a mod: the M16's
    // `fireTime` reads 65 (cod4-fastfile.md, "Weapon files").
    cvars: &[("fs_game", "mods/vcodtag")],
};

const TAG_READ_GAPS: &[(&str, &str)] = &[];

/// A thread's `getTagOrigin` places the frame's pose where the cmds since the
/// last end frame moved the body (cod4-combat.md 6.1).
#[test]
fn cod4_tag_read_ab() {
    pair_ab("cod4_tag_read_ab", &TAG_READ, TAG_READ_GAPS);
}

const TRACE_READ: Pair = Pair {
    // `scr_player_maxhealth 3000` and the `trace_read` gsc: three `bulletTrace`s a frame from the
    // shooter's eye past the target, who strafes, leans and crouches (cod4-gsc.md 3.3).
    name: "traceread",
    seed: 3_872_982_339,
    gsc: Some("trace_read"),
    // The target's probe left before the last frame's print reached it.
    until: Some(65050),
    probes: TWO,
    ties: &[],
    cvars: &[
        ("fs_game", "mods/vcodtrace"),
        ("scr_player_maxhealth", "3000"),
    ],
};

const TRACE_READ_GAPS: &[(&str, &str)] = &[];

/// A script's `bulletTrace` meets a player as his capsule where his last cmd
/// linked him, and poses no body (cod4-gsc.md 3.3).
#[test]
fn cod4_trace_read_ab() {
    pair_ab("cod4_trace_read_ab", &TRACE_READ, TRACE_READ_GAPS);
}

const SAW: Pair = Pair {
    // mp_backlot: the gunner mans the crouch SAW 393, swings past both arcs, lets go and
    // fires his own rifle; the watcher stands behind him (cod4-gsc.md 9.2).
    name: "saw",
    seed: 352_939_491,
    gsc: None,
    until: None,
    probes: &["gunner", "watcher"],
    ties: &[],
    cvars: &[("sv_clientSideBullets", "0")],
};

const SAW_GAPS: &[(&str, &str)] = &[];

/// The gunner is placed off the legs' `turretanim`, and the impacts name the
/// gun (cod4-gsc.md 9.2, cod4-effects.md 12.4).
#[test]
fn cod4_mounted_saw_ab() {
    pair_ab("cod4_mounted_saw_ab", &SAW, SAW_GAPS);
}

const SWAP: Pair = Pair {
    // The shooter kills the target and holds use over the MP5 he dropped
    // (cod4-gsc.md 9.1).
    name: "swap",
    seed: 353_034_228,
    gsc: None,
    until: None,
    probes: TWO,
    // Both sends at the target's 7819 ms; the target's 43700 snapshot ran
    // its cmds dead (`viewHeightTarget` 8, the death anim's timers 50 down).
    ties: &[(43650, "shooter")],
    cvars: &[],
};

const SWAP_GAPS: &[(&str, &str)] = &[];

/// The M16 stays where the taken gun lay (cod4-gsc.md 9.1.1).
#[test]
fn cod4_use_key_swap_ab() {
    pair_ab("cod4_use_key_swap_ab", &SWAP, SWAP_GAPS);
}

const SPRINT: Pair = Pair {
    // The `sprint_notify` gsc. One probe sprints to the time limit, into the
    // recharge, a jump, a crouch and a second press (cod4-pmove.md 11.1).
    name: "sprint",
    seed: 732_784_739,
    gsc: Some("sprint_notify"),
    until: None,
    probes: &["sprinter"],
    ties: &[],
    cvars: &[("fs_game", "mods/vcodsprint")],
};

/// `G_ClientDoPerFrameNotifies`' `sprint_begin` and `sprint_end`, printed at
/// retail's times (cod4-pmove.md 11.1, cod4-combat.md 10.2.3).
#[test]
fn cod4_sprint_ab() {
    pair_ab("cod4_sprint_ab", &SPRINT, &[]);
}

const SPRINT_END: Pair = Pair {
    // `sprint`'s run with the sight, melee and frag keys in a sprint, on the
    // ground and in the air (cod4-pmove.md 11.2).
    name: "sprintend",
    seed: 841_990_415,
    gsc: Some("sprint_notify"),
    until: None,
    probes: &["sprinter"],
    ties: &[],
    cvars: &[("fs_game", "mods/vcodsprint")],
};

/// cod4-pmove.md 11.2.
#[test]
fn cod4_sprint_end_ab() {
    pair_ab("cod4_sprint_end_ab", &SPRINT_END, &[]);
}

const MOVERS: Pair = Pair {
    // The `movers` gsc moves a crate under, beside and onto a client who presses nothing, then
    // links him to it (cod4-pmove.md 21).
    name: "movers",
    // No draw reaches the take.
    seed: 0,
    gsc: Some("movers"),
    until: None,
    probes: &["rider"],
    ties: &[],
    cvars: &[("fs_game", "mods/vcodprobe")],
};

/// 1.7 keeps a straight move's seconds on the x87 stack where ours store them (cod4-pmove.md 21).
const MOVERS_GAPS: &[(&str, &str)] = &[
    ("rider ps origin[2] 10300", "an ulp of the lift's height"),
    ("rider ps origin[2] 10350", "the same"),
];

/// `G_MoverTeam` over a client and the gun he dropped, and `G_RunClient` on him linked.
#[test]
fn cod4_movers_ab() {
    pair_ab("cod4_movers_ab", &MOVERS, MOVERS_GAPS);
}

const MODEL_RIDER: Pair = Pair {
    // The `model_rider` gsc moves the car a client's C4 sticks to (cod4-pmove.md 21.4).
    name: "modelrider",
    seed: 3_325_266_393,
    gsc: Some("model_rider"),
    until: None,
    probes: &["thrower"],
    ties: &[],
    cvars: &[("fs_game", "mods/vcodprobe")],
};

/// `G_MoverTeam` of a script model over the C4 on it, a verb over a running one, and a bare
/// `origin` write that leaves the C4.
#[test]
fn cod4_model_rider_ab() {
    pair_ab("cod4_model_rider_ab", &MODEL_RIDER, &[]);
}

const MODEL_FRAG: Pair = Pair {
    // The `model_frag` gsc puts a sedan, a case and a helicopter in the way of a client's frags
    // (cod4-combat.md 10.2.4).
    name: "modelfrag",
    seed: 3_374_651_873,
    gsc: Some("model_frag"),
    until: None,
    probes: &["lobber"],
    ties: &[],
    cvars: &[("fs_game", "mods/vcodprobe")],
};

/// `G_RunMissile`'s glass arm: a frag flies on past a window of a car open to damage and a
/// helicopter's, and bounces off their hulls and off the glass of a car that takes no damage.
#[test]
fn cod4_model_frag_ab() {
    pair_ab("cod4_model_frag_ab", &MODEL_FRAG, &[]);
}

const ITEMS: Pair = Pair {
    // The `items` gsc puts a client on a weapon of the map's, spawns some beside him, then one
    // after the other on him (cod4-combat.md 6.1.1).
    name: "items",
    seed: 3168871858,
    gsc: Some("items"),
    until: None,
    probes: &["taker"],
    ties: &[],
    cvars: &[("fs_game", "mods/vcodprobe")],
};

/// `G_SpawnItem`'s row, fall and ammo draws, and `Touch_Item` on each.
#[test]
fn cod4_items_ab() {
    pair_ab("cod4_items_ab", &ITEMS, &[]);
}
