//! The renderer's settings and readouts: resize, the cvar setters, the counts
//! and F3 lines, capture requests.

use super::*;

/// CoD4's Options switches the renderer reads (cod4-front-end.md 9):
/// `r_glow_allowed`, `r_specular`, `r_drawWater`, `r_zFeather`, `r_dof_enable`
/// and `r_distortion`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cod4Options {
    pub glow: bool,
    pub specular: bool,
    pub water: bool,
    pub zfeather: bool,
    pub dof: bool,
    pub distortion: bool,
    /// `r_fog`; off, no draw fogs (the camera's fog mode 0).
    pub fog: bool,
    /// `r_vc_normalMaps` (vcod's) and `r_normalMap`: off, no CoD4 set reads its normal map
    /// ([`cod2::Cod2World::set_normal_maps`]).
    pub normal_maps: bool,
    /// `r_vc_film` (vcod's): off, the level's film grade is not drawn.
    pub film: bool,
    /// `r_specularMap` "White".
    pub white_specular: bool,
    /// `r_fullbright`: the CoD4 sets draw unlit, and no film, glow, blur or depth of field runs.
    pub fullbright: bool,
    /// `r_lightTweakSunLight` where it is not the map's own.
    pub sun_light: Option<f32>,
}

/// What the CoD4 sets' shaders read of [`Cod4Options`] in one float: cod2_world.wgsl's
/// `time_pad.w`, cod2_model.wgsl's `cod4_switches`.
const COD4_NO_SPECULAR: u32 = 1;
const COD4_UNLIT: u32 = 2;
/// The entities' and the view weapon's; the world's is in its material records.
const COD4_FLAT_NORMALS: u32 = 4;
const COD4_WHITE_SPECULAR: u32 = 8;

impl Cod4Options {
    pub(super) fn switches(&self) -> f32 {
        [
            (!self.specular, COD4_NO_SPECULAR),
            (self.fullbright, COD4_UNLIT),
            (!self.normal_maps, COD4_FLAT_NORMALS),
            (self.white_specular, COD4_WHITE_SPECULAR),
        ]
        .map(|(on, bit)| if on { bit } else { 0 })
        .iter()
        .sum::<u32>() as f32
    }
}

impl Default for Cod4Options {
    fn default() -> Self {
        Cod4Options {
            glow: true,
            specular: true,
            water: true,
            zfeather: true,
            dof: true,
            distortion: true,
            fog: true,
            normal_maps: true,
            film: true,
            white_specular: false,
            fullbright: false,
            sun_light: None,
        }
    }
}

/// The world's blur radius under menus that blur it by `menus`: `r_blur`, a server's script's as a
/// rule, joins it (cod2-materials.md 9.13; CoD4 iw3mp.exe 0x63c1d2).
pub(crate) fn world_blur(menus: f32, shell: &crate::console::shell::Shell) -> f32 {
    menus.hypot(shell.cvar_f32("r_blur"))
}

impl Renderer {
    pub fn resize(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        let max = self.device.limits().max_texture_dimension_2d;
        let (w, h) = (w.min(max), h.min(max));
        if (w, h) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.reconfigure();
        self.msaa_view = create_msaa_view(&self.device, self.world_format, w, h, self.samples);
        self.depth_view = create_depth_view(&self.device, w, h, self.samples);
        self.gamma.resize(&self.device, w, h);
        self.ssao.resize(&self.device, &self.depth_view, w, h);
        self.soft.resize(&self.device, &self.depth_view, w, h);
        self.scene_copy.resize(&self.device, self.soft.linz(), w, h);
        self.cod2_glow.resize(&self.device, w, h);
        self.post
            .resize(&self.device, self.cod2_glow.result(), w, h);
        self.dof.resize(&self.device, w, h);
        let src = if self.effects_read_post {
            self.post.world_view()
        } else {
            self.gamma.scene_view()
        };
        self.bloom.resize(&self.device, src, w, h);
        self.shafts
            .resize(&self.device, src, &self.depth_view, w, h);
        self.screen_blend.resize(&self.device, w, h);
        self.fit_dynamic_shadows();
    }

