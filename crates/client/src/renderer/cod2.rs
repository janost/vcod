//! The lit world of CoD2 (docs/research/cod2-materials.md 9) and CoD4
//! (cod4-world.md 3 and 9), one pipeline per lit path (cod4-client-perf.md 29),
//! and the cube-map sky. A world batch whose material carries [`PhongLit`]
//! draws through [`Cod2World`]; every other one, CoD1's included, keeps the
//! stage path.

use crate::renderer::gpu_util;
use std::collections::HashMap;
use vcod_common::asset_source::AssetSource;
use wgpu::util::DeviceExt;

use super::image_buckets::{self, Handle, ImageKey, ImageOwner, Shape};
use super::tables::{LightingRecord, MaterialRecord, Plain, Table, Tables, table_shader};
use super::{
    BundleViews, DEPTH_FORMAT, DrawState, ImageRule, SkyBox, StageBatch, StageVariant,
    bundle_layer, depth_bias, image_shape, write_image, write_level,
};
use crate::camera::{Z_FAR, Z_NEAR};
use crate::sky;
use crate::texture_settings;
use vcod_common::asset_source::Asset;
use vcod_common::assets::{Image, ImageData, ImageMissing};
use vcod_common::mapworld::{LightmapBasis, MapWorld, NO_LIGHTMAP};
use vcod_common::material::{
    AlphaFunc, Cod4Layer, Cod4Light, ImageRef, Material, ModelLight, PhongLit, PolygonOffset,
    TexSemantic,
};
use vcod_common::pk3::Pk3Fs;

/// cod2_world.wgsl with CoD4's flag waves and the image samplers.
const COD2_WORLD_PARTS: &str = concat!(
    include_str!("../cod2_world.wgsl"),
    include_str!("../cod2_point.wgsl"),
    include_str!("../cod4_flag.wgsl"),
    include_str!("../cod4_sunshadow_recv.wgsl"),
    include_str!("../tex_samplers.wgsl"),
    include_str!("../sample_img.wgsl")
);

/// The lit world's module: the tables group, then [`COD2_WORLD_PARTS`].
pub(super) fn cod2_world_wgsl() -> String {
    table_shader(&[COD2_WORLD_PARTS])
}

/// sky_cube.wgsl with the image samplers.
pub(super) const SKY_CUBE_WGSL: &str = concat!(
    include_str!("../sky_cube.wgsl"),
    include_str!("../tex_samplers.wgsl")
);

/// `$lightmapweights`' side.
const WEIGHTS_SIZE: usize = 32;
/// `$specularity`: one column per exponent step, one row per `N.H` step.
const SPECULARITY_W: usize = 32;
const SPECULARITY_H: usize = 256;

/// `$lightmapweights` (mac 0xfd152), A8R8G8B8 memory order: the weights of the lightmap's
/// four basis lights for the normal at the texel. Byte 0 is the straight-up light, 1 to 3
/// the side lights 120 degrees apart (cod2-materials.md 9).
pub fn lightmap_weights() -> Vec<u8> {
    let n = WEIGHTS_SIZE as f32;
    let byte = |v: f32| (v * 255.0 + 0.5).floor() as u8;
    let mut out = Vec::with_capacity(WEIGHTS_SIZE * WEIGHTS_SIZE * 4);
    for row in 0..WEIGHTS_SIZE {
        let y = (row as f32 + 0.5) / n * 2.0 - 1.0;
        for col in 0..WEIGHTS_SIZE {
            let x = (col as f32 + 0.5) / n * 2.0 - 1.0;
            let z = (1.0 - (x * x + y * y)).max(0.0).sqrt();
            // azimuth in thirds of a turn, starting a quarter turn back
            let mut a = (f64::from(y).atan2(f64::from(x)) * 0.477_464_829_275_686 - 0.75) as f32;
            if a < 0.0 {
                a += 3.0;
            } else if a > 3.0 {
                a -= 3.0;
            }
            let (w1, w2, w3) = if a < 1.0 {
                (1.0 - a, a, 0.0)
            } else if a < 2.0 {
                (0.0, 2.0 - a, a - 1.0)
            } else {
                (a - 2.0, 0.0, 3.0 - a)
            };
            let t = 1.0 - z.acos() / 0.955_316_6;
            let (up, side) = if t < 0.0 {
                (0.0, 1.0)
            } else if t <= 1.0 {
                (t, 1.0 - t)
            } else {
                (1.0, 0.0)
            };
            out.extend([up, w1 * side, w2 * side, w3 * side].map(byte));
        }
    }
    out
}

/// `$specularity` (mac 0x109f2c), read at (specular map alpha, `N.H`): column
/// `i`'s lobe falls to 0.1 at `(180 - 175 * i / 30) / 4` degrees; column 31
/// takes the power 30.
pub fn specularity_map() -> Vec<u8> {
    let mut out = vec![0u8; SPECULARITY_W * SPECULARITY_H];
    for col in 0..SPECULARITY_W {
        let power = if col == SPECULARITY_W - 1 {
            30.0
        } else {
            let x = f64::from(col as f32 / 30.0);
            let d = if x < 0.0 {
                0.0
            } else if x <= 1.0 {
                -175.0 * x
            } else {
                -175.0
            };
            let half = ((d + 180.0) * (std::f64::consts::PI / 720.0)).cos();
            f64::from(0.1f32).ln() / half.ln()
        };
        for row in 0..SPECULARITY_H {
            let v = f64::from(row as f32 * (1.0 / 255.0)).powf(power);
            out[row * SPECULARITY_W + col] = ((v * 255.0) as f32 + 0.5).floor() as u8;
        }
    }
    out
}

/// cod2_world.wgsl's `Cod2Material`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MaterialUniform {
    pub detail_scale: [f32; 4],
    /// Switches, alpha test, clamp flags; w unused.
    pub flags: [u32; 4],
    /// A CoD4 set's `envMapParms` (`PhongLit::cod4`).
    pub env: [f32; 4],
    /// A CoD4 water set's `waterColor`.
    pub water: [f32; 4],
}

const M_SPECULAR: u32 = 1;
const M_DETAIL: u32 = 2;
const M_ALPHA: u32 = 4;
/// The material's fogged technique leaves the fog off (`Material::nofog`).
pub(super) const M_NOFOG: u32 = 8;
/// A CoD4 lit world set: CoD4's lightmap, normal and specular
/// (`PhongLit::cod4`).
const M_COD4: u32 = 16;
/// The CoD4 set reads its normal map.
const M_NORMAL: u32 = 32;
/// A static model's `ambient` set, CoD2's (`ModelLight::Ambient`) or CoD4's
/// (`Cod4Light::GridAmbient`): its block's centre, the sun without `N.L`.
const M_AMBIENT: u32 = 64;
/// A CoD4 `mc_l_*_flag_*` set: the vertices wave, the sun takes `|N.L|`
/// (`Cod4Lit::flag`).
const M_FLAG: u32 = 128;
/// A CoD4 `sm` set: technique 9's sun shadow map (`Cod4Lit::sun_shadow`).
const M_SUN_SHADOW: u32 = 256;
/// A CoD4 `b0` set with a specular map (`Cod4Lit::glass`): a premultiplied output.
const M_GLASS: u32 = 512;
/// A CoD4 `b0` set and an `a0` one (`Cod4Layer`).
const M_BLENDED: u32 = 1024;
const M_ADDED: u32 = 2048;

impl MaterialUniform {
    /// The uniform for `lit` under the stage's alpha test, its colour
    /// map's clamp passed to `sample_image` for the maps that share its
    /// coordinates (the detail map wraps).
    pub fn new(lit: &PhongLit, nofog: bool, alpha: Option<AlphaFunc>, clamp: u32) -> Self {
        let bit = |on: bool, b: u32| if on { b } else { 0 };
        let switches = bit(lit.specular, M_SPECULAR)
            | bit(lit.detail, M_DETAIL)
            | bit(lit.alpha, M_ALPHA)
            | bit(nofog, M_NOFOG)
            | bit(lit.cod4.is_some(), M_COD4)
            | bit(lit.cod4.is_some_and(|c| c.normal_map), M_NORMAL)
            | bit(
                lit.cod4.is_some_and(|c| c.light == Cod4Light::GridAmbient),
                M_AMBIENT,
            )
            | bit(lit.cod4.is_some_and(|c| c.flag), M_FLAG)
            | bit(lit.cod4.is_some_and(|c| c.sun_shadow), M_SUN_SHADOW)
            | bit(lit.cod4.is_some_and(|c| c.glass), M_GLASS)
            | bit(
                lit.cod4.is_some_and(|c| c.layer == Cod4Layer::Blended),
                M_BLENDED,
            )
            | bit(
                lit.cod4.is_some_and(|c| c.layer == Cod4Layer::Added),
                M_ADDED,
            );
        let test = match alpha {
            None => 0,
            Some(AlphaFunc::Gt0) => 1,
            Some(AlphaFunc::Lt128) => 2,
            Some(AlphaFunc::Ge128) => 3,
        };
        MaterialUniform {
            detail_scale: [lit.detail_scale[0], lit.detail_scale[1], 0.0, 0.0],
            flags: [switches, test, clamp, 0],
            env: lit.cod4.map_or([0.0; 4], |c| c.env),
            water: lit.cod4.map_or([0.0; 4], |c| c.water_color),
        }
    }
}

