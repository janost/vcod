//! The stance refusals, the ladder's stance strip and a dead body's fire bit
//! against 1.1d, 1.5b and UO: `client-probes/probe_rise` (cod11-mantle.md, "The
//! forced-stance events"). Each phase is one row, held exactly: the state it
//! settles in, every event id its own cmds raised, and for a death the fire bit
//! (eFlags 0x400) over three snapshots. Ours' client sends one cmd a frame,
//! stamped with the newest snapshot's time, as the net probe did.

use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use vcod_common::net::msg::PlayerState;
use vcod_common::net::protocol::Cod1Wire;

const SCRIPT: &str =
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_rise.gsc");
const CARENTAN: &str = include_str!("fixtures/playerstate/mp_carentan-dm-slope-50ms-rise-1.1.txt");
const SHIP: &str = include_str!("fixtures/playerstate/mp_ship-dm-slope-50ms-rise-1.1.txt");
const CARENTAN_15: &str =
    include_str!("fixtures/playerstate/mp_carentan-dm-slope-50ms-rise-1.5.txt");
const SHIP_15: &str = include_str!("fixtures/playerstate/mp_ship-dm-slope-50ms-rise-1.5.txt");
const CARENTAN_UO: &str =
    include_str!("fixtures/playerstate/mp_carentan-dm-slope-50ms-rise-uo.txt");
const SHIP_UO: &str = include_str!("fixtures/playerstate/mp_ship-dm-slope-50ms-rise-uo.txt");

/// Phases whose death snapshots the row reads.
const DEATHS: &[&str] = &["dead", "dead_keep"];

/// One phase as both sides are held to it.
#[derive(Debug, PartialEq, Eq)]
struct Row {
    pm_type: i32,
    pm_flags: i32,
    eflags: i32,
    view_target: i32,
    events: BTreeSet<i32>,
    /// A death's fire bit on its own snapshot and the two after it.
    fire: Option<[Option<bool>; 3]>,
}

/// `PROBE phase <time> <name>` and `PROBE done <time>`, in order.
fn phases(lines: &[String]) -> Vec<(i32, String)> {
    let mut out = Vec::new();
    for l in lines {
        let t: Vec<&str> = l.split_whitespace().collect();
        match t.as_slice() {
            ["PROBE", "phase", time, name] => out.push((time.parse().unwrap(), name.to_string())),
            ["PROBE", "done", time] => out.push((time.parse().unwrap(), "done".into())),
            _ => {}
        }
    }
    out
}

/// The capture's `!snap` lines as `(serverTime, playerstate)`.
fn retail_snaps(text: &str, p: &Cod1Wire) -> Vec<(i32, PlayerState)> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| l.starts_with("!snap ")) {
        let kv: BTreeMap<&str, &str> = line
            .split_whitespace()
            .filter_map(|kv| kv.split_once('='))
            .collect();
        let mut ps = PlayerState::null(p);
        for pair in kv["wire"].split(',').filter(|s| !s.is_empty()) {
            let (name, v) = pair.rsplit_once(':').expect("name:value");
            let i = PlayerState::field_index(p, name).expect(name);
            ps.fields[i] = v.parse().expect("an int");
        }
        out.push((kv["t"].parse().unwrap(), ps));
    }
    out
}

/// Each phase's row off one side's snapshots. A phase's own cmds reach the
/// snapshots past its first two (the `PROBE_IN` rides the first, the cmd
/// that reads it runs before the next frame), up to the next phase's first.
fn rows(
    snaps: &[(i32, PlayerState)],
    phases: &[(i32, String)],
    p: &Cod1Wire,
) -> BTreeMap<String, Row> {
    let at = |t: i32| snaps.iter().find(|s| s.0 == t).map(|s| &s.1);
    let mut out = BTreeMap::new();
    for w in phases.windows(2) {
        let ((start, name), (end, _)) = (&w[0], &w[1]);
        let Some(settled) = snaps.iter().rev().find(|s| s.0 <= *end).map(|s| &s.1) else {
            continue;
        };
        if snaps.first().is_none_or(|s| s.0 > *start) {
            continue;
        }
        let mut events = BTreeSet::new();
        for pair in snaps.windows(2) {
            let (t, ps) = (pair[1].0, &pair[1].1);
            if t < start + 100 || t > *end {
                continue;
            }
            let (prev, seq) = (
                pair[0].1.field_i32(p, "eventSequence"),
                ps.field_i32(p, "eventSequence"),
            );
            let gained = ((seq - prev) & 0xff).min(4);
            for k in (seq - gained)..seq {
                events.insert(ps.field_i32(p, &format!("events[{}]", k & 3)));
            }
        }
        let fire = DEATHS.contains(&name.as_str()).then(|| {
            [0, 50, 100].map(|d| at(start + d).map(|ps| ps.field_i32(p, "eFlags") & 0x400 != 0))
        });
        out.insert(
            name.clone(),
            Row {
                pm_type: settled.field_i32(p, "pm_type"),
                pm_flags: settled.field_i32(p, "pm_flags"),
                eflags: settled.field_i32(p, "eFlags"),
                view_target: settled.field_i32(p, "viewHeightTarget"),
                events,
                fire,
            },
        );
    }
    out
}

