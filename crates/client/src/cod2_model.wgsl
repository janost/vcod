// CoD2's and CoD4's model techniques (cod2-materials.md 9.2, 9.4, cod4-world.md 3.2), shared by
// dynamic_model.wgsl and viewmodel.wgsl; every direction is world space. The includer gives the
// light set, `stage_skip(i)` (StageParams' tcGen vector slot `i`), `map_normal`, `map_spec` and
// `map_detail` (flat, black and grey where the material has none), `specularity` (through the
// linear clamp sampler) and `deform_kind`.

// renderer::STAGE_FLAG_COD2_*: an `lprobe*` stage lit per pixel and its
// `_a`, `_s`, `_dtl` and `_scroll` switches; an `objective_base` stage
const F_COD2_PROBE: u32 = 268435456u;
const F_COD2_ALPHA: u32 = 262144u;
const F_COD2_SPEC: u32 = 536870912u;
const F_COD2_DETAIL: u32 = 1073741824u;
const F_COD2_SCROLL: u32 = 524288u;
const F_OBJECTIVE: u32 = 2147483648u;
// a CoD4 stage's under the material dvars, set by `cod4_switches`: no stage's own, and the second
// bundle's clamp, which a lit stage has none of
const F_COD4_UNLIT: u32 = 512u;
const F_COD4_FLAT: u32 = 67108864u;
const F_COD4_WHITE: u32 = 134217728u;
// renderer::DEFORM_COD4_FLAG in `deform_kinds.w`: a CoD4 `lp_flag_*`
// stage (cod4_flag.wgsl), whose sun takes |N.L|
const COD4_FLAG: u32 = 3u;

// CoD2's light grid probe (cod2-materials.md 9.2), what `$lightgridweights0`/`1` hold: the
// per-vertex fallback of `probe_grid_cubes`.
// @region probe_grid
fn probe_grid(ls: LightSet, n: vec3<f32>) -> vec3<f32> {
    let r = n.x * vec3<f32>(0.81649658, -0.40824829, -0.40824829)
        + n.y * vec3<f32>(0.0, 0.70710678, -0.70710678)
        + n.z * vec3<f32>(0.57735027);
    let a = abs(r);
    let longest = max(max(a.x, a.y), max(a.z, 1e-6));
    let t = clamp(r / longest * 0.5 + 0.5, vec3<f32>(0.0), vec3<f32>(1.0));
    let f = t * t * (3.0 - 2.0 * t);
    let g = 1.0 - f;
    // corner j: bit 0 the cube's x, bit 1 y, bit 2 z; 0-3 at z -1
    let xy = vec4<f32>(g.x * g.y, f.x * g.y, g.x * f.y, f.x * f.y);
    return probe_colours(ls, xy * g.z, xy * f.z);
}

// The eight corner colours (lightGridColorsR0..B1) weighted by `w0`
// (corners 0-3) and `w1` (4-7), `ProbeLighting`'s dots.
fn probe_colours(ls: LightSet, w0: vec4<f32>, w1: vec4<f32>) -> vec3<f32> {
    let l0 = ls.lights[0];
    let l1 = ls.lights[1];
    return vec3<f32>(
        dot(w0, l0.pos) + dot(w1, l0.diffuse),
        dot(w0, l0.ambient) + dot(w1, l0.atten),
        dot(w0, l0.spot_dir) + dot(w1, l1.pos),
    );
}

// The probe plus the sun's diffuse: `ambient` is the sun's colour times its visibility (lightColor0
// * .a), light 1's `diffuse` the unit vector toward it (lightPosition0).
fn probe_lighting(ls: LightSet, n: vec3<f32>) -> vec3<f32> {
    return probe_lighting_sided(ls, n, false);
}

// `two_sided`: `Phong_DoubleSidedDiffuseLighting` (lib/lightprobe_flag.hlsl).
fn probe_lighting_sided(ls: LightSet, n: vec3<f32>, two_sided: bool) -> vec3<f32> {
    return probe_grid(ls, n) + probe_sun(ls, n, two_sided);
}

// The sun's diffuse by its visibility. A model reads no dynamic shadow (0x10038f03 of retail's
// renderer, cod2-materials.md 9.8).
fn probe_sun(ls: LightSet, n: vec3<f32>, two_sided: bool) -> vec3<f32> {
    var n_dot_l = dot(n, ls.lights[1].diffuse.xyz);
    if (two_sided) {
        n_dot_l = abs(n_dot_l);
    }
    return ls.ambient.rgb * max(n_dot_l, 0.0);
}

