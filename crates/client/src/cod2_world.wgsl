// CoD2's `lmap*` family and static models (docs/research/cod2-materials.md 9) and CoD4's world and
// model sets. Colours are display units times identityLight, fogged by the vertex's `fog`.

struct Camera {
    view_proj: mat4x4<f32>,
    // .y identityLight (0.5 full screen, 1 windowed); .w 1 drops a CoD4
    // set's specular (`r_specular` 0)
    time_pad: vec4<f32>,
    // xyz view origin; w fog mode: 0 off, 1 exp, 2 linear
    eye_fog_mode: vec4<f32>,
    // rgb fog colour, a exp density
    fog_color_density: vec4<f32>,
    // x near, y far (linear); w the exp fog's start (CoD4)
    fog_range: vec4<f32>,
    view_fwd: vec4<f32>,
    // a moved brush model's pose, unread here: a draw's record names its
    // transform
    model: mat4x4<f32>,
    // the frame's point lights (cod2_light::PointLights), CoD2's and CoD4's
    points: array<PointLight, 4>,
};
struct PointLight {
    // w 1 / radius, 0 for none
    origin: vec4<f32>,
    colour: vec4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;

// The draw's record (renderer::tables::WorldRecord): `mat_img` the colour, normal, specular and
// detail images, `pages` the page's three coefficient images and the sun visibility. The fragment
// stage takes them flat from `vs_main`: reading the tables there chains per-lane loads before its
// first sample (cod4-client-perf.md 54.9).
var<private> mat_flags: vec4<u32>;
var<private> mat_img: vec4<u32>;
var<private> pages: vec4<u32>;
var<private> mat_i: u32;
var<private> probe_i: u32;
var<private> sun_i: u32;

fn load_record(rec: u32) {
    let r = world_records[rec];
    mat_i = r.material;
    mat_flags = materials[r.material].uniform.flags;
    mat_img = materials[r.material].images;
    let l = lighting[r.lighting];
    pages = l.pages;
    probe_i = l.probe;
    sun_i = l.light;
}

fn load_flat(in: VsOut) {
    mat_flags = in.mat_flags;
    mat_img = in.mat_img;
    pages = in.pages;
    mat_i = in.idx.x;
    probe_i = in.idx.y;
    sun_i = in.idx.z;
}

const M_SPECULAR: u32 = 1u;
const M_DETAIL: u32 = 2u;
const M_ALPHA: u32 = 4u;
const M_NOFOG: u32 = 8u;
const M_COD4: u32 = 16u;
const M_NORMAL: u32 = 32u;
const M_AMBIENT: u32 = 64u;
const M_FLAG: u32 = 128u;
// a CoD4 `sm` set: technique 9 reads the sun shadow map
// (cod4_sunshadow_recv.wgsl)
const M_SUN_SHADOW: u32 = 256u;
const M_GLASS: u32 = 512u;
const AT_GT0: u32 = 1u;
const AT_LT128: u32 = 2u;
const AT_GE128: u32 = 3u;

// With LIT_SPLIT the fragment stage is built for one material's switches, alpha test and light kind
// (cod4-client-perf.md 29, cod2-client-perf.md 8); water and vs_main run without it.
override LIT_SPLIT: bool = false;
override LIT_FLAGS: u32 = 0u;
override LIT_TEST: u32 = 0u;
override LIT_LIGHT: f32 = 0.0;

fn switches() -> u32 {
    if (LIT_SPLIT) {
        return LIT_FLAGS;
    }
    return mat_flags.x;
}

fn alpha_test() -> u32 {
    if (LIT_SPLIT) {
        return LIT_TEST;
    }
    return mat_flags.y;
}

fn light_kind() -> f32 {
    if (LIT_SPLIT) {
        return LIT_LIGHT;
    }
    return lights[sun_i].src_col.w;
}
// The screen's dynamic shadow (renderer::cod2_cookie::DynamicShadows), the
// share of the sun the shadow cookies leave (1 where none reaches).
@group(0) @binding(17) var t_dyn_shadow: texture_2d<f32>;

// lib/lightmap.hlsl's `tex2Dproj( dynamicShadowSampler, screenCoords )`,
// `sc` the vertex's `VsOut::screen`.
fn dyn_shadow(sc: vec4<f32>) -> f32 {
    return textureSampleLevel(t_dyn_shadow, s_lin_clamp, sc.xy / sc.w, 0.0).r;
}

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) lm_uv: vec2<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) color: vec4<f32>,
    @location(5) tangent: vec3<f32>,
    @location(6) binormal: vec3<f32>,
};

