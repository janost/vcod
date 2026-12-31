//! A CoD4 session on screen: clock, camera, entities, events, menus (`play::cod4` holds the
//! session). An entity whose xmodel no zone holds draws nothing.

use glam::{Mat3, Mat4, Quat, Vec3};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Instant;
use vcod_common::fguard::clamp;
use vcod_common::game::Game;
use vcod_common::game_dir::Home;
use vcod_common::model::Model;
use vcod_common::net::snapshot::ViewOwner;
use vcod_common::pmove::aim::angles_to_axis_msvc;
use vcod_common::pmove::angle_normalize180;
use vcod_common::turretpose::angles_quat;

use crate::camera::{FlyCamera, PITCH_MAX, PITCH_MIN};
use crate::cod2_viewmodel::ViewFrame;
use crate::cod4_audio::{self, Cod4Sounds};
use crate::cod4_fly::{LevelParts, Part, WeaponModels};
use crate::cod4_fx::{self, Cod4Effects};
use crate::cod4_hud::Cod4Hud;
use crate::cod4_loading::{Loader, MapLoaded};
use crate::cod4_vehicles::Cod4Vehicles;
use crate::cod4_viewmodel::{Cod4View, ViewPs, tag_to_world};
use crate::console;
use crate::console::shell::{Effect, Shell};
use crate::marks::{MarkBody, MarkEntity, MarkRequest};
use crate::play::cod2_shock::{BreathDvars, HoldBreath};
use crate::play::cod4::{
    BodyView, CS_AMBIENT, Cod4Session, Drawn, ET_PLAYER_CORPSE, Fired, Scene, Visual, position_at,
    weapon_list,
};
use crate::play::cod4_menus::MenuPointer;
use crate::play::cod4_players::{Cod4Players, Reach, WeaponTags};
use crate::play::cod4_predict::MirrorDvars;
use crate::play::input::{Action, AngleSpeeds, MouseMove};
use crate::play::quake::Quakes;
use crate::renderer::{DynamicModelInstance, ModelHandle, Renderer};
use crate::session::ClientFrame;
use vcod_cod4::anim::BodySource;
use vcod_cod4::pmove::weapon::wf;
use vcod_common::asset_source::AssetSource;

/// A window size, fov, aspect and HUD placement, as logged.
type LoggedScreen = (f32, f32, f32, f32, crate::hud::cod2elem::ScreenPlacement);

/// What was looked up off the level's parts and uploaded: a new level or a new renderer starts it
/// over.
#[derive(Default)]
struct Found {
    /// Each model's handle by name, `None` for one that did not upload.
    uploaded: HashMap<String, Option<ModelHandle>>,
    dynents: HashMap<u32, Option<ModelHandle>>,
    /// The impact sounds' aliases by slot.
    impact_aliases: Option<Vec<Option<String>>>,
    /// The xmodels asked for that no zone holds, each warned of.
    unknown: HashSet<String>,
}

/// What began since the round did: a map restart starts it over.
#[derive(Default)]
struct Round {
    /// The voices `playLocalSound` started, by alias, for `stopLocalSound`.
    local_voices: HashMap<String, crate::audio::voices::VoiceId>,
    /// The missiles whose `projTrailEffect` is playing (the trail flag).
    trails_made: HashSet<u32>,
}

/// What runs on from frame to frame within a level. A new gamestate starts it over, for the same map
/// too, as `CG_Init`'s memsets do (`iw3mp.exe` 0x43fad0, cod4-map-cycle.md 6.1).
#[derive(Default)]
struct LevelState {
    /// [`Cod4Session::gamestate_count`] of the level.
    gamestate: u32,
    /// `cg.oldTime`.
    old_time: Option<i32>,
    /// A change is `CG_Respawn`, which ends the quakes (0x4460b8) and starts the breath over
    /// (0x44613f).
    spawn: Option<ViewOwner>,
    quakes: Quakes,
    breath: HoldBreath,
    shock: crate::play::cod4_shock::Cod4Shock,
    /// `CG_ScanForCrosshairEntity`'s target and its times.
    crosshair: crate::cod4_crosshair::CrosshairTarget,
    names: crate::cod4_names::OverheadNames,
    /// The depth of field the sight eases from frame to frame.
    dof: crate::cod4_dof::ViewDof,
}

pub(crate) struct Cod4Client {
    pub(crate) session: Cod4Session,
    pub(crate) vehicles: Cod4Vehicles,
    /// A live session's clock starts on the first frame.
    start: Option<Instant>,
    /// The last frame's entity instances as (instance, model, entity number, origin); the bodies'
    /// come first, unnamed.
    #[cfg(test)]
    pub(crate) drawn_names: std::cell::RefCell<Vec<(u32, String, u32, Vec3)>>,
    /// A capture's clock: the frames' `dt` summed (capped at 100 ms each), so a slow frame slows
    /// the replay rather than skipping it.
    played_ms: f64,
    models: HashMap<String, Model>,
    /// [`LevelParts::parts`].
    parts: crate::cod4_fly::Parts,
    weapons: HashMap<String, WeaponModels>,
    found: Found,
    /// The camera's (pitch, yaw) as the last pump left it: the mouse's turn since then moves the
    /// cmd's view.
    cam_left: Option<(f32, f32)>,
    /// What the bodies are posed from; `None` leaves them in the bind pose.
    bodies: Option<BodySource>,
    players: Cod4Players,
    /// (models, brush models, bodies posed), for F3.
    drawn: (usize, usize, usize),
    /// The axes each entity's voices turn with ([`Self::entity_angles`]).
    drawn_angles: HashMap<u32, Vec3>,
    /// The entities the last frame drew, but for the bodies, and of each with a model its place in
    /// `Renderer::set_dynamic_models`: what the marks on them stand on.
    marked: (Vec<Drawn>, Vec<(u32, usize)>),
    time: i32,
    ended: bool,
    /// The fly keys held this frame ([`Self::set_keys`]).
    keys: FlyKeys,
    /// A capture's camera left the recorded view for the keys; a followed
    /// view takes it back.
    free: bool,
    /// The 2D layer, drawn on [`Self::render_time`].
    pub(crate) hud: Cod4Hud,
    frame_times: crate::cod4_hud::fps::FrameTimes,
    pub(crate) render_time: i32,
    /// The drawn eye and yaw, for the compass.
    view: Option<(Vec3, f32)>,
    /// The drawn eye and angles, which the own shots' client-side bullets leave from.
    aim: Option<(Vec3, Vec3)>,
    sounds: Option<Cod4Sounds>,
    effects: Option<Cod4Effects>,
    level: LevelState,
    round: Round,
    /// The view weapon, this frame's draw of it for [`Self::take_view`], the fov the frame draws
    /// at, and the drawn view's client with its gun's tags in the world.
    view_weapon: Cod4View,
    vm: Option<ViewFrame>,
    fov: Option<f32>,
    /// The last drawn view's horizontal fov (degrees) and aspect: the frustum the next frame's
    /// effects spawn against.
    drawn_fov: std::cell::Cell<Option<(f32, f32)>>,
    /// The window, fov, aspect and HUD placement last logged
    /// (`RUST_LOG=vcod::cod4_client=debug`).
    logged_screen: std::cell::Cell<Option<LoggedScreen>>,
    /// The drawn playerstate the crosshair reads.
    view_ps: Option<crate::cod4_viewmodel::ViewPs>,
    view_tags: Option<(u32, WeaponTags)>,
    /// This frame's, off the view weapon.
    pub(crate) laser: Option<crate::cod4_laser::Laser>,
    /// Each drawn mounted gun's `tag_flash` in the world this frame.
    turret_tags: HashMap<u32, WeaponTags>,
    /// Each drawn mounted gun's anim tree and the render time it last stepped at.
    gun_trees: HashMap<u32, vcod_cod4::gunner_place::GunTree>,
    gun_trees_ms: Option<i32>,
    /// The bodies' tags and `turret_tags` together: where the others' shots flash and leave from.
    weapon_tags: HashMap<u32, WeaponTags>,
    /// [`Cod4Session::restarts`] as [`Self::map_restart`] last saw it.
    restarts: u32,
    /// The zones' script menus went to the session.
    menus_loaded: bool,
    /// The fog and vision set its configstrings name.
    look: crate::cod4_look::Cod4Look,
    shock_kick: [f32; 2],
    /// The drawn view's roll this frame, degrees.
    view_roll: f32,
    /// The frame draws in third person (`play::cod4_third_person`).
    third_person: bool,
    shock_look: crate::play::shock::ShockMouse,
    overhead: Vec<crate::cod4_names::Name>,
    signs: Vec<crate::cod2_world_hud::Signs>,
    turn: crate::play::shock::TurnCap,
    perf_drive: crate::cod4_perf_drive::PerfDrive,
    /// This frame's gun's `adsDofStart` and `adsDofEnd`.
    ads_dof: Option<[f32; 2]>,
    /// Made on the first live frame.
    voice: Option<crate::voice::VoiceChat>,
    /// A map change loading on its worker, and when it started (the loading screen's dots).
    map_load: Option<(Loader<MapLoaded>, Instant)>,
    /// Each fire event's client-side rounds, for the tests.
    #[cfg(test)]
    rounds_seen: Vec<RoundsSeen>,
}

/// Its entity, its aim, the muzzle's forward axis a gun's rounds left along, the rounds and the
/// tracers they drew.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct RoundsSeen {
    pub entity: Option<u32>,
    pub aim: Option<cod4_fx::Aim>,
    pub axis: Option<Vec3>,
    pub hits: Vec<cod4_fx::BulletHit>,
    pub tracers: usize,
}

/// Forward, back, left, right, up, down, boost.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FlyKeys(pub [bool; 7]);

impl FlyKeys {
    pub(crate) fn of(i: &crate::camera::InputState) -> FlyKeys {
        FlyKeys([i.forward, i.back, i.left, i.right, i.up, i.down, i.boost])
    }

    fn input(self) -> crate::camera::InputState {
        let [forward, back, left, right, up, down, boost] = self.0;
        crate::camera::InputState {
            forward,
            back,
            left,
            right,
            up,
            down,
            boost,
        }
    }

    fn moving(self) -> bool {
        self.0[..6].iter().any(|&k| k)
    }
}

/// The fired events' sounds; each player shot's fire sound's length holds the shooter's compass
/// ping (`CG_FireWeapon`, cod4-hud.md 15.9).
pub(crate) fn play_event_cues(
    audio: &mut crate::audio::AudioSystem,
    fs: &vcod_common::pk3::Pk3Fs,
    sounds: &mut cod4_audio::Cod4Sounds,
    hud: &mut Cod4Hud,
    fired: &[Fired],
    weapons: &[String],
    cs: &dyn Fn(u16) -> String,
    at: &cod4_audio::Placement,
) {
    for f in fired {
        let shot = shot_client(f);
        let ops = cod4_audio::place(f, sounds.cues(f, weapons, cs), at);
        for (k, op) in ops.into_iter().enumerate() {
            let id = cod4_audio::play_op(audio, fs, op);
            if let (Some(client), 0) = (shot, k) {
                let ms = id.and_then(|id| audio.voice_ms(id)).unwrap_or(0);
                hud.hold_shot(client, ms);
            }
        }
    }
}

/// `VCOD_NO_DYNENTS=1`, for a frame time A/B (cod4-client-perf.md 41); read once.
fn no_dynents() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("VCOD_NO_DYNENTS").is_ok_and(|v| v == "1"))
}

/// The client of a shot whose fire sound `CG_CompassAddWeaponPingInfo` takes the length of.
fn shot_client(f: &Fired) -> Option<usize> {
    let e = f.state.as_ref()?;
    (matches!(f.name, "EV_FIRE_WEAPON" | "EV_FIRE_WEAPON_LASTSHOT")
        && e.etype() == crate::play::cod4::ET_PLAYER)
        .then(|| e.0[vcod_cod4::es_word!(crate::play::cod4::ET_PLAYER, "clientNum")] as usize)
}

/// `vidConfig`'s aspect on a `w` x `h` window, the window's own with `window_aspect`.
pub(crate) fn screen(
    shell: &Shell,
    (w, h): (f32, f32),
    window_aspect: bool,
) -> crate::camera::Cod4Screen {
    crate::camera::Cod4Screen::of(
        shell.cvar("r_aspectRatio").unwrap_or_default(),
        w,
        h,
        shell.cvar_bool("r_fullscreen"),
        window_aspect,
    )
}

impl Cod4Client {
    pub(crate) fn new(session: Cod4Session, level: LevelParts) -> Self {
        let mut c = Self {
            session,
            vehicles: vehicles(None),
            start: None,
            #[cfg(test)]
            drawn_names: Default::default(),
            played_ms: 0.0,
            models: HashMap::new(),
            parts: HashMap::new(),
            weapons: HashMap::new(),
            found: Found::default(),
            cam_left: None,
            bodies: None,
            players: Cod4Players::default(),
            drawn: (0, 0, 0),
            drawn_angles: HashMap::new(),
            marked: Default::default(),
            time: 0,
            ended: false,
            keys: FlyKeys::default(),
            free: false,
            hud: Cod4Hud::default(),
            frame_times: Default::default(),
            render_time: 0,
            view: None,
            aim: None,
            sounds: None,
            effects: None,
            level: LevelState::default(),
            round: Round::default(),
            view_weapon: Cod4View::default(),
            vm: None,
            fov: None,
            drawn_fov: std::cell::Cell::new(None),
            logged_screen: std::cell::Cell::new(None),
            view_ps: None,
            view_tags: None,
            laser: None,
            turret_tags: HashMap::new(),
            gun_trees: HashMap::new(),
            gun_trees_ms: None,
            weapon_tags: HashMap::new(),
            restarts: 0,
            menus_loaded: false,
            look: Default::default(),
            shock_kick: [0.0, 0.0],
            view_roll: 0.0,
            third_person: false,
            shock_look: crate::play::shock::ShockMouse::NONE,
            overhead: Default::default(),
            signs: Default::default(),
            turn: Default::default(),
            perf_drive: crate::cod4_perf_drive::PerfDrive::from_env(),
            ads_dof: None,
            voice: None,
            map_load: None,
            #[cfg(test)]
            rounds_seen: Vec::new(),
        };
        c.new_map(level);
        c
    }

    /// The session is not read until [`Self::take_map_load`] hands the load over: the same packets
    /// go out once it lands.
    pub(crate) fn start_map_load(&mut self, home: &Home, map: String) {
        let l = Loader::start_map(
            home.clone(),
            map,
            self.session.gametype(),
            self.session.server_path(),
            self.session.entity_assets(),
        );
        self.map_load = Some((l, Instant::now()));
    }

    /// The map change's load, once it lands; the session runs again.
    pub(crate) fn take_map_load(&mut self) -> Option<anyhow::Result<MapLoaded>> {
        let done = self.map_load.as_mut()?.0.poll()?;
        self.map_load = None;
        Some(done)
    }

    /// The loading screen while a map change loads.
    pub(crate) fn map_load_quads(&mut self, size: (f32, f32)) -> Option<Vec<crate::hud::HudQuad>> {
        let (l, t0) = self.map_load.as_mut()?;
        Some(l.quads(Some(&self.hud), size, t0.elapsed().as_millis() as i32))
    }

    /// The new map's parts in place of the last map's; every renderer handle and the zones' menus
    /// start over.
    pub(crate) fn new_map(&mut self, level: LevelParts) {
        self.vehicles = vehicles(level.bodies.as_ref());
        (self.sounds, self.effects) = level.av.unzip();
        (self.models, self.parts) = (level.models, level.parts);
        (self.weapons, self.bodies) = (level.weapons, level.bodies);
        self.look = level.look;
        if let Some(w) = level.world {
            self.session.set_world(w);
        }
        self.players = Cod4Players::default();
        self.round = Round::default();
        self.view_weapon = Cod4View::default();
        self.turret_tags.clear();
        self.weapon_tags.clear();
        self.session.legs_movetypes = self
            .bodies
            .as_ref()
            .and_then(|b| self.players.legs_movetypes(b));
        self.menus_loaded = false;
        self.cam_left = None;
        self.view_tags = None;
        self.laser = None;
        self.reset_render();
    }

    /// Before the frame: the systeminfo's dvars, `sv_cheats` among them (`CL_SystemInfoChanged`,
    /// iw3mp.exe 0x473ab0), then the `v`s.
    pub(crate) fn take_server_dvars(&mut self, shell: &mut Shell) -> Vec<Effect> {
        let mut out = match self.session.take_systeminfo() {
            Some(si) => shell.apply_systeminfo(&si),
            None => Vec::new(),
        };
        out.extend(self.session.menus.set_server_dvars(shell));
        out
    }

