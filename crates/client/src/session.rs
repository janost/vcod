//! The game `App` plays: one set of calls for each step of the frame, the
//! console, input, renderer builds and quit. CoD1's state still lives on `App`
//! (`mode`, `world`, `hud`), so its arm answers "nothing here" and the frame's
//! mode arms run it. Without a CoD4 game up a CoD4 install runs [`Cod4Front`],
//! which a join hands over to `Session::Cod4` and leaving the game takes back.

use anyhow::Result;
use glam::Vec3;
use std::collections::HashMap;
use vcod_common::game_dir::Home;
use vcod_common::localize::Localized;
use vcod_common::pk3::Pk3Fs;

use crate::audio::AudioSystem;
use crate::camera::{self, FlyCamera, InputState};
use crate::cod2_client::Cod2Client;
use crate::cod2_world_hud::WorldView;
use crate::cod4_client::Cod4Client;
use crate::cod4_front::Cod4Front;
use crate::console::shell::{Effect, Shell};
use crate::frontend::{Ui, UiEffect};
use crate::fx::sim::FxSystem;
use crate::play::cod2_events::Event2;
use crate::play::input::{AngleSpeeds, MouseMove};
use crate::renderer::{self, Renderer};
use crate::{ViewTail, cod2_viewmodel, console, frame_prof, hud, play};

/// What a CoD2 or CoD4 client's frame step borrows from `App`, built at
/// the call site so the client and the rest of `App` borrow apart.
pub(crate) struct ClientFrame<'a> {
    pub(crate) fs: &'a Pk3Fs,
    pub(crate) home: &'a Home,
    pub(crate) shell: &'a Shell,
    pub(crate) localized: &'a Localized,
    pub(crate) audio: &'a mut AudioSystem,
    pub(crate) fx: &'a mut FxSystem,
    pub(crate) ui: &'a Ui,
    pub(crate) r: &'a mut Renderer,
    pub(crate) console_open: bool,
    /// Seconds since the client started, the effects' clock, f64: an
    /// f32 steps 2 ms past 4.6 h.
    pub(crate) time: f64,
    pub(crate) dt: f32,
}

/// The fly camera's draw for a frame: the view effects' (or predicted)
/// angles, the world's fov and the view weapon.
pub(crate) struct DrawView {
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) roll: f32,
    pub(crate) fov: f32,
    pub(crate) vm: Option<renderer::VmDraw>,
}

/// What [`run_frame`] hands the renderer and `App`.
pub(crate) struct SessionFrame {
    pub(crate) frame: renderer::Frame,
    pub(crate) vm: Option<renderer::VmDraw>,
    pub(crate) look_zoom: (f32, bool),
    /// The effects' time.
    pub(crate) fx_ms: f32,
}

