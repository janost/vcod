//! The real `Renderer` built headless and one frame drawn, for a CoD1 map
//! (`COD_DIR`), CoD2's mp_toujane (`COD2_DIR`) and CoD4's mp_crash
//! (`COD4_DIR`): every pipeline, layout
//! and bind group the app makes, and every draw's bindings, go through
//! wgpu's validation with its errors collected instead of panicking. A
//! layout that hides a binding from a stage its shader reads it in fails
//! here, not on the player's first frame. Skips without a non-GL adapter
//! with BC textures (lavapipe will do: `VK_DRIVER_FILES`,
//! `WGPU_BACKEND=vulkan`, `GALLIVM_PERF=nopt`).

use std::sync::Mutex;

use glam::Vec3;

use super::frame_rig::{SIZE, assert_clean, draw_frames};
use super::image_buckets::WHITE;
use super::*;

pub(crate) use super::headless::Errors;

/// One map-loading live session at a time in the test binary. Each holds
/// a server's and a client's map, a lavapipe device and its frames, up to
/// 3.6 GB; side by side in one process they were also slower than one each
/// in as many processes, which is how `tools/render_gate.sh` runs them.
/// Take it before the server loads; a session that panicked leaves it free.
/// `None` without an adapter to draw on: the test returns there, before it
/// loads a map it could not draw.
pub(crate) fn live_session_slot() -> Option<std::sync::MutexGuard<'static, ()>> {
    static SLOT: Mutex<()> = Mutex::new(());
    super::headless::test_adapter()?;
    Some(SLOT.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A test that draws passes as skipped without an adapter, so a module the
/// render gate leaves out can go unrun with every gate green. It reads each
/// file for a call that asks for an adapter and for the names of the two
/// modules whose `rig` does. A test that draws through any other helper
/// outside `renderer` is not seen.
#[test]
fn every_test_that_draws_is_in_the_render_gate() {
    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let root = std::path::Path::new(vcod_common::manifest_dir!());
    let gate = std::fs::read_to_string(root.join("../../tools/render_gate.sh")).unwrap();
    let words = |var: &str| -> Vec<&str> {
        let list = gate.split_once(var).and_then(|(_, l)| l.split_once(')'));
        let (list, _) = list.unwrap_or_else(|| panic!("render_gate.sh has no {var}"));
        list.split_whitespace().collect()
    };
    let (gpu, live) = (words("\ngpu_tests=("), words("\nlive_tests=("));
    let src = root.join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut seen = 0;
    for f in files {
        let rel = f.strip_prefix(&src).unwrap().with_extension("");
        let parts: Vec<_> = rel.iter().map(|p| p.to_str().unwrap()).collect();
        let module = format!("{}::", parts.join("::").trim_end_matches("::mod"));
        // Comments aside: the merge gate runs no test on a diff of those.
        let text: String = std::fs::read_to_string(&f)
            .unwrap()
            .split_inclusive('\n')
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        // The tools' and the probe's rigs draw for the example, which has
        // no tests, and the soak's for the gate's cod2 area, which runs
        // ignored tests alone.
        if module.starts_with("tools::") || module == "flame_probe::" {
            continue;
        }
        if module == "play::cod2_soak::" {
            let count = |what| text.matches(what).count();
            assert_eq!(
                count("#[test]"),
                count("#[ignore"),
                "{module}: a test no gate runs"
            );
            continue;
        }
        let calls = |name: &str| text.contains(&format!("{name}("));
        let named = |words: &[&str]| words.iter().any(|w| module.contains(w));
        // The renderer's own rigs, this file among them, name the slot too.
        if calls("live_session_slot") && module != "renderer::pipeline_check::" {
            assert!(named(&live), "{module} is not in live_tests");
            seen += 1;
        } else if ["test_adapter", "test_device", "headless_sized"]
            .into_iter()
            .any(calls)
            || ["cod4_sweep::", "cod2_soak::"]
                .iter()
                .any(|m| text.contains(m))
        {
            assert!(named(&gpu) || named(&live), "{module} is not in gpu_tests");
            seen += 1;
        }
    }
    assert!(seen > 30, "{seen} files draw");
}

impl Renderer {
    /// The feather's `floatZ` as the last frame left it: the view depth
    /// per pixel, row by row.
    pub(crate) fn read_floatz(&self) -> Vec<f32> {
        let t = self.soft.linz().texture();
        let (w, h) = (t.width(), t.height());
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("floatZ readback"),
            size: u64::from(row * h),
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
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            t.size(),
        );
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        let bytes = buf.slice(..).get_mapped_range().unwrap().to_vec();
        bytes
            .chunks(row as usize)
            .flat_map(|r| r[..(w * 4) as usize].chunks(4))
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect()
    }

    /// Turns on every pass a cvar builds or enables, so their pipelines
    /// and bind groups are made and drawn.
    fn force_every_pass(&mut self) {
        self.set_shadows(true);
        self.set_ssao(1.0);
        self.set_bloom(0.5, 0.5);
        self.set_sun_shafts(1.0);
        self.set_soft_particles(1.0);
        self.set_bicubic(true);
        self.set_post(crate::post::PostSettings {
            grade: 1.0,
            vignette: 1.0,
            grain: 1.0,
        });
        self.set_screen_blend(Some(500));
        self.set_dynamic_lights(1, true);
    }

    /// Blocks until `vc_shadows`' sun keep job, which the first shadowed
    /// frame starts on its own thread, has finished, so the next frame
    /// takes the keep. A frame before that darkens without it: a test that
    /// compares shadowed frames draws one, waits here, then measures.
    fn wait_for_sun_keep(&self) {
        let world = self.world.as_ref().expect("a loaded world");
        assert!(
            !matches!(world.sun_keep, SunKeepState::Samples(..)),
            "no shadowed frame has started the job"
        );
        while let SunKeepState::Running(job) = &world.sun_keep
            && !job.is_finished()
        {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

/// `(origin, yaw degrees)` of the map's first spawn, the eye raised to a
/// standing view.
fn spawn_eye(bsp: &MapWorld) -> (Vec3, f32) {
    let (o, yaw) = vcod_common::bsp::find_spawn(&bsp.entities).expect("the map has a spawn");
    (Vec3::from(o) + Vec3::Z * 60.0, yaw)
}

/// The headless device asks for the window's limits: with the default
/// 256 MB buffer size mp_creek's and mp_killhouse's every-LOD vertices
/// were an invalid buffer and the map sweep's client panicked at load.
#[test]
fn headless_device_has_the_window_limits() {
    let Some((r, errors)) = Renderer::headless(&vcod_common::pk3::Pk3Fs::empty(), false, 1) else {
        return;
    };
    assert_clean(&errors, "renderer build");
    let adapter = super::headless::test_adapter().unwrap();
    let have = r.device.limits();
    let want = device_limits(&adapter);
    assert_eq!(have.max_buffer_size, want.max_buffer_size);
    assert!(have.max_buffer_size > 256 << 20, "{}", have.max_buffer_size);
    assert_eq!(have.max_texture_array_layers, want.max_texture_array_layers);
    assert_eq!(
        have.max_sampled_textures_per_shader_stage,
        want.max_sampled_textures_per_shader_stage
    );
    assert!(
        r.device
            .features()
            .contains(super::gpu_caps::required_features())
    );
    assert_eq!(
        have.max_binding_array_elements_per_shader_stage,
        super::gpu_caps::MAX_BUCKETS + super::gpu_caps::MAX_PROBES
    );
    assert_eq!(
        have.max_storage_buffers_per_shader_stage,
        super::gpu_caps::MIN_STORAGE_BUFFERS
    );
}

/// mp_carentan through the app's path: the world, its submodels, a player
/// body bind-posed and skinned, the kar98k viewmodel, a smoke and an
/// impact sprite, a bullet hole and the HUD, every cvar pass on. With
/// `VCOD_C1_SHOTS=<dir>` the frame is written there as a TGA, for the GPU
/// kit to compare builds byte for byte. It draws at the renderer's default
/// identityLight 0.5 (full screen) under `vc_bicubic`, so it never takes
/// the windowed lightmap shift; the identity ramp test's frame does.
#[test]
fn cod1_renderer_builds_and_draws_without_validation_errors() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 4) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    assert_clean(&errors, "CoD1 renderer build");
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    r.set_submodels(
        &(1..bsp.models.len())
            .map(|m| (m, glam::Mat4::IDENTITY))
            .collect::<Vec<_>>(),
    );
    r.force_every_pass();
    let (eye, yaw) = spawn_eye(&bsp);

    let body = model::load(&fs, "playerbody_american_airborne").unwrap();
    let handle = r
        .upload_dynamic_model(&fs, &body)
        .expect("the body uploads");
    let (fwd, _, _) = crate::camera::basis(yaw.to_radians(), 0.0);
    let at = |d: f32| glam::Mat4::from_translation(eye + fwd * d - Vec3::Z * 60.0);
    r.set_dynamic_models(&[
        DynamicModelInstance {
            model: handle,
            transform: at(80.0),
            bones: None,
            light_origin: eye,
            shader_time: None,
            lod_scale: 0.0,
        },
        DynamicModelInstance {
            model: handle,
            transform: at(120.0),
            bones: Some(vec![glam::Mat4::IDENTITY; 40]),
            light_origin: eye,
            shader_time: Some(2.0),
            lod_scale: 0.0,
        },
    ]);
    let (models, _) = crate::viewmodel::load_view_weapon(&fs, "kar98k_mp", None).unwrap();
    r.set_viewmodel(&fs, &models);
    let bone_sets = models
        .iter()
        .map(|m| vec![glam::Mat4::IDENTITY; m.bones.len().max(1)])
        .collect::<Vec<_>>();
    draw_frames(
        &mut r,
        &fs,
        (eye, yaw),
        // a shaderless element's `<default>`, the opaque fx pipeline
        &[
            "gfx/effects/smoke/roller",
            "gfx/impact/bullethit_plaster",
            vcod_common::shader::DEFAULT_SHADER,
        ],
        || {
            Some(VmDraw {
                transform: glam::Mat4::IDENTITY,
                light_origin: eye,
                fov_x: 0.0,
                bone_sets: bone_sets.clone(),
            })
        },
    );
    assert_clean(&errors, "CoD1 mp_carentan frame");
    let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
    write_shot("mp_carentan.tga", w, h, &bgra);
    assert!(
        r.fx.textures
            .get(vcod_common::shader::DEFAULT_IMAGE)
            .is_some_and(Option::is_some),
        "the <default> quad binds *default"
    );
}

/// With `VCOD_C1_SHOTS=<dir>`, a frame the app drew writes there as
/// `name`, a TGA for the GPU kit to compare builds byte for byte.
pub(super) fn write_shot(name: &str, w: u32, h: u32, bgra: &[u8]) {
    write_shot_under("VCOD_C1_SHOTS", name, w, h, bgra);
}

/// [`write_shot`] under the directory `var` names (`VCOD_C4_SHOTS` for
/// the CoD2 and CoD4 frames).
fn write_shot_under(var: &str, name: &str, w: u32, h: u32, bgra: &[u8]) {
    let Some(dir) = std::env::var_os(var).map(std::path::PathBuf::from) else {
        return;
    };
    let rgba: Vec<u8> = bgra
        .chunks(4)
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect();
    image::save_buffer(dir.join(name), &rgba, w, h, image::ExtendedColorType::Rgba8).unwrap();
}

/// A windowed CoD1 frame at `r_gamma` 1 skips the gamma pass and draws the
/// scene and the 2D into the target (`scene_direct`), and CoD1's default
/// draws no depth prepass (cod11-client-perf.md 4): the bytes are the
/// gamma pass's and the prepass's, at one sample and at four. The
/// one-sample frame is `VCOD_C1_SHOTS`' `mp_carentan_windowed.tga`: the
/// windowed lightmap shift (identityLight 1, `vc_bicubic` 0) on a map
/// where 14% of the lightmap texels clamp when doubled.
#[test]
fn cod1_identity_ramp_frame_matches_the_gamma_pass_and_the_prepass() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    let body = model::load(&fs, "playerbody_american_airborne").unwrap();
    for samples in [1, 4] {
        let Some((mut r, errors)) = Renderer::headless(&fs, false, samples) else {
            eprintln!("no adapter with BC textures; skipped");
            return;
        };
        r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
        r.load_world(&bsp, &fs).unwrap();
        let at = spawn_eye(&bsp);
        let handle = r
            .upload_dynamic_model(&fs, &body)
            .expect("the body uploads");
        let (fwd, _, _) = crate::camera::basis(at.1.to_radians(), 0.0);
        r.set_dynamic_models(&[DynamicModelInstance {
            model: handle,
            transform: glam::Mat4::from_translation(at.0 + fwd * 80.0 - Vec3::Z * 60.0),
            bones: None,
            light_origin: at.0,
            shader_time: None,
            lod_scale: 0.0,
        }]);
        let mut shot = |direct: bool, prepass: bool| {
            r.swap_direct = direct;
            r.set_depth_prepass(prepass);
            r.prepass_drawn.set(0);
            draw_frames(&mut r, &fs, at, &["gfx/impact/bullethit_plaster"], || None);
            assert_eq!(r.gamma_skipped, direct, "{samples}x: the gamma pass ran");
            assert_eq!(r.prepass_drawn.get() > 0, prepass, "{samples}x: prepass");
            r.read_offscreen().expect("offscreen target").2
        };
        let before = shot(false, true);
        if samples == 1 {
            write_shot("mp_carentan_windowed.tga", SIZE.0, SIZE.1, &before);
        }
        for (direct, prepass) in [(true, true), (false, false), (true, false)] {
            let after = shot(direct, prepass);
            let differ = before.iter().zip(&after).filter(|(a, b)| a != b).count();
            assert_eq!(
                differ, 0,
                "{samples}x, direct {direct}, prepass {prepass}: {differ} bytes differ"
            );
        }
        assert_clean(&errors, "CoD1 identity ramp frames");
    }
}