/// Ours under the probe: its snapshots and its script log.
fn ours(
    fs: vcod_common::pk3::Pk3Fs,
    map: &str,
    weapon: &str,
) -> (Vec<(i32, PlayerState)>, Vec<String>) {
    let p = vcod_server::server::install_protocol(&fs);
    let (mut sv, mut now) = common::Boot {
        proto: Some(p),
        script: Some(SCRIPT),
        ..common::Boot::new(map, "probe_rise")
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, common::PROBE_JOIN_MS);
    let mut lobby = common::Lobby::new(sv, now);
    lobby.add("allies", weapon);
    let mut snaps: Vec<(i32, PlayerState)> = Vec::new();
    lobby.run_until_done(2000, |l| {
        l.peers[0].send_snap();
        l.step(None);
        if let Some(s) = l.peers[0].cl.snapshots().newest()
            && snaps.last().is_none_or(|l| l.0 != s.server_time.raw())
        {
            snaps.push((s.server_time.raw(), s.ps.clone()));
        }
    });
    (snaps, lobby.log())
}

fn check(fs: Option<vcod_common::pk3::Pk3Fs>, fixture: &str, map: &str, weapon: &str) {
    let Some(fs) = fs else {
        return;
    };
    let p = vcod_server::server::install_protocol(&fs);
    let retail_log: Vec<String> = fixture
        .lines()
        .filter(|l| l.starts_with("PROBE "))
        .map(str::to_string)
        .collect();
    let theirs = rows(&retail_snaps(fixture, p), &phases(&retail_log), p);
    let (snaps, log) = ours(fs, map, weapon);
    let mine = rows(&snaps, &phases(&log), p);
    let mut bad = Vec::new();
    for (name, want) in &theirs {
        let got = mine.get(name);
        if got != Some(want) {
            bad.push(format!("{name}\n  retail {want:?}\n  ours   {got:?}"));
        }
    }
    assert!(theirs.len() >= 5, "{map}: the capture holds its phases");
    assert!(
        bad.is_empty(),
        "{map}: phases off retail's:\n{}",
        bad.join("\n")
    );
}

#[test]
fn a_rise_under_a_low_ceiling_is_refused_as_on_retail() {
    let fs = vcod_common::testing::game_fs_11();
    check(fs, CARENTAN, "mp_carentan", "m1carbine_mp");
}

#[test]
fn a_climber_s_stance_keys_are_stripped_as_on_retail() {
    let fs = vcod_common::testing::game_fs_11();
    check(fs, SHIP, "mp_ship", "enfield_mp");
}

#[test]
fn a_rise_under_a_low_ceiling_is_refused_as_on_15() {
    check(
        vcod_common::testing::game_fs_15(),
        CARENTAN_15,
        "mp_carentan",
        "m1carbine_mp",
    );
}

#[test]
fn a_climber_s_stance_keys_are_stripped_as_on_15() {
    check(
        vcod_common::testing::game_fs_15(),
        SHIP_15,
        "mp_ship",
        "enfield_mp",
    );
}

#[test]
fn a_rise_under_a_low_ceiling_is_refused_as_on_uo() {
    let fs = vcod_common::testing::uo_fs();
    check(fs, CARENTAN_UO, "mp_carentan", "m1carbine_mp");
}

#[test]
fn a_climber_s_stance_keys_are_stripped_as_on_uo() {
    let fs = vcod_common::testing::uo_fs();
    check(fs, SHIP_UO, "mp_ship", "enfield_mp");
}
