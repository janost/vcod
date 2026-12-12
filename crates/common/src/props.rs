//! `misc_model` props from the BSP entity lump: baked to world space in the
//! map vertex format with their lighting in the vertex colour, so they draw
//! through the map pipeline (`build`), and their collision surfaces for the
//! collision world (`static_models`; CoD2's `collision_tris`).

use crate::asset_source::{AssetSource, RawFile};
use crate::bsp;
use crate::collision::{ModelSurf, ModelTri, StaticModel, StaticModels};
use crate::deform;
use crate::mapworld::{DrawVert, MapWorld};
use crate::mesh::IndexRange;
use crate::model;
use crate::shader::Sprite;
use crate::static_light::{self, ModelLights, StaticLighting};
use glam::{Mat3, Vec3};
use std::collections::{BTreeMap, HashMap};

/// One `misc_model` placement.
#[derive(Debug, PartialEq)]
pub struct Placement {
    /// xmodel entry name, `xmodel/` prefix stripped.
    pub model: String,
    pub origin: Vec3,
    /// Quake pitch, yaw, roll in degrees (see `rotation`).
    pub angles: Vec3,
    /// Per-axis scale the client draws at: `modelscale_vec`, else
    /// `modelscale`.
    pub scale: Vec3,
    /// Per-axis scale the engine's clip map loads the model at: the later
    /// of the two keys in the block (xmodel-v14-format.md 5.3.2.2).
    pub clip_scale: Vec3,
    /// `lightingPrecalc`, clamped to 0..1; white when absent.
    pub precalc: Vec3,
    /// The entity block's keys as the map spells them (CoD2's `gndLt` and
    /// light scales read them).
    pub keys: HashMap<String, String>,
}

/// Retail's static-model loader skips every `xmodel/shadow_*` placement
/// (`strnicmp`, 0x4dbae0): those models only cast the compiler's lightmap
/// shadows and are never drawn (cod11-light-grid-and-leaf-lights.md 1).
pub fn is_unregistered(model: &str) -> bool {
    model
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("shadow_"))
}

/// One prop draw batch: every triangle in the map that uses this skin, or
/// one placement's when the skin reflects.
pub struct Batch {
    /// Skin filename with extension under `skins/`, not a `textures/` material
    /// path; resolves through `assets::load_skin_image`.
    pub skin: String,
    pub first_index: u32,
    pub index_count: u32,
    /// A reflecting skin's placement: its model's left and up axes in the
    /// world, which `tcGen environment` reflects in (CoDMP.exe 0x505580
    /// draws a static model's own vertices in its frame).
    pub model_axes: Option<[[f32; 3]; 2]>,
}

/// What `build` needs from the shader a skin draws with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SkinDraw {
    /// Deformed into sprites; their quads are encoded here (`deform`).
    pub sprite: Option<Sprite>,
    /// Takes `tcGen environment`: batched per placement.
    pub reflects: bool,
    /// Draws its model's own vertex colours, unlit: a CoD2 material with no
    /// light probe technique (a `vertcol_mul` decal, an `effect_add` glow),
    /// whose stage reads the colour the xmodelsurfs store
    /// (cod2-materials.md 9).
    pub model_colour: bool,
    /// A CoD2 `ambient_*` set: a static model takes `lprobe_smc_amb`, its
    /// light at the model's centre and the sun without `N.L`
    /// (cod2-materials.md 9.2).
    pub ambient: bool,
    /// A CoD2 material drawn per pixel by its static model technique
    /// (`lprobe_smc*`, cod2-materials.md 9.6): its vertices keep the
    /// model's colours and its light is the client's, not baked.
    pub smodel: bool,
    /// Drawn by no static model technique (a CoD2 `objective` set, which
    /// names none; cod2-materials.md 9.2): its surfaces are left out.
    pub skip: bool,
}

/// All props of a map, ready to append to the map's vertex/index buffers.
pub struct Props {
    pub verts: Vec<DrawVert>,
    /// Per vertex, index-aligned with `verts`: its placement's index into
    /// `placements(entities)`.
    pub vert_placement: Vec<u32>,
    /// Per vertex: its skin is `lightingDiffuse`, lit from the map.
    pub vert_lit: Vec<bool>,
    /// Per vertex, the normal its colour is lit with: the scaled axis
    /// renormalised, as retail lights it (0x4e57e0).
    pub vert_lit_normal: Vec<[f32; 3]>,
    /// Per vertex, the colour its model stores (white on v14), which a CoD2
    /// probe technique multiplies its light by.
    pub vert_colour: Vec<[u8; 4]>,
    /// Per vertex: its skin is [`SkinDraw::ambient`].
    pub vert_ambient: Vec<bool>,
    /// Per vertex: its skin is [`SkinDraw::smodel`].
    pub vert_smodel: Vec<bool>,
    /// Per vertex, the model's tangent and binormal turned into the world
    /// as the normal is (zero on v14, which stores none).
    pub vert_tangent: Vec<[[f32; 3]; 2]>,
    /// Relative to `verts`; the renderer rebases them onto the combined buffer.
    pub indices: Vec<u32>,
    pub batches: Vec<Batch>,
    /// (placement index, LOD, range) for every placement/LOD/skin triple;
    /// `batch` indexes `batches`.
    pub ranges: Vec<(u32, u8, IndexRange)>,
    /// World AABB of LOD 0 per placement, index-aligned with
    /// `placements(entities)`.
    pub bounds: Vec<(Vec3, Vec3)>,
    /// Per placement, what its LOD is picked from.
    pub lods: Vec<PropLod>,
}

/// A placement's LOD inputs: the refEntity origin and scale retail's static
/// model draws with, and the model's LOD table (`Model::lod_dists`, empty
/// for a placement that draws nothing). docs/research/xmodel-v14-format.md,
/// "LOD selection".
#[derive(Clone, Debug, Default)]
pub struct PropLod {
    pub origin: Vec3,
    /// The largest `modelscale` axis, 0 when unscaled (CoDMP.exe 0x504b55).
    pub scale: f32,
    pub dists: Vec<f32>,
}

/// Q3 `AnglesToAxis` (code/game/q_math.c): `Rz(yaw) * Ry(pitch) * Rx(roll)`,
/// with PITCH/YAW/ROLL at indices 0/1/2. Pinned by `rotation_matches_q3_angles_to_axis`.
pub fn rotation(angles: Vec3) -> Mat3 {
    Mat3::from_rotation_z(angles.y.to_radians())
        * Mat3::from_rotation_y(angles.x.to_radians())
        * Mat3::from_rotation_x(angles.z.to_radians())
}

/// A scale key's value as retail keeps it, zero included: CoDMP.exe's and
/// `cod_lnxded`'s key reads test none for 0, the clip loader does
/// ([`static_model_error`], xmodel-v14-format.md 5.3.2.1). A
/// non-finite one, which Rust's parse takes and the C reads do not, is 1.
fn finite_or_one(v: f32) -> f32 {
    if v.is_finite() { v } else { 1.0 }
}

/// Every `misc_model`. Other classnames with a `model` key (spawn points name
/// `xmodel/airborne`) are not world geometry.
pub fn placements(entities: &str) -> Vec<Placement> {
    let mut out = Vec::new();
    for pairs in bsp::entity_block_pairs(entities) {
        let e = bsp::field_view(&pairs);
        if e.get("classname").map(String::as_str) != Some("misc_model") {
            continue;
        }
        // some values spell paths with '\'
        let Some(model) = e.get("model").map(|m| m.replace('\\', "/")) else {
            continue;
        };
        let Some(model) = model.strip_prefix("xmodel/") else {
            log::warn!("misc_model references non-xmodel '{model}', skipping it");
            continue;
        };

        let origin = e
            .get("origin")
            .and_then(|s| bsp::parse_vec3(s))
            .unwrap_or([0.0; 3]);
        // "angles" is the full triple; a bare "angle" is a yaw-only shorthand
        let angles = e
            .get("angles")
            .and_then(|s| bsp::parse_vec3(s))
            .or_else(|| {
                let yaw: f32 = e.get("angle")?.trim().parse().ok()?;
                Some([0.0, yaw, 0.0])
            })
            .unwrap_or([0.0; 3]);
        // "modelscale" seeds all axes, then "modelscale_vec" overwrites
        // them, as CoDMP.exe's drawn-model pass 0x4dbae0 does
        // (cod11-gsc-object-model.md, "The order of a block's keys"). Retail
        // maps carry both keys. `modelscale` is read with `atof`, so
        // mp_uo_stanjel's "1.25'" is 1.25 (xmodel-v14-format.md 5.3.2).
        let uniform = e
            .get("modelscale")
            .map_or(1.0, |s| finite_or_one(crate::text::atof(s) as f32));
        let scale = e
            .get("modelscale_vec")
            .and_then(|s| bsp::parse_vec3(s))
            .map_or([uniform; 3], |v| v.map(finite_or_one));
        let mut clip_scale = [1.0; 3];
        for (k, v) in &pairs {
            clip_scale_key(&mut clip_scale, k, v);
        }
        let precalc = e
            .get("lightingprecalc")
            .and_then(|s| bsp::parse_vec3(s))
            .map_or(Vec3::ONE, |c| {
                Vec3::from_array(c).clamp(Vec3::ZERO, Vec3::ONE)
            });

        out.push(Placement {
            model: model.to_string(),
            origin: Vec3::from_array(origin),
            angles: Vec3::from_array(angles),
            scale: Vec3::from_array(scale),
            clip_scale: Vec3::from_array(clip_scale),
            precalc,
            keys: e,
        });
    }
    out
}