    /// The fly keys held this frame, which a capture's camera flies by.
    pub(crate) fn set_keys(&mut self, keys: FlyKeys) {
        self.keys = keys;
    }

    /// Live, the cmd's keys and weapon picks, `+scores` and the lines that go to the server (an
    /// unknown command as `CL_ForwardCommandToServer` sends it); a capture takes only the board.
    pub(crate) fn apply(&mut self, effect: &Effect, shell: &Shell) -> bool {
        if let Effect::Scores(down) = effect {
            self.set_scores(*down);
            return true;
        }
        if let Effect::Rebound(key) = effect {
            self.session.menus.server_keys.players_own(key.as_deref());
            return true;
        }
        if !self.session.is_live() {
            return false;
        }
        match effect {
            Effect::Forward(line) => {
                self.session.command(line);
                true
            }
            // A key-up command goes nowhere; a `+` one is unknown.
            Effect::Unknown { word, line } if !word.starts_with(['+', '-']) => {
                self.session.command(line);
                true
            }
            Effect::OpenScriptMenu { menu, response } => {
                let gs = self.session.gamestate();
                if let Some(mr) =
                    gs.and_then(|gs| crate::play::cod4_menus::script_response(gs, menu, response))
                {
                    self.session.command(&mr);
                }
                true
            }
            Effect::MessageMode { team } => {
                self.session.input.release_all();
                self.hud.chat_field = Some(crate::hud::ChatField {
                    team: *team,
                    text: String::new(),
                });
                true
            }
            Effect::Impulse(Action::UseSlot(n)) => {
                self.session.action_slot(*n);
                true
            }
            _ => {
                let cycle_delay = shell.cvar_i32("cg_weaponCycleDelay");
                self.session.key_effect(effect, cycle_delay)
            }
        }
    }

    /// A key with the chat field open, as `CL_KeyEvent`'s chat arm; with none open the script menus
    /// take it ([`Self::menu_key`]).
    pub(crate) fn chat_key(
        &mut self,
        code: winit::keyboard::KeyCode,
        text: Option<&str>,
    ) -> Option<bool> {
        let Some(field) = &mut self.hud.chat_field else {
            return self.menu_key(code, text);
        };
        if let Some(line) = crate::chat_field_key(field, code, text, Game::Cod4) {
            if let Some(line) = line {
                let word = if field.team { "say_team" } else { "say" };
                self.session.command(&format!("{word} {line}"));
            }
            self.hud.chat_field = None;
        }
        Some(true)
    }

    /// `None`: no menus (a capture). Esc with none up opens the team menu (`g_scriptMainMenu`) and
    /// goes on, to free the mouse. Keys the menu leaves go on to the binds.
    pub(crate) fn menu_key(
        &mut self,
        code: winit::keyboard::KeyCode,
        text: Option<&str>,
    ) -> Option<bool> {
        use crate::play::cod4_menus::MenuKey;
        use winit::keyboard::KeyCode;
        if !self.session.is_live() {
            return None;
        }
        if self.session.menus.open().is_none() {
            // `CL_KeyEvent`: Esc cancels the location selector.
            if code == KeyCode::Escape && self.session.selecting_location() != 0 {
                self.session.level.selector.cancel = true;
                return Some(true);
            }
            if code == KeyCode::Escape {
                self.session.open_main_menu();
            }
            return Some(false);
        }
        // A bind row waiting for its key takes any key (`Menu_HandleKey`).
        if self.session.menus.waiting_for_key() {
            if let Some(name) = crate::console::keys::key_name(code) {
                self.session.menus.bind_key(name);
            }
            return Some(true);
        }
        if self.session.menus.editing() {
            self.session.menu_edit(code, text);
            return Some(true);
        }
        // The quick message menus pass every key but Esc and their
        // `execKey`s on to the binds.
        let bypass = self.session.menus.bypass_mouse();
        let Some(key) = MenuKey::of(code) else {
            return Some(false);
        };
        if bypass && !matches!(key, MenuKey::Escape | MenuKey::Char(_)) {
            return Some(false);
        }
        Some(self.session.menu_key(key) || key == MenuKey::Escape)
    }

    /// `MOUSE1`, `MWHEELUP`, .. over a drawn script menu: a bind row waiting for its key takes it
    /// first. False when no drawn menu holds the mouse.
    pub(crate) fn menu_button(&mut self, key: &str, size: (f32, f32)) -> bool {
        if !self.menu_has_mouse() {
            return false;
        }
        self.session.menu_button(key, size);
        true
    }

    /// The quick message menus leave the mouse on the view.
    pub(crate) fn menu_has_mouse(&self) -> bool {
        self.session.is_live()
            && !self.session.menus.bypass_mouse()
            && self
                .session
                .menus
                .open()
                .is_some_and(|o| o.layout.is_some())
    }

    /// False when no drawn menu holds the mouse.
    pub(crate) fn menu_mouse(&mut self, p: MenuPointer, size: (f32, f32)) -> bool {
        if !self.menu_has_mouse() {
            return false;
        }
        self.session.menu_mouse(p, size);
        true
    }

    /// A demo played out: `Some` with its `timedemo` line, if any.
    pub(crate) fn demo_over(&self) -> Option<Option<String>> {
        self.session.playback()?.over()
    }

    fn now_ms(&mut self, dt: f32) -> f64 {
        if !self.session.is_live() {
            self.played_ms += f64::from(dt.min(0.1)) * 1000.0;
            return self.played_ms;
        }
        // the session's clock: the wall's, or a live test's sim clock
        let now = crate::play::cod4::clock_now();
        let start = *self.start.get_or_insert(now);
        now.saturating_duration_since(start).as_secs_f64() * 1000.0
    }

    /// One frame: reads what is due, plays the events, places the camera and draws the entities.
    /// False with no snapshot yet (the camera flies).
    pub(crate) fn pump(&mut self, cx: &mut ClientFrame, cam: &mut FlyCamera) -> bool {
        use crate::frame_prof::{Stage, span};
        // The camera holds behind the loading screen (`Session::scene`).
        if self.map_load.is_some() {
            return true;
        }
        let mut prof = span(Stage::Net);
        let now = self.now_ms(cx.dt);
        if let Some(fx) = &mut self.effects {
            // cod4-effects.md 6
            fx.set_blood(cx.shell.cvar_bool("cg_blood"));
        }
        let menu_was = self.session.menus.open().is_some();
        if self.session.is_live() {
            // The mouse turns `cl.viewangles`; the camera draws the predicted view, which the pitch
            // clamp holds (cod4-client-view.md 2).
            match self.cam_left {
                // The location selector takes the mouse; the view holds.
                Some((p, y)) if self.session.selecting_location() != 0 => {
                    let turn = |a: f32, b: f32| angle_normalize180((a - b).to_degrees());
                    self.session
                        .move_selector([-turn(cam.pitch, p), turn(cam.yaw, y)]);
                    (cam.pitch, cam.yaw) = (p, y);
                }
                Some((p, y)) => {
                    let turn = |a: f32, b: f32| angle_normalize180((a - b).to_degrees());
                    self.session.turn([-turn(cam.pitch, p), turn(cam.yaw, y)]);
                }
                None => self.session.level.view = [-cam.pitch.to_degrees(), cam.yaw.to_degrees()],
            }
            let on_gun = self.own_gun().is_some();
            self.perf_drive.run(&mut self.session, on_gun, cx.dt, now);
            // a quick message menu passes the keys on to the binds
            // (`cl_bypassMouseInput`)
            let menu_talks = menu_was && !self.session.menus.bypass_mouse();
            self.session.talking = cx.console_open || menu_talks || self.hud.chat_field.is_some();
        }
        if let Some(p) = self.session.playback_mut() {
            p.clock.freeze = cx.shell.cvar_bool("cl_freezeDemo");
        }
        self.session.set_packet_rates(
            cx.shell.cvar_i32("cl_packetdup"),
            cx.shell.cvar_i32("cl_maxpackets"),
            cx.shell.cvar_bool("cl_nodelta"),
        );
        if let Err(e) = self.session.step(now) {
            self.session.fail(&e);
        }
        let gamestate = self.session.gamestate_count();
        if self.level.gamestate != gamestate {
            self.level = LevelState {
                gamestate,
                ..LevelState::default()
            };
        }
        self.map_restart(cx);
        if self.session.is_live() {
            self.voice_frame(cx);
        }
        // A spawn or the server's turn: the camera takes the new view.
        if self.session.take_view_jump() {
            cam.pitch = -self.session.level.view[0].to_radians();
            cam.yaw = self.session.level.view[1].to_radians();
        }
        if !menu_was && self.session.menus.open().is_some() && !self.session.menus.bypass_mouse() {
            self.session.input.release_all();
        }
        if self.session.menus.open().is_some() {
            self.session.menus.mirror = self.hud.mirrored_dvars(&self.session);
            let players = self.session.players();
            self.session.menus.host.refresh(cx.shell, players);
            self.session.menus.repeat_arrow(std::time::Instant::now());
            self.session.menus.game = self.hud.menu_game(&self.session, self.render_time);
            let (gametype, name, objective) = self.hud.gametype_strings(&self.session);
            let m = &mut self.session.menus;
            (m.gametype, m.gametype_name, m.objective) = (gametype, name, objective);
            if self.menu_has_mouse() {
                self.session
                    .menu_mouse(MenuPointer::Rests, cx.r.screen_size());
            }
        }
        let (team, map) = (self.session.own_team(), self.session.map_name());
        self.session.menus.team = team;
        self.session.menus.mapname = map.unwrap_or_default();
        self.load_hud(cx);
        // The scene first: its prediction fires our own events this frame (cod4-effects.md 12).
        prof.next(Stage::Scene);
        self.session.third_person = crate::play::cod4_third_person::Dvars::read(cx.shell);
        self.session.night_vision_off = cx.shell.cvar_bool("nightVisionDisableEffects");
        self.share_body_pool();
        self.session.damage_kick = self.hud.damage_kick();
        self.session.own_rules = crate::play::cod4_predict::OwnRules::read(cx.shell);
        let scene = self.session.scene();
        let Some(scene) = scene else {
            prof.next(Stage::Events);
            self.events(cx);
            self.look_frame(cx, false);
            self.cam_left = Some((cam.pitch, cam.yaw));
            return false;
        };
        self.time = scene.server_time;
        self.render_time = scene.render_time;
        let old_time = self.level.old_time.replace(scene.render_time);
        let frametime = old_time.map_or(0, |t| scene.render_time.saturating_sub(t).max(0));
        let night = scene.view.weap_flags;
        let night = crate::cod4_look::night_vision(night, self.session.night_vision_off);
        self.look_frame(cx, night);
        // `UpdateScores`: a `score` every 2 s while the board draws.
        if let Some(snap) = self.session.client().snapshots.last()
            && self.hud.scoreboard_fade(snap, self.render_time).is_some()
            && self.hud.score_request(self.render_time)
        {
            self.session.command("score");
        }
        let mut scene = scene;
        // `CG_ScanForCrosshairEntity` sets `weapFlags` 8 and 0x10 itself each frame (0x42dbfb).
        let range = self
            .hud
            .enemy_crosshair_range(&self.session, scene.view.view_weapon());
        let fades = crate::cod4_crosshair::NameFades::read(cx.shell);
        let hit = scene.crosshair_hit.as_ref();
        let bits = self.level.crosshair.scan(
            hit,
            range,
            hit.map_or(1.0, |h| cx.fx.visibility(scene.eye, h.at, cx.time)),
            self.render_time,
            &fades,
        );
        scene.view.weap_flags = scene.view.weap_flags & !0x18 | bits;
        scene.view.name_seen = self.level.crosshair.seen();
        let snap = self.session.client().snapshots.last();
        let spawn = snap.map(|s| ViewOwner::life(scene.view.client_num as i32, s.ps.stats[4]));
        if std::mem::replace(&mut self.level.spawn, spawn) != spawn {
            self.level.quakes.reset();
            self.level.breath.reset();
        }
        let third = scene.third_person;
        self.third_person = third.is_some();
        self.view_roll = third.map_or(scene.drawn_angles.z, |_| 0.0);
        self.view = Some((third.map_or(scene.eye, |t| t.origin), scene.angles.y));
        self.view_ps = Some(scene.view);
        self.aim = Some((scene.eye, scene.drawn_angles));
        // Live, the server flies a free spectator by its cmd's moves; a capture's camera leaves the
        // recorded view once a key flies it.
        let live = self.session.is_live();
        self.free = !live && !scene.following && (self.free || self.keys.moving());
        if self.free {
            cam.update(&self.keys.input(), cx.dt);
        } else {
            // A capture's recorded view, live the predicted one, or the third-person camera. The
            // earthquakes shake it (`CG_ShakeCamera`).
            let (pos, angles) =
                third.map_or((scene.eye, scene.drawn_angles), |t| (t.origin, t.angles));
            cam.pos = pos;
            let ([p, y, _], _) = self.level.quakes.shake(self.render_time, scene.eye, false);
            // A gunner's clamp leaves the pitch in 0..360 (cod4-client-view.md 13); the camera's
            // own pitch clamp reads -180..180.
            cam.pitch = -angle_normalize180(angles.x + p).to_radians();
            cam.yaw = (angles.y + y).to_radians();
        }
        self.shellshock(cx, scene.render_time);
        prof.next(Stage::Pose);
        self.players.view_origin = cam.pos;
        self.draw(cx, &scene, cam);
        // `CG_CalcTurretViewValues` (cod4-client-view.md 13): the eye is the gun's `tag_player`. In
        // third person nothing jitters (0x4508ba).
        if !self.free
            && let Some(eye) = self.turret_eye()
        {
            self.aim = Some((eye, scene.angles));
            if let Some(t) = third {
                let (pos, angles) = self.session.third_person_camera(
                    eye + Vec3::Z * t.view_height,
                    scene.angles,
                    t.dead_yaw,
                    scene.view.client_num,
                );
                cam.pos = pos;
                cam.pitch = -angle_normalize180(angles.x).to_radians();
                cam.yaw = angles.y.to_radians();
                self.view = Some((pos, scene.angles.y));
            } else {
                cam.pos = eye;
                self.view = Some((eye, scene.angles.y));
                let [p, y] = self.turret_jitter();
                cam.pitch -= p.to_radians();
                cam.yaw += y.to_radians();
            }
        }
        scene.view.drawn_angles = Vec3::new(
            -cam.pitch.to_degrees(),
            cam.yaw.to_degrees(),
            scene.drawn_angles.z,
        );
        if let Some(v) = &mut self.session.level.drawn_view {
            v.drawn_angles = scene.view.drawn_angles;
        }
        prof.next(Stage::Vm);
        self.view_weapon(cx, &scene, cam);
        // The mouse's next turn is from the view drawn.
        self.cam_left = Some((cam.pitch, cam.yaw));
        // A gunner's shots flash on the gun's own `tag_flash`, as the view
        // weapon's would (the flash step with `playerUsingTurret`).
        if let Some(gun) = self.own_gun()
            && let Some(t) = self.turret_tags.get(&gun)
        {
            self.view_tags = Some((gun, *t));
        }
        self.depth_of_field(cx, &scene, cam);
        self.names_frame(cx, &scene, cam);
        // Each element's `spawnRange` tests against the drawn camera (`FX_CullElemForSpawn`,
        // cod4-effects.md 5).
        cx.fx.set_view(cam.pos);
        // With flag 0x4 it also tests the frustum, the drawn view's
        // (cod4-effects.md 18).
        if let Some((fov_x, aspect)) = self.drawn_fov.get() {
            let (fwd, right, up) = crate::camera::basis(cam.yaw, cam.pitch);
            let tan_x = (fov_x.to_radians() / 2.0).tan();
            cx.fx.set_frustum(crate::fx::sim::Frustum::new(
                cam.pos,
                (fwd, -right, up),
                tan_x,
                tan_x / aspect,
            ));
        }
        prof.next(Stage::Events);
        self.events(cx);
        self.breath_frame(cx, &scene, frametime, cam.pos);
        prof.next(Stage::Fx);
        self.effects_frame(cx, &scene);
        self.marked.0 = scene.entities;
        true
    }

