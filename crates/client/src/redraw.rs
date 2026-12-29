//! `App::window_event`'s `RedrawRequested`: one frame.

use super::*;
use vcod_common::fguard;

/// A device lost again this soon after a rebuild ends vcod.
const REBUILD_GAP: std::time::Duration = std::time::Duration::from_secs(10);

impl App {
    /// Requests the next frame too: every early return of `redraw_frame` keeps the redraw chain
    /// going.
    pub(crate) fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        self.redraw_frame(event_loop);
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// What the GPU reported since the last frame, ahead of this one's uploads. Full memory ends
    /// the game; a lost device costs one `rebuild`, or it is the error vcod ends with.
    pub(crate) fn gpu_fault(&mut self, rebuild: impl FnOnce(&mut Self)) -> Result<()> {
        use renderer::gpu_fault::GpuFault;
        match self.renderer.as_ref().and_then(|r| r.faults.take()) {
            None => {}
            Some(GpuFault::OutOfMemory) => {
                let why = "Not enough video memory. Lower the texture quality in the options \
                           (r_picmip), then try again.";
                if self.game_or_join() {
                    self.disconnect(Some(why.into()));
                } else {
                    self.tell_player(why);
                }
            }
            Some(GpuFault::Lost(why)) => {
                let stopped = format!("The graphics driver stopped ({why}). Restart vcod.");
                if self.gpu_rebuilt.is_some_and(|t| t.elapsed() < REBUILD_GAP) {
                    return Err(anyhow!(stopped));
                }
                log::warn!("the graphics device is lost ({why}): the renderer is built again");
                rebuild(self);
                self.gpu_rebuilt = Some(Instant::now());
                if let Some(e) = self.error.take() {
                    return Err(e.context(stopped));
                }
            }
        }
        Ok(())
    }