/// One pair's turn at the clip map's scale: `modelscale_vec` and
/// `modelscale` both write all three axes, so the later key wins
/// (xmodel-v14-format.md 5.3.2.2). False for any other key.
fn clip_scale_key(scale: &mut [f32; 3], key: &str, value: &str) -> bool {
    if key.eq_ignore_ascii_case("modelscale_vec") {
        if let Some(v) = bsp::parse_vec3(value) {
            *scale = v.map(finite_or_one);
        }
    } else if key.eq_ignore_ascii_case("modelscale") {
        *scale = [finite_or_one(crate::text::atof(value) as f32); 3];
    } else {
        return false;
    }
    true
}

/// The text the CoD1 clip map load drops with on a bad `misc_model`, as
/// every engine's `CM_LoadMap` pass and its loader test it
/// (xmodel-v14-format.md 5.3.2.3): each block whose `classname` is
/// `misc_model` without case, in entity order, up to the first empty key or
/// value, which ends the pass. The name is the `model` buffer past its
/// seventh byte; then each clip scale axis at 0, x before y before z. `uo`
/// takes United Offensive's name text, which adds the block's origin.
pub fn static_model_error(entities: &str, uo: bool) -> Option<String> {
    // The pass's `model` buffer: `{` clears only its first byte, so a value
    // under eight bytes, or none, leaves the name an earlier block wrote.
    // Retail's buffer starts as stack garbage; this one starts empty.
    let mut buf: Vec<u8> = Vec::new();
    for pairs in bsp::entity_block_pairs(entities) {
        if let Some(b) = buf.first_mut() {
            *b = 0;
        }
        let (mut tested, mut ended) = (false, false);
        let mut origin = [0.0; 3];
        let mut scale = [1.0; 3];
        for (k, v) in &pairs {
            if k.is_empty() || v.is_empty() {
                ended = true;
                break;
            }
            if clip_scale_key(&mut scale, k, v) {
                continue;
            }
            if k.eq_ignore_ascii_case("classname") {
                tested |= v.eq_ignore_ascii_case("misc_model");
            } else if k.eq_ignore_ascii_case("model") {
                // `strcpy`
                let n = v.len() + 1;
                if buf.len() < n {
                    buf.resize(n, 0);
                }
                buf[..v.len()].copy_from_slice(v.as_bytes());
                buf[v.len()] = 0;
            } else if k.eq_ignore_ascii_case("origin")
                && let Some(o) = bsp::parse_vec3(v)
            {
                origin = o;
            }
        }
        if tested {
            let name = buf.get(7..).unwrap_or_default();
            let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
            if name.is_empty() {
                return Some(match uo {
                    true => format!(
                        "Invalid static model name @ {:.6} {:.6} {:.6}",
                        origin[0], origin[1], origin[2]
                    ),
                    false => "Invalid static model name".to_string(),
                });
            }
            if let Some(axis) = scale.iter().position(|&s| s == 0.0) {
                return Some(format!(
                    "Static model [{}] has {} scale of 0.0",
                    String::from_utf8_lossy(name),
                    ["x", "y", "z"][axis]
                ));
            }
        }
        if ended {
            return None;
        }
    }
    None
}

/// Scale, rotate, translate. Normals use the inverse-transpose (`R * S⁻¹`) so
/// a non-uniform `modelscale_vec` doesn't skew them; with an axis at 0 it
/// takes the cofactors, which keep the flattened model's face normal. The
/// colour is filled in by `build` once the lighting is known.
fn bake(p: &Placement, rot: Mat3, v: &model::Vertex) -> DrawVert {
    let pos = rot * (p.scale * Vec3::from_array(v.pos)) + p.origin;
    let s = p.scale;
    let n = Vec3::from_array(v.normal);
    let normal = rot
        * if s.cmpne(Vec3::ZERO).all() {
            n / s
        } else {
            n * Vec3::new(s.y * s.z, s.x * s.z, s.x * s.y)
        };
    DrawVert {
        pos: pos.to_array(),
        uv: v.uv,
        // props have no lightmap; the renderer binds the white 1x1 page
        lm_uv: [0.0, 0.0],
        normal: normal.normalize_or_zero().to_array(),
        color: [255; 4],
    }
}

/// How a prop skin's stage colours its vertices: the `rgbGen` of its
/// `shadertypes/model/<type>.stype`, `<type>` being the skin name before
/// `@`. A skin without one is an implicit model skin, `lightingDiffuse`
/// (0x4fc440).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SkinGen {
    Diffuse,
    Precalc,
    IdentityLighting,
    ConstLighting(Vec3),
    /// Anything else (`wave`): drawn with the precalc colour.
    Other,
    /// The model's own vertex colours ([`SkinDraw::model_colour`]).
    Model,
}

/// The first stage `rgbGen` in a shader body.
pub fn parse_skin_gen(text: &str) -> SkinGen {
    let mut toks = text
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .flat_map(str::split_whitespace);
    while let Some(t) = toks.next() {
        if !t.eq_ignore_ascii_case("rgbgen") {
            continue;
        }
        let Some(kind) = toks.next() else { break };
        return match kind.to_ascii_lowercase().as_str() {
            "lightingdiffuse" => SkinGen::Diffuse,
            "lightingprecalc" => SkinGen::Precalc,
            "identitylighting" => SkinGen::IdentityLighting,
            "constlighting" => {
                let v: Vec<f32> = toks
                    .by_ref()
                    .skip_while(|t| *t == "(")
                    .take(3)
                    .filter_map(|t| t.parse().ok())
                    .collect();
                match v[..] {
                    [r, g, b] => SkinGen::ConstLighting(Vec3::new(r, g, b)),
                    _ => SkinGen::Other,
                }
            }
            _ => SkinGen::Other,
        };
    }
    SkinGen::Other
}

fn skin_gen(fs: &dyn AssetSource, skin: &str) -> SkinGen {
    let Some(kind) = skin_type(skin) else {
        return SkinGen::Diffuse;
    };
    match fs.load::<RawFile>(&format!("shadertypes/model/{kind}.stype")) {
        Ok(file) => parse_skin_gen(&file.text()),
        Err(_) => SkinGen::Diffuse,
    }
}

/// Each distinct model of `names`, loaded on every core. A model that
/// fails to load is warned once, in first-named order, and its placements
/// dropped.
fn load_models<'a>(
    fs: &dyn AssetSource,
    names: impl IntoIterator<Item = &'a str>,
) -> HashMap<String, Option<model::Model>> {
    let mut seen = std::collections::HashSet::new();
    let distinct: Vec<&str> = names.into_iter().filter(|n| seen.insert(*n)).collect();
    let loaded = crate::laps::par_map(&distinct, |name| model::load(fs, name));
    distinct
        .into_iter()
        .zip(loaded)
        .map(|(name, m)| {
            let m = m
                .map_err(|e| log::warn!("prop {name}: {e:#}, skipping its placements"))
                .ok();
            (name.to_string(), m)
        })
        .collect()
}

/// Bakes every placed prop into world geometry, one batch per skin,
/// lit from the map's lights. `lighting` keeps the grid samples it filled,
/// which entity models go on to share.
/// `skin_draw` says how each skin's shader deforms and reflects.
pub fn build(
    fs: &dyn AssetSource,
    bsp: &MapWorld,
    lighting: &mut StaticLighting,
    skin_draw: &dyn Fn(&str) -> SkinDraw,
) -> Props {
    build_placed(
        fs,
        &Placed::load_drawn(fs, &bsp.entities),
        lighting,
        skin_draw,
    )
}

