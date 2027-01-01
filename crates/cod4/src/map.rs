//! One map out of its walked zone: the render world's vertices, surfaces,
//! materials, cells and static models, the entity string, and the
//! collision map's counts with every index in it range-checked. Layouts
//! and the evidence for each: `docs/research/cod4-world.md`. [`ServerMap`] is the part a server
//! reads.

use crate::assets::material::Image;
use crate::assets::model::{XModel, XSurface};
use crate::assets::world::{ClipMap, GfxCell, GfxWorld};
use crate::assets::{Assets, Id};
use crate::install::Install;
use crate::state::{GfxState, caster_state, draw_state};
use crate::techset::{TechClass, classify};
use crate::walk::{
    Keep, WalkedFile, f32_at, i16_at, i32_at, limit, u16_at, u16s, u32_at, vec3_at, walk_file,
};
use crate::zone::Pointer;
use anyhow::{Context, Result, bail, ensure};
use std::collections::{HashMap, HashSet};
use vcod_common::material::{Clamp, TexFilter};
use vcod_common::treecheck::{RUN_FOLD, check_forest, check_forest_walks, check_runs, spend};

/// The most vertices the static models' meshes may hold, each LOD counted. All models of
/// common_mp, the zone with the most, have 1.4 million.
const MAX_MODEL_VERTS: u64 = 10 << 20;

/// `GfxWorldVertex` decoded (0x2C: xyz, binormal sign, colour, texture
/// and lightmap coordinates, packed normal and tangent).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WorldVertex {
    pub pos: [f32; 3],
    /// The binormal is `cross(normal, tangent) * binormal_sign`.
    pub binormal_sign: f32,
    /// R, G, B, A (stored B, G, R, A).
    pub color: [u8; 4],
    pub uv: [f32; 2],
    pub lm_uv: [f32; 2],
    pub normal: [f32; 3],
    pub tangent: [f32; 3],
}

/// A packed normal or tangent: three bytes centred on 127 and a fourth
/// that scales all three by `(w + 192) / 32385`, the scale stored as a
/// float before the three products (iw3mp.exe 0x624003, cod4-world.md 1).
pub fn unpack_unit_vec([x, y, z, w]: [u8; 4]) -> [f32; 3] {
    let scale = (f32::from(w) + 192.0) / 32385.0;
    [x, y, z].map(|c| (f32::from(c) - 127.0) * scale)
}

impl WorldVertex {
    fn decode(b: &[u8]) -> Self {
        WorldVertex {
            pos: vec3_at(b, 0),
            binormal_sign: f32_at(b, 12),
            color: [b[18], b[17], b[16], b[19]],
            uv: [f32_at(b, 20), f32_at(b, 24)],
            lm_uv: [f32_at(b, 28), f32_at(b, 32)],
            normal: unpack_unit_vec(b[36..40].try_into().unwrap()),
            tangent: unpack_unit_vec(b[40..44].try_into().unwrap()),
        }
    }
}

impl ModelVertex {
    pub(crate) fn decode(b: &[u8]) -> Self {
        ModelVertex {
            pos: vec3_at(b, 0),
            color: [b[18], b[17], b[16], b[19]],
            uv: unpack_tex_coords(u32_at(b, 20)),
            normal: unpack_unit_vec(b[24..28].try_into().unwrap()),
            tangent: unpack_unit_vec(b[28..32].try_into().unwrap()),
            binormal_sign: f32_at(b, 12),
        }
    }
}

/// `GfxSurface` (0x30) with its `srfTriangles_t`: `tri_count` triangles at
/// `base_index` of [`Map::indices`], each index relative to `first_vertex`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    /// Index into [`Map::materials`].
    pub material: u32,
    /// Index into [`Map::lightmaps`], or [`NO_LIGHTMAP`].
    pub lightmap: u8,
    pub reflection_probe: u8,
    pub primary_light: u8,
    pub flags: u8,
    pub first_vertex: u32,
    pub vertex_count: u16,
    pub tri_count: u16,
    pub base_index: u32,
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
}

/// A surface's `lightmapIndex` when it has no lightmap.
pub const NO_LIGHTMAP: u8 = 31;

/// A material as the map uses it: its technique set by name and class,
/// and each texture's image by name.
#[derive(Clone, Debug, Default)]
pub struct MapMaterial {
    pub name: String,
    /// `None` only for a material whose techset slot is null. Names here
    /// and in [`MapTexture::image`] drop a stub's `,` ([`stub_name`]).
    pub techset: Option<String>,
    pub class: Option<TechClass>,
    pub sort_key: u8,
    /// `surfaceTypeBits`.
    pub surface_types: u32,
    /// The decal state flag or `nomarks`: no impact mark falls on it (cod4-effects.md 21).
    pub nomarks: bool,
    pub textures: Vec<MapTexture>,
    /// `GfxStateBits.loadBits` per entry.
    pub state_bits: Vec<[u32; 2]>,
    /// `stateBitsEntry`: per technique type, its entry in `state_bits`.
    pub state_bits_entry: Vec<u8>,
    /// The lit view's state ([`draw_state`]); `None` when no drawing
    /// technique names an entry.
    pub draw_state: Option<GfxState>,
    /// The sun shadow map's caster state ([`caster_state`]); `None` casts
    /// no shadow.
    pub caster_state: Option<GfxState>,
    /// `MaterialConstantDef`s: the name's [`sampler_hash`] and the literal.
    pub constants: Vec<(u32, [f32; 4])>,
    /// `None` where the walk kept none.
    pub water: Option<WaterSpectrum>,
    /// What 1.7's material order reads ([`crate::drawsurf`]); a stub
    /// technique set's keys come from [`Map::resolve_material_orders`].
    pub order: crate::drawsurf::MaterialOrder,
}

/// `water_t`'s stored spectrum: `H0` and `wTerm` per texel of its `M` x
/// `N` (cod4-world.md 9.8).
#[derive(Clone, Debug, PartialEq)]
pub struct WaterSpectrum {
    pub m: usize,
    pub n: usize,
    pub h0: Vec<[f32; 2]>,
    pub w_term: Vec<f32>,
}

/// `MaterialTextureDef`: the sampler's name hash and the image.
#[derive(Clone, Debug)]
pub struct MapTexture {
    pub semantic: u8,
    pub name_hash: u32,
    /// The sampler's name when the hash is a stock one ([`SAMPLERS`]).
    pub sampler: Option<&'static str>,
    pub state: SamplerState,
    pub image: Option<String>,
}

/// `MaterialTextureDef::samplerState` (cod4-world.md 9.11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SamplerState(pub u8);

impl SamplerState {
    /// Whether the byte names a filter and no mip filter.
    pub fn no_mips(self) -> bool {
        self.0 & 7 != 0 && self.0 & 0x18 == 0
    }

    pub fn clamp(self) -> Clamp {
        Clamp {
            s: self.0 & 0x20 != 0,
            t: self.0 & 0x40 != 0,
        }
    }

    pub fn filter(self) -> TexFilter {
        match (self.0 & 7, self.0 >> 3 & 3) {
            (1, _) => TexFilter::Point,
            (3, 2) => TexFilter::Aniso2Trilinear,
            (4, 2) => TexFilter::Aniso4Trilinear,
            (4, _) => TexFilter::Aniso4,
            _ => TexFilter::Common,
        }
    }
}

/// The sampler names a stock material's texture defs carry, hashed by
/// [`sampler_hash`].
pub const SAMPLERS: [&str; 4] = ["colorMap", "detailMap", "normalMap", "specularMap"];

