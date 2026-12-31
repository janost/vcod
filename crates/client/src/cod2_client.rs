//! A CoD2 session's client state, `App`'s `Session::Cod2`, with the frame's steps over it. Field
//! order is drop order.

use anyhow::{Result, bail};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use vcod_cod2::net::events as ev;
use vcod_cod2::net::flags::{EF_TURRET_STANCE, PMF_FROZEN};
use vcod_common::asset_source::PakCache;
use vcod_common::game::Game;
use vcod_common::localize::{Localized, replace_directives};
use vcod_common::pk3::Pk3Fs;

use crate::camera::{self, FlyCamera};
use crate::console::{
    self,
    shell::{Effect, Shell},
};
use crate::frontend::Ui;
use crate::fx::sim::{FxQuad, Parent, TagBolt, TagPose};
use crate::play::cod2_events::Event2;
use crate::play::cod2_fx::{FxPlay, Play, ViewTag};
use crate::renderer::{self, Renderer};
use crate::session::{ClientFrame, DrawView};
use crate::{cod2_hud, cod2_scene, cod2_viewmodel, cod2_world_hud, hud, play};

/// One frame announces it first: the load holds the main thread, and the picture under it stands
/// still.
pub(crate) struct PendingLevel {
    pub(crate) map: String,
    /// `None` when the session that is up changes maps.
    pub(crate) joined: Option<Box<play::cod2::Cod2Session>>,
    /// A frame that says `Loading <map>` was drawn.
    pub(crate) drawn: bool,
}

pub(crate) struct Cod2Client {
    /// The CoD2 server this fly-mode camera spectates or plays on.
    pub(crate) session: Option<Box<play::cod2::Cod2Session>>,
    /// The session while it is read on its own thread; the first redraw (or a renderer build) takes
    /// it back.
    pub(crate) pump: Option<play::cod2::Pump>,
    /// The CoD2 session's entities and bodies.
    pub(crate) draw: cod2_scene::Cod2Draw,
    /// The CoD2 view weapon of the followed or own body.
    pub(crate) view: cod2_viewmodel::Cod2View,
    pub(crate) view_fx: play::cod2_view::ViewFx,
    /// The shellshock's turn caps on a CoD2 session's mouse.
    pub(crate) turn: play::shock::TurnCap,
    /// This frame's, from the HUD to the view.
    shock: play::shock::ShockFrame,
    /// A CoD2 session's hudelems and reticle.
    pub(crate) hud: cod2_hud::Cod2Hud,
    /// The head icons' materials ([`cod2_world_hud::read_depth_tests`]).
    icon_depth: PakCache<HashMap<String, bool>>,
    /// A front-end `connect` to a CoD2 server still running (`cod2_front`).
    pub(crate) connecting: Option<play::cod2::Connecting>,
    /// The map the next frames load (`App::cod2_level`).
    pub(crate) pending_level: Option<PendingLevel>,
    /// The script menus and server cvars of the player's side (the session answers `--team`'s
    /// itself), and the gamestate count they were loaded under.
    pub(crate) menus: play::join::Join,
    pub(crate) menus_for: u32,
    /// What the menus of that gamestate draw.
    menu_images: std::collections::BTreeSet<String>,
    pub(crate) models_for: u32,
    /// [`Self::models_for`] of the effects.
    effects_for: u32,
    /// Held from [`Self::effects`] until [`Self::view`] has placed the gun.
    view_plays: Vec<FxPlay>,
    /// vcod's own lines for the chat window (`App::tell_player`).
    pub(crate) notices: Vec<String>,
    /// `cent + 0x1e2`: set by the playerstate's shot, cleared the next time the gun is placed.
    view_flash: bool,
    /// `cg_drawGun`: off, the view weapon and its flash are not drawn.
    draw_gun: bool,
    /// The path, the tag and its world pose of each.
    #[cfg(test)]
    pub(crate) view_spawned: Vec<(String, ViewTag, TagPose)>,
    /// The bodies' tag effects [`Self::effects`] spawned.
    #[cfg(test)]
    pub(crate) tag_spawned: Vec<(String, TagBolt, TagPose)>,
    /// Made on the first live frame.
    voice: Option<crate::voice::VoiceChat>,
}

impl Cod2Client {
    /// No session yet; `pump` is the startup `--connect`'s, if any.
    pub(crate) fn new(pump: Option<play::cod2::Pump>) -> Self {
        Self {
            session: None,
            pump,
            draw: cod2_scene::Cod2Draw::new(),
            view: cod2_viewmodel::Cod2View::default(),
            view_fx: play::cod2_view::ViewFx::default(),
            shock: play::shock::ShockFrame::rest(),
            turn: Default::default(),
            hud: cod2_hud::Cod2Hud::default(),
            icon_depth: PakCache::default(),
            connecting: None,
            pending_level: None,
            menus: play::join::Join::new(None, None),
            menus_for: 0,
            menu_images: Default::default(),
            models_for: 0,
            effects_for: 0,
            view_plays: Vec::new(),
            view_flash: false,
            draw_gun: true,
            #[cfg(test)]
            view_spawned: Vec::new(),
            #[cfg(test)]
            tag_spawned: Vec::new(),
            voice: None,
            notices: Vec::new(),
        }
    }

    /// Ends the session, or the connect still running, with `disconnect`, and starts the client
    /// over, as retail builds a new cgame on every connect.
    pub(crate) fn leave(&mut self) {
        if let Some(p) = self.pump.take() {
            self.session = Some(p.finish());
        }
        let joined = self.pending_level.take().and_then(|p| p.joined);
        for mut s in self.session.take().into_iter().chain(joined) {
            s.disconnect();
        }
        *self = Self::new(None);
    }
}

