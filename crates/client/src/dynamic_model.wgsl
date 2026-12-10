// Snapshot entities: GPU-skinned xmodel instances in world space. A
// material stage is lit per vertex by its light set as retail's GL lighting
// does, or draws its constant or wave colour
// (cod11-light-grid-and-leaf-lights.md, section 13). A draw's instances
// are records (tables.wgsl's `ent_records`, found by `instance_index`): each
// names its instance, its stage's row in `stages` and its image.

struct Camera {
    view_proj: mat4x4<f32>,
    time_pad: vec4<f32>, // .x seconds since start; .y identityLight
    // xyz view origin; w fog mode: 0 off, 1 GL_EXP, 2 GL_LINEAR (configstring 12)
    eye_fog_mode: vec4<f32>,
    // rgb fog colour, a density (GL_EXP)
    fog_color_density: vec4<f32>,
    // x near, y far (GL_LINEAR); z 1: radial distance (CoD2); w the exp
    // fog's start distance (CoD4, 0 before it)
    fog_range: vec4<f32>,
    // xyz unit view forward; fog depth rides along it
    view_fwd: vec4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;
// CoD2's screen dynamic shadow (renderer::cod2_cookie::DynamicShadows), the
// share of the sun the shadow cookies leave, 1 where none reaches; a CoD2
// probe stage's sun takes it at the pixel (lib/lightprobe.hlsl's
// dynamicShadowSampler).
@group(0) @binding(17) var t_dyn_shadow: texture_2d<f32>;

// `tex2Dproj( dynamicShadowSampler, screenCoords )`: `sc` the vertex's
// [`screen_coords`].
fn dyn_shadow(sc: vec4<f32>) -> f32 {
    return textureSampleLevel(t_dyn_shadow, s_lin_clamp, sc.xy / sc.w, 0.0).r;
}

// `Transform_ClipSpacePosToTexCoords` (lib/transform.hlsl): the clip
// position to the screen's texture coordinates times w, for a projective
// read in the pixel.
fn screen_coords(clip: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(0.5 * (clip.x + clip.w), 0.5 * (clip.w - clip.y), 0.0, clip.w);
}

// All instances' bone matrices, world space. Slot 0 is the shared identity
// block (bind pose).
@group(2) @binding(0) var<storage, read> bones: array<mat4x4<f32>>;

// One GL light; `entity_light::GpuLight`.
// @region ent_light
struct EntLight {
    pos: vec4<f32>,      // w 0: xyz is the unit vector towards the light
    diffuse: vec4<f32>,  // w spot exponent
    ambient: vec4<f32>,  // w cosine of the spot cutoff, below -1 for none
    atten: vec4<f32>,    // constant, linear, quadratic
    spot_dir: vec4<f32>,
};
struct LightSet {
    ambient: vec4<f32>,  // light model ambient; w the light count, -1 a CoD2 probe
    lights: array<EntLight, 8>,
};
// @end ent_light
// The frame's light sets; an instance names its own.
@group(2) @binding(1) var<storage, read> light_sets: array<LightSet>;

// The drawn record's stage row: set at each entry point, read by the
// accessors below and through `&stages[cur_stage].params` at use.
var<private> cur_stage: u32;

// cod2_model.wgsl's and deform.wgsl's stage accessors.
fn stage_skip(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.skip[i];
}

fn map_normal(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_handle(stages[cur_stage].maps[0], uv, flags);
}

fn map_spec(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_handle(stages[cur_stage].maps[1], uv, flags);
}

fn map_detail(uv: vec2<f32>, flags: u32) -> vec4<f32> {
    return sample_handle(stages[cur_stage].maps[2], uv, flags);
}

fn specularity(uv: vec2<f32>) -> f32 {
    return img(IMG_SPECULARITY, s_lin_clamp, uv).r;
}

fn deform_kind(i: u32) -> u32 {
    return stages[cur_stage].params.deform_kinds[i];
}

fn deform_wave(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.deform[i];
}

fn deform_ext(i: u32) -> vec4<f32> {
    return stages[cur_stage].params.deform_ext[i];
}

// @region light_model
const F_AF_GT0: u32 = 16u;
const F_AF_LT128: u32 = 32u;
const F_AF_GE128: u32 = 48u;
// identityLighting, constLighting, wave: the tint scales by identityLight
const F_TINT_LIGHT: u32 = 4096u;
// lightingDiffuse: GL lighting from the light set
const F_LIT: u32 = 8192u;
// tcGen environment on bundle 0
const F_BUNDLE0_ENV: u32 = 16384u;
// renderer::STAGE_FLAG_VERTEX_RGB, _ALPHA, _RGB_HALF
const F_VERTEX_RGB: u32 = 1u;
const F_VERTEX_ALPHA: u32 = 2u;
const F_VERTEX_HALF: u32 = 1024u;
// renderer::STAGE_FLAG_FOG_BLACK, STAGE_FLAG_NOFOG
const F_FOG_BLACK: u32 = 2048u;
const F_NOFOG: u32 = 4194304u;
const ATEST128: f32 = 0.5019607843137255;
// renderer::STAGE_FLAG_AUTOSPRITE, _AUTOSPRITE2
const F_AUTOSPRITE: u32 = 1048576u;
const F_AUTOSPRITE2: u32 = 2097152u;
// renderer::DEFORM_COD2_FLAG in `deform_kinds.w`, which deform.wgsl never
// reads: a CoD2 `lprobe_flag*` stage (cod2_model.wgsl's `cod2_flap`)
const COD2_FLAG: u32 = 1u;

// @end light_model
// GL_LIGHTING's vertex colour: the light model ambient plus each light's
// attenuated ambient and diffuse, clamped to 1. White material, no
// specular, one-sided. A CoD2 probe set takes probe_lighting instead.
// The lights read from the buffer: a run-time index into a set copied by
// value put the whole set in scratch memory on RADV (cod4-client-perf.md
// 44).
fn gl_lighting(set_index: u32, p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let ambient = light_sets[set_index].ambient;
    if (ambient.w < 0.0) {
        return probe_lighting(light_sets[set_index], n);
    }
    var c = ambient.rgb;
    let count = min(u32(ambient.w), 8u);
    for (var i = 0u; i < count; i++) {
        let l = light_sets[set_index].lights[i];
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

// tcGen environment (RB_CalcEnvironmentTexCoords, CoDMP.exe 0x514d40): the
// unit vector to the eye reflected about the normal, both in the model's
// frame; s from its y, t from its z.
fn env_uv(to_eye: vec3<f32>, n: vec3<f32>) -> vec2<f32> {
    let v = normalize(to_eye);
    let r = 2.0 * dot(n, v) * n - v;
    return vec2<f32>(0.5 + 0.5 * r.y, 0.5 - 0.5 * r.z);
}

struct VsOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) world_pos: vec3<f32>,
    // GL's vertex colour, framebuffer units
    @location(3) light: vec3<f32>,
    // the colour the model stores (CoD2); white on CoD1's models
    @location(4) vcol: vec4<f32>,
    // a CoD2 probe stage's tangent frame and half vector (cod2_model.wgsl)
    @location(5) n0: vec3<f32>,
    @location(6) t2: vec3<f32>,
    @location(7) b2: vec3<f32>,
    @location(8) half_angle: vec3<f32>,
    @location(9) @interpolate(flat) light_set: u32,
    // the material clock, seconds (CoD2's gameTime.w)
    @location(10) game_time: f32,
    // CoD2's fog amount, per vertex as `Fog_VertexCalc` writes it
    // (cod2-client-perf.md 9); CoD1 and CoD4 fog per pixel
    @location(11) fog: f32,
    // CoD2's dynamic shadow lookup (`screen_coords`)
    @location(12) screen: vec4<f32>,
    // the draw's record (`ent_records`)
    @location(13) @interpolate(flat) rec: u32,
};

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
    let inst = ent_records[rec].instance;
    let model = instances[inst].transform;
    let m0 = model[0];
    let m1 = model[1];
    let m2 = model[2];
    let bone_base = instances[inst].bone_base;
    let light_set = instances[inst].light_set;
    let time_offset = instances[inst].time_offset;
    var p = vec4<f32>(0.0);
    var n = vec3<f32>(0.0);
    var t = vec3<f32>(0.0);
    var b = vec3<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        let m = bones[bone_base + bi[i]];
        p += bw[i] * (m * vec4<f32>(pos, 1.0));
        // rigid bone transforms, so the upper 3x3 is valid for normals
        let r = mat3x3<f32>(m[0].xyz, m[1].xyz, m[2].xyz);
        n += bw[i] * (r * normal);
        t += bw[i] * (r * tangent);
        b += bw[i] * (r * binormal);
    }
    // a CoD2 `lprobe_flag*` stage waves the posed model-space vertex
    // before the entity's transform, as `Flap` does before worldMatrix
    var col = vcol;
    let game_time = camera.time_pad.x + time_offset;
    if (stage.deform_kinds.w == COD2_FLAG) {
        let f = cod2_flap(p.xyz, n, t, b, uv, vcol, game_time);
        p = vec4<f32>(f.pos, 1.0);
        n = f.normal;
        col = f.vcol;
    }
    // a CoD4 `lp_flag_*` stage waves in model space too, and hands on the
    // vertex colour with alpha 1
    if (stage.deform_kinds.w == COD4_FLAG) {
        let f = cod4_flag_wave(p.xyz, n, t, b, uv, vcol.a, game_time);
        p = vec4<f32>(f.pos, 1.0);
        n = f.normal;
        b = f.binormal;
        col = vec4<f32>(vcol.rgb, 1.0);
    }
    // the deforms run on the posed model-space vertices, as on retail's
    // tess before the entity's transform
    let d = deform_vertex(p.xyz, n, uv, time_offset);
    p = vec4<f32>(d.pos, 1.0);
    n = d.normal;
    var world = model * p;
    // the sprites (renderer::encode_entity_sprite) step out in the entity's
    // frame, as retail's do (cod11-shader-scripts.md 8.1.1); the offset
    // shares no operation with the normal or the env axes, which would
    // otherwise join the invariant position and round apart
    let sprite = (stage.flags & (F_AUTOSPRITE | F_AUTOSPRITE2)) != 0u;
    if (sprite) {
        let rot = mat3x3<f32>(m0.xyz, m1.xyz, m2.xyz);
        world = world + vec4<f32>(rot * sprite_offset(rot, n, uv, tangent.x, stage.flags), 0.0);
    }
    var out: VsOut;
    out.clip = camera.view_proj * world;
    out.screen = screen_coords(out.clip);
    // rotation + translation, so the upper 3x3 is valid for the normal
    out.normal = (model * vec4<f32>(n, 0.0)).xyz;
    if (sprite) {
        out.normal = -camera.view_fwd.xyz;
    }
    var base = uv;
    if ((stage.flags & F_BUNDLE0_ENV) != 0u) {
        // world to the entity's frame (its axes are rigid)
        let to_local = transpose(mat3x3<f32>(normalize(m0.xyz), normalize(m1.xyz), normalize(m2.xyz)));
        base = env_uv(
            to_local * (camera.eye_fog_mode.xyz - world.xyz),
            normalize(to_local * out.normal),
        );
    }
    out.uv = stage.uv0 * vec3<f32>(base, 1.0);
    if (time_offset != 0.0) {
        // the stage's own clock runs `time_offset` further: a scroll
        // slides on, a rotate (RB_CalcRotateTexCoords, negated degrees)
        // turns on about the centre
        var uv = out.uv + vec2<f32>(stage.rate_s, stage.rate_t) * time_offset;
        if (stage.rate_rot != 0.0) {
            let a = radians(-stage.rate_rot * time_offset);
            let d = uv - vec2<f32>(0.5);
            uv = vec2<f32>(cos(a) * d.x - sin(a) * d.y, sin(a) * d.x + cos(a) * d.y) + vec2<f32>(0.5);
        }
        out.uv = uv;
    }
    out.world_pos = world.xyz;
    let ls = light_sets[light_set];
    // a probe stage lights per pixel and reads no vertex light
    if ((stage.flags & F_COD2_PROBE) == 0u) {
        out.light = gl_lighting(light_set, world.xyz, normalize(out.normal));
    }
    out.vcol = col;
    let rot = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz);
    let fr = cod2_frame(rot * n, rot * t, rot * b);
    out.n0 = fr.n0;
    out.t2 = fr.t2;
    out.b2 = fr.b2;
    out.half_angle = normalize(normalize(camera.eye_fog_mode.xyz - world.xyz) + ls.lights[1].diffuse.xyz);
    if (ls.ambient.w < -1.5) {
        // a CoD4 set (cod2_model.wgsl's `cod4_model`) reads the eye-to-surface vector
        out.half_angle = world.xyz - camera.eye_fog_mode.xyz;
    }
    out.light_set = light_set;
    out.rec = rec;
    out.game_time = game_time;
    if (camera.fog_range.z > 0.5) {
        out.fog = fog_amount(world.xyz);
    }
    out.uv = cod2_scroll(out.uv, stage.flags, out.game_time);
    return out;
}