    fn redraw_frame(&mut self, event_loop: &ActiveEventLoop) {
        let frame_start = Instant::now();
        if let Err(e) = self.gpu_fault(|app| app.rebuild_renderer(event_loop)) {
            return self.fail(event_loop, e);
        }
        self.mouse_frame();
        // Ahead of the script menus, which load off the map's own search
        // path. A drop or a failed load ends the game with its reason.
        if let Err(e) = self.cod2_level() {
            self.disconnect(Some(format!("{e:#}")));
        }
        if !self.session.level_pending() {
            self.cod2_script_menus();
        }
        let now = frame_clock::tick(Instant::now(), self.avidemo());
        let dt = now
            .saturating_duration_since(self.last_frame)
            .as_secs_f32()
            .min(0.1);
        self.last_frame = now;
        let elapsed = now.saturating_duration_since(self.start);
        let time = elapsed.as_secs_f64();
        let local_ms = elapsed.as_secs_f64() * 1000.0;
        let cull = self.cull_mode;
        let blood = self.shell.cvar_bool("cg_blood");
        let eject_brass = self.shell.cvar_bool("cg_brass");
        self.texture_mode_changed();
        self.audio
            .set_master_volume(self.shell.cvar_f32(audio::volume_cvar(&self.shell)));
        self.audio.watch_device(&self.fs, dt * 1000.0);
        let gamma = gamma_cvar(&mut self.shell);
        let fullscreen = self
            .window
            .as_ref()
            .is_some_and(|w| w.fullscreen().is_some());
        let overbright = gamma::overbright_bits(self.fs.game(), fullscreen, !self.ignore_hw_gamma);
        // A refused or failed join or load comes back to the main menu with its reason.
        if let Err(e) = self.cod4_join_frame() {
            self.unload_world();
            self.cod4_join_ended(Some(format!("{e:#}")));
        }
        if let Err(e) = self.cod4_level() {
            self.disconnect(Some(format!("{e:#}")));
        }
        // `w`, an out-of-band `disconnect` or silence: the reason is the server's notice
        // (`Com_SetErrorMessage`).
        if let Some(why) = self
            .session
            .cod4_mut()
            .and_then(|c| c.session.take_dropped())
        {
            let why = play::cod4::localize_drop(&why, self.home.install());
            self.end_game(Some(why), true);
            return;
        }
        // The CoD4 systeminfo's dvars, `sv_cheats` among them
        // (`CL_SystemInfoChanged`, iw3mp.exe 0x473ab0), then the `v`s.
        if let Some(c) = self.session.cod4_mut() {
            let mut out = match c.session.take_systeminfo() {
                Some(si) => self.shell.apply_systeminfo(&si),
                None => Vec::new(),
            };
            out.extend(c.session.menus.set_server_dvars(&mut self.shell));
            self.apply(event_loop, out);
        }
        // A CoD2 demo played out (`CL_DemoCompleted`, Mac 0x14c096).
        if let Some(line) = self.session.demo_over() {
            self.demo_finished(event_loop, line);
            return;
        }
        self.apply_render_cvars(gamma, overbright);
        let Some(r) = &mut self.renderer else { return };
        let aspect = r.aspect();
        // vcod's Hor+: every fov below is a 4:3 view's width until
        // the frame widens it (camera::view_fov_x).
        let widescreen = self.shell.cvar_bool("vc_widescreen");
        // Set inside the online arm where `self` is borrowed out
        // field-by-field; acted on once the borrows end.
        let mut fatal: Option<anyhow::Error> = None;
        // The demo played out: back to the menu, no error.
        let mut demo_over = false;
        // What the mode draws on the 2D layer; the console goes on top.
        let mut hud_quads: Vec<hud::HudQuad> = Vec::new();
        if let Some(l) = &mut self.cod4_loading {
            let hud = self.session.cod4_front_hud();
            hud_quads.extend(l.quads(hud, r.screen_size(), elapsed.as_millis() as i32));
        }
        let tick = Tick {
            now,
            dt,
            elapsed,
            time,
            local_ms,
            cull,
            blood,
            eject_brass,
            aspect,
            widescreen,
        };
        // The menu's and the connect screen's sounds; a game's frame steps
        // its own.
        if self.mode.menu_sounds() {
            self.audio.step(&HashMap::new(), &HashMap::new(), None);
        }
        let level_pending = self.session.level_pending();
        let (mut frame, vm) = match &mut self.mode {
            Mode::Idle => (empty_frame(&tick), None),
            Mode::Cod2(_) if level_pending => (empty_frame(&tick), None),
            Mode::Fly(_) => self.fly_frame(&tick, &mut hud_quads),
            Mode::Cod2(_) => self.cod2_frame(&tick, &mut hud_quads),
            Mode::Online { .. } => {
                self.online_frame(&tick, &mut hud_quads, &mut fatal, &mut demo_over)
            }
        };
        // A drop or a failed load ends the session, not the program:
        // retail falls back to its console and menus.
        if demo_over && fatal.is_none() {
            self.demo_completed(event_loop, local_ms as i32);
            return;
        }
        if let Some(err) = fatal {
            self.game_failed(err);
            return;
        }
        self.frame_ui(&tick, hud_quads);
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        self.hud_stats.frame(dt);
        r.set_debug_overlay(self.debug_overlay);
        if self.debug_overlay {
            frame.hud_lines = hud_lines(
                &self.mode,
                self.session.cam_tag(),
                &self.hud_stats,
                (self.build_ms, self.render_ms, self.fx_ms),
                self.fx.counts(),
                (r.hud_quad_count(), self.hud_ms),
                self.audio.stats(),
                r,
            );
            if let Some(lines) = self.session.debug_lines() {
                frame.hud_lines.extend(lines);
            }
        }
        if frame_digest::on() {
            frame_digest::view(&frame, vm.as_ref(), !self.session.live());
        }
        if self.shot.is_some() {
            r.request_capture(screenshot::pre_gamma(self.fs.game(), overbright));
        }
        let t0 = Instant::now();
        r.render(frame, vm);
        self.session.level_drawn();
        self.render_ms = t0.elapsed().as_secs_f32() * 1000.0;
        crate::voice_meter::close_idle();
        if let Some(cap) = r.take_capture()
            && let Some(req) = self.shot.take()
        {
            let lines = match cap {
                Some(cap) => {
                    let dir = self.gamedir();
                    let map = self.world.as_ref().map(|w| w.name.as_str());
                    self.shooter.run(self.fs.game(), &dir, map, &req, &cap)
                }
                None => vec!["^1ERROR: cannot take screenshot".into()],
            };
            for line in lines {
                console::log::print(&line);
            }
        }
        let in_game = self.digest_time().is_some() || self.session.cod4_in_game();
        if in_game && let Some(r) = &mut self.renderer {
            r.finish_load();
        }
        if vcod_common::laps::loading() && in_game {
            vcod_common::laps::span(frame_start, || "the first frame in game".into());
            vcod_common::laps::end_load();
            vcod_common::laps::trim_heap();
        }
        if frame_digest::on() {
            frame_digest::end_frame(self.digest_time());
        }
        // A `wait` lets one usercmd out, so this stands behind the frame's and
        // ahead of the lines below, which come after it.
        let waited = self.shell.next_frame();
        self.apply(event_loop, waited);
        if let Some(soak) = &mut self.soak {
            soak.end_frame(self.audio.stats().misses);
            for ask in soak.take_asks() {
                match ask {
                    play::cod1_soak::Ask::Scores(on) => {
                        let effects = self.shell.execute(if on { "+scores" } else { "-scores" });
                        self.apply(event_loop, effects);
                    }
                    play::cod1_soak::Ask::Esc if self.ui.active() => {
                        let (_, effects) = self.ui.key(KeyCode::Escape, &self.shell);
                        self.ui_effects(event_loop, effects);
                        self.after_menu();
                    }
                    play::cod1_soak::Ask::Esc => self.escape(),
                }
            }
        }
        frame_prof::end_frame();
        if (!self.exec_in_game.is_empty()
            || !self.exec_after.is_empty() && self.exec_after_last.is_none())
            && (self.digest_time().is_some() || self.session.cod4_in_game())
        {
            for line in std::mem::take(&mut self.exec_in_game) {
                let effects = self.shell.execute(&line);
                self.apply(event_loop, effects);
            }
            self.exec_after_last = Some(std::time::Instant::now());
        }
        if let (Some(last), Some(&(secs, _))) = (self.exec_after_last, self.exec_after.front())
            && last.elapsed().as_secs_f32() >= secs
        {
            let (_, line) = self.exec_after.pop_front().expect("front");
            frame_prof::exec(&line);
            let effects = self.shell.execute(&line);
            self.apply(event_loop, effects);
            // after the line's own work (a `vid_restart`'s rebuild)
            self.exec_after_last = Some(std::time::Instant::now());
        }
        if in_game {
            fatal::inject::fire(fatal::inject::Site::Frame);
        }
    }

