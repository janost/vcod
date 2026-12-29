//! CoD2 model lighting off the map's light grid (docs/research/cod2-materials.md 9.2): an entity's
//! grid sample packed into the light set the shaders read, and a static model's sample cached per
//! model (cod2_world.wgsl's `fs_smodel`) or baked per vertex.

use std::sync::Arc;
use vcod_common::asset_source::AssetSource;
use vcod_common::fguard;

use glam::Vec3;
use vcod_cod2::collision::ClipMap;
use vcod_cod2::lightgrid::{self, GridSample, StaticModelKeys};
use vcod_cod2::world::SunLight;
use vcod_common::mapworld::{LightGrid, MapWorld};
use vcod_common::props::Props;
use vcod_common::static_light::SceneLight;

use crate::entity_light::{GpuLight, GpuLightSet};

/// A frame's point lights as the shaders read them, each its origin with 1 / radius in w (0 for
/// none), then its colour.
pub type PointLights = [[[f32; 4]; 2]; MAX_POINT_LIGHTS];

/// `r_dlightLimit`'s default (`R_RegisterDvars`, Mac 0xc8f98).
const MAX_POINT_LIGHTS: usize = 4;

/// The entities' lights come before the effects', as the cgame queues them.
pub fn point_lights(entities: &[SceneLight], fx: &[SceneLight]) -> PointLights {
    let mut out = PointLights::default();
    let lit = entities.iter().chain(fx).filter(|l| l.intensity > 0.0);
    for (slot, l) in out.iter_mut().zip(lit) {
        *slot = [
            l.origin.extend(l.intensity.recip()).to_array(),
            l.color.extend(0.0).to_array(),
        ];
    }
    out
}

/// `LightSet.ambient.w` of a probe set: the shader's probe arm.
pub const PROBE_SET: f32 = -1.0;

/// Colours already times `identity_light`. `ambient` is the sun by its visibility, w [`PROBE_SET`];
/// light 0's vectors and light 1's `pos` are `lightGridColorsR0`, `R1`, `G0`, `G1`, `B0`, `B1`;
/// light 1's `diffuse` points at the sun, its `ambient` is the sun's specular, w the visibility.
pub fn probe_set(s: &GridSample, sun: &SunLight, identity_light: f32) -> GpuLightSet {
    let k = identity_light;
    let half =
        |c: usize, h: usize| -> [f32; 4] { std::array::from_fn(|i| s.rgb[c][h * 4 + i] * k) };
    let col = Vec3::from_array(sun.colour) * (s.sun * k);
    let mut set = GpuLightSet {
        ambient: [col.x, col.y, col.z, PROBE_SET],
        ..GpuLightSet::default()
    };
    set.lights[0] = GpuLight {
        pos: half(0, 0),
        diffuse: half(0, 1),
        ambient: half(1, 0),
        atten: half(1, 1),
        spot_dir: half(2, 0),
    };
    let [x, y, z] = sun.dir;
    set.lights[1].pos = half(2, 1);
    set.lights[1].diffuse = [x, y, z, 0.0];
    let spec = Vec3::from_array(sun.colour) * k;
    set.lights[1].ambient = [spec.x, spec.y, spec.z, s.sun];
    set
}

/// The map's grid and sun, and the world the occluded corners' sight
/// traces run through.
pub struct Cod2Lighting {
    grid: LightGrid,
    sun: SunLight,
    clip: Arc<ClipMap>,
}

impl Cod2Lighting {
    /// `None` for a map without a light grid (every CoD1 map).
    pub fn new(bsp: &MapWorld) -> Option<Self> {
        Some(Cod2Lighting {
            grid: bsp.light_grid.clone()?,
            sun: vcod_cod2::world::sun_light(&bsp.entities),
            clip: bsp.clip.clone()?,
        })
    }

    /// The map's sun.
    pub fn sun(&self) -> &SunLight {
        &self.sun
    }

    /// A corner flagged occluded counts only when the world does not cut the sight line to it.
    pub fn sample(&self, p: Vec3) -> GridSample {
        lightgrid::sample(
            &self.grid,
            p,
            Some(&|a, b| lightgrid::blocked(&self.clip, a, b)),
        )
    }

    /// At its lighting point, under the frame's point lights.
    pub fn entity_set(
        &self,
        point: Vec3,
        identity_light: f32,
        points: &PointLights,
    ) -> GpuLightSet {
        let mut set = probe_set(&self.sample(point), &self.sun, identity_light);
        for (light, [origin, colour]) in set.lights[2..].iter_mut().zip(points) {
            light.pos = *origin;
            light.diffuse = colour.map(|c| c * identity_light);
        }
        set
    }

