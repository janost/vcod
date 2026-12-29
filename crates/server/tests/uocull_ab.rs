//! What UO sends past the PVS cull, step by step, against
//! `client-probes/probe_uocull` on mp_berlin (coduo-diff.md 9,
//! cod11-sound-system.md 9): the run of distinct entity lists the viewer was
//! sent, the map's ambient sound events left out. The `snapcull` gates replay
//! `probe_snapcull` against UO and 1.1d: an eye in a solid leaf, and the
//! compass, which reads each engine's `SV_inSnapshot` (protocol-1.1.md, "Which
//! entities a client is sent"; cod11-hud-protocol.md 9). 1.5's is in
//! `cull15_ab`.

use crate::common;

use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V22};

const MAP: &str = "mp_berlin";
const PROBE: &str = "probe_uocull";
const FIXTURE: &str = "tests/fixtures/vehicles/uocull-berlin.txt";

fn ours() -> common::snapcull::Run {
    let fs = vcod_common::testing::uo_fs().unwrap();
    let p: &'static Cod1Wire = &PROTOCOL_V22;
    let (sv, now) = common::Boot {
        proto: Some(p),
        script: Some(include_str!(
            "../../gsc/tests/fixtures/semantics/client-probes/probe_uocull.gsc"
        )),
        ..common::Boot::new(MAP, PROBE)
    }
    .start(fs);
    common::snapcull::our_run(sv, now, p, 40_000)
}

#[test]
fn the_uo_cull_matches_retail_step_for_step() {
    if vcod_common::testing::uo_fs().is_none() {
        eprintln!("COD_DIR has no uo/: skipping");
        return;
    }
    let (rs, rsn) = common::snapcull::retail_run(FIXTURE, &PROTOCOL_V22);
    let (os, osn) = ours();
    let names: Vec<&String> = rs.iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        os.iter().map(|(n, _)| n).collect::<Vec<_>>(),
        "steps"
    );
    // The sounded Panzer rides from the sound's frame up to 300 ms past it.
    let ridden = |snaps: &[(i32, common::snapcull::Ents)]| {
        let on = snaps.iter().position(|(_, e)| e.contains("109:12"))?;
        Some(snaps.get(on + 1)?.0 - snaps[on].0)
    };
    assert_eq!(ridden(&rsn), Some(350), "retail's window");
    assert_eq!(ridden(&osn), ridden(&rsn), "the sounded Panzer's window");
    let (r, o) = (
        common::snapcull::by_step(&rs, &rsn),
        common::snapcull::by_step(&os, &osn),
    );
    for name in names {
        let (r, o) = (&r[name], &o[name]);
        assert_eq!(
            r.len(),
            o.len(),
            "{name}: lists in the step: retail {r:?}, ours {o:?}"
        );
        for (i, ((_, a), (_, b))) in r.iter().zip(o).enumerate() {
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