// An entity sprite corner's step from its encoded centre or end midpoint,
// in the entity's frame: the view's axes brought in through the entity's
// axes (CoDMP.exe 0x514010) and made unit (0x51425b's 1 / |axis|), then
// autosprite's stamp corner (0x514080) or autosprite2's side across the
// axis `n` (0x514330), `r` its half-width or signed half end; `flags` the
// stage's.
fn sprite_offset(rot: mat3x3<f32>, n: vec3<f32>, uv: vec2<f32>, r: f32, flags: u32) -> vec3<f32> {
    let to_local = transpose(rot);
    if ((flags & F_AUTOSPRITE) != 0u) {
        let vp = camera.view_proj;
        let right = normalize(to_local * vec3<f32>(vp[0].x, vp[1].x, vp[2].x));
        let up = normalize(to_local * vec3<f32>(vp[0].y, vp[1].y, vp[2].y));
        return right * ((2.0 * uv.x - 1.0) * r) + up * ((1.0 - 2.0 * uv.y) * r);
    }
    let c = cross(n, to_local * camera.view_fwd.xyz);
    if (dot(c, c) > 0.0) {
        return normalize(c) * r;
    }
    return vec3<f32>(0.0);
}

// glFog GL_EXP / GL_LINEAR factors (see shader.wgsl); depth along the view
// forward, the fixed-function fog coordinate without GL_NV_fog_distance.
fn fog_amount(world_pos: vec3<f32>) -> f32 {
    let mode = camera.eye_fog_mode.w;
    if (mode == 0.0) {
        return 0.0;
    }
    var d = max(dot(world_pos - camera.eye_fog_mode.xyz, camera.view_fwd.xyz), 0.0);
    // CoD2's fog runs on the radial distance (fog_range.z 1; fogcalc.hlsl)
    if (camera.fog_range.z > 0.5) {
        d = length(world_pos - camera.eye_fog_mode.xyz);
    }
    if (mode == 1.0) {
        return 1.0 - exp(-camera.fog_color_density.a * max(d - camera.fog_range.w, 0.0));
    }
    let span = max(camera.fog_range.y - camera.fog_range.x, 0.0001);
    return clamp((d - camera.fog_range.x) / span, 0.0, 1.0);
}