/// cod2_world.wgsl's `Sun`, and a CoD4 static model's spot or omni
/// light in its place (`fs_cod4_model`, cod4-world.md 3.5).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SunUniform {
    pub dir: [f32; 4],
    pub color: [f32; 4],
    pub specular: [f32; 4],
    /// `lightPosition`: the origin, one over the radius.
    pub src_pos: [f32; 4],
    /// The colour, w 0 none (the sun lights), 1 an omni light, 2 a spot,
    /// -1 no primary light at all.
    pub src_col: [f32; 4],
    /// `lightSpotDir`, w the attenuation row's length.
    pub src_dir: [f32; 4],
    /// `lightSpotFactors`: scale, bias, exponent.
    pub src_factors: [f32; 4],
    /// The attenuation row, RGBA in 0..1.
    pub atten: [[f32; 4]; 32],
}

impl SunUniform {
    pub fn of(sun: &vcod_cod2::world::SunLight) -> Self {
        let [x, y, z] = sun.dir;
        let [r, g, b] = sun.colour;
        SunUniform {
            dir: [x, y, z, 0.0],
            color: [r, g, b, 1.0],
            // `r_specularColorScale` 1
            specular: [r, g, b, 1.0],
            ..bytemuck::Zeroable::zeroed()
        }
    }

    /// The uniform of a CoD4 surface with no primary light (its index 0):
    /// technique 7, the baked light alone (cod4-world.md 3.5).
    pub fn none(mut self) -> Self {
        self.src_col = [0.0, 0.0, 0.0, -1.0];
        self
    }

    /// The uniform with `l` lighting in the sun's place.
    pub fn with_source(mut self, l: &vcod_common::mapworld::ModelLightSource) -> Self {
        let row = &l.attenuation[..l.attenuation.len().min(32)];
        let [x, y, z] = l.origin;
        let [r, g, b] = l.colour;
        let [dx, dy, dz] = l.dir;
        let [s, bias, e] = l.spot_factors;
        self.src_pos = [x, y, z, l.inv_radius];
        self.src_col = [r, g, b, if l.spot { 2.0 } else { 1.0 }];
        self.src_dir = [dx, dy, dz, row.len() as f32];
        self.src_factors = [s, bias, e, 0.0];
        for (a, t) in self.atten.iter_mut().zip(row) {
            *a = t.map(|c| f32::from(c) / 255.0);
        }
        self
    }
}

/// The blend and depth write of the variants the lit family draws in:
/// the phong replace and blend sets' opaque and alpha-blended passes.
/// `None` for an additive variant, which keeps the stage path.
pub(super) fn variant_state(v: StageVariant) -> Option<(Option<wgpu::BlendState>, bool)> {
    Some(match v {
        StageVariant::Opaque => (None, true),
        StageVariant::Blend => (Some(wgpu::BlendState::ALPHA_BLENDING), false),
        StageVariant::BlendDepthWrite => (Some(wgpu::BlendState::ALPHA_BLENDING), true),
        _ => return None,
    })
}

/// CoD2's `additive_fogged.sm`: the colour alone (cod2-materials.md 9.15).
const ADD_COLOUR: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// Technique 22's blend (cod4-world.md 3.7): from the front layer down, each takes its alpha of
/// what the layers over it left.
pub(super) const COD4_POINTS_BLEND: wgpu::BlendState = {
    let under = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: under,
        alpha: under,
    }
};

/// [`variant_state`] of a lit draw of `sh`, glass under its premultiplied blend, and an `a0` set's.
pub(super) fn lit_state(
    sh: &Material,
    v: StageVariant,
) -> Option<(Option<wgpu::BlendState>, bool)> {
    let cod4 = sh.phong.and_then(|p| p.cod4);
    let glass = cod4.is_some_and(|c| c.glass);
    if v == StageVariant::AdditiveFixed && cod4.is_some_and(|c| c.layer == Cod4Layer::Added) {
        return Some((Some(ADD_COLOUR), false));
    }
    let (blend, depth_write) = variant_state(v)?;
    let blend = match glass {
        true => blend.map(|_| wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        false => blend,
    };
    Some((blend, depth_write))
}

/// Whether a world batch of `sh` on lightmap page `lightmap` draws through
/// the lit pipeline: a `PhongLit` material, a page the map carries in its
/// basis form, and a stage with a [`lit_state`].
pub fn draws_lit(sh: &Material, lightmap: u16, basis_pages: usize, v: StageVariant) -> bool {
    sh.phong.is_some()
        && !draws_cod4_model(sh, v)
        && !draws_cod4_water(sh, v)
        && lightmap != NO_LIGHTMAP
        && usize::from(lightmap) < basis_pages
        && lit_state(sh, v).is_some()
}

/// A CoD4 model set lit off the model lighting volume (cod4-world.md 3.2),
/// unblended or alpha-blended. The vertices carry their block's centre as their
/// lightmap coords.
pub fn draws_cod4_model(sh: &Material, v: StageVariant) -> bool {
    sh.phong
        .and_then(|p| p.cod4)
        .is_some_and(|c| matches!(c.light, Cod4Light::Grid | Cod4Light::GridAmbient))
        && variant_state(v).is_some()
}

/// Whether a world batch of `sh` draws through `fs_cod4_water`: a CoD4
/// water set (`Cod4Light::Water`, cod4-world.md 9.8), unblended or
/// alpha-blended.
pub fn draws_cod4_water(sh: &Material, v: StageVariant) -> bool {
    sh.phong
        .and_then(|p| p.cod4)
        .is_some_and(|c| c.light == Cod4Light::Water)
        && variant_state(v).is_some()
}

/// Whether a static prop batch of `sh` draws through the lit pipeline's
/// `fs_smodel`: a set with an `lprobe_smc*` technique and an unblended or
/// alpha-blended stage (cod2-materials.md 9.6).
pub fn draws_smodel(sh: &Material, v: StageVariant) -> bool {
    sh.smodel.is_some() && variant_state(v).is_some()
}

/// A lit batch's rows in the tables' `materials` and `lighting`. With `water`
/// `material` is a CoD2 water material's place in [`Cod2World::water`] and
/// `lightmap` its index into `Waters::sims`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct LitBind {
    pub material: u32,
    pub lightmap: u32,
    pub entry: LitEntry,
    pub water: bool,
    /// Its pipelines' place ([`Cod2World::pipeline`]); unread with `water`.
    pub pipe: u16,
    /// Whether it takes the depth prepass: unblended, depth written, no polygon offset, no alpha
    /// test, not water. Every other draw keeps LessEqual.
    pub prepass: bool,
    /// Whether it writes `floatZ` in the prepass (`Material::floatz`, cod4-client-perf.md 35), and
    /// alpha tests there. Water stays out: its pipeline reads another vertex stream.
    pub floatz: Option<bool>,
    /// Whether `vs_main` waves it as a flag (`M_FLAG`): the one material switch its position reads.
    pub waves: bool,
}

/// The lit pipeline's fragment entry.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum LitEntry {
    Main,
    /// An opaque CoD2 surface, its point lights left to [`LitPipes::points`].
    Opaque,
    Smodel,
    Cod4Model,
    Cod4Water,
}

impl LitEntry {
    fn name(self) -> &'static str {
        match self {
            LitEntry::Main => "fs_main",
            LitEntry::Opaque => "fs_opaque",
            LitEntry::Smodel => "fs_smodel",
            LitEntry::Cod4Model => "fs_cod4_model",
            LitEntry::Cod4Water => "fs_cod4_water",
        }
    }
}

/// [`Cod2Builder::light_key`]'s key of a group the sun lights: no primary
/// light index reaches it (`GFX_MAX_PRIMARY_LIGHTS` is 255).
const SUN_KEY: u8 = 255;

/// The path of a split lit fragment stage (cod2_world.wgsl's `LIT_*`,
/// cod4-client-perf.md 29): material switches (`M_*`), alpha test (`AT_*`) and
/// light kind (-1 none, 0 the sun, 1 omni, 2 spot).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LitPath {
    pub flags: u32,
    pub test: u32,
    pub light: i8,
}