struct VsOut {
    // invariant: the depth prepass runs vs_main without a fragment stage
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) lm_uv: vec2<f32>,
    // N - T - B, 2T and 2B, so n0 + x * t2 + y * b2 is N + (2x - 1)T + (2y - 1)B for a normal-map
    // sample (x, y); on a CoD4 set N, T and B themselves
    @location(3) n0: vec3<f32>,
    @location(4) t2: vec3<f32>,
    @location(5) b2: vec3<f32>,
    @location(6) world_pos: vec3<f32>,
    // normalized eye direction plus the sun direction, per vertex
    @location(7) half_angle: vec3<f32>,
    // the fog, per vertex as retail takes it (cod2-client-perf.md 9; cod4-world.md 11.1): rgb the
    // fog colour times one less the keep, w identityLight times the keep
    @location(8) fog: vec4<f32>,
    // `Transform_ClipSpacePosToTexCoords` (lib/transform.hlsl): the screen's
    // texture coordinates times w, for the dynamic shadow's projective read
    @location(9) screen: vec4<f32>,
    // the draw's record as `load_record` read it, for `load_flat`
    @location(10) @interpolate(flat) mat_flags: vec4<u32>,
    @location(11) @interpolate(flat) mat_img: vec4<u32>,
    @location(12) @interpolate(flat) pages: vec4<u32>,
    // the material's, the probe's and the light's indices
    @location(13) @interpolate(flat) idx: vec3<u32>,
};

@vertex
fn vs_main(in: VsIn, @builtin(instance_index) rec_id: u32) -> VsOut {
    load_record(rec_id);
    // a moved brush model's pose; identity for the world's own draw
    let model = transforms[world_records[rec_id].transform];
    var out: VsOut;
    out.mat_flags = mat_flags;
    out.mat_img = mat_img;
    out.pages = pages;
    out.idx = vec3<u32>(mat_i, probe_i, sun_i);
    var pos = in.pos;
    var normal = in.normal;
    var binormal = in.binormal;
    out.color = in.color;
    // a CoD4 flag static model waves its baked world-space vertex
    // (cod4_flag.wgsl) and hands on its colour with alpha 1
    if ((mat_flags.x & M_FLAG) != 0u) {
        let f = cod4_flag_wave(pos, normal, in.tangent, binormal, in.uv, in.color.a, camera.time_pad.x);
        pos = f.pos;
        normal = f.normal;
        binormal = f.binormal;
        out.color = vec4<f32>(in.color.rgb, 1.0);
    }
    let world = model * vec4<f32>(pos, 1.0);
    let m3 = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz);
    let t = m3 * in.tangent;
    let b = m3 * binormal;
    out.clip = camera.view_proj * world;
    out.screen = vec4<f32>(0.5 * (out.clip.x + out.clip.w), 0.5 * (out.clip.w - out.clip.y), 0.0, out.clip.w);
    out.uv = in.uv;
    out.lm_uv = in.lm_uv;
    out.world_pos = world.xyz;
    if ((mat_flags.x & M_COD4) != 0u) {
        // CoD4's sets take N, T and B as they are (`cod4_normal`), and
        // no half angle
        out.n0 = m3 * normal;
        out.t2 = t;
        out.b2 = b;
        out.fog = vertex_fog(world.xyz);
        return out;
    }
    out.n0 = m3 * normal - t - b;
    out.t2 = 2.0 * t;
    out.b2 = 2.0 * b;
    let eye_dir = normalize(camera.eye_fog_mode.xyz - world.xyz);
    out.half_angle = normalize(eye_dir + lights[sun_i].dir.xyz);
    out.fog = vertex_fog(world.xyz);
    return out;
}

fn alpha_passes(a: f32) -> bool {
    switch alpha_test() {
        case 1u: { return a > 0.0; }
        case 2u: { return a < 128.0 / 255.0; }
        case 3u: { return a >= 128.0 / 255.0; }
        default: { return true; }
    }
}