// `Flap` (lib/flag.hlsl, cod2-materials.md 9.7) at `game_time` seconds (gameTime.w), in model
// space. The colour it hands on is the vertex's red, blue, green with alpha 1.
struct Flapped {
    pos: vec3<f32>,
    normal: vec3<f32>,
    vcol: vec4<f32>,
};

fn cod2_flap(p: vec3<f32>, n: vec3<f32>, t: vec3<f32>, b: vec3<f32>, uv: vec2<f32>, vcol: vec4<f32>, game_time: f32) -> Flapped {
    let pi = 3.14159265;
    let u = 1.0 - uv.x;
    let v = 1.0 - uv.y;
    // per wave: scale, angle (degrees), speed, amplitude
    let sc = vec3<f32>(1.73, 0.75, 0.31);
    let ang = vec3<f32>(4.0, -10.0, 15.0) * (pi / 180.0);
    let speed = vec3<f32>(0.9, 1.5, 1.2);
    let amp = vec3<f32>(1.5, 0.6, 0.34);
    let su = 2.0 * pi / sc * cos(ang);
    let sv = 2.0 * pi / sc * sin(ang);
    let w = su * u + sv * v + 2.0 * pi * game_time * speed;
    let offset = 5.0 * vcol.a * dot(amp, sin(w));
    let nu = atan(dot(amp * su, cos(w)) / (2.0 * pi)) * vcol.a;
    let nv = atan(dot(amp * sv, cos(w)) / (2.0 * pi)) * vcol.a;
    // the compiled sqrt is RSQ then RCP, of the size (the Mac's
    // lprobe_flag_a_s.vsa), so a slope past 45 degrees stays a number
    let nout = sqrt(abs(1.0 - (nu * nu + nv * nv)));
    return Flapped(p + offset * n, nu * t + nv * b + nout * n, vec4<f32>(vcol.r, vcol.b, vcol.g, 1.0));
}

// @end probe_grid
// `TexScroll` (lib/texscroll.hlsl), a `_scroll` technique at `game_time` seconds: t falls by the
// clock's fraction (gameTime.z).
fn cod2_scroll(uv: vec2<f32>, flags: u32, game_time: f32) -> vec2<f32> {
    if ((flags & F_COD2_SCROLL) != 0u) {
        return vec2<f32>(uv.x, uv.y - fract(game_time));
    }
    return uv;
}

// `Normal_VertexSetup`: N - T - B, 2T and 2B, so the normal map's (x, y) gives n0 + x t2 + y b2 = N
// + (2x - 1)T + (2y - 1)B.
struct Cod2Frame {
    n0: vec3<f32>,
    t2: vec3<f32>,
    b2: vec3<f32>,
};

fn cod2_frame(n: vec3<f32>, t: vec3<f32>, b: vec3<f32>) -> Cod2Frame {
    return Cod2Frame(n - t - b, 2.0 * t, 2.0 * b);
}

// `ProbeLighting` (lib/lightprobe.hlsl): the weight cubes (`Image_GetLightGridWeightsForVector`,
// Mac 0xfc8d4) at the world normal weight the corner colours.
fn probe_grid_cubes(ls: LightSet, n: vec3<f32>) -> vec3<f32> {
    let w0 = textureSampleLevel(grid_weights, s_lin_clamp, n, 0, 0.0);
    let w1 = textureSampleLevel(grid_weights, s_lin_clamp, n, 1, 0.0);
    return probe_colours(ls, w0, w1);
}

// `lprobe*.hlsl`'s ps_main. `half_angle` is the vertex's eye plus sun half vector; the light set's
// colours carry identityLight.
fn cod2_probe(ls: LightSet, tex: vec4<f32>, vcol: vec4<f32>, uv: vec2<f32>, fr: Cod2Frame, half_angle: vec3<f32>, flags: u32) -> vec4<f32> {
    return cod2_probe_sided(ls, tex, vcol, uv, fr, half_angle, flags, false, vec3<f32>(0.0), vec3<f32>(0.0));
}

