// First-person viewmodel, placed in view space by the motion transform and lit there as
// dynamic_model.wgsl lights an entity. The record's `instance` is unread.

// One GL light; `entity_light::GpuLight`.
struct EntLight {
    pos: vec4<f32>,      // w 0: xyz is the unit vector towards the light
    diffuse: vec4<f32>,  // w spot exponent
    ambient: vec4<f32>,  // w cosine of the spot cutoff, below -1 for none
    atten: vec4<f32>,    // constant, linear, quadratic
    spot_dir: vec4<f32>,
};
struct LightSet {
    ambient: vec4<f32>,  // light model ambient; w the light count
    lights: array<EntLight, 8>,
};

struct VmUniform {
    proj: mat4x4<f32>,      // viewmodel projection (world fov, own near plane)
    model: mat4x4<f32>,     // motion transform (view space)
    lights: LightSet,       // view space; a CoD2 probe set's world space
    // x identityLight, y 1 on CoD2 (cod2_model.wgsl), z the material
    // clock in seconds, w 1 under CoD4's `r_specular` 0
    misc: vec4<f32>,
    // view space to world: a CoD2 probe set reads world directions
    view_to_world: mat4x4<f32>,
    // shader.wgsl's Camera fields, read on CoD1 only
    eye_fog_mode: vec4<f32>,
    fog_color_density: vec4<f32>,
    fog_range: vec4<f32>,
    // its point lights, in the world
    points: array<PointLight, 4>,
};
@group(0) @binding(0) var<uniform> u: VmUniform;

fn frame_point(i: i32) -> PointLight {
    return u.points[i];
}
// View-space skin matrices; identity reproduces the baked bind pose.
@group(2) @binding(0) var<uniform> bones: array<mat4x4<f32>, 128>;

const F_AF_GT0: u32 = 16u;
const F_AF_LT128: u32 = 32u;
const F_AF_GE128: u32 = 48u;
const F_TINT_LIGHT: u32 = 4096u;
const F_LIT: u32 = 8192u;
// renderer::STAGE_FLAG_VERTEX_RGB, _ALPHA, _RGB_HALF, read on CoD2 only
const F_VERTEX_RGB: u32 = 1u;
const F_VERTEX_ALPHA: u32 = 2u;
const F_VERTEX_HALF: u32 = 1024u;
const F_BUNDLE0_ENV: u32 = 16384u;
// renderer::STAGE_FLAG_FOG_BLACK, STAGE_FLAG_NOFOG
const F_FOG_BLACK: u32 = 2048u;
const F_NOFOG: u32 = 4194304u;
const ATEST128: f32 = 0.5019607843137255;
// renderer::DEFORM_COD4_REFLEX in `deform_kinds.w`
const COD4_REFLEX: u32 = 2u;
// renderer::DEFORM_ENTITY_RGB there: the view weapon's entity is white (cgame 0x30036cf0)
const ENTITY_RGB: u32 = 4u;

struct VsOut {
    @builtin(position) @invariant pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // GL's vertex colour, framebuffer units
    @location(1) light: vec3<f32>,
    // CoD2: the colour the model stores, the world-space normal and the
    // probe stage's tangent frame and half vector (cod2_model.wgsl)
    @location(2) vcol: vec4<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) n0: vec3<f32>,
    @location(5) t2: vec3<f32>,
    @location(6) b2: vec3<f32>,
    @location(7) half_angle: vec3<f32>,
    // a CoD4 reflex sight's dot coordinates (`reflexsight.hlsl`)
    @location(8) reflex_uv: vec2<f32>,
    // the draw's record (`ent_records`)
    @location(9) @interpolate(flat) rec: u32,
    // the eye distance, for the fog
    @location(10) fog: f32,
    // CoD2: the vertex in the world
    @location(11) world_pos: vec3<f32>,
};

// tcGen environment, as dynamic_model.wgsl's `env_uv`.
fn env_uv(to_eye: vec3<f32>, n: vec3<f32>) -> vec2<f32> {
    let v = normalize(to_eye);
    let r = 2.0 * dot(n, v) * n - v;
    return vec2<f32>(0.5 + 0.5 * r.y, 0.5 - 0.5 * r.z);
}

// Float `i` (4 or past) of the uniform's set (cod2_model.wgsl's
// `ent_light_float`).
fn light_float(i: u32) -> f32 {
    return ent_light_float(u.lights.lights[(i - 4u) / 20u], (i - 4u) % 20u);
}

