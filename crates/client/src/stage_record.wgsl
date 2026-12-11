// The drawn record's stage row, for a module of
// `renderer::tables::table_shader` that draws `ent_records`
// (dynamic_model.wgsl, viewmodel.wgsl), takes deform_record.wgsl (its
// `cur_stage`) and sample_img.wgsl. Read here by cod2_model.wgsl's
// accessors, and through `&stages[cur_stage].params` at use.

// cod2_model.wgsl's stage accessors.
fn stage_skip(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.skip[i];
}

fn map_normal(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_handle(stages[cur_stage].maps[0], uv, flags);
}

fn map_spec(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_handle(stages[cur_stage].maps[1], uv, flags);
}

fn map_detail(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_handle(stages[cur_stage].maps[2], uv, flags);
}

fn specularity(uv: vec2<f32>) -> f32 {
    return img(IMG_SPECULARITY, s_lin_clamp, uv).r;
}