/// `R_HashString` over a sampler or constant name: `h = (c | 0x20) ^ (33 * h)`.
pub fn sampler_hash(name: &str) -> u32 {
    name.bytes()
        .fold(0u32, |h, c| u32::from(c | 0x20) ^ h.wrapping_mul(33))
}

fn sampler_name(hash: u32) -> Option<&'static str> {
    SAMPLERS.into_iter().find(|s| sampler_hash(s) == hash)
}

/// `GfxStaticModelDrawInst` (0x4C): a placed model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StaticModel {
    pub model: Option<String>,
    /// Index into [`Map::models`], `None` for a model with no geometry kept,
    /// a stub's until [`Map::resolve_static_models`].
    pub mesh: Option<usize>,
    pub origin: [f32; 3],
    /// Rows: forward, left, up.
    pub axis: [[f32; 3]; 3],
    pub scale: f32,
    pub cull_dist: f32,
    pub reflection_probe: u8,
    pub primary_light: u8,
    pub flags: u8,
    /// `GfxStaticModelInst`'s bounds' centre, where its light grid sample
    /// is taken (`R_SetStaticModelLighting`).
    pub lighting_origin: [f32; 3],
    /// `groundLighting`, B, G, R, A as stored; non-zero lights the whole
    /// model with it instead of the grid.
    pub ground_lighting: [u8; 4],
}

/// An xmodel's first LOD: its surfaces in model space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelMesh {
    pub name: String,
    pub surfaces: Vec<ModelSurface>,
    /// `lodInfo[i].dist` for each of the model's `numLods`, LOD 0 first:
    /// LOD `i` draws below its distance.
    pub lod_dists: Vec<f32>,
    /// LODs 1 and on, in model space as `surfaces` is.
    pub coarser: Vec<Vec<ModelSurface>>,
}

/// One `XSurface` of a model's first LOD: `GfxPackedVertex` (0x20)
/// decoded, triangles indexing them, and the surface's material.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSurface {
    /// Index into [`Map::materials`].
    pub material: u32,
    pub vertices: Vec<ModelVertex>,
    pub indices: Vec<u16>,
}

/// `GfxPackedVertex` decoded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ModelVertex {
    pub pos: [f32; 3],
    /// R, G, B, A.
    pub color: [u8; 4],
    pub uv: [f32; 2],
    pub normal: [f32; 3],
    pub tangent: [f32; 3],
    /// The binormal is `cross(normal, tangent)` times this.
    pub binormal_sign: f32,
}

/// `GfxCullGroup` (0x20): bounds and a run of `dpvs.sortedSurfIndex`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CullGroup {
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
    pub surface_count: u32,
    pub start_surf_index: u32,
}

/// A `ComPrimaryLight` (0x44): the map's lights, the sun among them.
#[derive(Clone, Debug, PartialEq)]
pub struct PrimaryLight {
    /// `GFX_LIGHT_TYPE_*`: 1 the sun, 2 a spot, 3 an omni.
    pub kind: u8,
    /// `canUseShadowMap` (byte 1): a spot that may take a shadow map
    /// (cod4-world.md 3.5).
    pub can_shadow: bool,
    /// The spot's exponent.
    pub exponent: u8,
    pub color: [f32; 3],
    /// The unit vector toward the light: toward the sun, against a
    /// spot's beam.
    pub dir: [f32; 3],
    pub origin: [f32; 3],
    pub radius: f32,
    pub cos_half_fov_outer: f32,
    pub cos_half_fov_inner: f32,
    pub cos_half_fov_expanded: f32,
    /// How far a light entity may turn the light (+0x38), a cosine: below
    /// 1 its angles turn it, above -1 within this of `dir`
    /// (cod4-world.md 3.5.2.2).
    pub rotation_limit: f32,
    /// How far a light entity may move it (+0x3c): above 0 its origin
    /// moves it, within this of `origin`.
    pub translation_limit: f32,
    /// Its light def (`GfxLightDef`), whose image is its attenuation.
    pub def: Option<String>,
}

/// The zone's comworld lights (`ComPrimaryLight`, 0x44 each), none
/// without one comworld.
pub fn primary_lights(a: &Assets) -> Vec<PrimaryLight> {
    let [cw] = &a.com_worlds[..] else {
        return Vec::new();
    };
    cw.primary_lights
        .iter()
        .map(|(b, def)| PrimaryLight {
            kind: b[0],
            can_shadow: b[1] != 0,
            exponent: b[2],
            color: vec3_at(b, 4),
            dir: vec3_at(b, 16),
            origin: vec3_at(b, 28),
            radius: f32_at(b, 40),
            cos_half_fov_outer: f32_at(b, 44),
            cos_half_fov_inner: f32_at(b, 48),
            cos_half_fov_expanded: f32_at(b, 52),
            rotation_limit: f32_at(b, 56),
            translation_limit: f32_at(b, 60),
            def: def.clone(),
        })
        .collect()
}

/// [`Map::cell_at`] over the dpvs tree's parts.
fn cell_for_point(cells: usize, n: &[u16], planes: &[Plane], p: [f32; 3]) -> Option<usize> {
    let mut k = 0usize;
    // A malformed tree must not spin.
    for _ in 0..n.len() {
        let v = *n.get(k)? as usize;
        if v <= cells {
            return v.checked_sub(1);
        }
        let pl = planes.get(v - (cells + 1))?;
        let d = p[0] * pl.normal[0] + p[1] * pl.normal[1] + p[2] * pl.normal[2] - pl.dist;
        k += if d <= 0.0 { *n.get(k + 1)? as usize } else { 2 };
    }
    None
}

/// A map's cells, their probe lists and the probes' origins, for
/// [`ProbeFinder::at`].
#[derive(Clone, Debug, Default)]
pub struct ProbeFinder {
    cell_probes: Vec<Vec<u8>>,
    nodes: Vec<u16>,
    planes: Vec<Plane>,
    origins: Vec<[f32; 3]>,
}

impl ProbeFinder {
    /// `R_CalcReflectionProbeIndex` (1.7 0x6077c0, cod4-world.md 9.7): the probe nearest `p` among
    /// its cell's, the first on a tie (0x607490); outside every cell the nearest of all but probe 0
    /// (0x607710).
    pub fn at(&self, p: [f32; 3]) -> u8 {
        let dist = |i: u8| {
            self.origins.get(usize::from(i)).map_or(f32::MAX, |o| {
                let d = [p[0] - o[0], p[1] - o[1], p[2] - o[2]];
                d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
            })
        };
        let nearest = |probes: &mut dyn Iterator<Item = u8>| {
            let (mut best, mut best_dist) = (0u8, f32::MAX);
            for i in probes {
                let d = dist(i);
                if best_dist > d {
                    (best, best_dist) = (i, d);
                }
            }
            best
        };
        let cell = cell_for_point(self.cell_probes.len(), &self.nodes, &self.planes, p);
        match cell.and_then(|c| self.cell_probes.get(c)) {
            Some(c) => nearest(&mut c.iter().copied()),
            None => nearest(&mut (1..self.origins.len().min(255) as u8)),
        }
    }
}

/// A packed texture coordinate pair, `u` in the high half and `v` in the low, each a 16-bit float.
/// iw3mp.exe 0x5648e0 rebases the exponent by 112 and has no zero, denormal or infinity case but a
/// half that is all zero bits.
pub fn unpack_tex_coords(packed: u32) -> [f32; 2] {
    fn widen(half: u32) -> f32 {
        if half == 0 {
            return 0.0;
        }
        let sign = (half & 0x8000) << 16;
        let exponent = ((half >> 10 & 0x1f) + 112) << 23;
        let mantissa = (half & 0x3ff) << 13;
        f32::from_bits(sign | exponent | mantissa)
    }
    [widen(packed >> 16), widen(packed & 0xffff)]
}

