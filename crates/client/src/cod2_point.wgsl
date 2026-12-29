// One point light's diffuse at `world` on `n`: `at` its origin and 1 / radius, 0 for none. `ramp` is
// the falloff at the light and what it loses over the radius, off the light def's
// images/falloff_linear.iwi; `both` lights both faces.
fn point_light(at: vec4<f32>, colour: vec3<f32>, world: vec3<f32>, n: vec3<f32>, ramp: vec2<f32>, both: bool) -> vec3<f32> {
    let delta = (at.xyz - world) * at.w;
    let d = length(delta);
    let falloff = clamp(ramp.x - ramp.y * d, 0.0, 1.0);
    let facing = dot(delta, n) / max(d, 1e-6);
    return colour * falloff * select(max(facing, 0.0), abs(facing), both);
}

// CoD2's 16 texels (`l_point*`, cod2-materials.md 9.15)
const COD2_RAMP: vec2<f32> = vec2<f32>(1.1666667, 1.3333333);
// CoD4's 32 (`l_omni_*`, cod4-world.md 3.7), within 4 / 255 of each
const COD4_RAMP: vec2<f32> = vec2<f32>(1.1671569, 1.2235294);
