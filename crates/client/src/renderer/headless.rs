//! A `Renderer` with no window, for the tests and the headless probes that
//! pose bodies on the live draw path.

use std::sync::Mutex;
use vcod_common::asset_source::AssetSource;

use super::*;

/// The validation errors a device raised, in order.
pub(crate) type Errors = Arc<Mutex<Vec<String>>>;

/// Set, a headless test that finds no adapter it can draw on, or gets no
/// device from it, fails instead of skipping: a run on lavapipe sets it
/// (docs/dev/testing.md).
pub(crate) const REQUIRE_GPU: &str = "VCOD_REQUIRE_GPU";

/// `None` when the machine has no adapter `gpu_caps::check_adapter` takes (GL
/// fails it), which [`REQUIRE_GPU`] turns into a panic.
pub(crate) fn test_adapter() -> Option<wgpu::Adapter> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let why = match pollster::block_on(instance.request_adapter(&Default::default())) {
        Err(_) => "no adapter".to_string(),
        Ok(a) => {
            let info = a.get_info();
            if let Err(e) = super::gpu_caps::check_adapter(&instance, &a) {
                e
            } else {
                eprintln!("adapter: {} {:?}", info.name, info.backend);
                return Some(a);
            }
        }
    };
    skip(&why);
    None
}

/// Panics with `why` under [`REQUIRE_GPU`], else logs it.
fn skip(why: &str) {
    assert!(
        std::env::var_os(REQUIRE_GPU).is_none(),
        "{why}, and {REQUIRE_GPU} is set"
    );
    eprintln!("{why}: skipped");
}

/// [`super::gpu_caps::open_device`]; an adapter that refuses is a [`skip`].
fn open(adapter: &wgpu::Adapter) -> Option<(wgpu::Device, wgpu::Queue)> {
    super::gpu_caps::open_device(adapter, "headless device")
        .map_err(|e| skip(&format!("the adapter gives no device: {e:#}")))
        .ok()
}

/// A device off [`test_adapter`], as the renderer opens it.
#[cfg(test)]
pub(crate) fn test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    open(&test_adapter()?)
}

impl Renderer {
    /// [`Renderer::new`] without a window, drawing into an offscreen target; a
    /// test's readback needs `width` a multiple of 64. `None` without an
    /// adapter that has BC textures.
    pub(crate) fn headless_sized(
        fs: &dyn AssetSource,
        hdr: bool,
        samples: u32,
        size: (u32, u32),
    ) -> Option<(Renderer, Errors)> {
        let gpu = open(&test_adapter()?)?;
        Some(Self::headless_on(gpu, fs, hdr, samples, size))
    }

    /// [`Self::headless_sized`] on the caller's device.
    fn headless_on(
        (device, queue): (wgpu::Device, wgpu::Queue),
        fs: &dyn AssetSource,
        hdr: bool,
        samples: u32,
        (width, height): (u32, u32),
    ) -> (Renderer, Errors) {
        let faults = gpu_fault::GpuFaults::watch(&device);
        // the caller reads every error off its own list
        let errors = Errors::default();
        let sink = errors.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            sink.lock().unwrap().push(e.to_string());
        }));
        // the scene's format, as a window takes where its surface allows,
        // so an identity gamma ramp skips the gamma pass here too
        let format = super::SCENE_FORMAT;
        let target = gpu_util::plain_texture(
            &device,
            Some("pipeline check target"),
            (width, height),
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        let r = Renderer::build(
            device,
            queue,
            faults,
            Target::Offscreen(target),
            config,
            fs,
            hdr,
            TextureSettings::default(),
            samples,
        );
        (r, errors)
    }

    /// Submits the uploads made so far, which wgpu keeps in memory until a submit: a frame that is
    /// not drawn makes none.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn flush_uploads(&self) {
        self.queue.submit([]);
    }

    /// The offscreen target's last frame: `(width, height, BGRA bytes)`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn read_offscreen(&self) -> Option<(u32, u32, Vec<u8>)> {
        let Target::Offscreen(t) = &self.target else {
            return None;
        };
        let mut bytes = read_texture((&self.device, &self.queue), t, 0, 0);
        // RGBA to BGRA; alpha as an opaque swapchain shows it, whatever the
        // 2D's blends wrote there when no gamma pass set it to 1
        for px in bytes.as_chunks_mut::<4>().0 {
            *px = [px[2], px[1], px[0], 255];
        }
        Some((t.width(), t.height(), bytes))
    }
}

/// A device and its queue.
#[cfg(any(test, feature = "testing"))]
pub(crate) type Gpu<'a> = (&'a wgpu::Device, &'a wgpu::Queue);

/// `size` bytes that `copy` copies into a buffer.
#[cfg(any(test, feature = "testing"))]
fn read(
    (device, queue): Gpu,
    size: u64,
    copy: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::Buffer),
) -> Vec<u8> {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    copy(&mut enc, &buf);
    queue.submit([enc.finish()]);
    buf.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the copy lands");
    buf.get_mapped_range(..).unwrap().to_vec()
}

/// `n` `T`s of `from`, from the one at `first` on.
#[cfg(test)]
pub(crate) fn read_buffer<T: bytemuck::Pod>(
    gpu: Gpu,
    from: &wgpu::Buffer,
    first: u64,
    n: usize,
) -> Vec<T> {
    let (stride, bytes) = (size_of::<T>() as u64, n * size_of::<T>());
    let size = (bytes as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
    let got = read(gpu, size, |enc, to| {
        enc.copy_buffer_to_buffer(from, first * stride, to, 0, size);
    });
    bytemuck::pod_collect_to_vec(&got[..bytes])
}

/// `texture`'s `layer` at `mip`, tight rows of its texels or of whole BC blocks; of a depth
/// format its depth.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn read_texture(gpu: Gpu, texture: &wgpu::Texture, layer: u32, mip: u32) -> Vec<u8> {
    let format = texture.format();
    let aspect = match format.has_depth_aspect() {
        true => wgpu::TextureAspect::DepthOnly,
        false => wgpu::TextureAspect::All,
    };
    let (bw, bh) = format.block_dimensions();
    let block = format
        .block_copy_size(Some(aspect))
        .expect("a copy reads it");
    let size = wgpu::Extent3d {
        width: (texture.width() >> mip).max(1).next_multiple_of(bw),
        height: (texture.height() >> mip).max(1).next_multiple_of(bh),
        depth_or_array_layers: 1,
    };
    let (line, rows) = (size.width / bw * block, size.height / bh);
    let row = line.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let got = read(gpu, u64::from(row * rows), |enc, buffer| {
        let from = wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: mip,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect,
        };
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(row),
            rows_per_image: Some(rows),
        };
        enc.copy_texture_to_buffer(from, wgpu::TexelCopyBufferInfo { buffer, layout }, size);
    });
    let lines = got.chunks(row as usize);
    lines.flat_map(|l| &l[..line as usize]).copied().collect()
}

