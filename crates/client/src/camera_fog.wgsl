// The fog a surface pass hands its fragments in one varying: CoD2 and CoD4 (`fog_range.z` 1) take
// the amount at the vertex (cod2-client-perf.md 9), CoD1's GL the distance there.
fn vertex_fog(world_pos: vec3<f32>) -> f32 {
    let d = length(world_pos - camera.eye_fog_mode.xyz);
    if (camera.fog_range.z > 0.5) {
        return fog_factor(d, camera.eye_fog_mode.w, camera.fog_color_density.a, camera.fog_range);
    }
    return d;
}

// The fragment's fog amount off [`vertex_fog`]'s varying.
fn pixel_fog(fog: f32) -> f32 {
    if (camera.fog_range.z > 0.5) {
        return fog;
    }
    return fog_factor(fog, camera.eye_fog_mode.w, camera.fog_color_density.a, camera.fog_range);
}
