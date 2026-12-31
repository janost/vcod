//! What a mod's script reads back from the functions no stock script calls, against 1.1d, 1.5b and
//! UO (`client-probes/probe_mod_functions`; cod11-gsc-object-model.md 23.10).

use crate::common;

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