/// [`build`] off `placed`, loaded from the same map's entity string: a
/// client load that also builds its collision decodes each prop once.
pub fn build_placed(
    fs: &dyn AssetSource,
    placed: &Placed,
    lighting: &mut StaticLighting,
    skin_draw: &dyn Fn(&str) -> SkinDraw,
) -> Props {
    build_with(fs, placed, Some(lighting), skin_draw, MAX_PROP_VERTS)
}

/// The name `R_FindShader` (CoDMP.exe 0x4fc5c0) looks a model skin up by:
/// everything before the first `.`.
fn skin_lookup_name(skin: &str) -> &str {
    skin.split('.').next().unwrap_or(skin)
}

/// The script block a model skin resolves to: the model loader formats
/// `"skins/%s"` (CoDMP.exe 0x504352) and `R_FindShader` cuts the name at
/// the first `.`. A name whose cut holds an `@` takes its `.stype` instead
/// and never looks a script up (shader doc 8.2).
pub fn skin_script(skin: &str) -> Option<String> {
    let stem = skin_lookup_name(skin);
    (!stem.contains('@')).then(|| format!("skins/{stem}"))
}

/// Whether the cut name holds an `@`, so `R_FindShader` builds it from a
/// `.stype` (0x4fc0c0) and never from a script or the implicit skin.
pub fn is_typed_skin(skin: &str) -> bool {
    skin_lookup_name(skin).contains('@')
}

/// `<type>` of a `<type>@<image>` skin, lowercased: what lies between the
/// last slash and the last `@` of the cut name (0x4fc0c0); `None` without
/// an `@` there, or with a slash after it, which retail refuses ("found '/'
/// or '\' after '@'").
pub fn skin_type(skin: &str) -> Option<String> {
    let stem = skin_lookup_name(skin);
    let at = stem.rfind('@')?;
    if stem[at..].contains(['/', '\\']) {
        return None;
    }
    let start = stem[..at].rfind(['/', '\\']).map_or(0, |i| i + 1);
    Some(stem[start..at].to_ascii_lowercase())
}

/// vcod's cap on the vertices [`build`] bakes for one map, a dozen times
/// the most a stock map bakes (mp_hurtgen, about 670k): a map's entity
/// lump names any number of placements.
const MAX_PROP_VERTS: usize = 8 << 20;

/// A batch's skin, and its placement when the skin reflects.
type GroupKey = (String, Option<u32>);

/// [`build`] baking no more than `max_verts` vertices: a placement past
/// them is skipped as an unloadable model is.
fn build_with(
    fs: &dyn AssetSource,
    placed: &Placed,
    mut lighting: Option<&mut StaticLighting>,
    skin_draw: &dyn Fn(&str) -> SkinDraw,
    max_verts: usize,
) -> Props {
    let (placements, cache) = (&placed.placements, &placed.models);
    let mut gens: HashMap<String, SkinGen> = HashMap::new();
    let mut draws: HashMap<String, SkinDraw> = HashMap::new();
    // (placement, vertex range, gen) per surface, and the normal each
    // vertex is lit with: retail's, the scaled axis renormalised
    let mut surf_runs: Vec<(usize, usize, usize, SkinGen)> = Vec::new();
    let mut lit_normals: Vec<Vec3> = Vec::new();
    let mut verts: Vec<DrawVert> = Vec::new();
    let mut vert_placement: Vec<u32> = Vec::new();
    let mut vert_lit: Vec<bool> = Vec::new();
    let mut vert_colour: Vec<[u8; 4]> = Vec::new();
    let mut vert_ambient: Vec<bool> = Vec::new();
    let mut vert_smodel: Vec<bool> = Vec::new();
    let mut vert_tangent: Vec<[[f32; 3]; 2]> = Vec::new();
    let mut groups: BTreeMap<GroupKey, Vec<u32>> = BTreeMap::new();
    let mut drawn = 0usize;

    // per placement and LOD: skin -> (offset in the group, count); plus bounds
    let mut runs: Vec<(u32, u8, GroupKey, u32, u32)> = Vec::new();
    let mut bounds: Vec<(Vec3, Vec3)> = Vec::new();
    let mut lods: Vec<PropLod> = Vec::new();
    for (pi, p) in placements.iter().enumerate() {
        let mut lod = PropLod {
            origin: p.origin,
            scale: if p.scale == Vec3::ONE {
                0.0
            } else {
                p.scale.max_element()
            },
            dists: Vec::new(),
        };
        // a scale of 0 zeroes every axis row (CoDMP.exe 0x504b71..0x504bbc):
        // retail's triangles collapse onto the origin and nothing shows
        if is_unregistered(&p.model) || p.scale == Vec3::ZERO {
            bounds.push((Vec3::ZERO, Vec3::ZERO));
            lods.push(lod);
            continue;
        }
        let Some(model) = &cache[&p.model] else {
            bounds.push((Vec3::ZERO, Vec3::ZERO));
            lods.push(lod);
            continue;
        };
        let n: usize = model
            .lods
            .iter()
            .flat_map(|l| &l.surfaces)
            .map(|s| s.verts.len())
            .sum();
        if verts.len() + n > max_verts {
            log::warn!(
                "props: {} past {max_verts} baked vertices, not drawn",
                p.model
            );
            bounds.push((Vec3::ZERO, Vec3::ZERO));
            lods.push(lod);
            continue;
        }
        drawn += 1;
        lod.dists = model.lod_dists();
        lods.push(lod);
        let rot = rotation(p.angles);
        let mut lo = Vec3::INFINITY;
        let mut hi = Vec3::NEG_INFINITY;
        // a placement's surfaces sharing a skin land consecutively in that
        // skin's group, so one (offset, count) per LOD and skin stays contiguous
        let mut this: HashMap<(u8, GroupKey), (u32, u32)> = HashMap::new();
        let meshes = model.lods.iter().map(|l| (&l.surfaces, &l.materials));
        for (li, (surfaces, materials)) in meshes.enumerate() {
            for surf in surfaces {
                let Some(skin) = materials.get(surf.material) else {
                    continue;
                };
                let base = verts.len() as u32;
                let draw = *draws.entry(skin.clone()).or_insert_with(|| skin_draw(skin));
                if draw.skip {
                    continue;
                }
                for v in &surf.verts {
                    let mut dv = bake(p, rot, v);
                    if draw.model_colour || draw.smodel {
                        dv.color = v.color;
                    }
                    vert_colour.push(v.color);
                    vert_ambient.push(draw.ambient);
                    vert_smodel.push(draw.smodel);
                    vert_tangent.push([
                        (rot * Vec3::from_array(v.tangent)).to_array(),
                        (rot * Vec3::from_array(v.binormal)).to_array(),
                    ]);
                    if li == 0 {
                        lo = lo.min(Vec3::from(dv.pos));
                        hi = hi.max(Vec3::from(dv.pos));
                    }
                    verts.push(dv);
                    vert_placement.push(pi as u32);
                    lit_normals
                        .push((rot * (p.scale * Vec3::from_array(v.normal))).normalize_or_zero());
                }
                let sg = match draw.model_colour || draw.smodel {
                    true => SkinGen::Model,
                    false => *gens
                        .entry(skin.clone())
                        .or_insert_with(|| skin_gen(fs, skin)),
                };
                vert_lit.resize(verts.len(), sg == SkinGen::Diffuse);
                surf_runs.push((pi, base as usize, verts.len(), sg));
                let mut idx: Vec<u32> = surf.indices.iter().map(|&i| base + i as u32).collect();
                match draw.sprite {
                    Some(Sprite::Auto) => {
                        idx = deform::encode_autosprite(&mut verts[base as usize..], base)
                    }
                    Some(Sprite::Auto2) => {
                        deform::encode_autosprite2(&mut verts[base as usize..], &idx, base)
                    }
                    None => {}
                }
                let key = (skin.clone(), draw.reflects.then_some(pi as u32));
                let group = groups.entry(key.clone()).or_default();
                let run = this
                    .entry((li as u8, key))
                    .or_insert((group.len() as u32, 0));
                run.1 += idx.len() as u32;
                group.extend(idx);
            }
        }
        for ((li, key), (offset, count)) in this {
            runs.push((pi as u32, li, key, offset, count));
        }
        bounds.push(if lo.x <= hi.x {
            (lo, hi)
        } else {
            (Vec3::ZERO, Vec3::ZERO)
        });
    }

    // Retail registers static models onto a list it then lights head first,
    // so in reverse entity order; that order fills the grid cache.
    let mut model_lights: Vec<Option<ModelLights>> = vec![None; placements.len()];
    if let Some(l) = lighting.as_mut() {
        let t = std::time::Instant::now();
        for pi in (0..placements.len()).rev() {
            let (lo, hi) = bounds[pi];
            if lo == hi {
                continue;
            }
            model_lights[pi] = Some(l.model_lights((lo + hi) * 0.5));
        }
        log::info!(
            "props: lit in {:.0} ms, {} light grid samples traced",
            t.elapsed().as_secs_f64() * 1000.0,
            l.misses
        );
    }
    // Vertex alpha 255 marks a `lightingDiffuse` skin, which dynamic lights
    // relight (the client's `prop_relight`); the other gens read 0,
    // but a model's own colours keep the alpha they store, as a CoD2 lit
    // model's do once the client lights it from the grid (its `_a`
    // techniques output it; cod2-materials.md 9.2).
    let identity = static_light::identity_byte();
    for (pi, first, end, sg) in surf_runs {
        let p = &placements[pi];
        let precalc = static_light::precalc_byte;
        if sg == SkinGen::Model {
            continue;
        }
        for (v, n) in verts[first..end].iter_mut().zip(&lit_normals[first..end]) {
            v.color = match sg {
                SkinGen::Diffuse => match (&lighting, &model_lights[pi]) {
                    (Some(l), Some(m)) => l.vertex_color(m, Vec3::from(v.pos), *n),
                    _ => [identity, identity, identity, 255],
                },
                SkinGen::IdentityLighting => [identity, identity, identity, 0],
                SkinGen::ConstLighting(c) => [precalc(c.x), precalc(c.y), precalc(c.z), 0],
                SkinGen::Precalc | SkinGen::Other | SkinGen::Model => [
                    precalc(p.precalc.x),
                    precalc(p.precalc.y),
                    precalc(p.precalc.z),
                    0,
                ],
            };
        }
    }

    let mut indices = Vec::new();
    let mut batches = Vec::new();
    let mut batch_of: HashMap<GroupKey, (u32, u32)> = HashMap::new();
    for (key, idx) in groups {
        batch_of.insert(key.clone(), (batches.len() as u32, indices.len() as u32));
        let (skin, placement) = key;
        batches.push(Batch {
            skin,
            first_index: indices.len() as u32,
            index_count: idx.len() as u32,
            model_axes: placement.map(|pi| {
                let rot = rotation(placements[pi as usize].angles);
                [rot.y_axis.to_array(), rot.z_axis.to_array()]
            }),
        });
        indices.extend(idx);
    }
    let ranges = runs
        .into_iter()
        .map(|(pi, li, key, offset, count)| {
            let (batch, first) = batch_of[&key];
            (
                pi,
                li,
                IndexRange {
                    batch,
                    first: first + offset,
                    count,
                },
            )
        })
        .collect();
    log::info!(
        "props: {drawn}/{} placements over {} models, {} vertices in {} skin batches",
        placements.len(),
        cache.values().filter(|m| m.is_some()).count(),
        verts.len(),
        batches.len()
    );
    Props {
        verts,
        vert_placement,
        vert_lit,
        vert_lit_normal: lit_normals.iter().map(|n| n.to_array()).collect(),
        vert_colour,
        vert_ambient,
        vert_smodel,
        vert_tangent,
        indices,
        batches,
        ranges,
        bounds,
        lods,
    }
}

