//! Static-model (`misc_model`) vertex lighting, retail's load-time path:
//! each model's centre samples lump 32's light-visibility grid for the
//! lights of its BSP leaf, the eight strongest survive, and every vertex is
//! lit from them with its own normal. Facts and addresses:
//! docs/research/cod11-light-grid-and-leaf-lights.md.

use crate::bsp;
use crate::clipmap::SURF_SKY;
use crate::contents::CONTENTS_SKY;
use crate::fguard;

use crate::collision::{CollisionWorld, StaticModels};
use crate::mapworld;
use crate::mapworld::MapWorld;
use crate::patch::{Arith, TraceBuild};
use glam::Vec3;
use std::sync::Arc;

/// One overbright bit, retail's full-screen default: light colours load
/// pre-halved and the display doubles them back. The renderer rescales to
/// the current `identityLight` (windowed 1).
const IDENTITY_LIGHT: f32 = 0.5;
/// `1 << r_overBrightBits`, the intensity scale the light sort uses.
const OVERBRIGHT_SCALE: f32 = 2.0;
/// `r_diffuseSunSteps` default: a 3x3 fan of sky rays per grid point.
const SUN_STEPS: usize = 3;
/// `r_maxEntLights` default, also GL's light count.
const MAX_ENT_LIGHTS: usize = 8;
/// `r_minEntLightIntensity` default.
const MIN_ENT_LIGHT_INTENSITY: f32 = 0.02;
const LUMA: Vec3 = Vec3::new(0.299, 0.587, 0.114);
/// The mask every light-visibility trace runs with.
const VIS_MASK: u32 = 0x2001;
/// Mask bit set when any sky ray of the sample got out.
const SKY_BIT: u16 = 0x8000;
/// Retail drops a map whose leaf lists more (0x4db52d).
const MAX_LEAF_LIGHTS: usize = 15;
/// Grid cells are 32 x 32 x 64 units from this corner.
const GRID_ORIGIN: f64 = -131072.0;
const BUCKETS: usize = 0x2000;
const SLOTS: usize = 32;
/// Lump 32 is exactly this long or ignored.
const VIS_LUMP_LEN: usize = 0x30_0000;
/// Kind of the two synthetic sky lights.
const KIND_SKY: u32 = 8;
/// Spot cutoff meaning "no cone".
const NO_CONE: f32 = 180.0;

/// The runtime light record retail builds from a lump-30 entry
/// (0x88 bytes, `R_LoadLights` 0x4db620), only the fields lighting reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub kind: u32,
    /// Luminance; negative only for the sky's under-light.
    pub intensity: f32,
    pub ambient: Vec3,
    pub diffuse: Vec3,
    /// Position, or for a directional light the unit vector towards it.
    pub origin: Vec3,
    pub directional: bool,
    pub spot_dir: Vec3,
    /// Constant, linear, quadratic: `1 / (c + l d + q d^2)`.
    pub atten: [f32; 3],
    pub spot_exponent: f32,
    /// Degrees; [`NO_CONE`] is a point light.
    pub spot_cutoff: f32,
}

impl Light {
    /// Decodes one lump-30 record. `sun_diffuse` is the worldspawn-derived
    /// colour the sun (kind 1) takes instead of its own.
    fn from_words(w: &[u32; 18], sun_diffuse: Vec3) -> Light {
        let f = |i: usize| f32::from_bits(w[i]);
        let v = |i: usize| Vec3::new(f(i), f(i + 1), f(i + 2));
        let c = v(1) * IDENTITY_LIGHT;
        let mut l = Light {
            kind: w[0],
            intensity: c.dot(LUMA),
            ambient: c * 0.1,
            diffuse: c * 0.8,
            origin: v(4),
            directional: false,
            spot_dir: Vec3::ZERO,
            atten: [0.0; 3],
            spot_exponent: 0.0,
            spot_cutoff: NO_CONE,
        };
        let cone = |cos: f32| fguard::clamp(cos, -1.0, 1.0).acos().to_degrees();
        match l.kind {
            1 => {
                l.ambient = Vec3::ZERO;
                l.diffuse = sun_diffuse;
                l.intensity = sun_diffuse.dot(LUMA);
                l.origin = v(7);
                l.directional = true;
                l.atten[0] = 1.0;
            }
            2 => l.atten[2] = 1.0,
            3 => l.atten[1] = f(10),
            4 => l.atten = [f(11), 0.0, f(10)],
            5 => {
                l.atten[2] = 1.0;
                l.spot_dir = -v(7);
                l.spot_cutoff = cone(f(10));
                l.spot_exponent = w[11] as i32 as f32;
            }
            7 => {
                l.atten = [f(11), 0.0, f(10)];
                l.spot_dir = -v(7);
                l.spot_cutoff = cone(f(12));
                l.spot_exponent = w[13] as i32 as f32;
            }
            _ => {}
        }
        l
    }

    /// Sort key before the weight: intensity over attenuation at `p`
    /// (0x4b5e30).
    fn intensity_at(&self, p: Vec3) -> f32 {
        let i = self.intensity * OVERBRIGHT_SCALE;
        if self.directional {
            return i;
        }
        let [c, lin, quad] = self.atten;
        let mut denom = c;
        if lin != 0.0 || quad != 0.0 {
            let d2 = (self.origin - p).length_squared();
            denom = d2 * quad + c;
            if lin != 0.0 {
                return i / (d2.sqrt() * lin + denom);
            }
        }
        i / denom
    }

    /// Whether no model that reads grid point `point` picks this light, seen or not: it is under
    /// `r_minEntLightIntensity` everywhere in the cells round the point.
    fn too_dim(&self, point: Vec3) -> bool {
        // a cell and the unit that `grid_axis` rounds by
        const REACH: Vec3 = Vec3::new(33.0, 33.0, 65.0);
        let near = point + (self.origin - point).clamp(-REACH, REACH);
        !self.directional
            // under 0 it sorts first at any distance (`StaticLighting::select`)
            && self.intensity >= 0.0
            && self.atten.iter().all(|&a| a >= 0.0)
            && self.intensity_at(near) < MIN_ENT_LIGHT_INTENSITY
    }

    /// A scene light as `RE_AddLightToScene` (0x4e9b00) records it: kind 2,
    /// `intensity^2 / 32` as its key intensity, no ambient, falloff
    /// `1 / (0.001 + d^2)`.
    pub fn dynamic(origin: Vec3, color: Vec3, intensity: f32) -> Light {
        let i = intensity * intensity / 32.0;
        Light {
            kind: 2,
            intensity: i,
            ambient: Vec3::ZERO,
            diffuse: color * (IDENTITY_LIGHT * i),
            origin,
            directional: false,
            spot_dir: Vec3::ZERO,
            atten: [0.001, 0.0, 1.0],
            spot_exponent: 0.0,
            spot_cutoff: NO_CONE,
        }
    }

    fn sky(ambient: f32, diffuse: f32, up: f32, sky: Vec3, intensity: f32) -> Light {
        Light {
            kind: KIND_SKY,
            intensity,
            ambient: sky * ambient,
            diffuse: sky * diffuse,
            origin: Vec3::new(0.0, 0.0, up),
            directional: true,
            spot_dir: Vec3::ZERO,
            atten: [0.0; 3],
            spot_exponent: 0.0,
            spot_cutoff: NO_CONE,
        }
    }
}

/// The worldspawn's lighting keys, scaled as `LoadMap`'s entity pass
/// (0x4dbf50) leaves them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct WorldLight {
    ambient: Vec3,
    /// The sun light's diffuse colour.
    sun_diffuse: Vec3,
    /// The sky's share, lit through the sky lights.
    sky: Vec3,
    sky_luma: f32,
}

impl WorldLight {
    fn parse(entities: &str) -> WorldLight {
        let world = bsp::entity_blocks(entities).next();
        let get = |k: &str| world.as_ref().and_then(|e| e.get(k));
        let float = |k: &str, d: f32| {
            get(k)
                .and_then(|s| crate::text::float_prefix(s.trim()))
                .unwrap_or(d)
        };
        let colour = |k: &str| {
            let (c, max) = bsp::color_normalize(get(k).and_then(bsp::parse_vec3)?);
            Some((Vec3::from_array(c), max))
        };
        let mut ambient = float("ambient", 0.0);
        if ambient > 2.0 {
            // the old 0-255 scale, which retail warns about and rescales
            ambient *= 4.0 / 255.0;
        }
        let (ambient_color, ambient_max) = colour("_color").unwrap_or_default();
        let fraction = float("diffuseFraction", 0.5);
        let sun_color = colour("suncolor").unwrap_or_default().0;
        let sky_color = colour("sundiffusecolor").map_or(sun_color, |c| c.0);
        let sunlight = float("sunlight", 1.0);
        let t = (sunlight - ambient) * IDENTITY_LIGHT;
        let sky = sky_color * (t * fraction);
        WorldLight {
            ambient: if ambient != 0.0 && ambient_max != 0.0 {
                ambient_color * (ambient * IDENTITY_LIGHT)
            } else {
                Vec3::ZERO
            },
            sun_diffuse: sun_color * ((1.0 - fraction) * t),
            sky,
            sky_luma: sky.dot(LUMA),
        }
    }
}

