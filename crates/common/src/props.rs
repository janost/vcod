//! `misc_model` props from the BSP entity lump: baked to world space in the
//! map vertex format with their lighting in the vertex colour, so they draw
//! through the map pipeline (`build`), and their collision surfaces for the
//! collision world (`static_models`).

use crate::asset_source::AssetSource;
use crate::bsp::{self, EntityBlock};
use crate::collision::{ModelSurf, ModelTri, StaticModel, StaticModels};
use crate::deform;
use crate::game::Game;
use crate::mapworld::{DrawVert, MapWorld};
use crate::mesh::IndexRange;
use crate::model;
use crate::shader::{RgbGen, Sprite};
use crate::static_light::{self, LitBy, ModelLights, StaticLighting};
use glam::{Mat3, Vec3};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

mod hide;
pub use hide::{Cut, Texels};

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
    /// `lightingPrecalc`, clamped to 0..1; white when absent.
    pub precalc: Vec3,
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
    /// Whether a surface with the skin tiles, in any model and LOD placed.
    pub tiles: bool,
    /// A reflecting skin's placement: its model's left and up axes in the
    /// world, which `tcGen environment` reflects in (CoDMP.exe 0x505580
    /// draws a static model's own vertices in its frame).
    pub model_axes: Option<[[f32; 3]; 2]>,
}

/// How a skin's surfaces get their vertex colour.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SkinLight {
    /// Baked here, by [`SkinDraw::rgb`].
    #[default]
    Baked,
    /// A CoD2 material with no light probe technique (a `vertcol_mul` decal, an `effect_add` glow):
    /// its stage reads the vertex colours the xmodelsurfs store, unlit (cod2-materials.md 9).
    ModelColour,
    /// A CoD2 material drawn per pixel by its static model technique
    /// (`lprobe_smc*`, cod2-materials.md 9.6): its vertices keep the
    /// model's colours and its light is the client's, not baked.
    PerPixel,
    /// Drawn by no static model technique (a CoD2 `objective` set, which
    /// names none; cod2-materials.md 9.2): its surfaces are left out.
    Skip,
}

/// What `build` needs from the shader a skin draws with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkinDraw {
    /// Deformed into sprites; their quads are encoded here (`deform`).
    pub sprite: Option<Sprite>,
    /// Takes `tcGen environment`: batched per placement.
    pub reflects: bool,
    pub light: SkinLight,
    /// The first stage `rgbGen` of a `.stype` skin. `None` is the implicit model skin,
    /// `lightingDiffuse` (0x4fc440).
    pub rgb: Option<RgbGen>,
    /// Kept out of retail's surface cache by its stages (0x4fcc70).
    pub uncached: bool,
}

/// One placement's surface in [`Props::verts`], in placement order.
#[derive(Clone, Debug)]
pub struct PropSurf {
    /// Index into `placements(entities)`.
    pub placement: u32,
    pub lod: u8,
    pub verts: Range<usize>,
    pub light: SkinLight,
    /// Its skin is `lightingDiffuse`, lit from the map.
    pub lit: bool,
}

/// All props of a map, ready to append to the map's vertex/index buffers.
pub struct Props {
    pub verts: Vec<DrawVert>,
    pub surfs: Vec<PropSurf>,
    /// Per vertex, the normal its colour is lit with: the scaled axis
    /// renormalised, as retail lights it (0x4e57e0).
    pub vert_lit_normal: Vec<[f32; 3]>,
    /// Per vertex, the colour its model stores (white on v14), which a CoD2
    /// probe technique multiplies its light by.
    pub vert_colour: Vec<[u8; 4]>,
    /// Per vertex, the model's tangent and binormal turned into the world
    /// as the normal is (zero on v14, which stores none).
    pub vert_tangent: Vec<[[f32; 3]; 2]>,
    /// Relative to `verts`; the renderer rebases them onto the combined buffer.
    pub indices: Vec<u32>,
    pub batches: Vec<Batch>,
    /// Every skin in the order the models load it: by placement, LOD and surface.
    pub skins: Vec<String>,
    /// (placement index, LOD, range) for every placement/LOD/skin triple;
    /// `batch` indexes `batches`.
    pub ranges: Vec<(u32, u8, IndexRange)>,
    /// World AABB of LOD 0 per placement, index-aligned with
    /// `placements(entities)`.
    pub bounds: Vec<(Vec3, Vec3)>,
    /// Per placement, what its LOD is picked from.
    pub lods: Vec<PropLod>,
}

/// A placement's LOD inputs: the refEntity origin and scale, and the model's LOD table, empty for a
/// placement that draws nothing (docs/research/xmodel-v14-format.md, "LOD selection").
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