/// One frame of a CoD2 or CoD4 session, from the wire to what the renderer draws; without a
/// session `fly`'s keys move the camera. `hud_quads` takes the 2D layer and `lap` hears each
/// part's name as it ends.
pub(crate) fn run_frame(
    session: &mut Session,
    cx: &mut ClientFrame,
    cam: &mut FlyCamera,
    fly: &InputState,
    cull: renderer::CullMode,
    hud_quads: &mut Vec<hud::HudQuad>,
    lap: &mut dyn FnMut(&'static str),
) -> SessionFrame {
    session.finish_pump();
    session.set_fly_keys(fly);
    let mut vm = None;
    let mut cod2_fx = None;
    let mut look_zoom = (1.0, false);
    let pumped = session.pump(cx, cam);
    lap("pump");
    if pumped {
        let hud_span = frame_prof::span(frame_prof::Stage::Hud);
        (vm, *hud_quads) = session.scene(cx, cam);
        drop(hud_span);
        lap("hud");
        let events = session.events(cx);
        session.audio(cx, &events, cam.pos);
        session.effects(cx, &events, cam.pos);
        cod2_fx = session.view(cx, &events, cam);
        look_zoom = session.look_zoom(cod2_fx.as_ref());
        lap("events");
    } else {
        session.idle();
        cam.update(fly, cx.dt);
    }
    let aspect = cx.r.aspect();
    let widescreen = cx.shell.cvar_bool("vc_widescreen");
    let fly_fov = camera::view_fov_x(camera::DEFAULT_FOV_DEG, aspect, widescreen);
    let view = session.draw_view(
        cx.fs,
        cx.r,
        cam,
        cod2_fx.as_ref(),
        vm,
        (fly_fov, aspect, widescreen),
    );
    lap("view weapon");
    frame_prof::count(frame_prof::Count::Particles, cx.fx.counts().0);
    let mut fx_ms = 0.0;
    let (frame, vm) = ViewTail {
        fs: cx.fs,
        shell: cx.shell,
        audio: cx.audio,
        fx: cx.fx,
        session,
        r: cx.r,
        time: cx.time,
        dt: cx.dt,
        aspect,
        cull,
    }
    .run(cam, view, fly_fov, hud_quads, &mut fx_ms);
    lap("fx and sound");
    SessionFrame {
        frame,
        vm,
        look_zoom,
        fx_ms,
    }
}

pub(crate) enum Session {
    Cod1,
    Cod2(Box<Cod2Client>),
    Cod4(Box<Cod4Client>),
    /// CoD4's main menu, with no game up.
    Cod4Menu(Box<Cod4Front>),
}

impl Session {
    pub(crate) fn cod2(&self) -> Option<&Cod2Client> {
        match self {
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => None,
            Session::Cod2(c) => Some(c),
        }
    }

    pub(crate) fn cod4_mut(&mut self) -> Option<&mut Cod4Client> {
        match self {
            Session::Cod4(c) => Some(c),
            Session::Cod1 | Session::Cod2(_) | Session::Cod4Menu(_) => None,
        }
    }

    /// The CoD4 front end, while it is up.
    pub(crate) fn cod4_front_mut(&mut self) -> Option<&mut Cod4Front> {
        match self {
            Session::Cod4Menu(f) => Some(f),
            Session::Cod1 | Session::Cod2(_) | Session::Cod4(_) => None,
        }
    }

    /// The CoD4 front end has a menu up: it takes the keys and the mouse.
    pub(crate) fn cod4_front_active(&self) -> bool {
        matches!(self, Session::Cod4Menu(f) if f.active())
    }

    /// The CoD4 front end's zones, once loaded.
    pub(crate) fn cod4_front_hud(&self) -> Option<&crate::cod4_hud::Cod4Hud> {
        match self {
            Session::Cod4Menu(f) => f.loaded_hud(),
            Session::Cod1 | Session::Cod2(_) | Session::Cod4(_) => None,
        }
    }

    /// The CoD4 front end's quads on a `size` window.
    pub(crate) fn cod4_front_quads(&self, size: (f32, f32)) -> Vec<hud::HudQuad> {
        match self {
            Session::Cod4Menu(f) if f.active() => f.quads(size),
            Session::Cod1 | Session::Cod2(_) | Session::Cod4(_) | Session::Cod4Menu(_) => {
                Vec::new()
            }
        }
    }

    pub(crate) fn cod2_mut(&mut self) -> Option<&mut Cod2Client> {
        match self {
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => None,
            Session::Cod2(c) => Some(c),
        }
    }

    // The frame, in its order; [`run_frame`] alone takes the private steps.

    /// True when a session read the script menus (the caller syncs the menu
    /// mouse).
    pub(crate) fn script_menus(
        &mut self,
        ui: &mut Ui,
        fs: &Pk3Fs,
        shell: &mut Shell,
        pending: &mut Vec<UiEffect>,
    ) -> bool {
        match self {
            Session::Cod2(c) => c.script_menus(ui, fs, shell, pending),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => false,
        }
    }

    /// A CoD2 map waits to load ([`crate::cod2_client::PendingLevel`]).
    pub(crate) fn level_pending(&self) -> bool {
        matches!(self, Session::Cod2(c) if c.pending_level.is_some())
    }

    /// A frame of [`Self::level_pending`] was drawn.
    pub(crate) fn level_drawn(&mut self) {
        if let Session::Cod2(c) = self
            && let Some(p) = &mut c.pending_level
        {
            p.drawn = true;
        }
    }

    /// A drop's reason, or the map a new gamestate names.
    pub(crate) fn take_level_change(&mut self) -> Result<Option<String>> {
        match self {
            Session::Cod2(c) => c.take_level_change(),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => Ok(None),
        }
    }

    /// A demo played out, with its `timedemo` line.
    pub(crate) fn demo_over(&self) -> Option<Option<String>> {
        match self {
            Session::Cod4(c) => c.demo_over(),
            Session::Cod2(c) => c.demo_over(),
            Session::Cod1 | Session::Cod4Menu(_) => None,
        }
    }

    pub(crate) fn finish_pump(&mut self) {
        match self {
            Session::Cod2(c) => {
                c.finish_pump();
            }
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => {}
        }
    }

    /// The session read off the wire; false with none (the camera flies).
    fn pump(&mut self, cx: &mut ClientFrame, cam: &mut FlyCamera) -> bool {
        match self {
            Session::Cod4(c) => c.pump(cx, cam),
            Session::Cod2(c) => c.pump(cx, cam),
            Session::Cod1 | Session::Cod4Menu(_) => false,
        }
    }

    fn scene(
        &mut self,
        cx: &mut ClientFrame,
        cam: &mut FlyCamera,
    ) -> (Option<cod2_viewmodel::ViewFrame>, Vec<hud::HudQuad>) {
        match self {
            Session::Cod4(c) => {
                // A map change loading draws its loading screen alone.
                if let Some(q) = c.map_load_quads(cx.r.screen_size()) {
                    return (None, q);
                }
                (c.take_view(), c.hud_quads(cx.r.screen_size(), cx.shell))
            }
            Session::Cod2(c) => c.scene(cx, cam),
            Session::Cod1 | Session::Cod4Menu(_) => (None, Vec::new()),
        }
    }

    fn events(&mut self, cx: &mut ClientFrame) -> Vec<Event2> {
        match self {
            Session::Cod2(c) => c.events(cx),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => Vec::new(),
        }
    }

    fn audio(&mut self, cx: &mut ClientFrame, events: &[Event2], cam_pos: Vec3) {
        match self {
            Session::Cod2(c) => {
                c.audio(cx, events, cam_pos);
            }
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => {}
        }
    }

    fn effects(&mut self, cx: &mut ClientFrame, events: &[Event2], cam_pos: Vec3) {
        match self {
            Session::Cod2(c) => {
                c.effects(cx, events, cam_pos);
            }
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => {}
        }
    }

    fn view(
        &mut self,
        cx: &mut ClientFrame,
        events: &[Event2],
        cam: &mut FlyCamera,
    ) -> Option<play::cod2_view::ViewOut> {
        match self {
            Session::Cod2(c) => c.view(cx, events, cam),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => None,
        }
    }

    fn idle(&mut self) {
        match self {
            Session::Cod2(c) => {
                c.idle();
            }
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => {}
        }
    }

    /// The draw's angles, fov and view weapon; the camera's own without a
    /// session.
    fn draw_view(
        &self,
        fs: &Pk3Fs,
        r: &mut Renderer,
        cam: &FlyCamera,
        fx: Option<&play::cod2_view::ViewOut>,
        vm: Option<cod2_viewmodel::ViewFrame>,
        fovs: (f32, f32, bool),
    ) -> DrawView {
        match self {
            Session::Cod4(c) => c.draw_view(fs, r, cam, vm, fovs),
            Session::Cod2(c) => c.draw_view(fs, r, cam, fx, vm, fovs),
            Session::Cod1 | Session::Cod4Menu(_) => DrawView {
                yaw: cam.yaw,
                pitch: cam.pitch,
                roll: 0.0,
                fov: fovs.0,
                vm: None,
            },
        }
    }

    /// The sprites in the scene: CoD4's under its effects, CoD2's that test depth over its.
    pub(crate) fn scene_sprites(
        &self,
        view_proj: glam::Mat4,
        angles: (f32, f32, f32),
        size: (f32, f32),
    ) -> Vec<crate::fx::sim::FxQuad> {
        let view = WorldView::of(view_proj, angles, size);
        match self {
            Session::Cod4(c) => c.scene_sprites(&view),
            Session::Cod2(c) => c.scene_sprites(&view),
            Session::Cod1 | Session::Cod4Menu(_) => Vec::new(),
        }
    }

    pub(crate) fn world_hud(
        &self,
        quads: &mut Vec<hud::HudQuad>,
        view_proj: glam::Mat4,
        angles: (f32, f32, f32),
        size: (f32, f32),
        shell: &Shell,
    ) {
        match self {
            Session::Cod4(c) => c.world_hud(quads, view_proj, angles, size, shell),
            Session::Cod2(c) => c.world_hud(quads, &WorldView::of(view_proj, angles, size)),
            Session::Cod1 | Session::Cod4Menu(_) => {}
        }
    }

    pub(crate) fn map_name(&self) -> Option<&str> {
        match self {
            Session::Cod2(c) => c.map_name(),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => None,
        }
    }

    /// The drawn CoD2 or CoD4 frame's `serverTime`; `None` with no frame.
    pub(crate) fn frame_time(&self) -> Option<i32> {
        match self {
            Session::Cod2(c) if c.pending_level.is_some() => None,
            Session::Cod2(c) => c.session.as_deref()?.frame().map(|f| f.time_ms),
            Session::Cod4(c) => c.in_game().then_some(c.render_time),
            Session::Cod1 | Session::Cod4Menu(_) => None,
        }
    }

    /// Where the entities stand this frame, which the sounds riding them follow.
    pub(crate) fn entity_positions(&self) -> HashMap<u32, Vec3> {
        match self {
            Session::Cod4(c) => c.entity_positions(),
            Session::Cod2(c) => c.entity_positions(),
            Session::Cod1 | Session::Cod4Menu(_) => HashMap::new(),
        }
    }

    /// The angles the entities' voices turn with.
    pub(crate) fn entity_angles(&self) -> HashMap<u32, Vec3> {
        match self {
            Session::Cod4(c) => c.entity_angles(),
            Session::Cod2(c) => c.entity_angles(),
            Session::Cod1 | Session::Cod4Menu(_) => HashMap::new(),
        }
    }

    pub(crate) fn recording_status(&self) -> Option<(&str, u64)> {
        match self {
            Session::Cod4(c) => c.session.recording_status(),
            Session::Cod2(c) => c.recording_status(),
            Session::Cod1 | Session::Cod4Menu(_) => None,
        }
    }

    pub(crate) fn connect_lines(&self, localized: &Localized) -> Vec<String> {
        match self {
            Session::Cod2(c) => c.connect_lines(localized),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => Vec::new(),
        }
    }

    pub(crate) fn debug_lines(&self) -> Option<Vec<String>> {
        match self {
            Session::Cod4(c) => Some(c.debug_lines()),
            Session::Cod2(c) => c.debug_lines(),
            Session::Cod1 | Session::Cod4Menu(_) => None,
        }
    }

    /// The fly keys held this frame, which a watched CoD4 session flies
    /// its camera (a capture) or its spectator (live) by.
    fn set_fly_keys(&mut self, input: &InputState) {
        match self {
            Session::Cod4(c) => c.set_keys(crate::cod4_client::FlyKeys::of(input)),
            Session::Cod1 | Session::Cod2(_) | Session::Cod4Menu(_) => {}
        }
    }

    /// The F3 camera line's tag while the session drives `Mode::Cod2`'s
    /// camera.
    pub(crate) fn cam_tag(&self) -> &'static str {
        match self {
            Session::Cod4(_) => "cod4",
            Session::Cod1 | Session::Cod2(_) | Session::Cod4Menu(_) => "cod2",
        }
    }

    // Outside the frame.

    /// A CoD2 or CoD4 session is up.
    pub(crate) fn live(&self) -> bool {
        match self {
            Session::Cod4(_) => true,
            Session::Cod2(c) => c.live(),
            Session::Cod1 | Session::Cod4Menu(_) => false,
        }
    }

    /// A CoD2 front-end connect is running.
    pub(crate) fn busy(&self) -> bool {
        match self {
            Session::Cod2(c) => c.busy(),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => false,
        }
    }

    /// The seconds a played demo's drawn frame stands at, which a freeze holds; `None` for any
    /// other session.
    pub(crate) fn demo_time(&self) -> Option<f64> {
        let ms = self.frame_time()?;
        self.playing_demo().then(|| f64::from(ms) / 1000.0)
    }

    pub(crate) fn playing_demo(&self) -> bool {
        match self {
            Session::Cod4(c) => c.session.is_demo(),
            Session::Cod2(c) => c.playing_demo(),
            Session::Cod1 | Session::Cod4Menu(_) => false,
        }
    }

    /// A CoD2 or CoD4 `timedemo` plays.
    pub(crate) fn timedemo(&self) -> bool {
        match self {
            Session::Cod4(c) => c.session.is_timedemo(),
            Session::Cod2(c) => c.session.as_deref().is_some_and(|s| s.is_timedemo()),
            Session::Cod1 | Session::Cod4Menu(_) => false,
        }
    }

    /// The quit, after CoD1's `disconnect`.
    pub(crate) fn shutdown(&mut self) {
        match self {
            Session::Cod4(c) => c.session.disconnect(),
            Session::Cod2(c) => c.shutdown(),
            Session::Cod4Menu(f) => f.save_stats(true),
            Session::Cod1 => {}
        }
    }

    pub(crate) fn park(&mut self) {
        match self {
            Session::Cod2(c) => {
                c.park();
            }
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => {}
        }
    }

    pub(crate) fn reset_render(&mut self) {
        match self {
            Session::Cod4(c) => c.reset_render(),
            Session::Cod2(c) => c.reset_render(),
            Session::Cod1 | Session::Cod4Menu(_) => {}
        }
    }

    pub(crate) fn release_keys(&mut self) {
        match self {
            Session::Cod4(c) => c.session.input.release_all(),
            Session::Cod2(c) => c.release_keys(),
            Session::Cod1 | Session::Cod4Menu(_) => {}
        }
    }

    pub(crate) fn hide_scoreboard(&mut self) {
        match self {
            Session::Cod4(c) => c.set_scores(false),
            Session::Cod2(c) => c.hud.scoreboard.hide(),
            Session::Cod1 | Session::Cod4Menu(_) => {}
        }
    }

    /// What a CoD4 server put on `key`; nothing while a menu's field is typed in.
    pub(crate) fn server_key(&self, key: &str) -> Option<Effect> {
        match self {
            Session::Cod4(c) if !c.session.menus.editing() => {
                c.session.menus.server_keys.press(key)
            }
            Session::Cod1 | Session::Cod2(_) | Session::Cod4(_) | Session::Cod4Menu(_) => None,
        }
    }

    /// A key press over a CoD4 session's held board
    /// (`Cod4Hud::scoreboard_key`); true when the board took it.
    pub(crate) fn cod4_scoreboard_key(&mut self, key: &str, step: i32) -> bool {
        match self {
            Session::Cod4(c) => c.hud.scoreboard_key(key, step),
            Session::Cod1 | Session::Cod2(_) | Session::Cod4Menu(_) => false,
        }
    }

    pub(crate) fn scoreboard_mut(&mut self) -> Option<&mut hud::scoreboard::Scoreboard> {
        match self {
            Session::Cod2(c) => c.scoreboard_mut(),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => None,
        }
    }

    /// `[pitch, yaw]` degrees the held turn keys turn the view (`CL_AdjustAngles`).
    pub(crate) fn turn_keys(&self, frame_ms: i32, speeds: AngleSpeeds) -> [f32; 2] {
        match self {
            Session::Cod4(c) => c.turn_keys(frame_ms, speeds),
            Session::Cod2(c) => c
                .session
                .as_deref()
                .map_or([0.0; 2], |s| s.input.keys.turn_keys(frame_ms, speeds)),
            Session::Cod1 | Session::Cod4Menu(_) => [0.0; 2],
        }
    }

    /// Whether `+mlook` and `+strafe` are held; with no player to steer the mouse only turns.
    pub(crate) fn mlook_strafe(&self) -> (bool, bool) {
        match self {
            Session::Cod4(c) => c.session.mlook_strafe(),
            Session::Cod2(c) => c
                .session
                .as_deref()
                .map_or((true, false), |s| s.input.keys.mlook_strafe()),
            Session::Cod1 | Session::Cod4Menu(_) => (true, false),
        }
    }

    /// The mouse's turn under a CoD2 or CoD4 shellshock's caps; its move counts go to the next cmd.
    pub(crate) fn mouse_move(&mut self, m: MouseMove) -> [f32; 2] {
        match self {
            Session::Cod4(c) => c.mouse_move(m),
            Session::Cod2(c) => c.mouse_move(m),
            Session::Cod1 | Session::Cod4Menu(_) => m.turn,
        }
    }

    /// The mouse's scale for the frame drawn and whether the player is on a gun with its own.
    fn look_zoom(&self, cod2: Option<&play::cod2_view::ViewOut>) -> (f32, bool) {
        match (self, cod2) {
            (Session::Cod4(c), _) => (c.look_zoom(), false),
            (Session::Cod2(c), Some(out)) => (
                out.fov / camera::DEFAULT_FOV_DEG * out.shock.mouse.sensitivity,
                c.mounted(),
            ),
            _ => (1.0, false),
        }
    }

    pub(crate) fn reset_view_fx(&mut self) {
        match self {
            Session::Cod2(c) => {
                c.reset_view_fx();
            }
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => {}
        }
    }

    /// Whether a chat or menu field of its own takes what is typed.
    pub(crate) fn typing(&self) -> bool {
        match self {
            Session::Cod4(c) => c.hud.chat_field.is_some(),
            Session::Cod4Menu(f) => f.active() && f.menus.editing(),
            Session::Cod2(c) => c.hud.chat_field.is_some(),
            Session::Cod1 => false,
        }
    }

    pub(crate) fn chat_key(
        &mut self,
        code: winit::keyboard::KeyCode,
        text: Option<&str>,
    ) -> Option<bool> {
        match self {
            Session::Cod4(c) => c.chat_key(code, text),
            Session::Cod4Menu(f) if f.active() => Some(f.key(code, text)),
            Session::Cod2(c) => c.chat_key(code, text),
            Session::Cod1 | Session::Cod4Menu(_) => None,
        }
    }

    /// The mouse over a CoD4 session's drawn script menu: raw counts `d`,
    /// a window position `at`, or with neither a MOUSE1 press. False when
    /// no such menu holds the mouse (nothing happened).
    pub(crate) fn cod4_menu_mouse(
        &mut self,
        d: Option<[f32; 2]>,
        at: Option<[f32; 2]>,
        size: (f32, f32),
    ) -> bool {
        match self {
            Session::Cod4(c) => c.menu_mouse(d, at, size),
            Session::Cod4Menu(f) if f.active() => {
                match (d, at) {
                    (None, None) => f.button("MOUSE1", size),
                    _ => f.mouse(d, at, size),
                }
                true
            }
            Session::Cod1 | Session::Cod2(_) | Session::Cod4Menu(_) => false,
        }
    }

    /// A mouse button or wheel notch by its key name over a CoD4
    /// session's drawn script menu (`Cod4Client::menu_button`); false when
    /// no such menu holds the mouse.
    pub(crate) fn cod4_menu_button(&mut self, key: &str, size: (f32, f32)) -> bool {
        match self {
            Session::Cod4(c) => c.menu_button(key, size),
            Session::Cod4Menu(f) if f.active() => {
                f.button(key, size);
                true
            }
            Session::Cod1 | Session::Cod2(_) | Session::Cod4Menu(_) => false,
        }
    }

    /// MOUSE1 up over a CoD4 session's drawn script menu: a slider or
    /// scroll bar drag ends.
    pub(crate) fn cod4_menu_release(&mut self) {
        match self {
            Session::Cod4(c) => c.session.menus.release(),
            Session::Cod4Menu(f) => f.release(),
            Session::Cod1 | Session::Cod2(_) => {}
        }
    }

    /// `rcon` on CoD2 1.3 and CoD4 1.7 (`console::rcon::Cod4Rcon`): to the
    /// server joined, else to `rcon host`'s address over `sock`; the console
    /// lines it prints. `None` on CoD1, whose `rcon` is `App::rcon`.
    pub(crate) fn login_rcon(
        &mut self,
        rcon: &mut console::rcon::Cod4Rcon,
        sock: &mut console::rcon::RconSocket,
        own: Option<&console::rcon::OwnRcon>,
        args: &[String],
    ) -> Option<Vec<String>> {
        // `cls.state` at or past `CA_CONNECTED` (CoD2MP_s.exe 0x4b4398,
        // iw3mp.exe 0x471cb7); a demo or a capture joins nothing.
        let joined = match self {
            Session::Cod1 => return None,
            Session::Cod2(c) => c.session.as_ref().and_then(|s| s.server()),
            Session::Cod4(c) => c.session.server(),
            Session::Cod4Menu(_) => None,
        };
        Some(self.rcon_out(rcon.command(args, joined, own), sock))
    }

    /// Sends what an `rcon` line came to; the console lines it prints.
    pub(crate) fn rcon_out(
        &mut self,
        out: console::rcon::Cod4RconOut,
        sock: &mut console::rcon::RconSocket,
    ) -> Vec<String> {
        use console::rcon::Cod4RconOut;
        match out {
            Cod4RconOut::Lines(lines) => return lines,
            Cod4RconOut::Server(text) => match self {
                Session::Cod2(c) => {
                    if let Some(s) = c.session.as_deref_mut() {
                        s.send_oob(&text);
                    }
                }
                Session::Cod4(c) => c.session.send_oob(&text),
                Session::Cod1 | Session::Cod4Menu(_) => {}
            },
            Cod4RconOut::Host(to, text) => {
                let mut p = vec![0xff; 4];
                p.extend_from_slice(&text);
                sock.send(to, &p);
            }
        }
        Vec::new()
    }

    /// A CoD2 session's OOB `print`s (rcon's answers) since the last call;
    /// CoD4's reach the console through its frame's lines.
    pub(crate) fn take_prints(&mut self) -> Vec<String> {
        match self {
            Session::Cod2(c) => c
                .session
                .as_deref_mut()
                .map_or(Vec::new(), |s| s.take_prints()),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => Vec::new(),
        }
    }

    /// A line of vcod's own (`App::tell_player`) for the message window of
    /// a CoD2 or CoD4 game; its next frame shows it.
    pub(crate) fn notice(&mut self, text: String) {
        match self {
            Session::Cod2(c) => c.notices.push(text),
            Session::Cod4(c) => c.hud.notices.push(text),
            Session::Cod1 | Session::Cod4Menu(_) => {}
        }
    }

    /// The console lines a CoD4 session's script menus ran (`popup_leavegame`'s
    /// `disconnect`), for the client's console.
    pub(crate) fn take_menu_console(&mut self) -> Vec<String> {
        match self {
            Session::Cod4(c) => c.session.menus.take_console(),
            Session::Cod4Menu(f) => f.menus.take_console(),
            Session::Cod1 | Session::Cod2(_) => Vec::new(),
        }
    }

    /// The options a CoD4 server's menus set, onto `shell` ([`Shell::lend`]).
    pub(crate) fn lend_menu_options(&mut self, shell: &mut Shell) -> Vec<Effect> {
        match self {
            Session::Cod4(c) => c.session.menus.lend_options(shell),
            Session::Cod1 | Session::Cod2(_) | Session::Cod4Menu(_) => Vec::new(),
        }
    }

    /// Whether the player picked a `quit` in a CoD4 server's menu.
    pub(crate) fn take_refused_quit(&mut self) -> bool {
        match self {
            Session::Cod4(c) => c.session.menus.take_refused_quit(),
            Session::Cod1 | Session::Cod2(_) | Session::Cod4Menu(_) => false,
        }
    }

    /// Whether a CoD4 session's drawn script menu holds the mouse.
    pub(crate) fn cod4_menu_has_mouse(&self) -> bool {
        match self {
            Session::Cod4(c) => c.menu_has_mouse(),
            Session::Cod4Menu(f) => f.active(),
            Session::Cod1 | Session::Cod2(_) => false,
        }
    }

    pub(crate) fn menu_response(&mut self, menu: &str, response: &str) -> bool {
        match self {
            Session::Cod2(c) => c.menu_response(menu, response),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => false,
        }
    }

    pub(crate) fn apply(
        &mut self,
        effect: &Effect,
        shell: &Shell,
        start: std::time::Instant,
    ) -> bool {
        match self {
            Session::Cod4(c) => c.apply(effect, shell),
            Session::Cod2(c) => c.apply(effect, shell, start),
            Session::Cod1 | Session::Cod4Menu(_) => false,
        }
    }

    pub(crate) fn record(
        &mut self,
        dir: &std::path::Path,
        name: Option<&str>,
    ) -> Option<Result<String, String>> {
        match self {
            Session::Cod4(c) => Some(c.session.start_recording(dir, name)),
            Session::Cod2(c) => c.record(dir, name),
            Session::Cod1 | Session::Cod4Menu(_) => None,
        }
    }

    pub(crate) fn stop_record(&mut self) -> Option<String> {
        match self {
            Session::Cod4(c) => Some(c.session.stop_recording()),
            Session::Cod2(c) => c.stop_record(),
            Session::Cod1 | Session::Cod4Menu(_) => None,
        }
    }

    pub(crate) fn shellshock(&mut self, args: Vec<String>) -> Result<(), Vec<String>> {
        match self {
            Session::Cod2(c) => c.shellshock(args),
            Session::Cod4(c) => {
                crate::play::cod4_shock::command(&mut c.session, &args);
                Ok(())
            }
            Session::Cod1 | Session::Cod4Menu(_) => Err(args),
        }
    }

    pub(crate) fn set_userinfo(&mut self, info: &vcod_common::net::Userinfo) {
        match self {
            Session::Cod2(c) => c.set_userinfo(info),
            Session::Cod4(c) => c.session.set_userinfo(info),
            Session::Cod1 | Session::Cod4Menu(_) => {}
        }
    }

    /// `mp_QuickMessage` in a CoD2 or CoD4 session; false when it took
    /// nothing.
    pub(crate) fn quick_message(
        &mut self,
        ui: &mut Ui,
        shell: &Shell,
        out: &mut Vec<UiEffect>,
    ) -> bool {
        match self {
            Session::Cod2(c) => c.quick_message(ui, shell, out),
            Session::Cod4(c) => c.session.open_quick_message(),
            Session::Cod1 | Session::Cod4Menu(_) => false,
        }
    }

    pub(crate) fn escape(&mut self, ui: &mut Ui, shell: &Shell, out: &mut Vec<UiEffect>) -> bool {
        match self {
            Session::Cod2(c) => c.escape(ui, shell, out),
            Session::Cod1 | Session::Cod4(_) | Session::Cod4Menu(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::rcon::{Cod4Rcon, RconSocket};
    use crate::play::cod2::Cod2Session;
    use std::time::{Duration, Instant};

    /// cod2-protocol.md 1.6. The answers come through `Session::take_prints`
    /// while joined, else through the rcon socket. Needs `COD2_DIR`.
    #[test]
    fn cod2_live_rcon_status_from_a_joined_client_and_from_the_host() {
        use crate::harness::run_held;
        use vcod_server::cod2::{Cod2Config, Cod2Server};
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let fs = std::rc::Rc::new(fs);
        let mut sv = Cod2Server::new(
            Cod2Config {
                map: "mp_toujane".into(),
                gametype: "dm".into(),
                hostname: "rcon".into(),
                max_clients: 4,
                gametype_script: None,
            },
            7,
            Instant::now(),
        );
        sv.exec_default_cfg(&*fs);
        sv.set_cvar("sv_pure", "0");
        // As `vcod-server`'s `--set rconPassword=x` sets it.
        sv.set_cvar(vcod_server::rcon::login_cvar_name("rconPassword"), "x");
        sv.load(Some(fs)).unwrap();
        run_held(&mut sv, rcon_client, |_, _, _| true);
    }

    /// The rcon test's client, on the test clock.
    fn rcon_client(addr: std::net::SocketAddr) {
        use crate::harness::{clk_now, clk_sleep};
        let fs = vcod_common::testing::cod2_fs().unwrap();
        let mut shell = Shell::new();
        shell.use_cod2_cvars();
        shell.apply_latched();
        shell.execute("set name admin");
        let opts = play::cod2::ConnectOpts {
            home: None,
            ..crate::cod2_front::connect_opts(&shell, &vcod_common::testing::home_of(&fs))
        };
        let s = Cod2Session::connect(&addr.to_string(), &opts, Duration::from_secs(60)).unwrap();
        let mut client = Cod2Client::new(None);
        client.session = Some(Box::new(s));
        let mut session = Session::Cod2(Box::new(client));
        let mut rcon = Cod4Rcon::default();
        let mut sock = RconSocket::default();
        let mut run = |session: &mut Session, line: &str| {
            let effects = shell.execute(line);
            let [Effect::Rcon(args)] = effects.as_slice() else {
                panic!("{line}: {effects:?}");
            };
            let mut got = session
                .login_rcon(&mut rcon, &mut sock, None, args)
                .unwrap();
            // Past the server's 500 ms between two rcons.
            let end = clk_now() + Duration::from_millis(700);
            while clk_now() < end {
                if let Session::Cod2(c) = session
                    && let Some(s) = c.session.as_deref_mut()
                {
                    s.poll(None);
                }
                got.extend(session.take_prints());
                got.extend(sock.poll());
                clk_sleep(Duration::from_millis(16));
            }
            got
        };
        let a: Vec<Vec<String>> = [
            "rcon status",
            "rcon login wrong",
            "rcon status",
            "rcon login x",
            "rcon status",
        ]
        .iter()
        .map(|l| run(&mut session, l))
        .collect();
        assert_eq!(
            a[0],
            ["You need to log in with 'rcon login <password>' before using rcon."]
        );
        assert!(a[1].is_empty(), "{:?}", a[1]);
        assert_eq!(a[2], ["Invalid password."]);
        assert!(a[3].is_empty(), "{:?}", a[3]);
        let status = a[4].join("\n");
        assert!(
            status.starts_with("map: mp_toujane\nnum score ping"),
            "{status}"
        );
        assert!(status.contains(" admin^7"), "{status}");
        // Left, the target is `rcon host`'s.
        if let Session::Cod2(c) = &mut session {
            c.session.take().unwrap().disconnect();
        }
        assert_eq!(
            run(&mut session, "rcon status"),
            [
                "Can't determine rcon target.  You can fix this by either:",
                "1) Joining the server as a player.",
                "2) Setting the host server with 'rcon host <address>'.",
            ]
        );
        assert!(run(&mut session, &format!("rcon host {addr}")).is_empty());
        let status = run(&mut session, "rcon status").join("\n");
        assert!(
            status.starts_with("map: mp_toujane\nnum score ping"),
            "{status}"
        );
    }
}