impl Cod2Client {
    /// First in every frame that reads the session.
    pub(crate) fn finish_pump(&mut self) {
        if let Some(p) = self.pump.take() {
            self.session = Some(p.finish());
        }
    }

    /// Reads the wire and moves the camera. False with no session (the caller flies freely).
    pub(crate) fn pump(&mut self, cx: &mut ClientFrame, cam: &mut FlyCamera) -> bool {
        let Some(s) = self.session.as_deref_mut() else {
            return false;
        };
        let _prof = crate::frame_prof::span(crate::frame_prof::Stage::Net);
        s.talking = cx.console_open || cx.ui.active() || self.hud.chat_field.is_some();
        s.set_freeze_demo(cx.shell.cvar_bool("cl_freezeDemo"));
        s.set_packet_rates(
            cx.shell.cvar_i32("cl_packetdup"),
            cx.shell.cvar_i32("cl_maxpackets"),
        );
        s.fly(cam, cx.fs);
        self.voice_frame(cx);
        let Some(s) = self.session.as_deref_mut() else {
            return false;
        };
        // `CG_MapRestart` (Mac `CG_InitMarkPolys`, `FX_FreeActive`,
        // `SND_StopSounds(0)`): this frame starts the ambient again.
        if s.take_restart() {
            cx.fx.clear();
            cx.r.clear_marks();
            cx.audio.stop_all();
        }
        if let Some(b) = s.take_scores() {
            self.hud.scoreboard.on_server_command(&b);
        }
        let chat_ms = s.frame().map_or(0, |f| f.time_ms);
        let team_only = cx.shell.cvar_bool("cg_teamChatsOnly");
        for (team, line) in s.take_chat() {
            if !hud::chat::takes(team, team_only) {
                continue;
            }
            let line = cx.localized.message(&line);
            console::log::print(&line);
            self.hud.chat.push(&line, chat_ms);
        }
        let keys = |d: &str| cx.shell.key_text_or_unbound(d, cx.localized);
        for (bold, line) in s.take_game_messages() {
            let line = replace_directives(&cx.localized.message(&line), &keys);
            let hud = &mut self.hud;
            let window = if bold { &mut hud.bold } else { &mut hud.kills };
            window.push(&line, chat_ms);
        }
        for line in std::mem::take(&mut self.notices) {
            self.hud.chat.push(&line, chat_ms);
        }
        // `score` again every 2 s while Tab is held.
        if self.hud.scoreboard.due(cx.time) {
            s.send_command("score");
            self.hud.scoreboard.mark_requested(cx.time);
        }
        // `CL_GetMenuBlurRadius`: none on a demo
        cx.r.set_world_blur(if s.is_demo() { 0.0 } else { cx.ui.blur_world() });
        true
    }

    /// Voice chat's frame (cod2-voice.md 4). `cl_voice` goes to the server in the userinfo when it
    /// changes.
    fn voice_frame(&mut self, cx: &mut ClientFrame) {
        use crate::voice::may_send;
        let Some(s) = self.session.as_deref_mut() else {
            return;
        };
        if s.is_demo() {
            return;
        }
        let (sv_voice, quality) = s.voice_settings();
        let cl_voice = cx.shell.cvar_bool("cl_voice");
        // `Voice_SendVoiceData` reads `rate` with `Dvar_GetInt`.
        let rate = cx.shell.cvar_i32("rate");
        let active = s.frame().is_some();
        let held = s.input.held(play::input::Action::Talk);
        s.set_cl_voice(cl_voice);
        let why = crate::voice::step(
            &mut self.voice,
            vcod_cod2::net::voice::SAMPLE_RATE,
            &mut s.voice,
            may_send(held, active, sv_voice, cl_voice, rate),
            quality,
            cx.shell,
            cx.audio,
            cx.home,
        );
        self.notices.extend(why.map(str::to_string));
        s.transmit_voice();
        self.hud.voice = cod2_hud::VoiceShown {
            own: crate::voice::cod2_own_talking(held, sv_voice, cl_voice, s.voice.state),
            talkers: s.talkers(),
            muted: s
                .muted
                .iter()
                .enumerate()
                .fold(0, |m, (n, &on)| m | u64::from(on) << n),
        };
    }

    /// The mute list's `uiScript mutePlayer` (`CL_MutePlayer`).
    pub(crate) fn toggle_mute(&mut self, client: u32) {
        if let Some(s) = self.session.as_deref_mut() {
            s.toggle_mute(client);
        }
    }

    /// `UI_BuildPlayerList` (Mac 0x14f5e2): every client the newest snapshot names, by number, and
    /// whether he is muted.
    pub(crate) fn mute_rows(&self) -> Vec<(u32, String, bool)> {
        let Some(s) = self.session.as_deref() else {
            return Vec::new();
        };
        let Some(f) = s.frame() else {
            return Vec::new();
        };
        let mut rows: Vec<(u32, String, bool)> = f
            .snap
            .clients
            .iter()
            .map(|c| {
                let muted = s.muted.get(c.number as usize).copied().unwrap_or(false);
                (c.number, c.name(), muted)
            })
            .collect();
        rows.sort_by_key(|r| r.0);
        rows
    }