// A stage's colour before fog: the texel times the light set's colour
// (`lightingDiffuse`) or the tint, times the model's vertex colour where
// the stage reads it. A CoD2 probe's light multiplies the vertex colour
// too: `lprobe*.hlsl` light `colour map * vertex colour` (cod2-materials.md
// 9.2). `rgbGen vertex` (the half) stays the tint: no CoD1 model stores a
// colour.
// @region stage_colour
fn stage_colour(tex: vec4<f32>, light: vec3<f32>, vcol: vec4<f32>, flags: u32, tint: vec4<f32>, identity: f32) -> vec4<f32> {
    var c: vec3<f32>;
    if ((flags & F_LIT) != 0u) {
        c = light * vcol.rgb;
    } else {
        c = tint.rgb;
        if ((flags & F_TINT_LIGHT) != 0u) {
            c = min(c * identity, vec3(1.0));
        }
        if ((flags & (F_VERTEX_RGB | F_VERTEX_HALF)) == F_VERTEX_RGB) {
            c *= vcol.rgb;
        }
    }
    var a = tex.a * tint.a;
    if ((flags & F_VERTEX_ALPHA) != 0u) {
        a *= vcol.a;
    }
    return vec4<f32>(tex.rgb * c, a);
}

// @end stage_colour
// alphaFunc decode of the stage's `flags`, as shader.wgsl's; GE128 carries
// both low bits.
fn alphafunc_pass(a: f32, flags: u32) -> bool {
    if ((flags & F_AF_GE128) == F_AF_GE128) {
        return a >= ATEST128;
    }
    if ((flags & F_AF_LT128) != 0u) {
        return a < ATEST128;
    }
    if ((flags & F_AF_GT0) != 0u) {
        return a > 0.0;
    }
    return true;
}

