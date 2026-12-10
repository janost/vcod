// The tables group (`@group(1)`): the image buckets, the reflection probes,
// the plain textures and the storage tables of records. The Rust side is
// renderer/tables.rs, which owns the layout and the record structs; each
// struct here mirrors one `#[repr(C)]` record byte for byte
// (`wgsl_records_match_rust_sizes`). Assembled after `prelude.wgsl` by
// `table_shader`.

// renderer::cod2::SunUniform: lightPosition0, lightColor0, lightSpecular0,
// then a CoD4 static model's spot or omni light in the sun's place
struct Sun {
    // xyz unit vector toward the sun
    dir: vec4<f32>,
    color: vec4<f32>,
    specular: vec4<f32>,
    // lightPosition: origin, one over the radius
    src_pos: vec4<f32>,
    // colour; w 0 the sun lights, 1 an omni light, 2 a spot
    src_col: vec4<f32>,
    // lightSpotDir, w the attenuation row's length
    src_dir: vec4<f32>,
    // lightSpotFactors: scale, bias, exponent
    src_factors: vec4<f32>,
    atten: array<vec4<f32>, 32>,
};

// The stage's `renderer::StageParams`; only the fields read in WGSL are
// named.
struct StageParams {
    uv0: mat3x2<f32>,
    uv1: mat3x2<f32>,
    turb01: vec4<f32>,
    // rgbGen colour and alphaGen value
    tint: vec4<f32>,
    flags: u32,
    // bundle 0's lone scroll (s, t per second) or rotate (degrees per
    // second), for an instance whose material clock runs its own time
    rate_s: f32,
    rate_t: f32,
    rate_rot: f32,
    // tcGen vector axes and the sky's eye offset, unread here
    skip: array<vec4<f32>, 5>,
    // the deform records and their kinds (deform.wgsl)
    deform: array<vec4<f32>, 3>,
    deform_kinds: vec4<u32>,
    // the falloff and the CoD4 world fx, unread here
    tail: array<vec4<f32>, 3>,
    // the deforms' clock terms (deform.wgsl)
    deform_ext: array<vec4<f32>, 3>,
};

// renderer::cod2::MaterialUniform
struct Cod2Material {
    // xy the material's detailScale
    detail_scale: vec4<f32>,
    // x: M_* switches; y: alpha test (AT_*); z: sample_image clamp flags of
    // the colour, normal and specular maps; w: the maps with mipmaps (MIP_*)
    flags: vec4<u32>,
    // a CoD4 set's envMapParms: fresnel min, max, exponent; sun specular
    // scale
    env: vec4<f32>,
    // a CoD4 water set's waterColor
    water: vec4<f32>,
};

// renderer::tables::MaterialRecord
struct MaterialRecord {
    uniform: Cod2Material,
    // image handles: colour, normal, specular, detail
    images: vec4<u32>,
};

// renderer::tables::LightingRecord
struct LightingRecord {
    // the lightmap page image handles
    pages: vec4<u32>,
    // index into `probes`
    probe: u32,
    // index into `lights`
    light: u32,
    // 1 when the model volume lights the surface
    volume: u32,
    _pad: u32,
};

// renderer::tables::WorldRecord: a lit draw's source, found by
// `instance_index`
struct WorldRecord {
    material: u32,
    lighting: u32,
    // index into `transforms`
    transform: u32,
    _pad: u32,
};

// renderer::tables::StageRecord: an entity stage's params and the handles
// of its three maps
struct StageRecord {
    params: StageParams,
    maps: array<u32, 3>,
    _pad: u32,
};

// renderer::tables::EntRecord: one drawn instance of a stage
struct EntRecord {
    instance: u32,
    stage: u32,
    // the resolved image handle
    image: u32,
    _pad: u32,
};

// renderer::InstanceRaw
struct InstanceRaw {
    transform: mat4x4<f32>,
    bone_base: u32,
    // index into the frame's light sets
    light_set: u32,
    // seconds this instance's material clock runs ahead of the frame's
    time_offset: f32,
    _pad: u32,
};

// A handle (renderer::image_buckets::Handle) names a bucket in its high 16
// bits and a layer in its low 16.
@group(1) @binding(0) var images: binding_array<texture_2d_array<f32>, 1024>;
@group(1) @binding(1) var<storage, read> materials: array<MaterialRecord>;
@group(1) @binding(2) var<storage, read> lights: array<Sun>;
@group(1) @binding(3) var<storage, read> lighting: array<LightingRecord>;
@group(1) @binding(4) var<storage, read> world_records: array<WorldRecord>;
@group(1) @binding(5) var<storage, read> transforms: array<mat4x4<f32>>;
@group(1) @binding(6) var<storage, read> stages: array<StageRecord>;
@group(1) @binding(7) var<storage, read> ent_records: array<EntRecord>;
@group(1) @binding(8) var<storage, read> instances: array<InstanceRaw>;
@group(1) @binding(9) var probes: binding_array<texture_cube<f32>, 256>;
@group(1) @binding(10) var ent_probes: texture_cube_array<f32>;
@group(1) @binding(11) var grid_weights: texture_cube_array<f32>;
@group(1) @binding(12) var model_volume: texture_3d<f32>;
@group(1) @binding(13) var ent_volume: texture_3d<f32>;

// Samples image `h` at `uv` through `s`.
fn img(h: u32, s: sampler, uv: vec2<f32>) -> vec4<f32> {
    return textureSample(images[h >> 16u], s, uv, h & 0xffffu);
}

// Mip levels of the image's bucket.
fn img_levels(h: u32) -> u32 {
    return textureNumLevels(images[h >> 16u]);
}

// Image `h`'s size at its top level.
fn img_size(h: u32) -> vec2<u32> {
    return textureDimensions(images[h >> 16u]);
}

// The fixed images' handles the shaders name (renderer::image_buckets'
// `LIGHTMAP_WEIGHTS` and `SPECULARITY`): `$lightmapweights` and
// `$specularity`.
const IMG_LIGHTMAP_WEIGHTS: u32 = 65536u;
const IMG_SPECULARITY: u32 = 131072u;