/// A scale key's value as retail keeps it, zero included (xmodel-v14-format.md 5.3.2.1). A
/// non-finite one, which Rust's parse takes and the C reads do not, is 1.
fn finite_or_one(v: f32) -> f32 {
    if v.is_finite() { v } else { 1.0 }
}

/// Every block's [`placement`].
pub fn placements(entities: &str) -> Vec<Placement> {
    bsp::entity_blocks(entities)
        .filter_map(|e| placement(&e))
        .collect()
}

/// A `misc_model`'s. Other classnames with a `model` key (spawn points name `xmodel/airborne`) are
/// not world geometry.
pub fn placement(e: &EntityBlock) -> Option<Placement> {
    // `stricmp`, CoDMP.exe 0x4dc61a; CoD2 the same (Mac 0xe2b6c).
    if !(e.get("classname")).is_some_and(|c| c.eq_ignore_ascii_case("misc_model")) {
        return None;
    }
    // some values spell paths with '\'
    let model = e.get("model")?.replace('\\', "/");
    let Some(model) = model.strip_prefix("xmodel/") else {
        log::warn!("misc_model references non-xmodel '{model}', skipping it");
        return None;
    };

    let origin = e
        .get("origin")
        .and_then(bsp::parse_vec3)
        .unwrap_or([0.0; 3]);
    // "angles" is the full triple; a bare "angle" is a yaw-only shorthand
    let angles = e
        .get("angles")
        .and_then(bsp::parse_vec3)
        .or_else(|| {
            let yaw = crate::text::float_prefix(e.get("angle")?.trim())?;
            Some([0.0, yaw, 0.0])
        })
        .unwrap_or([0.0; 3]);
    // "modelscale" seeds all axes, then "modelscale_vec" overwrites them (CoDMP.exe 0x4dbae0;
    // cod11-gsc-object-model.md, "The order of a block's keys").
    let uniform = e
        .get("modelscale")
        .map_or(1.0, |s| finite_or_one(crate::text::atof(s) as f32));
    let scale = e
        .get("modelscale_vec")
        .and_then(bsp::parse_vec3)
        .map_or([uniform; 3], |v| v.map(finite_or_one));
    let precalc = e
        .get("lightingprecalc")
        .and_then(bsp::parse_vec3)
        .map_or(Vec3::ONE, |c| {
            Vec3::from_array(c).clamp(Vec3::ZERO, Vec3::ONE)
        });

    Some(Placement {
        model: model.to_string(),
        origin: Vec3::from_array(origin),
        angles: Vec3::from_array(angles),
        scale: Vec3::from_array(scale),
        precalc,
    })
}

/// What the clip map's pass hands its loader for one `misc_model` block. It reads no `angle` key,
/// and the later of the two scale keys wins (xmodel-v14-format.md 5.3.2.2).
struct ClipBlock {
    /// The `model` value past its seventh byte.
    model: String,
    origin: Vec3,
    angles: Vec3,
    scale: Vec3,
}

/// The `misc_model` blocks the clip map holds, in entity order (xmodel-v14-format.md 5.3.2.3). An
/// empty key or value ends CoD1's pass (`cod_lnxded` 0x80515d4); CoD2's (`cod2_lnxded` 0x80585fe)
/// reads on, and skips a model not under `xmodel/`.
fn clip_blocks(blocks: &[EntityBlock], game: Game) -> Vec<ClipBlock> {
    let cod1 = game == Game::Cod1;
    let mut out = Vec::new();
    // `{` clears only the buffer's first byte, so a value under eight bytes leaves the name an
    // earlier block wrote. Retail's buffer starts as stack garbage, and a longer value overruns it.
    let mut buf = [0u8; 64];
    for EntityBlock { pairs } in blocks {
        buf[0] = 0;
        let (mut tested, mut ended) = (false, false);
        let (mut origin, mut angles) = ([0.0; 3], [0.0; 3]);
        let mut scale = [1.0; 3];
        for (k, v) in pairs {
            if cod1 && (k.is_empty() || v.is_empty()) {
                ended = true;
                break;
            }
            let vec3 = |to: &mut [f32; 3]| {
                if let Some(v) = bsp::parse_vec3(v) {
                    *to = v;
                }
            };
            match k.to_ascii_lowercase().as_str() {
                "classname" => tested |= v.eq_ignore_ascii_case("misc_model"),
                "model" => {
                    let v = crate::text::latin1_bytes(v);
                    let n = v.len().min(buf.len() - 1);
                    buf[..n].copy_from_slice(&v[..n]);
                    buf[n] = 0;
                }
                "origin" => vec3(&mut origin),
                "angles" => vec3(&mut angles),
                "modelscale_vec" => {
                    vec3(&mut scale);
                    scale = scale.map(finite_or_one);
                }
                "modelscale" => scale = [finite_or_one(crate::text::atof(v) as f32); 3],
                _ => {}
            }
        }
        if tested && (cod1 || buf[..7].eq_ignore_ascii_case(b"xmodel/")) {
            let name = buf[7..].split(|&b| b == 0).next().unwrap_or_default();
            out.push(ClipBlock {
                model: crate::text::latin1(name),
                origin: Vec3::from_array(origin),
                angles: Vec3::from_array(angles),
                scale: Vec3::from_array(scale),
            });
        }
        if ended {
            break;
        }
    }
    out
}

