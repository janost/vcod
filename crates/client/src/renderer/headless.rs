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

/// The adapter a headless test or probe draws on, `None` when the machine
/// has none that meets the renderer's requirements
/// (`gpu_caps::check_adapter`, which GL fails), which [`REQUIRE_GPU`]
/// turns into a panic.
pub(crate) fn test_adapter() -> Option<wgpu::Adapter> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let why = match pollster::block_on(instance.request_adapter(&Default::default())) {
        Err(_) => "no adapter".to_string(),
        Ok(a) => {
            let info = a.get_info();
            if let Err(e) = super::gpu_caps::check_adapter(&a) {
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

/// The device `desc` asks of `adapter`; one it refuses is a [`skip`].
fn device_of(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor,
) -> Option<(wgpu::Device, wgpu::Queue)> {
    pollster::block_on(adapter.request_device(desc))
        .map_err(|e| skip(&format!("the adapter gives no device: {e}")))
        .ok()
}

/// A device off [`test_adapter`] with the renderer's required features and
/// limits.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let adapter = test_adapter()?;
    let desc = wgpu::DeviceDescriptor {
        required_features: super::gpu_caps::required_features(),
        required_limits: super::device_limits(&adapter),
        ..Default::default()
    };
    device_of(&adapter, &desc)
}

impl Renderer {
    /// [`Renderer::new`] without a window: the same device features, limits
    /// and build, drawing into an offscreen target of the swapchain's format,
    /// `width` by `height` (each row a multiple of 64 pixels for a test's
    /// readback). `None` without an adapter that has BC textures. The
    /// headless probes pose their bodies through it, as the tests do.
    pub(crate) fn headless_sized(
        fs: &dyn AssetSource,
        hdr: bool,
        samples: u32,
        (width, height): (u32, u32),
    ) -> Option<(Renderer, Errors)> {
        let adapter = test_adapter()?;
        let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let desc = wgpu::DeviceDescriptor {
            label: Some("pipeline check device"),
            required_features: super::gpu_caps::required_features()
                | (adapter.features() & wgpu::Features::TIMESTAMP_QUERY)
                | (adapter.features() & crate::frame_prof::extra_features())
                | (adapter.features() & crate::frame_prof::frag_features())
                | (adapter.features() & crate::frame_prof::group_features())
                | (adapter.features() & wgpu::Features::SHADER_EARLY_DEPTH_TEST),
            required_limits: super::device_limits(&adapter),
            ..Default::default()
        };
        let (device, queue) = device_of(&adapter, &desc)?;
        let errors = Errors::default();
        let sink = errors.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            sink.lock().unwrap().push(e.to_string());
        }));
        // the scene's format, as a window takes where its surface allows,
        // so an identity gamma ramp skips the gamma pass here too
        let format = super::SCENE_FORMAT;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pipeline check target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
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
            Target::Offscreen(target),
            config,
            timestamps,
            fs,
            hdr,
            TextureSettings::default(),
            samples,
        );
        Some((r, errors))
    }

    /// The offscreen target's last frame: `(width, height, BGRA bytes)`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn read_offscreen(&self) -> Option<(u32, u32, Vec<u8>)> {
        let Target::Offscreen(t) = &self.target else {
            return None;
        };
        let (w, h) = (t.width(), t.height());
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("offscreen readback"),
            size: u64::from(w * h * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            t.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
            },
            t.size(),
        );
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let mut bytes = buf.slice(..).get_mapped_range().ok()?.to_vec();
        // RGBA to BGRA; alpha as an opaque swapchain shows it, whatever the
        // 2D's blends wrote there when no gamma pass set it to 1
        for px in bytes.as_chunks_mut::<4>().0 {
            *px = [px[2], px[1], px[0], 255];
        }
        Some((w, h, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    /// A new material lib drops the mark shaders the old one resolved, so
    /// a decal an earlier level missed resolves on the next (BUG-124).
    /// Skips without an adapter.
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

    /// A 2 by 2 gray TGA of `level`.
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

    /// One frame looking down +x from the origin: its middle pixel.
    fn middle(r: &mut Renderer) -> [u8; 3] {
        r.set_gamma(1.0, 0);
        let fov = crate::camera::DEFAULT_FOV_DEG;
        r.render(
            super::super::Frame {
                view_proj: crate::camera::view_proj_from(Vec3::ZERO, 0.0, 0.0, 0.0, fov, 1.0),
                eye: Vec3::ZERO,
                fwd: Vec3::X,
                up: Vec3::Z,
                time: 1.0,
                fov_x: fov,
                cull: super::super::CullMode::On,
                hud_lines: Vec::new(),
            },
            None,
        );
        let (w, h, px) = r.read_offscreen().unwrap();
        let at = 4 * (h / 2 * w + w / 2) as usize;
        [px[at], px[at + 1], px[at + 2]]
    }

    fn fx_quad() -> crate::fx::sim::FxQuad {
        crate::fx::sim::FxQuad {
            verts: [
                [50.0, 40.0, -40.0],
                [50.0, -40.0, -40.0],
                [50.0, -40.0, 40.0],
                [50.0, 40.0, 40.0],
            ],
            uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            rgba: [1.0; 4],
            shader: IMAGE.into(),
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

    /// The images a level's HUD and effects drew go with it: the next one
    /// draws the version its own search path holds, one that was missing
    /// too.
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
            r.set_hud_quads(fs, vec![hud_quad()]);
            assert_eq!((r.fx_images(), r.hud_images()), (1, 1));
            middle(&mut r)
        };
        let bare = hud(&empty);
        let dark = hud(&fs_with(0x20));
        let light = hud(&fs_with(0xe0));
        assert!(dark[0] < 0x60 && light[0] > 0xa0, "{dark:?} {light:?}");
        assert!(bare != dark && bare != light, "{bare:?}");
        assert!(errors.lock().unwrap().is_empty());
    }

    /// With no map the frame is the plain clear: the last level's effects,
    /// fog and look are gone (the menu's frame after a disconnect).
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

    /// The view weapon outlives a map change on one search path, its
    /// uploaded part with it; a path with other paks drops the part.
    #[test]
    fn a_view_weapon_outlives_the_map_but_not_the_search_path() {
        use vcod_common::model::{Bone, Lod, Model, Surface, Vertex};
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
                iwds: vcod_cod4::net::pure::IwdLists::of(&format!("\\sv_iwds\\{}", list.join(" "))),
            };
            crate::cod4_fly::open_level_fs(root.path(), &at, None).unwrap()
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
        let gun = Model {
            name: "gun".into(),
            bones: vec![Bone {
                name: "tag_origin".into(),
                parent: -1,
                pos: Vec3::ZERO,
                rot: glam::Quat::IDENTITY,
                local_pos: Vec3::ZERO,
                local_rot: glam::Quat::IDENTITY,
                hit_mins: Vec3::ZERO,
                hit_maxs: Vec3::ZERO,
                hit_location: 0,
            }],
            lods: vec![Lod {
                name: "gun".into(),
                dist: 0.0,
                surfaces: vec![Surface {
                    verts: vec![vertex(0.0, 0.0), vertex(1.0, 0.0), vertex(0.0, 1.0)],
                    indices: vec![0, 1, 2],
                    material: 0,
                }],
                materials: vec!["$gun".into()],
            }],
            collision: Vec::new(),
        };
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