/// mp_chateau's curtained window (`cloth_blend@austriaintwindow`) through
/// its template's blend (shader doc 8.3), seen from a few metres in front,
/// with the frame's fx light on the room's props. With `VCOD_C1_SHOTS=<dir>`
/// the frame is written there as `mp_chateau_window.tga`.
#[test]
fn cod1_chateau_window_draws_through_its_blend() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let data = fs.read("maps/mp/mp_chateau.bsp").expect("mp_chateau");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    let window = "textures/austria/transparents/cloth_blend@austriaintwindow";
    let soup = bsp
        .soups
        .iter()
        .find(|s| {
            bsp.materials[s.material as usize]
                .name
                .eq_ignore_ascii_case(window)
        })
        .expect("mp_chateau's window soup");
    let corner = |i: usize| {
        let v = soup.first_vertex as usize + bsp.indices[soup.first_index as usize + i] as usize;
        Vec3::from(bsp.verts[v].pos)
    };
    let (a, b, c) = (corner(0), corner(1), corner(2));
    let normal = (b - a).cross(c - a).normalize();
    let eye = (a + b + c) / 3.0 + normal * 120.0;
    let yaw = (-normal.y).atan2(-normal.x).to_degrees();
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 4) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    // the client's start-up ramp: without it the written frame reads black
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    r.load_world(&bsp, &fs).unwrap();
    assert!(
        r.shader_lib
            .get(window)
            .is_some_and(|m| m.stages[0].blend.is_some()),
        "the window draws its template"
    );
    draw_frames(&mut r, &fs, (eye, yaw), &[], || None);
    assert_clean(&errors, "CoD1 mp_chateau window frame");
    if let Some(dir) = std::env::var_os("VCOD_C1_SHOTS").map(std::path::PathBuf::from) {
        let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
        let rgba: Vec<u8> = bgra
            .chunks(4)
            .flat_map(|p| [p[2], p[1], p[0], 255])
            .collect();
        image::save_buffer(
            dir.join("mp_chateau_window.tga"),
            &rgba,
            w,
            h,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    }
}

/// mp_uo_stanjel's `grasstuft2` tufts (LODs to 1300 and 2300) carry
/// `modelscale "1.25'"`, which retail's `atof` reads as 1.25: the frame's
/// pick divides a tuft's LOD distance by it, so at 2600 it still draws its
/// coarse LOD where an unscaled one is past its last (xmodel-v14-format.md
/// 5.3.2).
#[test]
fn uo_scaled_prop_reads_its_lod_table_at_its_scale() {
    let Some(root) = vcod_common::testing::install_root("COD_DIR", "cod1", "main") else {
        return;
    };
    if !root.join("uo").is_dir() {
        vcod_common::testing::skip("uo", "COD_DIR has no uo/");
        return;
    }
    let fs = Pk3Fs::open_layered(&root.join("main"), Some(&root.join("uo"))).unwrap();
    let data = fs
        .read("maps/mp/mp_uo_stanjel.bsp")
        .expect("UO's mp_uo_stanjel");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    let (i, tuft) = vcod_common::props::placements(&bsp.entities)
        .into_iter()
        .enumerate()
        .find(|(_, p)| p.keys.get("modelscale").map(String::as_str) == Some("1.25'"))
        .expect("a tuft at modelscale 1.25'");
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    r.load_world(&bsp, &fs).unwrap();
    let lods = &r.world.as_ref().expect("a world").prop_lods[i];
    assert_eq!(
        (lods.scale, lods.dists.as_slice()),
        (1.25, &[1300.0, 2300.0][..])
    );
    // the eye where the view reads the table at 2600 before the divide
    let view = model::LodView::new(80.0, crate::camera::fov_y(80.0, r.aspect()), 1.0, 0.0);
    let eye = tuft.origin + Vec3::Z * ((2600.0 - view.bias) / view.scale);
    draw_view(&mut r, eye, 0.0);
    assert_clean(&errors, "UO mp_uo_stanjel frame");
    assert_eq!(r.world.as_ref().unwrap().prop_lod[i], Some(1));
}

/// An effect's debris model reads its LOD table at `lodDist / size`, its
/// size being the refEntity's +0x40 (CoDMP.exe 0x48fb71..0x48fb7b): at
/// one and a half times its first LOD distance the unscaled copy is past
/// LOD 0 and the copy at size 2 is on it (xmodel-v14-format.md 5.3.2).
#[test]
fn cod1_debris_model_reads_its_lod_table_at_its_size() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    // fx/test/barrelblast.efx's debris
    let barrel = model::load(&fs, "barrel_black2").unwrap();
    let dists = barrel.lod_dists();
    assert!(dists[0] > 0.0, "{dists:?}");
    let handle = r
        .upload_dynamic_model(&fs, &barrel)
        .expect("the barrel uploads");
    let (eye, yaw) = spawn_eye(&bsp);
    let view = model::LodView::new(80.0, crate::camera::fov_y(80.0, r.aspect()), 1.0, 0.0);
    let (fwd, _, _) = crate::camera::basis(yaw.to_radians(), 0.0);
    let at = eye + fwd * ((1.5 * dists[0] - view.bias) / view.scale);
    let debris = |lod_scale: f32| DynamicModelInstance {
        model: handle,
        transform: glam::Mat4::from_translation(at),
        bones: None,
        light_origin: at,
        shader_time: None,
        lod_scale,
    };
    r.set_dynamic_models(&[debris(0.0), debris(2.0)]);
    draw_view(&mut r, eye, yaw);
    assert_clean(&errors, "CoD1 debris frame");
    let counts = &r.dynamic.lod_counts;
    assert_eq!(counts.per_lod[0], 1, "{:?}", counts.per_lod);
    assert_eq!(counts.per_lod[1] + counts.gone, 1, "{:?}", counts.per_lod);
    assert!(r.dynamic.instance_src.contains(&1));
}