/// The text CoD1's and CoD2's clip map load drops with on a bad `misc_model` (xmodel-v14-format.md
/// 5.3.2.3): in entity order the name, then a scale axis at 0, x, y, z. `uo` adds the block's origin.
pub fn static_model_error(entities: &str, game: Game, uo: bool) -> Option<String> {
    let blocks: Vec<_> = bsp::entity_blocks(entities).collect();
    clip_blocks(&blocks, game).iter().find_map(|b| {
        if b.model.is_empty() {
            let o = b.origin;
            return Some(match uo {
                true => format!(
                    "Invalid static model name @ {:.6} {:.6} {:.6}",
                    o.x, o.y, o.z
                ),
                false => "Invalid static model name".to_string(),
            });
        }
        let axis = b.scale.to_array().iter().position(|&s| s == 0.0)?;
        Some(format!(
            "Static model [{}] has {} scale of 0.0",
            b.model,
            ["x", "y", "z"][axis]
        ))
    })
}

/// Normals use the inverse-transpose (`R * S⁻¹`), so a non-uniform `modelscale_vec` does not skew
/// them; with an axis at 0 the cofactors, which keep the flattened model's face normal.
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

/// The most vertices, all LODs, and collision triangles the models of a map's placements may have.
/// xp_toujane's, the most, have 89,239 vertices.
const MAX_MODEL_VERTS: u64 = 2 << 20;

/// Each distinct model of `names`, whose files are found in any case, loaded on every core. A
/// model that fails to load or passes [`MAX_MODEL_VERTS`] is warned once, in first-named order,
/// and its placements dropped.
fn load_models<'a>(
    fs: &dyn AssetSource,
    names: impl IntoIterator<Item = &'a str>,
) -> HashMap<String, Option<Arc<model::Model>>> {
    let mut names: Vec<&str> = names.into_iter().collect();
    let mut seen = HashSet::new();
    names.retain(|n| seen.insert(*n));
    let mut seen = HashSet::new();
    let mut files = names.clone();
    files.retain(|n| seen.insert(n.to_ascii_lowercase()));
    let mut left = MAX_MODEL_VERTS;
    let mut models = HashMap::new();
    for run in files.chunks(32) {
        let loaded = crate::laps::par_map(run, |name| match left {
            0 => Err(anyhow::anyhow!(
                "the map's models pass {MAX_MODEL_VERTS} vertices and triangles"
            )),
            _ => model::load(fs, name),
        });
        for (name, m) in run.iter().zip(loaded) {
            let m = m
                .map_err(|e| log::warn!("prop {name}: {e:#}, skipping its placements"))
                .ok();
            let surfaces = m.iter().flat_map(|m| &m.lods).flat_map(|l| &l.surfaces);
            let hulls = m.iter().flat_map(|m| &m.collision);
            let held = surfaces.map(|s| s.verts.len()).sum::<usize>()
                + hulls.map(|c| c.tris.len()).sum::<usize>();
            left = left.saturating_sub(held as u64);
            models.insert(name.to_ascii_lowercase(), m.map(Arc::new));
        }
    }
    let of = |n: &str| models[&n.to_ascii_lowercase()].clone();
    names.into_iter().map(|n| (n.to_string(), of(n))).collect()
}

/// Every placed prop as world geometry, one batch per skin. `lighting` keeps the grid samples it
/// filled, which entity models share. `skin_draw` says how each skin's shader deforms and reflects.
pub fn build(
    fs: &dyn AssetSource,
    bsp: &MapWorld,
    lighting: &mut StaticLighting,
    skin_draw: &dyn Fn(&str) -> SkinDraw,
) -> Props {
    build_placed(&Placed::load_drawn(fs, &bsp.entities), lighting, skin_draw)
}

/// [`build`] off `placed`, loaded from the same map's entity string: a
/// client load that also builds its collision decodes each prop once.
pub fn build_placed(
    placed: &Placed,
    lighting: &mut StaticLighting,
    skin_draw: &dyn Fn(&str) -> SkinDraw,
) -> Props {
    build_with(placed, Some(lighting), skin_draw, MAX_PROP_VERTS)
}

/// The name `R_FindShader` (CoDMP.exe 0x4fc5c0) looks a model skin up by:
/// everything before the first `.`.
fn skin_lookup_name(skin: &str) -> &str {
    skin.split('.').next().unwrap_or(skin)
}