impl LitPath {
    fn constants(self) -> [(&'static str, f64); 4] {
        [
            ("LIT_SPLIT", 1.0),
            ("LIT_FLAGS", f64::from(self.flags)),
            ("LIT_TEST", f64::from(self.test)),
            ("LIT_LIGHT", f64::from(self.light)),
        ]
    }

    /// The path `r_vc_normalMaps` 0 takes: no normal map.
    fn without_normal_map(self) -> Self {
        LitPath {
            flags: self.flags & !M_NORMAL,
            ..self
        }
    }
}

/// A lit fragment stage: the entry and, on a split CoD4 draw, its path
/// (`None` reads every switch off the uniforms).
pub type FsKey = (LitEntry, Option<LitPath>);

/// A lit draw's pipeline, the one that draws under EQUAL on the prepass's depth where it can, and
/// the one that adds the frame's point lights over it.
struct LitPipes {
    plain: wgpu::RenderPipeline,
    equal: Option<wgpu::RenderPipeline>,
    points: Option<wgpu::RenderPipeline>,
}

/// How the point lights go over a lit draw: CoD2's on an opaque one (cod2-materials.md 9.15),
/// CoD4's on the opaque and the blended ones (cod4-world.md 3.7).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
enum PointsKey {
    Cod2 {
        two_sided: bool,
    },
    Cod4 {
        two_sided: bool,
        offset: Option<PolygonOffset>,
        blended: bool,
    },
}

/// A depth prepass pipeline's key: two-sided, and the fragment of the
/// EQUAL colour pipeline (`None` the depth-only one).
type PrepassKey = (bool, Option<FsKey>);

/// The loaded map's lit draws.
pub(super) struct Cod2World {
    /// Per vertex of the world's vertex buffer, tangent and binormal.
    pub tangent_buf: wgpu::Buffer,
    /// By [`LitBind::pipe`], what its pipelines are made from.
    made: Vec<MadeKey>,
    pipes: Vec<LitPipes>,
    /// `pipes` without the normal maps, made on the first switch off.
    flat_pipes: Vec<LitPipes>,
    /// The map's water materials, when it draws any.
    pub water: Option<super::cod2_water::Waters>,
    /// The map's CoD4 water height maps.
    pub cod4_waters: Vec<Cod4WaterSim>,
    /// On a CoD4 map, what empties the target's alpha before the point lights.
    pub clear_alpha: Option<wgpu::RenderPipeline>,
    /// The depth-only pipelines of `r_vc_depthprepass`.
    prepass: HashMap<PrepassKey, wgpu::RenderPipeline>,
    /// The prepass's `floatZ` writers by (two-sided, alpha tested).
    floatz: HashMap<(bool, bool), wgpu::RenderPipeline>,
    /// By CoD4 spot or omni light, its row in the tables' `lights`, and
    /// the sun's uniform each row starts from ([`Self::set_light`]).
    light_rows: HashMap<u8, u32>,
    sun: SunUniform,
    /// A CoD4 map's, and the light it was last given ([`Self::set_sun_light`]).
    pub(super) map_sun: Option<vcod_common::mapworld::MapSun>,
    sun_light: Option<f32>,
    /// The material records whose CoD4 set reads its normal map
    /// (`M_NORMAL`), and what each holds, for `r_vc_normalMaps`.
    normal_maps: Vec<(u32, MaterialRecord)>,
    /// Whether the uniforms hold their `M_NORMAL`s ([`Self::set_normal_maps`]).
    pub normal_maps_on: bool,
}

impl Cod2World {
    /// Gives each height map the world batches whose stages draw it.
    pub fn place_waters(&mut self, stage_batches: &[StageBatch], stages_of_batch: &[Vec<u32>]) {
        for (batch, stages) in stages_of_batch.iter().enumerate() {
            for lit in stages
                .iter()
                .filter_map(|&s| stage_batches[s as usize].cod2)
            {
                let batches = if lit.water {
                    self.water
                        .as_mut()
                        .map(|w| &mut w.sims[lit.lightmap as usize].batches)
                } else if lit.entry == LitEntry::Cod4Water {
                    self.cod4_waters
                        .iter_mut()
                        .find(|w| w.material == lit.material)
                        .map(|w| &mut w.batches)
                } else {
                    None
                };
                if let Some(b) = batches {
                    b.push(batch as u32);
                }
            }
        }
    }

    /// Runs the height maps that a `drawn` batch reads to the view's time: CoD2's to `time`
    /// (cod2-materials.md 9.12), CoD4's to `cod4_time` (cod4-world.md 9.8).
    pub fn update_waters(
        &mut self,
        queue: &wgpu::Queue,
        images: &image_buckets::ImageBuckets,
        drawn: impl Fn(&u32) -> bool,
        (time, cod4_time): (f32, f32),
    ) {
        for w in self.water.iter_mut().flat_map(|w| &mut w.sims) {
            if w.batches.iter().any(&drawn) {
                w.update(queue, time);
            }
        }
        for w in &mut self.cod4_waters {
            if w.batches.iter().any(&drawn) {
                w.update(queue, images, cod4_time);
            }
        }
    }

    /// CoD4 light `index`'s row in `lights`, if a batch took it, with `l`
    /// lighting in the sun's place (a light entity's slot,
    /// cod4-world.md 3.5.2.2).
    pub fn set_light(
        &self,
        lights: &mut Table<SunUniform>,
        index: u8,
        l: &vcod_common::mapworld::ModelLightSource,
    ) {
        if index != SUN_KEY
            && let Some(&row) = self.light_rows.get(&index)
        {
            lights.set(row, self.sun.with_source(l));
        }
    }

    /// `r_lightTweakSunLight`, `None` the map's own; the sun's new colour when it changed.
    pub fn set_sun_light(
        &mut self,
        lights: &mut Table<SunUniform>,
        light: Option<f32>,
    ) -> Option<[f32; 3]> {
        let sun = self.map_sun.filter(|_| self.sun_light != light)?;
        self.sun_light = light;
        let colour = light.map_or(sun.colour, |l| sun.colour_at(l));
        let [r, g, b] = colour;
        self.sun.color = [r, g, b, 1.0];
        self.sun.specular = [r, g, b, 1.0];
        if let Some(&row) = self.light_rows.get(&SUN_KEY) {
            lights.set(row, self.sun);
        }
        Some(colour)
    }

    /// `r_vc_normalMaps` (cod4-client-perf.md 25). The split pipelines without
    /// the map are made on the first switch off, through `shared`, so a later
    /// map takes them made.
    pub fn set_normal_maps(
        &mut self,
        device: &wgpu::Device,
        materials: &mut Table<MaterialRecord>,
        on: bool,
        shared: &mut LitShared,
    ) {
        for &(i, mut m) in &self.normal_maps {
            if !on {
                m.uniform.flags[0] &= !M_NORMAL;
            }
            materials.set(i, m);
        }
        self.normal_maps_on = on;
        if !on && self.flat_pipes.is_empty() {
            let flat: Vec<MadeKey> = self.made.iter().map(|m| m.without_normal_map()).collect();
            self.flat_pipes = shared.pipes(device, &flat);
        }
    }

    /// The prepass's `floatZ` pipeline for a draw with [`LitBind::floatz`].
    pub fn floatz_pipeline(&self, two_sided: bool, atest: bool) -> &wgpu::RenderPipeline {
        &self.floatz[&(two_sided, atest)]
    }

    /// The pipeline that adds the frame's point lights over `lit`, for a draw that takes them.
    pub fn points_pipeline(&self, lit: &LitBind) -> Option<&wgpu::RenderPipeline> {
        self.pipes(lit).points.as_ref().filter(|_| !lit.water)
    }

    fn pipes(&self, lit: &LitBind) -> &LitPipes {
        match self.normal_maps_on {
            true => &self.pipes[usize::from(lit.pipe)],
            false => &self.flat_pipes[usize::from(lit.pipe)],
        }
    }

    /// The prepass's depth-only pipeline.
    pub fn prepass_pipeline(&self, two_sided: bool) -> &wgpu::RenderPipeline {
        &self.prepass[&(two_sided, None)]
    }

    /// `lit`'s pipeline, with `equal` ([`LitBind::prepass`]) the one on the prepass's depth.
    pub fn pipeline(&self, lit: &LitBind, equal: bool) -> &wgpu::RenderPipeline {
        let pipes = self.pipes(lit);
        match equal {
            true => pipes.equal.as_ref().expect("a prepass draw has it"),
            false => &pipes.plain,
        }
    }
}

/// Builds [`Cod2World`] during a world load, pipelines as batches ask for them.
pub(super) struct Cod2Builder<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    tables: &'a mut Tables,
    /// The scene target's.
    target: (wgpu::TextureFormat, u32),
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    /// For CoD2's water ([`Self::bind_water`]).
    sun_buf: wgpu::Buffer,
    /// For a light row with a light in its place.
    sun: SunUniform,
    map_sun: Option<vcod_common::mapworld::MapSun>,
    /// A CoD4 map's spot and omni lights, by primary light.
    model_lights: &'a [Option<vcod_common::mapworld::ModelLightSource>],
    /// By [`Self::light_key`], its row in `lights`.
    light_rows: HashMap<u8, u32>,
    pages: &'a [LightmapBasis],
    camera_layout: &'a wgpu::BindGroupLayout,
    water: Option<super::cod2_water::WaterBuilder>,
    /// By page, reflection probe and primary light.
    page_records: HashMap<(u16, u8, u8), u32>,
    /// Uploaded once whatever probes share the page.
    page_images: HashMap<u16, [Handle; 4]>,
    probes: &'a [vcod_common::mapworld::ProbeCube],
    /// By map probe, its index in the tables' `probes`.
    probe_index: HashMap<u8, u32>,
    /// Made once a prop asked for it.
    smodel_record: Option<u32>,
    /// A CoD4 map's, bound once a batch asks.
    model_volume: Option<&'a vcod_common::mapworld::ModelLightVolume>,
    volume_bound: bool,
    /// By reflection probe and primary light.
    model_records: HashMap<(u8, u8), u32>,
    /// By probe: the sun and the cube.
    water_records: HashMap<u8, u32>,
    waters: &'a [(String, vcod_common::mapworld::WaterSpectrum)],
    cod4_waters: Vec<Cod4WaterSim>,
    /// The height map the next material binds as its normal map.
    water_normal: Option<Handle>,
    smodel_cache: Option<&'a crate::cod2_light::SmodelCache>,
    material_of: HashMap<(String, LitEntry), u32>,
    /// Data, so no gamma, with their mips.
    raw_images: HashMap<String, Handle>,
    /// CoD4's `r_picmip_bump` and `r_picmip_spec`.
    picmip: [u32; 2],
    normal_maps: Vec<(u32, MaterialRecord)>,
    /// By material record, a split set's switches and alpha test ([`LitPath`]); `None` for one drawn
    /// unsplit.
    paths: Vec<Option<(u32, u32)>>,
    /// By lighting record, its light kind ([`LitPath::light`]).
    light_kinds: Vec<i8>,
    /// Whether a bind writes `floatZ`.
    floatz: bool,
    /// [`Cod2World::made`], and each one's place there.
    made: Vec<MadeKey>,
    pipe_of: HashMap<MadeKey, u16>,
    /// `VCOD_LIT_SPLIT=0` keeps the one shader with its uniform branches, to
    /// measure against.
    split: bool,
    shared: LitShared,
}

