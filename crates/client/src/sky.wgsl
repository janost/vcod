// Farbox pass. The cube is axis-aligned in world space, centred on the view
// origin each frame (never rotated); sides sample their own env texture
// through the clamp samplers of tex_samplers.wgsl, appended to this module.

struct Camera {
    view_proj: mat4x4<f32>,
    time_pad: vec4<f32>, // .x seconds since start; .y identityLight
    // xyz view origin; w fog mode: 0 off, 1 GL_EXP, 2 GL_LINEAR (configstring 12)
    eye_fog_mode: vec4<f32>,
    // rgb fog colour, a density (GL_EXP)
    fog_color_density: vec4<f32>,
    // x near, y far (GL_LINEAR)
    fog_range: vec4<f32>,
    // xyz unit view forward; fog depth rides along it
    view_fwd: vec4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

// Eye-space Z depth, the fixed-function fog coordinate without
// GL_NV_fog_distance - retail on non-NVIDIA GPUs.
fn fog_depth(world_pos: vec3<f32>) -> f32 {
    return max(dot(world_pos - camera.eye_fog_mode.xyz, camera.view_fwd.xyz), 0.0);
}

@group(1) @binding(0) var t_side: texture_2d<f32>;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world_pos: vec3<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let world = in.pos + camera.eye_fog_mode.xyz;
    out.clip = camera.view_proj * vec4<f32>(world, 1.0);
    out.uv = in.uv;
    out.world_pos = world;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // The farbox draws under glColor3f(identityLight) (0x4e68e0).
    // skyParms images are mipmapped and clamped (flags 0x33 pushed at CoDMP.exe 0x4fa3cd), so
    // they follow r_textureMode
    let t = sample_image(t_side, in.uv, F_CLAMP);
    var c = vec4<f32>(t.rgb * camera.time_pad.y, t.a);
    // Linear farclip fog never touches the sky (RTCW drawsky=false); exp does.
    if (camera.eye_fog_mode.w == 1.0) {
        let f = 1.0 - exp(-camera.fog_color_density.a * fog_depth(in.world_pos));
        c = vec4<f32>(mix(c.rgb, camera.fog_color_density.rgb, f), c.a);
    }
    return c;
}

// The sunfile sprite: vertices arrive already in world space (rebuilt per
// frame on the CPU around the view origin).
@vertex
fn vs_sun(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = camera.view_proj * vec4<f32>(in.pos, 1.0);
    out.uv = in.uv;
    out.world_pos = in.pos;
    return out;
}

@fragment
fn fs_sun(in: VsOut) -> @location(0) vec4<f32> {
    // every stock sprite stage is `map clamp`; a `nomipmaps` one samples
    // GL_LINEAR
    var c = sample_image(t_side, in.uv, F_CLAMP);
    // Additive glow, `rgbGen identityLighting` (sun.shader); fogged exactly
    // like the farbox.
    var rgb = c.rgb * c.a * camera.time_pad.y;
    if (camera.eye_fog_mode.w == 1.0) {
        let f = 1.0 - exp(-camera.fog_color_density.a * fog_depth(in.world_pos));
        rgb = mix(rgb, camera.fog_color_density.rgb, f);
    }
    return vec4<f32>(rgb, 1.0);
}
