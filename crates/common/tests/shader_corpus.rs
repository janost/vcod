//! Stock-pak census for the parsed shader library. Needs `COD_DIR` at a 1.1
//! install (`testing::game_fs_11`); skips silently otherwise.

use std::collections::BTreeSet;
use vcod_common::{
    assets, bsp,
    pk3::Pk3Fs,
    shader::{BlendFactor, DlightDraw, ImageRef, ShaderLib, WarnSet, parse_shader, split_blocks},
};

/// Stage image paths allowed to miss every stock pak: `$dlight` is CoD's engine-made dlight blob,
/// never a file, and mp_ship's flag texture ships in no stock pak (retail binds its default image
/// there too).
const UNRESOLVED_STAGE_IMAGES: &[&str] = &["$dlight", "textures/battleship/deckflag_np.tga"];

/// Shader doc 3: the `perLight` blocks take their own stages, blended ones too, and `dlightshader`
/// is the blob. Stage images go through the renderer's probe chain.
#[test]
fn stock_mp_shaders_draw_sky_images_and_dlights() {
    let Some(fs) = vcod_common::testing::stock_fs_11() else {
        return;
    };
    let lib = ShaderLib::load(&fs);
    let materials = lib.materials();
    let blob = lib.get("dlightshader").expect("gfx.shader's dlightshader");
    assert_eq!(
        blob.stages.first().and_then(|s| s.blend),
        Some((BlendFactor::DstColor, BlendFactor::One))
    );
    let maps: Vec<String> = fs
        .find_maps()
        .into_iter()
        .filter(|m| m.starts_with("mp_"))
        .collect();
    assert!(!maps.is_empty(), "no MP maps found in stock paks");

    let mut skyless = Vec::new();
    let mut unresolved: BTreeSet<String> = BTreeSet::new();
    let mut checked = 0usize;
    let (mut per_light, mut copies, mut blobs, mut none) = (BTreeSet::new(), 0, 0, 0);
    for map in &maps {
        let entry = fs.resolve_map(map).unwrap();
        let b = bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let mats: BTreeSet<String> = b
            .soups
            .iter()
            .map(|s| {
                b.materials[s.material as usize]
                    .name
                    .to_lowercase()
                    .replace('\\', "/")
            })
            .collect();
        if !materials
            .sky_blocks()
            .any(|s| mats.contains(s.name.as_str()))
        {
            skyless.push(map.clone());
        }
        for mat in &mats {
            let Some(sh) = lib.get(mat) else { continue };
            for st in &sh.stages {
                for bundle in &st.bundles {
                    let mut paths: Vec<&str> = match &bundle.image {
                        ImageRef::Path(p) => vec![p.as_str()],
                        _ => vec![],
                    };
                    if let Some(anim) = &bundle.anim {
                        paths.extend(anim.paths.iter().map(String::as_str));
                    }
                    for p in paths {
                        checked += 1;
                        let resolved = assets::resolve_bundle_image(&fs, p).is_some();
                        if !resolved && !UNRESOLVED_STAGE_IMAGES.contains(&p) {
                            unresolved.insert(p.to_string());
                        }
                    }
                }
            }
            if sh.stages.is_empty() {
                continue;
            }
            match sh.dlight_draw() {
                Some(DlightDraw::Stages(_)) if !sh.per_light.is_empty() => {
                    per_light.insert(format!("{map} {mat}"));
                }
                Some(DlightDraw::Stages(_)) => copies += 1,
                Some(DlightDraw::Blob) => blobs += 1,
                None => none += 1,
            }
        }
    }
    assert!(
        skyless.is_empty(),
        "MP maps with no sky-parms material among their soup materials: {skyless:?}"
    );
    assert!(
        unresolved.is_empty(),
        "{checked} stage image paths checked, {} unresolved: {unresolved:?}",
        unresolved.len()
    );
    assert_eq!(
        per_light.into_iter().collect::<Vec<_>>(),
        [
            "mp_chateau textures/austria/windows/litwindow1aext",
            "mp_powcamp textures/austria/windows/barrackswindow3",
            "mp_ship textures/battleship/bridgewindow2broken",
            "mp_ship textures/battleship/bridgewindowbroken",
            "mp_ship textures/battleship/shipdoor3a",
            "mp_ship textures/battleship/shipdoor3b_trans",
            "mp_ship textures/battleship2a/shipdoor2a",
            "mp_ship textures/battleship2a/shipdoor2a_trans",
        ]
    );
    // mp_ship's flag decks take the blob: their perLight stage needs three units
    assert_eq!((copies, blobs, none), (31, 7, 2));
}

/// Retail's own complaints about stock scripts and the keywords vcod approximates are debug notes,
/// so a warning here is syntax vcod misreads. `SHADER_WARNS=1` prints them.
fn parses_without_warnings(fs: &Pk3Fs) {
    let mut warns = WarnSet::new();
    let lib = ShaderLib::load_with(fs, &mut warns);
    let blocks = lib.materials().len();
    assert!(blocks > 500, "only {blocks} blocks");
    let stypes = fs.names_with_suffix(".stype");
    assert!(!stypes.is_empty(), "no shader type templates");
    for path in stypes {
        let text = vcod_common::text::latin1(&fs.read(&path).unwrap());
        for (_, body) in split_blocks(&text).into_iter().take(1) {
            parse_shader(&path, &body, &mut warns);
        }
    }
    let mut all: Vec<String> = warns
        .messages()
        .map(|(name, msg)| format!("{name}: {msg}"))
        .collect();
    all.sort();
    if std::env::var_os("SHADER_WARNS").is_some() {
        for w in &all {
            eprintln!("{w}");
        }
    }
    assert!(all.is_empty(), "{} warnings: {all:#?}", all.len());
}

#[test]
fn stock_shaders_parse_without_warnings() {
    if let Some(fs) = vcod_common::testing::stock_fs() {
        parses_without_warnings(&fs);
    }
}

mod uo {
    use super::*;

    #[test]
    fn uo_shaders_parse_without_warnings() {
        if vcod_common::testing::uo_fs().is_none() {
            return;
        }
        let uo = vcod_common::testing::game_dir().join("uo");
        parses_without_warnings(&Pk3Fs::open_search(&uo, None, None, true).unwrap());
    }
}
