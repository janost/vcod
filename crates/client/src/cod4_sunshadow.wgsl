// CoD4's sun shadow map casters (docs/research/cod4-world.md 3.6). `vs_cast`'s instance is a colour
// map's image handle, `vs_cast_entity`'s a record in `ent_records`.

struct Partition {
    view_proj: mat4x4<f32>,
    // xy shadowmapPolygonOffset; z 0 stores clip z over w (the sun's), else clip z times it (a
    // spot's); w half a texel in clip units at w 1
    offset: vec4<f32>,
};
@group(0) @binding(0) var<uniform> part: Partition;

struct CastOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) z: f32,
    // an alpha-tested caster's colour map, an image handle
    @location(2) @interpolate(flat) image: u32,
    // the vertex colour's
    @location(3) alpha: f32,
};

fn cast_at(clip_in: vec4<f32>, uv: vec2<f32>, alpha: f32, image: u32) -> CastOut {
    var out: CastOut;
    var clip = clip_in;
    out.z = select(clip.z / clip.w, clip.z * part.offset.z, part.offset.z > 0.0);
    // D3D9 puts texel i's centre at clip 2i / N - 1, half a texel left of and above wgpu's
    // rasterizer: shift, so the lookup meets the texel centres retail drew.
    clip.x += clip.w * part.offset.w;
    clip.y -= clip.w * part.offset.w;
    out.clip = clip;
    out.uv = uv;
    out.alpha = alpha;
    out.image = image;
    return out;
}

@vertex
fn vs_cast(
    @builtin(instance_index) image: u32,
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(4) color: vec4<f32>,
) -> CastOut {
    return cast_at(part.view_proj * vec4<f32>(pos, 1.0), uv, color.a, image);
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
    @location(12) color: vec4<f32>,
) -> CastOut {
    let rec = ent_records[r];
    let inst = instances[rec.instance];
    var p = vec4<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        p += bw[i] * (bones[inst.bone_base + bi[i]] * vec4<f32>(pos, 1.0));
    }
    return cast_at(part.view_proj * (inst.transform * p), uv, color.a, rec.image);
}

// The colour map's alpha through its material's sampler (cod4-world.md 9.11), times the vertex's.
fn cut_alpha(in: CastOut) -> f32 {
    return img(in.image, samplers[(in.image >> 28u) * 4u], in.uv).a * in.alpha;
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
    let a = cut_alpha(in);
    let z = stored(in.z);
    if (a < 128.0 / 255.0) {
        discard;
    }
    return z;
}

// The sun's static casters: `stored` only adds to the rasterized depth, so the test may run first
// (cod4-client-perf.md 47). Not the spot tiles, whose z is not the rasterized depth.
@fragment @early_depth_test(greater_equal)
fn fs_cast_sun(in: CastOut) -> @builtin(frag_depth) f32 {
    return stored(in.z);
}

@fragment @early_depth_test(greater_equal)
fn fs_cast_sun_cut(in: CastOut) -> @builtin(frag_depth) f32 {
    let a = cut_alpha(in);
    let z = stored(in.z);
    if (a < 128.0 / 255.0) {
        discard;
    }
    return z;
}