/// What the lit draws make the same on every map, kept across loads: the
/// shader, the layouts, the constant images and every pipeline made.
#[derive(Default)]
pub(super) struct LitShared {
    base: Option<LitBase>,
    pipelines: HashMap<MadeKey, wgpu::RenderPipeline>,
    prepass: HashMap<PrepassKey, wgpu::RenderPipeline>,
    points: HashMap<PointsKey, wgpu::RenderPipeline>,
    /// By (two-sided, alpha-tested).
    floatz: HashMap<(bool, bool), wgpu::RenderPipeline>,
    water: Option<super::cod2_water::WaterKeep>,
}

struct LitBase {
    target: (wgpu::TextureFormat, u32),
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
}

/// Everything [`make_lit_pipeline`] is handed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct MadeKey {
    two_sided: bool,
    /// the polygon offset it takes, if any
    offset: Option<PolygonOffset>,
    fs: FsKey,
    blend: Option<wgpu::BlendState>,
    depth_write: bool,
    points: Option<PointsKey>,
}

impl MadeKey {
    /// Whether the depth prepass may lay it down: opaque, no polygon offset, not water.
    fn opaque(&self) -> bool {
        self.blend.is_none()
            && self.depth_write
            && self.offset.is_none()
            && self.fs.0 != LitEntry::Cod4Water
    }

    fn without_normal_map(self) -> Self {
        let (entry, path) = self.fs;
        MadeKey {
            fs: (entry, path.map(LitPath::without_normal_map)),
            ..self
        }
    }
}

impl LitShared {
    /// `made`'s pipelines in its order, those no load made compiled first.
    fn pipes(&mut self, device: &wgpu::Device, made: &[MadeKey]) -> Vec<LitPipes> {
        let base = self.base.as_ref().expect("a builder made it");
        let mut seen = std::collections::HashSet::new();
        let fresh: Vec<MadeKey> = made
            .iter()
            .filter(|&m| !self.pipelines.contains_key(m) && seen.insert(*m))
            .copied()
            .collect();
        let built = par_compile(&fresh, |&m| build_made(device, base, m));
        self.pipelines.extend(fresh.into_iter().zip(built));
        let mut seen = std::collections::HashSet::new();
        let fresh: Vec<PointsKey> = made
            .iter()
            .filter_map(|m| m.points)
            .filter(|k| !self.points.contains_key(k) && seen.insert(*k))
            .collect();
        let built = par_compile(&fresh, |&k| make_points_pipeline(device, base, k));
        self.points.extend(fresh.into_iter().zip(built));
        let equal = |m: &MadeKey| m.opaque().then_some((m.two_sided, Some(m.fs)));
        self.build_prepass(device, made.iter().filter_map(equal));
        made.iter()
            .map(|m| LitPipes {
                plain: self.pipelines[m].clone(),
                equal: equal(m).map(|k| self.prepass[&k].clone()),
                points: m.points.map(|k| self.points[&k].clone()),
            })
            .collect()
    }

    /// Compiles the prepass pipelines of `keys` no load made.
    fn build_prepass(&mut self, device: &wgpu::Device, keys: impl Iterator<Item = PrepassKey>) {
        let base = self.base.as_ref().expect("a builder made it");
        let mut seen = std::collections::HashSet::new();
        let fresh: Vec<PrepassKey> = keys
            .filter(|k| !self.prepass.contains_key(k) && seen.insert(*k))
            .collect();
        let built = par_compile(&fresh, |&(two_sided, fs)| {
            make_prepass_pipeline(device, base, two_sided, fs)
        });
        self.prepass.extend(fresh.into_iter().zip(built));
    }
}

impl LitBase {
    fn new(
        device: &wgpu::Device,
        target: (wgpu::TextureFormat, u32),
        camera_layout: &wgpu::BindGroupLayout,
        tables_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cod2_world.wgsl"),
            source: wgpu::ShaderSource::Wgsl(cod2_world_wgsl().into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cod2 world pipeline layout"),
            bind_group_layouts: &[Some(camera_layout), Some(tables_layout)],
            immediate_size: 0,
        });
        LitBase {
            target,
            module,
            layout,
        }
    }
}

pub(super) fn tex_entry(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

/// A `width` x `height` x 4 RGBA volume, its slices one after another, as
/// 1.7's model lighting image (`R_InitModelLightingImage`, cod4-world.md
/// 3.2).
fn upload_volume(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    (width, height): (u32, u32),
    data: &[u8],
) -> wgpu::TextureView {
    debug_assert_eq!(data.len() as u32, width * height * 16);
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 4,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            data,
        )
        .create_view(&Default::default())
}

/// The world vertex buffer's companion: tangent and binormal per vertex,
/// the map's own frame for its vertices and zero past them (props).
pub fn tangent_stream(bsp: &MapWorld, vertex_count: usize) -> Vec<[[f32; 3]; 2]> {
    let mut t = bsp.tangents.clone();
    t.resize(vertex_count, [[0.0; 3]; 2]);
    t
}

impl<'a> Cod2Builder<'a> {
    #[cfg(test)]
    pub fn new(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        tables: &'a mut Tables,
        target: (wgpu::TextureFormat, u32),
        camera_layout: &'a wgpu::BindGroupLayout,
        bsp: &'a MapWorld,
    ) -> Self {
        Self::with_shared(
            device,
            queue,
            tables,
            target,
            camera_layout,
            bsp,
            LitShared::default(),
        )
    }