/// mp_ship's broken bridge window (`textures/battleship/bridgewindowbroken`),
/// blended past opaque with a `perLight` stage, under a light just in front of it:
/// the window takes the dlight pass, and its light draws right after the
/// window's own stages and before the next batch (shader doc 3.1.2,
/// 3.1.3).
#[test]
fn cod1_ship_window_lights_after_its_own_stages() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let Some(data) = fs.read("maps/mp/mp_ship.bsp") else {
        return;
    };
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    let window = "textures/battleship/bridgewindowbroken";
    // a soup of the world model, which draws without a mover
    let m0 = &bsp.models[0];
    let si = (m0.first_soup as usize..(m0.first_soup + m0.num_soups) as usize)
        .find(|&si| {
            let m = bsp.soups[si].material as usize;
            bsp.materials[m].name.eq_ignore_ascii_case(window)
        })
        .expect("mp_ship's bridge window");
    let soup = &bsp.soups[si];
    let corner = |i: usize| {
        let v = soup.first_vertex as usize + bsp.indices[soup.first_index as usize + i] as usize;
        Vec3::from(bsp.verts[v].pos)
    };
    let (a, b, c) = (corner(0), corner(1), corner(2));
    // level, so the centre pixel looks at `centre`
    let normal = ((b - a).cross(c - a) * Vec3::new(1.0, 1.0, 0.0)).normalize();
    // the soup's middle, the bar between its two panes (u 0 to 2): the
    // light adds by `bridgewindow`'s alpha (SrcAlpha, One), 1 on the bars
    // and 0 over the glass
    let (lo, hi) = (0..soup.index_count as usize)
        .map(corner)
        .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)));
    let centre = (lo + hi) / 2.0;
    let eye = centre + normal * 120.0;
    let yaw = (-normal.y).atan2(-normal.x).to_degrees();
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    // the client's start-up ramp: without it the frame reads black
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    r.load_world(&bsp, &fs).unwrap();
    r.set_dynamic_lights(1, true);
    let light = crate::fx::sim::FxLight {
        pos: (centre + normal * 24.0).to_array(),
        radius: 48.0,
        rgb: [1.0, 1.0, 1.0],
    };
    let mut shot = |lights: &[crate::fx::sim::FxLight]| {
        r.set_fx_lights(lights);
        draw_view(&mut r, eye, yaw);
        let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
        let at = ((h / 2 * w + w / 2) * 4) as usize;
        [bgra[at], bgra[at + 1], bgra[at + 2]]
    };
    let dark = shot(&[]);
    let lit = shot(&[light]);
    assert_clean(&errors, "CoD1 mp_ship window frames");
    assert!(
        lit.iter().zip(&dark).all(|(l, d)| l >= d) && lit != dark,
        "the window's bar takes the light: {dark:?} -> {lit:?}"
    );

    // the frame's world list through the live encoder: the window's
    // light follows its stages
    let world = r.world.as_ref().expect("a world");
    let batch = world.soup_ranges[si].expect("the window draws").batch;
    let range = (world.draws.iter())
        .find(|d| d.batch == batch)
        .map(|d| d.first..d.first + d.count)
        .expect("the window is in the frame");
    let mut list = Vec::new();
    for (set, (_, fds, _)) in r.world_sets(world).enumerate() {
        for (i, fd) in fds.iter().enumerate() {
            list.push(WorldItem {
                sort: fd.sort,
                rank: fd.rank,
                set,
                draw: i as u32,
            });
        }
    }
    list.sort_by_key(|w| (w.rank, w.set.wrapping_sub(1)));
    let items: Vec<SortedItem> = (0..list.len()).map(SortedItem::World).collect();
    let colour = r.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: r.config.width,
            height: r.config.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: r.world_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let colour = colour.create_view(&Default::default());
    let mut enc = RunEncoder::default();
    let mut encoder = r.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &colour,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &r.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        let mut draws = r.frame_draws.borrow_mut();
        draws.begin();
        r.encode_world_items(
            &mut pass,
            (&mut enc, &mut draws),
            world,
            &list,
            &items,
            None,
            ShaderClock(1.0),
            (false, false),
            |_, _| false,
            true,
        );
        enc.break_run(&mut pass, &draws);
    }
    r.frame_draws.borrow().flush(&r.queue);
    r.queue.submit([encoder.finish()]);
    let _ = r.device.poll(wgpu::PollType::wait_indefinitely());
    assert_clean(&errors, "CoD1 mp_ship window run trace");
    // CoD1's draws are all direct: one run break per item, in item order,
    // and a batch's dlight draws after its last stage's
    use super::multidraw::TraceOp;
    assert!(
        !enc.trace
            .iter()
            .any(|op| matches!(op, TraceOp::Multi { .. })),
        "CoD1 draws no runs"
    );
    // the trace as items (by place) and dlight draws
    #[derive(PartialEq, Debug)]
    enum Seq {
        Item(usize),
        Lights { batch: u32, draws: u32 },
    }
    let mut seq = Vec::new();
    let mut n = 0;
    for op in &enc.trace {
        match *op {
            TraceOp::Direct => {
                seq.push(Seq::Item(n));
                n += 1;
            }
            TraceOp::Dlights { batch, draws } => seq.push(Seq::Lights { batch, draws }),
            _ => {}
        }
    }
    assert_eq!(
        n,
        items.len() + 1,
        "one run break per item and the pass end's"
    );
    // the window's last stage: the last item on its range in the world set
    let last = (0..items.len())
        .rev()
        .find(|&j| {
            let WorldItem { set, draw: i, .. } = list[j];
            let (draws, fds, _) = r.world_sets(world).nth(set).unwrap();
            let d = &draws[fds[i as usize].src as usize];
            set == 0 && (d.first..d.first + d.count) == range
        })
        .expect("the window's stages draw");
    let at = (seq.iter())
        .position(|s| *s == Seq::Item(last))
        .expect("the window's last stage is traced");
    let want = Renderer::dlight_runs_of(world, 0, batch).len()
        * world.dlights_of_batch[batch as usize].len();
    assert!(want > 0, "the light reaches the window");
    assert_eq!(
        seq.get(at + 1),
        Some(&Seq::Lights {
            batch,
            draws: want as u32,
        }),
        "the window's dlight draws follow its stages"
    );
}

/// One level frame from `eye` at `yaw`, nothing but what the caller set.
fn draw_view(r: &mut Renderer, eye: Vec3, yaw: f32) {
    let (fwd, _, up) = crate::camera::basis(yaw.to_radians(), 0.0);
    let fov = 80.0;
    let view_proj = crate::camera::view_proj_from(eye, yaw.to_radians(), 0.0, 0.0, fov, r.aspect());
    r.render(
        Frame {
            view_proj,
            eye,
            fwd,
            up,
            time: 1.0,
            fov_x: fov,
            cull: CullMode::On,
            hud_lines: Vec::new(),
        },
        None,
    );
    r.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the frame finishes");
}

/// The highest level-ish world triangle under `p`, as the point on it.
fn floor_under(bsp: &MapWorld, p: Vec3) -> Vec3 {
    let mut z = None::<f32>;
    for s in &bsp.soups {
        let idx = &bsp.indices[s.first_index as usize..][..s.index_count as usize];
        let v = |i: u16| Vec3::from(bsp.verts[s.first_vertex as usize + i as usize].pos);
        for &[i, j, k] in idx.as_chunks::<3>().0 {
            let (a, mut b, mut c) = (v(i), v(j), v(k));
            // either winding, counter-clockwise from above
            if (b - a).cross(c - a).z < 0.0 {
                std::mem::swap(&mut b, &mut c);
            }
            let n = (b - a).cross(c - a);
            if n.z <= 0.7 * n.length() {
                continue;
            }
            let side = |e0: Vec3, e1: Vec3| (e1 - e0).truncate().perp_dot((p - e0).truncate());
            if side(a, b) < 0.0 || side(b, c) < 0.0 || side(c, a) < 0.0 {
                continue;
            }
            let at = a.z - (n.x * (p.x - a.x) + n.y * (p.y - a.y)) / n.z;
            if at <= p.z && z.is_none_or(|z| at > z) {
                z = Some(at);
            }
        }
    }
    Vec3::new(p.x, p.y, z.expect("a floor under the point"))
}

/// The brush model (`*n`) of the first entity whose `key` is `value`.
fn brush_model(bsp: &MapWorld, key: &str, value: &str) -> usize {
    vcod_common::bsp::entity_blocks(&bsp.entities)
        .iter()
        .find(|b| b.get(key).is_some_and(|v| v == value))
        .and_then(|b| b.get("model")?.strip_prefix('*')?.parse().ok())
        .unwrap_or_else(|| panic!("no brush model with {key} {value}"))
}