// The pixel's lerp runs on the interpolated keep, as retail's fixed-function fog blends the
// interpolated FOG output.
fn vertex_fog(world_pos: vec3<f32>) -> vec4<f32> {
    let il = camera.time_pad.y;
    if ((mat_flags.x & M_NOFOG) != 0u) {
        return vec4<f32>(0.0, 0.0, 0.0, il);
    }
    let keep = fog_keep(world_pos);
    return vec4<f32>(camera.fog_color_density.rgb * (1.0 - keep), il * keep);
}

// Over the radial distance: exp(-density * (d - start)) capped at 1 (CoD4 fogConsts: -density,
// start * density), or (far - d) / (far - near) clamped (fogConsts, 9).
fn fog_keep(world_pos: vec3<f32>) -> f32 {
    let mode = camera.eye_fog_mode.w;
    let d = length(world_pos - camera.eye_fog_mode.xyz);
    if (mode == 1.0) {
        return exp(-camera.fog_color_density.a * max(d - camera.fog_range.w, 0.0));
    }
    if (mode == 2.0) {
        let span = max(camera.fog_range.y - camera.fog_range.x, 0.0001);
        return clamp((camera.fog_range.y - d) / span, 0.0, 1.0);
    }
    return 1.0;
}

// The colour map (plus the detail map) times the vertex colour, the normal mapped normal, and the
// normal map's x and y as stored.
struct Surface {
    diffuse: vec4<f32>,
    n: vec3<f32>,
    ns: vec2<f32>,
};

// A CoD4 set reads its normal map only under M_NORMAL, and none of its paths reads `n`
// (cod4-client-perf.md 21).
fn surface(in: VsOut) -> Surface {
    let cl = mat_flags.z;
    var diffuse = sample_img(mat_img.x, in.uv, cl);
    if ((switches() & M_DETAIL) != 0u) {
        let detail = sample_img(mat_img.w, in.uv * materials[mat_i].uniform.detail_scale.xy, 0u);
        diffuse = vec4<f32>(diffuse.rgb + detail.rgb - 0.5, diffuse.a);
    }
    diffuse = diffuse * in.color;
    // the PC channel pick: x in alpha, y in green
    var ns = vec2<f32>(0.0);
    if ((switches() & (M_COD4 | M_NORMAL)) != M_COD4) {
        ns = sample_img(mat_img.y, in.uv, cl).wy;
    }
    let n = normalize(in.n0 + ns.x * in.t2 + ns.y * in.b2);
    return Surface(diffuse, n, ns);
}

// `Phong_SpecularLighting` times `Phong_SpecularVisibility`. The maps are read only under
// M_SPECULAR, as retail's `lmap` and `lmap_dtl` shaders read neither.
fn sun_specular(in: VsOut, n: vec3<f32>, vis: f32) -> vec3<f32> {
    var out = vec3<f32>(0.0);
    if ((switches() & M_SPECULAR) != 0u) {
        let spec = sample_img(mat_img.z, in.uv, mat_flags.z);
        let n_dot_h = dot(normalize(in.half_angle), n);
        let strength = img(IMG_SPECULARITY, s_lin_clamp, vec2<f32>(spec.a, n_dot_h)).r;
        out = mix(0.3, 1.0, vis) * lights[sun_i].specular.rgb * spec.rgb * strength;
    }
    return out;
}

// Alpha under `_a`, the alpha test, then identityLight and the fog (`vertex_fog`).
fn finish(in: VsOut, diffuse: vec4<f32>, light: vec3<f32>, spec: vec3<f32>) -> vec4<f32> {
    var a = 1.0;
    if ((switches() & M_ALPHA) != 0u) {
        a = diffuse.a;
    }
    if (!alpha_passes(a)) {
        discard;
    }
    // the camera's fog colour already carries identityLight
    if ((switches() & M_GLASS) != 0u) {
        return vec4<f32>((diffuse.rgb * a * light + spec) * in.fog.w + in.fog.rgb * a, a);
    }
    return vec4<f32>((diffuse.rgb * light + spec) * in.fog.w + in.fog.rgb, a);
}