    /// The dynamic shadow is the screen's size on a CoD2 map, as the prepass depth its receivers
    /// test, and one white texel elsewhere.
    pub(super) fn fit_dynamic_shadows(&mut self) {
        let (w, h) = match self.dynamic.cod2_light {
            Some(_) => (self.config.width, self.config.height),
            None => (1, 1),
        };
        let t = self.dyn_shadows.view().texture();
        if (t.width(), t.height()) != (w, h) {
            self.dyn_shadows = cod2_cookie::DynamicShadows::new(&self.device, &self.queue, w, h);
            self.rebuild_camera_bg();
        }
    }

    /// The shellshock's screen blend for the next frame
    /// (`play::shock::ShockFrame::blend_ms`): `Some` blends the
    /// last capture over the 3D view and captures again, `None` drops it.
    pub fn set_screen_blend(&mut self, trail: Option<crate::screen_blend::Trail>) {
        self.shock_blend = trail;
    }

    /// This frame's CoD4 depth of field (`cod4_client`); drawn under
    /// `r_dof_enable` when [`crate::cod4_dof::Dof::used`].
    pub fn set_cod4_dof(&mut self, dof: crate::cod4_dof::Dof) {
        self.cod4_dof = Some(dof);
    }

    /// For the next frame only; without one the frame takes
    /// [`Self::set_screen_blend`]'s.
    pub fn set_cod4_shock(&mut self, screen: Option<crate::play::cod4_shock::Screen>) {
        self.cod4_shock = screen;
    }

    /// CoD2's and CoD4's view blur for the next frames, in 480-high virtual units (a `blurWorld`
    /// menu's, `Ui::blur_world` and `ScriptMenus::blur_world`); 0 draws it sharp.
    pub fn set_world_blur(&mut self, radius: f32) {
        self.world_blur = radius;
    }

    /// A CoD4 level's vision set for the next frame: the film tweak runs
    /// in the post pass and the glow replaces CoD2's default one (`None`
    /// draws none). `None` leaves CoD1's and CoD2's own.
    pub fn set_level_look(&mut self, look: Option<LevelLook>) {
        self.level.look = look;
    }

    /// A CoD4 map's own `sunLight`.
    pub fn map_sun_light(&self) -> Option<f32> {
        let sun = self.world.as_ref()?.cod2.as_ref()?.map_sun?;
        Some(sun.light)
    }

    /// Whether the world draws into the float target (`vc_hdr` when the
    /// renderer was built).
    pub fn hdr(&self) -> bool {
        self.world_format == HDR_FORMAT
    }

    /// The scene's sample count the renderer was built with (1 or 4).
    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// `r_textureMode`, applied from the next frame: new samplers and the
    /// group-0 bind groups that hold them, as `GL_TextureMode` (0x4ea530)
    /// resets every mipmapped image's filter in place.
    pub fn set_texture_filter(&mut self, filter: texture_settings::Filters) {
        if filter == self.textures.filter {
            return;
        }
        self.textures.filter = filter;
        self.tex_samplers = TexSamplers::new(&self.device, &filter);
        self.tables.set_samplers(&self.tex_samplers);
        self.sun_shadow.drop_statics();
        self.rebuild_camera_bg();
        self.vm_pass.uniform_bg = vm_uniform_group(
            &self.device,
            &self.vm_pass.uniform_layout,
            &self.vm_pass.uniform_buf,
            &self.tex_samplers,
            &self.sun_shadow,
        );
        if let Some(flare) = self.level.sky.as_mut().and_then(|s| s.flare.as_mut()) {
            flare.set_samplers(&self.device, &self.tex_samplers);
        }
        if let Some(flare) = &mut self.level.light_flares {
            flare.set_samplers(&self.device, &self.tex_samplers);
        }
        for tex in self.hud_pass.textures.values_mut().flatten() {
            tex.bg = hud_bind_group(
                &self.device,
                &self.hud_pass.texture_layout,
                &self.tex_samplers,
                &tex.view,
                tex.how,
            );
        }
    }

    /// The `sc_*` dvars CoD2's shadow cookies read.
    pub fn set_cookie_settings(&mut self, s: CookieSettings) {
        self.cookies.settings = s;
    }

    /// The scene entities that may cast a shadow cookie this frame, each a
    /// range of the instances last handed to [`Self::set_dynamic_models`].
    pub fn set_cookie_entities(&mut self, entities: Vec<CookieEntity>) {
        self.cookies.entities = entities;
    }