/// What `draw` draws over black into a target of `format` and `samples` with a depth buffer,
/// resolved, as [`read_texture`] reads it.
#[cfg(test)]
pub(crate) fn shoot(
    (device, queue): Gpu,
    (format, samples): (wgpu::TextureFormat, u32),
    (w, h): (u32, u32),
    draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
) -> Vec<u8> {
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    let resolved = gpu_util::plain_texture(device, None, (w, h), format, usage);
    let depth = create_depth_view(device, w, h, samples);
    let out = resolved.create_view(&Default::default());
    let msaa = (samples > 1).then(|| create_msaa_view(device, format, w, h, samples));
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: msaa.as_ref().unwrap_or(&out),
                depth_slice: None,
                resolve_target: msaa.is_some().then_some(&out),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        draw(&mut pass);
    }
    queue.submit([enc.finish()]);
    read_texture((device, queue), &resolved, 0, 0)
}

#[cfg(test)]
mod tests {
    use super::gpu_fault::{GpuFault, GpuFaults};
    use super::*;
    use glam::Vec3;
    use vcod_common::model::{Lod, Model, Surface, Vertex};

    /// So a decal an earlier level missed resolves on the next.
    #[test]
    fn a_new_material_lib_drops_the_mark_shaders() {
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        r.prewarm_marks(&fs, ["gfx/impact/bullethit_dirt"]);
        assert_eq!(r.mark_shaders(), 1);
        r.set_material_lib(vcod_common::material::MaterialLib::default());
        assert_eq!(r.mark_shaders(), 0);
    }

    fn harbor(fs: &vcod_common::pk3::Pk3Fs) -> MapWorld {
        vcod_common::mapworld::find(fs, "mp_harbor").unwrap()
    }

    /// Each game's map load and frame on a device that died under the last map.
    #[test]
    fn a_lost_device_is_reported_and_panics_nowhere() {
        let dies = |fs: &vcod_common::pk3::Pk3Fs, lib: Option<MaterialLib>, bsp: &MapWorld| {
            let Some((mut r, _)) = Renderer::headless_sized(fs, false, 1, (64, 64)) else {
                return;
            };
            if let Some(lib) = lib {
                r.set_material_lib(lib);
            }
            r.load_world(bsp, fs).unwrap();
            assert_eq!(r.faults.take(), None);
            r.device.destroy();
            // The lost callback runs in a poll that finds the queue empty.
            r.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            r.set_shadows(true);
            frame(&mut r);
            r.load_world(bsp, fs).unwrap();
            frame(&mut r);
            assert_eq!(r.faults.take(), Some(GpuFault::Lost(String::new())));
            assert_eq!(r.faults.take(), None, "reported once");
        };
        if let Some(fs) = vcod_common::testing::game_fs() {
            dies(&fs, None, &harbor(&fs));
        }
        if let Some(fs) = vcod_common::testing::cod2_fs() {
            vcod_cod2::model::register();
            let data = fs.read("maps/mp/mp_toujane.d3dbsp").expect("mp_toujane");
            dies(&fs, None, &vcod_cod2::world::from_bytes(&data).unwrap());
        }
        if let Some(install) = vcod_cod4::testing::cod4_install() {
            let fs = crate::cod4_fly::open_fs(install.home(), None, None).unwrap();
            let ents = crate::cod4_fly::EntityAssets {
                models: Vec::new(),
                weapons: Vec::new(),
            };
            let map = crate::cod4_fly::load(install.home(), None, "mp_crash", &ents).unwrap();
            dies(&fs, Some(map.materials), &map.bsp);
        }
    }

