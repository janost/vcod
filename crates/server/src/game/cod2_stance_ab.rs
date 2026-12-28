//! Retail's stance capture (`vcod-cod2`'s `stance/toujane-poses.txt`, cod2-combat.md 7.1) replayed
//! through `Cod2Level`: what meets a standing, a crouched and a prone player's linked box.

use crate::game::cod2_combat_ab::{eword, parse};
use crate::game::cod2_movers_ab::{joined, probe, replay};

const CAPTURE: &str = include_str!("../../../cod2/tests/fixtures/stance/toujane-poses.txt");
const GSC: &str = include_str!("../../../cod2/tests/fixtures/stance/probe_stance.gsc");

#[test]
fn a_player_is_linked_in_his_stances_box() {
    let cap = parse(CAPTURE);
    let begun = probe(&cap, "spawned ")[1].parse().unwrap();
    let Some((mut level, now)) = joined(&cap, ("probe_stance", GSC), 1, begun) else {
        return;
    };
    let mut solid: Vec<String> = Vec::new();
    let mut last = 0;
    replay(&cap, (&mut level, now), 1, |level, snap| {
        let body = level.body_entity(1).expect("he plays");
        let body = crate::game::cod2_wire::to_cod2_entity(&body).unwrap();
        let word = eword(&body.f, "solid");
        if word != last {
            solid.push(format!("# solid {} {word:x}", snap.time));
            last = word;
        }
    });
    let retail: Vec<&str> = (CAPTURE.lines())
        .filter(|l| l.starts_with("# solid "))
        .collect();
    assert_eq!(solid, retail);
    let ours: Vec<&str> = (level.rt.script_log().iter())
        .filter_map(|l| l.trim_end().strip_prefix("PROBE "))
        .collect();
    assert_eq!(
        ours, cap.probes,
        "telefrag at 25..75 up, isTouching, trigger"
    );
}