    /// The renderer's settings off their cvars, once a frame.
    pub(crate) fn apply_render_cvars(&mut self, gamma: f32, overbright: u32) {
        let Some(r) = &mut self.renderer else { return };
        r.set_gamma(if self.ignore_hw_gamma { 1.0 } else { gamma }, overbright);
        r.bicubic = self.shell.cvar_bool("vc_bicubic");
        r.text_scale = console::scale(self.shell.cvar_f32("con_scale"), r.screen_size().1);
        r.bloom_intensity = self.shell.cvar_f32("vc_bloom").max(0.0);
        r.bloom_threshold = self.shell.cvar_f32("vc_bloomThreshold");
        r.set_ssao(self.shell.cvar_f32("vc_ssao"));
        r.set_soft_particles(self.shell.cvar_f32("vc_softParticles"));
        r.set_shadows(self.shell.cvar_bool("vc_shadows"));
        // both maps' casters (0x65ad10), in the dvars' registered ranges
        let offset_bias = fguard::clamp(self.shell.cvar_f32("sm_polygonOffsetBias"), 0.0, 32.0);
        let offset_scale = fguard::clamp(self.shell.cvar_f32("sm_polygonOffsetScale"), 0.0, 8.0);
        r.sun_shadow_set = (
            self.shell.cvar_bool("sm_enable"),
            vcod_cod4::sunshadow::Settings {
                sample_size_near: fguard::clamp(
                    self.shell.cvar_f32("sm_sunSampleSizeNear"),
                    0.0625,
                    32.0,
                ),
                scale: fguard::clamp(
                    self.shell.cvar_f32("sm_sunShadowScale"),
                    vcod_cod4::sunshadow::SHADOW_SCALE_MIN,
                    1.0,
                ),
                center: self
                    .shell
                    .cvar("sm_sunShadowCenter")
                    .and_then(vcod_common::bsp::parse_vec3)
                    .map_or(glam::Vec3::ZERO, glam::Vec3::from),
                offset_bias,
                offset_scale,
            },
        );
        let on = |n: &str| self.shell.cvar_bool(n);
        r.spot_shadow_set = crate::cod4_spotshadow::Settings {
            on: on("r_spotLightShadows") && on("sm_spotEnable"),
            entities: on("r_spotLightEntityShadows"),
            smodels: on("r_spotLightSModelShadows"),
            max_lights: (self.shell.cvar_f32("sm_maxLights").max(0.0) as usize)
                .min(crate::cod4_spotshadow::MAX_LIGHTS),
            fade_time: fguard::clamp(self.shell.cvar_f32("sm_spotShadowFadeTime"), 0.01, 5.0),
            eye_project_dist: self.shell.cvar_f32("sm_lightScore_eyeProjectDist"),
            spot_project_frac: self.shell.cvar_f32("sm_lightScore_spotProjectFrac"),
            offset_bias,
            offset_scale,
        };
        if self.fs.game() == vcod_common::game::Game::Cod2 {
            r.set_cookie_settings(cookie_settings(&self.shell));
        }
        r.post_settings = post::PostSettings {
            grade: self.shell.cvar_f32("vc_grade"),
            vignette: self.shell.cvar_f32("vc_vignette"),
            grain: self.shell.cvar_f32("vc_grain"),
        };
        r.flares = self.shell.cvar_i32("r_flares");
        r.light_flare_params = crate::light_flare::Params::from_cvars(
            self.shell.cvar_f32("r_flareSize"),
            self.shell.cvar_f32("r_flareFadeIn"),
            self.shell.cvar_f32("r_flareFadeOut"),
        );
        r.draw_sun = self.shell.cvar_bool("r_drawSun");
        // Not registered: a server's value goes with the connection
        // (cod11-shader-scripts.md 8.4.2).
        r.fast_sky =
            self.fs.game() == vcod_common::game::Game::Cod1 && self.shell.int("r_fastsky") != 0;
        r.set_swap_interval(self.shell.cvar_bool("r_swapInterval"));
        // CoD4's Model Detail sets the rigid pair (iw3mp.exe
        // 0x62a29c; cod4-front-end.md 9); vcod has one LOD scale.
        let (lod_scale, lod_bias) = if self.fs.game() == vcod_common::game::Game::Cod4 {
            ("r_lodScaleRigid", "r_lodBiasRigid")
        } else {
            ("r_lodscale", "r_lodbias")
        };
        r.lod_cvars = (
            self.shell.cvar_f32(lod_scale),
            self.shell.cvar_f32(lod_bias),
        );
        let cod1 = self.fs.game() == vcod_common::game::Game::Cod1;
        let f = |n: &str| self.shell.cvar_f32(n);
        r.zfar = if cod1 { f("r_zfar") } else { 0.0 };
        r.lod_force = if cod1 {
            vcod_common::model::LodForce::from_cvars(
                f("r_highLodDist"),
                f("r_mediumLodDist"),
                f("r_lowLodDist"),
                f("r_lodViewDist"),
            )
        } else {
            Default::default()
        };
        if let Some(c) = self.session.cod4_mut() {
            c.session.menus.listen_server = self
                .server_process
                .as_mut()
                .is_some_and(|s| s.joined && s.exited().is_none());
        }
        // CoD4's views project at `r_aspectRatio`'s aspect, latched at the last `vid_restart`, and
        // its 2D layer places by the same `vidConfig` (camera::Cod4Screen).
        r.view_aspect = (self.fs.game() == vcod_common::game::Game::Cod4).then(|| {
            let (w, h) = r.screen_size();
            let setting = self.shell.cvar("r_aspectRatio").unwrap_or_default();
            let screen = camera::Cod4Screen::of(
                setting,
                w,
                h,
                self.shell.cvar_bool("r_fullscreen"),
                self.shell.cvar_bool("vc_windowAspect"),
            );
            hud::cod2elem::set_cod4_screen(&screen);
            screen.aspect
        });
        if self.fs.game() == vcod_common::game::Game::Cod4 {
            r.cod4_options = cod4_options(&self.shell);
        }
        r.depth_prepass = self.shell.cvar_bool("r_vc_depthprepass");
        r.dynamic_light = self.shell.cvar_i32("r_dynamiclight");
        r.dlight_quality = self.shell.cvar_bool("r_dlightQuality");
        r.set_sun_shafts(self.shell.cvar_f32("vc_sunShafts"));
    }