    /// The marks on the frame's entities, those `requests` put there too (cod4-effects.md 21.1).
    pub(crate) fn mark_entities(
        &mut self,
        fs: &vcod_common::pk3::Pk3Fs,
        requests: &[MarkRequest],
        time: f64,
        r: &mut Renderer,
    ) {
        let gone: Vec<u32> = self.session.take_gone(self.time).collect();
        let state = |n: u32| {
            let (drawn, instances) = &self.marked;
            let d = drawn.iter().find(|d| d.number == n)?;
            let body = match d.visual {
                Visual::Submodel(model) => MarkBody::Brush {
                    model,
                    pose: entity_pose(d),
                },
                _ => {
                    let name = self.model_of(d)?;
                    MarkBody::Model {
                        model: self.models.get(&name)?,
                        parts: self.parts.get(&name)?,
                        instance: instances.iter().find(|i| i.0 == n)?.1,
                    }
                }
            };
            Some(MarkEntity {
                body,
                hidden: d.part_bits,
            })
        };
        r.mark_entities(fs, requests, time, gone.into_iter(), &state);
    }

    /// The level's first-use builds behind the loading screen (cod4-client-perf.md 17); a second
    /// call does nothing.
    pub(crate) fn prewarm(&mut self, cx: &mut ClientFrame) {
        let mut laps = vcod_common::laps::Laps::new("cod4 level prewarm");
        self.load_hud(cx);
        laps.lap("hud");
        let images = self.hud.level_images(&self.session, cx.shell);
        cx.r.prewarm_hud(cx.fs, &images);
        laps.lap("hud images");
        if let Some(e) = &mut self.effects {
            take_level_effects(e, cx);
        }
        let scene = self.hud.scene_materials(&self.session);
        cx.r.prewarm_fx(cx.fs, scene.iter().map(String::as_str));
        laps.lap("fx");
        let mut names: Vec<&String> = self
            .models
            .keys()
            .filter(|n| !self.found.uploaded.contains_key(*n))
            .collect();
        names.sort();
        let models: Vec<&Model> = names.iter().map(|n| &self.models[*n]).collect();
        let handles = cx.r.upload_dynamic_models(cx.fs, &models);
        for (m, h) in models.iter().zip(&handles) {
            if h.is_none() {
                log::warn!("cod4: {} did not upload", m.name);
            }
        }
        let names: Vec<String> = names.into_iter().cloned().collect();
        self.found.uploaded.extend(names.into_iter().zip(handles));
        laps.lap("models");
        laps.finish();
    }

    /// The HUD zones [`crate::cod4_fly::load_with_hud`] read beside the map: the prewarm's
    /// `load_hud` then reads none.
    pub(crate) fn install_hud(&mut self, z: crate::cod4_hud::LevelZones) {
        if self.hud.install_level(z) {
            self.menus_loaded = false;
        }
    }

    /// Loaded again when the map or its `fs_game` changes; the menus' defs, strings and lists go to
    /// the session.
    fn load_hud(&mut self, cx: &ClientFrame) {
        let Some(map) = self.session.map_name() else {
            return;
        };
        let reloaded = self
            .hud
            .load_under(cx.home, &map, &self.session.server_path());
        if reloaded || !self.menus_loaded {
            self.menus_loaded = self.session.menus.install(&self.hud, |_| {});
        }
    }

    /// `CG_MapRestart` (iw3mp.exe 0x44b350, cod4-world.md 13.7): the effects, the marks and every
    /// sound of the round end. The ambient, the loops and the createfx effects start again.
    fn map_restart(&mut self, cx: &mut ClientFrame) {
        if self.restarts == self.session.restarts {
            return;
        }
        self.restarts = self.session.restarts;
        self.players.restart_ragdolls();
        self.round = Round::default();
        if let Some(e) = &mut self.effects {
            e.restart();
        }
        cx.fx.clear();
        cx.r.clear_marks();
        cx.audio.stop_all();
    }

    fn voice_frame(&mut self, cx: &mut ClientFrame) {
        use crate::voice::may_send;
        let (sv_voice, quality) = self.session.voice_settings();
        let cl_voice = cx.shell.cvar_bool("cl_voice");
        let rate = cx.shell.cvar_i32("rate");
        let active = self.session.client().snapshots.last().is_some();
        let held = self.session.input.held(crate::play::input::Action::Talk);
        self.session.voice.enabled = cl_voice;
        let why = crate::voice::step(
            &mut self.voice,
            vcod_cod4::net::voice::SAMPLE_RATE,
            &mut self.session.voice,
            may_send(held, active, sv_voice, cl_voice, rate),
            quality,
            cx.shell,
            cx.audio,
            cx.home,
        );
        self.hud.notices.extend(why.map(str::to_string));
    }

    /// At the render time `now`: the screen to the renderer, the mix to the audio, the kick and
    /// mouse caps kept for the draw and the mouse.
    fn shellshock(&mut self, cx: &mut ClientFrame, now: i32) {
        let (parms, start, duration) = crate::play::cod4_shock::of_session(&self.session);
        let f = self.level.shock.frame(parms.as_ref(), start, duration, now);
        cx.r.set_cod4_shock(Some(f.screen));
        cx.audio.set_cod4_shellshock(cx.fs, &f.sound);
        self.shock_kick = f.kick;
        self.shock_look = f.look;
        self.turn
            .set(cx.dt * 1000.0, [f.look.max_pitch, f.look.max_yaw]);
    }

    /// The view weapon's 0x455700 (cod4-sound.md 4), which runs whether or not the gun draws.
    fn breath_frame(&mut self, cx: &mut ClientFrame, scene: &Scene, frametime: i32, pos: Vec3) {
        let gun = !self.free && scene.third_person.is_none() && scene.view.draws_gun();
        let mirror = self.session.mirror.as_ref();
        let frame = mirror.filter(|_| gun && scene.view.view_weapon() != 0).map(
            |MirrorDvars { rules: r, .. }| {
                let dvars = BreathDvars {
                    hold_s: r.breath_hold_time,
                    snd_lerp: r.breath_snd_lerp,
                    snd_delay_s: r.breath_snd_delay,
                };
                let record = self.session.world().and_then(|w| w.shock("hold_breath"));
                let volumes = record.map(crate::play::cod4_shock::channel_volumes);
                let held = scene.view.weap_flags & wf::HOLDING_BREATH != 0;
                self.level.breath.step(dvars, held, frametime, volumes)
            },
        );
        self.level.breath.play(cx.audio, cx.fs, frame.as_ref(), pos);
    }

    /// The mouse's turn in degrees under the shellshock's caps (`CL_CapTurnRate`), its move counts
    /// queued for the next cmd.
    pub(crate) fn mouse_move(&mut self, m: MouseMove) -> [f32; 2] {
        self.turn.turn(self.session.mouse_move(m))
    }

    /// `[pitch, yaw]` degrees of the turn keys, whose speeds the shellshock's caps hold too
    /// (`CL_AdjustAngles`, `iw3mp.exe` 0x463048..0x463104).
    pub(crate) fn turn_keys(&self, frame_ms: i32, speeds: AngleSpeeds) -> [f32; 2] {
        let cap = |v: f32, max: f32| if max > 0.0 { v.min(max) } else { v };
        let speeds = AngleSpeeds {
            yaw: cap(speeds.yaw, self.shock_look.max_yaw),
            pitch: cap(speeds.pitch, self.shock_look.max_pitch),
            ..speeds
        };
        self.session.turn_keys(frame_ms, speeds)
    }

    /// The mouse's scale: `cg.zoomSensitivity`, the fov's half tangent over 65 degrees' (0x450573),
    /// times the shellshock's (0x42f7f0).
    pub(crate) fn look_zoom(&self) -> f32 {
        let half_tan = |fov: f32| (fov.to_radians() / 2.0).tan();
        let zoom = |fov| half_tan(fov) / half_tan(crate::cod4_viewmodel::CG_FOV);
        self.fov.map_or(1.0, zoom) * self.shock_look.sensitivity
    }

    fn events(&mut self, cx: &mut ClientFrame) {
        let fired = self.session.take_fired();
        let at = self
            .session
            .client()
            .snapshots
            .last()
            .map_or(0, |s| s.server_time.raw());
        let at = at.max(self.render_time);
        let size = cx.r.screen_size();
        self.hud.read_cvars(cx.shell);
        self.frame_times.push(Instant::now());
        self.hud.update(&mut self.session, &fired, at, size);
        // `playLocalSound`'s `s`: the leader dialog, the announcer.
        for (alias, start) in self.hud.take_local_sounds() {
            if start {
                if let Some(id) = cx.audio.play_local(cx.fs, &alias) {
                    self.round.local_voices.insert(alias, id);
                }
            } else if let Some(id) = self.round.local_voices.remove(&alias) {
                cx.audio.stop_voice(id);
            }
        }
        for m in self.hud.take_mix_commands() {
            let volumes = |i| crate::play::cod4_shock::script_volumes(&self.session, i);
            cx.audio.mix_command(cx.fs, m, volumes);
        }
        // The script menus' `play` (cod4-hud.md 20).
        for alias in self.session.menus.take_sounds() {
            cx.audio.play_local(cx.fs, &alias);
        }
        // Retail prints an event only under `cg_debugEvents`; a held sprint
        // raises two a cmd (cod4-pmove.md 8).
        for f in &fired {
            match f.entity {
                Some(n) => log::debug!("cod4 event {} (entity {n})", f.name),
                None => log::debug!("cod4 event {}", f.name),
            }
        }
        self.sound_and_fx(cx, &fired);
        for line in self.session.take_lines() {
            console::log::print(&line);
        }
        if self.session.finished() && !self.ended {
            self.ended = true;
            console::log::print("cod4: the capture played out");
        }
    }

    /// Configstring 9's fog faded to when it changes, 824's vision set blended, 825's while `night`
    /// (cod4-world.md 11).
    fn look_frame(&mut self, cx: &mut ClientFrame, night: bool) {
        let menus = self.session.menus.blur_world();
        cx.r.set_world_blur(crate::renderer::world_blur(menus, cx.shell));
        if self.session.gamestate().is_some() {
            let cs = |n: u16| self.session.configstring(n);
            if let Some(fog) = self.look.configstrings(cs, self.render_time) {
                cx.r.set_fog_now(fog);
            }
        }
        let tweaks = crate::cod4_look::Tweaks::read(cx.shell);
        let look = self.look.at(self.render_time, night, tweaks);
        cx.r.set_level_look(Some(look));
    }

    /// What runs on from frame to frame (cod4-effects.md 11): the bolted tags' poses, the createfx
    /// ambience, the `ET_FX` / `ET_LOOP_FX` entities and the looping elements' spawns.
    fn effects_frame(&mut self, cx: &mut ClientFrame, scene: &Scene) {
        // The bodies an effect rides, held ones and the first-person view's own posed for it.
        let mut ridden = cx.fx.tag_bolts();
        ridden.extend(self.effects.iter().flat_map(|e| e.looper_bolts()));
        self.finish_bodies(ridden.iter().map(|b| b.entity));
        let own = self.session.viewed_client();
        if ridden.iter().any(|b| Some(b.entity) == own) {
            self.place_own_body();
        }
        let on_bodies = ridden
            .iter()
            .filter_map(|&b| Some((b, self.players.bolt_pose(b)?)))
            .collect();
        let (Some(e), Some(gs)) = (&mut self.effects, self.session.gamestate()) else {
            return;
        };
        let now = cx.time;
        e.set_tags(cx.fx, &self.weapon_tags, self.view_tags.as_ref());
        // The helicopters' smoke and wash, then every model tag an effect
        // rides.
        let clip = self.session.world().map(|w| w.clip.clone());
        let heli = self
            .vehicles
            .heli_fx((now * 1000.0).round() as i32, clip.as_deref());
        e.add_tags(cx.fx, &self.vehicles.tags());
        e.add_tags(cx.fx, &on_bodies);
        for (name, at, bolt) in heli {
            if let Some(p) = e.play_named(name, at, bolt) {
                let sounds = e.start(cx.fx, cx.fs, &p, now, None);
                cx.audio.play_fx(cx.fs, sounds);
            }
        }
        // `CG_Missile`: a drawn missile's `projTrailEffect` on its
        // `tag_fx`, once an entity (the trail flag; cod4-effects.md 16).
        self.round
            .trails_made
            .retain(|n| scene.entities.iter().any(|d| d.number == *n));
        for d in &scene.entities {
            let Visual::Model(name) = &d.visual else {
                continue;
            };
            let Some(("projectile", w)) = name.split_once(':') else {
                continue;
            };
            let Some(trail) = e
                .weapons
                .get(w)
                .and_then(|a| a.effects.get("projTrailEffect"))
            else {
                continue;
            };
            let Some((b, pose)) = self.vehicles.bolt(d.number, "tag_fx") else {
                continue;
            };
            if !self.round.trails_made.insert(d.number) {
                continue;
            }
            let trail = trail.clone();
            e.add_tags(cx.fx, &HashMap::from([(b, pose)]));
            let at = crate::fx::sim::SpawnAt::Oriented {
                pos: pose.origin,
                axis: pose.axis,
            };
            if let Some(p) = e.play_named(&trail, at, Some(b)) {
                let sounds = e.start(cx.fx, cx.fs, &p, now, None);
                cx.audio.play_fx(cx.fs, sounds);
            }
        }
        let mut sounds = e.start_ambience(cx.fx, cx.fs, (scene.render_time, now));
        if let Some(snap) = self.session.client().snapshots.last() {
            let cs = |n: u16| gs.text(n);
            sounds.extend(e.smoke_grenades(cx.fx, cx.fs, snap, (scene.render_time, now)));
            sounds.extend(e.entity_fx(
                cx.fx,
                cx.fs,
                &snap.entities,
                &cs,
                (scene.render_time, now),
                scene.eye,
            ));
        }
        sounds.extend(e.run_loops(cx.fx, cx.fs, now));
        cx.audio.play_fx(cx.fs, sounds);
        // The entities' and the map's looping sounds.
        if self.sounds.is_some() {
            let cs = |n: u16| gs.text(n);
            let ents = self
                .session
                .client()
                .snapshots
                .last()
                .map_or(&[][..], |s| &s.entities[..]);
            // As the audio's step moves them ([`Self::entity_positions`]).
            let drawn: HashMap<u32, Vec3> = self.vehicles.origins().collect();
            let clip = self.session.world().map(|w| w.clip.clone());
            let bounds = |i: usize| {
                let m = clip.as_ref()?.submodels.get(i)?;
                Some((m.mins, m.maxs))
            };
            let pos_of = |s: &vcod_cod4::net::delta::EntityState| {
                let at = drawn.get(&s.number()).copied();
                let at = at.unwrap_or_else(|| position_at(s, scene.render_time));
                cod4_audio::loop_origin(s, at, &bounds)
            };
            let loops = cod4_audio::loop_sounds(ents, &cs, &e.client_sounds, &pos_of);
            cx.audio.set_loop_aliases(cx.fs, &loops);
        }
        // What nothing refreshed this frame, as `SND_UpdateLoopingSounds`.
        cx.audio.reap_loops();
    }

    /// A camera flown off the recorded view draws no view weapon and keeps the fly fov.
    fn view_weapon(&mut self, cx: &mut ClientFrame, scene: &Scene, cam: &mut FlyCamera) {
        self.vm = None;
        self.view_tags = None;
        self.laser = None;
        self.ads_dof = None;
        if self.free {
            self.view_weapon.clear();
            self.fov = None;
            return;
        }
        let list = self
            .session
            .gamestate()
            .map(weapon_list)
            .unwrap_or_default();
        self.view_weapon.fov = crate::cod4_viewmodel::FovDvars::read(cx.shell);
        self.view_weapon.own_rules = self.session.own_rules;
        let out = self.view_weapon.frame(
            &scene.view,
            &list,
            scene.hands.as_deref(),
            &self.weapons,
            &self.models,
            scene.render_time,
        );
        self.fov = Some(out.fov);
        if let Some(v) = &mut self.view_ps {
            v.gun_dir = match self.shock_kick {
                [0.0, 0.0] => out.gun_dir,
                kick => {
                    let dir = Vec3::from(out.gun_dir.unwrap_or([1.0, 0.0, 0.0]));
                    Some((crate::play::shock::unkicked(kick) * dir).to_array())
                }
            };
        }
        // `CG_AddViewWeapon` draws nothing in third person (0x45704e): the
        // own shots flash and leave from the body's gun.
        if scene.third_person.is_some() {
            self.view_weapon.undrawn(out);
            return;
        }
        let axes = self.turn_to_camera(&scene.view, out.camera, cam);
        // `CG_PlayClientSoundAliasByName`: the clip's mapped notetracks.
        for alias in &out.sounds {
            cx.audio.play_local(cx.fs, alias);
        }
        // A scope's overlay hides the gun but not its tags
        // (cod4-client-view.md 4.6).
        let posed = out.frame.is_some() || out.tags.flash.is_some();
        if posed {
            let basis = (axes.x_axis, -axes.y_axis, axes.z_axis);
            let world = |t: Option<(Vec3, Quat)>| t.map(|t| tag_to_world(t, cam.pos, basis));
            self.view_tags = Some((
                scene.view.client_num,
                WeaponTags {
                    flash: world(out.tags.flash),
                    brass: world(out.tags.brass),
                },
            ));
        }
        let Some(mut frame) = out.frame else {
            return;
        };
        frame.draw.light_origin = scene.light_eye;
        if cx.shell.cvar_bool("cg_laserForceOn")
            && let Some(tag) = out.laser
            && let Some(w) = self.session.world()
        {
            let basis = (axes.x_axis, -axes.y_axis, axes.z_axis);
            let world = cod4_fx::ShotWorld {
                clip: &w.clip,
                solids: &self.session.level.shot_solids,
            };
            self.laser = Some(crate::cod4_laser::Laser::new(
                tag_to_world(tag, cam.pos, basis),
                cam.pos,
                world,
                scene.view.client_num,
                cx.shell.cvar_bool("cg_laserLight"),
            ));
        }
        self.ads_dof = crate::play::cod4::weapon_name(&list, scene.view.view_weapon())
            .and_then(|w| self.weapons.get(w)?.view.as_ref())
            .map(|d| d.numbers.ads_dof);
        self.vm = Some(frame);
    }