    /// `vc_shadows`: builds the shadow pass on the first frame it is on,
    /// drops it when it goes off.
    pub fn set_shadows(&mut self, on: bool) {
        if on == self.shadows.is_some() {
            return;
        }
        self.shadows = on.then(|| {
            shadows::ShadowPass::new(
                &self.device,
                &self.queue,
                self.world_format,
                self.samples,
                shadows::EntLayouts {
                    tables: &self.tables.layout,
                    bones: &self.dynamic.bone_layout,
                    vertex: crate::entity_material::vertex_layout(),
                },
                shadows::WorldLayouts {
                    material: &self.kit.material_layout,
                    stage: &self.kit.stage_layout,
                },
            )
        });
        // the camera groups bind the receiver inputs of the new state
        self.rebuild_camera_bg();
    }

    /// The camera group over `camera` (the shared Camera block or a moved
    /// brush model's) and the renderer's receiver inputs and samplers.
    pub(super) fn camera_group(&self, camera: &wgpu::Buffer, filter: TexFilter) -> wgpu::BindGroup {
        camera_bind_group(
            &self.device,
            &self.camera_layout,
            camera,
            &self.shadow_receive(),
            (&self.tex_samplers, filter),
            self.dyn_shadows.view(),
            &self.sun_shadow,
        )
    }

    /// Rebuilds the camera group after an input it binds changed; the moved
    /// brush models' groups are rebuilt as the next frame needs them.
    pub(super) fn rebuild_camera_bg(&mut self) {
        self.camera_bg = self.camera_group(&self.camera_buf, TexFilter::Common);
        self.cloud_bg = self.camera_group(&self.camera_buf, TexFilter::Aniso4Trilinear);
        self.moved_cams.clear();
    }

