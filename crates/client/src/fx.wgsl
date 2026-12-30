// World-space fx quads, drawn once per stage; the per-vertex rgba is that stage's gen
// colour (`renderer::fx_stage_rgba`). One entry point per `FxBlend`.

// Same uniform as shader.wgsl; the fog fields are documented there.
struct Camera {
    view_proj: mat4x4<f32>,
    time_pad: vec4<f32>,
    eye_fog_mode: vec4<f32>,
    fog_color_density: vec4<f32>,
    fog_range: vec4<f32>,
    view_fwd: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var tex: texture_2d<f32>;

// vc_softParticles (crate::soft_particles); only the soft entry points
// read group 2, and only their pipelines declare it.
struct SoftParams {
    // x near, y far, z vc_softParticles
    p: vec4<f32>,
}
@group(2) @binding(0) var<uniform> soft: SoftParams;
@group(2) @binding(1) var scene_z: texture_2d<f32>;
// crate::scene_copy: the scene's colour at the split; only fs_distort reads it.
@group(2) @binding(2) var scene_copy: texture_2d<f32>;
@group(2) @binding(3) var scene_samp: sampler;

// The map's $outdoor image; only the outdoor and the cloud entries read group 3.
struct Outdoor {
    // worldOutdoorLookupMatrix is (p - mins) * inv_extent
    mins: vec4<f32>,
    inv_extent: vec4<f32>,
    // the view's right and up, view space x and y
    right: vec4<f32>,
    up: vec4<f32>,
}
@group(3) @binding(0) var outdoor_map: texture_2d<f32>;
@group(3) @binding(1) var outdoor_sampler: sampler;
@group(3) @binding(2) var<uniform> outdoor: Outdoor;

fn outdoor_lookup(p: vec3<f32>) -> vec3<f32> {
    return (p - outdoor.mins.xyz) * outdoor.inv_extent.xyz;
}

// How far a lookup lies above the first solid under the sky, in heights of the box.
fn outdoor_gap(at: vec3<f32>) -> f32 {
    return at.z - textureSampleLevel(outdoor_map, outdoor_sampler, at.xy, 0.0).r;
}

// renderer::FX_VERT_*
const FX_VERT_NOFOG: u32 = 1u;
const FX_VERT_TEX_ALPHA: u32 = 2u;
const FX_VERT_ALPHA_GT0: u32 = 4u;
const FX_VERT_ALPHA_LT128: u32 = 8u;
const FX_VERT_ALPHA_GE128: u32 = 16u;
const FX_VERT_FEATHER_W: u32 = 32u;
const FX_VERT_DISTORT: u32 = 64u;
const FX_VERT_DISTORT_TINT: u32 = 128u;
const FX_VERT_DEPTH_HACK: u32 = 256u;
// F_CLAMP_S and F_CLAMP_T (tex_samplers.wgsl) ride the flags too, so
// sample_image reads them straight off.

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) rgba: vec4<f32>,
    @location(3) size: f32,
    @location(4) flags: u32,
    @location(5) feather: f32,
}
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) rgba: vec4<f32>,
    @location(2) world_pos: vec3<f32>,
    @location(3) size: f32,
    @location(4) @interpolate(flat) flags: u32,
    @location(5) @interpolate(flat) feather: f32,
    // camera_fog.wgsl's `vertex_fog`
    @location(6) fog: f32,
}

// CoD2's z_feather.hlsl (cod2-materials.md 9.5) reads clip z on retail's projection;
// CoD4's the view depth, clip w (FX_VERT_FEATHER_W; cod4-effects.md 14).
const FEATHER_K: f32 = 0.99950027;
const FEATHER_NEAR: f32 = 4.0;

fn feather_depth(depth: f32, flags: u32) -> f32 {
    if ((flags & FX_VERT_FEATHER_W) != 0u) {
        return depth;
    }
    return FEATHER_K * (depth - FEATHER_NEAR);
}

// The view weapon's projection and depth range (renderer::VM_NEAR, VM_FAR, VM_DEPTH_RANGE).
const GUN_NEAR: f32 = 0.1;
const GUN_FAR: f32 = 500.0;
const GUN_DEPTH: f32 = 0.2;