    /// [`Self::new`] over what an earlier load kept ([`Self::finish_keeping`]).
    /// The world's tables start empty (`Tables::reset`), so a
    /// record's index is its place in this load's lists.
    pub fn with_shared(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        tables: &'a mut Tables,
        target: (wgpu::TextureFormat, u32),
        camera_layout: &'a wgpu::BindGroupLayout,
        bsp: &'a MapWorld,
        mut shared: LitShared,
    ) -> Self {
        debug_assert!(
            tables.materials.len() == 0 && tables.lighting.len() == 0,
            "a lit load over another's records"
        );
        if shared.base.as_ref().is_none_or(|b| b.target != target) {
            shared = LitShared {
                base: Some(LitBase::new(device, target, camera_layout, &tables.layout)),
                ..LitShared::default()
            };
        }
        let base = shared.base.as_ref().expect("made above");
        // a CoD4 map stores its sun; CoD2's is worldspawn's
        let sun = bsp.sun.map_or_else(
            || vcod_cod2::world::sun_light(&bsp.entities),
            |s| vcod_cod2::world::SunLight {
                dir: s.dir,
                colour: s.colour,
            },
        );
        let sun = SunUniform::of(&sun);
        let sun_buf = gpu_util::buffer_init(
            device,
            queue,
            &wgpu::util::BufferInitDescriptor {
                label: Some("cod2 sun"),
                contents: bytemuck::bytes_of(&sun),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let (module, layout) = (base.module.clone(), base.layout.clone());
        Cod2Builder {
            device,
            queue,
            tables,
            target,
            module,
            layout,
            sun_buf,
            sun,
            map_sun: bsp.sun,
            model_lights: &bsp.model_lights,
            light_rows: HashMap::new(),
            pages: &bsp.lightmap_basis,
            camera_layout,
            water: None,
            page_records: HashMap::new(),
            page_images: HashMap::new(),
            probes: &bsp.reflection_probes,
            probe_index: HashMap::new(),
            smodel_record: None,
            smodel_cache: None,
            // mp_creek's 22311 models stand 1396 texels, inside the
            // default 2048
            model_volume: bsp
                .model_lighting
                .as_ref()
                .filter(|v| v.height <= device.limits().max_texture_dimension_3d),
            volume_bound: false,
            model_records: HashMap::new(),
            water_records: HashMap::new(),
            waters: &bsp.waters,
            cod4_waters: Vec::new(),
            water_normal: None,
            material_of: HashMap::new(),
            raw_images: HashMap::new(),
            picmip: [0; 2],
            normal_maps: Vec::new(),
            paths: Vec::new(),
            light_kinds: Vec::new(),
            floatz: false,
            made: Vec::new(),
            pipe_of: HashMap::new(),
            split: std::env::var_os("VCOD_LIT_SPLIT").is_none_or(|v| v != "0"),
            shared,
        }
    }

    /// The levels a CoD4 map's normal and specular maps drop
    /// (`r_picmip_bump`, `r_picmip_spec`; iw3mp.exe 0x616d40 picks them by
    /// the image's semantic). A CoD2 map keeps 0.
    pub fn set_picmip(&mut self, bump: u32, spec: u32) {
        self.picmip = [bump, spec];
    }

    /// The map's basis pages.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// [`Self::bind_in`] with probe 0, as every CoD2 batch's.
    #[cfg(test)]
    pub fn bind(
        &mut self,
        fs: &Pk3Fs,
        bundle_views: &mut BundleViews,
        rule: ImageRule,
        sh: &Material,
        lightmap: u16,
        state: DrawState,
    ) -> LitBind {
        self.bind_in(fs, bundle_views, rule, sh, (lightmap, 0, 0), state)
    }

    /// Binds a lit batch [`draws_lit`] accepted. A CoD4 surface's spot or omni
    /// `light` lights it in the sun's place (`lm_spot_*`, `lm_omni_*`).
    pub fn bind_in(
        &mut self,
        fs: &Pk3Fs,
        bundle_views: &mut BundleViews,
        rule: ImageRule,
        sh: &Material,
        (lightmap, probe, light): (u16, u8, u8),
        state: DrawState,
    ) -> LitBind {
        let lit = sh.phong.expect("draws_lit checked");
        let material = self.prepare(fs, bundle_views, rule, sh, lit, LitEntry::Main);
        // a set that reads no probe shares the page's group with probe 0
        let probe = if lit.specular { probe } else { 0 };
        let light = self.light_key(light);
        let lightmap = match self.page_records.get(&(lightmap, probe, light)) {
            Some(&i) => i,
            None => {
                let rec = self.page_record(lightmap, probe, light);
                let i = self.push_lighting(rec, light);
                self.page_records.insert((lightmap, probe, light), i);
                i
            }
        };
        let opaque = state.variant == StageVariant::Opaque && state.offset.is_none();
        let entry = match opaque && lit.cod4.is_none() {
            true => LitEntry::Opaque,
            false => LitEntry::Main,
        };
        self.finish_bind(sh, state, material, lightmap, entry)
    }

    /// Binds a water batch of `sh`, which
    /// [`super::cod2_water::draws_water`] accepted.
    pub fn bind_water(&mut self, fs: &dyn AssetSource, sh: &Material, state: DrawState) -> LitBind {
        let (device, camera_layout) = (self.device, self.camera_layout);
        let keep = &mut self.shared.water;
        let water = self.water.get_or_insert_with(|| {
            super::cod2_water::WaterBuilder::with_keep(device, camera_layout, keep.take())
        });
        let i = water.bind(
            self.device,
            self.queue,
            self.target,
            fs,
            &self.sun_buf,
            sh,
            state,
        );
        LitBind {
            material: i,
            lightmap: i,
            entry: LitEntry::Main,
            water: true,
            pipe: 0,
            prepass: false,
            floatz: None,
            waves: false,
        }
    }

    /// The static model cache static props read ([`draws_smodel`]).
    pub fn set_smodel_cache(&mut self, cache: &'a crate::cod2_light::SmodelCache) {
        self.smodel_cache = Some(cache);
    }

    /// Binds a static prop batch of `sh`, which [`draws_smodel`] accepted,
    /// to its `lprobe_smc*` technique over the static model cache.
    pub fn bind_smodel(
        &mut self,
        fs: &Pk3Fs,
        bundle_views: &mut BundleViews,
        rule: ImageRule,
        sh: &Material,
        state: DrawState,
    ) -> LitBind {
        let sm = sh.smodel.expect("draws_smodel checked");
        let lit = PhongLit {
            specular: sm.specular,
            detail: sm.detail,
            alpha: sm.alpha,
            detail_scale: sm.detail_scale,
            cod4: None,
        };
        let material = self.prepare(fs, bundle_views, rule, sh, lit, LitEntry::Smodel);
        let lightmap = match self.smodel_record {
            Some(i) => i,
            None => {
                let rec = self.smodel_lighting();
                let i = self.push_lighting(rec, SUN_KEY);
                self.smodel_record = Some(i);
                i
            }
        };
        self.finish_bind(sh, state, material, lightmap, LitEntry::Smodel)
    }

    /// Whether the map carries a model lighting volume for
    /// [`Self::bind_cod4_model`].
    pub fn has_model_volume(&self) -> bool {
        self.model_volume.is_some()
    }

    /// Binds a CoD4 model batch [`draws_cod4_model`] accepted, over the map's
    /// model lighting volume: the sun's technique unless `light` names a spot
    /// or omni light.
    pub fn bind_cod4_model(
        &mut self,
        fs: &Pk3Fs,
        bundle_views: &mut BundleViews,
        rule: ImageRule,
        sh: &Material,
        (probe, light): (u8, u8),
        state: DrawState,
    ) -> LitBind {
        let lit = sh.phong.expect("draws_cod4_model checked");
        let entry = LitEntry::Cod4Model;
        let material = self.prepare(fs, bundle_views, rule, sh, lit, entry);
        let probe = if lit.specular { probe } else { 0 };
        // the ambient set takes the sun alone (`lp_amb_sun_*`)
        let ambient = lit.cod4.is_some_and(|c| c.light == Cod4Light::GridAmbient);
        let light = match self.light_key(light) {
            k if ambient && k != 0 => SUN_KEY,
            k => k,
        };
        let lightmap = match self.model_records.get(&(probe, light)) {
            Some(&i) => i,
            None => {
                let rec = self.model_volume_record(probe, light);
                let i = self.push_lighting(rec, light);
                self.model_records.insert((probe, light), i);
                i
            }
        };
        self.finish_bind(sh, state, material, lightmap, entry)
    }

    /// Binds a CoD4 water batch of `sh` under reflection probe `probe`,
    /// which [`draws_cod4_water`] accepted.
    pub fn bind_cod4_water(
        &mut self,
        fs: &Pk3Fs,
        bundle_views: &mut BundleViews,
        rule: ImageRule,
        sh: &Material,
        probe: u8,
        state: DrawState,
    ) -> LitBind {
        let lit = sh.phong.expect("draws_cod4_water checked");
        let entry = LitEntry::Cod4Water;
        let sim = match self.material_of.contains_key(&(sh.name.clone(), entry)) {
            true => None,
            false => self.cod4_water_sim(&sh.name),
        };
        self.water_normal = sim.as_ref().map(|s| s.image);
        let material = self.prepare(fs, bundle_views, rule, sh, lit, entry);
        self.cod4_waters
            .extend(sim.map(|s| Cod4WaterSim { material, ..s }));
        let lightmap = match self.water_records.get(&probe) {
            Some(&i) => i,
            None => {
                let rec = LightingRecord {
                    pages: [image_buckets::LIGHTMAP_WEIGHTS.0; 4],
                    probe: self.probe_index(probe),
                    light: self.light_row(SUN_KEY),
                    _pad: [0; 2],
                };
                let i = self.push_lighting(rec, SUN_KEY);
                self.water_records.insert(probe, i);
                i
            }
        };
        self.finish_bind(sh, state, material, lightmap, entry)
    }

    /// CoD4 water `name`'s height map in its own image, its `material` still to
    /// be set; `None` when the map stores no spectrum for it or the image
    /// buckets are full.
    fn cod4_water_sim(&mut self, name: &str) -> Option<Cod4WaterSim> {
        let (_, w) = self.waters.iter().find(|(n, _)| n == name)?;
        let setup =
            vcod_common::water::WaterSetup::from_spectrum(w.width, w.h0.clone(), w.omega.clone())?;
        let side = w.width as u32;
        let shape = Shape {
            format: wgpu::TextureFormat::R8Unorm,
            width: side,
            height: side,
            mips: side.ilog2() + 1,
        };
        // rewritten each frame, so never shared
        let image =
            self.tables
                .images
                .get_or_upload(self.device, self.queue, None, shape, |_, _| {});
        // past the bucket limit the place is the fixed white image, which
        // the sim's writes must not touch
        if image == image_buckets::WHITE {
            return None;
        }
        let mut sim = Cod4WaterSim {
            setup,
            image,
            mips: shape.mips,
            time: None,
            scratch: Default::default(),
            material: 0,
            batches: Vec::new(),
        };
        sim.update(self.queue, &self.tables.images, 0.0);
        Some(sim)
    }

    /// The lighting of a CoD4 model batch: the sun or its primary light,
    /// the model lighting volume, the probe; the pages unread.
    fn model_volume_record(&mut self, probe: u8, light: u8) -> LightingRecord {
        let v = self.model_volume.expect("has_model_volume checked");
        if !self.volume_bound {
            let view = upload_volume(
                self.device,
                self.queue,
                "cod4 model lighting volume",
                (v.width, v.height),
                &v.rgba,
            );
            self.tables.set_plain(Plain::ModelVolume, view);
            self.volume_bound = true;
        }
        LightingRecord {
            pages: [image_buckets::LIGHTMAP_WEIGHTS.0; 4],
            probe: self.probe_index(probe),
            light: self.light_row(light),
            _pad: [0; 2],
        }
    }

    /// Probe `i`'s index in the tables' `probes`, its cube uploaded on
    /// first use; the black cube's past the map's probes or for one that
    /// did not decode.
    fn probe_index(&mut self, i: u8) -> u32 {
        if let Some(&p) = self.probe_index.get(&i) {
            return p;
        }
        let p = match self.probes.get(usize::from(i)).filter(|p| p.size > 0) {
            Some(p) => {
                let view = upload_probe(self.device, self.queue, &format!("probe {i}"), p);
                self.tables.push_probe(view)
            }
            None => 0,
        };
        self.probe_index.insert(i, p);
        p
    }

    fn push_lighting(&mut self, rec: LightingRecord, light: u8) -> u32 {
        let kind = match light {
            SUN_KEY => 0,
            0 => -1,
            k => match self.model_lights.get(usize::from(k)) {
                Some(Some(l)) if l.spot => 2,
                Some(Some(_)) => 1,
                // `light_row` falls back to the sun's
                _ => 0,
            },
        };
        let i = self.tables.lighting.push(rec);
        self.light_kinds.push(kind);
        debug_assert_eq!(i as usize, self.light_kinds.len() - 1);
        i
    }

    /// The bind of a lit draw of `sh` on material and lighting records
    /// `material` and `lightmap`; [`Self::finish_keeping`] compiles its pipelines.
    fn finish_bind(
        &mut self,
        sh: &Material,
        state: DrawState,
        material: u32,
        lightmap: u32,
        entry: LitEntry,
    ) -> LitBind {
        let (blend, depth_write) = lit_state(sh, state.variant).expect("a lit variant");
        let path = self.paths[material as usize].map(|(flags, test)| LitPath {
            flags,
            test,
            light: self.light_kinds[lightmap as usize],
        });
        let two_sided = state.two_sided;
        let points = match entry {
            LitEntry::Opaque => Some(PointsKey::Cod2 { two_sided }),
            LitEntry::Main | LitEntry::Cod4Model if sh.phong.is_some_and(|p| p.cod4.is_some()) => {
                Some(PointsKey::Cod4 {
                    two_sided,
                    offset: state.offset,
                    blended: blend.is_some(),
                })
            }
            _ => None,
        };
        let made = MadeKey {
            two_sided,
            offset: state.offset,
            fs: (entry, path),
            blend,
            depth_write,
            points,
        };
        let next = u16::try_from(self.made.len()).expect("a map's pipelines are few");
        let pipe = *self.pipe_of.entry(made).or_insert(next);
        if pipe == next {
            self.made.push(made);
        }
        let floatz = sh
            .floatz
            .filter(|_| state.variant == StageVariant::Opaque && entry != LitEntry::Cod4Water);
        self.floatz |= floatz.is_some();
        LitBind {
            material,
            lightmap,
            entry,
            water: false,
            pipe,
            prepass: made.opaque() && sh.stages.first().is_none_or(|st| st.alpha_func.is_none()),
            floatz,
            waves: sh.phong.and_then(|p| p.cod4).is_some_and(|c| c.flag),
        }
    }

    /// `sh`'s material record under `lit` for fragment entry `entry`.
    fn prepare(
        &mut self,
        fs: &Pk3Fs,
        bundle_views: &mut BundleViews,
        rule: ImageRule,
        sh: &Material,
        lit: PhongLit,
        entry: LitEntry,
    ) -> u32 {
        let mkey = (sh.name.clone(), entry);
        match self.material_of.get(&mkey) {
            Some(&i) => i,
            None => {
                let mut record = self.material_record(fs, bundle_views, rule, sh, lit);
                if entry == LitEntry::Smodel && sh.model_light == ModelLight::Ambient {
                    record.uniform.flags[0] |= M_AMBIENT;
                }
                let uniform = record.uniform;
                let i = self.tables.materials.push(record);
                // one shader per technique, as retail compiles them
                // (cod2-client-perf.md 8); the water reads its switches
                let split = self.split
                    && matches!(
                        entry,
                        LitEntry::Main | LitEntry::Smodel | LitEntry::Cod4Model
                    );
                self.paths
                    .push(split.then_some((uniform.flags[0], uniform.flags[1])));
                if uniform.flags[0] & M_NORMAL != 0 {
                    self.normal_maps.push((i, record));
                }
                debug_assert_eq!(i as usize, self.paths.len() - 1);
                self.material_of.insert(mkey, i);
                i
            }
        }
    }

    /// The lighting of a static prop: the sun, the cache's two layers in
    /// the pages of a page's red and green coefficients.
    fn smodel_lighting(&mut self) -> LightingRecord {
        let c = self.smodel_cache.expect("set_smodel_cache first");
        let mut layer = |k: usize| {
            self.plain_image(
                ImageOwner::WorldCache,
                format!("static model cache layer {k}"),
                (c.width, c.height),
                wgpu::TextureFormat::Rgba8Unorm,
                &c.layers[k],
            )
        };
        let (l0, l1) = (layer(0), layer(1));
        LightingRecord {
            pages: [l0, l1, l0, image_buckets::LIGHTMAP_WEIGHTS.0],
            probe: 0,
            light: self.light_row(SUN_KEY),
            _pad: [0; 2],
        }
    }

    #[cfg(test)]
    pub fn finish(self, tangents: &[[[f32; 3]; 2]]) -> Cod2World {
        self.finish_keeping(tangents).0
    }

    /// [`Self::finish`], with what the next load reuses.
    pub fn finish_keeping(mut self, tangents: &[[[f32; 3]; 2]]) -> (Cod2World, LitShared) {
        let pipes = self.shared.pipes(self.device, &self.made);
        let opaque = self.made.iter().filter(|m| m.opaque());
        let keys: Vec<PrepassKey> = opaque.map(|m| (m.two_sided, None)).collect();
        self.shared.build_prepass(self.device, keys.iter().copied());
        let prepass = keys
            .iter()
            .map(|k| (*k, self.shared.prepass[k].clone()))
            .collect();
        // a map with no `floatZ` draw (every CoD2 one) takes no writer
        let keys: &[(bool, bool)] = match self.floatz {
            true => &[(false, false), (false, true), (true, false), (true, true)],
            false => &[],
        };
        let fresh: Vec<(bool, bool)> = keys
            .iter()
            .copied()
            .filter(|k| !self.shared.floatz.contains_key(k))
            .collect();
        let (device, module, layout) = (self.device, &self.module, &self.layout);
        let samples = self.target.1;
        let built = par_compile(&fresh, |&(two_sided, atest)| {
            make_floatz_pipeline(device, module, layout, samples, two_sided, atest)
        });
        let water = self.water.take().map(|w| {
            let (waters, keep) = w.finish(device);
            self.shared.water = Some(keep);
            waters
        });
        self.shared.floatz.extend(fresh.into_iter().zip(built));
        let floatz: HashMap<(bool, bool), wgpu::RenderPipeline> = keys
            .iter()
            .map(|k| (*k, self.shared.floatz[k].clone()))
            .collect();
        let base = self.shared.base.as_ref().expect("a builder made it");
        let cod4 = |m: &MadeKey| matches!(m.points, Some(PointsKey::Cod4 { .. }));
        let clear_alpha = (self.made.iter().any(cod4)).then(|| make_clear_alpha(self.device, base));
        let world = Cod2World {
            clear_alpha,
            tangent_buf: gpu_util::buffer_init(
                self.device,
                self.queue,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("cod2 tangents"),
                    contents: bytemuck::cast_slice(tangents),
                    usage: wgpu::BufferUsages::VERTEX,
                },
            ),
            made: self.made,
            pipes,
            flat_pipes: Vec::new(),
            water,
            cod4_waters: self.cod4_waters,
            prepass,
            floatz,
            light_rows: self.light_rows,
            sun: self.sun,
            map_sun: self.map_sun,
            sun_light: None,
            normal_maps: self.normal_maps,
            normal_maps_on: true,
        };
        (world, self.shared)
    }

    /// The material record of `sh` under `lit`: its uniform and its four
    /// maps' handles.
    fn material_record(
        &mut self,
        fs: &Pk3Fs,
        bundle_views: &mut BundleViews,
        rule: ImageRule,
        sh: &Material,
        lit: PhongLit,
    ) -> MaterialRecord {
        let stage = sh.stages.first();
        let clamp = stage.and_then(|st| st.bundles.first()).map_or(0, |b| {
            (u32::from(b.clamp.s) * super::STAGE_FLAG_CLAMP_S)
                | (u32::from(b.clamp.t) * super::STAGE_FLAG_CLAMP_T)
        });
        let uniform =
            MaterialUniform::new(&lit, sh.nofog, stage.and_then(|st| st.alpha_func), clamp);
        let path = |sem| match sh.texture(sem) {
            Some(ImageRef::Path(p)) => Some(p.clone()),
            _ => None,
        };
        // colour and detail as the stage path loads its images (gamma,
        // picmip); white for a missing detail map, which the switch skips
        let color = match path(TexSemantic::Color) {
            Some(p) => self.bundle_image(fs, bundle_views, &p, rule),
            None => image_buckets::WHITE,
        };
        // detail maps take no picmip (0x616d40)
        let detail = match path(TexSemantic::Detail) {
            Some(p) => {
                let rule = ImageRule { picmip: 0, ..rule };
                self.bundle_image(fs, bundle_views, &p, rule)
            }
            None => image_buckets::WHITE,
        };
        // a flat normal without a map: (0.5, 0.5) in alpha and green
        let pre = bundle_views.prefetched;
        let [bump, spec] = self.picmip;
        let normal = self.raw_image(
            fs,
            pre,
            image_buckets::FLAT_NORMAL,
            path(TexSemantic::Normal),
            bump,
        );
        // a CoD4 water's height map in place of its runtime `watersetup`
        let normal = self.water_normal.take().unwrap_or(normal);
        let spec = self.raw_image(
            fs,
            pre,
            image_buckets::BLACK,
            path(TexSemantic::Specular),
            spec,
        );
        let of = |h: Handle, sem| h.filtered(sh.filter(sem)).0;
        MaterialRecord {
            uniform,
            images: [
                of(color, TexSemantic::Color),
                of(normal, TexSemantic::Normal),
                of(spec, TexSemantic::Specular),
                of(detail, TexSemantic::Detail),
            ],
        }
    }

    /// A stage image `path` in its bucket layer, as [`bundle_layer`] loads
    /// it (once per load, the first rule winning).
    fn bundle_image(
        &mut self,
        fs: &Pk3Fs,
        bundle_views: &mut BundleViews,
        path: &str,
        rule: ImageRule,
    ) -> Handle {
        let gpu = (self.device, self.queue);
        bundle_layer(&mut self.tables.images, gpu, fs, bundle_views, path, rule).0
    }

    /// A one-level image of tightly packed rows, keyed `name` under
    /// `owner`.
    fn plain_image(
        &mut self,
        owner: ImageOwner,
        name: String,
        (width, height): (u32, u32),
        format: wgpu::TextureFormat,
        data: &[u8],
    ) -> u32 {
        let texel = format
            .block_copy_size(None)
            .expect("an uncompressed format");
        debug_assert_eq!(
            data.len() as u32,
            width * height * texel,
            "{name}: data is not width x height texels"
        );
        let shape = Shape {
            format,
            width,
            height,
            mips: 1,
        };
        let queue = self.queue;
        let key = ImageKey { owner, name };
        let h =
            self.tables
                .images
                .get_or_upload(self.device, queue, Some(key), shape, |dst, layer| {
                    write_level(queue, dst, 0, layer, data);
                });
        h.0
    }

    /// An image uploaded as stored; `fallback`, a 1 x 1 constant,
    /// without a path or when the file does not load.
    fn raw_image(
        &mut self,
        fs: &Pk3Fs,
        prefetched: Option<&vcod_common::assets::DecodedImages>,
        fallback: Handle,
        path: Option<String>,
        picmip: u32,
    ) -> Handle {
        let Some(key) = path else {
            return fallback;
        };
        if let Some(&h) = self.raw_images.get(&key) {
            return h;
        }
        // the prefetch decoded an `.iwi` as this does
        let iwi = key.to_ascii_lowercase().ends_with(".iwi");
        let ahead = prefetched
            .filter(|_| iwi)
            .and_then(|pre| pre.take(fs, &key));
        let img = ahead
            .or_else(|| {
                // a material's maps are all `.iwi`, which the asset decodes
                // as `iwi::decode_or_placeholder`
                Image::find(fs, &key)
                    .inspect_err(|e| {
                        if !e.is::<ImageMissing>() {
                            log::warn!("cod2: {key}: {e:#}")
                        }
                    })
                    .ok()
            })
            .unwrap_or_else(|| constant_image(fallback));
        let picmip = match picmip > 0 && iwi {
            true => {
                texture_settings::iwi_picmip(&fs.read_unflagged(&key).unwrap_or_default(), picmip)
            }
            false => 0,
        };
        let mut img = img;
        if picmip > 0 {
            // a block-compressed map keeps its own levels below the drop
            let chain = matches!(img.data, ImageData::Bc { .. });
            let mips = texture_settings::Mips {
                chain,
                custom: None,
                on_sheet: false,
            };
            texture_settings::prepare(&mut img, picmip, None, Default::default(), mips);
        }
        #[cfg(any(test, feature = "testing"))]
        super::upload_digest::feed_image(&key, &img, &[]);
        let shape = image_shape(&img, &[]);
        let queue = self.queue;
        let name = ImageKey {
            owner: ImageOwner::WorldRaw,
            name: key.clone(),
        };
        let h = self.tables.images.get_or_upload(
            self.device,
            queue,
            Some(name),
            shape,
            |dst, layer| write_image(queue, dst, layer, &img, &[]),
        );
        self.raw_images.insert(key, h);
        h
    }

    /// A CoD4 `primaryLightIndex` as a lighting key: 0 no primary light
    /// (technique 7), a spot or omni light's own index (10, 12), else
    /// [`SUN_KEY`] (8, 9). Every CoD2 batch takes the sun.
    fn light_key(&self, light: u8) -> u8 {
        match self.model_lights.get(usize::from(light)) {
            _ if self.model_lights.is_empty() => SUN_KEY,
            _ if light == 0 => 0,
            Some(Some(_)) => light,
            _ => SUN_KEY,
        }
    }

    /// The `lights` row of a lighting keyed [`Self::light_key`], pushed on
    /// first use: the sun's, the sun's with no primary light, or a spot or
    /// omni light in the sun's place (the sun's when the map lacks it).
    fn light_row(&mut self, key: u8) -> u32 {
        if let Some(&i) = self.light_rows.get(&key) {
            return i;
        }
        let u = match key {
            SUN_KEY => Some(self.sun),
            0 => Some(self.sun.none()),
            k => self.model_lights[usize::from(k)]
                .as_ref()
                .map(|l| self.sun.with_source(l)),
        };
        let i = match u {
            Some(u) => self.tables.lights.push(u),
            None => self.light_row(SUN_KEY),
        };
        self.light_rows.insert(key, i);
        i
    }

    fn page_record(&mut self, page: u16, probe: u8, light: u8) -> LightingRecord {
        let pages = match self.page_images.get(&page) {
            Some(&p) => p,
            None => {
                let all = self.pages;
                let p = &all[usize::from(page)];
                let lm = vcod_common::mapworld::LIGHTMAP_SIZE as u32;
                let rgba = wgpu::TextureFormat::Rgba8Unorm;
                let mut coeff = |k: usize| {
                    let name = format!("lightmap {page} coefficients {k}");
                    Handle(self.plain_image(
                        ImageOwner::WorldRaw,
                        name,
                        (lm, lm),
                        rgba,
                        &p.coeffs[k],
                    ))
                };
                let (r, g, b) = (coeff(0), coeff(1), coeff(2));
                let sun = self.plain_image(
                    ImageOwner::WorldRaw,
                    format!("lightmap {page} sun"),
                    (2 * lm, 2 * lm),
                    wgpu::TextureFormat::R8Unorm,
                    &p.sun,
                );
                let p = [r, g, b, Handle(sun)];
                self.page_images.insert(page, p);
                p
            }
        };
        LightingRecord {
            pages: pages.map(|h| h.0),
            probe: self.probe_index(probe),
            light: self.light_row(light),
            _pad: [0; 2],
        }
    }
}

/// A probe cube with its mip chain, faces in D3D's order as the cube's
/// layers (the sky's convention, `sky_cube_reads_the_face_the_view_looks_at`).
fn upload_probe(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    p: &vcod_common::mapworld::ProbeCube,
) -> wgpu::TextureView {
    // A chain longer than the size allows fails validation: cut it.
    let levels = (p.faces.first().map_or(1, Vec::len) as u32).min(p.size.max(1).ilog2() + 1);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: p.size,
            height: p.size,
            depth_or_array_layers: 6,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
    });
    for (face, chain) in p.faces.iter().take(6).enumerate() {
        for (level, px) in chain.iter().take(levels as usize).enumerate() {
            let side = (p.size >> level).max(1);
            if px.len() != (4 * side * side) as usize {
                continue;
            }
            write_level(queue, &texture, level as u32, face as u32, px);
        }
    }
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}

