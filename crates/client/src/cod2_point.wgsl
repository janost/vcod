// The frame's point lights (cod2_light::PointLights); the includer gives `frame_point(i)`, light `i`
// of four.
struct PointLight {
    // w 1 / radius, 0 for none
    origin: vec4<f32>,
    colour: vec4<f32>,
};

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

// The point lights retail draws over a surface, one additive pass each.
fn point_lights(world: vec3<f32>, n: vec3<f32>, ramp: vec2<f32>, both: bool) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let l = frame_point(i);
        if (l.origin.w == 0.0) {
            break;
        }
        sum += point_light(l.origin, l.colour.rgb, world, n, ramp, both);
    }
    return sum;
}

// Whether a light's falloff leaves anything at `world`.
fn points_reach(world: vec3<f32>, ramp: vec2<f32>) -> bool {
    var reached = false;
    for (var i = 0; i < 4; i++) {
        let at = frame_point(i).origin;
        reached = reached || (at.w != 0.0 && distance(at.xyz, world) * at.w * ramp.y < ramp.x);
    }
    return reached;
}

// A CoD4 normal map's x and y, or the lightmap's direction's, as stored (cod4-world.md 9.2, 9.6).
fn cod4_tilt(xy: vec2<f32>) -> vec2<f32> {
    return xy * vec2<f32>(4.08, 4.0645161) - vec2<f32>(2.08, 2.0645161);
}

// The pass's output on CoD4 (cod4-world.md 3.7): `keep` is identityLight times what the fog leaves,
// the alpha the share a blended layer takes from those under it.
override POINTS_BLENDED: bool = false;

fn cod4_points(diffuse: vec4<f32>, world: vec3<f32>, n: vec3<f32>, both: bool, keep: f32) -> vec4<f32> {
    let a = select(1.0, diffuse.a, POINTS_BLENDED);
    return vec4<f32>(diffuse.rgb * a * point_lights(world, n, COD4_RAMP, both) * keep, a);
}
