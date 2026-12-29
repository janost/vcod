// CoD2's `l_point*` techniques (lib/light_point.hlsl, cod2-materials.md 9.15), one light's diffuse
// at `world` on `n`: `at` its origin and 1 / radius, 0 for none. The falloff is
// images/falloff_linear.iwi's row, `lights/light_dynamic`'s.
fn cod2_point_light(at: vec4<f32>, colour: vec3<f32>, world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let delta = (at.xyz - world) * at.w;
    let d = length(delta);
    let falloff = clamp((0.875 - d) / 0.75, 0.0, 1.0);
    return colour * falloff * max(dot(delta, n), 0.0) / max(d, 1e-6);
}