/// A CoD4 water material's height map (cod4-world.md 9.8): its spectrum
/// run to the view's time as 1.7's `R_UploadWaterTexture` does, once per
/// distinct time.
pub(super) struct Cod4WaterSim {
    setup: vcod_common::water::WaterSetup,
    /// Its own image in the buckets, written in place.
    image: Handle,
    mips: u32,
    time: Option<f32>,
    scratch: vcod_common::water::WaterScratch,
    /// The record of the one material that reads it.
    material: u32,
    /// The world batches that draw it ([`Cod2World::place_waters`]).
    batches: Vec<u32>,
}

impl Cod4WaterSim {
    pub fn update(&mut self, queue: &wgpu::Queue, images: &image_buckets::ImageBuckets, time: f32) {
        if self.time == Some(time) {
            return;
        }
        self.time = Some(time);
        self.setup
            .levels_cod4_into(time, self.mips as usize, &mut self.scratch);
        let texture = images.texture(self.image);
        for (mip, bytes) in self.scratch.levels.iter().enumerate() {
            write_level(queue, texture, mip as u32, self.image.layer(), bytes);
        }
    }
}

/// A 1 x 1 stand-in for a map that does not load, with fixed image
/// `like`'s texels.
fn constant_image(like: Handle) -> Image {
    let px = match like {
        image_buckets::WHITE => [255, 255, 255, 255],
        image_buckets::FLAT_NORMAL => [128, 128, 128, 128],
        _ => [0, 0, 0, 0],
    };
    Image {
        width: 1,
        height: 1,
        data: ImageData::Rgba8(px.to_vec()),
    }
}