/// World-space triangles of one placement's collision surfaces, placed like
/// `bake` places render vertices, each with its surface's `contents` and
/// flags for the trace mask and the sound material. A surface with contents
/// 0 (a tree canopy, a hanging sign) can match no mask and is left out.
pub fn placed_collision_tris(p: &Placement, model: &model::Model, out: &mut Vec<ModelTri>) {
    let rot = rotation(p.angles);
    let place = |v: Vec3| rot * (p.scale * v) + p.origin;
    for surf in &model.collision {
        if surf.contents == 0 {
            continue;
        }
        out.extend(surf.tris.iter().map(|t| ModelTri {
            tri: t.map(place),
            contents: surf.contents,
            surface_flags: surf.flags,
        }));
    }
}

/// A model's collision triangles in its own frame, unposed, with each
/// surface's run, bind bone frame and stored bounds for
/// [`crate::collision::clip_model_surfs`]: how the engine clips a script
/// model, a surface at a time (docs/research/cod11-combat.md 2.7.1).
pub fn bind_collision_surfs(model: &model::Model) -> (Vec<ModelTri>, Vec<ModelSurf>) {
    let (mut tris, mut surfs) = (Vec::new(), Vec::new());
    for surf in model.collision.iter().filter(|s| s.contents != 0) {
        let first = tris.len();
        tris.extend(surf.tris.iter().map(|&tri| ModelTri {
            tri,
            contents: surf.contents,
            surface_flags: surf.flags,
        }));
        let (pos, rot) = model
            .bones
            .get(surf.bone)
            .map_or((Vec3::ZERO, glam::Quat::IDENTITY), |b| (b.pos, b.rot));
        let to_bone = rot.inverse();
        surfs.push(ModelSurf {
            tris: first..tris.len(),
            rot: to_bone,
            pos: -(to_bone * pos),
            mins: surf.bounds.0,
            maxs: surf.bounds.1,
        });
    }
    (tris, surfs)
}

/// A map's placements and each distinct model they name, decoded once, so
/// a map load that wants both [`Placed::collision_tris`] and
/// [`Placed::area_bounds`] reads each prop's xmodel once.
pub struct Placed {
    placements: Vec<Placement>,
    models: HashMap<String, Option<model::Model>>,
}

impl Placed {
    pub fn load(fs: &dyn AssetSource, entities: &str) -> Self {
        let placements = placements(entities);
        let models = load_models(fs, placements.iter().map(|p| p.model.as_str()));
        Placed { placements, models }
    }

    /// [`Self::load`] without the `shadow_*` models ([`is_unregistered`]),
    /// for a [`build`] alone: it never draws them.
    fn load_drawn(fs: &dyn AssetSource, entities: &str) -> Self {
        let placements = placements(entities);
        let models = load_models(
            fs,
            placements
                .iter()
                .map(|p| p.model.as_str())
                .filter(|m| !is_unregistered(m)),
        );
        Placed { placements, models }
    }

    /// Each placement with its model, in entity-string order; a model that
    /// failed to load leaves its placements out.
    fn each(&self) -> impl Iterator<Item = (&Placement, &model::Model)> {
        self.placements
            .iter()
            .filter_map(|p| Some((p, self.models[&p.model].as_ref()?)))
    }

    /// Every collision triangle of every placed prop in world space, for
    /// CoD2's `CollisionWorld::build`, which clips them a triangle at a time.
    pub fn collision_tris(&self) -> Vec<ModelTri> {
        let mut out = Vec::new();
        let mut collidable = 0usize;
        for (p, model) in self.each() {
            let before = out.len();
            placed_collision_tris(p, model, &mut out);
            collidable += (out.len() > before) as usize;
        }
        log::info!(
            "props: {collidable}/{} placements collide, {} triangles",
            self.placements.len(),
            out.len()
        );
        out
    }

    /// Every placed prop with collision, each model's surfaces once in its
    /// own frame at the bind of their bones, for
    /// `CollisionWorld::with_statics`: the engine clips a static model as a
    /// script model, a surface at a time (docs/research/cod11-combat.md
    /// 2.7.2).
    pub fn static_models(&self) -> StaticModels {
        let mut out = StaticModels::default();
        let mut runs: HashMap<&str, std::ops::Range<usize>> = HashMap::new();
        for (p, model) in self.each() {
            let axis = rotation(p.angles) * Mat3::from_diagonal(p.clip_scale);
            // a scale axis at 0, which the CoD1 engines refuse before this
            // (`static_model_error`) and only the tools still load: clip
            // nothing (xmodel-v14-format.md 5.3.2.1)
            if axis.determinant() == 0.0 {
                continue;
            }
            let run = runs
                .entry(p.model.as_str())
                .or_insert_with(|| {
                    let (tris, surfs) = bind_collision_surfs(model);
                    let (base, first) = (out.tris.len(), out.surfs.len());
                    out.tris.extend(tris);
                    out.surfs.extend(surfs.into_iter().map(|mut s| {
                        s.tris = s.tris.start + base..s.tris.end + base;
                        s
                    }));
                    first..out.surfs.len()
                })
                .clone();
            if run.is_empty() {
                continue;
            }
            out.placed.push(StaticModel {
                origin: p.origin,
                axis,
                surfs: run,
            });
        }
        log::info!(
            "props: {}/{} placements collide, {} triangles in {} models",
            out.placed.len(),
            self.placements.len(),
            out.tris.len(),
            runs.values().filter(|r| !r.is_empty()).count()
        );
        out
    }