// CoD4's `lm_*` sets (cod4-world.md 9.2, 9.6, 3.5, 3.6). `a` and `b` are the secondary's halves A
// and B as stored, the direction's x and y in their alphas.
fn cod4_lit(in: VsOut, sf: Surface) -> vec4<f32> {
    let a = img(pages.x, s_lin_clamp, in.lm_uv);
    let b = img(pages.y, s_lin_clamp, in.lm_uv);
    let dir = vec2<f32>(a.a * 4.08 - 2.08, b.a * 4.0645161 - 2.0645161);
    var nt = vec2<f32>(0.0);
    if ((switches() & M_NORMAL) != 0u) {
        nt = vec2<f32>(sf.ns.x * 4.08 - 2.08, sf.ns.y * 4.0645161 - 2.0645161);
    }
    let rl = inverseSqrt(dot(dir, dir) + 1.0);
    let rn = inverseSqrt(dot(nt, nt) + 1.0);
    let cosine = clamp((dot(dir, nt) + 1.0) * rl * rn, 0.0, 1.0);
    var light = a.rgb * rn + b.rgb * cosine;
    let n = cod4_normal(in, sf);
    var vis = img(pages.w, s_lin_clamp, in.lm_uv).r;
    let src = cod4_primary(in.world_pos);
    if (light_kind() < -0.5) {
        // `lm_*` (technique 7): no primary light
        vis = 0.0;
    } else if (light_kind() < 0.5) {
        // `lm_sm_sun_*`: no sun where the primary is 0, else the shadow map's
        if ((switches() & M_SUN_SHADOW) != 0u && vis != 0.0) {
            vis = cod4_sun_shadow(in.world_pos, vis);
        }
        // CoD4 has no shadow cookies: CoD2's dynamic shadow is never
        // drawn on a CoD4 map, so it is not read
    } else if (light_kind() > 1.5 && (switches() & M_SUN_SHADOW) != 0u) {
        // `lm_sm_spot_*` (technique 11): the spot's shadow map
        vis = cod4_spot_shadow(in.world_pos, lights[sun_i].src_pos.xyz, vis);
    }
    light += vis * src.col * clamp(dot(src.dir, n), 0.0, 1.0);
    return finish(in, sf.diffuse, light, cod4_specular_from(in, n, src.dir, vis, src.spec));
}

// The light a CoD4 surface's lighting names: the sun, or a spot or omni light (cod4-world.md 3.5).
// Retail reads the row out of the secondary at `lightFalloffPlacement`, the same texels.
struct Cod4Primary {
    dir: vec3<f32>,
    col: vec3<f32>,
    spec: vec3<f32>,
};

fn cod4_primary(world_pos: vec3<f32>) -> Cod4Primary {
    var p = Cod4Primary(lights[sun_i].dir.xyz, lights[sun_i].color.rgb, lights[sun_i].specular.rgb);
    if (light_kind() > 0.5) {
        let lv = lights[sun_i].src_pos.xyz - world_pos;
        let d = length(lv);
        p.dir = lv / max(d, 1e-6);
        var att = cod4_attenuation(clamp(d * lights[sun_i].src_pos.w, 0.0, 1.0));
        if (light_kind() > 1.5) {
            let sf = lights[sun_i].src_factors;
            let s = clamp(dot(p.dir, lights[sun_i].src_dir.xyz) * sf.x + sf.y, 0.0, 1.0);
            att *= select(pow(s, sf.z), 0.0, s <= 0.0);
        }
        p.col = att * lights[sun_i].src_col.rgb;
        p.spec = p.col;
    }
    return p;
}

// A CoD4 set's specular (cod4-world.md 9.6, 9.7) off a light toward `l_dir` of colour `l_col` at
// visibility `vis`, with the reflection probe.
fn cod4_specular_from(in: VsOut, n: vec3<f32>, l_dir: vec3<f32>, vis: f32, l_col: vec3<f32>) -> vec3<f32> {
    var spec = vec3<f32>(0.0);
    // camera.time_pad.w 1: `r_specular` 0 (renderer::Cod4Options)
    if ((switches() & M_SPECULAR) != 0u && camera.time_pad.w == 0.0) {
        var sm = sample_img(mat_img.z, in.uv, mat_flags.z);
        var env = materials[mat_i].uniform.env;
        if ((switches() & M_GLASS) != 0u) {
            // the vertex alpha, off where the map is black
            let on = clamp(dot(sm.rgb, vec3<f32>(10.0)), 0.0, 1.0) * in.color.a;
            sm = vec4<f32>(sm.rgb * in.color.a, sm.a * on);
            env *= on;
        }
        let v = normalize(in.world_pos - camera.eye_fog_mode.xyz);
        let vn = dot(v, n);
        let r = v - 2.0 * vn * n;
        let power = exp2(sm.a * 9.3775177) + 7.0;
        let glint = clamp(exp((dot(r, l_dir) - 0.99925) * power), 0.0, 1.0);
        let fresnel = mix(env.x, env.y, pow(1.0 - abs(vn), env.z));
        let probe = textureSampleLevel(probes[probe_i], samplers[S_PROBE], r, max(6.0 - 8.0 * sm.a, 0.0));
        spec = (vis * glint * env.w * l_col + probe.rgb * probe.a) * sm.rgb * fresnel;
    }
    return spec;
}

