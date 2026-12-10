// The image samplers over the tables' images (tex_samplers.wgsl's
// `sample_mipped` and `sample_image` of a handle), for a module of
// `renderer::tables::table_shader` that also takes tex_samplers.wgsl.

// `sample_mipped` (tex_samplers.wgsl) of image `h`.
fn sample_img(h: u32, uv: vec2<f32>, flags: u32, mipped: bool) -> vec4<f32> {
    let clamp = flags & F_CLAMP;
    if (clamp == F_CLAMP) {
        if (mipped) {
            return img(h, s_tex_clamp, uv);
        }
        return img(h, s_lin_clamp, uv);
    }
    if (clamp == F_CLAMP_S) {
        if (mipped) {
            return img(h, s_tex_clamp_s, uv);
        }
        return img(h, s_lin_clamp_s, uv);
    }
    if (clamp == F_CLAMP_T) {
        if (mipped) {
            return img(h, s_tex_clamp_t, uv);
        }
        return img(h, s_lin_clamp_t, uv);
    }
    if (mipped) {
        return img(h, s_tex, uv);
    }
    return img(h, s_lin, uv);
}

// `sample_image` of image `h`: mipped when its bucket has levels.
fn sample_handle(h: u32, uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_img(h, uv, flags, img_levels(h) > 1u);
}