/// One light-visibility cache slot. `state` 0 is empty, 1 a sample, 2 a point inside solid,
/// [`UNTRACED`]; `sun` is twice the sky rays that got out; `mask` has bit `i` for the leaf's `i`th
/// light.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VisSlot {
    pub key: u32,
    pub state: u8,
    pub sun: u8,
    pub mask: u16,
}

/// An open point whose rays no pick has read yet. Not a state of retail's, which traces at once:
/// the rays read the point and its cluster's lights alone, so they give the same later.
const UNTRACED: u8 = 3;

/// Retail's hash table of grid samples (0x00ca28d0): 8192 buckets of 32
/// slots, seeded from lump 32 and filled by tracing on a miss.
pub struct VisCache {
    slots: Vec<VisSlot>,
}

/// Bit-reverses each byte, keeping byte order (0x4b4de0).
fn reverse_bytes(v: u32) -> u32 {
    u32::from_le_bytes(v.to_le_bytes().map(u8::reverse_bits))
}

impl VisCache {
    /// Lump 32 holds 262144 12-byte slots: key, state, the sun byte for
    /// one to five sky steps, a pad byte, mask. Any other length loads
    /// nothing, as retail's 0x4b7c00 does.
    pub fn from_lump(raw: &[u8]) -> VisCache {
        let mut slots = vec![VisSlot::default(); BUCKETS * SLOTS];
        if raw.len() == VIS_LUMP_LEN {
            for (slot, r) in slots.iter_mut().zip(raw.as_chunks::<12>().0) {
                *slot = VisSlot {
                    key: u32::from_le_bytes([r[0], r[1], r[2], r[3]]),
                    state: r[4],
                    sun: r[4 + SUN_STEPS],
                    mask: u16::from_le_bytes([r[10], r[11]]),
                };
            }
        }
        VisCache { slots }
    }

    pub fn bucket(x: i32, y: i32, z: i32) -> usize {
        let h = reverse_bytes(z as u32)
            .wrapping_add((y as u32).wrapping_mul(0xc41))
            .wrapping_sub((x as u32).wrapping_mul(0xc3d));
        (h & 0x1fff) as usize
    }

    /// The key holds x's low 10 bits, y's low 10 and the cluster's low 12;
    /// z only picks the bucket.
    pub fn key(x: i32, y: i32, cluster: i32) -> u32 {
        ((((x as u32) & 0x3ff) | ((y as u32) << 10)) << 12) | ((cluster as u32) & 0xfff)
    }

    /// The slot for a grid point, filling a missing one from `fill`
    /// (0x4b5420). A full bucket drops its last slot and takes the new
    /// one first.
    fn lookup(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        cluster: i32,
        fill: impl FnOnce() -> VisSlot,
    ) -> &mut VisSlot {
        let key = Self::key(x, y, cluster);
        let base = Self::bucket(x, y, z) * SLOTS;
        let bucket = &mut self.slots[base..base + SLOTS];
        let at = match bucket.iter().position(|s| s.state == 0 || s.key == key) {
            Some(i) if bucket[i].state != 0 => return &mut bucket[i],
            Some(i) => i,
            None => {
                bucket.copy_within(0..SLOTS - 1, 1);
                0
            }
        };
        bucket[at] = VisSlot { key, ..fill() };
        &mut bucket[at]
    }
}

/// Grid cell and the fraction past it along one axis: `shift` 5 (cells of 32)
/// for x and y, 6 (64) for z. The cell is `fistp(v - 0.5) >> shift`, so an exact
/// odd integer rounds down one.
pub fn grid_axis(v: f32, shift: u32) -> (i32, f32) {
    let off = v as f64 - GRID_ORIGIN;
    let cell = ((off - 0.5).round_ties_even() as i32) >> shift;
    let frac = (off / f64::from(1u32 << shift) - f64::from(cell)) as f32;
    (cell, frac)
}

/// A grid point's world position, where a missing sample traces from.
fn grid_point([x, y, z]: [i32; 3]) -> Vec3 {
    Vec3::new(
        ((x - 0x1000) * 32) as f32,
        ((y - 0x1000) * 32) as f32,
        ((z - 0x800) * 64) as f32,
    )
}

/// The lights one static model keeps, with their weights, and the sky
/// scale its vertices add to the ambient (zero once the sky became
/// lights).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelLights {
    pub lights: Vec<(Light, f32)>,
    pub sky: f32,
}

/// What GL lighting draws an entity model with (0x4d64e0): the light
/// model's ambient and up to eight weighted lights.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntityLights {
    pub ambient: Vec3,
    pub lights: Vec<(Light, f32)>,
}

/// A scene light (an fx `Light`) for the entity pick: position, colour,
/// intensity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneLight {
    pub origin: Vec3,
    pub color: Vec3,
    pub intensity: f32,
}

/// What a leaf contributes: its light ids and whether it sees the sky
/// (its list opened with a negative index).
fn leaf_lights(bsp: &LeafTree, leaf: usize) -> (Vec<usize>, bool) {
    let Some(&(first, count)) = bsp.leaf_lights.get(leaf) else {
        return (Vec::new(), false);
    };
    let (mut first, mut count) = (first as usize, count as usize);
    let mut sky = false;
    if count != 0 && bsp.light_indices.get(first).is_some_and(|&i| i < 0) {
        first += 1;
        count -= 1;
        sky = true;
    }
    let ids = bsp
        .light_indices
        .get(first..first + count)
        .unwrap_or(&[])
        .iter()
        .take(MAX_LEAF_LIGHTS)
        .map(|&i| i as u16 as usize)
        .collect();
    (ids, sky)
}

/// The BSP tree and leaf light lists, copied out of the map so the
/// lighting outlives the parse.
struct LeafTree {
    planes: Vec<mapworld::Plane>,
    nodes: Vec<mapworld::Node>,
    leafs: Vec<mapworld::Leaf>,
    light_indices: Vec<i16>,
    leaf_lights: Vec<(u32, u32)>,
}

impl LeafTree {
    fn of(bsp: &MapWorld) -> LeafTree {
        LeafTree {
            planes: bsp.planes.clone(),
            nodes: bsp.nodes.clone(),
            leafs: bsp.leafs.clone(),
            light_indices: bsp.light_indices.clone(),
            leaf_lights: bsp.leaf_lights.clone(),
        }
    }
}

/// The leaf `p` falls in, walking from node 0; a point on a plane takes
/// the back child (0x50b390).
fn leaf_index(bsp: &LeafTree, p: Vec3) -> Option<usize> {
    let mut i: i32 = 0;
    for _ in 0..=bsp.nodes.len() {
        if i < 0 {
            return Some((-(i + 1)) as usize);
        }
        let n = bsp.nodes.get(i as usize)?;
        let pl = bsp.planes.get(n.plane as usize)?;
        let d = p.dot(Vec3::from_array(pl.normal)) - pl.dist;
        i = n.children[if d > 0.0 { 0 } else { 1 }];
    }
    None
}

/// The map's sun ([`StaticLighting::sun`]). The three luminances are in
/// the same units, so their ratios are the sun's share of a sunlit point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sun {
    /// Unit vector towards the sun.
    pub dir: Vec3,
    /// The sun light's diffuse.
    pub sun: f32,
    /// The sky's share (`diffuseFraction`).
    pub sky: f32,
    pub ambient: f32,
}

impl Sun {
    fn of(l: &Light, world: &WorldLight) -> Option<Sun> {
        let sun = l.diffuse.dot(LUMA);
        (sun > 0.0 && l.origin.length_squared() > 0.0).then(|| Sun {
            dir: l.origin.normalize(),
            sun,
            sky: world.sky_luma,
            ambient: world.ambient.dot(LUMA),
        })
    }
}