// [`cod2_probe`] with the flag techniques' two-sided sun. A CoD4 set takes [`cod4_model`], `eye` the
// eye in the world; `world` is the surface's place, for the set's point lights
// (`cod2_light::Cod2Lighting::entity_set`, lights 2 to 5).
fn cod2_probe_sided(ls: LightSet, tex: vec4<f32>, vcol: vec4<f32>, uv: vec2<f32>, fr: Cod2Frame, half_angle: vec3<f32>, flags: u32, two_sided: bool, eye: vec3<f32>, world: vec3<f32>) -> vec4<f32> {
    if (ls.ambient.w < -1.5) {
        return cod4_model(ls, tex, vcol, uv, fr, half_angle, flags, eye);
    }
    let cl = flags & F_CLAMP;
    var diffuse = tex;
    // a probe stage's detailScale rides the sky's unused eye offset; a map is read only where the
    // technique reads it
    if ((flags & F_COD2_DETAIL) != 0u) {
        let detail = map_detail(uv * stage_skip(4u).xy, 0u);
        diffuse = vec4<f32>(diffuse.rgb + detail.rgb - 0.5, diffuse.a);
    }
    diffuse = diffuse * vcol;
    // the PC channel pick: x in alpha, y in green
    let ns = map_normal(uv, cl).wy;
    let n = normalize(fr.n0 + ns.x * fr.t2 + ns.y * fr.b2);
    let l1 = ls.lights[1];
    var light = probe_grid_cubes(ls, n) + probe_sun(ls, n, two_sided);
    if (ls.lights[2].pos.w != 0.0) {
        light += point_light(ls.lights[2].pos, ls.lights[2].diffuse.rgb, world, n, COD2_RAMP, false)
            + point_light(ls.lights[3].pos, ls.lights[3].diffuse.rgb, world, n, COD2_RAMP, false)
            + point_light(ls.lights[4].pos, ls.lights[4].diffuse.rgb, world, n, COD2_RAMP, false)
            + point_light(ls.lights[5].pos, ls.lights[5].diffuse.rgb, world, n, COD2_RAMP, false);
    }
    var sun_spec = vec3<f32>(0.0);
    if ((flags & F_COD2_SPEC) != 0u) {
        let spec = map_spec(uv, cl);
        let n_dot_h = dot(normalize(half_angle), n);
        let strength = specularity(vec2<f32>(spec.a, n_dot_h));
        // light 1's ambient: lightSpecular0, w the sun's visibility
        sun_spec = mix(0.3, 1.0, l1.ambient.w) * l1.ambient.rgb * spec.rgb * strength;
    }
    var a = 1.0;
    if ((flags & F_COD2_ALPHA) != 0u) {
        a = diffuse.a;
    }
    return vec4<f32>(diffuse.rgb * light + sun_spec, a);
}

// `objective_base.hlsl`: unlit and unfogged, the colour swinging with the facing (the normal's z
// toward the eye) and the clock's fraction.
fn objective_colour(tex: vec4<f32>, n: vec3<f32>, fwd: vec3<f32>, game_time: f32) -> vec4<f32> {
    let lum = dot(vec3<f32>(0.333), tex.rgb);
    let facing = -dot(normalize(n), fwd);
    let k = 0.5 - sin((facing * 0.5 + fract(game_time)) * 3.14159 * 2.0) * 0.5;
    let c = mix(vec3<f32>(0.25, 0.15, 0.0), vec3<f32>(1.0, 1.0, 0.5), k) * (lum + 0.5);
    return vec4<f32>(c, tex.a);
}

// A CoD4 entity's set (entity_light::pack_cod4, cod4-world.md 3.3): the sun's colour in the ambient
// (w -2), light 0's pos the unit vector toward the sun with identityLight in w, light 0's diffuse.y
// its reflection probe's layer and .zw its block's centre in `ent_volume` (`baseLightingCoords`).

// `ent_volume` (1.7's `modelLightingSampler`): a 4 x 4 x 4 block per lit model, R, G, B and the
// primary light's weight.

// `lightingLookupScale` for the entity volume: 1.5 texels across, down and
// deep (entity_light::COD4_VOLUME_ROWS, cod4-world.md 3.2).
const COD4_LOOKUP_SCALE: vec3<f32> = vec3<f32>(1.5 / 256.0, 1.5 / 512.0, 0.375);

// The block read as `lp_*` reads it: one filtered fetch at the block's
// centre plus `q` (in [-1, 1]) times the lookup scale.
fn cod4_block(ls: LightSet, q: vec3<f32>) -> vec4<f32> {
    let at = vec3<f32>(ls.lights[0].diffuse.zw, 0.5) + q * COD4_LOOKUP_SCALE;
    return textureSampleLevel(ent_volume, s_lin_clamp, at, 0.0);
}