    /// The world box the engine files each collidable `misc_model` under in
    /// its entity area tree, in entity-string order. VERIFIED, `cod_lnxded`:
    /// the loader (0x8051420) takes the eight corners of every collision
    /// surface's stored bounds through the scaled axis (0x80c241c), adds the
    /// origin, and links the model (0x80594c4) only when the OR of its
    /// surfaces' contents, masked `& 0xdfff7ffb`, is non-zero. INFERRED: the
    /// stored bounds are read unbaked, in the bone's space, which is model
    /// space for a rigid prop.
    pub fn area_bounds(&self) -> Vec<(Vec3, Vec3)> {
        let mut out = Vec::new();
        for (p, model) in self.each() {
            let contents = model.collision.iter().fold(0, |c, s| c | s.contents) & 0xdfff_7ffb;
            if model.collision.is_empty() || contents == 0 {
                continue;
            }
            let rot = rotation(p.angles);
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for surf in &model.collision {
                let (a, b) = surf.bounds;
                for corner in 0..8 {
                    let c = Vec3::new(
                        if corner & 1 == 0 { b.x } else { a.x },
                        if corner & 2 == 0 { b.y } else { a.y },
                        if corner & 4 == 0 { b.z } else { a.z },
                    );
                    let w = rot * (p.clip_scale * c);
                    lo = lo.min(w);
                    hi = hi.max(w);
                }
            }
            out.push((lo + p.origin, hi + p.origin));
        }
        out
    }
}

/// [`Placed::collision_tris`] off a fresh load: CoD2's static models.
pub fn collision_tris(fs: &dyn AssetSource, entities: &str) -> Vec<ModelTri> {
    Placed::load(fs, entities).collision_tris()
}

/// [`Placed::static_models`] off a fresh load.
pub fn static_models(fs: &dyn AssetSource, entities: &str) -> StaticModels {
    Placed::load(fs, entities).static_models()
}