    /// Draws the entities, the view weapon and the HUD, then puts a follower's camera onto the
    /// followed view (a demo draws its recorder as a follower is drawn). One `frame()` for all of
    /// it, as its time can move between reads.
    pub(crate) fn scene(
        &mut self,
        cx: &mut ClientFrame,
        cam: &mut FlyCamera,
    ) -> (Option<cod2_viewmodel::ViewFrame>, Vec<hud::HudQuad>) {
        let Some(s) = self.session.as_deref_mut() else {
            return (None, Vec::new());
        };
        let weapons = s.weapons();
        let Some(f) = s.frame() else {
            return (None, Vec::new());
        };
        if self.models_for != s.gamestates() {
            self.models_for = s.gamestates();
            let mut laps = vcod_common::laps::Laps::new("cod2 level models");
            self.draw.preload(f.configstrings, weapons, cx.fs, cx.r);
            laps.lap("models");
            let views = self.view.preload(f.configstrings, weapons, cx.fs);
            cx.r.preload_viewmodel(cx.fs, &views);
            laps.lap("view models");
            let mut images = self.hud.level_images(f.configstrings, weapons, cx.fs);
            images.extend(self.menu_images.iter().cloned());
            cx.r.prewarm_hud(cx.fs, &images);
            laps.lap("hud images");
            laps.finish();
        }
        self.draw.light_limit = Some(cx.shell.cvar_i32("r_dlightLimit").max(0) as usize);
        self.draw.draw(&f, weapons, cx.fs, cx.r);
        cod2_world_hud::read_depth_tests(self.icon_depth.of(cx.fs), f.configstrings, cx.fs);
        let vm_prof = crate::frame_prof::span(crate::frame_prof::Stage::Vm);
        let vm = self.view.frame(&f, weapons, cx.fs, s.predicting());
        drop(vm_prof);
        // `CG_UpdateViewWeaponAnim`'s `CG_PlayClientSoundAlias`.
        for alias in self.view.take_sounds() {
            cx.audio.play_local(cx.fs, &alias);
        }
        let shell = cx.shell;
        self.hud.selected = if s.is_demo() { 0 } else { s.input.weapons().0 };
        self.hud.selected_at = s.input.keys.selected_at;
        self.hud.stance_button = s.stance_button();
        self.hud.interrupted = s.interrupted();
        self.hud.lagometer = shell
            .cvar_bool("cg_drawLagometer")
            .then(|| s.lagometer.clone());
        self.hud.mantle_hint = shell.cvar_bool("cg_drawMantleHint");
        self.hud.draw_gun = shell.cvar_bool("cg_drawGun");
        self.hud.enabled = shell.cvar_bool("hud_enable");
        self.hud.menu_up = cx.ui.active();
        self.hud.hidden = cx.ui.hides_hud() || s.hud_off();
        self.hud.draw_crosshair = shell.cvar_bool("cg_drawCrosshair");
        self.hud.use_key = shell
            .key_text("+activate", cx.localized)
            .unwrap_or_default();
        let key = |cmd: &str| shell.key_text(cmd, cx.localized).unwrap_or_default();
        let or = |a: String, b: &str| if a.is_empty() { key(b) } else { a };
        self.hud.follow_keys = [
            key("+attack"),
            or(key("toggleads"), "+speed"),
            or(key("+melee"), "+melee_breath"),
        ];
        let camera = self.view.tags().map_or(Mat4::IDENTITY, |t| t.camera);
        self.hud.view = s.hud_view(&f, camera);
        self.hud.stand = s.drawn_ps(&f).into();
        self.shock = self.view_fx.shellshock(&f, cx.fs, f.time_ms);
        self.hud.shock_kick = self.shock.kick;
        self.hud.sight = cod2_viewmodel::pos_frac(&f, s.predicting());
        self.hud.crosshair_hit = s.crosshair_entity(camera);
        self.hud.crosshair_names = (
            shell.cvar_bool("cg_drawCrosshairNames"),
            shell.cvar_i32("cg_drawCrosshairNamesPosX"),
            shell.cvar_i32("cg_drawCrosshairNamesPosY"),
        );
        self.hud.dvars = cod2_hud::HudDvars::read(shell, |c| shell.key_text(c, cx.localized));
        self.hud.player.read_gates(cx.fs, |c| shell.cvar(c));
        self.hud.address = s.server().map(|a| a.to_string());
        self.hud.objective = shell
            .cvar("cg_objectiveText")
            .unwrap_or_default()
            .to_string();
        let quads = self.hud.build(
            &f,
            weapons,
            cx.fs,
            cx.localized,
            cx.r.screen_size(),
            f.time_ms,
            cx.time,
            &|d| shell.key_text_or_unbound(d, cx.localized),
        );
        if f.snap.ps.followed().is_some() || s.is_demo() {
            let [pitch, yaw, _] = cod2_viewmodel::view_angles(&f);
            cam.pitch = -pitch.to_radians();
            cam.yaw = yaw.to_radians();
        }
        (vm, quads)
    }

    /// Once a frame, after the recoil and the HUD read it.
    pub(crate) fn events(&mut self, cx: &mut ClientFrame) -> Vec<Event2> {
        let Some(s) = self.session.as_deref_mut() else {
            return Vec::new();
        };
        let _prof = crate::frame_prof::span(crate::frame_prof::Stage::Events);
        let events = s.take_events();
        s.recoil_frame(&events);
        if let Some(f) = s.frame() {
            let now = f.time_ms;
            self.hud
                .on_events(&events, &f, s.weapons(), cx.localized, now);
        }
        events
    }