    /// 0x4509ad: the view model's `tag_camera` is the view (cod4-client-view.md 17.1). Returns its
    /// forward, left and up.
    fn turn_to_camera(&mut self, ps: &ViewPs, camera: Mat4, cam: &mut FlyCamera) -> Mat3 {
        let mut angles = ps.drawn_angles.to_array();
        if camera != Mat4::IDENTITY {
            crate::play::view::ride_camera(&mut cam.pos, &mut angles, camera);
            let [pitch, yaw, roll] = angles;
            cam.pitch = clamp(-pitch.to_radians(), PITCH_MIN, PITCH_MAX);
            cam.yaw = yaw.to_radians();
            self.view_roll = roll;
            // The compass turns by the refdef's yaw (0x4283c2).
            if let Some((_, y)) = &mut self.view {
                *y = yaw;
            }
        }
        let [f, l, u] = angles_to_axis_msvc(angles).map(Vec3::from);
        Mat3::from_cols(f, l, u)
    }

    /// `CG_UpdateSceneDepthOfField` (cod4-client-view.md 12): the scripted `dof*` fields, else the
    /// sight's. The sight's targets reach as far as the view's forward trace.
    fn depth_of_field(&mut self, cx: &mut ClientFrame, scene: &Scene, cam: &FlyCamera) {
        // `CG_UpdateAdsDof`'s trace mask
        const MASK: u32 = 0x0080_6c31;
        let (fwd, _, _) = crate::camera::basis(cam.yaw, cam.pitch);
        let end = cam.pos + fwd * 8192.0;
        let trace = self.session.world().map_or(8192.0, |w| {
            8192.0
                * w.clip
                    .trace(cam.pos, end, Vec3::ZERO, Vec3::ZERO, MASK)
                    .fraction
        });
        let dof = self.level.dof.frame(
            &scene.view,
            &scene.dof,
            self.ads_dof,
            trace,
            scene.render_time,
        );
        cx.r.set_cod4_dof(dof);
    }

    /// A view is drawn and no map loads.
    pub(crate) fn in_game(&self) -> bool {
        self.view.is_some() && self.map_load.is_none()
    }

    /// The drawn playerstate's view fields, last pump's.
    #[cfg(test)]
    pub(crate) fn view_ps(&self) -> Option<&crate::cod4_viewmodel::ViewPs> {
        self.view_ps.as_ref()
    }

    /// This frame's view weapon, once.
    pub(crate) fn take_view(&mut self) -> Option<ViewFrame> {
        self.vm.take()
    }

    /// 1.7's fov for a recorded view (`CG_GetViewFov`), `fly_fov` for a flown camera; the view
    /// weapon draws at the world's fov (cod4-client-view.md 4).
    pub(crate) fn draw_view(
        &self,
        fs: &vcod_common::pk3::Pk3Fs,
        r: &mut Renderer,
        cam: &FlyCamera,
        vm: Option<ViewFrame>,
        (fly_fov, aspect, _): (f32, f32, bool),
    ) -> crate::session::DrawView {
        // `CG_UpdateFov` (iw3mp.exe 0x450510) is Hor+ whatever
        // `vc_widescreen` says: the fov is a 4:3 view's width.
        let fov = self
            .fov
            .map_or(fly_fov, |f| crate::camera::view_fov_x(f, aspect, true));
        {
            let (w, h) = r.screen_size();
            let sp = crate::hud::cod2elem::ScreenPlacement::cod4(w, h);
            let seen: LoggedScreen = (w, h, fov, aspect, sp);
            if self.logged_screen.get() != Some(seen) {
                self.logged_screen.set(Some(seen));
                log::debug!(
                    "cod4 view: window {w}x{h} aspect {aspect:.4} fov_x {fov:.3} fov_y {:.3}; \
                     hud 4:3 column x {:.1}..{:.1}, left {:.1} right {:.1}",
                    crate::camera::fov_y(fov, aspect),
                    sp.axis(0, 0.0, 0.0, 0).0,
                    sp.axis(0, 640.0, 0.0, 0).0,
                    sp.axis(0, 0.0, 0.0, 1).0,
                    sp.axis(0, 0.0, 0.0, 3).0,
                );
            }
        }
        self.drawn_fov.set(Some((fov, aspect)));
        let vm = vm.map(|v| {
            if let Some(m) = &v.models {
                r.set_viewmodel(fs, m);
            }
            crate::renderer::VmDraw {
                fov_x: fov,
                transform: crate::play::shock::unkicked_gun(self.shock_kick) * v.draw.transform,
                ..v.draw
            }
        });
        // The shellshock's kick turns the drawn view only
        // (`CG_PerturbCamera`).
        let roll = if self.free { 0.0 } else { self.view_roll };
        let (pitch, yaw, roll) = if self.shock_kick == [0.0, 0.0] {
            (cam.pitch, cam.yaw, roll.to_radians())
        } else {
            let [p, y, r] = crate::play::shock::kicked_angles(
                [-cam.pitch.to_degrees(), cam.yaw.to_degrees(), roll],
                self.shock_kick,
            );
            (-p.to_radians(), y.to_radians(), r.to_radians())
        };
        crate::session::DrawView {
            yaw,
            pitch,
            roll,
            fov,
            vm,
        }
    }

    /// The first call hands the zones' tables to the audio and fx systems.
    fn sound_and_fx(&mut self, cx: &mut ClientFrame, fired: &[Fired]) {
        self.share_body_pool();
        // A shot's shooter, or a bullet hit's, flashes and traces from his
        // tags.
        self.finish_bodies(fired.iter().flat_map(|f| {
            let other = f
                .state
                .as_ref()
                .map(|e| e.0[vcod_cod4::es_word!(crate::play::cod4::ET_EVENTS, "otherEntityNum")]);
            [f.entity, other].into_iter().flatten()
        }));
        if (fired.iter()).any(|f| f.entity.is_none() && f.name == "EV_PLAY_FX_ON_TAG") {
            self.place_own_body();
        }
        // Out of the session while its gamestate is read.
        let mut dynents = self.session.dynents.take();
        let mut physics = std::mem::take(&mut self.session.physics);
        let tags = std::mem::take(&mut self.weapon_tags);
        self.sound_and_fx_with(cx, fired, &mut dynents, &mut physics, &tags);
        self.play_fx_bodies(cx.fx, &mut physics);
        if let Some(w) = self.session.world() {
            physics.run_loops(&w.parts, self.render_time);
        }
        self.play_impacts(cx, &mut dynents, &mut physics);
        self.session.dynents = dynents;
        self.session.physics = physics;
        self.weapon_tags = tags;
    }

    /// The effects with physics model elements played since the last call become world 1 bodies at
    /// the drawn time, off the CRT's one `rand()` stream.
    fn play_fx_bodies(
        &mut self,
        fx: &mut crate::fx::sim::FxSystem,
        physics: &mut crate::play::cod4_physics::Cod4Physics,
    ) {
        let plays = fx.take_phys_plays();
        let Some(w) = self.session.world().cloned() else {
            return;
        };
        for p in plays {
            let key = p.path.strip_suffix("#oneshot").unwrap_or(&p.path);
            let Some(effect) = w.fx_phys.get(key) else {
                continue;
            };
            let (pos, axis) = p.at.frame();
            let frame = vcod_cod4::fx_phys::EffectFrame::of_axis(pos.into(), &axis.map(Into::into));
            let rand = &mut self.session.crt_rand;
            physics.play_fx(&w.parts, effect, &frame, self.render_time, rand);
        }
    }

    /// Runs after `FxSystem::spawn_chained`: a chained effect's bodies are made in this frame, as
    /// `FX_SpawnEffect` makes them inside the element update that raised them (0x4a3f7d, 0x4a4694,
    /// 0x4a36e9; cod4-effects.md 9.1.1.1).
    pub(crate) fn play_chained_fx_bodies(&mut self, fx: &mut crate::fx::sim::FxSystem) {
        let mut physics = std::mem::take(&mut self.session.physics);
        self.play_fx_bodies(fx, &mut physics);
        self.session.physics = physics;
    }

    /// Each world's bodies count against the others' share of the one pool of 512 (0x5b6aa0):
    /// worlds 0 and 1 the session's, 2 the corpses'.
    fn share_body_pool(&mut self) {
        let w0 = self.session.dynents.as_ref().map_or(0, |d| d.pw.bodies());
        let w1 = self.session.physics.pw.bodies();
        let w2 = self.players.ragdoll_bodies();
        if let Some(d) = &mut self.session.dynents {
            d.pw.others = w1 + w2;
        }
        self.session.physics.pw.others = w0 + w2;
        self.players.set_ragdoll_others(w0 + w1);
    }

    /// The impact sounds worlds 1 and 0 played, in retail's stepping order (0x5fa373, then
    /// 0x5fa38d), at most [`IMPACT_QUEUE`] a frame.
    fn play_impacts(
        &mut self,
        cx: &mut ClientFrame,
        dynents: &mut Option<vcod_cod4::dynent::DynEnts>,
        physics: &mut crate::play::cod4_physics::Cod4Physics,
    ) {
        let mut impacts = std::mem::take(&mut physics.pw.impacts);
        if let Some(d) = dynents {
            impacts.append(&mut d.pw.impacts);
        }
        if impacts.is_empty() || self.sounds.is_none() {
            return;
        }
        let Some(w) = self.session.world() else {
            return;
        };
        let aliases = self.found.impact_aliases.get_or_insert_with(|| {
            vcod_cod4::ode::obj::impact_aliases(&w.impact_prefixes, |n| cx.audio.has_alias(n))
        });
        for i in impacts.iter().take(IMPACT_QUEUE) {
            if let Some(Some(alias)) = aliases.get(i.slot) {
                let pos = glam::Vec3::from(i.pos);
                cx.audio.play(cx.fs, cod4_audio::impact_cue(alias, pos));
            }
        }
    }