// @region light_float
// The light set `fs_main` draws with, for `light_float`.
var<private> frag_light_set: u32;

// Float `i` (4 or past) of the drawn light set (cod2_model.wgsl's
// `ent_light_float`), read from the buffer.
fn light_float(i: u32) -> f32 {
    return ent_light_float(light_sets[frag_light_set].lights[(i - 4u) / 20u], (i - 4u) % 20u);
}
// @end light_float

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    cur_stage = ent_records[in.rec].stage;
    let stage = &stages[cur_stage].params;
    frag_light_set = in.light_set;
    let tex = sample_handle(ent_records[in.rec].image, in.uv, stage.flags);
    var lit: vec4<f32>;
    if ((stage.flags & F_OBJECTIVE) != 0u) {
        let c = objective_colour(tex, in.normal, camera.view_fwd.xyz, in.game_time);
        lit = vec4<f32>(c.rgb * camera.time_pad.y, c.a);
    } else if ((stage.flags & F_COD2_PROBE) != 0u) {
        let fr = Cod2Frame(in.n0, in.t2, in.b2);
        let flag = stage.deform_kinds.w == COD2_FLAG;
        // a CoD4 set (ambient.w -2) reads no dynamic shadow
        var dyn = 1.0;
        if (light_sets[in.light_set].ambient.w >= -1.5) {
            dyn = dyn_shadow(in.screen);
        }
        lit = cod2_probe_sided(light_sets[in.light_set], tex, in.vcol, in.uv, fr, in.half_angle, stage.flags, flag, dyn, camera.eye_fog_mode.xyz);
    } else {
        lit = stage_colour(tex, in.light, in.vcol, stage.flags, stage.tint, camera.time_pad.y);
    }
    let a = lit.a;
    if (!alphafunc_pass(a, stage.flags)) { discard; }
    var rgb = lit.rgb;
    if ((stage.flags & F_SUN_SHADOW) != 0u) {
        rgb *= sun_shadow(in.world_pos, in.normal, camera.eye_fog_mode.xyz);
    }
    // CoD2 (fog_range.z 1) keeps a no-fog material clear and fades an
    // additive one to black (RB_SetIteratorFog); CoD1 fogs every model
    if (camera.fog_range.z > 0.5) {
        if ((stage.flags & F_NOFOG) != 0u) {
            return vec4<f32>(rgb, a);
        }
        if ((stage.flags & F_FOG_BLACK) != 0u) {
            return vec4<f32>(rgb * (1.0 - in.fog), a);
        }
        return vec4<f32>(mix(rgb, camera.fog_color_density.rgb, in.fog), a);
    }
    return vec4<f32>(mix(rgb, camera.fog_color_density.rgb, fog_amount(in.world_pos)), a);
}