// Field `j` (0 to 19) of a light, for the includer's `light_float`, which indexes the buffer: a set
// copied by value goes to scratch memory on RADV (cod4-client-perf.md 44).
fn ent_light_float(l: EntLight, j: u32) -> f32 {
    var v: vec4<f32>;
    switch (j / 4u) {
        case 0u: { v = l.pos; }
        case 1u: { v = l.diffuse; }
        case 2u: { v = l.ambient; }
        case 3u: { v = l.atten; }
        default: { v = l.spot_dir; }
    }
    return v[j % 4u];
}

// A spot or omni light's attenuation row (entity_light::pack_cod4: from float 104, the count in
// light 4's atten.w), read as a linear filter does; white without a row.
fn cod4_attenuation(ls: LightSet, u: f32) -> vec3<f32> {
    let n = u32(ls.lights[4].atten.w);
    if (n == 0u) {
        return vec3<f32>(1.0);
    }
    let x = clamp(u * f32(n) - 0.5, 0.0, f32(n - 1u));
    let i0 = u32(floor(x));
    let i1 = min(i0 + 1u, n - 1u);
    return mix(cod4_rgb(light_float(104u + i0)), cod4_rgb(light_float(104u + i1)), x - f32(i0));
}

// A packed `r + 256 g + 65536 b` float as a colour.
fn cod4_rgb(f: f32) -> vec3<f32> {
    let rgb = u32(f);
    return vec3<f32>(vec3<u32>(rgb & 255u, (rgb >> 8u) & 255u, rgb >> 16u)) / 255.0;
}

// The colour map (plus the detail map) times the vertex colour. The detail and normal maps are read
// only where their switch uses them.
fn cod4_diffuse(tex: vec4<f32>, vcol: vec4<f32>, uv: vec2<f32>, flags: u32) -> vec4<f32> {
    var diffuse = tex;
    if ((flags & F_COD2_DETAIL) != 0u) {
        let detail = map_detail(uv * stage_skip(4u).xy, 0u);
        diffuse = vec4<f32>(diffuse.rgb + detail.rgb - 0.5, diffuse.a);
    }
    return diffuse * vcol;
}

// `alpha` scales the normal map's x and y in a `b0` set, whose switch is 2 (cod4-world.md 9.6.2).
fn cod4_normal(uv: vec2<f32>, fr: Cod2Frame, flags: u32, alpha: f32) -> vec3<f32> {
    var nt = vec2<f32>(0.0);
    let mapped = stage_skip(1u).x;
    if (mapped > 0.5 && (flags & F_COD4_FLAT) == 0u) {
        nt = cod4_tilt(map_normal(uv, flags & F_CLAMP).wy) * select(1.0, alpha, mapped > 1.5);
    }
    let t = 0.5 * fr.t2;
    let b = 0.5 * fr.b2;
    return normalize(fr.n0 + t + b + nt.x * t + nt.y * b);
}

// `l_omni_*` over a `lp_*` stage (cod4-world.md 3.7).
fn cod4_model_points(tex: vec4<f32>, vcol: vec4<f32>, uv: vec2<f32>, fr: Cod2Frame, flags: u32, world: vec3<f32>, keep: f32) -> vec4<f32> {
    let diffuse = cod4_diffuse(tex, vcol, uv, flags);
    let flag = deform_kind(3u) == COD4_FLAG;
    return cod4_points(diffuse, world, cod4_normal(uv, fr, flags, diffuse.a), flag, keep);
}

// A CoD4 stage's flags under the frame's `renderer::COD4_*` switches: without specular the set of
// the same name without its `s0`, unlit technique 4 (cod4-world.md 9.12).
fn cod4_switches(flags: u32, switches: f32) -> u32 {
    let on = u32(switches);
    if (on == 0u) {
        return flags;
    }
    var f = flags & ~(F_COD4_FLAT | F_COD4_WHITE);
    f = select(f, f & ~F_COD2_SPEC, (on & 1u) != 0u);
    f = select(f, (f & ~(F_COD2_SPEC | F_COD2_DETAIL)) | F_COD4_UNLIT, (on & 2u) != 0u);
    f = select(f, f | F_COD4_FLAT, (on & 4u) != 0u);
    return select(f, f | F_COD4_WHITE, (on & 8u) != 0u);
}