    pub(crate) fn audio(&mut self, cx: &mut ClientFrame, events: &[Event2], cam_pos: Vec3) {
        let Some(s) = self.session.as_deref_mut() else {
            return;
        };
        let _prof = crate::frame_prof::span(crate::frame_prof::Stage::Events);
        let audio = &mut *cx.audio;
        let (cues, (cs3, ambient, fade)) = s.sound_cues(events, cam_pos, self.draw.muzzles());
        let hud_now = s.frame().map_or(0, |f| f.time_ms);
        for (shooter, c) in cues {
            let started = audio.play(cx.fs, c);
            if let Some(n) = shooter {
                let ms = started.and_then(|id| audio.voice_ms(id)).unwrap_or(0);
                self.hud.player.hold_shot(n, hud_now.wrapping_add(ms));
            }
        }
        for (key, ms) in audio.take_subtitles() {
            // `CL_SubtitlePrint`: the key itself when
            // `subtitle.str` lacks it.
            let text = cx.localized.get(&key).unwrap_or(&key).to_string();
            self.hud.subtitles.push_for(&text, hud_now, ms);
        }
        audio.crossfade_ambient(cx.fs, &cs3, ambient.as_deref(), fade);
        let blends = s.sound_blends();
        audio.set_sound_blends(cx.fs, &blends);
        let commands = s.take_sound_commands();
        let cs = s.configstrings();
        for c in commands {
            use play::cod2_sound::SoundCommand as Sc;
            match c {
                Sc::Local(a) => {
                    audio.play_local(cx.fs, &a);
                }
                Sc::Music(a) => audio.music_play(cx.fs, &a),
                Sc::MusicStop(ms) => audio.music_stop(ms),
                Sc::Fade(v, ms) => audio.sound_fade(v, ms),
                Sc::Mix(m) => audio.mix_command(m, |i| self.view_fx.shock_volumes(cs, cx.fs, i)),
            }
        }
        let (loops, missiles) = s.loop_sounds();
        audio.set_loop_aliases(cx.fs, &loops);
        audio.set_projectile_aliases(cx.fs, &missiles);
    }

    /// The events' effects spawned at the view.
    pub(crate) fn effects(&mut self, cx: &mut ClientFrame, events: &[Event2], cam_pos: Vec3) {
        let Some(s) = self.session.as_deref_mut() else {
            return;
        };
        let _prof = crate::frame_prof::span(crate::frame_prof::Stage::Fx);
        cx.fx.set_view(cam_pos);
        // With the gamestate, not in an effect's or a surface's first frame (cod2-client-perf.md,
        // "The soak").
        if self.effects_for != s.gamestates() {
            self.effects_for = s.gamestates();
            let paths = s.level_effects(cx.fs);
            let t0 = std::time::Instant::now();
            let built = cx.fx.preload(cx.fs, paths.iter().map(String::as_str));
            cx.r.prewarm_marks(cx.fs, built.marks.iter().map(String::as_str));
            let models = built.models.iter();
            let models = models.map(|m| m.strip_prefix("xmodel/").unwrap_or(m).to_string());
            self.draw
                .preload_models(&models.collect::<Vec<_>>(), cx.fs, cx.r);
            let tracer = crate::fx::cod2_tracer::MATERIAL;
            let sprites = built.sprites.iter().map(String::as_str);
            cx.r.prewarm_fx(cx.fs, sprites.chain([tracer]));
            cx.r.set_fx_order(crate::renderer::FxNames::Cod2(built.order));
            vcod_common::laps::span(t0, || "cod2 level effects".into());
        }
        let brass = cx.shell.cvar_bool("cg_brass");
        self.view_plays.clear();
        let plays = s.effects(events, cx.fs, cam_pos, self.draw.fx_scene(brass));
        let on = plays.iter().filter_map(|p| match p.play {
            Play::OnEntity { entity, .. } => Some(entity),
            _ => None,
        });
        self.draw.place_own_body(s, cx.fs, on);
        for play in plays {
            let start = play.start(cx.time, cx.dt);
            #[cfg(test)]
            if let Play::OnTag { path, bolt, pose } = &play.play {
                self.tag_spawned.push((path.clone(), *bolt, *pose));
            }
            match play.play {
                Play::View { .. } => self.view_plays.push(play),
                Play::ViewFlash => self.view_flash = true,
                Play::OnEntity {
                    path,
                    entity,
                    tag,
                    from,
                } => {
                    let Some((bolt, pose)) = self.draw.bolt(s.weapons(), cx.fs, entity, &tag)
                    else {
                        log::debug!("cod2 fx {path} on entity {entity}: no {tag} drawn");
                        continue;
                    };
                    cx.fx.spawn_on_tag_from(
                        cx.fs,
                        &path,
                        bolt,
                        pose,
                        start,
                        Some(from),
                        Parent::default(),
                    );
                }
                _ => play.spawn(cx.fx, cx.fs, cx.time, cx.dt),
            }
        }
    }