// Same as `gl_lighting` in dynamic_model.wgsl, on the uniform's set.
fn gl_lighting(p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    var c = u.lights.ambient.rgb;
    let count = min(u32(u.lights.ambient.w), 8u);
    for (var i = 0u; i < count; i++) {
        let l = u.lights.lights[i];
        var to_l = l.pos.xyz;
        var att = 1.0;
        if (l.pos.w != 0.0) {
            let v = l.pos.xyz - p;
            let d = length(v);
            to_l = v / max(d, 1e-6);
            att = 1.0 / (l.atten.x + (l.atten.y + l.atten.z * d) * d);
            if (l.ambient.w >= -1.0) {
                let s = dot(-to_l, normalize(l.spot_dir.xyz));
                if (s < l.ambient.w) {
                    att = 0.0;
                } else if (l.diffuse.w > 0.0) {
                    att *= pow(max(s, 0.0), l.diffuse.w);
                }
            }
        }
        c += att * (l.ambient.rgb + max(dot(n, to_l), 0.0) * l.diffuse.rgb);
    }
    return clamp(c, vec3(0.0), vec3(1.0));
}

@vertex
fn vs_main(
    @builtin(instance_index) rec: u32,
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) bi: vec4<u32>,
    @location(4) bw: vec4<f32>,
    @location(12) vcol: vec4<f32>,
    @location(13) tangent: vec3<f32>,
    @location(14) binormal: vec3<f32>,
) -> VsOut {
    cur_stage = ent_records[rec].stage;
    let stage = &stages[cur_stage].params;
    var p = vec4<f32>(0.0);
    var n = vec3<f32>(0.0);
    var t = vec3<f32>(0.0);
    var b = vec3<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        let m = bones[bi[i]];
        p += bw[i] * (m * vec4<f32>(pos, 1.0));
        // rigid bone transforms, so the upper 3x3 is valid for normals
        let r = mat3x3<f32>(m[0].xyz, m[1].xyz, m[2].xyz);
        n += bw[i] * (r * normal);
        t += bw[i] * (r * tangent);
        b += bw[i] * (r * binormal);
    }
    // the bones are view space here, so a deform's world terms (the
    // wave's x+y+z, the normal's noise) read view-space coordinates
    let d = deform_vertex(p.xyz, n, uv, 0.0);
    p = vec4<f32>(d.pos, 1.0);
    n = d.normal;
    let view = u.model * p;
    var out: VsOut;
    out.pos = u.proj * view;
    let vn = normalize((u.model * vec4<f32>(n, 0.0)).xyz);
    var base = uv;
    if ((stage.flags & F_BUNDLE0_ENV) != 0u) {
        // view space to the weapon's frame; the eye is the view origin
        let to_local = transpose(mat3x3<f32>(
            normalize(u.model[0].xyz),
            normalize(u.model[1].xyz),
            normalize(u.model[2].xyz),
        ));
        base = env_uv(to_local * -view.xyz, to_local * vn);
    }
    out.uv = stage.uv0 * vec3<f32>(base, 1.0);
    out.vcol = vcol;
    out.rec = rec;
    out.fog = length(view.xyz);
    out.reflex_uv = vec2<f32>(0.0);
    if (stage.deform_kinds.w == COD4_REFLEX) {
        // `reflexsight.hlsl`'s vertex shader (cod4-client-view.md 4.5): the eye-to-vertex
        // direction against the lens's axes, so the dot sits at infinity
        let r = mat3x3<f32>(u.model[0].xyz, u.model[1].xyz, u.model[2].xyz);
        let dir = normalize(view.xyz);
        out.reflex_uv = vec2<f32>(dot(r * b, dir), dot(r * t, dir)) * stage.skip[4].xy + vec2<f32>(0.5);
    }
    if (u.misc.y > 0.5) {
        // CoD2: the probe at the eye reads world directions
        let to_world = mat3x3<f32>(u.view_to_world[0].xyz, u.view_to_world[1].xyz, u.view_to_world[2].xyz)
            * mat3x3<f32>(u.model[0].xyz, u.model[1].xyz, u.model[2].xyz);
        let wn = normalize(to_world * n);
        out.normal = wn;
        out.light = probe_lighting(u.lights, wn);
        let fr = cod2_frame(to_world * n, to_world * t, to_world * b);
        out.n0 = fr.n0;
        out.t2 = fr.t2;
        out.b2 = fr.b2;
        let to_eye = (u.view_to_world * vec4<f32>(-view.xyz, 0.0)).xyz;
        out.world_pos = u.view_to_world[3].xyz - to_eye;
        out.half_angle = normalize(normalize(to_eye) + u.lights.lights[1].diffuse.xyz);
        if (u.lights.ambient.w < -1.5) {
            // a CoD4 set (cod2_model.wgsl's `cod4_model`) reads the eye-to-surface vector
            out.half_angle = -to_eye;
        }
        out.uv = cod2_scroll(out.uv, stage.flags, u.misc.z);
    } else {
        out.light = gl_lighting(view.xyz, vn);
    }
    return out;
}

