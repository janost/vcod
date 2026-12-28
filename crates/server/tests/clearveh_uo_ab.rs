//! `clearVehiclePosition` on a dropped weapon and a corpse in a UO tank's box
//! against retail's (`client-probes/probe_clearveh`, coduo-vehicles.md 16).
//! Where a `dropItem` lands and how high a corpse lies are `rand()` draws the
//! capture did not log (cod11-items.md 14.2), so those lines are compared
//! without the place, and a trace's without its fraction.

use crate::common;

/// What retail's `games_mp.log` held.
const RETAIL: &[&str] = &[
    "PROBE vehicle 186 panzeriv_mp (4676.00, -1979.00, -7.88)",
    "PROBE item near 157 (4804.28, -1979.00, -6.28)",
    "PROBE item far 158 (5314.24, -1979.00, -6.07)",
    "PROBE body near 64 (4770.19, -1919.00, -6.94)",
    "PROBE body far 65 (5182.19, -1919.00, -6.89)",
    "PROBE trace body -1 0.762253",
    "PROBE trace beside -1 0.762253",
    "PROBE call 7650",
    "PROBE after 7650 1 1 1 1",
    "PROBE death body 7650 64 64",
    "PROBE ended body 7650",
    "PROBE death near 7650 157 157",
    "PROBE ended near 7650",
    "PROBE after 7700 1 1 1 1",
    "PROBE spawn 7700 159",
    "PROBE spawn 7750 160",
    "PROBE spawn 7800 156",
    "PROBE spawn 7850 162",
    "PROBE after 7900 0 1 0 1",
    "PROBE done 7900",
];

const CLEARVEH_SEED: u64 = 5;

#[test]
fn a_vehicle_clears_a_dropped_weapon_and_a_corpse_as_retail_uo_does() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let fs = std::rc::Rc::new(fs);
    let src =
        std::fs::read_to_string("../gsc/tests/fixtures/semantics/client-probes/probe_clearveh.gsc")
            .expect("the probe");
    let (mut sv, mut now) = common::Boot {
        proto: Some(&vcod_common::net::protocol::PROTOCOL_V22),
        script: Some(&src),
        ..common::Boot::new("mp_cassino", "probe_clearveh")
    }
    .start(fs);
    // A `rand()` seed whose near toss lands in the tank's padded box, as
    // retail's did.
    sv.test_seed_rng(CLEARVEH_SEED);
    for _ in 0..10_000 / common::FRAME_MS {
        common::run_alone(&mut sv, &mut now, common::FRAME_MS);
        if (sv.script_log().iter()).any(|l| l.contains("PROBE after")) {
            break;
        }
    }
    let sent = sv.world_frame().culled;
    assert_eq!(
        [64, 65].map(|n| sent.contains_key(&n)),
        [false, true],
        "the unlinked corpse and the far one in the call's own frame"
    );
    common::run_alone(&mut sv, &mut now, 1_000);
    // `PROBE <kind> <tag> <number>`, the draws cut.
    let unplaced = |l: &str| -> String {
        let drawn = ["PROBE item ", "PROBE body ", "PROBE trace "];
        match drawn.iter().any(|k| l.starts_with(k)) {
            true => l.split(' ').take(4).collect::<Vec<_>>().join(" "),
            false => l.to_string(),
        }
    };
    let ours: Vec<String> = sv
        .script_log()
        .iter()
        .map(|l| l.trim())
        .filter(|l| l.starts_with("PROBE"))
        .map(unplaced)
        .collect();
    let retail: Vec<String> = RETAIL.iter().map(|l| unplaced(l)).collect();
    assert_eq!(ours, retail);
}