/// Brush model `m` turned `deg` degrees about the vertical edge at its
/// soups' lowest x and y, as a door on its hinge: the pose
/// `set_submodels` takes, the posed centre, and the posed normal of the
/// face across the bounds' thinner horizontal axis.
fn door_swing(bsp: &MapWorld, m: usize, deg: f32) -> (glam::Mat4, Vec3, Vec3) {
    let model = &bsp.models[m];
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for s in &bsp.soups[model.first_soup as usize..][..model.num_soups as usize] {
        for v in &bsp.verts[s.first_vertex as usize..][..usize::from(s.vertex_count)] {
            lo = lo.min(Vec3::from(v.pos));
            hi = hi.max(Vec3::from(v.pos));
        }
    }
    let hinge = Vec3::new(lo.x, lo.y, 0.0);
    let pose = glam::Mat4::from_translation(hinge)
        * glam::Mat4::from_rotation_z(deg.to_radians())
        * glam::Mat4::from_translation(-hinge);
    let size = hi - lo;
    let face = if size.x < size.y { Vec3::X } else { Vec3::Y };
    (
        pose,
        pose.transform_point3((lo + hi) / 2.0),
        pose.transform_vector3(face),
    )
}

/// Brush model `m` half way through a 90 degree swing, so it draws
/// through `world.moved`, under an fx light in front of it, seen from
/// `side` units off its face (the sign picks the face; a brush face draws
/// one side). Asserts the open door moves pixels against the closed one
/// and writes the open frame as `name` under `var`. The moved model's
/// dlight runs, `None` without an adapter.
fn door_mid_swing(
    (fs, bsp): (&Pk3Fs, &MapWorld),
    m: usize,
    side: f32,
    (var, name): (&str, &str),
) -> Option<usize> {
    let Some((mut r, errors)) = Renderer::headless(fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return None;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    r.load_world(bsp, fs).unwrap();
    r.set_dynamic_lights(1, true);
    let (pose, centre, face) = door_swing(bsp, m, 45.0);
    let eye = centre + face * side;
    let yaw = (centre.y - eye.y).atan2(centre.x - eye.x).to_degrees();
    r.set_fx_lights(&[crate::fx::sim::FxLight {
        pos: (centre + face * side.signum() * 32.0).to_array(),
        radius: 160.0,
        rgb: [1.0, 0.6, 0.3],
    }]);
    let mut frame = |pose: glam::Mat4| {
        let poses: Vec<_> = (1..bsp.models.len())
            .map(|n| (n, if n == m { pose } else { glam::Mat4::IDENTITY }))
            .collect();
        r.set_submodels(&poses);
        draw_view(&mut r, eye, yaw);
        draw_view(&mut r, eye, yaw);
        r.read_offscreen().expect("offscreen target")
    };
    let (_, _, closed) = frame(glam::Mat4::IDENTITY);
    let (w, h, open) = frame(pose);
    assert_clean(&errors, name);
    let moved = closed.iter().zip(&open).filter(|(a, b)| a != b).count();
    assert!(moved > 0, "{name}: the door is out of view");
    write_shot_under(var, name, w, h, &open);
    let world = r.world.as_ref().expect("a world");
    Some(
        world
            .dlight_runs
            .iter()
            .filter(|d| d.moved.is_some())
            .count(),
    )
}

/// A bullet hole on mp_carentan's spawn floor under a light that reaches
/// it: its `perLight` stage draws once for the light, a mark without the
/// light's reach none (shader doc 3.1.5).
#[test]
fn cod1_bullet_hole_takes_the_light_that_reaches_it() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.load_world(&bsp, &fs).unwrap();
    r.set_dynamic_lights(1, true);
    let (eye, yaw) = spawn_eye(&bsp);
    // a mark reaches only `radius` off its plane, and the spawn floats
    let floor = floor_under(&bsp, eye);
    let hole = crate::marks::MarkRequest {
        shader: "gfx/impact/bullethole1".into(),
        origin: floor,
        dir: Vec3::Z,
        orientation: 0.0,
        rgba: [1.0; 4],
        alpha_fade: true,
        radius: 8.0,
        life_ms: 8000,
    };
    let mut dlights = |marks: &[crate::marks::MarkRequest], above: f32| {
        r.set_marks(&fs, &[], marks, 1.0, true);
        r.set_fx_lights(&[crate::fx::sim::FxLight {
            pos: (floor + Vec3::Z * above).to_array(),
            radius: 64.0,
            rgb: [1.0; 3],
        }]);
        draw_view(&mut r, eye, yaw);
        r.census.get().dlights
    };
    let bare = dlights(&[], 16.0);
    assert_eq!(
        dlights(std::slice::from_ref(&hole), 16.0),
        bare + 1,
        "the hole's light"
    );
    // every vertex of the hole lies past 64 units from a light 200 above
    let far = dlights(&[], 200.0);
    assert_eq!(
        dlights(std::slice::from_ref(&hole), 200.0),
        far,
        "a light out of reach"
    );
    assert_clean(&errors, "CoD1 mp_carentan bullet hole frames");
}

/// A lit bullet hole on mp_carentan's spawn floor in a body's `vc_shadows`
/// shadow: the mark draws before the scene pass's split, and its light
/// waits for the shadow mask as the world's does, so the shadow leaves the
/// light it adds alone (a vcod extra; shader doc 3.1.2).
#[test]
fn cod1_mark_light_waits_for_the_shadow_mask() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    r.load_world(&bsp, &fs).unwrap();
    r.set_dynamic_lights(1, true);
    r.set_shadows(true);
    let sun = r
        .dynamic
        .lighting
        .as_ref()
        .and_then(|l| l.sun())
        .expect("mp_carentan has a sun");
    let floor = floor_under(&bsp, spawn_eye(&bsp).0);
    let hole = crate::marks::MarkRequest {
        shader: "gfx/impact/bullethole1".into(),
        origin: floor,
        dir: Vec3::Z,
        orientation: 0.0,
        rgba: [1.0; 4],
        alpha_fade: true,
        radius: 8.0,
        life_ms: 8000,
    };
    r.set_marks(&fs, &[], std::slice::from_ref(&hole), 1.0, true);
    // the eye on the hole's far side from the sun, the body between the
    // hole and the sun
    let away = (-sun.dir * Vec3::new(1.0, 1.0, 0.0)).normalize();
    let eye = floor + away * 120.0 + Vec3::Z * 48.0;
    let yaw = (-away.y).atan2(-away.x).to_degrees();
    let body = model::load(&fs, "playerbody_american_airborne").unwrap();
    let handle = r
        .upload_dynamic_model(&fs, &body)
        .expect("the body uploads");
    let caster = [DynamicModelInstance {
        model: handle,
        transform: glam::Mat4::from_translation(floor + sun.dir * 60.0 - Vec3::Z * 36.0),
        bones: None,
        light_origin: floor,
        shader_time: None,
        lod_scale: 0.0,
    }];
    let view_proj =
        crate::camera::view_proj_from(eye, yaw.to_radians(), 0.0, 0.0, 80.0, r.aspect());
    let ndc = view_proj.project_point3(floor);
    // every shot below darkens with the sun keep, which lands a busy
    // machine's frames after the first shadowed one
    draw_view(&mut r, eye, yaw);
    r.wait_for_sun_keep();
    // the hole's pixels, summed
    let mut shot = |casters: &[DynamicModelInstance], lit: bool| {
        r.set_dynamic_models(casters);
        let light = crate::fx::sim::FxLight {
            pos: (floor + Vec3::Z * 12.0).to_array(),
            radius: 48.0,
            rgb: [1.0; 3],
        };
        r.set_fx_lights(if lit {
            std::slice::from_ref(&light)
        } else {
            &[]
        });
        // the static shadow layer fills a slice a frame
        for _ in 0..4 {
            draw_view(&mut r, eye, yaw);
        }
        let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
        let (cx, cy) = (
            ((ndc.x + 1.0) / 2.0 * w as f32) as i64,
            ((1.0 - ndc.y) / 2.0 * h as f32) as i64,
        );
        let mut sum = 0i64;
        for y in cy - 3..=cy + 3 {
            for x in cx - 3..=cx + 3 {
                let at = ((y * i64::from(w) + x) * 4) as usize;
                sum += bgra[at..at + 3].iter().map(|&c| i64::from(c)).sum::<i64>();
            }
        }
        sum
    };
    let (sunlit, shaded) = (shot(&[], false), shot(&caster, false));
    let (sunlit_lit, shaded_lit) = (shot(&[], true), shot(&caster, true));
    assert_clean(&errors, "CoD1 mp_carentan shadowed bullet hole frames");
    eprintln!("dark {sunlit} -> {shaded}, lit {sunlit_lit} -> {shaded_lit}");
    assert!(shaded < sunlit, "the body's shadow falls on the hole");
    let (open, under) = (sunlit_lit - sunlit, shaded_lit - shaded);
    assert!(open > 0, "the light reaches the hole");
    // 49 pixels of 3 channels, each a rounding off
    assert!(
        (open - under).abs() <= 147,
        "the shadow leaves the light alone: {open} in the sun, {under} in the shadow"
    );
}

