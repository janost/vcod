// A stage bound as group 3 (entity_material::EntityMaterials' params
// groups): its params as a uniform, then the maps cod2_model.wgsl reads,
// and cod2_model.wgsl's stage accessors over them. The view model
// (viewmodel.wgsl) draws through it, and cod2_light's test harness binds
// it; deform_stage.wgsl gives deform.wgsl's accessors.

// The stage's `renderer::StageParams`; only the fields read here are named.
struct StageParams {
    uv0: mat3x2<f32>,
    uv1: mat3x2<f32>,
    turb01: vec4<f32>,
    // rgbGen colour and alphaGen value
    tint: vec4<f32>,
    flags: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
    // tcGen vector axes and the sky's eye offset; [4].xy a CoD2 probe's
    // or a CoD4 reflex sight's `detailScale`
    skip: array<vec4<f32>, 5>,
    // the deform records and their kinds (deform.wgsl)
    deform: array<vec4<f32>, 3>,
    deform_kinds: vec4<u32>,
    // the falloff and the CoD4 world fx, unread here
    tail: array<vec4<f32>, 3>,
    // the deforms' clock terms (deform.wgsl)
    deform_ext: array<vec4<f32>, 3>,
};
@group(3) @binding(0) var<uniform> stage: StageParams;

// The normal, specular and detail maps, flat, black and grey where the
// material has none, and the code-built `$specularity`.
@group(3) @binding(1) var t_normal: texture_2d<f32>;
@group(3) @binding(2) var t_spec: texture_2d<f32>;
@group(3) @binding(3) var t_detail: texture_2d<f32>;
@group(3) @binding(4) var t_specularity: texture_2d<f32>;
// A CoD4 map's reflection probes, one cube per layer
// (entity_material::EntityMaterials::set_probes); an entity's set names
// its layer.
@group(3) @binding(5) var ent_probes: texture_cube_array<f32>;
// The frame's entity model lighting volume (entity_material::Cod4Volume).
@group(3) @binding(6) var ent_volume: texture_3d<f32>;
// `$lightgridweights0` and `1` (entity_material::grid_weight_cubes).
@group(3) @binding(7) var grid_weights: texture_cube_array<f32>;

fn stage_skip(i: u32) -> vec4<f32> {
    return stage.skip[i];
}

fn map_normal(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_image(t_normal, uv, flags);
}

fn map_spec(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_image(t_spec, uv, flags);
}

fn map_detail(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_image(t_detail, uv, flags);
}

fn specularity(uv: vec2<f32>) -> f32 {
    return textureSample(t_specularity, s_lin_clamp, uv).r;
}
