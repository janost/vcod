//! Retail's bodies capture (`vcod-cod2`'s `bodies/toujane-bodies.txt`, cod2-combat.md 6.2, 7.1)
//! replayed through `Cod2Level`: a man under a turned `trigger_radius`, then four deaths, each
//! thrown under a brush model that stops some boxes and not others.

use crate::game::cod2_combat_ab::{parse, probe_parts, word};
use crate::game::cod2_movers_ab::{joined, probe, replay, vec};

const CAPTURE: &str = include_str!("../../../cod2/tests/fixtures/bodies/toujane-bodies.txt");
const GSC: &str = include_str!("../../../cod2/tests/fixtures/bodies/probe_bodies.gsc");

#[test]
fn a_dead_man_and_his_corpse_keep_retails_boxes() {
    let cap = parse(CAPTURE);
    let begun = probe(&cap, "spawned ")[1].parse().unwrap();
    let Some((mut level, now)) = joined(&cap, ("probe_bodies", GSC), 0, begun) else {
        return;
    };
    let mut bad: Vec<String> = Vec::new();
    replay(&cap, (&mut level, now), 0, |level, snap| {
        let ours = level.wire_playerstate(0, 0).unwrap();
        for w in ["pm_type", "maxs[2]"] {
            let (a, r) = (word(&ours, w), word(&snap.ps, w));
            if a != r {
                bad.push(format!("{}: {w} ours {a:x} retail {r:x}", snap.time));
            }
        }
        let (a, r) = (vec(&ours, "origin"), vec(&snap.ps, "origin"));
        if a.distance(r) > 0.001 {
            bad.push(format!("{}: ours at {a}, retail at {r}", snap.time));
        }
    });
    let shown = bad[..bad.len().min(20)].join("\n");
    assert!(bad.is_empty(), "{} off:\n{shown}", bad.len());
    let after = |l: &&str| l.starts_with("after ");
    let ours: Vec<&str> = (level.rt.script_log().iter())
        .filter_map(|l| l.trim_end().strip_prefix("PROBE "))
        .filter(after)
        .collect();
    let retail: Vec<&str> = cap
        .probes
        .iter()
        .map(String::as_str)
        .filter(after)
        .collect();
    let same = |(a, r): (&&str, &&str)| {
        let ((wa, va), (wr, vr)) = (probe_parts(a), probe_parts(r));
        wa == wr && va.iter().zip(&vr).all(|(a, r)| a.distance(*r) < 0.001)
    };
    assert!(
        ours.len() == retail.len() && ours.iter().zip(&retail).all(same),
        "isTouching, the corpse: ours {ours:#?} retail {retail:#?}"
    );
}