    /// `CG_CalcViewValues` over the predicted (or followed) view, with the shock's sound, turn
    /// caps, breath cues and screen blend. None without a frame.
    pub(crate) fn view(
        &mut self,
        cx: &mut ClientFrame,
        events: &[Event2],
        cam: &mut FlyCamera,
    ) -> Option<play::cod2_view::ViewOut> {
        let s = self.session.as_deref_mut()?;
        let _prof = crate::frame_prof::span(crate::frame_prof::Stage::Scene);
        let f = s.frame()?;
        let now = f.time_ms;
        let dt = cx.dt;
        let audio = &mut *cx.audio;
        let kick = self.hud.damage_kick();
        let (view, first) = match s.view() {
            Some(v) => (v, true),
            // Not `cam.pos`, which has no landing of this frame's events.
            None => (
                (
                    s.snapshot_eye(&f),
                    [-cam.pitch.to_degrees(), cam.yaw.to_degrees(), 0.0],
                ),
                s.lerped_body(&f),
            ),
        };
        let out = self.view_fx.frame(
            &f,
            cx.fs,
            s.weapons(),
            events,
            &kick,
            view,
            self.view.tags().map_or(Mat4::IDENTITY, |t| t.camera),
            std::mem::replace(&mut self.shock, play::shock::ShockFrame::rest()),
            first,
            camera::DEFAULT_FOV_DEG,
            s.gun_kick(),
            s.predicting(),
            s.demo_held(),
            s.land_gun(),
            s.rules().bob,
        );
        cam.pos = out.eye;
        s.input.shellshock = out.shock.slowed;
        audio.set_shellshock(cx.fs, &out.shock.sound);
        self.turn.set(
            dt * 1000.0,
            [out.shock.mouse.max_pitch, out.shock.mouse.max_yaw],
        );
        let breath = out.breath.as_ref();
        if let Some(b) = breath {
            audio.breath_volumes(b.volumes);
        }
        for alias in breath.iter().flat_map(|b| &b.cues) {
            let v = audio.play_local(cx.fs, alias);
            if *alias == "weap_sniper_breathin" {
                let ms = v.and_then(|v| audio.voice_ms(v));
                self.view_fx.breath_in_ms(ms.unwrap_or(0));
            }
        }
        if breath.is_some_and(|b| b.heartbeat) {
            let pos = cam.pos;
            audio.hold(
                cx.fs,
                crate::audio::BREATH_ENTITY,
                "weap_sniper_heartbeat",
                pos,
            );
        } else {
            audio.release(crate::audio::BREATH_ENTITY);
        }
        let trail = |decay_ms| crate::screen_blend::Trail { decay_ms, now };
        cx.r.set_screen_blend(out.shock.blend_ms.map(trail));
        self.draw_gun = cx.shell.cvar_bool("cg_drawGun");
        // The weapon the gun is placed with this frame, the flash a held
        // flag plays on it.
        let flash = match self.view.tags() {
            Some(t) if self.view_flash => s.view_flash_effect(t.weapon),
            _ => None,
        };
        self.view_weapon_fx(cx, &out, cam, flash);
        Some(out)
    }

    /// `CG_AddPlayerWeapon` (Mac 0x1d9c8e, cod2-efx.md 6.8): places the view weapon's tags and
    /// spawns its effects on them. A placed gun clears the held flash flag and plays `flash` only
    /// when it draws; the own brass plays either way.
    fn view_weapon_fx(
        &mut self,
        cx: &mut ClientFrame,
        out: &play::cod2_view::ViewOut,
        cam: &FlyCamera,
        flash: Option<String>,
    ) {
        let mut bolts: HashMap<TagBolt, TagPose> = HashMap::new();
        let mut put = |entity: u32, flash: Option<TagPose>, brass: Option<TagPose>| {
            for (tag, pose) in [(ViewTag::Flash, flash), (ViewTag::Brass, brass)] {
                if let Some(pose) = pose {
                    let slot = tag.slot();
                    bolts.insert(TagBolt { entity, slot }, pose);
                }
            }
        };
        for (&entity, t) in self.draw.tags() {
            put(entity, t.flash, t.brass);
        }
        let view = self.view.tags().map(|t| {
            let (yaw, pitch, roll) = (
                out.angles[1].to_radians(),
                -out.angles[0].to_radians(),
                out.angles[2].to_radians(),
            );
            let basis = camera::rolled_basis(yaw, pitch, roll);
            let world = |tag: Option<(Vec3, glam::Quat)>| {
                let (p, q) = tag?;
                let (_, turn, _) = out.gun.to_scale_rotation_translation();
                let at = crate::cod4_viewmodel::tag_to_world(
                    (out.gun.transform_point3(p), turn * q),
                    cam.pos,
                    basis,
                );
                Some(crate::fx::tags::tag_pose(Mat4::IDENTITY, at))
            };
            (t.weapon, world(t.flash), world(t.brass))
        });
        if let Some((weapon, flash, brass)) = view {
            put(play::cod2_fx::view_bolt(weapon), flash, brass);
        }
        if let Some(s) = self.session.as_deref() {
            let ridden = cx.fx.tag_bolts();
            self.draw
                .place_own_body(s, cx.fs, ridden.iter().map(|b| b.entity));
            for b in ridden {
                if let Some(pose) = self.draw.bolt_pose(s.weapons(), cx.fs, b) {
                    bolts.insert(b, pose);
                }
            }
        }
        cx.fx.set_tag_bolts(&bolts);
        let mut plays: Vec<(String, ViewTag, i32, &str, f64)> = Vec::new();
        let held = std::mem::take(&mut self.view_plays);
        for p in &held {
            if let Play::View { path, tag, weapon } = &p.play {
                plays.push((path.clone(), *tag, *weapon, &p.why, p.start(cx.time, cx.dt)));
            }
        }
        if let Some((weapon, _, _)) = view
            && std::mem::take(&mut self.view_flash)
            && self.draw_gun
            && out.overlay.is_none()
            && let Some(path) = flash
        {
            plays.push((path, ViewTag::Flash, weapon, "the flash flag", cx.time));
        }
        for (path, tag, weapon, why, start) in plays {
            let Some((drawn, flash, brass)) = view else {
                continue;
            };
            let pose = match tag {
                ViewTag::Flash => flash,
                ViewTag::Brass => brass,
            };
            let Some(pose) = pose.filter(|_| drawn == weapon) else {
                continue;
            };
            let bolt = TagBolt {
                entity: play::cod2_fx::view_bolt(weapon),
                slot: tag.slot(),
            };
            log::debug!("cod2 fx {path} on the view weapon's {tag:?} ({why})");
            cx.fx.spawn_on_tag(cx.fs, &path, bolt, pose, start);
            #[cfg(test)]
            self.view_spawned.push((path, tag, pose));
        }
    }

    /// The mouse's turn in degrees under the shellshock's caps, its move counts queued for the
    /// next cmd. A frozen player's does neither (`CL_MouseMove`, Mac 0x18908e).
    pub(crate) fn mouse_move(&mut self, m: play::input::MouseMove) -> [f32; 2] {
        if let Some(s) = self.session.as_deref_mut() {
            if s.view_flags().0 & PMF_FROZEN != 0 {
                return [0.0; 2];
            }
            s.input.keys.mouse_counts(m);
        }
        self.turn.turn(m.turn)
    }