/// The map's lightmaps on flat, upward lit ground, split by whether a ray
/// to the sun gets out ([`sun_keep`]): median luminances in 0..1 of the
/// stored bytes and the sample counts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SunKeep {
    pub lit: f32,
    pub shadowed: f32,
    pub lit_n: usize,
    pub shadowed_n: usize,
}

impl SunKeep {
    /// The part of a sunlit texel's light that a sun shadow leaves.
    pub fn keep(&self) -> f32 {
        self.shadowed / self.lit
    }
}

/// Points for [`sun_keep`]: the centroids of up to `max` lightmapped
/// triangles facing within 18 degrees of straight up, each with the
/// luminance of the nearest lightmap texel.
pub fn sun_keep_samples(bsp: &MapWorld, max: usize) -> Vec<(Vec3, f32)> {
    const SIDE: usize = mapworld::LIGHTMAP_SIZE;
    let mut tris = Vec::new();
    for soup in &bsp.soups {
        if soup.lightmap == mapworld::NO_LIGHTMAP
            || usize::from(soup.lightmap) >= bsp.lightmaps.len()
        {
            continue;
        }
        let first = soup.first_index as usize;
        let idx = &bsp.indices[first..first + usize::from(soup.index_count)];
        for t in idx.as_chunks::<3>().0 {
            let v = t.map(|i| &bsp.verts[soup.first_vertex as usize + usize::from(i)]);
            let p = v.map(|v| Vec3::from(v.pos));
            // front faces wind clockwise seen from the normal side
            let n = (p[2] - p[0]).cross(p[1] - p[0]);
            if n.length_squared() > 0.0 && n.normalize().z > 0.95 {
                tris.push((soup.lightmap, v));
            }
        }
    }
    let step = tris.len().div_ceil(max).max(1);
    tris.iter()
        .step_by(step)
        .map(|(page, v)| {
            let p = (Vec3::from(v[0].pos) + Vec3::from(v[1].pos) + Vec3::from(v[2].pos)) / 3.0;
            let uv = (glam::Vec2::from(v[0].lm_uv)
                + glam::Vec2::from(v[1].lm_uv)
                + glam::Vec2::from(v[2].lm_uv))
                / 3.0;
            let tx = ((uv.x * SIDE as f32) as usize).min(SIDE - 1);
            let ty = ((uv.y * SIDE as f32) as usize).min(SIDE - 1);
            let at = (ty * SIDE + tx) * 3;
            let texel = &bsp.lightmaps[usize::from(*page)][at..at + 3];
            let luma = Vec3::new(texel[0] as f32, texel[1] as f32, texel[2] as f32).dot(LUMA);
            (p, luma / 255.0)
        })
        .collect()
}

/// Measures [`SunKeep`] over `samples`: a point that sees the sky straight up is lit or shadowed by
/// a point trace towards `sun` through `world`, out to `reach`. `None` with under 16 samples on
/// either side.
pub fn sun_keep(
    samples: &[(Vec3, f32)],
    sun: Vec3,
    world: &CollisionWorld,
    statics: bool,
    reach: f32,
) -> Option<SunKeep> {
    let (lit, shadowed) = split_by_sun(samples, sun, world, statics, reach);
    let luma = |v: Vec<(Vec3, f32)>| v.into_iter().map(|(_, l)| l).collect();
    SunKeep::of(luma(lit), luma(shadowed))
}

/// The outdoor `samples` of [`sun_keep`], split into those the sun reaches
/// and the rest.
#[allow(clippy::type_complexity)]
fn split_by_sun(
    samples: &[(Vec3, f32)],
    sun: Vec3,
    world: &CollisionWorld,
    statics: bool,
    reach: f32,
) -> (Vec<(Vec3, f32)>, Vec<(Vec3, f32)>) {
    let (mut lit, mut shadowed) = (Vec::new(), Vec::new());
    for &(p, luma) in samples {
        let start = p + Vec3::Z;
        let sees = |dir: Vec3| {
            let t = world.point_trace(start, start + dir * reach, VIS_MASK, statics);
            !t.startsolid && (t.fraction >= 1.0 || t.surface_flags & SURF_SKY != 0)
        };
        // outdoors only: indoor floors miss the sky light as well
        if !sees(Vec3::Z) {
            continue;
        }
        if sees(sun) {
            lit.push((p, luma));
        } else {
            shadowed.push((p, luma));
        }
    }
    (lit, shadowed)
}

impl SunKeep {
    /// The medians of two sets of luminances; `None` with under 16 on
    /// either side.
    fn of(mut lit: Vec<f32>, mut shadowed: Vec<f32>) -> Option<SunKeep> {
        if lit.len() < 16 || shadowed.len() < 16 {
            return None;
        }
        let median = |v: &mut Vec<f32>| {
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        };
        Some(SunKeep {
            lit: median(&mut lit),
            shadowed: median(&mut shadowed),
            lit_n: lit.len(),
            shadowed_n: shadowed.len(),
        })
    }
}

/// [`SunKeep`] over the whole map and per square of [`RegionKeep::CELL`]
/// units: the part of its light a sunlit texel keeps in a sun shadow,
/// which follows how much sky and other light reach the ground there.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionKeep {
    pub whole: SunKeep,
    /// The cell index of the grid's first cell, along x and y.
    pub origin: (i32, i32),
    pub size: (usize, usize),
    /// Row by row from `origin`; `None` where a cell has under
    /// [`RegionKeep::MIN_SAMPLES`] on either side.
    pub keeps: Vec<Option<f32>>,
}

impl RegionKeep {
    pub const CELL: f32 = 1024.0;
    /// Fewer samples a side leave a cell's keep mostly noise: two halves
    /// of a cell's samples disagree by about as much as cells do.
    pub const MIN_SAMPLES: usize = 32;
    /// Cells a side past which the grid is left empty: a whole +/-65536
    /// world spans 128.
    const MAX_SIDE: u64 = 256;

    /// The cell of `p`, in the grid's own index.
    fn cell(p: Vec3) -> (i32, i32) {
        (
            (p.x / Self::CELL).floor() as i32,
            (p.y / Self::CELL).floor() as i32,
        )
    }

    /// The keep of cell `c` (grid index, see [`RegionKeep::CELL`]), if known.
    pub fn at(&self, c: (i32, i32)) -> Option<f32> {
        let (x, y) = (c.0 - self.origin.0, c.1 - self.origin.1);
        if x < 0 || y < 0 || x as usize >= self.size.0 || y as usize >= self.size.1 {
            return None;
        }
        self.keeps[y as usize * self.size.0 + x as usize]
    }

    /// The whole map's keep from `lit` and `shadowed` ([`split_by_sun`]),
    /// and each cell's over the cells either reaches.
    fn of(lit: &[(Vec3, f32)], shadowed: &[(Vec3, f32)]) -> Option<RegionKeep> {
        let luma = |v: &[(Vec3, f32)]| v.iter().map(|s| s.1).collect::<Vec<_>>();
        let whole = SunKeep::of(luma(lit), luma(shadowed))?;
        let (mut lo, mut hi) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
        for &(p, _) in lit.iter().chain(shadowed) {
            let c = Self::cell(p);
            lo = (lo.0.min(c.0), lo.1.min(c.1));
            hi = (hi.0.max(c.0), hi.1.max(c.1));
        }
        let span = |lo: i32, hi: i32| (i64::from(hi) - i64::from(lo) + 1) as u64;
        if span(lo.0, hi.0) > Self::MAX_SIDE || span(lo.1, hi.1) > Self::MAX_SIDE {
            return Some(RegionKeep {
                whole,
                origin: lo,
                size: (0, 0),
                keeps: Vec::new(),
            });
        }
        let size = ((hi.0 - lo.0 + 1) as usize, (hi.1 - lo.1 + 1) as usize);
        let mut sides = vec![(Vec::new(), Vec::new()); size.0 * size.1];
        let at = |p: Vec3| {
            let c = Self::cell(p);
            (c.1 - lo.1) as usize * size.0 + (c.0 - lo.0) as usize
        };
        for &(p, l) in lit {
            sides[at(p)].0.push(l);
        }
        for &(p, l) in shadowed {
            sides[at(p)].1.push(l);
        }
        let keeps = sides
            .into_iter()
            .map(|(l, s)| {
                let enough = l.len().min(s.len()) >= Self::MIN_SAMPLES;
                SunKeep::of(l, s).filter(|_| enough).map(|k| k.keep())
            })
            .collect();
        Some(RegionKeep {
            whole,
            origin: lo,
            size,
            keeps,
        })
    }
}