@vertex fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = camera.view_proj * vec4(in.pos, 1.0);
    if ((in.flags & FX_VERT_DEPTH_HACK) != 0u) {
        out.clip.z = GUN_DEPTH * GUN_FAR / (GUN_FAR - GUN_NEAR) * (out.clip.w - GUN_NEAR);
    }
    out.uv = in.uv;
    out.rgba = in.rgba;
    // the near-camera attenuation, per vertex as z_feather.hlsl's vs_main
    // folds it into the vertex alpha; clip w is the view depth
    if (in.feather > 0.0 && (in.flags & FX_VERT_DISTORT) == 0u) {
        out.rgba.a *= clamp(feather_depth(out.clip.w, in.flags) * in.feather, 0.0, 1.0);
    }
    out.feather = in.feather;
    out.world_pos = in.pos;
    out.size = in.size;
    out.flags = in.flags;
    out.fog = vertex_fog(in.pos);
    return out;
}

// A `nofog` material never fogs (0x4fbc71).
fn fog_amount(in: VsOut) -> f32 {
    if ((in.flags & FX_VERT_NOFOG) != 0u) {
        return 0.0;
    }
    return pixel_fog(in.fog);
}

// The stage's alphaFunc on the fragment's alpha, texture times gen
// (GL_ALPHA_TEST after GL_MODULATE).
fn alpha_test(in: VsOut, a: f32) {
    let f = in.flags;
    let k = 128.0 / 255.0;
    if (((f & FX_VERT_ALPHA_GT0) != 0u && a <= 0.0)
        || ((f & FX_VERT_ALPHA_LT128) != 0u && a >= k)
        || ((f & FX_VERT_ALPHA_GE128) != 0u && a < k)) {
        discard;
    }
}

// Fogged as the surface behind it.
fn shade(in: VsOut) -> vec4<f32> {
    let t = sample_image(tex, in.uv, in.flags);
    alpha_test(in, t.a * in.rgba.a);
    let rgb = mix(t.rgb * in.rgba.rgb, camera.fog_color_density.rgb, fog_amount(in));
    return vec4(rgb, t.a * in.rgba.a);
}

// A sprite without `useAlpha` carries its fade in its rgb and alpha 1 (0x48e7d0). Fog
// onto `GL_ONE` fades toward black, or it would brighten glows (0x4d2ad0).
fn shade_additive(in: VsOut) -> vec4<f32> {
    let t = sample_image(tex, in.uv, in.flags);
    alpha_test(in, t.a * in.rgba.a);
    var a = in.rgba.a;
    if ((in.flags & FX_VERT_TEX_ALPHA) != 0u) {
        a = a * t.a;
    }
    let rgb = t.rgb * in.rgba.rgb * a * (1.0 - fog_amount(in));
    return vec4(rgb, 0.0);
}

// `GL_ONE GL_ONE_MINUS_SRC_COLOR`: black draws nothing and alpha is never read.
// The destination is not `GL_ONE`, so it fogs toward the fog colour.
fn shade_screen(in: VsOut) -> vec4<f32> {
    let t = sample_image(tex, in.uv, in.flags);
    alpha_test(in, t.a * in.rgba.a);
    let rgb = mix(t.rgb * in.rgba.rgb, camera.fog_color_density.rgb, fog_amount(in));
    return vec4(rgb, 0.0);
}

@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return shade(in);
}

@fragment fn fs_additive(in: VsOut) -> @location(0) vec4<f32> {
    return shade_additive(in);
}

@fragment fn fs_screen(in: VsOut) -> @location(0) vec4<f32> {
    return shade_screen(in);
}

// The gap to the scene behind over half the quad's smaller half-extent times
// vc_softParticles (1..32); a feathered quad's by featherParms.x instead.
fn soft_fade(in: VsOut) -> f32 {
    if ((in.flags & FX_VERT_DEPTH_HACK) != 0u) {
        return 1.0;
    }
    let frag = in.clip;
    let n = soft.p.x;
    let f = soft.p.y;
    let scene = textureLoad(scene_z, vec2<i32>(frag.xy), 0).r;
    let z = f * n / (f - frag.z * (f - n));
    if (in.feather > 0.0) {
        let gap = feather_depth(scene, in.flags) - feather_depth(z, in.flags);
        return clamp(abs(gap * in.feather), 0.0, 1.0);
    }
    if (soft.p.z <= 0.0) {
        return 1.0;
    }
    let dist = soft.p.z * clamp(in.size * 0.5, 1.0, 32.0);
    return clamp((scene - z) / dist, 0.0, 1.0);
}

