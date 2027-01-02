//! CoD2's five stock gametypes on the stock maps through `Cod2Level` (cod2-map-cycle.md 2): two
//! clients join, answer the stock menus, spawn and play on with no script error and no builtin
//! unanswered.

use std::rc::Rc;

use crate::game::cod2_replay::Drive;
use vcod_common::pk3::Pk3Fs;

pub(crate) const GAMETYPES: [&str; 5] = ["dm", "tdm", "sd", "ctf", "hq"];

/// The spawn classnames `gametype`'s `Callback_StartGameType` reads.
fn spawn_classes(gametype: &str) -> &'static [&'static str] {
    match gametype {
        "dm" => &["mp_dm_spawn"],
        "tdm" | "hq" => &["mp_tdm_spawn"],
        "sd" => &["mp_sd_spawn_attacker", "mp_sd_spawn_defender"],
        "ctf" => &["mp_ctf_spawn_allied", "mp_ctf_spawn_axis"],
        _ => &[],
    }
}

pub(crate) fn stock_maps(fs: &Pk3Fs) -> Vec<String> {
    let mut maps: Vec<String> = fs
        .names_with_suffix(".d3dbsp")
        .into_iter()
        .filter_map(|p| {
            Some(
                p.strip_prefix("maps/mp/")?
                    .strip_suffix(".d3dbsp")?
                    .to_string(),
            )
        })
        .collect();
    maps.sort();
    maps
}

/// One gametype on one map: `Err` names what failed.
fn census_one(fs: &Rc<Pk3Fs>, map: &str, gametype: &str, secs: usize) -> Result<(), String> {
    let bytes = fs.read(&format!("maps/mp/{map}.d3dbsp")).unwrap();
    let world = vcod_cod2::world::from_bytes(&bytes).expect("parse map");
    let spots: Vec<[f32; 3]> = vcod_common::bsp::entity_blocks(&world.entities)
        .filter(|b| {
            b.get("classname")
                .is_some_and(|c| spawn_classes(gametype).contains(&c))
        })
        .filter_map(|b| vcod_common::bsp::parse_vec3(b.get("origin")?))
        .collect();
    let mut d = Drive::load(fs.clone(), map, gametype, &[]);
    let left = d.level.rt.unimplemented_builtins();
    if !left.is_empty() {
        return Err(format!("unanswered {left:?}"));
    }
    d.join(&[("a", Some("allies")), ("b", Some("axis"))]);
    let mut errs = Vec::new();
    for slot in 0..2 {
        if d.field(slot, "sessionstate") != "playing" {
            errs.push(format!("slot {slot} {}", d.field(slot, "sessionstate")));
            continue;
        }
        let o = d.level.players[slot].as_ref().unwrap().ps.origin;
        // `PlaceSpawnpoint` drops the spot to the ground: xy match only.
        if !spots
            .iter()
            .any(|s| (s[0] - o.x).abs() < 1.0 && (s[1] - o.y).abs() < 1.0)
        {
            errs.push(format!("slot {slot} spawned at {o} on no spawn point"));
        }
    }
    d.forward = [127; 2];
    d.frames(secs * 20);
    let aborts = d.level.rt.aborts();
    if !aborts.is_empty() {
        errs.push(aborts.join("\n"));
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

/// mp_breakout has sound effects.
#[test]
fn cod2_every_gametype_plays_on_two_maps() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let failures: Vec<String> = ["mp_toujane", "mp_breakout"]
        .iter()
        .flat_map(|map| GAMETYPES.iter().map(move |gt| (map, gt)))
        .filter_map(|(map, gt)| {
            census_one(&fs, map, gt, 20)
                .err()
                .map(|e| format!("{map} {gt}: {e}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// About 80 loads.
#[test]
#[ignore = "every stock gametype on every stock map: COD2_DIR, ~18 s"]
fn cod2_gametype_census() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let fs = Rc::new(fs);
    let mut failures = Vec::new();
    for map in stock_maps(&fs) {
        for gt in GAMETYPES {
            let r = census_one(&fs, &map, gt, 10);
            eprintln!("{map} {gt}: {r:?}");
            if let Err(e) = r {
                failures.push(format!("{map} {gt}: {e}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
