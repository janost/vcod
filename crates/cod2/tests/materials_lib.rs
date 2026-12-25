//! `vcod_cod2::materials` against a CoD2 1.3 install (`COD2_DIR`): every
//! stock material compiles. Without the install it passes vacuously.

use std::collections::BTreeSet;
use vcod_cod2::d3dbsp::D3dBsp;
use vcod_cod2::materials::{self, FallbackUse, fallback_use};
use vcod_common::material::{ModelLight, SORT_DECAL, Technique};

/// What `compile_all` fills from a material's set, one stock material a rule
/// (cod2-materials.md 9.4..9.8, 9.11).
#[test]
fn stock_materials_compile() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let (lib, report) = materials::compile_all(&fs).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(lib.warn_count(), report.warnings.len());
    let shown = |s: &&String| matches!(fallback_use(s), FallbackUse::Visible(_));
    let mut shown = report.fallbacks.keys().filter(shown);
    assert!(shown.all(|s| s.starts_with("shadow")));

    let get = |name: &str| lib.get(name).unwrap_or_else(|| panic!("{name}"));
    let brick = get("detail_brick_1");
    let (probe, smodel) = (brick.probe.unwrap(), brick.smodel.unwrap());
    assert!(probe.specular && smodel.specular && !probe.alpha && !smodel.alpha);
    let bomb = get("mtl_tntbomb_obj");
    assert_eq!(bomb.model_light, ModelLight::Objective);
    assert!(bomb.probe.is_none() && bomb.smodel.is_none());
    let cookie = |name| (get(name).cookie.caster, get(name).cookie.receiver);
    assert_eq!(cookie("detail_brick_1"), (true, true));
    assert_eq!(cookie("mtl_caen_decal_lightstain_01"), (false, true));
    let mist = get("gfx_mist");
    assert_eq!(mist.feather, Some(0.025));
    assert!(mist.sort > SORT_DECAL);
    assert_eq!(brick.feather, None);
}

/// The scene fog (cod2-materials.md 4.1): every stock material's linear
/// and exp fog techniques agree on whether it fogs, and mp_carentan's
/// world fogs under its `setExpFog` save its sky, triangle for triangle
/// the bulk of what it draws.
#[test]
fn carentan_world_fogs_under_the_fogged_techniques() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let (lib, report) = materials::compile_all(&fs).unwrap();
    let differ: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.contains("linear fog"))
        .collect();
    assert!(differ.is_empty(), "{differ:?}");
    let d = fs.read("maps/mp/mp_carentan.d3dbsp").unwrap();
    let bsp = D3dBsp::parse(&d).unwrap();
    let (mut fogged, mut clear, mut sky) = (0usize, 0usize, 0usize);
    let mut clear_names = BTreeSet::new();
    for s in &bsp.surfaces {
        let name = &bsp.materials[s.material as usize].name;
        let m = lib.get(name).unwrap();
        let tris = s.index_count as usize / 3;
        match m.technique {
            Technique::Sky => {
                assert!(m.nofog, "{name}");
                sky += tris;
            }
            Technique::Stages if m.nofog => {
                clear += tris;
                clear_names.insert(name.clone());
            }
            Technique::Stages => fogged += tris,
            _ => {}
        }
    }
    println!("mp_carentan: {fogged} fogged, {clear} unfogged, {sky} sky triangles");
    println!("  unfogged: {clear_names:?}");
    assert!(sky > 0);
    assert!(fogged > 20 * clear, "{fogged} vs {clear}");
}
