//! The world sector tree across a `fast_restart` (cod4-collision.md
//! 3.4.1.5.1.1): the `tree_restart` probe's two rounds on mp_crash `war`,
//! against retail 1.7's take. Needs `COD4_DIR`.

use std::time::{Duration, Instant};

use super::*;

static PROBE: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../cod4/tests/fixtures/gsc/tree_restart");

/// The probe's `PROBE tree` lines out of `games_mp.log`, both rounds, its
/// `map_restart( true )` between them; `None` without an install.
fn probe_rounds() -> Option<Vec<String>> {
    let install = vcod_cod4::testing::cod4_install()?;
    let tmp = tempfile::tempdir().unwrap();
    let mut sv = Cod4Server::new(
        Cod4Config {
            map: "mp_crash".into(),
            gametype: "war".into(),
            hostname: "vcod".into(),
            max_clients: 8,
        },
        7,
    );
    sv.set_cvar("sv_pure", "0");
    sv.set_cvar("fs_homepath", &tmp.path().display().to_string());
    sv.set_cvar("g_logSync", "1");
    sv.set_script_overrides(std::path::PathBuf::from(&*PROBE));
    sv.load(Some(&install)).unwrap();
    let log = tmp.path().join("main/games_mp.log");
    let mut now = Instant::now();
    for _ in 0..400 {
        now += Duration::from_millis(50);
        <Cod4Game as crate::engine::GameModule>::drain_console(&mut sv, now);
        sv.tick_frames(now, 1);
        sv.take_outgoing();
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("PROBE tree done") {
            let lines = text
                .lines()
                .filter_map(|l| l.split_once("PROBE tree ").map(|(_, r)| r.to_string()))
                .collect();
            return Some(lines);
        }
    }
    panic!("no `PROBE tree done` in 20 s");
}

/// Retail's take (cod4-collision.md 3.4.1.5.1.1): round 2's order differs
/// from round 1's at five of the six spots, from the static models round 1
/// pushed down. A tree built afresh at the restart logs round 1's order
/// again.
#[test]
fn the_tree_restart_probe_logs_retails_two_rounds() {
    let Some(ours) = probe_rounds() else { return };
    let retail: Vec<&str> =
        include_str!("../../../cod4/tests/fixtures/clip/tree-restart-mp_crash-1.7.txt")
            .lines()
            .filter_map(|l| l.strip_prefix("PROBE tree "))
            .collect();
    assert_eq!(ours, retail, "{}", ours.join("\n"));
}