/// [`RegionKeep`] over `samples`, as [`sun_keep`] splits them.
pub fn sun_keep_regions(
    samples: &[(Vec3, f32)],
    sun: Vec3,
    world: &CollisionWorld,
    statics: bool,
    reach: f32,
) -> Option<RegionKeep> {
    let (lit, shadowed) = split_by_sun(samples, sun, world, statics, reach);
    RegionKeep::of(&lit, &shadowed)
}

/// How far a trace must run to leave `bsp`'s world: its bounds' diagonal.
pub fn world_reach(bsp: &MapWorld) -> f32 {
    bsp.models.first().map_or(32768.0, |m| {
        (Vec3::from(m.maxs) - Vec3::from(m.mins)).length() + 64.0
    })
}

/// Everything model lighting reads from a map, plus the cache it fills as
/// models are lit. Static models light through it once at load, entity
/// models every frame; both share the cache, as in retail.
pub struct StaticLighting {
    bsp: LeafTree,
    world: WorldLight,
    lights: Vec<Light>,
    /// The kind-1 light; the last one wins, as in the loader.
    sun: Option<usize>,
    cache: VisCache,
    /// What a cache miss traces through: world brushes only. `None` on a
    /// map without leaf lights, which never samples.
    collision: Option<Arc<CollisionWorld>>,
}

/// 1.1d's arithmetic at every install.
const LIGHT_BUILD: TraceBuild = TraceBuild::server(Arith::Kept);

impl StaticLighting {
    pub fn new(bsp: &MapWorld) -> Self {
        let world = Self::collision_for(bsp).expect("a map within its collision budget");
        Self::with_collision(bsp, world)
    }

    /// What [`Self::new`] traces through: `bsp`'s world brushes, on a map
    /// with leaf lights. A load builds it beside other work and hands it
    /// to [`Self::with_collision`].
    pub fn collision_for(bsp: &MapWorld) -> anyhow::Result<Option<Arc<CollisionWorld>>> {
        if bsp.light_indices.is_empty() {
            return Ok(None);
        }
        let world = CollisionWorld::try_with_statics(bsp, &StaticModels::loose(&[]), LIGHT_BUILD)?;
        Ok(Some(Arc::new(world)))
    }

    /// `collision` is [`Self::collision_for`]'s world.
    pub fn with_collision(bsp: &MapWorld, collision: Option<Arc<CollisionWorld>>) -> Self {
        let world = WorldLight::parse(&bsp.entities);
        let lights: Vec<Light> = bsp
            .lights
            .iter()
            .map(|w| Light::from_words(w, world.sun_diffuse))
            .collect();
        let sun = lights.iter().rposition(|l| l.kind == 1);
        StaticLighting {
            bsp: LeafTree::of(bsp),
            world,
            lights,
            sun,
            cache: VisCache::from_lump(&bsp.light_vis),
            collision,
        }
    }

    /// [`sun_keep_regions`] through the world's brushes, the trace the
    /// light cache uses, on a thread of its own. `None` without a sun or
    /// brushes.
    pub fn sun_keep_job(
        &self,
        samples: Vec<(Vec3, f32)>,
        reach: f32,
    ) -> Option<std::thread::JoinHandle<Option<RegionKeep>>> {
        let sun = self.sun()?.dir;
        let world = self.collision.clone()?;
        Some(std::thread::spawn(move || {
            crate::contain::job();
            sun_keep_regions(&samples, sun, &world, false, reach)
        }))
    }

    /// Without leaf light lists every vertex takes `identityLight`.
    pub fn lit(&self) -> bool {
        !self.bsp.light_indices.is_empty()
    }

    /// The sun as the loader leaves it: the kind-1 light's direction and
    /// the worldspawn's split of its light. `None` without a sun or with a
    /// black one.
    pub fn sun(&self) -> Option<Sun> {
        Sun::of(&self.lights[self.sun?], &self.world)
    }

    /// Samples the grid around a model's bounds centre (0x4b6210), then
    /// picks its lights (0x4b69f0).
    pub fn model_lights(&mut self, center: Vec3) -> ModelLights {
        let (ids, weights, sky) = self.sample(center);
        self.select(center, &ids, &weights, &[], sky)
    }

    /// A static model's lights while `near`, scene lights that reach it
    /// ([`reaches`]), stand around it: the pick again, the scene lights
    /// competing for the eight slots as an entity's do (0x5053c7).
    pub fn model_lights_near(&mut self, center: Vec3, near: &[SceneLight]) -> ModelLights {
        let near: Vec<Light> = near
            .iter()
            .map(|l| Light::dynamic(l.origin, l.color, l.intensity))
            .collect();
        let (ids, weights, sky) = self.sample(center);
        self.select(center, &ids, &weights, &near, sky)
    }

    /// An entity model's lights for this frame (0x4b7320 -> 0x4b7290): the grid sample at its
    /// lighting origin, then every scene light within twice its intensity competing for the eight
    /// slots. A map without leaf lights draws entities unlit at `identityLight`.
    pub fn entity_lights(&mut self, origin: Vec3, scene: &[SceneLight]) -> EntityLights {
        if !self.lit() {
            return EntityLights {
                ambient: Vec3::splat(IDENTITY_LIGHT),
                lights: Vec::new(),
            };
        }
        let near = scene_candidates(origin, scene);
        let (ids, weights, sky) = self.sample(origin);
        let m = self.select(origin, &ids, &weights, &near, sky);
        EntityLights {
            ambient: self.world.sky * m.sky + self.world.ambient,
            lights: m.lights,
        }
    }

    /// What a pick at `origin` leaves in the grid for later ones, for a model nobody sees: which
    /// points round it are open. Their rays wait for a pick that reads them.
    pub fn settle(&mut self, origin: Vec3) {
        let bsp = &self.bsp;
        let Some(leaf) = leaf_index(bsp, origin) else {
            return;
        };
        let (Some(world), Some(l), Some(&(_, lights))) = (
            &self.collision,
            bsp.leafs.get(leaf),
            bsp.leaf_lights.get(leaf),
        ) else {
            return;
        };
        if l.cluster < 0 || lights == 0 {
            return;
        }
        let low = [(origin.x, 5), (origin.y, 5), (origin.z, 6)].map(|(v, s)| grid_axis(v, s).0);
        for corner in 0..8 {
            let at = std::array::from_fn(|k| low[k] + (corner >> k & 1));
            settled(&mut self.cache, world, bsp, at, l.cluster, origin);
        }
    }

    fn sample(&mut self, center: Vec3) -> (Vec<usize>, Vec<f32>, f32) {
        let none = (Vec::new(), Vec::new(), 0.0);
        let Some(leaf) = leaf_index(&self.bsp, center) else {
            return none;
        };
        let Some(cluster) = self.bsp.leafs.get(leaf).map(|l| l.cluster) else {
            return none;
        };
        if cluster < 0 {
            return match self.sun {
                Some(s) => (vec![s], vec![1.0], 1.0),
                None => none,
            };
        }
        let (ids, sees_sky) = leaf_lights(&self.bsp, leaf);
        if ids.is_empty() && !sees_sky {
            return none;
        }
        let ids: Vec<usize> = ids.into_iter().filter(|&i| i < self.lights.len()).collect();
        let mut weights = vec![0.0f32; ids.len()];
        let (cx, fx) = grid_axis(center.x, 5);
        let (cy, fy) = grid_axis(center.y, 5);
        let (cz, fz) = grid_axis(center.z, 6);
        let (wx, wy, wz) = ([1.0 - fx, fx], [1.0 - fy, fy], [1.0 - fz, fz]);
        let sun_scale = 0.5 / (SUN_STEPS * SUN_STEPS) as f32;
        let (mut total, mut sky) = (0.0f32, 0.0f32);
        for corner in 0..8usize {
            let (bx, by, bz) = (corner & 1, (corner >> 1) & 1, (corner >> 2) & 1);
            let at = [cx + bx as i32, cy + by as i32, cz + bz as i32];
            let Some(world) = self.collision.as_ref() else {
                continue;
            };
            let slot = settled(&mut self.cache, world, &self.bsp, at, cluster, center);
            if slot.state == UNTRACED {
                trace_sample(world, grid_point(at), &ids, &self.lights, sees_sky, slot);
            }
            if slot.state != 1 {
                continue;
            }
            let w = wy[by] * wz[bz] * wx[bx];
            total += w;
            sky += f32::from(slot.sun) * w * sun_scale;
            for (i, weight) in weights.iter_mut().enumerate() {
                if slot.mask & (1 << i) != 0 {
                    *weight += w;
                }
            }
        }
        if total < 0.98 && total != 0.0 {
            let s = 1.0 / total;
            sky *= s;
            for (i, weight) in weights.iter_mut().enumerate() {
                if *weight != 0.0 {
                    *weight = if Some(ids[i]) == self.sun {
                        (1.0 - total) + *weight
                    } else {
                        *weight * s
                    };
                }
            }
        }
        if sees_sky && sky < 0.25 {
            sky = 0.25;
        }
        (ids, weights, sky)
    }

