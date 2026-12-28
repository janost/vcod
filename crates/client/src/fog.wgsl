// glFog's factor at `d`, the length of the eye-to-surface vector (GL_NV_fog_distance's
// GL_EYE_RADIAL_NV; CoD2's `useRadialFog`): `mode` 0 off, 1 GL_EXP from `range.w` on, 2 GL_LINEAR.
fn fog_factor(d: f32, mode: f32, density: f32, range: vec4<f32>) -> f32 {
    if (mode == 0.0) {
        return 0.0;
    }
    if (mode == 1.0) {
        return 1.0 - exp(-density * max(d - range.w, 0.0));
    }
    let span = max(range.y - range.x, 0.0001);
    return clamp((d - range.x) / span, 0.0, 1.0);
}
