//! `r_gamma` (the options Brightness slider). Retail loads a 256-entry
//! hardware gamma ramp; vcod draws retail's framebuffer bytes into an
//! offscreen target and maps it through the same table in a final pass.
//! An identity ramp needs no pass: a frame whose last pass can write the
//! swapchain draws there (`GammaPass::identity`, cod4-client-perf.md 30).
//! Formula, clamps and addresses: docs/research/cod11-gamma.md.

use crate::renderer::gpu_util;

/// Retail's `overbrightBits` (0x4f0780): `r_overBrightBits` (1, latched)
/// in full screen with device gamma, 0 windowed or with `r_ignorehwgamma 1`.
/// CoD2 has none: its ramp is `r_gamma` alone and its shaders write
/// display values (cod2-materials.md 9.3), so 0 there. Nor has CoD4: 1.7
/// registers no `r_overBrightBits` (cod4-client-perf.md 30).
pub fn overbright_bits(game: vcod_common::game::Game, fullscreen: bool, hw_gamma: bool) -> u32 {
    use vcod_common::game::Game;
    u32::from(game == Game::Cod1 && fullscreen && hw_gamma)
}

/// Retail's `identityLight` (0x4f0780 step 2), `1 / (1 << overbrightBits)`:
/// the scale every lit colour gen writes into the framebuffer.
pub fn identity_light(overbright: u32) -> f32 {
    1.0 / (1u32 << overbright.min(1)) as f32
}

/// Retail's `r_gamma` clamp: values outside are written back to the cvar.
pub const GAMMA_MIN: f32 = 0.5;
pub const GAMMA_MAX: f32 = 3.0;

/// Retail's gamma table (CoDMP.exe 0x4f0780): entry i is
/// `ftol(255 * pow(i / 255, 1 / gamma) + 0.5) << shift`, clamped to 0..255;
/// gamma 1 skips the pow.
pub fn ramp(gamma: f32, shift: u32) -> [u8; 256] {
    let mut t = [0u8; 256];
    let inv255 = f64::from(1.0f32 / 255.0);
    for (i, out) in t.iter_mut().enumerate() {
        let v = if gamma == 1.0 {
            i as i64
        } else {
            (255.0 * (i as f64 * inv255).powf(1.0 / f64::from(gamma)) + 0.5) as i64
        };
        *out = (v << shift).clamp(0, 255) as u8;
    }
    t
}

/// Retail's intensity table (CoDMP.exe 0x4f0780 step 6):
/// `min(255, ftol(i * r_intensity))`, `r_intensity` raised to at least 1.
pub fn intensity(scale: f32) -> [u8; 256] {
    let scale = f64::from(scale.max(1.0));
    std::array::from_fn(|i| (i as f64 * scale).min(255.0) as u8)
}

/// The table an uncompressed image's rgb loads through (CoDMP.exe 0x4eaa90,
/// Q3's `R_LightScaleTexture`): the intensity table, then with
/// `r_ignorehwgamma 1` (`gamma` set) the unshifted gamma table. `None`
/// when that maps every byte to itself.
pub fn texture_table(scale: f32, gamma: Option<f32>) -> Option<[u8; 256]> {
    let lit = intensity(scale);
    let t = match gamma {
        Some(g) => {
            let ramp = ramp(g, 0);
            lit.map(|v| ramp[usize::from(v)])
        }
        None => lit,
    };
    (t != std::array::from_fn::<u8, 256, _>(|i| i as u8)).then_some(t)
}

/// Maps every rgb byte of an uncompressed RGBA upload through `table`
/// ([`texture_table`]). DDS uploads are compressed and keep their bytes, as
/// 0x4eaa90 returns on any format but `GL_RGBA`. `None` leaves the image
/// alone.
pub fn bake_image(img: &mut vcod_common::assets::Image, table: Option<&[u8; 256]>) {
    let (Some(t), vcod_common::assets::ImageData::Rgba8(px)) = (table, &mut img.data) else {
        return;
    };
    for texel in px.as_chunks_mut::<4>().0 {
        for c in &mut texel[..3] {
            *c = t[usize::from(*c)];
        }
    }
}