/// The lit pipeline: the world vertex in buffer 0, [`tangent_stream`] in
/// buffer 1, depth LessEqual, wound as the map's triangles.
pub(super) fn make_lit_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    target: (wgpu::TextureFormat, u32),
    blend: Option<wgpu::BlendState>,
    depth_write: bool,
    two_sided: bool,
    (fs_entry, path): (&str, Option<LitPath>),
    bias: wgpu::DepthBiasState,
) -> wgpu::RenderPipeline {
    lit_pipeline(
        device,
        module,
        layout,
        target,
        blend,
        (depth_write, wgpu::CompareFunction::LessEqual),
        two_sided,
        Some((fs_entry, path)),
        bias,
        &[],
    )
}

/// `make` over `jobs`, in order, on eight threads
/// ([`super::par_build_on`]): a driver that compiles on the calling
/// thread (lavapipe) takes 10 to 20 ms a lit pipeline.
fn par_compile<T: Sync>(
    jobs: &[T],
    make: impl Fn(&T) -> wgpu::RenderPipeline + Sync,
) -> Vec<wgpu::RenderPipeline> {
    super::par_build_on(8, jobs.len(), |i| make(&jobs[i]))
}

/// The lit pipeline `made` asks for.
fn build_made(
    device: &wgpu::Device,
    LitBase {
        target,
        module,
        layout,
    }: &LitBase,
    made: MadeKey,
) -> wgpu::RenderPipeline {
    make_lit_pipeline(
        device,
        module,
        layout,
        *target,
        made.blend,
        made.depth_write,
        made.two_sided,
        (made.fs.0.name(), made.fs.1),
        made.offset.map_or_else(Default::default, depth_bias),
    )
}