/// CoD4's mp_crash through fly mode's path (`cod4_fly`): the zone's world,
/// lightmaps, static models and sky under its own materials and an AK-47
/// world model, viewed from the first `mp_tdm_spawn` and from above the
/// town, with the sun shadow map on and off. With
/// `VCOD_C4_SHOTS=<dir>` each view is written there as a TGA.
#[test]
fn cod4_renderer_builds_and_draws_without_validation_errors() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let dir = install.root().to_path_buf();
    let fs = crate::cod4_fly::open_fs(&dir, None, None).unwrap();
    let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, (1280, 704)) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    assert_clean(&errors, "CoD4 renderer build");
    // the window's ramp, as `App::apply_render_cvars` sets it: gamma 1,
    // windowed overbright
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    // an AK-47's world model to cast into the sun shadow map
    let ents = crate::cod4_fly::EntityAssets {
        models: Vec::new(),
        weapons: vec!["ak47_mp".into()],
    };
    let map = crate::cod4_fly::load(&dir, None, "mp_crash", &ents).unwrap();
    r.set_material_lib(map.materials.clone());
    r.load_world(&map.bsp, &fs).unwrap();
    r.set_submodels(
        &(1..map.bsp.models.len())
            .map(|m| (m, glam::Mat4::IDENTITY))
            .collect::<Vec<_>>(),
    );
    let (o, yaw) = map.spawn;
    let spawn = (Vec3::from(o) + Vec3::Z * 60.0, yaw);
    let gun = map.weapons["ak47_mp"]
        .world
        .as_ref()
        .and_then(|w| map.models.get(w))
        .expect("the AK-47's world model");
    let handle = r.upload_dynamic_model(&fs, gun).expect("the gun uploads");
    let (fwd, _, _) = crate::camera::basis(yaw.to_radians(), 0.0);
    r.set_dynamic_models(&[DynamicModelInstance {
        model: handle,
        transform: glam::Mat4::from_translation(Vec3::from(o) + fwd * 60.0 + Vec3::Z * 40.0),
        bones: None,
        light_origin: Vec3::from(o) + fwd * 60.0 + Vec3::Z * 40.0,
        shader_time: None,
        lod_scale: 0.0,
    }]);
    let above = (Vec3::new(600.0, 400.0, 900.0), 225.0);
    let shots = std::env::var_os("VCOD_C4_SHOTS").map(std::path::PathBuf::from);
    for (name, view) in [("spawn", spawn), ("above", above)] {
        draw_frames(&mut r, &fs, view, &[], || None);
        assert_clean(&errors, &format!("CoD4 mp_crash frame ({name})"));
        let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
        let lit = bgra
            .chunks(4)
            .filter(|p| p[0] > 8 || p[1] > 8 || p[2] > 8)
            .count();
        eprintln!("{name}: {lit} of {} pixels lit", w * h);
        assert!(
            lit > (w * h / 4) as usize,
            "{name}: the view is mostly black"
        );
        if let Some(dir) = &shots {
            let rgba: Vec<u8> = bgra
                .chunks(4)
                .flat_map(|p| [p[2], p[1], p[0], 255])
                .collect();
            image::save_buffer(
                dir.join(format!("mp_crash_{name}.tga")),
                &rgba,
                w,
                h,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        }
    }
    // the sun the world and the gun drew under: GfxWorld's sunLight
    // colour, not the comworld primary light's (0.9457, 0.8869, 0.8247),
    // cod4-world.md 9.6.1
    let sunlight = Vec3::new(0.64, 0.5888, 0.5632);
    let sun = map.bsp.sun.expect("mp_crash has a sun");
    assert!(
        Vec3::from(sun.colour).abs_diff_eq(sunlight, 1e-4),
        "{sun:?}"
    );
    let sets = &r.dynamic.cod4_light.as_ref().expect("CoD4 lighting").sets;
    assert!(!sets.is_empty(), "the gun took no light set");
    for set in sets {
        let ambient = Vec3::from_slice(&set.ambient[..3]);
        assert!(ambient.abs_diff_eq(sunlight, 1e-4), "{ambient}");
    }
    // `r_vc_depthprepass` single-sampled, over the moved brush models'
    // sets too (cod4_live checks its pixels at 4x MSAA)
    r.set_depth_prepass(true);
    draw_frames(&mut r, &fs, spawn, &[], || None);
    assert_clean(&errors, "CoD4 mp_crash frame with the depth prepass");
    assert!(r.prepass_drawn.get() > 0, "the prepass drew nothing");
    r.set_depth_prepass(false);
    // mp_bog's glow over the town (cod4-world.md 11.4): the setup, two 1D
    // passes at this size and the post pass's add, which only brightens
    let sum = |r: &Renderer| -> u64 {
        let (_, _, bgra) = r.read_offscreen().expect("offscreen target");
        bgra.chunks(4)
            .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
            .sum()
    };
    // the sun shadow map draws by default (cod4-world.md 3.6), and off the
    // baked visibility alone moves pixels
    let line = r.sun_shadow_line();
    eprintln!("{line}");
    assert!(line.starts_with("sunshadow sm_enable"), "{line}");
    assert!(!line.contains(" 0 ents"), "the gun casts: {line}");
    let shadowed = sum(&r);
    r.set_sun_shadow(false, Default::default());
    draw_frames(&mut r, &fs, above, &[], || None);
    assert_clean(&errors, "CoD4 mp_crash frame without the sun shadow map");
    let baked = sum(&r);
    eprintln!("sun shadow map: pixel sum {shadowed}, baked only {baked}");
    assert_ne!(shadowed, baked);
    assert_eq!(r.sun_shadow_line(), "sunshadow off");
    r.set_sun_shadow(true, Default::default());
    draw_frames(&mut r, &fs, above, &[], || None);
    let before = sum(&r);
    r.set_level_look(Some(LevelLook {
        film: None,
        glow: Some(crate::cod2_glow::Cod4Glow {
            cutoff: 0.5,
            desaturation: 0.75,
            intensity: 1.42171,
            radius: 25.2691,
        }),
    }));
    draw_frames(&mut r, &fs, above, &[], || None);
    assert_clean(&errors, "CoD4 mp_crash frame with a glow");
    let after = sum(&r);
    eprintln!("glow: pixel sum {before} -> {after}");
    assert!(after > before + before / 100, "{before} -> {after}");
    // A vision set with neither film nor glow runs no post pass; a
    // flashbang and a shellshock still leave the scene pass for the 2D.
    r.set_level_look(Some(LevelLook::default()));
    use crate::play::cod4_shock::Screen;
    for screen in [
        Screen::Save,
        Screen::Flash {
            white: 128.0,
            grab: 128.0,
        },
        Screen::Blur { decay_ms: 500 },
        Screen::Off,
    ] {
        r.set_cod4_shock(Some(screen));
        draw_frames(&mut r, &fs, above, &[], || None);
        assert_clean(
            &errors,
            &format!("CoD4 mp_crash frame, no post pass, {screen:?}"),
        );
    }
}

/// Every frame shape a session asks for, drawn under the error sink: no
/// pass after the scene (CoD4's `r_vc_film 0` under a vision set without
/// a glow; CoD2 keeps its default glow), then the post pass alone; under
/// each, no shellshock, then each screen the game's shock draws (CoD4's
/// `Screen`s, CoD1's and CoD2's blend). [`draw_frames`] adds the HUD quads
/// and the debug line.
fn draw_shapes(
    r: &mut Renderer,
    (fs, errors): (&Pk3Fs, &Errors),
    at: (Vec3, f32),
    cod4: bool,
    what: &str,
) {
    use crate::play::cod4_shock::Screen;
    r.set_bloom(0.0, 0.5);
    r.set_sun_shafts(0.0);
    if cod4 {
        r.set_level_look(Some(LevelLook::default()));
    }
    let post = crate::post::PostSettings {
        grade: 1.0,
        vignette: 1.0,
        grain: 1.0,
    };
    let screens = [
        Screen::Save,
        Screen::Flash {
            white: 128.0,
            grab: 128.0,
        },
        Screen::Blur { decay_ms: 500 },
        Screen::Off,
    ];
    for (shape, settings) in [("no post pass", Default::default()), ("post only", post)] {
        r.set_post(settings);
        r.set_screen_blend(None);
        draw_frames(r, fs, at, &[], || None);
        assert_clean(errors, &format!("{what}, {shape}, no shock"));
        if cod4 {
            for screen in screens {
                r.set_cod4_shock(Some(screen));
                draw_frames(r, fs, at, &[], || None);
                assert_clean(errors, &format!("{what}, {shape}, {screen:?}"));
            }
        } else {
            r.set_screen_blend(Some(500));
            draw_frames(r, fs, at, &[], || None);
            assert_clean(errors, &format!("{what}, {shape}, the shock blend"));
        }
    }
    r.set_screen_blend(None);
}

/// A lit world frame with the depth prepass on: its draws go as runs and
/// the frame's reserve holds every one of them. With `ents` the entities
/// in view draw as runs too, in the scene pass and the prepass.
fn assert_runs_hold(
    r: &mut Renderer,
    (fs, errors): (&Pk3Fs, &Errors),
    at: (Vec3, f32),
    what: &str,
    ents: bool,
) {
    r.set_depth_prepass(true);
    draw_frames(r, fs, at, &[], || None);
    r.set_depth_prepass(false);
    assert_clean(errors, &format!("{what}, the prepass"));
    let c = r.census();
    assert!(
        c.multidraws > 0 && c.prepass_world > 0,
        "{what}: the lit world draws as runs, {c:?}"
    );
    assert!(
        !ents || c.ents > 0 && c.prepass_ents > 0,
        "{what}: the entities draw as runs, {c:?}"
    );
    assert_eq!(
        r.frame_draws.borrow().skipped(),
        0,
        "{what}: the reserve holds every draw"
    );
    assert_eq!(
        r.tables.ent_records.borrow().refused(),
        0,
        "{what}: the record reserve holds every entity draw"
    );
}