    fn sound_and_fx_with(
        &mut self,
        cx: &mut ClientFrame,
        fired: &[Fired],
        dynents: &mut Option<vcod_cod4::dynent::DynEnts>,
        physics: &mut crate::play::cod4_physics::Cod4Physics,
        tags: &HashMap<u32, WeaponTags>,
    ) {
        let Some(gs) = self.session.gamestate() else {
            return;
        };
        let weapons = weapon_list(gs);
        let cs = |n: u16| gs.text(n);
        if let Some(s) = &mut self.sounds {
            if let Some(t) = s.take_table() {
                cx.audio.set_cod4_aliases(t);
            }
            cx.audio
                .ambient_configstring(cx.fs, &gs.text(CS_AMBIENT), self.render_time);
            let view_flash = self.view_tags.as_ref().and_then(|(_, t)| t.flash);
            let flash = |e: Option<u32>| match e {
                None => view_flash.map(|f| f.0),
                Some(n) => tags.get(&n).and_then(|t| t.flash).map(|f| f.0),
            };
            let at = cod4_audio::Placement {
                own: self.session.viewed_client(),
                flash: &flash,
            };
            play_event_cues(cx.audio, cx.fs, s, &mut self.hud, fired, &weapons, &cs, &at);
        }
        // The blasts' pushes on the running and sleeping ragdolls.
        let mut done = crate::play::cod4_dynents::Done::default();
        if let Some(s) = &self.sounds {
            for f in fired {
                if let Some(e) = crate::play::cod4_players::explosion_of(f, &weapons, &s.weapons) {
                    self.players.explode(&e);
                }
            }
        }
        // The client-side bullets of the other players' shots.
        let own = self.aim.map(|(eye, angles)| cod4_fx::OwnView {
            client: self.view_tags.as_ref().map(|(c, _)| *c).or_else(|| {
                self.view_ps
                    .filter(|_| self.third_person)
                    .map(|v| v.client_num)
            }),
            eye,
            angles,
            flash: self
                .view_tags
                .as_ref()
                .and_then(|(_, t)| t.flash)
                .map(|f| f.0),
            third_person: self.third_person,
        });
        let client_side =
            cod4_fx::client_side_bullets(gs.systeminfo("sv_clientSideBullets").as_deref());
        let (hits, server) = match (self.session.world(), &self.sounds) {
            (Some(w), Some(s)) => cod4_fx::frame_rounds(
                fired,
                &weapons,
                &s.weapons,
                tags,
                own.as_ref(),
                cod4_fx::ShotWorld {
                    clip: &w.clip,
                    solids: &self.session.level.shot_solids,
                },
                client_side,
                self.session
                    .client()
                    .snapshots
                    .last()
                    .map_or(&[][..], |sn| &sn.entities),
            ),
            _ => (vec![Vec::new(); fired.len()], vec![None; fired.len()]),
        };
        // The blasts, swings, jitters and the rounds' legs on the map's
        // dynamic entities.
        if let (Some(d), Some(w)) = (dynents.as_mut(), self.session.world()) {
            let rounds: Vec<_> = hits
                .iter()
                .zip(&server)
                .map(|(h, r)| {
                    h.iter()
                        .flat_map(|h| h.dyn_legs.into_iter().flatten())
                        .chain(r.and_then(|r| r.leg))
                        .collect()
                })
                .collect();
            done = crate::play::cod4_dynents::on_fired(
                d,
                w,
                fired,
                &weapons,
                &rounds,
                own.as_ref(),
                self.session.own_rules.melee_range,
                self.render_time,
            );
        }
        // A round's first contact on a flying launched part pushes it, and
        // plays the impact there once more (0x48df10's 0x48dd00).
        let bullet_force = dynents
            .as_ref()
            .filter(|d| d.dvars.active)
            .map(|d| (d.dvars.bullet_force, d.msec_step()));
        let mut parts_struck = Vec::new();
        for (i, hit) in hits.iter().enumerate() {
            for h in hit {
                let (Some(n), Some((force, msec0))) = (h.entity, bullet_force) else {
                    continue;
                };
                let dir = (h.end - h.start).normalize_or_zero();
                if physics.shoot(n, h.end, dir, force, msec0) {
                    parts_struck.push((i, *h));
                }
            }
        }
        // A server round's leg on one under `sv_clientSideBullets` 0
        // (0x48e060).
        if let (Some(w), Some((force, msec0))) = (self.session.world(), bullet_force) {
            let world = cod4_fx::ShotWorld {
                clip: &w.clip,
                solids: &self.session.level.shot_solids,
            };
            for (i, r) in server.iter().enumerate() {
                let Some((n, h)) = r.and_then(|r| cod4_fx::server_round_entity(world, &r)) else {
                    continue;
                };
                let dir = (h.end - h.start).normalize_or_zero();
                if physics.shoot(n, h.end, dir, force, msec0) {
                    parts_struck.push((i, h));
                }
            }
        }
        // A struck one's impact plays as the world's would there.
        let dyn_hits: Vec<(usize, cod4_fx::BulletHit)> = done
            .struck
            .iter()
            .map(|(i, s)| {
                let hit = cod4_fx::BulletHit {
                    start: s.at,
                    muzzle: s.at,
                    end: s.at,
                    normal: s.normal,
                    surf: s.surface_flags >> 20 & 0x1f,
                    hit: true,
                    own: false,
                    body: None,
                    pierced: [None; cod4_fx::PIERCE_MAX],
                    entity: None,
                    dyn_legs: [None; cod4_fx::DYN_LEGS],
                };
                (*i, hit)
            })
            .chain(parts_struck.into_iter().map(|(i, h)| {
                let hit = cod4_fx::BulletHit {
                    start: h.end,
                    muzzle: h.end,
                    pierced: [None; cod4_fx::PIERCE_MAX],
                    dyn_legs: [None; cod4_fx::DYN_LEGS],
                    own: false,
                    ..h
                };
                (i, hit)
            }))
            .collect();
        if let Some(s) = &mut self.sounds {
            let eye = self.view.map(|(eye, _)| eye);
            for (i, hit) in &dyn_hits {
                for c in s.bullet_cues(&fired[*i], &weapons, hit, eye) {
                    cx.audio.play(cx.fs, c);
                }
            }
            for &at in &done.swung {
                cx.audio.play(cx.fs, cod4_audio::swing_cue(at));
            }
            for (f, hit) in fired.iter().zip(&hits) {
                for c in hit.iter().flat_map(|h| s.bullet_cues(f, &weapons, h, eye)) {
                    cx.audio.play(cx.fs, c);
                }
            }
            // A server round's `whizby` (0x457f40).
            for r in server.iter().flatten() {
                if let Some(c) = eye.and_then(|eye| cod4_audio::whizby_cue(r.muzzle, r.end, eye)) {
                    cx.audio.play(cx.fs, c);
                }
            }
        }
        let own_gun = self.own_gun();
        // In third person our own shots flash and eject on our body's gun,
        // as anyone's do (cod4-client-view.md 16.4).
        let own_body = self
            .view_ps
            .filter(|_| self.third_person)
            .map(|v| v.client_num);
        if let Some(e) = &mut self.effects {
            take_level_effects(e, cx);
            // As on the world (0x48dd00), and a broken one's `destroyFx` at its pose (0x48dec7).
            for (i, hit) in &dyn_hits {
                for p in e.bullet_plays(&fired[*i], &weapons, hit) {
                    let sounds = e.start(cx.fx, cx.fs, &p, cx.time, None);
                    cx.audio.play_fx(cx.fs, sounds);
                }
            }
            for b in &done.broken {
                let Some(name) = &b.fx else { continue };
                let at = crate::fx::sim::SpawnAt::Oriented {
                    pos: b.origin,
                    axis: b.axis,
                };
                if let Some(p) = e.play_named(name, at, None) {
                    let sounds = e.start(cx.fx, cx.fs, &p, cx.time, None);
                    cx.audio.play_fx(cx.fs, sounds);
                }
            }
            for f in fired {
                let body_shot;
                let f = match own_body {
                    Some(c) if f.entity.is_none() && f.name.starts_with("EV_FIRE_WEAPON") => {
                        body_shot = Fired {
                            entity: Some(c),
                            ..f.clone()
                        };
                        &body_shot
                    }
                    _ => f,
                };
                for p in e.plays(f, &weapons, &cs, tags, self.view_tags.as_ref()) {
                    let sounds = e.start(cx.fx, cx.fs, &p, cx.time, None);
                    cx.audio.play_fx(cx.fs, sounds);
                }
                // `CG_PlayFxOnTag`: the effect bolted to the entity's tag;
                // nothing when its model has no such tag.
                if f.name != "EV_PLAY_FX_ON_TAG" {
                    continue;
                }
                let tag_cs = cs(cod4_fx::CS_EFFECT_TAGS + f.parm as u16);
                let Some((id, tag)) = cod4_fx::effect_on_tag(&tag_cs) else {
                    continue;
                };
                let name = cs(cod4_fx::CS_EFFECT_NAMES + id);
                let on = f.entity.or(self.session.viewed_client()).and_then(|n| {
                    let body = || self.players.bolt(self.bodies.as_ref()?, n, tag);
                    self.vehicles.bolt(n, tag).or_else(body)
                });
                let Some((b, pose)) = on else {
                    log::debug!("cod4: {name} on {tag}: no such tag drawn");
                    continue;
                };
                e.add_tags(cx.fx, &HashMap::from([(b, pose)]));
                let at = crate::fx::sim::SpawnAt::Oriented {
                    pos: pose.origin,
                    axis: pose.axis,
                };
                if let Some(p) = e.play_named(&name, at, Some(b)) {
                    let sounds = e.start(cx.fx, cx.fs, &p, cx.time, None);
                    cx.audio.play_fx(cx.fs, sounds);
                }
            }
            for (f, hit) in fired.iter().zip(&hits) {
                // The tracer test: never for the gun we man
                // (cod4-effects.md 12.2).
                #[cfg(test)]
                let before = e.tracers;
                if f.entity.is_none() || f.entity != own_gun {
                    e.tracers(cx.fx, hit, cx.time, (cx.dt * 1000.0) as i32);
                }
                #[cfg(test)]
                if !hit.is_empty() {
                    let axis = f
                        .entity
                        .and_then(|n| tags.get(&n)?.flash)
                        .map(|(_, q)| q * Vec3::X);
                    self.rounds_seen.push(RoundsSeen {
                        entity: f.entity,
                        aim: f.aim,
                        axis,
                        hits: hit.clone(),
                        tracers: e.tracers - before,
                    });
                }
                let plays: Vec<_> = hit
                    .iter()
                    .flat_map(|h| e.bullet_plays(f, &weapons, h))
                    .collect();
                for p in plays {
                    let sounds = e.start(cx.fx, cx.fs, &p, cx.time, None);
                    cx.audio.play_fx(cx.fs, sounds);
                }
            }
            for r in server.iter().flatten() {
                let own = own.as_ref().is_some_and(|v| v.client == Some(r.shooter))
                    || own_gun == Some(r.shooter);
                e.server_tracer(cx.fx, r, own, cx.time, (cx.dt * 1000.0) as i32);
            }
        }
        for f in fired {
            if let Some(q) = cod4_fx::earthquake(f) {
                self.level.quakes.start(q, self.render_time);
            }
            // `CG_StartShakeCamera(0.05, 100, origin, 100)` near the gun (cod4-client-view.md 13).
            if f.name == "EV_FIRE_WEAPON_MG42" {
                let q = crate::play::quake::Quake {
                    start_ms: 0,
                    scale: 0.05,
                    duration_ms: 100.0,
                    radius: 100.0,
                    origin: f.origin,
                };
                self.level.quakes.start(q, self.render_time);
            }
        }
    }

    /// The names and signs, each over its posed `j_head` or its drawn origin; none while the camera
    /// flies free.
    fn names_frame(&mut self, cx: &ClientFrame, scene: &Scene, cam: &FlyCamera) {
        if self.free {
            self.overhead.clear();
            self.signs.clear();
            return;
        }
        let view = crate::cod4_names::View {
            now: self.render_time,
            eye: cam.pos,
            forward: crate::camera::basis(cam.yaw, cam.pitch).0,
            third_person: self.third_person,
            pm_type: scene.view.pm_type,
            fx: (&*cx.fx, cx.time),
        };
        // A held body poses for its head when a name asks for it.
        let players = std::cell::RefCell::new(&mut self.players);
        let src = self.bodies.as_ref();
        let head = |n: u32| {
            let mut p = players.borrow_mut();
            match src {
                Some(src) => p.head(src, n),
                None => p.heads.get(&n).copied(),
            }
        };
        let origin = |n: u32| {
            scene
                .entities
                .iter()
                .find(|d| d.number == n)
                .map(|d| d.origin)
                .unwrap_or_default()
        };
        let dv = crate::cod4_names::Dvars::read(cx.shell);
        self.overhead = crate::cod4_names::session_frame(
            &mut self.level.names,
            &self.session,
            view,
            &self.level.crosshair,
            &head,
            &origin,
            &dv,
        );
        self.signs = Cod4Hud::signs(&self.session, self.third_person, &head, &origin);
    }

    /// `eFlags` 0x300 and `viewlocked_entNum`, as `CG_mg42_PreControllers` tests them.
    fn own_gun(&self) -> Option<u32> {
        if self.free || self.view_ps?.eflags & 0x300 == 0 {
            return None;
        }
        let ps = &self.session.client().snapshots.last()?.ps;
        Some(ps.word(vcod_cod4::ps_word!("viewlocked_entNum"))).filter(|&n| n != 1023)
    }

    /// The gun's `tag_player` this frame; `None` off a gun or for a gun not drawn.
    fn turret_eye(&self) -> Option<Vec3> {
        let gun = self.own_gun()?;
        self.vehicles.tag(gun, "tag_player").map(|(_, p)| p.origin)
    }

    /// `CG_CalcTurretViewValues`' jitter (pitch, yaw), degrees, pitch drawn first; 0 unless
    /// `viewlocked` is 2.
    fn turret_jitter(&mut self) -> [f32; 2] {
        let Some(snap) = self.session.client().snapshots.last() else {
            return [0.0; 2];
        };
        if snap.ps.word(vcod_cod4::ps_word!("viewlocked")) != 2 {
            return [0.0; 2];
        }
        let Some(gun) = self.own_gun() else {
            return [0.0; 2];
        };
        let weapon = snap
            .entities
            .iter()
            .find(|e| e.number() == gun)
            .map(|e| e.0[vcod_cod4::es_word!(crate::play::cod4::ET_GENERAL, "weapon")]);
        let list = self
            .session
            .gamestate()
            .map(weapon_list)
            .unwrap_or_default();
        let Some(j) = weapon
            .and_then(|w| crate::play::cod4::weapon_name(&list, w))
            .and_then(|w| self.weapons.get(w))
            .map(|w| w.view_jitter)
        else {
            return [0.0; 2];
        };
        let mut crandom = || {
            let r = self.session.crt_rand.unit();
            2.0 * (r - 0.5)
        };
        let p = j[0] * crandom();
        let y = j[1] * crandom();
        [p, y]
    }

    /// First in the frame's instances: their indices hold while bodies and entities come and go.
    fn draw_dynents(
        &mut self,
        cx: &mut ClientFrame,
        scene: &Scene,
        out: &mut Vec<DynamicModelInstance>,
    ) {
        let Some(w) = self.session.world().cloned().filter(|_| !no_dynents()) else {
            return;
        };
        for &(i, origin, rot) in &scene.dynents {
            let handle = match self.found.dynents.get(&i) {
                Some(h) => *h,
                None => {
                    let name = &w.dynents[i as usize].model;
                    // Checked first: a model clone for an uploaded name is only dropped.
                    let h = match self.found.uploaded.get(name) {
                        Some(h) => *h,
                        None => {
                            let model = self.models.get(name).cloned();
                            self.upload(cx, name, || model)
                        }
                    };
                    self.found.dynents.insert(i, h);
                    h
                }
            };
            let Some(handle) = handle else {
                continue;
            };
            out.push(DynamicModelInstance {
                model: handle,
                transform: Mat4::from_rotation_translation(rot, origin),
                bones: None,
                light_origin: origin + Vec3::Z * 4.0,
                shader_time: None,
                lod_scale: 0.0,
                white: false,
            });
        }
    }

    fn draw(&mut self, cx: &mut ClientFrame, scene: &Scene, cam: &FlyCamera) {
        let mut instances = Vec::new();
        let mut submodels = Vec::new();
        #[cfg(test)]
        self.drawn_names.borrow_mut().clear();
        self.draw_dynents(cx, scene, &mut instances);
        let bodies = crate::frame_prof::span(crate::frame_prof::Stage::Bodies);
        let posed = self.pose_bodies(cx, scene, cam, &mut instances);
        drop(bodies);
        self.vehicles.begin();
        self.marked.1.clear();
        self.turret_tags.clear();
        self.drawn_angles = scene
            .entities
            .iter()
            .map(|d| (d.number, d.angles))
            .collect();
        let own_gun = self.own_gun();
        let gun_weapons = self.gun_weapons();
        for d in &scene.entities {
            if posed.contains(&d.number) {
                continue;
            }
            let pose = entity_pose(d);
            // A model's tags for the effects on them, a helicopter's
            // rotors and gun.
            let bones = match self.model_of(d).and_then(|m| self.models.get(&m)) {
                Some(m) => match d.turret {
                    Some(gun) => {
                        // `CG_mg42_DoControllers` (cod4-client-view.md 13): the gun we man turns
                        // with our drawn view, the others by their lerped `gunAngles`.
                        let gun = match own_gun == Some(d.number) {
                            true => [
                                angle_normalize180(scene.angles.x - d.angles.x),
                                angle_normalize180(scene.angles.y - d.angles.y),
                                gun[2],
                            ],
                            false => gun,
                        };
                        // Our own gun stays on its idle; another plays its
                        // fire while its firing bit is on.
                        let own = own_gun == Some(d.number);
                        let anims = gun_weapons
                            .get(&d.number)
                            .and_then(|w| self.weapons.get(w)?.gun_anims.as_ref())
                            .map(|clips| crate::cod4_vehicles::GunAnims {
                                clips,
                                goal: usize::from(!own && d.firing),
                                render_ms: scene.render_time,
                            });
                        let bones = self.vehicles.place_turret(d.number, m, pose, gun, anims);
                        let tag = |t: &str| self.vehicles.tag_origin_turn(d.number, t);
                        // `CG_FireWeapon` flashes an `ET_MG42` on its
                        // `tag_flash` and ejects nothing.
                        let tags = WeaponTags {
                            flash: tag("tag_flash"),
                            brass: None,
                        };
                        self.turret_tags.insert(d.number, tags);
                        bones
                    }
                    None => {
                        let bones = self.vehicles.place(
                            d.number,
                            m,
                            pose,
                            d.vehicle.as_ref(),
                            scene.render_time,
                        );
                        // `CG_FireWeapon`'s helicopter arm: the helicopter's own `tag_flash` and
                        // `tag_brass` (cod4-client-view.md 11.1).
                        if d.vehicle.is_some() {
                            let tag = |t: &str| self.vehicles.tag_origin_turn(d.number, t);
                            let tags = WeaponTags {
                                flash: tag("tag_flash"),
                                brass: tag("tag_brass"),
                            };
                            self.turret_tags.insert(d.number, tags);
                        }
                        bones
                    }
                },
                None => None,
            };
            if let Visual::Submodel(n) = d.visual {
                submodels.push((n, pose));
                continue;
            }
            let Some(handle) = self.handle(cx, d) else {
                continue;
            };
            #[cfg(test)]
            self.drawn_names.borrow_mut().push((
                instances.len() as u32,
                self.model_of(d).unwrap_or_default(),
                d.number,
                d.origin,
            ));
            self.marked.1.push((d.number, instances.len()));
            instances.push(DynamicModelInstance {
                model: handle,
                transform: pose * lie_down(d),
                bones,
                light_origin: light_origin(d),
                shader_time: None,
                lod_scale: 0.0,
                white: false,
            });
        }
        // The effects' model elements (`FX_DrawElem_Model`, iw3mp.exe
        // 0x498380), off the zones' xmodels.
        let phys = self.session.physics.fx_models(scene.render_time);
        for m in cx.fx.models(cx.time).into_iter().chain(phys) {
            let handle = match self.found.uploaded.get(&m.model) {
                Some(h) => *h,
                None => {
                    let model = self.models.get(&m.model).cloned();
                    self.upload(cx, &m.model, || model)
                }
            };
            let Some(model) = handle else {
                continue;
            };
            let [f, l, u] = m.axis;
            instances.push(DynamicModelInstance {
                model,
                transform: Mat4::from_cols(
                    f.extend(0.0),
                    l.extend(0.0),
                    u.extend(0.0),
                    m.origin.extend(1.0),
                ),
                bones: None,
                light_origin: m.origin,
                shader_time: None,
                lod_scale: 0.0,
                white: false,
            });
        }
        self.vehicles.end();
        self.weapon_tags.clone_from(&self.players.tags);
        self.weapon_tags.extend(&self.turret_tags);
        self.drawn = (instances.len(), submodels.len(), posed.len());
        crate::frame_prof::count(crate::frame_prof::Count::Models, instances.len());
        cx.r.set_dynamic_models(&instances);
        cx.r.set_submodels(&submodels);
        cx.r.set_cod4_light_slots(&scene.lights);
    }