/// `fs` `None` writes the prepass depth, else colour draws under EQUAL and
/// writes no depth. `vs_main`'s position is `@invariant` and reads no pipeline
/// constant, so the depths match bit for bit.
fn make_prepass_pipeline(
    device: &wgpu::Device,
    LitBase {
        target,
        module,
        layout,
    }: &LitBase,
    two_sided: bool,
    fs: Option<FsKey>,
) -> wgpu::RenderPipeline {
    let fs_entry = fs.map(|(e, p)| (e.name(), p));
    let depth = match fs_entry {
        None => (true, wgpu::CompareFunction::LessEqual),
        Some(_) => (false, wgpu::CompareFunction::Equal),
    };
    lit_pipeline(
        device,
        module,
        layout,
        *target,
        None,
        depth,
        two_sided,
        fs_entry,
        Default::default(),
        &[],
    )
}

/// The point lights over an opaque draw go under EQUAL on the depth it left.
fn make_points_pipeline(
    device: &wgpu::Device,
    LitBase {
        target,
        module,
        layout,
    }: &LitBase,
    key: PointsKey,
) -> wgpu::RenderPipeline {
    let (two_sided, offset, blended) = match key {
        PointsKey::Cod2 { two_sided } => (two_sided, None, false),
        PointsKey::Cod4 {
            two_sided,
            offset,
            blended,
        } => (two_sided, offset, blended),
    };
    let depth = match blended {
        true => wgpu::CompareFunction::LessEqual,
        false => wgpu::CompareFunction::Equal,
    };
    let constants = [("POINTS_BLENDED", f64::from(u8::from(blended)))];
    let (entry, blend, extra) = match key {
        PointsKey::Cod2 { .. } => ("fs_points", ADD_COLOUR, &[][..]),
        PointsKey::Cod4 { .. } => ("fs_cod4_points", COD4_POINTS_BLEND, &constants[..]),
    };
    lit_pipeline(
        device,
        module,
        layout,
        *target,
        Some(blend),
        (false, depth),
        two_sided,
        Some((entry, None)),
        offset.map_or_else(Default::default, depth_bias),
        extra,
    )
}

/// 1.7's `clear_alpha_stencil` (cod4-world.md 3.7).
fn make_clear_alpha(device: &wgpu::Device, base: &LitBase) -> wgpu::RenderPipeline {
    let (format, samples) = base.target;
    let target = wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::ALPHA,
    };
    gpu_util::Fullscreen {
        depth: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        samples,
        ..gpu_util::Fullscreen::new(
            Some("clear alpha"),
            Some(&base.layout),
            &base.module,
            "vs_clear_alpha",
            "fs_clear_alpha",
            target,
        )
    }
    .build(device)
}

/// The prepass's pipeline on a CoD4 frame a feather reads: depth, and
/// `fs_floatz`'s view depth into the R32F `floatZ` target, under `atest` the
/// alpha test first.
fn make_floatz_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    samples: u32,
    two_sided: bool,
    atest: bool,
) -> wgpu::RenderPipeline {
    lit_pipeline(
        device,
        module,
        layout,
        (crate::soft_particles::LINZ_FORMAT, samples),
        None,
        (true, wgpu::CompareFunction::LessEqual),
        two_sided,
        Some(("fs_floatz", None)),
        Default::default(),
        &[
            ("FLOATZ_ATEST", f64::from(u8::from(atest))),
            ("FLOATZ_NEAR", f64::from(crate::camera::Z_NEAR)),
            ("FLOATZ_FAR", f64::from(crate::camera::Z_FAR)),
        ],
    )
}

fn lit_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    (format, samples): (wgpu::TextureFormat, u32),
    blend: Option<wgpu::BlendState>,
    (depth_write, depth_compare): (bool, wgpu::CompareFunction),
    two_sided: bool,
    fs_entry: Option<(&str, Option<LitPath>)>,
    bias: wgpu::DepthBiasState,
    extra: &[(&str, f64)],
) -> wgpu::RenderPipeline {
    let mut constants: Vec<(&str, f64)> = fs_entry
        .and_then(|(_, p)| p)
        .map(LitPath::constants)
        .map_or_else(Vec::new, |c| c.to_vec());
    constants.extend_from_slice(extra);
    let targets = [Some(wgpu::ColorTargetState {
        format,
        blend,
        write_mask: wgpu::ColorWrites::ALL,
    })];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(match fs_entry {
            Some(("fs_floatz", _)) => "cod2 lit floatZ prepass",
            Some(_) => "cod2 lit pipeline",
            None => "cod2 lit depth prepass",
        }),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[
                Some(gpu_util::world_vertex_layout(&gpu_util::WORLD_VERTEX_ATTRS)),
                Some(gpu_util::tangent_layout()),
            ],
        },
        fragment: fs_entry.map(|(entry, _)| wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &constants,
                ..Default::default()
            },
            targets: &targets,
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Cw,
            cull_mode: if two_sided {
                None
            } else {
                Some(wgpu::Face::Back)
            },
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(depth_compare),
            stencil: Default::default(),
            bias,
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

/// `D3DCUBEMAP_FACES` order is wgpu's layer order. Every level of a
/// block-compressed cube; a bitmap one's top level and each face's smaller `levels`.
pub(super) fn upload_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    faces: &[Image],
    levels: &[Vec<Vec<u8>>],
) -> Option<wgpu::TextureView> {
    let levels_of = |face: usize| levels.get(face).map_or(&[][..], Vec::as_slice);
    let shape = super::image_shape(faces.first()?, levels_of(0));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: shape.width,
            height: shape.height,
            depth_or_array_layers: 6,
        },
        mip_level_count: shape.mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: shape.format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
    });
    for (layer, face) in faces.iter().enumerate() {
        super::write_image(queue, &texture, layer as u32, face, levels_of(layer));
    }
    Some(texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    }))
}

/// The six faces of the cube `.iwi` at `path`; `None` (warned) when it is
/// missing, not a cube, or not square.
pub fn load_cube_faces(fs: &dyn AssetSource, path: &str) -> Option<Vec<Image>> {
    let Some(bytes) = fs.read(path) else {
        log::warn!("cod2 sky {path}: not found");
        return None;
    };
    let mut iwi = vcod_common::iwi::Iwi::parse_any(&bytes)
        .inspect_err(|e| log::warn!("cod2 sky {path}: {e:#}"))
        .ok()?;
    if !iwi.header.is_cube() || iwi.header.width != iwi.header.height {
        log::warn!("cod2 sky {path}: not a square cube map");
        return None;
    }
    Some((0..6).map(|f| iwi.take_face(f)).collect())
}

/// The farbox geometry with every side bound to the one cube. `None` when the
/// cube does not load (the sky then draws nothing).
pub(super) fn build_sky_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: (wgpu::TextureFormat, u32),
    fs: &dyn AssetSource,
    camera_layout: &wgpu::BindGroupLayout,
    path: &str,
) -> Option<SkyBox> {
    let faces = load_cube_faces(fs, path)?;
    let view = upload_cube(device, queue, path, &faces, &[])?;
    let size = sky::box_size(Z_FAR, Z_NEAR);
    let mut verts: Vec<sky::SkyBoxVert> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut sides = [(0u32, 0u32); 6];
    for (axis, side_slot) in sides.iter_mut().enumerate() {
        let side = sky::box_side(axis, size);
        let first = indices.len() as u32;
        indices.extend(side.indices.iter().map(|&i| i + verts.len() as u32));
        *side_slot = (first, indices.len() as u32);
        verts.extend(side.verts);
    }
    let vertex_buf = gpu_util::buffer_init(
        device,
        queue,
        &wgpu::util::BufferInitDescriptor {
            label: Some("cod2 sky vertices"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        },
    );
    let index_buf = gpu_util::buffer_init(
        device,
        queue,
        &wgpu::util::BufferInitDescriptor {
            label: Some("cod2 sky indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        },
    );
    let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("cod2 sky cube layout"),
        entries: &[gpu_util::texture_float(0, wgpu::TextureViewDimension::Cube)],
    });
    let cube_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cod2 sky cube"),
        layout: &tex_layout,
        entries: &gpu_util::entries([wgpu::BindingResource::TextureView(&view)]),
    });
    let pipeline = make_sky_pipeline(device, target, camera_layout, &tex_layout);
    Some(SkyBox {
        pipeline,
        vertex_buf,
        index_buf,
        side_bgs: vec![cube_bg; 6],
        sides,
        cube: Some(view),
    })
}

/// The sky pipeline: drawn first, depth Always without a write, uncull'd,
/// as the CoD1 farbox draws (`build_sky_box`).
fn make_sky_pipeline(
    device: &wgpu::Device,
    (format, samples): (wgpu::TextureFormat, u32),
    camera_layout: &wgpu::BindGroupLayout,
    tex_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sky_cube.wgsl"),
        source: wgpu::ShaderSource::Wgsl(SKY_CUBE_WGSL.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("cod2 sky pipeline layout"),
        bind_group_layouts: &[Some(camera_layout), Some(tex_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cod2 sky pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<sky::SkyBoxVert>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Cw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
pub(super) mod tests;