/// A `cplane_s` (0x14): normal and distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub normal: [f32; 3],
    pub dist: f32,
}

/// One map: what the client draws and what the server needs to know is
/// there. Built from the map zone's walk ([`Map::from_assets`]).
#[derive(Debug, Default)]
pub struct Map {
    /// The gfx world's name, `maps/mp/<map>.d3dbsp`.
    pub bsp_name: String,
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
    pub vertices: Vec<WorldVertex>,
    pub indices: Vec<u16>,
    pub surfaces: Vec<Surface>,
    /// The world's list, then any a surface adds, then the static models', then the sun's flare.
    pub materials: Vec<MapMaterial>,
    /// `MapWorld::mark_materials`.
    pub mark_materials: Vec<(u32, Option<u32>)>,
    /// Primary and secondary image per lightmap.
    pub lightmaps: Vec<[Option<String>; 2]>,
    pub reflection_probes: Vec<Option<String>>,
    /// Probe for probe with [`Map::reflection_probes`].
    pub reflection_probe_origins: Vec<[f32; 3]>,
    pub sky_image: Option<String>,
    pub outdoor_image: Option<String>,
    /// The box the outdoor image and its heights span.
    pub outdoor_box: [[f32; 3]; 2],
    /// Portals name cells by index; every one is checked in range.
    pub cells: Vec<GfxCell>,
    /// `dpvs.sortedSurfIndex`: what a cell tree's surface range indexes.
    pub sorted_surfaces: Vec<u16>,
    pub dpvs_planes: Vec<Plane>,
    pub dpvs_nodes: Vec<u16>,
    /// `skySurfIndices`: the surfaces the sky draws, indices into
    /// [`Map::surfaces`].
    pub sky_surfaces: Vec<u32>,
    /// `GfxBrushModel` surface runs (`startSurfIndex`, `surfaceCount`);
    /// model 0 is the world.
    pub brush_models: Vec<(u16, u16)>,
    pub cull_groups: Vec<CullGroup>,
    pub static_models: Vec<StaticModel>,
    /// The first LOD of each static model's xmodel, each once.
    pub models: Vec<ModelMesh>,
    /// The comworld's primary lights; [`Map::sun`] picks the sun.
    pub primary_lights: Vec<PrimaryLight>,
    /// Each primary light's region hulls (`GfxWorld::lightRegion`).
    pub light_regions: Vec<Vec<crate::assets::world::LightRegionHull>>,
    /// `GfxWorld::shadowGeom` by primary light: places in [`Map::surfaces`] and
    /// [`Map::static_models`] a spot's shadow map draws.
    pub shadow_geom: Vec<[Vec<u16>; 2]>,
    /// `sunPrimaryLightIndex`.
    pub sun_light_index: u32,
    /// `GfxWorld::sunLight`'s colour, the sun's `sunDiffuse`
    /// (cod4-world.md 9.6.1).
    pub sun_colour: [f32; 3],
    /// [`crate::assets::world::GfxWorld::sun_parse`].
    pub sun_parse: [f32; 3],
    /// What draws the sun (cod4-world.md 14).
    pub sun_flare: Option<vcod_common::sun::MapSun>,
    pub entity_string: String,
    /// Each `{ }` block's pairs in order.
    pub entities: Vec<Vec<(String, String)>>,
    /// The light grid the static models are lit from.
    pub light_grid: Option<crate::lightgrid::LightGrid>,
    /// [`Map::materials`]' places by name, of the first `.1` of them.
    pub(crate) places: (HashMap<String, u32>, usize),
}

/// What a server reads of a map zone beside its clip map.
#[derive(Debug)]
pub struct ServerMap {
    /// The gfx world's bounds.
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
    pub entity_string: String,
    /// Each `{ }` block's pairs in order.
    pub entities: Vec<Vec<(String, String)>>,
    /// The comworld's primary lights.
    pub primary_lights: Vec<PrimaryLight>,
}

impl ServerMap {
    /// [`Map::load`] for a server: the walk keeps the clip map's arrays and
    /// drops what is drawn or heard.
    pub fn load(install: &Install, language: &str, name: &str) -> Result<(ServerMap, WalkedFile)> {
        let path = install.zone_path(language, name)?;
        let walked = Map::walk_zone(&path, name, Keep::Collision)?;
        let map = ServerMap::from_assets(&walked.assets).with_context(|| name.to_string())?;
        Ok((map, walked))
    }

    /// The map in a zone walked with [`Keep::Collision`] or more, its clip
    /// map checked.
    pub(crate) fn from_assets(a: &Assets) -> Result<ServerMap> {
        let (world, clip) = one_map(a)?;
        check_clip(clip)?;
        ServerMap::of(a, world, clip)
    }

    fn of(a: &Assets, world: &GfxWorld, clip: &ClipMap) -> Result<ServerMap> {
        let ents = clip
            .map_ents
            .map(|e| &a.map_ents[e.index()])
            .context("clip map without map_ents")?;
        let text = &ents.entity_string;
        let text = text.strip_suffix(&[0]).unwrap_or(text);
        let entity_string = vcod_common::text::latin1(text);
        Ok(ServerMap {
            mins: world.mins,
            maxs: world.maxs,
            entities: vcod_common::bsp::entity_block_pairs(&entity_string),
            entity_string,
            primary_lights: primary_lights(a),
        })
    }
}

/// A map zone's one gfx world and one clip map.
fn one_map(a: &Assets) -> Result<(&GfxWorld, &ClipMap)> {
    let [g] = &a.gfx_worlds[..] else {
        bail!("{} gfx worlds", a.gfx_worlds.len());
    };
    let clip = match (&a.clip_maps_pvs[..], &a.clip_maps[..]) {
        ([c], []) => c,
        ([], [c]) => &c.0,
        (p, s) => bail!("{} + {} clip maps", p.len(), s.len()),
    };
    Ok((g, clip))
}

impl Map {
    /// Walks `zone/<language>/<name>.ff` (or a usermap's,
    /// [`Install::zone_file`]) with the bulk data kept and builds the map;
    /// the walk is returned too, for its images.
    pub fn load(install: &Install, language: &str, name: &str) -> Result<(Map, WalkedFile)> {
        let path = install.zone_path(language, name)?;
        let walked = Map::walk_zone(&path, name, Keep::All)?;
        let map = Map::from_assets(&walked.assets).with_context(|| name.to_string())?;
        Ok((map, walked))
    }

    /// [`Map::load`]'s walk of map `name`'s zone at `path`, which leaves no
    /// offset unresolved.
    pub fn walk_zone(path: &std::path::Path, name: &str, keep: Keep) -> Result<WalkedFile> {
        let walked = walk_file(path, keep)?;
        ensure!(
            walked.stats.unresolved.is_empty(),
            "{name}: unresolved offsets {:?}",
            walked.stats.unresolved
        );
        Ok(walked)
    }

    /// The map in a zone walked with [`Keep::All`]: its one gfx world and
    /// one clip map.
    pub fn from_assets(a: &Assets) -> Result<Map> {
        let (world, clip) = one_map(a)?;
        let mut map = render_world(a, world)?;
        check_clip(clip)?;
        let read = ServerMap::of(a, world, clip)?;
        map.primary_lights = read.primary_lights;
        map.entity_string = read.entity_string;
        map.entities = read.entities;
        Ok(map)
    }