    /// On a mounted gun, whose mouse has its own scale.
    pub(crate) fn mounted(&self) -> bool {
        let session = self.session.as_deref();
        session.is_some_and(|s| s.view_flags().1 & EF_TURRET_STANCE != 0)
    }

    /// A level change drops the view effects.
    pub(crate) fn reset_view_fx(&mut self) {
        self.view_fx.reset();
        self.view_flash = false;
    }

    /// No session: the shellshock's turn caps go.
    pub(crate) fn idle(&mut self) {
        self.turn = Default::default();
    }

    /// The view effects' angles and fov, else the predicted view's (the pitch cap included; `cam`
    /// keeps the input's), else the camera's at `fly_fov`. The view weapon draws at the zoomed fov
    /// (`R_SetViewParmsForScene`, Mac 0xc5a9a, cod2-hud.md 18.1).
    pub(crate) fn draw_view(
        &self,
        fs: &Pk3Fs,
        r: &mut Renderer,
        cam: &FlyCamera,
        fx: Option<&play::cod2_view::ViewOut>,
        mut vm: Option<cod2_viewmodel::ViewFrame>,
        (fly_fov, aspect, widescreen): (f32, f32, bool),
    ) -> DrawView {
        let (draw_yaw, draw_pitch) = self
            .session
            .as_deref()
            .and_then(|s| s.view())
            .map_or((cam.yaw, cam.pitch), |(_, [p, y, _])| {
                (y.to_radians(), -p.to_radians())
            });
        let (yaw, pitch, roll, fov) = match fx {
            Some(o) => (
                o.angles[1].to_radians(),
                -o.angles[0].to_radians(),
                o.angles[2].to_radians(),
                camera::view_fov_x(o.fov, aspect, widescreen),
            ),
            None => (draw_yaw, draw_pitch, 0.0, fly_fov),
        };
        if !self.gun_drawn(fx) {
            vm = None;
        }
        let vm = vm.map(|v| {
            if let Some(m) = &v.models {
                r.set_viewmodel(fs, m);
            }
            renderer::VmDraw {
                fov_x: fov,
                transform: fx.map_or(v.draw.transform, |o| o.gun),
                ..v.draw
            }
        });
        DrawView {
            yaw,
            pitch,
            roll,
            fov,
            vm,
        }
    }

    /// `CG_AddViewWeapon` (Mac 0x1da2f8): the gun is still placed and posed when it does not draw.
    pub(crate) fn gun_drawn(&self, fx: Option<&play::cod2_view::ViewOut>) -> bool {
        self.draw_gun && fx.is_none_or(|o| o.overlay.is_none())
    }

    /// The head icons walls hide.
    pub(crate) fn scene_sprites(&self, view: &cod2_world_hud::WorldView) -> Vec<FxQuad> {
        let Some(f) = self.session.as_deref().and_then(|s| s.frame()) else {
            return Vec::new();
        };
        cod2_world_hud::scene(&f, self.draw.heads(), view, &self.icon_depth)
    }

    /// Under `quads` (the 2D HUD).
    pub(crate) fn world_hud(
        &self,
        quads: &mut Vec<hud::HudQuad>,
        view: &cod2_world_hud::WorldView,
    ) {
        let Some(f) = self.session.as_deref().and_then(|s| s.frame()) else {
            return;
        };
        let (heads, depth) = (self.draw.heads(), &*self.icon_depth);
        let mut q = cod2_world_hud::build(&f, heads, view, f.time_ms, depth, self.hud.hidden);
        q.append(quads);
        *quads = q;
    }

    /// What `SND_GetCurrent3DPosition` (Mac 0x4ac52) places a voice by, each entity's origin and
    /// angles as `CG_DrawActiveFrame` lerps them (cod2-sound.md 5.2), and our own body's.
    fn sound_places(&self) -> impl Iterator<Item = (u32, Vec3, Vec3)> {
        let s = self.session.as_deref();
        let drawn = s.and_then(|s| Some((s, s.frame()?)));
        drawn.into_iter().flat_map(|(s, f)| {
            let own = s
                .body_origin()
                .map(|at| (f.snap.ps.client_num as u32, at, f.snap.ps.viewangles.into()));
            let ents = f.snap.entities.iter().filter(|e| e.etype < ev::ET_EVENTS);
            let ents = ents.map(move |e| {
                let (at, angles) = f.entity_place(e);
                // `CG_InterpolateEntityPosition` (Mac 0x1636d2) keeps a player's yaw alone.
                let angles = match e.etype {
                    ev::ET_PLAYER => Vec3::Y * angles.y,
                    _ => angles,
                };
                (e.number, at, angles)
            });
            ents.chain(own)
        })
    }

    pub(crate) fn entity_positions(&self) -> HashMap<u32, Vec3> {
        self.sound_places().map(|(n, at, _)| (n, at)).collect()
    }

    pub(crate) fn entity_angles(&self) -> HashMap<u32, Vec3> {
        self.sound_places().map(|(n, _, a)| (n, a)).collect()
    }

    /// The session's map, which CoD2's snow tests the roofs of.
    pub(crate) fn map_name(&self) -> Option<&str> {
        self.session.as_deref().and_then(|s| s.map_name())
    }
}

/// Outside the frame: input, console commands, menus, the renderer's
/// builds and the quit.
impl Cod2Client {
    /// Whether a session is up (a connection or a demo).
    pub(crate) fn live(&self) -> bool {
        self.session.is_some()
    }