/// The script block a model skin resolves to: `"skins/%s"` (CoDMP.exe 0x504352) cut at the first
/// `.`. A name whose cut holds an `@` takes its `.stype` instead (shader doc 8.2).
pub fn skin_script(skin: &str) -> Option<String> {
    let stem = skin_lookup_name(skin);
    (!stem.contains('@')).then(|| format!("skins/{stem}"))
}

/// Whether the cut name holds an `@`, so `R_FindShader` builds it from a
/// `.stype` (0x4fc0c0) and never from a script or the implicit skin.
pub fn is_typed_skin(skin: &str) -> bool {
    skin_lookup_name(skin).contains('@')
}

/// `<type>` of a `<type>@<image>` skin, lowercased, between the last slash and the last `@` of the
/// cut name (0x4fc0c0). `None` without an `@`, or with a slash after it, which retail refuses.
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

/// The vertices of a surface that retail's cache still takes (0x4e57e0).
const MAX_CACHED_VERTS: usize = 512;

/// A batch's skin, and its placement when the skin reflects.
type GroupKey = (String, Option<u32>);

/// [`build`] baking no more than `max_verts` vertices: a placement past
/// them is skipped as an unloadable model is. Six indices, or a surface
/// without a vertex, count as one.
fn build_with(
    placed: &Placed,
    mut lighting: Option<&mut StaticLighting>,
    skin_draw: &dyn Fn(&str) -> SkinDraw,
    max_verts: usize,
) -> Props {
    let (placements, cache) = (&placed.placements, &placed.models);
    let mut draws: HashMap<String, SkinDraw> = HashMap::new();
    let mut skins: Vec<String> = Vec::new();
    // the `Baked` surfaces' index in `surfs` and `rgbGen`, and the normal each vertex is lit
    // with: retail's, the scaled axis renormalised
    let mut baked: Vec<(usize, Option<RgbGen>, LitBy)> = Vec::new();
    let mut surfs: Vec<PropSurf> = Vec::new();
    let mut lit_normals: Vec<Vec3> = Vec::new();
    let mut verts: Vec<DrawVert> = Vec::new();
    let mut vert_colour: Vec<[u8; 4]> = Vec::new();
    let mut vert_tangent: Vec<[[f32; 3]; 2]> = Vec::new();
    let mut groups: BTreeMap<GroupKey, Vec<u32>> = BTreeMap::new();
    let mut tiled: HashSet<String> = HashSet::new();

    // per placement and LOD: skin -> (offset in the group, count); plus bounds
    let mut runs: Vec<(u32, u8, GroupKey, u32, u32)> = Vec::new();
    let mut bounds: Vec<(Vec3, Vec3)> = Vec::new();
    let mut lods: Vec<PropLod> = Vec::new();
    let mut baked_verts = 0;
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
            .map(|s| s.verts.len().max(s.indices.len() / 6).max(1))
            .sum();
        if baked_verts + n > max_verts {
            log::warn!(
                "props: {} past {max_verts} baked vertices, not drawn",
                p.model
            );
            bounds.push((Vec3::ZERO, Vec3::ZERO));
            lods.push(lod);
            continue;
        }
        baked_verts += n;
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
            // retail joins a LOD's surfaces of one skin into one (0x504200)
            let mut joined: HashMap<Option<&String>, usize> = HashMap::new();
            for s in surfaces {
                *joined.entry(materials.get(s.material)).or_default() += s.verts.len();
            }
            for surf in surfaces {
                let Some(skin) = materials.get(surf.material) else {
                    continue;
                };
                let base = verts.len() as u32;
                let draw = draws.entry(skin.clone()).or_insert_with(|| {
                    skins.push(skin.clone());
                    skin_draw(skin)
                });
                if draw.light == SkinLight::Skip {
                    continue;
                }
                if surf.tiles && !tiled.contains(skin) {
                    tiled.insert(skin.clone());
                }
                for v in &surf.verts {
                    let mut dv = bake(p, rot, v);
                    if draw.light != SkinLight::Baked {
                        dv.color = v.color;
                    }
                    vert_colour.push(v.color);
                    vert_tangent.push([
                        (rot * Vec3::from_array(v.tangent)).to_array(),
                        (rot * Vec3::from_array(v.binormal)).to_array(),
                    ]);
                    if li == 0 {
                        lo = lo.min(Vec3::from(dv.pos));
                        hi = hi.max(Vec3::from(dv.pos));
                    }
                    verts.push(dv);
                    lit_normals
                        .push((rot * (p.scale * Vec3::from_array(v.normal))).normalize_or_zero());
                }
                let lit = draw.light == SkinLight::Baked
                    && matches!(draw.rgb, None | Some(RgbGen::LightingDiffuse));
                if draw.light == SkinLight::Baked {
                    let by = match draw.uncached || joined[&Some(skin)] > MAX_CACHED_VERTS {
                        true => LitBy::Gl,
                        false => LitBy::Cache,
                    };
                    baked.push((surfs.len(), draw.rgb.clone(), by));
                }
                surfs.push(PropSurf {
                    placement: pi as u32,
                    lod: li as u8,
                    verts: base as usize..verts.len(),
                    light: draw.light,
                    lit,
                });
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
        for pi in (0..placements.len()).rev() {
            let (lo, hi) = bounds[pi];
            if lo == hi {
                continue;
            }
            model_lights[pi] = Some(l.model_lights((lo + hi) * 0.5));
        }
    }
    // Vertex alpha 255 marks a `lightingDiffuse` skin, which dynamic lights relight (the client's
    // `prop_relight`). A model's own colours keep the alpha they store (cod2-materials.md 9.2).
    let identity = static_light::identity_byte();
    for (surf, rgb, by) in baked {
        let pi = surfs[surf].placement as usize;
        let range = surfs[surf].verts.clone();
        let p = &placements[pi];
        let precalc = static_light::precalc_byte;
        for (v, n) in verts[range.clone()].iter_mut().zip(&lit_normals[range]) {
            v.color = match &rgb {
                None | Some(RgbGen::LightingDiffuse) => match (&lighting, &model_lights[pi]) {
                    (Some(l), Some(m)) => l.vertex_color(m, Vec3::from(v.pos), *n, by),
                    _ => [identity, identity, identity, 255],
                },
                Some(RgbGen::IdentityLighting) => [identity, identity, identity, 0],
                Some(RgbGen::ConstLighting([r, g, b])) => {
                    [precalc(*r), precalc(*g), precalc(*b), 0]
                }
                Some(_) => [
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
            tiles: tiled.contains(&skin),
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
    Props {
        verts,
        surfs,
        vert_lit_normal: lit_normals.iter().map(|n| n.to_array()).collect(),
        vert_colour,
        vert_tangent,
        indices,
        batches,
        skins,
        ranges,
        bounds,
        lods,
    }
}

/// A model's collision triangles in its own frame, unposed, with each surface's run, bind bone
/// frame and stored bounds: the engine clips a script model a surface at a time
/// (docs/research/cod11-combat.md 2.7.1).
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

/// A map's drawn placements, its clipped ones ([`clip_blocks`]) and each distinct model they name,
/// decoded once for [`build_placed`], [`Placed::static_models`] and [`Placed::area_bounds`].
pub struct Placed {
    placements: Vec<Placement>,
    clipped: Vec<ClipBlock>,
    models: HashMap<String, Option<Arc<model::Model>>>,
}

impl Placed {
    pub fn load(fs: &dyn AssetSource, entities: &str) -> Self {
        let blocks: Vec<_> = bsp::entity_blocks(entities).collect();
        let placements: Vec<_> = blocks.iter().filter_map(placement).collect();
        let clipped = clip_blocks(&blocks, fs.game());
        let drawn = placements.iter().map(|p| p.model.as_str());
        let models = load_models(fs, drawn.chain(clipped.iter().map(|b| b.model.as_str())));
        Placed {
            placements,
            clipped,
            models,
        }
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
        Placed {
            placements,
            clipped: Vec::new(),
            models,
        }
    }

    /// Each clipped block with its model, in entity order. One that failed to load is left out:
    /// retail's stands in a model without collision (xmodel-v14-format.md 5.3.2.3).
    fn each(&self) -> impl Iterator<Item = (&ClipBlock, &model::Model)> {
        self.clipped
            .iter()
            .filter_map(|b| Some((b, self.models[&b.model].as_deref()?)))
    }

    /// Every placed prop with collision, each model's surfaces once in its own frame at the bind of
    /// their bones: the engine clips a static model as a script model
    /// (docs/research/cod11-combat.md 2.7.2).
    pub fn static_models(&self) -> StaticModels {
        Self::surfaces(
            self.each().map(|(b, m)| (b.origin, b.angles, b.scale, m)),
            bind_collision_surfs,
        )
    }

    /// The drawn props that hide a man and stop no round: those the clip map's pass never reached,
    /// and of those without collision the ones whose texels cover him ([`hide`]). `cut` reads a skin.
    pub fn unclipped_models(&self, cut: &dyn Fn(&str) -> Cut) -> StaticModels {
        let clips = |p: &Placement| self.clipped.iter().any(|b| b.origin == p.origin);
        let drawn = (self.placements.iter())
            .filter(|p| !is_unregistered(&p.model))
            .filter_map(|p| Some((p, self.models[&p.model].as_deref()?)))
            .filter(|(p, m)| m.collision.is_empty() || !clips(p));
        Self::surfaces(
            drawn.map(|(p, m)| (p.origin, p.angles, p.scale, m)),
            |m| match m.collision.is_empty() {
                true => hide::hiding_surfs(m, cut),
                false => bind_collision_surfs(m),
            },
        )
    }

    fn surfaces<'a>(
        placed: impl Iterator<Item = (Vec3, Vec3, Vec3, &'a model::Model)>,
        bind: impl Fn(&model::Model) -> (Vec<ModelTri>, Vec<ModelSurf>),
    ) -> StaticModels {
        let mut out = StaticModels::default();
        let mut runs: HashMap<*const model::Model, Range<usize>> = HashMap::new();
        for (origin, angles, scale, model) in placed {
            let axis = rotation(angles) * Mat3::from_diagonal(scale);
            // The engines refuse a scale axis at 0 before this (`static_model_error`); only
            // the tools still load one (xmodel-v14-format.md 5.3.2.1).
            if axis.determinant() == 0.0 {
                continue;
            }
            let run = runs
                .entry(std::ptr::from_ref(model))
                .or_insert_with(|| {
                    let (tris, surfs) = bind(model);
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
                origin,
                axis,
                surfs: run,
            });
        }
        out
    }

    /// The world box each collidable `misc_model` is filed under in the entity area tree
    /// (docs/research/cod11-combat.md 14.7), in entity order: `cod_lnxded` 0x8051420, 0x80c241c,
    /// 0x80594c4, contents masked `& 0xdfff7ffb`.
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
                    let w = rot * (p.scale * c);
                    lo = lo.min(w);
                    hi = hi.max(w);
                }
            }
            out.push((lo + p.origin, hi + p.origin));
        }
        out
    }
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

    /// Retail data; true of at least one prop.
    #[test]
    fn mp_pavlov_props_stop_shots_and_not_moves() {
        use crate::collision::CollisionWorld;
        use crate::patch::{Arith, TraceBuild};
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let bsp = bsp::parse(&crate::testing::real_bsp().unwrap()).unwrap();
        let statics = static_models(&fs, &bsp.entities);
        assert!(statics.placed.len() > 50, "{}", statics.placed.len());
        let bare = CollisionWorld::build(&bsp, &[]);
        let world = CollisionWorld::with_statics(&bsp, &statics, TraceBuild::server(Arith::Kept));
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
"classname" "Misc_Model"
}
{
"model" "xmodel/airborne"
"origin" "4 5 6"
"classname" "mp_deathmatch_spawn"
}
"#;

    /// The classname in any case, as the clip pass takes it (CoDMP.exe 0x4dc614).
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
                precalc: Vec3::new(0.5, 0.25, 0.0),
            }
        );
        assert_eq!(
            p[1],
            Placement {
                model: "crate_misc1".into(),
                origin: Vec3::new(1.0, 2.0, 3.0),
                angles: Vec3::ZERO,
                scale: Vec3::ONE,
                precalc: Vec3::ONE,
            }
        );
    }

    /// Retail reads `modelscale` with `atof` (CoDMP.exe 0x4dbc5b, CoDUOMP.exe 0x50cc5f) and tests
    /// neither scale key for 0 (0x4dbc01..0x4dbc6b).
    #[test]
    fn a_misc_models_keys_give_its_scale_and_angles() {
        let got = |model: &str, keys: &str| {
            let e = format!("{{\n\"model\" \"{model}\"\n{keys}\n\"classname\" \"misc_model\"\n}}");
            placements(&e).first().map(|p| (p.scale, p.angles))
        };
        let scale = |x, y, z| Some((Vec3::new(x, y, z), Vec3::ZERO));
        let angles = |p, y, r| Some((Vec3::ONE, Vec3::new(p, y, r)));
        for (keys, want) in [
            // "angle" is a yaw shorthand, and a full "angles" wins over it
            (r#""angle" "45""#, angles(0.0, 45.0, 0.0)),
            (
                "\"angle\" \"45\"\n\"angles\" \"1 2 3\"",
                angles(1.0, 2.0, 3.0),
            ),
            (
                "\"modelscale\" \"3.5\"\n\"modelscale_vec\" \"0.8 0.8 0.7\"",
                scale(0.8, 0.8, 0.7),
            ),
            (r#""modelscale" "0""#, scale(0.0, 0.0, 0.0)),
            (r#""modelscale_vec" "1 1 0""#, scale(1.0, 1.0, 0.0)),
            // the stock typos keep their leading number
            (r#""modelscale" "1.25'""#, scale(1.25, 1.25, 1.25)),
            (r#""modelscale" "1..5""#, scale(1.0, 1.0, 1.0)),
            (r#""modelscale" "2'""#, scale(2.0, 2.0, 2.0)),
            (r#""modelscale" "1/5""#, scale(1.0, 1.0, 1.0)),
        ] {
            assert_eq!(got("xmodel/a", keys), want, "{keys}");
        }
        assert_eq!(got("*3", ""), None, "not an xmodel");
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
            precalc: Vec3::ONE,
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

    #[test]
    fn a_flattened_prop_bakes_its_face_normal() {
        let p = Placement {
            model: "a".into(),
            origin: Vec3::ZERO,
            angles: Vec3::ZERO,
            scale: Vec3::new(2.0, 1.0, 0.0),
            precalc: Vec3::ONE,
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
            &Placed::load_drawn(&fs, &ent("1")),
            None,
            &|_| SkinDraw::default(),
            MAX_PROP_VERTS,
        );
        let both = ent("0") + &ent("1");
        let props = build_with(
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

    #[test]
    fn placements_that_share_a_mesh_stop_at_the_budget() {
        for (what, verts, indices, drawn) in [
            ("vertices", 10, 3, 5),
            ("triangles", 3, 60, 5),
            ("empty surfaces", 0, 0, 50),
        ] {
            let mut m = model::Model::rig("a", Vec::new());
            m.lods[0].materials = vec!["a".into()];
            m.lods[0].surfaces = vec![model::Surface {
                verts: vec![bytemuck::Zeroable::zeroed(); verts],
                indices: vec![0; indices],
                material: 0,
                tiles: false,
            }];
            let place = |_| Placement {
                model: "a".into(),
                origin: Vec3::ZERO,
                angles: Vec3::ZERO,
                scale: Vec3::ONE,
                precalc: Vec3::ONE,
            };
            let placed = Placed {
                placements: (0..100).map(place).collect(),
                clipped: Vec::new(),
                models: [("a".to_string(), Some(Arc::new(m)))].into(),
            };
            let props = build_with(&placed, None, &|_| SkinDraw::default(), 50);
            assert_eq!(props.surfs.len(), drawn, "{what}");
        }
    }

    /// The clip load's refusal names the first zero axis of the later scale
    /// key, in entity order (xmodel-v14-format.md 5.3.2.1).
    #[test]
    fn a_zero_clip_scale_axis_names_the_first_placement() {
        let ent = |model: &str, keys: &str| {
            format!("{{\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/{model}\"\n{keys}}}\n")
        };
        let err = |ents: &str| static_model_error(ents, Game::Cod1, false);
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

    /// xmodel-v14-format.md 5.3.2.3; `{` clears only the buffer's first byte.
    #[test]
    fn the_clip_pass_tests_every_misc_model_block_it_reaches() {
        let block = |keys: &str| format!("{{\n\"classname\" \"MISC_Model\"\n{keys}}}\n");
        let err = |ents: &str| static_model_error(ents, Game::Cod1, false);
        let clips =
            |ents: &str, game| clip_blocks(&bsp::entity_blocks(ents).collect::<Vec<_>>(), game);
        let names = |ents: &str, game| -> Vec<String> {
            clips(ents, game).into_iter().map(|b| b.model).collect()
        };
        let seven = block("\"model\" \"xmodel/\"\n");
        assert_eq!(err(&seven).as_deref(), Some("Invalid static model name"));
        assert_eq!(
            static_model_error(
                &format!("{{\n\"origin\" \"1 -2 3.5\"\n{}", &seven[2..]),
                Game::Cod1,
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
        // the clipped blocks: the cut one is the last, and CoD2 reads on past it
        let ents =
            spawn.to_string() + &block("") + &cut + &path + &block("\"model\" \"XMODEL/b\"\n");
        assert_eq!(names(&ents, Game::Cod1), ["airborne", "a"]);
        assert_eq!(names(&ents, Game::Cod2), ["a", "b"]);
        assert_eq!(
            static_model_error(&(cut + &seven), Game::Cod2, false).as_deref(),
            Some("Static model [a] has x scale of 0.0")
        );
        // no arm reads `angle`, which the draw turns by
        let turned = block("\"model\" \"xmodel/a\"\n\"angle\" \"90\"\n");
        assert_eq!(clips(&turned, Game::Cod1)[0].angles, Vec3::ZERO);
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
        let cased = Placed::load(&fs, &both.replacen("xmodel/c", "xmodel/C", 1)).static_models();
        assert_eq!(
            cased.tris.len(),
            statics.tris.len(),
            "one file, two spellings"
        );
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
    fn build_stops_baking_at_the_vertex_cap() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let one = "{\n\"model\" \"xmodel/crate_misc1a\"\n\"origin\" \"0 0 0\"\n\"classname\" \"misc_model\"\n}";
        let n = build_with(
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
            &Placed::load_drawn(&fs, &three),
            None,
            &|_| SkinDraw::default(),
            2 * n,
        );
        assert_eq!(props.verts.len(), 2 * n);
        assert_eq!(props.bounds.len(), 3);
        assert_eq!(props.bounds[2], (Vec3::ZERO, Vec3::ZERO));
    }

    /// It keeps the `shadow_*` models the collision reads.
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
        let own = build_with(&Placed::load_drawn(&fs, ents), None, draw, MAX_PROP_VERTS);
        let off = build_with(&shared, None, draw, MAX_PROP_VERTS);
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
            &Placed::load_drawn(&fs, ents),
            None,
            &|_| SkinDraw::default(),
            MAX_PROP_VERTS,
        );
        assert!(props.verts.iter().all(|v| v.color[3] == 255), "rgb None");
        let constant = |_: &str| SkinDraw {
            rgb: Some(RgbGen::ConstLighting([0.4, 0.3, 0.1])),
            ..SkinDraw::default()
        };
        let tinted = build_with(
            &Placed::load_drawn(&fs, ents),
            None,
            &constant,
            MAX_PROP_VERTS,
        );
        let byte = static_light::precalc_byte;
        let want = [byte(0.4), byte(0.3), byte(0.1), 0];
        assert!(
            tinted.verts.iter().all(|v| v.color == want),
            "constLighting"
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

    /// The chateau staff car's body is `metal_env`.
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
    fn lights_a_maps_props_per_vertex() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let data = crate::testing::stock_file(&fs, "maps/mp/mp_carentan.bsp");
        let bsp = bsp::parse(&data).unwrap();
        let mut lighting = StaticLighting::new(&bsp);
        let props = build(&fs, &bsp, &mut lighting, &|_| SkinDraw::default());
        for b in &props.batches {
            let img = crate::assets::load_skin_image(&fs, &b.skin);
            assert!(!is_default_image(&img), "{}: the default image", b.skin);
        }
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
        // CoDMP.exe 1.1's own (cod11-light-grid-and-leaf-lights.md 8.1)
        for (what, p, rgb) in [
            (
                "a crate's top",
                [80.148, 1931.5591, -83.3403],
                [163, 163, 157],
            ),
            (
                "a crate's side",
                [-448.3895, 1002.5761, 26.8303],
                [84, 80, 79],
            ),
            ("a sandbag", [67.6044, 1107.1031, 30.0209], [148, 131, 115]),
            (
                "a shaded crate",
                [847.471, 3591.1982, 12.2532],
                [26, 30, 35],
            ),
        ] {
            let at = |v: &&DrawVert| Vec3::from(v.pos).distance(Vec3::from(p)) < 0.01;
            let ours: Vec<_> = props.verts.iter().filter(at).map(|v| v.color).collect();
            let same = |c: &[u8; 4]| (0..3).all(|k| c[k].abs_diff(rgb[k]) <= 1);
            assert!(ours.iter().any(same), "{what}: {ours:?}, retail {rgb:?}");
        }
        for (what, centre, sky) in [
            (
                "corners under the ground",
                [1741.826, 1854.7253, -6.77746],
                0.669_180_3,
            ),
            (
                "corners on the ground's face",
                [-403.0, 1000.9908, 40.45679],
                0.818_625_7,
            ),
        ] {
            let m = lighting.model_lights(Vec3::from(centre));
            let ours = m.lights.iter().find(|(l, _)| l.kind == 8).map(|l| l.1);
            let same = ours.is_some_and(|w| (w - sky).abs() < 1e-4);
            assert!(same, "{what}: sky {ours:?}, retail {sky}");
        }
        // mp_chateau's suit of armour: two surfaces of one skin, 1188 and 252 vertices, in a cone
        // light
        let data = crate::testing::stock_file(&fs, "maps/mp/mp_chateau.bsp");
        let bsp = bsp::parse(&data).unwrap();
        let mut lighting = StaticLighting::new(&bsp);
        let props = build(&fs, &bsp, &mut lighting, &|_| SkinDraw::default());
        let models = placements(&bsp.entities);
        let suit = |s: &&PropSurf| models[s.placement as usize].model == "armorsuit";
        let mut surfs = 0;
        for s in props.surfs.iter().filter(suit) {
            let (lo, hi) = props.bounds[s.placement as usize];
            let m = lighting.model_lights((lo + hi) * 0.5);
            let differs = s.verts.clone().any(|v| {
                let (p, n) = (props.verts[v].pos.into(), props.vert_lit_normal[v].into());
                let [cache, gl] =
                    [LitBy::Cache, LitBy::Gl].map(|by| lighting.vertex_color(&m, p, n, by));
                assert_eq!(props.verts[v].color, gl, "surface {surfs}");
                cache != gl
            });
            assert!(differs, "surface {surfs} is in the light");
            surfs += 1;
        }
        assert_eq!(surfs, 2);
    }
}