    /// Gives each static model the map's zone names only as a stub the
    /// geometry of the first of `zones` (highest priority first) that holds it.
    pub fn resolve_static_models(&mut self, zones: &[&Assets]) -> Result<()> {
        let mut mesh_of: HashMap<String, Option<usize>> = HashMap::new();
        let mut left = MAX_MODEL_VERTS;
        for i in 0..self.static_models.len() {
            let sm = &self.static_models[i];
            let Some(name) = sm.model.as_deref().and_then(|m| m.strip_prefix(',')) else {
                continue;
            };
            let mesh = match mesh_of.get(name) {
                Some(&m) => m,
                None => {
                    let name = name.to_owned();
                    let mesh = match whole_xmodel(zones, &name) {
                        Some((z, x)) => {
                            model_mesh(x, &mut left, &mut |id| self.add_material(z, id))?
                        }
                        None => None,
                    };
                    let mesh = mesh.map(|m| {
                        self.models.push(m);
                        self.models.len() - 1
                    });
                    mesh_of.insert(name, mesh);
                    mesh
                }
            };
            self.static_models[i].mesh = mesh;
        }
        Ok(())
    }

    /// Fills the material order keys of each material whose technique set
    /// the map's zone holds only as a stub, from the first of `zones`
    /// (highest priority first) that holds the set's techniques.
    pub fn resolve_material_orders(&mut self, zones: &[&Assets]) {
        let mut sets: HashMap<&str, (&Assets, &crate::assets::material::TechSet)> = HashMap::new();
        for &z in zones.iter().rev() {
            for t in &z.techsets {
                if t.techniques.iter().any(Option::is_some) {
                    sets.insert(stub_name(&t.name), (z, t));
                }
            }
        }
        for m in &mut self.materials {
            if m.order.has_techset() {
                continue;
            }
            if let Some(&(z, t)) = m.techset.as_deref().and_then(|n| sets.get(n)) {
                m.order.set_techset(z, t);
            }
        }
    }

    /// The sun: primary light `sunPrimaryLightIndex`, when the comworld
    /// has it.
    pub fn sun(&self) -> Option<&PrimaryLight> {
        self.primary_lights.get(self.sun_light_index as usize)
    }

    /// `R_CellForPoint` over `dpvsPlanes.nodes`: an entry below `cells + 1` is a leaf naming cell
    /// `entry - 1` (0 for none); any other tests plane `entry - (cells + 1)` and steps 2 entries on
    /// in front of it, `node[1]` entries on behind it or on it.
    pub fn cell_at(&self, p: [f32; 3]) -> Option<usize> {
        cell_for_point(self.cells.len(), &self.dpvs_nodes, &self.dpvs_planes, p)
    }

    /// What picks an entity's reflection probe ([`ProbeFinder::at`]).
    pub fn probe_finder(&self) -> ProbeFinder {
        ProbeFinder {
            cell_probes: self
                .cells
                .iter()
                .map(|c| c.reflection_probes.clone())
                .collect(),
            nodes: self.dpvs_nodes.clone(),
            planes: self.dpvs_planes.clone(),
            origins: self.reflection_probe_origins.clone(),
        }
    }

    /// Zone material `id` in [`Map::materials`], appended once by name.
    pub fn add_material(
        &mut self,
        a: &Assets,
        id: crate::assets::Id<crate::assets::material::Material>,
    ) -> u32 {
        let (places, known) = &mut self.places;
        for (i, m) in self.materials.iter().enumerate().skip(*known) {
            places.entry(m.name.clone()).or_insert(i as u32);
        }
        *known = self.materials.len();
        let name = &a.materials[id.index()].name;
        if let Some(&place) = places.get(name) {
            return place;
        }
        self.materials.push(map_material(a, id));
        self.materials.len() as u32 - 1
    }

    /// A surface's triangles as vertex indices into [`Map::vertices`].
    pub fn triangles(&self, s: &Surface) -> impl Iterator<Item = [u32; 3]> + '_ {
        let s = *s;
        let b = s.base_index as usize;
        self.indices[b..b + 3 * s.tri_count as usize]
            .chunks(3)
            .map(move |t| [0, 1, 2].map(|k| s.first_vertex + u32::from(t[k])))
    }
}

/// A name without the leading `,` that marks a stub: an asset the zone
/// names but an earlier zone carries.
pub fn stub_name(name: &str) -> &str {
    name.strip_prefix(',').unwrap_or(name)
}

/// The first of `zones` holding xmodel `name` whole, not as a stub.
pub fn whole_xmodel<'a>(zones: &[&'a Assets], name: &str) -> Option<(&'a Assets, &'a XModel)> {
    zones.iter().find_map(|a| {
        let x = a.xmodels.iter().find(|x| x.name == name)?;
        Some((*a, x))
    })
}

fn bulk<'a, B: std::ops::Deref<Target = [u8]>>(b: &'a Option<B>, what: &str) -> Result<&'a [u8]> {
    b.as_deref()
        .with_context(|| format!("{what} not kept by the walk"))
}

fn image_name(a: &Assets, id: Option<Id<Image>>) -> Option<String> {
    id.map(|i| stub_name(&a.images[i.index()].name).to_owned())
}

pub fn map_material(
    a: &Assets,
    id: crate::assets::Id<crate::assets::material::Material>,
) -> MapMaterial {
    let m = &a.materials[id.index()];
    let techset = m
        .techset
        .map(|t| stub_name(&a.techsets[t.index()].name).to_owned());
    let own = m
        .techset
        .map(|t| &a.techsets[t.index()])
        .filter(|t| t.techniques.iter().any(Option::is_some));
    MapMaterial {
        order: crate::drawsurf::MaterialOrder::of(m, own.map(|t| (a, t))),
        name: m.name.clone(),
        class: techset.as_deref().map(classify),
        techset,
        sort_key: m.sort_key,
        surface_types: m.surface_type_bits,
        nomarks: m.state_flags & 4 != 0 || m.game_flags & 4 != 0,
        textures: m
            .textures
            .iter()
            .map(|t| MapTexture {
                semantic: t.semantic,
                name_hash: t.name_hash,
                sampler: sampler_name(t.name_hash),
                state: SamplerState(t.sampler_state),
                image: image_name(a, t.image),
            })
            .collect(),
        state_bits: m.state_bits.clone(),
        state_bits_entry: m.state_bits_entry.clone(),
        draw_state: draw_state(&m.state_bits_entry, &m.state_bits),
        caster_state: caster_state(&m.state_bits_entry, &m.state_bits),
        constants: m
            .constants
            .iter()
            .map(|c| (c.name_hash, c.literal))
            .collect(),
        water: m.textures.iter().find_map(|t| {
            let w = t.water.as_ref()?;
            let (m, n) = (w.m as usize, w.n as usize);
            let f = |b: &[u8]| -> Vec<f32> {
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect()
            };
            let h0 = f(w.h0.as_deref()?);
            let w_term = f(w.w_term.as_deref()?);
            (h0.len() == 2 * m * n && w_term.len() == m * n).then(|| WaterSpectrum {
                m,
                n,
                h0: h0.chunks(2).map(|c| [c[0], c[1]]).collect(),
                w_term,
            })
        }),
    }
}

/// Refuses more than `max` of `images`, and one named twice: each is decoded for itself
/// (cod4-fastfile.md 11.2).
fn check_images(
    a: &Assets,
    what: &str,
    images: impl Iterator<Item = Option<Id<Image>>>,
    max: usize,
) -> Result<()> {
    let mut seen = HashSet::new();
    for id in images.flatten() {
        let name = stub_name(&a.images[id.index()].name);
        ensure!(seen.insert(name), "two {what}s name {name}");
    }
    limit(what, seen.len(), max).map(|_| ())
}

