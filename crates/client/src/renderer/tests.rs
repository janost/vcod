use super::*;
use glam::Mat4;
use vcod_common::fguard;
use vcod_common::shader::{
    BlendFactor, Bundle, DepthFunc, PolygonOffset, SORT_ADDITIVE, Stage, TcMod, Wave, WaveForm,
};

#[test]
fn gather_copies_visible_ranges_batch_by_batch() {
    use vcod_common::mesh::IndexRange;
    let src: Vec<u32> = (0..12).collect();
    let ranges = [
        IndexRange {
            batch: 1,
            first: 6,
            count: 3,
        },
        IndexRange {
            batch: 0,
            first: 0,
            count: 3,
        },
        IndexRange {
            batch: 1,
            first: 9,
            count: 3,
        },
    ];
    let mut out = Vec::new();
    let mut scratch = Vec::new();
    let draws = gather(&src, ranges, 3, &mut out, &mut scratch);
    assert_eq!(out, vec![0, 1, 2, 6, 7, 8, 9, 10, 11]);
    assert_eq!(
        draws,
        vec![
            DrawRange {
                batch: 0,
                first: 0,
                count: 3
            },
            DrawRange {
                batch: 1,
                first: 3,
                count: 6
            },
        ]
    );
    let draws = gather(&src, [], 3, &mut out, &mut scratch);
    assert!(draws.is_empty() && out.is_empty());
}

#[test]
fn packs_identity_block_and_bone_bases() {
    let id = Mat4::IDENTITY.to_cols_array();
    let bones_a = vec![Mat4::from_translation(glam::Vec3::X); 3];
    let items = [
        (0usize, id, None),                // static: identity block
        (1, id, Some(bones_a.as_slice())), // skinned, 3 bones
        (0, id, None),
    ];
    let (raw, mats) = pack_instances(&items);
    assert_eq!(raw.len(), 3);
    assert_eq!(raw[0].bone_base, 0);
    assert_eq!(raw[2].bone_base, 0);
    assert_eq!(raw[1].bone_base, MAX_INSTANCE_BONES as u32);
    assert_eq!(mats.len(), MAX_INSTANCE_BONES + 3);
    assert_eq!(mats[0], Mat4::IDENTITY.to_cols_array());
    assert_eq!(mats[MAX_INSTANCE_BONES], bones_a[0].to_cols_array());
}

#[test]
fn hud_colour_scales_rgb_by_identity_light_and_keeps_alpha() {
    assert_eq!(hud_colour([0.0, 1.0, 0.5, 0.6], 0.5), [0.0, 0.5, 0.25, 0.6]);
    assert_eq!(hud_colour([0.15; 4], 1.0), [0.15; 4]);
}

/// Lit gens and implicit materials take identityLight; identity,
/// exactVertex and const draw their colour as it is (0x4ffa60).
#[test]
fn colour_scale_follows_the_first_stage_gen() {
    let with = |rgb_gen: RgbGen| {
        Material::from_shader(&Shader {
            name: "t".into(),
            stages: vec![Stage {
                bundles: vec![],
                blend: None,
                depth_write: None,
                alpha_func: None,
                depth_func: DepthFunc::LessEqual,
                rgb_gen,
                alpha_gen: AlphaGen::Identity,
            }],
            ..Default::default()
        })
    };
    assert_eq!(colour_scale(None, 0.5), 0.5);
    assert_eq!(colour_scale(Some(&with(RgbGen::Vertex)), 0.5), 0.5);
    assert_eq!(colour_scale(Some(&with(RgbGen::ExactVertex)), 0.5), 1.0);
    assert_eq!(colour_scale(Some(&with(RgbGen::Identity)), 0.5), 1.0);
    assert_eq!(
        colour_scale(Some(&with(RgbGen::IdentityLighting)), 1.0),
        1.0
    );
}

/// `body` is a block's inside; newlines end a line as in a script.
fn parse_fx(body: &str) -> Material {
    let text = format!("t {{\n{body}\n}}");
    let (name, toks) = vcod_common::shader::split_blocks(&text).remove(0);
    Material::from_shader(&vcod_common::shader::parse_shader(
        &name,
        &toks,
        &mut vcod_common::shader::WarnSet::new(),
    ))
}

/// The fx pass draws each stage on its own blendFunc and fogs it unless
/// the material is `nofog`; only `GL_SRC_ALPHA GL_ONE` reads the
/// texture's alpha among the additive ones, and an unblended stage is
/// opaque (CoDMP.exe 0x4d57b0, 0x4fbc71).
#[test]
fn fx_stage_draw_follows_the_stage_blend_and_nofog() {
    let draw = |body: &str| {
        let sh = parse_fx(body);
        fx_stage_draw(&sh, &sh.stages[0])
    };
    assert_eq!(
        draw("{ map a.tga blendFunc blend rgbGen vertex }"),
        (FxBlend::Alpha, 0)
    );
    assert_eq!(
        draw("{ map a.tga blendFunc GL_ONE GL_ONE rgbGen vertex }"),
        (FxBlend::Add, 0)
    );
    assert_eq!(
        draw("{ map a.tga blendFunc add rgbGen vertex }"),
        (FxBlend::Add, 0)
    );
    assert_eq!(
        draw("{ map a.tga blendFunc GL_SRC_ALPHA GL_ONE rgbGen vertex }"),
        (FxBlend::Add, FX_VERT_TEX_ALPHA)
    );
    // UO's flamethrowerFire* and flameSmoke*
    assert_eq!(
        draw("nofog { map a.dds blendFunc GL_ONE GL_ONE_MINUS_SRC_COLOR rgbGen vertex }"),
        (FxBlend::Screen, FX_VERT_NOFOG)
    );
    assert_eq!(
        draw(
            "nofog { map a.dds blendFunc GL_SRC_ALPHA GL_ONE_MINUS_SRC_ALPHA \
             alphaGen vertex rgbGen vertex }"
        ),
        (FxBlend::Alpha, FX_VERT_NOFOG)
    );
    // UO's smoke/smk_t_fire_*: additive and nofog
    assert_eq!(
        draw("nofog { map a.dds blendFunc add rgbGen vertex }"),
        (FxBlend::Add, FX_VERT_NOFOG)
    );
    // gfx/impact/bark_gib and the other debris: unblended, cut at 128
    assert_eq!(
        draw("{ map a.tga rgbGen vertex alphaGen vertex alphaFunc GE128 depthWrite }"),
        (FxBlend::Opaque, FX_VERT_ALPHA_GE128)
    );
    // CoD4's gfx_fire_ball_atlas_sa: its shader writes colour times alpha
    let mut sh = parse_fx("{ map a.tga blendFunc GL_ONE_MINUS_DST_COLOR GL_ONE rgbGen vertex }");
    sh.premultiplied = true;
    assert_eq!(
        fx_stage_draw(&sh, &sh.stages[0]),
        (FxBlend::AddInvDst, FX_VERT_TEX_ALPHA)
    );
}

/// The view weapon's light pick reads the same list as every other
/// model's: the cgame's and the entities' lights, capped, and none
/// under `r_dynamiclight 0` (BUG-123).
#[test]
fn the_model_light_pick_takes_both_lists_under_the_cvar() {
    let light = |x: f32| SceneLight {
        origin: glam::Vec3::new(x, 0.0, 0.0),
        color: glam::Vec3::ONE,
        intensity: 1.0,
    };
    let scene = vec![light(1.0)];
    let ents = vec![light(2.0), light(3.0)];
    assert!(model_scene_lights(&scene, &ents, 0).is_empty());
    for mode in [1, 2] {
        let got = model_scene_lights(&scene, &ents, mode);
        assert_eq!(
            got.iter().map(|l| l.origin.x).collect::<Vec<_>>(),
            [2.0, 3.0, 1.0]
        );
    }
    // the cgame's lights queue first, so the cap cuts the effects'
    let many = vec![light(0.0); crate::fx::sim::MAX_SCENE_LIGHTS + 5];
    let got = model_scene_lights(&many, &ents, 1);
    assert_eq!(got.len(), crate::fx::sim::MAX_SCENE_LIGHTS);
    assert_eq!(
        got[..2].iter().map(|l| l.origin.x).collect::<Vec<_>>(),
        [2.0, 3.0]
    );
}

/// Every base stage draws, in order, on its own image and tcMods; a
/// `perLight` stage is the dlight pass's and a `$lightmap` bundle 1 is
/// not drawn (CoDMP.exe 0x500b30, 0x4f3699).
#[test]
fn fx_stage_draws_every_base_stage() {
    assert_eq!(fx_stage_draws(None, "gfx/x", 0.0).len(), 1);
    assert_eq!(fx_stage_draws(None, "gfx/x", 0.0)[0].image, "gfx/x");
    let clamp = FX_VERT_CLAMP_S | FX_VERT_CLAMP_T;
    assert_eq!(fx_stage_draws(None, "gfx/x", 0.0)[0].flags, clamp);
    // gfx/impact/bullethit_plaster: the perLight overlay stays out
    let hit = parse_fx(
        "{ map gfx/impact/bullethit_plaster blendfunc blend rgbGen vertex \
         nextbundle map $lightmap } \
         { perlight map gfx/impact/bullethit_plaster blendfunc GL_SRC_ALPHA GL_ONE \
         rgbGen vertex nextbundle map $dlight }",
    );
    let draws = fx_stage_draws(Some(&hit), "t", 0.0);
    assert_eq!(draws.len(), 1);
    assert_eq!(draws[0].image, "gfx/impact/bullethit_plaster");
    assert_eq!(draws[0].blend, FxBlend::Alpha);
    // no `clamp`: the image wraps
    assert_eq!(draws[0].flags, 0);
    // gfx/effects/smoke/roller: two blended stages, each turning
    let roller = parse_fx(
        "sort additive \
         { map clamp /gfx/effects/smoke/roller blendfunc blend rgbGen vertex tcMod rotate -90 } \
         { map clamp /gfx/effects/smoke/smoke_frnt blendfunc blend rgbGen vertex tcMod rotate 80 }",
    );
    let draws = fx_stage_draws(Some(&roller), "t", 0.25);
    assert_eq!(draws.len(), 2);
    assert_eq!(draws[0].image, "gfx/effects/smoke/roller");
    assert_eq!(draws[1].image, "gfx/effects/smoke/smoke_frnt");
    assert_eq!(draws[0].flags, clamp);
    assert_eq!(draws[0].uv, bundle_affine(&[TcMod::Rotate(-90.0)], 0.25));
    assert_eq!(draws[1].uv, bundle_affine(&[TcMod::Rotate(80.0)], 0.25));
    // UO's impact/bullet_fabric_a: a blended stage and an additive glow
    let fabric = parse_fx(
        "{ map a.dds blendfunc blend rgbGen vertex nextbundle map $lightmap } \
         { map glow.dds blendFunc add rgbGen wave sin .90 .25 .5 .5 } \
         { perlight map a.dds blendfunc blend rgbGen identity nextbundle map $dlight }",
    );
    let blends: Vec<FxBlend> = fx_stage_draws(Some(&fabric), "t", 0.0)
        .iter()
        .map(|d| d.blend)
        .collect();
    assert_eq!(blends, [FxBlend::Alpha, FxBlend::Add]);
    // gfx/effects/animated/animfire: the frame at the shader time
    let fire =
        parse_fx("{\nanimMap 4\nmap a.tga\nmap b.tga\nmap c.tga\nblendFunc add\nrgbGen vertex\n}");
    let image = |t| fx_stage_draws(Some(&fire), "t", t)[0].image;
    assert_eq!(image(0.0), "a.tga");
    assert_eq!(image(0.5), "c.tga");
    assert_eq!(image(0.8), "a.tga");
}

/// `headiconYouInKillCam` (pak4 `scripts/hud.shader`) skips the depth test,
/// as its stage state says; a plain stage keeps it.
#[test]
fn a_depth_always_stage_draws_without_the_depth_test() {
    let killcam = parse_fx(
        "nopicmip sort nearest nofog { map clamp gfx/hud/killcamindicator.tga \
         blendFunc blend alphaGen vertex rgbGen vertex depthFunc always }",
    );
    let draws = fx_stage_draws(Some(&killcam), "t", 0.0);
    assert!(draws[0].depth_always);
    assert_eq!(draws[0].flags & FX_VERT_NOFOG, FX_VERT_NOFOG);
    assert!(!fx_stage_draws(None, "gfx/x", 0.0)[0].depth_always);
}

/// A stage's colour follows its gens, not the sprite's colour alone
/// (CoDMP.exe 0x4ffa60): identity is opaque white, vertex the sprite's
/// colour times identityLight with its alpha, a wave ignores the sprite.
#[test]
fn fx_stage_rgba_follows_the_stage_gens() {
    let v = [0.8, 0.6, 0.4, 0.5];
    let rgba = |body: &str| {
        let sh = parse_fx(body);
        fx_stage_rgba(Some(&sh.stages[0]), v, 0.5, 0.0)
    };
    assert_eq!(fx_stage_rgba(None, v, 0.5, 0.0), [0.4, 0.3, 0.2, 0.5]);
    assert_eq!(
        rgba("{ map a.tga blendfunc blend rgbGen vertex }"),
        [0.4, 0.3, 0.2, 0.5]
    );
    assert_eq!(
        rgba("{ map a.tga blendfunc blend rgbGen exactVertex }"),
        [0.8, 0.6, 0.4, 0.5]
    );
    // UO's impact/bullet_sand_a: the sprite's fade never reaches it
    assert_eq!(
        rgba("{ map a.dds blendfunc blend rgbgen identity }"),
        [1.0, 1.0, 1.0, 1.0]
    );
    assert_eq!(
        rgba("{ map a.tga blendfunc blend rgbGen identityLighting }"),
        [0.5, 0.5, 0.5, 1.0]
    );
    assert_eq!(
        rgba("{ map a.tga blendfunc blend rgbGen vertex alphaGen const 0.25 }"),
        [0.4, 0.3, 0.2, 0.25]
    );
    // an `alphaGen identity` after the rgbGen stays; case 0 drops the
    // copied alpha unless identityLight is 1
    let late = parse_fx("{ map a.tga blendfunc blend rgbGen vertex alphaGen identity }");
    assert_eq!(fx_stage_rgba(Some(&late.stages[0]), v, 0.5, 0.0)[3], 1.0);
    assert_eq!(fx_stage_rgba(Some(&late.stages[0]), v, 1.0, 0.0)[3], 0.5);
    let late = parse_fx("{ map a.tga blendfunc blend rgbGen exactVertex alphaGen identity }");
    assert_eq!(fx_stage_rgba(Some(&late.stages[0]), v, 1.0, 0.0)[3], 1.0);
    // GL_ONE GL_ONE reads no source alpha
    assert_eq!(
        rgba("{ map a.tga blendFunc add rgbGen vertex }"),
        [0.4, 0.3, 0.2, 1.0]
    );
    // a table wave is scaled by identityLight, then clamped; alpha 1
    let sh = parse_fx("{ map a.tga blendFunc add rgbGen wave sin .90 .25 .5 .5 }");
    let RgbGen::Wave(w) = &sh.stages[0].rgb_gen else {
        panic!("wave gen");
    };
    let k = fguard::clamp(rgb_wave_value(w, 0.3) * 0.5, 0.0, 1.0);
    assert_eq!(
        fx_stage_rgba(Some(&sh.stages[0]), v, 0.5, 0.3),
        [k, k, k, 1.0]
    );
}

/// Each fx pipeline's colour blend is retail's glBlendFunc for its
/// `FxBlend`; the additive ones leave the target's alpha alone.
#[test]
fn fx_blend_states_match_the_gl_pairs() {
    use wgpu::BlendFactor as W;
    let pair = |b: FxBlend| {
        let c = fx_blend_state(b).unwrap().color;
        (c.src_factor, c.dst_factor)
    };
    assert_eq!(pair(FxBlend::Alpha), (W::SrcAlpha, W::OneMinusSrcAlpha));
    assert_eq!(pair(FxBlend::Add), (W::One, W::One));
    assert_eq!(pair(FxBlend::Screen), (W::One, W::OneMinusSrc));
    assert_eq!(pair(FxBlend::AddInvDst), (W::OneMinusDst, W::One));
    assert_eq!(fx_blend_state(FxBlend::Opaque), None);
    for b in [FxBlend::Add, FxBlend::Screen, FxBlend::AddInvDst] {
        let a = fx_blend_state(b).unwrap().alpha;
        assert_eq!((a.src_factor, a.dst_factor), (W::One, W::One));
    }
}

#[test]
fn resolve_fx_path_drops_empty_and_missing_names_but_keeps_a_known_texture() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let no_mapping = HashMap::new();

    // An emitter with no `shaders` key hands over an empty string.
    assert_eq!(resolve_fx_path(&no_mapping, &fs, ""), None);

    assert_eq!(
        resolve_fx_path(&no_mapping, &fs, "fx/does/not/exist.tga"),
        None
    );

    assert_eq!(
        resolve_fx_path(&no_mapping, &fs, "gfx/impact/bullethole1.tga"),
        Some("gfx/impact/bullethole1.tga".to_string())
    );

    // Extensionless material name, as fx::sim hands over.
    assert_eq!(
        resolve_fx_path(&no_mapping, &fs, "gfx/impact/bullethole1"),
        Some("gfx/impact/bullethole1.tga".to_string())
    );

    assert_eq!(resolve_fx_path(&no_mapping, &fs, "fx/does/not/exist"), None);

    let mut mapped = HashMap::new();
    mapped.insert(
        "some_material".to_string(),
        "gfx/impact/bullethole1.tga".to_string(),
    );
    assert_eq!(
        resolve_fx_path(&mapped, &fs, "some_material"),
        Some("gfx/impact/bullethole1.tga".to_string())
    );
}

#[test]
fn resolve_fx_path_resolves_default_hit_efx_shader_names() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let no_mapping = HashMap::new();
    for name in [
        "gfx/impact/bullethole1",
        "gfx/impact/dustlayer1",
        "gfx/impact/sparkflash",
        "gfx/impact/stone_piece1",
        "gfx/impact/stone_piece2",
    ] {
        assert!(
            resolve_fx_path(&no_mapping, &fs, name).is_some(),
            "{name} should resolve to a real texture, not drop its quads"
        );
    }
}