/// [`draw_shapes`] over mp_carentan at one sample and at four.
#[test]
fn cod1_frame_shapes_draw_without_validation_errors() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    for samples in [1, 4] {
        let Some((mut r, errors)) = Renderer::headless(&fs, false, samples) else {
            return;
        };
        r.load_world(&bsp, &fs).unwrap();
        let what = format!("CoD1 mp_carentan {samples}x");
        draw_shapes(&mut r, (&fs, &errors), spawn_eye(&bsp), false, &what);
    }
}

/// [`draw_shapes`] over mp_toujane at one sample and at four, and
/// [`assert_runs_hold`] with the retail capture's entities.
#[test]
fn cod2_frame_shapes_draw_without_validation_errors() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    vcod_cod2::model::register();
    let data = fs.read("maps/mp/mp_toujane.d3dbsp").expect("mp_toujane");
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    for samples in [1, 4] {
        let Some((mut r, errors)) = Renderer::headless(&fs, false, samples) else {
            return;
        };
        r.load_world(&bsp, &fs).unwrap();
        let what = format!("CoD2 mp_toujane {samples}x");
        draw_shapes(&mut r, (&fs, &errors), spawn_eye(&bsp), false, &what);
        // the retail capture's entities, viewed from behind the body
        let view = crate::cod2_scene::tests::replay();
        let f = crate::cod2_scene::tests::mid(&view);
        crate::cod2_scene::Cod2Draw::new().draw(&f, &fs, &mut r);
        let body = crate::cod2_scene::players(&f)[0].frame.origin;
        let behind = (body - Vec3::X * 100.0 + Vec3::Z * 60.0, 0.0);
        assert_runs_hold(&mut r, (&fs, &errors), behind, &what, true);
    }
}

/// [`draw_shapes`] over mp_crash at one sample and at four, and
/// [`assert_runs_hold`] (no entities: the map loads none).
#[test]
fn cod4_frame_shapes_draw_without_validation_errors() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let dir = install.root().to_path_buf();
    let fs = crate::cod4_fly::open_fs(&dir, None, None).unwrap();
    let ents = crate::cod4_fly::EntityAssets {
        models: Vec::new(),
        weapons: Vec::new(),
    };
    let map = crate::cod4_fly::load(&dir, None, "mp_crash", &ents).unwrap();
    let (o, yaw) = map.spawn;
    for samples in [1, 4] {
        let Some((mut r, errors)) = Renderer::headless(&fs, false, samples) else {
            return;
        };
        r.set_material_lib(map.materials.clone());
        r.load_world(&map.bsp, &fs).unwrap();
        let what = format!("CoD4 mp_crash {samples}x");
        let at = (Vec3::from(o) + Vec3::Z * 60.0, yaw);
        draw_shapes(&mut r, (&fs, &errors), at, true, &what);
        assert_runs_hold(&mut r, (&fs, &errors), at, &what, false);
    }
}

/// mp_toujane through the CoD2 session's draw: the retail capture's frame
/// (its turrets, flak wrecks, brush models and the other client's body,
/// probe lit) handed over by `Cod2Draw`, the kar98k view weapon, a
/// feathered and a plain effect, a bullet hole and the HUD, every cvar
/// pass on, viewed from behind the body.
#[test]
fn cod2_renderer_builds_and_draws_without_validation_errors() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    assert_clean(&errors, "CoD2 renderer build");
    vcod_cod2::model::register();
    let data = fs.read("maps/mp/mp_toujane.d3dbsp").expect("mp_toujane");
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    r.force_every_pass();

    let view = crate::cod2_scene::tests::replay();
    let f = crate::cod2_scene::tests::mid(&view);
    let mut draw = crate::cod2_scene::Cod2Draw::new();
    let counts = draw.draw(&f, &fs, &mut r);
    assert!(counts.player_parts >= 3, "{counts:?}");
    let body = crate::cod2_scene::players(&f)[0].frame.origin;
    let yaw = 0.0;
    let eye = body - Vec3::X * 100.0 + Vec3::Z * 60.0;

    let rig = crate::cod2_viewmodel::load_rig(&fs, "kar98k_mp", None).unwrap();
    r.set_viewmodel(&fs, &rig.models);
    let feathered = r
        .shader_lib
        .names()
        .filter(|n| r.shader_lib.get(n).is_some_and(|m| m.feather.is_some()))
        .min()
        .expect("CoD2 has zfeather materials")
        .to_string();
    let plain = "gfx/impact/bullethit_plaster";
    // a `blurWorld 5.0` menu's blur over the glow (cod2-materials.md 9.13)
    r.set_world_blur(5.0);
    draw_frames(&mut r, &fs, (eye, yaw), &[&feathered, plain], || {
        Some(crate::cod2_viewmodel::idle_draw(&rig, eye))
    });
    assert_clean(&errors, "CoD2 mp_toujane frame");
    // the body casts a shadow cookie onto the street (cod2-materials.md 9.8)
    let shaded = r.dyn_shadows.shaded(&r.device, &r.queue);
    eprintln!(
        "{} shadow cookies, {shaded} pixels shaded",
        r.cookies.live()
    );
    assert!(r.cookies.live() > 0 && shaded > 0);
}

/// mp_toujane's retail capture frame (`Cod2Draw`: turrets, flak wrecks,
/// brush models, the other client's body) at the default cvars, from the
/// spawn and from behind the body, each frame written as a PPM under
/// `VCOD_C4_SHOTS` for a byte compare of a renderer change.
#[test]
fn cod2_capture_frame_draws_lit() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    // the window's ramp, as `App::apply_render_cvars` sets it
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    vcod_cod2::model::register();
    let data = fs.read("maps/mp/mp_toujane.d3dbsp").expect("mp_toujane");
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    let view = crate::cod2_scene::tests::replay();
    let f = crate::cod2_scene::tests::mid(&view);
    let mut draw = crate::cod2_scene::Cod2Draw::new();
    draw.draw(&f, &fs, &mut r);
    let body = crate::cod2_scene::players(&f)[0].frame.origin;
    let shots = std::env::var_os("VCOD_C4_SHOTS").map(std::path::PathBuf::from);
    let behind = (body - Vec3::X * 100.0 + Vec3::Z * 40.0, 0.0);
    for (name, at) in [("spawn", spawn_eye(&bsp)), ("behind", behind)] {
        draw_frames(&mut r, &fs, at, &[], || None);
        assert_clean(&errors, &format!("CoD2 mp_toujane frame ({name})"));
        let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
        let lit = bgra
            .chunks(4)
            .filter(|p| p[0] > 8 || p[1] > 8 || p[2] > 8)
            .count();
        eprintln!("{name}: {lit} of {} pixels lit", w * h);
        assert!(lit > (w * h / 4) as usize, "{name}: mostly black");
        if let Some(dir) = &shots {
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            ppm.extend(bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0]]));
            std::fs::write(dir.join(format!("mp_toujane_{name}.ppm")), ppm).unwrap();
        }
    }
}

/// The cookie receivers over the world's depth prepass against on their
/// own depth (cod2-client-perf.md 11), mp_toujane's capture frame with
/// the prepass on, from the spawn and from behind the body: the frames'
/// pixels are the same, and under `VCOD_C4_SHOTS`, written as
/// `mp_toujane_<view>_<own|prepass>.ppm`.
#[test]
fn cod2_cookie_receivers_over_the_prepass() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    r.set_depth_prepass(true);
    vcod_cod2::model::register();
    let data = fs.read("maps/mp/mp_toujane.d3dbsp").expect("mp_toujane");
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    let view = crate::cod2_scene::tests::replay();
    let f = crate::cod2_scene::tests::mid(&view);
    let mut draw = crate::cod2_scene::Cod2Draw::new();
    draw.draw(&f, &fs, &mut r);
    let body = crate::cod2_scene::players(&f)[0].frame.origin;
    let shots = std::env::var_os("VCOD_C4_SHOTS").map(std::path::PathBuf::from);
    let behind = (body - Vec3::X * 100.0 + Vec3::Z * 40.0, 0.0);
    for (name, at) in [("spawn", spawn_eye(&bsp)), ("behind", behind)] {
        let mut frames = Vec::new();
        for (tag, on) in [("own", false), ("prepass", true)] {
            r.set_cookies_on_prepass(on);
            draw_frames(&mut r, &fs, at, &[], || None);
            assert_clean(&errors, &format!("CoD2 mp_toujane frame ({name}, {tag})"));
            let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
            if let Some(dir) = &shots {
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                ppm.extend(bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0]]));
                std::fs::write(dir.join(format!("mp_toujane_{name}_{tag}.ppm")), ppm).unwrap();
            }
            let shaded = r.dyn_shadows.shaded(&r.device, &r.queue);
            if name == "behind" {
                assert!(shaded > 0, "{name}, {tag}: no pixel under a cookie");
            }
            assert_eq!(r.cookie_receivers_on_prepass(), on);
            eprintln!("{name}, {tag}: {shaded} pixels under the cookies");
            frames.push(bgra);
        }
        let moved = frames[0]
            .chunks(4)
            .zip(frames[1].chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        eprintln!("{name}: {moved} pixels differ of {}", frames[0].len() / 4);
        assert_eq!(moved, 0, "{name}: the folded receivers moved pixels");
    }
}