fn render_world(a: &Assets, g: &GfxWorld) -> Result<Map> {
    // Each keeps its technique set's constants, up to 5 KB.
    ensure!(
        a.materials.len() <= 1 << 16,
        "{} materials, and a soup names one in 16 bits",
        a.materials.len()
    );
    let vb = bulk(&g.vertices, "vertices")?;
    let vertices: Vec<WorldVertex> = vb
        .as_chunks::<0x2C>()
        .0
        .iter()
        .map(|b| WorldVertex::decode(b))
        .collect();
    ensure!(vertices.len() == g.vertex_count as usize, "vertex count");
    let indices = u16s(bulk(&g.indices, "indices")?);
    ensure!(indices.len() == g.index_count as usize, "index count");

    // Materials: the world's list first, then any a surface adds.
    let mut materials = Vec::new();
    let mut by_id = HashMap::new();
    let mut add = |id: crate::assets::Id<crate::assets::material::Material>| {
        *by_id.entry(id).or_insert_with(|| {
            materials.push(map_material(a, id));
            materials.len() as u32 - 1
        })
    };
    for id in g.materials.iter().flatten() {
        add(*id);
    }
    let lightmaps = g.lightmaps.as_flattened().iter().copied();
    // A surface names its probe in a byte.
    check_images(a, "lightmap image", lightmaps, 2 * usize::from(NO_LIGHTMAP))?;
    let probes = g.reflection_probes.iter().copied();
    check_images(a, "reflection probe", probes, 256)?;
    let lightmap_count = g.lightmaps.len();
    let runs = g.surfaces.iter().map(|(_, s)| 3 * u64::from(u16_at(s, 10)));
    check_runs("surface indices", runs, indices.len(), RUN_FOLD)?;
    let mut surfaces = Vec::with_capacity(g.surfaces.len());
    for (i, (m, s)) in g.surfaces.iter().enumerate() {
        let m = m.with_context(|| format!("surface {i} has no material"))?;
        let surf = Surface {
            material: add(m),
            first_vertex: u32_at(s, 4),
            vertex_count: u16_at(s, 8),
            tri_count: u16_at(s, 10),
            base_index: u32_at(s, 12),
            lightmap: s[20],
            reflection_probe: s[21],
            primary_light: s[22],
            flags: s[23],
            mins: vec3_at(s, 24),
            maxs: vec3_at(s, 36),
        };
        let end = surf.first_vertex as usize + surf.vertex_count as usize;
        ensure!(end <= vertices.len(), "surface {i}: vertices end at {end}");
        let tris = surf.base_index as usize..surf.base_index as usize + 3 * surf.tri_count as usize;
        ensure!(
            tris.end <= indices.len(),
            "surface {i}: indices end at {}",
            tris.end
        );
        if let Some(&max) = indices[tris].iter().max() {
            ensure!(
                max < surf.vertex_count,
                "surface {i}: index {max} of {} vertices",
                surf.vertex_count
            );
        }
        ensure!(
            (surf.lightmap as usize) < lightmap_count || surf.lightmap == NO_LIGHTMAP,
            "surface {i}: lightmap {} of {lightmap_count}",
            surf.lightmap
        );
        ensure!(
            (surf.reflection_probe as usize) < g.reflection_probes.len(),
            "surface {i}: probe {}",
            surf.reflection_probe
        );
        surfaces.push(surf);
    }

    let sorted_surfaces = u16s(bulk(&g.sorted_surf_index, "sorted surfaces")?);
    for (k, &s) in sorted_surfaces.iter().enumerate() {
        ensure!((s as usize) < surfaces.len(), "sorted surface {k}: {s}");
    }
    let mut static_models = Vec::with_capacity(g.static_models.len());
    let mut models = Vec::new();
    let mut mesh_of = HashMap::new();
    let insts = g.smodel_insts.as_deref().unwrap_or_default();
    let mut left = MAX_MODEL_VERTS;
    for (smi, (m, b)) in g.static_models.iter().enumerate() {
        let inst = insts.get(0x1C * smi..0x1C * (smi + 1));
        let mesh = match m {
            Some(id) => match mesh_of.get(id) {
                Some(&i) => i,
                None => {
                    let mesh = model_mesh(&a.xmodels[id.index()], &mut left, &mut add)?;
                    let i = mesh.map(|m| {
                        models.push(m);
                        models.len() - 1
                    });
                    mesh_of.insert(*id, i);
                    i
                }
            },
            None => None,
        };
        static_models.push(StaticModel {
            model: m.map(|m| a.xmodels[m.index()].name.clone()),
            mesh,
            cull_dist: f32_at(b, 0),
            origin: vec3_at(b, 4),
            axis: [vec3_at(b, 16), vec3_at(b, 28), vec3_at(b, 40)],
            scale: f32_at(b, 52),
            reflection_probe: b[68],
            primary_light: b[69],
            flags: b[72],
            lighting_origin: inst.map_or([0.0; 3], |i| {
                let (lo, hi) = (vec3_at(i, 0), vec3_at(i, 12));
                [0, 1, 2].map(|k| (lo[k] + hi[k]) * 0.5)
            }),
            ground_lighting: inst.map_or([0; 4], |i| [i[24], i[25], i[26], i[27]]),
        });
    }
    check_cells(
        g,
        surfaces.len(),
        sorted_surfaces.len(),
        static_models.len(),
    )?;
    let planes: Vec<Plane> = bulk(&g.planes, "dpvs planes")?
        .as_chunks::<0x14>()
        .0
        .iter()
        .map(|p| Plane {
            normal: vec3_at(p, 0),
            dist: f32_at(p, 12),
        })
        .collect();
    let dpvs_nodes = u16s(bulk(&g.dpvs_nodes, "dpvs nodes")?);
    let sky_surfaces: Vec<u32> = g
        .sky_surfaces
        .as_deref()
        .unwrap_or_default()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_le_bytes(*b))
        .collect();
    for &s in &sky_surfaces {
        ensure!((s as usize) < surfaces.len(), "sky surface {s}");
    }
    let list = |b: &Option<_>| b.as_deref().map(u16s).unwrap_or_default();
    let shadow_geom: Vec<[Vec<u16>; 2]> = g
        .shadow_geom
        .iter()
        .map(|[surfaces, models]| [list(surfaces), list(models)])
        .collect();
    for (i, [listed, placed]) in shadow_geom.iter().enumerate() {
        ensure!(
            listed.iter().all(|&s| usize::from(s) < surfaces.len())
                && placed.iter().all(|&m| usize::from(m) < static_models.len()),
            "light {i}: shadow geometry past the map's"
        );
    }
    let mut cull_groups = Vec::new();
    for (i, c) in g
        .cull_groups
        .as_deref()
        .unwrap_or_default()
        .as_chunks::<0x20>()
        .0
        .iter()
        .enumerate()
    {
        let cg = CullGroup {
            mins: vec3_at(c, 0),
            maxs: vec3_at(c, 12),
            surface_count: u32_at(c, 24),
            start_surf_index: u32_at(c, 28),
        };
        ensure!(
            cg.surface_count == 0
                || (cg.start_surf_index as usize + cg.surface_count as usize)
                    <= sorted_surfaces.len(),
            "cull group {i}: surfaces {}+{}",
            cg.start_surf_index,
            cg.surface_count
        );
        cull_groups.push(cg);
    }

    let sun_flare = g.sun_flare.clone().map(|(mut sun, flare)| {
        sun.file.flare = flare.map(|id| {
            let m = map_material(a, id);
            let name = m.name.clone();
            if !materials.iter().any(|m| m.name == name) {
                materials.push(m);
            }
            name
        });
        sun
    });

    Ok(Map {
        bsp_name: g.name.clone(),
        mins: g.mins,
        maxs: g.maxs,
        vertices,
        indices,
        surfaces,
        materials,
        mark_materials: Vec::new(),
        lightmaps: g
            .lightmaps
            .iter()
            .map(|l| l.map(|i| image_name(a, i)))
            .collect(),
        reflection_probes: g
            .reflection_probes
            .iter()
            .map(|&p| image_name(a, p))
            .collect(),
        reflection_probe_origins: g.reflection_probe_origins.clone(),
        sky_image: image_name(a, g.sky_image),
        outdoor_image: image_name(a, g.outdoor_image),
        // the matrix scales and moves each axis on its own (cod4-effects.md 13.1)
        outdoor_box: [0.0, 1.0].map(|end| {
            let m = &g.outdoor_lookup;
            [0, 1, 2].map(|k| (end - m[12 + k]) / m[5 * k])
        }),
        cells: g.cells.clone(),
        sorted_surfaces,
        dpvs_planes: planes,
        dpvs_nodes,
        sky_surfaces,
        brush_models: g
            .models
            .as_deref()
            .unwrap_or_default()
            .as_chunks::<0x38>()
            .0
            .iter()
            .map(|m| (u16_at(m, 50), u16_at(m, 48)))
            .collect(),
        cull_groups,
        static_models,
        models,
        primary_lights: Vec::new(),
        light_regions: g.light_regions.clone(),
        shadow_geom,
        sun_light_index: g.sun_primary_light_index,
        sun_colour: g.sun_colour,
        sun_parse: g.sun_parse,
        sun_flare,
        entity_string: String::new(),
        entities: Vec::new(),
        light_grid: crate::lightgrid::LightGrid::from_world(&g.light_grid)?,
        places: Default::default(),
    })
}