    /// Lights every `vert_lit` prop vertex off its placement's sample, taken at the centre of its
    /// box; `vert_placement` indexes `props::placements`. Returns the per-pixel static models'
    /// (`vert_smodel`) cache, `None` when no vertex is one.
    pub fn light_props(
        &self,
        fs: &dyn AssetSource,
        entities: &str,
        props: &mut Props,
    ) -> Option<SmodelCache> {
        let blocks: Vec<_> = vcod_common::bsp::entity_blocks(entities)
            .filter(|b| vcod_common::props::placement(b).is_some())
            .collect();
        let needs =
            |i: usize| props.vert_lit[i] || props.vert_smodel.get(i).copied().unwrap_or(false);
        let mut wanted = vec![false; props.bounds.len()];
        for i in (0..props.verts.len()).filter(|&i| needs(i)) {
            wanted[props.vert_placement[i] as usize] = true;
        }
        let todo: Vec<usize> = (0..wanted.len()).filter(|&pi| wanted[pi]).collect();
        // The xmodel flag matters only under `gndLt`: read once per model
        // that some such placement names.
        let mut ground_models = std::collections::HashMap::new();
        for b in todo.iter().map(|&pi| &blocks[pi]) {
            if StaticModelKeys::of(b).ground.is_some()
                && let Some(m) = b.get("model")
            {
                ground_models.entry(m).or_insert_with(|| ground_lit(fs, m));
            }
        }
        let sample = |&pi: &usize| {
            let block = &blocks[pi];
            let keys = StaticModelKeys::of(block);
            let ground_lit = block
                .get("model")
                .and_then(|m| ground_models.get(m))
                .is_some_and(|&g| g);
            let (lo, hi) = props.bounds[pi];
            lightgrid::static_model(
                &self.grid,
                (lo + hi) * 0.5,
                ground_lit,
                &keys,
                Some(&|a, b| lightgrid::blocked(&self.clip, a, b)),
            )
        };
        let samples = vcod_common::laps::par_map(&todo, sample);
        let mut cache: Vec<Option<GridSample>> = vec![None; props.bounds.len()];
        for (&pi, s) in todo.iter().zip(samples) {
            cache[pi] = Some(s);
        }
        let grid = SmodelCache::grid(props.bounds.len());
        let mut any_smodel = false;
        for (i, v) in props.verts.iter_mut().enumerate() {
            let smodel = props.vert_smodel.get(i).copied().unwrap_or(false);
            if !props.vert_lit[i] && !smodel {
                continue;
            }
            let pi = props.vert_placement[i] as usize;
            let s = cache[pi].expect("every needed placement sampled");
            if smodel {
                any_smodel = true;
                v.lm_uv = grid.centre(pi);
                continue;
            }
            let n = Vec3::from_array(v.normal);
            v.color = prop_colour(&s, &self.sun, n, props.vert_colour[i]);
        }
        any_smodel.then(|| SmodelCache::of(&cache))
    }
}

/// Retail's 3D texture (`R_CacheStaticModelLighting`, Mac 0x107512, cod2-materials.md 9.6) of a 2 x
/// 2 x 2 block per model, model `i` at block (i % 128, i / 128), split into its two z layers:
/// RGBA8, the corner's colour and the sun visibility in alpha.
pub struct SmodelCache {
    pub width: u32,
    pub height: u32,
    /// Layer 0 holds corners 0-3 (z -1), layer 1 corners 4-7.
    pub layers: [Vec<u8>; 2],
}

impl SmodelCache {
    /// Blocks along a row.
    pub const ROW: usize = 128;

    /// By placement index; `None` leaves a block black.
    pub fn of(samples: &[Option<GridSample>]) -> SmodelCache {
        Self::grid(samples.len()).fill(samples)
    }

    /// An all black cache of `placements` blocks.
    fn grid(placements: usize) -> SmodelCache {
        let rows = placements.div_ceil(Self::ROW).max(1);
        let (width, height) = (2 * Self::ROW as u32, 2 * rows as u32);
        let size = (width * height * 4) as usize;
        SmodelCache {
            width,
            height,
            layers: [vec![0; size], vec![0; size]],
        }
    }

    /// Retail's `baseLightingCoords` in x and y (its z is the layers' middle).
    pub fn centre(&self, pi: usize) -> [f32; 2] {
        let (bx, by) = ((pi % Self::ROW) as f32, (pi / Self::ROW) as f32);
        [
            (2.0 * bx + 1.0) / self.width as f32,
            (2.0 * by + 1.0) / self.height as f32,
        ]
    }

    fn fill(mut self, samples: &[Option<GridSample>]) -> SmodelCache {
        for (pi, s) in samples.iter().enumerate() {
            let Some(s) = s else { continue };
            let (bx, by) = (2 * (pi % Self::ROW), 2 * (pi / Self::ROW));
            for j in 0..8 {
                let (x, y) = (bx + (j & 1), by + ((j >> 1) & 1));
                let at = (y * self.width as usize + x) * 4;
                self.layers[j >> 2][at..at + 4].copy_from_slice(&smodel_texel(s, j));
            }
        }
        self
    }
}

/// Corner `j`'s cached texel: `floor(v * 255 + 0.5)` clamped to a byte, as
/// `R_CacheStaticModelLighting` stores it.
pub fn smodel_texel(s: &GridSample, j: usize) -> [u8; 4] {
    let byte = |v: f32| fguard::clamp((v * 255.0 + 0.5).floor(), 0.0, 255.0) as u8;
    [
        byte(s.rgb[0][j]),
        byte(s.rgb[1][j]),
        byte(s.rgb[2][j]),
        byte(s.sun),
    ]
}