    pub(crate) fn fly_frame(
        &mut self,
        tick: &Tick,
        hud_quads: &mut Vec<hud::HudQuad>,
    ) -> (renderer::Frame, Option<renderer::VmDraw>) {
        let Tick {
            dt,
            time,
            cull,
            aspect,
            widescreen,
            ..
        } = *tick;
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        let Mode::Fly(cam) = &mut self.mode else {
            unreachable!()
        };
        self.look_zoom = (1.0, false);
        cam.update(&offline_binds::fly(&self.input), dt);
        if let Some(av) = &mut self.cod4_fly {
            av.frame(&self.fs, &mut self.audio, &mut self.fx, time);
            r.set_level_look(Some(av.look.at((time * 1000.0) as i32, false)));
        }
        let fly_fov = camera::view_fov_x(camera::DEFAULT_FOV_DEG, aspect, widescreen);
        let view = session::DrawView {
            yaw: cam.yaw,
            pitch: cam.pitch,
            roll: 0.0,
            fov: fly_fov,
            vm: None,
        };
        ViewTail {
            fs: &self.fs,
            shell: &self.shell,
            audio: &mut self.audio,
            fx: &mut self.fx,
            session: &mut self.session,
            r,
            time,
            dt,
            aspect,
            cull,
        }
        .run(cam, view, fly_fov, hud_quads, &mut self.fx_ms)
    }