    /// `scene` lights join after the leaf's, weight 1, ahead of the sky's.
    fn select(
        &self,
        center: Vec3,
        ids: &[usize],
        weights: &[f32],
        scene: &[Light],
        sky: f32,
    ) -> ModelLights {
        let mut cands: Vec<(Light, f32)> = ids
            .iter()
            .zip(weights)
            .map(|(&i, &w)| (self.lights[i], w))
            .chain(scene.iter().map(|&l| (l, 1.0)))
            .collect();
        let mut sky_left = sky;
        let world = &self.world;
        if sky != 0.0 && world.sky_luma != 0.0 {
            // `r_diffuseSunQuality` 2: two sky lights (above, below) while a slot is left, else one
            if MAX_ENT_LIGHTS < cands.len() {
                cands.push((Light::sky(0.5, 0.5, 1.0, world.sky, world.sky_luma), sky));
            } else {
                cands.push((Light::sky(0.75, 0.25, 1.0, world.sky, world.sky_luma), sky));
                cands.push((
                    Light::sky(0.0, -0.25, -1.0, world.sky, world.sky_luma * -0.25),
                    sky,
                ));
            }
            sky_left = 0.0;
        }
        // strongest first; a new key goes ahead of an equal one
        let mut keys: Vec<f32> = Vec::with_capacity(cands.len());
        let mut order: Vec<usize> = Vec::with_capacity(MAX_ENT_LIGHTS);
        for (i, (l, w)) in cands.iter().enumerate() {
            keys.push(0.0);
            if *w == 0.0 {
                continue;
            }
            let key = if l.intensity < 0.0 {
                1e19
            } else {
                let mut k = l.intensity_at(center) * w;
                if l.kind == 1 || l.kind == KIND_SKY {
                    k += OVERBRIGHT_SCALE * world.sky_luma * sky_left;
                }
                if k < MIN_ENT_LIGHT_INTENSITY {
                    continue;
                }
                k
            };
            keys[i] = key;
            let at = order
                .iter()
                .position(|&o| keys[o] <= key)
                .unwrap_or(order.len());
            if at < MAX_ENT_LIGHTS {
                order.truncate(MAX_ENT_LIGHTS - 1);
                order.insert(at.min(order.len()), i);
            }
        }
        ModelLights {
            lights: order.iter().map(|&i| cands[i]).collect(),
            sky: sky_left,
        }
    }

    /// One vertex's colour (0x4e5210): `p` in world space, `n` unit.
    pub fn vertex_color(&self, m: &ModelLights, p: Vec3, n: Vec3, by: LitBy) -> [u8; 4] {
        if !self.lit() {
            let i = identity_byte();
            return [i, i, i, 255];
        }
        shade_vertex(&self.world, m, p, n, by)
    }
}

/// Whether scene light `l` reaches a model lit from `origin`: within twice
/// its intensity (0x4b69f0, 0x569080 being 4.0).
pub fn reaches(origin: Vec3, l: &SceneLight) -> bool {
    l.intensity > 0.0 && (origin - l.origin).length_squared() <= 4.0 * l.intensity * l.intensity
}

/// The scene lights that reach a model at `origin`.
fn scene_candidates(origin: Vec3, scene: &[SceneLight]) -> Vec<Light> {
    scene
        .iter()
        .filter(|l| reaches(origin, l))
        .map(|l| Light::dynamic(l.origin, l.color, l.intensity))
        .collect()
}

/// `identityLight` as a byte (`__ftol` truncates).
pub fn identity_byte() -> u8 {
    (IDENTITY_LIGHT * 255.0) as u8
}

/// A colour as `rgbGen lightingPrecalc` / `constLighting` store it:
/// halved by `identityLight`, scaled, truncated (0x504ea7).
pub fn precalc_byte(c: f32) -> u8 {
    fguard::clamp(c * IDENTITY_LIGHT * 255.0, 0.0, 255.0) as u8
}

/// Q3's 1024-entry sine table read as a cosine, as the cone test does.
fn table_cos(deg: f32) -> f32 {
    let i = (((deg + 90.0) * (1024.0 / 360.0)) as f64 + 9.313226e-10).round_ties_even() as i64;
    ((i & 0x3ff) as f64 * std::f64::consts::TAU / 1024.0).sin() as f32
}

/// GL's spot exponent cap; stock maps' cones carry 0 to 5, and past 2^24 an
/// f32 count never reaches the exponent.
const MAX_SPOT_EXPONENT: f32 = 128.0;

/// Who lights a static model's vertex. The two turn a cone light opposite ways, so in retail it
/// lights a cached surface behind it and any other in front (cod11-light-grid-and-leaf-lights.md 8.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LitBy {
    /// The surface cache (0x4e5210).
    Cache,
    /// GL's own lights (0x4d63a0), as an entity model's.
    Gl,
}

fn shade_vertex(world: &WorldLight, m: &ModelLights, p: Vec3, n: Vec3, by: LitBy) -> [u8; 4] {
    let mut c = world.sky * m.sky + world.ambient;
    for (l, w) in &m.lights {
        let (ndl, atten) = if l.directional {
            (l.origin.dot(n).max(0.0), *w)
        } else {
            let v = l.origin - p;
            let d = v.length();
            let v = if d != 0.0 { v / d } else { v };
            let [k, lin, quad] = l.atten;
            let mut atten = w / ((d * quad + lin) * d + k);
            if l.spot_cutoff != NO_CONE {
                let cs = match by {
                    LitBy::Cache => v.dot(l.spot_dir),
                    LitBy::Gl => -v.dot(l.spot_dir),
                };
                if cs > table_cos(l.spot_cutoff) {
                    let mut i = 0.0;
                    while i < l.spot_exponent.min(MAX_SPOT_EXPONENT) {
                        atten *= cs;
                        i += 1.0;
                    }
                } else {
                    atten = 0.0;
                }
            }
            (v.dot(n).max(0.0), atten)
        };
        c += (l.diffuse * ndl + l.ambient) * atten;
    }
    let b = |v: f32| {
        fguard::clamp64(
            ((v * 255.0) as f64 + 9.313226e-10).round_ties_even(),
            0.0,
            255.0,
        ) as u8
    };
    [b(c.x), b(c.y), b(c.z), 255]
}

/// Grid point `at`'s slot for `cluster`. One that the grid lacks is solid unless the model's
/// `center` sees it (0x4b5190).
fn settled<'a>(
    cache: &'a mut VisCache,
    world: &CollisionWorld,
    bsp: &LeafTree,
    at: [i32; 3],
    cluster: i32,
    center: Vec3,
) -> &'a mut VisSlot {
    let [x, y, z] = at;
    cache.lookup(x, y, z, cluster, || {
        let point = grid_point(at);
        let in_world = leaf_index(bsp, point)
            .and_then(|l| bsp.leafs.get(l))
            .is_some_and(|l| l.cluster >= 0);
        let to_center = (center - point).normalize_or_zero();
        let open = in_world && world.world_sight_clear(center, point + to_center * 0.01, VIS_MASK);
        VisSlot {
            state: if open { UNTRACED } else { 2 },
            ..VisSlot::default()
        }
    })
}

/// Whether a ray to a directional light or up the sky gets out (0x4b4f20, 0x4b4ff0). One that
/// starts solid does when the last brush it met is a sky brush: retail's clip writes a brush's
/// contents on a contact and on a start inside it alike (0x4237ab).
fn gets_out(world: &CollisionWorld, start: Vec3, end: Vec3) -> bool {
    let t = world.world_point_trace(start, end, VIS_MASK);
    if !t.startsolid {
        return t.fraction >= 1.0 || t.surface_flags & SURF_SKY != 0;
    }
    let last = match t.hit {
        Some(_) => world.hit_contents(&t),
        None => world.point_contents(start),
    };
    last & CONTENTS_SKY != 0
}