/// mp_harbor's water (cod2-materials.md 9.12): the water pipeline, its
/// groups and the frame's height map upload, viewed from above a water
/// surface.
#[test]
fn cod2_water_builds_and_draws_without_validation_errors() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    vcod_cod2::model::register();
    let data = fs.read("maps/mp/mp_harbor.d3dbsp").expect("mp_harbor");
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    let soup = bsp
        .soups
        .iter()
        .find(|s| bsp.materials[usize::from(s.material)].name == "water_elalamein")
        .expect("mp_harbor draws water_elalamein");
    let on = Vec3::from_array(bsp.verts[soup.first_vertex as usize].pos);
    r.load_world(&bsp, &fs).unwrap();
    r.force_every_pass();
    let waters = r
        .world
        .as_ref()
        .and_then(|w| w.cod2.as_ref()?.water.as_ref())
        .map_or(0, |w| w.sims.len());
    assert_eq!(waters, 1);
    draw_frames(&mut r, &fs, (on + Vec3::Z * 60.0, 0.0), &[], || None);
    assert_clean(&errors, "CoD2 mp_harbor water frame");
}

/// A CoD2 model's skin image uploads only where a stage reads it: a skin
/// whose stages bind their images by path takes the white bucket image.
#[test]
fn cod2_dynamic_skins_upload_only_what_a_stage_reads() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    vcod_cod2::model::register();
    let m = model::load(&fs, "health_small").unwrap();
    r.upload_dynamic_model(&fs, &m).expect("the model uploads");
    let d = &r.dynamic;
    let mut by_path = 0;
    for model in &d.models {
        for (name, ent) in model.vm.skins.iter().zip(&model.skins) {
            let h = d.skin_images[name];
            assert_eq!(h == WHITE, !ent.reads_skin_image(), "{name}'s handle");
            by_path += usize::from(!ent.reads_skin_image());
        }
    }
    assert!(by_path > 0, "no skin binds its images by path");
    assert_clean(&errors, "CoD2 dynamic model upload");
}

/// The CoD1 twin: the S&D bomb's `timer_face.dds` skin has a `skins/`
/// block that maps its images by path, so its own image never uploads,
/// through the prewarm's batch or alone.
#[test]
fn cod1_dynamic_skins_upload_only_what_a_stage_reads() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    let bomb = model::load(&fs, "mp_bomb1").unwrap();
    let bomb2 = model::load(&fs, "mp_bomb2").unwrap();
    r.upload_dynamic_models(&fs, &[&bomb]);
    r.upload_dynamic_model(&fs, &bomb2)
        .expect("the model uploads");
    let d = &r.dynamic;
    let mut by_path = Vec::new();
    for model in &d.models {
        for (name, ent) in model.vm.skins.iter().zip(&model.skins) {
            assert_eq!(
                d.skin_images[name] == WHITE,
                !ent.reads_skin_image(),
                "{name}'s handle"
            );
            if !ent.reads_skin_image() {
                by_path.push(name.to_ascii_lowercase());
            }
        }
    }
    assert!(by_path.iter().any(|n| n == "timer_face.dds"), "{by_path:?}");
    assert_clean(&errors, "CoD1 dynamic model upload");
}

/// A model uploaded after mp_carentan's first frame, whose skin's shape
/// no bucket held yet: the tables group rebinds the new bucket before the
/// next frame, which draws the body with its skin, not with white.
#[test]
fn cod1_lazy_model_after_first_frame_draws_its_skin() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    let (eye, yaw) = spawn_eye(&bsp);
    let (fwd, _, _) = crate::camera::basis(yaw.to_radians(), 0.0);
    let shot = |r: &mut Renderer| {
        draw_frames(r, &fs, (eye, yaw), &[], || None);
        r.read_offscreen().expect("offscreen target").2
    };
    shot(&mut r);
    let buckets = r.tables.images.views().len();
    let body = model::load(&fs, "playerbody_american_airborne").unwrap();
    let handle = r
        .upload_dynamic_model(&fs, &body)
        .expect("the body uploads");
    assert!(
        r.tables.images.views().len() > buckets,
        "the body's skins fit buckets the map made; pick a model with a new shape"
    );
    r.set_dynamic_models(&[DynamicModelInstance {
        model: handle,
        transform: glam::Mat4::from_translation(eye + fwd * 80.0 - Vec3::Z * 60.0),
        bones: None,
        light_origin: eye,
        shader_time: None,
        lod_scale: 0.0,
    }]);
    let skinned = shot(&mut r);
    assert_clean(&errors, "CoD1 lazy model frame");
    for m in &mut r.dynamic.models {
        m.vm.skin_images.fill(WHITE);
    }
    let white = shot(&mut r);
    assert_clean(&errors, "CoD1 lazy model frame, white skins");
    assert_ne!(skinned, white, "the body draws its skin");
}

/// The kar98k view model on mp_carentan keeps its skins through two map
/// loads with no new `set_viewmodel`, as a client keeps its gun: each load
/// empties the tables' buckets, and mp_brecourt's images take the layers
/// the gun's had. A body uploaded back on mp_carentan takes the geometry
/// pool's first rows, the gun's before the loads. The frame is the first
/// one, the gun's images forced white change it, and a `set_viewmodel` of
/// the same gun uploads nothing: its parts went back in the cache.
#[test]
fn cod1_view_model_keeps_its_skins_through_map_loads() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    let map = |name: &str| {
        let data = fs.read(&format!("maps/mp/{name}.bsp")).expect(name);
        vcod_common::mapworld::load(&data).unwrap()
    };
    let carentan = map("mp_carentan");
    r.load_world(&carentan, &fs).unwrap();
    let (eye, yaw) = spawn_eye(&carentan);
    let (models, _) = crate::viewmodel::load_view_weapon(&fs, "kar98k_mp", None).unwrap();
    r.set_viewmodel(&fs, &models);
    let bone_sets: Vec<_> = models
        .iter()
        .map(|m| vec![glam::Mat4::IDENTITY; m.bones.len().max(1)])
        .collect();
    let shot = |r: &mut Renderer| {
        let vm = || {
            Some(VmDraw {
                transform: glam::Mat4::IDENTITY,
                light_origin: eye,
                fov_x: 0.0,
                bone_sets: bone_sets.clone(),
            })
        };
        draw_frames(r, &fs, (eye, yaw), &[], vm);
        r.read_offscreen().expect("offscreen target").2
    };
    let first = shot(&mut r);
    r.load_world(&map("mp_brecourt"), &fs).unwrap();
    r.load_world(&carentan, &fs).unwrap();
    let body = model::load(&fs, "playerbody_american_airborne").unwrap();
    r.upload_dynamic_model(&fs, &body)
        .expect("the body uploads");
    let again = shot(&mut r);
    assert_clean(&errors, "CoD1 view model after map loads");
    assert!(first == again, "the gun draws as before the loads");
    for images in &mut r.vm_pass.images {
        images.fill(WHITE);
    }
    let white = shot(&mut r);
    assert!(first != white, "the gun draws its skins");
    let uses = r.viewmodel_first_uses();
    r.set_viewmodel(&fs, &models);
    assert_eq!(
        r.viewmodel_first_uses(),
        uses,
        "the parts written back at the unloads stay cached"
    );
}

/// The kar98k view model drawn on mp_carentan after a body upload, then the
/// mp40 set, then mp_chateau after an unload, which resets the geometry pool
/// and the view model cache. The drawn mp40's parts go back in first and the
/// body follows, onto rows the cached kar98k had; the kar98k's
/// `set_viewmodel` on mp_chateau uploads its parts again, and the frame and
/// images are a fresh renderer's on mp_chateau with the same order of
/// uploads: carentan's are gone.
#[test]
fn cod1_map_change_draws_the_gun() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let map = |name: &str| {
        let data = fs.read(&format!("maps/mp/{name}.bsp")).expect(name);
        vcod_common::mapworld::load(&data).unwrap()
    };
    let (carentan, chateau) = (map("mp_carentan"), map("mp_chateau"));
    let body = model::load(&fs, "playerbody_american_airborne").unwrap();
    let (models, _) = crate::viewmodel::load_view_weapon(&fs, "kar98k_mp", None).unwrap();
    let (mp40, _) = crate::viewmodel::load_view_weapon(&fs, "mp40_mp", None).unwrap();
    let bone_sets: Vec<_> = models
        .iter()
        .map(|m| vec![glam::Mat4::IDENTITY; m.bones.len().max(1)])
        .collect();
    let shot = |r: &mut Renderer, bsp: &MapWorld, gun: bool| {
        let (eye, yaw) = spawn_eye(bsp);
        let vm = || {
            gun.then(|| VmDraw {
                transform: glam::Mat4::IDENTITY,
                light_origin: eye,
                fov_x: 0.0,
                bone_sets: bone_sets.clone(),
            })
        };
        draw_frames(r, &fs, (eye, yaw), &[], vm);
        r.read_offscreen().expect("offscreen target")
    };
    let renderer = || {
        let (mut r, errors) = Renderer::headless(&fs, false, 1)?;
        r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
        Some((r, errors))
    };
    let (fresh, fresh_layers) = {
        let Some((mut r, errors)) = renderer() else {
            eprintln!("no adapter with BC textures; skipped");
            return;
        };
        r.load_world(&chateau, &fs).unwrap();
        r.set_viewmodel(&fs, &mp40);
        r.upload_dynamic_model(&fs, &body)
            .expect("the body uploads");
        r.set_viewmodel(&fs, &models);
        let frame = shot(&mut r, &chateau, true);
        assert_clean(&errors, "CoD1 gun on a fresh mp_chateau");
        (frame, r.tables.images.layers())
    };
    let (mut r, errors) = renderer().expect("the adapter above");
    r.load_world(&carentan, &fs).unwrap();
    r.upload_dynamic_model(&fs, &body)
        .expect("the body uploads");
    r.set_viewmodel(&fs, &models);
    shot(&mut r, &carentan, true);
    r.set_viewmodel(&fs, &mp40);
    r.unload_world();
    r.load_world(&chateau, &fs).unwrap();
    r.upload_dynamic_model(&fs, &body)
        .expect("the body uploads");
    r.set_viewmodel(&fs, &models);
    let (w, h, gun) = shot(&mut r, &chateau, true);
    assert_clean(&errors, "CoD1 gun after a map change");
    assert!(gun == fresh.2, "the gun draws as on a fresh renderer");
    assert_eq!(
        r.tables.images.layers(),
        fresh_layers,
        "the images are the fixed ones and mp_chateau's"
    );
    let (_, _, bare) = shot(&mut r, &chateau, false);
    // the bottom right quarter, where the gun draws
    let quarter = |px: &[u8]| -> Vec<u8> {
        let row = 4 * w as usize;
        (h as usize / 2..h as usize)
            .flat_map(|y| px[y * row + row / 2..(y + 1) * row].to_vec())
            .collect()
    };
    assert!(quarter(&gun) != quarter(&bare), "the gun draws");
}