// N + x T + y B, as lm_*_sm3.hlsl's `mad`s take it, the map's alpha and green decoded as the
// lightmap's direction is; N alone without a map.
fn cod4_normal(in: VsOut, sf: Surface) -> vec3<f32> {
    var nt = vec2<f32>(0.0);
    if ((switches() & M_NORMAL) != 0u) {
        nt = vec2<f32>(sf.ns.x * 4.08 - 2.08, sf.ns.y * 4.0645161 - 2.0645161);
    }
    return normalize(in.n0 + nt.x * in.t2 + nt.y * in.b2);
}

// CoD4's model lighting volume (cod4-world.md 3.2): `base` is the block's centre
// (`baseLightingCoords`, z 0.5), `q` moves the lookup by `lightingLookupScale`, 1.5 texels an axis.
fn volume_light(base: vec2<f32>, q: vec3<f32>) -> vec4<f32> {
    let h = f32(textureDimensions(model_volume).y);
    let at = vec3<f32>(base, 0.5) + q * vec3<f32>(1.5 / 256.0, 1.5 / h, 0.375);
    return textureSampleLevel(model_volume, s_lin_clamp, at, 0.0);
}

// CoD4's `lp_*` model techniques (cod4-world.md 3.2, 3.5). `lp_amb_*` (M_AMBIENT) reads the block's
// centre and adds the sun without `N.L`.
@fragment
fn fs_cod4_model(in: VsOut) -> @location(0) vec4<f32> {
    load_flat(in);
    let sf = surface(in);
    let n = cod4_normal(in, sf);
    let ambient = (switches() & M_AMBIENT) != 0u;
    let an = abs(n);
    let q = select(n / max(max(an.x, an.y), max(an.z, 1e-6)), vec3<f32>(0.0), ambient);
    let ml = volume_light(in.lm_uv, q);
    var vis = ml.a;
    if (light_kind() < -0.5) {
        // `lp_*` (technique 7): no primary light
        vis = 0.0;
    } else if (light_kind() < 0.5 && (switches() & M_SUN_SHADOW) != 0u) {
        // `lp_sm_sun_*`: the block's visibility gives way to the shadow map's
        vis = cod4_sun_shadow(in.world_pos, vis);
    } else if (light_kind() > 1.5 && (switches() & M_SUN_SHADOW) != 0u) {
        // `lp_sm_spot_*` (technique 13): the spot's shadow map
        vis = cod4_spot_shadow(in.world_pos, lights[sun_i].src_pos.xyz, vis);
    }
    let src = cod4_primary(in.world_pos);
    let l_dir = src.dir;
    var n_dot_l = select(clamp(dot(l_dir, n), 0.0, 1.0), 1.0, ambient);
    // `lp_flag_*`: both faces of a flag take the light
    if ((switches() & M_FLAG) != 0u) {
        n_dot_l = abs(dot(l_dir, n));
    }
    let light = 2.0 * ml.rgb + vis * src.col * n_dot_l;
    return finish(in, sf.diffuse, light, cod4_specular_from(in, n, l_dir, vis, src.spec));
}

// A spot or omni light's attenuation row at `u`, as the 1-high image's
// linear filter reads it, clamped; white without a row.
fn cod4_attenuation(u: f32) -> vec3<f32> {
    let n = u32(lights[sun_i].src_dir.w);
    if (n == 0u) {
        return vec3<f32>(1.0);
    }
    let x = clamp(u * f32(n) - 0.5, 0.0, f32(n - 1u));
    let i0 = u32(floor(x));
    let i1 = min(i0 + 1u, n - 1u);
    return mix(lights[sun_i].atten[i0].rgb, lights[sun_i].atten[i1].rgb, x - f32(i0));
}