    pub(crate) fn cod2_frame(
        &mut self,
        tick: &Tick,
        hud_quads: &mut Vec<hud::HudQuad>,
    ) -> (renderer::Frame, Option<renderer::VmDraw>) {
        let Tick {
            dt,
            time,
            cull,
            aspect,
            widescreen,
            ..
        } = *tick;
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        let Mode::Cod2(cam) = &mut self.mode else {
            unreachable!()
        };
        self.session.finish_pump();
        self.session.set_fly_keys(&offline_binds::fly(&self.input));
        let mut cod2_vm = None;
        let mut cod2_fx = None;
        let mut cx = session::ClientFrame {
            fs: &self.fs,
            home: &self.home,
            shell: &self.shell,
            localized: &self.localized,
            audio: &mut self.audio,
            fx: &mut self.fx,
            ui: &self.ui,
            r: &mut *r,
            console_open: self.console.open,
            time,
            dt,
        };
        if self.session.pump(&mut cx, cam) {
            let hud_span = frame_prof::span(frame_prof::Stage::Hud);
            (cod2_vm, *hud_quads) = self.session.scene(&mut cx, cam);
            drop(hud_span);
            let events = self.session.events(&mut cx);
            self.session.audio(&mut cx, &events, cam.pos);
            self.session.effects(&mut cx, &events, cam.pos);
            cod2_fx = self.session.view(&mut cx, &events, cam);
            self.look_zoom = self.session.look_zoom(cod2_fx.as_ref());
        } else {
            self.look_zoom = (1.0, false);
            self.session.idle();
            cam.update(&offline_binds::fly(&self.input), dt);
        }
        let fly_fov = camera::view_fov_x(camera::DEFAULT_FOV_DEG, aspect, widescreen);
        let view = self.session.draw_view(
            &self.fs,
            r,
            cam,
            cod2_fx.as_ref(),
            cod2_vm,
            (fly_fov, aspect, widescreen),
        );
        frame_prof::count(frame_prof::Count::Particles, self.fx.counts().0);
        ViewTail {
            fs: &self.fs,
            shell: &self.shell,
            audio: &mut self.audio,
            fx: &mut self.fx,
            session: &mut self.session,
            r,
            time,
            dt,
            aspect,
            cull,
        }
        .run(cam, view, fly_fov, hud_quads, &mut self.fx_ms)
    }