/// `x`'s `lodInfo[].dist`, its `numLods` of them.
fn lod_dists(x: &XModel) -> Vec<f32> {
    x.lods
        .iter()
        .take(usize::from(x.num_lods))
        .map(|l| l.dist)
        .collect()
}

/// `x`'s geometry; `None` when its first LOD keeps none, as a stub's.
fn model_mesh(
    x: &XModel,
    left: &mut u64,
    add: &mut impl FnMut(crate::assets::Id<crate::assets::material::Material>) -> u32,
) -> Result<Option<ModelMesh>> {
    let listed = x.lods.iter().take(x.num_lods.into()).map(|l| {
        let surfaces = x.surfaces.iter().skip(l.surf_index.into());
        let verts = |s: &XSurface| s.verts.as_deref().map_or(0, |v| v.len() as u64 / 0x20);
        surfaces.take(l.num_surfs.into()).map(verts).sum::<u64>()
    });
    ensure!(
        spend(left, listed.sum()),
        "the static models' meshes pass {MAX_MODEL_VERTS} vertices at {}",
        x.name
    );
    let surfaces = model_surfaces(x, 0, add)?;
    if surfaces.is_empty() {
        return Ok(None);
    }
    Ok(Some(ModelMesh {
        name: x.name.clone(),
        surfaces,
        lod_dists: lod_dists(x),
        coarser: (1..usize::from(x.num_lods).min(x.lods.len()))
            .map(|l| model_surfaces(x, l, add))
            .collect::<Result<_>>()?,
    }))
}

/// LOD `lod`'s surfaces of `x` in model space, each with its material
/// added to the map's through `add`. A surface whose geometry the walk did
/// not keep is left out.
fn model_surfaces(
    x: &XModel,
    lod: usize,
    add: &mut impl FnMut(crate::assets::Id<crate::assets::material::Material>) -> u32,
) -> Result<Vec<ModelSurface>> {
    let Some(lod) = x.lods.get(lod).filter(|_| usize::from(x.num_lods) > lod) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let first = lod.surf_index as usize;
    for si in first..first + lod.num_surfs as usize {
        let (Some(s), Some(Some(m))) = (x.surfaces.get(si), x.materials.get(si)) else {
            continue;
        };
        let (Some(vb), Some(tb)) = (&s.verts, &s.tris) else {
            continue;
        };
        let vertices: Vec<ModelVertex> = vb
            .as_chunks::<0x20>()
            .0
            .iter()
            .map(|b| ModelVertex::decode(b))
            .collect();
        let indices = u16s(tb);
        ensure!(
            indices.len() == 3 * s.tri_count as usize,
            "{} surface {si}: {} indices for {} triangles",
            x.name,
            indices.len(),
            s.tri_count
        );
        if let Some(&max) = indices.iter().max() {
            ensure!(
                (max as usize) < vertices.len(),
                "{} surface {si}: index {max} of {} vertices",
                x.name,
                vertices.len()
            );
        }
        out.push(ModelSurface {
            material: add(*m),
            vertices,
            indices,
        });
    }
    Ok(out)
}

/// Every cell's portals name a cell; its trees' surface ranges stay in
/// `dpvs.sortedSurfIndex`, their children in the cell's tree array and
/// their static models in the map's.
fn check_cells(g: &GfxWorld, surfaces: usize, sorted: usize, smodels: usize) -> Result<()> {
    ensure!(g.cells.len() == g.cell_count as usize, "cell count");
    for (ci, c) in g.cells.iter().enumerate() {
        for (pi, p) in c.portals.iter().enumerate() {
            ensure!(p.cell.is_some(), "cell {ci} portal {pi} names no cell");
            ensure!(
                p.vertices.len() >= 3,
                "cell {ci} portal {pi}: {} vertices",
                p.vertices.len()
            );
        }
        for (ti, t) in c.aabb_trees.iter().enumerate() {
            let end = t.start_surf_index as usize + t.surface_count as usize;
            ensure!(
                end <= sorted,
                "cell {ci} tree {ti}: surfaces end at {end} of {sorted}"
            );
            let end = t.start_surf_index_no_decal as usize + t.surface_count_no_decal as usize;
            ensure!(
                end <= sorted,
                "cell {ci} tree {ti}: no-decal surfaces end at {end}"
            );
            for &m in &t.smodel_indexes {
                ensure!(
                    (m as usize) < smodels,
                    "cell {ci} tree {ti}: static model {m}"
                );
            }
            if t.child_count > 0 {
                ensure!(
                    t.children_offset > 0 && t.children_offset % 0x2C == 0,
                    "cell {ci} tree {ti}: children at {}",
                    t.children_offset
                );
                let first = ti + t.children_offset as usize / 0x2C;
                ensure!(
                    first + t.child_count as usize <= c.aabb_trees.len(),
                    "cell {ci} tree {ti}: children past the tree"
                );
            }
        }
        vcod_common::treecheck::check_forest(c.aabb_trees.len(), |ti| {
            let t = &c.aabb_trees[ti];
            let first = ti as i64 + i64::from(t.children_offset) / 0x2C;
            first..first + i64::from(t.child_count)
        })
        .with_context(|| format!("cell {ci} trees"))?;
        for &cg in &c.cull_groups {
            ensure!(
                (0..g.cull_group_count as i32).contains(&cg),
                "cell {ci}: cull group {cg}"
            );
        }
    }
    if let Some(models) = &g.models {
        for (i, m) in models.as_chunks::<0x38>().0.iter().enumerate() {
            // A model with no surfaces keeps 0xFFFF as its start.
            let count = u16_at(m, 48) as usize;
            let end = u16_at(m, 50) as usize + count;
            ensure!(
                count == 0 || end <= surfaces,
                "brush model {i}: surfaces end at {end}"
            );
        }
    }
    Ok(())
}

