//! CoD1's and United Offensive's bump-mapped water (docs/research/cod11-shader-scripts.md 7.1): a
//! stage on a `waterMap` draws `fs_water` over the normal map [`WaterSetup`] builds on the CPU in
//! each frame that draws it, as retail does (CoDMP.exe 0x507950).

use super::*;
use crate::renderer::gpu_util;
use vcod_common::material::{WaterStage, WaterWaves};
use vcod_common::rng::GlibcRand;
use vcod_common::water::{WaterScratch, WaterSetup};

/// Group 3 of the water pipelines, clear of the group's other layouts in shader.wgsl.
pub(super) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("water layout"),
        entries: &[
            gpu_util::texture_2d(8),
            gpu_util::texture_float(9, wgpu::TextureViewDimension::Cube),
            gpu_util::texture_float(10, wgpu::TextureViewDimension::Cube),
        ],
    })
}

/// One `waterMap`'s normal map.
struct WaveMap {
    waves: WaterWaves,
    setup: WaterSetup,
    texture: wgpu::Texture,
    /// The time of the last upload.
    time: Option<f32>,
    /// The world batches that draw it.
    batches: Vec<u32>,
}

/// The loaded map's water: a group for each `waterMap` stage, and the normal maps in them.
pub(super) struct Waters {
    groups: Vec<(WaterStage, wgpu::BindGroup)>,
    maps: Vec<WaveMap>,
    /// One `rand()` stream for every setup, as retail's.
    rng: GlibcRand,
    scratch: WaterScratch,
}

impl Default for Waters {
    fn default() -> Self {
        Waters {
            groups: Vec::new(),
            maps: Vec::new(),
            rng: GlibcRand::new(1),
            scratch: WaterScratch::default(),
        }
    }
}

impl Waters {
    /// The group of `w`, which world batch `batch` draws; `cube` loads a cube map by name.
    pub(super) fn bind(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        w: &WaterStage,
        batch: u32,
        cube: impl Fn(&str) -> wgpu::TextureView,
    ) -> u32 {
        // retail shares a setup between equal `waterMap`s (0x5076f0)
        let map = match self.maps.iter().position(|m| m.waves == w.waves) {
            Some(i) => &mut self.maps[i],
            None => {
                let setup = WaterSetup::new(&w.waves, &mut self.rng)
                    .expect("the parser checked the waterMap's size");
                let side = setup.width as u32;
                self.maps.push(WaveMap {
                    waves: w.waves.clone(),
                    setup,
                    texture: gpu_util::plain_texture(
                        device,
                        Some("waterMap"),
                        (side, side),
                        wgpu::TextureFormat::Rgba8Unorm,
                        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    ),
                    time: None,
                    batches: Vec::new(),
                });
                self.maps.last_mut().expect("just pushed")
            }
        };
        map.batches.push(batch);
        if let Some(i) = self.groups.iter().position(|(g, _)| g == w) {
            return i as u32;
        }
        let normals = map.texture.create_view(&Default::default());
        let views = [&normals, &cube(&w.colour), &cube(&w.env)];
        let entries: [_; 3] = std::array::from_fn(|i| wgpu::BindGroupEntry {
            binding: 8 + i as u32,
            resource: wgpu::BindingResource::TextureView(views[i]),
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water"),
            layout,
            entries: &entries,
        });
        self.groups.push((w.clone(), group));
        self.groups.len() as u32 - 1
    }

    pub(super) fn group(&self, i: u32) -> &wgpu::BindGroup {
        &self.groups[i as usize].1
    }

    /// Runs the normal maps that a `drawn` batch reads to `time`.
    pub(super) fn update(&mut self, queue: &wgpu::Queue, time: f32, drawn: impl Fn(&u32) -> bool) {
        for m in &mut self.maps {
            if m.time != Some(time) && m.batches.iter().any(&drawn) {
                m.time = Some(time);
                m.setup.normals_into(time, &mut self.scratch);
                write_level(queue, &m.texture, 0, 0, &self.scratch.normals);
            }
        }
    }
}

