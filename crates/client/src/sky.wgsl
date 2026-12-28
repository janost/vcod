// The farbox: axis-aligned in world space, centred on the view origin each
// frame. It never fogs: the sky draws with GL_FOG off (0x4e859d, shader doc 8.4.2).

struct Camera {
    view_proj: mat4x4<f32>,
    time_pad: vec4<f32>, // .x seconds since start; .y identityLight
    // xyz view origin
    eye: vec4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

@group(1) @binding(0) var t_side: texture_2d<f32>;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = camera.view_proj * vec4<f32>(in.pos + camera.eye.xyz, 1.0);
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Under glColor3f(identityLight) (0x4e68e0). skyParms images are mipmapped and
    // clamped (flags 0x33 at CoDMP.exe 0x4fa3cd), so they follow r_textureMode.
    let t = sample_image(t_side, in.uv, F_CLAMP);
    return vec4<f32>(t.rgb * camera.time_pad.y, t.a);
}

// The sunfile sprite: vertices arrive already in world space (rebuilt per
// frame on the CPU around the view origin).
@vertex
fn vs_sun(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = camera.view_proj * vec4<f32>(in.pos, 1.0);
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_sun(in: VsOut) -> @location(0) vec4<f32> {
    // every stock sprite stage is `map clamp`; a `nomipmaps` one samples
    // GL_LINEAR
    let c = sample_image(t_side, in.uv, F_CLAMP);
    // additive glow, `rgbGen identityLighting` (sun.shader)
    return vec4<f32>(c.rgb * c.a * camera.time_pad.y, 1.0);
}
