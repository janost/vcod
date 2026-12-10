// The drawn record's stage row, for a module of
// `renderer::tables::table_shader` that draws `ent_records`
// (dynamic_model.wgsl, viewmodel.wgsl) and takes sample_img.wgsl.
// `cur_stage` is set at each entry point and read by cod2_model.wgsl's and
// deform.wgsl's accessors below, and through `&stages[cur_stage].params`
// at use.
var<private> cur_stage: u32;

// cod2_model.wgsl's and deform.wgsl's stage accessors.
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

fn deform_kind(i: u32) -> u32 {
    return stages[cur_stage].params.deform_kinds[i];
}

fn deform_wave(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.deform[i];
}

fn deform_ext(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.deform_ext[i];
}
