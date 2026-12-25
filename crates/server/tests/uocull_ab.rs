//! What UO sends past the PVS cull, step by step, against
//! `client-probes/probe_uocull` on mp_berlin (coduo-diff.md 9,
//! cod11-sound-system.md 9): the run of distinct entity lists the viewer was
//! sent, the map's ambient sound events left out. The `snapcull` gates replay
//! `probe_snapcull` against UO and 1.1d: an eye in a solid leaf, and the
//! compass, which reads each engine's `SV_inSnapshot` (protocol-1.1.md, "Which
//! entities a client is sent"; cod11-hud-protocol.md 9). 1.5's is in
//! `cull15_ab`.

use crate::common;
use vcod_common::net::Msec;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;
use vcod_common::net::msg::NULL_USERCMD;
use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V22};

const MAP: &str = "mp_berlin";
const PROBE: &str = "probe_uocull";
const FIXTURE: &str = "tests/fixtures/vehicles/uocull-berlin.txt";

/// An entity list as `number:eType`, the wire's type.
type Ents = BTreeSet<String>;
/// A side's run: its `PROBE step` lines and every change of its list.
type Run = (Vec<(String, i32)>, Vec<(i32, Ents)>);

/// Each step's run of distinct lists: the list in force when the step's
/// line was logged, then every different one before the next step.
fn by_step(steps: &[(String, i32)], snaps: &[(i32, Ents)]) -> BTreeMap<String, Vec<Ents>> {
    let mut out = BTreeMap::new();
    for (i, (name, t)) in steps.iter().enumerate() {
        let end = steps.get(i + 1).map_or(i32::MAX, |s| s.1);
        let mut run: Vec<Ents> = Vec::new();
        let at = snaps.iter().rev().find(|(st, _)| st <= t).map(|(_, e)| e);
        for e in at.into_iter().chain(
            snaps
                .iter()
                .filter(|(st, _)| st > t && *st < end)
                .map(|(_, e)| e),
        ) {
            if run.last() != Some(e) {
                run.push(e.clone());
            }
        }
        out.insert(name.clone(), run);
    }
    out
}

fn step_line(l: &str) -> Option<(String, i32)> {
    let rest = l.trim().strip_prefix("PROBE step ")?;
    let (name, t) = rest.split_once(' ')?;
    Some((name.to_string(), t.trim().parse().ok()?))
}

fn retail() -> Run {
    let text = std::fs::read_to_string(FIXTURE).expect("read the fixture");
    let steps = text.lines().filter_map(step_line).collect();
    let snaps = text
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("EDGE ents serverTime=")?;
            let (t, list) = rest.split_once(" [")?;
            let ents = list
                .trim_end_matches(']')
                .split_whitespace()
                .filter(|e| !e.ends_with(":211"))
                .map(str::to_string)
                .collect();
            Some((t.parse().ok()?, ents))
        })
        .collect();
    (steps, snaps)
}

fn ours() -> Run {
    let fs = vcod_common::testing::uo_fs().unwrap();
    let p: &'static Cod1Wire = &PROTOCOL_V22;
    let (mut sv, mut now) = common::Boot {
        proto: Some(p),
        script: Some(include_str!(
            "../../gsc/tests/fixtures/semantics/client-probes/probe_uocull.gsc"
        )),
        ..common::Boot::new(MAP, PROBE)
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, common::PROBE_JOIN_MS);
    let q = Rc::new(RefCell::new(common::Queues::default()));
    let mut cl = common::connect(&mut sv, &q, &mut now);
    let mut snaps: Vec<(i32, Ents)> = Vec::new();
    let mut seen = i32::MIN;
    for _ in 0..(40_000 / common::FRAME_MS) {
        now += Duration::from_millis(common::FRAME_MS as u64);
        cl.send_frame(&NULL_USERCMD);
        common::step(&mut sv, &q, &mut cl, now);
        if let Some(s) = cl.snapshots().newest()
            && s.server_time != Msec::from_raw(seen)
        {
            seen = s.server_time.raw();
            let ents: Ents = s
                .entities
                .iter()
                .map(|(n, e)| (n, e.field_i32(p, "eType")))
                .filter(|&(_, t)| p.event_of(t).is_none())
                .map(|(n, t)| format!("{n}:{t}"))
                .collect();
            if snaps.last().is_none_or(|(_, e)| *e != ents) {
                snaps.push((s.server_time.raw(), ents));
            }
        }
        if sv
            .script_log()
            .iter()
            .any(|l| l.contains("PROBE step done"))
        {
            break;
        }
    }
    let steps = sv
        .script_log()
        .iter()
        .filter_map(|l| step_line(l))
        .collect();
    (steps, snaps)
}

#[test]
fn the_uo_cull_matches_retail_step_for_step() {
    if vcod_common::testing::uo_fs().is_none() {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    }
    let (rs, rsn) = retail();
    let (os, osn) = ours();
    let names: Vec<&String> = rs.iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        os.iter().map(|(n, _)| n).collect::<Vec<_>>(),
        "steps"
    );
    // The sounded Panzer rides from the sound's frame up to 300 ms past it.
    let ridden = |snaps: &[(i32, Ents)]| {
        let on = snaps.iter().position(|(_, e)| e.contains("109:12"))?;
        Some(snaps.get(on + 1)?.0 - snaps[on].0)
    };
    assert_eq!(ridden(&rsn), Some(350), "retail's window");
    assert_eq!(ridden(&osn), ridden(&rsn), "the sounded Panzer's window");
    let (r, o) = (by_step(&rs, &rsn), by_step(&os, &osn));
    for name in names {
        let (r, o) = (&r[name], &o[name]);
        assert_eq!(
            r.len(),
            o.len(),
            "{name}: lists in the step: retail {r:?}, ours {o:?}"
        );
        for (i, (a, b)) in r.iter().zip(o).enumerate() {
            assert!(
                a == b,
                "{name} list {i}: retail only {:?}, ours only {:?}",
                a.difference(b).collect::<Vec<_>>(),
                b.difference(a).collect::<Vec<_>>()
            );
        }
    }
}

/// UO's `SV_inSnapshot` reads a teammate in no cluster as not sent: he is on
/// the compass. A sounded one is off it until his broadcast time has run out.
#[test]
fn the_uo_solid_eye_and_compass_match_retail() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    };
    common::snapcull::matches(
        "tests/fixtures/entities/snapcull-carentan-uo.txt",
        fs,
        &PROTOCOL_V22,
    );
}

/// 1.1's `SV_inSnapshot` reads a teammate in no cluster as sent, off the compass;
/// `SVF_BROADCAST` keeps a sounded one off it too, and a cull fog culls nothing.
#[test]
fn the_11_solid_eye_and_compass_match_retail() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR is not a 1.1 install: skipping");
        return;
    };
    common::snapcull::matches(
        "tests/fixtures/entities/snapcull-carentan-11.txt",
        fs,
        &vcod_common::net::protocol::PROTOCOL_V1,
    );
}

/// `probe_fresh 1`: he reaches the fog never sounded (protocol-1.1.md, "Which
/// entities a client is sent").
#[test]
fn the_11_cull_fog_keeps_a_never_sounded_subject_as_on_retail() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        eprintln!("COD_DIR is not a 1.1 install: skipping");
        return;
    };
    common::snapcull::matches_with(
        "tests/fixtures/entities/snapcull-carentan-11-fresh.txt",
        fs,
        &vcod_common::net::protocol::PROTOCOL_V1,
        &[("probe_fresh", "1")],
    );
}
