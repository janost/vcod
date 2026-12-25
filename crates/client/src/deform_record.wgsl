// deform.wgsl's accessors over the drawn record's row (renderer::tables::table_shader).
// `cur_stage` is set at each entry point that deforms or reads stage_record.wgsl.
var<private> cur_stage: u32;

fn deform_kind(i: u32) -> u32 {
    return stages[cur_stage].params.deform_kinds[i];
}

fn deform_wave(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.deform[i];
}

fn deform_ext(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.deform_ext[i];
}
