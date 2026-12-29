//! Whether a lean moves the eye a snapshot is culled from, against retail
//! 1.1d's: `client-probes/probe_leanpvs` holds a watcher and a target where the
//! PVS changes along the watcher's lean (cod11-combat.md 3.6.1).

use crate::common;
use vcod_common::net::Msec;

const SCRIPT: &str =
    include_str!("../../gsc/tests/fixtures/semantics/client-probes/probe_leanpvs.gsc");
const FIXTURE: &str = include_str!("fixtures/leanpvs/mp_carentan-leanpvs.txt");

/// Server time before ours' target connects, and how long after it the
/// watcher does: the recipe's first playing snapshots, 7700 and 9900.
const TARGET_JOIN_MS: i64 = 6900;
const WATCHER_LATE_MS: i64 = 2200;

/// The watcher's snapshot span the fixture covers.
const FROM_MS: i32 = 14000;
const TO_MS: i32 = 27000;

/// Ours' changes in whether the watcher's snapshots carry the target's
/// entity, as `(serverTime, seen)`.
fn ours() -> Vec<(i32, bool)> {
    let fs = vcod_common::testing::game_fs_11().expect("checked by the caller");
    let map = "mp_carentan";
    let (mut sv, mut now) = common::Boot {
        script: Some(SCRIPT),
        ..common::Boot::new(map, "probe_leanpvs")
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, TARGET_JOIN_MS);
    let aim = || common::ProbeHold {
        aim: true,
        framed: true,
        ..Default::default()
    };
    let mut l = common::Lobby::new(sv, now);
    let target = l.add("axis", "kar98k_mp");
    l.peers[target].hold = aim();
    let mut seen: Vec<(i32, bool)> = Vec::new();
    let mut last_time = 0;
    let mut i = 0;
    l.run_until_done(1000, |l| {
        if l.peers.len() == 1 && i * common::FRAME_MS >= WATCHER_LATE_MS {
            let watcher = l.add("allies", "springfield_mp");
            l.peers[watcher].hold = aim();
        }
        i += 1;
        // The watcher's packet first.
        let order: Vec<usize> = (0..l.peers.len()).rev().collect();
        for &k in &order {
            l.peers[k].send_probe();
        }
        l.step(Some(&order));
        if let Some(s) = l.peers.get(1).and_then(|w| w.cl.snapshots().newest())
            && s.server_time != Msec::from_raw(last_time)
            && (FROM_MS..=TO_MS).contains(&s.server_time.raw())
        {
            last_time = s.server_time.raw();
            let carried = s.entities.contains_key(&0);
            if seen.last().is_none_or(|&(_, v)| v != carried) {
                seen.push((s.server_time.raw(), carried));
            }
        }
    });
    seen
}

#[test]
fn a_leaning_eye_culls_the_snapshot_as_on_retail() {
    if vcod_common::testing::game_fs_11().is_none() {
        return;
    }
    let retail: Vec<(i32, bool)> = FIXTURE
        .lines()
        .filter_map(|l| {
            let mut t = l.strip_prefix("SEEN ")?.split(' ');
            Some((t.next()?.parse().ok()?, t.next()? == "1"))
        })
        .collect();
    let ours = ours();
    assert_eq!(ours, retail, "the target in the watcher's snapshots");
}