/// [`Placed::area_bounds`] off a fresh load.
pub fn area_bounds(fs: &dyn AssetSource, entities: &str) -> Vec<(Vec3, Vec3)> {
    Placed::load(fs, entities).area_bounds()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R_FindShader cuts at the first `.` before it looks for an `@`
    /// (0x4fc5c0), so a dot ahead of the `@` makes a plain skin.
    #[test]
    fn a_skin_resolves_by_the_name_before_its_first_dot() {
        assert_eq!(
            skin_script("light_sprite.tga").as_deref(),
            Some("skins/light_sprite")
        );
        assert_eq!(skin_script("metal_env@staffcar.tga"), None);
        assert_eq!(
            skin_type("metal_env@staffcar.tga").as_deref(),
            Some("metal_env")
        );
        assert_eq!(
            skin_script("lamp.v2@glow.tga").as_deref(),
            Some("skins/lamp")
        );
        assert_eq!(skin_type("lamp.v2@glow.tga"), None);
        // the type is the cut name's, between its last slash and last `@`
        assert_eq!(skin_type("a/Foliage@x@y.dds").as_deref(), Some("foliage@x"));
        // a slash after the `@` is refused, though the name stays typed
        assert_eq!(skin_type("metal@sub/car.dds"), None);
        assert!(is_typed_skin("metal@sub/car.dds"));
        assert!(!is_typed_skin("lamp.v2@glow.tga"));
    }

    #[test]
    fn placed_collision_keeps_contents_and_transforms_them() {
        let tri = [Vec3::ZERO, Vec3::X, Vec3::Y];
        let model = model::Model {
            collision: vec![
                model::CollSurf {
                    contents: crate::collision::CONTENTS_SOLID,
                    flags: 21 << 20,
                    tris: vec![tri],
                    bounds: (Vec3::ZERO, Vec3::ONE),
                    bone: 0,
                },
                model::CollSurf {
                    contents: 0,
                    flags: 0,
                    tris: vec![tri],
                    bounds: (Vec3::ZERO, Vec3::ONE),
                    bone: 0,
                },
            ],
            ..model::Model::rig("t0", vec![])
        };
        let p = Placement {
            model: "t".into(),
            origin: Vec3::new(10.0, 0.0, 0.0),
            angles: Vec3::new(0.0, 90.0, 0.0),
            scale: Vec3::splat(2.0),
            clip_scale: Vec3::splat(2.0),
            precalc: Vec3::ONE,
            keys: HashMap::new(),
        };
        let mut out = Vec::new();
        placed_collision_tris(&p, &model, &mut out);
        assert_eq!(out.len(), 1, "the contents-0 surface is skipped");
        assert_eq!(out[0].contents, crate::collision::CONTENTS_SOLID);
        assert_eq!(crate::collision::sound_material(out[0].surface_flags), 21);
        // scale first, then yaw 90 turns +X into +Y and +Y into -X
        let t = out[0].tri;
        assert!(t[0].abs_diff_eq(Vec3::new(10.0, 0.0, 0.0), 1e-4), "{t:?}");
        assert!(t[1].abs_diff_eq(Vec3::new(10.0, 2.0, 0.0), 1e-4), "{t:?}");
        assert!(t[2].abs_diff_eq(Vec3::new(8.0, 0.0, 0.0), 1e-4), "{t:?}");
    }

    /// End to end on retail data: a shot dropped onto a placed prop stops
    /// earlier with the prop mesh than without it, for at least one prop,
    /// and a movement trace never does.
    #[test]
    fn mp_pavlov_props_stop_shots_and_not_moves() {
        use crate::collision::CollisionWorld;
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let bsp = bsp::parse(&crate::testing::real_bsp().unwrap()).unwrap();
        let statics = static_models(&fs, &bsp.entities);
        assert!(statics.placed.len() > 50, "{}", statics.placed.len());
        let bare = CollisionWorld::build(&bsp, &[]);
        let world = CollisionWorld::with_statics(&bsp, &statics);
        let blocked = placements(&bsp.entities).iter().any(|p| {
            let (top, bottom) = (p.origin + Vec3::Z * 200.0, p.origin - Vec3::Z * 10.0);
            let with = world.shot_trace(top, bottom);
            let without = bare.shot_trace(top, bottom);
            with.fraction < without.fraction - 0.01
        });
        assert!(blocked);
        let moved = placements(&bsp.entities).iter().all(|p| {
            let (top, bottom) = (p.origin + Vec3::Z * 200.0, p.origin - Vec3::Z * 10.0);
            let with = world.box_trace(top, bottom, Vec3::ZERO, Vec3::ZERO);
            let without = bare.box_trace(top, bottom, Vec3::ZERO, Vec3::ZERO);
            (with.fraction - without.fraction).abs() < 1e-6
        });
        assert!(moved, "a movement trace met a prop");
    }

    const ENTS: &str = r#"{
"classname" "worldspawn"
}
{
"model" "xmodel/fullspikeyshrub"
"origin" "10 20 30"
"angles" "5 90 15"
"modelscale" "2"
"lightingPrecalc" "0.5 0.25 0"
"classname" "misc_model"
}
{
"model" "xmodel/crate_misc1"
"origin" "1 2 3"
"classname" "misc_model"
}
{
"model" "xmodel/airborne"
"origin" "4 5 6"
"classname" "mp_deathmatch_spawn"
}
"#;

    #[test]
    fn parses_misc_models_with_defaults() {
        let p = placements(ENTS);
        assert_eq!(p.len(), 2, "only misc_model entities count");
        assert_eq!(
            p[0],
            Placement {
                model: "fullspikeyshrub".into(),
                origin: Vec3::new(10.0, 20.0, 30.0),
                angles: Vec3::new(5.0, 90.0, 15.0),
                scale: Vec3::splat(2.0),
                clip_scale: Vec3::splat(2.0),
                precalc: Vec3::new(0.5, 0.25, 0.0),
                keys: p[0].keys.clone(),
            }
        );
        assert_eq!(p[0].keys["classname"], "misc_model");
        assert_eq!(
            p[1],
            Placement {
                model: "crate_misc1".into(),
                origin: Vec3::new(1.0, 2.0, 3.0),
                angles: Vec3::ZERO,
                scale: Vec3::ONE,
                clip_scale: Vec3::ONE,
                precalc: Vec3::ONE,
                keys: p[1].keys.clone(),
            }
        );
        assert_eq!(p[1].keys["model"], "xmodel/crate_misc1");
    }

    #[test]
    fn angle_key_is_a_yaw_only_fallback() {
        let ents = "{\n\"model\" \"xmodel/a\"\n\"angle\" \"45\"\n\"classname\" \"misc_model\"\n}";
        assert_eq!(placements(ents)[0].angles, Vec3::new(0.0, 45.0, 0.0));
        // a full "angles" triple wins over the shorthand
        let both = "{\n\"model\" \"xmodel/a\"\n\"angle\" \"45\"\n\"angles\" \"1 2 3\"\n\"classname\" \"misc_model\"\n}";
        assert_eq!(placements(both)[0].angles, Vec3::new(1.0, 2.0, 3.0));
    }

    #[test]
    fn shadow_models_are_unregistered() {
        assert!(is_unregistered("shadow_crate"));
        assert!(is_unregistered("Shadow_tree_pine_mid"));
        // only the prefix counts, as in retail's strnicmp
        assert!(!is_unregistered("FullSpikeyShrub_shadow"));
        assert!(!is_unregistered("fullspikeyshrub_nocol_noshadow"));
        assert!(!is_unregistered("crate_misc1"));
    }

    #[test]
    fn modelscale_vec_overrides_modelscale() {
        let ents = "{\n\"model\" \"xmodel/a\"\n\"modelscale\" \"3.5\"\n\"modelscale_vec\" \"0.8 0.8 0.7\"\n\"classname\" \"misc_model\"\n}";
        assert_eq!(placements(ents)[0].scale, Vec3::new(0.8, 0.8, 0.7));
    }

    /// Retail tests neither key for 0 (CoDMP.exe 0x4dbc01..0x4dbc6b).
    #[test]
    fn a_zero_modelscale_stays_zero() {
        let ent = |kv: &str| {
            format!("{{\n\"model\" \"xmodel/a\"\n{kv}\n\"classname\" \"misc_model\"\n}}")
        };
        let scale = |kv: &str| placements(&ent(kv))[0].scale;
        assert_eq!(scale("\"modelscale\" \"0\""), Vec3::ZERO);
        assert_eq!(
            scale("\"modelscale_vec\" \"1 1 0\""),
            Vec3::new(1.0, 1.0, 0.0)
        );
    }

    /// Retail reads `modelscale` with `atof` (CoDMP.exe 0x4dbc5b, CoDUOMP.exe
    /// 0x50cc5f): the stock typos keep their leading number.
    #[test]
    fn modelscale_takes_the_c_prefix() {
        let ent = |v: &str| {
            format!(
                "{{\n\"model\" \"xmodel/a\"\n\"modelscale\" \"{v}\"\n\"classname\" \"misc_model\"\n}}"
            )
        };
        for (v, want) in [("1.25'", 1.25), ("1..5", 1.0), ("2'", 2.0), ("1/5", 1.0)] {
            assert_eq!(placements(&ent(v))[0].scale, Vec3::splat(want), "{v}");
        }
    }

    #[test]
    fn skips_non_xmodel_references() {
        let ents = "{\n\"model\" \"*3\"\n\"classname\" \"misc_model\"\n}";
        assert!(placements(ents).is_empty());
    }

    /// Q3 `AngleVectors` transcribed; forward/-right/up are the matrix columns.
    #[test]
    fn rotation_matches_q3_angles_to_axis() {
        for angles in [
            Vec3::new(0.0, 90.0, 0.0),
            Vec3::new(278.246, 163.945, 165.916),
            Vec3::new(-30.0, 200.0, 45.0),
        ] {
            let (p, y, r) = (
                angles.x.to_radians(),
                angles.y.to_radians(),
                angles.z.to_radians(),
            );
            let (sp, cp) = (p.sin(), p.cos());
            let (sy, cy) = (y.sin(), y.cos());
            let (sr, cr) = (r.sin(), r.cos());
            let forward = Vec3::new(cp * cy, cp * sy, -sp);
            let right = Vec3::new(-sr * sp * cy + cr * sy, -sr * sp * sy - cr * cy, -sr * cp);
            let up = Vec3::new(cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp);

            let m = rotation(angles);
            assert!((m.x_axis - forward).length() < 1e-5, "{angles} forward");
            assert!((m.y_axis + right).length() < 1e-5, "{angles} left");
            assert!((m.z_axis - up).length() < 1e-5, "{angles} up");
        }
    }

    #[test]
    fn bakes_vertices_into_world_space() {
        let p = Placement {
            model: "a".into(),
            origin: Vec3::new(100.0, 0.0, 8.0),
            angles: Vec3::new(0.0, 90.0, 0.0), // yaw +90: +x turns into +y
            scale: Vec3::new(2.0, 2.0, 4.0),
            clip_scale: Vec3::new(2.0, 2.0, 4.0),
            precalc: Vec3::ONE,
            keys: HashMap::new(),
        };
        let v = model::Vertex {
            pos: [1.0, 0.0, 1.0],
            normal: [1.0, 0.0, 0.0],
            uv: [0.25, 0.75],
            bone_indices: [0; 4],
            bone_weights: [1.0, 0.0, 0.0, 0.0],
            color: [255; 4],
            tangent: [0.0; 3],
            binormal: [0.0; 3],
        };
        let out = bake(&p, rotation(p.angles), &v);
        // scale (2,0,4), yaw 90 -> (0,2,4), translate -> (100,2,12)
        assert!((Vec3::from_array(out.pos) - Vec3::new(100.0, 2.0, 12.0)).length() < 1e-4);
        // the normal follows the yaw and stays unit length under non-uniform scale
        assert!((Vec3::from_array(out.normal) - Vec3::Y).length() < 1e-5);
        assert_eq!(out.uv, [0.25, 0.75]);
        assert_eq!(out.lm_uv, [0.0, 0.0]);
    }

    /// A `modelscale_vec` with an axis at 0 flattens the model onto a
    /// plane, whose normal every baked normal takes: none is NaN.
    #[test]
    fn a_flattened_prop_bakes_its_face_normal() {
        let p = Placement {
            model: "a".into(),
            origin: Vec3::ZERO,
            angles: Vec3::ZERO,
            scale: Vec3::new(2.0, 1.0, 0.0),
            clip_scale: Vec3::new(2.0, 1.0, 0.0),
            precalc: Vec3::ONE,
            keys: HashMap::new(),
        };
        let vert = |normal: [f32; 3]| model::Vertex {
            pos: [1.0, 1.0, 1.0],
            normal,
            uv: [0.0; 2],
            bone_indices: [0; 4],
            bone_weights: [1.0, 0.0, 0.0, 0.0],
            color: [255; 4],
            tangent: [0.0; 3],
            binormal: [0.0; 3],
        };
        let up = bake(&p, Mat3::IDENTITY, &vert([0.6, 0.0, 0.8]));
        assert_eq!(up.pos, [2.0, 1.0, 0.0]);
        assert_eq!(up.normal, [0.0, 0.0, 1.0]);
        // a normal in the plane has no side to face: zero, not NaN
        let side = bake(&p, Mat3::IDENTITY, &vert([1.0, 0.0, 0.0]));
        assert_eq!(side.normal, [0.0; 3]);
    }

    /// A `modelscale "0"` prop bakes nothing and clips nothing, where its
    /// neighbour at 1 does both (xmodel-v14-format.md 5.3.2.1).
    #[test]
    fn a_zero_scale_prop_draws_and_clips_nothing() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let ent = |scale: &str| {
            format!(
                "{{\n\"model\" \"xmodel/crate_misc1a\"\n\"origin\" \"100 200 300\"\n\"modelscale\" \"{scale}\"\n\"classname\" \"misc_model\"\n}}\n"
            )
        };
        let one = build_with(
            &fs,
            &Placed::load_drawn(&fs, &ent("1")),
            None,
            &|_| SkinDraw::default(),
            MAX_PROP_VERTS,
        );
        let both = ent("0") + &ent("1");
        let props = build_with(
            &fs,
            &Placed::load_drawn(&fs, &both),
            None,
            &|_| SkinDraw::default(),
            MAX_PROP_VERTS,
        );
        assert!(!one.verts.is_empty());
        assert_eq!(props.verts.len(), one.verts.len());
        assert!(props.ranges.iter().all(|(p, _, _)| *p == 1));
        assert!(
            props
                .verts
                .iter()
                .all(|v| { v.pos.iter().chain(&v.normal).all(|x| x.is_finite()) })
        );
        assert_eq!(props.bounds[0], (Vec3::ZERO, Vec3::ZERO));
        assert!(props.lods[0].dists.is_empty());
        assert_eq!(props.lods[0].scale, 0.0);

        let statics = Placed::load(&fs, &both).static_models();
        assert_eq!(statics.placed.len(), 1);
        assert!(statics.placed[0].axis.is_finite());
        assert_eq!(statics.placed[0].origin, Vec3::new(100.0, 200.0, 300.0));
    }

    /// The clip load's refusal names the first zero axis of the later scale
    /// key, in entity order (xmodel-v14-format.md 5.3.2.1).
    #[test]
    fn a_zero_clip_scale_axis_names_the_first_placement() {
        let ent = |model: &str, keys: &str| {
            format!("{{\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/{model}\"\n{keys}}}\n")
        };
        let err = |ents: &str| static_model_error(ents, false);
        let whole = ent("a", "\"modelscale\" \"1\"\n");
        assert_eq!(err(&whole), None);
        // the later key wins: `modelscale` restores the vec's zero axis
        let restored = ent("a", "\"modelscale_vec\" \"1 0 1\"\n\"modelscale\" \"2\"\n");
        assert_eq!(err(&restored), None);
        let flat = ent("b", "\"modelscale\" \"2\"\n\"modelscale_vec\" \"1 0 0\"\n");
        let zero = ent("c", "\"modelscale\" \"0\"\n");
        assert_eq!(
            err(&(whole.clone() + &flat + &zero)).as_deref(),
            Some("Static model [b] has y scale of 0.0")
        );
        assert_eq!(
            err(&(zero + &flat)).as_deref(),
            Some("Static model [c] has x scale of 0.0")
        );
        let not_a_model =
            "{\n\"classname\" \"script_model\"\n\"model\" \"xmodel/d\"\n\"modelscale\" \"0\"\n}\n";
        assert_eq!(err(not_a_model), None);
    }

    /// The pass reads the name seven bytes into a buffer that `{` clears
    /// only the first byte of, tests blocks `placements` leaves out, and
    /// stops at an empty token (xmodel-v14-format.md 5.3.2.3).
    #[test]
    fn the_clip_pass_tests_every_misc_model_block_it_reaches() {
        let block = |keys: &str| format!("{{\n\"classname\" \"MISC_Model\"\n{keys}}}\n");
        let err = |ents: &str| static_model_error(ents, false);
        let seven = block("\"model\" \"xmodel/\"\n");
        assert_eq!(err(&seven).as_deref(), Some("Invalid static model name"));
        assert_eq!(
            static_model_error(
                &format!("{{\n\"origin\" \"1 -2 3.5\"\n{}", &seven[2..]),
                true
            )
            .as_deref(),
            Some("Invalid static model name @ 1.000000 -2.000000 3.500000")
        );
        // no `model`, nothing written before it
        assert_eq!(
            err(&block("")).as_deref(),
            Some("Invalid static model name")
        );
        // an earlier block of any classname leaves its name behind
        let spawn = "{\n\"classname\" \"mp_spawn\"\n\"model\" \"xmodel/airborne\"\n}\n";
        let zero = "\"modelscale\" \"0\"\n";
        assert_eq!(
            err(&(spawn.to_string() + &block(zero))).as_deref(),
            Some("Static model [airborne] has x scale of 0.0")
        );
        assert_eq!(
            err(&(spawn.to_string() + &block(&format!("\"model\" \"*1\"\n{zero}")))).as_deref(),
            Some("Static model [airborne] has x scale of 0.0")
        );
        // no `xmodel/` test: the first seven bytes go whatever they are
        let path = block(&format!("\"model\" \"models/props/crate.md3\"\n{zero}"));
        assert!(placements(&path).is_empty());
        assert_eq!(
            err(&path).as_deref(),
            Some("Static model [props/crate.md3] has x scale of 0.0")
        );
        // an empty value ends the block, which is still tested, and the pass
        let cut = block("\"model\" \"xmodel/a\"\n\"target\" \"\"\n\"modelscale\" \"0\"\n");
        assert_eq!(err(&cut), None);
        assert_eq!(
            err(&(cut.clone() + &block(&format!("\"model\" \"xmodel/b\"\n{zero}")))),
            None
        );
        let cut_name = block("\"model\" \"x\"\n\"target\" \"\"\n");
        assert_eq!(err(&cut_name).as_deref(), Some("Invalid static model name"));
    }

    /// The client draws at `modelscale_vec` whatever the key order; the
    /// clip map takes the later key (xmodel-v14-format.md 5.3.2.2).
    #[test]
    fn a_prop_clips_at_its_later_scale_key() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let ent = |a: &str, b: &str| {
            format!(
                "{{\n\"model\" \"xmodel/crate_misc1a\"\n{a}\n{b}\n\"classname\" \"misc_model\"\n}}\n"
            )
        };
        let (vec, uniform) = ("\"modelscale_vec\" \"1 1 0.5\"", "\"MODELSCALE\" \"2\"");
        let both = ent(vec, uniform) + &ent(uniform, vec);
        let p = placements(&both);
        assert_eq!(p[0].scale, Vec3::new(1.0, 1.0, 0.5));
        assert_eq!(p[1].scale, Vec3::new(1.0, 1.0, 0.5));

        let placed = Placed::load(&fs, &both);
        let statics = placed.static_models();
        assert_eq!(statics.placed.len(), 2);
        assert_eq!(
            statics.placed[0].axis,
            Mat3::from_diagonal(Vec3::splat(2.0))
        );
        assert_eq!(
            statics.placed[1].axis,
            Mat3::from_diagonal(Vec3::new(1.0, 1.0, 0.5))
        );
        let one = Placed::load(&fs, &ent("", "")).area_bounds()[0];
        let bounds = placed.area_bounds();
        assert_eq!(bounds[0], (one.0 * 2.0, one.1 * 2.0));
        let half = Vec3::new(1.0, 1.0, 0.5);
        assert_eq!(bounds[1], (one.0 * half, one.1 * half));
    }

    /// Counts measured from the shipped BSP.
    #[test]
    fn parses_real_mp_neuville_props() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        // mp_neuville is a UO map; a stock 1.1 install does not carry it.
        let Some(data) = fs.read("maps/mp/mp_neuville.bsp") else {
            return;
        };
        let bsp = bsp::parse(&data).unwrap();
        let p = placements(&bsp.entities);
        assert_eq!(p.len(), 236);

        let mut counts: HashMap<&str, usize> = HashMap::new();
        for pl in &p {
            *counts.entry(pl.model.as_str()).or_default() += 1;
        }
        assert_eq!(counts.len(), 52);
        assert_eq!(counts["brush_hedgrowwall1"], 98);
        assert_eq!(counts["fullspikeyshrub"], 28);
        assert_eq!(counts["hedgehog_lp"], 14);
        assert_eq!(counts["crate_ger_rola"], 8);
    }

    /// Size alone doesn't say: a real skin could be 16x16 too, so the pixels
    /// must match.
    fn is_default_image(img: &crate::assets::Image) -> bool {
        use crate::assets::{ImageData, default_image};
        let (ImageData::Rgba8(px), ImageData::Rgba8(d)) = (&img.data, default_image().data) else {
            return false;
        };
        (img.width, img.height) == (16, 16) && *px == d
    }

    #[test]
    fn loads_a_real_prop_model_and_its_skins() {
        use crate::assets::load_skin_image;
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let shrub = model::load(&fs, "fullspikeyshrub").unwrap();
        assert!(!shrub.surfaces().is_empty());
        assert!(shrub.surfaces().iter().all(|s| !s.verts.is_empty()));
        assert_eq!(shrub.materials().len(), shrub.surfaces().len());

        // prop materials are skin filenames under skins/, not textures/ paths
        for skin in shrub.materials() {
            assert!(skin.contains('.'), "expected a filename, got {skin}");
            assert!(
                !is_default_image(&load_skin_image(&fs, skin)),
                "{skin} fell back to the default image"
            );
        }
    }

    /// Past the vertex cap a placement bakes nothing, as an unloadable
    /// model does; the ones before it bake whole.
    #[test]
    fn build_stops_baking_at_the_vertex_cap() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let one = "{\n\"model\" \"xmodel/crate_misc1a\"\n\"origin\" \"0 0 0\"\n\"classname\" \"misc_model\"\n}";
        let n = build_with(
            &fs,
            &Placed::load_drawn(&fs, one),
            None,
            &|_| SkinDraw::default(),
            MAX_PROP_VERTS,
        )
        .verts
        .len();
        assert!(n > 0);
        let three = [one; 3].join("\n");
        let props = build_with(
            &fs,
            &Placed::load_drawn(&fs, &three),
            None,
            &|_| SkinDraw::default(),
            2 * n,
        );
        assert_eq!(props.verts.len(), 2 * n);
        assert_eq!(props.bounds.len(), 3);
        assert_eq!(props.bounds[2], (Vec3::ZERO, Vec3::ZERO));
    }

    /// A client load's one decode, which keeps the `shadow_*` models the
    /// collision reads, bakes what a bake of its own does.
    #[test]
    fn a_shared_placed_bakes_as_build_does() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let ents = "{\n\"model\" \"xmodel/shadow_brush_gnarly\"\n\"origin\" \"0 0 0\"\n\"classname\" \"misc_model\"\n}\n\
                    {\n\"model\" \"xmodel/crate_misc1a\"\n\"origin\" \"100 200 300\"\n\"angles\" \"0 30 0\"\n\"classname\" \"misc_model\"\n}";
        let shared = Placed::load(&fs, ents);
        assert!(shared.models.contains_key("shadow_brush_gnarly"));
        let draw = &|_: &str| SkinDraw::default();
        let own = build_with(
            &fs,
            &Placed::load_drawn(&fs, ents),
            None,
            draw,
            MAX_PROP_VERTS,
        );
        let off = build_with(&fs, &shared, None, draw, MAX_PROP_VERTS);
        let bytes = |p: &Props| bytemuck::cast_slice::<DrawVert, u8>(&p.verts).to_vec();
        assert!(!own.verts.is_empty());
        assert_eq!(bytes(&own), bytes(&off));
        assert_eq!(own.indices, off.indices);
        assert_eq!(own.bounds, off.bounds);
        let skins = |p: &Props| p.batches.iter().map(|b| b.skin.clone()).collect::<Vec<_>>();
        assert_eq!(skins(&own), skins(&off));
    }

    #[test]
    fn build_reports_placement_ranges_and_bounds() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let ents = "{\n\"model\" \"xmodel/crate_misc1a\"\n\"origin\" \"100 200 300\"\n\"classname\" \"misc_model\"\n}";
        let props = build_with(
            &fs,
            &Placed::load_drawn(&fs, ents),
            None,
            &|_| SkinDraw::default(),
            MAX_PROP_VERTS,
        );
        assert_eq!(props.bounds.len(), 1);
        let (lo, hi) = props.bounds[0];
        assert!(
            lo.x > 50.0 && hi.x < 150.0 && lo.z >= 300.0 && hi.z < 340.0,
            "{lo} {hi}"
        );
        let total: u32 = props.ranges.iter().map(|(_, _, r)| r.count).sum();
        assert_eq!(total as usize, props.indices.len());
        assert!(
            props
                .ranges
                .iter()
                .all(|(p, _, r)| *p == 0 && (r.batch as usize) < props.batches.len())
        );
        // crate_misc1a draws `crate_misc1a0` below 512 and its low LOD past it
        assert_eq!(props.lods[0].dists, vec![512.0, 0.0]);
        assert_eq!(props.lods[0].origin, Vec3::new(100.0, 200.0, 300.0));
        assert_eq!(props.lods[0].scale, 0.0);
        let tris = |lod| -> u32 {
            let r = props.ranges.iter().filter(|(_, l, _)| *l == lod);
            r.map(|(_, _, r)| r.count / 3).sum()
        };
        assert!(tris(1) > 0 && tris(1) < tris(0), "{} {}", tris(0), tris(1));
        for (_, _, r) in &props.ranges {
            let b = &props.batches[r.batch as usize];
            assert!(r.first >= b.first_index && r.first + r.count <= b.first_index + b.index_count);
        }
    }

    /// A reflecting skin batches per placement, each with its model's left
    /// and up axes; the chateau staff car's body is `metal_env`.
    #[test]
    fn a_reflecting_skin_batches_per_placement_with_its_axes() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let car = |yaw: f32, x: f32| {
            format!(
                "{{\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/staffcar\"\n\"origin\" \"{x} 0 0\"\n\"angles\" \"0 {yaw} 0\"\n}}\n"
            )
        };
        let ents = car(93.0, 0.0) + &car(0.0, 500.0);
        let skin_draw = |skin: &str| SkinDraw {
            sprite: None,
            reflects: skin.starts_with("metal_env@"),
            ..SkinDraw::default()
        };
        let props = build_with(
            &fs,
            &Placed::load_drawn(&fs, &ents),
            None,
            &skin_draw,
            MAX_PROP_VERTS,
        );
        let body: Vec<&Batch> = props
            .batches
            .iter()
            .filter(|b| b.skin == "metal_env@staffcar.tga")
            .collect();
        assert_eq!(body.len(), 2, "one body batch per car");
        let near = |a: [f32; 3], b: Vec3| (Vec3::from(a) - b).length() < 1e-5;
        let [left, up] = body[0].model_axes.unwrap();
        let yawed = rotation(Vec3::new(0.0, 93.0, 0.0));
        assert!(
            near(left, yawed.y_axis) && near(up, Vec3::Z),
            "{left:?} {up:?}"
        );
        assert!(near(body[1].model_axes.unwrap()[0], Vec3::Y));
        // the rest of the car keeps one batch per skin, with no axes
        assert!(
            props
                .batches
                .iter()
                .filter(|b| !b.skin.starts_with("metal_env@"))
                .all(|b| b.model_axes.is_none())
        );
        let total: u32 = props.batches.iter().map(|b| b.index_count).sum();
        assert_eq!(total as usize, props.indices.len());
    }

    #[test]
    fn builds_mp_neuville_props() {
        use crate::assets::load_skin_image;
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        // mp_neuville is a UO map; a stock 1.1 install does not carry it.
        let Some(data) = fs.read("maps/mp/mp_neuville.bsp") else {
            return;
        };
        let bsp = bsp::parse(&data).unwrap();
        let props = build(&fs, &bsp, &mut StaticLighting::new(&bsp), &|_| {
            SkinDraw::default()
        });
        assert!(props.verts.len() > 10_000, "{}", props.verts.len());
        assert!(!props.batches.is_empty());
        let total: u32 = props.batches.iter().map(|b| b.index_count).sum();
        assert_eq!(total as usize, props.indices.len());
        assert!(
            props
                .indices
                .iter()
                .all(|&i| (i as usize) < props.verts.len())
        );
        for b in &props.batches {
            assert!(
                !is_default_image(&load_skin_image(&fs, &b.skin)),
                "{} fell back to the default image",
                b.skin
            );
        }
    }

    #[test]
    fn skin_gen_reads_the_first_stage() {
        let wood =
            "{\n\tsurfaceparm wood\n\t{\n\t\tmap $texturename\n\t\trgbGen lightingDiffuse\n\t}\n}";
        assert_eq!(parse_skin_gen(wood), SkinGen::Diffuse);
        let detail =
            "{\n\tradialNormals\n\t{\n\t\t//rgbGen identity\n\t\trgbGen lightingPrecalc\n\t}\n}";
        assert_eq!(parse_skin_gen(detail), SkinGen::Precalc);
        let objective = "{\n\t{\n\t\trgbgen constLighting ( 0.40 0.316 0.124 )\n\t}\n}";
        assert_eq!(
            parse_skin_gen(objective),
            SkinGen::ConstLighting(Vec3::new(0.4, 0.316, 0.124))
        );
        assert_eq!(
            parse_skin_gen("{ { rgbGen wave sin 0 1 0 1 } }"),
            SkinGen::Other
        );
    }

    #[test]
    fn lights_mp_carentan_props_per_vertex() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let Some(path) = fs.resolve_map("mp_carentan") else {
            return;
        };
        let bsp = bsp::parse(&fs.read(&path).unwrap()).unwrap();
        let props = build(&fs, &bsp, &mut StaticLighting::new(&bsp), &|_| {
            SkinDraw::default()
        });
        let colors: std::collections::HashSet<[u8; 4]> =
            props.verts.iter().map(|v| v.color).collect();
        // one tint per placement would give a few hundred at most
        assert!(colors.len() > 2000, "{} distinct colours", colors.len());
        let mean = props
            .verts
            .iter()
            .map(|v| f32::from(v.color[1]))
            .sum::<f32>()
            / props.verts.len() as f32;
        assert!((40.0..200.0).contains(&mean), "mean green {mean}");
    }
}