/// Weapon `killIcon`s name `.tga` while the art ships as `.dds`.
#[test]
fn resolve_fx_path_falls_back_to_the_real_extension_when_the_named_one_is_missing() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let no_mapping = HashMap::new();
    assert_eq!(
        resolve_fx_path(&no_mapping, &fs, "gfx/hud/hud@death_kar98.tga"),
        Some("gfx/hud/hud@death_kar98.dds".to_string())
    );
}

/// `gfx/misc/tracer`'s image lives under a different path and
/// `gfx/effects/whitesmoke`'s is written with a leading slash; both only
/// resolve through the fxshaders material map.
#[test]
fn resolve_fx_path_uses_fxshaders_materials() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let shaders = ShaderLib::load(&fs);
    assert_eq!(
        resolve_fx_path(shaders.image_map(), &fs, "gfx/misc/tracer"),
        Some("textures/sfx/tracer.jpg".to_string())
    );
    assert_eq!(
        resolve_fx_path(shaders.image_map(), &fs, "gfx/effects/whitesmoke"),
        Some("gfx/effects/whitesmoke.tga".to_string())
    );
    for name in [
        "gfx/effects/muzflash2",
        "gfx/effects/muzflash2a",
        "gfx/effects/mg42a",
        "gfx/misc/tracer",
    ] {
        assert!(
            resolve_fx_path(shaders.image_map(), &fs, name).is_some(),
            "{name} should resolve"
        );
        assert!(shaders.is_additive(name), "{name} should be additive");
    }
}

#[test]
fn resolve_fx_path_resolves_bc_compressed_effect_textures() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let no_mapping = HashMap::new();
    for name in ["gfx/effects/pjsmoke", "gfx/impact/cratered"] {
        let path = resolve_fx_path(&no_mapping, &fs, name);
        assert!(path.is_some(), "{name} should resolve to a real texture");
        let img = vcod_common::assets::load_path_image(&fs, path.as_ref().unwrap());
        assert!(
            matches!(img.data, ImageData::Bc { .. }),
            "{name} should decode as BC-compressed, exercising the upload_image path"
        );
    }
}

/// A CoD2 font's material draws its colour map, not the loose
/// `fonts/gamefonts.tga` beside the font files.
#[test]
fn cod2_hud_names_resolve_through_their_material() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let lib = material_lib(&fs);
    assert_eq!(
        cod2_hud_image(&fs, &lib, "fonts/gamefonts"),
        Some("images/gamefonts.iwi")
    );
    assert_eq!(cod2_hud_image(&fs, &lib, "fonts/no_such_material"), None);
}

/// `white` and `$whiteimage` are the engine built-in; `black` shares its
/// texture (pak4 `scripts/hud.shader`: both stage `map $whiteimage`,
/// `black` differs only by `rgbGen const 0`, which `set_hud_quads`
/// applies to the quad colour).
#[test]
fn hud_texture_path_resolves_the_white_and_black_built_ins() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let no_mapping = HashMap::new();
    assert_eq!(hud_texture_path("white", &no_mapping, &fs), HudTex::White);
    assert_eq!(
        hud_texture_path("$whiteimage", &no_mapping, &fs),
        HudTex::White
    );
    assert_eq!(hud_texture_path("black", &no_mapping, &fs), HudTex::Black);
}

#[test]
fn hud_texture_path_resolves_a_material_a_plain_path_and_a_miss() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let shaders = ShaderLib::load(&fs);
    assert_eq!(
        hud_texture_path("hudStanceStand", shaders.image_map(), &fs),
        HudTex::Path("gfx/hud/stance_stand.dds".to_string())
    );
    assert_eq!(
        hud_texture_path("gfx/hud/hud@compassback", &HashMap::new(), &fs),
        HudTex::Path("gfx/hud/hud@compassback.tga".to_string())
    );
    assert_eq!(
        hud_texture_path("gfx/hud/does_not_exist", &HashMap::new(), &fs),
        HudTex::Missing
    );
    // A style 3 window's image falls back to the default shader.
    let style3 = |n: &str| hud_texture_path(&hud::default_if_missing(n), &HashMap::new(), &fs);
    assert_eq!(style3("gfx/hud/does_not_exist"), HudTex::Default);
    assert_eq!(
        style3("gfx/hud/hud@compassback"),
        HudTex::Path("gfx/hud/hud@compassback.tga".to_string())
    );
}

#[test]
fn the_default_shader_is_its_own_hud_texture() {
    let fs = Pk3Fs::empty();
    assert_eq!(
        hud_texture_path(hud::DEFAULT_SHADER, &HashMap::new(), &fs),
        HudTex::Default
    );
    let img = opaque(assets::default_image());
    let ImageData::Rgba8(px) = &img.data else {
        panic!("rgba")
    };
    assert!(px.as_chunks::<4>().0.iter().all(|t| t[3] == 255));
}

#[test]
fn over_cap_bone_set_truncates() {
    let id = Mat4::IDENTITY.to_cols_array();
    let big = vec![Mat4::IDENTITY; MAX_INSTANCE_BONES + 40];
    let (raw, mats) = pack_instances(&[(0, id, Some(big.as_slice()))]);
    assert_eq!(raw[0].bone_base, MAX_INSTANCE_BONES as u32);
    assert_eq!(mats.len(), 2 * MAX_INSTANCE_BONES); // identity block + truncated set
}

// ---- StageParams ----