    /// The 2D layer over the mode's: the demo line, the menus, the console.
    pub(crate) fn frame_ui(&mut self, tick: &Tick, mut hud_quads: Vec<hud::HudQuad>) {
        let Tick {
            now, dt, elapsed, ..
        } = *tick;
        // Under the frame digest the menus' pulses and edit cursor run on the
        // drawn serverTime, which a replay repeats.
        let digest_clock = frame_digest::on().then(|| self.digest_time().unwrap_or(0));
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        let ui_span = frame_prof::span(frame_prof::Stage::Ui);
        // Over the game, under the menus (CoDMP.exe 0x416b10, drawn
        // in `CA_ACTIVE` with no fullscreen menu up, cod11-demos.md 8).
        if let Mode::Online {
            net,
            phase: Phase::Live(_),
            ..
        } = &self.mode
            && !self.ui.fullscreen()
            && let Some((name, bytes)) = net.recording_status()
        {
            let v1 = net.protocol().is_v1();
            let show_name = v1 || self.shell.cvar_i32("cg_showdemoname") == 1;
            let text = console::recording_text(name, bytes, show_name);
            let (w, h) = r.screen_size();
            hud_quads.extend(self.console.recording_line(&text, v1, w, h));
        }
        // CoD2's `SCR_UpdateFrame` (Mac 0x172d88): white at (5, 479) on the 640x480 grid, as 1.5's.
        // 1.7 draws it in `consoleFont`, placed `LEFT` (cod4-demos.md 9).
        if !self.ui.fullscreen()
            && let Some((name, bytes)) = self.session.recording_status()
        {
            let text = console::recording_text(name, bytes, true);
            let (w, h) = r.screen_size();
            hud_quads.extend(match self.session {
                session::Session::Cod4(_) => self.console.recording_line_cod4(&text, w, h),
                _ => self.console.recording_line(&text, false, w, h),
            });
        }
        let size = r.screen_size();
        hud_quads.extend(self.connect_quads(size));
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        if self.ui.active() {
            let lists = self.ui.player_list_shown(&self.shell);
            // CoD2's mute list (`muteplayer`): the rows on the
            // player list's clock, the mute bits live.
            if lists && let Some(c) = self.session.cod2() {
                let rows = c.mute_rows();
                let muted = rows
                    .iter()
                    .filter(|r| r.2 && r.0 < 64)
                    .fold(0u64, |m, r| m | 1 << r.0);
                self.ui.set_muted(muted);
                self.ui.offer_clients(now, || {
                    rows.into_iter().map(|(n, name, _)| (n, name)).collect()
                });
            }
            if lists && let Mode::Online { net, .. } = &self.mode {
                self.ui.offer_players(now, || {
                    let protocol = net.protocol();
                    net.snapshots()
                        .newest()
                        .map(|s| s.clients.values().map(|c| c.name(protocol)).collect())
                        .unwrap_or_default()
                });
            }
            self.ui.frame(now, &self.shell);
            self.ui.set_digest_clock(digest_clock);
            let dated = self.ui.date_refreshes(&self.localized);
            self.ui_pending.extend(dated);
            let (w, h) = r.screen_size();
            self.ui.set_screen(w, h);
            hud_quads.extend(self.ui.build(w, h, &self.localized, &self.shell));
        }
        hud_quads.extend(self.session.cod4_front_quads(size));
        hud_quads.extend(self.wait_quads(size));
        self.console.drain_log();
        let full = self.console_alone();
        self.console
            .update(dt * 1000.0, self.shell.cvar_f32("scr_conspeed"), full);
        let in_game = self.in_game();
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        if self.console.visible() {
            let (w, h) = r.screen_size();
            let k = console::scale(self.shell.cvar_f32("con_scale"), h);
            hud_quads.extend(self.console.build(w, h, k, elapsed.as_millis() as u64));
        }
        if crate::scene_only() == Some(true) {
            hud_quads.clear();
        }
        frame_digest::hud(&hud_quads);
        // the game's own menus take the game's own images
        let own = self.fs.trusted();
        let fs: &dyn AssetSource = if in_game { &self.fs } else { &own };
        r.set_hud_quads(fs, hud_quads, elapsed.as_secs_f64());
        drop(ui_span);
    }