/// The front end with no map loaded, single-sampled as CoD2 runs by
/// default (`r_aaSamples` 1): the HUD draws in the pass that carries the
/// depth target, so its pipeline must name the depth format too.
#[test]
fn cod2_menu_draws_single_sampled_without_validation_errors() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.set_hud_quads(
        &fs,
        vec![HudQuad {
            verts: [[10.0, 10.0], [60.0, 10.0], [60.0, 60.0], [10.0, 60.0]],
            uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            rgba: [1.0; 4],
            texture: "white".into(),
        }],
    );
    let eye = Vec3::ZERO;
    let (fwd, _, up) = crate::camera::basis(0.0, 0.0);
    let frame = Frame {
        view_proj: crate::camera::view_proj_from(eye, 0.0, 0.0, 0.0, 80.0, r.aspect()),
        eye,
        fwd,
        up,
        time: 1.0,
        fov_x: 80.0,
        cull: CullMode::On,
        hud_lines: vec!["menu".into()],
    };
    r.render(frame, None);
    r.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the frame finishes");
    assert_clean(&errors, "CoD2 menu frame");
}

/// A brush model that starts to move, leaves the snapshot or comes back to
/// rest while the view holds still changes what the world gathers; one that
/// stands keeps the gather.
#[test]
fn cod1_still_view_regathers_when_a_brush_model_changes() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    let data = fs.read("maps/mp/mp_chateau.bsp").expect("mp_chateau");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    let gate = brush_model(&bsp, "targetname", "gate right");
    let (pose, centre, face) = door_swing(&bsp, gate, 45.0);
    let eye = centre - face * 160.0;
    let yaw = (centre.y - eye.y).atan2(centre.x - eye.x).to_degrees();
    let poses = |gate_pose: Option<glam::Mat4>| -> Vec<(usize, glam::Mat4)> {
        (1..bsp.models.len())
            .filter_map(|m| {
                let p = if m == gate {
                    gate_pose?
                } else {
                    glam::Mat4::IDENTITY
                };
                Some((m, p))
            })
            .collect()
    };
    let gathered = |r: &Renderer| r.world.as_ref().expect("a world").gathered_from.clone();
    let rest = Some(glam::Mat4::IDENTITY);
    r.set_submodels(&poses(rest));
    draw_view(&mut r, eye, yaw);
    let at_rest = gathered(&r);
    r.set_submodels(&poses(rest));
    assert!(
        r.world.as_ref().unwrap().gathered_key.is_some(),
        "unmoved models drop the kept gather"
    );
    for (what, gate_pose) in [
        ("moved", Some(pose)),
        ("back at rest", rest),
        ("removed", None),
        ("returned", rest),
    ] {
        r.set_submodels(&poses(gate_pose));
        draw_view(&mut r, eye, yaw);
        let got = gathered(&r);
        // the same frame with nothing kept
        r.world.as_mut().unwrap().gathered_key = None;
        draw_view(&mut r, eye, yaw);
        let want = gathered(&r);
        assert_eq!(
            want == at_rest,
            gate_pose == rest,
            "{what}: the gate is out of view"
        );
        assert!(got == want, "{what}: the still view kept a stale gather");
    }
    assert_clean(&errors, "still view");
}

/// mp_chateau's right gate (mp_carentan has no hinged brush model) at
/// half its swing under an fx light, through [`door_mid_swing`]: the
/// stage path draws it and the dlight pass lights it as a moved model.
/// With `VCOD_C1_SHOTS=<dir>` the frame is written there as
/// `mp_chateau_gate_swing.tga`.
#[test]
fn cod1_door_mid_swing_shot() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let data = fs.read("maps/mp/mp_chateau.bsp").expect("mp_chateau");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    let gate = brush_model(&bsp, "targetname", "gate right");
    let shot = ("VCOD_C1_SHOTS", "mp_chateau_gate_swing.tga");
    if let Some(runs) = door_mid_swing((&fs, &bsp), gate, -160.0, shot) {
        assert!(runs > 0, "the light skipped the moved gate");
    }
}

/// The CoD2 twin through the lit path: no stock CoD2 MP map hinges a door,
/// so mp_brecourt's first breakable wall panel (`script_exploder` 85792,
/// a door-sized brush model) at half a swing. With `VCOD_C4_SHOTS=<dir>`
/// the frame is written there as `mp_brecourt_wall_swing.tga`.
#[test]
fn cod2_door_mid_swing_shot() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    vcod_cod2::model::register();
    let data = fs.read("maps/mp/mp_brecourt.d3dbsp").expect("mp_brecourt");
    let bsp = vcod_cod2::world::from_bytes(&data).unwrap();
    let wall = brush_model(&bsp, "script_exploder", "85792");
    let shot = ("VCOD_C4_SHOTS", "mp_brecourt_wall_swing.tga");
    // CoD2's lit world draws no dlight pass, so the light reaches no run
    door_mid_swing((&fs, &bsp), wall, -160.0, shot);
}

/// `vc_shadows` with a player body between mp_carentan's sun and the
/// spawn floor, so the shadow pass draws an entity caster: the frame
/// differs from the same view without the body. With `VCOD_C1_SHOTS=<dir>`
/// it is written there as `mp_carentan_vc_shadows.tga`.
#[test]
fn cod1_vc_shadows_entity_casters_shot() {
    let Some(fs) = vcod_common::testing::game_fs() else {
        return;
    };
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    let Some((mut r, errors)) = Renderer::headless(&fs, false, 1) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    r.load_world(&bsp, &fs).unwrap();
    r.set_shadows(true);
    let sun = r
        .dynamic
        .lighting
        .as_ref()
        .and_then(|l| l.sun())
        .expect("mp_carentan has a sun");
    let floor = floor_under(&bsp, spawn_eye(&bsp).0);
    let away = (-sun.dir * Vec3::new(1.0, 1.0, 0.0)).normalize();
    let eye = floor + away * 160.0 + Vec3::Z * 64.0;
    let yaw = (-away.y).atan2(-away.x).to_degrees();
    let body = model::load(&fs, "playerbody_american_airborne").unwrap();
    let handle = r
        .upload_dynamic_model(&fs, &body)
        .expect("the body uploads");
    let caster = [DynamicModelInstance {
        model: handle,
        transform: glam::Mat4::from_translation(floor + sun.dir * 60.0 - Vec3::Z * 36.0),
        bones: None,
        light_origin: floor,
        shader_time: None,
        lod_scale: 0.0,
    }];
    // both shots darken with the sun keep, which lands a busy machine's
    // frames after the first shadowed one
    draw_view(&mut r, eye, yaw);
    r.wait_for_sun_keep();
    let mut shot = |casters: &[DynamicModelInstance]| {
        r.set_dynamic_models(casters);
        // the static shadow layer fills a slice a frame
        for _ in 0..4 {
            draw_view(&mut r, eye, yaw);
        }
        r.read_offscreen().expect("offscreen target")
    };
    let (_, _, bare) = shot(&[]);
    let (w, h, cast) = shot(&caster);
    assert_clean(&errors, "CoD1 mp_carentan vc_shadows frames");
    assert!(bare != cast, "the body drew nothing");
    write_shot("mp_carentan_vc_shadows.tga", w, h, &cast);
}

/// mp_crash with SSAO on, so the scene pass splits at `split_at` for the
/// occlusion: the frame differs from the same view with SSAO off. With
/// `VCOD_C4_SHOTS=<dir>` it is written there as `mp_crash_ssao.tga`.
#[test]
fn cod4_ssao_split_shot() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let dir = install.root().to_path_buf();
    let fs = crate::cod4_fly::open_fs(&dir, None, None).unwrap();
    let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, (640, 384)) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    let ents = crate::cod4_fly::EntityAssets {
        models: Vec::new(),
        weapons: Vec::new(),
    };
    let map = crate::cod4_fly::load(&dir, None, "mp_crash", &ents).unwrap();
    r.set_material_lib(map.materials.clone());
    r.load_world(&map.bsp, &fs).unwrap();
    let (o, yaw) = map.spawn;
    let eye = Vec3::from(o) + Vec3::Z * 60.0;
    let mut shot = |ssao: f32| {
        r.set_ssao(ssao);
        draw_view(&mut r, eye, yaw);
        draw_view(&mut r, eye, yaw);
        r.read_offscreen().expect("offscreen target")
    };
    let (_, _, off) = shot(0.0);
    let (w, h, on) = shot(1.0);
    assert_clean(&errors, "CoD4 mp_crash SSAO frames");
    assert!(off != on, "SSAO moved no pixel");
    write_shot_under("VCOD_C4_SHOTS", "mp_crash_ssao.tga", w, h, &on);
}