// alphaFunc decode, as dynamic_model.wgsl's.
fn alphafunc_pass(a: f32) -> bool {
    let stage = &stages[cur_stage].params;
    if ((stage.flags & F_AF_GE128) == F_AF_GE128) {
        return a >= ATEST128;
    }
    if ((stage.flags & F_AF_LT128) != 0u) {
        return a < ATEST128;
    }
    if ((stage.flags & F_AF_GT0) != 0u) {
        return a > 0.0;
    }
    return true;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    cur_stage = ent_records[in.rec].stage;
    let stage = &stages[cur_stage].params;
    let tex = sample_img(ent_records[in.rec].image, in.uv, stage.flags);
    if (stage.deform_kinds.w == COD4_REFLEX) {
        return reflex_fragment(in);
    }
    if (u.misc.y > 0.5) {
        return cod2_fragment(in, tex);
    }
    var c: vec3<f32>;
    if ((stage.flags & F_LIT) != 0u) {
        c = in.light;
    } else {
        c = stage.tint.rgb;
        if ((stage.flags & F_TINT_LIGHT) != 0u) {
            c = min(c * u.misc.x, vec3(1.0));
        }
        if (stage.deform_kinds.w == ENTITY_RGB) {
            c = vec3(1.0) - c;
        }
    }
    let a = tex.a * stage.tint.a;
    if (!alphafunc_pass(a)) { discard; }
    let rgb = tex.rgb * c;
    if ((stage.flags & F_NOFOG) != 0u) {
        return vec4<f32>(rgb, a);
    }
    let fog = fog_factor(in.fog, u.eye_fog_mode.w, u.fog_color_density.a, u.fog_range);
    if ((stage.flags & F_FOG_BLACK) != 0u) {
        return vec4<f32>(rgb * (1.0 - fog), a);
    }
    return vec4<f32>(mix(rgb, u.fog_color_density.rgb, fog), a);
}

// dynamic_model.wgsl's `fs_points`.
@fragment
fn fs_points(in: VsOut) -> @location(0) vec4<f32> {
    cur_stage = ent_records[in.rec].stage;
    let flags = stages[cur_stage].params.flags;
    if (!points_reach(in.world_pos, COD4_RAMP)) {
        discard;
    }
    let tex = sample_img(ent_records[in.rec].image, in.uv, flags);
    if (!alphafunc_pass(tex.a * in.vcol.a)) {
        discard;
    }
    let fr = Cod2Frame(in.n0, in.t2, in.b2);
    return cod4_model_points(tex, in.vcol, in.uv, fr, flags, in.world_pos, u.misc.x);
}

// A CoD2 stage, as dynamic_model.wgsl draws an entity's. The view looks down
// view space's -z, so the facing reads the world normal against that.
fn cod2_fragment(in: VsOut, tex: vec4<f32>) -> vec4<f32> {
    let stage = &stages[cur_stage].params;
    var lit: vec4<f32>;
    if ((stage.flags & F_OBJECTIVE) != 0u) {
        let fwd = (u.view_to_world * vec4<f32>(0.0, 0.0, -1.0, 0.0)).xyz;
        let c = objective_colour(tex, in.normal, fwd, u.misc.z);
        lit = vec4<f32>(c.rgb * u.misc.x, c.a);
    } else if ((stage.flags & F_COD2_PROBE) != 0u) {
        let fr = Cod2Frame(in.n0, in.t2, in.b2);
        // `r_specular` 0: as dynamic_model.wgsl's vs_main
        let no_spec = u.lights.ambient.w < -1.5 && u.misc.w != 0.0;
        let flags = select(stage.flags, stage.flags & ~F_COD2_SPEC, no_spec);
        // the eye: view space's origin in the world
        lit = cod2_probe_sided(u.lights, tex, in.vcol, in.uv, fr, in.half_angle, flags, false, 1.0, u.view_to_world[3].xyz, in.world_pos);
    } else {
        var c = stage.tint.rgb;
        if ((stage.flags & F_LIT) != 0u) {
            c = in.light * in.vcol.rgb;
        } else {
            if ((stage.flags & F_TINT_LIGHT) != 0u) {
                c = min(c * u.misc.x, vec3(1.0));
            }
            if ((stage.flags & (F_VERTEX_RGB | F_VERTEX_HALF)) == F_VERTEX_RGB) {
                c *= in.vcol.rgb;
            }
        }
        var a = tex.a * stage.tint.a;
        if ((stage.flags & F_VERTEX_ALPHA) != 0u) {
            a *= in.vcol.a;
        }
        lit = vec4<f32>(tex.rgb * c, a);
    }
    if (!alphafunc_pass(lit.a)) { discard; }
    return lit;
}

// `reflexsight.hlsl`'s pixel shader (cod4-client-view.md 4.5), divided by its
// alpha, as retail blends it premultiplied. The detail map's mask is left out.
fn reflex_fragment(in: VsOut) -> vec4<f32> {
    let flags = stages[cur_stage].params.flags;
    let m = sample_img(ent_records[in.rec].image, clamp(in.reflex_uv, vec2<f32>(0.0), vec2<f32>(1.0)), flags).r;
    let o = clamp(vec4<f32>(2.0 * m, 1.2 * (m - 0.2), 1.2 * (m - 0.2), 1.2 * m), vec4<f32>(0.0), vec4<f32>(1.0));
    if (o.a <= 0.0) { discard; }
    return vec4<f32>(min(o.rgb / o.a, vec3<f32>(1.0)), o.a);
}