// The depth prepass's `floatZ` write on a CoD4 frame a feather reads
// (cod2_world.wgsl's `fs_floatz`): an opaque first stage's view depth,
// after its alpha test where it has one.
override FLOATZ_NEAR: f32 = 4.0;
override FLOATZ_FAR: f32 = 60000.0;

@fragment
fn fs_floatz(in: VsOut) -> @location(0) vec4<f32> {
    cur_stage = ent_records[in.rec].stage;
    let stage = &stages[cur_stage].params;
    if ((stage.flags & (F_AF_GT0 | F_AF_LT128)) != 0u) {
        let tex = sample_handle(ent_records[in.rec].image, in.uv, stage.flags);
        // fs_main's alpha: a probe stage's (cod2_probe_sided, cod4_model)
        // or a plain one's
        var a = stage_colour(tex, in.light, in.vcol, stage.flags, stage.tint, 1.0).a;
        if ((stage.flags & F_COD2_PROBE) != 0u) {
            a = select(1.0, tex.a * in.vcol.a, (stage.flags & F_COD2_ALPHA) != 0u);
        }
        if (!alphafunc_pass(a, stage.flags)) {
            discard;
        }
    }
    let n = FLOATZ_NEAR;
    let f = FLOATZ_FAR;
    return vec4<f32>(f * n / (f - in.clip.z * (f - n)), 0.0, 0.0, 0.0);
}