// The point lights retail draws over a surface, one additive pass each (cod2_point.wgsl).
fn point_lights(world: vec3<f32>, n: vec3<f32>, ramp: vec2<f32>, both: bool) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let l = camera.points[i];
        if (l.origin.w == 0.0) {
            break;
        }
        sum += point_light(l.origin, l.colour.rgb, world, n, ramp, both);
    }
    return sum;
}

// `lmap_*`: the lightmap, the sun and `points`.
fn lightmapped(in: VsOut, sf: Surface, points: vec3<f32>) -> vec4<f32> {
    let w = img(IMG_LIGHTMAP_WEIGHTS, s_lin_clamp, sf.ns);
    let lm = vec3<f32>(
        dot(img(pages.x, s_lin_clamp, in.lm_uv), w),
        dot(img(pages.y, s_lin_clamp, in.lm_uv), w),
        dot(img(pages.z, s_lin_clamp, in.lm_uv), w),
    );
    let vis = img(pages.w, s_lin_clamp, in.lm_uv).r * dyn_shadow(in.screen);
    let sun_diffuse = vis * lights[sun_i].color.rgb * max(0.0, dot(lights[sun_i].dir.xyz, sf.n));
    return finish(in, sf.diffuse, lm + sun_diffuse + points, sun_specular(in, sf.n, vis));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    load_flat(in);
    let sf = surface(in);
    if ((switches() & M_COD4) != 0u) {
        return cod4_lit(in, sf);
    }
    return lightmapped(in, sf, point_lights(in.world_pos, sf.n, COD2_RAMP, false));
}

// An opaque CoD2 surface, whose point lights `fs_points` adds over the layers drawn on it.
@fragment
fn fs_opaque(in: VsOut) -> @location(0) vec4<f32> {
    load_flat(in);
    return lightmapped(in, surface(in), vec3<f32>(0.0));
}

// Whether a light's falloff leaves anything at `world`.
fn points_reach(world: vec3<f32>, ramp: vec2<f32>) -> bool {
    var reached = false;
    for (var i = 0; i < 4; i++) {
        let at = camera.points[i].origin;
        reached = reached || (at.w != 0.0 && distance(at.xyz, world) * at.w * ramp.y < ramp.x);
    }
    return reached;
}

// The `l_point*` pass over an opaque surface, all four lights at once.
@fragment
fn fs_points(in: VsOut) -> @location(0) vec4<f32> {
    load_flat(in);
    if (!points_reach(in.world_pos, COD2_RAMP)) {
        discard;
    }
    let sf = surface(in);
    var unlit_fog = in;
    unlit_fog.fog = vec4<f32>(vec3<f32>(0.0), in.fog.w);
    let light = point_lights(in.world_pos, sf.n, COD2_RAMP, false);
    return finish(unlit_fog, sf.diffuse, light, vec3<f32>(0.0));
}

// CoD4's `l_omni_*` (cod4-world.md 3.7), all four lights at once. The alpha is the share a blended
// layer takes from those under it.
override POINTS_BLENDED: bool = false;

@fragment
fn fs_cod4_points(in: VsOut) -> @location(0) vec4<f32> {
    load_flat(in);
    if (!points_reach(in.world_pos, COD4_RAMP)) {
        discard;
    }
    let sf = surface(in);
    if ((switches() & M_ALPHA) != 0u && !alpha_passes(sf.diffuse.a)) {
        discard;
    }
    let a = select(1.0, sf.diffuse.a, POINTS_BLENDED);
    let flag = (switches() & M_FLAG) != 0u;
    let light = point_lights(in.world_pos, cod4_normal(in, sf), COD4_RAMP, flag);
    return vec4<f32>(sf.diffuse.rgb * a * light * in.fog.w, a);
}