    /// [`Self::wait_line`] on a black strip across a window of `size`.
    pub(crate) fn wait_quads(&self, (w, h): (f32, f32)) -> Vec<hud::HudQuad> {
        let Some(line) = self.wait_line() else {
            return Vec::new();
        };
        let y = 240.0 * h / 480.0;
        let strip = [0.0, y - 18.0 * h / 480.0, w, 28.0 * h / 480.0];
        let mut quads = vec![hud::HudQuad::rect(strip, [0.0, 0.0, 0.0, 0.85], "white")];
        quads.extend(self.console.screen_text(&line, 24.0, 240.0, w, h));
        quads
    }

    /// The address and the download, or the map about to load, over black. A session that downloads
    /// for its next map has its line over the game.
    pub(crate) fn connect_quads(&self, (w, h): (f32, f32)) -> Vec<hud::HudQuad> {
        let mut quads = Vec::new();
        if self.session.busy() || self.session.level_pending() {
            let black = [0.0, 0.0, 0.0, 1.0];
            quads.push(hud::HudQuad::rect([0.0, 0.0, w, h], black, "white"));
        }
        let lines = self.session.connect_lines(&self.localized);
        for (i, line) in lines.iter().enumerate() {
            let y = 240.0 + 20.0 * i as f32;
            quads.extend(self.console.screen_text(line, 24.0, y, w, h));
        }
        quads
    }
}

/// `Renderer::unload_world` left nothing to draw, so any projection works.
pub(crate) fn empty_frame(tick: &Tick) -> renderer::Frame {
    renderer::Frame {
        cull: tick.cull,
        ..renderer::Frame::new(
            Vec3::ZERO,
            (0.0, 0.0),
            camera::DEFAULT_FOV_DEG,
            tick.aspect,
            tick.time,
        )
    }
}

/// One redraw's clock and the cvars each mode's frame reads.
#[derive(Clone, Copy)]
pub(crate) struct Tick {
    pub now: Instant,
    pub dt: f32,
    pub elapsed: std::time::Duration,
    pub time: f64,
    pub local_ms: f64,
    pub cull: renderer::CullMode,
    pub blood: bool,
    pub eject_brass: bool,
    pub aspect: f32,
    pub widescreen: bool,
}