fn index(what: &str, i: i64, count: usize) -> Result<usize> {
    ensure!(i >= 0 && (i as usize) < count, "{what}: {i} of {count}");
    Ok(i as usize)
}

/// A stored pointer into the array of `size`-byte entries at packed
/// address `base`: the entry's index.
fn pointer(what: &str, token: u32, base: u32, size: u32, count: usize) -> Result<usize> {
    let Pointer::Offset { block, offset } = Pointer::from_token(token) else {
        bail!("{what}: pointer token {token:#x} is not an offset");
    };
    let at = u32::from(block) << 28 | offset;
    let o = at.wrapping_sub(base);
    ensure!(
        o % size == 0,
        "{what}: {at:#x} inside an entry of {base:#x}"
    );
    index(what, i64::from(o / size), count)
}

/// A `cLeaf_t` (0x2C), in the leaf array or a submodel.
fn leaf(what: &str, l: &[u8], c: &ClipMap) -> Result<()> {
    let first = u16_at(l, 0) as usize;
    let count = u16_at(l, 2) as usize;
    ensure!(
        first + count <= c.aabb_tree_count as usize,
        "{what}: aabb trees {first}+{count}"
    );
    let node = i64::from(i32_at(l, 36));
    index(
        &format!("{what} brush node"),
        node,
        c.leaf_brush_node_count as usize,
    )?;
    let cluster = i16_at(l, 40);
    // Stock MP maps ship one PVS row (`numClusters` 1) whose bits span
    // every leaf cluster: a cluster indexes a bit of the row.
    if cluster >= 0 {
        let bits = 8 * c.cluster_bytes as usize;
        index(&format!("{what} cluster"), i64::from(cluster), bits)?;
    }
    Ok(())
}

