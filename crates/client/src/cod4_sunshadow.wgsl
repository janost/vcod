// CoD4's sun shadow map casters (crate::cod4_sunshadow): technique 3,
// `shadowmap_build.hlsl` and `shadowmap_build_sm3.hlsl`
// (docs/research/cod4-world.md 3.6). The pixel writes its depth plus
// `shadowmapPolygonOffset`'s constant and its slope part times the depth's
// summed screen derivatives; the atest variant first drops a texel under 128.
// World surfaces and static models through `vs_cast`, a cut run's first
// instance its colour map's image handle; entities skinned through
// `vs_cast_entity`, a draw's instances its records (tables.wgsl's
// `ent_records`). Assembled after the tables (cod4_sunshadow::cast_source).

struct Partition {
    view_proj: mat4x4<f32>,
    // shadowmapPolygonOffset in xy; z 0 stores clip z over w (the sun's),
    // else clip z times it (a spot's: crate::cod4_spotshadow); w half a
    // texel in clip units at w 1
    offset: vec4<f32>,
};
@group(0) @binding(0) var<uniform> part: Partition;
@group(0) @binding(1) var s_cut: sampler;

struct CastOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) z: f32,
    // an alpha-tested caster's colour map, an image handle
    @location(2) @interpolate(flat) image: u32,
};

fn cast_at(clip_in: vec4<f32>, uv: vec2<f32>, image: u32) -> CastOut {
    var out: CastOut;
    var clip = clip_in;
    out.z = select(clip.z / clip.w, clip.z * part.offset.z, part.offset.z > 0.0);
    // D3D9 puts texel i's centre at clip 2i / N - 1, half a texel left of
    // (and above) where wgpu's rasterizer does: shift, so the lookup meets
    // the texel centres retail drew.
    clip.x += clip.w * part.offset.w;
    clip.y -= clip.w * part.offset.w;
    out.clip = clip;
    out.uv = uv;
    out.image = image;
    return out;
}

@vertex
fn vs_cast(
    @builtin(instance_index) image: u32,
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
) -> CastOut {
    return cast_at(part.view_proj * vec4<f32>(pos, 1.0), uv, image);
}

// An entity surface, skinned as dynamic_model.wgsl does.
@group(2) @binding(0) var<storage, read> bones: array<mat4x4<f32>>;

@vertex
fn vs_cast_entity(
    @builtin(instance_index) r: u32,
    @location(0) pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) bi: vec4<u32>,
    @location(4) bw: vec4<f32>,
) -> CastOut {
    let rec = ent_records[r];
    let inst = instances[rec.instance];
    var p = vec4<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        p += bw[i] * (bones[inst.bone_base + bi[i]] * vec4<f32>(pos, 1.0));
    }
    return cast_at(part.view_proj * (inst.transform * p), uv, rec.image);
}

fn stored(z: f32) -> f32 {
    return z + part.offset.x + part.offset.y * (abs(dpdx(z)) + abs(dpdy(z)));
}

@fragment
fn fs_cast(in: CastOut) -> @builtin(frag_depth) f32 {
    return stored(in.z);
}

@fragment
fn fs_cast_cut(in: CastOut) -> @builtin(frag_depth) f32 {
    let a = img(in.image, s_cut, in.uv).a;
    let z = stored(in.z);
    if (a < 128.0 / 255.0) {
        discard;
    }
    return z;
}

// The sun's static casters. `stored` adds the polygon offset to the
// rasterized depth, so the depth written is never less than it, and the
// test may run before the shader (cod4-client-perf.md 47). Not the spot
// tiles: their z is not the rasterized depth.
@fragment @early_depth_test(greater_equal)
fn fs_cast_sun(in: CastOut) -> @builtin(frag_depth) f32 {
    return stored(in.z);
}

@fragment @early_depth_test(greater_equal)
fn fs_cast_sun_cut(in: CastOut) -> @builtin(frag_depth) f32 {
    let a = img(in.image, s_cut, in.uv).a;
    let z = stored(in.z);
    if (a < 128.0 / 255.0) {
        discard;
    }
    return z;
}
