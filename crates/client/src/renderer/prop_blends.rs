//! Every stock CoD2 xmodel surface material: the stage pipeline it draws with,
//! the light it takes and how a static prop colours its vertices. Needs
//! `COD2_DIR`.

use super::*;
use std::collections::BTreeSet;
use vcod_cod2::material::MaterialFile;
use vcod_common::material::ModelLight;

/// Every material an xmodel LOD names, lowercased.
fn model_materials(fs: &Pk3Fs) -> BTreeSet<String> {
    let bones = |lod0: &str| {
        Ok(fs
            .read(&format!("xmodelparts/{lod0}"))
            .and_then(|d| vcod_cod2::xmodel::parse_parts(&d).ok())
            .map_or(0, |p| p.bones.len()))
    };
    let mut out = BTreeSet::new();
    for path in fs.list_prefix("xmodel/") {
        let Some(d) = fs.read(&path) else { continue };
        let Ok(d) = vcod_cod2::xmodel::parse_descriptor(&d, bones) else {
            continue;
        };
        for lod in d.present_lods() {
            out.extend(lod.materials.iter().map(|m| m.to_lowercase()));
        }
    }
    out
}

/// cod2-materials.md 9.2.
#[test]
fn stock_model_blends_take_their_pipelines() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let lib = vcod_cod2::materials::load_lib(&fs).unwrap();
    let mut variants = Vec::new();
    for name in model_materials(&fs) {
        let Some(m) = lib.get(&name).filter(|m| !m.stages.is_empty()) else {
            continue;
        };
        let file = MaterialFile::parse(&fs.read(&format!("materials/{name}")).unwrap()).unwrap();
        let set = file.technique_set.clone();
        let variant = stage_draw_facts(m, 0).unwrap().variant;
        let (_, _, depth_write) = stage_variant_state(variant);
        let own = cod2_model_colour(m);
        let st = &m.stages[0];
        match &st.blend {
            None => assert_eq!(variant, StageVariant::Opaque, "{name} {set}"),
            Some(_) => {
                assert!(m.sort > SORT_OPAQUE, "{name} {set} sort {}", m.sort);
                assert!(!depth_write, "{name} {set} {variant:?}");
            }
        }
        if set.starts_with("effect_multiply") {
            assert_eq!(variant, StageVariant::Multiply, "{name}");
            assert!(own, "{name}");
        }
        if set.starts_with("effect_add") {
            assert_eq!(variant, StageVariant::AdditiveFixed, "{name}");
            assert!(own, "{name}");
        }
        if st.blend == Some((BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha)) {
            assert_eq!(variant, StageVariant::Blend, "{name} {set}");
        }
        if st.alpha_func.is_some() && st.blend.is_none() {
            assert!(depth_write, "{name} {set}");
        }
        // a lit set takes the grid, never the model's colours
        assert_eq!(own, m.model_light == ModelLight::None, "{name} {set}");
        let light = if set.starts_with("phong_") {
            Some(ModelLight::Probe)
        } else if set.starts_with("ambient_") {
            Some(ModelLight::Ambient)
        } else if set.starts_with("effect") || set.starts_with("unlit_") {
            Some(ModelLight::None)
        } else {
            None
        };
        if let Some(light) = light {
            assert_eq!(m.model_light, light, "{name} {set}");
        }
        if m.model_light == ModelLight::Ambient {
            assert!(cod2_smodel(m), "{name} is lit per pixel");
        }
        variants.push(variant);
    }
    for v in [
        StageVariant::Multiply,
        StageVariant::Blend,
        StageVariant::AdditiveFixed,
    ] {
        assert!(variants.contains(&v), "{v:?}");
    }
}

/// `mtl_dak_crate_decals`, a `vertcol_mul` over `prop_crate_dak1`: near-white
/// stored colours, so the multiply leaves the wood under the stencil's white.
#[test]
fn toujane_crate_labels_keep_the_model_colours() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    vcod_cod2::model::register();
    let lib = vcod_cod2::materials::load_lib(&fs).unwrap();
    let data = fs.read("maps/mp/mp_toujane.d3dbsp").unwrap();
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    let mut lighting = vcod_common::static_light::StaticLighting::new(&bsp);
    let mut props = props::build(&fs, &bsp, &mut lighting, &|skin| props::SkinDraw {
        light: match lib.get(skin).is_some_and(cod2_model_colour) {
            true => props::SkinLight::ModelColour,
            false => props::SkinLight::Baked,
        },
        ..Default::default()
    });
    let light = crate::cod2_light::Cod2Lighting::new(&bsp).unwrap();
    // the same props, every model white
    let mut white = props::Props {
        verts: props.verts.clone(),
        surfs: props.surfs.clone(),
        vert_lit_normal: props.vert_lit_normal.clone(),
        vert_colour: vec![[255; 4]; props.verts.len()],
        vert_tangent: props.vert_tangent.clone(),
        indices: Vec::new(),
        batches: Vec::new(),
        skins: Vec::new(),
        ranges: Vec::new(),
        bounds: props.bounds.clone(),
        lods: Vec::new(),
    };
    light.light_props(&fs, &bsp.entities, &mut props);
    light.light_props(&fs, &bsp.entities, &mut white);
    let verts_of = |skin: &str| -> Vec<usize> {
        let b = props
            .batches
            .iter()
            .find(|b| b.skin.eq_ignore_ascii_case(skin))
            .unwrap_or_else(|| panic!("no {skin} batch"));
        let idx = &props.indices[b.first_index as usize..][..b.index_count as usize];
        idx.iter().map(|&i| i as usize).collect()
    };
    let colours = |skin: &str| -> Vec<[u8; 4]> {
        verts_of(skin)
            .iter()
            .map(|&i| props.verts[i].color)
            .collect()
    };
    let labels = colours("mtl_dak_crate_decals");
    assert!(!labels.is_empty());
    for c in &labels {
        assert!(c[..3].iter().all(|&v| v >= 231) && c[3] == 255, "{c:?}");
    }
    // the body takes the grid at half scale, under the labels' white
    let mean = |cs: &[[u8; 4]]| cs.iter().map(|c| f32::from(c[0])).sum::<f32>() / cs.len() as f32;
    let body = colours("mtl_dak_crate");
    assert!(
        mean(&body) < mean(&labels) * 0.8,
        "{} {}",
        mean(&body),
        mean(&labels)
    );
    let (mut grey, mut n) = (0.0, 0.0);
    for i in verts_of("mtl_dak_crate") {
        grey += f32::from(props.vert_colour[i][0]);
        let (got, full) = (props.verts[i].color, white.verts[i].color);
        for k in 0..3 {
            let want = f32::from(full[k]) * f32::from(props.vert_colour[i][k]) / 255.0;
            assert!((f32::from(got[k]) - want).abs() <= 1.0, "{got:?} {full:?}");
        }
        n += 1.0;
    }
    assert!(grey / n < 180.0, "{}", grey / n);
}