    pub(super) fn shadow_receive(&self) -> shadows::Receive<'_> {
        self.shadows
            .as_ref()
            .map_or_else(|| self.shadow_off.receive(), shadows::ShadowPass::receive)
    }

    /// The F3 `shadow:` line while `vc_shadows` is on.
    pub fn shadow_debug(&self) -> Option<String> {
        self.shadows.as_ref().map(shadows::ShadowPass::debug_line)
    }

    /// `r_gamma`, already clamped to retail's range, and retail's overbright
    /// bits (`gamma::overbright_bits`); applied from the next frame.
    pub fn set_gamma(&mut self, gamma: f32, overbright: u32) {
        self.gamma.set_gamma(&self.queue, gamma, overbright);
        self.identity_light = crate::gamma::identity_light(overbright);
    }

    /// `vc_sunShafts` (0 off), applied from the next frame.
    pub fn set_sun_shafts(&mut self, strength: f32) {
        self.shafts.set_strength(strength);
    }

    /// `vc_softParticles`, applied from the next frame; 0 is off.
    pub fn set_soft_particles(&mut self, scale: f32) {
        self.soft.set_scale(&self.queue, scale);
    }

    /// `vc_ssao`, applied from the next frame; 0 is off.
    pub fn set_ssao(&mut self, strength: f32) {
        self.ssao.set_strength(strength);
    }

    /// Whether the F3 overlay is up, whose `ssao` line alone reads the frame's GPU times.
    pub fn set_debug_overlay(&mut self, on: bool) {
        self.ssao.timed = on;
    }

    /// The F3 `ssao` line: strength and smoothed GPU ms for the scene
    /// passes and the SSAO passes alone.
    pub fn ssao_line(&self) -> String {
        let s = self.ssao.strength();
        let head = if s > 0.0 {
            format!("ssao {s}")
        } else {
            "ssao off".to_string()
        };
        match self.ssao.timer().map(|t| t.ms()) {
            Some((scene, Some(ao))) => format!("{head}  gpu scene {scene:.2}ms ao {ao:.2}ms"),
            Some((scene, None)) => format!("{head}  gpu scene {scene:.2}ms"),
            None => format!("{head}  (no gpu timestamps)"),
        }
    }

    /// `r_swapInterval`, read every frame (`GLimp_EndFrame` 0x50a610 calls
    /// `wglSwapIntervalEXT` when it changes): 0 presents without waiting
    /// for the vertical blank.
    pub fn set_swap_interval(&mut self, on: bool) {
        let mode = if on {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        if self.config.present_mode != mode {
            self.config.present_mode = mode;
            self.reconfigure();
        }
    }

    /// The last frame's draws and state sets.
    #[cfg(test)]
    pub(crate) fn census(&self) -> PassCensus {
        self.census.get()
    }

    /// The table uncompressed images bake in from the next `load_world`
    /// (`gamma::texture_table`), `None` for none. HUD images reload under a
    /// new one, as retail reloads every image at a map load.
    pub fn set_image_gamma(&mut self, table: Option<[u8; 256]>) {
        if table != self.image_gamma {
            self.hud_pass.textures.clear();
        }
        self.image_gamma = table;
    }

    pub fn image_gamma(&self) -> Option<[u8; 256]> {
        self.image_gamma
    }

    /// Reads the next frame `render` draws back for [`Self::take_capture`]
    /// (`screenshot`, `cl_avidemo`): as the screen shows it, or with
    /// `pre_gamma` the framebuffer's bytes before the gamma ramp.
    pub fn request_capture(&mut self, pre_gamma: bool) {
        self.capture_wanted = Some(pre_gamma);
    }

    /// The frame [`Self::request_capture`] asked for, once drawn: `None`
    /// before that, `Some(None)` when it could not be read back.
    pub fn take_capture(&mut self) -> Option<Option<Capture>> {
        self.captured.take()
    }

    /// The surface to the config, at once or for an outdated swapchain.
    pub(super) fn reconfigure(&mut self) {
        // a surface with a texture out cannot be configured
        self.begun = None;
        if let Target::Surface(s) = &self.target {
            s.configure(&self.device, &self.config);
        }
    }

    /// The dynamic models' LOD pick, for the debug overlay.
    pub fn lod_counts(&self) -> LodCounts {
        self.dynamic.lod_counts
    }

    /// (world draw calls, dynamic instances, bone matrices) for the debug overlay.
    pub fn debug_counts(&self) -> (usize, usize, usize) {
        (
            self.world.as_ref().map_or(0, |w| w.draws.len()),
            self.dynamic.instances.len(),
            self.dynamic.bone_mats.len(),
        )
    }

    /// What the meshes uploaded since the map load take.
    pub fn model_bytes(&self) -> usize {
        self.dynamic.pool.held()
    }

    pub fn vis_counts(&self) -> &VisCounts {
        &self.level.vis_counts
    }

    /// (stage draws emitted last frame, dlight draws last frame, stages
    /// dropped at load, unique shader-lib warnings) for the F3 `shader:` line.
    pub fn shader_stats(&self) -> (usize, usize, usize, usize) {
        (
            self.world.as_ref().map_or(0, |w| w.stage_draws_last),
            self.world.as_ref().map_or(0, |w| {
                w.dlight_runs
                    .iter()
                    .map(|r| w.dlights_of_batch[r.draw.batch as usize].len())
                    .sum()
            }),
            self.shader_dropped,
            self.lib_warn_count,
        )
    }

    /// The F3 `spotshadow` line.
    pub fn spot_shadow_line(&self) -> String {
        self.sun_shadow.spot_line()
    }

    /// The shadowed spot lights and their fades, a tile each.
    #[cfg(test)]
    pub fn shadowed_spots(&self) -> Vec<(usize, f32)> {
        self.sun_shadow.spots()
    }

    /// The F3 `sunshadow` line.
    pub fn sun_shadow_line(&self) -> String {
        self.sun_shadow.debug_line()
    }

    /// The aspect every 3D view projects at: the window's, or a CoD4
    /// session's `view_aspect`.
    pub fn aspect(&self) -> f32 {
        self.view_aspect
            .unwrap_or(self.config.width as f32 / self.config.height.max(1) as f32)
    }

    /// `proj` on the pixels the world's game puts it on.
    pub(super) fn on_pixels(&self, proj: glam::Mat4) -> glam::Mat4 {
        match &self.world {
            Some(w) if !w.cod1 => crate::camera::d3d9_pixels(proj, self.screen_size()),
            _ => proj,
        }
    }

    /// Pixels.
    pub fn screen_size(&self) -> (f32, f32) {
        (self.config.width as f32, self.config.height as f32)
    }
}
