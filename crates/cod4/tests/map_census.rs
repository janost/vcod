//! Every stock MP map zone (`zone/english/mp_*.ff`, the `_load` zones aside) built into a [`Map`],
//! which fails on an index out of range; every world material's textures name an image, and every
//! image decodes or stands in [`CODE_IMAGES`].
//!
//! Prints a line per map and the techsets the classifier leaves in [`Family::Other`]; `--nocapture`
//! shows them. `COD4_MAPS=a,b` keeps only maps whose name holds one of those words.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use vcod_cod4::map::Map;
use vcod_cod4::source::{Cod4Source, ImageOrigin};
use vcod_cod4::techset::Family;

/// Images a stock map names that neither its zone nor the iwds carry:
/// the water materials' `watersetup*`, made at run time from their
/// `water_t`.
const CODE_IMAGES: [&str; 2] = ["watersetup0", "watersetup1"];

/// What the maps add up to; an image is decoded once across them.
#[derive(Default)]
pub(crate) struct Totals {
    decoded: BTreeSet<String>,
    other: BTreeMap<String, usize>,
    missing: BTreeSet<String>,
    failed: Vec<String>,
}

pub(crate) fn check(name: &str, map: &Map, src: &mut Cod4Source, totals: &Mutex<Totals>) {
    assert_eq!(map.bsp_name, format!("maps/mp/{name}.d3dbsp"));
    assert!(!map.surfaces.is_empty() && !map.cells.is_empty());
    assert_eq!(
        map.entities.first().and_then(|e| {
            e.iter()
                .find(|(k, _)| k == "classname")
                .map(|(_, v)| v.as_str())
        }),
        Some("worldspawn"),
        "{name}"
    );
    let mut used = vec![false; map.materials.len()];
    for s in &map.surfaces {
        used[s.material as usize] = true;
    }
    for (m, _) in map.materials.iter().zip(&used).filter(|(_, u)| **u) {
        for t in &m.textures {
            assert!(
                t.image.is_some(),
                "{name}: {} has a texture without an image",
                m.name
            );
        }
        let class = m
            .class
            .unwrap_or_else(|| panic!("{name}: {} has no techset", m.name));
        if class.family == Family::Other {
            let other = &mut totals.lock().unwrap().other;
            *other.entry(m.techset.clone().unwrap()).or_default() += 1;
        }
    }
    let (mut zone, mut iwd) = (0, 0);
    for img in image_names(map) {
        match src.image_origin(img) {
            Some(ImageOrigin::Zone) => zone += 1,
            Some(ImageOrigin::Iwd) => iwd += 1,
            None => {
                totals.lock().unwrap().missing.insert(img.to_owned());
                continue;
            }
        }
        let new = totals
            .lock()
            .unwrap()
            .decoded
            .insert(img.to_ascii_lowercase());
        if new && let Err(e) = src.image(img) {
            totals
                .lock()
                .unwrap()
                .failed
                .push(format!("{name}: {img}: {e:#}"));
        }
    }
    println!(
        "{name}: {} vertices, {} surfaces, {} materials, {} cells, {} portals, {} static models, {} entities; images {zone} zone {iwd} iwd",
        map.vertices.len(),
        map.surfaces.len(),
        map.materials.len(),
        map.cells.len(),
        map.cells.iter().map(|c| c.portals.len()).sum::<usize>(),
        map.static_models.len(),
        map.entities.len(),
    );
}

/// Every image the map names (materials, lightmaps, probes, sky, outdoor), each once.
fn image_names(map: &Map) -> BTreeSet<&str> {
    let mut out = BTreeSet::new();
    for m in &map.materials {
        out.extend(m.textures.iter().filter_map(|t| t.image.as_deref()));
    }
    for l in &map.lightmaps {
        out.extend(l.iter().flatten().map(String::as_str));
    }
    out.extend(map.reflection_probes.iter().flatten().map(String::as_str));
    out.extend(map.sky_image.as_deref());
    out.extend(map.outdoor_image.as_deref());
    out
}

pub(crate) fn finish(totals: Totals) {
    let Totals {
        decoded,
        other,
        missing,
        failed,
    } = totals;
    println!("techsets left in Other (world materials using them): {other:?}");
    println!("images decoded: {}", decoded.len());
    assert!(failed.is_empty(), "{failed:#?}");
    let expected: BTreeSet<String> = CODE_IMAGES.iter().map(|s| s.to_string()).collect();
    assert!(missing.is_subset(&expected), "images nowhere: {missing:?}");
    if std::env::var_os("COD4_MAPS").is_none() {
        assert_eq!(missing, expected);
    }
}
