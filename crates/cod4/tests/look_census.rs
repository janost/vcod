//! The fog and vision sets of every stock 1.7 MP map (docs/research/cod4-world.md 11): the exp fog
//! each map's scripts set, and the vision set the game type names after the prematch
//! (`vision/<map>.vision`), the prematch's `mpintro` and the client's `default`, all in
//! `common_mp`. Prints each map's fog and film (`--nocapture`). Vacuous without `COD4_DIR`.

use std::collections::BTreeSet;
use std::sync::Mutex;
use vcod_cod4::assets::Assets;
use vcod_cod4::look::{KEYS, map_fog, visions};

/// The maps whose vision file is in their own zone, without fog and with glow on.
#[derive(Default)]
pub(crate) struct Totals {
    own: BTreeSet<String>,
    fogless: BTreeSet<String>,
    glowing: BTreeSet<String>,
}

/// The vision file `name` in `common_mp`, or else in the map's `own` zone, has every key.
fn check_vision(name: &str, common: &Assets, own: Option<&Assets>, totals: &Mutex<Totals>) {
    // the maps after the first release carry theirs in their own zone
    let in_map;
    let file = match common.raw_files.iter().find(|r| {
        r.name
            .eq_ignore_ascii_case(&format!("vision/{name}.vision"))
    }) {
        Some(f) => f,
        None => {
            totals.lock().unwrap().own.insert(name.to_owned());
            in_map = own.expect("a map's own zone").raw_files.clone();
            &in_map
                .iter()
                .find(|r| {
                    r.name
                        .eq_ignore_ascii_case(&format!("vision/{name}.vision"))
                })
                .unwrap_or_else(|| panic!("no vision/{name}.vision"))
                .clone()
        }
    };
    let text = vcod_common::text::latin1(&file.data).to_ascii_lowercase();
    let missing: Vec<&str> = KEYS
        .into_iter()
        .filter(|k| {
            let key = k.to_ascii_lowercase();
            !text
                .lines()
                .any(|l| l.split_whitespace().next() == Some(key.as_str()))
        })
        .collect();
    if !missing.is_empty() {
        println!("{name}: leaves out {missing:?}");
    }
    assert!(
        missing.iter().all(|k| k.starts_with("r_glow")),
        "{name}: {missing:?}"
    );
}

pub(crate) fn check(name: &str, assets: &Assets, common: &Assets, totals: &Mutex<Totals>) {
    check_vision(name, common, Some(assets), totals);
    let zone = assets.raw_files.clone();
    let mut sets = visions(&common.raw_files);
    sets.extend(visions(&zone));
    let v = &sets[name];
    let film = format!(
        "film {} contrast {} brightness {} desaturation {}; glow {} cutoff {} \
             desaturation {} intensity {:?} radius {:?}",
        v.film.enable,
        v.film.contrast,
        v.film.brightness,
        v.film.desaturation,
        v.glow.enable,
        v.glow.bloom_cutoff,
        v.glow.bloom_desaturation,
        v.glow.bloom_intensity,
        v.glow.radius,
    );
    if v.glow.enable {
        totals.lock().unwrap().glowing.insert(name.to_owned());
    }
    match map_fog(&zone, name) {
        Some(fog) => {
            assert!(fog.density > 0.0 && fog.start >= 0.0, "{name}: {fog:?}");
            println!(
                "{name}: fog start {} halfway {:.0} colour {:?}; {film}",
                fog.start,
                std::f32::consts::LN_2 / fog.density,
                fog.color,
            );
        }
        None => {
            totals.lock().unwrap().fogless.insert(name.to_owned());
            println!("{name}: no fog; {film}");
        }
    }
}

pub(crate) fn finish(common: &Assets, totals: Totals) {
    let Totals {
        own,
        fogless,
        glowing,
    } = &totals;
    let none = Mutex::default();
    for name in ["mpintro", "default"] {
        check_vision(name, common, None, &none);
    }
    if std::env::var_os("COD4_MAPS").is_some() {
        return;
    }
    println!("in their own zone: {own:?}");
    let [fogless, glowing] =
        [fogless, glowing].map(|s| s.iter().map(String::as_str).collect::<Vec<_>>());
    // mp_cargoship's call is commented out, mp_killhouse has none
    assert_eq!(fogless, ["mp_cargoship", "mp_killhouse"]);
    // the sets that turn the glow on (cod4-world.md 11.4)
    assert_eq!(
        glowing,
        [
            "mp_bloc",
            "mp_bog",
            "mp_cargoship",
            "mp_citystreets",
            "mp_convoy",
            "mp_crash_snow",
            "mp_pipeline",
            "mp_vacant"
        ]
    );
}