/// Fails on the first index or pointer of `c` out of its array.
pub fn check_clip(c: &ClipMap) -> Result<()> {
    let n = |v: u32| v as usize;
    let mats = c.materials.len() / 0x48;
    ensure!(mats == n(c.material_count), "material count");
    let planes = bulk(&c.planes, "planes")?;
    ensure!(planes.len() == 0x14 * n(c.plane_count), "plane count");

    let sides = bulk(&c.brush_sides, "brush sides")?;
    for s in sides.as_chunks::<0xC>().0.iter() {
        pointer(
            "brush side plane",
            u32_at(s, 0),
            c.at.planes,
            0x14,
            n(c.plane_count),
        )?;
        index("brush side material", i64::from(u32_at(s, 4)), mats)?;
    }
    let nodes = bulk(&c.nodes, "nodes")?;
    for nd in nodes.as_chunks::<8>().0.iter() {
        pointer(
            "node plane",
            u32_at(nd, 0),
            c.at.planes,
            0x14,
            n(c.plane_count),
        )?;
        for o in [4, 6] {
            let ch = i64::from(i16_at(nd, o));
            if ch >= 0 {
                index("node child", ch, n(c.node_count))?;
            } else {
                index("node leaf", -1 - ch, n(c.leaf_count))?;
            }
        }
    }
    for l in bulk(&c.leafs, "leafs")?.as_chunks::<0x2C>().0.iter() {
        leaf("leaf", l, c)?;
    }
    for &b in &u16s(bulk(&c.leaf_brushes, "leaf brushes")?) {
        index("leaf brush", i64::from(b), usize::from(c.brush_count))?;
    }
    crate::collision::check_brush_runs(c)?;
    let lbn = bulk(&c.leaf_brush_nodes, "leaf brush nodes")?;
    let node_count = n(c.leaf_brush_node_count);
    for (i, e) in lbn.as_chunks::<0x14>().0.iter().enumerate() {
        let count = i16_at(e, 2);
        if count > 0 {
            let list = c.leaf_brush_lists[i]
                .as_ref()
                .with_context(|| format!("leaf brush node {i}: list not copied"))?;
            ensure!(
                list.len() == count as usize,
                "leaf brush node {i}: list length"
            );
            // The last node is the box model's: its one brush is the box
            // brush, numbered past the map's.
            let brushes = usize::from(c.brush_count) + usize::from(i + 1 == node_count);
            for &b in list {
                index("leaf brush node brush", i64::from(b), brushes)?;
            }
            continue;
        }
        index("leaf brush node axis", i64::from(e[0]), 3)?;
        if count < 0 {
            index("leaf brush node next", i as i64 + 1, node_count)?;
        }
        for o in [16, 18] {
            index(
                "leaf brush node child",
                i as i64 + i64::from(u16_at(e, o)),
                node_count,
            )?;
        }
    }
    let verts = n(c.vert_count);
    for &v in &u16s(bulk(&c.tri_indices, "tri indices")?) {
        index("tri vertex", i64::from(v), verts)?;
    }
    for p in bulk(&c.partitions, "partitions")?
        .as_chunks::<0xC>()
        .0
        .iter()
    {
        let (tris, borders) = (p[0] as usize, p[1] as usize);
        let first = i32_at(p, 4);
        ensure!(
            first >= 0 && first as usize + tris <= n(c.tri_count),
            "partition tris {first}+{tris}"
        );
        if borders > 0 {
            let b = pointer(
                "partition borders",
                u32_at(p, 8),
                c.at.borders,
                0x1C,
                n(c.border_count),
            )?;
            ensure!(
                b + borders <= n(c.border_count),
                "partition borders {b}+{borders}"
            );
        }
    }
    let trees = n(c.aabb_tree_count);
    for t in bulk(&c.aabb_trees, "aabb trees")?
        .as_chunks::<0x20>()
        .0
        .iter()
    {
        index("aabb tree material", i64::from(u16_at(t, 24)), mats)?;
        let children = u16_at(t, 26) as usize;
        let u = i32_at(t, 28);
        if children > 0 {
            ensure!(
                u >= 0 && u as usize + children <= trees,
                "aabb tree children {u}+{children}"
            );
        } else {
            index("aabb tree partition", i64::from(u), n(c.partition_count))?;
        }
    }
    let aabbs = bulk(&c.aabb_trees, "aabb trees")?.as_chunks::<0x20>().0;
    let children = |n: usize| {
        let first = i64::from(i32_at(&aabbs[n], 28));
        first..first + i64::from(u16_at(&aabbs[n], 26))
    };
    check_forest(aabbs.len(), children).context("collision aabb trees")?;
    let leafs = bulk(&c.leafs, "leafs")?.as_chunks::<0x2C>().0.iter();
    let roots = leafs.map(|l| (u16_at(l, 0).into(), u16_at(l, 2).into()));
    check_forest_walks("leaf collision aabbs", aabbs.len(), children, roots)?;
    for m in bulk(&c.cmodels, "submodels")?.as_chunks::<0x48>().0.iter() {
        leaf("submodel leaf", &m[28..], c)?;
    }
    let edges = n(c.brush_edge_count);
    for (i, b) in bulk(&c.brushes, "brushes")?
        .as_chunks::<0x50>()
        .0
        .iter()
        .enumerate()
    {
        let what = || format!("brush {i}");
        let numsides = u32_at(b, 28) as usize;
        if numsides > 0 {
            let s = pointer(
                "brush sides",
                u32_at(b, 32),
                c.at.brush_sides,
                0xC,
                n(c.brush_side_count),
            )
            .with_context(what)?;
            ensure!(
                s + numsides <= n(c.brush_side_count),
                "{}: sides past the array",
                what()
            );
        }
        for o in (36..48).step_by(2) {
            index("brush axial material", i64::from(i16_at(b, o)), mats).with_context(what)?;
        }
        // A brush with no edges may point anywhere (stock ones point at the
        // brush sides' start); nothing reads through it.
        if b[64..70].iter().any(|&n| n > 0) {
            let e = pointer(
                "brush edges",
                u32_at(b, 48),
                c.at.brush_edges,
                1,
                edges.max(1),
            )
            .with_context(what)?;
            for j in 0..6 {
                let first = i64::from(i16_at(b, 52 + 2 * j));
                let count = i64::from(b[64 + j]);
                ensure!(
                    first >= 0 && e as i64 + first + count <= edges as i64,
                    "{}: axial side {j} edges {first}+{count}",
                    what()
                );
            }
        }
    }
    for (i, (m, _)) in c.static_models.iter().enumerate() {
        ensure!(m.is_some(), "static model {i} has no xmodel");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_of_shared_vertices_is_counted_before_it_is_decoded() {
        let surface = XSurface {
            tile_mode: 0,
            deformed: false,
            vert_count: u16::MAX,
            tri_count: 0,
            base_tri_index: 0,
            base_vert_index: 0,
            blend_counts: [0; 4],
            verts_blend: None,
            verts: Some(vec![0; 0x20 * usize::from(u16::MAX)].into()),
            tris: Some(Vec::new().into()),
            rigid: Vec::new(),
            part_bits: [0; 4],
        };
        let lod = |num_surfs| crate::assets::model::XModelLod {
            dist: 0.0,
            num_surfs,
            surf_index: 0,
            part_bits: [0; 4],
        };
        let x = XModel {
            surfaces: vec![surface; 255],
            materials: vec![Some(Id::new(0)); 255],
            num_lods: 1,
            lods: vec![lod(1), lod(255), lod(255), lod(255)],
            ..XModel::default()
        };
        let mesh = |x: &XModel| model_mesh(x, &mut { MAX_MODEL_VERTS }, &mut |_| 0);
        assert!(mesh(&x).unwrap().is_some());
        let e = mesh(&XModel { num_lods: 4, ..x }).unwrap_err();
        assert!(e.to_string().contains("vertices"), "{e}");
    }

    #[test]
    fn a_map_names_each_of_its_images_once() {
        let image = |name: &str| Image {
            name: name.into(),
            map_type: 3,
            semantic: 0,
            width: 1,
            height: 1,
            depth: 1,
            category: 0,
            delay_load_pixels: false,
            load_def: None,
        };
        let a = Assets {
            images: ["a", "b", "a"].map(image).into(),
            ..Assets::default()
        };
        let check = |ids: &[usize], max| {
            let ids = ids.iter().map(|&i| Some(Id::new(i)));
            check_images(&a, "probe", ids, max)
        };
        assert!(check(&[0, 1], 2).is_ok());
        assert!(check(&[0, 1], 1).is_err(), "too many");
        assert!(check(&[0, 1, 2], 4).is_err(), "two of one name");
    }

    #[test]
    fn unpacks_unit_vectors() {
        // 127 is zero; the fourth byte scales: (63 + 192) / 32385 * 127 = 1.
        assert_eq!(unpack_unit_vec([254, 127, 127, 63]), [1.0, 0.0, 0.0]);
        let [x, ..] = unpack_unit_vec([0, 127, 127, 63]);
        assert_eq!(x, -1.0);
        // the last bit differs when the scale is not stored first
        let [x, y, z] = unpack_unit_vec([10, 127, 254, 61]);
        assert_eq!([x.to_bits(), y.to_bits()], [0xbf69_fe27, 0]);
        assert!(z > 0.9, "{z}");
    }

    #[test]
    fn hashes_sampler_names() {
        assert_eq!(sampler_hash("colorMap"), 0xA0AB_1041);
        assert_eq!(sampler_name(0x59D3_0D0F), Some("normalMap"));
    }

    #[test]
    fn unpacks_tex_coords() {
        assert_eq!(unpack_tex_coords(0x3c00_0000), [1.0, 0.0]);
        assert_eq!(unpack_tex_coords(0x0000_c000), [0.0, -2.0]);
        // every mantissa bit, and no infinity at the top exponent
        assert_eq!(unpack_tex_coords(0x3fff_7c00), [2047.0 / 1024.0, 65536.0]);
        // only all zero bits are zero
        assert_eq!(unpack_tex_coords(0x8000_0000), [-1.0 / 32768.0, 0.0]);
    }
    #[test]
    fn check_cells_refuses_a_tree_with_two_parents() {
        let tree = |child_count, children_offset| crate::assets::world::GfxAabbTree {
            child_count,
            children_offset,
            ..Default::default()
        };
        let world = |aabb_trees| GfxWorld {
            cell_count: 1,
            cells: vec![GfxCell {
                aabb_trees,
                ..Default::default()
            }],
            ..Default::default()
        };
        let ok = world(vec![tree(2, 0x2C), tree(0, 0), tree(0, 0)]);
        assert!(check_cells(&ok, 0, 0, 0).is_ok());
        // tree 0 lists 1 and 2, tree 1 lists 2 again
        let dag = world(vec![tree(2, 0x2C), tree(1, 0x2C), tree(0, 0)]);
        let e = format!("{:#}", check_cells(&dag, 0, 0, 0).unwrap_err());
        assert!(e.contains("two parents"), "{e}");
    }

    #[test]
    fn a_map_with_more_materials_than_a_soup_can_name_is_refused() {
        let material = crate::assets::material::Material {
            name: String::new(),
            game_flags: 0,
            sort_key: 0,
            surface_type_bits: 0,
            state_bits_entry: Vec::new(),
            state_flags: 0,
            techset: None,
            textures: Vec::new(),
            constants: Vec::new(),
            state_bits: Vec::new(),
        };
        let load = |n: usize| {
            let a = Assets {
                materials: vec![material.clone(); n],
                ..Default::default()
            };
            format!(
                "{:#}",
                render_world(&a, &GfxWorld::default()).err().unwrap()
            )
        };
        assert!(!load(0x1_0000).contains("materials"));
        assert!(load(0x1_0001).contains("65537 materials"));
    }

    #[test]
    fn a_server_refuses_a_broken_clip_map() {
        let clip = |brush: Option<u16>| ClipMap {
            planes: Some([].into()),
            brush_sides: Some(Vec::new()),
            nodes: Some(Vec::new()),
            leafs: Some(Vec::new()),
            leaf_brushes: Some(
                brush
                    .map_or_else(Vec::new, |b| b.to_le_bytes().into())
                    .into(),
            ),
            leaf_brush_nodes: Some(Vec::new()),
            tri_indices: Some(Vec::new()),
            partitions: Some(Vec::new()),
            aabb_trees: Some(Vec::new()),
            cmodels: Some(Vec::new()),
            brushes: Some(Vec::new()),
            map_ents: Some(crate::assets::Id::new(0)),
            ..Default::default()
        };
        let load = |clip| {
            ServerMap::from_assets(&Assets {
                gfx_worlds: vec![GfxWorld::default()],
                clip_maps_pvs: vec![clip],
                map_ents: vec![crate::assets::world::MapEnts {
                    name: String::new(),
                    entity_string: Vec::new(),
                }],
                ..Default::default()
            })
        };
        load(clip(None)).unwrap();
        let e = format!("{:#}", load(clip(Some(7))).unwrap_err());
        assert!(e.contains("leaf brush: 7 of 0"), "{e}");
    }
}