@fragment fn fs_soft(in: VsOut) -> @location(0) vec4<f32> {
    let c = shade(in);
    return vec4(c.rgb, c.a * soft_fade(in));
}

// zfeather_outdoor.hlsl and vertcol_simple_fog_outdoor.hlsl (cod4-effects.md 13.1):
// r_outdoorFeather is 8.
fn outdoor_fade(in: VsOut) -> f32 {
    return clamp(outdoor_gap(outdoor_lookup(in.world_pos)) * 8.0, 0.0, 1.0);
}

@fragment fn fs_outdoor(in: VsOut) -> @location(0) vec4<f32> {
    let c = shade(in);
    return vec4(c.rgb, c.a * outdoor_fade(in));
}

@fragment fn fs_soft_outdoor(in: VsOut) -> @location(0) vec4<f32> {
    let c = shade(in);
    return vec4(c.rgb, c.a * soft_fade(in) * outdoor_fade(in));
}

@fragment fn fs_soft_additive(in: VsOut) -> @location(0) vec4<f32> {
    let c = shade_additive(in);
    return vec4(c.rgb * soft_fade(in), 0.0);
}

// A screen source scaled toward black draws less of itself and screens
// less of what is behind, so the fade scales the colour as the additive's.
@fragment fn fs_soft_screen(in: VsOut) -> @location(0) vec4<f32> {
    let c = shade_screen(in);
    return vec4(c.rgb * soft_fade(in), 0.0);
}

// distortion_*zfeather*.hlsl (cod4-effects.md 17); `feather` and `size` carry
// distortionScale.xy. D3D9's half texel offset is in view_proj (cod4-world.md 15).
@fragment fn fs_distort(in: VsOut) -> @location(0) vec4<f32> {
    let n = sample_image(tex, in.uv, in.flags);
    let p = in.world_pos;
    let dpx = dpdx(p);
    let dpy = dpdy(p);
    let dux = dpdx(in.uv);
    let duy = dpdy(in.uv);
    let det = dux.x * duy.y - dux.y * duy.x;
    var t = (dpx * duy.y - dpy * dux.y) * select(1.0 / det, 0.0, det == 0.0);
    t = t * inverseSqrt(max(dot(t, t), 1e-12));
    var nrm = cross(dpx, dpy);
    nrm = nrm * inverseSqrt(max(dot(nrm, nrm), 1e-12));
    if (dot(nrm, camera.eye_fog_mode.xyz - p) < 0.0) {
        nrm = -nrm;
    }
    let b = cross(t, nrm);
    let c = camera.view_proj * vec4(p, 1.0);
    let tc = camera.view_proj * vec4(t, 0.0);
    let bc = camera.view_proj * vec4(b, 0.0);
    // clipSpaceLookupScale (0.5, -0.5) and its offset (0.5, 0.5) times w;
    // the bytecode's tangent terms keep +0.5 on y
    let s = vec4(c.x * 0.5 + c.w * 0.5, -c.y * 0.5 + c.w * 0.5, 0.0, c.w);
    // CoD2's distortion.hlsl: the colour tints, on CoD4 r and g scale the bend
    let tint = (in.flags & FX_VERT_DISTORT_TINT) != 0u;
    let scale = select(in.rgba.rg, vec2(1.0), tint);
    let o3 = in.feather * scale.x * vec4(tc.x * 0.5, tc.y * 0.5, 0.0, tc.w);
    let o4 = -in.size * scale.y * vec4(bc.x * 0.5, bc.y * 0.5, 0.0, bc.w);
    let off = n.xy * 2.0 - 1.0;
    let q = s + off.x * o3 + off.y * o4;
    let bent = q.xy / q.w;
    let flat_uv = s.xy / s.w;
    let dims = vec2<f32>(textureDimensions(scene_z));
    let texel = clamp(vec2<i32>(bent * dims), vec2(0), vec2<i32>(dims) - 1);
    let z = textureLoad(scene_z, texel, 0).r;
    let bent_rgb = textureSampleLevel(scene_copy, scene_samp, bent, 0.0).rgb;
    let flat_rgb = textureSampleLevel(scene_copy, scene_samp, flat_uv, 0.0).rgb;
    let rgb = select(flat_rgb, bent_rgb, abs(z) - FEATHER_K * (c.w - FEATHER_NEAR) >= 0.0);
    let a = n.a * in.rgba.a;
    alpha_test(in, a);
    return vec4(rgb * select(in.rgba.bbb, in.rgba.rgb, tint), a);
}