#[test]
fn stage_params_is_std140_shaped_and_pod_roundtrips() {
    assert_eq!(std::mem::size_of::<StageParams>(), 336);
    let p = StageParams {
        uv0: [1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        uv1: [7.0, 8.0, 9.0, 10.0, 11.0, 12.0],
        turb01: [13.0, 14.0, 15.0, 16.0],
        tint: [17.0, 18.0, 19.0, 20.0],
        flags: STAGE_FLAG_VERTEX_RGB | STAGE_FLAG_VERTEX_ALPHA,
        uv0_rate: [0.0; 3],
        vec0_s: [1.0, 0.0, 0.0, 0.0],
        vec0_t: [0.0, 1.0, 0.0, 0.0],
        vec1_s: [0.0, 0.0, 1.0, 0.0],
        vec1_t: [0.0, 0.0, 0.0, 1.0],
        eye_off: [9.0, 8.0, 7.0, 0.0],
        deform: [
            [1.0, 2.0, 3.0, 4.0],
            [5.0, 6.0, 7.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
        ],
        deform_kinds: [DEFORM_WAVE, DEFORM_BULGE, DEFORM_MOVE, 0],
        falloff: [[0.0; 4]; 2],
        fx: [0.0; 4],
        deform_ext: [[2.0, 0.0, 0.0, 0.0], [0.0; 4], [1.0, 2.0, 0.5, 3.0]],
    };
    // slot-shaped write/read, like the UBO dynamic-offset path
    let mut slot = [0u8; std::mem::size_of::<StageParams>()];
    slot[..bytemuck::bytes_of(&p).len()].copy_from_slice(bytemuck::bytes_of(&p));
    let q: &StageParams = bytemuck::try_from_bytes(&slot).unwrap();
    assert_eq!(*q, p);
}

/// Sky dome stages ride the same UBO slots with the eye-offset flag set.
/// `tcGen environment` dots the reflection with the drawing frame's y
/// and z, or with a static prop's model axes once the batch carries them.
#[test]
fn stage_params_carry_the_environment_axes() {
    let sh = Material::from_shader(&vcod_common::shader::parse_shader(
        "metal_env",
        &["{", "map", "env.jpg", "tcgen", "environment", "}"],
        &mut vcod_common::shader::WarnSet::new(),
    ));
    let p = stage_params(&sh, 0, 0.0).unwrap();
    assert_eq!(p.flags & STAGE_FLAG_BUNDLE0_ENV, STAGE_FLAG_BUNDLE0_ENV);
    assert_eq!(
        [p.vec0_s, p.vec0_t],
        [[0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]
    );
    let turned = Material {
        model_axes: Some([[-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]),
        ..sh
    };
    let p = stage_params(&turned, 0, 0.0).unwrap();
    assert_eq!(
        [p.vec0_s, p.vec0_t],
        [[-1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]
    );
}

/// A CoD4 reflex sight's stage carries its code and `detailScale` to
/// viewmodel.wgsl, which projects the dot (cod4-client-view.md 4.5).
#[test]
fn stage_params_mark_a_reflex_sight() {
    let sh = Material::from_shader(&vcod_common::shader::parse_shader(
        "mc/mtl_weapon_reflex_red_dot",
        &["{", "map", "dot.jpg", "}"],
        &mut vcod_common::shader::WarnSet::new(),
    ));
    assert_eq!(stage_params(&sh, 0, 0.0).unwrap().deform_kinds[3], 0);
    let dot = Material {
        reflex: Some([25.0, 25.0]),
        ..sh
    };
    let p = stage_params(&dot, 0, 0.0).unwrap();
    assert_eq!(p.deform_kinds[3], DEFORM_COD4_REFLEX);
    assert_eq!(p.eye_off, [25.0, 25.0, 0.0, 0.0]);
}

#[test]
fn stage_params_eye_offset_flag_marks_dome_draws() {
    let sh = Material::from_shader(&Shader {
        name: "test/skydome".into(),
        stages: vec![Stage {
            bundles: vec![Bundle {
                image: ImageRef::Path("clouds".into()),
                anim: None,
                clamp: Clamp::NONE,
                tcmods: vec![TcMod::Scroll(0.004, 0.004), TcMod::Scale(3.0, 3.0)],
                tc_gen: TcGen::Base,
                env: TexEnv::Modulate,
            }],
            blend: Some((BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha)),
            depth_write: None,
            alpha_func: None,
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Identity,
            alpha_gen: AlphaGen::Identity,
        }],
        ..Default::default()
    });
    let mut p = stage_params(&sh, 0, 5.0).unwrap();
    p.flags |= STAGE_FLAG_EYE_OFFSET;
    p.eye_off = [100.0, 200.0, 300.0, 0.0];
    assert_eq!(p.flags & STAGE_FLAG_EYE_OFFSET, STAGE_FLAG_EYE_OFFSET);
    // the affine still carries scroll+scale for the dome's raw-radian uvs
    assert_eq!(
        p.uv0,
        bundle_affine(&[TcMod::Scroll(0.004, 0.004), TcMod::Scale(3.0, 3.0)], 5.0)
    );
    // world draws never set the flag; the default params stay put
    let world_p = stage_params(&sh, 0, 5.0).unwrap();
    assert_eq!(world_p.flags & STAGE_FLAG_EYE_OFFSET, 0);
    assert_eq!(world_p.eye_off, [0.0; 4]);
}

#[test]
fn stages_past_the_shadow_mask_shade_themselves_unless_they_add_or_filter() {
    use BlendFactor::*;
    let flagged = |blend: Option<(BlendFactor, BlendFactor)>, sort: Option<f32>| {
        let sh = Material::from_shader(&Shader {
            stages: vec![Stage {
                bundles: vec![Bundle {
                    image: ImageRef::Path("a".into()),
                    anim: None,
                    clamp: Clamp::NONE,
                    tcmods: vec![],
                    tc_gen: TcGen::Base,
                    env: TexEnv::Modulate,
                }],
                blend,
                depth_write: None,
                alpha_func: None,
                depth_func: DepthFunc::LessEqual,
                rgb_gen: RgbGen::Identity,
                alpha_gen: AlphaGen::Identity,
            }],
            sort,
            ..Default::default()
        });
        stage_params(&sh, 0, 0.0).unwrap().flags & STAGE_FLAG_SUN_SHADOW != 0
    };
    assert!(flagged(Some((SrcAlpha, OneMinusSrcAlpha)), None));
    assert!(flagged(Some((One, OneMinusSrcAlpha)), None));
    // opaque stages and decals sort before the mask, which darkens them
    assert!(!flagged(None, None));
    assert!(!flagged(
        Some((SrcAlpha, OneMinusSrcAlpha)),
        Some(SORT_DECAL)
    ));
    assert!(flagged(None, Some(vcod_common::shader::SORT_BANNER)));
    // additive light and filters over the darkened frame
    assert!(!flagged(Some((One, One)), None));
    assert!(!flagged(Some((SrcAlpha, One)), None));
    assert!(!flagged(Some((DstColor, Zero)), None));
    assert!(!flagged(Some((Zero, OneMinusSrcColor)), Some(SORT_BLEND)));
}

/// A world stage with `rgbGen vertex` or `exactVertex` and no earlier
/// alphaGen reads the vertex alpha (CoDMP.exe 0x4f8d70): mp_bocage's
/// rockface decals and mp_sicily's shoreline fade by it.
#[test]
fn stage_params_reads_vertex_alpha_under_a_vertex_rgbgen() {
    let flags = |body: &str| stage_params(&parse_fx(body), 0, 0.0).unwrap().flags;
    for body in [
        "{ map a.tga blendFunc blend rgbGen exactVertex }",
        "{ map a.tga alphaFunc GE128 rgbGen vertex }",
        "{ map a.tga blendFunc GL_SRC_ALPHA GL_ONE alphaGen identity rgbGen vertex }",
    ] {
        assert_ne!(flags(body) & STAGE_FLAG_VERTEX_ALPHA, 0, "{body}");
    }
    for body in [
        "{ map a.tga blendFunc blend rgbGen exactVertex alphaGen identity }",
        "{ map a.tga blendFunc blend alphaGen const 0.5 rgbGen vertex }",
        "{ map a.tga blendFunc blend rgbGen identity }",
    ] {
        assert_eq!(flags(body) & STAGE_FLAG_VERTEX_ALPHA, 0, "{body}");
    }
}

#[test]
fn stage_params_encodes_const_gens_lightmap_and_alphafunc() {
    let sh = Material::from_shader(&Shader {
        name: "test/mat".into(),
        stages: vec![Stage {
            bundles: vec![
                Bundle {
                    image: ImageRef::Path("a".into()),
                    anim: None,
                    clamp: Clamp::NONE,
                    tcmods: vec![TcMod::Scroll(0.25, 0.0)],
                    tc_gen: TcGen::Base,
                    env: TexEnv::Modulate,
                },
                Bundle {
                    image: ImageRef::Lightmap,
                    anim: None,
                    clamp: Clamp::NONE,
                    tcmods: vec![],
                    tc_gen: TcGen::Base,
                    env: TexEnv::Modulate,
                },
            ],
            blend: Some((BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha)),
            depth_write: None,
            alpha_func: Some(AlphaFunc::Ge128),
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Const([0.5, 0.25, 0.125]),
            alpha_gen: AlphaGen::Const(0.75),
        }],
        ..Default::default()
    });
    let p = stage_params(&sh, 0, 2.0).unwrap();
    // an alpha blend sorts past the shadow mask and shades itself
    assert_eq!(
        p.flags,
        STAGE_FLAG_BUNDLE1_LIGHTMAP | STAGE_FLAG_ALPHAFUNC_GE128 | STAGE_FLAG_SUN_SHADOW
    );
    assert_eq!(p.uv0, bundle_affine(&[TcMod::Scroll(0.25, 0.0)], 2.0));
    assert_eq!(p.uv1, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    assert_eq!(p.tint, [0.5, 0.25, 0.125, 0.75]);
    assert_eq!(p.turb01, [0.0; 4]);
}

/// Every stage blended onto `GL_ONE` fogs towards black (0x4d2ad0's
/// `(state & 0xf0) == 0x20`), whatever its source factor; the rest fog
/// towards the fog colour.
#[test]
fn stage_params_fog_a_stage_blended_onto_one_towards_black() {
    let with = |blend| {
        let sh = Material::from_shader(&Shader {
            name: "test/glow".into(),
            stages: vec![Stage {
                bundles: vec![Bundle {
                    image: ImageRef::Path("a".into()),
                    anim: None,
                    clamp: Clamp::NONE,
                    tcmods: vec![],
                    tc_gen: TcGen::Base,
                    env: TexEnv::Modulate,
                }],
                blend,
                depth_write: None,
                alpha_func: None,
                depth_func: DepthFunc::LessEqual,
                rgb_gen: RgbGen::Identity,
                alpha_gen: AlphaGen::Identity,
            }],
            ..Default::default()
        });
        stage_params(&sh, 0, 0.0).unwrap().flags & STAGE_FLAG_FOG_BLACK != 0
    };
    use BlendFactor::*;
    assert!(with(Some((One, One))));
    assert!(with(Some((SrcAlpha, One))));
    assert!(with(Some((DstColor, One))));
    assert!(!with(Some((SrcAlpha, OneMinusSrcAlpha))));
    assert!(!with(Some((DstColor, Zero))));
    assert!(!with(None));
}

#[test]
fn stage_params_vector_bundle_sets_flag_and_carries_basis() {
    let sh = Material::from_shader(&Shader {
        name: "test/vec".into(),
        stages: vec![Stage {
            bundles: vec![Bundle {
                image: ImageRef::White,
                anim: None,
                clamp: Clamp::NONE,
                tcmods: vec![],
                tc_gen: TcGen::Vector([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
                env: TexEnv::Modulate,
            }],
            blend: None,
            depth_write: None,
            alpha_func: None,
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Vertex,
            alpha_gen: AlphaGen::Vertex,
        }],
        ..Default::default()
    });
    let p = stage_params(&sh, 0, 0.0).unwrap();
    assert_eq!(
        p.flags,
        STAGE_FLAG_BUNDLE0_VECTOR
            | STAGE_FLAG_VERTEX_RGB
            | STAGE_FLAG_VERTEX_RGB_HALF
            | STAGE_FLAG_VERTEX_ALPHA
    );
    assert_eq!(p.vec0_s, [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(p.vec0_t, [0.0, 1.0, 0.0, 0.0]);
    assert_eq!(p.vec1_s, [0.0; 4]);
    // vertex gens leave tint white; the flags carry the instruction
    assert_eq!(p.tint, [1.0, 1.0, 1.0, 1.0]);
}

#[test]
fn stage_params_wave_gens_evaluate_at_time() {
    let rgb_wave = Wave {
        form: WaveForm::Sin,
        base: 1.0,
        amp: 0.5,
        phase: 0.25,
        freq: 0.0,
    };
    let a_wave = Wave {
        form: WaveForm::Sawtooth,
        base: 0.0,
        amp: 1.0,
        phase: 0.25,
        freq: 0.0,
    };
    let sh = Material::from_shader(&Shader {
        name: "test/wave".into(),
        stages: vec![Stage {
            bundles: vec![Bundle {
                image: ImageRef::Path("a".into()),
                anim: None,
                clamp: Clamp::NONE,
                tcmods: vec![],
                tc_gen: TcGen::Base,
                env: TexEnv::Modulate,
            }],
            blend: None,
            depth_write: None,
            alpha_func: None,
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Wave(rgb_wave.clone()),
            alpha_gen: AlphaGen::Wave(a_wave.clone()),
        }],
        ..Default::default()
    });
    let p = stage_params(&sh, 0, 123.0).unwrap();
    let rv = vcod_common::shader::wave_value(&rgb_wave, 123.0);
    let av = vcod_common::shader::wave_value(&a_wave, 123.0);
    // the rgb wave scales by identityLight in the shader, which clamps
    // after it (0x514c00): 1.5 reaches it whole, to draw 0.75 at an
    // identityLight of 0.5; alpha waves clamp here
    assert!((rv - 1.5).abs() < 1e-3, "{rv}");
    assert_eq!(p.tint[..3], [rv; 3]);
    assert!((p.tint[3] - av).abs() < 1e-6 && (av - 0.25).abs() < 1e-6);
    assert_eq!(p.flags, STAGE_FLAG_TINT_LIGHT);
}

/// One block of script text, parsed.
fn parsed(text: &str) -> Material {
    use vcod_common::shader::{WarnSet, parse_shader, split_blocks};
    let (name, body) = split_blocks(text).into_iter().next().expect("a block");
    Material::from_shader(&parse_shader(&name, &body, &mut WarnSet::new()))
}

/// An entity whose material clock runs `dt` past the frame's moves each
/// deform as the frame's record at `t + dt` would: `deform.wgsl` adds
/// `deform_ext`'s rate times `dt`, as retail moves shaderTime per entity
/// (CoDMP.exe 0x4d68df). The bulge reads the refdef's time (0x16d8a08)
/// and takes no rate.
#[test]
fn an_entity_clock_moves_the_deforms_by_their_rates() {
    let sh = parsed(
        "t\n{\ndeformVertexes wave 64 sin 0 2 0.1 0.75\ndeformVertexes normal .5 2\ndeformVertexes move 0 0 2 sawtooth 1 2 0.25 0.5\n{\nmap a.tga\n}\n}",
    );
    let (t, dt) = (2.0f32, 0.3f32);
    let now = stage_params(&sh, 0, t).unwrap();
    let later = stage_params(&sh, 0, t + dt).unwrap();
    let wave_phase = (now.deform[0][2] + now.deform_ext[0][0] * dt).rem_euclid(1.0);
    assert!((wave_phase - later.deform[0][2]).abs() < 1e-5);
    let noise_time = now.deform[1][1] + now.deform_ext[1][0] * dt;
    assert!((noise_time - later.deform[1][1]).abs() < 1e-5);
    // move: the shader's table read at the entity's phase is the wave at t + dt
    let [base, amp, phase, rate] = now.deform_ext[2];
    let at = ((phase + rate * dt) * 1024.0).round_ties_even() as i64 & 1023;
    let Deform::Move { wave: w, .. } = &sh.deforms[2] else {
        panic!("move")
    };
    let k = vcod_common::material::wave_value(w, t + dt);
    assert!((base + amp * at as f32 / 1024.0 - k).abs() < 1e-5, "{k}");
    assert_eq!(now.deform[2], [0.0, 0.0, 2.0, 0.0]);
}

/// deform.wgsl's kind codes are the ones `stage_params` writes.
#[test]
fn deform_wgsl_codes_are_the_renderer_ones() {
    let src = include_str!("../deform.wgsl");
    for (name, code) in [
        ("DEFORM_WAVE", DEFORM_WAVE),
        ("DEFORM_FLAP_S", DEFORM_FLAP_S),
        ("DEFORM_FLAP_T", DEFORM_FLAP_T),
        ("DEFORM_NORMAL", DEFORM_NORMAL),
        ("DEFORM_BULGE", DEFORM_BULGE),
        ("DEFORM_MOVE", DEFORM_MOVE),
        ("DEFORM_FORM_SHIFT", DEFORM_FORM_SHIFT),
        (
            "FORM_SQUARE",
            deform_form(&WaveForm::Square) >> DEFORM_FORM_SHIFT,
        ),
        (
            "FORM_TRIANGLE",
            deform_form(&WaveForm::Triangle) >> DEFORM_FORM_SHIFT,
        ),
        (
            "FORM_SAWTOOTH",
            deform_form(&WaveForm::Sawtooth) >> DEFORM_FORM_SHIFT,
        ),
        (
            "FORM_INVERSE_SAWTOOTH",
            deform_form(&WaveForm::InverseSawtooth) >> DEFORM_FORM_SHIFT,
        ),
        (
            "FORM_NOISE",
            deform_form(&WaveForm::Noise) >> DEFORM_FORM_SHIFT,
        ),
    ] {
        assert!(
            src.contains(&format!("const {name}: u32 = {code}u;")),
            "{name}"
        );
    }
    assert_eq!(deform_form(&WaveForm::Sin), 0, "table_entry's fallthrough");
}

/// cod2_model.wgsl's stage flags are the ones `stage_params` writes.
#[test]
fn cod2_model_wgsl_flags_are_the_renderer_ones() {
    let src = include_str!("../cod2_model.wgsl");
    for (name, flag) in [
        ("F_COD2_PROBE", STAGE_FLAG_COD2_PROBE),
        ("F_COD2_ALPHA", STAGE_FLAG_COD2_ALPHA),
        ("F_COD2_SPEC", STAGE_FLAG_COD2_SPEC),
        ("F_COD2_DETAIL", STAGE_FLAG_COD2_DETAIL),
        ("F_COD2_SCROLL", STAGE_FLAG_COD2_SCROLL),
        ("F_OBJECTIVE", STAGE_FLAG_OBJECTIVE),
    ] {
        assert!(
            src.contains(&format!("const {name}: u32 = {flag}u;")),
            "{name}"
        );
    }
    let flag = format!("const COD2_FLAG: u32 = {DEFORM_COD2_FLAG}u;");
    assert!(include_str!("../dynamic_model.wgsl").contains(&flag));
    assert!(src.contains(&format!("const COD4_FLAG: u32 = {DEFORM_COD4_FLAG}u;")));
}

/// noise.wgsl spells out the noise tables `deformVertexes normal` reads
/// on the GPU; they must be vcod_common's, entry for entry.
#[test]
fn noise_wgsl_tables_are_the_common_ones() {
    let src = include_str!("../noise.wgsl");
    let array = |name: &str| -> Vec<String> {
        let start = src.find(&format!("var<private> {name}:")).expect(name);
        let body = &src[start..];
        let open = body.find(">(").unwrap() + 2;
        let close = body.find(");").unwrap();
        body[open..close]
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect()
    };
    let perm: Vec<u8> = array("NOISE_PERM")
        .iter()
        .map(|t| t.trim_end_matches('u').parse().unwrap())
        .collect();
    let table: Vec<f32> = array("NOISE_TABLE")
        .iter()
        .map(|t| t.parse().unwrap())
        .collect();
    assert_eq!(perm, vcod_common::shader::NOISE_PERM);
    assert_eq!(table, vcod_common::shader::NOISE_TABLE);
}

/// The feather's depth copy lands before the first model surface, or
/// at the split when no model comes first.
#[test]
fn feather_copy_goes_before_the_models() {
    use SortedItem::*;
    let items = [World(0), World(1), Model(0), World(2), Fx(0)];
    assert_eq!(feather_copy_at(&items, 4), 2);
    assert_eq!(feather_copy_at(&items, 1), 1);
    assert_eq!(feather_copy_at(&[World(0), Fx(0)], 1), 1);
}

/// A CoD2 `lprobe_flag*` probe stage carries the flag in the deform
/// kinds' spare fourth slot, which deform.wgsl's three records never
/// read; any other probe stage leaves it 0.
#[test]
fn stage_params_mark_a_flag_stage() {
    let mut sh = parsed("t\n{\n{\nmap a.tga\nrgbGen lightingDiffuse\n}\n}");
    let mut pr = vcod_common::material::ProbeLit {
        specular: true,
        alpha: true,
        detail: false,
        scroll: false,
        flag: true,
        detail_scale: [1.0, 1.0],
    };
    sh.probe = Some(pr);
    let p = stage_params(&sh, 0, 0.0).unwrap();
    assert_ne!(p.flags & STAGE_FLAG_COD2_PROBE, 0);
    assert_eq!(p.deform_kinds, [0, 0, 0, DEFORM_COD2_FLAG]);
    pr.flag = false;
    sh.probe = Some(pr);
    assert_eq!(stage_params(&sh, 0, 0.0).unwrap().deform_kinds, [0; 4]);
}

/// The deform records reach the shader in script order, each in its
/// slot with retail's deform number (0x5149b0 runs them in order).
#[test]
fn stage_params_carry_the_deforms_in_script_order() {
    let sh = parsed(
        "t\n{\ndeformVertexes bulge 3 4 5\ndeformVertexes move 0 0 2 square 1 2 0 0\ndeformVertexes normal .5 2\n{\nmap a.tga\n}\n}",
    );
    assert!(stage_animated(&sh, 0));
    let p = stage_params(&sh, 0, 2.0).unwrap();
    let square = 1 << DEFORM_FORM_SHIFT;
    assert_eq!(
        p.deform_kinds,
        [DEFORM_BULGE, DEFORM_MOVE | square, DEFORM_NORMAL, 0]
    );
    assert_eq!(p.deform[0], [3.0, 4.0, 10.0, 0.0]);
    // move: its vector, and its wave for the shader to read (square at
    // phase 0 reads +1, so 1 + 2 * 1 along z)
    assert_eq!(p.deform[1], [0.0, 0.0, 2.0, 0.0]);
    assert_eq!(p.deform_ext[1], [1.0, 2.0, 0.0, 0.0]);
    assert_eq!(p.deform[2], [0.5, 4.0, 0.0, 0.0]);
    // the rates an entity's own clock runs further: none for a bulge
    assert_eq!(p.deform_ext[0], [0.0; 4]);
    assert_eq!(p.deform_ext[2], [2.0, 0.0, 0.0, 0.0]);
    // reordered, the slots follow
    let sh = parsed(
        "t\n{\ndeformVertexes normal .5 2\ndeformVertexes wave 64 sin 0 2 0 1\n{\nmap a.tga\n}\n}",
    );
    let p = stage_params(&sh, 0, 2.0).unwrap();
    assert_eq!(p.deform_kinds, [DEFORM_NORMAL, DEFORM_WAVE, 0, 0]);
    // a sprite holds a record slot but draws through its own flag
    let sh = parsed(
        "t\n{\ndeformVertexes autosprite\ndeformVertexes move 0 0 2 square 1 2 0 0\n{\nmap a.tga\n}\n}",
    );
    let p = stage_params(&sh, 0, 2.0).unwrap();
    assert_eq!(p.deform_kinds, [DEFORM_MOVE | square, 0, 0, 0]);
    let plain = parsed("t\n{\n{\nmap a.tga\n}\n}");
    let p = stage_params(&plain, 0, 2.0).unwrap();
    assert_eq!(p.deform_kinds, [0; 4]);
    assert!(!stage_animated(&plain, 0));
}

#[test]
fn stage_params_noise_glow_flickers_without_identity_light() {
    // UO ba.shader's fire window (pakuo01)
    let sh = parsed(
        "textures/ardennes/windows/firewindow\n{\n{\nmap a.dds\nrgbgen wave noise 0.4 0.1 0 10\nblendfunc blend\n}\n}",
    );
    let tints: Vec<f32> = (0..20)
        .map(|i| {
            let p = stage_params(&sh, 0, i as f32 * 0.05).unwrap();
            assert_eq!(p.flags & STAGE_FLAG_TINT_LIGHT, 0);
            p.tint[0]
        })
        .collect();
    assert!(tints.iter().all(|v| (0.3..=0.5).contains(v)));
    assert!(tints.iter().any(|v| (v - 0.4).abs() > 0.02), "{tints:?}");
}

/// A table rgbGen wave clamps below at 0 here and above only after the
/// shader's identityLight scale; a noise wave, unscaled, clamps here.
#[test]
fn stage_params_rgb_wave_clamps_after_identity_light() {
    let low = parsed("t\n{\n{\nmap a.tga\nrgbGen wave sin -1 0.5 0 0\n}\n}");
    assert_eq!(stage_params(&low, 0, 0.0).unwrap().tint[..3], [0.0; 3]);
    let high = parsed("t\n{\n{\nmap a.tga\nrgbGen wave sin 3 0 0 0\n}\n}");
    let p = stage_params(&high, 0, 0.0).unwrap();
    assert_eq!(p.tint[..3], [3.0; 3]);
    assert_ne!(p.flags & STAGE_FLAG_TINT_LIGHT, 0);
    let noise = parsed("t\n{\n{\nmap a.tga\nrgbGen wave noise 3 0 0 1\n}\n}");
    assert_eq!(stage_params(&noise, 0, 0.0).unwrap().tint[..3], [1.0; 3]);
}

#[test]
fn stage_params_identity_gens_stay_white_without_flags() {
    for rgb in [RgbGen::Identity, RgbGen::ExactVertex] {
        let sh = Material::from_shader(&Shader {
            name: "test/id".into(),
            stages: vec![Stage {
                bundles: vec![Bundle {
                    image: ImageRef::Path("a".into()),
                    anim: None,
                    clamp: Clamp::NONE,
                    tcmods: vec![],
                    tc_gen: TcGen::Base,
                    env: TexEnv::Modulate,
                }],
                blend: None,
                depth_write: None,
                alpha_func: None,
                depth_func: DepthFunc::LessEqual,
                rgb_gen: rgb.clone(),
                alpha_gen: AlphaGen::Identity,
            }],
            ..Default::default()
        });
        let p = stage_params(&sh, 0, 9.0).unwrap();
        assert_eq!(p.tint, [1.0, 1.0, 1.0, 1.0], "{rgb:?}");
        // ExactVertex routes through the vertex-colour flag like Vertex
        assert_eq!(
            p.flags,
            u32::from(rgb == RgbGen::ExactVertex) * STAGE_FLAG_VERTEX_RGB
        );
    }
}

/// identityLighting and constLighting take identityLight in the
/// shader; const passes through (0x4ffa60's colour switch).
#[test]
fn stage_params_identity_light_flags_the_lighting_gens() {
    let cases: &[(RgbGen, [f32; 3], u32)] = &[
        (RgbGen::IdentityLighting, [1.0; 3], STAGE_FLAG_TINT_LIGHT),
        (
            RgbGen::ConstLighting([0.6, 0.65, 0.7]),
            [0.6, 0.65, 0.7],
            STAGE_FLAG_TINT_LIGHT,
        ),
        (RgbGen::Const([0.6, 0.65, 0.7]), [0.6, 0.65, 0.7], 0),
    ];
    for (rgb, want, flags) in cases {
        let sh = Material::from_shader(&Shader {
            name: "test/il".into(),
            stages: vec![Stage {
                bundles: vec![Bundle {
                    image: ImageRef::Path("a".into()),
                    anim: None,
                    clamp: Clamp::NONE,
                    tcmods: vec![],
                    tc_gen: TcGen::Base,
                    env: TexEnv::Modulate,
                }],
                blend: None,
                depth_write: None,
                alpha_func: None,
                depth_func: DepthFunc::LessEqual,
                rgb_gen: rgb.clone(),
                alpha_gen: AlphaGen::Identity,
            }],
            ..Default::default()
        });
        let p = stage_params(&sh, 0, 9.0).unwrap();
        assert_eq!(p.tint[..3], want[..], "{rgb:?}");
        assert_eq!(p.flags, *flags, "{rgb:?}");
    }
}

/// Every WGSL module parses and validates, so a shader edit fails here
/// instead of at pipeline creation.
#[test]
fn quad_half_extent_is_the_shorter_half_side() {
    // a 2x6 stretch quad, ring order
    let v = [
        [0.0, 0.0, 0.0],
        [6.0, 0.0, 0.0],
        [6.0, 0.0, 2.0],
        [0.0, 0.0, 2.0],
    ];
    assert_eq!(quad_half_extent(&v), 1.0);
}

#[test]
fn hud_images_take_retail_flags_by_registration() {
    use vcod_common::shader::{WarnSet, parse_shader, split_blocks};
    let text = "hudA\n{\nnomipmaps\n{\nmap clamp gfx/a.tga\n}\n}\n\
                hudB\n{\n{\nmap gfx/b.tga\n}\n}\n";
    let lib: HashMap<String, Material> = split_blocks(text)
        .into_iter()
        .map(|(name, body)| {
            (
                name.to_lowercase(),
                Material::from_shader(&parse_shader(&name, &body, &mut WarnSet::new())),
            )
        })
        .collect();
    let mips: HashSet<String> = [hud_image_key("GFX/HUD/hud@death_kar98.tga")].into();
    let image = |n: &str| hud_image(n, lib.get(&n.to_lowercase()), &mips);
    let flags = |mip, picmip, clamp| HudImage { mip, picmip, clamp };
    assert_eq!(image("hudA"), flags(false, true, true));
    // a script's keywords count whatever trap registered it
    assert_eq!(image("hudB"), flags(true, true, false));
    // implicit: RE_RegisterShader's 3, RE_RegisterShaderNoMip's 0x30
    assert_eq!(
        image("gfx/hud/hud@death_kar98.tga"),
        flags(true, true, false)
    );
    assert_eq!(image("ui/assets/x.tga"), flags(false, false, true));
}

#[test]
fn weapon_icons_register_mipmapped() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    // configstring 7's table, not every weapon file
    let weapons = vcod_common::weapon_table::from_configstring(&fs, "kar98k_mp luger_mp");
    let names = hud_mip_names(&weapons);
    assert!(names.contains("gfx/hud/hud@death_kar98"));
    assert!(!names.contains("gfx/hud/hud@death_m1carbine"));
    assert!(names.contains("gfx/2d/net"));
    assert!(hud_mip_names(&[]).contains("gfx/2d/net"));
}

/// The entity position is `@invariant`, so a driver computes every
/// operation it reads unfused (Mesa's `nir_propagate_invariant`); one it
/// shares with another output rounds that output differently too. The
/// world normal (`out.normal`) must stay off the position's inputs, or a
/// sprite branch on CoD1 moves every entity's lighting in CoD2 and CoD4
/// frames by a byte (GPU kit pack 8).
#[test]
fn the_entity_position_reads_no_world_normal_operation() {
    use std::collections::HashSet;
    use wgpu::naga::{self, Expression as E, Handle, Statement as S};
    let module = naga::front::wgsl::parse_str(&crate::entity_material::dynamic_wgsl()).unwrap();
    let f = &module
        .entry_points
        .iter()
        .find(|e| e.name == "vs_main")
        .unwrap()
        .function;
    let ex = &f.expressions;
    // (local, member) a pointer writes or reads
    let root = |mut h: Handle<E>| {
        let mut member = None;
        loop {
            match ex[h] {
                E::AccessIndex { base, index } => {
                    member = Some(index);
                    h = base;
                }
                E::Access { base, .. } => h = base,
                E::LocalVariable(v) => return Some((v, member)),
                _ => return None,
            }
        }
    };
    let mut stores = Vec::new();
    let mut calls = std::collections::HashMap::new();
    fn walk(
        b: &naga::Block,
        stores: &mut Vec<(Handle<E>, Handle<E>)>,
        calls: &mut std::collections::HashMap<Handle<E>, Vec<Handle<E>>>,
    ) {
        for st in b.iter() {
            match st {
                S::Store { pointer, value } => stores.push((*pointer, *value)),
                S::Call {
                    arguments,
                    result: Some(r),
                    ..
                } => {
                    calls.insert(*r, arguments.clone());
                }
                S::Block(b) => walk(b, stores, calls),
                S::If { accept, reject, .. } => {
                    walk(accept, stores, calls);
                    walk(reject, stores, calls);
                }
                S::Loop {
                    body, continuing, ..
                } => {
                    walk(body, stores, calls);
                    walk(continuing, stores, calls);
                }
                S::Switch { cases, .. } => cases.iter().for_each(|c| walk(&c.body, stores, calls)),
                _ => {}
            }
        }
    }
    walk(&f.body, &mut stores, &mut calls);
    // every expression `from` reads, through locals and call arguments
    let closure = |from: Vec<Handle<E>>| {
        let mut seen = HashSet::new();
        let mut todo = from;
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            match &ex[h] {
                E::Load { pointer } => {
                    todo.push(*pointer);
                    if let Some((v, m)) = root(*pointer) {
                        for (p, val) in &stores {
                            if let Some((pv, pm)) = root(*p)
                                && pv == v
                                && (m.is_none() || pm.is_none() || pm == m)
                            {
                                todo.push(*val);
                            }
                        }
                    }
                }
                E::Compose { components, .. } => todo.extend(components),
                E::Access { base, index } => todo.extend([*base, *index]),
                E::AccessIndex { base, .. } => todo.push(*base),
                E::Splat { value, .. } => todo.push(*value),
                E::Swizzle { vector, .. } => todo.push(*vector),
                E::Unary { expr, .. } | E::As { expr, .. } | E::Derivative { expr, .. } => {
                    todo.push(*expr)
                }
                E::Binary { left, right, .. } => todo.extend([*left, *right]),
                E::Select {
                    condition,
                    accept,
                    reject,
                } => todo.extend([*condition, *accept, *reject]),
                E::Relational { argument, .. } => todo.push(*argument),
                E::Math {
                    arg,
                    arg1,
                    arg2,
                    arg3,
                    ..
                } => todo.extend([Some(*arg), *arg1, *arg2, *arg3].into_iter().flatten()),
                E::CallResult(_) => todo.extend(calls[&h].iter().copied()),
                E::Literal(_)
                | E::Constant(_)
                | E::ZeroValue(_)
                | E::FunctionArgument(_)
                | E::GlobalVariable(_)
                | E::LocalVariable(_) => {}
                other => panic!("unhandled expression {other:?}"),
            }
        }
        seen
    };
    let out = f
        .local_variables
        .iter()
        .find(|(_, v)| v.name.as_deref() == Some("out"))
        .unwrap();
    let naga::TypeInner::Struct { members, .. } = &module.types[out.1.ty].inner else {
        panic!("VsOut")
    };
    let member = |name: &str| {
        members
            .iter()
            .position(|m| m.name.as_deref() == Some(name))
            .unwrap() as u32
    };
    let written = |m: u32| -> Vec<Handle<E>> {
        stores
            .iter()
            .filter(|(p, _)| root(*p) == Some((out.0, Some(m))))
            .map(|(_, v)| *v)
            .collect()
    };
    let clip = closure(written(member("clip")));
    // the normal's own operations: its closure less what the deformed
    // vertex already brings, which the position reads by design
    let deformed: Vec<Handle<E>> = calls
        .keys()
        .filter(|r| matches!(ex[**r], E::CallResult(c) if module.functions[c].name.as_deref() == Some("deform_vertex")))
        .copied()
        .collect();
    assert!(!deformed.is_empty());
    let shared = closure(deformed);
    let normal_ops: Vec<_> = closure(written(member("normal")))
        .into_iter()
        .filter(|h| !shared.contains(h))
        .filter(|h| matches!(ex[*h], E::Binary { .. } | E::Math { .. } | E::Unary { .. }))
        .collect();
    assert!(!normal_ops.is_empty());
    for h in normal_ops {
        assert!(!clip.contains(&h), "the position reads {:?}", ex[h]);
    }
}

/// Every module the client builds, as its `create_shader_module` site
/// builds it.
fn wgsl_modules() -> Vec<(&'static str, std::borrow::Cow<'static, str>)> {
    let mut modules: Vec<_> = WGSL_SOURCES
        .iter()
        .map(|&(name, src)| (name, src.into()))
        .collect();
    modules.push(("cod2_world", cod2::cod2_world_wgsl().into()));
    modules.push((
        "dynamic_model",
        crate::entity_material::dynamic_wgsl().into(),
    ));
    modules.push(("viewmodel", crate::entity_material::viewmodel_wgsl().into()));
    modules.push(("cod4_sunshadow", crate::cod4_sunshadow::cast_wgsl().into()));
    modules.push(("cod2_cookie", cod2_cookie::cookie_wgsl().into()));
    modules.push(("shadow_cast", crate::shadows::shadow_cast_wgsl().into()));
    modules
}

/// [`wgsl_modules`]' modules with a source fixed at compile time.
const WGSL_SOURCES: &[(&str, &str)] = &[
    ("shader", WORLD_WGSL),
    // cod2_light's test harness's stage: its group 3 and the accessors
    (
        "stage_uniform",
        concat!(
            include_str!("../stage_uniform.wgsl"),
            include_str!("../deform_stage.wgsl"),
            include_str!("../tex_samplers.wgsl")
        ),
    ),
    ("fx", FX_WGSL),
    ("sky", SKY_WGSL),
    ("sky_cube", cod2::SKY_CUBE_WGSL),
    ("cod2_water", cod2_water::COD2_WATER_WGSL),
    ("gamma", include_str!("../gamma.wgsl")),
    ("hud", include_str!("../hud.wgsl")),
    ("hud_text", include_str!("../hud_text.wgsl")),
    ("bloom", include_str!("../bloom.wgsl")),
    ("post", include_str!("../post.wgsl")),
    ("screen_blend", include_str!("../screen_blend.wgsl")),
    ("ssao", include_str!("../ssao.wgsl")),
    ("sun_flare", include_str!("../sun_flare.wgsl")),
    ("sun_shafts", include_str!("../sun_shafts.wgsl")),
    ("soft_particles", include_str!("../soft_particles.wgsl")),
    ("cod4_dof", include_str!("../cod4_dof.wgsl")),
    ("cod4_spot_blit", crate::cod4_sunshadow::SPOT_BLIT_WGSL),
    ("cod2_glow", include_str!("../cod2_glow.wgsl")),
    ("fx_cloud", fx_cloud::FX_CLOUD_WGSL),
    ("scene_copy", include_str!("../scene_copy.wgsl")),
    ("shadow_cut", crate::shadows::SHADOW_CUT_WGSL),
    ("shadow_mask", include_str!("../shadow_mask.wgsl")),
    (
        "tables",
        concat!(
            include_str!("../prelude.wgsl"),
            include_str!("../tables.wgsl")
        ),
    ),
];

/// What the modules may use: the defaults, `@early_depth_test`, which
/// `cod4_sunshadow` strips where the device lacks it, and the binding
/// arrays the tables group needs (`gpu_caps::required_features`).
fn capabilities() -> wgpu::naga::valid::Capabilities {
    use wgpu::naga::valid::Capabilities as C;
    C::default()
        | C::EARLY_DEPTH_TEST
        | C::TEXTURE_AND_SAMPLER_BINDING_ARRAY
        | C::TEXTURE_AND_SAMPLER_BINDING_ARRAY_NON_UNIFORM_INDEXING
}

/// Each of [`wgsl_modules`] parsed and validated at 1 and 4 samples, with no
/// GPU: its name, the samples, the module and its info.
fn validated() -> Vec<(
    &'static str,
    u32,
    wgpu::naga::Module,
    wgpu::naga::valid::ModuleInfo,
)> {
    use wgpu::naga;
    let mut out = Vec::new();
    for (name, src) in wgsl_modules() {
        for samples in [4, 1] {
            let src = depth_wgsl(&src, samples);
            let module = naga::front::wgsl::parse_str(&src)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&src)));
            let info =
                naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities())
                    .validate(&module)
                    .unwrap_or_else(|e| panic!("{name} at {samples}x: {}", e.emit_to_string(&src)));
            out.push((name, samples, module, info));
        }
    }
    out
}

/// DX12's HLSL of each module, which naga writes on Windows only.
#[cfg(windows)]
#[test]
fn wgsl_modules_translate() {
    use wgpu::naga::back::{hlsl, pipeline_constants::process_overrides};
    for (name, samples, module, info) in validated() {
        let (module, info) = process_overrides(&module, &info, None, &Default::default()).unwrap();
        let options = hlsl::Options::default();
        let pipeline = hlsl::PipelineOptions {
            entry_point: None,
            multisampled: samples > 1,
        };
        let mut out = String::new();
        hlsl::Writer::new(&mut out, &options, &pipeline)
            .write(&module, &info, None)
            .unwrap_or_else(|e| panic!("{name} at {samples}x: {e}"));
    }
}

/// Metal's MSL of each module, which naga writes on Apple targets only.
#[cfg(target_os = "macos")]
#[test]
fn wgsl_modules_translate() {
    use wgpu::naga::back::{msl, pipeline_constants::process_overrides};
    for (name, samples, module, info) in validated() {
        let (module, info) = process_overrides(&module, &info, None, &Default::default()).unwrap();
        let options = msl::Options {
            lang_version: (3, 0),
            ..Default::default()
        };
        msl::write_string(&module, &info, &options, &msl::PipelineOptions::default())
            .unwrap_or_else(|e| panic!("{name} at {samples}x: {e}"));
    }
}

/// Every module is valid, and every `.wgsl` file under src is part of one.
#[test]
fn wgsl_modules_validate() {
    validated();
    let modules = wgsl_modules();
    let mut dirs = vec![std::path::Path::new(vcod_common::manifest_dir!()).join("src")];
    let mut files = 0;
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|x| x == "wgsl") {
                let text = std::fs::read_to_string(&path).unwrap();
                assert!(
                    modules.iter().any(|(_, src)| src.contains(&text)),
                    "{} is in no module this test validates",
                    path.display()
                );
                files += 1;
            }
        }
    }
    assert!(files > 0, "no .wgsl file found");
}

/// No shader indexes an array value at run time: `let ls = light_sets[i];
/// ls.lights[k]`, or an array in a struct passed by value. Naga writes the
/// value to a function-local copy to index it, which RADV kept in scratch
/// memory at one wave a SIMD (cod4-client-perf.md 44.4). Index the array
/// where it lives (`light_sets[i].lights[k]`).
#[test]
fn wgsl_indexes_no_array_value_at_run_time() {
    use wgpu::naga::{Expression as E, TypeInner};
    let mut found = Vec::new();
    for (name, _, module, info) in validated().into_iter().filter(|v| v.1 == 4) {
        let functions = module.functions.iter().map(|(h, f)| (f, &info[h]));
        let entries = (module.entry_points.iter().enumerate())
            .map(|(i, ep)| (&ep.function, info.get_entry_point(i)));
        for (f, fi) in functions.chain(entries) {
            for (_, e) in f.expressions.iter() {
                let E::Access { base, index } = *e else {
                    continue;
                };
                let constant = matches!(
                    f.expressions[index],
                    E::Literal(_) | E::Constant(_) | E::Override(_) | E::ZeroValue(_)
                );
                let array = matches!(
                    fi[base].ty.inner_with(&module.types),
                    TypeInner::Array { .. }
                );
                if array && !constant {
                    found.push(format!("{name}: {}", f.name.as_deref().unwrap_or("?")));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "an array value indexed at run time in {found:?}"
    );
}

#[test]
fn stage_params_single_bundle_leaves_slot_one_neutral() {
    let sh = Material::from_shader(&Shader {
        name: "test/one".into(),
        stages: vec![Stage {
            bundles: vec![Bundle {
                image: ImageRef::Path("a".into()),
                anim: None,
                clamp: Clamp::NONE,
                tcmods: vec![TcMod::Scale(2.0, 3.0)],
                tc_gen: TcGen::Base,
                env: TexEnv::Modulate,
            }],
            blend: None,
            depth_write: None,
            alpha_func: Some(AlphaFunc::Lt128),
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Identity,
            alpha_gen: AlphaGen::Identity,
        }],
        ..Default::default()
    });
    let p = stage_params(&sh, 0, 1.0).unwrap();
    assert_eq!(p.flags, STAGE_FLAG_ALPHAFUNC_LT128);
    assert_eq!(p.uv1, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    assert_eq!(p.turb01[2..], [0.0, 0.0]);
    assert_eq!(p.vec1_s, [0.0; 4]);
}

/// A `clampmap` bundle samples through the clamp sampler; images carry
/// no sampler of their own.
#[test]
fn stage_params_flag_a_clamped_bundle() {
    let mut sh = Material::from_shader(&Shader {
        name: "test/clamp".into(),
        stages: vec![Stage {
            bundles: vec![Bundle {
                image: ImageRef::Path("a".into()),
                anim: None,
                clamp: Clamp::NONE,
                tcmods: Vec::new(),
                tc_gen: TcGen::Base,
                env: TexEnv::Modulate,
            }],
            blend: None,
            depth_write: None,
            alpha_func: None,
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Identity,
            alpha_gen: AlphaGen::Identity,
        }],
        ..Default::default()
    });
    let clamp_flags = |sh: &Material| {
        stage_params(sh, 0, 0.0).unwrap().flags
            & (STAGE_FLAG_CLAMP_S | STAGE_FLAG_CLAMP_T | STAGE_FLAG_CLAMP1_S | STAGE_FLAG_CLAMP1_T)
    };
    assert_eq!(clamp_flags(&sh), 0);
    sh.stages[0].bundles[0].clamp = Clamp::BOTH;
    assert_eq!(clamp_flags(&sh), STAGE_FLAG_CLAMP_S | STAGE_FLAG_CLAMP_T);
    // `clampy` on bundle 0 and `clampx` on bundle 1 each keep their axis
    // and their bundle (0x4ec6e9, 0x4ec70f)
    sh.stages[0].bundles[0].clamp = Clamp { s: false, t: true };
    let mut b1 = sh.stages[0].bundles[0].clone();
    b1.clamp = Clamp { s: true, t: false };
    sh.stages[0].bundles.push(b1);
    assert_eq!(clamp_flags(&sh), STAGE_FLAG_CLAMP_T | STAGE_FLAG_CLAMP1_S);
}

#[test]
fn stage_params_turb_rides_separate_from_affine() {
    let tcmods = vec![
        TcMod::Scroll(0.5, 0.5),
        TcMod::Turb {
            amp: 3.0,
            phase: 0.1,
            freq: 0.5,
        },
    ];
    let sh = Material::from_shader(&Shader {
        name: "test/turb".into(),
        stages: vec![Stage {
            bundles: vec![Bundle {
                image: ImageRef::Path("a".into()),
                anim: None,
                clamp: Clamp::NONE,
                tcmods: tcmods.clone(),
                tc_gen: TcGen::Base,
                env: TexEnv::Modulate,
            }],
            blend: None,
            depth_write: None,
            alpha_func: None,
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Identity,
            alpha_gen: AlphaGen::Identity,
        }],
        ..Default::default()
    });
    let p = stage_params(&sh, 0, 4.0).unwrap();
    assert_eq!(p.uv0, bundle_affine(&tcmods, 4.0));
    assert_eq!(p.turb01, [3.0, 0.1 + 0.5 * 4.0, 0.0, 0.0]);
}

#[test]
fn stage_params_flag_flap_and_sprites() {
    // skins/shipflag_np: flap s, the wave riding the first deform record
    let parse = |body: &str| {
        let (name, body) = vcod_common::shader::split_blocks(body)
            .into_iter()
            .next()
            .expect("one block");
        Material::from_shader(&vcod_common::shader::parse_shader(
            &name,
            &body,
            &mut vcod_common::shader::WarnSet::new(),
        ))
    };
    let flag = parse("f { cull none deformVertexes flap s 32 sin 4 8 0 .75 { map a.tga } }");
    let p = stage_params(&flag, 0, 2.0).expect("one stage");
    assert_eq!(p.deform_kinds, [DEFORM_FLAP_S, 0, 0, 0]);
    // the phase 0 + 2 * 0.75 goes up as its fraction: one table turn
    assert_eq!(p.deform[0], [4.0, 8.0, 0.5, 1.0 / 32.0]);
    // a square wave names its table in the kind's upper bits
    let square = parse("f { deformVertexes wave 100 square 1 2 0.25 3 { map a.tga } }");
    let p = stage_params(&square, 0, 1.0).expect("one stage");
    assert_eq!(p.deform_kinds[0], DEFORM_WAVE | 1 << DEFORM_FORM_SHIFT);
    assert_eq!(p.deform[0], [1.0, 2.0, 0.25, 0.01]);
    assert!(stage_animated(&flag, 0));
    // a rate of 0 drops the spread (one phase for every vertex)
    let still = parse("f { deformVertexes flap t 32 sin 4 8 .5 0 { map a.tga } }");
    let p = stage_params(&still, 0, 2.0).expect("one stage");
    assert_eq!(p.deform_kinds, [DEFORM_FLAP_T, 0, 0, 0]);
    assert_eq!(p.deform[0], [4.0, 8.0, 0.5, 0.0]);
    // skins/light_sprite: autosprite, and its lightingDiffuse-free stage
    let sprite = parse(
        "s { deformvertexes autosprite { map a.tga blendfunc add rgbGen identityLighting } }",
    );
    let p = stage_params(&sprite, 0, 0.0).expect("one stage");
    assert_eq!(p.flags & STAGE_FLAG_AUTOSPRITE, STAGE_FLAG_AUTOSPRITE);
    assert!(!stage_animated(&sprite, 0));
    let beam = parse("b { deformVertexes autosprite2 { map a.tga } }");
    let p = stage_params(&beam, 0, 0.0).expect("one stage");
    assert_eq!(
        p.flags & (STAGE_FLAG_AUTOSPRITE | STAGE_FLAG_AUTOSPRITE2),
        STAGE_FLAG_AUTOSPRITE2
    );
}

#[test]
fn stage_params_out_of_range_stage_is_none() {
    let sh = Material::from_shader(&Shader::default());
    assert_eq!(stage_params(&sh, 0, 0.0), None);
}

#[test]
fn anim_frame_index_floors_wraps_and_clamps() {
    assert_eq!(anim_frame_index(5.0, 3, 0.0), 0);
    assert_eq!(anim_frame_index(5.0, 3, 0.21), 1);
    assert_eq!(anim_frame_index(5.0, 3, 0.999), 1); // floor(4.995)=4, 4%3
    assert_eq!(anim_frame_index(5.0, 3, 10.0), 2); // 50 % 3
    assert_eq!(anim_frame_index(0.0, 3, 5.0), 0);
    assert_eq!(anim_frame_index(-1.0, 3, 5.0), 0);
    assert_eq!(anim_frame_index(5.0, 0, 5.0), 0);
    assert_eq!(anim_frame_index(5.0, 3, -1.0), 0);
}

/// The shaders' clock is the plain f32 time for the first 3840 s; at 11.6
/// days the flag's 1.5 Hz wave and a 5 fps animMap still read the exact
/// time's phase and frame, where f32 seconds step 62 ms.
#[test]
fn a_long_uptime_keeps_the_shader_clocks_phase() {
    for t in [0.0, 0.016, 2.5, 3839.9] {
        assert_eq!(gpu_time(t), t as f32);
    }
    let t = 1.0e6 + 0.21;
    let tau = std::f64::consts::TAU;
    let wave = |s: f64| (s * 1.5 * tau).rem_euclid(tau);
    assert!((wave(f64::from(gpu_time(t))) - wave(t)).abs() < 1e-3);
    // floor(5 * t) is 5000001, 0 of 3; the f32 time's is 5000000
    assert_eq!(anim_frame_index(5.0, 3, ShaderClock(t)), 0);
}

// ---- StageBatch classification ----

use vcod_common::shader::{SkyParms, SurfaceBits};

/// One-bundle shader from blend pair plus top-level knobs.
fn script(blend: Option<(BlendFactor, BlendFactor)>, sort: Option<f32>, offset: bool) -> Material {
    Material::from_shader(&Shader {
        name: "test/script".into(),
        stages: vec![Stage {
            bundles: vec![Bundle {
                image: ImageRef::Path("a".into()),
                anim: None,
                clamp: Clamp::NONE,
                tcmods: vec![],
                tc_gen: TcGen::Base,
                env: TexEnv::Modulate,
            }],
            blend,
            depth_write: None,
            alpha_func: None,
            depth_func: DepthFunc::LessEqual,
            rgb_gen: RgbGen::Identity,
            alpha_gen: AlphaGen::Identity,
        }],
        sort,
        polygon_offset: offset.then_some(PolygonOffset::Single),
        ..Default::default()
    })
}

#[test]
fn opaque_and_blend_variants_follow_class_and_depth_write() {
    let (v, _, _) = stage_draw_facts(&script(None, None, false), 0).unwrap();
    assert_eq!(v, StageVariant::Opaque);

    let alpha = Some((BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha));
    let (v, _, _) = stage_draw_facts(&script(alpha.clone(), None, false), 0).unwrap();
    assert_eq!(v, StageVariant::Blend);

    // explicit depthWrite keeps writing
    let mut sh = script(alpha, None, false);
    sh.stages[0].depth_write = Some(true);
    assert_eq!(
        stage_draw_facts(&sh, 0).unwrap().0,
        StageVariant::BlendDepthWrite
    );

    // polygonOffset biases the stage
    assert!(stage_draw_facts(&script(None, None, true), 0).unwrap().2);
}

/// A CoD4 light shaft (`falloff_add`, cod4-world.md 9.5) draws its
/// premultiplied colour (OneMinusDstColor, One) through
/// `fs_stage_premul`, its angle falloff and eye offset in the params;
/// the same pair from a CoD1 script keeps the faded additive.
#[test]
fn cod4_falloff_add_screens_its_premultiplied_colour() {
    let mut sh = script(
        Some((BlendFactor::OneMinusDstColor, BlendFactor::One)),
        None,
        false,
    );
    assert_eq!(
        stage_draw_facts(&sh, 0).unwrap().0,
        StageVariant::AdditiveFaded
    );
    sh.premultiplied = true;
    sh.falloff = Some(vcod_common::material::Falloff {
        begin: [0.5, 0.5, 0.5],
        end: [0.0, 0.0, 0.0],
        scale: 1.5,
        bias: -0.2,
        kind: FalloffKind::Angle,
    });
    sh.eye_offset = Some(4.0);
    assert_eq!(
        stage_draw_facts(&sh, 0).unwrap().0,
        StageVariant::AdditiveInvDst
    );
    let (entry, blend, depth_write) = stage_variant_state(StageVariant::AdditiveInvDst);
    let c = blend.unwrap().color;
    assert_eq!(
        (entry, c.src_factor, c.dst_factor, depth_write),
        (
            "fs_stage_premul",
            wgpu::BlendFactor::OneMinusDst,
            wgpu::BlendFactor::One,
            false
        )
    );
    let p = stage_params(&sh, 0, 0.0).unwrap();
    assert_eq!(p.falloff, [[0.5, 0.5, 0.5, 1.5], [0.0, 0.0, 0.0, -0.2]]);
    assert_eq!(p.eye_off, [0.0, 0.0, 4.0, 1.0]);
}

/// A CoD4 doorway lightener (`hdrportal_lighten`, cod4-world.md 9.4)
/// draws (DstColor, SrcColor) with its falloff in the stage params,
/// never as the alpha blend that painted mp_crash's doorways white.
#[test]
fn cod4_distfalloff_doubles_the_framebuffer() {
    let mut sh = script(
        Some((BlendFactor::DstColor, BlendFactor::SrcColor)),
        None,
        false,
    );
    assert_eq!(stage_draw_facts(&sh, 0).unwrap().0, StageVariant::Blend);
    assert_eq!(stage_params(&sh, 0, 0.0).unwrap().falloff, [[0.0; 4]; 2]);
    sh.falloff = Some(vcod_common::material::Falloff {
        begin: [0.8, 0.8, 0.8],
        end: [0.5, 0.5, 0.5],
        scale: 0.006,
        bias: -0.18,
        kind: FalloffKind::Distance,
    });
    assert_eq!(
        stage_draw_facts(&sh, 0).unwrap().0,
        StageVariant::Multiply2x
    );
    let (_, blend, depth_write) = stage_variant_state(StageVariant::Multiply2x);
    let c = blend.unwrap().color;
    assert_eq!(
        (c.src_factor, c.dst_factor, depth_write),
        (wgpu::BlendFactor::Dst, wgpu::BlendFactor::Src, false)
    );
    assert_eq!(
        stage_params(&sh, 0, 0.0).unwrap().falloff,
        [[0.8, 0.8, 0.8, 0.006], [0.5, 0.5, 0.5, -0.18]]
    );
}

/// Additive depthWrite must reach the pipeline (Task-6 carry-over): the
/// variants exist instead of silently drawing without depth writes.
#[test]
fn additive_depth_write_selects_a_depth_writing_variant() {
    let one_one = Some((BlendFactor::One, BlendFactor::One));
    let src_one = Some((BlendFactor::SrcAlpha, BlendFactor::One));

    let mut sh = script(one_one, None, false);
    assert_eq!(
        stage_draw_facts(&sh, 0).unwrap().0,
        StageVariant::AdditiveFixed
    );
    sh.stages[0].depth_write = Some(true);
    assert_eq!(
        stage_draw_facts(&sh, 0).unwrap().0,
        StageVariant::AdditiveFixedDepthWrite
    );

    let mut sh = script(src_one, None, false);
    assert_eq!(
        stage_draw_facts(&sh, 0).unwrap().0,
        StageVariant::AdditiveFaded
    );
    sh.stages[0].depth_write = Some(true);
    assert_eq!(
        stage_draw_facts(&sh, 0).unwrap().0,
        StageVariant::AdditiveFadedDepthWrite
    );
}

#[test]
fn animated_params_track_tcmods_and_wave_gens() {
    let mut sh = script(None, None, false);
    assert!(!stage_animated(&sh, 0));
    sh.stages[0].bundles[0].tcmods.push(TcMod::Scroll(0.1, 0.0));
    assert!(stage_animated(&sh, 0));

    let mut sh = script(None, None, false);
    sh.stages[0].rgb_gen = RgbGen::Wave(Wave {
        form: WaveForm::Sin,
        base: 1.0,
        amp: 0.0,
        phase: 0.0,
        freq: 1.0,
    });
    assert!(stage_animated(&sh, 0));

    // scale/transform are static affines; no rewrite needed
    let mut sh = script(None, None, false);
    sh.stages[0].bundles[0].tcmods.push(TcMod::Scale(2.0, 2.0));
    assert!(!stage_animated(&sh, 0));
}

/// A frame that draws the view model and no entity still advances the
/// animated stage rows: the gun's scrolling stage moves with the clock.
#[test]
fn view_model_only_frame_advances_animated_stages() {
    let Some((mut r, _errors)) = Renderer::headless(&Pk3Fs::empty(), false, 1) else {
        return;
    };
    let mut sh = script(None, None, false);
    sh.stages[0].bundles[0].tcmods.push(TcMod::Scroll(0.5, 0.0));
    let slot = r
        .tables
        .stages
        .push(<tables::StageRecord as bytemuck::Zeroable>::zeroed());
    r.dynamic.materials.animated.push((sh, 0, slot));
    r.vm_pass.models.push(Rc::new(VmModel {
        at: geometry_pool::PoolRange {
            base_vertex: 0,
            first_index: 0,
        },
        mesh: None,
        skin_images: Vec::new(),
        surfaces: Vec::new(),
        skins: Vec::new(),
        bones: None,
    }));
    assert!(r.dynamic.instances.is_empty());
    let vm = VmDraw {
        transform: Mat4::IDENTITY,
        light_origin: glam::Vec3::ZERO,
        fov_x: 0.0,
        bone_sets: Vec::new(),
    };
    let frame = |time: f64| {
        let (fwd, _, up) = crate::camera::basis(0.0, 0.0);
        Frame {
            view_proj: Mat4::IDENTITY,
            eye: glam::Vec3::ZERO,
            fwd,
            up,
            time,
            fov_x: 80.0,
            cull: CullMode::On,
            hud_lines: Vec::new(),
        }
    };
    let mut row_at = |time: f64| {
        r.upload_entities(&frame(time), Some(&vm));
        *r.tables.stages.get(slot)
    };
    let (a, b) = (row_at(1.0), row_at(2.0));
    assert_ne!(a.params, b.params, "the scroll moved");
}

/// A pak may hold a `dlightshader` of any blend: the pass draws three, and
/// a map with a vertex-lit surface loads under each.
#[test]
fn a_dlightshader_of_any_blend_loads_the_map() {
    let world = vcod_common::vis::two_cell_world();
    for (blend, draws) in [
        ("blendFunc GL_DST_COLOR GL_ONE", true),
        ("blendFunc blend", false),
        ("", false),
    ] {
        let mut fs = Pk3Fs::empty();
        let text = format!("dlightshader\n{{\n{{\nmap $dlight\n{blend}\n}}\n}}\n");
        fs.overlay("scripts/x.shader", text.into_bytes());
        let Some((mut r, _errors)) = Renderer::headless(&fs, false, 1) else {
            return;
        };
        r.load_world(&world, &fs).unwrap();
        let dlights = &r.world.as_ref().unwrap().dlights_of_batch;
        assert_eq!(dlights.iter().any(|d| !d.is_empty()), draws, "{blend:?}");
    }
}

/// Sky materials classify through their block's surface bits so the sky
/// pass can pick them up.
#[test]
fn surface_bits_carry_sky_and_nodraw_classification() {
    let mut bits = SurfaceBits::default();
    assert!(!bits.sky && !bits.nodraw);
    bits.sky = true;
    let sh = Material::from_shader(&Shader {
        name: "test/sky".into(),
        stages: vec![],
        sky: Some(SkyParms {
            env: "textures/skies/x".into(),
            cloud_height: 512.0,
        }),
        surface: bits.clone(),
        ..Default::default()
    });
    // either signal routes to Sky at load time
    assert!(sh.surface.sky || sh.sky.is_some());
    assert!(mesh::material_kind("textures/skies/x", true, false, true) == MaterialKind::Sky);
}

#[test]
fn one_list_merges_world_marks_models_and_fx_by_sort_in_that_order_on_ties() {
    use SortedItem::{Fx, Mark, Model, World};
    use vcod_common::shader::SORT_DECAL;
    let world = [SORT_OPAQUE, SORT_DECAL, SORT_BLEND, SORT_ADDITIVE];
    // marks sort decal (polygonOffset2): after the opaques, before blends
    let marks = [SORT_DECAL];
    let models = [SORT_OPAQUE, SORT_BLEND];
    // an opaque effect material draws among the opaques, not after
    // every world blend
    let fx = [SORT_OPAQUE, SORT_BLEND, SORT_ADDITIVE, 22.0];
    assert_eq!(
        merge_by_sort(&world, &marks, &models, &fx),
        [
            World(0),
            Model(0),
            Fx(0),
            World(1),
            Mark(0),
            World(2),
            Model(1),
            Fx(1),
            World(3),
            Fx(2),
            Fx(3)
        ]
    );
    assert_eq!(merge_by_sort(&[], &[], &[], &[SORT_BLEND]), [Fx(0)]);
    assert_eq!(merge_by_sort(&[SORT_BLEND], &[], &[], &[]), [World(0)]);
}

#[test]
fn shaders_of_one_sort_order_by_their_first_stage_images() {
    let e = |sort, images| SortEntry { sort, images };
    let places = sorted_places(&[
        // registered first, but blend sorts after every opaque
        e(SORT_BLEND, Some([1, 0])),
        e(SORT_OPAQUE, Some([9, 3])),
        e(SORT_OPAQUE, Some([4, 3])),
        // the same texture on a lower lightmap goes before it
        e(SORT_OPAQUE, Some([4, 2])),
        // equal images: after the earlier one
        e(SORT_OPAQUE, Some([4, 3])),
        e(vcod_common::shader::SORT_OCEAN, Some([20, 0])),
    ]);
    assert_eq!(places, [5, 4, 2, 1, 3, 0]);
    // a shader without bundle 1 does not hold back a newcomer with the
    // same bundle 0, nor does a stageless one of the same sort
    let places = sorted_places(&[
        e(SORT_OPAQUE, Some([4, 0])),
        e(SORT_OPAQUE, None),
        e(SORT_OPAQUE, Some([4, 7])),
    ]);
    assert_eq!(places, [2, 1, 0]);
}

/// 1.7's order inside one sort: the batch whose soup comes first in
/// the lit order draws first; a batch no soup reached, and the
/// entries past the world's, keep their registration order after.
#[test]
fn cod4_batches_of_one_sort_draw_in_lit_order() {
    use vcod_common::mesh::IndexRange;
    let e = |sort| SortEntry { sort, images: None };
    let range = |batch| {
        Some(IndexRange {
            batch,
            first: 0,
            count: 3,
        })
    };
    let entries = [
        e(SORT_OPAQUE),
        e(SORT_OPAQUE),
        e(SORT_BLEND),
        e(SORT_OPAQUE),
        e(SORT_OPAQUE),
        e(SORT_OPAQUE),
    ];
    // batch 1's first soup is 2nd in the lit order, batch 0's 5th; a
    // cell's missing range takes no place
    let ranges = [range(0), range(1), None, range(0), range(3), range(2)];
    let order = [4, 1, 0, 7, 9, 3];
    assert_eq!(cod4_places(&entries, &ranges, &order), [1, 0, 5, 2, 3, 4]);
}

/// A fade lerps every field from where it stood; a change of mode or a
/// zero fade snaps; a cleared fog's next target snaps too.
#[test]
fn fog_fades_within_a_mode_and_snaps_across_one() {
    let exp = |density: f32, fade_ms| FogParams {
        near: 0.0,
        far: 0.0,
        density,
        color: [0.0; 3],
        fade_ms,
        start: 0.0,
    };
    let linear = |far: f32, fade_ms| FogParams {
        near: 100.0,
        far,
        density: 1.0,
        color: [1.0; 3],
        fade_ms,
        start: 0.0,
    };
    let mut f = FogState::default();
    f.set_target(exp(0.2, 1000), 0.0);
    assert_eq!(f.live.density, 0.2, "the first fog snaps");
    f.set_target(exp(0.6, 1000), 1.0);
    f.advance(1.25);
    assert!((f.live.density - 0.3).abs() < 1e-6, "{}", f.live.density);
    assert!(f.target.is_some());
    // a new target mid-fade starts from what is displayed
    f.set_target(exp(0.0, 1000), 1.25);
    f.advance(1.75);
    assert!((f.live.density - 0.15).abs() < 1e-6, "{}", f.live.density);
    f.set_target(linear(2000.0, 1000), 2.0);
    assert!(f.live.linear && f.live.far == 2000.0, "a mode change snaps");
    assert!(f.target.is_none());
    f.set_target(linear(1000.0, 0), 3.0);
    assert_eq!(f.live.far, 1000.0, "no fade snaps");
    f.clear();
    assert!(!f.set);
    f.set_target(linear(3000.0, 1000), 4.0);
    assert_eq!(f.live.far, 3000.0, "the fog after a clear snaps");
}

fn vm_surface(first_index: u32, index_count: u32, base_vertex: i32, skin: usize) -> VmSurface {
    VmSurface {
        first_index,
        index_count,
        base_vertex,
        skin,
        src: 0,
    }
}

fn ent_skin(stages: usize) -> Rc<EntSkin> {
    let st = crate::entity_material::EntStageDraw {
        pipeline: 0,
        image: crate::entity_material::StageImage::Skin,
        slot: 0,
        prepass: true,
        floatz: false,
        rigid: true,
        cut: false,
    };
    Rc::new(EntSkin {
        stages: vec![st; stages],
        lit: true,
        sort: SORT_OPAQUE,
        order: std::cell::Cell::new(0),
        anchor: std::cell::Cell::new(AFTER_THE_WORLD),
        cookie_caster: false,
        sun_caster: false,
        sun_cut: None,
        sprite: None,
    })
}

/// A surface's records go stage by stage, each stage over the draw's
/// instances in order, as retail draws a surface's stages back to back;
/// successive draws append theirs after. The depth prepass takes the
/// first stage alone.
#[test]
fn ent_records_keep_retail_stage_order() {
    use crate::renderer::image_buckets::Handle;
    let Ok(mut two) = Rc::try_unwrap(ent_skin(2)) else {
        unreachable!("a new skin has one owner")
    };
    two.stages[0].slot = 7;
    two.stages[1].slot = 9;
    let skin = Handle(5 << 16 | 3);
    let mut pushed = Vec::new();
    for insts in [3..4, 4..5] {
        for (_, recs) in stage_records(&two, skin, insts, Depth::Plain) {
            pushed.extend(recs.map(|r| (r.instance, r.stage)));
        }
    }
    assert_eq!(pushed, [(3, 7), (3, 9), (4, 7), (4, 9)]);
    let one = ent_skin(1);
    let groups: Vec<Vec<u32>> = stage_records(&one, skin, 3..6, Depth::Plain)
        .map(|(_, recs)| recs.map(|r| r.instance).collect())
        .collect();
    assert_eq!(groups, [vec![3, 4, 5]], "one stage, one group over the run");
    let pre: Vec<usize> = stage_records(&two, skin, 3..4, Depth::Prepass)
        .map(|(si, _)| si)
        .collect();
    assert_eq!(pre, [0], "the prepass takes the first stage");
}

/// A `$texturename` stage samples the surface's skin image and a stage
/// with its own map samples that, whatever the skin.
#[test]
fn skin_stage_reads_the_surface_image() {
    use crate::entity_material::StageImage;
    use crate::renderer::image_buckets::Handle;
    let skin = Handle(4 << 16 | 2);
    let own = Handle(6 << 16 | 1);
    let mut st = ent_skin(1).stages[0];
    st.slot = 11;
    let r = ent_record(2, st.slot, &st, skin);
    assert_eq!((r.instance, r.stage, r.image), (2, 11, skin.0));
    st.image = StageImage::Own(own);
    assert_eq!(ent_record(2, st.slot, &st, skin).image, own.0);
}

/// An [`Args`] as (index count, instance count, first index, base vertex,
/// first instance).
type ArgsRow = (u32, u32, u32, i32, u32);

/// A surface's stage draws (stage index, args) and its records as
/// (instance, stage).
type StageDraws = (Vec<(usize, ArgsRow)>, Vec<(u32, u32)>);

/// `skin`'s stage draws over `join` under `depth` ([`ent_stage_args`]),
/// from base vertex 40: each stage's index and args, and the records they
/// pushed as (instance, stage).
fn join_args(skin: &EntSkin, join: &EntJoin, depth: Depth) -> StageDraws {
    use crate::renderer::image_buckets::Handle;
    let mut records = Vec::new();
    let ranges = (join.indices.clone(), join.instances.clone());
    let args = ent_stage_args(&mut records, skin, Handle(5 << 16 | 3), 40, ranges, depth)
        .map(|(si, a)| {
            let row = (
                a.index_count,
                a.instance_count,
                a.first_index,
                a.base_vertex,
                a.first_instance,
            );
            (si, row)
        })
        .collect();
    (
        args,
        records.iter().map(|r| (r.instance, r.stage)).collect(),
    )
}

/// The [`ArgsRow`] of a draw from base vertex 40.
fn args(index_count: u32, instance_count: u32, first_index: u32, first_instance: u32) -> ArgsRow {
    (index_count, instance_count, first_index, 40, first_instance)
}

/// An entity surface joins the next items while each is the same
/// instance's next surface on the same one-stage skin, bind group and
/// base vertex with its indices following on, and no stop or gun
/// comes between; each broken condition ends the run there. The join
/// pushes one draw over the joined indices and one record.
#[test]
fn an_entity_run_joins_only_contiguous_surfaces_of_one_skin() {
    let ent = |inst, surf, gun| EntDraw {
        inst,
        surf,
        sort: SORT_OPAQUE,
        order: 0,
        anchor: AFTER_THE_WORLD,
        gun,
    };
    let skin = ent_skin(1);
    let base = || {
        (
            vec![
                vm_surface(0, 6, 0, 0),
                vm_surface(6, 3, 0, 0),
                vm_surface(9, 12, 0, 0),
                vm_surface(21, 3, 0, 0),
            ],
            vec![skin.clone(); 4],
            vec![
                ent(0, 0, false),
                ent(0, 1, false),
                ent(0, 2, false),
                ent(0, 3, false),
            ],
        )
    };
    let items: Vec<SortedItem> = (0..4).map(SortedItem::Model).collect();
    let join = |(surfs, skins, draws): &(Vec<VmSurface>, Vec<Rc<EntSkin>>, Vec<EntDraw>),
                k,
                stops: &[Option<usize>]| {
        ent_join(&items, k, draws, (surfs, skins), |_| 0, stops, true)
    };
    // the run's one draw: (items, first index, index count)
    let run = |c: &(Vec<VmSurface>, Vec<Rc<EntSkin>>, Vec<EntDraw>), k, stops: &[Option<usize>]| {
        let j = join(c, k, stops);
        let (a, recs) = join_args(&c.1[k], &j, Depth::Plain);
        assert_eq!(a.len(), 1, "a one-stage skin draws once");
        assert_eq!(recs, [(0, 0)], "one record, the instance's");
        let (index_count, instances, first_index, _, first_instance) = a[0].1;
        assert_eq!((instances, first_instance), (1, 0));
        (j.items, first_index, index_count)
    };
    let all = base();
    assert_eq!(run(&all, 0, &[None]), (4, 0, 24));
    assert_eq!(run(&all, 1, &[None]), (3, 6, 18));
    assert_eq!(run(&all, 0, &[Some(2)]), (2, 0, 9), "a stop");
    let mut c = base();
    c.2[2].gun = true;
    assert_eq!(run(&c, 0, &[None]), (2, 0, 9), "the gun");
    let mut c = base();
    c.2[2].inst = 1;
    assert_eq!(run(&c, 0, &[None]), (2, 0, 9), "another instance");
    let mut c = base();
    c.2[2].surf = 3;
    assert_eq!(run(&c, 0, &[None]), (2, 0, 9), "not the next surface");
    let mut c = base();
    c.1[2] = ent_skin(1);
    assert_eq!(
        run(&c, 0, &[None]),
        (2, 0, 9),
        "an equal skin, not the same one"
    );
    let mut c = base();
    c.0[2].skin = 1;
    assert_eq!(run(&c, 0, &[None]), (2, 0, 9), "another skin");
    let mut c = base();
    c.0[2].base_vertex = 100;
    assert_eq!(run(&c, 0, &[None]), (2, 0, 9), "another base vertex");
    let mut c = base();
    c.0[2].first_index = 10;
    assert_eq!(run(&c, 0, &[None]), (2, 0, 9), "a gap in the indices");
    // a two-stage skin draws alone, one draw a stage, its records in
    // stage order
    let mut c = base();
    let Ok(mut two) = Rc::try_unwrap(ent_skin(2)) else {
        unreachable!("a new skin has one owner")
    };
    two.stages[1].slot = 9;
    let two = Rc::new(two);
    c.1 = vec![two; 4];
    let j = join(&c, 0, &[None]);
    assert_eq!(j.items, 1, "a two-stage skin draws alone");
    let (a, recs) = join_args(&c.1[0], &j, Depth::Plain);
    assert_eq!(a, [(0, args(6, 1, 0, 0)), (1, args(6, 1, 0, 1))]);
    assert_eq!(recs, [(0, 0), (0, 9)]);
    let items = [
        SortedItem::Model(0),
        SortedItem::Fx(0),
        SortedItem::Model(1),
    ];
    assert_eq!(
        ent_run(&items, 0, &all.2, (&all.0, &all.1), &[None]),
        1,
        "another kind of item"
    );
}

/// A run of entity items repeats as one instanced draw while each next
/// run of as many items is the next instance of the same model on the
/// same surfaces with no stop among them; a two-stage skin, the gun, a
/// gap in the instances, another model or kind of item ends it
/// (cod4-client-perf.md 41.2). The draw's records are its instances in
/// order, from its `first_instance`.
#[test]
fn an_entity_run_repeats_over_the_next_instances_of_its_model() {
    let ent = |inst, surf| EntDraw {
        inst,
        surf,
        sort: SORT_OPAQUE,
        order: 0,
        anchor: AFTER_THE_WORLD,
        gun: false,
    };
    let draws: Vec<EntDraw> = (0..4).flat_map(|i| [ent(i, 0), ent(i, 1)]).collect();
    let items: Vec<SortedItem> = (0..draws.len()).map(SortedItem::Model).collect();
    let surfaces = [vm_surface(0, 6, 0, 0), vm_surface(6, 3, 0, 0)];
    let skins = vec![ent_skin(1); 2];
    let one_model = |_| 0;
    let join = |draws: &[EntDraw], k, model_of: &dyn Fn(u32) -> usize, stops: &[Option<usize>]| {
        let j = ent_join(&items, k, draws, (&surfaces, &skins), model_of, stops, true);
        let (a, recs) = join_args(&skins[0], &j, Depth::Plain);
        assert_eq!(a.len(), 1);
        let insts: Vec<u32> = recs.iter().map(|r| r.0).collect();
        assert_eq!(insts, j.instances.clone().collect::<Vec<_>>());
        (j.items, a[0].1)
    };
    assert_eq!(join(&draws, 0, &one_model, &[None]), (8, args(9, 4, 0, 0)));
    assert_eq!(join(&draws, 2, &one_model, &[None]), (6, args(9, 3, 0, 0)));
    assert_eq!(
        join(&draws, 0, &one_model, &[Some(5)]),
        (4, args(9, 2, 0, 0)),
        "a stop"
    );
    assert_eq!(
        join(&draws, 0, &|i| usize::from(i >= 2), &[None]),
        (4, args(9, 2, 0, 0)),
        "another model"
    );
    let unjoined = ent_join(
        &items,
        0,
        &draws,
        (&surfaces, &skins),
        one_model,
        &[None],
        false,
    );
    assert_eq!(unjoined.instances, 0..1, "joins off draw one instance");
    let mut gap = draws.clone();
    gap[4].inst = 5;
    gap[5].inst = 5;
    assert_eq!(
        join(&gap, 0, &one_model, &[None]),
        (4, args(9, 2, 0, 0)),
        "a gap in the instances"
    );
    let mut gun = draws.clone();
    gun[6].gun = true;
    assert_eq!(
        join(&gun, 0, &one_model, &[None]),
        (6, args(9, 3, 0, 0)),
        "the gun"
    );
    let mut short = draws.clone();
    short[3].surf = 0;
    assert_eq!(
        join(&short, 0, &one_model, &[None]),
        (2, args(9, 1, 0, 0)),
        "not the same surfaces"
    );
    assert_eq!(
        ent_instances(&items, (0, 2), &draws, one_model, false, &[None]),
        1,
        "a two-stage skin"
    );
    let mixed = [
        SortedItem::Model(0),
        SortedItem::Model(1),
        SortedItem::Fx(0),
        SortedItem::Model(3),
    ];
    assert_eq!(
        ent_instances(&mixed, (0, 2), &draws, one_model, true, &[None]),
        1,
        "another kind of item"
    );
}

/// The depth prepass joins an instance's touching rigid surfaces and
/// repeats them over the next instances of the model: one draw of the
/// first stage alone, one record per instance.
#[test]
fn a_prepass_draw_joins_surfaces_and_repeats_over_instances() {
    let surfaces = [vm_surface(0, 6, 0, 0), vm_surface(6, 3, 0, 0)];
    let Ok(mut two) = Rc::try_unwrap(ent_skin(2)) else {
        unreachable!("a new skin has one owner")
    };
    two.stages[0].slot = 7;
    let two = Rc::new(two);
    let skins = vec![two; 2];
    let one_model = |_| 0;
    let same = |_| (false, None);
    // (instance, surface)
    let surfs = [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (3, 0)];
    let draw = |k, model_of: &dyn Fn(u32) -> usize, joins| {
        let j = prepass_join(&surfs, k, (&surfaces, &skins), model_of, same, joins);
        let (a, recs) = join_args(&skins[0], &j, Depth::Prepass);
        (j.items, a, recs)
    };
    assert_eq!(
        draw(0, &one_model, true),
        (4, vec![(0, args(9, 2, 0, 0))], vec![(0, 7), (1, 7)])
    );
    assert_eq!(
        draw(4, &one_model, true),
        (2, vec![(0, args(6, 2, 0, 0))], vec![(2, 7), (3, 7)])
    );
    assert_eq!(
        draw(4, &|i| usize::from(i == 3), true),
        (1, vec![(0, args(6, 1, 0, 0))], vec![(2, 7)]),
        "another model"
    );
    assert_eq!(
        draw(0, &one_model, false),
        (1, vec![(0, args(6, 1, 0, 0))], vec![(0, 7)]),
        "joins off"
    );
    let mut soft = skins.clone();
    let Ok(mut s) = Rc::try_unwrap(ent_skin(1)) else {
        unreachable!("a new skin has one owner")
    };
    s.stages[0].rigid = false;
    soft[0] = Rc::new(s);
    let j = prepass_join(&surfs, 0, (&surfaces, &soft), one_model, same, true);
    assert_eq!(
        (j.items, j.indices),
        (1, 0..6),
        "a skinned surface draws alone"
    );
    assert_eq!(prepass_instances(&surfs, (0, 2), one_model), 2);
    assert_eq!(prepass_instances(&surfs, (4, 1), one_model), 2);
    assert_eq!(
        prepass_instances(&surfs, (4, 1), |i| usize::from(i == 3)),
        1
    );
}

/// A prepass join draws with its first surface's cull bit and, under
/// floatZ where the stage alpha tests, its stage row and image, so
/// touching surfaces join only where those match: a cull change breaks
/// both prepasses, a stage or image change floatZ's where either cuts.
#[test]
fn a_prepass_join_breaks_where_the_cull_stage_or_cut_image_differs() {
    use crate::entity_material::StageImage;
    use crate::renderer::image_buckets::Handle;
    let surfaces = [vm_surface(0, 6, 0, 0), vm_surface(6, 3, 0, 1)];
    let images = [Handle(3), Handle(4)];
    let skin = |pipeline, slot, image, cut| {
        let Ok(mut s) = Rc::try_unwrap(ent_skin(1)) else {
            unreachable!("a new skin has one owner")
        };
        let st = &mut s.stages[0];
        (st.pipeline, st.slot, st.image, st.cut) = (pipeline, slot, image, cut);
        Rc::new(s)
    };
    // pipeline 1 culls
    let cull_of = |p: usize| p == 1;
    let surfs = [(0, 0), (0, 1)];
    let items = |skins: &[Rc<EntSkin>], depth| {
        let reads = |s: u32| {
            let image = images[surfaces[s as usize].skin];
            prepass_reads(&skins[s as usize], image, cull_of, depth)
        };
        prepass_join(&surfs, 0, (&surfaces, skins), |_| 0, reads, true).items
    };
    // (depth-only draws' items, floatZ draws' items)
    let both = |a: Rc<EntSkin>, b: Rc<EntSkin>| {
        let skins = [a, b];
        (items(&skins, Depth::Prepass), items(&skins, Depth::FloatZ))
    };
    let own = StageImage::Own(Handle(9));
    let one = skin(0, 1, own, true);
    assert_eq!(both(one.clone(), one), (2, 2), "all match");
    let from_skin = skin(0, 1, StageImage::Skin, true);
    assert_eq!(
        both(from_skin.clone(), from_skin),
        (2, 1),
        "the skin images differ"
    );
    assert_eq!(
        both(skin(0, 1, own, true), skin(1, 1, own, true)),
        (1, 1),
        "culled after two-sided"
    );
    assert_eq!(
        both(skin(1, 1, own, false), skin(0, 1, own, false)),
        (1, 1),
        "two-sided after culled"
    );
    assert_eq!(
        both(skin(0, 1, own, true), skin(0, 2, own, true)),
        (2, 1),
        "another stage row"
    );
    assert_eq!(
        both(skin(0, 1, own, false), skin(0, 2, own, true)),
        (2, 1),
        "the next one cuts"
    );
    assert_eq!(
        both(
            skin(0, 1, StageImage::Skin, false),
            skin(0, 2, StageImage::Skin, false)
        ),
        (2, 2),
        "no alpha test reads no stage or image"
    );
}

/// `keep` is by the model's surfaces, and an empty one uploads no
/// surface, so the filter reads each uploaded surface's `src`.
#[test]
fn a_hidden_surface_is_picked_by_its_source_index() {
    let surfs: Vec<VmSurface> = [0, 2, 3, 5]
        .into_iter()
        .map(|src| VmSurface {
            src,
            ..vm_surface(0, 3, 0, 0)
        })
        .collect();
    assert_eq!(kept_surfaces(&surfs, &[]), [0, 1, 2, 3]);
    assert_eq!(kept_surfaces(&surfs, &[true, true, false, true]), [0, 2, 3]);
    assert_eq!(kept_surfaces(&surfs, &[false, false, true, false]), [1, 3]);
    assert!(kept_surfaces(&surfs, &[false; 6]).is_empty());
}

#[test]
fn image_numbers_follow_first_load_and_ignore_case_and_extension() {
    let mut n = ImageNumbers::default();
    assert_eq!(n.number("$white"), 1);
    assert_eq!(n.number("textures/a/Wall.tga"), 2);
    assert_eq!(n.number("textures/a/wall"), 2);
    assert_eq!(n.number("textures/a/floor.jpg"), 3);
}

/// A model shader registers into the map's sorted list as
/// R_SortNewShader puts it (0x4fb790): one on an image the world loaded
/// (a lower number, no bundle 1) passes the world shaders of its sort
/// down to the first with a lower image, so it draws ahead of them on the
/// tie; a fresh image numbers after every world one and draws after the
/// world's shaders of its sort.
#[test]
fn a_model_shader_reusing_a_world_image_sorts_among_the_worlds() {
    use SortedItem::{Model, World};
    let mut images = ImageNumbers::default();
    let wall = images.number("textures/a/wall");
    let floor = images.number("textures/a/floor");
    let e = |sort, b0| SortEntry {
        sort,
        images: Some([b0, 0]),
    };
    let world = vec![
        e(SORT_OPAQUE, wall),
        e(SORT_OPAQUE, floor),
        e(SORT_BLEND, floor),
    ];
    let ranks = sorted_places(&world);
    assert_eq!(ranks, [0, 1, 2]);
    let mut list = ShaderList::new(world, images);
    let sh = |path: &str| {
        Material::from_shader(&vcod_common::shader::Shader {
            name: "skin".into(),
            stages: vec![vcod_common::shader::Stage {
                bundles: vec![vcod_common::shader::Bundle {
                    image: ImageRef::Path(path.into()),
                    ..crate::entity_material::implicit("x").stages[0].bundles[0].clone()
                }],
                ..crate::entity_material::implicit("x").stages[0].clone()
            }],
            ..Default::default()
        })
    };
    // a fresh skin: after the world; then one on the wall's image
    list.register(&sh("$texturename"), "skins/crate");
    list.register(&sh("textures/a/wall.tga"), "skins/unused");
    // the wall skin passes the wall too (same bundle 0, no bundle 1) and
    // leads; the crate follows the floor, the last opaque world shader
    assert_eq!(list.model_keys(), [(1, AFTER_THE_WORLD), (0, 0)]);
    let world_keys = [(SORT_OPAQUE, 0), (SORT_OPAQUE, 1), (SORT_BLEND, 2)];
    let models = [(SORT_OPAQUE, 0), (SORT_OPAQUE, AFTER_THE_WORLD)];
    assert_eq!(
        merge_by_place(&world_keys, &[], &models, &[]),
        [Model(0), World(0), World(1), Model(1), World(2)]
    );
    // without anchors the merge is the old one: the world first on a tie
    assert_eq!(
        merge_by_place(&world_keys, &[], &[(SORT_OPAQUE, AFTER_THE_WORLD)], &[]),
        merge_by_sort(
            &[SORT_OPAQUE, SORT_OPAQUE, SORT_BLEND],
            &[],
            &[SORT_OPAQUE],
            &[]
        ),
    );
}

/// The stock world types (pak4 `shadertypes/world/`): wood's gloss
/// alpha is read by nothing, foliage and the masked types cut, a decal
/// blends.
#[test]
fn a_world_type_draws_opaque_without_an_alpha_test_or_a_first_blend() {
    let wood = "{\n\tsurfaceparm wood\n\t{\n\t\tmap $texturename\n\t\trgbGen exactVertex\n\t}\n\t{\n\t\tmap $lightmap\n\t\tblendFunc filter\n\t}\n}\n";
    let foliage = "{\n\tsurfaceparm foliage\n\tsurfaceparm nomarks\n\t//cull disable\n\t{\n\t\tmap $texturename\n\t\trgbGen exactVertex\n\t\talphaFunc GE128\n\t\tdepthWrite\n\tnextbundle\n\t\tmap $lightmap\n\t}\n}\n";
    let decal = "{\n\tsurfaceparm nonsolid\n\tpolygonOffset\n\t{\n\t\tmap clamp $texturename\n\t\trgbGen exactVertex\n\t\tblendFunc blend\n\tnextbundle\n\t\tmap $lightmap\n\t}\n}\n";
    assert!(stype_draws_opaque(wood));
    assert!(!stype_draws_opaque(foliage));
    assert!(!stype_draws_opaque(decal));
    assert!(!stype_draws_opaque(""));
}

/// A script-less world surface whose type blends draws its template, the
/// image bound and the lightmap in bundle 1; opaque and alpha-tested types,
/// decals and scripted names stay where they were.
#[test]
fn a_blended_world_type_draws_its_template() {
    use vcod_common::mapworld::Material as BspMaterial;
    use vcod_common::material::Cull;
    let cloth = "{\n\tsurfaceparm cloth\n\tsurfaceparm trans\n\tcull disable\n\t{\n\t\tmap $texturename\n\t\trgbGen exactVertex\n\t\tblendfunc blend\n\tnextbundle\n\t\tmap $lightmap\n\t}\n}\n";
    let glass = "{\n\tsurfaceparm glass\n\tsurfaceparm trans\n\tsort innerBlend\n\t{\n\t\tmap $texturename\n\t\trgbGen exactVertex\n\t\tblendfunc blend\n\tnextbundle\n\t\tmap $lightmap\n\t}\n}\n";
    let wood = "{\n\t{\n\t\tmap $texturename\n\t\trgbGen exactVertex\n\t}\n\t{\n\t\tmap $lightmap\n\t\tblendFunc filter\n\t}\n}\n";
    let decal = "{\n\tpolygonOffset\n\t{\n\t\tmap $texturename\n\t\tblendFunc blend\n\t}\n}\n";
    let mut fs = Pk3Fs::empty();
    for (kind, text) in [
        ("cloth_blend", cloth),
        ("glass_blend_in", glass),
        ("wood", wood),
        ("decal", decal),
    ] {
        fs.overlay(
            &format!("shadertypes/world/{kind}.stype"),
            text.as_bytes().to_vec(),
        );
    }
    let names = [
        "textures/austria/transparents/cloth_blend@austriaintwindow",
        "textures/austria/transparents/cloth_blend@austriaintwindow",
        "textures/ukraine/windows/glass_blend_in@sm_ind_win2",
        "textures/austria/doors/wood@chateau_exteriordoor",
        "textures/decals/decal@stone_cracked1",
        "textures/scripted/cloth_blend@curtain",
    ];
    let bsp = MapWorld {
        materials: names
            .iter()
            .map(|n| BspMaterial {
                name: n.to_string(),
                surface_flags: 0,
                content_flags: 0,
            })
            .collect(),
        ..Default::default()
    };
    let lib = MaterialLib::from_materials(
        [(
            Material::base("textures/scripted/cloth_blend@curtain"),
            None,
        )],
        0,
    );
    let got = blended_world_types(&fs, &bsp, &lib);
    let got: Vec<&str> = got.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(got, [names[0], names[2]]);
    let m = &blended_world_types(&fs, &bsp, &lib)[0];
    assert_eq!(m.cull, Cull::None);
    assert!(m.sort > SORT_OPAQUE);
    let st = &m.stages[0];
    assert!(st.blend.is_some());
    assert!(matches!(&st.bundles[0].image, ImageRef::Path(p) if p == names[0]));
    assert_eq!(st.bundles[1].image, ImageRef::Lightmap);
    let glass = &blended_world_types(&fs, &bsp, &lib)[1];
    assert_eq!(glass.sort, 13.0);
    assert_eq!(glass.cull, Cull::Back);
}

/// mp_chateau's glazed doors: the image's alpha masks the panes, and the
/// wood type draws it opaque, so nothing of the door may cut.
#[test]
fn chateaus_door_draws_opaque() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let name = "textures/austria/doors/wood@chateau_exteriordoor";
    let mut img = assets::load_material_image(&fs, &ShaderLib::load(&fs), name);
    assert!(assets::has_cutout_alpha(&img));
    assert!(world_type_draws_opaque(&fs, name));
    assets::force_opaque(&mut img);
    assert!(!assets::has_cutout_alpha(&img));
    assert!(!world_type_draws_opaque(
        &fs,
        "textures/austria/background/foliage_clamp@truck_single"
    ));
    // its curtained windows blend, their image found through the template
    let window = "textures/austria/transparents/cloth_blend@austriaintwindow";
    let bsp = MapWorld {
        materials: vec![vcod_common::mapworld::Material {
            name: window.into(),
            surface_flags: 0,
            content_flags: 0,
        }],
        ..Default::default()
    };
    let lib = ShaderLib::load(&fs).materials();
    let [m] = &blended_world_types(&fs, &bsp, &lib)[..] else {
        panic!("one blended window material");
    };
    assert!(m.stages[0].blend.is_some());
    assert!(assets::resolve_bundle_image(&fs, window).is_some());
}

/// `foliage_masked` and `foliage_detail` cut `alphaFunc LT128`: retail
/// keeps the texels under 0.5 (0x4d58ab), the leaves of a card whose fill
/// stores 255. The prop path flips such a skin so `fs_prop` keeps them,
/// whatever the image's name.
#[test]
fn an_lt128_prop_skin_keeps_the_texels_under_half() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    for skin in [
        "foliage_masked@birchft.tga",
        "foliage_masked@treeshdw_oakfrnt.tga",
        "foliage_detail@grassblades#0.dds",
    ] {
        assert!(
            matches!(prop_skin_draw(&fs, skin), PropSkinDraw::Cut { flip: true }),
            "{skin}"
        );
    }
    let img = assets::load_skin_image(&fs, "foliage_masked@treeshdw_oakfrnt.tga");
    let alpha = |img: &Image, x: usize, y: usize| {
        let ImageData::Rgba8(px) = &img.data else {
            panic!("the tga decodes to rgba")
        };
        px[(y * img.width as usize + x) * 4 + 3]
    };
    // the card's corner is fill, its middle a leaf, as the file stores them
    assert_eq!((alpha(&img, 0, 0), alpha(&img, 47, 64)), (255, 0));
    let (mut flipped, mut levels) = (img.clone(), vec![vec![9, 9, 9, 200]]);
    flip_alpha(&mut flipped, &mut levels);
    assert_eq!((alpha(&flipped, 0, 0), alpha(&flipped, 47, 64)), (0, 255));
    assert_eq!(levels, [vec![9, 9, 9, 55]]);
    assert!(matches!(
        prop_skin_draw(&fs, "metal_masked@boucher_sign.tga"),
        PropSkinDraw::Cut { flip: false }
    ));
}

/// A prop skin draws one-sided unless its template says `cull none`,
/// as UO's `*_cullnone` types do.
#[test]
fn a_prop_skin_is_two_sided_only_by_its_template() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    assert!(!prop_skin_two_sided(&fs, "metal_masked@fordsteer.dds"));
    assert!(!prop_skin_two_sided(&fs, "kwagon.tga"));
    let cullnone = fs.list_prefix("skins/foliage_masked_cullnone@");
    if let Some(skin) = cullnone.first() {
        assert!(prop_skin_two_sided(&fs, &skin["skins/".len()..]), "{skin}");
    }
}

/// mp_chateau's staff car: `metal_env@staffcar.tga` keeps its
/// reflectivity in alpha, which `fs_prop`'s cut read as a mask and so
/// dropped the body. Its template blends the skin over the
/// environment map, so it goes through the stages with the skin bound.
#[test]
fn a_prop_skin_draws_as_its_template_says() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let skin = "metal_env@staffcar.tga";
    assert!(assets::has_cutout_alpha(&assets::load_skin_image(
        &fs, skin
    )));
    let PropSkinDraw::Stages(sh) = prop_skin_draw(&fs, skin) else {
        panic!("metal_env takes the stage path");
    };
    assert_eq!(sh.stages.len(), 2);
    assert!(matches!(
        &sh.stages[1].bundles[0].image,
        ImageRef::Path(p) if p == "skins/metal_env@staffcar.tga"
    ));
    assert!(matches!(
        prop_skin_draw(&fs, "glass_blend_in@mercedeswindow.dds"),
        PropSkinDraw::Stages(_)
    ));
    assert!(matches!(
        prop_skin_draw(&fs, "metal_masked@fordsteer.dds"),
        PropSkinDraw::Cut { flip: false }
    ));
    assert!(matches!(
        prop_skin_draw(&fs, "metal@staffcartread.dds"),
        PropSkinDraw::Opaque
    ));
    assert!(matches!(
        prop_skin_draw(&fs, "kwagon.tga"),
        PropSkinDraw::Opaque
    ));
    // a typed skin without its template draws retail's default shader
    assert!(matches!(
        prop_skin_draw(&fs, "no_such_type@staffcar.tga"),
        PropSkinDraw::Stages(sh) if sh.name == "<default>"
    ));
}

#[test]
fn world_draws_follow_the_sorted_list_with_a_shaders_stages_together() {
    let call = |pass| DrawCall {
        bind_group: 0,
        pass,
    };
    // batch 0: implicit opaque; 1: an opaque base with an additive glow
    // stage; 2: an alphaFunc cutout scripted `sort blend`; 3: a plain
    // opaque scripted shader whose texture loaded before batch 0's
    let calls = [
        call(Pass::Opaque),
        call(Pass::Stage),
        call(Pass::Stage),
        call(Pass::Stage),
    ];
    let stages = vec![vec![], vec![0, 1], vec![2], vec![3]];
    let keys = [
        (SORT_OPAQUE, 1),
        (SORT_OPAQUE, 2),
        (SORT_BLEND, 3),
        (SORT_OPAQUE, 0),
    ];
    let draws: Vec<DrawRange> = (0..4)
        .map(|batch| DrawRange {
            batch,
            first: 0,
            count: 3,
        })
        .collect();
    let mut out = Vec::new();
    order_draws(&keys, &calls, &stages, &draws, &mut out);
    let got: Vec<_> = out
        .iter()
        .map(|fd| match fd.kind {
            DrawRef::Legacy(_) => (fd.src, None, fd.sort),
            DrawRef::Stage(sb) => (fd.src, Some(sb), fd.sort),
        })
        .collect();
    assert_eq!(
        got,
        [
            (3, Some(3), SORT_OPAQUE),
            (0, None, SORT_OPAQUE),
            // the glow stage right after its base, at the shader's sort
            (1, Some(0), SORT_OPAQUE),
            (1, Some(1), SORT_OPAQUE),
            // the cutout at its own sort, after an entity of sort 5
            (2, Some(2), SORT_BLEND),
        ]
    );
    let world: Vec<f32> = out.iter().map(|fd| fd.sort).collect();
    let items = merge_by_sort(&world, &[], &[SORT_OPAQUE, SORT_BLEND], &[]);
    use SortedItem::{Model, World};
    assert_eq!(
        items,
        [
            World(0),
            World(1),
            World(2),
            World(3),
            Model(0),
            World(4),
            Model(1)
        ]
    );
}

#[test]
fn entity_draws_sort_by_material_sort_then_load_order_then_entity() {
    let skin = |sort, order| EntSkin {
        stages: Vec::new(),
        lit: true,
        sort,
        order: std::cell::Cell::new(order),
        anchor: std::cell::Cell::new(AFTER_THE_WORLD),
        cookie_caster: false,
        sun_caster: false,
        sun_cut: None,
        sprite: None,
    };
    let (blend, opaque_late, opaque_early) = (skin(15.0, 0), skin(5.0, 2), skin(5.0, 1));
    let surfs = [
        (0, 0, &blend),
        (0, 1, &opaque_late),
        (1, 0, &opaque_early),
        (2, 0, &opaque_late),
    ];
    let got: Vec<_> = sorted_ent_draws(surfs.into_iter(), std::iter::empty())
        .iter()
        .map(|d| (d.inst, d.surf))
        .collect();
    assert_eq!(got, [(1, 0), (0, 1), (2, 0), (0, 0)]);
}

#[test]
fn the_gun_interleaves_with_the_world_and_entities_by_material() {
    let skin = |sort, order| EntSkin {
        stages: Vec::new(),
        lit: true,
        sort,
        order: std::cell::Cell::new(order),
        anchor: std::cell::Cell::new(AFTER_THE_WORLD),
        cookie_caster: false,
        sun_caster: false,
        sun_cut: None,
        sprite: None,
    };
    let (flesh, rifle, glass, smoke) = (
        skin(SORT_OPAQUE, 0),
        skin(SORT_OPAQUE, 1),
        skin(SORT_BLEND, 2),
        skin(16.0, 3),
    );
    // a player in the rifle's material and a blend2 smoke card
    let ents = [(0, 0, &flesh), (0, 1, &rifle), (1, 0, &smoke)];
    // the gun: hands, the same rifle material, a blended scope lens
    let gun = [(0, 0, &glass), (0, 1, &rifle), (1, 0, &flesh)];
    let draws = sorted_ent_draws(ents.into_iter(), gun.into_iter());
    let got: Vec<_> = draws.iter().map(|d| (d.gun, d.inst, d.surf)).collect();
    assert_eq!(
        got,
        [
            // one material: the entities, then the gun (a later number)
            (false, 0, 0),
            (true, 1, 0),
            (false, 0, 1),
            (true, 0, 1),
            (true, 0, 0),
            (false, 1, 0),
        ]
    );

    // World ocean and opaque, then the models of sort 5, then an
    // opaque-class see-through cutout. The gun's lens (blend) draws
    // before a world blend2 and the smoke (blend2), not after every
    // world translucent.
    use SortedItem::{Model, World};
    let world = [3.0, SORT_OPAQUE, SORT_OPAQUE, 7.0, SORT_BLEND, 16.0];
    let sorts: Vec<f32> = draws.iter().map(|d| d.sort).collect();
    let items = merge_by_sort(&world, &[], &sorts, &[]);
    assert_eq!(
        items,
        [
            World(0),
            World(1),
            World(2),
            Model(0),
            Model(1),
            Model(2),
            Model(3),
            World(3),
            World(4),
            Model(4),
            World(5),
            Model(5)
        ]
    );
}

/// The kept sort gives what a fresh sort of every instance's draws gives,
/// frame after frame, while the leading instances hold, one changes model,
/// the list grows and shrinks.
#[test]
fn kept_entity_sort_matches_a_fresh_sort() {
    let skin = |sort, order| {
        Rc::new(EntSkin {
            stages: Vec::new(),
            lit: true,
            sort,
            order: std::cell::Cell::new(order),
            anchor: std::cell::Cell::new(AFTER_THE_WORLD),
            cookie_caster: false,
            sun_caster: false,
            sun_cut: None,
            sprite: None,
        })
    };
    let (a, b, c, d) = (
        skin(SORT_OPAQUE, 0),
        skin(SORT_OPAQUE, 1),
        skin(SORT_BLEND, 2),
        skin(SORT_OPAQUE, 3),
    );
    // per model, its surfaces' skins
    let models: Vec<Vec<Rc<EntSkin>>> = vec![
        vec![a.clone(), c.clone()],
        vec![b.clone()],
        vec![c.clone(), a.clone(), d.clone()],
        vec![d, b, c, a],
    ];
    let fresh = |list: &[usize]| -> Vec<(u32, u32)> {
        sorted_ent_draws(
            list.iter().enumerate().flat_map(|(i, &m)| {
                models[m]
                    .iter()
                    .enumerate()
                    .map(move |(j, sk)| (i as u32, j as u32, &**sk))
            }),
            std::iter::empty(),
        )
        .iter()
        .map(|e| (e.inst, e.surf))
        .collect()
    };
    let frames: [&[usize]; 7] = [
        &[0, 1, 2, 3, 0, 1],
        &[0, 1, 2, 3, 0, 1],
        &[0, 1, 3, 3, 0, 1],
        &[0, 1, 3, 3, 0, 1, 2, 2],
        &[0, 1, 3],
        &[],
        &[2, 0],
    ];
    let mut kept = EntSorted::default();
    for (f, list) in frames.iter().enumerate() {
        kept.update_by(list.iter().copied(), |m| &models[m]);
        let got: Vec<_> = kept.draws.iter().map(|e| (e.inst, e.surf)).collect();
        assert_eq!(got, fresh(list), "frame {f}");
    }
}

/// Two sorted lists merge as a stable sort of the first then the second.
#[test]
fn merged_draws_put_the_first_list_first_on_a_tie() {
    let draw = |inst, sort, gun| EntDraw {
        inst,
        surf: 0,
        sort,
        order: 0,
        anchor: AFTER_THE_WORLD,
        gun,
    };
    let a = [
        draw(0, 1.0, false),
        draw(1, 5.0, false),
        draw(2, 5.0, false),
    ];
    let b = [draw(9, 5.0, false), draw(8, 3.0, false)];
    let got: Vec<u32> = merge_draws(a, [b[1], b[0]])
        .iter()
        .map(|e| e.inst)
        .collect();
    assert_eq!(got, [0, 8, 1, 2, 9]);
    let gun = [draw(7, 1.0, true)];
    let got: Vec<u32> = merge_draws(a, gun).iter().map(|e| e.inst).collect();
    assert_eq!(got, [0, 7, 1, 2]);
}

/// The SSAO split follows the last draw of any list sorting up to
/// decal, past an opaque effect, a mark run and a decal model, before every blend.
#[test]
fn ssao_splits_after_the_last_opaque_or_decal_draw() {
    let world = [SORT_OPAQUE, SORT_DECAL, SORT_BLEND];
    let models = [SORT_OPAQUE, SORT_DECAL, SORT_ADDITIVE];
    let fx = [SORT_OPAQUE, SORT_BLEND];
    let marks = [SORT_DECAL];
    let items = merge_by_sort(&world, &marks, &models, &fx);
    // world 0, model 0, fx 0, world 1, mark 0, model 1 | world 2, fx 1, model 2
    assert_eq!(ssao_split(&items, &world, &marks, &models, &fx), 6);
    assert_eq!(ssao_split(&[], &[], &[], &[], &[]), 0);
    let blends = [SORT_BLEND];
    let only = merge_by_sort(&blends, &[], &[], &[]);
    assert_eq!(ssao_split(&only, &blends, &[], &[], &[]), 0);
}

#[test]
fn a_model_handle_from_an_unloaded_map_indexes_nothing() {
    let h = ModelHandle::first_map(2);
    assert_eq!(h.live(0, 5), Some(2));
    // the next map's table, after one unload_world, already has 5 handles
    assert_eq!(h.live(1, 5), None);
    assert_eq!(h.live(0, 2), None);
}

/// `glPolygonOffset` per form (CoDMP.exe 0x4d5991..0x4d5a05 at
/// `r_offsetfactor` -1, `r_offsetunits` -2; events doc 9.5): a world stage
/// of a `polygonOffset2` shader draws at the doubled pair, not the single.
#[test]
fn each_polygon_offset_form_biases_as_retail() {
    let pair = |f| {
        let b = depth_bias(f);
        (b.slope_scale, b.constant)
    };
    assert_eq!(pair(PolygonOffset::Single), (-1.0, -2));
    assert_eq!(pair(PolygonOffset::Double), (-2.0, -4));
    assert_eq!(pair(PolygonOffset::Const), (0.0, -2));
    let sh = Material::from_shader(&vcod_common::shader::parse_shader(
        "decal2",
        &[
            "polygonOffset2",
            "{",
            "map",
            "a.tga",
            "blendFunc",
            "blend",
            "}",
        ],
        &mut vcod_common::shader::WarnSet::new(),
    ));
    let (_, _, bias) = stage_draw_facts(&sh, 0).unwrap();
    assert!(bias);
    assert_eq!(sh.depth_bias, Some(PolygonOffset::Double));
}

/// A stage batch with no bind groups, lit through `material` and
/// `lighting` when given.
fn lit_batch(lit: Option<(u32, u32)>) -> StageBatch {
    StageBatch {
        slot: 0,
        variant: StageVariant::Opaque,
        two_sided: false,
        bias: false,
        form: PolygonOffset::Single,
        groups: None,
        cod2: lit.map(|(material, lightmap)| cod2::LitBind {
            material,
            lightmap,
            entry: cod2::LitEntry::Main,
            water: false,
            offset: None,
        }),
        fx: cod4_worldfx::WorldFx::None,
    }
}

#[test]
fn only_a_cut_or_fx_lit_stage_keeps_its_groups() {
    use cod4_worldfx::WorldFx::{Feather, None as NoFx};
    let lit = Some(LitWay::Lit);
    // (way, fx, the batch's first depth stage and its cut, stage batch,
    // deformed): draws through the tables alone
    let cases = [
        ((lit, NoFx, Some((0, false)), 0, false), true),
        // the stage after an alpha-tested first depth stage
        ((lit, NoFx, Some((0, true)), 1, false), true),
        // `vc_shadows` cuts through an alpha-tested or deformed first stage
        ((lit, NoFx, Some((0, true)), 0, false), false),
        ((lit, NoFx, Some((0, false)), 0, true), false),
        ((lit, Feather, None, 0, false), false),
        // CoD2's water binds its own groups
        ((Some(LitWay::Water), NoFx, None, 0, false), true),
        ((None, NoFx, None, 0, false), false),
    ];
    for ((way, fx, first, sb, deformed), alone) in cases {
        let got = reads_tables_alone(way, fx, first, sb, deformed);
        assert_eq!(got, alone, "{way:?} {fx:?} {first:?} {sb} {deformed}");
    }
}

/// The load drops a stage batch's groups exactly when no reader binds
/// them: [`reads_tables_alone`] against [`groups_wanted`] over every lit
/// way, fx, first depth stage and deform, as `load_world` builds them.
#[test]
fn a_batch_goes_without_groups_only_when_nothing_binds_them() {
    use cod4_worldfx::WorldFx::{Distort, Feather, None as NoFx};
    let ways = [
        None,
        Some(LitWay::Water),
        Some(LitWay::Cod4Water),
        Some(LitWay::Cod4Model),
        Some(LitWay::Lit),
    ];
    let firsts = [None, Some((0, false)), Some((0, true)), Some((1, true))];
    for lit_world in [false, true] {
        for way in ways.into_iter().filter(|w| lit_world || w.is_none()) {
            for fx in [NoFx, Feather, Distort] {
                for first in firsts {
                    for deformed in [false, true] {
                        // batch 0 under test; batch 1 a later stage of its batch
                        let mut sb = lit_batch(way.map(|_| (0, 0)));
                        sb.fx = fx;
                        if let Some(bind) = &mut sb.cod2 {
                            bind.water = way == Some(LitWay::Water);
                        }
                        let batches = [sb, lit_batch(None)];
                        let casts = [stage_cast(first, deformed)];
                        let want = groups_wanted(&batches, &casts, lit_world)[0];
                        let alone = reads_tables_alone(way, fx, first, 0, deformed);
                        assert_eq!(
                            alone, !want,
                            "lit world {lit_world}, {way:?} {fx:?} {first:?} deformed {deformed}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn submodel_records_copy_their_batches() {
    let batches: Vec<StageBatch> = (0..8).map(|b| lit_batch(Some((b, 100 + b)))).collect();
    let (records, first) = submodel_records(&batches, &[(1, 3..5), (2, 7..8)]);
    let rec = |b: u32, transform| tables::WorldRecord {
        material: b,
        lighting: 100 + b,
        transform,
        _pad: 0,
    };
    assert_eq!(records, [rec(3, 1), rec(4, 1), rec(7, 2)]);
    let base = batches.len() as u32;
    assert_eq!(first, [base, base + 2]);
}

/// Every static row of mp_toujane's world records draws at the identity,
/// and a lit batch's row names its material and lighting.
#[test]
fn static_world_records_use_the_identity() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    vcod_cod2::model::register();
    let data = fs.read("maps/mp/mp_toujane.d3dbsp").expect("mp_toujane");
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    let Some((mut r, _errors)) = Renderer::headless(&fs, false, 1) else {
        return;
    };
    r.load_world(&bsp, &fs).unwrap();
    let world = r.world.as_ref().unwrap();
    let rows = r.tables.world_records.rows();
    assert!(rows.len() >= world.stage_batches.len());
    let mut lit = 0;
    for (sb, row) in world.stage_batches.iter().zip(rows) {
        assert_eq!(row.transform, 0);
        if let Some(b) = sb.cod2.filter(|b| !b.water) {
            assert_eq!((row.material, row.lighting), (b.material, b.lightmap));
            lit += 1;
        }
    }
    assert!(lit > 0);
}

/// An own texture asked for after its image went straight into its bucket
/// layer holds that layer once [`BundleViews::fill_from_layers`] ran: two
/// RGBA images of one shape (two layers of one bucket) and a BC1 image,
/// read back at mip 0 and the last mip.
#[test]
fn an_own_texture_fills_from_its_layer() {
    let Some((device, queue)) = headless::test_device() else {
        return;
    };
    // 8x8 32-bit TGA, top-left origin, BGRA texels off `seed`
    let tga = |seed: u8| {
        let mut d = vec![0u8; 18];
        d[2] = 2;
        d[12..14].copy_from_slice(&8u16.to_le_bytes());
        d[14..16].copy_from_slice(&8u16.to_le_bytes());
        d[16] = 32;
        d[17] = 0x28;
        d.extend((0..8 * 8 * 4).map(|i| seed.wrapping_add((i * 7) as u8)));
        d
    };
    // 16x16 DXT1 with three mips: 16, 4 and 1 blocks
    let mut dds = vec![0u8; 128];
    dds[0..4].copy_from_slice(b"DDS ");
    dds[12..16].copy_from_slice(&16u32.to_le_bytes());
    dds[16..20].copy_from_slice(&16u32.to_le_bytes());
    dds[28..32].copy_from_slice(&3u32.to_le_bytes());
    dds[80..84].copy_from_slice(&0x4u32.to_le_bytes());
    dds[84..88].copy_from_slice(b"DXT1");
    dds.extend((0..(16 + 4 + 1) * 8).map(|i| (i * 13 + 5) as u8));
    let mut fs = Pk3Fs::empty();
    fs.overlay("textures/fill/a.tga", tga(1));
    fs.overlay("textures/fill/b.tga", tga(90));
    fs.overlay("textures/fill/c.dds", dds);
    let paths = [
        "textures/fill/a.tga",
        "textures/fill/b.tga",
        "textures/fill/c.dds",
    ];
    let mut tables = tables::Tables::new(&device, &queue);
    let mut views = BundleViews {
        views: HashMap::new(),
        table: None,
        store: Default::default(),
        prefetched: None,
    };
    let rule = ImageRule::FULL;
    let placed: Vec<_> = paths
        .iter()
        .map(|p| {
            bundle_layer(
                &mut tables.images,
                (&device, &queue),
                &fs,
                &mut views,
                p,
                rule,
            )
        })
        .collect();
    let own: Vec<_> = paths
        .iter()
        .map(|p| upload_bundle_view(&device, &queue, &fs, &mut views, p, rule))
        .collect();
    views.fill_from_layers(&tables.images, (&device, &queue));
    assert_eq!(placed[0].0.bucket(), placed[1].0.bucket());
    assert_ne!(placed[0].0.layer(), placed[1].0.layer());
    assert!(matches!(
        placed[2].1.format,
        wgpu::TextureFormat::Bc1RgbaUnorm
    ));
    // mip `mip` of array layer `layer` of `t`, row by row
    let read = |t: &wgpu::Texture, layer: u32, mip: u32| {
        let (bw, bh) = t.format().block_dimensions();
        let block = u64::from(t.format().block_copy_size(None).unwrap());
        let (w, h) = ((t.width() >> mip).max(bw), (t.height() >> mip).max(bh));
        let row = u64::from(w / bw) * block;
        let rows = h / bh;
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * u64::from(rows),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: t,
                mip_level: mip,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(rows),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = slice.get_mapped_range().unwrap();
        (0..rows as usize)
            .flat_map(|r| data[r * 256..r * 256 + row as usize].to_vec())
            .collect::<Vec<u8>>()
    };
    let mut tops = Vec::new();
    for ((path, (h, shape)), view) in paths.iter().zip(&placed).zip(&own) {
        let t = view.texture();
        assert_eq!(
            (t.format(), t.width(), t.height(), t.mip_level_count()),
            (shape.format, shape.width, shape.height, shape.mips),
            "{path}"
        );
        assert!(shape.mips > 1, "{path} has a mip chain");
        for mip in [0, shape.mips - 1] {
            let got = read(t, 0, mip);
            assert!(got.iter().any(|&b| b != 0), "{path} mip {mip} is filled");
            let want = read(tables.images.texture(*h), h.layer(), mip);
            assert_eq!(got, want, "{path} mip {mip}");
        }
        tops.push(read(t, 0, 0));
    }
    assert_ne!(tops[0], tops[1], "each own texture takes its own layer");
}

mod uo {
    use super::*;

    /// UO's health back is `hud@health.dds` in pakuo00; 1.1's pak5
    /// `hud@health.tga`, the name hud.menu gives, is a white disc.
    #[test]
    fn uo_health_back_is_the_uo_dds() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        assert_eq!(
            hud_texture_path("gfx/hud/hud@health.tga", &HashMap::new(), &fs),
            HudTex::Path("gfx/hud/hud@health.dds".to_string())
        );
    }

    /// UO's `nofog` fx materials (`scripts/flamethrower.shader`,
    /// `fxshaders/smoke.shader`) draw unfogged, each on its own blend; the
    /// impacts draw their base stages, not the `perLight` overlay
    /// (`fxshaders/impact.shader`).
    #[test]
    fn uo_fx_materials_draw_their_base_stages_on_their_blends() {
        let Some(fs) = vcod_common::testing::uo_fs() else {
            return;
        };
        let lib = ShaderLib::load(&fs).materials();
        let alpha = (FxBlend::Alpha, 0);
        for (name, want) in [
            ("flamethrowerFire12", vec![(FxBlend::Screen, FX_VERT_NOFOG)]),
            ("flameSmoke1", vec![(FxBlend::Alpha, FX_VERT_NOFOG)]),
            ("smoke/smk_t_fire_a", vec![(FxBlend::Add, FX_VERT_NOFOG)]),
            ("impact/bullet_dirt_a", vec![alpha]),
            ("impact/bullet_sand_a", vec![alpha]),
            ("impact/bullet_fabric_a", vec![alpha, (FxBlend::Add, 0)]),
        ] {
            let sh = lib.get(name);
            assert!(sh.is_some(), "{name} has no script");
            let got: Vec<(FxBlend, u32)> = fx_stage_draws(sh, name, 0.0)
                .iter()
                .map(|d| (d.blend, d.flags & !(FX_VERT_CLAMP_S | FX_VERT_CLAMP_T)))
                .collect();
            assert_eq!(got, want, "{name}");
        }
        // rgbgen identity: white and opaque whatever the sprite's fade
        let sand = lib.get("impact/bullet_sand_a").unwrap();
        assert_eq!(
            fx_stage_rgba(Some(&sand.stages[0]), [0.5, 0.5, 0.5, 0.2], 0.5, 0.0),
            [1.0; 4]
        );
    }
}
