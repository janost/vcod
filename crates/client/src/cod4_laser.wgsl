// CoD4's laser (cod4-effects.md 23): laser.hlsl's beam and post_light.hlsl's light.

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
@group(1) @binding(0) var color_map: texture_2d<f32>;
// the beam's detail map; the light's scene depth at SoftParticles' binding
@group(2) @binding(0) var detail_map: texture_2d<f32>;
@group(2) @binding(1) var scene_z: texture_2d<f32>;

struct Laser {
    // the beam's begin, and its direction
    begin: vec4<f32>,
    dir: vec4<f32>,
    // the light's begin, w 1 / radius; begin to end, w 1 / length squared
    light_begin: vec4<f32>,
    light_delta: vec4<f32>,
}
@group(3) @binding(0) var<uniform> laser: Laser;

struct BeamOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) detail_uv: vec2<f32>,
    @location(2) alpha: f32,
    @location(3) fog: f32,
}

@vertex fn vs_beam(
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) alpha: f32,
) -> BeamOut {
    var out: BeamOut;
    out.clip = camera.view_proj * vec4(pos, 1.0);
    out.uv = uv;
    // the detail map lies in the world along the beam's axis and drifts by the clock
    let along = laser.dir.xyz * dot(pos - laser.begin.xyz, laser.dir.xyz) + laser.begin.xyz;
    let at = along.xy * 0.01 + along.z * 0.007;
    out.detail_uv = uv * 0.1 + at + vec2(camera.time_pad.x * 0.05, 0.0);
    out.alpha = alpha;
    out.fog = vertex_fog(pos);
    return out;
}

@fragment fn fs_beam(in: BeamOut) -> @location(0) vec4<f32> {
    let coarse = sample_image(detail_map, in.detail_uv, 0u).rgb;
    let fine = sample_image(detail_map, in.detail_uv * 3.2, 0u).rgb;
    let dust = coarse * 4.0 * fine + 0.2;
    let rgb = sample_image(color_map, in.uv, F_CLAMP).rgb * dust;
    return vec4(mix(rgb, camera.fog_color_density.rgb, pixel_fog(in.fog)) * in.alpha, 0.0);
}

struct LightOut {
    @builtin(position) clip: vec4<f32>,
    // from the eye to a unit of view depth
    @location(0) ray: vec3<f32>,
}

// The whole screen: retail's mesh round the light holds every lit pixel and more.
@vertex fn vs_light(@builtin(vertex_index) i: u32) -> LightOut {
    let ndc = vec2(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    let rows = transpose(camera.view_proj);
    let fwd = rows[3].xyz;
    let shift = vec2(dot(rows[0].xyz, fwd), dot(rows[1].xyz, fwd));
    let x = rows[0].xyz - fwd * shift.x;
    let y = rows[1].xyz - fwd * shift.y;
    var out: LightOut;
    out.clip = vec4(ndc, 0.0, 1.0);
    out.ray = fwd + x * ((ndc.x - shift.x) / dot(x, x)) + y * ((ndc.y - shift.y) / dot(y, y));
    return out;
}

@fragment fn fs_light(in: LightOut) -> @location(0) vec4<f32> {
    let depth = textureLoad(scene_z, vec2<i32>(in.clip.xy), 0).r;
    let at = camera.eye_fog_mode.xyz + in.ray * depth - laser.light_begin.xyz;
    let delta = laser.light_delta.xyz;
    let t = saturate(dot(at, delta) * laser.light_delta.w);
    let off = length(at - delta * t) * laser.light_begin.w;
    return vec4(sample_image(color_map, vec2(off, 0.5), F_CLAMP).rgb, 0.0);
}
