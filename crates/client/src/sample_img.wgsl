// Image `h` at `uv` through its handle's sampler, clamped on the axes of `flags`
// (tex_samplers.wgsl's F_CLAMP_S and F_CLAMP_T).
fn sample_img(h: u32, uv: vec2<f32>, flags: u32) -> vec4<f32> {
    let s = (h >> 28u) * 4u + (flags & F_CLAMP) / F_CLAMP_S;
    return img(h, samplers[s], uv);
}