    /// A front-end connect is still running, or its map waits to load.
    pub(crate) fn busy(&self) -> bool {
        let joined = |p: &PendingLevel| p.joined.is_some();
        self.connecting.is_some() || self.pending_level.as_ref().is_some_and(joined)
    }

    pub(crate) fn playing_demo(&self) -> bool {
        self.session.as_deref().is_some_and(|s| s.is_demo())
    }

    /// The session comes back off its pump, then says `disconnect`; a connect still running is
    /// called off.
    pub(crate) fn shutdown(&mut self) {
        if let Some(c) = self.connecting.take() {
            c.leave(crate::cod4_loading::LEAVE_WAIT);
        }
        if let Some(mut s) = self.pending_level.take().and_then(|p| p.joined) {
            s.disconnect();
        }
        self.finish_pump();
        if let Some(s) = &mut self.session {
            s.disconnect();
        }
    }

    /// While the renderer builds; [`Self::finish_pump`] hands it back.
    pub(crate) fn park(&mut self) {
        self.pump = self
            .pump
            .take()
            .or_else(|| self.session.take().map(|s| s.pump()));
    }

    /// The draw's model handles died with the old renderer.
    pub(crate) fn reset_render(&mut self) {
        self.draw = cod2_scene::Cod2Draw::new();
        self.view = cod2_viewmodel::Cod2View::default();
        (self.models_for, self.effects_for) = (0, 0);
    }

    /// What was parsed came off the old search path, misses included.
    pub(crate) fn search_path_reopened(&mut self) {
        self.draw = cod2_scene::Cod2Draw::new();
        self.view = cod2_viewmodel::Cod2View::default();
        self.menus_for = 0;
    }

    /// No key stays held in the session's input.
    pub(crate) fn release_keys(&mut self) {
        if let Some(s) = self.session.as_deref_mut() {
            s.input.release_all();
        }
    }

    /// Takes the wheel and page keys while held.
    pub(crate) fn scoreboard_mut(&mut self) -> Option<&mut crate::hud::scoreboard::Scoreboard> {
        self.session.as_ref()?;
        Some(&mut self.hud.scoreboard)
    }

    /// Enter sends `say`/`say_team`, Escape drops the line. None with no session; false when the
    /// key is not the field's.
    pub(crate) fn chat_key(
        &mut self,
        code: winit::keyboard::KeyCode,
        text: Option<&str>,
    ) -> Option<bool> {
        let s = self.session.as_deref_mut()?;
        let Some(field) = &mut self.hud.chat_field else {
            return Some(false);
        };
        if let Some(line) = crate::chat_field_key(field, code, text, Game::Cod2) {
            if let Some(cmd) = line.and_then(|l| play::cod2::chat_command(field.team, &l)) {
                s.send_command(&cmd);
            }
            self.hud.chat_field = None;
        }
        Some(true)
    }

    /// A script menu's response to the server. False with no session.
    pub(crate) fn menu_response(&mut self, menu: &str, response: &str) -> bool {
        let Some(s) = self.session.as_deref_mut() else {
            return false;
        };
        s.menu_response(menu, response);
        true
    }

    /// A console effect the session takes before `App::apply` sees it. True when taken.
    pub(crate) fn apply(
        &mut self,
        effect: &Effect,
        shell: &Shell,
        start: std::time::Instant,
    ) -> bool {
        let Some(s) = self.session.as_deref_mut() else {
            return false;
        };
        // A held board takes them first (`CG_NextWeapon_f`, Mac 0x1dc352, `CG_PrevWeapon_f`,
        // 0x1dc2d8).
        if let Effect::Impulse(
            a @ (play::input::Action::NextWeapon | play::input::Action::PrevWeapon),
        ) = effect
        {
            let step = shell.cvar_i32("cg_scoreboardScrollStep");
            let next = *a == play::input::Action::NextWeapon;
            if self.hud.scoreboard.take_cycle(next, step) {
                return true;
            }
        }
        let binds = s.binds(shell.cvar_i32("cg_weaponCycleDelay"));
        if s.input.effect(effect, binds.as_ref()) {
            return true;
        }
        match effect {
            // `score` on the down edge, again every 2 s while held
            // (the Cod2 arm), as CoD1's board does.
            Effect::Scores(down) => {
                let now = (crate::play::cod2::clock_now() - start).as_secs_f64();
                let board = &mut self.hud.scoreboard;
                if !*down {
                    board.release(now);
                } else if board.press(now) {
                    s.send_command("score");
                }
                true
            }
            Effect::Forward(line) => {
                s.send_command(line);
                true
            }
            Effect::MessageMode { team } => {
                s.input.release_all();
                self.hud.chat_field = Some(hud::ChatField {
                    team: *team,
                    text: String::new(),
                });
                true
            }
            Effect::OpenScriptMenu { menu, response } => {
                s.menu_response(menu, response);
                true
            }
            // `CL_ForwardCommandToServer`, as `App::apply`'s.
            Effect::Unknown { word, line } => {
                if !word.starts_with('-') && !word.starts_with('+') {
                    s.send_command(line);
                } else if !word.starts_with('-') {
                    console::log::print(&format!("Unknown command \"{word}\""));
                }
                true
            }
            _ => false,
        }
    }

    /// `record`'s reply, None with no session.
    pub(crate) fn record(
        &mut self,
        dir: &std::path::Path,
        name: Option<&str>,
    ) -> Option<Result<String, String>> {
        Some(self.session.as_deref_mut()?.start_recording(dir, name))
    }

    /// `stoprecord`'s reply, None with no session.
    pub(crate) fn stop_record(&mut self) -> Option<String> {
        Some(self.session.as_deref_mut()?.stop_recording())
    }

    /// Handed back with no session.
    pub(crate) fn shellshock(&mut self, args: Vec<String>) -> Result<(), Vec<String>> {
        if self.session.is_none() {
            return Err(args);
        }
        self.view_fx.shock_command = Some(args);
        Ok(())
    }

