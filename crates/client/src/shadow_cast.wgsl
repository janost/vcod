// vc_shadows caster passes (crate::shadows): depth from the sun's side.
// World soups and moved brush models through `vs_world`, snapshot
// entities skinned and deformed as dynamic_model.wgsl does, alpha-tested by
// their first depth-writing stage. An entity draw's instances are its
// records (tables.wgsl's `ent_records`): the instance, the stage and its
// image. noise.wgsl, deform_record.wgsl and deform.wgsl ride along after
// the tables (shadows::shadow_cast_wgsl).

// The light's view-projection, times a moved brush model's pose.
@group(0) @binding(0) var<uniform> light_vp: mat4x4<f32>;

@vertex
fn vs_world(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return light_vp * vec4<f32>(pos, 1.0);
}

// A full-viewport triangle at the far depth: clears a static piece.
@vertex
fn vs_clear(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 1.0, 1.0);
}

// The entities' cut sampler.
@group(0) @binding(1) var s_skin: sampler;
@group(2) @binding(0) var<storage, read> bones: array<mat4x4<f32>>;

const F_AF_GT0: u32 = 16u;
const F_AF_LT128: u32 = 32u;
const F_AF_GE128: u32 = 48u;
const ATEST128: f32 = 0.5019607843137255;

// The stage's alphaFunc, by its `flags`.
fn alphafunc_pass(a: f32, flags: u32) -> bool {
    if ((flags & F_AF_GE128) == F_AF_GE128) {
        return a >= ATEST128;
    }
    if ((flags & F_AF_LT128) != 0u) {
        return a < ATEST128;
    }
    if ((flags & F_AF_GT0) != 0u) {
        return a > 0.0;
    }
    return true;
}

struct EntOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // the record's stage row and image handle
    @location(1) @interpolate(flat) stage: u32,
    @location(2) @interpolate(flat) image: u32,
};

@vertex
fn vs_entity(
    @builtin(instance_index) r: u32,
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) bi: vec4<u32>,
    @location(4) bw: vec4<f32>,
) -> EntOut {
    let rec = ent_records[r];
    let inst = instances[rec.instance];
    cur_stage = rec.stage;
    var p = vec4<f32>(0.0);
    var n = vec3<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        let m = bones[inst.bone_base + bi[i]];
        p += bw[i] * (m * vec4<f32>(pos, 1.0));
        n += bw[i] * (mat3x3<f32>(m[0].xyz, m[1].xyz, m[2].xyz) * normal);
    }
    // the colour pass's deforms, so the shadow moves with the surface
    let d = deform_vertex(p.xyz, n, uv, inst.time_offset);
    var out: EntOut;
    out.clip = light_vp * (inst.transform * vec4<f32>(d.pos, 1.0));
    out.uv = stages[rec.stage].params.uv0 * vec3<f32>(uv, 1.0);
    out.stage = rec.stage;
    out.image = rec.image;
    return out;
}

@fragment
fn fs_entity(in: EntOut) {
    let a = img(in.image, s_skin, in.uv).a * stages[in.stage].params.tint.a;
    if (!alphafunc_pass(a, stages[in.stage].params.flags)) {
        discard;
    }
}
