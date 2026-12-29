// The drawn record's stage row, for a module that draws `ent_records`
// (dynamic_model.wgsl, viewmodel.wgsl); needs deform_record.wgsl and sample_img.wgsl.

// cod2_model.wgsl's stage accessors.
fn stage_skip(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.skip[i];
}

fn map_normal(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_img(stages[cur_stage].maps[0], uv, flags);
}

fn map_spec(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_img(stages[cur_stage].maps[1], uv, flags);
}

fn map_detail(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_img(stages[cur_stage].maps[2], uv, flags);
}

fn specularity(uv: vec2<f32>) -> f32 {
    return img(IMG_SPECULARITY, s_lin_clamp, uv).r;
}

fn reflection_probe(r: vec3<f32>, layer: i32, level: f32) -> vec4<f32> {
    return textureSampleLevel(ent_probes, samplers[S_PROBE], r, layer, level);
}