/// `R_LoadCubeMapImage` (0x4ee0c0): `<name>_rt` to `_dn`, turned to GL's faces, each with its
/// levels as `prepare` makes them. The default image where the six are not one square size.
pub(super) fn load_cube(
    fs: &dyn AssetSource,
    name: &str,
    prepare: impl Fn(&mut Image) -> Vec<Vec<u8>>,
) -> (Vec<Image>, Vec<Vec<Vec<u8>>>) {
    let faces: Option<Vec<Image>> = ["rt", "lf", "bk", "ft", "up", "dn"]
        .iter()
        .enumerate()
        .map(|(i, side)| {
            let path = assets::resolve_bundle_image(fs, &format!("{name}_{side}"))?;
            turn_face(i, &assets::load_path_image(fs, &path))
        })
        .collect();
    let mut faces = faces
        .filter(|f| f.iter().all(|i| i.width == f[0].width))
        .unwrap_or_else(|| {
            log::warn!("cube map {name}: not six square images, using the default image");
            vec![assets::default_image(); 6]
        });
    let levels = faces.iter_mut().map(prepare).collect();
    (faces, levels)
}

/// Face `i`'s rows and columns as retail swaps them before the upload (0x4ee5ce..0x4ee634);
/// `None` for one that is not square or not RGBA.
fn turn_face(i: usize, img: &Image) -> Option<Image> {
    let ImageData::Rgba8(px) = &img.data else {
        return None;
    };
    let n = img.width as usize;
    if img.height as usize != n {
        return None;
    }
    let texel = |x: usize, y: usize| {
        let (x, y) = match i {
            1 => (n - 1 - y, n - 1 - x),
            2 => (x, n - 1 - y),
            3 => (n - 1 - x, y),
            _ => (y, x),
        };
        let at = (y * n + x) * 4;
        &px[at..at + 4]
    };
    let turned = (0..n * n).flat_map(|k| texel(k % n, k / n)).copied();
    Some(Image {
        width: img.width,
        height: img.height,
        data: ImageData::Rgba8(turned.collect()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::mapworld::{DrawVert, Material as BspMaterial, Model, TriangleSoup};

    /// A stock water block, its waves too low to tilt a normal.
    const BLOCK: &str = r"
textures/water
{
    sort water
    {
        requires GL_MAX_TEXTURE_UNITS_ARB < 4 || ! GL_NV_texture_shader || ! GL_NV_register_combiners
        requires GL_MAX_TEXTURE_UNITS_ARB < 4 || ! GL_ATI_fragment_shader
        map textures/half.tga
    }
    {
        requires GL_MAX_TEXTURE_UNITS_ARB >= 4
        requires GL_NV_texture_shader
        requires GL_ARB_texture_cube_map
        requires GL_NV_register_combiners
        waterMap 64 64   37 37    76 1 0   .0001
        rgbGen vertex
        tcgen vector ( .001953125 0 0 ) ( 0 .001953125 0 )
        tcmod scroll .07 0
        nextbundle
        cubemap $renormalize
        tcgen nv_dot_product_reflect_cube_map_eye_from_qs_1of3
        nvTexShader dot_product_cube_map_and_reflect_cube_map_eye_from_qs_1of3(expand tex0)
        nextbundle
        cubemap env/colour
        tcgen nv_dot_product_reflect_cube_map_eye_from_qs_2of3
        nvTexShader dot_product_cube_map_and_reflect_cube_map_eye_from_qs_2of3(expand tex0)
        nextbundle
        cubemap env/sky
        tcgen nv_dot_product_reflect_cube_map_eye_from_qs_3of3
        nvTexShader dot_product_cube_map_and_reflect_cube_map_eye_from_qs_3of3(expand tex0)
        nvRegCombiners
        {
            {
                rgb
                {
                    discard = tex2 * unsigned_invert(tex3.a);
                    discard = tex3 * tex3.a;
                    spare0 = sum();
                }
            }
            {
                rgb
                {
                    spare0 = spare0 * col0;
                }
            }
            out.rgb = lerp(fog.a, spare0, fog);
            out.a = col0.a;
        }
    }
    {
        requires ! GL_NV_texture_shader || ! GL_NV_register_combiners
        requires GL_ATI_fragment_shader
        map textures/half.tga
    }
}
textures/scrolled
{
    {
        map textures/half.tga
        tcGen vector ( .001953125 0 0 ) ( 0 .001953125 0 )
        tcMod scroll .5 0
        rgbGen identity
    }
}
textures/shore
{
    {
        depthFunc equal
        map textures/half.tga
        blendFunc add
    }
}
textures/coat
{
    {
        map textures/half.tga
        rgbGen identity
    }
    {
        depthFunc equal
        map textures/half.tga
        blendFunc add
    }
}
";

    /// An uncompressed top-down TGA, `px` in rgba.
    fn tga(width: u8, px: &[[u8; 4]]) -> Vec<u8> {
        let mut d = vec![0u8; 18];
        (d[2], d[12], d[14]) = (2, width, (px.len() / usize::from(width)) as u8);
        (d[16], d[17]) = (32, 0x28);
        d.extend(px.iter().flat_map(|&[r, g, b, a]| [b, g, r, a]));
        d
    }

    /// The middle pixel of a floor of `material` from 256 units up, 30 degrees down along `yaw`.
    fn floor(material: &str, yaw: f32) -> Option<[u8; 3]> {
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        fs.overlay("scripts/t.shader", BLOCK.as_bytes().to_vec());
        let (dark, light) = ([10, 10, 10, 255], [250, 250, 250, 255]);
        fs.overlay("textures/half.tga", tga(2, &[dark, light]));
        for (i, side) in ["rt", "lf", "bk", "ft", "up", "dn"].iter().enumerate() {
            let shade = 20 * i as u8;
            fs.overlay(
                &format!("env/colour_{side}.tga"),
                tga(2, &[[0, 40 + shade, 0, 255]; 4]),
            );
            // the upper half apart from the lower
            let (upper, lower) = ([100 + shade, 0, 0, 128], [0, 0, 200, 0]);
            fs.overlay(
                &format!("env/sky_{side}.tga"),
                tga(4, &[[upper; 8], [lower; 8]].concat()),
            );
        }
        let corner = |x: f32, y: f32| DrawVert {
            pos: [x, y, 0.0],
            uv: [0.0; 2],
            lm_uv: [0.0; 2],
            normal: [0.0, 0.0, 1.0],
            color: [255; 4],
        };
        let bsp = MapWorld {
            materials: vec![BspMaterial {
                name: material.into(),
                surface_flags: 0,
                content_flags: 0,
            }],
            soups: vec![TriangleSoup {
                material: 0,
                lightmap: bsp::NO_LIGHTMAP,
                first_vertex: 0,
                vertex_count: 4,
                index_count: 6,
                first_index: 0,
            }],
            verts: [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)]
                .map(|(x, y)| corner(x * 8192.0, y * 8192.0))
                .to_vec(),
            indices: vec![0, 1, 2, 0, 2, 3],
            models: vec![Model {
                mins: [0.0; 3],
                maxs: [0.0; 3],
                first_soup: 0,
                num_soups: 1,
                first_brush: 0,
                num_brushes: 0,
                partitions: (0, 0),
            }],
            ..Default::default()
        };
        let (mut r, errors) = Renderer::headless_sized(&fs, false, 1, (64, 64))?;
        r.set_gamma(1.0, 0);
        r.load_world(&bsp, &fs).unwrap();
        let eye = glam::Vec3::new(0.0, 0.0, 256.0);
        let look = (yaw.to_radians(), -30f32.to_radians());
        // the scene has no cells to walk
        let frame = Frame {
            cull: CullMode::Off,
            ..Frame::new(eye, look, 40.0, 1.0, 1.0)
        };
        r.render(frame, None);
        let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
        assert!(errors.lock().unwrap().is_empty(), "{:?}", errors.lock());
        let at = ((h / 2 * w + w / 2) * 4) as usize;
        Some([bgra[at + 2], bgra[at + 1], bgra[at]])
    }

    /// The register combiners' blend (shader doc 7.1): half the reflected side's upper part over
    /// half the colour cube's top.
    #[test]
    fn water_reflects_its_cubes() {
        for (yaw, side) in [(0.0, 0), (180.0, 1), (90.0, 2), (270.0, 3)] {
            let Some(got) = floor("textures/water", yaw) else {
                return;
            };
            let want = [(100 + 20 * side) / 2, 120 / 2, 0];
            let off = |i: usize| (i32::from(got[i]) - want[i]).abs();
            assert!((0..3).all(|i| off(i) <= 2), "yaw {yaw}: {got:?}, {want:?}");
        }
    }

    /// Alone it meets no depth of its own; over a stage that wrote its depth it draws.
    #[test]
    fn a_first_stage_of_equal_depth_draws_nothing() {
        let shot = |name| floor(name, 0.0).map(|[r, ..]| r);
        if let (Some(alone), Some(coat)) = (shot("textures/shore"), shot("textures/coat")) {
            assert!(alone < 100 && coat > 200, "{alone}, {coat}");
        }
    }

    /// The middle of the view lies at s 0.87; half a scroll takes it to 0.37, the dark texel.
    #[test]
    fn a_tcmod_moves_a_tcgen_vector() {
        if let Some([r, ..]) = floor("textures/scrolled", 0.0) {
            assert!((55..80).contains(&r), "{r}");
        }
    }
}