    #[test]
    fn a_window_as_wide_as_the_card_takes_draws_and_a_wider_one_is_cut() {
        let Some(adapter) = test_adapter() else {
            return;
        };
        let max = adapter.limits().max_texture_dimension_2d;
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, (max, 64)) else {
            return;
        };
        let depth = r.depth_view.clone();
        r.resize(max + 1, 64);
        assert_eq!(r.depth_view, depth, "the same size keeps its targets");
        frame(&mut r);
        assert_eq!(r.screen_size(), (max as f32, 64.0));
        assert_eq!(*errors.lock().unwrap(), Vec::<String>::new());
    }

    /// The headless list of errors gives way to the window's handler.
    #[test]
    fn what_the_card_has_no_room_for_is_an_error_and_no_panic() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let Some(adapter) = test_adapter() else {
            return;
        };
        let bsp = harbor(&fs);
        let max = size_of_val(&bsp.verts[..]) as u64 - 4;
        let desc = wgpu::DeviceDescriptor {
            required_features: super::super::gpu_caps::required_features(),
            required_limits: wgpu::Limits {
                max_buffer_size: max,
                ..super::super::gpu_caps::device_limits(&adapter)
            },
            ..Default::default()
        };
        let gpu = pollster::block_on(adapter.request_device(&desc)).unwrap();
        let (mut r, _) = Renderer::headless_on(gpu, &fs, false, 1, (64, 64));
        r.faults = GpuFaults::watch(&r.device);
        let e = r.load_world(&bsp, &fs).unwrap_err().to_string();
        assert!(e.starts_with("This map is too big"), "{e}");

        let desc = wgpu::BufferDescriptor {
            label: Some("too big"),
            size: max + 4,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        };
        for _ in 0..2 {
            let _ = r.device.create_buffer(&desc);
        }
        let logged: Vec<String> = r.faults.logged.lock().unwrap().iter().cloned().collect();
        assert!(
            logged.len() == 1 && logged[0].contains("too big"),
            "{logged:?}"
        );
        assert_eq!(r.faults.take(), None, "the game goes on");

        r.faults.error(&wgpu::Error::OutOfMemory {
            source: Box::new(std::fmt::Error),
        });
        assert_eq!(r.faults.take(), Some(GpuFault::OutOfMemory));
    }

    fn gray_tga(level: u8) -> Vec<u8> {
        let mut d = vec![0u8; 18];
        (d[2], d[12], d[14], d[16]) = (3, 2, 2, 8);
        d.extend([level; 4]);
        d
    }

    const IMAGE: &str = "gfx/a.tga";

    /// A search path with [`IMAGE`] of `level`.
    fn fs_with(level: u8) -> vcod_common::pk3::Pk3Fs {
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        fs.overlay(IMAGE, gray_tga(level));
        fs
    }

    /// One frame looking down +x from the origin.
    fn frame(r: &mut Renderer) {
        let fov = crate::camera::DEFAULT_FOV_DEG;
        r.render(
            super::super::Frame::new(Vec3::ZERO, (0.0, 0.0), fov, 1.0, 1.0),
            None,
        );
    }

    /// [`frame`]'s middle pixel.
    fn middle(r: &mut Renderer) -> [u8; 3] {
        r.set_gamma(1.0, 0);
        frame(r);
        drawn_middle(r)
    }

    fn drawn_middle(r: &Renderer) -> [u8; 3] {
        let (w, h, px) = r.read_offscreen().unwrap();
        let at = 4 * (h / 2 * w + w / 2) as usize;
        [px[at], px[at + 1], px[at + 2]]
    }

    fn fx_quad() -> crate::fx::sim::FxQuad {
        crate::fx::sim::FxQuad {
            blast: 0,
            verts: [
                [50.0, 40.0, 40.0],
                [50.0, -40.0, 40.0],
                [50.0, -40.0, -40.0],
                [50.0, 40.0, -40.0],
            ],
            uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            rgba: [[1.0; 4]; 4],
            shader: IMAGE.into(),
            depth_hack: false,
        }
    }

    fn hud_quad() -> crate::hud::HudQuad {
        crate::hud::HudQuad {
            verts: [[0.0, 0.0], [64.0, 0.0], [64.0, 64.0], [0.0, 64.0]],
            uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            rgba: [1.0; 4],
            texture: IMAGE.into(),
        }
    }

    /// What a `vid_restart` with other antialiasing or a lost GPU builds.
    #[test]
    fn a_renderer_in_an_others_place_holds_its_levels_effects() {
        let fs = fs_with(0xe0);
        let Some((mut old, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        old.prewarm_marks(&fs, [IMAGE]);
        old.prewarm_fx(&fs, [IMAGE]);
        let mut held = || {
            let (mut new, _) = Renderer::headless_sized(&fs, false, 1, (64, 64)).unwrap();
            new.prewarm_as(&fs, &old.take_prewarmed());
            let held = (new.mark_shaders(), new.fx_images());
            old = new;
            held
        };
        assert_eq!(held(), (1, 1));
        assert_eq!(held(), (1, 1), "the third renderer");
        old.unload_world();
        assert_eq!(old.take_prewarmed().sprites.len(), 0, "the level is gone");
    }

    #[test]
    fn an_unloaded_level_takes_its_hud_and_fx_images_along() {
        let empty = vcod_common::pk3::Pk3Fs::empty();
        let Some((mut r, errors)) = Renderer::headless_sized(&empty, false, 1, (64, 64)) else {
            return;
        };
        let mut hud = |fs: &vcod_common::pk3::Pk3Fs| {
            r.unload_world();
            assert_eq!((r.fx_images(), r.hud_images()), (0, 0));
            r.prewarm_fx(fs, [IMAGE]);
            r.prewarm_hud(fs, &[IMAGE, "gfx/absent"].map(String::from).into());
            let warm = r.hud_images();
            r.set_hud_quads(fs, vec![hud_quad()], 0.0);
            assert_eq!((r.fx_images(), r.hud_images()), (1, 1));
            (warm, middle(&mut r))
        };
        let (0, bare) = hud(&empty) else {
            panic!("a missing image is kept from the quad that warns of it");
        };
        let (1, dark) = hud(&fs_with(0x20)) else {
            panic!("the image waits for its first frame");
        };
        let (_, light) = hud(&fs_with(0xe0));
        assert!(dark[0] < 0x60 && light[0] > 0xa0, "{dark:?} {light:?}");
        assert!(bare != dark && bare != light, "{bare:?}");
        assert!(errors.lock().unwrap().is_empty());
    }

    /// Retail at 800x600 (cod11-hud-protocol.md 8.4.1); CoD2 and CoD4 draw by Direct3D's rule.
    #[test]
    fn a_2d_box_covers_the_pixels_its_games_api_gives_it() {
        use vcod_common::game::Game;
        for game in [Game::Cod1, Game::Cod2, Game::Cod4] {
            let fs = vcod_common::pk3::Pk3Fs::empty_of(game);
            let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
                return;
            };
            // Columns and rows covered by a box of `side` from (`at`, `at`).
            let mut covered = |at: f32, side: f32| {
                let quad = crate::hud::HudQuad::rect([at, at, side, side], [1.0; 4], "white");
                r.set_hud_quads(&fs, vec![quad], 0.0);
                let white = middle(&mut r);
                let (w, _, px) = r.read_offscreen().unwrap();
                let lit = |x: usize, y: usize| px[4 * (y * w as usize + x)..][..3] == white;
                let span = |on: &dyn Fn(usize) -> bool| {
                    let mut hits = (0..64).filter(|&i| on(i));
                    let first = hits.next().unwrap();
                    (first, hits.last().unwrap())
                };
                (span(&|x| lit(x, 32)), span(&|y| lit(32, y)))
            };
            let rows = if game == Game::Cod1 {
                (21, 40)
            } else {
                (20, 39)
            };
            assert_eq!(covered(20.5, 20.0), ((20, 39), rows), "{game:?}");
            // No edge on a centre: every API agrees.
            assert_eq!(covered(20.25, 20.5), ((20, 40), (20, 40)), "{game:?}");
        }
    }

    /// `rgbGen const` and `blendFunc`, off a script a `.dds` name finds, a name's own blend and its
    /// 2D type's (pakuo01 `shadertypes/2d/`).
    #[test]
    fn a_2d_quad_draws_its_scripts_stages() {
        let mut fs = fs_with(0xff);
        let script = "gfx/red\n{\n{\nmap $whiteImage\nrgbGen const ( 1 0 0 )\nblendFunc add\n}\n\
            {\nmap gfx/a.tga\nblendFunc filter\nrgbGen const ( 1 0 1 )\n}\n}\n";
        fs.overlay("scripts/t.shader", script.as_bytes().to_vec());
        for (kind, keys) in [
            ("hud", "blendFunc blend\nalphaGen vertex\nrgbGen vertex"),
            ("hudadd", "blendFunc add\nalphaGen vertex\nrgbGen vertex"),
            ("scope", "blendFunc blend"),
        ] {
            let text = format!("{{\nnomipmaps\n{{\nmap clamp $texturename\n{keys}\n}}\n}}\n");
            fs.overlay(&format!("shadertypes/2d/{kind}.stype"), text.into_bytes());
            fs.overlay(&format!("gfx/{kind}@a.tga"), gray_tga(0xff));
        }
        let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        let quad = |texture: &str, rgba| crate::hud::HudQuad {
            rgba,
            texture: texture.into(),
            ..hud_quad()
        };
        r.set_gamma(1.0, 0);
        let cyan = quad("white", [0.0, 1.0, 1.0, 1.0]);
        r.set_hud_quads(&fs, vec![cyan, quad("gfx/red.dds", [1.0; 4])], 0.0);
        assert_eq!(middle(&mut r), [0xff, 0, 0xff], "red added, green filtered");
        let grey = |a| [0.4, 0.4, 0.4, a];
        for (texture, alpha, want) in [
            ("white", 0.25, [0x66, 0x40, 0x40]),
            ("$opaque:white", 0.25, [0x66; 3]),
            ("$cutout:white", 0.25, [0x66, 0x33, 0x33]),
            ("$cutout:white", 0.75, [0x66; 3]),
            ("$screen:white", 0.25, [0xa3, 0x85, 0x85]),
            ("$sum:white", 0.25, [0xcc, 0x99, 0x99]),
            ("gfx/hud@a.tga", 0.25, [0x66, 0x40, 0x40]),
            ("gfx/hudadd@a.tga", 0.25, [0xcc, 0x99, 0x99]),
            ("gfx/scope@a.tga", 0.25, [0xff; 3]),
        ] {
            let under = quad("$opaque:white", [0.2, 0.2, 0.4, 1.0]);
            r.set_hud_quads(&fs, vec![under, quad(texture, grey(alpha))], 0.0);
            let got = middle(&mut r);
            let off = |(a, b): (&u8, &u8)| a.abs_diff(*b) > 1;
            assert!(
                !got.iter().zip(&want).any(off),
                "{texture} {alpha}: {got:x?}"
            );
        }
        assert!(errors.lock().unwrap().is_empty());
    }

    /// `headicon.stype` says `nopicmip`; an icon without a type shrinks to its mean.
    #[test]
    fn a_typed_head_icon_keeps_its_texels_under_r_picmip() {
        let mut halves = gray_tga(0);
        halves[18..].copy_from_slice(&[0, 0xff, 0, 0xff]);
        let mut fs = fs_with(0);
        fs.overlay(IMAGE, halves.clone());
        fs.overlay("gfx/headicon@a.tga", halves);
        let stype =
            "{\nnopicmip\n{\nmap clamp $texturename\nblendFunc blend\nrgbGen vertex\n}\n}\n";
        fs.overlay("shadertypes/2d/headicon.stype", stype.as_bytes().to_vec());
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        r.set_gamma(1.0, 0);
        r.textures.picmip = 1;
        let mut left = |shader: &str| {
            let mut icon = fx_quad();
            icon.shader = shader.into();
            r.set_fx_quads(&fs, vec![icon], 1.0);
            frame(&mut r);
            let (w, _, px) = r.read_offscreen().unwrap();
            px[4 * (32 * w as usize + 12)]
        };
        assert_eq!((left(IMAGE), left("gfx/headicon@a.tga")), (0x7f, 0));
    }

    /// `GL_Cull` (CoDMP.exe 0x4d5670) by the words of 0x4fafa0..0x4fb02a, and a shader without a
    /// script (0x4fc50c). Each corner keeps its colour whichever way round the quad goes.
    #[test]
    fn an_effects_quad_culls_as_its_shader_says() {
        let mut fs = fs_with(0xe0);
        let script = ["", "cull none", "cull back"].map(|cull| {
            let name = cull.replace(' ', "_");
            format!("gfx/{name}\n{{\n{cull}\n{{\nmap gfx/a.tga\nrgbGen vertex\n}}\n}}\n")
        });
        fs.overlay("scripts/t.shader", script.concat().into_bytes());
        let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        let clear = middle(&mut r);
        for (shader, front, behind) in [
            ("gfx/", true, false),
            ("gfx/cull_back", false, true),
            ("gfx/cull_none", true, true),
            (IMAGE, true, true),
        ] {
            for (turned, drawn) in [(false, front), (true, behind)] {
                let mut quad = fx_quad();
                quad.shader = shader.into();
                // its lower side darker
                for c in [2, 3] {
                    quad.rgba[c] = [0.25, 0.25, 0.25, 1.0];
                }
                if turned {
                    quad.verts.reverse();
                    quad.rgba.reverse();
                }
                r.set_fx_quads(&fs, vec![quad], 1.0);
                let what = format!("{shader}, turned {turned}");
                assert_eq!(middle(&mut r) != clear, drawn, "{what}");
                let (w, _, px) = r.read_offscreen().unwrap();
                let [upper, lower] = [20, 44].map(|y| px[4 * (y * w as usize + 32)]);
                assert_eq!(upper > lower, drawn, "{what}: {upper} to {lower}");
            }
        }
        assert!(errors.lock().unwrap().is_empty());
    }

    /// efx-grammar.md 3, `depthHack`.
    #[test]
    fn a_depth_hack_element_lies_over_what_stands_before_it() {
        use crate::fx::sim::{FxSystem, Play, SpawnAt};
        let mut fs = fs_with(0xe0);
        let wall = "gfx/wall\n{\n{\nmap gfx/a.tga\nrgbGen const ( 0 0 1 )\n}\n}\n";
        fs.overlay("scripts/t.shader", wall.as_bytes().to_vec());
        let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        let mut glow = |flags: &str| {
            let efx = format!(
                "Particle\n{{\nflags {flags}\nlife 1000\nsize\n{{\nstart 40\n}}\n\
                 shaders\n[\n{IMAGE}\n]\n}}\n"
            );
            let mut fx = FxSystem::new();
            let pos = Vec3::X * 50.0;
            fx.insert("fx/a.efx", crate::fx::efx::parse(efx.as_bytes()));
            fx.play(&fs, &Play::at("fx/a.efx", SpawnAt::Point { pos }), 0.0);
            let mut quads = fx.build_quads(Vec3::ZERO, Vec3::NEG_Y, Vec3::Z, 0.1);
            assert_eq!(quads.len(), 1);
            let mut wall = fx_quad();
            wall.shader = "gfx/wall".into();
            wall.verts.iter_mut().for_each(|v| v[0] = 20.0);
            quads.push(wall);
            r.set_fx_quads(&fs, quads, 0.1);
            middle(&mut r)
        };
        assert_eq!(glow("useAlpha"), [0xe0, 0, 0], "behind the wall (BGR)");
        assert!(glow("useAlpha depthHack")[1] > 0x60, "over the wall");
        assert!(errors.lock().unwrap().is_empty());
    }

    #[test]
    fn an_unloaded_level_leaves_no_effect_fog_or_look() {
        let fs = fs_with(0xe0);
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        let clear = middle(&mut r);
        r.set_fx_quads(&fs, vec![fx_quad()], 1.0);
        r.set_fx_lights(&[crate::fx::sim::FxLight {
            pos: [50.0, 0.0, 0.0],
            radius: 200.0,
            rgb: [1.0; 3],
        }]);
        r.set_level_look(Some(super::super::LevelLook::default()));
        r.set_fog(
            Some(vcod_common::net::protocol::FogParams {
                density: 0.0,
                near: 10.0,
                far: 1000.0,
                start: 0.0,
                color: [1.0, 0.0, 0.0],
                fade_ms: 0,
            }),
            0.0,
        );
        assert_ne!(middle(&mut r), clear);
        assert!(r.census.get().fx > 0);
        r.unload_world();
        assert_eq!(middle(&mut r), clear);
        assert_eq!(r.census.get().fx, 0);
        assert!(r.level.look.is_none() && r.level.scene_lights.is_empty());
    }

    /// `cloud_snowflake01`'s levels grow denser as they shrink, so its own 4x anisotropy draws
    /// thinner rain than the common 2x (cod4-effects.md 5).
    #[test]
    fn a_cloud_filters_as_its_texture_says() {
        use vcod_common::material::{
            ImageRef, MaterialLib, TexFilter, TexSemantic, TextureBinding,
        };
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        for level in 0..7u8 {
            let side = 64u8 >> level;
            let mut d = vec![0u8; 18];
            (d[2], d[12], d[14], d[16]) = (3, side, side, 8);
            d.resize(18 + usize::from(side) * usize::from(side), 1 << level);
            fs.overlay(&format!("flake#{level}.tga"), d);
        }
        let script = b"flake\n{\n{\nmap flake#0.tga\nblendFunc add\n}\n}\n";
        fs.overlay("scripts/a.shader", script.to_vec());
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        r.set_gamma(1.0, 0);
        r.set_texture_filter(texture_settings::Filters::cod4(None, 1, 4));
        let (right, up) = (Vec3::NEG_Y, Vec3::Z);
        let flakes = crate::fx::cod2_cloud::FxCloud::new(
            Vec3::X * 200.0,
            Vec3::NEG_Z,
            (100.0, 10.0, 80.0),
            0.0,
            Vec3::Z,
            [1.0; 4],
            "flake".into(),
            (right, up),
        );
        let list = vec![flakes];
        let clouds = crate::fx::cod2_cloud::Clouds { list, right, up };
        let light = |r: &mut Renderer| {
            frame(r);
            let (.., px) = r.read_offscreen().unwrap();
            px.iter().map(|&b| i64::from(b)).sum::<i64>()
        };
        let empty = light(&mut r);
        let mut flakes_at = |filter| {
            let mut m = r.shader_lib.get("flake").unwrap().clone();
            m.textures = vec![TextureBinding {
                semantic: TexSemantic::Color,
                image: ImageRef::Path("flake#0.tga".into()),
                filter,
            }];
            r.shader_lib = MaterialLib::from_materials([(m, None)], 0);
            r.set_fx_quads(&fs, Vec::new(), 1.0);
            r.set_fx_clouds(&fs, None, &clouds, 1.0);
            light(&mut r) - empty
        };
        let (common, own) = (
            flakes_at(TexFilter::Common),
            flakes_at(TexFilter::Aniso4Trilinear),
        );
        assert!(own > 0 && own * 4 < common * 3, "{own} of {common}");
    }

    /// cod4-world.md 9.11: a CoD4 name's `$mip:` reads the one level nearest the quad's size, its
    /// `$nearest:` one texel.
    #[test]
    fn a_cod4_hud_image_filters_as_its_material_says() {
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        let tga = |w: u8, h: u8, px: Vec<u8>| {
            let mut d = vec![0u8; 18];
            (d[2], d[12], d[14], d[16]) = (3, w, h, 8);
            d.extend(px);
            d
        };
        fs.overlay("page#1.tga", tga(128, 128, vec![0x20; 128 * 128]));
        fs.overlay("page#2.tga", tga(64, 64, vec![0xe0; 64 * 64]));
        fs.overlay("pair.tga", tga(2, 1, vec![0x20, 0xe0]));
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        r.set_gamma(1.0, 0);
        r.set_texture_filter(texture_settings::Filters::cod4(None, 1, 16));
        let mut drawn = |name: &str, side: f32| {
            let quad = crate::hud::HudQuad::rect([0.0, 0.0, side, side], [1.0; 4], name);
            r.set_hud_quads(&fs, vec![quad], 0.0);
            middle(&mut r)[0]
        };
        let (dark, light) = (drawn("page#1.tga", 64.0), drawn("page#2.tga", 64.0));
        assert!(dark < 0x60 && light > 0xa0, "{dark:#x} {light:#x}");
        assert_eq!(drawn("$mip:page#1.tga", 64.0), light, "at half its size");
        assert_eq!(drawn("$mip:page#1.tga", 96.0), dark, "at three quarters");
        let between = drawn("pair.tga", 64.0);
        assert!(between > dark && between < light, "{between:#x}");
        assert_eq!(drawn("$nearest:pair.tga", 64.0), light);
    }

    /// A 2 by 2 image of one gray and one alpha.
    fn rgba_tga(level: u8, alpha: u8) -> Vec<u8> {
        let mut d = vec![0u8; 18];
        (d[2], d[12], d[14], d[16], d[17]) = (2, 2, 2, 32, 8);
        d.extend([level, level, level, alpha].repeat(4));
        d
    }

    /// The gray the middle 8 by 8 pixels all share; a dither or a hole panics.
    fn flat_middle(r: &mut Renderer, what: &str) -> i32 {
        r.set_gamma(1.0, 0);
        frame(r);
        let (w, h, px) = r.read_offscreen().unwrap();
        let mut seen: Vec<u8> = (0..64)
            .map(|i| px[4 * ((h / 2 - 4 + i / 8) * w + w / 2 - 4 + i % 8) as usize])
            .collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 1, "{what}: {seen:?}");
        i32::from(seen[0])
    }

    /// Half of the way to black in the middle of the tests' triangle: GL_NV_fog_distance measures
    /// at its corners, 229, 229 and 304 units off, and 248 comes out there. Density 1 is linear.
    fn black_fog(density: f32) -> vcod_common::net::protocol::FogParams {
        vcod_common::net::protocol::FogParams {
            density,
            near: 0.0,
            far: 496.0,
            start: 0.0,
            color: [0.0; 3],
            fade_ms: 0,
        }
    }

    /// The submodel of all of `two_cell_world`'s soups.
    fn whole_model() -> bsp::Model {
        bsp::Model {
            mins: [-100.0; 3],
            maxs: [100.0; 3],
            first_soup: 0,
            num_soups: 3,
            first_brush: 0,
            num_brushes: 0,
            partitions: (0, 0),
        }
    }

    /// One lightmapped wall under a script or a pak4 `.stype`, at the default single sample.
    #[test]
    fn a_world_surface_draws_its_stages_blends() {
        let stype = |keys: &str| {
            format!(
                "{{\n{{\nmap $texturename\nrgbGen exactVertex\n{keys}\nnextbundle\nmap $lightmap\n}}\n}}\n"
            )
        };
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        let lit = "{\nmap $lightmap\nblendFunc filter\n}\n";
        let base = "{\nmap wall.tga\nrgbGen exactVertex\n}\n";
        let scripts = [
            ("pair", format!("{base}{lit}")),
            (
                "sky",
                "surfaceparm sky\nskyparms env/t 512 -\n{\nmap glow.tga\nblendFunc add\nrgbGen identity\n}\n"
                    .to_string(),
            ),
            (
                "window",
                format!("{base}{lit}{{\nmap glow.tga\nblendFunc add\nrgbGen identity\n}}\n"),
            ),
            (
                "flag",
                format!(
                    "{{\nmap wall.tga\nrgbGen exactVertex\nnextbundle\nmap half.tga\n}}\n{lit}"
                ),
            ),
            ("tint", "{\nmap half.tga\nblendFunc filter\n}\n".to_string()),
            (
                "env",
                format!(
                    "{base}{{\nmap half.tga\nblendFunc GL_ONE_MINUS_SRC_ALPHA GL_SRC_ALPHA\nrgbGen identity\n}}\n"
                ),
            ),
        ];
        let text: String = scripts
            .iter()
            .map(|(n, b)| format!("{n}\n{{\n{b}}}\n"))
            .collect();
        fs.overlay("scripts/t.shader", text.into_bytes());
        for (path, image) in [
            ("wall.tga", rgba_tga(200, 255)),
            ("glow.tga", rgba_tga(40, 255)),
            ("half.tga", rgba_tga(128, 64)),
            ("metal_masked@thin.tga", rgba_tga(200, 100)),
            ("metal_masked@thick.tga", rgba_tga(200, 160)),
            ("decal@stain.tga", rgba_tga(200, 128)),
        ] {
            fs.overlay(path, image);
        }
        for side in crate::sky::AXIS_SUFFIX {
            fs.overlay(&format!("env/t_{side}.tga"), rgba_tga(200, 255));
        }
        fs.overlay(
            "shadertypes/world/metal_masked.stype",
            stype("alphaFunc GE128\ndepthWrite").into_bytes(),
        );
        fs.overlay(
            "shadertypes/world/decal.stype",
            format!("{{\npolygonOffset\n{}", &stype("blendFunc blend")[2..]).into_bytes(),
        );
        let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        let clear = flat_middle(&mut r, "no map");
        let mut world = vcod_common::vis::two_cell_world();
        // windowed, the load doubles it to half of white
        world.lightmaps = vec![vec![64; 3 * bsp::LIGHTMAP_SIZE * bsp::LIGHTMAP_SIZE]];
        world.soups[2].lightmap = 0;
        // a map of sky alone does not load
        world.materials.push(world.materials[0].clone());
        world.soups[0].material = 1;
        world.models = vec![whole_model()];
        for (v, pos) in world.verts[3..6].iter_mut().zip([
            [50.0, 200.0, -100.0],
            [50.0, 0.0, 300.0],
            [50.0, -200.0, -100.0],
        ]) {
            v.pos = pos;
        }
        for (name, want) in [
            ("pair", 100),
            ("window", 140),
            ("flag", 50),
            ("tint", clear / 2),
            ("env", 146),
            ("metal_masked@thin", clear),
            ("metal_masked@thick", 100),
            ("decal@stain", (100 + clear) / 2),
        ] {
            world.materials[0].name = name.into();
            r.load_world(&world, &fs).unwrap();
            let got = flat_middle(&mut r, name);
            assert!((got - want).abs() <= 2, "{name}: {got}, not {want}");
        }
        for (name, density, want) in [
            ("pair", 1.0, 50),
            ("flag", 1.0, 25),
            ("sky", 1.0, 240),
            ("sky", 0.5, 240),
        ] {
            world.materials[0].name = name.into();
            r.load_world(&world, &fs).unwrap();
            r.set_fog(Some(black_fog(density)), 0.0);
            let got = flat_middle(&mut r, name);
            assert!(
                (got - want).abs() <= 2,
                "{name} in fog {density}: {got}, not {want}"
            );
        }
        for v in &mut world.verts[3..6] {
            v.pos = v.pos.map(|c| c * 2000.0);
        }
        world.materials[0].name = "pair".into();
        r.load_world(&world, &fs).unwrap();
        assert_eq!(flat_middle(&mut r, "far"), 100, "100,000 units off");
        assert!(errors.lock().unwrap().is_empty());
    }

    fn root_bone() -> vcod_common::model::Bone {
        vcod_common::model::Bone {
            name: "tag_origin".into(),
            parent: -1,
            pos: Vec3::ZERO,
            rot: glam::Quat::IDENTITY,
            local_pos: Vec3::ZERO,
            local_rot: glam::Quat::IDENTITY,
            hit_mins: Vec3::ZERO,
            hit_maxs: Vec3::ZERO,
            hit_location: 0,
        }
    }

    /// A triangle around the view axis; `indices` 2, 1, 0 face the eye.
    fn shell(material: usize, indices: [u16; 3]) -> Surface {
        Surface {
            verts: [
                [0.0, 200.0, -100.0],
                [0.0, 0.0, 300.0],
                [0.0, -200.0, -100.0],
            ]
            .map(|pos| Vertex {
                pos,
                normal: [0.0; 3],
                uv: [0.0; 2],
                bone_indices: [0; 4],
                bone_weights: [1.0, 0.0, 0.0, 0.0],
                color: [255; 4],
                tangent: [0.0; 3],
                binormal: [0.0; 3],
            })
            .to_vec(),
            indices: indices.to_vec(),
            material,
            tiles: false,
        }
    }

    fn skin(name: &str, surfaces: Vec<Surface>, materials: &[&str]) -> Model {
        Model {
            name: name.into(),
            bones: vec![root_bone()],
            lods: vec![Lod {
                name: name.into(),
                dist: 0.0,
                surfaces,
                materials: materials.iter().map(|m| m.to_string()).collect(),
            }],
            collision: Vec::new(),
        }
    }

    /// cod2-materials.md 9.17. Each thing's left and top edge lies a quarter of a pixel past the
    /// middle, on 64 pixels of 90 degrees.
    #[test]
    fn a_direct3d_games_scene_and_gun_lie_half_a_pixel_right_and_down() {
        use vcod_common::game::Game;
        const UNITS_A_PIXEL: f32 = 50.0 / 32.0;
        let edge = -0.25 * UNITS_A_PIXEL;
        for (game, scene) in [(Game::Cod1, 32), (Game::Cod2, 33), (Game::Cod4, 33)] {
            let mut fs = vcod_common::pk3::Pk3Fs::empty_of(game);
            fs.overlay(IMAGE, gray_tga(0xff));
            let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
                return;
            };
            r.set_gamma(1.0, 0);
            let mut world = vcod_common::vis::two_cell_world();
            world.models = vec![whole_model()];
            r.load_world(&world, &fs).unwrap();
            let mut corner = shell(0, [2, 1, 0]);
            for (v, pos) in corner.verts.iter_mut().zip([
                [0.0, edge, -90.0],
                [0.0, edge, edge],
                [0.0, -90.0, edge],
            ]) {
                v.pos = pos;
            }
            r.set_viewmodel(&fs, &[Arc::new(skin("gun", vec![corner], &[IMAGE]))]);
            // the first column and row the thing changes
            let bare = std::cell::OnceCell::new();
            let first = |r: &mut Renderer, gun: bool| {
                let vm = gun.then(|| VmDraw {
                    transform: crate::cod2_viewmodel::view_axes()
                        * glam::Mat4::from_translation(Vec3::X * 50.0),
                    light_origin: Vec3::ZERO,
                    fov_x: 90.0,
                    bone_sets: vec![vec![glam::Mat4::IDENTITY]],
                });
                r.render(Frame::new(Vec3::ZERO, (0.0, 0.0), 90.0, 1.0, 1.0), vm);
                let (w, _, px) = r.read_offscreen().unwrap();
                let bare = bare.get_or_init(|| px.clone());
                let changed = (px.chunks(4).zip(bare.chunks(4)).enumerate())
                    .filter(|(_, (a, b))| a != b)
                    .map(|(i, _)| (i as u32 % w, i as u32 / w));
                changed.reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
            };
            assert_eq!(first(&mut r, false), None);
            assert_eq!(
                first(&mut r, true),
                Some((scene, scene)),
                "{game:?}, the gun"
            );
            let mut quad = fx_quad();
            quad.verts = [
                [50.0, edge, -90.0],
                [50.0, -90.0, -90.0],
                [50.0, -90.0, edge],
                [50.0, edge, edge],
            ];
            r.set_fx_quads(&fs, vec![quad], 1.0);
            assert_eq!(
                first(&mut r, false),
                Some((scene, scene)),
                "{game:?}, the scene"
            );
            r.set_fx_quads(&fs, Vec::new(), 1.0);
            let mut quad = hud_quad();
            quad.verts = [[32.25, 32.25], [64.0, 32.25], [64.0, 64.0], [32.25, 64.0]];
            r.set_hud_quads(&fs, vec![quad], 1.0);
            assert_eq!(first(&mut r, false), Some((32, 32)), "{game:?}, the 2D");
            assert!(errors.lock().unwrap().is_empty());
        }
    }

    /// The middle pixel's gray with `gun` for the view weapon, 50 units off, and nothing else.
    fn in_hand(r: &mut Renderer, fs: &vcod_common::pk3::Pk3Fs, gun: Arc<Model>) -> u8 {
        r.set_dynamic_models(&[]);
        r.set_viewmodel(fs, &[gun]);
        let vm = VmDraw {
            transform: crate::cod2_viewmodel::view_axes()
                * glam::Mat4::from_translation(Vec3::X * 50.0),
            light_origin: Vec3::ZERO,
            fov_x: 80.0,
            bone_sets: vec![vec![glam::Mat4::IDENTITY]],
        };
        let f = Frame::new(Vec3::ZERO, (0.0, 0.0), 80.0, r.aspect(), 0.0);
        r.render(f, Some(vm));
        drawn_middle(r)[0]
    }

    /// A helmet is two shells on the same vertices, the inner one wound and lit inwards.
    /// Each model draws as an entity, then as the view weapon.
    #[test]
    fn a_model_draws_its_outer_shell() {
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        let mut text = String::new();
        for (n, cull, level) in [
            ("outer", "", 200),
            ("inner", "", 40),
            ("sheet", "cull none\nnofog", 90),
        ] {
            fs.overlay(&format!("skins/{n}.tga"), rgba_tga(level, 255));
            text +=
                &format!("skins/{n}\n{{\n{cull}\n{{\nmap skins/{n}.tga\nrgbGen identity\n}}\n}}\n");
        }
        fs.overlay("scripts/t.shader", text.into_bytes());
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        let fog = std::cell::Cell::new(false);
        let mut shot = |name: &str, surfaces: Vec<Surface>| {
            let model = skin(name, surfaces, &["outer.tga", "inner.tga", "sheet.tga"]);
            let gun = Arc::new(model.clone());
            let model = r.upload_dynamic_model(&fs, &model).unwrap();
            r.set_dynamic_models(&[super::super::DynamicModelInstance {
                model,
                transform: glam::Mat4::from_translation(Vec3::X * 50.0),
                bones: None,
                light_origin: Vec3::ZERO,
                shader_time: None,
                lod_scale: 0.0,
                white: false,
            }]);
            if fog.get() {
                r.set_fog(Some(black_fog(1.0)), 0.0);
            }
            let world = middle(&mut r)[0];
            [world, in_hand(&mut r, &fs, gun)]
        };
        // counterclockwise from the eye, then from behind
        let (front, back) = ([2, 1, 0], [0, 1, 2]);
        assert_eq!(
            shot("helmet", vec![shell(0, front), shell(1, back)]),
            [200; 2]
        );
        assert_eq!(shot("sheet", vec![shell(2, back)]), [90; 2], "`cull none`");
        fog.set(true);
        assert_eq!(shot("fogged", vec![shell(0, front)]), [100; 2]);
        assert_eq!(shot("clear", vec![shell(2, front)]), [90; 2], "`nofog`");
    }

    /// cod4-effects.md 21.1: the entity's own instance poses a hole on it.
    #[test]
    fn a_hole_moves_with_its_entity() {
        use crate::marks::{MarkBody, MarkEntity, MarkRequest, tests::with_brushes};
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        let mut text = String::new();
        for (n, level) in [("sheet", 90), ("mc/hole", 200)] {
            fs.overlay(&format!("skins/{n}.tga"), rgba_tga(level, 255));
            text += &format!(
                "skins/{n}
{{
cull none
{{
map skins/{n}.tga
rgbGen identity
}}
}}
"
            );
        }
        fs.overlay("scripts/t.shader", text.into_bytes());
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        r.marks.load(with_brushes(0), Vec::new());
        let sheet = skin("sheet", vec![shell(0, [0, 1, 2])], &["sheet.tga"]);
        let handle = r.upload_dynamic_model(&fs, &sheet).unwrap();
        let hole = MarkRequest {
            shader: "wc/hole".into(),
            origin: Vec3::X * 50.0,
            dir: Vec3::NEG_X,
            orientation: 0.0,
            rgba: [1.0; 4],
            fade: crate::marks::Fade::Alpha,
            radius: 8.0,
            life_ms: None,
            entity: Some(70),
        };
        let parts = [crate::cod4_fly::Part {
            marks: Some(0x20),
            ..Default::default()
        }];
        let still = glam::Mat4::IDENTITY;
        let aside = glam::Mat4::from_translation(Vec3::Y * 20.0);
        let frames = [
            ("shot", still, still, vec![hole], None, 200),
            ("moved", aside, still, vec![], None, 90),
            ("back", still, still, vec![], None, 200),
            (
                "its bone moved",
                glam::Mat4::IDENTITY,
                aside,
                vec![],
                None,
                90,
            ),
            ("gone", still, still, vec![], Some(70), 90),
        ];
        for (what, by, bone, requests, gone, want) in frames {
            r.set_dynamic_models(&[super::super::DynamicModelInstance {
                model: handle,
                transform: glam::Mat4::from_translation(Vec3::X * 50.0) * by,
                bones: Some(vec![bone]),
                light_origin: Vec3::ZERO,
                shader_time: None,
                lod_scale: 0.0,
                white: false,
            }]);
            let state = |n: u32| {
                (n == 70).then_some(MarkEntity {
                    body: MarkBody::Model {
                        model: &sheet,
                        parts: &parts,
                        instance: 0,
                    },
                    hidden: [0; 4],
                })
            };
            r.mark_entities(&fs, &requests, 1.0, gone.into_iter(), &state);
            r.set_marks(&fs, &requests, &[], 1.0, true);
            assert_eq!(middle(&mut r)[0], want, "{what}");
        }
    }

    #[test]
    fn a_skin_takes_its_entitys_colour() {
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        let gens = [("entity", [0, 200]), ("oneMinusEntity", [200, 0])];
        let mut text = String::new();
        for (word, _) in gens {
            fs.overlay(&format!("skins/{word}.tga"), rgba_tga(200, 255));
            text += &format!("skins/{word}\n{{\n{{\nmap skins/{word}.tga\nrgbGen {word}\n}}\n}}\n");
        }
        fs.overlay("scripts/t.shader", text.into_bytes());
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        for (word, want) in gens {
            let model = Arc::new(skin(
                word,
                vec![shell(0, [2, 1, 0])],
                &[&format!("{word}.tga")],
            ));
            let handle = r.upload_dynamic_model(&fs, &model).unwrap();
            let transform = glam::Mat4::from_translation(Vec3::X * 50.0);
            let drawn = [false, true].map(|white| {
                r.set_dynamic_models(&[super::super::DynamicModelInstance {
                    model: handle,
                    transform,
                    bones: None,
                    light_origin: Vec3::ZERO,
                    shader_time: None,
                    lod_scale: 0.0,
                    white,
                }]);
                middle(&mut r)[0]
            });
            assert_eq!(drawn, want, "{word} on a prop and on a player");
            assert_eq!(in_hand(&mut r, &fs, model), want[1], "{word} in hand");
        }
    }

    #[test]
    fn a_view_weapon_outlives_the_map_but_not_the_search_path() {
        use vcod_common::pk3::Pk3Fs;
        let root = tempfile::tempdir().unwrap();
        let (main, game) = (root.path().join("main"), root.path().join("mods/m"));
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(root.path().join("zone")).unwrap();
        for (iwd, level) in [
            (main.join("iw_00.iwd"), 0x20),
            (game.join("m.iwd"), 0xe0),
            (game.join("own.iwd"), 0x80),
        ] {
            let bytes = vcod_common::testing::pk3_with(&[(IMAGE, &gray_tga(level))]);
            std::fs::write(iwd, bytes).unwrap();
        }
        std::fs::write(game.join("loose.iwi"), "loose").unwrap();
        let sum = |iwd: std::path::PathBuf| {
            let crcs = vcod_common::pak_checksum::entry_crcs(std::fs::File::open(iwd).unwrap());
            vcod_cod4::net::pure::iwd_checksum(&crcs.unwrap(), 0)
        };
        let (stock, m) = (sum(main.join("iw_00.iwd")), sum(game.join("m.iwd")));
        let own = sum(game.join("own.iwd"));
        // On `fs_game`, with a server's `sv_iwds`.
        let open = |fs_game: &str, iwds: &[i32]| {
            let list: Vec<String> = iwds.iter().map(i32::to_string).collect();
            let at = crate::cod4_fly::ServerPath {
                fs_game: Some(fs_game.into()),
                iwds: vcod_common::pk3::ServerPaks::of(
                    &format!("\\sv_iwds\\{}", list.join(" ")),
                    vcod_common::game::Game::Cod4,
                ),
            };
            crate::cod4_fly::open_level_fs(&root.path().into(), &at, None).unwrap()
        };
        let mut fs = open("", &[]);
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        let vertex = |y: f32, z: f32| Vertex {
            pos: [10.0, y, z],
            normal: [-1.0, 0.0, 0.0],
            uv: [0.0; 2],
            bone_indices: [0; 4],
            bone_weights: [1.0, 0.0, 0.0, 0.0],
            color: [255; 4],
            tangent: [0.0; 3],
            binormal: [0.0; 3],
        };
        let gun = Arc::new(Model {
            name: "gun".into(),
            bones: vec![root_bone()],
            lods: vec![Lod {
                name: "gun".into(),
                dist: 0.0,
                surfaces: vec![Surface {
                    verts: vec![vertex(0.0, 0.0), vertex(1.0, 0.0), vertex(0.0, 1.0)],
                    indices: vec![0, 1, 2],
                    material: 0,
                    tiles: false,
                }],
                materials: vec!["$gun".into()],
            }],
            collision: Vec::new(),
        });
        let mut change = |r: &mut Renderer, to: Pk3Fs| {
            crate::cod4_fly::swap_fs(&mut fs, to, Some(r));
            r.unload_world();
            r.set_viewmodel(&fs, std::slice::from_ref(&gun));
            r.viewmodel_first_uses()
        };
        assert_eq!(change(&mut r, open("", &[])), 1);
        assert_eq!(change(&mut r, open("", &[])), 1, "uploaded again");
        assert_eq!(change(&mut r, open("", &[stock])), 1, "the same files");
        assert_eq!(change(&mut r, open("mods/m", &[])), 2, "a mod's path");
        // The lists alone: every pak but not the loose file, then a pak less.
        assert_eq!(change(&mut r, open("mods/m", &[stock, m, own])), 3);
        assert_eq!(change(&mut r, open("mods/m", &[stock, m])), 4);
        assert_eq!(change(&mut r, open("mods/m", &[stock, m])), 4);
    }
}