/// An open grid point's sample (0x4b5190) into `slot`: one ray per light and the sky fan, through
/// the world alone, so no door or gate throws a shadow on a model.
fn trace_sample(
    world: &CollisionWorld,
    point: Vec3,
    ids: &[usize],
    lights: &[Light],
    sees_sky: bool,
    slot: &mut VisSlot,
) {
    slot.state = 1;
    for (i, &id) in ids.iter().enumerate() {
        let l = &lights[id];
        if l.too_dim(point) {
            continue;
        }
        let seen = if l.directional {
            gets_out(world, point + l.origin * 0.1, point + l.origin * 32768.0)
        } else {
            let dir = (l.origin - point).normalize_or_zero();
            let t = world.world_point_trace(point + dir * 0.1, l.origin, VIS_MASK);
            !t.startsolid && t.fraction >= 1.0
        };
        if seen {
            slot.mask |= 1 << i;
        }
    }
    if sees_sky {
        let spacing = 32768.0;
        let half = spacing * 0.5 * (SUN_STEPS - 1) as f32;
        for a in 0..SUN_STEPS {
            let oy = -half + a as f32 * spacing;
            for b in 0..SUN_STEPS {
                let ox = -half + b as f32 * spacing;
                let start = point + Vec3::new(ox * 6.1035155e-7, oy * 6.1035155e-7, 0.1);
                let end = Vec3::new(point.x + ox, point.y + oy, point.z + 32768.0);
                if gets_out(world, start, end) {
                    slot.mask |= SKY_BIT;
                    slot.sun = slot.sun.saturating_add(2);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_axis_cells_and_fractions() {
        // 32-unit cells from -131072: x = 0 is cell 4096 exactly
        assert_eq!(grid_axis(0.0, 5), (4096, 0.0));
        assert_eq!(grid_axis(16.0, 5), (4096, 0.5));
        assert_eq!(grid_axis(-8.0, 5), (4095, 0.75));
        // z cells are 64 tall from the same corner
        assert_eq!(grid_axis(96.0, 6), (2049, 0.5));
        // fistp(v - 0.5) rounds an exact odd integer down a unit; the cell
        // only moves when that crosses a boundary
        assert_eq!(grid_axis(-131071.0, 0), (0, 1.0));
        assert_eq!(grid_axis(-131070.0, 0), (2, 0.0));
    }

    #[test]
    fn grid_point_inverts_the_cell() {
        assert_eq!(grid_point([4096, 4097, 2049]), Vec3::new(0.0, 32.0, 64.0));
    }

    #[test]
    fn key_and_bucket_match_a_carentan_slot() {
        // mp_carentan's lump 32 slot 0 (bucket 0) holds key 0x07421197:
        // x low bits 33, y 29, cluster 407, from grid point (4129, 4125, 2049)
        assert_eq!(VisCache::key(4096 + 33, 4096 + 29, 407), 0x0742_1197);
        assert_eq!(VisCache::bucket(4096 + 33, 4096 + 29, 2049), 0);
        assert_eq!(reverse_bytes(0x0000_0801), 0x0000_1080);
    }

    #[test]
    fn full_bucket_evicts_its_last_slot() {
        let mut c = VisCache::from_lump(&[]);
        let filled = |sun| {
            move || VisSlot {
                state: 1,
                sun,
                ..VisSlot::default()
            }
        };
        // 33 keys into one bucket: same (x, z), clusters 0..33
        for cl in 0..33 {
            c.lookup(4096, 4096, 2048, cl, filled(cl as u8));
        }
        let b = VisCache::bucket(4096, 4096, 2048) * SLOTS;
        assert_eq!(c.slots[b].sun, 32, "the newest slot goes first");
        assert_eq!(c.slots[b + 1].sun, 0);
        assert_eq!(c.slots[b + SLOTS - 1].sun, 30, "cluster 31 fell off");
        // a hit returns the stored slot without refilling
        let hit = c.lookup(4096, 4096, 2048, 5, || unreachable!());
        assert_eq!(hit.sun, 5);
    }

    fn point_light(origin: Vec3, color: f32) -> Light {
        let mut w = [0u32; 18];
        w[0] = 4;
        w[1..4].fill(color.to_bits());
        for (i, v) in origin.to_array().iter().enumerate() {
            w[4 + i] = v.to_bits();
        }
        w[10] = 1.0f32.to_bits(); // quadratic; constant stays 0
        Light::from_words(&w, Vec3::ZERO)
    }

    #[test]
    fn point_light_decodes_and_shades() {
        let l = point_light(Vec3::new(0.0, 0.0, 10.0), 202.0);
        // colours load halved; ambient a tenth, diffuse four fifths
        assert!((l.ambient - Vec3::splat(10.1)).length() < 1e-4);
        assert!((l.diffuse - Vec3::splat(80.8)).length() < 1e-4);
        let m = ModelLights {
            lights: vec![(l, 1.0)],
            sky: 0.0,
        };
        let world = WorldLight::default();
        // 10 units straight below, facing it: (80.8 + 10.1) / 100
        let up = shade_vertex(&world, &m, Vec3::ZERO, Vec3::Z, LitBy::Cache);
        assert_eq!(up, [232, 232, 232, 255]);
        // facing away keeps only the ambient tenth
        let down = shade_vertex(&world, &m, Vec3::ZERO, -Vec3::Z, LitBy::Cache);
        assert_eq!(down, [26, 26, 26, 255]);
    }

    #[test]
    fn sky_becomes_a_hemisphere_pair() {
        let lighting_world = WorldLight {
            sky: Vec3::splat(0.4),
            sky_luma: 0.4,
            ..WorldLight::default()
        };
        let up = Light::sky(0.75, 0.25, 1.0, lighting_world.sky, 0.4);
        let under = Light::sky(0.0, -0.25, -1.0, lighting_world.sky, -0.1);
        let m = ModelLights {
            lights: vec![(under, 1.0), (up, 1.0)],
            sky: 0.0,
        };
        let px = |n: Vec3| shade_vertex(&lighting_world, &m, Vec3::ZERO, n, LitBy::Cache)[0];
        // up: 0.4 full, side: 0.75 of it, down: half
        assert_eq!(px(Vec3::Z), 102);
        assert_eq!(px(Vec3::X), 77);
        assert_eq!(px(-Vec3::Z), 51);
    }

    #[test]
    fn spot_cone_uses_the_sine_table() {
        assert!((table_cos(0.0) - 1.0).abs() < 1e-6);
        assert!((table_cos(60.0) - 0.5).abs() < 0.01);
        let mut l = point_light(Vec3::new(0.0, 0.0, 10.0), 202.0);
        // the cone tests the vertex-to-light ray against the stored axis
        l.spot_dir = Vec3::Z;
        l.spot_cutoff = 30.0;
        l.spot_exponent = 2.0;
        let m = ModelLights {
            lights: vec![(l, 1.0)],
            sky: 0.0,
        };
        let turned = Light {
            spot_dir: -Vec3::Z,
            ..l
        };
        let beam = ModelLights {
            lights: vec![(turned, 1.0)],
            sky: 0.0,
        };
        let w = WorldLight::default();
        assert_eq!(
            shade_vertex(&w, &m, Vec3::ZERO, Vec3::Z, LitBy::Cache)[0],
            232
        );
        assert_eq!(shade_vertex(&w, &m, Vec3::ZERO, Vec3::Z, LitBy::Gl)[0], 0);
        assert_eq!(
            shade_vertex(&w, &beam, Vec3::ZERO, Vec3::Z, LitBy::Gl)[0],
            232
        );
        // 45 degrees off the axis is outside a 30 degree cone
        let off = shade_vertex(&w, &m, Vec3::new(10.0, 0.0, 0.0), Vec3::Z, LitBy::Cache);
        assert_eq!(off[0], 0);
    }

    #[test]
    fn a_huge_spot_exponent_shades_in_bounded_time() {
        let mut l = point_light(Vec3::new(0.0, 0.0, 10.0), 202.0);
        l.spot_dir = Vec3::Z;
        l.spot_cutoff = 30.0;
        l.spot_exponent = i32::MAX as f32;
        let m = ModelLights {
            lights: vec![(l, 1.0)],
            sky: 0.0,
        };
        // Straight down the axis the cone's cosine is 1: the light is whole.
        let c = shade_vertex(
            &WorldLight::default(),
            &m,
            Vec3::ZERO,
            Vec3::Z,
            LitBy::Cache,
        );
        assert!(c[0] > 200, "{c:?}");
    }

    #[test]
    fn select_keeps_the_eight_strongest() {
        let bsp = crate::vis::two_cell_world();
        let mut s = StaticLighting::new(&bsp);
        s.lights = (0..10)
            .map(|i| point_light(Vec3::new(i as f32 * 10.0, 0.0, 0.0), 100.0))
            .collect();
        let ids: Vec<usize> = (0..10).collect();
        let weights = vec![1.0; 10];
        let m = s.select(Vec3::ZERO, &ids, &weights, &[], 0.0);
        assert_eq!(m.lights.len(), MAX_ENT_LIGHTS);
        let xs: Vec<f32> = m.lights.iter().map(|(l, _)| l.origin.x).collect();
        assert_eq!(xs, [0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0]);
    }

    #[test]
    fn a_scene_light_competes_for_the_eight_slots() {
        let bsp = crate::vis::two_cell_world();
        let mut s = StaticLighting::new(&bsp);
        s.lights = (0..8)
            .map(|i| point_light(Vec3::new(i as f32 * 10.0 + 10.0, 0.0, 0.0), 1000.0))
            .collect();
        let ids: Vec<usize> = (0..8).collect();
        let weights = vec![1.0; 8];
        let scene = [
            // a grenade's 800 at 20 units outranks every map light
            SceneLight {
                origin: Vec3::new(0.0, 20.0, 0.0),
                color: Vec3::ONE,
                intensity: 800.0,
            },
            // 10 units short of twice its intensity away
            SceneLight {
                origin: Vec3::new(0.0, -210.0, 0.0),
                color: Vec3::ONE,
                intensity: 100.0,
            },
        ];
        let near = scene_candidates(Vec3::ZERO, &scene);
        assert_eq!(near.len(), 1);
        let m = s.select(Vec3::ZERO, &ids, &weights, &near, 0.0);
        assert_eq!(m.lights.len(), MAX_ENT_LIGHTS);
        assert_eq!(m.lights[0].0.kind, 2);
        assert_eq!(m.lights[0].0.atten, [0.001, 0.0, 1.0]);
        // the farthest map light lost its slot
        let xs: Vec<f32> = m.lights[1..].iter().map(|(l, _)| l.origin.x).collect();
        assert_eq!(xs, [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0]);
    }

    #[test]
    fn entities_on_an_unlit_map_take_identity_light() {
        let bsp = crate::vis::two_cell_world();
        let mut s = StaticLighting::new(&bsp);
        assert!(!s.lit());
        let l = s.entity_lights(Vec3::ZERO, &[]);
        assert_eq!(l.ambient, Vec3::splat(0.5));
        assert!(l.lights.is_empty());
    }

    /// A player on mp_carentan's open ground gets the sky pair and the sun.
    #[test]
    fn carentan_entity_pick() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let path = fs
            .resolve_map("mp_carentan")
            .expect("a stock map every install ships");
        let bsp = bsp::parse(&fs.read(&path).unwrap()).unwrap();
        let (origin, _) = bsp::find_spawn(&bsp.entities).expect("a spawn");
        let at = Vec3::from_array(origin) + Vec3::Z * 32.0;
        let l = StaticLighting::new(&bsp).entity_lights(at, &[]);
        assert!(l.lights.len() <= MAX_ENT_LIGHTS);
        let kinds: Vec<u32> = l.lights.iter().map(|(l, _)| l.kind).collect();
        assert!(kinds.contains(&1), "no sun at {at}: {kinds:?}");
        assert!(kinds.contains(&KIND_SKY), "no sky at {at}: {kinds:?}");
    }

    /// Rays from (0, 0, 64) up to the sky and to a lamp above. The sky's start 0.1 up, inside a
    /// brush whose face the point lies on.
    #[test]
    fn a_grid_points_rays_pass_doors_and_the_wall_they_start_in() {
        use crate::collision::{submodel_test_world, synthetic_world};
        let (wall, sky) = (0, 1);
        let slab = |material, z| (material, [-2048.0, -2048.0, z], [2048.0, 2048.0, z + 16.0]);
        let world = |brushes: &[_]| {
            let sky = ("textures/sky/test", 1 | CONTENTS_SKY, SURF_SKY);
            synthetic_world(&[("textures/test/solid", 1, 0), sky], brushes)
        };
        let (_, lo, hi) = slab(wall, 128.0);
        let door = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"script_brushmodel\"\n\"model\" \"*1\"\n}\n";
        let door = submodel_test_world(door, &[(lo, hi)]);
        let (high, on_it) = (slab(sky, 1000.0), slab(wall, 64.0));
        // a model by the point stands up to 65 units nearer than its 836: 0.02 there is 11889
        let (lamp, dim) = (13000.0, 11000.0);
        for (what, world, power, rays, lit) in [
            ("the open", world(&[high]), lamp, 9, true),
            (
                "no model near picks the lamp",
                world(&[high]),
                dim,
                9,
                false,
            ),
            (
                "under a roof",
                world(&[high, slab(wall, 128.0)]),
                lamp,
                0,
                false,
            ),
            ("on a roof's face", world(&[high, on_it]), lamp, 9, false),
            ("on it, no sky", world(&[on_it]), lamp, 0, false),
            ("in the sky", world(&[slab(sky, 64.0)]), lamp, 9, false),
            ("under a roof that is a brush model", door, lamp, 9, true),
        ] {
            let mut slot = VisSlot::default();
            let light = point_light(Vec3::Z * 900.0, power);
            trace_sample(&world, Vec3::Z * 64.0, &[0], &[light], true, &mut slot);
            assert_eq!((slot.sun, slot.mask & 1 != 0), (2 * rays, lit), "{what}");
        }
    }

    /// Two models a step apart, the first out of the view: the second reads the grid as if the first
    /// had been drawn.
    #[test]
    fn a_model_nobody_sees_settles_its_grid_points() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        let bsp = bsp::parse(&fs.read("maps/mp/mp_carentan.bsp").unwrap()).unwrap();
        let world = StaticLighting::collision_for(&bsp).unwrap();
        let fresh = || StaticLighting::with_collision(&bsp, world.clone());
        let mut first_matters = 0;
        for (ground, _) in sun_keep_samples(&bsp, 400) {
            let (first, second) = (ground + Vec3::Z * 60.0, ground + Vec3::new(24.0, 0.0, 8.0));
            let mut drawn = fresh();
            drawn.entity_lights(first, &[]);
            let want = drawn.entity_lights(second, &[]);
            let mut unseen = fresh();
            unseen.settle(first);
            assert_eq!(unseen.entity_lights(second, &[]), want, "{first} {second}");
            first_matters += usize::from(fresh().entity_lights(second, &[]) != want);
        }
        assert!(first_matters > 0);
    }

    /// `vc_shadows` reads the default `diffuseFraction` split.
    #[test]
    fn stock_suns() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        for map in [
            "mp_bocage",
            "mp_brecourt",
            "mp_carentan",
            "mp_chateau",
            "mp_dawnville",
            "mp_depot",
            "mp_harbor",
            "mp_hurtgen",
            "mp_pavlov",
            "mp_powcamp",
            "mp_railyard",
            "mp_rocket",
            "mp_ship",
        ] {
            let Some(path) = fs.resolve_map(map) else {
                continue;
            };
            let bsp = bsp::parse(&fs.read(&path).unwrap()).unwrap();
            // StaticLighting::sun without the collision build
            let world = WorldLight::parse(&bsp.entities);
            let s = bsp
                .lights
                .iter()
                .map(|w| Light::from_words(w, world.sun_diffuse))
                .rfind(|l| l.kind == 1)
                .and_then(|l| Sun::of(&l, &world));
            eprintln!("{map}: {s:?}");
            let s = s.unwrap_or_else(|| panic!("{map} has no sun"));
            assert!(s.dir.z > 0.0, "{map}: sun below the horizon");
            assert!(s.sun > 0.0 && s.sky >= 0.0 && s.ambient >= 0.0);
        }
    }

    /// docs/research/cod11-light-grid-and-leaf-lights.md, section 12.
    #[test]
    #[ignore = "tool: a measurement, prints a table"]
    fn stock_sun_keep() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        for map in [
            "mp_bocage",
            "mp_brecourt",
            "mp_carentan",
            "mp_chateau",
            "mp_dawnville",
            "mp_depot",
            "mp_harbor",
            "mp_hurtgen",
            "mp_pavlov",
            "mp_powcamp",
            "mp_railyard",
            "mp_rocket",
            "mp_ship",
        ] {
            let Some(path) = fs.resolve_map(map) else {
                continue;
            };
            let bsp = bsp::parse(&fs.read(&path).unwrap()).unwrap();
            let lighting = StaticLighting::new(&bsp);
            let Some(sun) = lighting.sun() else {
                continue;
            };
            let world = CollisionWorld::with_statics(
                &bsp,
                &crate::props::static_models(&fs, &bsp.entities),
                LIGHT_BUILD,
            );
            let reach = world_reach(&bsp);
            let k = sun_keep(
                &sun_keep_samples(&bsp, 40_000),
                sun.dir,
                &world,
                true,
                reach,
            );
            let t0 = std::time::Instant::now();
            let quick = lighting
                .sun_keep_job(sun_keep_samples(&bsp, 4096), reach)
                .and_then(|j| j.join().unwrap());
            eprintln!(
                "{map}: brushes only, {} ms: {:?}",
                t0.elapsed().as_millis(),
                quick.map(|k| (k.whole.keep(), k.whole.lit_n, k.whole.shadowed_n))
            );
            let ndl = sun.dir.z;
            let predicted = (sun.sky + sun.ambient) / (sun.sun * ndl + sun.sky + sun.ambient);
            eprintln!(
                "{map}: keep {:?} predicted {predicted:.3} ({k:?})",
                k.map(|k| k.keep())
            );
        }
    }

    /// Whether one number per map is enough (cod11-light-grid-and-leaf-lights.md, section 12), by
    /// [`RegionKeep::CELL`] squares.
    #[test]
    #[ignore = "tool: a measurement, prints a table"]
    fn regional_sun_keep() {
        let Some(fs) = crate::testing::game_fs() else {
            return;
        };
        for map in [
            "mp_brecourt",
            "mp_carentan",
            "mp_chateau",
            "mp_dawnville",
            "mp_depot",
            "mp_harbor",
            "mp_hurtgen",
            "mp_pavlov",
            "mp_powcamp",
            "mp_railyard",
            "mp_rocket",
            "mp_ship",
        ] {
            let Some(path) = fs.resolve_map(map) else {
                continue;
            };
            let bsp = bsp::parse(&fs.read(&path).unwrap()).unwrap();
            let lighting = StaticLighting::new(&bsp);
            let Some(sun) = lighting.sun() else {
                continue;
            };
            let world = CollisionWorld::with_statics(
                &bsp,
                &crate::props::static_models(&fs, &bsp.entities),
                LIGHT_BUILD,
            );
            let reach = world_reach(&bsp);
            let (lit, shadowed) = split_by_sun(
                &sun_keep_samples(&bsp, 40_000),
                sun.dir,
                &world,
                true,
                reach,
            );
            let Some(r) = RegionKeep::of(&lit, &shadowed) else {
                continue;
            };
            // the same per cell from two halves of its samples: how much of
            // the spread between cells is noise
            let half =
                |v: &[(Vec3, f32)], odd| v.iter().skip(odd).step_by(2).copied().collect::<Vec<_>>();
            let halves = (
                RegionKeep::of(&half(&lit, 0), &half(&shadowed, 0)),
                RegionKeep::of(&half(&lit, 1), &half(&shadowed, 1)),
            );
            let (Some(a), Some(b)) = halves else {
                eprintln!("{map}: too few samples to halve");
                continue;
            };
            let pairs: Vec<f32> = r
                .keeps
                .iter()
                .enumerate()
                .filter_map(|(i, _)| {
                    let c = (
                        r.origin.0 + (i % r.size.0) as i32,
                        r.origin.1 + (i / r.size.0) as i32,
                    );
                    Some((a.at(c)? - b.at(c)?).abs())
                })
                .collect();
            let noise = pairs.iter().sum::<f32>() / pairs.len().max(1) as f32;
            let whole = r.whole.keep();
            let known: Vec<f32> = r.keeps.iter().flatten().copied().collect();
            let off: Vec<f32> = known.iter().map(|k| (k - whole).abs()).collect();
            let (lo, hi) = known
                .iter()
                .fold((f32::MAX, f32::MIN), |(a, b), &k| (a.min(k), b.max(k)));
            let t0 = std::time::Instant::now();
            let quick = lighting
                .sun_keep_job(sun_keep_samples(&bsp, 16_384), reach)
                .and_then(|j| j.join().unwrap());
            let quick_cells = quick
                .as_ref()
                .map_or(0, |q| q.keeps.iter().flatten().count());
            let quick_off: Vec<f32> = quick
                .iter()
                .flat_map(|q| {
                    r.keeps.iter().enumerate().filter_map(|(i, k)| {
                        let c = (
                            r.origin.0 + (i % r.size.0) as i32,
                            r.origin.1 + (i / r.size.0) as i32,
                        );
                        Some((q.at(c)? - (*k)?).abs())
                    })
                })
                .collect();
            eprintln!(
                "{map}: keep {whole:.3}, {} of {} cells known, cell keep {lo:.3}..{hi:.3}, \
                 mean |cell - map| {:.3}, {} cells off by > 0.1; halves {} cells, \
                 mean |a - b| {noise:.3}; brushes only 16k samples: {} ms, {quick_cells} cells, \
                 mean |brushes - full| {:.3} (whole {:.3})",
                known.len(),
                r.keeps.len(),
                off.iter().sum::<f32>() / off.len().max(1) as f32,
                off.iter().filter(|&&o| o > 0.1).count(),
                pairs.len(),
                t0.elapsed().as_millis(),
                quick_off.iter().sum::<f32>() / quick_off.len().max(1) as f32,
                quick.map_or(f32::NAN, |q| q.whole.keep()),
            );
        }
    }

    #[test]
    fn a_region_keep_holds_each_cell_with_enough_samples() {
        let c = RegionKeep::CELL;
        let mut lit = Vec::new();
        let mut shadowed = Vec::new();
        // cell (0, 0): lit 0.8, shadowed 0.4; cell (2, -1): lit 0.6,
        // shadowed 0.45; cell (1, 0): too few shadowed to trust
        for i in 0..40 {
            let f = i as f32;
            lit.push((Vec3::new(10.0 + f, 20.0, 0.0), 0.8));
            shadowed.push((Vec3::new(30.0 + f, 40.0, 0.0), 0.4));
            lit.push((Vec3::new(2.0 * c + f, -c + 5.0, 0.0), 0.6));
            shadowed.push((Vec3::new(2.0 * c + 9.0, -c + f, 0.0), 0.45));
            lit.push((Vec3::new(c + f, 3.0, 0.0), 0.7));
        }
        shadowed.extend((0..20).map(|i| (Vec3::new(c + i as f32, 3.0, 0.0), 0.1)));
        let r = RegionKeep::of(&lit, &shadowed).unwrap();
        assert_eq!(r.origin, (0, -1));
        assert_eq!(r.size, (3, 2));
        let at = |x, y| r.at((x, y));
        assert_eq!(at(0, 0), Some(0.5));
        assert!(at(2, -1).is_some_and(|k| (k - 0.75).abs() < 1e-6));
        assert_eq!(at(1, 0), None);
        assert_eq!(at(0, -1), None);
        assert_eq!(at(5, 0), None);
        assert_eq!(r.whole.lit_n, 120);
    }

    #[test]
    fn a_region_keep_over_a_huge_spread_keeps_only_the_whole() {
        let lit: Vec<_> = (0..40)
            .map(|i| (Vec3::new(i as f32, 0.0, 0.0), 0.8))
            .collect();
        for far in [
            Vec3::new(5.0e6, 5.0e6, 0.0),
            Vec3::new(f32::INFINITY, 0.0, 0.0),
        ] {
            let mut shadowed: Vec<_> = (0..40)
                .map(|i| (Vec3::new(i as f32, 9.0, 0.0), 0.4))
                .collect();
            shadowed.push((far, 0.4));
            let r = RegionKeep::of(&lit, &shadowed).unwrap();
            assert_eq!((r.size, r.keeps.len()), ((0, 0), 0));
            assert_eq!(r.at((0, 0)), None);
            assert_eq!(r.whole.lit_n, 40);
        }
    }

    #[test]
    fn worldspawn_keys_split_sun_and_sky() {
        let w = WorldLight::parse(
            "{\n\"classname\" \"worldspawn\"\n\"suncolor\" \"100 50 25\"\n\"sunlight\" \"1.2\"\n\"ambient\" \"0.2\"\n\"_color\" \"0 1 2\"\n\"diffuseFraction\" \"0.25\"\n}\n",
        );
        let t = (1.2f32 - 0.2) * 0.5;
        let c = Vec3::new(1.0, 0.5, 0.25);
        assert_eq!(w.ambient, Vec3::new(0.0, 0.05, 0.1));
        assert!((w.sun_diffuse - c * (0.75 * t)).length() < 1e-6);
        assert!((w.sky - c * (0.25 * t)).length() < 1e-6);
    }
}