    pub(crate) fn set_userinfo(&mut self, info: &vcod_common::net::Userinfo) {
        if let Some(s) = self.session.as_deref_mut() {
            s.set_userinfo(info);
        }
    }

    /// Before the frame: the drop's bare reason (which the error popup localizes, `EXE_*`), or the
    /// map a new gamestate names.
    pub(crate) fn take_level_change(&mut self) -> Result<Option<String>> {
        let Some(s) = self.session.as_deref_mut() else {
            return Ok(None);
        };
        if let Some(why) = s.dropped.take() {
            log::error!("cod2: the connection ended: {why}");
            bail!("{why}");
        }
        Ok(s.take_map_change())
    }

    /// `CL_DemoCompleted` (Mac 0x14c096): the `timedemo` line, if any.
    pub(crate) fn demo_over(&self) -> Option<Option<String>> {
        let s = self.session.as_deref()?;
        s.demo_over().then(|| s.timedemo_report())
    }

    /// While a frame is up (`SCR_UpdateFrame`, Mac 0x172d88).
    pub(crate) fn recording_status(&self) -> Option<(&str, u64)> {
        let s = self.session.as_deref()?;
        s.frame()?;
        s.recording_status()
    }

    /// The connect screen's lines (`cod2_front::connect_lines`).
    pub(crate) fn connect_lines(&self, localized: &Localized) -> Vec<String> {
        if let Some(p) = &self.pending_level {
            return vec![format!("Loading {}", p.map)];
        }
        crate::cod2_front::connect_lines(&self.connecting, self.session.as_deref(), localized)
    }

    /// The session's F3 lines.
    pub(crate) fn debug_lines(&self) -> Option<Vec<String>> {
        Some(self.session.as_deref()?.debug_lines())
    }

    /// `UI_SetActiveMenu` case 2 (Mac 0x15118e): the menu `g_scriptMainMenu` names, else the main
    /// menu over the game; a demo's opens the main menu (`CL_KeyEvent`, Mac 0x1412e2). False with
    /// no session.
    pub(crate) fn escape(
        &mut self,
        ui: &mut Ui,
        shell: &Shell,
        out: &mut Vec<crate::frontend::UiEffect>,
    ) -> bool {
        let Some(s) = self.session.as_deref() else {
            return false;
        };
        if s.is_demo() {
            ui.open_main(shell, out);
        } else {
            ui.set_server_cvars(self.menus.cvars.all(s.configstrings(), shell));
            let main = self
                .menus
                .server_menu("g_scriptMainMenu", s.configstrings(), shell);
            crate::frontend::cod2::escape(ui, main.as_deref(), shell, out);
        }
        true
    }

    /// `mp_QuickMessage` (`UI_SetActiveMenu` case 8): not in a demo and not while following another
    /// player. False when nothing was asked of the UI.
    pub(crate) fn quick_message(
        &mut self,
        ui: &mut Ui,
        shell: &Shell,
        out: &mut Vec<crate::frontend::UiEffect>,
    ) -> bool {
        let Some(s) = self.session.as_deref() else {
            return false;
        };
        let following = s
            .frame()
            .is_none_or(|f| f.snap.ps.pm_flags as u32 & crate::play::cod2_predict::PMF_FOLLOW != 0);
        if s.is_demo() || following {
            return false;
        }
        ui.set_server_cvars(self.menus.cvars.all(s.configstrings(), shell));
        ui.open_quick_message(shell, out);
        true
    }

    /// Once a frame: each gamestate loads the precached menus into the UI (closing what was up),
    /// and a refused `t` is offered again. False with no session.
    pub(crate) fn script_menus(
        &mut self,
        ui: &mut Ui,
        fs: &Pk3Fs,
        shell: &mut Shell,
        pending: &mut Vec<crate::frontend::UiEffect>,
    ) -> bool {
        let Some(s) = self.session.as_deref_mut() else {
            return false;
        };
        let gamestates = s.gamestates();
        if gamestates > 0 && self.menus_for != gamestates {
            self.menus_for = gamestates;
            self.menus
                .set_layout(vcod_cod2::net::protocol::CS_LAYOUT_118);
            self.menus.on_gamestate();
            ui.close_all();
            let language = shell.cvar("cl_language").unwrap_or("").to_string();
            let names = crate::frontend::cod2::script_menu_names(s.configstrings());
            for name in ui.load_script_menus(fs, &names, &language) {
                log::warn!("cod2: could not load script menu file '{name}'");
            }
            self.menu_images = ui.script_menu_images(shell);
        }
        for tokens in s.take_menu_commands() {
            // A `v` lands in the console's cvars; a userinfo dvar set so
            // goes back as `CL_Frame`'s userinfo push. No config save.
            if let Some(effects) = self.menus.cvars.on_server_command(&tokens, shell) {
                if effects.iter().any(|e| matches!(e, Effect::Userinfo)) {
                    s.set_userinfo(&shell.userinfo());
                }
                continue;
            }
            let mut out = Vec::new();
            if let Some(cmd) = crate::frontend::cod2::menu_command(
                ui,
                &mut self.menus,
                &tokens,
                s.configstrings(),
                s.server_id(),
                shell,
                &mut out,
            ) {
                s.send_command(&cmd);
            }
            pending.extend(out);
        }
        let mut out = Vec::new();
        crate::frontend::cod2::offer_waiting(
            ui,
            &mut self.menus,
            s.configstrings(),
            shell,
            &mut out,
        );
        pending.extend(out);
        if ui.active() {
            ui.set_server_cvars(self.menus.cvars.all(s.configstrings(), shell));
        }
        true
    }
}
