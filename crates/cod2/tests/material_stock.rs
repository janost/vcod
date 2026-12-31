//! The material chain against a CoD2 1.3 install (`COD2_DIR`): every stock
//! material, techset, technique and statemap parses and they reference each
//! other. Without the install it passes vacuously.

use std::collections::{HashMap, HashSet};
use vcod_cod2::material::{HEADER_LEN, MaterialFile, StateMap, Technique, TechniqueSet, semantic};
use vcod_common::bytes::{u16_at, u32_at};
use vcod_common::pk3::Pk3Fs;

struct Stock {
    materials: Vec<MaterialFile>,
    techsets: HashMap<String, TechniqueSet>,
    techniques: HashMap<String, Technique>,
    statemaps: HashMap<String, StateMap>,
}

/// A stock file's header, tables and strings own every byte once (2).
fn assert_exact_cover(path: &str, data: &[u8]) {
    let mut owners = vec![0u32; data.len()];
    let mut own = |at: usize, len: usize| owners[at..at + len].iter_mut().for_each(|n| *n += 1);
    own(0, HEADER_LEN);
    // A set: fields may share a whole string.
    let mut strings = HashSet::from([0x00, 0x04, 0x38].map(|at| u32_at(data, at)));
    let textures = u16_at(data, 0x34) as usize;
    let textures_at = u32_at(data, 0x3c) as usize;
    assert!(textures == 0 || textures_at == HEADER_LEN, "{path}");
    for i in 0..textures {
        let at = textures_at + 12 * i;
        own(at, 12);
        strings.insert(u32_at(data, at));
        let u = u32_at(data, at + 8);
        if data[at + 5] == semantic::WATER {
            own(u as usize, 32);
            strings.extend(Some(u32_at(data, u as usize + 28)).filter(|&map| map != 0));
        } else {
            strings.insert(u);
        }
    }
    for i in 0..u16_at(data, 0x36) as usize {
        let at = u32_at(data, 0x40) as usize + 20 * i;
        own(at, 20);
        strings.insert(u32_at(data, at));
    }
    for at in strings {
        let at = at as usize;
        let len = data[at..].iter().position(|&b| b == 0).unwrap();
        own(at, len + 1);
    }
    let stray = owners.iter().position(|&n| n != 1);
    assert_eq!(stray, None, "{path}: a byte with no owner or two");
}

/// The files directly in `dir/` with `ext`, parsed, keyed by base name.
fn parse_dir<T>(
    fs: &Pk3Fs,
    dir: &str,
    ext: &str,
    parse: impl Fn(&str) -> anyhow::Result<T>,
) -> HashMap<String, T> {
    fs.list_prefix(dir)
        .into_iter()
        .filter_map(|p| Some((p[dir.len()..].strip_suffix(ext)?.to_string(), p)))
        .map(|(name, path)| {
            let bytes = fs.read(&path).unwrap();
            let src = vcod_common::text::latin1(&bytes);
            let v = parse(&src).unwrap_or_else(|e| panic!("{path}: {e:#}"));
            (name, v)
        })
        .collect()
}

fn load(fs: &Pk3Fs) -> Stock {
    const SKIP: [&str; 4] = ["techniques/", "techniquesets/", "statemaps/", "shaders/"];
    let mut materials = Vec::new();
    for path in fs.list_prefix("materials/") {
        let rel = &path["materials/".len()..];
        if rel.is_empty() || rel.ends_with('/') || SKIP.iter().any(|s| rel.starts_with(s)) {
            continue;
        }
        let bytes = fs.read(&path).unwrap();
        let m = MaterialFile::parse(&bytes).unwrap_or_else(|e| panic!("{path}: {e:#}"));
        assert_eq!(m.name.to_lowercase(), rel, "{path}: name field");
        assert_exact_cover(&path, &bytes);
        materials.push(m);
    }
    Stock {
        materials,
        techsets: parse_dir(
            fs,
            "materials/techniquesets/",
            ".techset",
            TechniqueSet::parse,
        ),
        techniques: parse_dir(fs, "materials/techniques/", ".tech", Technique::parse),
        statemaps: parse_dir(fs, "materials/statemaps/", ".sm", StateMap::parse),
    }
}

#[test]
fn stock_material_chain_parses_and_links() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let s = load(&fs);
    assert_eq!(s.materials.len(), 3765);
    assert_eq!(s.techsets.len(), 77);
    assert_eq!(s.techniques.len(), 258);
    assert_eq!(s.statemaps.len(), 27);

    let used: HashSet<&str> = s
        .materials
        .iter()
        .map(|m| m.technique_set.as_str())
        .collect();
    assert_eq!(used.len(), 64);
    // `shadowoverlay` names a set only `materials_dx7/` holds.
    let missing: Vec<&str> = used
        .iter()
        .copied()
        .filter(|ts| !s.techsets.contains_key(*ts))
        .collect();
    assert_eq!(missing, ["shadowoverlay"]);
    // Three `_scroll` sets no material uses name techniques that were
    // never shipped; every set in use resolves.
    let mut broken: Vec<&str> = s
        .techsets
        .iter()
        .filter(|(_, set)| set.iter().any(|(_, t)| !s.techniques.contains_key(t)))
        .map(|(name, _)| name.as_str())
        .collect();
    broken.sort();
    assert_eq!(
        broken,
        [
            "phong_alphatest_detail_scroll",
            "phong_alphatest_spec_detail_scroll",
            "phong_replace_detail_scroll"
        ]
    );
    assert!(broken.iter().all(|b| !used.contains(b)));
    let mut passes = 0;
    for (name, t) in &s.techniques {
        for sm in &t.state_maps {
            passes += 1;
            assert!(s.statemaps.contains_key(sm), "{name}: {sm}");
        }
    }
    assert_eq!(passes, 260);

    // Every pass's statemap has a rule for the material's stateBits.
    let mut unmatched = Vec::new();
    for m in &s.materials {
        let Some(set) = s.techsets.get(&m.technique_set) else {
            continue;
        };
        for (_, t) in set.iter() {
            for sm in &s.techniques[t].state_maps {
                if let Err(g) = s.statemaps[sm].apply(m.state_bits) {
                    unmatched.push((m.name.as_str(), t, sm.as_str(), g));
                }
            }
        }
    }
    assert!(unmatched.is_empty(), "no statemap rule: {unmatched:?}");

    // The opaque word under `fogged` turns alpha writes on.
    let fogged = &s.statemaps["fogged"];
    assert_eq!(fogged.apply([0x2812_8812, 5]), Ok([0x3812_8812, 5]));
}