// `clear_alpha_stencil`, a triangle over the screen before CoD4's lights: its pipeline writes the
// alpha alone.
@vertex
fn vs_clear_alpha(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_clear_alpha() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

// The depth prepass's `floatZ` on a CoD4 frame a feather reads (cod4-client-perf.md 35; 1.7's
// `floatz_build*.hlsl`, iw3mp.exe 0x658f40). FLOATZ_ATEST runs the lit stage's alpha test.
override FLOATZ_ATEST: bool = false;
override FLOATZ_NEAR: f32 = 4.0;
override FLOATZ_FAR: f32 = 524288.0;

@fragment
fn fs_floatz(in: VsOut) -> @location(0) vec4<f32> {
    if (FLOATZ_ATEST) {
        load_flat(in);
        var a = 1.0;
        if ((switches() & M_ALPHA) != 0u) {
            a = (sample_img(mat_img.x, in.uv, mat_flags.z) * in.color).a;
        }
        if (!alpha_passes(a)) {
            discard;
        }
    }
    let n = FLOATZ_NEAR;
    let f = FLOATZ_FAR;
    return vec4<f32>(f * n / (f - in.clip.z * (f - n)), 0.0, 0.0, 0.0);
}

// A static model's `lprobe_smc*` (cod2-materials.md 9.6): its first two pages are the cache's z
// layers, `lm_uv` its block's centre. Half a texel an axis lets the filter weight the corners.
@fragment
fn fs_smodel(in: VsOut) -> @location(0) vec4<f32> {
    load_flat(in);
    let sf = surface(in);
    let r = sf.n.x * vec3<f32>(0.81649658, -0.40824829, -0.40824829)
        + sf.n.y * vec3<f32>(0.0, 0.70710678, -0.70710678)
        + sf.n.z * vec3<f32>(0.57735027);
    let ar = abs(r);
    // `lprobe_smc_amb*`: the block's centre, the sun without `N.L`
    let ambient = (switches() & M_AMBIENT) != 0u;
    let q = select(r / max(max(ar.x, ar.y), max(ar.z, 1e-6)), vec3<f32>(0.0), ambient);
    let uv = in.lm_uv + q.xy * (0.5 / vec2<f32>(img_size(pages.x)));
    let probe = mix(
        img(pages.x, s_lin_clamp, uv),
        img(pages.y, s_lin_clamp, uv),
        0.5 + 0.5 * q.z,
    );
    let vis = probe.a;
    let n_dot_l = select(max(0.0, dot(lights[sun_i].dir.xyz, sf.n)), 1.0, ambient);
    let sun_diffuse = vis * lights[sun_i].color.rgb * n_dot_l;
    let light = probe.rgb + sun_diffuse + point_lights(in.world_pos, sf.n, COD2_RAMP, false);
    return finish(in, sf.diffuse, light, sun_specular(in, sf.n, vis));
}

// The water's height: the normal map's red at `uv`, 3.7 and 3.7^2 times
// finer, weighted 1, 0.6 and 0.36 (water_l_sun.hlsl's three `rep` passes).
fn water_height(uv: vec2<f32>) -> f32 {
    var h = 0.0;
    var at = uv;
    var w = 1.0;
    for (var i = 0; i < 3; i++) {
        h += img(mat_img.y, s_tex, at).r * w;
        at *= 3.7;
        w *= 0.6;
    }
    return h;
}

// CoD4's `water_l_sun` (cod4-world.md 9.8): no colour map, no lightmap; the vertex alpha is the
// alpha.
@fragment
fn fs_cod4_water(in: VsOut) -> @location(0) vec4<f32> {
    load_flat(in);
    let v = normalize(in.world_pos - camera.eye_fog_mode.xyz);
    let lift = 0.5 - img(mat_img.y, s_tex, 0.5 * in.uv).r;
    let uv = in.uv + lift * v.xy * 0.0234375;
    let h0 = water_height(uv);
    let hu = water_height(uv + vec2<f32>(0.00390625, 0.0));
    let hv = water_height(uv + vec2<f32>(0.0, 0.00390625));
    let n = normalize(vec3<f32>(hu - h0, hv - h0, 1.0));
    let vn = dot(v, n);
    let r = v - 2.0 * vn * n;
    let probe = textureSample(probes[probe_i], samplers[S_PROBE], vec3<f32>(r.xy, abs(r.z)));
    let reflected = clamp(probe.rgb * probe.a * 4.0, vec3<f32>(0.0), vec3<f32>(1.0));
    let env = materials[mat_i].uniform.env;
    let fresnel = clamp(mix(env.x, env.y, pow(1.0 - abs(vn), env.z)), 0.0, 1.0);
    let base = materials[mat_i].uniform.water.rgb * n.z;
    let glint = pow(fresnel * max(dot(r, lights[sun_i].dir.xyz) + 0.00075, 0.0), 64.0);
    let rgb = mix(base, reflected, fresnel) + glint * lights[sun_i].color.rgb * env.w;
    return finish(in, vec4<f32>(rgb, in.color.a), vec3<f32>(1.0), vec3<f32>(0.0));
}