/// Its descriptor's flag bit 0 lets `gndLt` light it.
fn ground_lit(fs: &dyn AssetSource, model: &str) -> bool {
    let name = model.replace('\\', "/");
    fs.read(&name)
        .and_then(|d| vcod_cod2::xmodel::descriptor_flags(&d))
        .is_some_and(|f| f & 1 != 0)
}

/// A static model's vertex colour (`lprobe_smc.hlsl`, `lib/lightprobe_sm.hlsl`), at identityLight
/// 0.5, which `vs_prop` scales by the current one: the cached probe at the normal plus the sun,
/// times the model's colour, and the model's alpha.
pub fn prop_colour(s: &GridSample, sun: &SunLight, n: Vec3, model: [u8; 4]) -> [u8; 4] {
    let probe = s.light(&lightgrid::static_weights(n));
    let ndl = n.dot(Vec3::from_array(sun.dir)).max(0.0);
    let light = probe + Vec3::from_array(sun.colour) * (s.sun * ndl);
    let c = light * Vec3::new(model[0].into(), model[1].into(), model[2].into()) / 255.0;
    let byte = |v: f32| fguard::clamp(v * 0.5 * 255.0, 0.0, 255.0) as u8;
    [byte(c.x), byte(c.y), byte(c.z), model[3]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cod4_light_tests::*;
    use crate::renderer::gpu_util;

    fn sample() -> GridSample {
        let mut s = GridSample {
            rgb: [[0.0; 8]; 3],
            sun: 0.5,
        };
        for j in 0..8 {
            s.rgb[0][j] = j as f32 / 10.0;
            s.rgb[1][j] = 0.05;
            s.rgb[2][j] = 1.0 - j as f32 / 10.0;
        }
        s
    }

    fn sun() -> SunLight {
        SunLight {
            dir: [0.0, 0.0, 1.0],
            colour: [1.0, 0.5, 0.25],
        }
    }

    #[test]
    fn probe_set_packs_the_six_constants_and_the_sun() {
        let set = probe_set(&sample(), &sun(), 0.5);
        let near = |got: [f32; 4], want: [f32; 4]| {
            assert!(
                got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6),
                "{got:?} {want:?}"
            )
        };
        near(set.ambient, [0.25, 0.125, 0.0625, PROBE_SET]);
        let l = &set.lights;
        near(l[0].pos, [0.0, 0.05, 0.1, 0.15]);
        near(l[0].diffuse, [0.2, 0.25, 0.3, 0.35]);
        near(l[0].ambient, [0.025; 4]);
        near(l[0].atten, [0.025; 4]);
        near(l[0].spot_dir, [0.5, 0.45, 0.4, 0.35]);
        near(l[1].pos, [0.3, 0.25, 0.2, 0.15]);
        near(l[1].diffuse, [0.0, 0.0, 1.0, 0.0]);
        // the sun's colour at half scale and its visibility 0.5
        near(l[1].ambient, [0.5, 0.25, 0.125, 0.5]);
    }

    /// Straight up reads corner 7, straight down corner 0.
    #[test]
    fn prop_colour_reads_the_corner_and_the_sun() {
        let s = sample();
        let up = prop_colour(&s, &sun(), Vec3::Z, [255; 4]);
        // (0.7 + 0.5) / 2 * 255
        assert_eq!(up, [153, 38, 54, 255]);
        let down = prop_colour(&s, &sun(), -Vec3::Z, [255; 4]);
        assert_eq!(down, [0, 6, 127, 255]);
    }

    /// `lprobe_smc.hlsl`: the crate's 125 grey keeps 125/255 of the white model's.
    #[test]
    fn prop_colour_multiplies_the_model_colour() {
        let s = sample();
        let n = Vec3::new(0.3, -0.4, 0.866).normalize();
        let white = prop_colour(&s, &sun(), n, [255; 4]);
        let grey = prop_colour(&s, &sun(), n, [125, 125, 125, 255]);
        let probe = s.light(&lightgrid::static_weights(n)) + Vec3::new(1.0, 0.5, 0.25) * 0.5 * n.z;
        for k in 0..3 {
            let want = probe[k] * 125.0 / 255.0 * 0.5 * 255.0;
            assert!((f32::from(grey[k]) - want).abs() <= 1.0, "{grey:?} {probe}");
            assert!(grey[k] < white[k] || white[k] == 0, "{grey:?} {white:?}");
        }
        assert_eq!(grey[3], 255);
        let tint = prop_colour(&s, &sun(), Vec3::Z, [255, 0, 128, 255]);
        assert_eq!(tint, [153, 0, 27, 255]);
    }

    /// So a missing marker fails also on a machine with no adapter.
    #[test]
    fn the_spliced_shader_regions_are_marked() {
        let dm = include_str!("dynamic_model.wgsl");
        for name in ["ent_light", "light_model", "stage_colour", "light_float"] {
            assert!(!region(dm, name).is_empty(), "{name}");
        }
        assert!(!region(include_str!("cod2_model.wgsl"), "probe_grid").is_empty());
    }

    /// `lprobe.hlsl` on the CPU: one sphere stores white, the other `prop_crate_dak1`'s 125 grey.
    /// No `COD2_DIR`: the sets are made up. `VCOD_LIGHTGRID_TGA` names a TGA to write.
    #[test]
    fn probe_shader_lights_a_model_as_the_cpu_does() {
        let Some((device, queue)) = headless() else {
            eprintln!("no adapter; skipped");
            return;
        };
        let (samples, sun) = match vcod_common::testing::cod2_fs() {
            Some(fs) => {
                let data = fs.read("maps/mp/mp_carentan.d3dbsp").unwrap();
                let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
                let l = Cod2Lighting::new(&bsp).unwrap();
                let pts = [Vec3::new(984.0, -736.0, 32.0), Vec3::new(0.0, 696.0, 192.0)];
                (pts.map(|p| l.sample(p)), l.sun)
            }
            None => {
                let mut dark = sample();
                dark.sun = 0.0;
                ([sample(), dark.scaled(1.0, 0.3)], sun())
            }
        };
        let sets: Vec<GpuLightSet> = samples.iter().map(|s| probe_set(s, &sun, 1.0)).collect();

        let src = include_str!("dynamic_model.wgsl");
        let wgsl = format!(
            "{}{}\n@group(0) @binding(0) var<storage, read> light_sets: array<LightSet>;\n{}{}{}",
            region(src, "ent_light"),
            region(src, "light_model"),
            region(include_str!("cod2_model.wgsl"), "probe_grid"),
            region(src, "stage_colour"),
            r#"
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let h = 64.0;
    let half = u32(at.x / h);
    let u = (at.x - f32(half) * h) / h * 2.0 - 1.0;
    let v = 1.0 - at.y / h * 2.0;
    let r = u * u + v * v;
    if (r >= 0.9) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let n = vec3<f32>(u, -sqrt(1.0 - r), v);
    let vcol = select(vec4<f32>(1.0), vec4<f32>(vec3<f32>(125.0 / 255.0), 1.0), half == 1u);
    let c = stage_colour(vec4<f32>(1.0), probe_lighting(light_sets[half], n), vcol, F_LIT | F_TINT_LIGHT, vec4<f32>(1.0), 1.0);
    return vec4<f32>(c.rgb, 1.0);
}
"#
        );
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("probe test"),
            source: wgpu::ShaderSource::Wgsl(wgsl.into()),
        });
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let pipeline = gpu_util::Fullscreen::new(None, None, &module, "vs", "fs", format.into())
            .build(&device);
        use wgpu::util::DeviceExt;
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&sets),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &gpu_util::entries([buf.as_entire_binding()]),
        });
        let target = gpu_util::plain_texture(
            &device,
            None,
            (W, H),
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(W * 4 * H),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let view = target.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = gpu_util::color_pass(
                &mut enc,
                None,
                &view,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            );
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(W * 4),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([enc.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let err = pollster::block_on(scope.pop());
        assert!(err.is_none(), "{err:?}");
        let px = readback.slice(..).get_mapped_range().unwrap().to_vec();

        let sun_dir = Vec3::from_array(sun.dir);
        let mut checked = 0;
        for y in 0..H {
            for x in 0..W {
                let Some(n) = sphere_normal(x, y) else {
                    continue;
                };
                // the rim, where the pixel centre's normal is steep, is
                // left to the GPU's rounding
                if n.y > -0.2 {
                    continue;
                }
                let s = &samples[(x / H) as usize];
                let vcol = if x < H { 1.0 } else { 125.0 / 255.0 };
                let want = vcol
                    * (s.light(&lightgrid::entity_weights(n))
                        + Vec3::from_array(sun.colour) * (s.sun * n.dot(sun_dir).max(0.0)));
                let at = ((y * W + x) * 4) as usize;
                for k in 0..3 {
                    let w = (fguard::clamp(want[k], 0.0, 1.0) * 255.0).round();
                    assert!(
                        (f32::from(px[at + k]) - w).abs() <= 2.0,
                        "({x}, {y}) n {n}: {:?} vs {want}",
                        &px[at..at + 3]
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 3000, "{checked}");
        // the two models differ, the first (the street) the brighter
        let mean = |half: u32| {
            let (mut sum, mut n) = (0u32, 0u32);
            for y in 0..H {
                for x in half * H..(half + 1) * H {
                    if sphere_normal(x, y).is_some() {
                        let at = ((y * W + x) * 4) as usize;
                        sum += u32::from(px[at]) + u32::from(px[at + 1]) + u32::from(px[at + 2]);
                        n += 3;
                    }
                }
            }
            sum as f32 / n as f32
        };
        assert!(mean(0) > mean(1) * 2.0, "{} {}", mean(0), mean(1));
        if let Ok(path) = std::env::var("VCOD_LIGHTGRID_TGA") {
            image::save_buffer(&path, &px, W, H, image::ColorType::Rgba8).unwrap();
            eprintln!("wrote {path}");
        }
    }

    /// A placement's vertices facing the sun outshine those facing away.
    #[test]
    fn toujane_props_take_the_grid() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        vcod_cod2::model::register();
        let data = fs.read("maps/mp/mp_toujane.d3dbsp").unwrap();
        let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
        let mut lighting = vcod_common::static_light::StaticLighting::new(&bsp);
        let mut props = vcod_common::props::build(&fs, &bsp, &mut lighting, &|_| {
            vcod_common::props::SkinDraw::default()
        });
        let l = Cod2Lighting::new(&bsp).unwrap();
        let before = props.verts.clone();
        let t = std::time::Instant::now();
        l.light_props(&fs, &bsp.entities, &mut props);
        eprintln!(
            "{} prop vertices lit in {:.0} ms",
            props.verts.len(),
            t.elapsed().as_secs_f64() * 1000.0
        );
        assert_eq!(props.vert_placement.len(), props.verts.len());
        let lit: Vec<_> = props
            .verts
            .iter()
            .zip(&props.vert_lit)
            .filter_map(|(v, &l)| l.then_some(v))
            .collect();
        assert!(
            lit.len() * 2 > props.verts.len(),
            "{} of {}",
            lit.len(),
            props.verts.len()
        );
        let changed = props
            .verts
            .iter()
            .zip(&before)
            .filter(|(a, b)| a.color != b.color)
            .count();
        assert!(changed * 2 > lit.len(), "{changed}");
        let first = lit[0].color;
        assert!(lit.iter().any(|v| v.color != first));
        let sun = Vec3::from_array(l.sun.dir);
        let (mut toward, mut away) = ((0u64, 0u64), (0u64, 0u64));
        for v in &lit {
            let n = Vec3::from_array(v.normal);
            let sum = u64::from(v.color[0]) + u64::from(v.color[1]) + u64::from(v.color[2]);
            if n.dot(sun) > 0.5 {
                toward = (toward.0 + sum, toward.1 + 1);
            } else if n.dot(sun) < -0.5 {
                away = (away.0 + sum, away.1 + 1);
            }
        }
        let (t, a) = (
            toward.0 as f64 / toward.1 as f64,
            away.0 as f64 / away.1 as f64,
        );
        eprintln!("facing the sun {t:.1}, away {a:.1}");
        assert!(t > a, "{t} {a}");
    }

    /// mp_farmhouse's mill stands in each gametype's brush model alone (cod2-d3dbsp-format.md 9.2).
    #[test]
    fn a_sight_line_crosses_the_world_and_no_brush_model() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let data = fs.read("maps/mp/mp_farmhouse.d3dbsp").unwrap();
        let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
        let l = Cod2Lighting::new(&bsp).unwrap();
        let cut = |p: Vec3| l.sample(p) != lightgrid::sample(&l.grid, p, None);
        assert!(!cut(Vec3::new(-2240.0, 1362.0, 294.125)), "in the mill");
        let by_a_wall = Vec3::new(-2796.0, 1331.0, 17.0);
        assert!(!cut(by_a_wall), "to a corner on the wall's face");
        let mut spawns = vcod_common::bsp::entity_blocks(&bsp.entities)
            .filter(|b| b.get("classname").is_some_and(|c| c.ends_with("_spawn")))
            .filter_map(|b| vcod_common::bsp::parse_vec3(b.get("origin")?));
        assert!(spawns.any(|o| cut(Vec3::from(o) + Vec3::Z * 32.0)));
    }

    /// A body drawn with the default images is dark against the wall behind it.
    #[test]
    fn toujane_body_binds_its_own_colour_maps() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        vcod_cod2::model::register();
        let lib = vcod_cod2::materials::load_lib(&fs).unwrap();
        // the team's default soldier, posed by the client's own body path
        let view = crate::cod2_players::Cod2PlayerView {
            number: 0,
            frame: vcod_cod2::player::BodyFrame {
                legs_anim: 127,
                ..Default::default()
            },
            character: None,
            team: 1,
            weapon: None,
            gun: None,
        };
        let mut players = crate::cod2_players::Cod2Players::new();
        let posed = players.posed(&Default::default(), &fs, &[view], 1000, 50, 1000);
        let mut warns = vcod_common::shader::WarnSet::default();
        let mut surfaces = 0;
        for (name, model) in &posed[0].1.models {
            let (surfs, materials) = model.lod_mesh(0).unwrap();
            for surf in surfs {
                let material = &materials[surf.material];
                let m = crate::entity_material::load(&fs, &lib, material, &mut warns);
                assert!(
                    crate::entity_material::is_lit(&m),
                    "{material}: not probe lit"
                );
                let [bundle] = &m.stages[0].bundles[..] else {
                    panic!(
                        "{name}: {material} has {} bundles",
                        m.stages[0].bundles.len()
                    );
                };
                assert!(
                    matches!(&bundle.image, vcod_common::material::ImageRef::Path(p)
                        if !p.contains("default")),
                    "{name}: {material} binds {:?}",
                    bundle.image
                );
                surfaces += 1;
            }
        }
        assert!(surfaces > 0);
    }

    /// `$specularity` sampled bilinearly, clamped, at (u, v).
    fn specularity_at(map: &[u8], u: f32, v: f32) -> f32 {
        let (w, h) = (32usize, 256usize);
        let texel = |x: i32, y: i32| {
            let x = x.clamp(0, w as i32 - 1) as usize;
            let y = y.clamp(0, h as i32 - 1) as usize;
            f32::from(map[y * w + x]) / 255.0
        };
        let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let top = texel(x0, y0) * (1.0 - fx) + texel(x0 + 1, y0) * fx;
        let bot = texel(x0, y0 + 1) * (1.0 - fx) + texel(x0 + 1, y0 + 1) * fx;
        top * (1.0 - fy) + bot * fy
    }

    /// `lprobe_s.hlsl` on the CPU (lib/lightprobe.hlsl, lib/phong.hlsl, lib/normalmap.hlsl), the
    /// eye along -y: the left with `_s`, the right without. Without `COD2_DIR` the set is made up.
    #[test]
    fn probe_stage_lights_a_normal_mapped_sphere_as_the_hlsl_does() {
        let Some((device, queue)) = headless() else {
            eprintln!("no adapter; skipped");
            return;
        };
        let (sample, sun) = match vcod_common::testing::cod2_fs() {
            Some(fs) => {
                let data = fs.read("maps/mp/mp_carentan.d3dbsp").unwrap();
                let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
                let l = Cod2Lighting::new(&bsp).unwrap();
                (l.sample(Vec3::new(984.0, -736.0, 32.0)), l.sun)
            }
            None => (
                sample(),
                SunLight {
                    dir: Vec3::new(0.4, -0.5, 0.77).normalize().to_array(),
                    colour: [1.0, 0.9, 0.7],
                },
            ),
        };
        let mut set = probe_set(&sample, &sun, 1.0);
        // a point light in front, at half its radius: falloff 0.5 (cod2_point.wgsl)
        let point = Vec3::new(0.2, 0.1, 0.0);
        set.lights[2].pos = [0.0, -100.0, 0.0, 1.0 / 200.0];
        set.lights[2].diffuse = point.extend(0.0).to_array();
        // the normal map's .w (x) and .y, the spec map's rgb and exponent
        let (nx, ny) = (191u8, 89u8);
        let spec = [204u8, 153, 102, 140];
        let vcol = [255u8, 204, 153, 255];
        let spec_map = crate::renderer::specularity_map();
        let fs = format!(
            r#"
@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {{
    let h = 64.0;
    let half = u32(at.x / h);
    let u = (at.x - f32(half) * h) / h * 2.0 - 1.0;
    let v = 1.0 - at.y / h * 2.0;
    let r = u * u + v * v;
    let n = vec3<f32>(u, -sqrt(max(1.0 - r, 0.0)), v);
    var t = cross(vec3<f32>(0.0, 0.0, 1.0), n);
    t = select(vec3<f32>(1.0, 0.0, 0.0), normalize(t), dot(t, t) > 1e-12);
    let b = cross(n, t);
    let ls = light_sets[0];
    let half_angle = normalize(vec3<f32>(0.0, -1.0, 0.0) + ls.lights[1].diffuse.xyz);
    let flags = select(F_COD2_PROBE | F_COD2_SPEC, F_COD2_PROBE, half == 1u);
    let vcol = vec4<f32>({}, {}, {}, 1.0);
    let c = cod2_probe(ls, vec4<f32>(1.0), vcol, vec2<f32>(0.5), cod2_frame(n, t, b), half_angle, flags);
    if (r >= 0.9) {{
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }}
    return vec4<f32>(c.rgb, 1.0);
}}
"#,
            f32::from(vcol[0]) / 255.0,
            f32::from(vcol[1]) / 255.0,
            f32::from(vcol[2]) / 255.0,
        );
        use wgpu::TextureFormat as F;
        let px = draw_harness(
            &device,
            &queue,
            &harness_wgsl(&fs),
            &[set],
            [
                (1, 1, F::Rgba8Unorm, vec![0, ny, 0, nx]),
                (1, 1, F::Rgba8Unorm, spec.to_vec()),
                (1, 1, F::Rgba8Unorm, vec![128; 4]),
                (32, 256, F::R8Unorm, spec_map.clone()),
            ],
        );
        let l = Vec3::from_array(sun.dir);
        let h_vec = (Vec3::NEG_Y + l).normalize();
        let unorm = |b: u8| f32::from(b) / 255.0;
        let (x_n, y_n) = (unorm(nx), unorm(ny));
        let colour = Vec3::from_array(sun.colour);
        let cubes = lightgrid::weight_cubes();
        let (mut checked, mut spec_seen) = (0, 0.0f32);
        for y in 0..H {
            for x in 0..W {
                let Some(n) = sphere_normal(x, y) else {
                    continue;
                };
                // the rim and the pole, where the frame turns fast, are
                // left to the GPU's rounding
                if n.y > -0.2 || n.x.abs() + n.y.abs() < 0.05 {
                    continue;
                }
                let (t, b) = sphere_frame(n);
                let nm = (n - t - b + x_n * 2.0 * t + y_n * 2.0 * b).normalize();
                let light = sample.light(&lightgrid::sampled_entity_weights(&cubes, nm))
                    + colour * (sample.sun * nm.dot(l).max(0.0))
                    + point * (0.5 * (-nm.y).max(0.0));
                let diffuse = Vec3::new(unorm(vcol[0]), unorm(vcol[1]), unorm(vcol[2]));
                let mut want = diffuse * light;
                if x < H {
                    let strength = specularity_at(&spec_map, unorm(spec[3]), nm.dot(h_vec));
                    let s = (0.3 + 0.7 * sample.sun)
                        * colour
                        * Vec3::new(unorm(spec[0]), unorm(spec[1]), unorm(spec[2]))
                        * strength;
                    spec_seen = spec_seen.max(s.max_element());
                    want += s;
                }
                let at = ((y * W + x) * 4) as usize;
                for k in 0..3 {
                    let w = (fguard::clamp(want[k], 0.0, 1.0) * 255.0).round();
                    assert!(
                        (f32::from(px[at + k]) - w).abs() <= 2.0,
                        "({x}, {y}) n {n} mapped {nm}: {:?} vs {want}",
                        &px[at..at + 3]
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 3000, "{checked}");
        // the highlight shows
        assert!(spec_seen > 0.05, "{spec_seen}");
        if let Ok(path) = std::env::var("VCOD_PROBE_STAGE_TGA") {
            image::save_buffer(&path, &px, W, H, image::ColorType::Rgba8).unwrap();
            eprintln!("wrote {path}");
        }
    }

    /// `objective_base.hlsl`: the facing is the view-space normal's z toward the eye, here the
    /// world normal against the view forward +y.
    #[test]
    fn objective_pulse_matches_the_hlsl() {
        let Some((device, queue)) = headless() else {
            eprintln!("no adapter; skipped");
            return;
        };
        let fs = r#"
@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let h = 64.0;
    let u = (at.x % h) / h * 2.0 - 1.0;
    let v = 1.0 - at.y / h * 2.0;
    let r = u * u + v * v;
    let n = vec3<f32>(u, -sqrt(max(1.0 - r, 0.0)), v);
    let c = objective_colour(vec4<f32>(0.6, 0.4, 0.2, 0.7), n, vec3<f32>(0.0, 1.0, 0.0), 0.3 + f32(u32(at.x / h)));
    // binds what the harness binds
    let unused = cod2_probe(light_sets[0], vec4<f32>(1.0), vec4<f32>(1.0), vec2<f32>(0.5), cod2_frame(n, n, n), n, 0u);
    if (r >= 0.9) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    return c + unused * 0.0;
}
"#;
        use wgpu::TextureFormat as F;
        let px = draw_harness(
            &device,
            &queue,
            &harness_wgsl(fs),
            &[GpuLightSet::default()],
            [
                (1, 1, F::Rgba8Unorm, vec![128; 4]),
                (1, 1, F::Rgba8Unorm, vec![0; 4]),
                (1, 1, F::Rgba8Unorm, vec![128; 4]),
                (1, 1, F::R8Unorm, vec![0]),
            ],
        );
        let lum = 0.333 * (0.6 + 0.4 + 0.2);
        let (lo, hi) = (Vec3::new(0.25, 0.15, 0.0), Vec3::new(1.0, 1.0, 0.5));
        let mut checked = 0;
        let (mut darkest, mut brightest) = (f32::MAX, 0.0f32);
        for y in 0..H {
            for x in 0..W {
                let Some(n) = sphere_normal(x, y) else {
                    continue;
                };
                let facing = -n.y;
                // the clock's fraction is 0.3 on both halves
                // the HLSL's own literal for pi
                #[allow(clippy::approx_constant)]
                let k = 0.5 - ((facing * 0.5 + 0.3) * 3.14159 * 2.0).sin() * 0.5;
                let want = (lo + (hi - lo) * k) * (lum + 0.5);
                let at = ((y * W + x) * 4) as usize;
                for c in 0..3 {
                    let w = (fguard::clamp(want[c], 0.0, 1.0) * 255.0).round();
                    assert!(
                        (f32::from(px[at + c]) - w).abs() <= 2.0,
                        "({x}, {y}) facing {facing}: {:?} vs {want}",
                        &px[at..at + 3]
                    );
                }
                assert!(px[at + 3].abs_diff(179) <= 1, "alpha {}", px[at + 3]);
                darkest = darkest.min(want.x);
                brightest = brightest.max(want.x);
                checked += 1;
            }
        }
        assert!(checked > 3000, "{checked}");
        // the pulse spans the face
        assert!(brightest - darkest > 0.3, "{darkest} {brightest}");
    }

    /// `lib/flag.hlsl`'s `Flap`: the offset along the normal and the new normal's tangent, binormal
    /// and normal parts for texcoords `uv`, vertex alpha `a`, at `time` s.
    #[allow(clippy::approx_constant)]
    fn hlsl_flap(uv: [f32; 2], a: f32, time: f32) -> (f32, [f32; 3]) {
        const PI: f32 = 3.141_592_7; // the HLSL's 3.14159265 as an f32
        let (u, v) = (1.0 - uv[0], 1.0 - uv[1]);
        let waves = [
            (1.73f32, 4.0f32, 0.9f32, 1.5f32),
            (0.75, -10.0, 1.5, 0.6),
            (0.31, 15.0, 1.2, 0.34),
        ];
        let (mut off, mut nu, mut nv) = (0.0f32, 0.0f32, 0.0f32);
        for (scale, deg, speed, amp) in waves {
            let ang = deg * (PI / 180.0);
            let su = 2.0 * PI / scale * ang.cos();
            let sv = 2.0 * PI / scale * ang.sin();
            let w = su * u + sv * v + 2.0 * PI * time * speed;
            off += amp * w.sin();
            nu += amp * su * w.cos();
            nv += amp * sv * w.cos();
        }
        let nu = (nu / (2.0 * PI)).atan() * a;
        let nv = (nv / (2.0 * PI)).atan() * a;
        // `sqrt` compiles to RSQ and RCP, which take the size
        (
            5.0 * a * off,
            [nu, nv, (1.0 - (nu * nu + nv * nv)).abs().sqrt()],
        )
    }

    /// cod2-materials.md 9.7, the two-sided sun included.
    #[test]
    fn flag_flap_matches_the_hlsl() {
        let Some((device, queue)) = headless() else {
            eprintln!("no adapter; skipped");
            return;
        };
        let fs = r#"
@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = vec2<f32>(at.x / 128.0 * 3.0 - 1.0, at.y / 32.0);
    let a = select(1.0, 0.4, at.y >= 32.0);
    let t = vec3<f32>(1.0, 0.0, 0.0);
    let b = vec3<f32>(0.0, 1.0, 0.0);
    let n = vec3<f32>(0.0, 0.0, 1.0);
    let f = cod2_flap(vec3<f32>(0.0), n, t, b, uv, vec4<f32>(0.2, 0.4, 0.6, a), 7.37);
    // binds what the harness binds, and the two-sided sun from below
    var ls = light_sets[0];
    ls.lights[1].diffuse = vec4<f32>(0.0, 0.0, -1.0, 0.0);
    let below = probe_lighting_sided(ls, n, true, 1.0) - probe_lighting(ls, n);
    let unused = cod2_probe(light_sets[0], vec4<f32>(1.0), vec4<f32>(1.0), vec2<f32>(0.5), cod2_frame(n, n, n), n, 0u);
    if (at.x < 1.0 && at.y < 1.0) {
        return vec4<f32>(f.vcol.rgb, f.vcol.a * 0.5) + vec4<f32>(below, 0.0) + unused * 0.0;
    }
    return vec4<f32>(f.pos.z / 32.0 + 0.5, f.normal.x * 0.5 + 0.5, f.normal.y * 0.5 + 0.5, f.normal.z);
}
"#;
        use wgpu::TextureFormat as F;
        // the sun's colour 0.25 grey at full visibility, the grid black
        let mut set = GpuLightSet {
            ambient: [0.25, 0.25, 0.25, PROBE_SET],
            ..GpuLightSet::default()
        };
        set.lights[1].ambient = [0.0, 0.0, 0.0, 1.0];
        let px = draw_harness(
            &device,
            &queue,
            &harness_wgsl(fs),
            &[set],
            [
                (1, 1, F::Rgba8Unorm, vec![128; 4]),
                (1, 1, F::Rgba8Unorm, vec![0; 4]),
                (1, 1, F::Rgba8Unorm, vec![128; 4]),
                (1, 1, F::R8Unorm, vec![0]),
            ],
        );
        // the colour hands on red, blue, green, alpha 1; the sun from
        // straight below lights the face by its full colour
        for (c, want) in [115u8, 217, 166, 128].into_iter().enumerate() {
            assert!(px[c].abs_diff(want) <= 1, "{:?}", &px[0..4]);
        }
        let (mut checked, mut lo, mut hi) = (0, f32::MAX, f32::MIN);
        for y in 0..H {
            for x in 0..W {
                if x == 0 && y == 0 {
                    continue;
                }
                let uv = [
                    (x as f32 + 0.5) / 128.0 * 3.0 - 1.0,
                    (y as f32 + 0.5) / 32.0,
                ];
                let a = if y >= 32 { 0.4 } else { 1.0 };
                let (off, n) = hlsl_flap(uv, a, 7.37);
                let want = [off / 32.0 + 0.5, n[0] * 0.5 + 0.5, n[1] * 0.5 + 0.5, n[2]];
                let at = ((y * W + x) * 4) as usize;
                for c in 0..4 {
                    let w = (fguard::clamp(want[c], 0.0, 1.0) * 255.0).round();
                    assert!(
                        (f32::from(px[at + c]) - w).abs() <= 1.0,
                        "({x}, {y}) {c}: {:?} vs {want:?}",
                        &px[at..at + 4]
                    );
                }
                (lo, hi) = (lo.min(off), hi.max(off));
                checked += 1;
            }
        }
        assert!(checked > 8000, "{checked}");
        // the waves move the cloth by units, not fractions
        assert!(hi - lo > 10.0, "{lo} {hi}");
    }
}
