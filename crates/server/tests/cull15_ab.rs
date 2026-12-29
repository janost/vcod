//! What a 1.5 server sends past the PVS cull, against retail's run of
//! `client-probes/probe_cull15` (cod15-protocol-diff.md 15): sounded and
//! looping models out of the PVS, a sounded `script_origin`, cull fog and
//! exponential fog. Per step the gate compares every change of the entity list
//! the viewer was sent, timed from the step's line.

use crate::common;

use vcod_common::net::protocol::{Cod1Wire, PROTOCOL_V6};

const MAP: &str = "mp_carentan";
const PROBE: &str = "probe_cull15";
const FIXTURE: &str = "tests/fixtures/entities/cull15-carentan.txt";

fn ours(fs: vcod_common::pk3::Pk3Fs) -> common::snapcull::Run {
    let p: &'static Cod1Wire = &PROTOCOL_V6;
    let (sv, now) = common::Boot {
        proto: Some(p),
        script: Some(include_str!(
            "../../gsc/tests/fixtures/semantics/client-probes/probe_cull15.gsc"
        )),
        ..common::Boot::new(MAP, PROBE)
    }
    .start(fs);
    common::snapcull::our_run(sv, now, p, 70_000)
}

#[test]
fn the_15_cull_matches_retail_step_for_step() {
    let Some(fs) = vcod_common::testing::game_fs_15() else {
        return;
    };
    let (rs, rsn) = common::snapcull::retail_run(FIXTURE, &PROTOCOL_V6);
    let (os, osn) = ours(fs);
    let names: Vec<&String> = rs.iter().map(|(n, _)| n).collect();
    assert_eq!(
        names,
        os.iter().map(|(n, _)| n).collect::<Vec<_>>(),
        "steps"
    );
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
        for ((rt, a), (ot, b)) in r.iter().zip(o) {
            assert!(
                a == b,
                "{name} at +{rt}: retail only {:?}, ours only {:?}",
                a.difference(b).collect::<Vec<_>>(),
                b.difference(a).collect::<Vec<_>>()
            );
            assert_eq!(rt, ot, "{name}: when the list changed");
        }
    }
}

/// 1.5b's `SV_inSnapshot` (cod11-hud-protocol.md 9),
/// `client-probes/probe_snapcull`.
#[test]
fn the_15_solid_eye_fog_and_compass_match_retail() {
    let Some(fs) = vcod_common::testing::game_fs_15() else {
        return;
    };
    common::snapcull::matches(
        "tests/fixtures/entities/snapcull-carentan-15.txt",
        fs,
        &PROTOCOL_V6,
    );
}
