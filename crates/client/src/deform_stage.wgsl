// deform.wgsl's accessors for a module whose stage is a `stage` uniform
// (shader.wgsl, shadow_cut.wgsl, shadow_cast.wgsl, stage_uniform.wgsl).
fn deform_kind(i: u32) -> u32 {
    return stage.deform_kinds[i];
}

fn deform_wave(i: u32) -> vec4<f32> {
    return stage.deform[i];
}

fn deform_ext(i: u32) -> vec4<f32> {
    return stage.deform_ext[i];
}
