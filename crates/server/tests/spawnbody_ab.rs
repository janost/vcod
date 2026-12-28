//! A spawn inside another player against 1.1d, 1.5b and UO:
//! `client-probes/probe_spawnbody` (cod11-player-clip.md 13). On 1.5 and UO the
//! spawn's think runs his held keys, and `PM_trace` lets one that starts in the
//! body walk out of it, where one beside it is stopped; 1.1's null cmd moves
//! nobody. Exact: every `spawned` line with its frame's `touch` lines, and each
//! walk's stop origin to a thousandth.

use crate::common;

const SCRIPT: &str =
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_spawnbody.gsc");
const RETAIL_11: &str = include_str!("fixtures/playerstate/mp_carentan-dm-spawnbody-1.1.txt");
const RETAIL_15: &str = include_str!("fixtures/playerstate/mp_carentan-dm-spawnbody-1.5.txt");
const RETAIL_UO: &str = include_str!("fixtures/playerstate/mp_carentan-dm-spawnbody-uo.txt");
/// The `probe_moved 1` runs: four more `outside_in` spawns with the host
/// moved by `setOrigin` in the spawn's frame.
const MOVED_15: &str = include_str!("fixtures/playerstate/mp_carentan-dm-spawnbody-moved-1.5.txt");
const MOVED_UO: &str = include_str!("fixtures/playerstate/mp_carentan-dm-spawnbody-moved-uo.txt");

/// The spawner joined this long after the host.
const LATE_MS: i64 = 4000;

/// The script's log under ours, `PROBE` lines only.
fn ours(fs: vcod_common::pk3::Pk3Fs, moved: bool) -> Vec<String> {
    let (mut sv, mut now) = common::Boot {
        cvars: if moved { &[("probe_moved", "1")] } else { &[] },
        script: Some(SCRIPT),
        ..common::Boot::new("mp_carentan", "probe_spawnbody")
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, common::PROBE_JOIN_MS);
    let mut lobby = common::Lobby::new(sv, now);
    let add = |l: &mut common::Lobby| {
        let k = l.add("allies", "m1carbine_mp");
        l.peers[k].hold = common::ProbeHold {
            aim: true,
            sixty: true,
            ..Default::default()
        };
    };
    add(&mut lobby);
    let mut frames = 0i64;
    lobby.run_until_done(3000, |l| {
        if l.peers.len() < 2 && frames * common::FRAME_MS >= LATE_MS {
            add(l);
        }
        frames += 1;
        l.peers.iter_mut().for_each(common::Peer::send_probe);
        l.step(None);
    });
    lobby.log()
}

/// One trial or walk as both sides are held to it.
#[derive(Debug, PartialEq)]
enum Row {
    /// A `spawned` line less its time, and the `touch` lines of its frame,
    /// each as `(notified, other)`.
    Spawn(String, Vec<(String, String)>),
    /// A walk's stop origin, and whether each player was touched by the
    /// other while he pushed.
    Walk([f64; 3], bool, bool),
}

fn exact3(t: &[&str]) -> [f64; 3] {
    let f = |i: usize| t[2 * i].parse::<f64>().unwrap() + t[2 * i + 1].parse::<f64>().unwrap();
    [f(0), f(1), f(2)]
}

fn rows(log: &[String]) -> Vec<Row> {
    let lines: Vec<Vec<&str>> = log.iter().map(|l| l.split(' ').collect()).collect();
    let touches = |from: &str, to: Option<&str>| -> Vec<(String, String)> {
        lines
            .iter()
            .filter(|t| t[1] == "touch")
            .filter(|t| {
                let at: i32 = t[2].parse().unwrap();
                at >= from.parse::<i32>().unwrap() && to.is_none_or(|to| at <= to.parse().unwrap())
            })
            .map(|t| (t[3].to_string(), t[4].to_string()))
            .collect()
    };
    let mut out = Vec::new();
    for (i, t) in lines.iter().enumerate() {
        match t[1] {
            "spawned" => {
                let mut on: Vec<_> = touches(t[2], Some(t[2]));
                on.sort();
                out.push(Row::Spawn(t[3..].join(" "), on));
            }
            "walk" if t[4] == "stop" => {
                let start = lines[..i]
                    .iter()
                    .rev()
                    .find(|s| s[1] == "walk" && s[4] == "start")
                    .expect("a walk's start");
                let on = touches(start[2], Some(t[2]));
                let mover = t[3];
                let to_mover = on.iter().any(|(n, _)| n == mover);
                let to_other = on.iter().any(|(_, o)| o == mover);
                out.push(Row::Walk(exact3(&t[5..]), to_mover, to_other));
            }
            _ => {}
        }
    }
    out
}

/// `fixture` against ours; a `probe_moved` capture's header names the cvar.
fn check(fs: Option<vcod_common::pk3::Pk3Fs>, fixture: &str) {
    let Some(fs) = fs else {
        return;
    };
    let retail: Vec<String> = fixture
        .lines()
        .filter(|l| l.starts_with("PROBE "))
        .map(str::to_string)
        .collect();
    let moved = fixture
        .lines()
        .take_while(|l| l.starts_with('#'))
        .any(|l| l.contains("probe_moved 1"));
    let log = ours(fs, moved);
    let (theirs, mine) = (rows(&retail), rows(&log));
    let spawns = if moved { 12 } else { 8 };
    assert_eq!(
        theirs.len(),
        spawns + 2,
        "the capture's {spawns} spawns and two walks"
    );
    assert_eq!(mine.len(), theirs.len(), "ours ran every trial: {mine:#?}");
    let mut bad = Vec::new();
    for (k, (want, got)) in theirs.iter().zip(&mine).enumerate() {
        let same = match (want, got) {
            (Row::Walk(a, ta, oa), Row::Walk(b, tb, ob)) => {
                (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3) && ta == tb && oa == ob
            }
            _ => want == got,
        };
        if !same {
            bad.push(format!("row {k}: retail {want:?}\n        ours   {got:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn a_spawn_into_a_player_runs_null_on_retail() {
    check(vcod_common::testing::game_fs_11(), RETAIL_11);
}

#[test]
fn a_spawn_into_a_player_walks_out_of_him_as_on_15() {
    let fs = vcod_common::testing::game_fs_15();
    check(fs, RETAIL_15);
}

#[test]
fn a_spawn_into_a_player_walks_out_of_him_as_on_uo() {
    check(vcod_common::testing::uo_fs(), RETAIL_UO);
}

/// Player-clip doc 13.5.
#[test]
fn a_spawns_think_meets_a_player_where_the_script_just_moved_him_on_15() {
    let fs = vcod_common::testing::game_fs_15();
    check(fs, MOVED_15);
}

#[test]
fn a_spawns_think_meets_a_player_where_the_script_just_moved_him_on_uo() {
    check(vcod_common::testing::uo_fs(), MOVED_UO);
}