    /// By entity, off the last snapshot.
    fn gun_weapons(&self) -> HashMap<u32, String> {
        let list = self
            .session
            .gamestate()
            .map(weapon_list)
            .unwrap_or_default();
        self.session
            .client()
            .snapshots
            .last()
            .map(|s| {
                s.entities
                    .iter()
                    .filter(|e| e.etype() == crate::play::cod4::ET_MG42)
                    .filter_map(|e| {
                        let w = e.0[vcod_cod4::es_word!(crate::play::cod4::ET_GENERAL, "weapon")];
                        let name = crate::play::cod4::weapon_name(&list, w)?;
                        Some((e.number(), name.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `vcod_cod4::gunner_place::GunTree` (cod4-gsc.md 9.2.3.3.1): the fire node while the gun
    /// fires and our view does not man it.
    fn step_gun_trees(&mut self, scene: &Scene, own_gun: Option<u32>) {
        let gun_weapons = self.gun_weapons();
        let frame_ms = self
            .gun_trees_ms
            .map_or(0, |t| (scene.render_time - t).max(0));
        self.gun_trees_ms = Some(scene.render_time);
        let guns = scene.entities.iter().filter(|d| d.turret.is_some());
        self.gun_trees
            .retain(|n, _| guns.clone().any(|d| d.number == *n));
        for d in guns {
            let Some(parts) = gun_weapons
                .get(&d.number)
                .and_then(|w| self.weapons.get(w)?.gun_parts.as_ref())
            else {
                continue;
            };
            let clocks = parts.each_ref().map(|p| vcod_cod4::xanimtree::Clock::of(p));
            let fire = d.firing && own_gun != Some(d.number);
            self.gun_trees
                .entry(d.number)
                .or_default()
                .frame(frame_ms, fire, clocks);
        }
    }

    /// Only the bodies `cam`'s view can show pose ([`Self::body_reach`]). Returns the entity
    /// numbers drawn or held unposed.
    fn pose_bodies(
        &mut self,
        cx: &mut ClientFrame,
        scene: &Scene,
        cam: &FlyCamera,
        out: &mut Vec<DynamicModelInstance>,
    ) -> Vec<u32> {
        let reach = self.body_reach(cx, scene, cam);
        let own_gun = self.own_gun();
        self.step_gun_trees(scene, own_gun);
        let Some(src) = &self.bodies else {
            return Vec::new();
        };
        let views: Vec<(u32, &BodyView)> = scene
            .entities
            .iter()
            .filter_map(|d| Some((d.number, d.body.as_ref()?)))
            .collect();
        self.players.lean = self.session.lean_dvars();
        // Each gunner's gun as drawn; the one our view mans turns by the view (0x446810).
        let guns: Vec<Option<crate::play::cod4_players::GunInfo>> = views
            .iter()
            .map(|(_, v)| {
                let (number, weapon) = v.gun.as_ref()?;
                let d = scene
                    .entities
                    .iter()
                    .find(|d| d.number == *number && d.turret.is_some())?;
                let model = self.model_of(d)?;
                let bones = &self.models.get(&model)?.bones;
                let tag = |n: &str| bones.iter().find(|b| b.name == n).map(|b| b.pos);
                let weapon = weapon.clone()?;
                let skel = src.gun_skel(&model);
                let w = self.weapons.get(&weapon)?;
                let sampled = match (&skel, self.gun_trees.get(number), &w.gun_parts) {
                    (Some(g), Some(t), Some([idle, fire])) => t.sampled(g, [idle, fire]),
                    _ => Vec::new(),
                };
                let turret = d.turret?;
                let barrel = match own_gun == Some(*number) {
                    true => vcod_cod4::gunner_place::manned_barrel(
                        scene.angles.to_array(),
                        d.angles.to_array(),
                        turret[2],
                    ),
                    false => turret,
                };
                Some(crate::play::cod4_players::GunInfo {
                    frame: vcod_cod2::player::GunFrame {
                        model,
                        weapon: weapon.clone(),
                        origin: d.origin,
                        angles: d.angles.to_array(),
                        barrel,
                    },
                    tags: (tag("tag_aim")?, tag("tag_weapon")?),
                    skel,
                    sampled,
                    rotate_inc: w.rotate_inc,
                })
            })
            .collect();
        // The level's ragdoll def and clip map (cod4-player-anims.md 10).
        let enable = cx.shell.cvar_bool("ragdoll_enable");
        self.players.ragdoll = self.session.world().and_then(|w| {
            Some(crate::play::cod4_players::RagdollWorld {
                def: w.ragdoll.clone()?,
                clip: w.clip.clone(),
                dvars: vcod_cod4::ragdoll::Dvars {
                    enable,
                    ..Default::default()
                },
            })
        });
        self.players
            .solids
            .clone_from(&self.session.level.shot_solids);
        let posed = self.players.posed_where(
            src,
            &self.weapons,
            &views,
            &guns,
            (scene.render_time, scene.server_time),
            &|o| reach.as_ref().is_none_or(|r| r.reaches(o)),
        );
        let mut drawn = Vec::new();
        for (i, rig, p) in posed {
            // A ragdolled corpse's transform sits on its root, which the light
            // origin follows with the entity's origin (cod4-player-anims.md 10.7.2).
            let frame = &views[i].1.frame;
            let light_origin =
                frame.light_origin() + (p.transform.w_axis.truncate() - frame.origin);
            for ((name, model), (_, skins)) in rig.models.iter().zip(p.models) {
                let Some(model) = self.upload(cx, name, || Some((**model).clone())) else {
                    continue;
                };
                out.push(DynamicModelInstance {
                    model,
                    transform: p.transform,
                    bones: Some(skins),
                    light_origin,
                    shader_time: None,
                    lod_scale: 0.0,
                    white: false,
                });
            }
            drawn.push(views[i].0);
        }
        drawn.extend(self.players.held());
        drawn
    }

    /// `None` poses every body: a free camera, a gun's view, no view drawn yet (cod4-client-perf.md
    /// 51). Else the view at the widest fov `scene` can take: the sight's ease steps after the
    /// bodies pose.
    fn body_reach(&self, cx: &ClientFrame, scene: &Scene, cam: &FlyCamera) -> Option<Reach> {
        if self.free || self.own_gun().is_some() {
            return None;
        }
        let (_, last_aspect) = self.drawn_fov.get()?;
        // The view weapon's def, as `Cod4ViewWeapon::frame` picks it.
        let list = weapon_list_of(&self.session)?;
        let def = crate::play::cod4::weapon_name(&list, scene.view.view_weapon())
            .and_then(|w| self.weapons.get(w)?.view.as_ref());
        let fov = crate::cod4_viewmodel::widest_view_fov(
            &scene.view,
            def.map(|d| &d.numbers),
            crate::cod4_viewmodel::FovDvars::read(cx.shell),
        );
        // Hor+ (`camera::view_fov_x`) at any aspect `r_aspectRatio` or the
        // window gives: 4:3's vertical fov, wider to the sides.
        let (w, h) = cx.r.screen_size();
        let window = w / h.max(1.0);
        let (wide, tall) = (
            window.max(last_aspect).max(16.0 / 9.0),
            window.min(last_aspect).min(4.0 / 3.0),
        );
        let t = (fov.to_radians() / 2.0).tan();
        let (tan_x, tan_y) = (t * (0.75 * wide).max(1.0), t * (1.0 / tall).max(0.75));
        let (sun, spots) = cx.r.cod4_shadow_lights().unzip();
        Some(Reach::new(
            cam.pos,
            crate::camera::basis(cam.yaw, cam.pitch),
            tan_x.hypot(tan_y) * 1.02,
            sun,
            spots.unwrap_or_default(),
        ))
    }

    /// Our own body for its tags in first person, where nothing draws it.
    fn place_own_body(&mut self) {
        if let Some(view) = self.view_ps.filter(|_| !self.third_person)
            && let Some(src) = &self.bodies
            && let Some(body) = self.session.first_person_body(&view)
        {
            self.players
                .place_still(src, &self.weapons, view.client_num, &body);
        }
    }

    /// `Cod4Players::finish`, into `weapon_tags`.
    fn finish_bodies(&mut self, numbers: impl IntoIterator<Item = u32>) {
        let Some(src) = &self.bodies else {
            return;
        };
        if self.players.finish(src, numbers) {
            self.weapon_tags.clone_from(&self.players.tags);
            self.weapon_tags.extend(&self.turret_tags);
        }
    }

    /// The xmodel `d` draws, by name.
    fn model_of(&self, d: &Drawn) -> Option<String> {
        let Visual::Model(name) = &d.visual else {
            return None;
        };
        crate::cod4_fly::visual_model(&self.weapons, name)
    }

    /// Hidden parts skip surfaces of the whole model's upload (`R_SkinXModel`, cod4-client-view.md
    /// 15), so a newly broken part builds no GPU data in play (cod4-client-perf.md 18).
    fn handle(&mut self, cx: &mut ClientFrame, d: &Drawn) -> Option<ModelHandle> {
        let name = self.model_of(d)?;
        let hides = |p: &Part| p.bits.iter().zip(d.part_bits).any(|(p, h)| p & h != 0);
        let keep: Option<Vec<bool>> = self
            .parts
            .get(&name)
            .filter(|p| p.iter().any(hides))
            .map(|p| p.iter().map(|p| !hides(p)).collect());
        let full = match self.found.uploaded.get(&name) {
            Some(h) => (*h)?,
            None => {
                let model = self.models.get(&name).cloned();
                // A model a zone holds without a mesh has its `parts` entry.
                if model.is_none()
                    && !self.parts.contains_key(&name)
                    && self.found.unknown.insert(name.clone())
                {
                    log::warn!("cod4: no zone holds xmodel {name}, it is not drawn");
                }
                self.upload(cx, &name, || model)?
            }
        };
        let Some(keep) = keep else {
            return Some(full);
        };
        let [a, b, c, e] = d.part_bits;
        let key = format!("{name}#{a:08x}{b:08x}{c:08x}{e:08x}");
        if let Some(h) = self.found.uploaded.get(&key) {
            return *h;
        }
        let h =
            cx.r.dynamic_model_hiding(full, self.models.get(&name)?, &keep);
        self.found.uploaded.insert(key, h);
        h
    }

    fn upload(
        &mut self,
        cx: &mut ClientFrame,
        name: &str,
        model: impl FnOnce() -> Option<Model>,
    ) -> Option<ModelHandle> {
        if let Some(h) = self.found.uploaded.get(name) {
            return *h;
        }
        let h = model().and_then(|m| upload(cx.r, cx.fs, &m));
        self.found.uploaded.insert(name.to_string(), h);
        h
    }

    /// A new map or renderer: every handle is gone.
    pub(crate) fn reset_render(&mut self) {
        self.found = Found::default();
        // The view weapon's models go to the new renderer on its next
        // frame, and the fog with it.
        self.view_weapon.clear();
        self.look.resend_fog();
    }

    /// `CG_ScoresDown`: a live session also asks for the scores.
    pub(crate) fn set_scores(&mut self, down: bool) {
        if self.hud.set_scores(down, self.render_time) {
            self.session.command("score");
        }
    }

    /// The signs over heads and the waypoints in the world, a part of the scene (`iw3mp.exe`
    /// 0x5fb091, 0x5fb099).
    pub(crate) fn scene_sprites(
        &self,
        view: &crate::cod2_world_hud::WorldView,
    ) -> Vec<crate::fx::sim::FxQuad> {
        if self.map_load.is_some() {
            return Vec::new();
        }
        let mut q = self.hud.draw_signs(&self.session, &self.signs, view);
        q.extend(self.hud.waypoints(&self.session, view, self.render_time));
        q
    }

    /// The crosshair, a sight's overlay and the waypoints on the 2D layer, put under `quads` (the
    /// 2D HUD).
    pub(crate) fn world_hud(
        &self,
        quads: &mut Vec<crate::hud::HudQuad>,
        view_proj: glam::Mat4,
        (yaw, pitch, roll): (f32, f32, f32),
        size: (f32, f32),
        shell: &Shell,
    ) {
        if self.map_load.is_some() || !shell.cvar_bool("cg_draw2D") {
            return;
        }
        let (fwd, right, up) = crate::camera::rolled_basis(yaw, pitch, roll);
        let mut q = Vec::new();
        // The goggles, `CG_Draw2D`'s first draw, under the names over heads.
        if let (Some(ps), false) = (&self.view_ps, self.free) {
            let off = self.session.night_vision_off;
            q.extend(self.hud.night_vision_overlay(ps, size, off));
        }
        // The crosshair at the fov and aspect the world draws at
        // (`draw_view`, `Renderer::view_aspect`), after the goggles and under the rest (0x42f6b5).
        if let (Some(ps), Some(fov), false) = (&self.view_ps, self.fov, self.free) {
            let aspect = self.drawn_fov.get().map_or_else(
                || {
                    let setting = shell.cvar("r_aspectRatio").unwrap_or_default();
                    crate::camera::cod4_aspect(setting, size.0, size.1)
                },
                |(_, a)| a,
            );
            let fov_x = crate::camera::view_fov_x(fov, aspect, true);
            let tan_x = (fov_x * 0.5).to_radians().tan();
            let tan = [tan_x, tan_x / aspect];
            let now = self.render_time;
            q.extend(self.hud.crosshair(&self.session, ps, tan, size, now, shell));
        }
        // The offscreen-capable waypoints, 2D, under the rest of the HUD:
        // the eye's axes, and its fov read back off the projection.
        if let Some((origin, _)) = self.view.filter(|_| !self.free) {
            let ndc = |p: Vec3| {
                let c = view_proj * (origin + fwd + p).extend(1.0);
                c.truncate() / c.w
            };
            let eye = crate::cod4_waypoints::Eye {
                origin,
                forward: fwd,
                left: -right,
                up,
                tan: [1.0 / ndc(right).x, 1.0 / ndc(up).y],
                size: [size.0, size.1],
            };
            // The names over heads draw before the hudelems
            // (`CG_Draw2D`, cod4-hud.md 17.1).
            q.extend(self.hud.overhead_names(
                &self.session,
                &self.overhead,
                &eye,
                &crate::cod4_names::Dvars::read(shell),
            ));
            q.extend(
                self.hud
                    .offscreen_waypoints(&self.session, &eye, self.render_time),
            );
        }
        q.append(quads);
        *quads = q;
    }

    /// The 2D layer for a `size` window at the drawn time.
    pub(crate) fn hud_quads(
        &self,
        size: (f32, f32),
        shell: &crate::console::shell::Shell,
    ) -> Vec<crate::hud::HudQuad> {
        // `CG_Draw2D` (0x42f5b4) leaves the menus alone.
        let draw_2d = shell.cvar_bool("cg_draw2D");
        let mut out = match draw_2d {
            true => self
                .hud
                .build(&self.session, size, self.render_time, self.view, shell),
            false => Vec::new(),
        };
        let hidden = self.free || !draw_2d;
        if let (Some(ps), Some((_, yaw)), false) = (&self.view_ps, self.view, hidden) {
            out.extend(
                self.hud
                    .damage_icons(&self.session, size, self.render_time, yaw),
            );
            // The ceiling probe (cod4-hud.md 21): the player box 1024 up,
            // traced only when a frag asks
            let ceiling = || {
                self.session.world().map_or(f32::MAX, |w| {
                    use vcod_cod4::pmove::{PLAYER_MAXS, PLAYER_MINS};
                    let up = ps.origin + Vec3::Z * 1024.0;
                    let t = w.clip.trace(ps.origin, up, PLAYER_MINS, PLAYER_MAXS, 1);
                    if t.fraction < 1.0 {
                        1024.0 * t.fraction
                    } else {
                        f32::MAX
                    }
                })
            };
            out.extend(self.hud.grenade_indicators(
                &self.session,
                ps,
                &crate::hud::grenades::Marker::read(shell, "cg_hudGrenadeIconMaxRangeFrag"),
                &ceiling,
                size,
                self.render_time,
            ));
        }
        if let Some(a) = self.hud.menu_assets() {
            let now = self.start.map_or(0, |t| {
                crate::play::cod4::clock_now()
                    .saturating_duration_since(t)
                    .as_millis() as i32
            });
            out.extend(crate::cod4_menu::quads(
                &self.session.menus,
                &a,
                size,
                now,
                self.menu_has_mouse(),
            ));
            // The team and class menus' minimap (cod4-hud.md 15.8).
            out.extend(self.hud.menu_owner_draws(&self.session, size, self.view));
        }
        let fps = shell.cvar("cg_drawFPS").unwrap_or_default();
        out.extend(self.hud.frame_rate(fps, &self.frame_times, size));
        out
    }

    /// A drawn model's where it drew, another's off its trajectory, and our own body's
    /// (cod4-client-view.md 16.4): the sounds riding the entities follow them.
    pub(crate) fn entity_positions(&self) -> HashMap<u32, Vec3> {
        let mut out: HashMap<u32, Vec3> = self
            .session
            .client()
            .snapshots
            .last()
            .map(|s| {
                s.entities
                    .iter()
                    .map(|e| (e.number(), position_at(e, self.render_time)))
                    .collect()
            })
            .unwrap_or_default();
        out.extend(self.vehicles.origins());
        out.extend(self.view_ps.map(|v| (v.client_num, v.origin)));
        out
    }

    /// `SND_GetCurrent3DPosition` (iw3mp.exe 0x5c28d0) places a voice at its start offset in the
    /// centity's drawn axes (0x43dd30, cod4-sound.md 4). An entity not drawn takes its angle
    /// trajectory.
    pub(crate) fn entity_angles(&self) -> HashMap<u32, Vec3> {
        let mut out: HashMap<u32, Vec3> = self
            .session
            .client()
            .snapshots
            .last()
            .map(|s| {
                s.entities
                    .iter()
                    .map(|e| {
                        let a = crate::play::cod4::angles_at(e, self.render_time);
                        (e.number(), a)
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.extend(&self.drawn_angles);
        out.extend(self.view_ps.map(|v| (v.client_num, v.angles)));
        out
    }

    /// The level's effects went to the fx system, their materials built.
    #[cfg(test)]
    pub(crate) fn effects_taken(&self) -> bool {
        self.effects.as_ref().is_some_and(|e| e.taken())
    }

    /// Body `n`'s `j_head`; 60 over our feet for our own in first person.
    #[cfg(test)]
    pub(crate) fn head_of(&self, n: u32) -> Option<Vec3> {
        let own = self
            .view_ps
            .filter(|v| !self.third_person && v.client_num == n);
        match own {
            Some(v) => Some(v.origin + Vec3::Z * 60.0),
            None => self.players.heads.get(&n).copied(),
        }
    }

    /// The effects the cgame's own paths started, by name.
    #[cfg(test)]
    pub(crate) fn effects_named(&self) -> Option<std::collections::HashSet<String>> {
        Some(self.effects.as_ref()?.named.clone())
    }

    /// The model keys uploaded so far, and the bodies the last pump posed or held.
    #[cfg(test)]
    pub(crate) fn uploads(&self) -> (BTreeSet<String>, usize) {
        (self.found.uploaded.keys().cloned().collect(), self.drawn.2)
    }

    /// Whether the level's script menus reached the session.
    #[cfg(test)]
    pub(crate) fn menus_loaded(&self) -> bool {
        self.menus_loaded
    }

    /// The fire events' rounds so far ([`RoundsSeen`]).
    #[cfg(test)]
    pub(crate) fn take_rounds_seen(&mut self) -> Vec<RoundsSeen> {
        std::mem::take(&mut self.rounds_seen)
    }

    pub(crate) fn debug_lines(&self) -> Vec<String> {
        let c = self.session.client();
        let mut lines = vec![format!(
            "cod4: snapshots {}  time {}  models {}  brush models {}  bodies {}",
            c.snapshots.len(),
            self.time,
            self.drawn.0,
            self.drawn.1,
            self.drawn.2
        )];
        lines.extend(self.session.net_lines());
        if let (Some(s), Some(e)) = (&self.sounds, &self.effects) {
            lines.push(format!(
                "cod4 av: sounds {} missing {}  effects {} missing {}  elements left out {}  loops {}  heli smoke {} wash {}",
                s.started,
                s.missing.len(),
                e.spawned,
                e.missing.len(),
                e.gaps.values().sum::<usize>(),
                e.loopers(),
                self.vehicles.smoke,
                self.vehicles.wash
            ));
        }
        let (parts, flying) = self.session.physics.counts();
        if parts > 0 {
            lines.push(format!("cod4 physics: launched {parts}  flying {flying}"));
        }
        if let Some(d) = &self.session.dynents {
            let drawn = d.ents.iter().filter(|e| e.drawn).count();
            lines.push(format!(
                "cod4 dynents: {}  drawn {drawn}  awake {}",
                d.ents.len(),
                d.awake()
            ));
        }
        lines
    }
}

/// Sprite images and mark materials build with the level, not in an effect's or a surface's first
/// frame (cod4-map-sweep.md 5).
fn take_level_effects(e: &mut Cod4Effects, cx: &mut ClientFrame) {
    let Some(all) = e.take_effects() else {
        return;
    };
    let (mut marks, mut sprites) = (BTreeSet::new(), BTreeSet::new());
    for m in all.values().flat_map(|e| &e.emitters) {
        let set = if m.kind == crate::fx::efx::Kind::Decal {
            &mut marks
        } else {
            &mut sprites
        };
        set.extend(m.shaders.iter().map(|s| &**s));
    }
    sprites.insert(crate::fx::cod2_tracer::COD4.material);
    cx.r.prewarm_marks(cx.fs, marks);
    cx.r.prewarm_fx(cx.fs, sprites);
    for (k, v) in all {
        cx.fx.insert(&k, v);
    }
    cx.fx.light = e.light.take();
}

fn upload(r: &mut Renderer, fs: &vcod_common::pk3::Pk3Fs, m: &Model) -> Option<ModelHandle> {
    let h = r.upload_dynamic_model(fs, m);
    if h.is_none() {
        log::warn!("cod4: {} did not upload", m.name);
    }
    h
}

/// What 0x5c8db0 queues between two of 0x5c6020's plays (`cmp eax,0x20` at 0x5c8dc0): one past them
/// is dropped.
const IMPACT_QUEUE: usize = 32;

/// The vehicles' state for a map, its rotor clip out of `bodies`.
fn vehicles(bodies: Option<&BodySource>) -> Cod4Vehicles {
    let rotors = bodies.and_then(|b| b.decoded_anim(vcod_cod4::anim::ENTITY_CLIPS[0])?.ok());
    Cod4Vehicles::new(rotors)
}

/// Where `d`'s model stands; a brush model that has not moved at the identity, which draws with the
/// world.
fn entity_pose(d: &Drawn) -> Mat4 {
    let still = d.origin.abs().max_element() < 0.01 && d.angles.abs().max_element() < 0.01;
    match d.visual {
        Visual::Submodel(_) if still => Mat4::IDENTITY,
        _ => Mat4::from_rotation_translation(angles_quat(d.angles.to_array()), d.origin),
    }
}

/// Its bind pose laid on its back along its yaw, for a body that could not be posed.
fn lie_down(d: &Drawn) -> Mat4 {
    match d.etype {
        ET_PLAYER_CORPSE => {
            Mat4::from_translation(Vec3::Z * 8.0) * Mat4::from_rotation_y(-90f32.to_radians())
        }
        _ => Mat4::IDENTITY,
    }
}

/// Where a non-body entity samples the light grid (cod4-world.md 3.3): 32 up for a turret or a
/// vehicle (0x432e63, 0x44f857), 4 for the rest (iw3mp.exe 0x432950, 0x432f77, 0x43280a). A player
/// or a corpse is lit from `BodyFrame::light_origin`.
fn light_origin(d: &Drawn) -> Vec3 {
    let up = match d.etype {
        crate::play::cod4::ET_MG42 | crate::play::cod4::ET_VEHICLE => 32.0,
        _ => 4.0,
    };
    d.origin + Vec3::Z * up
}

/// `None` before a gamestate.
fn weapon_list_of(s: &Cod4Session) -> Option<std::sync::Arc<[String]>> {
    s.gamestate().map(weapon_list)
}

#[cfg(test)]
mod saw_tests {
    use super::*;
    use crate::harness::{clk_now, clk_sleep, since as clk_since};
    use crate::play::input::Action;
    use crate::play::rig::{Cod4Opts, Rig, WAR, War};
    use std::time::Duration;

    /// What the gunner's frames showed.
    #[derive(Debug, Default)]
    struct Seen {
        /// Mounted, the gun's pixels: how many, and their mean brightness.
        gun_pixels: usize,
        gun_light: f32,
        /// The effects the gun's rounds started.
        effects: std::collections::HashSet<String>,
        /// Degrees, up negative, per frame while the mouse pushes up.
        pitches: Vec<f32>,
        /// The farthest the eye got from the gun's `tag_player` as posed
        /// from the drawn view, while turning.
        eye_off: f32,
        /// The barrel's drawn yaw off the view's, at the end of a turn.
        yaw_off: f32,
        /// The flash's distance from the eye.
        flash_from_eye: Option<f32>,
        /// The gun's fire events' client-side rounds while firing.
        rounds: Vec<super::RoundsSeen>,
    }

    /// The crouch SAW 393 on mp_backlot (cod4-gsc.md 9.2). `VCOD_C4_SHOTS=<dir>` writes the frames.
    /// Needs an adapter.
    #[test]
    fn cod4_live_saw_gunner_view() {
        let war = War {
            map: "mp_backlot",
            sets: &[("sv_cheats", "1")],
            rig: Cod4Opts {
                samples: 1,
                ..WAR.rig
            },
            ..WAR
        };
        let mut shots = Vec::new();
        let played = war.play(play, |sv, _, _| {
            shots = sv.game.level.as_ref().unwrap().combat_shots().to_vec();
            true
        });
        let Some((seen, watched)) = played else {
            return;
        };
        println!("{seen:#?}");
        println!("server rounds {shots:?}");
        println!("{watched:?}");
        // A spectator sees the gun play its fire anim while it fires and
        // its idle again after (`CG_mg42_PreControllers`).
        assert!(watched.firing_frames > 10, "{watched:?}");
        assert!(watched.fire_goal, "the fire anim never became the goal");
        assert!(
            watched.moved > 0.01,
            "the fire anim moved no bone: {watched:?}"
        );
        assert!(watched.idle_after, "the gun never went back to its idle");
        assert!(seen.gun_pixels > 2000, "{} gun pixels", seen.gun_pixels);
        assert!(
            seen.gun_light > 40.0,
            "the gun drew dark: {}",
            seen.gun_light
        );
        assert!(
            seen.effects.iter().any(|e| e.contains("muzzleflash")),
            "{:?}",
            seen.effects
        );
        let flash = seen.flash_from_eye.expect("no flash tag");
        assert!(
            flash > 10.0 && flash < 80.0,
            "the flash {flash} from the eye"
        );
        assert!(
            seen.eye_off < 0.01,
            "the eye {} off tag_player",
            seen.eye_off
        );
        assert!(
            seen.yaw_off.abs() < 0.01,
            "the barrel {} off the view",
            seen.yaw_off
        );
        // The arc's top is 15 up: the view climbs to it and stays.
        let top = seen.pitches.iter().copied().fold(f32::MAX, f32::min);
        assert!(
            (top + 15.0).abs() < 0.1,
            "the top {top}: {:?}",
            seen.pitches
        );
        for w in seen.pitches.windows(2) {
            assert!(w[1] <= w[0] + 0.01, "the view jumped: {:?}", seen.pitches);
        }
        gun_rounds_follow_the_server(&seen.rounds, &shots);
    }

    /// cod4-effects.md 12.2, the view held still: one fire event per server round, seeded by our
    /// `commandTime` (two rounds of one snapshot share it), its axis within 0.05 degrees of the
    /// server's; no tracer off the gun we man.
    fn gun_rounds_follow_the_server(
        seen: &[super::RoundsSeen],
        shots: &[(usize, i32, Vec3, Vec3, Vec3)],
    ) {
        const GUN: u32 = 393;
        let ours: Vec<_> = seen.iter().filter(|r| r.entity == Some(GUN)).collect();
        assert!(shots.len() >= 10, "{} server rounds", shots.len());
        // The last frame's rounds may still be on the wire when the
        // trigger lets go.
        assert!(
            ours.len() <= shots.len() && ours.len() + 2 >= shots.len(),
            "{} client rounds, {} server rounds",
            ours.len(),
            shots.len()
        );
        let tan = |deg: f32| (deg * 0.017_453_292).tan();
        for r in &ours {
            let aim = r.aim.expect("a gun's round without its spread");
            assert!(aim.spread > 0.0, "no playerSpread: {aim:?}");
            assert_eq!(r.tracers, 0, "the gun we man drew a tracer");
            let axis = r.axis.expect("no tag_flash");
            for (k, h) in r.hits.iter().enumerate() {
                let (x, y) = vcod_cod4::bullet::random_dir(aim.seed + k as i32);
                let want = (x.hypot(y) * tan(aim.spread)).atan().to_degrees();
                // `atan2` of the cross and dot: `acos` reads 0 under a
                // hundredth of a degree in f32.
                let d = (h.end - h.start).normalize();
                let off = d.cross(axis).length().atan2(d.dot(axis)).to_degrees();
                assert!(
                    (off - want).abs() < 0.01,
                    "round {} off its axis {off}, its disc {want}",
                    aim.seed
                );
                let centre = shots
                    .iter()
                    .map(|s| axis.angle_between((s.3 - s.2).normalize()).to_degrees())
                    .fold(f32::MAX, f32::min);
                assert!(centre < 0.05, "the axis {centre} off the server's view");
            }
        }
    }

    /// What [`GunWatch`] saw of the gun.
    #[derive(Debug, Default)]
    struct Watched {
        firing_frames: usize,
        /// Whether its fire anim became the pose's goal.
        fire_goal: bool,
        /// The most a skin matrix moved against the controllers-only pose.
        moved: f32,
        /// Whether the goal went back to the idle once the firing stopped.
        idle_after: bool,
    }

    /// A spectator beside the gunner of [`cod4_live_saw_gunner_view`], posing the gun as the draw
    /// does, a step in each of the gunner's frames.
    struct GunWatch {
        s: Cod4Session,
        t0: Instant,
        loaded: Option<crate::cod4_fly::Bodies>,
        animated: Cod4Vehicles,
        plain: Cod4Vehicles,
        w: Watched,
    }

    impl GunWatch {
        fn connect(addr: std::net::SocketAddr) -> GunWatch {
            let join = crate::play::cod4_menus::Join {
                team: Some("spectator".into()),
                class: None,
            };
            let s = Cod4Session::connect(addr, crate::play::cod4::Connect::new("watcher", join))
                .unwrap();
            GunWatch {
                s,
                t0: clk_now(),
                loaded: None,
                animated: Cod4Vehicles::default(),
                plain: Cod4Vehicles::default(),
                w: Watched::default(),
            }
        }

        fn step(&mut self) {
            const GUN: u32 = 393;
            let s = &mut self.s;
            s.step(clk_since(self.t0).as_secs_f64() * 1000.0).unwrap();
            s.take_commands();
            let Some(scene) = s.scene() else { return };
            let Some(d) = scene.entities.iter().find(|d| d.number == GUN) else {
                return;
            };
            let (Some(gun), Visual::Model(name)) = (d.turret, &d.visual) else {
                return;
            };
            let (models, weapons, _) = self.loaded.get_or_insert_with(|| {
                let install = vcod_cod4::testing::cod4_install().unwrap();
                crate::cod4_fly::load_bodies(install.home(), "mp_backlot", &s.entity_assets())
                    .unwrap()
            });
            let list = s.gamestate().map(weapon_list).unwrap_or_default();
            let weapon = s
                .client()
                .snapshots
                .last()
                .and_then(|f| f.entities.iter().find(|e| e.number() == GUN))
                .and_then(|e| {
                    crate::play::cod4::weapon_name(
                        &list,
                        e.0[vcod_cod4::es_word!(crate::play::cod4::ET_GENERAL, "weapon")],
                    )
                })
                .and_then(|n| weapons.get(n));
            let Some(clips) = weapon.and_then(|w| w.gun_anims.as_ref()) else {
                return;
            };
            let model_name = match name.split_once(':') {
                Some(("weapon", n)) => weapons.get(n).and_then(|w| w.world.clone()),
                _ => Some(name.clone()),
            };
            let Some(model) = model_name.and_then(|n| models.get(&n)) else {
                return;
            };
            let at = Mat4::from_rotation_translation(angles_quat(d.angles.to_array()), d.origin);
            let anims = crate::cod4_vehicles::GunAnims {
                clips,
                goal: usize::from(d.firing),
                render_ms: scene.render_time,
            };
            let a = self.animated.place_turret(GUN, model, at, gun, Some(anims));
            let b = self.plain.place_turret(GUN, model, at, gun, None);
            let goal = self.animated.guns.get(&GUN).map(|c| c.goal);
            let w = &mut self.w;
            w.firing_frames += usize::from(d.firing);
            w.fire_goal |= goal == Some(1);
            w.idle_after |= w.fire_goal && goal == Some(0);
            if let (Some(a), Some(b)) = (a, b) {
                for (x, y) in a.iter().zip(&b) {
                    w.moved = w.moved.max((x.w_axis - y.w_axis).length());
                }
            }
        }

        fn finish(mut self) -> Watched {
            self.s.disconnect();
            self.w
        }
    }

    /// The watcher steps in the gunner's frames, on one held clock.
    fn play(rig: &mut Rig) -> (Seen, Watched) {
        use crate::renderer::Frame;
        const GUN: u32 = 393;
        let server = rig.cod4_mut().session.server();
        let mut watch = GunWatch::connect(server.expect("joined"));
        let mut seen = Seen::default();
        // Frames for `ms`, one at least, the mouse's turn first in each.
        let mut run = |rig: &mut Rig, ms: u64, look: [f32; 2]| {
            let end = clk_now() + Duration::from_millis(ms);
            while clk_now() < end {
                rig.cam.look(look);
                rig.frame().unwrap();
                watch.step();
                clk_sleep(Duration::from_millis(16));
            }
        };
        const STILL: [f32; 2] = [0.0, 0.0];
        run(rig, 2500, STILL);
        for (on, drawn) in [("0", false), ("1", true)] {
            rig.shell.server_set("cg_draw2D", on);
            run(rig, 1, STILL);
            assert_eq!(!rig.hud.is_empty(), drawn, "cg_draw2D {on}: {:?}", rig.hud);
        }
        // the frame rate stays without the HUD, a glyph a quad
        rig.shell.server_set("cg_draw2D", "0");
        for (entry, long) in [("Simple", false), ("Verbose", true), ("Off", false)] {
            rig.shell.server_set("cg_drawFPS", entry);
            run(rig, 1, STILL);
            let n = rig.hud.iter().filter(|t| t.contains("devfonts")).count();
            let right = (n > 15) == (entry != "Off") && (n > 80) == long;
            assert!(right, "cg_drawFPS {entry}: {n}");
        }
        rig.shell.server_set("cg_draw2D", "1");
        rig.cod4_mut().session.command("setviewpos -770 68 320 0");
        run(rig, 1500, STILL);
        rig.key(Action::Use, true);
        run(rig, 200, STILL);
        rig.key(Action::Use, false);
        run(rig, 800, STILL);
        let ps = &rig.cod4_mut().session.client().snapshots.last().unwrap().ps;
        assert_eq!(ps.get("viewlocked_entNum"), Some(GUN), "not on the gun");
        let shot = |rig: &mut Rig, name: &str| {
            let (cam, aspect) = (&rig.cam, rig.r.aspect());
            let frame = Frame::new(cam.pos, (cam.yaw, cam.pitch), 55.0, aspect, rig.time);
            rig.shot(frame, name)
        };
        let with = shot(rig, "saw_mounted");
        rig.r.set_dynamic_models(&[]);
        let without = shot(rig, "saw_bare");
        let diff: Vec<f32> = with
            .chunks(4)
            .zip(without.chunks(4))
            .filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 8))
            .map(|(p, _)| f32::from(p[0].max(p[1]).max(p[2])))
            .collect();
        seen.gun_pixels = diff.len();
        seen.gun_light = diff.iter().sum::<f32>() / diff.len().max(1) as f32;
        // Fire a second.
        rig.key(Action::Attack, true);
        let end = clk_now() + Duration::from_millis(1000);
        let mut saved = false;
        while clk_now() < end {
            run(rig, 1, STILL);
            let eye = rig.cam.pos;
            let c = rig.cod4_mut();
            if let Some((_, p)) = c.vehicles.tag(GUN, "tag_flash") {
                seen.flash_from_eye = Some(p.origin.distance(eye));
            }
            seen.rounds.extend(c.take_rounds_seen());
            if !saved && clk_now() + Duration::from_millis(500) > end {
                saved = true;
                shot(rig, "saw_firing");
            }
        }
        rig.key(Action::Attack, false);
        seen.effects = rig.cod4_mut().effects_named().unwrap_or_default();
        // Turn right and up past the arcs, a few degrees a frame.
        for _ in 0..40 {
            run(rig, 1, [-1.5, -1.0]);
            seen.pitches.push(-rig.cam.pitch.to_degrees());
            let eye = rig.cam.pos;
            if let Some((_, p)) = rig.cod4_mut().vehicles.tag(GUN, "tag_player") {
                seen.eye_off = seen.eye_off.max(p.origin.distance(eye));
            }
        }
        run(rig, 300, STILL);
        shot(rig, "saw_up");
        let yaw = rig.cam.yaw.to_degrees();
        if let Some((_, p)) = rig.cod4_mut().vehicles.tag(GUN, "tag_flash") {
            let f = p.axis[0];
            seen.yaw_off = angle_normalize180(f.y.atan2(f.x).to_degrees() - yaw);
        }
        (seen, watch.finish())
    }
}

#[cfg(test)]
mod new_map_tests {
    use super::*;

    static FIXTURES: vcod_common::manifest::ManifestPath =
        vcod_common::manifest_const!("/../cod4/tests/fixtures/net");

    #[test]
    fn a_new_map_drops_the_last_maps_handles_and_takes_its_parts() {
        let text =
            std::fs::read_to_string(format!("{FIXTURES}/play-1.7-csb0-shooter.txt")).unwrap();
        let s = Cod4Session::open_capture(&text).unwrap();
        let level = |name: &str| LevelParts {
            parts: HashMap::from([(name.to_string(), vec![Default::default()])]),
            ..Default::default()
        };
        let mut c = Cod4Client::new(s, level("old"));
        c.found.uploaded.insert("xmodel/old".into(), None);
        c.found.impact_aliases = Some(vec![Some("old".into())]);
        c.view_weapon.miss_for_test();
        c.menus_loaded = true;
        c.cam_left = Some((10.0, 20.0));
        c.view_tags = Some((3, Default::default()));
        c.session.legs_movetypes = Some(std::sync::Arc::from([1u64]));
        c.new_map(level("new"));
        assert!(c.found.uploaded.is_empty(), "the last map's handles");
        assert_eq!(c.found.impact_aliases, None);
        assert_eq!(c.view_weapon.rigs(), 0, "the last map's view weapons");
        assert!(!c.menus_loaded, "the zones' menus load again");
        assert_eq!(c.cam_left, None);
        assert!(c.view_tags.is_none());
        assert_eq!(c.parts.keys().collect::<Vec<_>>(), ["new"]);
        assert!(
            c.session.legs_movetypes.is_none(),
            "no bodies, no movetypes"
        );
    }

    /// The turn keys under a concussion's caps, the mouse under the sight's zoom (`iw3mp.exe`
    /// 0x463048, 0x450573).
    #[test]
    fn a_shellshock_caps_the_turn_keys_and_a_sight_slows_the_mouse() {
        let text =
            std::fs::read_to_string(format!("{FIXTURES}/play-1.7-csb0-shooter.txt")).unwrap();
        let s = Cod4Session::open_capture(&text).unwrap();
        let mut c = Cod4Client::new(s, Default::default());
        c.session.input.key(Action::TurnLeft, true);
        c.session.input.key(Action::LookDown, true);
        let speeds = AngleSpeeds::default();
        assert_eq!(c.turn_keys(100, speeds), [14.0, 14.0]);
        assert_eq!(c.look_zoom(), 1.0, "no gun drawn");
        c.shock_look.max_yaw = 35.0;
        assert_eq!(c.turn_keys(100, speeds), [14.0, 3.5]);
        c.fov = Some(65.0);
        assert_eq!(c.look_zoom(), 1.0);
        c.fov = Some(40.0);
        c.shock_look.sensitivity = 0.5;
        assert!((c.look_zoom() - 0.2857).abs() < 1e-3, "{}", c.look_zoom());
    }

    /// `iw3mp.exe` 0x4674a1..0x467547.
    #[test]
    fn a_console_line_without_a_slash_is_chat_in_a_match() {
        let text =
            std::fs::read_to_string(format!("{FIXTURES}/play-1.7-csb0-shooter.txt")).unwrap();
        let s = Cod4Session::open_capture(&text).unwrap();
        let mut c = Cod4Client::new(s, Default::default());
        c.view = Some((Vec3::ZERO, 0.0));
        let mut app = crate::tests::bare_app(Game::Cod4);
        assert_eq!(app.line_command("hello all").as_deref(), Some("hello all"));
        app.session = crate::session::Session::Cod4(Box::new(c));
        crate::tests::console_lines_are_chat(&mut app);
    }

    /// Pumps `play-1.7-spec.txt` with no install, `each` after a frame of 50 ms, while it returns
    /// true.
    fn pump_spectator(mut each: impl FnMut(i32, bool, &mut Cod4Client) -> bool) {
        let text = std::fs::read_to_string(format!("{FIXTURES}/play-1.7-spec.txt")).unwrap();
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let Some((mut r, _)) = Renderer::headless_sized(&fs, false, 1, (64, 64)) else {
            return;
        };
        let shell = crate::console::shell::Shell::cod4();
        let localized = vcod_common::localize::Localized::load(&fs, "english");
        let ui = crate::frontend::Ui::without_menus(&fs);
        let mut audio = crate::audio::AudioSystem::with_aliases(
            crate::audio::AudioOpts {
                enabled: false,
                volume: 1.0,
                rate: 44100,
            },
            Default::default(),
        );
        let mut fx = crate::fx::sim::FxSystem::new();
        let mut c = Cod4Client::new(
            Cod4Session::open_capture(&text).unwrap(),
            Default::default(),
        );
        let mut cam = FlyCamera::new(Vec3::ZERO, 0.0);
        for i in 0..2000 {
            let mut cx = ClientFrame {
                fs: &fs,
                home: &vcod_common::testing::home_of(&fs),
                shell: &shell,
                localized: &localized,
                audio: &mut audio,
                fx: &mut fx,
                ui: &ui,
                r: &mut r,
                console_open: false,
                time: f64::from(i) * 0.05,
                dt: 0.05,
            };
            let drawn = c.pump(&mut cx, &mut cam);
            if !each(i, drawn, &mut c) {
                return;
            }
        }
        panic!("the capture ran out");
    }

    /// Each name is warned of once.
    #[test]
    fn an_entity_without_a_model_draws_nothing() {
        let mut named = HashSet::new();
        pump_spectator(|i, _, c| {
            assert_eq!(c.drawn.0, 0, "drew {:?}", c.drawn_names.borrow());
            named.extend(c.found.unknown.iter().cloned());
            if i < 599 {
                return true;
            }
            assert!(
                named.iter().any(|n| n.starts_with("body_mp_")),
                "asked for {named:?}"
            );
            assert_eq!(c.found.unknown, named);
            false
        });
    }

    /// cod4-map-cycle.md 6.1.
    #[test]
    fn a_new_level_and_a_new_life_start_over() {
        let hit = crate::play::cod4::CrosshairHit {
            client: 3,
            friendly: Some(true),
            dist_sq: 0.0,
            at: Vec3::ZERO,
        };
        let fades = crate::cod4_crosshair::NameFades::read(&Shell::cod4());
        let mut step = 0;
        pump_spectator(|_, drawn, c| {
            if !drawn {
                return true;
            }
            let now = c.render_time;
            let quake = crate::play::quake::Quake {
                scale: 1.0,
                duration_ms: 10_000.0,
                radius: 1e6,
                ..Default::default()
            };
            let shakes =
                |c: &mut Cod4Client| c.level.quakes.shake(now, Vec3::ZERO, false).0 != [0.0; 3];
            step += 1;
            match step {
                1 => {
                    c.level.quakes.start(quake, now);
                    c.level.crosshair.scan(Some(&hit), 0.0, 1.0, now, &fades);
                }
                2 => {
                    assert!(shakes(c), "within the level");
                    let ((_, drawn), (_, yaw)) = (c.aim.unwrap(), c.cam_left.unwrap());
                    assert_ne!(yaw, drawn.y.to_radians(), "the frame's own shake");
                    assert_eq!(c.level.crosshair.sighting().0, 3);
                    c.level.spawn = Some(ViewOwner::life(0, -1));
                }
                3 => {
                    assert!(!shakes(c), "the last life's quake");
                    c.level.quakes.start(quake, now);
                    c.session.add_gamestate_for_test();
                }
                _ => {
                    assert!(!shakes(c), "the last level's quake");
                    assert_eq!(c.level.crosshair.sighting().0, 0, "its crosshair name");
                    return false;
                }
            }
            true
        });
    }

    /// cod4-client-perf.md 34.4.
    #[test]
    fn a_map_change_is_out_of_the_game_until_its_load_lands() {
        let text =
            std::fs::read_to_string(format!("{FIXTURES}/play-1.7-csb0-shooter.txt")).unwrap();
        let s = Cod4Session::open_capture(&text).unwrap();
        let mut c = Cod4Client::new(s, Default::default());
        c.view = Some((Vec3::ZERO, 0.0));
        let install = vcod_cod4::testing::cod4_install();
        if let Some(i) = &install {
            c.hud.load(i.home(), "mp_crash");
        }
        assert!(c.in_game());
        // no install there: the load fails, which lands it all the same
        let dir = tempfile::tempdir().unwrap();
        c.start_map_load(&dir.path().into(), "mp_crash".into());
        assert!(!c.in_game(), "in game while the map loads");
        let quads = c.map_load_quads((1280.0, 960.0)).expect("a loading screen");
        assert_eq!(!quads.is_empty(), install.is_some(), "the first frame");
        let t0 = Instant::now();
        let landed = loop {
            if let Some(done) = c.take_map_load() {
                break done;
            }
            assert!(t0.elapsed().as_secs() < 30, "the load never landed");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(landed.is_err());
        assert!(c.in_game());
    }

    /// Water, clouds and scrolling textures run on the drawn frame's time.
    #[test]
    fn a_frozen_demo_holds_the_drawn_frames_time() {
        let data = std::fs::read(format!("{FIXTURES}/../shots/creek_water.dm_1")).unwrap();
        let mut app = crate::tests::bare_app(Game::Cod4);
        let Some((r, _)) = Renderer::headless_sized(&app.fs, false, 1, (64, 64)) else {
            return;
        };
        app.renderer = Some(r);
        app.mode = crate::Mode::Cod2(FlyCamera::new(Vec3::ZERO, 0.0));
        let s = Cod4Session::play_demo(data, false).unwrap();
        let c = Cod4Client::new(s, Default::default());
        app.session = crate::session::Session::Cod4(Box::new(c));
        let step = std::time::Duration::from_millis(50);
        let mut wall = std::time::Duration::ZERO;
        let mut drawn = |freeze: &str| {
            app.shell.execute(&format!("set cl_freezeDemo {freeze}"));
            wall += step;
            let tick = crate::redraw::Tick {
                now: crate::frame_clock::tick(Instant::now(), Some(step)),
                dt: step.as_secs_f32(),
                elapsed: wall,
                time: wall.as_secs_f64(),
                local_ms: wall.as_secs_f64() * 1000.0,
                cull: crate::renderer::CullMode::On,
                blood: true,
                eject_brass: true,
                aspect: 1.0,
                widescreen: false,
            };
            app.cod2_frame(&tick, &mut Vec::new()).0.time
        };
        // one record a frame up to the first snapshot, the 256 archive rows among them
        let mut first = 0.0;
        for _ in 0..300 {
            first = drawn("1");
        }
        let held = [drawn("1"), drawn("1")];
        let on = drawn("0");
        crate::frame_clock::tick(Instant::now(), None);
        assert_eq!(held, [first; 2], "frozen");
        assert!(on > first && first > 1.0, "playing: {on} after {first}");
    }

    #[test]
    fn the_hands_tag_camera_moves_and_turns_the_drawn_view() {
        let text =
            std::fs::read_to_string(format!("{FIXTURES}/play-1.7-csb0-shooter.txt")).unwrap();
        let s = Cod4Session::open_capture(&text).unwrap();
        let mut c = Cod4Client::new(s, LevelParts::default());
        c.view = Some((Vec3::ZERO, 90.0));
        let ps = ViewPs {
            drawn_angles: Vec3::new(20.0, 90.0, 0.0),
            ..Default::default()
        };
        let mut cam = FlyCamera::new(Vec3::ZERO, 90.0);
        cam.pitch = -20f32.to_radians();
        // 10 degrees to the left and 2 units along the view.
        let camera = Mat4::from_translation(Vec3::X * 2.0) * Mat4::from_rotation_z(0.1745);
        let rest = crate::camera::basis(cam.yaw, cam.pitch);
        let axes = c.turn_to_camera(&ps, camera, &mut cam);
        assert!((cam.pos - rest.0 * 2.0).length() < 1e-4, "{}", cam.pos);
        let want = rest.0 * 0.1745f32.cos() - rest.1 * 0.1745f32.sin();
        let (forward, ..) = crate::camera::basis(cam.yaw, cam.pitch);
        assert!((forward - want).length() < 1e-4, "{forward} for {want}");
        assert!((axes.x_axis - want).length() < 1e-4);
        assert_eq!(c.view.unwrap().1, cam.yaw.to_degrees(), "the compass");
        assert!(c.view_roll.abs() > 1.0, "a turn off a lowered view rolls");
    }
}
