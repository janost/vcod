//! Retail's bodies capture (`vcod-cod2`'s `bodies/toujane-bodies.txt`, cod2-combat.md 6.2, 7.1)
//! replayed through `Cod2Level`: a man under a turned `trigger_radius` and under a turned brush
//! trigger, then four deaths, each thrown under a brush model that stops some boxes and not
//! others, then six by a single blow, then two whose callback waits before it clones, then seven
//! that start in solid, and last a man thrown and moved by `setOrigin` and by `linkTo`.

use vcod_cod2::pmove::anim::ANIM_TOGGLEBIT;

use crate::game::cod2_combat_ab::{Snap, parse, probe_parts, word};
use crate::game::cod2_movers_ab::{joined, probe, replay, vec};

const CAPTURE: &str = include_str!("../../../cod2/tests/fixtures/bodies/toujane-bodies.txt");
const GSC: &str = include_str!("../../../cod2/tests/fixtures/bodies/probe_bodies.gsc");

#[test]
fn a_dead_man_and_his_corpse_move_as_retails() {
    let cap = parse(CAPTURE);
    let begun = probe(&cap, "spawned ")[1].parse().unwrap();
    let Some((mut level, now)) = joined(&cap, ("probe_bodies", GSC), 0, begun) else {
        return;
    };
    // Retail's draws: a corpse at rest moves by its death anim.
    let dead = |s: &Snap| word(&s.ps, "pm_type") >= 6;
    let deaths = (cap.side.snaps.windows(2)).filter(|w| !dead(&w[0]) && dead(&w[1]));
    let anim = |w: &[Snap]| (word(&w[1].ps, "legsAnim") as i32) & !ANIM_TOGGLEBIT;
    level.rt.host.cod2_mut().death_pins = vec![deaths.map(anim).collect()];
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
    let ours: Vec<&str> = (level.rt.script_log().iter())
        .filter_map(|l| l.trim_end().strip_prefix("PROBE "))
        .collect();
    let same = |(a, r): (&&str, &String)| {
        let ((wa, va), (wr, vr)) = (probe_parts(a), probe_parts(r));
        wa == wr && va.iter().zip(&vr).all(|(a, r)| a.distance(*r) < 0.001)
    };
    assert!(
        ours.len() == cap.probes.len() && ours.iter().zip(&cap.probes).all(same),
        "over: trigger, isTouching; after: isTouching, corpse: ours {ours:#?} retail {:#?}",
        cap.probes
    );
}
