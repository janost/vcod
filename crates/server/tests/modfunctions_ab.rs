//! What a mod's script reads back from the functions no stock script calls, against 1.1d, 1.5b and
//! UO (`client-probes/probe_mod_functions`; cod11-gsc-object-model.md 23.10).

use crate::common;
use vcod_common::net::msg::PsField;

fn check(fs: Option<vcod_common::pk3::Pk3Fs>, retail: &str) {
    let Some(fs) = fs else { return };
    let probe = "probe_mod_functions";
    let src = common::client_probe(probe);
    let (mut sv, mut now) = common::Boot {
        script: Some(&src),
        ..common::Boot::new("mp_carentan", probe)
    }
    .start(fs);
    common::run_alone(&mut sv, &mut now, 1500);
    let ours: Vec<&str> = (sv.script_log().iter())
        .map(|l| l.trim_end())
        .filter(|l| l.starts_with("PROBE"))
        .collect();
    let retail: Vec<&str> = retail.lines().filter(|l| l.starts_with("PROBE")).collect();
    let wrong: Vec<String> = (ours.iter().zip(&retail))
        .filter(|(a, b)| a != b)
        .map(|(a, b)| format!("ours   {a}\nretail {b}"))
        .collect();
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    assert_eq!(ours.len(), retail.len(), "{:?}", ours.last());
}

/// `client-probes/probe_viewkick` on retail UO: `damageEvent`, `damageCount` and the health of the
/// viewer. The call alone moves none of them, and a hit ahead of it in the frame goes unfelt.
#[test]
fn a_view_kick_leaves_a_player_what_retail_uo_does() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let src = common::client_probe("probe_viewkick");
    let boot = common::Boot {
        script: Some(&src),
        ..common::Boot::new("mp_carentan", "probe_viewkick")
    };
    let (sv, now) = boot.start(fs);
    let mut l = common::Lobby::new(sv, now);
    l.add("allies", "m1garand_mp");
    let mut seen = Vec::new();
    l.run_until_done(800, |l| {
        let p = &mut l.peers[0];
        p.cl.send_frame(&common::holding(&p.cl));
        l.step(None);
        if l.sv.script_log().iter().any(|x| x.contains("PROBE phase")) {
            let (p, ps) = (l.peers[0].cl.protocol(), &l.snap(0).ps);
            let hit = [PsField::DamageEvent, PsField::DamageCount].map(|f| ps.get(p, f));
            seen.push((hit, ps.arrays.stats[0]));
        }
    });
    seen.dedup();
    assert_eq!(seen, [([0, 0], 100), ([1, 20], 80), ([2, 20], 80)]);
}

#[test]
fn a_mods_functions_answer_like_retail_1_1() {
    check(
        vcod_common::testing::game_fs_11(),
        include_str!("fixtures/modfunctions/1.1d.txt"),
    );
}

#[test]
fn a_mods_functions_answer_like_retail_1_5() {
    check(
        vcod_common::testing::game_fs_15(),
        include_str!("fixtures/modfunctions/1.5b-uo.txt"),
    );
}

#[test]
fn a_mods_functions_answer_like_retail_uo() {
    check(
        vcod_common::testing::uo_fs(),
        include_str!("fixtures/modfunctions/1.5b-uo.txt"),
    );
}
