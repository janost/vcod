// The shellshock screen blend (crate::screen_blend). fs_blend: alpha params.x, colour
// params.y of the way to its luminance; fs_flash: times params.x plus params.y.
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: vec4<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_blend(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(src, vec2<i32>(pos.xy), 0).rgb;
    let luminance = dot(c, vec3<f32>(0.299, 0.587, 0.114));
    return vec4<f32>(mix(c, vec3<f32>(luminance), params.y), params.x);
}

@fragment
fn fs_flash(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(src, vec2<i32>(pos.xy), 0).rgb;
    return vec4<f32>(c * params.x + vec3<f32>(params.y), 1.0);
}
