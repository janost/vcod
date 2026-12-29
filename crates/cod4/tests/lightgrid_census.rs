//! Every stock MP map's light grid (`vcod_cod4::lightgrid`, cod4-world.md 3.1): the rows cover
//! every entry, and a lookup at each static model's lighting origin and for a player on each spawn
//! point (3.3) finds grid corners and a probe (9.7). Prints a line per map.

use anyhow::ensure;
use std::collections::BTreeSet;
use std::sync::Mutex;
use vcod_cod4::assets::Assets;
use vcod_cod4::collision::ClipMap;
use vcod_cod4::lightgrid::LightGrid;
use vcod_cod4::map::Map;

/// The spawns outside the grid, by map and origin.
pub(crate) type Outside = BTreeSet<(String, [i32; 3])>;

/// A row's runs add up to its `colCount` and stay inside the entries, and each row's entries
/// start where the last row's ended. Returns the entries the rows cover.
fn check_rows(g: &LightGrid) -> anyhow::Result<usize> {
    let mut next = None;
    let mut covered = 0usize;
    for (r, &start) in g.row_data_start.iter().enumerate() {
        if start == 0xFFFF {
            continue;
        }
        let at = 4 * usize::from(start);
        let raw = &g.raw_row_data;
        ensure!(at + 12 <= raw.len(), "row {r} at {at} past {}", raw.len());
        let h = &raw[at..at + 12];
        let col_count = usize::from(u16::from_le_bytes([h[2], h[3]]));
        let z_count = u16::from_le_bytes([h[6], h[7]]);
        let first = u32::from_le_bytes([h[8], h[9], h[10], h[11]]) as usize;
        if let Some(n) = next {
            ensure!(first == n, "row {r} starts at entry {first}, not {n}");
        }
        let wide = usize::from(z_count > 255);
        let (mut cols, mut o, mut entries) = (0usize, at + 12, 0usize);
        while cols < col_count {
            ensure!(o + 2 <= raw.len(), "row {r} runs past the data");
            let (c, z) = (usize::from(raw[o]), usize::from(raw[o + 1]));
            ensure!(c > 0, "row {r}: a run of no columns");
            cols += c;
            entries += c * z;
            o += if z != 0 { 3 + wide } else { 2 };
        }
        ensure!(
            cols == col_count,
            "row {r}: runs of {cols} columns for {col_count}"
        );
        ensure!(
            first + entries <= g.entries.len(),
            "row {r}: entries {first}+{entries} of {}",
            g.entries.len()
        );
        next = Some(first + entries);
        covered += entries;
    }
    Ok(covered)
}

pub(crate) fn check(name: &str, map: &Map, assets: &Assets, outside: &Mutex<Outside>) {
    let g: &LightGrid = map.light_grid.as_ref().expect("the walk keeps the grid");
    let covered = check_rows(g).unwrap();
    assert_eq!(covered, g.entries.len(), "{name}: rows cover the entries");
    let clip = ClipMap::from_assets(assets).unwrap();
    let blocked = |a: [f32; 3], b: [f32; 3]| vcod_cod4::lightgrid::blocked(&clip, a, b);
    let probes = map.probe_finder();
    let (mut ground, mut missing, mut sunlit, mut dark) = (0, 0, 0, 0);
    let mut probe_differs = Vec::new();
    let (mut spot_models, mut spot_votes) = (0, 0);
    for sm in &map.static_models {
        if u32::from(sm.primary_light) > map.sun_light_index {
            spot_models += 1;
            let l = g.lighting_at(sm.lighting_origin, sm.primary_light, &blocked);
            if l.primary_light == sm.primary_light {
                spot_votes += 1;
            }
        }
        if probes.at(sm.lighting_origin) != sm.reflection_probe {
            probe_differs.push((sm.lighting_origin, sm.reflection_probe));
        }
        if sm.ground_lighting != [0; 4] {
            ground += 1;
            continue;
        }
        let l = g.lighting_at(sm.lighting_origin, sm.primary_light, &blocked);
        if l.primary_light == 0 && l.primary_weight == 255 {
            missing += 1;
        }
        match l.primary_weight {
            255 => sunlit += 1,
            0 => dark += 1,
            _ => {}
        }
    }
    // a standing player's lighting origin, 32 over each spawn point
    let (mut spawns, mut spawns_missing, mut spawns_spot) = (0, 0, 0);
    let lights = vcod_cod4::primarylight::PrimaryLights::of(map);
    for e in &map.entities {
        let get = |key: &str| e.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        if !get("classname").is_some_and(|c| c.starts_with("mp_") && c.ends_with("_spawn")) {
            continue;
        }
        let Some(o) = get("origin").and_then(vcod_common::bsp::parse_vec3) else {
            continue;
        };
        let at = [o[0], o[1], o[2] + 32.0];
        // a standing player's box, 15 across and 70 up
        let spot = lights.for_box([o[0], o[1], o[2] + 35.0], [15.0, 15.0, 35.0]);
        assert!(spot == 0 || u32::from(spot) > map.sun_light_index);
        let l = g.lighting_at(at, spot, &blocked);
        if l.primary_light == spot && spot != 0 {
            spawns_spot += 1;
        }
        let probe = probes.at(at);
        assert!(
            usize::from(probe) < map.reflection_probes.len(),
            "{name}: spawn {o:?} probe {probe}"
        );
        spawns += 1;
        if l.primary_light == 0 && l.primary_weight == 255 {
            spawns_missing += 1;
            outside
                .lock()
                .unwrap()
                .insert((name.to_owned(), o.map(|v| v as i32)));
        }
    }
    println!(
        "{name}: {} entries, {} colour sets, regions {}, sun {}; {} static models: \
             {ground} ground lit, {sunlit} in full light, {dark} without, {missing} missing; \
             {spawns} spawns, {spawns_missing} missing; {} static model probes differ",
        g.entries.len(),
        g.colors.len(),
        g.has_light_regions,
        g.sun_primary_light,
        map.static_models.len(),
        probe_differs.len(),
    );
    // every spot and omni light names a light def with an image
    for l in map
        .primary_lights
        .iter()
        .skip(map.sun_light_index as usize + 1)
    {
        let def = l.def.as_deref().expect("a primary light's def");
        let d = assets.light_defs.iter().find(|d| d.name == def);
        assert!(
            d.is_some_and(|d| d.image.is_some()),
            "{name}: light def {def}"
        );
    }
    eprintln!(
        "{name}: {} primary lights, {spot_models} static models on a spot or omni, {spot_votes} \
             lit by it, {spawns_spot} spawns lit by one",
        map.primary_lights.len()
    );
    assert_eq!(missing, 0, "{name}: a static model outside the grid");
    // the zone's probe is the one R_CalcReflectionProbeIndex picks at
    // the lighting origin, as an entity's is
    assert_eq!(probe_differs, [], "{name}: static model probes");
    assert!(spawns > 0, "{name}: no spawn point");
}

pub(crate) fn finish(outside: Outside) {
    assert!(
        outside.is_empty(),
        "spawn points outside the grid: {outside:?}"
    );
}