/// The scene target, which holds retail's framebuffer bytes, and the pass
/// that maps it through the ramp onto the swapchain every frame: the ramp
/// carries the overbright doubling, as retail's hardware ramp does.
pub struct GammaPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    ramp_tex: wgpu::Texture,
    ramp_view: wgpu::TextureView,
    scene_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    /// What the ramp texture holds, `(gamma, overbright bits)`; `None`
    /// until the first `set_gamma`.
    built: Option<(f32, u32)>,
}

impl GammaPass {
    /// `format` is the swapchain's; the scene target is `SCENE_FORMAT`.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> GammaPass {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gamma layout"),
            entries: &[gpu_util::unfilterable_2d(0), gpu_util::unfilterable_2d(1)],
        });
        let ramp_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gamma ramp"),
            size: wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let ramp_view = ramp_tex.create_view(&Default::default());

        let shader = device.create_shader_module(wgpu::include_wgsl!("gamma.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gamma pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let srgb = [("SRGB", if format.has_srgb_suffix() { 1.0 } else { 0.0 })];
        let pipeline = gpu_util::Fullscreen {
            constants: &srgb,
            ..gpu_util::Fullscreen::new(
                Some("gamma pipeline"),
                Some(&pipeline_layout),
                &shader,
                "vs_main",
                "fs_main",
                wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                },
            )
        }
        .build(device);

        let scene_view = create_scene_view(device, width, height);
        let bind_group = create_bind_group(device, &layout, &scene_view, &ramp_view);
        GammaPass {
            pipeline,
            layout,
            ramp_tex,
            ramp_view,
            scene_view,
            bind_group,
            built: None,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.scene_view = create_scene_view(device, width, height);
        self.bind_group =
            create_bind_group(device, &self.layout, &self.scene_view, &self.ramp_view);
    }

    /// Rebuilds the table when `gamma` or the overbright bits changed;
    /// retail rebuilds it on the frame after `r_gamma` is modified.
    pub fn set_gamma(&mut self, queue: &wgpu::Queue, gamma: f32, overbright: u32) {
        if Some((gamma, overbright)) == self.built {
            return;
        }
        self.built = Some((gamma, overbright));
        let table = ramp(gamma, overbright.min(1));
        queue.write_texture(
            self.ramp_tex.as_image_copy(),
            &table,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Whether the ramp maps every byte to itself (`r_gamma` 1, no
    /// overbright bits), so the pass would copy the gamma scene unchanged.
    pub fn identity(&self) -> bool {
        matches!(self.built, Some((g, o)) if g == 1.0 && o.min(1) == 0)
    }

    /// Where the frame's MSAA target resolves.
    pub fn scene_view(&self) -> &wgpu::TextureView {
        &self.scene_view
    }

    /// Maps the offscreen frame through the ramp onto `target`.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = gpu_util::color_pass(
            encoder,
            Some("gamma pass"),
            target,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
        );
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn create_scene_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("gamma scene"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::renderer::SCENE_FORMAT,
            // read back for a screenshot before the ramp (crate::screenshot)
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&Default::default())
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    scene: &wgpu::TextureView,
    ramp: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("gamma bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(scene),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(ramp),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At gamma 1 the table is the identity shifted by one bit: full
    /// screen doubles the framebuffer, windowed shows it as it is.
    #[test]
    fn gamma_one_is_the_overbright_shift() {
        let t = ramp(1.0, 1);
        assert_eq!(
            (t[0], t[64], t[127], t[128], t[255]),
            (0, 128, 254, 255, 255)
        );
        assert!(
            ramp(1.0, 0)
                .iter()
                .enumerate()
                .all(|(i, &v)| v as usize == i)
        );
        assert_eq!((identity_light(1), identity_light(0)), (0.5, 1.0));
        use vcod_common::game::Game;
        assert_eq!(overbright_bits(Game::Cod1, true, true), 1);
        assert_eq!(overbright_bits(Game::Cod1, false, true), 0);
        assert_eq!(overbright_bits(Game::Cod2, true, true), 0);
        assert_eq!(overbright_bits(Game::Cod4, true, true), 0);
    }

    /// `shift_texel` in shader.wgsl, op for op in f32, gives retail's
    /// windowed lightmap bytes (CoDMP.exe 0x4d9af0, cod11-gamma.md 3: each
    /// channel doubled; past 255, `c * 255 / max` by `idiv`) for every texel.
    #[test]
    fn shift_texel_float_math_is_the_load_shift() {
        let retail = |c: [u32; 3]| {
            let v = c.map(|x| x << 1);
            let m = v[0].max(v[1]).max(v[2]);
            if v[0] | v[1] | v[2] > 0xff {
                v.map(|x| x * 255 / m)
            } else {
                v
            }
        };
        let shader = |c: [f32; 3]| {
            let v = c.map(|x| (x * 255.0).round() * 2.0);
            let m = v[0].max(v[1].max(v[2]));
            if m > 255.0 {
                v.map(|x| (x * 255.0 / m).floor() / 255.0)
            } else {
                v.map(|x| x / 255.0)
            }
        };
        for i in 0..1u32 << 24 {
            let c = [i >> 16, (i >> 8) & 0xff, i & 0xff];
            let got = shader(c.map(|x| x as f32 / 255.0)).map(|x| x * 255.0);
            let want = retail(c).map(|x| x as f32);
            assert!(
                (0..3).all(|k| (got[k] - want[k]).abs() < 1e-3),
                "{c:?}: {got:?}, retail {want:?}"
            );
        }
    }

    /// The bake maps rgb of RGBA images only, never alpha or a DDS chain.
    #[test]
    fn bake_maps_rgba_colour_only() {
        use vcod_common::assets::{Image, ImageData, TextureFormat};
        let t = ramp(2.0, 0);
        let mut img = Image {
            width: 1,
            height: 1,
            data: ImageData::Rgba8(vec![16, 64, 255, 16]),
        };
        bake_image(&mut img, Some(&t));
        let ImageData::Rgba8(px) = &img.data else {
            unreachable!()
        };
        assert_eq!(px, &[t[16], t[64], 255, 16]);
        let mut dds = Image {
            width: 4,
            height: 4,
            data: ImageData::Bc {
                format: TextureFormat::Bc1RgbaUnorm,
                mips: vec![vec![16; 8]],
            },
        };
        bake_image(&mut dds, Some(&t));
        assert!(matches!(&dds.data, ImageData::Bc { mips, .. } if mips[0] == vec![16; 8]));
    }

    /// `r_intensity` scales every texture with device gamma and runs
    /// before the gamma table without it; at 1 or below it is the identity.
    #[test]
    fn texture_table_takes_intensity_then_gamma() {
        let t = texture_table(1.5, None).unwrap();
        // ftol(100 * 1.5) = 150, ftol(101 * 1.5) = 151, 200 * 1.5 capped
        assert_eq!((t[100], t[101], t[200]), (150, 151, 255));
        let g = texture_table(1.5, Some(2.0)).unwrap();
        assert_eq!(g[100], ramp(2.0, 0)[150]);
        assert_eq!(texture_table(1.0, None), None);
        assert_eq!(texture_table(0.5, None), None);
        assert_eq!(texture_table(0.5, Some(2.0)), Some(ramp(2.0, 0)));
    }

    /// Hand-computed rows of retail's formula.
    #[test]
    fn ramp_matches_retail_formula() {
        // 255 * (64/255)^(1/2) + 0.5 = 128.25 -> 128, << 1 = 256 -> 255
        assert_eq!(ramp(2.0, 1)[64], 255);
        // 255 * (16/255)^(1/2) + 0.5 = 64.37 -> 64, << 1 = 128
        assert_eq!(ramp(2.0, 1)[16], 128);
        // 255 * (100/255)^2 + 0.5 = 39.72 -> 39, << 1 = 78
        assert_eq!(ramp(0.5, 1)[100], 78);
        // 255 * (128/255)^(1/1.3) + 0.5 = 150.57 -> 150
        assert_eq!(ramp(1.3, 0)[128], 150);
        assert_eq!(ramp(3.0, 1)[0], 0);
    }
}