// CoD4's `lp_*` model techniques on an entity (cod4-world.md 3.2, 3.3, 3.5, 9.7). `to_surface` runs
// from the eye to the surface. A set carries its spot or omni light at light 4; the stage's tcGen
// vector slots carry envMapParms (0), the normal map, ambient, `sm` and glass switches (1).
fn cod4_model(ls: LightSet, tex: vec4<f32>, vcol: vec4<f32>, uv: vec2<f32>, fr: Cod2Frame, to_surface: vec3<f32>, flags: u32, eye: vec3<f32>) -> vec4<f32> {
    let v = normalize(to_surface);
    let diffuse = cod4_diffuse(tex, vcol, uv, flags);
    let n = cod4_normal(uv, fr, flags, diffuse.a);
    let ambient = stage_skip(1u).y > 0.5;
    let an = abs(n);
    let q = select(n / max(max(an.x, an.y), max(an.z, 1e-6)), vec3<f32>(0.0), ambient);
    let ml = cod4_block(ls, q);
    let src = ls.lights[4];
    // `lp_sm_sun_*` (an `sm` set, the sun its light): the block's
    // visibility gives way to the sun shadow map's (cod4-world.md 3.6)
    var vis = ml.a;
    if (stage_skip(1u).z > 0.5 && src.ambient.w <= 0.5) {
        vis = cod4_sun_visibility(eye + to_surface, vis);
    }
    // the primary light: its direction and its colour by the visibility
    var l_dir = ls.lights[0].pos.xyz;
    var l_col = vis * ls.ambient.rgb;
    if (src.ambient.w > 0.5) {
        let lv = src.diffuse.xyz - (eye + to_surface);
        let d = length(lv);
        l_dir = lv / max(d, 1e-6);
        var att = cod4_attenuation(ls, clamp(d * src.diffuse.w, 0.0, 1.0));
        if (src.ambient.w > 1.5) {
            let s = clamp(dot(l_dir, src.atten.xyz) * src.spot_dir.x + src.spot_dir.y, 0.0, 1.0);
            att *= select(pow(s, src.spot_dir.z), 0.0, s <= 0.0);
        }
        // `lp_sm_spot_*` (technique 13): the spot's shadow map
        var spot_vis = ml.a;
        if (stage_skip(1u).z > 0.5 && src.ambient.w > 1.5) {
            spot_vis = cod4_spot_visibility(eye + to_surface, src.diffuse.xyz, spot_vis);
        }
        l_col = spot_vis * att * src.ambient.rgb;
    }
    var n_dot_l = select(clamp(dot(l_dir, n), 0.0, 1.0), 1.0, ambient);
    if (deform_kind(3u) == COD4_FLAG) {
        n_dot_l = abs(dot(l_dir, n));
    }
    let unlit = (flags & F_COD4_UNLIT) != 0u;
    let light = select(2.0 * ml.rgb + l_col * n_dot_l, vec3<f32>(1.0), unlit);
    // a `b0` set with a specular map: its output is premultiplied (cod4-world.md 8.1)
    let glass = stage_skip(1u).w > 0.5;
    var spec = vec3<f32>(0.0);
    if ((flags & F_COD2_SPEC) != 0u) {
        var env = stage_skip(0u);
        var sm = map_spec(uv, flags & F_CLAMP);
        sm = select(sm, vec4<f32>(1.0), (flags & F_COD4_WHITE) != 0u);
        if (glass) {
            // the vertex alpha, off where the map is black
            let on = clamp(dot(sm.rgb, vec3<f32>(10.0)), 0.0, 1.0) * vcol.a;
            sm = vec4<f32>(sm.rgb * vcol.a, sm.a * on);
            env *= on;
        }
        let vn = dot(v, n);
        let r = v - 2.0 * vn * n;
        let power = exp2(sm.a * 9.3775177) + 7.0;
        let glint = clamp(exp((dot(r, l_dir) - 0.99925) * power), 0.0, 1.0);
        let fresnel = mix(env.x, env.y, pow(1.0 - abs(vn), env.z));
        let layer = i32(ls.lights[0].diffuse.y);
        let probe = reflection_probe(r, layer, max(6.0 - 8.0 * sm.a, 0.0));
        spec = (l_col * glint * env.w + probe.rgb * probe.a) * sm.rgb * fresnel;
    }
    var a = 1.0;
    if ((flags & F_COD2_ALPHA) != 0u) {
        a = diffuse.a;
    }
    let lit = diffuse.rgb * select(1.0, a, glass) * light + spec;
    return vec4<f32>(lit * ls.lights[0].pos.w, a);
}
