//! The client: every module and the window app (`Args`, `App`, `run`).
//! `main.rs` calls [`main`].

mod audio;
mod blob_shadow;
mod bloom;
mod camera;
mod clipboard;
mod clock_probe;
mod cod2_client;
mod cod2_front;
mod cod2_glow;
mod cod2_hud;
mod cod2_light;
mod cod2_names;
mod cod2_player_hud;
mod cod2_players;
mod cod2_scene;
mod cod2_viewmodel;
mod cod2_world_hud;
mod cod4_audio;
mod cod4_client;
mod cod4_crosshair;
mod cod4_damage;
mod cod4_dof;
mod cod4_fly;
mod cod4_front;
mod cod4_fx;
mod cod4_hud;
mod cod4_laser;
#[cfg(test)]
mod cod4_light_tests;
mod cod4_loading;
mod cod4_look;
mod cod4_menu;
mod cod4_names;
mod cod4_perf_drive;
mod cod4_radar;
mod cod4_scoreboard;
mod cod4_spotshadow;
mod cod4_sunshadow;
mod cod4_vehicles;
mod cod4_viewmodel;
mod cod4_waypoints;
mod config_file;
mod console;
mod corona;
mod dialog;
mod dlight;
mod edge_probe;
mod entities;
mod entity_light;
mod entity_material;
mod fatal;
mod flame_probe;
mod frame_clock;
mod frame_digest;
mod frame_prof;
mod frontend;
mod fx;
mod gamma;
#[cfg(any(test, feature = "testing"))]
mod harness;
mod head_icon;
#[cfg(test)]
mod hostile_files;
mod hud;
mod hud_text;
mod input_events;
mod light_flare;
mod lightmap_blocks;
mod live_frame;
mod loading;
mod marks;
mod offline_binds;
mod online_frame;
mod play;
mod post;
mod probe;
mod quick_chat;
mod quit;
mod redraw;
mod renderer;
mod retail_config;
mod scene_copy;
mod screen_blend;
mod screenshot;
mod session;
mod shadows;
mod sky;
mod soft_particles;
mod ssao;
mod start_game;
mod sun_flare;
mod sun_shafts;
mod tell;
mod texture_settings;
#[cfg(all(feature = "testing", not(test)))]
pub mod tools;
mod turret;
mod vehicle_probe;
mod video;
mod viewmodel;
mod voice;
mod voice_meter;

use anyhow::{Context, Result, anyhow, bail};
use clap::{CommandFactory, FromArgMatches, Parser};
use glam::Vec3;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use vcod_common::asset_source::{AssetSource, RawFile};
use vcod_common::fguard;
use vcod_common::game_dir::Home;
use vcod_common::net::Msec;
use vcod_common::net::msg::PsField;
use vcod_common::text::atoi_msvc;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

use vcod_common::mapworld::{self, MapWorld};
use vcod_common::movetrace::MoveWorld;
use vcod_common::pk3::{Pk3Fs, ServerPaks};
use vcod_common::{bsp, collision, mesh, net, pmove, props, weapon};

use camera::FlyCamera;
use renderer::{DynamicModelInstance, Renderer};
use tell::unopened;

/// Window title and the version every surface names: the main menu, the
/// console, F3, the log and a panic report.
const TITLE: &str = concat!("vcod ", env!("VCOD_VERSION"));

/// How long the window has neither moved nor changed its size when its place is kept.
const WINDOW_RESTS: Duration = Duration::from_millis(500);

/// How long the focus is gone when exclusive fullscreen is given up. An X11 key grab, as a volume
/// key's, takes it for as long as the key is held (`XI_FocusOut`, `NotifyGrab`).
const FOCUS_GONE: Duration = Duration::from_millis(250);

/// The GPU backend the renderer picked, once it has one.
static BACKEND: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn load_hud(fs: &Pk3Fs) -> Option<hud::Hud> {
    hud::Hud::new(fs)
        .inspect_err(|e| log::warn!("hud: {e}, disabling the on-screen HUD"))
        .ok()
}

/// The localized strings off `fs` in the player's language.
fn load_strings(fs: &Pk3Fs, shell: &console::shell::Shell) -> vcod_common::localize::Localized {
    let chosen = shell.cvar("cl_language").unwrap_or("");
    vcod_common::localize::Localized::load(fs, vcod_common::ui_menu::language_of(chosen))
}

/// CoDMP.exe 0x4a9b10, at start-up and each `vid_restart`: `cl_languagesavailable`, and a
/// `cl_language` whose strings load (front-end doc 1). CoD 1 only.
fn check_language(shell: &mut console::shell::Shell, fs: &Pk3Fs) {
    if fs.game() != vcod_common::game::Game::Cod1 {
        return;
    }
    let chosen = shell.cvar("cl_language").unwrap_or("").to_string();
    let (count, set) = vcod_common::ui_menu::check_language(fs, &chosen);
    if count == 0 {
        console::log::print(
            "^1ERROR: No languages available because no localized assets were found",
        );
    }
    shell.force("cl_languagesavailable", &count.to_string());
    if let Some(v) = set {
        shell.force("cl_language", &v);
    }
}

/// [`TITLE`] with the GPU backend, for the window title and the main menu.
fn version_tag() -> String {
    match BACKEND.get() {
        Some(b) => format!("{TITLE} ({b})"),
        None => TITLE.to_string(),
    }
}

#[derive(Parser)]
#[command(about = "Client and map viewer for Call of Duty 1.1 and 1.5, United Offensive, Call of Duty 2 and Call of Duty 4", version = env!("VCOD_VERSION"))]
struct Args {
    /// Map name, e.g. mp_pavlov
    map: Option<String>,
    /// List all maps found in the pk3 search path
    #[arg(long)]
    list: bool,
    /// Game install (holds main/). Defaults to $COD_DIR, else the executable's directory.
    #[arg(long, default_value_os_t = vcod_common::game_dir::default_game_dir())]
    game_dir: std::path::PathBuf,
    /// Write settings, downloads, demos, screenshots and logs into this folder, and read them there
    /// ahead of the install. Default: a folder of your own when the install takes no file.
    #[arg(long)]
    home: Option<std::path::PathBuf>,
    /// CoD1 and CoD2: the data directory under the install
    #[arg(long, default_value = "main")]
    mod_dir: String,
    /// Which game to start: cod1, uo (United Offensive), cod2 or cod4.
    /// Default: found from the files, or uo when the program's name contains
    /// uo.
    #[arg(long)]
    game: Option<vcod_common::game::GameFlag>,
    /// Load only the install's stock retail paks (the patch's numbered paks,
    /// their `localized_*` ones, UO's map pack) and ignore every other pk3:
    /// third-party maps, `zzz_*` mods, downloads. Downloads nothing, lists no
    /// mods, and Start New Server starts a `--vanilla` server. `vc_vanilla`
    /// reads 1.
    #[arg(long)]
    vanilla: bool,
    /// CoD4: start under a mod, `mods/<name>`, as a pick in the Mods menu
    /// does. A joined server's own `fs_game` wins.
    #[arg(long)]
    fs_game: Option<String>,
    /// Fly mode (`vcod <map>`): start at "x y z yaw [pitch]", the order and
    /// degrees the F3 overlay's camera line prints, instead of the first spawn
    #[arg(long, value_name = "X Y Z YAW [PITCH]", allow_hyphen_values = true, requires = "map",
          value_parser = FlyCamera::parse_view)]
    pos: Option<FlyCamera>,
    /// Start with the debug overlay visible (F3 toggles it at runtime)
    #[arg(long)]
    debug_overlay: bool,
    /// Turns on every beyond-retail graphics extra for this run (the `vc_*`
    /// cvars in `RTX_ON`). No ray is traced. The config keeps your own
    /// settings.
    #[arg(long)]
    rtx_on: bool,
    /// Headless: connect to a CoD server, dump the gamestate, then exit.
    /// The fixture modes write under the source checkout the binary was
    /// built from.
    #[arg(long)]
    net_probe: Option<String>,
    /// Headless, CoD2: play this `.dm_1` demo through the client's demo
    /// path and print what it parsed and drew, a line a second
    #[arg(long)]
    probe_demo: Option<std::path::PathBuf>,
    /// With --probe-demo: play it as `timedemo` does, 50 ms of demo a frame
    #[arg(long)]
    probe_timedemo: bool,
    /// Connect to a CoD server (ip:port) and join it through the stock team
    /// and weapon menus (CoD4: team and class); spectator is one of the team
    /// menu's choices
    #[arg(long)]
    connect: Option<String>,
    /// CoD4: watch a datagram capture (`cod4_probe`'s format, as the
    /// committed `crates/cod4/tests/fixtures/net/play-1.7-*.txt`) on its
    /// own clock, as its client saw it
    #[arg(long)]
    capture: Option<std::path::PathBuf>,
    /// Answer the stock team menu with this after --connect or the console's
    /// `connect`
    #[arg(long)]
    team: Option<String>,
    /// Answer the stock weapon menu with this weapon file name (e.g. m1carbine_mp)
    #[arg(long)]
    weapon: Option<String>,
    /// CoD4: answer the class menu with this response (e.g. assault_mp,0)
    #[arg(long)]
    class: Option<String>,
    #[command(flatten)]
    probe: probe::ProbeArgs,
    /// Run without sound (also what happens when no output device opens).
    #[arg(long)]
    no_audio: bool,
    /// `WxH`: a window of that size for this run, whatever `r_mode` and
    /// `r_fullscreen` say, a `vid_restart` included. Sets no cvar, so the
    /// saved config keeps its mode. `tools/cod4_perf.sh` passes its SIZE.
    #[arg(long, value_name = "WxH", value_parser = parse_window_size)]
    window: Option<(u32, u32)>,
    /// Master volume, 0.0 to 1.0: sets `mss_volume`, which the options
    /// screen's slider also sets and the config keeps (default 0.8).
    #[arg(long)]
    volume: Option<f32>,
    /// A console line to run once the window is up, repeatable, in order:
    /// `--exec "set nextdemo quit" --exec "set timedemo 1" --exec "demo x"`
    /// plays a demo as fast as it draws and quits at its end.
    #[arg(long)]
    exec: Vec<String>,
    /// As --exec, run once after the first frame that draws a game:
    /// `--connect ADDR --exec-in-game "record x"` records from the join.
    #[arg(long)]
    exec_in_game: Vec<String>,
    /// `"SECS LINE"`, repeatable, in order: a queue of console lines, each
    /// run SECS seconds after the one before it ran (the first after the
    /// --exec-in-game lines), noted in `VCOD_FRAME_PROFILE` as `# exec`
    /// lines. `tools/cod4_perf.sh`'s sweep toggles one setting a pass
    /// with it (docs/research/cod4-client-perf.md 25).
    #[arg(long)]
    exec_after: Vec<String>,
}

/// The flags only some games read, by clap id, and those games.
const GAME_FLAGS: [(&str, &[vcod_common::game::Game]); 8] = {
    use vcod_common::game::Game::{Cod1, Cod2, Cod4};
    [
        ("vanilla", &[Cod1]),
        ("list", &[Cod1]),
        ("mod_dir", &[Cod1, Cod2]),
        ("weapon", &[Cod1, Cod2]),
        ("probe_demo", &[Cod2]),
        ("fs_game", &[Cod4]),
        ("class", &[Cod4]),
        ("capture", &[Cod4]),
    ]
};

/// The flags given on the command line, for `check_flags`: `--mod-dir main`
/// names the default, which every game reads.
fn given(matches: &clap::ArgMatches) -> impl Fn(&str) -> bool {
    |id| {
        matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine)
            && !(id == "mod_dir"
                && matches.get_one::<String>(id).map(String::as_str) == Some("main"))
    }
}

/// The map every mode reads. `None` while `--connect` is between maps.
struct World {
    /// `None` once a renderer has loaded it: a rebuild reads it again, through `source`.
    bsp: Option<MapWorld>,
    /// Where a rebuild reads the map again.
    source: MapSource,
    /// The map's model count, its world and inline (brush) models.
    models: usize,
    /// The map's base name (`mp_carentan`), which a levelshot is named by.
    name: String,
    /// The fog a load with no server draws: CoD2 fly mode's `setExpFog`.
    fog: Option<net::FogParams>,
    /// A CoD4 map's own materials (`cod4_fly`), which the renderer draws
    /// with in place of the game's library.
    materials: Option<vcod_common::material::MaterialLib>,
    /// A joined CoD2 level's collision, which its snow is tested against.
    outdoor: Option<renderer::OutdoorSource>,
}

impl World {
    /// `keep` holds `bsp` for a renderer still to come, else only what a rebuild needs to read it
    /// again.
    fn new(name: String, bsp: MapWorld, keep: bool, source: MapSource) -> World {
        World {
            models: bsp.models.len(),
            bsp: keep.then_some(bsp),
            source,
            name,
            fog: None,
            materials: None,
            outdoor: None,
        }
    }
}

/// How a map is read again for a rebuilt renderer.
enum MapSource {
    /// A search path file, parsed as CoD1's `.bsp` or CoD2's `.d3dbsp`
    /// (fly mode's start).
    File { path: String, cod2: bool },
    /// `maps/mp/<map>.bsp` ([`read_map`]).
    Cod1(String),
    /// `maps/mp/<map>.d3dbsp`.
    Cod2(String),
    /// The map's zone under the server's search path (`cod4_fly::load`).
    Cod4 {
        map: String,
        at: cod4_fly::ServerPath,
    },
}

impl MapSource {
    fn read(&self, fs: &Pk3Fs, home: &Home) -> Result<MapWorld> {
        let file = |path: &str| fs.read(path).with_context(|| format!("cannot read {path}"));
        match self {
            MapSource::File { path, cod2 } => {
                let data = file(path)?;
                let mut bsp = match cod2 {
                    true => vcod_cod2::world::from_bytes(&data),
                    false => bsp::parse(&data),
                }
                .with_context(|| format!("cannot parse {path}"))?;
                bsp.name = path.clone();
                Ok(bsp)
            }
            MapSource::Cod1(map) => read_map(fs, map),
            MapSource::Cod2(map) => {
                let path = format!("maps/mp/{map}.d3dbsp");
                cod2_front::parse_map(&file(&path)?, &path).map(|(_, bsp)| bsp)
            }
            MapSource::Cod4 { map, at } => {
                cod4_fly::load_from(home, at, map, cod4_fly::Mode::Fly, None, None)
                    .map(|m| m.bsp)
                    .with_context(|| format!("cannot load CoD4 map '{map}'"))
            }
        }
    }
}

enum Phase {
    Connecting,
    Loading {
        /// Boxed to keep the variants a similar size.
        loader: Box<loading::MapLoader>,
        /// The pak on its way and its time left's estimates.
        download: Option<Box<(cod4_loading::Download, cod4_hud::connect::TimeLeft)>>,
        /// The last frame's screen, without the load bar.
        screen: Vec<hud::HudQuad>,
    },
    Live(Box<LivePhase>),
}

/// `loadingnewmap`: the map and game type the server is about to load, and whether the wait for it
/// shows yet.
struct ServerLoads {
    map: String,
    gametype: String,
    shown: bool,
}

impl ServerLoads {
    fn parse(oob: &str) -> Option<ServerLoads> {
        let mut words = oob.lines();
        (words.next()? == "loadingnewmap").then_some(())?;
        Some(ServerLoads {
            map: words.next()?.to_string(),
            gametype: words.next()?.to_string(),
            shown: false,
        })
    }
}

/// Everything `--connect` needs to draw a map.
struct LivePhase {
    world: collision::CollisionWorld,
    /// Configstring 7's weapons, for prediction.
    weapons: Vec<Option<weapon::WeaponDef>>,
    scene: entities::EntityScene,
    walk: play::walk::SnapshotWalk,
    events: play::events::SnapshotEvents,
    /// Our own ring's events already played off the prediction.
    predicted_events: play::events::PredictedEvents,
    /// `cl.serverTime`: entities, the HUD and the cmds run on it.
    clock: play::clock::ServerClock,
    last_loop_snap: Option<u32>,
    /// [`MapWorld::model_bounds`] of the map.
    model_bounds: Vec<(Vec3, Vec3)>,
    /// `ET_FX` replay timers (`fx::looped`).
    looped_fx: fx::looped::LoopedFx,
    missile_trails: fx::missile_trails::MissileTrails,
    /// UO wheel and tread dust marks (`fx::vehicle_trails`).
    vehicle_trails: fx::vehicle_trails::VehicleTrails,
    /// Last frame's `entity_pos`, what prediction clips (docs/research/cod11-player-clip.md).
    drawn_pos: HashMap<u32, Vec3>,
    /// Last frame's interpolated UO vehicle angles: a seat's prediction runs before this frame's
    /// entities are lerped (uo cgame 0x30036070 ahead of 0x3001f810).
    drawn_vehicle_angles: HashMap<u32, [f32; 3]>,
    /// A UO four-wheel's turn carried onto its riders' view.
    seat_turn: play::seat::FourWheelTurn,
    /// A UO gunner's eye lag.
    gunner_sway: play::seat::GunnerSway,
    /// UO's turret view sway, on state of its own (0x300dc9c0..0x300dca0c).
    turret_sway: play::seat::GunnerSway,
    /// Last frame's predicted sight fraction in a UO seat (`play::seat::own_body_drawn`).
    seat_frac: f32,
    seat_fade: play::seat::SeatFade,
    server_loads: Option<ServerLoads>,
}

/// `placed` is the map's props, `weapons_cs` configstring 7.
fn live_phase(
    fs: &Pk3Fs,
    bsp: &MapWorld,
    placed: &props::Placed,
    weapons_cs: &str,
    p: &net::protocol::Cod1Wire,
) -> Result<Phase> {
    let world = client_world(fs, bsp, placed)?;
    Ok(Phase::Live(Box::new(LivePhase {
        model_bounds: bsp.model_bounds(),
        clock: play::clock::ServerClock::new(play::clock::Rules::cod1(p)),
        ..LivePhase::new(world, live_weapons(fs, weapons_cs))
    })))
}

/// What `CM_LoadMap` (CoDMP.exe 0x419c90) loads for the cgame. `placed` is decoded once for it and
/// the renderer's props (`Renderer::load_world_placed`).
fn client_world(
    fs: &Pk3Fs,
    bsp: &MapWorld,
    placed: &props::Placed,
) -> Result<collision::CollisionWorld> {
    // Predict as the retail Windows client does, not as the server, and as
    // the install's own exe (UO's builds some patches otherwise).
    let build = vcod_common::patch::TraceBuild::client(net::protocol::install_protocol(fs));
    let world = collision::CollisionWorld::try_with_statics(bsp, &placed.static_models(), build)?;
    // A brush model clips only through its snapshot entity
    // (`pmove::movers::SnapshotMovers::place`), as retail's cgame meets it.
    for model in 1..world.model_count() {
        world.set_model_linked(model, false);
    }
    Ok(world)
}

/// Read once per cgame: it parses configstring 7 in its weapon setup (0x3000ef10) and
/// `CG_ConfigStringModified` has no case for it.
fn live_weapons(fs: &Pk3Fs, weapons_cs: &str) -> Vec<Option<weapon::WeaponDef>> {
    vcod_common::weapon_table::from_configstring(fs, weapons_cs)
}

impl LivePhase {
    fn new(world: collision::CollisionWorld, weapons: Vec<Option<weapon::WeaponDef>>) -> LivePhase {
        LivePhase {
            world,
            weapons,
            scene: entities::EntityScene::new(),
            walk: play::walk::SnapshotWalk::default(),
            events: play::events::SnapshotEvents::default(),
            predicted_events: play::events::PredictedEvents::default(),
            clock: play::clock::ServerClock::default(),
            last_loop_snap: None,
            model_bounds: Vec::new(),
            looped_fx: fx::looped::LoopedFx::default(),
            missile_trails: fx::missile_trails::MissileTrails::default(),
            vehicle_trails: fx::vehicle_trails::VehicleTrails::default(),
            drawn_pos: HashMap::new(),
            drawn_vehicle_angles: HashMap::new(),
            seat_turn: play::seat::FourWheelTurn::default(),
            gunner_sway: play::seat::GunnerSway::default(),
            turret_sway: play::seat::GunnerSway::default(),
            seat_frac: 0.0,
            seat_fade: play::seat::SeatFade::default(),
            server_loads: None,
        }
    }

    /// An in-game `vid_restart`'s fresh cgame: the collision map and `cl.serverTime` stay, the rest
    /// starts over and configstring 7 is parsed again (docs/research/cod11-front-end.md section 17,
    /// "The cgame restart").
    fn restart_cgame(self, weapons: Vec<Option<weapon::WeaponDef>>) -> LivePhase {
        LivePhase {
            clock: self.clock,
            model_bounds: self.model_bounds,
            ..LivePhase::new(self.world, weapons)
        }
    }
}

enum Mode {
    /// The main menu, or the full-screen console when no menu is up, as retail's is when
    /// disconnected.
    Idle,
    /// `vcod <map>`: a free camera over a CoD1, CoD2 or CoD4 map, no server.
    Fly(FlyCamera),
    /// A CoD2 or CoD4 session (`App::session`): the camera follows its frames, or flies until the
    /// first one.
    Session(FlyCamera),
    /// The client joins through the stock menus and plays or spectates as the snapshot says.
    Online(Box<OnlineGame>),
}

/// A CoD1 or UO server joined, or a demo of one.
struct OnlineGame {
    net: net::NetClient<net::UdpTransport>,
    phase: Phase,
    /// Apart from the other two: a frame's steps change it while they hold `net`'s snapshots and
    /// `phase`'s map.
    player: LocalPlayer,
}

/// What this client's player does, sees and answers.
struct LocalPlayer {
    cam: FlyCamera,
    input: play::input::PlayInput,
    cmd_clock: play::cmds::CmdClock,
    cmd_ring: play::cmds::CmdRing,
    predictor: play::predict::Predictor,
    view: play::view::OnlineView,
    join: play::join::Join,
}

impl Mode {
    /// The offline viewer's stay; a game (CoD1, or CoD2 in docs/research/cod2-sound.md section 9)
    /// stops them.
    fn keeps_sounds_on_vid_restart(&self) -> bool {
        matches!(self, Mode::Fly(_))
    }

    /// No game's frame runs, so nothing in it steps the audio.
    fn menu_sounds(&self) -> bool {
        match self {
            Mode::Idle => true,
            Mode::Online(online) => !matches!(online.phase, Phase::Live(_)),
            Mode::Fly(_) | Mode::Session(_) => false,
        }
    }
}

/// The free camera's frame once its view is set, `Mode::Fly`'s and `Mode::Session`'s alike.
struct ViewTail<'a> {
    fs: &'a Pk3Fs,
    shell: &'a console::shell::Shell,
    audio: &'a mut audio::AudioSystem,
    fx: &'a mut fx::sim::FxSystem,
    session: &'a mut session::Session,
    r: &'a mut Renderer,
    time: f64,
    dt: f32,
    aspect: f32,
    cull: renderer::CullMode,
}

impl ViewTail<'_> {
    /// `view` is the draw's angles, fov and view weapon, `fly_fov` the camera's own; `fx_ms` takes
    /// the effects' time.
    fn run(
        self,
        cam: &FlyCamera,
        view: session::DrawView,
        fly_fov: f32,
        hud_quads: &mut Vec<hud::HudQuad>,
        fx_ms: &mut f32,
    ) -> (renderer::Frame, Option<renderer::VmDraw>) {
        let ViewTail {
            fs,
            shell,
            audio,
            fx,
            session,
            r,
            time,
            dt,
            aspect,
            cull,
        } = self;
        let session::DrawView {
            yaw: draw_yaw,
            pitch: draw_pitch,
            roll: draw_roll,
            fov: world_fov,
            vm: cod2_vm,
        } = view;
        let (cam_forward, cam_right, cam_up) = camera::basis(draw_yaw, draw_pitch);
        // u32::MAX: no entity pinned to the camera.
        audio.set_listener(cam.pos, cam_forward, cam_right, cam_up, u32::MAX);
        let fx_t0 = Instant::now();
        let mut prof = frame_prof::span(frame_prof::Stage::FxStep);
        // The fly mode's elements collide with nothing.
        let world = match &*session {
            session::Session::Cod2(c) => {
                (c.session.as_deref().and_then(|s| s.world())).map(|w| w as &dyn fx::sim::FxWorld)
            }
            session::Session::Cod4(c) => {
                (c.session.world()).map(|w| &*w.clip as &dyn fx::sim::FxWorld)
            }
            session::Session::Cod1 | session::Session::Cod4Menu(_) => None,
        };
        fx.step(dt, time, world);
        if session.live() {
            // Delayed `playfx` and the hits the step raised.
            fx.spawn_chained(fs, time);
            if let Some(c) = session.cod4_mut() {
                c.play_fx_bodies(fx);
            }
        }
        prof.next(frame_prof::Stage::Sound);
        audio.step(&session.entity_positions(), &session.entity_angles());
        prof.next(frame_prof::Stage::FxDraw);
        let view_proj =
            if (draw_yaw, draw_pitch, draw_roll, world_fov) == (cam.yaw, cam.pitch, 0.0, fly_fov) {
                cam.view_proj(fly_fov, aspect)
            } else {
                camera::view_proj_from(cam.pos, draw_yaw, draw_pitch, draw_roll, world_fov, aspect)
            };
        let angles = (draw_yaw, draw_pitch, draw_roll);
        let mut quads = session.scene_sprites(view_proj, angles, r.screen_size());
        // `fx_draw 0` runs the effects and draws none of them, CoD4's `fx_enable 0` neither
        let cod4 = session.cod4_mut().is_some();
        let fx_enabled = !cod4 || shell.cvar_bool("fx_enable");
        let draw_fx = fx_enabled && shell.cvar_bool("fx_draw") && scene_only().is_none();
        if draw_fx {
            quads.extend(fx.build_quads(cam.pos, cam_right, cam_up, time));
        }
        let shader_time = session.demo_time().unwrap_or(time);
        r.set_fx_quads(fs, quads, shader_time);
        if let Some(l) = session.cod4_mut().and_then(|c| c.laser) {
            let cam_fwd = cam_up.cross(cam_right);
            r.set_laser(fs, &l, (cam.pos, cam_fwd, cam_right, cam_up));
        }
        if draw_fx && let Some(c) = session.cod2_mut() {
            c.draw.draw_effects(&fx.models(time), fs, r);
        }
        // CoD2's snow (fx::cod2_cloud), tested against the map's roofs
        let clouds = match draw_fx {
            true => fx.clouds(cam.pos, cam_right, cam_up, time),
            false => Default::default(),
        };
        r.set_fx_clouds(fs, session.map_name(), &clouds, time);
        let (marks, cg_marks) = (fx.take_marks(time), shell.cvar_bool("cg_marks"));
        if let Some(c) = session.cod4_mut() {
            c.mark_entities(fs, if cg_marks { &marks } else { &[] }, time, r);
        }
        r.set_marks(fs, &marks, &[], time, cg_marks);
        let mut lights = fx.lights(cam.pos, time);
        // CoD4's is at most 4 (iw3mp.exe 0x62b34d); CoD2's shaders take no more.
        let limit = || shell.cvar_i32("r_dlightLimit").clamp(0, 4) as usize;
        if let Some(c) = session.cod2_mut() {
            // `R_AddLightToScene` (Mac 0xc51ba): the entities' come first.
            lights.truncate(limit().saturating_sub(c.draw.lights));
        } else if cod4 {
            // `r_fullbright` adds no light (0x61a641)
            let lit = fx_enabled && !shell.cvar_bool("r_fullbright");
            let most = if lit { limit() } else { 0 };
            lights = cod4_fx::drawn_lights(lights, cam.pos, view_proj, most);
        }
        r.set_fx_lights(&lights);
        drop(prof);
        *fx_ms = fx_t0.elapsed().as_secs_f32() * 1000.0;
        // CoD2's waypoints and head icons, CoD4's crosshair, under the 2D HUD.
        session.world_hud(hud_quads, view_proj, angles, r.screen_size(), shell);
        (
            renderer::Frame {
                view_proj,
                eye: cam.pos,
                fwd: cam_forward,
                up: Vec3::Z,
                time: shader_time,
                fov_x: world_fov,
                aspect: r.aspect(),
                cull,
                hud_lines: Vec::new(),
            },
            cod2_vm,
        )
    }
}

/// `VCOD_SCENE_ONLY` for a demo, which turns no cheats on; read once. `Some` is `fx_draw 0`, and
/// true, its value `1`, no 2D either; `hud` keeps the 2D.
fn scene_only() -> Option<bool> {
    static OFF: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| match std::env::var("VCOD_SCENE_ONLY").as_deref() {
        Ok("1") => Some(true),
        Ok("hud") => Some(false),
        _ => None,
    })
}

/// A free function because the caller holds the renderer borrowed out of `App`.
fn hud_lines(
    mode: &Mode,
    // `Mode::Session`'s camera tag: the game the session plays.
    cam_tag: &str,
    stats: &hud_text::HudStats,
    // (build_instances, render, fx step+build_quads) ms
    cpu_ms: (f32, f32, f32),
    // (particles, pending marks, lights)
    fx_counts: (usize, usize, usize),
    // (hud quads, hud build+upload ms); zeros outside Online
    hud_counts: (usize, f32),
    audio: audio::AudioStats,
    r: &Renderer,
) -> Vec<String> {
    let fps = if stats.dt_smooth > 0.0 {
        1.0 / stats.dt_smooth
    } else {
        0.0
    };
    let (build_ms, render_ms, fx_ms) = cpu_ms;
    let mut lines = vec![
        version_tag(),
        format!(
            "fps {fps:5.1}  ({:5.2} ms, worst {:5.1})",
            stats.dt_smooth * 1000.0,
            stats.worst_ms
        ),
        format!("cpu ms: build {build_ms:5.2}  render {render_ms:5.2}"),
    ];
    let (fx_particles, _, fx_lights) = fx_counts;
    let marks = r.mark_count();
    lines.push(format!(
        "fx p{fx_particles} m{marks} l{fx_lights} {fx_ms:.2}ms"
    ));
    let (draws, insts, bones) = r.debug_counts();
    let lod = r.lod_counts();
    lines.push(format!(
        "draw: world {draws}  inst {insts}  bones {bones}  lod {}/{}/{} gone {} tris {}",
        lod.per_lod[0], lod.per_lod[1], lod.per_lod[2], lod.gone, lod.tris
    ));
    lines.push(r.ssao_line());
    lines.push(r.sun_shadow_line());
    lines.push(r.spot_shadow_line());
    let vc = r.vis_counts();
    lines.push(format!(
        "vis: {} cells {}/{} soups {}/{} tris {}/{} props {}/{} occ {} {}  {:.2}ms",
        vc.mode.map_or("-".to_string(), |m| m.to_string()),
        vc.cells.0,
        vc.cells.1,
        vc.soups.0,
        vc.soups.1,
        vc.tris.0,
        vc.tris.1,
        vc.props.0,
        vc.props.1,
        vc.occluders,
        vc.portals_occluded,
        vc.gather_ms
    ));
    let (hud_quads, hud_ms) = hud_counts;
    lines.push(format!("hud q{hud_quads} {hud_ms:.2}ms"));
    let (stage_draws, dlight_draws, dropped, warns) = r.shader_stats();
    lines.push(format!(
        "shader: sky {}  stages {stage_draws}  dlight {dlight_draws}  dropped {dropped}  warns {warns}",
        r.sky_name().unwrap_or("none")
    ));
    lines.push(format!("fog: {}", r.fog_debug()));
    if let Some(line) = r.shadow_debug() {
        lines.push(line);
    }
    lines.push(format!(
        "audio v{} plays {} miss {} cull {} drop {} steal {} {:.2}ms",
        audio.voices,
        audio.plays,
        audio.misses,
        audio.culled,
        audio.drops,
        audio.steals,
        audio.step_ms
    ));
    let cam_line = |tag: &str, pos: Vec3, yaw: f32, pitch: f32| {
        format!(
            "{tag}: {:6.0} {:6.0} {:5.0}  yaw {:4.0} pitch {:3.0}",
            pos.x,
            pos.y,
            pos.z,
            yaw.to_degrees(),
            pitch.to_degrees()
        )
    };
    match mode {
        Mode::Idle => {}
        Mode::Fly(cam) => lines.push(cam_line("fly", cam.pos, cam.yaw, cam.pitch)),
        Mode::Session(cam) => lines.push(cam_line(cam_tag, cam.pos, cam.yaw, cam.pitch)),
        Mode::Online(online) => {
            let OnlineGame { net, phase, player } = &**online;
            let LocalPlayer { cam, predictor, .. } = player;
            lines.push(cam_line("online", cam.pos, cam.yaw, cam.pitch));
            let error = predictor.drawn_error();
            lines.push(format!(
                "pred {} miss {} err {:.1}",
                if error.is_some() { "on" } else { "off" },
                predictor.misses,
                error.unwrap_or(0.0)
            ));
            let lan = net.transport().is_lan();
            lines.push(format!(
                "{}  {:?}",
                net.meter.line(Instant::now(), lan),
                net.state()
            ));
            if let (Phase::Live(live), Some(snap)) = (phase, net.snapshots().newest()) {
                lines.push(live.clock.line(snap.server_time));
            }
            if let Some(snap) = net.snapshots().newest() {
                lines.push(format!(
                    "snap: ents {}  players {}  age {:3} ms",
                    snap.entities.len(),
                    snap.clients.len(),
                    net.snapshot_age().as_millis()
                ));
            }
        }
    }
    lines
}

/// The client binary's entry point (`src/main.rs`).
pub fn main() -> Result<()> {
    vcod_common::laps::steady_heap();
    match std::panic::catch_unwind(run) {
        Ok(ran) => ran.inspect_err(|e| fatal::end(&format!("Error: {e:?}"), &format!("{e:#}"))),
        // The hook logged it, and vcod could not go on.
        Err(p) => {
            let why = vcod_common::contain::message(&*p);
            let shown = format!("vcod hit a bug and had to end: {why}");
            fatal::end(&shown, &shown);
            std::panic::resume_unwind(p)
        }
    }
}

fn run() -> Result<()> {
    let started = Instant::now();
    console::log::init();
    frame_digest::init();
    frame_prof::init();
    let matches = Args::command().get_matches();
    let mut args = Args::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    log::info!("{TITLE}{}", if args.vanilla { " (vanilla)" } else { "" });
    fatal::install_hook();
    let _console = vcod_common::os::no_quick_edit();
    // Flags no player gives by hand.
    if args.list || args.no_audio || args.net_probe.is_some() || args.probe_demo.is_some() {
        fatal::set_scripted();
    }
    quit::install();
    use vcod_common::game::Game;
    let flag_given = |id| matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine);
    let chosen = vcod_common::game_dir::chosen_by(flag_given("game_dir"));
    let mod_dir = flag_given("mod_dir").then_some(args.mod_dir.as_str());
    let program = std::env::args_os().next().unwrap_or_default();
    let (game, mod_dir) =
        vcod_common::game::pick(args.game, mod_dir, &program, &args.game_dir, chosen)?;
    args.mod_dir = vcod_common::game_dir::spelled(&args.game_dir, &mod_dir);
    fatal::playing(|p| p.game = game.title());
    vcod_common::game::check_flags(&GAME_FLAGS, game, given(&matches))?;
    if args.net_probe.is_some() {
        // The CoD2 and CoD4 probes read only these; the rest are CoD1's.
        let read: Option<&[&str]> = match game {
            Game::Cod4 => Some(&["probe_team", "probe_secs"]),
            Game::Cod2 => Some(&["probe_team", "probe_weapon", "probe_secs"]),
            _ => None,
        };
        if let Some(read) = read {
            let unread = probe::ProbeArgs::unread(&matches, read);
            anyhow::ensure!(
                unread.is_empty(),
                "{} not read by the {game:?} --net-probe",
                unread.join(", ")
            );
        }
    }
    if let Some(addr) = args.connect.as_ref().filter(|_| args.net_probe.is_none()) {
        vcod_common::laps::begin_load_at(format!("{game:?} start --connect {addr}"), started);
    }
    let home = Home::choose(&args.game_dir, game, &args.mod_dir, args.home.as_deref())?;
    log::info!("{home}");
    args.home = home.folder().map(std::path::Path::to_path_buf);
    // Where 1.1's `main/codkey` sits (`net::cdkey`).
    home.adopt("main/codkey");
    net::cdkey::set_install(home.root());
    // Where the CD key menus save the key the registry would hold.
    if let Some(dir) = vcod_common::game_dir::user_dir() {
        net::cdkey::set_config_dir(dir);
    }
    // Where a CoD4 join reads and writes its profile's stats.
    if game == Game::Cod4 {
        home.adopt("players/profiles");
    }
    play::cod4_profile::set_context(home.root(), args.fs_game.as_deref().unwrap_or(""));
    // `vcod <map>` on CoD2 flies over it: no server, probe or list.
    let cod2_fly = game == Game::Cod2
        && args.map.is_some()
        && args.connect.is_none()
        && args.net_probe.is_none()
        && !args.list;
    // CoD4 flies over a stock map's zone, or watches a capture or a server over the map its
    // gamestate names.
    let cod4_watch = game == Game::Cod4
        && (args.capture.is_some() || args.connect.is_some())
        && args.net_probe.is_none()
        && !args.list;
    let cod4_fly = game == Game::Cod4
        && args.map.is_some()
        && !cod4_watch
        && args.net_probe.is_none()
        && !args.list;
    let cod2_connect =
        game == Game::Cod2 && args.connect.is_some() && args.net_probe.is_none() && !args.list;
    if game == Game::Cod2
        && let Some(path) = &args.probe_demo
    {
        vcod_cod2::model::register();
        let dir = args.game_dir.join(&args.mod_dir);
        let dirs = home.search(game, &args.mod_dir, None);
        let fs = Pk3Fs::open_dirs(game, dirs, None, false)
            .with_context(|| format!("cannot open game data in {}", dir.display()))?;
        return play::cod2::demo_probe(path, &fs, args.probe_timedemo);
    }
    if game == Game::Cod4
        && let Some(addr) = &args.net_probe
    {
        let addr = std::net::SocketAddr::V4(net::master::resolve_blocking(addr)?);
        let cp = vcod_cod4::net::conn::Cp::Iwds(vcod_common::game_dir::main_dir(&args.game_dir));
        // Headless, a team that plays takes a class even with none named.
        let team = args.team.clone().or(args.probe.probe_team.clone());
        let class = args.class.clone().or_else(|| {
            team.as_deref()
                .filter(|t| *t != "spectator")
                .map(|_| play::cod4_menus::DEFAULT_CLASS.to_string())
        });
        let join = play::cod4_menus::Join { team, class };
        return play::cod4::probe(
            addr,
            args.probe.probe_secs,
            "vcodprobe",
            cp,
            join,
            Some(&home),
        );
    }
    if game == Game::Cod2
        && let Some(addr) = &args.net_probe
    {
        vcod_cod2::model::register();
        let dir = args.game_dir.join(&args.mod_dir);
        let dirs = home.search(game, &args.mod_dir, None);
        let fs = Pk3Fs::open_dirs(game, dirs, None, false)
            .with_context(|| format!("cannot open game data in {}", dir.display()))?;
        let join = args.probe.probe_team.clone().map(|team| play::cod2::Join {
            team,
            weapon: args.probe.probe_weapon.clone(),
        });
        return play::cod2::probe(addr, args.probe.probe_secs, &fs, &home, join);
    }
    // Bare `vcod --game cod2` opens CoD2's main menu (frontend::cod2).
    let cod2_menu = game == Game::Cod2
        && args.map.is_none()
        && args.connect.is_none()
        && args.net_probe.is_none()
        && !args.list;
    // `--list` is refused by then (`GAME_FLAGS`).
    let cod2 = cod2_fly || cod2_connect || cod2_menu;
    // Bare `vcod` on a CoD4 install opens 1.7's main menu (cod4_front).
    let cod4_menu = game == Game::Cod4
        && args.map.is_none()
        && !cod4_watch
        && args.net_probe.is_none()
        && !args.list;

    let dir = args.game_dir.join(&args.mod_dir);

    if let Some(addr) = &args.net_probe
        && args.probe.probe_clock
    {
        return clock_probe::run(addr, args.probe.probe_secs, args.probe.probe_cmd_ms);
    }
    if let (Some(addr), Some(mode)) = (&args.net_probe, args.probe.probe_edge) {
        return edge_probe::run(addr, mode, args.probe.probe_secs, args.probe.probe_cmd_ms);
    }
    if let Some(addr) = &args.net_probe {
        // Sound cue resolution needs the game data, the wire-level prints do
        // not, so a failed open only costs the audio line.
        let dirs = home.search(game, &args.mod_dir, None);
        let fs = match Pk3Fs::open_dirs(game, dirs, None, args.vanilla) {
            Ok(fs) => Some(fs),
            Err(e) => {
                log::warn!(
                    "cannot open game data in {} ({e:#}); the probe will not resolve sound aliases",
                    dir.display()
                );
                None
            }
        };
        return probe::probe(addr, args.probe, fs.as_ref());
    }

    vcod_common::game_dir::check_install(&args.game_dir, game, &args.mod_dir, chosen)?;
    let mut fs = if cod4_fly || cod4_watch || cod4_menu {
        cod4_fly::open_fs(&home, args.fs_game.as_deref(), args.map.as_deref())
    } else {
        if cod2 {
            vcod_cod2::model::register();
            vcod_common::iwi::load_wavelet_tables(&args.game_dir);
        }
        let dirs = home.search(game, &args.mod_dir, None);
        Pk3Fs::open_dirs(game, dirs, None, args.vanilla)
    }
    .with_context(|| format!("cannot open game data in {}", dir.display()))?;

    if args.list {
        for name in fs.find_maps() {
            println!("{name}");
        }
        return Ok(());
    }

    let sent = fs.distrusted();
    if sent > 0 {
        let file = vcod_common::pk3::sent::FILE;
        console::log::print(&format!(
            "{sent} of your paks came from servers, see main/{file}"
        ));
    }

    let wrong_patch = match game {
        Game::Cod1 => net::protocol::patch_warning_of(fs.paks()),
        _ => vcod_common::game_dir::patch_warning(&args.game_dir, game),
    };

    let own_dir = home.write(&args.mod_dir);
    let main_config = home.adopt(std::path::Path::new(&args.mod_dir).join(CONFIG_FILE));
    if cod2 {
        home.adopt(std::path::Path::new(&args.mod_dir).join("players"));
    }
    // CoD2's config is the active profile's, seeded from the mod directory's until the profile has
    // one of its own (cod2-fonts-menus.md 4.1).
    let profile = cod2
        .then(|| frontend::profiles::active_profile(&own_dir.join("players")))
        .flatten();
    // CoD4's too, seeded from the `config_mp.cfg` 1.7 wrote there until vcod has written its own
    // (cod4-front-end.md 3).
    let cod4_profile = (game == Game::Cod4)
        .then(|| play::cod4_menus::front::active_profile(home.root()))
        .flatten()
        .and_then(|p| play::cod4_menus::front::profile_dir(home.root(), &p));
    let config_path = match (&profile, &cod4_profile) {
        (Some(p), _) => own_dir.join("players").join(p).join(CONFIG_FILE),
        (None, Some(d)) => d.join(CONFIG_FILE),
        (None, None) => main_config.clone(),
    };
    let mut shell = console::shell::Shell::of(game);
    let retail_config = cod4_profile
        .as_ref()
        .map(|d| d.join("config_mp.cfg"))
        .filter(|p| p.exists());
    let mut config = config_file::ConfigFile::new(config_path);
    let own_config = config.read();
    let had_config = own_config.is_some();
    let config_name = match (had_config, &retail_config) {
        (false, Some(_)) => "config_mp.cfg",
        _ => CONFIG_FILE,
    };
    let config_text = own_config.or_else(|| read_config(&retail_config.unwrap_or(main_config)));
    if let Some(text) = &config_text {
        let dirs = exec_dirs(config.path(), &home, &args.mod_dir);
        let mut read = |file: &str| exec_text(&fs, &dirs, file, console::shell::Origin::Config);
        run_config(&mut shell, config_name, text, &mut read);
    }
    let uo = game == Game::Cod1 && net::protocol::install_protocol(&fs).is_uo();
    // The retail game's stays in the install, a profile's came along.
    let beside_retail = match &profile {
        Some(_) => config.path().to_path_buf(),
        None => dir.join(CONFIG_FILE),
    };
    let retail = config_text.is_none()
        && game != Game::Cod4
        && retail_config::take(&mut shell, &beside_retail, uo);
    if retail {
        config.mark();
    }
    shell.use_stock_binds(game, uo, config_text.is_some() || retail);
    if fs.vanilla() {
        shell.set_rom("vc_vanilla", "1");
    }
    shell.register_aa_samples();
    shell.register_depth_prepass(game != Game::Cod1);
    if game == Game::Cod1 {
        shell.latch_video_mode();
    }
    if game == Game::Cod4 {
        shell.register_cod4_options();
    }
    if game == Game::Cod1 && !net::protocol::install_protocol(&fs).is_v1() {
        shell.register_browser_filters(uo);
    }
    if game == Game::Cod2 {
        shell.use_cod2_cvars();
        if let Some(p) = &profile {
            shell.execute(&format!("set com_playerProfile \"{p}\""));
        }
    }
    // `cl_language` registers after the config ran, taking its value.
    shell.apply_latched();
    check_language(&mut shell, &fs);
    // vcod's old defaults a config still holds go (cod11-console.md 8).
    let (reset, upgraded) = shell.upgrade_config(game, uo);
    for name in &reset {
        log::info!(
            "{CONFIG_FILE}: {name} was an old vcod default, now {:?}",
            shell.cvar(name).unwrap_or("")
        );
    }
    if upgraded && had_config {
        config.mark();
        config.flush(&shell);
    }
    let unsaved = config.check_folder();
    if let Some(v) = args.volume {
        shell.execute(&format!("set mss_volume {v}"));
    }
    if args.rtx_on {
        for (name, value) in RTX_ON {
            shell.set_for_run(name, value);
        }
    }

    // The join runs beside the window, which draws the connect screen meanwhile.
    let mut cod4_loading = None;
    let cod4_session = match (&args.capture, &args.connect) {
        _ if !cod4_watch => None,
        (Some(path), _) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            Some(play::cod4::Cod4Session::open_capture(&text)?)
        }
        (None, Some(addr)) => {
            let addr = std::net::SocketAddr::V4(net::master::resolve_blocking(addr)?);
            // `cl_allowDownload` and `cl_wwwDownload`, on by default as
            // 1.7's (cod4-handshake.md 11).
            let allow = shell.cvar_bool("cl_allowDownload");
            let www = shell.cvar_bool("cl_wwwDownload");
            let join = cod4_loading::Loader::start(cod4_loading::JoinArgs {
                addr,
                info: shell.userinfo(),
                join: play::cod4_menus::Join {
                    team: args.team.clone(),
                    class: args.class.clone(),
                },
                home: home.clone(),
                allow_download: allow,
                www_download: www,
                max_packets: shell.cvar_i32("cl_maxpackets"),
            });
            cod4_loading = Some(join.with_hud(&home));
            None
        }
        (None, None) => None,
    };
    let net_client = match &args.connect {
        Some(_) if cod2_connect || cod4_watch => None,
        Some(addr) => {
            let mut net = net::NetClient::connect_from(addr, net::protocol::install_protocol(&fs))
                .with_context(|| format!("cannot open a socket to {addr}"))?;
            net.set_userinfo(shell.userinfo());
            Some(net)
        }
        None => None,
    };

    // Fly and walk load their map here; a join loads the one its gamestate names.
    let map_arg = match &cod4_session {
        Some(s) => Some(s.map_name().context("cod4: no mapname in serverinfo")?),
        None if cod2_connect => None,
        None => args.map.clone(),
    };
    let mut cod4_map = None;
    let local = if (cod4_fly || cod4_watch)
        && let Some(map) = map_arg.as_deref()
    {
        let ents = cod4_session.as_ref().map(|s| s.entity_assets());
        // The mod's zone and iwds load before the map (cod4-fastfile.md 13).
        let at = match &cod4_session {
            Some(s) => s.server_path(),
            None => cod4_fly::ServerPath::of_mod(args.fs_game.as_deref()),
        };
        // Under a mod the level's `usermaps/<map>/` iwds join it too.
        if cod4_session.is_some() || at.fs_game.is_some() {
            fs = cod4_fly::open_level_fs(&home, &at, Some(map))?;
        }
        let mode = ents
            .as_ref()
            .map_or(cod4_fly::Mode::Fly, cod4_fly::Mode::Session);
        let mut c = cod4_fly::load_from(&home, &at, map, mode, None, None)
            .with_context(|| format!("cannot load CoD4 map '{map}'"))?;
        for (path, wav) in std::mem::take(&mut c.sound_files) {
            fs.overlay(&path, wav);
        }
        let bsp = std::mem::take(&mut cod4_map.insert(c).bsp);
        let source = MapSource::Cod4 {
            map: map.to_string(),
            at,
        };
        Some((map.to_string(), bsp, source))
    } else if net_client.is_none()
        && let Some(map) = map_arg.as_deref()
    {
        let Some(path) = fs.resolve_map(map) else {
            use vcod_common::game_dir::{no_such_map, uo_map_hint};
            let hint = uo_map_hint(&args.game_dir, &args.mod_dir);
            bail!(no_such_map(map, fs.find_maps(), hint));
        };
        let t0 = Instant::now();
        let data = fs
            .read(&path)
            .with_context(|| format!("cannot read {path}"))?;
        let mut bsp = if cod2 {
            vcod_cod2::world::from_bytes(&data)
        } else {
            bsp::parse(&data)
        }
        .with_context(|| format!("cannot parse {path}"))?;
        bsp.name = path.clone();
        // A viewer is for looking at maps, broken ones included: say what
        // the game would refuse and load it anyway.
        if !cod2
            && let Some(e) = props::static_model_error(
                &bsp.entities,
                vcod_common::game::Game::Cod1,
                net::protocol::install_protocol(&fs).is_uo(),
            )
        {
            log::warn!("{map}: the game drops this map's load: {e}");
        }
        vcod_common::laps::span(t0, || format!("{map}: read and parse"));
        Some((map.to_string(), bsp, MapSource::File { path, cod2 }))
    } else {
        None
    };

    let hud = if net_client.is_some() {
        load_hud(&fs)
    } else {
        None
    };
    // Fly has no aliases, but `.efx` spawns carry cues and need a listener.
    let audio_opts = audio::AudioOpts {
        enabled: !args.no_audio,
        volume: shell.cvar_f32("mss_volume"),
        rate: audio::bank::mixer_rate(sound_khz(&shell)),
    };
    let mut audio = audio::AudioSystem::new(&fs, audio_opts);
    if !audio.enabled() {
        println!("audio: silent (no output device, or --no-audio)");
    }

    let cod4_fog = cod4_map
        .as_ref()
        .and_then(|c| c.level.look.fly_fog)
        .map(|f| f.params());
    let cod4_fly = match cod4_session {
        None => cod4_map.as_mut().and_then(|c| {
            let look = std::mem::take(&mut c.level.look);
            Some(cod4_fly::FlyAv::new(
                c.level.av.take()?,
                c.ambient.take(),
                look,
            ))
        }),
        Some(_) => None,
    };
    let cod4_level = cod4_map
        .as_mut()
        .map(|c| std::mem::take(&mut c.level))
        .unwrap_or_default();
    let (mode, world, title) = if let Some(net) = net_client {
        (
            online_mode(net, args.team.clone(), args.weapon.clone()),
            None,
            format!("{} — connecting", version_tag()),
        )
    } else if let Some((map, bsp, source)) = local {
        // The alias rows name a single-player level without the `mp/`.
        let file = |dir: &str| fs.exists(&format!("maps/{dir}{map}.bsp"));
        match file("") && !file("mp/") {
            true => audio.on_gamestate(&format!("maps/{map}")),
            false => audio.on_gamestate(&map),
        }
        // CoD2 runs no script in fly mode: the map's own fog call stands in
        let fog = if cod2_fly {
            fs.load::<RawFile>(&format!("maps/mp/{map}.gsc"))
                .ok()
                .and_then(|g| vcod_cod2::world::script_fog(&g.text()))
        } else {
            cod4_fog
        };
        // No server sends configstring 3 here. Every stock MP map ships an `ambient_<map>` alias
        // (iw_sound.csv); unknown names just stay silent.
        let ambient = match cod2_fly {
            true => fs
                .load::<RawFile>(&format!("maps/mp/{map}.gsc"))
                .ok()
                .and_then(|g| play::cod2_sound::script_ambient(&g.text()))
                .unwrap_or_default(),
            false => format!("ambient_{map}"),
        };
        audio.crossfade_ambient(&fs, &ambient, Some(&ambient), 0);
        let spawn = match &cod4_map {
            Some(c) => Some(c.spawn),
            None => bsp::find_spawn(&bsp.entities),
        };
        let cam = match (args.pos.clone(), spawn) {
            (Some(cam), _) => cam,
            (None, Some((origin, yaw))) => FlyCamera::new(Vec3::from(origin) + Vec3::Z * 60.0, yaw),
            (None, None) => {
                let (min, max) = mesh::map_bounds(&bsp);
                let center = (Vec3::from(min) + Vec3::from(max)) * 0.5;
                log::warn!("no player spawn found, starting at the center of the map");
                FlyCamera::new(center, 0.0)
            }
        };
        // A watched CoD4 session drives the camera.
        let mode = match cod4_session.is_some() {
            true => Mode::Session(cam),
            false => Mode::Fly(cam),
        };
        (
            mode,
            Some(World {
                fog,
                materials: cod4_map.take().map(|c| c.materials),
                ..World::new(map_base_name(&map), bsp, true, source)
            }),
            format!("{} — {map}", version_tag()),
        )
    } else {
        (Mode::Idle, None, version_tag())
    };

    // CoD4 plays its zones' effects (`cod4_fx`); its search path has no
    // `fx/*.csv`.
    if game != Game::Cod4 {
        fx::registry::init(&fs);
    }

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        title,
        world,
        mode,
        hud,
        cod4_fly,
        cod4_loading,
        session: match (cod2, cod4_session) {
            (_, Some(s)) => {
                session::Session::Cod4(Box::new(cod4_client::Cod4Client::new(s, cod4_level)))
            }
            (true, None) => session::Session::Cod2(Box::new(cod2_client::Cod2Client::new(None))),
            (false, None) if cod4_menu => {
                session::Session::Cod4Menu(Box::new(cod4_front::Cod4Front::new(home)))
            }
            (false, None) => session::Session::Cod1,
        },
        kept_args: start_game::kept_args(&matches),
        ..App::new(&args, fs, shell, config, audio)
    };
    // The handshake and its downloads run beside the window, under the connect screen.
    if let Some(addr) = args.connect.clone().filter(|_| cod2_connect) {
        app.start_cod2_connect(addr);
    } else if matches!(app.mode, Mode::Idle) && app.cod4_loading.is_none() {
        app.enter_menu(None);
    }
    for why in wrong_patch.into_iter().chain(unsaved) {
        app.tell_player(why);
    }
    vcod_common::contain::enable();
    app.set_title(app.title.clone());
    fatal::inject::arm_from_env();
    let ran = event_loop.run_app(&mut app);
    // A loop that failed may not have said it was exiting.
    app.leave();
    ran?;
    match app.error.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// vcod's config, beside retail's `config_mp.cfg` in the mod directory and
/// written the same way (`Shell::config_text`).
pub(crate) const CONFIG_FILE: &str = "vcod_mp.cfg";

/// What `--rtx-on` sets: each vcod-only graphics extra at its on value.
const RTX_ON: [(&str, &str); 10] = [
    ("vc_bicubic", "1"),
    ("vc_bloom", "1"),
    ("vc_shadows", "1"),
    ("vc_ssao", "1"),
    ("vc_sunShafts", "1"),
    ("vc_softParticles", "1"),
    ("vc_hdr", "1"),
    ("vc_grade", "1"),
    ("vc_vignette", "1"),
    ("vc_grain", "1"),
];

/// An out-of-range value is written back to the cvar, as retail's ramp rebuild does
/// (docs/research/cod11-gamma.md).
fn gamma_cvar(shell: &mut console::shell::Shell) -> f32 {
    let g = shell.cvar_f32("r_gamma");
    if g < gamma::GAMMA_MIN {
        shell.set_rom("r_gamma", "0.5");
        gamma::GAMMA_MIN
    } else if g > gamma::GAMMA_MAX {
        shell.set_rom("r_gamma", "3.0");
        gamma::GAMMA_MAX
    } else {
        g
    }
}

/// The Sound page's quality: CoD2's `snd_khz`, else `mss_khz`.
fn sound_khz(shell: &console::shell::Shell) -> i32 {
    shell.cvar_i32(match shell.cvar("snd_khz") {
        Some(_) => "snd_khz",
        None => "mss_khz",
    })
}

/// The cvars the samplers follow: `r_textureMode` and CoD4's mip mode,
/// switch and anisotropy pair.
fn texture_mode_key(shell: &console::shell::Shell) -> [&str; 5] {
    [
        "r_textureMode",
        "r_texFilterMipMode",
        "r_texFilterDisable",
        "r_texFilterAnisoMin",
        "r_texFilterAnisoMax",
    ]
    .map(|n| shell.cvar(n).unwrap_or_default())
}

/// `r_textureMode`'s filters, `None` for an unknown name. On CoD4 its default leaves each texture
/// its own, `r_texFilterMipMode` (iw3mp.exe 0x62a005) forces the mip blend over it, and
/// `r_texFilterDisable` (0x631813) takes the nearest texel.
fn texture_filters(shell: &console::shell::Shell) -> Option<texture_settings::Filters> {
    use texture_settings::{Filters, TextureFilter};
    let name = shell.cvar("r_textureMode").unwrap_or_default();
    // An enum on CoD2 alone.
    if shell.enum_domain("r_textureMode").is_some() {
        return TextureFilter::cod2(name).map(Filters::all);
    }
    let mode = TextureFilter::by_name(name)?;
    let Some(mip_mode) = shell.cvar("r_texFilterMipMode") else {
        return Some(Filters::all(mode));
    };
    if shell.cvar_bool("r_texFilterDisable") {
        let nearest = TextureFilter::by_name("GL_NEAREST");
        let mut f = Filters::cod4(nearest, 1, 1);
        // the reflection probe's alone, which stays smooth in retail (cod4-world.md 9.11)
        f.0[1] = Filters::cod4(None, 1, 1).0[1];
        return Some(f);
    }
    let mode = match mip_mode {
        m if m.eq_ignore_ascii_case("Force Bilinear") => {
            TextureFilter::by_name("GL_LINEAR_MIPMAP_NEAREST")
        }
        m if m.eq_ignore_ascii_case("Force Trilinear") => {
            TextureFilter::by_name("GL_LINEAR_MIPMAP_LINEAR")
        }
        _ => (!name.eq_ignore_ascii_case("GL_LINEAR_MIPMAP_NEAREST")).then_some(mode),
    };
    let aniso = |n| atoi_msvc(shell.cvar(n).unwrap_or("1"));
    let (min, max) = (aniso("r_texFilterAnisoMin"), aniso("r_texFilterAnisoMax"));
    Some(Filters::cod4(mode, min, max))
}

/// An unknown `r_textureMode` name keeps `prev`; CoD4 reads its picmip dvars.
fn texture_cvars(
    shell: &console::shell::Shell,
    prev: texture_settings::Filters,
) -> texture_settings::TextureSettings {
    let mut t = texture_settings::TextureSettings::from_cvars(
        [
            "r_picmip",
            "r_picmip2",
            "r_texturebits",
            "r_simpleMipMaps",
            "r_weightMipMaps",
        ]
        .map(|n| shell.cvar_f32(n)),
        texture_filters(shell).unwrap_or(prev),
    );
    // CoD2's and CoD4's picmip dvars (cod4-front-end.md 9)
    if shell.cvar("r_picmip_bump").is_some() {
        t.set_cod4_picmip(
            ["r_picmip", "r_picmip_bump", "r_picmip_spec"].map(|n| shell.cvar_f32(n)),
        );
    }
    t
}

/// `vc_hdr` as latched: the scene format the next renderer builds with.
fn hdr_cvar(shell: &console::shell::Shell) -> bool {
    shell.cvar_bool("vc_hdr")
}

/// `r_ignorehwgamma`, latched: with 1 retail has no device ramp and bakes
/// `r_gamma` into textures as they load (docs/research/cod11-gamma.md).
fn ignore_hw_gamma(shell: &console::shell::Shell) -> bool {
    shell.cvar_bool("r_ignorehwgamma")
}

/// The table the next world load bakes into uncompressed images: CoD1's `r_intensity` (latched),
/// then `r_gamma` of that moment with `r_ignorehwgamma 1`.
fn image_gamma(
    shell: &mut console::shell::Shell,
    ignore_hw: bool,
    game: vcod_common::game::Game,
) -> Option<[u8; 256]> {
    let scale = match game {
        vcod_common::game::Game::Cod1 => shell.cvar_f32("r_intensity"),
        vcod_common::game::Game::Cod2 | vcod_common::game::Game::Cod4 => 1.0,
    };
    gamma::texture_table(scale, ignore_hw.then(|| gamma_cvar(shell)))
}

/// `Com_Frame`'s shortest frame in ms (CoDMP.exe 0x438040): `1000 / com_maxfps` when it is above 0,
/// else 1, under `timedemo` too. A hidden window waits for no vsync, so it gets 60 Hz at most.
fn frame_min_ms(maxfps: i32, hidden: bool) -> u64 {
    let min = if maxfps > 0 {
        (1000 / maxfps) as u64
    } else {
        1
    };
    if hidden { min.max(1000 / 60) } else { min }
}

/// `"SECS LINE"` arguments; one whose SECS does not parse runs at once.
fn exec_after_queue(args: &[String]) -> std::collections::VecDeque<(f32, String)> {
    args.iter()
        .map(|a| {
            let (secs, line) = a.trim().split_once(' ').unwrap_or((a.as_str(), ""));
            (secs.parse().unwrap_or(0.0), line.trim().to_string())
        })
        .collect()
}

/// The CoD4 renderer's dvars, read every frame.
pub(crate) fn cod4_options(shell: &console::shell::Shell) -> renderer::Cod4Options {
    let is = |name: &str, entry: &str| shell.cvar(name) == Some(entry);
    renderer::Cod4Options {
        // `R_UsingGlow` wants both (cod4-world.md 11.4)
        glow: shell.cvar_bool("r_glow") && shell.cvar_bool("r_glow_allowed"),
        specular: shell.cvar_bool("r_specular") && !is("r_specularMap", "Black"),
        white_specular: is("r_specularMap", "White"),
        water: shell.cvar_bool("r_drawWater"),
        zfeather: shell.cvar_bool("r_zFeather"),
        dof: shell.cvar_bool("r_dof_enable"),
        distortion: shell.cvar_bool("r_distortion"),
        fog: shell.cvar_bool("r_fog"),
        normal_maps: shell.cvar_bool("r_vc_normalMaps") && !is("r_normalMap", "Flat"),
        film: shell.cvar_bool("r_vc_film"),
        fullbright: shell.cvar_bool("r_fullbright"),
        sun_light: shell.off_default("r_lightTweakSunLight"),
    }
}

/// `--window`'s `WxH`.
fn parse_window_size(s: &str) -> Result<(u32, u32), String> {
    video::parse_size(s)
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or_else(|| format!("{s:?} is not WxH"))
}

fn video_mode_or(window: Option<(u32, u32)>, shell: &console::shell::Shell) -> video::VideoMode {
    match window {
        Some(size) => video::VideoMode {
            size: Some(size),
            fullscreen: video::Fullscreen::Windowed,
            refresh_hz: None,
        },
        None => video_mode(shell),
    }
}

fn video_mode(shell: &console::shell::Shell) -> video::VideoMode {
    let int = |name| shell.cvar_i32(name);
    let mut mode = video::video_mode(
        shell.cvar("r_mode").unwrap_or("-1"),
        int("r_fullscreen"),
        (int("r_customwidth"), int("r_customheight")),
    );
    // `%i Hz` (`set_cod2_mode_lists`)
    mode.refresh_hz = shell
        .cvar("r_displayRefresh")
        .and_then(|r| r.trim().strip_suffix("Hz")?.trim().parse().ok());
    mode
}

fn monitor_modes(
    monitor: &winit::monitor::MonitorHandle,
) -> (
    Vec<winit::monitor::VideoModeHandle>,
    Vec<video::MonitorMode>,
) {
    monitor
        .video_modes()
        .map(|v| {
            let mode = video::MonitorMode {
                size: v.size().into(),
                refresh_mhz: v.refresh_rate_millihertz(),
                bit_depth: v.bit_depth(),
            };
            (v, mode)
        })
        .unzip()
}

/// `r_mode` and `r_displayRefresh` as enum dvars over the primary display's modes, for the graphics
/// menu's `dvarEnumList` items.
fn set_cod2_mode_lists(
    shell: &mut console::shell::Shell,
    monitor: Option<winit::monitor::MonitorHandle>,
) {
    let modes = monitor.map_or_else(Vec::new, |m| monitor_modes(&m).1);
    let (sizes, rates) = video::cod2_mode_lists(&modes);
    shell.set_enum_domain("r_mode", sizes);
    if shell.cvar("r_displayRefresh").is_none() {
        shell.execute(&format!(
            "seta r_displayRefresh \"{}\"",
            rates.first().map_or("", |r| r)
        ));
    }
    shell.set_enum_domain("r_displayRefresh", rates);
}

/// Windowed at its size, borderless over `monitor` (`None` is the one it is on), or that monitor
/// switched to its mode closest to the size. Wayland has no exclusive fullscreen, so there it is
/// borderless. Returns the windowed size for the caller to ask for.
fn apply_video_mode(
    window: &Window,
    mode: video::VideoMode,
    monitor: Option<winit::monitor::MonitorHandle>,
) -> Option<winit::dpi::PhysicalSize<u32>> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Fullscreen;
    let monitor = monitor
        .or_else(|| window.current_monitor())
        .or_else(|| window.primary_monitor());
    let wayland = window
        .window_handle()
        .is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Wayland(_)));
    let exclusive = || {
        let monitor = monitor.as_ref()?;
        let want = mode.size.unwrap_or_else(|| monitor.size().into());
        let (modes, infos) = monitor_modes(monitor);
        let pick = modes
            .get(video::closest_mode_at(want, mode.refresh_hz, &infos)?)?
            .clone();
        log::info!(
            "exclusive fullscreen {}x{} at {} Hz",
            pick.size().width,
            pick.size().height,
            pick.refresh_rate_millihertz() as f32 / 1000.0
        );
        Some(Fullscreen::Exclusive(pick))
    };
    match mode.fullscreen {
        video::Fullscreen::Windowed => {
            // Wayland answers even a no-op with a configure of the old size, which would undo
            // the new one.
            if window.fullscreen().is_some() {
                window.set_fullscreen(None);
            }
            return mode.size.map(Into::into);
        }
        video::Fullscreen::Exclusive if !wayland => {
            let full = exclusive().unwrap_or(Fullscreen::Borderless(monitor));
            window.set_fullscreen(Some(full));
        }
        video::Fullscreen::Borderless | video::Fullscreen::Exclusive => {
            window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
        }
    }
    None
}

/// `None` while the field stays open, `Some(None)` when it closes without a line,
/// `Some(Some(line))` when Enter sends it. The field is 256 bytes and a quote would end the
/// argument, so neither gets in.
fn chat_field_key(
    field: &mut hud::ChatField,
    code: KeyCode,
    text: Option<&str>,
    game: vcod_common::game::Game,
) -> Option<Option<String>> {
    match code {
        KeyCode::Escape => return Some(None),
        KeyCode::Enter | KeyCode::NumpadEnter => {
            return Some(Some(std::mem::take(&mut field.text)).filter(|l| !l.is_empty()));
        }
        KeyCode::Backspace => {
            field.text.pop();
        }
        _ => {
            for c in text.unwrap_or("").chars() {
                if console::typed(c, game) && c != '"' && field.text.chars().count() < 255 {
                    field.text.push(c);
                }
            }
        }
    }
    None
}

/// Decoded lossily as `exec` decodes; a warning when the file exists but cannot be read.
fn read_config(path: &std::path::Path) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) => Some(config_from_bytes(path, bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            log::warn!("cannot read {}: {e}", path.display());
            None
        }
    }
}

/// A config's bytes as text ([`vcod_common::text::utf8_or_latin1`]).
fn config_from_bytes(path: &std::path::Path, bytes: Vec<u8>) -> String {
    if std::str::from_utf8(&bytes).is_err() {
        log::debug!("{}: not UTF-8, read as Latin-1", path.display());
    }
    vcod_common::text::utf8_or_latin1(bytes)
}

/// Runs a config and logs what it complains about, under the file's name.
fn run_config(
    shell: &mut console::shell::Shell,
    file: &str,
    text: &str,
    read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) {
    for effect in shell.exec_config(text, read) {
        if let Some(line) = config_warning(effect) {
            log::warn!("{file}: {line}");
        }
    }
}

/// `execing x.cfg` is printed too and is no complaint.
fn config_warning(effect: console::shell::Effect) -> Option<String> {
    use console::shell::Effect;
    match effect {
        Effect::Print(line) if !line.starts_with("execing ") => Some(line),
        Effect::Unknown { word, .. } => Some(format!("Unknown command \"{word}\"")),
        _ => None,
    }
}

/// vcod's when the file is there, else what the retail one holds over what is set now, written at
/// once. A file that fails to read is never overwritten.
fn load_profile_config(
    shell: &mut console::shell::Shell,
    fs: &Pk3Fs,
    exec_dirs: &[std::path::PathBuf],
    config: &mut config_file::ConfigFile,
) {
    let write = match config.read() {
        Some(text) => {
            let mut read =
                |file: &str| exec_text(fs, exec_dirs, file, console::shell::Origin::Config);
            run_config(shell, CONFIG_FILE, &text, &mut read);
            shell.upgrade_config(vcod_common::game::Game::Cod2, false).1
        }
        None => {
            retail_config::take(shell, config.path(), false);
            true
        }
    };
    if write {
        config.mark();
        config.flush(shell);
    }
}

/// [`App::demo_dirs`] off the fields it reads, for a caller holding the
/// mode borrowed.
fn demo_dirs(
    config_path: &std::path::Path,
    home: &Home,
    fs_game: &Option<String>,
    mod_dir: &str,
    shell: &console::shell::Shell,
) -> Vec<std::path::PathBuf> {
    use std::path::Path;
    let config_dir = (config_path.parent()).and_then(|d| d.strip_prefix(home.root()).ok());
    let fs_game_cvar = net::download::mod_dir(shell.cvar("fs_game").unwrap_or(""), mod_dir);
    let games = fs_game.iter().chain(&fs_game_cvar).map(Path::new);
    let mut dirs = Vec::new();
    for dir in games.chain([Path::new(mod_dir)]).chain(config_dir) {
        for demos in home.dirs(dir).iter().map(|d| d.join("demos")) {
            if !dirs.contains(&demos) {
                dirs.push(demos);
            }
        }
    }
    dirs
}

/// Where [`exec_text`] looks behind the search path: beside the config, where `writeconfig` writes,
/// then in the game's folder.
fn exec_dirs(config_path: &std::path::Path, home: &Home, mod_dir: &str) -> Vec<std::path::PathBuf> {
    let beside = config_path.parent().map(std::path::Path::to_path_buf);
    beside.into_iter().chain(home.dirs(mod_dir)).collect()
}

/// The search path's file ([`Pk3Fs::trusted`]), else the first under `dirs`, which a rooted, `..`
/// or drive name never leaves. `.cfg` is added to a name without one (`Cmd_Exec_f`). A menu or
/// a server gets only a `.cfg`: any other file under `main/` (`codkey`) is not console text.
fn exec_text(
    fs: &Pk3Fs,
    dirs: &[std::path::PathBuf],
    file: &str,
    origin: console::shell::Origin,
) -> Option<Vec<u8>> {
    let last = file.rsplit(['/', '\\']).next()?;
    let file = match last.rsplit_once('.') {
        None => format!("{file}.cfg"),
        Some((_, ext)) if origin.is_players() || ext.eq_ignore_ascii_case("cfg") => {
            file.to_string()
        }
        Some(_) => return None,
    };
    fs.trusted().read(&file).or_else(|| {
        dirs.iter()
            .filter_map(|d| vcod_common::game_dir::confined(d, &file))
            .find_map(|p| std::fs::read(p).ok())
    })
}

/// The list of the paks that `server` sends from now on.
fn download_list(
    home: &Home,
    server: Option<std::net::SocketAddr>,
) -> vcod_common::pk3::sent::DownloadList {
    vcod_common::pk3::sent::DownloadList::new(home, server, play::demos::stamp_now())
}

/// `record [name]` (CoDMP.exe 0x40e540) into `dir`: the console line, or why nothing records.
fn start_record<T: net::Transport>(
    net: &mut net::NetClient<T>,
    dir: &std::path::Path,
    name: Option<&str>,
) -> Result<String, String> {
    // Refused before the file is made, as retail checks first.
    if net.is_recording() {
        return Err("Already recording.".into());
    }
    let (path, name) =
        play::demos::record_path(dir, name, net.protocol()).ok_or("ERROR: couldn't open.")?;
    let file = std::fs::create_dir_all(dir)
        .and_then(|_| std::fs::File::create(&path))
        .map_err(|e| format!("ERROR: couldn't open {}: {e}", path.display()))?;
    match net.start_recording(Box::new(std::io::BufWriter::new(file)), &name) {
        Ok(()) => Ok(format!("recording to {}.", path.display())),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e.to_string())
        }
    }
}

/// `team` and `weapon` answer the stock menus.
fn online_mode(
    net: net::NetClient<net::UdpTransport>,
    team: Option<String>,
    weapon: Option<String>,
) -> Mode {
    Mode::Online(Box::new(OnlineGame {
        net,
        phase: Phase::Connecting,
        player: LocalPlayer {
            cam: FlyCamera::new(Vec3::ZERO, 0.0),
            input: Default::default(),
            cmd_clock: Default::default(),
            cmd_ring: Default::default(),
            predictor: Default::default(),
            view: Default::default(),
            join: play::join::Join::new(team, weapon),
        },
    }))
}

/// (yaw, pitch, roll) in radians: the raw cmd angles plus `delta_angles`, the view the server
/// builds (docs/protocol-1.1.md, "View angles"). Wire pitch is down-positive, the camera's
/// up-positive; positive roll tilts the head right. Pitch is drawn clamped.
fn own_view(raw: [i32; 3], delta: [i32; 3]) -> (f32, f32, f32) {
    own_view_at(raw, delta, PITCH_CLAMP_SHORT)
}

/// [`own_view`] with the pitch held at `clamp` short units.
fn own_view_at(raw: [i32; 3], delta: [i32; 3], clamp: i16) -> (f32, f32, f32) {
    let short = |i: usize| raw[i].wrapping_add(delta[i]) as i16;
    let deg = |s: i16| s as f32 * 360.0 / 65536.0;
    let pitch = short(0).clamp(-clamp, clamp);
    (
        deg(short(1)).to_radians(),
        -deg(pitch).to_radians(),
        deg(short(2)).to_radians(),
    )
}

/// 87.9 degrees in short units.
const PITCH_CLAMP_SHORT: i16 = 16000;

/// UO's in a vehicle seat (coduo-vehicles.md 3).
const SEAT_PITCH_CLAMP: i16 = 12000;

/// At the map load, not in the frame that first plays or draws one (cod11-client-soak.md).
fn prewarm_level(
    fx: &mut fx::sim::FxSystem,
    r: &mut renderer::Renderer,
    fs: &Pk3Fs,
    net: &net::NetClient<net::UdpTransport>,
    live: &mut LivePhase,
    steps: Option<&online_frame::LoadSteps>,
) {
    let t0 = Instant::now();
    let mut laps = vcod_common::laps::Laps::new("cod1 level prewarm");
    let p = net.protocol();
    let models = live
        .scene
        .prewarm(r, fs, net.configstrings(), &live.weapons, p);
    laps.lap("models");
    if let Some(steps) = steps {
        steps.draw(r, fs, 0.84);
    }
    let paths = fx::registry::level_effects(net.configstrings(), &p.cs, &live.weapons, p.is_uo());
    let fx::sim::LevelAssets {
        mut marks,
        mut sprites,
        models: fx_models,
        order,
    } = fx.preload(fs, paths.iter().map(String::as_str));
    laps.lap("effects");
    for m in &fx_models {
        live.scene.fx_model(r, fs, m);
    }
    laps.lap("effect models");
    sprites.insert(fx::cod2_tracer::MATERIAL.into());
    sprites.extend((head_icon::level_shaders(p, net.configstrings()).into_iter()).map(Arc::from));
    // The blob shadows and the coronas draw through the mark pass.
    marks.insert(blob_shadow::SHADOW_SHADER.into());
    marks.insert(corona::SHADER.into());
    r.prewarm_marks(fs, marks.iter().map(|s| &**s));
    laps.lap("marks");
    r.prewarm_fx(fs, sprites.iter().map(|s| &**s));
    // `CG_RegisterGraphics` has the tracer and the fixed icons ahead of the weapons.
    let first = [fx::cod2_tracer::MATERIAL]
        .into_iter()
        .chain(head_icon::FIXED);
    let names = first.map(Arc::from).chain(order).collect();
    r.set_fx_order(renderer::FxNames::Cod1(names));
    laps.lap("sprites");
    laps.finish();
    log::info!(
        "level prewarm: {models} models, {} effects, {} effect models, {} mark and {} sprite shaders in {:.0} ms",
        paths.len(),
        fx_models.len(),
        marks.len(),
        sprites.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
}

/// After [`cgame_init`], which sets the cvars that name the scoreboard's banners, and
/// [`load_script_menus`].
fn prewarm_hud(
    hud: Option<&hud::Hud>,
    ui: &frontend::Ui,
    shell: &console::shell::Shell,
    r: &mut Renderer,
    fs: &Pk3Fs,
    net: &net::NetClient<net::UdpTransport>,
    phase: &Phase,
    cvar: &dyn Fn(&str) -> Option<String>,
) {
    let t0 = Instant::now();
    if let (Some(hud), Phase::Live(live)) = (hud, phase) {
        let cs = net.configstrings();
        let mut images = hud.level_images(net.protocol(), cs, &live.weapons, cvar);
        images.extend(ui.script_menu_images(shell));
        r.prewarm_hud(fs, &images);
    }
    vcod_common::laps::span(t0, || "hud images".into());
}

/// At the map load and on each configstring 8 change; rigs already cached cost a lookup.
fn prewarm_viewmodels(
    view: &mut play::view::OnlineView,
    r: &mut renderer::Renderer,
    fs: &Pk3Fs,
    configstrings: &[String],
) {
    let t0 = Instant::now();
    let rigs = view.prewarm(fs, configstrings);
    for models in &rigs {
        r.preload_viewmodel(fs, models);
    }
    vcod_common::laps::span(t0, || "viewmodels".into());
    log::info!(
        "viewmodels: {} rigs preloaded in {:.0} ms",
        rigs.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
}

/// The muzzle of playerstate-ring fire events (`entity_num == u32::MAX`): the ridden body is never
/// drawn, so it has no real one. 20 forward, 4 right, 3 down of the camera.
fn view_muzzle(cam_pos: Vec3, forward: Vec3, right: Vec3, up: Vec3) -> fx::sim::TagPose {
    fx::sim::TagPose::along(cam_pos + forward * 20.0 + right * 4.0 - up * 3.0, forward)
}

/// The paks `map`'s gamestate references and the client lacks, and what the player reads when no
/// pak holds the map.
fn map_loader(
    net: &net::NetClient<net::UdpTransport>,
    map: &str,
    home: &Home,
    dirs: &[&str],
    allow_download: bool,
    vanilla: bool,
) -> loading::MapLoader {
    // A demo sets no pak list (`CL_SystemInfoChanged`, CoDMP.exe 0x415eb0), so nothing is fetched,
    // and a missing map fails as `CM_LoadMap` does (0x419c90).
    let systeminfo = net.configstring(1).to_string();
    if net.is_demo() {
        return loading::MapLoader::without_downloads(map.to_string(), couldnt_load(map))
            .for_systeminfo(systeminfo);
    }
    let exists = |rel: &std::path::Path| home.write(rel).exists();
    let game = vcod_common::game::Game::Cod1;
    let mut paks = vcod_common::pk3::search_paks(&home.search(game, dirs[0], dirs.get(1).copied()));
    if vanilla {
        let install = net::protocol::install_protocol_of(&paks);
        paks.retain(|p| vcod_common::pk3::is_vanilla_pak(p, &install.transport));
    }
    let local: Vec<i32> = paks.iter().map(|p| p.checksum).collect();
    let have = |c: i32| local.contains(&c);
    let proto = net.protocol();
    // Retail fetches no stock pak: say which ones this install lacks (cod15-protocol-diff.md,
    // "Paks").
    let stock = net::download::missing_stock_paks(&systeminfo, proto, have);
    if !stock.is_empty() {
        log::warn!(
            "The server's patch {} paks are not in this install: {}",
            proto.transport.short_version,
            stock.join(" ")
        );
    }
    if vanilla {
        // Nothing is fetched: a download lands outside the stock paks the
        // search path is limited to.
        let missing = net::download::missing_paks(&systeminfo, proto, dirs, have, exists);
        if !missing.is_empty() {
            log::warn!(
                "--vanilla: not loading the server's own paks: {}",
                missing.join(" ")
            );
        }
        let why = format!(
            "{map} is not in the stock paks, and --vanilla downloads nothing{}",
            if missing.is_empty() {
                String::new()
            } else {
                format!(" (the server uses {})", missing.join(" "))
            }
        );
        return loading::MapLoader::without_downloads(map.to_string(), why)
            .for_systeminfo(systeminfo);
    }
    let candidates = if allow_download {
        net::download::candidates_for_map(&systeminfo, proto, map, dirs, have, exists)
            .into_iter()
            .map(|(name, rel)| (format!("{name}.pk3"), home.write(&rel)))
            .collect()
    } else {
        // `CL_InitDownloads` with autodownload off: warn, then load what is
        // there (docs/research/cod11-front-end.md, section 16).
        let missing = net::download::missing_paks(&systeminfo, proto, dirs, have, exists);
        if !missing.is_empty() {
            log::warn!(
                "You are missing some files referenced by the server:\n{}\n\
                 You might not be able to join the game (cl_allowDownload is 0)",
                missing.join("\n")
            );
        }
        Vec::new()
    };
    loading::MapLoader::new(map.to_string(), candidates).for_systeminfo(systeminfo)
}

/// `CM_LoadMap`'s drop for a map no pak holds (CoDMP.exe 0x419c90): the
/// localized `Couldn't load maps/mp/<map>.bsp`.
fn couldnt_load(map: &str) -> String {
    format!("EXE_ERR_COULDNT_LOAD\u{15}maps/mp/{map}.bsp")
}

/// `ui_menuFiles` goes back to its default; the server lists of `ui` are carried over.
fn restart_ui(
    ui: &mut frontend::Ui,
    shell: &mut console::shell::Shell,
    fs: &Pk3Fs,
    home: &Home,
    mod_dir: &str,
) {
    shell.execute("set ui_menuFiles ui_mp/menus.txt");
    let browser = std::mem::take(&mut ui.browser);
    *ui = new_ui(fs, home, mod_dir, shell.cvar("cl_language").unwrap_or(""));
    ui.set_browser(browser);
}

/// The front end off `fs`, with the favourites file and the Mods menu's
/// directory listing under `home`.
fn new_ui(fs: &Pk3Fs, home: &Home, mod_dir: &str, language: &str) -> frontend::Ui {
    use vcod_common::game::Game;
    use vcod_common::net::server_cache::Layout;
    // Each game's own cache file and shape (cod11-front-end.md 8).
    let layout = match fs.game() {
        Game::Cod1 => match vcod_common::net::protocol::install_protocol(fs)
            .transport
            .version
        {
            6 => Layout::Cod15,
            22 => Layout::Uo,
            _ => Layout::Cod11,
        },
        Game::Cod2 => Layout::Cod2,
        Game::Cod4 => return frontend::Ui::without_menus(fs),
    };
    let mut ui =
        frontend::Ui::new(fs, language).with_server_cache(home.adopt(layout.file_name()), layout);
    if fs.game() == Game::Cod2 {
        ui.set_profiles_dir(home.write(mod_dir).join("players"));
    }
    // `--vanilla` loads no mod, so the Mods menu lists none.
    if fs.vanilla() {
        ui
    } else {
        ui.with_mod_root(home.clone(), mod_dir.to_string())
    }
}

/// The directories a download may land in: the base game's and the
/// connection's `fs_game`.
fn download_dirs<'a>(mod_dir: &'a str, fs_game: &'a Option<String>) -> Vec<&'a str> {
    std::iter::once(mod_dir).chain(fs_game.as_deref()).collect()
}

/// `cl_allowDownload`, which a server's systeminfo sets like any other key
/// (`system_info_changed`).
fn allow_download(shell: &console::shell::Shell) -> bool {
    shell.cvar_bool("cl_allowDownload")
}

/// A new pak may carry files the old ones lacked or replace one under the same name, so everything
/// read off the old search path is read again. The GPU half is `Renderer::reopen`, the viewmodel
/// rig's `OnlineView::reopen`.
fn reopen_fs(
    dirs: Vec<vcod_common::pk3::GameDir>,
    lists: &ServerPaks,
    fs: &mut Pk3Fs,
    shell: &console::shell::Shell,
    localized: &mut vcod_common::localize::Localized,
    hud: &mut Option<hud::Hud>,
    audio: &mut audio::AudioSystem,
    fx: &mut fx::sim::FxSystem,
    quick_chat: &mut quick_chat::QuickChat,
) -> Result<()> {
    use vcod_common::game::Game;
    let new = Pk3Fs::open_dirs(fs.game(), dirs, Some(lists), fs.vanilla())?;
    new.keep_fake_checksum(fs);
    *fs = new;
    *localized = load_strings(fs, shell);
    match hud {
        Some(h) => {
            if let Err(e) = h.reopen(fs) {
                log::warn!("hud: {e}, keeping the fonts already loaded");
            }
        }
        None if fs.game() == Game::Cod1 => *hud = load_hud(fs),
        None => {}
    }
    audio.reopen(fs);
    fx.reopen();
    fx::registry::init(fs);
    quick_chat.reopen();
    Ok(())
}

/// A map argument's base name, as the renderer's world keeps it: no
/// folder, no extension (`maps/mp/mp_carentan.bsp` -> `mp_carentan`).
fn map_base_name(map: &str) -> String {
    let file = map.rsplit(['/', '\\']).next().unwrap_or(map);
    file.split_once('.')
        .map_or(file, |(stem, _)| stem)
        .to_string()
}

/// `maps/mp/<map>.bsp` off the search path: what `CM_LoadMap` (CoDMP.exe 0x419c90) and
/// `R_LoadWorldMap` read.
fn read_map(fs: &dyn AssetSource, map: &str) -> Result<MapWorld> {
    mapworld::find(fs, map).with_context(|| format!("cannot load map '{map}'"))
}

/// `CM_LoadMap`'s drop on a bad `misc_model` (CoDMP.exe 0x41f780, xmodel-v14-format.md 5.3.2.3);
/// `\x15` marks the text literal for `Com_Error`'s localization.
fn static_model_drop(entities: &str, uo: bool) -> Result<()> {
    match props::static_model_error(entities, vcod_common::game::Game::Cod1, uo) {
        Some(e) => bail!("\u{15}{e}"),
        None => Ok(()),
    }
}

/// The CPU half of [`App::reload_live_map`].
fn reread_live_map(
    fs: &Pk3Fs,
    configstrings: &[String],
) -> Result<(MapWorld, collision::CollisionWorld, props::Placed)> {
    let serverinfo = configstrings.first().map_or("", String::as_str);
    let map = net::info_value_for_key(serverinfo, "mapname")
        .context("the server sent no mapname in its serverinfo")?;
    let bsp = read_map(fs, map)?;
    let placed = props::Placed::load(fs, &bsp.entities);
    let world =
        client_world(fs, &bsp, &placed).with_context(|| format!("cannot load map '{map}'"))?;
    Ok((bsp, world, placed))
}

/// What `mp_QuickMessage` and UO's `mp_quickmap` ask for: a live game, no demo, and the newest
/// snapshot the client's own view (CoDMP.exe 0x4034f9, cgame 0x300140e0).
fn plays_own_view(net: &net::NetClient<net::UdpTransport>, phase: &Phase) -> bool {
    matches!(phase, Phase::Live(_))
        && !net.is_demo()
        && net.snapshots().newest().is_some_and(|s| {
            s.ps.get(net.protocol(), PsField::PmFlags) & vcod_common::net::flags::PMF_OWN_VIEW != 0
        })
}

/// The CPU half of [`App::restart_cgame`]. False, touching nothing, before the game is live.
fn restart_live_cgame(
    phase: &mut Phase,
    view: &mut play::view::OnlineView,
    input: &mut play::input::PlayInput,
    predictor: &mut play::predict::Predictor,
    hud: Option<&mut hud::Hud>,
    fx: &mut fx::sim::FxSystem,
    flame: &mut fx::flame::FlameSystem,
    quick_chat: &mut quick_chat::QuickChat,
    fs: &Pk3Fs,
    configstrings: &[String],
) -> bool {
    let live = match std::mem::replace(phase, Phase::Connecting) {
        Phase::Live(live) => live,
        other => {
            *phase = other;
            return false;
        }
    };
    let weapons = live_weapons(fs, configstrings.get(7).map_or("", String::as_str));
    *phase = Phase::Live(Box::new(live.restart_cgame(weapons)));
    fresh_cgame(view, input, predictor, hud, flame, quick_chat);
    // A load does this as the gamestate comes: a wind set since then stands.
    fx.restart_cgame();
    true
}

/// What a new cgame starts without (`CL_InitCGame`, CoDMP.exe 0x4049c0;
/// docs/research/cod11-front-end.md section 17), on a `vid_restart` and on every gamestate
/// (0x40ffb0).
fn fresh_cgame(
    view: &mut play::view::OnlineView,
    input: &mut play::input::PlayInput,
    predictor: &mut play::predict::Predictor,
    hud: Option<&mut hud::Hud>,
    flame: &mut fx::flame::FlameSystem,
    quick_chat: &mut quick_chat::QuickChat,
) {
    view.restart_cgame();
    // The fresh cgame's first snapshot runs a load's resets.
    input.new_gamestate();
    predictor.reset();
    if let Some(hud) = hud {
        hud.restart_cgame();
    }
    *flame = fx::flame::FlameSystem::default();
    quick_chat.clear();
}

/// `CG_Init` (cgame 0x30022f90) besides the live phase: the 140/204 mirror goes into the console's
/// cvars (0x30023106) and the shellshocks register (0x30021a3a). `Err` is the text of the
/// `CG_Error` that drops the game.
fn cgame_init(
    view: &mut play::view::OnlineView,
    join: &mut play::join::Join,
    shell: &mut console::shell::Shell,
    fs: &Pk3Fs,
    net: &mut net::NetClient<net::UdpTransport>,
    config: &mut config_file::ConfigFile,
) -> Result<(), String> {
    let out = join.cvars.apply_mirror(net.configstrings(), shell);
    cvar_effects(shell, net, config, out);
    let p = net.protocol();
    let names = (1..).map_while(|i| p.cs.slot(net::protocol::CsRange::ShellShock, i));
    let names = names.map(|i| net.configstring(i));
    view.shock.register(fs, names)
}

/// Retail's disconnect (`Com_Error`'s `ERR_DISCONNECT` arm, CoDMP.exe 0x4358a0) shuts the cgame
/// down, so the chat ring goes with the game, not at the next map load.
fn leave_server_hud(hud: &mut hud::Hud) {
    hud.restart_cgame();
    hud.chat_field = None;
    hud.scoreboard.hide();
}

/// Parse the map, upload it to the GPU and hand back the live phase.
fn load_map(
    map: &str,
    net: &net::NetClient<net::UdpTransport>,
    fs: &mut Pk3Fs,
    audio: &mut audio::AudioSystem,
    world: &mut Option<World>,
    r: &mut Renderer,
    window: Option<&Window>,
    title: &mut String,
    steps: &online_frame::LoadSteps,
) -> Result<Phase> {
    let mut laps = vcod_common::laps::Laps::new(format!("cod1 map {map}"));
    let bsp = read_map(fs, map)?;
    static_model_drop(&bsp.entities, net.protocol().is_uo())?;
    laps.lap("bsp");
    // The ambient rides configstring 3 (docs/research/cod11-sound-system.md,
    // section 9); a fresh gamestate may have changed it.
    audio.ambient_configstring(fs, net.configstring(3), 0);
    *title = format!("{} — {map}", version_tag());
    fatal::playing(|p| p.title.clone_from(title));
    if let Some(window) = window {
        window.set_title(title);
    }
    laps.lap("ambient");
    let placed = props::Placed::load(fs, &bsp.entities);
    let phase = live_phase(fs, &bsp, &placed, net.configstring(7), net.protocol())
        .with_context(|| format!("cannot load map '{map}'"))?;
    laps.lap("collision and weapons");
    steps.draw(r, fs, 0.08);
    r.load_world_placed(&bsp, fs, Some(&placed))?;
    drop(placed);
    laps.lap("renderer");
    laps.finish();
    steps.draw(r, fs, 0.36);
    if let Phase::Live(live) = &phase {
        r.set_hud_weapons(Some(&live.weapons));
    }
    *world = Some(World::new(
        map_base_name(map),
        bsp,
        false,
        MapSource::Cod1(map.to_string()),
    ));
    Ok(phase)
}

struct App {
    title: String,
    world: Option<World>,
    fs: Pk3Fs,
    /// Where downloads land and the pk3 path reopens from.
    home: Home,
    mod_dir: String,
    /// The `fs_game` the search path was last opened with, layered over `mod_dir`; it follows the
    /// cvar ([`App::fs_game_cvar`]). Never set on CoD4 ([`App::cod4_fs_game`]).
    fs_game: Option<String>,
    /// The joined server's pak lists, which the search path is opened under.
    fs_lists: ServerPaks,
    /// `fs_checksumFeed`: the gamestate feed of the last `FS_Restart`.
    fs_feed: i32,
    connect_addr: Option<String>,
    /// The command line's flags for [`App::start_game`].
    kept_args: Vec<std::ffi::OsString>,
    /// `--team` / `--weapon`, the stock menu answers for every connect.
    team: Option<String>,
    weapon: Option<String>,
    console: console::Console,
    shell: console::shell::Shell,
    config: config_file::ConfigFile,
    /// Whether the mouse was captured when the console opened; closing it
    /// captures it again.
    grab_before_console: bool,
    /// Bound keys whose press reached the binds and that are still down.
    keys_down: Vec<String>,
    /// The release commands a [`Self::clear_held_keys`] ran, applied at
    /// the next `about_to_wait`.
    key_releases: Vec<console::shell::Effect>,
    mode: Mode,
    viewmodel: viewmodel::ViewModels,
    /// The fly camera's binds (`offline_binds::fly`).
    input: offline_binds::OfflineKeys,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    grabbed: bool,
    fx: fx::sim::FxSystem,
    /// United Offensive's flamethrower chunks.
    flame: fx::flame::FlameSystem,
    /// United Offensive's client-traced vehicle rounds.
    client_bullets: fx::client_bullet::ClientBullets,
    /// Origin of the clock effects are timed against.
    start: Instant,
    last_frame: Instant,
    /// `com_frameTime`'s last frame, ms since `start` (`Com_Frame`'s pace).
    frame_ms: u64,
    /// A screenshot command waiting for the next frame, and the writer.
    shot: Option<screenshot::Command>,
    shooter: screenshot::Shooter,
    debug_overlay: bool,
    cull_mode: renderer::CullMode,
    hud_stats: hud_text::HudStats,
    /// Another protocol's events with no 1.1 counterpart, logged once each.
    foreign_events: HashSet<i32>,
    build_ms: f32,
    render_ms: f32,
    fx_ms: f32,
    /// Last frame's fov over `cg_fov` and whether the view rides a mounted
    /// gun: the mouse's sensitivity scale ([`play::input::MouseLook`]).
    look_zoom: (f32, bool),
    /// The keyboard's modifiers, for Alt+Enter.
    modifiers: winit::keyboard::ModifiersState,
    /// The view's mouse motion since the last frame (`CL_MouseEvent`).
    mouse: play::input::MouseAccum,
    /// `r_ignorehwgamma` as of the last window start or `vid_restart` (retail latches it).
    ignore_hw_gamma: bool,
    textures: texture_settings::TextureSettings,
    /// `r_textureMode` as last seen.
    texture_mode_seen: [String; 5],
    hud: Option<hud::Hud>,
    hud_ms: f32,
    /// Menu labels and localized strings, loaded off the search path.
    localized: vcod_common::localize::Localized,
    audio: audio::AudioSystem,
    quick_chat: quick_chat::QuickChat,
    /// The main menu and server browser, up while no game is.
    ui: frontend::Ui,
    /// Menu effects queued where no event loop is at hand; `about_to_wait`
    /// runs them.
    ui_pending: Vec<frontend::UiEffect>,
    /// Fly mode's CoD4 map effects and sounds (`cod4_fly::FlyAv`).
    cod4_fly: Option<cod4_fly::FlyAv>,
    /// A CoD4 join in flight: its session and map take over once loaded.
    cod4_loading: Option<cod4_loading::Loader>,
    window_size: Option<(u32, u32)>,
    /// The mode's windowed size last applied: an unchanged one leaves a maximized window alone.
    mode_size: Option<winit::dpi::PhysicalSize<u32>>,
    /// Wayland ignores a size in a full screen or maximized window: asked again at its `Resized`.
    owed_size: Option<winit::dpi::PhysicalSize<u32>>,
    /// `--exec`'s lines, run at the end of `resumed`.
    exec: Vec<String>,
    /// `--exec-in-game`'s, run after the first frame that draws a game.
    exec_in_game: Vec<String>,
    /// `--exec-after`'s queue: seconds after the last one ran, the line.
    exec_after: std::collections::VecDeque<(f32, String)>,
    /// When the `--exec-in-game` lines or the last `--exec-after` one ran.
    exec_after_last: Option<std::time::Instant>,
    /// `VCOD_SOAK`'s player (`play::cod1_soak`).
    #[cfg(feature = "testing")]
    soak: Option<play::cod1_soak::Soak>,
    /// The cursor moves over the menus and the view does not turn ([`Self::sync_menu_mouse`]).
    menu_mouse: bool,
    os_cursor: bool,
    /// The OS pointer is locked to the window and its motion arrives as raw deltas
    /// ([`Self::sync_capture`]).
    captured: bool,
    /// Since when the window is without the focus (retail's `activeApp`, CoDMP.exe
    /// 0x16bdd98): the mouse is then let go whatever wants it.
    unfocused: Option<Instant>,
    /// The system says that nothing of the window shows. It never says so on Wayland or Windows.
    occluded: bool,
    /// Exclusive fullscreen is given up until the focus is back ([`Self::sync_exclusive`]).
    left_exclusive: bool,
    /// When the window last moved or changed its size, until its place is kept
    /// ([`Self::keep_window_place`]).
    window_moved: Option<Instant>,
    /// The window opened at its kept place and has not rested there yet.
    opening: bool,
    /// The `vcod-server` Start New Server launched; dropping it kills it,
    /// so it goes with the client.
    server_process: Option<frontend::create::ServerProcess>,
    /// The servers told to stop, each waited for on its own thread.
    stopping: Vec<std::thread::JoinHandle<()>>,
    /// `connect` by host name, waiting for the address.
    lookup: Option<frontend::scan::Lookup>,
    /// The CoD4 front end while a CoD4 game is up (`cod4_front`).
    cod4_parked: Option<Box<cod4_front::Cod4Front>>,
    /// `rcon`'s socket while not connected; its `print` replies are polled
    /// each loop.
    rcon: console::rcon::RconSocket,
    /// CoD2's and CoD4's `rcon login` password and `rcon host` address.
    cod4_rcon: console::rcon::Cod4Rcon,
    /// CoD1's lines for an `rconAddress` whose name is being looked up.
    rcon_waiting: console::rcon::Waiting,
    /// The playing demo's `timedemo` count.
    timedemo: play::demos::TimeDemo,
    /// Nested `exec`s running.
    exec_depth: u8,
    error: Option<anyhow::Error>,
    /// What [`App::tell_player`] has still to show.
    told: std::collections::VecDeque<String>,
    /// The panics that ended a game ([`App::contain_game`]).
    panics: vcod_common::contain::Recent,
    /// When [`App::gpu_fault`] last rebuilt the renderer.
    gpu_rebuilt: Option<Instant>,
    /// CoD2's or CoD4's client, CoD4's main menu, or CoD1's, whose state is `mode`, `world` and
    /// `hud`.
    session: session::Session,
    /// [`Self::leave`] ran.
    left: bool,
    /// The wheel's turn not yet a whole notch.
    wheel: console::keys::WheelNotches,
}

impl App {
    /// Before its window: `run` sets what the command line starts.
    fn new(
        args: &Args,
        fs: Pk3Fs,
        mut shell: console::shell::Shell,
        config: config_file::ConfigFile,
        audio: audio::AudioSystem,
    ) -> App {
        if let Some(game) = &args.fs_game {
            shell.force("fs_game", game);
        }
        let home = Home::new(&args.game_dir, args.home.as_deref());
        let console = if fs.game() == vcod_common::game::Game::Cod4 {
            let font = cod4_hud::console_font(&home);
            if font.is_none() {
                log::warn!("console: the zones lack fonts/consoleFont, drawing no text");
            }
            console::Console::with_font(font, fs.game())
        } else {
            console::Console::new(&fs)
        };
        let language = shell.cvar("cl_language").unwrap_or("").to_string();
        // Retail keeps the favourites beside CoDMP.exe; vcod shares the file.
        let ui = new_ui(&fs, &home, &args.mod_dir, &language);
        let localized = vcod_common::localize::Localized::load(&fs, "english");
        App {
            title: version_tag(),
            world: None,
            fs,
            home,
            mod_dir: args.mod_dir.clone(),
            fs_game: None,
            fs_lists: ServerPaks::default(),
            fs_feed: 0,
            connect_addr: args.connect.clone(),
            kept_args: Vec::new(),
            team: args.team.clone(),
            weapon: args.weapon.clone(),
            console,
            shell,
            config,
            grab_before_console: false,
            keys_down: Vec::new(),
            key_releases: Vec::new(),
            mode: Mode::Idle,
            viewmodel: Arc::from([]),
            input: offline_binds::OfflineKeys::default(),
            window: None,
            renderer: None,
            grabbed: false,
            fx: fx::sim::FxSystem::new(),
            flame: fx::flame::FlameSystem::default(),
            client_bullets: fx::client_bullet::ClientBullets::default(),
            start: Instant::now(),
            last_frame: Instant::now(),
            frame_ms: 0,
            shot: None,
            shooter: Default::default(),
            debug_overlay: args.debug_overlay,
            cull_mode: renderer::CullMode::On,
            hud_stats: hud_text::HudStats::new(),
            foreign_events: HashSet::new(),
            build_ms: 0.0,
            render_ms: 0.0,
            fx_ms: 0.0,
            look_zoom: (1.0, false),
            modifiers: Default::default(),
            mouse: Default::default(),
            ignore_hw_gamma: false,
            textures: texture_settings::TextureSettings::default(),
            texture_mode_seen: Default::default(),
            hud: None,
            hud_ms: 0.0,
            localized,
            audio,
            quick_chat: quick_chat::QuickChat::new(0x51ee),
            ui,
            ui_pending: Vec::new(),
            cod4_fly: None,
            cod4_loading: None,
            window_size: args.window,
            mode_size: None,
            owed_size: None,
            exec: args.exec.clone(),
            exec_in_game: args.exec_in_game.clone(),
            exec_after: exec_after_queue(&args.exec_after),
            exec_after_last: None,
            #[cfg(feature = "testing")]
            soak: play::cod1_soak::Soak::from_env(),
            menu_mouse: true,
            os_cursor: true,
            captured: false,
            unfocused: None,
            occluded: false,
            left_exclusive: false,
            window_moved: None,
            opening: false,
            server_process: None,
            stopping: Vec::new(),
            lookup: None,
            cod4_parked: None,
            rcon: Default::default(),
            cod4_rcon: Default::default(),
            rcon_waiting: Default::default(),
            timedemo: Default::default(),
            exec_depth: 0,
            error: None,
            told: Default::default(),
            panics: Default::default(),
            gpu_rebuilt: None,
            session: session::Session::Cod1,
            left: false,
            wheel: console::keys::WheelNotches::default(),
        }
    }

    /// Once: what is unsaved is written and every server hears of the quit. Without the
    /// `disconnect` the server holds the slot, and anything it owns, until `sv_timeout`.
    fn leave(&mut self) {
        if std::mem::replace(&mut self.left, true) {
            return;
        }
        if self.window_moved.take().is_some() {
            self.keep_window_place();
        }
        self.config.flush(&self.shell);
        if let Some(why) = self.config.take_failure() {
            console::log::print(&why);
        }
        frame_prof::flush();
        #[cfg(feature = "testing")]
        if let Some(soak) = &mut self.soak {
            soak.flush();
        }
        if let Mode::Online(online) = &mut self.mode {
            online.net.disconnect();
        }
        if let Some(l) = self.cod4_loading.take() {
            l.leave();
        }
        self.session.shutdown();
        self.stop_server();
        if let Some(w) = self.window.as_ref().filter(|_| !self.stopping.is_empty()) {
            w.set_visible(false);
        }
        // The process's end would end these threads, and a server deep in a load lives on.
        for stopped in self.stopping.drain(..) {
            let _ = stopped.join();
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, err: anyhow::Error) {
        self.error = Some(err);
        event_loop.exit();
    }

    /// Once a frame: `CL_AdjustAngles` (CoDMP.exe 0x40ade0), then `CL_MouseMove` (0x40b240)
    /// with the motion since the last frame, or with `m_filter` its mean with the last frame's.
    fn mouse_frame(&mut self) {
        let filter = self.shell.cvar_bool("m_filter");
        let (dx, dy) = self.mouse.take(filter);
        if !self.grabbed {
            self.mouse.clear();
            return;
        }
        // `frame_msec`, the ms since the last frame's cmd, at most 200
        // (CoDMP.exe 0x40b8ef).
        let frame_ms = Instant::now()
            .saturating_duration_since(self.last_frame)
            .as_millis()
            .min(200) as i32;
        let speeds = play::input::AngleSpeeds {
            yaw: self.shell.cvar_f32("cl_yawspeed"),
            pitch: self.shell.cvar_f32("cl_pitchspeed"),
            anglespeedkey: self.shell.cvar_f32("cl_anglespeedkey"),
        };
        match &mut self.mode {
            Mode::Online(online) => online.player.input.adjust_angles(frame_ms, speeds),
            Mode::Session(cam) => cam.look(self.session.turn_keys(frame_ms, speeds)),
            Mode::Idle | Mode::Fly(_) => {}
        }
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let look = play::input::MouseLook {
            sensitivity: self.shell.cvar_f32("sensitivity"),
            m_yaw: self.shell.cvar_f32("m_yaw"),
            m_pitch: self.shell.cvar_f32("m_pitch"),
            m_forward: self.shell.cvar_f32("m_forward"),
            m_side: self.shell.cvar_f32("m_side"),
            freelook: self.shell.cvar_bool("cl_freelook"),
            accel: self.shell.cvar_f32("cl_mouseAccel"),
            frame_ms,
            rounds: self.fs.game() == vcod_common::game::Game::Cod4,
        };
        let (zoom, mounted) = self.look_zoom;
        match &mut self.mode {
            Mode::Idle => {}
            Mode::Fly(cam) => cam.look(look.degrees(dx, dy, zoom, false)),
            Mode::Session(cam) => {
                let (mlook, strafe) = self.session.mlook_strafe();
                let moved = look.moves(dx, dy, zoom, mounted, mlook, strafe);
                cam.look(self.session.mouse_move(moved));
            }
            Mode::Online(online) if online.player.join.stray_catcher() => {}
            Mode::Online(online) => {
                let input = &mut online.player.input;
                let (mlook, strafe) = input.keys.mlook_strafe();
                input.mouse_move(look.moves(dx, dy, zoom, mounted, mlook, strafe));
            }
        }
    }

    /// Gives the mouse to the view (`grabbed`) or takes it back.
    fn set_grab(&mut self, grabbed: bool) {
        if self.window.is_none() {
            return;
        }
        self.grabbed = grabbed;
        self.sync_capture();
        // a platform that cannot grab; an unfocused window grabs on refocus
        if grabbed && self.active() && !self.captured {
            self.grabbed = false;
        }
    }

    /// The window has the focus, and is back in the exclusive fullscreen it left.
    fn active(&self) -> bool {
        self.unfocused.is_none() && !self.left_exclusive
    }

    /// Captures the OS pointer while the view or the menus take the mouse, as retail's `IN_Frame`
    /// (CoDMP.exe 0x461a80); a menu's cursor then moves by the raw deltas
    /// (docs/research/cod11-front-end.md section 13).
    fn sync_capture(&mut self) {
        let fullscreen = self
            .window
            .as_ref()
            .is_some_and(|w| w.fullscreen().is_some());
        let menus = (self.ui.active() || self.session.cod4_front_active())
            && !self.bypass_mouse()
            && (!self.console.open || fullscreen);
        let want = self.active() && (self.grabbed || menus);
        if want != self.captured
            && let Some(window) = &self.window
        {
            if want {
                if window.set_cursor_grab(CursorGrabMode::Locked).is_ok()
                    || window.set_cursor_grab(CursorGrabMode::Confined).is_ok()
                {
                    self.captured = true;
                } else {
                    static WARNED: std::sync::Once = std::sync::Once::new();
                    WARNED.call_once(|| {
                        log::warn!("this platform does not support grabbing the cursor");
                    });
                }
            } else if window.set_cursor_grab(CursorGrabMode::None).is_ok() {
                self.captured = false;
            }
        }
        self.sync_os_cursor();
    }

    /// The OS cursor shows only while the pointer is free, as `IN_DeactivateMouse` (CoDMP.exe
    /// 0x4616b0) shows it; a menu draws the UI's own.
    fn sync_os_cursor(&mut self) {
        let show = !self.captured;
        if show != self.os_cursor
            && let Some(window) = &self.window
        {
            window.set_cursor_visible(show);
            self.os_cursor = show;
        }
    }

    /// The press `mp_QuickMessage`'s stray UI catcher swallows (`_UI_KeyEvent`, 0x4000d768).
    fn eat_stray_key(&mut self) -> bool {
        let Mode::Online(online) = &mut self.mode else {
            return false;
        };
        if !online.player.join.take_stray_key() {
            return false;
        }
        self.clear_held_keys();
        true
    }

    /// On grab release or focus loss. Prone and the `--connect` stance stay, neither is a held key.
    fn clear_held_keys(&mut self) {
        match &mut self.mode {
            Mode::Idle => {}
            Mode::Fly(_) => self.input.release_all(),
            Mode::Session(_) => {
                self.input.release_all();
                self.session.release_keys();
            }
            Mode::Online(online) => online.player.input.release_all(),
        }
        if let Some(hud) = &mut self.hud {
            hud.scoreboard.hide();
        }
        self.session.hide_scoreboard();
        // `Key_ClearStates` (CoDMP.exe 0x40e260): each release runs in key number order, so a `+`
        // bind's `-` half runs.
        let mut down = std::mem::take(&mut self.keys_down);
        down.sort_by_key(|k| console::keys::number(k));
        for key in down {
            let effects = self.shell.key_event(&key, false);
            self.key_releases.extend(effects);
        }
    }

    /// Online only. Enter sends `say "<line>"` the way the console's field does (CoDMP.exe
    /// 0x40d40b). False when the key is not the field's.
    fn chat_key(&mut self, code: KeyCode, text: Option<&str>) -> bool {
        if let Some(taken) = self.session.chat_key(code, text) {
            return taken;
        }
        let Mode::Online(online) = &mut self.mode else {
            return false;
        };
        let Some(hud) = &mut self.hud else {
            return false;
        };
        let Some(field) = &mut hud.chat_field else {
            return false;
        };
        if let Some(line) = chat_field_key(field, code, text, vcod_common::game::Game::Cod1) {
            if let Some(cmd) = line.and_then(|l| play::cod2::chat_command(field.team, &l)) {
                online.net.send_reliable(&cmd);
            }
            hud.chat_field = None;
        }
        true
    }

    /// Whether keys type into a field: the console's, a menu's or the chat's.
    fn typing(&self) -> bool {
        self.console_active()
            || self.menu_active() && self.ui.editing()
            || self.hud.as_ref().is_some_and(|h| h.chat_field.is_some())
            || self.session.typing()
    }

    /// Keys, mouse buttons and the wheel go through the binds: in a game or demo, and in the
    /// offline modes (`offline_binds`).
    fn plays_binds(&self) -> bool {
        !matches!(self.mode, Mode::Idle) || self.session.live()
    }

    /// Whether keys go to the console: it is down, or there is nothing else.
    fn console_active(&self) -> bool {
        self.console.open || self.console_alone()
    }

    /// No game, menu or join is up: the console fills the window.
    fn console_alone(&self) -> bool {
        matches!(self.mode, Mode::Idle)
            && !self.ui.active()
            && !self.session.cod4_front_active()
            && !self.joining()
    }

    /// A CoD2 or CoD4 join runs behind its connect screen. CoD1's is a
    /// game from the start (`Phase::Connecting`).
    fn joining(&self) -> bool {
        self.session.busy() || self.cod4_loading.is_some()
    }

    /// Esc on the connect screen: the join is called off for the main
    /// menu, with no error. False with none running.
    fn cancel_join(&mut self) -> bool {
        if self.cancel_cod4_join() {
            return true;
        }
        if !self.session.busy() {
            return false;
        }
        log::info!("cod2: connect cancelled");
        self.disconnect(None);
        true
    }

    /// With no game up, or as the in-game main menu.
    fn menu_active(&self) -> bool {
        !self.console.open && self.ui.active()
    }

    /// `_UI_Init` again: `ui_menuFiles` goes back to its default first (0x4000d324), the server
    /// lists carry over. In a live game the cgame starts again too; an error is its drop
    /// ([`load_script_menus`]).
    fn restart_ui(&mut self) -> Result<(), String> {
        restart_ui(
            &mut self.ui,
            &mut self.shell,
            &self.fs,
            &self.home,
            &self.mod_dir,
        );
        // The cgame starts again with the UI and loads its menus back.
        if let Mode::Online(online) = &self.mode
            && let Phase::Live(_) = online.phase
        {
            return load_script_menus(
                &mut self.ui,
                &self.fs,
                &self.shell,
                online.net.configstrings(),
                &online.net.protocol().cs,
            );
        }
        Ok(())
    }

    /// `CL_Vid_Restart_f` (CoDMP.exe 0x40fbe0) always starts the UI again: its menus come back
    /// closed, the main menu aside with no game up.
    fn vid_restart_ui(&mut self) {
        if let Err(e) = self.restart_ui() {
            self.disconnect(Some(e));
            return;
        }
        match &mut self.mode {
            // CoD2's UI comes back closed too (cod2-sound.md section 9).
            Mode::Online(_) | Mode::Session(_) => self.after_menu(),
            Mode::Idle => self.enter_menu(None),
            Mode::Fly(_) => {}
        }
    }

    /// The main menu, or the error popup over it when `error` says why the game ended.
    fn enter_menu(&mut self, error: Option<(&str, bool)>) {
        self.leave_cod4();
        if self.enter_cod4_menu(error) {
            return;
        }
        self.audio.on_gamestate("menu");
        let shell = &self.shell;
        hud::font::set_front_end_colours(&self.fs, &|n| shell.cvar(n).map(str::to_string));
        let mut out = Vec::new();
        match error {
            Some((e, _)) => self.ui.show_error(e, &self.shell, &mut out),
            None => self.ui.open_main(&self.shell, &mut out),
        }
        self.ui_pending.extend(out);
    }

    /// Carries out what a menu script asked for.
    fn ui_effects(&mut self, event_loop: &ActiveEventLoop, effects: Vec<frontend::UiEffect>) {
        use frontend::UiEffect;
        for effect in effects {
            match effect {
                UiEffect::ScriptMenuResponse { menu, response } => {
                    if !self.session.menu_response(&menu, &response)
                        && let Mode::Online(online) = &mut self.mode
                    {
                        let net = &mut online.net;
                        let cmd = play::join::script_menu_response(
                            &menu,
                            &response,
                            net.configstrings(),
                            &net.protocol().cs,
                            net.server_id(),
                        );
                        log::debug!("script menu response: {cmd}");
                        net.send_reliable(&cmd);
                    }
                }
                UiEffect::Command(_) | UiEffect::CommandAs { .. } | UiEffect::ExecOnCvar { .. } => {
                    let effects = effect.execute(&mut self.shell).unwrap_or_default();
                    self.apply(event_loop, effects);
                }
                UiEffect::Sound(alias) => {
                    self.audio.play_menu(&self.fs, &alias);
                }
                UiEffect::FocusSound { item, global } => {
                    // A name the menu set lacks registers as 0 (UI syscall
                    // 0x26), so the item falls back to `itemFocusSound`.
                    let alias = [item, global]
                        .into_iter()
                        .flatten()
                        .find(|a| self.audio.has_menu_alias(a));
                    if let Some(alias) = alias {
                        self.audio.play_menu(&self.fs, &alias);
                    }
                }
                UiEffect::RunMod(game) => self.run_mod(game),
                UiEffect::StartGame(game, server) => self.start_game(event_loop, game, server),
                UiEffect::StartServer(req) => {
                    self.start_server(&req, |app, n| app.shell.cvar(n).map(str::to_string));
                }
                UiEffect::LoadProfile(name) => self.load_profile(&name),
                UiEffect::Tell(text) => self.tell_player(text),
                UiEffect::MutePlayer(client) => {
                    if let Some(c) = self.session.cod2_mut() {
                        c.toggle_mute(client);
                    }
                }
            }
        }
    }

    /// Start New Server: runs `vcod-server` beside this executable, its output in `vcod-server.log`
    /// ([`Self::server_log`]), with each of `req.cvars` at its `value`. A server started earlier
    /// goes first; one still starting is the one the click meant.
    pub(crate) fn start_server(
        &mut self,
        req: &frontend::create::StartServer,
        value: impl Fn(&App, &str) -> Option<String>,
    ) {
        use frontend::create;
        if self.server_starting() {
            return;
        }
        self.lookup = None;
        if matches!(self.mode, Mode::Online(_)) {
            self.disconnect(None);
        }
        self.stop_server();
        let launched = (|| {
            let exe = create::server_exe()?;
            let port = create::free_port(28960).context("no free UDP port from 28960")?;
            let fs_game = match req.game {
                vcod_common::game::Game::Cod4 => self.cod4_fs_game(),
                _ => self.fs_game_cvar(),
            };
            let (mod_dir, vanilla) = (self.mod_dir.as_str(), self.fs.vanilla());
            let dirs = (&self.home, mod_dir, fs_game.as_deref(), vanilla);
            let args = create::server_args(req, port, dirs, &|n| value(self, n));
            let log = self.server_log();
            log::info!("starting {} {}", exe.display(), args.join(" "));
            let join = req.dedicated == 0;
            create::ServerProcess::spawn(req.game, &exe, &args, &req.map, port, log, join)
        })();
        match launched {
            Ok(server) => {
                console::log::print(&format!(
                    "vcod-server on port {}, log in {}",
                    server.port,
                    server.log.display()
                ));
                self.server_process = Some(server);
            }
            Err(e) => self.tell_player(format!("The server did not start: {e:#}")),
        }
    }

    fn server_log(&self) -> std::path::PathBuf {
        self.home.write(&self.mod_dir).join("vcod-server.log")
    }

    /// Ends the server Start New Server launched.
    pub(crate) fn stop_server(&mut self) {
        if let Some(server) = self.server_process.take() {
            self.stopping.retain(|s| !s.is_finished());
            self.stopping.push(server.stop());
        }
    }

    /// [`Self::stop_server`] for Dedicated No's, which goes with its game.
    pub(crate) fn stop_joined_server(&mut self) {
        if self.server_process.as_ref().is_some_and(|s| s.joined) {
            self.stop_server();
        }
    }

    /// A launched server has not answered yet.
    pub(crate) fn server_starting(&self) -> bool {
        self.server_process.as_ref().is_some_and(|s| s.starting())
    }

    /// Once a loop: Dedicated No's server is joined once it answers `getinfo`; a dedicated one's
    /// start, and the end of either before that, is told.
    fn poll_server(&mut self) {
        use frontend::create::JoinStep;
        let Some(server) = self.server_process.as_mut() else {
            return;
        };
        let (port, log) = (server.port, server.log.display().to_string());
        match server.poll(Instant::now()) {
            JoinStep::Wait => {}
            JoinStep::Up if server.joined => {
                self.connect(format!("127.0.0.1:{port}"));
                console::log::print(
                    "Your server runs, and rcon works on it with no password typed. \
                     rcon addbot 4 adds up to 4 bots to those already there.",
                );
            }
            JoinStep::Up => self.tell_player(format!(
                "Server running on port {port}. It stops when you quit vcod. Log: {log}"
            )),
            JoinStep::Fail(why) => {
                self.stop_server();
                self.tell_player(format!("{why} Full log: {log}"));
            }
        }
    }

    /// Once a loop: joins the server whose name was looked up. An unknown
    /// name leaves the game that is up alone.
    fn poll_lookup(&mut self) {
        let Some(to) = self.lookup.as_ref().and_then(|l| l.poll()) else {
            return;
        };
        if let Some(l) = self.lookup.take() {
            self.join_server(l.name, to);
        }
    }

    /// Shown while a name is looked up or a server starts; Esc ends the wait
    /// ([`Self::cancel_wait`]).
    pub(crate) fn wait_line(&self) -> Option<String> {
        let line = match (&self.lookup, &self.server_process) {
            (Some(l), _) => l.line(),
            (None, Some(s)) if s.starting() => format!("Starting the server on {}...", s.map),
            _ => return None,
        };
        Some(format!("{line} (Esc cancels)"))
    }

    /// Esc during [`Self::wait_line`]; false when nothing waits.
    fn cancel_wait(&mut self) -> bool {
        if self.lookup.take().is_some() {
            return true;
        }
        let starting = self.server_starting();
        if starting {
            self.stop_server();
        }
        starting
    }

    /// Opening the console lets go of the game's keys and the mouse; closing it captures the mouse
    /// again if it was captured before.
    fn toggle_console(&mut self) {
        // `Con_ToggleConsole_f` (CoD2MP_s.exe 0x403910): Shift opens it all the same.
        if self.fs.game() == vcod_common::game::Game::Cod2
            && self.shell.cvar_bool("con_restricted")
            && !self.modifiers.shift_key()
            && !self.console.open
        {
            return;
        }
        self.console.toggle();
        self.reset_dead_keys();
        if self.console.open {
            self.grab_before_console = self.grabbed;
            self.set_grab(false);
            self.clear_held_keys();
        } else if self.grab_before_console && !(self.ui.active() && !self.bypass_mouse()) {
            self.set_grab(true);
        }
    }

    /// The key that opened a text field may be a dead accent, which would land on the first letter.
    fn reset_dead_keys(&self) {
        if let Some(window) = &self.window {
            window.reset_dead_keys();
        }
    }

    /// The command an entered line runs: in every game's match a line without a slash is chat.
    fn line_command(&mut self, line: &str) -> Option<String> {
        let in_game = self.client_active();
        self.console.run_line(line, in_game)
    }

    fn console_line(&mut self, event_loop: &ActiveEventLoop, line: &str) {
        if let Some(cmd) = self.line_command(line) {
            let effects = self.shell.execute(&cmd);
            self.apply(event_loop, effects);
        }
    }

    /// A bound key or button's edge ([`Self::plays_binds`]).
    fn bound_key(&mut self, event_loop: &ActiveEventLoop, key: &str, pressed: bool) {
        // A gameplay press counts only while the mouse is captured; a
        // release always passes so nothing stays held.
        if pressed && !self.grabbed && self.shell.bind_is_gameplay(key) {
            return;
        }
        // A CoD4 board takes its keys' presses (`Scoreboard_HandleInput`).
        if pressed {
            let step = self.shell.cvar_i32("cg_scoreboardScrollStep").clamp(1, 8);
            if self.session.cod4_scoreboard_key(key, step) {
                return;
            }
        }
        let board = match (&mut self.hud, &self.mode) {
            (Some(hud), Mode::Online(_)) => Some(&mut hud.scoreboard),
            _ if self.session.live() => self.session.scoreboard_mut(),
            _ => None,
        };
        if let Some(board) = board
            && let Some(down) = board_takes(key, pressed, board.held())
        {
            let step = self.shell.cvar_i32("cg_scoreboardScrollStep");
            if down {
                board.scroll_down(step);
            } else {
                board.scroll_up(step);
            }
            return;
        }
        self.keys_down.retain(|k| k != key);
        if pressed {
            self.keys_down.push(key.to_string());
        }
        let servers = self.server_key(key).filter(|_| pressed);
        let mut effects = self.shell.key_event(key, pressed);
        effects.extend(servers);
        self.apply(event_loop, effects);
    }

    /// What a CoD4 server put on `key`, while the player has nothing on it and types nowhere.
    fn server_key(&self, key: &str) -> Option<console::shell::Effect> {
        if self.shell.is_bound(key) || self.typing() {
            return None;
        }
        self.session.server_key(key)
    }

    /// `IN_CenterView` (CoDMP.exe 0x40ab60, Mac 0x1875f0, iw3mp.exe
    /// 0x462d10): the view's pitch goes to 0.
    fn center_view(&mut self) {
        match &mut self.mode {
            Mode::Online(online) => {
                let net = &online.net;
                let delta = net
                    .snapshots()
                    .newest()
                    .map_or(0, |s| s.ps.get(net.protocol(), PsField::DeltaAngles0));
                online.player.input.center_view(delta);
            }
            Mode::Session(cam) => cam.pitch = 0.0,
            Mode::Idle | Mode::Fly(_) => {}
        }
    }

    /// `-mlook` under `cl_freelook` 0 levels the view (CoDMP.exe 0x40a460, CoD2 Mac 0x18957e,
    /// iw3mp.exe 0x462690).
    fn mlook_up(&mut self, effect: &console::shell::Effect) {
        let up = console::shell::Effect::Button(play::input::Action::MLook, false);
        if *effect == up && !self.shell.cvar_bool("cl_freelook") {
            self.center_view();
        }
    }

    /// True when a CoD2 or CoD4 session took `effect` (play::cod2_input, play::cod4_input).
    fn session_effect(&mut self, effect: &console::shell::Effect) -> bool {
        let taken = self.session.apply(effect, &self.shell, self.start);
        if taken {
            self.mlook_up(effect);
        }
        taken
    }

    /// Carries out what the console's commands asked for.
    fn apply(&mut self, event_loop: &ActiveEventLoop, effects: Vec<console::shell::Effect>) {
        use console::shell::Effect;
        let mut queue = std::collections::VecDeque::from(effects);
        while let Some(effect) = queue.pop_front() {
            if matches!(effect, Effect::MessageMode { .. }) {
                self.reset_dead_keys();
            }
            if self.session_effect(&effect) {
                continue;
            }
            match effect {
                Effect::Print(line) => console::log::print(&line),
                Effect::Clear => self.console.clear(),
                Effect::Connect(addr) => self.connect(addr),
                Effect::Reconnect => match self.connect_addr.clone() {
                    Some(addr) => self.connect(addr),
                    None => console::log::print("Not connected to a server."),
                },
                Effect::Record(name) => {
                    let dir = match self.session {
                        session::Session::Cod4(_) => self.cod4_demo_dirs()[0].clone(),
                        _ => self.demo_dirs()[0].clone(),
                    };
                    let made = match (&mut self.mode, self.session.record(&dir, name.as_deref())) {
                        (_, Some(made)) => made,
                        (Mode::Online(online), _) => {
                            start_record(&mut online.net, &dir, name.as_deref())
                        }
                        _ => Err("You must be in a level to record.".into()),
                    };
                    match made {
                        Ok(line) => console::log::print(&line),
                        Err(why) => self.tell_player(why),
                    }
                }
                Effect::StopRecord => match (&mut self.mode, self.session.stop_record()) {
                    (_, Some(reply)) => console::log::print(&reply),
                    (Mode::Online(online), _) if online.net.is_recording() => {
                        match online.net.stop_recording() {
                            Ok(_) => console::log::print("Stopped demo."),
                            Err(e) => console::log::print(&format!("ERROR: {e}")),
                        }
                    }
                    _ => console::log::print("Not recording a demo."),
                },
                Effect::Demo { name, timedemo } => {
                    self.lookup = None;
                    match self.fs.game() {
                        vcod_common::game::Game::Cod1 => self.play_demo(&name),
                        vcod_common::game::Game::Cod2 => self.play_cod2_demo(&name, timedemo),
                        vcod_common::game::Game::Cod4 => self.play_cod4_demo(&name, timedemo),
                    }
                }
                // A CoD4 session's `disconnect` (Leave Game's Yes) leaves
                // the server for the main menu.
                Effect::Disconnect if matches!(self.session, session::Session::Cod4(_)) => {
                    self.disconnect(None)
                }
                Effect::Disconnect => {
                    if self.in_game() || self.session.busy() {
                        self.disconnect(None);
                    } else if self.lookup.take().is_none() {
                        console::log::print("Not connected to a server.");
                    }
                }
                Effect::Quit => event_loop.exit(),
                Effect::ShellShock(args) => match &mut self.mode {
                    Mode::Online(online) => online.player.view.shock_command = Some(args),
                    _ => {
                        if self.session.shellshock(args).is_err() {
                            console::log::print("Unknown command \"cg_shellshock\"")
                        }
                    }
                },
                Effect::Screenshot { jpeg, args } => {
                    self.shot = Some(screenshot::parse(jpeg, &args));
                }
                Effect::Rcon(args) => self.rcon(&args),
                Effect::Forward(line) => match &mut self.mode {
                    Mode::Online(online) if online.net.state() != net::NetState::Disconnected => {
                        online.net.send_reliable(&line)
                    }
                    _ => console::log::print("Not connected to a server."),
                },
                // `CL_ForwardCommandToServer`: a key-up command goes nowhere,
                // a `+` one or one with no server is unknown.
                Effect::Unknown { word, line } => match &mut self.mode {
                    _ if word.starts_with('-') => {}
                    Mode::Online(online)
                        if online.net.state() != net::NetState::Disconnected
                            && !word.starts_with('+') =>
                    {
                        online.net.send_reliable(&line)
                    }
                    _ => console::log::print(&format!("Unknown command \"{word}\"")),
                },
                Effect::Button(action, down) if !matches!(self.mode, Mode::Online(_)) => {
                    self.input.key(action, down);
                }
                Effect::Impulse(action) if !matches!(self.mode, Mode::Online(_)) => {
                    self.input.stance_or_sight(action);
                }
                Effect::Button(action, down) => {
                    if let Mode::Online(online) = &mut self.mode {
                        online.player.input.key(action, down);
                        self.mlook_up(&effect);
                    }
                }
                Effect::CenterView => self.center_view(),
                Effect::Impulse(action) => {
                    if let Mode::Online(online) = &mut self.mode {
                        let (net, input) = (&mut online.net, &mut online.player.input);
                        // A held board takes both first (cgame 0x30038040).
                        if let (
                            play::input::Action::NextWeapon | play::input::Action::PrevWeapon,
                            Some(hud),
                        ) = (action, &mut self.hud)
                        {
                            let step = self.shell.cvar_i32("cg_scoreboardScrollStep");
                            if hud
                                .scoreboard
                                .take_cycle(action == play::input::Action::NextWeapon, step)
                            {
                                continue;
                            }
                        }
                        // In a UO seat they ask for the next or previous seat (uo cgame 0x300474c0,
                        // 0x30047550).
                        if matches!(
                            action,
                            play::input::Action::NextWeapon | play::input::Action::PrevWeapon
                        ) && let Some(s) = net.snapshots().newest()
                            && net.protocol().is_uo()
                            && s.ps.get(net.protocol(), PsField::EFlags)
                                & net::flags::EF_IN_VEHICLE_V22
                                != 0
                        {
                            net.send_reliable(if action == play::input::Action::NextWeapon {
                                "nextvehslot"
                            } else {
                                "prevvehslot"
                            });
                            continue;
                        }
                        let select = matches!(
                            action,
                            play::input::Action::Slot(_)
                                | play::input::Action::NextWeapon
                                | play::input::Action::PrevWeapon
                                | play::input::Action::AltWeapon
                        );
                        // The view and seat gates come before the delay and
                        // the stamp, so a refused bind leaves the name alone.
                        if select && !input.select_allowed(action) {
                            continue;
                        }
                        // `cg_weaponCycleDelay` (cgame 0x30038096): a select
                        // inside the delay from the name's stamp does nothing.
                        let delay = self.shell.cvar_i32("cg_weaponCycleDelay");
                        if select
                            && let Some(hud) = &self.hud
                            && !hud.weapon_cycle_allowed(delay)
                        {
                            continue;
                        }
                        // `weapalt` stamps only when it selects, and says so
                        // when the gun has no other mode (0x30037f90).
                        if action == play::input::Action::AltWeapon {
                            let now_ms =
                                ((Instant::now() - self.start).as_secs_f64() * 1000.0) as i32;
                            match (input.alt_weapon(), &mut self.hud) {
                                (play::input::AltWeapon::Selected, Some(hud)) => {
                                    hud.weapon_selected()
                                }
                                (play::input::AltWeapon::NoAlternate, Some(hud)) => hud
                                    .game_message(
                                        &self
                                            .localized
                                            .message("CGAME_THIS_WEAPON_HAS_NO_ALTERNATE"),
                                        now_ms,
                                    ),
                                _ => {}
                            }
                            continue;
                        }
                        input.key(action, true);
                        input.key(action, false);
                        if let (true, Some(hud)) = (select, &mut self.hud) {
                            hud.weapon_selected();
                        }
                    }
                }
                // `weapon <name|number>` (0x30038130): no cycle delay, a name
                // looked up in configstring 7 first.
                Effect::Weapon(arg) => {
                    if let Mode::Online(online) = &mut self.mode {
                        let (net, input) = (&mut online.net, &mut online.player.input);
                        let names = net.configstrings().get(7).map_or("", String::as_str);
                        let index = |name: &str| {
                            vcod_common::weapon_table::index_of(names, name)
                                .and_then(|i| u8::try_from(i).ok())
                        };
                        if input.weapon_command(&arg, index)
                            && let Some(hud) = &mut self.hud
                        {
                            hud.weapon_selected();
                        }
                    }
                }
                // The server never pushes scores: `score` goes out on the down edge, and every 2 s
                // while the board is up (docs/research/cod11-hud-protocol.md, sections 3.1 and 4).
                Effect::Scores(down) => {
                    if let (Mode::Online(online), Some(hud)) = (&mut self.mode, &mut self.hud) {
                        let now = (Instant::now() - self.start).as_secs_f64();
                        if !down {
                            hud.scoreboard.release(now);
                        } else if hud.scoreboard.press(now) {
                            online.net.send_reliable("score");
                        }
                    }
                }
                Effect::MessageMode { team } => {
                    if let (Mode::Online(online), Some(hud)) = (&mut self.mode, &mut self.hud) {
                        online.player.input.release_all();
                        hud.chat_field = Some(hud::ChatField {
                            team,
                            text: String::new(),
                        });
                    }
                }
                Effect::ToggleConsole => self.toggle_console(),
                Effect::ToggleMenu if self.in_game() => self.toggle_menu(event_loop),
                Effect::ToggleMenu => {}
                Effect::ToggleOverlay => self.debug_overlay = !self.debug_overlay,
                Effect::CycleCull => {
                    self.cull_mode = self.cull_mode.next();
                    console::log::print(&format!("culling {}", self.cull_mode));
                }
                Effect::Userinfo => {
                    if let Mode::Online(online) = &mut self.mode {
                        online.net.set_userinfo(self.shell.userinfo());
                    }
                    self.session.set_userinfo(&self.shell.userinfo());
                }
                Effect::SaveConfig => self.config.mark(),
                // Only a CoD4 session keeps keys of a server's.
                Effect::Rebound(_) => {}
                Effect::Exec { file, origin } => self.exec_file(event_loop, &file, origin),
                // after the exec'd file, ahead of what was queued behind it
                Effect::Then(rest) => {
                    for e in self.shell.resume(rest).into_iter().rev() {
                        queue.push_front(e);
                    }
                }
                Effect::Wait { frames, rest } => {
                    for e in self.shell.hold(frames, rest).into_iter().rev() {
                        queue.push_front(e);
                    }
                }
                Effect::WriteConfig(name) => match self.config.write_copy(&self.shell, &name) {
                    Ok(file) => console::log::print(&format!("Writing {file}.")),
                    Err(why) => self.tell_player(why),
                },
                // CoD2's and CoD4's; a CoD1 client has no such command.
                Effect::OpenScriptMenu { .. } => {}
                // cgame 0x300140e0: only with the client's own view (`pm_flags` 0x40000) and
                // `CA_ACTIVE` (CoDMP.exe 0x4034f9). Every menu closes first.
                Effect::QuickMessage => {
                    let mut out = Vec::new();
                    if self
                        .session
                        .quick_message(&mut self.ui, &self.shell, &mut out)
                    {
                        self.ui_pending.extend(out);
                        self.grab_before_console = false;
                        self.sync_menu_mouse();
                    } else if let Mode::Online(online) = &mut self.mode
                        && plays_own_view(&online.net, &online.phase)
                    {
                        let join = &mut online.player.join;
                        let mut out = Vec::new();
                        if self.ui.open_quick_message(&self.shell, &mut out) {
                            join.quick_message_opened();
                        } else {
                            join.quick_message_missing();
                        }
                        self.ui_pending.extend(out);
                    }
                }
                Effect::QuickMap => self.quick_map(),
                Effect::UiLoad => {
                    let list = self.shell.cvar("ui_menuFiles").unwrap_or("").to_string();
                    let mut out = Vec::new();
                    let language = self.shell.cvar("cl_language").unwrap_or("").to_string();
                    self.ui
                        .reload(&self.fs, &list, &language, &self.shell, &mut out);
                    self.ui_pending.extend(out);
                }
                Effect::SndRestart => {
                    // `snd_restart` (CoDMP.exe 0x40fdf0) re-registers the `mss_*` cvars (0x44fe60),
                    // then runs `vid_restart` (0x40fe0c calls 0x40fbe0).
                    if self.refuse_restart("Listen server cannot sound restart.") {
                        continue;
                    }
                    self.shell.apply_latched_sound();
                    let rate = audio::bank::mixer_rate(sound_khz(&self.shell));
                    self.audio.restart(&self.fs, rate);
                    // The streams `audio.restart` brought back outlive
                    // the restart's stop (0x40fea7 restores after 0x40fbe0).
                    self.vid_restart(event_loop, false);
                }
                Effect::VidRestart => self.vid_restart(event_loop, true),
                Effect::ApplyPicmip => self.apply_picmip(event_loop),
            }
        }
    }

    /// `CL_Vid_Restart_f` (CoDMP.exe 0x40fbe0). `stop_sounds` is false under `snd_restart`, whose
    /// restored streams stay.
    fn vid_restart(&mut self, event_loop: &ActiveEventLoop, stop_sounds: bool) {
        if self.refuse_vid_restart() {
            return;
        }
        if stop_sounds {
            self.vid_restart_stop_sounds();
        }
        self.shell.apply_latched_video();
        // A Mods pick the listen server refused takes effect now
        // (`FS_Restart` on a modified `fs_game`, 0x40fd66).
        if !matches!(self.mode, Mode::Online(_)) {
            self.switch_fs_game(self.fs_game_cvar(), self.fs_lists.clone());
        }
        check_language(&mut self.shell, &self.fs);
        // `cl_language` is latched: a new one takes effect here
        if self.fs.game() == vcod_common::game::Game::Cod1 {
            self.localized = load_strings(&self.fs, &self.shell);
        }
        self.vid_restart_ui();
        self.ignore_hw_gamma = ignore_hw_gamma(&self.shell);
        // Rebuild only when the format, the MSAA, an image setting or the baked table moved
        // (cod11-gamma.md 4); retail reloads every image.
        self.shell.set_picmip();
        let textures = self.texture_settings();
        let samples = renderer::aa_samples(self.shell.cvar_f32("r_aaSamples"));
        let baked = image_gamma(&mut self.shell, self.ignore_hw_gamma, self.fs.game());
        if self.renderer.as_ref().is_some_and(|r| {
            r.hdr() != hdr_cvar(&self.shell)
                || textures != self.textures
                || samples != r.samples()
                || baked != r.image_gamma()
        }) {
            self.rebuild_renderer(event_loop);
        }
        if let Some(w) = self.window.clone() {
            let mode = video_mode_or(self.window_size, &self.shell);
            if let Some(size) = apply_video_mode(&w, mode, None) {
                let picked = self.mode_size.replace(size) != Some(size);
                if picked || !w.is_maximized() {
                    self.request_size(&w, size);
                }
            }
            self.refresh_mode_lists(&w);
        }
        self.restart_cgame();
    }

    /// The mode lists off the window's monitor: before the first window a Wayland session may name
    /// no monitor at all.
    fn refresh_mode_lists(&mut self, window: &Window) {
        if !matches!(
            self.fs.game(),
            vcod_common::game::Game::Cod2 | vcod_common::game::Game::Cod4
        ) {
            return;
        }
        if let Some(m) = window
            .current_monitor()
            .or_else(|| window.primary_monitor())
        {
            set_cod2_mode_lists(&mut self.shell, Some(m));
        }
    }

    /// CoD4's `r_applyPicmip` (iw3mp.exe 0x5f2c80, 0x617520, 0x5f2c20) and CoD2's (Mac 0xf328c) by
    /// a renderer rebuild, with no UI restart.
    fn apply_picmip(&mut self, event_loop: &ActiveEventLoop) {
        if self.fs.game() == vcod_common::game::Game::Cod1 {
            return;
        }
        self.shell.set_picmip();
        let textures = self.texture_settings();
        if self.renderer.is_some() && textures != self.textures {
            self.rebuild_renderer(event_loop);
        }
    }

    /// `S_StopAllSounds(1)` (CoDMP.exe 0x44fa40), with a game or without one
    /// (docs/research/cod11-front-end.md section 17, "The cgame restart"). The offline viewer has
    /// no retail counterpart and keeps its ambient.
    fn vid_restart_stop_sounds(&mut self) {
        if !self.mode.keeps_sounds_on_vid_restart() {
            self.audio.stop_for_vid_restart();
        }
    }

    /// A CoD2 session is read on its own thread meanwhile: the world's materials take long on a
    /// software adapter.
    fn build_renderer(&mut self, window: Arc<Window>) -> Result<Renderer> {
        self.session.park();
        let r = self.build_renderer_now(window);
        self.session.finish_pump();
        r
    }

    /// 1.1's and 1.5's client refuses an image over a `#N` level of the wrong size, UO's filters
    /// the level.
    fn texture_settings(&self) -> texture_settings::TextureSettings {
        let mut t = texture_cvars(&self.shell, self.textures.filter);
        let cod1 = self.fs.game() == vcod_common::game::Game::Cod1;
        t.refuse_bad_levels = cod1 && !net::protocol::install_protocol(&self.fs).is_uo();
        // 0x4ebf20 reads its integer (0x4ec256)
        t.color_mips = cod1 && self.shell.cvar_bool("r_colorMipLevels");
        t
    }

    fn build_renderer_now(&mut self, window: Arc<Window>) -> Result<Renderer> {
        self.textures = self.texture_settings();
        self.texture_mode_seen = texture_mode_key(&self.shell).map(str::to_string);
        let samples = renderer::aa_samples(self.shell.cvar_f32("r_aaSamples"));
        let mut r = Renderer::new(
            window,
            &self.fs,
            hdr_cvar(&self.shell),
            self.textures,
            samples,
        )?;
        r.set_image_gamma(image_gamma(
            &mut self.shell,
            self.ignore_hw_gamma,
            self.fs.game(),
        ));
        self.give_level(&mut r)?;
        Ok(r)
    }

    /// The world and the view weapon, into a renderer that has neither.
    fn give_level(&mut self, r: &mut Renderer) -> Result<()> {
        if let Some(w) = &mut self.world {
            if let Some(lib) = &w.materials {
                r.set_material_lib(lib.clone());
            }
            // the start's parse, else the map read again; dropped once loaded
            let bsp = match w.bsp.take() {
                Some(bsp) => bsp,
                None => w.source.read(&self.fs, &self.home)?,
            };
            r.load_world(&bsp, &self.fs)?;
            r.set_outdoor_source(w.outdoor.clone());
            if w.fog.is_some() {
                r.set_fog(w.fog, 0.0);
            }
            // Offline there is no snapshot to place the brush models, so
            // every one stands where the map put it.
            if !matches!(self.mode, Mode::Online(_)) {
                r.set_submodels(
                    &(1..w.models)
                        .map(|m| (m, glam::Mat4::IDENTITY))
                        .collect::<Vec<_>>(),
                );
            }
        }
        if !self.viewmodel.is_empty() {
            r.set_viewmodel(&self.fs, &self.viewmodel);
        }
        Ok(())
    }

    /// Rebuilds the renderer and the entity scene, whose model handles index the old one; a live
    /// game starts a fresh scene, as a gamestate does.
    fn rebuild_renderer(&mut self, event_loop: &ActiveEventLoop) {
        let Some(window) = self.window.clone() else {
            return;
        };
        // the old surface must go before the new one is made
        let old = self.renderer.take().map(|mut r| r.take_prewarmed());
        match self.build_renderer(window) {
            Ok(mut r) => {
                r.prewarm_as(&self.fs, &old.unwrap_or_default());
                self.renderer = Some(r);
            }
            Err(e) => return self.fail(event_loop, e),
        }
        if let Mode::Online(online) = &mut self.mode
            && let Phase::Live(live) = &mut online.phase
        {
            live.scene = entities::EntityScene::new();
            if let Some(r) = &mut self.renderer {
                r.set_hud_weapons(Some(&live.weapons));
            }
        }
        // The CoD2 draw's model handles died with the old renderer.
        self.session.reset_render();
        self.cod4_prewarm();
    }

    /// `r_textureMode` (`RE_BeginFrame`, 0x4de1db) and CoD4's mip and anisotropy dvars
    /// (`RB_UpdateBackEndDvarOptions`, iw3mp.exe 0x6154e0) are read every frame: vcod swaps the
    /// renderer's shared samplers.
    fn texture_mode_changed(&mut self) {
        let seen = texture_mode_key(&self.shell);
        if seen == self.texture_mode_seen {
            return;
        }
        self.texture_mode_seen = seen.map(str::to_string);
        match texture_filters(&self.shell) {
            None => console::log::print("bad filter name"),
            Some(f) => {
                self.textures.filter = f;
                if let Some(r) = &mut self.renderer {
                    r.set_texture_filter(f);
                }
            }
        }
    }

    /// Off the paks (`default_mp.cfg` lives in `localized_english_pak0.pk3`) or else out of
    /// [`exec_dirs`]. A file that execs itself stops at a fixed depth.
    fn exec_file(
        &mut self,
        event_loop: &ActiveEventLoop,
        file: &str,
        origin: console::shell::Origin,
    ) {
        // The config itself, with what changed since it was written.
        if file.to_ascii_lowercase().contains("vcod_mp") {
            self.config.flush(&self.shell);
        }
        let dirs = exec_dirs(self.config.path(), &self.home, &self.mod_dir);
        let text = exec_text(&self.fs, &dirs, file, origin);
        let Some(text) = text else {
            console::log::print(&format!("couldn't exec {file}"));
            return;
        };
        if self.exec_depth >= console::shell::EXEC_DEPTH {
            self.shell.execs_too_deep(file);
            return;
        }
        console::log::print(&format!("execing {file}"));
        self.exec_depth += 1;
        let text = vcod_common::text::utf8_or_latin1(text);
        let effects = self.shell.execute_as(&text, origin);
        self.apply(event_loop, effects);
        self.exec_depth -= 1;
    }

    /// The drawn `serverTime`; `None` with no game drawn.
    fn digest_time(&self) -> Option<i32> {
        if self.session.live() {
            return self.session.frame_time();
        }
        match &self.mode {
            Mode::Online(online) if let Phase::Live(live) = &online.phase => {
                live.clock.delta().map(|_| live.clock.server_time())
            }
            _ => None,
        }
    }

    /// The `demos/` of the server's or the player's mod directory, then of the base one, the first
    /// the one to write to. Last the CoD2 profile's, where an older vcod recorded.
    fn demo_dirs(&self) -> Vec<std::path::PathBuf> {
        demo_dirs(
            self.config.path(),
            &self.home,
            &self.fs_game,
            &self.mod_dir,
            &self.shell,
        )
    }

    /// CoDMP.exe 0x40eb40 (docs/research/cod11-demos.md).
    fn play_demo(&mut self, name: &str) {
        let Some((path, proto)) = play::demos::find(&self.demo_dirs(), name) else {
            self.tell_player(format!(
                "No demo named {name} in {}. Check the name and the folder.",
                self.demo_dirs()[0].display()
            ));
            return;
        };
        let data = match std::fs::read(&path) {
            Ok(d) => d,
            Err(e) => {
                self.tell_player(format!("The demo {} does not open: {e}", path.display()));
                return;
            }
        };
        if matches!(self.mode, Mode::Online(_)) {
            self.disconnect(None);
        }
        log::info!("playing {}", path.display());
        let net = net::NetClient::play_demo(net::UdpTransport::none(), Instant::now(), proto, data);
        self.enter_online(online_mode(net, None, None), None, &format!("demo {name}"));
    }

    fn enter_online(&mut self, mode: Mode, addr: Option<String>, title: &str) {
        if self.hud.is_none() {
            self.hud = load_hud(&self.fs);
            self.localized = load_strings(&self.fs, &self.shell);
        }
        self.unload_world();
        self.ui.close_all();
        self.mode = mode;
        self.connect_addr = addr;
        self.timedemo = Default::default();
        self.set_title(format!("{} — {title}", version_tag()));
        if self.console.open {
            self.toggle_console();
        }
    }

    /// `CL_PlayDemo_f` (Mac 0x14c288, docs/research/cod2-demos.md): any game is left first, the map
    /// loaded as a server's. A missing file is `EXE_ERR_NOT_FOUND`.
    fn play_cod2_demo(&mut self, name: &str, timedemo: bool) {
        let file = vcod_cod2::net::demo::file_name(name);
        let path = self
            .demo_dirs()
            .into_iter()
            .filter_map(|d| vcod_common::game_dir::confined(&d, &file))
            .find(|p| p.is_file());
        if self.in_game() || self.session.busy() {
            self.disconnect(None);
        }
        let Some(path) = path else {
            return self.disconnect(Some(format!("EXE_ERR_NOT_FOUND\u{15}demos/{file}")));
        };
        log::info!("playing {}", path.display());
        // `timedemo`'s csv goes where `record` writes.
        let csv_dir = self.demo_dirs()[0].clone();
        let r_mode = self.shell.int("r_mode");
        let played = std::fs::read(&path)
            .map_err(anyhow::Error::from)
            .and_then(|data| play::cod2::Cod2Session::play_demo(data, timedemo))
            .and_then(|mut s| {
                if let Some(p) = s.playback_mut() {
                    p.write_csv(csv_dir, r_mode);
                }
                self.enter_cod2(s)
            });
        if let Err(e) = played {
            return self.disconnect(Some(format!("{e:#}")));
        }
        self.connect_addr = None;
        self.set_title(format!("{} — demo {name}", version_tag()));
        if self.console.open {
            self.toggle_console();
        }
    }

    /// `Com_Frame`'s wait (CoDMP.exe 0x437f40), then the screen's: the next frame reads its input
    /// behind both.
    fn pace_frame(&mut self) {
        let _pace = frame_prof::span(frame_prof::Stage::Pace);
        let hidden = self.renderer.as_ref().is_some_and(|r| r.hidden);
        let min = frame_min_ms(self.shell.cvar_i32("com_maxfps"), hidden);
        loop {
            let now_ms = (Instant::now() - self.start).as_millis() as u64;
            if now_ms >= self.frame_ms + min {
                self.frame_ms = now_ms;
                break;
            }
            let due = self.start + std::time::Duration::from_millis(self.frame_ms + min);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        if let Some(r) = &mut self.renderer {
            r.begin_frame();
        }
    }

    /// `CL_DemoCompleted` (CoDMP.exe 0x40e920), then `CL_NextDemo` (0x40ed80), which runs
    /// `nextdemo` once and clears it.
    fn demo_completed(&mut self, event_loop: &ActiveEventLoop) {
        let line = self
            .shell
            .cvar_bool("timedemo")
            .then(|| self.timedemo.report())
            .flatten();
        self.demo_finished(event_loop, line);
    }

    /// `CL_DemoCompleted`'s tail on every game.
    fn demo_finished(&mut self, event_loop: &ActiveEventLoop, timedemo: Option<String>) {
        if let Some(line) = timedemo {
            console::log::print(&line);
        }
        self.disconnect(None);
        let effects = self.shell.run_nextdemo();
        self.apply(event_loop, effects);
    }

    /// CoDMP.exe 0x40f880: to the server once its `connectResponse` came, else to `rconAddress`
    /// (port 28960 when it names none). CoD2 and CoD4 log in instead (`Session::login_rcon`).
    fn rcon(&mut self, args: &[String]) {
        use console::rcon;
        let own = self.server_process.as_ref().map(|s| &s.rcon);
        if let Some(lines) =
            (self.session).login_rcon(&mut self.cod4_rcon, &mut self.rcon, own, args)
        {
            lines.iter().for_each(|l| console::log::print(l));
            return;
        }
        let joined = match &mut self.mode {
            Mode::Online(online) => Some(&mut online.net).filter(|n| {
                matches!(
                    n.state(),
                    net::NetState::LoadingGamestate | net::NetState::Active
                )
            }),
            _ => None,
        };
        let address = self.shell.cvar("rconAddress").unwrap_or("");
        let typed = self.shell.cvar("rconPassword").unwrap_or("");
        if joined.is_none() && net::master::is_host_name(address) {
            let line = (typed.to_string(), args.to_vec());
            if let Some(told) = self.rcon_waiting.send_to(address, line) {
                console::log::print(&told);
            }
            return;
        }
        let host = net::master::parse_ip(address).filter(|_| joined.is_none());
        let to = match &joined {
            Some(net) => net.transport().peer(),
            None => host.map(std::net::SocketAddr::V4),
        };
        let Some(packet) = rcon::packet(typed, own, to, args) else {
            console::log::print(rcon::TOO_LONG);
            return;
        };
        if let Some(net) = joined {
            net.send_oob(&packet);
            return;
        }
        if address.is_empty() {
            console::log::print(rcon::NOT_CONNECTED);
            return;
        }
        match host {
            Some(to) => self.rcon.send(to, &packet),
            None => {
                let why = format!(
                    "rconAddress \"{address}\" is not an address. Example: set rconAddress \
                     1.2.3.4:28960"
                );
                self.tell_player(why);
            }
        }
    }

    /// Once a loop: sends the `rcon` lines whose server's name was looked up.
    fn poll_rcon(&mut self) {
        use console::rcon;
        loop {
            let own = self.server_process.as_ref().map(|s| &s.rcon);
            let answer = if let Some(a) = self.rcon_waiting.poll() {
                if let Some(to) = a.to {
                    for (typed, args) in &a.lines {
                        match rcon::packet(typed, own, Some(to.into()), args) {
                            Some(packet) => self.rcon.send(to, &packet),
                            None => console::log::print(rcon::TOO_LONG),
                        }
                    }
                }
                a
            } else if let Some((a, outs)) = self.cod4_rcon.poll(own) {
                for out in outs {
                    let lines = self.session.rcon_out(out, &mut self.rcon);
                    lines.iter().for_each(|l| console::log::print(l));
                }
                a
            } else {
                return;
            };
            if answer.to.is_none() {
                self.tell_player(net::master::not_found(&answer.name));
            }
        }
    }

    /// A host name joins once a helper thread has its address (`poll_lookup`). Like retail's
    /// `CL_Connect_f`, the join closes the console.
    fn connect(&mut self, addr: String) {
        self.lookup = None;
        if net::master::is_host_name(&addr) {
            let lookup = frontend::scan::Lookup::start(&addr);
            console::log::print(&lookup.line());
            self.lookup = Some(lookup);
            return;
        }
        let to = net::master::parse_ip(&addr);
        self.join_server(addr, to);
    }

    /// Leaves any server and joins `to`, typed as `addr`.
    fn join_server(&mut self, addr: String, to: Option<std::net::SocketAddrV4>) {
        let Some(to) = to else {
            self.tell_player(net::master::not_found(&addr));
            return;
        };
        if matches!(self.mode, Mode::Online(_)) {
            self.disconnect(None);
        }
        // Joining elsewhere ends Dedicated No's server, waiting or not.
        let own = |port| std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port);
        if self
            .server_process
            .as_ref()
            .is_some_and(|s| to != own(s.port))
        {
            self.stop_joined_server();
        }
        match self.fs.game() {
            vcod_common::game::Game::Cod1 => {}
            vcod_common::game::Game::Cod2 => return self.connect_cod2(addr),
            vcod_common::game::Game::Cod4 => {
                let password = self.shell.cvar("password").unwrap_or("").to_string();
                return self.connect_cod4(addr, password);
            }
        }
        let install = net::protocol::install_protocol(&self.fs);
        let mut net = match net::NetClient::connect_from(&to.to_string(), install) {
            Ok(net) => net,
            Err(e) => {
                self.tell_player(format!("{e:#}"));
                return;
            }
        };
        net.set_userinfo(self.shell.userinfo());
        log::info!("connecting to {addr}");
        vcod_common::laps::begin_load(format!("cod1 connect {addr}"));
        let mode = online_mode(net, self.team.clone(), self.weapon.clone());
        self.enter_online(mode, Some(addr), "connecting");
    }

    /// One window or loop event's work: a panic with a game up costs that game
    /// ([`Self::contain_game`]), as retail's `Com_Error(ERR_DROP)`. A panic or an error in the
    /// renderer's build ends vcod.
    fn guarded(&mut self, event_loop: &ActiveEventLoop, f: impl FnOnce(&mut Self)) {
        if !self.contain_game(f) {
            return;
        }
        self.rebuild_renderer(event_loop);
        // The frame that panicked did not ask for the next one.
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Runs `f`; true once a panic in it has dropped the game, a demo or a join for the main menu,
    /// the renderer with it. The panic goes on and ends vcod with none of them up, when the drop
    /// panics too, and when too many came in a row (`contain::Recent`).
    fn contain_game(&mut self, f: impl FnOnce(&mut Self)) -> bool {
        use vcod_common::contain;
        // `f` may have taken the game's state apart before it panicked, or
        // started the game.
        let up = self.game_or_join();
        let Err(why) = contain::catch(false, || f(self)) else {
            return false;
        };
        // A marked config holds only finished changes: the mark comes after them, and what reads a
        // whole config into the shell unmarks it first (`config_file`).
        let kept = contain::catch(false, || self.config.flush(&self.shell));
        if kept.is_err() || !(up || self.game_or_join()) || !self.panics.note(Instant::now()) {
            std::panic::resume_unwind(Box::new(why));
        }
        log::error!("the game ends on a panic: {why}");
        let dropped = contain::catch(false, || {
            self.renderer = None;
            // A menu script or an exec cut short leaves its count of nested ones up, which would
            // refuse the error popup.
            self.ui.close_all();
            if self.fs.game() != vcod_common::game::Game::Cod4 {
                restart_ui(
                    &mut self.ui,
                    &mut self.shell,
                    &self.fs,
                    &self.home,
                    &self.mod_dir,
                );
            }
            self.ui_pending.clear();
            self.key_releases.clear();
            self.exec_depth = 0;
            self.shot = None;
            self.timedemo = Default::default();
            self.fx = fx::sim::FxSystem::new();
            self.client_bullets = Default::default();
            self.disconnect(Some(format!(
                "\u{15}vcod error: {}",
                fatal::popup_text(&why)
            )));
        });
        if let Err(why) = dropped {
            std::panic::resume_unwind(Box::new(why));
        }
        true
    }

    /// A game, a demo or a join is up: what a disconnect ends.
    fn game_or_join(&self) -> bool {
        self.in_game() || self.joining()
    }

    /// `CL_Disconnect` for the main menu, with `reason`, localized as a message (CoDMP.exe
    /// 0x435a40, docs/research/cod11-front-end.md section 15), in the error popup when the server
    /// or the load ended the game.
    fn disconnect(&mut self, reason: Option<String>) {
        self.end_game(reason, false);
    }

    /// `notice` titles a CoD4 reason as the server's notice.
    fn end_game(&mut self, reason: Option<String>, notice: bool) {
        if reason.is_none() {
            self.lookup = None;
        }
        // A CoD4 join still on the connect screen is called off, back to
        // the main menu when nothing says why.
        if reason.is_none() && self.cancel_cod4_join() {
            return;
        }
        if let Some(l) = self.cod4_loading.take() {
            l.cancel();
        }
        if let Mode::Online(online) = &mut self.mode {
            online.net.disconnect();
        }
        self.leave_cod2();
        self.config.flush(&self.shell);
        self.connection_ended();
        let mut reason = reason.map(|r| self.localized.message(&r));
        // A server Start New Server launched that died says why in its log.
        if let (Some(r), Some(server)) = (&mut reason, &mut self.server_process)
            && server.joined
            && let Some(status) = server.exited()
        {
            r.push_str(&format!(
                " (vcod-server {status}, see {})",
                server.log.display()
            ));
        }
        // Leaving the game stops the server Dedicated No started, as retail shuts its own down on
        // every disconnect (front-end doc section 18). A dedicated one keeps running.
        self.stop_joined_server();
        if let Some(reason) = &reason {
            log::error!("{reason}");
        }
        self.unload_world();
        self.leave_fs_game();
        self.mode = Mode::Idle;
        self.set_grab(false);
        self.set_title(version_tag());
        self.enter_menu(reason.as_deref().map(|r| (r, notice)));
    }

    /// What a server set goes with it ([`console::shell::Shell::connection_ended`]).
    pub(crate) fn connection_ended(&mut self) {
        if self.shell.connection_ended() {
            let restart = frontend::UiEffect::Command("vid_restart".into());
            self.ui_pending.push(restart);
        }
    }

    /// Off a server's pak lists. `CL_Disconnect` leaves the `fs_game` cvar, so a server's mod stays
    /// until a systeminfo or the Mods menu names another (docs/research/cod11-front-end.md, section
    /// 16).
    fn leave_fs_game(&mut self) {
        self.switch_fs_game(self.fs_game_cvar(), ServerPaks::default());
    }

    /// `cl_avidemo`'s fixed frame step, queueing its silent shot
    /// (`screenshot::avidemo`).
    fn avidemo(&mut self) -> Option<std::time::Duration> {
        let frames = self.shell.cvar_i32("cl_avidemo");
        if frames == 0 {
            return None;
        }
        let timescale = match self.shell.cvar("timescale") {
            Some(_) => self.shell.cvar_f32("timescale"),
            None => 1.0,
        };
        let f = screenshot::avidemo(
            self.fs.game(),
            net::protocol::install_protocol(&self.fs).is_uo(),
            frames,
            timescale,
            self.client_active(),
            self.shell.cvar_bool("cl_forceavidemo"),
        )?;
        if let Some(shot) = f.shot {
            self.shot = Some(screenshot::Command::Screen(shot));
        }
        Some(f.step)
    }

    /// A `timedemo`'s frame step: `cg.time`'s, on which retail runs the effects, the fades and the
    /// view weapon.
    fn timedemo_step(&self) -> Option<std::time::Duration> {
        let timed = match &self.mode {
            Mode::Online(online) if let Phase::Live(_) = online.phase => {
                online.net.is_demo() && self.shell.cvar_bool("timedemo")
            }
            _ => self.session.timedemo(),
        };
        timed.then_some(std::time::Duration::from_millis(
            play::clock::TIMEDEMO_MS as u64,
        ))
    }

    /// `cls.state` at `CA_ACTIVE`: a game or a demo past its first
    /// snapshot.
    fn client_active(&self) -> bool {
        match &self.mode {
            Mode::Online(online) => online.net.state() == net::NetState::Active,
            _ => self.session.frame_time().is_some(),
        }
    }

    /// `fs_homepath/<fs_gamedir>`, where shots write: the mod's folder
    /// under `fs_game`, else the base game's.
    fn gamedir(&self) -> std::path::PathBuf {
        let game = match self.fs.game() {
            vcod_common::game::Game::Cod4 => self.cod4_fs_game(),
            _ => self.fs_game.clone(),
        };
        self.home.write(game.as_ref().unwrap_or(&self.mod_dir))
    }

    /// The directory to layer over `mod_dir`: the Mods menu's pick or the last systeminfo's.
    fn fs_game_cvar(&self) -> Option<String> {
        net::download::mod_dir(self.shell.cvar("fs_game").unwrap_or(""), &self.mod_dir)
    }

    /// The search path opened again under a server's `lists`, and all that was read off the old one
    /// dropped or read again ([`reopen_fs`]). The fake checksum, the menus and the map are the
    /// caller's.
    fn reopen_search_path(&mut self, game: Option<String>, lists: ServerPaks) -> Result<()> {
        let fs_game = game.as_deref().filter(|_| !self.fs.vanilla());
        reopen_fs(
            self.home.search(self.fs.game(), &self.mod_dir, fs_game),
            &lists,
            &mut self.fs,
            &self.shell,
            &mut self.localized,
            &mut self.hud,
            &mut self.audio,
            &mut self.fx,
            &mut self.quick_chat,
        )?;
        self.fs_game = game;
        self.fs_lists = lists;
        if let Some(r) = &mut self.renderer {
            r.reopen(&self.fs);
        }
        if let Mode::Online(online) = &mut self.mode {
            online.player.view.reopen();
        }
        Ok(())
    }

    /// Reopens the search path over `game` under `lists` and rebuilds the front end off it. Nothing
    /// happens when that is the search path already, nor on CoD4, whose loads open their own.
    fn switch_fs_game(&mut self, game: Option<String>, lists: ServerPaks) {
        if self.fs.game() == vcod_common::game::Game::Cod4 {
            return;
        }
        if self.fs_game == game && self.fs.reads_same_under(&lists) {
            self.fs_lists = lists;
            return;
        }
        // `vid_restart` restarts on a modified `fs_game`; a disconnect
        // leaving the lists does not.
        let restart = self.fs_game != game;
        match self.reopen_search_path(game, lists) {
            Ok(()) => {
                if restart {
                    self.fs.restart_fake_checksum();
                }
                // Only a disconnect switches with a game up, and it drops
                // the game anyway.
                if let Err(e) = self.restart_ui() {
                    log::debug!("{e}");
                }
            }
            Err(e) => self.tell_player(unopened(&e)),
        }
    }

    /// `CL_Vid_Restart_f` refuses while `sv_running` (CoDMP.exe 0x40fbf8); the server Dedicated No
    /// started stands in for retail's own.
    fn refuse_vid_restart(&mut self) -> bool {
        self.refuse_restart("Listen server cannot video restart.")
    }

    /// Prints `why` and answers true while a Dedicated No server we joined runs.
    fn refuse_restart(&mut self, why: &str) -> bool {
        let running = self
            .server_process
            .as_mut()
            .is_some_and(|s| s.joined && s.exited().is_none());
        if running {
            console::log::print(why);
        }
        running
    }

    /// CoD2's `Com_ChangePlayerProfile` (Mac 0x111936): the profile's config runs when it has one,
    /// else it is written from what is set now. Retail resets every dvar first; vcod keeps what the
    /// file does not set.
    fn load_profile(&mut self, name: &str) {
        let players = self.home.write(&self.mod_dir).join("players");
        let Some(dir) = vcod_common::game_dir::confined_component(&players, name) else {
            self.tell_player(format!(
                "The profile {name} has a name that no folder can have. Create one with another name."
            ));
            return;
        };
        self.config.flush(&self.shell);
        if let Some(why) = config_file::name_profile(&players, name) {
            self.tell_player(why);
        }
        self.config.switch(dir.join(CONFIG_FILE));
        self.shell
            .execute(&format!("set com_playerProfile \"{name}\""));
        let dirs = exec_dirs(self.config.path(), &self.home, &self.mod_dir);
        load_profile_config(&mut self.shell, &self.fs, &dirs, &mut self.config);
        log::info!("player profile {name}: {}", self.config.path().display());
    }

    /// The Mods menu's `RunMod` (and `Quake3` with `None`): `fs_game`, then a `vid_restart` that
    /// keeps the connection (docs/research/cod11-front-end.md section 17).
    fn run_mod(&mut self, game: Option<String>) {
        log::info!("fs_game {}", game.as_deref().unwrap_or("(none)"));
        self.shell.force("fs_game", game.as_deref().unwrap_or(""));
        // `RunMod` sets `fs_game` before the `vid_restart` that refuses, so the pick waits for the
        // next restart.
        if self.refuse_vid_restart() {
            return;
        }
        self.vid_restart_stop_sounds();
        if !matches!(self.mode, Mode::Online(_)) {
            self.switch_fs_game(game, self.fs_lists.clone());
            self.enter_menu(None);
            return;
        }
        if game != self.fs_game {
            if let Err(e) = self.reopen_search_path(game, self.fs_lists.clone()) {
                self.disconnect(Some(unopened(&e)));
                return;
            }
            self.fs.restart_fake_checksum();
            if let Err(e) = fatal::contained("the map", || self.reload_live_map()) {
                self.disconnect(Some(format!("{e:#}")));
                return;
            }
        }
        if let Err(e) = self.restart_ui() {
            self.disconnect(Some(e));
            return;
        }
        self.after_menu();
        if let Mode::Online(online) = &mut self.mode {
            online.player.view.reopen();
        }
        self.restart_cgame();
    }

    /// A live game's map read again, as the restarted cgame's `CG_Init` (0x30022f90) does: a mod's
    /// own `maps/mp/<map>.bsp` replaces the stock one.
    fn reload_live_map(&mut self) -> Result<()> {
        let Mode::Online(online) = &mut self.mode else {
            return Ok(());
        };
        let OnlineGame { net, phase, .. } = &mut **online;
        let Phase::Live(live) = phase else {
            return Ok(());
        };
        let (bsp, world, placed) = reread_live_map(&self.fs, net.configstrings())?;
        live.world = world;
        if let Some(r) = &mut self.renderer {
            r.load_world_placed(&bsp, &self.fs, Some(&placed))?;
        }
        drop(placed);
        let map = net::info_value_for_key(net.configstring(0), "mapname").unwrap_or_default();
        self.world = Some(World::new(
            map_base_name(map),
            bsp,
            self.renderer.is_none(),
            MapSource::Cod1(map.to_string()),
        ));
        Ok(())
    }

    /// An in-game `vid_restart`'s cgame half (`CL_ShutdownCGame`, CoDMP.exe 0x401a20;
    /// [`fresh_cgame`]), then `CL_SendPureChecksums` (0x40fac0) sends `cp`. Only past `CA_LOADING`,
    /// as retail.
    fn restart_cgame(&mut self) {
        let Mode::Online(online) = &mut self.mode else {
            return;
        };
        let OnlineGame { net, phase, player } = &mut **online;
        let LocalPlayer {
            view,
            input,
            predictor,
            join,
            ..
        } = player;
        if !restart_live_cgame(
            phase,
            view,
            input,
            predictor,
            self.hud.as_mut(),
            &mut self.fx,
            &mut self.flame,
            &mut self.quick_chat,
            &self.fs,
            net.configstrings(),
        ) {
            return;
        }
        // `CG_Init` replays configstring 3 (sound doc section 9).
        self.audio
            .ambient_configstring(&self.fs, net.configstring(3), 0);
        if let Some(r) = &mut self.renderer {
            r.clear_marks();
            r.set_screen_blend(None);
            if let Phase::Live(live) = &*phase {
                r.set_hud_weapons(Some(&live.weapons));
            }
            prewarm_viewmodels(view, r, &self.fs, net.configstrings());
            if let Phase::Live(live) = &mut *phase {
                prewarm_level(&mut self.fx, r, &self.fs, net, live, None);
            }
        }
        let feed = net.gamestate().map_or(0, |g| g.checksum_feed);
        net.send_reliable(&self.fs.pure_command(feed, net.protocol().pure_dlls));
        if let Err(e) = cgame_init(view, join, &mut self.shell, &self.fs, net, &mut self.config) {
            return self.disconnect(Some(e));
        }
        if let Some(r) = &mut self.renderer {
            let cvar = |c: &str| join.cvars.get(c, net.configstrings(), &self.shell);
            let hud = self.hud.as_ref();
            prewarm_hud(hud, &self.ui, &self.shell, r, &self.fs, net, phase, &cvar);
        }
    }

    /// Before the frame: a gamestate naming another map starts its load on a worker
    /// (`Cod4Client::start_map_load`); once it lands the world and the prewarm go to the GPU here.
    fn cod4_level(&mut self) -> Result<()> {
        let Some(c) = self.session.cod4_mut() else {
            return Ok(());
        };
        if let Some(map) = c.session.take_map_change() {
            vcod_common::laps::begin_load(format!("cod4 map change {map}"));
            // The client's frame, which ends them, waits for the load.
            self.audio.stop_all();
            c.start_map_load(&self.home, map);
        }
        let Some(done) = c.take_map_load() else {
            return Ok(());
        };
        let done = done?;
        let map = done.name.clone();
        let (bsp, materials) = done.enter(c, &mut self.fs, self.renderer.as_mut(), &mut self.fx)?;
        let source = MapSource::Cod4 {
            map: map.clone(),
            at: c.session.server_path(),
        };
        self.world = Some(World {
            materials: Some(materials),
            ..World::new(map_base_name(&map), bsp, self.renderer.is_none(), source)
        });
        self.cod4_prewarm();
        self.set_title(format!("{} — {map}", version_tag()));
        Ok(())
    }

    /// Runs while the loading screen is still up ([`cod4_client::Cod4Client::prewarm`]).
    fn cod4_prewarm(&mut self) {
        let (Some(c), Some(r)) = (self.session.cod4_mut(), &mut self.renderer) else {
            return;
        };
        if let Some(own) = r.map_sun_light() {
            self.shell
                .set_default("r_lightTweakSunLight", &own.to_string());
        }
        let mut cx = session::ClientFrame {
            fs: &self.fs,
            home: &self.home,
            shell: &self.shell,
            localized: &self.localized,
            audio: &mut self.audio,
            fx: &mut self.fx,
            ui: &self.ui,
            r,
            console_open: self.console.open,
            time: 0.0,
            dt: 0.0,
        };
        let t0 = Instant::now();
        c.prewarm(&mut cx);
        vcod_common::laps::span(t0, || "cod4 prewarm".into());
    }

    /// The CoD4 join's end: its session and loaded map take over as the start-up's do.
    fn cod4_join_frame(&mut self) -> Result<()> {
        let Some(l) = &mut self.cod4_loading else {
            return Ok(());
        };
        let Some(done) = l.poll() else {
            return Ok(());
        };
        vcod_common::laps::mark(|| "cod4 join thread done".into());
        self.cod4_loading = None;
        let cod4_loading::Joined {
            session,
            mut map,
            map_name,
            at,
            hud,
        } = match done {
            Ok(j) => j,
            Err(e) => {
                self.cod4_join_ended(Some(format!("{e:#}")));
                return Ok(());
            }
        };
        let fs = cod4_fly::open_level_fs(&self.home, &at, Some(&map_name))?;
        cod4_fly::swap_fs(&mut self.fs, fs, self.renderer.as_mut());
        for (path, wav) in std::mem::take(&mut map.sound_files) {
            self.fs.overlay(&path, wav);
        }
        let mut client = cod4_client::Cod4Client::new(session, std::mem::take(&mut map.level));
        client.install_hud(hud);
        // The front end waits for the game to end (`cod4_front`); its music
        // ends with it.
        let front = std::mem::replace(&mut self.session, session::Session::Cod4(Box::new(client)));
        if let session::Session::Cod4Menu(f) = front {
            self.cod4_parked = Some(f);
        }
        self.audio.music_stop(0);
        if self.console.open {
            self.toggle_console();
        }
        let bsp = std::mem::take(&mut map.bsp);
        if let Some(r) = &mut self.renderer {
            r.set_material_lib(map.materials.clone());
            fatal::contained(&map_name, || r.load_world(&bsp, &self.fs))?;
        }
        let source = MapSource::Cod4 {
            map: map_name.clone(),
            at,
        };
        self.world = Some(World {
            materials: Some(map.materials),
            ..World::new(
                map_base_name(&map_name),
                bsp,
                self.renderer.is_none(),
                source,
            )
        });
        self.audio.on_gamestate(&map_name);
        self.cod4_prewarm();
        let (origin, yaw) = map.spawn;
        self.mode = Mode::Session(FlyCamera::new(Vec3::from(origin) + Vec3::Z * 60.0, yaw));
        self.set_title(format!("{} — {map_name}", version_tag()));
        self.set_grab(true);
        Ok(())
    }

    /// Drops the map, its sounds and effects, between servers.
    fn unload_world(&mut self) {
        if let Some(r) = &mut self.renderer {
            r.unload_world();
            r.set_hud_weapons(None);
            r.set_screen_blend(None);
            r.set_world_blur(0.0);
        }
        self.world = None;
        self.fx.clear();
        self.flame = fx::flame::FlameSystem::default();
        self.quick_chat.clear();
        self.audio.on_gamestate("menu");
        if let Some(hud) = &mut self.hud {
            leave_server_hud(hud);
        }
    }

    fn set_title(&mut self, title: String) {
        fatal::playing(|p| {
            p.title.clone_from(&title);
            p.server = self.connect_addr.clone().unwrap_or_default();
        });
        if let Some(window) = &self.window {
            window.set_title(&title);
        }
        self.title = title;
    }

    /// `CL_KeyEvent`'s Esc in a game with no menu up (docs/research/cod11-front-end.md section 13):
    /// once live the menu `g_scriptMainMenu` names, before that the main menu, which vcod also
    /// opens when the server named none it loaded.
    fn escape_in_game(&mut self) {
        let Mode::Online(online) = &mut self.mode else {
            return;
        };
        let (net, join) = (&online.net, &online.player.join);
        let mut out = Vec::new();
        // A demo's Esc opens the main menu (`UI_SetActiveMenu` 1,
        // CoDMP.exe 0x40dc30).
        if matches!(online.phase, Phase::Live(_)) && !net.is_demo() {
            match join
                .server_menu("g_scriptMainMenu", net.configstrings(), &self.shell)
                .filter(|n| self.ui.has_menu(n))
            {
                Some(name) => {
                    self.ui
                        .set_server_cvars(join.cvars.all(net.configstrings(), &self.shell));
                    self.ui.open_script_main(&name, &self.shell, &mut out);
                }
                None => self.ui.open_ingame(&self.shell, &mut out),
            }
        } else {
            self.ui.open_main(&self.shell, &mut out);
        }
        self.ui_pending.extend(out);
        self.grab_before_console = false;
        self.sync_menu_mouse();
    }

    /// UO's `mp_quickmap` (uo cgame 0x30017750; CoDUOMP.exe 0x403a31 opens nothing under a
    /// fullscreen menu): coduo-diff.md 15.1.
    fn quick_map(&mut self) {
        let Mode::Online(online) = &mut self.mode else {
            return;
        };
        let (net, join) = (&online.net, &online.player.join);
        if !net.protocol().is_uo() || !plays_own_view(net, &online.phase) || self.ui.fullscreen() {
            return;
        }
        let map = join.server_menu("g_scriptQuickMap", net.configstrings(), &self.shell);
        self.ui
            .set_server_cvars(join.cvars.all(net.configstrings(), &self.shell));
        let mut out = Vec::new();
        self.ui
            .open_quick_map(map.as_deref(), &self.shell, &mut out);
        self.ui_pending.extend(out);
        self.grab_before_console = false;
        self.sync_menu_mouse();
    }

    /// No game up on a CoD1 install: the main menu, or the console over it.
    fn cod1_front_end(&self) -> bool {
        matches!(self.mode, Mode::Idle)
            && self.fs.game() == vcod_common::game::Game::Cod1
            && self.cod4_loading.is_none()
    }

    /// `UI_SetActiveMenu` 1 with no game up; the error popup stays over it while `com_errorMessage`
    /// holds one.
    fn reopen_main(&mut self) {
        let mut out = Vec::new();
        self.ui.set_active_main(&self.shell, &mut out);
        self.ui_pending.extend(out);
    }

    /// `UI_SetActiveMenu` case 2 (Mac 0x15118e): the menu `g_scriptMainMenu` names, else the main
    /// menu over the game.
    fn escape_in_cod2(&mut self) {
        let mut out = Vec::new();
        if !self.session.escape(&mut self.ui, &self.shell, &mut out) {
            return;
        }
        self.ui_pending.extend(out);
        self.grab_before_console = false;
        self.sync_menu_mouse();
    }

    /// Once a frame: each gamestate loads the precached menus into the UI, the session's `v`, `t`,
    /// `u` and `K` run, and a refused `t` is offered again.
    fn cod2_script_menus(&mut self) {
        if self.session.script_menus(
            &mut self.ui,
            &self.fs,
            &mut self.shell,
            &mut self.ui_pending,
        ) {
            self.sync_menu_mouse();
        }
    }

    fn playing_demo(&self) -> bool {
        matches!(&self.mode, Mode::Online(online) if online.net.is_demo())
            || self.session.playing_demo()
    }

    /// A key under 128 or MOUSE1 in a demo with no menu, console or chat
    /// field up is Esc, and clears `nextdemo` (CoDMP.exe 0x40dc30).
    fn demo_key(&mut self) {
        self.shell.execute("set nextdemo \"\"");
        self.escape();
    }

    /// The in-game menus online, a mouse release offline.
    fn escape(&mut self) {
        // A CoD4 session's menus took Esc first (`Cod4Client::menu_key`): here it frees the mouse.
        if self.cancel_join() {
            return;
        }
        // A CoD4 demo leaves for the main menu, as CoD2's does
        // (cod4-demos.md 5).
        if matches!(self.session, session::Session::Cod4(_)) && self.session.playing_demo() {
            self.disconnect(None);
            return;
        }
        if self.session.live() && !matches!(self.session, session::Session::Cod4(_)) {
            self.escape_in_cod2();
        } else if matches!(self.mode, Mode::Online(_)) {
            self.escape_in_game();
        } else {
            self.set_grab(false);
            self.clear_held_keys();
        }
    }

    /// `togglemenu`, and Esc under the console. A CoD4 session's script menus take it first
    /// (`Cod4Client::menu_key`).
    fn toggle_menu(&mut self, event_loop: &ActiveEventLoop) {
        if matches!(self.session, session::Session::Cod4(_)) {
            if self.session.chat_key(KeyCode::Escape, None) != Some(true) {
                self.escape();
            }
        } else if self.ui.active() {
            let (_, effects) = self.ui.key(KeyCode::Escape, &self.shell);
            self.ui_effects(event_loop, effects);
        } else {
            self.escape();
        }
    }

    /// The quick message menus set `cl_bypassMouseInput` 1: the mouse stays on the view and its
    /// buttons reach the binds (CoDMP.exe 0x40b0a0, 0x40dfa7).
    fn bypass_mouse(&self) -> bool {
        self.shell.int("cl_bypassMouseInput") == 1
    }

    /// Every key, unless `cl_bypassMouseInput` passes on the ones the focused menu has no `execKey`
    /// for (CoDMP.exe 0x40dfa7, UI `vmMain` 14). Esc always reaches the menus (0x40ddca).
    fn menu_takes_key(&self, code: KeyCode) -> bool {
        self.menu_active()
            && (code == KeyCode::Escape
                || self.shell.int("cl_bypassMouseInput") == 0
                || self.ui.wants_key(code))
    }

    /// Whether the open menus take the mouse's motion, buttons and wheel.
    fn menu_takes_mouse(&self) -> bool {
        self.menu_active() && !self.bypass_mouse()
    }

    /// Gives the mouse to the menus over a game while they hold it, and back to the view once they
    /// let go.
    fn sync_menu_mouse(&mut self) {
        if !self.in_game() {
            // so that a game whose server opens no menu takes the mouse
            self.menu_mouse = true;
            return;
        }
        // The UI sets the bypass back once no menu has the focus (0x4000a170), so a menu closed
        // without its `onClose` does not leave it on.
        if !self.ui.active() && self.shell.int("cl_bypassMouseInput") != 0 {
            self.shell.execute("set cl_bypassMouseInput 0");
        }
        let wants = self.ui.active() && !self.bypass_mouse();
        if wants {
            if !self.menu_mouse {
                self.menu_mouse = true;
                self.set_grab(false);
                self.clear_held_keys();
            }
        } else if std::mem::take(&mut self.menu_mouse) && !self.console.open {
            self.set_grab(true);
        }
    }

    /// The mouse goes back to the game unless the menus or the console still hold it.
    fn after_menu(&mut self) {
        if self.in_game() && !(self.ui.active() && !self.bypass_mouse()) && !self.console.open {
            self.menu_mouse = false;
            self.set_grab(true);
        }
    }
}

/// The cgame's script menu precache at its start (cgame_mp_x86.dll 0x3002c060). A missing file is
/// the cgame's `Com_Error(ERR_DROP)`, whose text is the error.
fn load_script_menus(
    ui: &mut frontend::Ui,
    fs: &dyn AssetSource,
    shell: &console::shell::Shell,
    configstrings: &[String],
    cs: &net::protocol::CsLayout,
) -> Result<(), String> {
    let language = shell.cvar("cl_language").unwrap_or("");
    let names = play::join::script_menu_names(configstrings, cs);
    match ui.load_script_menus(fs, &names, language).first() {
        Some(name) => Err(format!("Could not load script menu file '{name}'")),
        None => Ok(()),
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let monitors: Vec<_> = event_loop.available_monitors().collect();
        let monitor = event_loop
            .primary_monitor()
            .or_else(|| monitors.first().cloned());
        let logical = monitor.as_ref().map_or((0.0, 0.0), |m| {
            m.size().to_logical::<f64>(m.scale_factor()).into()
        });
        let mut attrs = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(winit::dpi::LogicalSize::<f64>::from(video::default_size(
                logical,
            )));
        // CoD4 1.7's lists are built alike (`%ix%i` of at least 640 x 480,
        // `%i Hz`; iw3mp.exe 0x5f42f0, 0x5f4305, 0x5f43f5).
        if matches!(
            self.fs.game(),
            vcod_common::game::Game::Cod2 | vcod_common::game::Game::Cod4
        ) {
            set_cod2_mode_lists(&mut self.shell, monitor);
        }
        let mode = video_mode_or(self.window_size, &self.shell);
        self.ignore_hw_gamma = ignore_hw_gamma(&self.shell);
        let kept = match self.window_size {
            Some(_) => None,
            None => self.shell.cvar("vc_window").and_then(video::parse_place),
        };
        let place = kept.map(|kept| {
            let rects: Vec<_> = monitors
                .iter()
                .map(|m| video::Rect {
                    at: m.position().into(),
                    size: m.size().into(),
                })
                .collect();
            let size = mode.size.unwrap_or(kept.size);
            video::fit_place(video::WindowPlace { size, ..kept }, &rects)
        });
        let size = mode
            .size
            .or(place.map(|(p, _)| p.size))
            .map(winit::dpi::PhysicalSize::from);
        let at = place
            .and_then(|(p, _)| p.at)
            .map(winit::dpi::PhysicalPosition::<i32>::from);
        self.mode_size = mode.size.map(Into::into);
        if let Some(size) = size {
            attrs = attrs.with_inner_size(size);
        }
        if let Some(at) = at {
            attrs = attrs.with_position(at);
        }
        let t_window = Instant::now();
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                return self.fail(
                    event_loop,
                    anyhow::Error::new(e).context("cannot create a window"),
                );
            }
        };
        // Wayland took no corner, whatever an X11 session kept, and its sizes are logical.
        self.opening = at.is_some() && window.outer_position().is_ok();
        // Windows has rescaled a window that opens on a monitor of another scale by now, X11 does
        // it at the first `ScaleFactorChanged`.
        if let Some(size) = size
            && self.opening
            && window.inner_size() != size
        {
            let _ = window.request_inner_size(size);
        }
        // `current_monitor` of a new X11 window is the pointer's.
        if mode.fullscreen != video::Fullscreen::Windowed {
            let on = place.and_then(|(_, on)| Some(monitors[on?].clone()));
            apply_video_mode(&window, mode, on);
        }
        self.refresh_mode_lists(&window);
        match self.build_renderer(window.clone()) {
            Ok(r) => self.renderer = Some(r),
            Err(e) => return self.fail(event_loop, e),
        }
        vcod_common::laps::span(t_window, || "window and renderer".into());
        // The title was built before the backend was known.
        self.title = self.title.replacen(TITLE, &version_tag(), 1);
        window.set_title(&self.title);
        window.request_redraw();
        self.window = Some(window);
        self.last_frame = Instant::now();
        for line in std::mem::take(&mut self.exec) {
            let effects = self.shell.execute(&line);
            self.apply(event_loop, effects);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.guarded(event_loop, |app| app.loop_turn(event_loop));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        self.guarded(event_loop, |app| app.on_window_event(event_loop, event));
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        self.guarded(event_loop, |app| app.on_device_event(event_loop, event));
    }

    /// The loop's end. On macOS Cmd+Q and the Dock's Quit end the process
    /// here, `run_app` never returning.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.leave();
    }
}

impl App {
    /// The loop runs `ControlFlow::Poll`, so this sees a signal within a frame.
    fn loop_turn(&mut self, event_loop: &ActiveEventLoop) {
        if quit::requested() {
            event_loop.exit();
        }
        self.poll_server();
        self.poll_lookup();
        self.poll_rcon();
        self.poll_cod2_connect();
        self.cod4_front_requests();
        for text in self
            .rcon
            .poll()
            .into_iter()
            .chain(self.session.take_prints())
        {
            console::log::print(&text);
        }
        // Before the console lines, whose `disconnect` ends what is lent.
        let lent = self.session.lend_menu_options(&mut self.shell);
        self.apply(event_loop, lent);
        if self.session.take_refused_quit() {
            self.tell_player(
                "This server's menu cannot close the game. Press Esc and pick Leave Game, then \
                 Quit in the main menu.",
            );
        }
        for line in self.session.take_menu_console() {
            self.ui_pending.push(frontend::UiEffect::Command(line));
        }
        // `CL_Frame` (CoDMP.exe 0x4112c0..0x4112e9): disconnected with no menu up, the client stops
        // its sounds and reopens the main menu every frame.
        if self.cod1_front_end() && !self.ui.active() && self.ui.has_menu("main") {
            self.audio.stop_all();
            self.reopen_main();
        }
        let pending = std::mem::take(&mut self.ui_pending);
        self.ui_effects(event_loop, pending);
        let releases = std::mem::take(&mut self.key_releases);
        self.apply(event_loop, releases);
        // The CoD4 front end's option pages read the console as it is now, as in a game.
        if let Some(f) = self.session.cod4_front_mut().filter(|f| f.active()) {
            f.sync(&self.shell);
        }
        if self
            .window_moved
            .is_some_and(|t| t.elapsed() >= WINDOW_RESTS)
        {
            self.window_moved = None;
            self.keep_window_place();
        }
        self.config.tick(&self.shell, Instant::now());
        self.show_told();
        self.sync_exclusive();
        self.sync_menu_mouse();
        self.sync_capture();
        // Last, so the events that come while it sleeps are read before the
        // next frame draws.
        self.pace_frame();
    }

    fn on_window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) | WindowEvent::Moved(_) if self.left_exclusive => {}
            WindowEvent::Moved(_) => self.window_moved = Some(Instant::now()),
            // The kept size is already in the new monitor's pixels.
            WindowEvent::ScaleFactorChanged {
                mut inner_size_writer,
                ..
            } => {
                if let Some(w) = self.window.as_ref().filter(|_| self.opening) {
                    let _ = inner_size_writer.request_inner_size(w.inner_size());
                }
            }
            WindowEvent::Resized(size) => {
                self.resized(size);
                if let Some(window) = self.window.clone().filter(|w| w.fullscreen().is_none())
                    && let Some(want) = self.owed_size.take()
                {
                    self.request_size(&window, want);
                }
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::KeyboardInput { event, .. } => self.on_key(event_loop, event),
            // `VID_AppActivate` (0x466b20): `Key_ClearStates`, then the
            // mouse goes on losing the focus and comes back with it
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.clear_held_keys();
                }
                self.unfocused = (!focused).then(Instant::now);
                self.sync_capture();
            }
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(event_loop, position),
            WindowEvent::MouseInput { state, button, .. } => {
                self.on_mouse_input(event_loop, state, button)
            }
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(event_loop, delta),
            WindowEvent::Occluded(occluded) => self.occluded = occluded,
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }

    fn request_size(&mut self, window: &Window, size: winit::dpi::PhysicalSize<u32>) {
        // A maximized window takes no size, and Windows restores its old one over a new one.
        if window.is_maximized() {
            window.set_maximized(false);
        }
        // Wayland sets the size at once, returns it and sends no `Resized`.
        let Some(now) = window.request_inner_size(size) else {
            return;
        };
        let held = window.fullscreen().is_some() || window.is_maximized();
        self.owed_size = held.then_some(size);
        self.resized(now);
        // A tiled window: rounding to logical pixels moves a size by 1 at most.
        if !held && (now.width.abs_diff(size.width) > 1 || now.height.abs_diff(size.height) > 1) {
            self.tell_player(
                "The desktop keeps this tiled window's size. Untile it, then apply the \
                 resolution again.",
            );
        }
    }

    fn resized(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        self.window_moved = Some(Instant::now());
        if let Some(r) = &mut self.renderer {
            r.resize(size.width, size.height);
        }
    }

    /// Keeps the window's size and place in `vc_window` once it rests: Windows sends `Moved` before
    /// the window counts as maximized. Its first rest at the kept place is left out: it reads lower
    /// by the title bar where an X11 window manager does not nest windows.
    fn keep_window_place(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        if std::mem::take(&mut self.opening)
            || self.window_size.is_some()
            || self.left_exclusive
            || window.fullscreen().is_some()
            || window.is_maximized()
            || window.is_minimized() == Some(true)
        {
            return;
        }
        let size = window.inner_size();
        let place = match window.outer_position() {
            Ok(at) => video::WindowPlace {
                size: size.into(),
                at: Some(at.into()),
            },
            // Wayland
            Err(_) => video::WindowPlace {
                size: size.to_logical::<u32>(window.scale_factor()).into(),
                at: None,
            },
        };
        let effects = self.shell.force("vc_window", &place.to_string());
        save_config_effects(&mut self.config, &effects);
    }

    /// Gives the monitor its own mode back while the window is without the focus, which winit does
    /// on Windows and X11 only in `set_fullscreen`. Wayland has no exclusive mode, and macOS shows
    /// no other window over the display it captures.
    fn sync_exclusive(&mut self) {
        use winit::window::Fullscreen;
        let Some(window) = self.window.clone() else {
            return;
        };
        match self.unfocused {
            Some(since) => {
                if !cfg!(target_os = "macos")
                    && since.elapsed() >= FOCUS_GONE
                    && matches!(window.fullscreen(), Some(Fullscreen::Exclusive(_)))
                {
                    self.left_exclusive = true;
                    // In this order: on Windows leaving full screen opens a minimized window.
                    window.set_fullscreen(None);
                    window.set_minimized(true);
                }
            }
            // Windows can give the focus to a window that is still minimized.
            None if self.left_exclusive && window.is_minimized() != Some(true) => {
                self.left_exclusive = false;
                let mode = video::VideoMode {
                    fullscreen: video::Fullscreen::Exclusive,
                    ..video_mode_or(self.window_size, &self.shell)
                };
                apply_video_mode(&window, mode, None);
            }
            None => {}
        }
    }

    fn on_device_event(&mut self, event_loop: &ActiveEventLoop, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            if !self.captured {
                return;
            }
            let (dx, dy) = (dx as f32, dy as f32);
            // `CL_MouseEvent` (0x40b0a0): the UI catcher takes the motion
            // unless `cl_bypassMouseInput`, under the console too.
            if self.ui.active() && !self.bypass_mouse() {
                let effects = self.ui.mouse_delta(dx, dy, &self.shell);
                self.ui_effects(event_loop, effects);
                return;
            }
            if let Some(r) = &self.renderer
                && self.session.cod4_menu_mouse(
                    play::cod4_menus::MenuPointer::Moved([dx, dy]),
                    r.screen_size(),
                )
            {
                return;
            }
            if self.grabbed {
                self.mouse.add(dx, dy);
            }
        }
    }
}

/// Whether a held scoreboard takes the edge of `key`, and scrolls down for it (cgame 0x30027180). A
/// release goes on to its bind.
fn board_takes(key: &str, pressed: bool, held: bool) -> Option<bool> {
    if !(pressed && held) {
        return None;
    }
    match key {
        "MWHEELUP" | "PGUP" | "KP_PGUP" => Some(false),
        "MWHEELDOWN" | "PGDN" | "KP_PGDN" => Some(true),
        _ => None,
    }
}

/// 0x30046940, for a command in its bind table only (`hud::bind_commands`).
fn bound_key(
    shell: &console::shell::Shell,
    loc: &vcod_common::localize::Localized,
    p: &net::protocol::Cod1Wire,
    cmd: &str,
) -> Option<String> {
    hud::bind_commands(p)
        .any(|c| c.eq_ignore_ascii_case(cmd))
        .then(|| shell.key_text(cmd, loc))
        .flatten()
}

/// `cg_fov` as cgame reads it, clamped to 80..160 (0x30032e20).
fn cg_fov(shell: &console::shell::Shell) -> f32 {
    fguard::clamp(shell.cvar_f32("cg_fov"), weapon::CG_FOV, 160.0)
}

/// CoDMP.exe 0x415eb0, at a gamestate or a `d 1`: every systeminfo key becomes a client cvar
/// (`rate` and `snaps` among them). A demo sets none.
fn system_info_changed(
    shell: &mut console::shell::Shell,
    net: &mut net::NetClient<net::UdpTransport>,
    config: &mut config_file::ConfigFile,
) {
    if net.is_demo() {
        return;
    }
    let out = shell.apply_systeminfo(net.configstring(1));
    cvar_effects(shell, net, config, out);
}

/// A userinfo cvar goes back to the server as a userinfo change, an archived one into the config,
/// as `cvar_modifiedFlags` does. A demo's connection sends nothing.
fn cvar_effects(
    shell: &console::shell::Shell,
    net: &mut net::NetClient<net::UdpTransport>,
    config: &mut config_file::ConfigFile,
    effects: Vec<console::shell::Effect>,
) {
    if effects.contains(&console::shell::Effect::Userinfo) && !net.is_demo() {
        net.set_userinfo(shell.userinfo());
    }
    save_config_effects(config, &effects);
}

/// An archived cvar among `effects` marks the config.
fn save_config_effects(config: &mut config_file::ConfigFile, effects: &[console::shell::Effect]) {
    if effects.contains(&console::shell::Effect::SaveConfig) {
        config.mark();
    }
}

/// `--probe-say`'s `SECS:COMMAND`.
fn parse_probe_say(s: &str) -> Result<(f32, String), String> {
    let (secs, cmd) = s.split_once(':').ok_or("expected SECS:COMMAND")?;
    let secs = secs.trim().parse().map_err(|e| format!("{secs}: {e}"))?;
    Ok((secs, cmd.to_string()))
}

/// Each dvar clamped to its registered range (cod2-materials.md 9.8).
fn cookie_settings(shell: &console::shell::Shell) -> renderer::CookieSettings {
    let f = |name: &str, lo: f32, hi: f32| fguard::clamp(shell.cvar_f32(name), lo, hi);
    let n = |name: &str| f(name, 0.0, 24.0) as i32;
    renderer::CookieSettings {
        enable: shell.cvar_bool("sc_enable"),
        blur: f("sc_blur", 0.0, 4.0) as u32,
        want: n("sc_wantCount"),
        want_margin: n("sc_wantCountMargin"),
        fade_range: f("sc_fadeRange", 0.0, 1.0),
        in_rate: f("sc_shadowInRate", 0.0, 20.0),
        out_rate: f("sc_shadowOutRate", 0.0, 20.0),
        length: f("sc_length", 1.0, 2000.0),
        casters: n("sc_debugCasterCount") as usize,
        receivers: n("sc_debugReceiverCount") as usize,
    }
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "the test is the server")]
mod tests {
    use super::*;
    use vcod_common::testing::make_pk3;

    /// The release ends what the key held before the board came up.
    #[test]
    fn a_held_board_takes_presses_and_no_release() {
        for (key, down) in [("PGUP", false), ("MWHEELUP", false), ("KP_PGDN", true)] {
            assert_eq!(board_takes(key, true, true), Some(down), "{key}");
            assert_eq!(board_takes(key, false, true), None, "{key} let go");
            assert_eq!(board_takes(key, true, false), None, "{key}, no board");
        }
        assert_eq!(board_takes("W", true, true), None);
    }

    /// A default-valued flag (`--probe-secs` unset) does not trip the rule.
    #[test]
    fn probe_flags_need_net_probe() {
        let parse = |a: &[&str]| Args::try_parse_from([&["vcod"], a].concat());
        let e = parse(&["--save-slope"]).err().expect("needs --net-probe");
        assert_eq!(e.kind(), clap::error::ErrorKind::MissingRequiredArgument);
        assert!(parse(&["--probe-secs", "5"]).is_err());
        assert!(parse(&["--list"]).is_ok());
        let ok = parse(&[
            "--net-probe",
            "127.0.0.1:1",
            "--save-slope",
            "--probe-secs",
            "5",
        ])
        .unwrap();
        assert!(ok.probe.save_slope);
        assert_eq!(ok.probe.probe_secs, 5);
        // Flags inside the group keep their own `requires`.
        assert!(parse(&["--net-probe", "x", "--slope-every-state"]).is_err());
        let modes = |a: &[&str]| parse(&[&["--net-probe", "x", "--save-hit"], a].concat());
        assert!(modes(&["--probe-sweep", "--save-snapshots"]).is_ok());
        let e = modes(&["--save-scripted", "a"]).err().expect("two modes");
        assert_eq!(e.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn flags_of_another_game_are_refused() {
        use vcod_common::game::Game;
        let cmd = Args::command();
        for (id, games) in GAME_FLAGS {
            assert!(cmd.get_arguments().any(|a| a.get_id() == id), "{id}");
            for game in [Game::Cod1, Game::Cod2, Game::Cod4] {
                let r = vcod_common::game::check_flags(&GAME_FLAGS, game, |f| f == id);
                assert_eq!(r.is_ok(), games.contains(&game), "{id} on {game:?}");
            }
        }
        let m = |args: &[&str]| cmd.clone().try_get_matches_from(args).unwrap();
        let refused = |m: &clap::ArgMatches, g| {
            let r = vcod_common::game::check_flags(&GAME_FLAGS, g, given(m));
            r.err().map(|e| e.to_string())
        };
        assert_eq!(
            refused(&m(&["vcod", "--vanilla"]), Game::Cod2).as_deref(),
            Some(
                "--vanilla works with Call of Duty 1 and United Offensive only; this folder \
                 holds Call of Duty 2."
            )
        );
        assert_eq!(
            refused(&m(&["vcod", "--mod-dir", "main"]), Game::Cod4),
            None
        );
        assert!(Args::try_parse_from(["vcod", "--pos", "1 2 3 4"]).is_err());
    }

    #[test]
    fn unread_probe_flags_are_named() {
        let line = [
            "vcod",
            "--net-probe",
            "x",
            "--probe-team",
            "axis",
            "--save-slope",
        ];
        let m = Args::command().try_get_matches_from(line).unwrap();
        assert_eq!(
            probe::ProbeArgs::unread(&m, &["probe_team", "probe_secs"]),
            ["--save-slope"]
        );
    }

    /// A forced `nan` or `inf` reads 0, and the config gets a number back.
    #[test]
    fn a_nan_cvar_leaves_a_picture() {
        let mut s = console::shell::Shell::new();
        for bad in ["nan", "-nan", "inf"] {
            s.execute(&format!("r_gamma {bad}"));
            assert_eq!(gamma_cvar(&mut s), 0.5, "{bad}");
            assert_eq!(s.cvar("r_gamma"), Some("0.5"));
            s.apply_systeminfo(&format!(r"\cg_fov\{bad}"));
            assert_eq!(cg_fov(&s), 80.0, "{bad}");
        }
    }

    #[test]
    fn exec_reads_only_under_its_directories() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        let profile = main.join("players/p");
        std::fs::create_dir_all(main.join("cfgs")).unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(main.join("mine.cfg"), "a").unwrap();
        std::fs::write(main.join("both.cfg"), "a").unwrap();
        std::fs::write(profile.join("both.cfg"), "p").unwrap();
        std::fs::write(main.join("cfgs/sub.cfg"), "b").unwrap();
        std::fs::write(root.path().join("secret"), "s").unwrap();
        std::fs::write(root.path().join("secret.txt"), "s").unwrap();
        let fs = Pk3Fs::empty();
        use console::shell::Origin;
        let home = Home::new(root.path(), None);
        let dirs = exec_dirs(&profile.join(CONFIG_FILE), &home, "main");
        let read = |f: &str| exec_text(&fs, &dirs, f, Origin::Console);
        assert_eq!(
            read("both.cfg").as_deref(),
            Some(&b"p"[..]),
            "beside the config first"
        );
        assert_eq!(read("mine.cfg").as_deref(), Some(&b"a"[..]));
        assert_eq!(read("cfgs/sub.cfg").as_deref(), Some(&b"b"[..]));
        let abs = root.path().join("secret");
        for bad in [
            "../secret",
            "cfgs/../../secret",
            "C:secret",
            abs.to_str().unwrap(),
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
        // Not for a line the player did not write: the CD key file and any other that is no config.
        std::fs::write(main.join("codkey"), "k").unwrap();
        let mut fs = Pk3Fs::empty();
        fs.overlay("codkey", b"k".to_vec());
        fs.overlay("ui/x.cfg", b"x".to_vec());
        fs.overlay("pak.txt", b"p".to_vec());
        std::fs::write(main.join("my.txt"), "t").unwrap();
        for origin in [Origin::Menu, Origin::Event, Origin::Server] {
            let read = |f: &str| exec_text(&fs, &dirs, f, origin);
            for bad in [
                "codkey",
                "codkey.",
                "codkey ",
                "codkey.cfg ",
                "./codkey",
                "my.txt",
                "pak.txt",
            ] {
                assert_eq!(read(bad), None, "{origin:?} {bad}");
            }
            assert_eq!(read("mine").as_deref(), Some(&b"a"[..]), ".cfg added");
            assert_eq!(read("ui/x.CFG").as_deref(), Some(&b"x"[..]));
        }
        for origin in [Origin::Console, Origin::Key, Origin::Config] {
            let read = |f: &str| exec_text(&fs, &dirs, f, origin);
            assert_eq!(read("my.txt").as_deref(), Some(&b"t"[..]), "{origin:?}");
            assert_eq!(read("pak.txt").as_deref(), Some(&b"p"[..]), "{origin:?}");
            assert_eq!(read("mine").as_deref(), Some(&b"a"[..]), ".cfg added");
            assert_eq!(read("codkey"), None, "codkey.cfg, which is not there");
            assert_eq!(read("../secret.txt"), None, "still confined");
        }
    }

    /// No quote gets in, nor what the game's wire cannot carry.
    #[test]
    fn the_chat_field_types_and_hands_over_its_line() {
        use vcod_common::game::Game;
        for (game, line) in [
            (Game::Cod1, "hi"),
            (Game::Cod2, "h\u{e9}i"),
            (Game::Cod4, "h\u{e9}i"),
        ] {
            let mut f = hud::ChatField::default();
            let mut key = |code, text| chat_field_key(&mut f, code, text, game);
            for t in ["h", "\u{e9}", "i", "\"", "\u{44f}", "\u{85}", "!"] {
                assert_eq!(key(KeyCode::KeyA, Some(t)), None);
            }
            assert_eq!(key(KeyCode::Backspace, None), None);
            let sent = key(KeyCode::Enter, None);
            assert_eq!(sent, Some(Some(line.to_string())), "{game:?}");
            assert_eq!(key(KeyCode::Enter, None), Some(None));
            key(KeyCode::KeyA, Some("x"));
            assert_eq!(key(KeyCode::Escape, None), Some(None));
        }
    }

    /// Retail's default 85 is 11 ms frames (90 fps).
    #[test]
    fn com_maxfps_paces_in_whole_milliseconds() {
        assert_eq!(frame_min_ms(85, false), 11);
        assert_eq!(frame_min_ms(125, false), 8);
        assert_eq!(frame_min_ms(2000, false), 0);
        assert_eq!(frame_min_ms(0, false), 1);
        assert_eq!(frame_min_ms(-5, false), 1);
        assert_eq!(frame_min_ms(0, true), 16, "hidden, no cap");
        assert_eq!(frame_min_ms(125, true), 16, "hidden, a higher cap");
        assert_eq!(frame_min_ms(30, true), 33, "hidden, a lower cap");
    }

    #[test]
    fn a_demo_without_its_map_says_couldnt_load() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let l = vcod_common::localize::Localized::load(&fs, "english");
        assert_eq!(
            l.message(&couldnt_load("mp_nowhere")),
            "Couldn't load maps/mp/mp_nowhere.bsp"
        );
        let mut loader =
            loading::MapLoader::without_downloads("mp_nowhere".into(), couldnt_load("mp_nowhere"));
        assert_eq!(
            loader.step(&[], None, false, Instant::now()),
            loading::Action::Failed(couldnt_load("mp_nowhere"))
        );
    }

    /// xmodel-v14-format.md 5.3.2.3.
    #[test]
    fn a_bad_static_model_drops_with_the_engines_text() {
        let ents = "{\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/crate\"\n\"modelscale_vec\" \"1 1 0\"\n}\n";
        assert!(static_model_drop("", false).is_ok());
        let e = static_model_drop(ents, false).unwrap_err();
        // what the frame hands `disconnect` for a failed load
        let reason = vcod_common::localize::Localized::default().message(&format!("{e:#}"));
        assert_eq!(reason, "Static model [crate] has z scale of 0.0");
    }

    /// An app over an empty search path: no window, no renderer, no menus.
    pub(crate) fn bare_app(game: vcod_common::game::Game) -> App {
        bare_app_on(Pk3Fs::empty_of(game))
    }

    /// [`bare_app`] over `fs`.
    pub(crate) fn bare_app_on(fs: Pk3Fs) -> App {
        bare_app_with(fs, &[])
    }

    /// [`bare_app_on`] started with `flags`.
    pub(crate) fn bare_app_with(fs: Pk3Fs, flags: &[&str]) -> App {
        // A folder that is not there: nothing of it is read or written.
        let dir = "/nonexistent/vcod-test";
        let args = Args::parse_from(["vcod", "--game-dir", dir].iter().chain(flags));
        let opts = audio::AudioOpts {
            enabled: false,
            volume: 1.0,
            rate: 0,
        };
        let audio = audio::AudioSystem::new(&fs, opts);
        use vcod_common::game::Game;
        let mut shell = console::shell::Shell::of(fs.game());
        match fs.game() {
            Game::Cod1 => {}
            Game::Cod2 => shell.use_cod2_cvars(),
            Game::Cod4 => shell.register_cod4_options(),
        }
        let config = config_file::ConfigFile::new(std::path::Path::new(dir).join(CONFIG_FILE));
        App::new(&args, fs, shell, config, audio)
    }

    /// What a console line in a match runs, in every game: nothing that starts with `rcon` leaves as
    /// chat.
    pub(crate) fn console_lines_are_chat(app: &mut App) {
        for (line, runs) in [
            ("hello all", Some("say hello all")),
            ("/kill", Some("kill")),
            ("rcon login x", None),
            ("rconPassword x", None),
            ("rcon_password x", None),
        ] {
            assert_eq!(app.line_command(line).as_deref(), runs, "{line}");
        }
    }

    /// `Con_ToggleConsole_f` (CoD2MP_s.exe 0x403910).
    #[test]
    fn cod2s_restricted_console_opens_with_shift_alone() {
        use winit::keyboard::ModifiersState;
        let mut app = bare_app(vcod_common::game::Game::Cod2);
        for (restricted, keys, opens) in [
            (0, ModifiersState::empty(), true),
            (1, ModifiersState::empty(), false),
            (1, ModifiersState::SHIFT, true),
        ] {
            app.shell
                .execute(&format!("set con_restricted {restricted}"));
            app.modifiers = keys;
            app.toggle_console();
            assert_eq!(app.console.open, opens, "{restricted} {keys:?}");
            app.modifiers = ModifiersState::empty();
            if opens {
                app.toggle_console();
                assert!(!app.console.open, "an open one closes");
            }
        }
    }

    /// Also while its map loads.
    #[test]
    fn a_quit_leaves_the_server_and_writes_the_config_once() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_in_game();
        app.config = config_file::ConfigFile::new(dir.path().join(CONFIG_FILE));
        app.config.mark();
        let packets = || std::iter::from_fn(|| server.recv(&mut [0; 2048]).ok()).count();
        packets();
        app.leave();
        assert!(app.config.path().exists());
        std::fs::remove_file(app.config.path()).unwrap();
        assert_eq!(packets(), 3, "`CL_Disconnect` sends it three times");
        app.config.mark();
        app.leave();
        assert_eq!(packets(), 0);
        assert!(!app.config.path().exists());
    }

    /// Where no game's frame does: in the menu and while a CoD1 server connects or loads.
    #[test]
    fn the_menu_and_the_connect_screen_step_the_audio() {
        assert!(Mode::Idle.menu_sounds());
        let (app, _server) = app_in_game();
        assert!(app.mode.menu_sounds(), "connecting");
        assert!(!Mode::Fly(FlyCamera::new(Vec3::ZERO, 0.0)).menu_sounds());
    }

    /// `server` takes the challenge and answers the connect with `answer`.
    pub(crate) fn answer_connect(
        net: &mut net::NetClient<net::UdpTransport>,
        server: &std::net::UdpSocket,
        answer: &str,
    ) {
        server
            .set_read_timeout(Some(std::time::Duration::from_millis(100)))
            .unwrap();
        let mut buf = [0u8; 2048];
        for (ask, answer) in [("getchallenge", "challengeResponse 7"), ("connect", answer)] {
            let from = (0..50).find_map(|_| {
                net.pump();
                let (n, from) = server.recv_from(&mut buf).ok()?;
                buf[4..n].starts_with(ask.as_bytes()).then_some(from)
            });
            let from = from.expect(ask);
            let answer = [b"\xff\xff\xff\xff", answer.as_bytes()].concat();
            server.send_to(&answer, from).unwrap();
        }
    }

    /// The returned server has answered the handshake. macOS delivers on loopback only after the
    /// send returns.
    pub(crate) fn app_in_game() -> (App, std::net::UdpSocket) {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap().to_string();
        let mut net = net::NetClient::connect(&addr).unwrap();
        answer_connect(&mut net, &server, "connectResponse");
        while net.state() != net::NetState::LoadingGamestate {
            net.pump();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let mut app = bare_app(vcod_common::game::Game::Cod1);
        app.mode = online_mode(net, None, None);
        (app, server)
    }

    #[test]
    fn centerview_levels_every_games_view() {
        let (mut app, _server) = app_in_game();
        let press = |app: &mut App| {
            app.shell.execute("bind K centerview");
            let effects = app.shell.key_event("K", true);
            assert_eq!(effects, [console::shell::Effect::CenterView]);
            app.center_view();
        };
        let pitch = |app: &mut App| match &mut app.mode {
            Mode::Online(online) => {
                let cmd = online.player.input.build(100, &Default::default());
                cmd.angles[0]
            }
            _ => unreachable!(),
        };
        if let Mode::Online(online) = &mut app.mode {
            online.player.input.mouse([20.0, 0.0]);
        }
        assert_ne!(pitch(&mut app), 0);
        press(&mut app);
        assert_eq!(pitch(&mut app), 0, "CoD1 and UO");

        let mut cam = FlyCamera::new(Vec3::ZERO, 0.0);
        (cam.pitch, cam.yaw) = (0.3, 1.0);
        app.mode = Mode::Session(cam);
        press(&mut app);
        let Mode::Session(cam) = &app.mode else {
            unreachable!()
        };
        assert_eq!((cam.pitch, cam.yaw), (0.0, 1.0), "CoD2 and CoD4");
    }

    /// Turns the boundary on for one test's thread.
    fn contained(app: &mut App, f: impl FnOnce(&mut App)) -> bool {
        vcod_common::contain::enable();
        app.contain_game(f)
    }

    /// The renderer goes with the game; the main menu says why.
    #[test]
    fn a_panic_in_a_game_ends_the_game_not_the_client() {
        use console::shell::{Origin, Rest};
        use fatal::inject::{Site, arm, fire};
        let (mut app, server) = app_in_game();
        app.exec_depth = 2;
        app.shell.hold(1, Rest::new("quit", Origin::Console));
        app.ui_pending
            .push(frontend::UiEffect::Command("quit".into()));
        arm(Site::Frame);
        assert!(contained(&mut app, |_| fire(Site::Frame)));
        assert!(matches!(app.mode, Mode::Idle));
        assert!(!app.game_or_join());
        assert!(app.renderer.is_none(), "rebuilt by `guarded`");
        assert_eq!(app.exec_depth, 0);
        assert_eq!(app.shell.next_frame(), [], "a `wait` ends with its game");
        assert!(
            !app.ui_pending
                .iter()
                .any(|e| matches!(e, frontend::UiEffect::Command(c) if c == "quit")),
            "the game's own"
        );
        assert_eq!(
            app.ui.cvar("com_errorMessage", &app.shell).as_deref(),
            Some("vcod error: injected panic at Frame, see vcod-error.log")
        );
        let mut buf = [0u8; 2048];
        // `CL_Disconnect`'s three netchan packets.
        let mut left = 0;
        while left < 3 {
            let (n, _) = server.recv_from(&mut buf).expect("a disconnect");
            left += i32::from(!buf[..n].starts_with(b"\xff\xff\xff\xff"));
        }
        // The next frame is a clean one.
        assert!(!contained(&mut app, |_| ()));
    }

    /// A name nobody knows, and a lookup Esc calls off, leave the game going.
    #[test]
    fn a_join_by_name_leaves_the_game_once_the_name_is_found() {
        let (mut app, _server) = app_in_game();
        let settle = |app: &mut App| {
            assert!(app.wait_line().unwrap().starts_with("Looking up "));
            assert!(!app.wait_quads((640.0, 480.0)).is_empty());
            let until = Instant::now() + std::time::Duration::from_secs(20);
            while app.lookup.is_some() && Instant::now() < until {
                app.poll_lookup();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(app.lookup.is_none() && app.wait_quads((640.0, 480.0)).is_empty());
        };
        // No name holds a NUL, so no name server is asked.
        app.connect("no\0where".into());
        settle(&mut app);
        assert!(matches!(app.mode, Mode::Online(_)));
        assert_eq!(app.connect_addr, None);
        assert!(app.told[0].starts_with("No server found under the name"));

        app.connect("localhost".into());
        assert!(app.cancel_wait() && !app.cancel_wait());
        app.poll_lookup();
        assert_eq!(app.connect_addr, None);

        app.connect("no\0where".into());
        app.connect("127.0.0.1:port".into());
        assert!(app.lookup.is_none(), "a second connect");

        let other = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let name = format!("localhost:{}", other.local_addr().unwrap().port());
        app.connect(name.clone());
        settle(&mut app);
        assert!(matches!(app.mode, Mode::Online(_)));
        assert_eq!(app.connect_addr, Some(name));
    }

    /// With an active CoD2 profile the config is in the profile's folder.
    #[test]
    fn demos_and_the_server_log_are_the_mod_folders_with_a_profile_too() {
        let (install, own) = (std::path::Path::new("/i"), std::path::Path::new("/h"));
        let mut app = bare_app(vcod_common::game::Game::Cod2);
        app.home = Home::new(install, Some(own));
        let main = ["/h/main/demos", "/i/main/demos"];
        let profile = ["/h/main/players/p/demos", "/i/main/players/p/demos"];
        let fs_game = ["/h/mods/x/demos", "/i/mods/x/demos"];
        for (config, game, want) in [
            ("/h/main", "", main.to_vec()),
            ("/h/main/players/p", "", [main, profile].concat()),
            (
                "/h/main/players/p",
                "mods/x",
                [fs_game, main, profile].concat(),
            ),
        ] {
            app.config =
                config_file::ConfigFile::new(std::path::Path::new(config).join(CONFIG_FILE));
            app.shell.force("fs_game", game);
            let want: Vec<std::path::PathBuf> = want.iter().map(Into::into).collect();
            assert_eq!(app.demo_dirs(), want, "{config}, fs_game {game:?}");
            assert_eq!(
                app.server_log(),
                own.join("main/vcod-server.log"),
                "{config}"
            );
        }
    }

    /// A joined server and `rconAddress` each: the password goes out only to the server started
    /// here.
    #[test]
    fn rcon_uses_the_own_servers_password_for_it_alone() {
        use frontend::create::ServerProcess;
        use std::net::UdpSocket;
        let dir = tempfile::tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let (mut app, joined) = app_in_game();
        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        let timeout = Some(std::time::Duration::from_secs(10));
        joined.set_read_timeout(timeout).unwrap();
        host.set_read_timeout(timeout).unwrap();
        let port = |s: &UdpSocket| s.local_addr().unwrap().port();
        for (own, playing, typed, name) in [
            (&joined, true, "", "127.0.0.1"),
            (&joined, true, "typed", "127.0.0.1"),
            (&host, true, "", "127.0.0.1"),
            (&joined, false, "", "127.0.0.1"),
            (&host, false, "", "127.0.0.1"),
            (&joined, false, "", "localhost"),
            (&joined, false, "typed", "localhost"),
            (&host, false, "", "localhost"),
        ] {
            app.shell
                .execute(&format!("set rconAddress {name}:{}", port(&host)));
            let args = ["--no-such-option".to_string()];
            let log = dir.path().join("vcod-server.log");
            let (game, own_port) = (app.fs.game(), port(own));
            let server =
                ServerProcess::spawn(game, &exe, &args, "mp_x", own_port, log, false).unwrap();
            let set = server.rcon.set_line(game);
            app.server_process = Some(server);
            app.shell.execute(&format!("set rconPassword \"{typed}\""));
            if !playing {
                app.mode = Mode::Idle;
            }
            app.rcon(&["status".into()]);
            // The line keeps the password it was typed with.
            app.shell.execute("set rconPassword later");
            let to = if playing { &joined } else { &host };
            if name == "localhost" {
                to.set_nonblocking(true).unwrap();
                let sent = || to.peek(&mut [0; 2048]).is_ok();
                assert!(!sent(), "sent before the answer");
                poll_rcon_until(&mut app, |_| sent());
                assert!(sent(), "nothing sent to {name}, told {:?}", app.told);
                to.set_nonblocking(false).unwrap();
            }
            let mut buf = [0; 2048];
            let sent = loop {
                let n = to.recv(&mut buf).unwrap();
                if buf[4..n].starts_with(b"rcon ") {
                    break vcod_common::text::latin1(&buf[4..n]);
                }
            };
            let own_password = set.trim_end().strip_prefix("set rconPassword ").unwrap();
            let password = match typed {
                "" if port(own) == port(to) => own_password,
                typed => typed,
            };
            assert_eq!(
                sent,
                format!("rcon {password} status\0"),
                "playing {playing}, {name}"
            );
        }
        // No name holds a NUL, so no name server is asked.
        app.shell.force("rconAddress", "no\0where");
        app.rcon(&["status".into()]);
        assert!(app.told.is_empty());
        poll_rcon_until(&mut app, |app| !app.told.is_empty());
        assert!(app.told[0].starts_with("No server found under the name"));
    }

    fn poll_rcon_until(app: &mut App, done: impl Fn(&App) -> bool) {
        let until = Instant::now() + std::time::Duration::from_secs(20);
        while !done(app) && Instant::now() < until {
            app.poll_rcon();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// A dedicated server that stops at once is told with what its log says.
    #[test]
    fn a_launched_server_that_stops_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = bare_app(vcod_common::game::Game::Cod1);
        // This test binary stands in: it ends on an option it does not know.
        let exe = std::env::current_exe().unwrap();
        let launch = |app: &mut App| {
            let log = dir.path().join("vcod-server.log");
            let args = ["--no-such-option".to_string()];
            let s = frontend::create::ServerProcess::spawn(
                app.fs.game(),
                &exe,
                &args,
                "mp_x",
                1,
                log,
                false,
            );
            app.server_process = Some(s.unwrap());
        };
        launch(&mut app);
        assert_eq!(
            app.wait_line().as_deref(),
            Some("Starting the server on mp_x... (Esc cancels)")
        );
        assert!(app.cancel_wait());
        assert!(app.server_process.is_none() && app.wait_line().is_none());

        launch(&mut app);
        let until = Instant::now() + std::time::Duration::from_secs(20);
        while app.server_process.is_some() && Instant::now() < until {
            app.poll_server();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let told = app.told.pop_front().unwrap();
        assert!(told.starts_with("The server stopped: "), "{told}");
        assert!(told.contains(" Full log: "), "{told}");

        // Dedicated No's server that ends under its game.
        use vcod_common::game::Game;
        for (game, notice) in [(Game::Cod1, false), (Game::Cod4, false), (Game::Cod4, true)] {
            let mut app = bare_app(game);
            if game == Game::Cod4 {
                app.cod4_join_ended(None);
            }
            launch(&mut app);
            let server = app.server_process.as_mut().unwrap();
            server.joined = true;
            let until = Instant::now() + std::time::Duration::from_secs(20);
            while server.exited().is_none() && Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            match (game, notice) {
                (_, true) => app.end_game(Some("timed out".into()), true),
                (Game::Cod4, _) => app.cod4_join_ended(Some("timed out".into())),
                _ => app.disconnect(Some("timed out".into())),
            }
            let shown = match app.session.cod4_front_mut() {
                Some(f) => f.menus.ui.dvars.get("com_errormessage").cloned(),
                None => app.ui.cvar("com_errorMessage", &app.shell),
            }
            .unwrap();
            assert!(
                shown.starts_with("timed out (vcod-server exit") && shown.contains(", see "),
                "{game:?}: {shown}"
            );
        }
    }

    /// No console draws over it or takes its keys.
    #[test]
    fn a_cod2_join_shows_its_screen_and_esc_ends_it() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap().to_string();
        let mut app = bare_app(vcod_common::game::Game::Cod2);
        app.session = session::Session::Cod2(Box::new(cod2_client::Cod2Client::new(None)));
        assert!(app.console_active(), "nothing else is up");
        assert!(app.connect_quads((640.0, 480.0)).is_empty());
        app.start_cod2_connect(addr.clone());
        assert!(!app.console_alone() && !app.console_active());
        let lines = app.session.connect_lines(&app.localized);
        assert_eq!(
            lines,
            [
                format!("Connecting to {addr}..."),
                "Press Esc to cancel".into()
            ]
        );
        let quads = app.connect_quads((640.0, 480.0));
        assert_eq!(quads[0].rgba, [0.0, 0.0, 0.0, 1.0]);
        // The console key still brings the console down over it.
        app.toggle_console();
        assert!(app.console_active() && !app.console_alone());
        app.toggle_console();
        app.escape();
        assert!(!app.joining());
        assert_eq!(app.title, version_tag());
        assert!(!app.session.live());
        assert_eq!(
            app.ui.cvar("com_errorMessage", &app.shell).as_deref(),
            Some(""),
            "no error for one called off"
        );

        // No pak holds these maps: a load is its error.
        let loads_once_announced = |app: &mut App, map: &str| {
            assert!(app.cod2_level().is_ok(), "{map} loads with no frame drawn");
            let lines = app.session.connect_lines(&app.localized);
            assert_eq!(lines, [format!("Loading {map}")]);
            let quads = app.connect_quads((640.0, 480.0));
            assert_eq!(quads[0].rgba, [0.0, 0.0, 0.0, 1.0], "{map}");
            app.session.level_drawn();
            let why = app.cod2_level().expect_err(map).to_string();
            assert!(why.contains(&format!("maps/mp/{map}.d3dbsp")), "{why}");
        };
        let next_map = |app: &mut App, map: &str| {
            let c = app.session.cod2_mut().unwrap();
            c.session.as_mut().unwrap().name_map(map);
        };
        let joined = play::cod2::Cod2Session::joined_on("mp_x");
        app.enter_cod2(Box::new(joined)).unwrap();
        assert!(app.joining() && !app.session.live());
        loads_once_announced(&mut app, "mp_x");
        next_map(&mut app, "mp_y");
        loads_once_announced(&mut app, "mp_y");
        next_map(&mut app, "mp_y");
        assert!(app.cod2_level().is_ok());
        assert!(!app.session.level_pending(), "the same map stays loaded");
    }

    /// A config only half read when the panic came is not written over the file it was read from.
    #[test]
    fn a_panic_keeps_the_settings_changed_before_it() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        let text = || std::fs::read_to_string(&path).unwrap();
        let set = |app: &mut App, name: &str| {
            app.shell.execute(&format!("seta name {name}"));
            app.config.mark();
        };
        let (mut app, _server) = app_in_game();
        app.config.switch(path.clone());
        assert!(contained(&mut app, |app| {
            set(app, "InGame");
            panic!("a bug")
        }));
        assert!(text().contains("seta name \"InGame\""));

        let ended = catch_unwind(AssertUnwindSafe(|| {
            app.contain_game(|app| {
                set(app, "InMenu");
                panic!("a bug")
            })
        }));
        assert!(ended.is_err(), "no game to end");
        assert!(text().contains("seta name \"InMenu\""));

        // Another profile's config, cut short after its `unbindall`.
        let other = dir.path().join("other.cfg");
        std::fs::write(&other, "bind X +fire").unwrap();
        let (mut app, _server) = app_in_game();
        app.config.switch(path.clone());
        assert!(contained(&mut app, |app| {
            set(app, "Before");
            app.config.flush(&app.shell);
            app.config.switch(other.clone());
            app.config.read().unwrap();
            app.shell.execute("unbindall");
            panic!("a bug")
        }));
        assert!(text().contains("seta name \"Before\""));
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "bind X +fire");
    }

    /// The panic leaves the script's counts of nested opens up.
    #[test]
    fn a_panic_in_a_menu_script_still_shows_its_popup() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (game, _server) = app_in_game();
        let mut app = bare_app_on(fs);
        app.mode = game.mode;
        assert!(contained(&mut app, |app| {
            app.ui.cut_short();
            panic!("a bug")
        }));
        assert!(app.ui.active(), "no menu opens any more");
        assert!(app.ui.has_menu("error_popmenu"));
    }

    /// Half its frame encoded.
    #[test]
    fn a_panic_in_the_draw_drops_the_renderer() {
        use fatal::inject::{Site, arm};
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let Some((mut r, _errors)) = Renderer::headless(&fs, false, 1) else {
            return;
        };
        r.load_world(&read_map(&fs, "mp_harbor").unwrap(), &fs)
            .unwrap();
        let (mut app, _server) = app_in_game();
        app.renderer = Some(r);
        arm(Site::Draw);
        assert!(contained(&mut app, |app| {
            let frame =
                renderer::Frame::new(Vec3::ZERO, (0.0, 0.0), camera::DEFAULT_FOV_DEG, 1.0, 0.0);
            app.renderer.as_mut().unwrap().render(frame, None);
        }));
        assert!(app.renderer.is_none());
        assert!(!app.game_or_join());
        let why = app.ui.cvar("com_errorMessage", &app.shell).unwrap();
        assert!(why.contains("injected panic at Draw"), "{why}");
    }

    /// `rebuild` stands in for `App::rebuild_renderer`, which needs a window.
    #[test]
    fn full_memory_ends_the_game_and_a_lost_gpu_costs_one_rebuild() {
        use renderer::gpu_fault::GpuFault;
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let Some((r, _errors)) = Renderer::headless(&fs, false, 1) else {
            return;
        };
        let (mut app, _server) = app_in_game();
        app.renderer = Some(r);
        let fault = |app: &mut App, fault: GpuFault, breaks: bool| {
            app.renderer.as_ref().unwrap().faults.raise(fault);
            let mut rebuilt = 0;
            let end = app.gpu_fault(|app| {
                rebuilt += 1;
                app.error = breaks.then(|| anyhow!("no adapter"));
            });
            (end.err().map(|e| format!("{e:#}")), rebuilt, app.in_game())
        };
        let lost = || GpuFault::Lost("reset".into());
        let stopped = "The graphics driver stopped (reset). Restart vcod.".to_string();
        assert_eq!(fault(&mut app, lost(), false), (None, 1, true));
        let again = fault(&mut app, lost(), false);
        assert_eq!(again, (Some(stopped.clone()), 0, true), "within the gap");
        app.gpu_rebuilt = Instant::now().checked_sub(std::time::Duration::from_secs(10));
        assert_eq!(fault(&mut app, lost(), false), (None, 1, true), "past it");
        app.gpu_rebuilt = None;
        let failed = fault(&mut app, lost(), true);
        assert_eq!(failed, (Some(format!("{stopped}: no adapter")), 1, true));
        let full = fault(&mut app, GpuFault::OutOfMemory, false);
        assert_eq!(full, (None, 0, false));
        let why = app.ui.cvar("com_errorMessage", &app.shell).unwrap();
        assert!(why.starts_with("Not enough video memory"), "{why}");
    }

    /// Every test runs with the boundary off.
    #[test]
    fn a_panic_that_repeats_or_has_no_game_ends_the_client() {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        let ends = |app: &mut App| {
            let p = catch_unwind(AssertUnwindSafe(|| app.contain_game(|_| panic!("a bug"))));
            p.err().map(|p| vcod_common::contain::message(&*p))
        };
        let (mut app, server) = app_in_game();
        let addr = server.local_addr().unwrap().to_string();
        assert_eq!(ends(&mut app).as_deref(), Some("a bug"), "off");
        assert!(matches!(app.mode, Mode::Online(_)));
        vcod_common::contain::enable();
        assert_eq!(ends(&mut app), None);
        assert_eq!(ends(&mut app).as_deref(), Some("a bug"), "in the menu");
        let join = |app: &mut App| {
            app.mode = online_mode(net::NetClient::connect(&addr).unwrap(), None, None);
            ends(app)
        };
        assert_eq!(join(&mut app), None);
        assert_eq!(join(&mut app), None);
        assert_eq!(join(&mut app).as_deref(), Some("a bug"), "the fourth");
    }

    /// As it stands when a download lands: loaded off the old paks, the aliases filtered for the
    /// current map.
    struct Reopened {
        localized: vcod_common::localize::Localized,
        hud: Option<hud::Hud>,
        audio: audio::AudioSystem,
        fx: fx::sim::FxSystem,
        quick_chat: quick_chat::QuickChat,
    }

    impl Reopened {
        fn load(fs: &Pk3Fs) -> Reopened {
            let mut audio = audio::AudioSystem::new(
                fs,
                audio::AudioOpts {
                    enabled: false,
                    volume: 1.0,
                    rate: 0,
                },
            );
            audio.on_gamestate("mp_mod");
            Reopened {
                localized: vcod_common::localize::Localized::load(fs, "english"),
                hud: hud::Hud::new(fs).ok(),
                audio,
                fx: fx::sim::FxSystem::new(),
                quick_chat: quick_chat::QuickChat::new(1),
            }
        }

        fn reopen(&mut self, dir: &std::path::Path, fs: &mut Pk3Fs) {
            reopen_fs(
                Home::from(dir.parent().unwrap()).search(
                    vcod_common::game::Game::Cod1,
                    dir.file_name().unwrap().to_str().unwrap(),
                    None,
                ),
                &ServerPaks::default(),
                fs,
                &console::shell::Shell::new(),
                &mut self.localized,
                &mut self.hud,
                &mut self.audio,
                &mut self.fx,
                &mut self.quick_chat,
            )
            .unwrap();
        }
    }

    /// cgame_mp_x86.dll 0x3002c060.
    #[test]
    fn a_missing_script_menu_is_the_games_drop() {
        let fs = Pk3Fs::empty();
        let mut ui = frontend::Ui::new(&fs, "0");
        let shell = console::shell::Shell::new();
        let mut cs = vec![String::new(); 1300];
        assert_eq!(
            load_script_menus(&mut ui, &fs, &shell, &cs, &net::protocol::CS_LAYOUT_V1),
            Ok(())
        );
        cs[1181] = "team_gone".into();
        assert_eq!(
            load_script_menus(&mut ui, &fs, &shell, &cs, &net::protocol::CS_LAYOUT_V1),
            Err("Could not load script menu file 'team_gone'".into())
        );
    }

    /// A miss cached against the old search path must not outlive it.
    #[test]
    fn reopen_reads_menus_and_strings_off_the_new_paks() {
        let dir = tempfile::tempdir().unwrap();
        make_pk3(dir.path(), "pak0.pk3", &[("readme.txt", b"")]);
        let mut fs = Pk3Fs::open(dir.path()).unwrap();
        let mut s = Reopened::load(&fs);
        let mut ui = frontend::Ui::new(&fs, "0");
        let team = ["team_mod".to_string()];
        assert_eq!(ui.load_script_menus(&fs, &team, "0"), team);

        make_pk3(
            dir.path(),
            "zzz_mod.pk3",
            &[
                (
                    "ui_mp/scriptmenus/team_mod.menu",
                    br#"{ menuDef { name "team_mod"
      itemDef { name "a" visible 1 text "@MODMENU_ALLIES" action { scriptMenuResponse "allies"; } }
    } }"#
                        .as_slice(),
                ),
                (
                    "localizedstrings/english/modmenu.str",
                    b"REFERENCE ALLIES\nLANG_ENGLISH \"Allies\"\n",
                ),
            ],
        );
        s.reopen(dir.path(), &mut fs);
        assert!(
            ui.load_script_menus(&fs, &team, "0").is_empty(),
            "menu from the new pak"
        );
        assert_eq!(s.localized.translate("@MODMENU_ALLIES"), "Allies");
    }

    /// A miss there must not outlive the old search path either.
    #[test]
    fn reopen_reads_fonts_aliases_and_effects_off_the_new_paks() {
        use audio::cues::{Cue, Source};
        let dir = tempfile::tempdir().unwrap();
        make_pk3(dir.path(), "pak0.pk3", &[("readme.txt", b"")]);
        let mut fs = Pk3Fs::open(dir.path()).unwrap();
        let mut s = Reopened::load(&fs);
        assert!(s.hud.is_none(), "no fonts in the old paks");
        let shout = || Cue::new("mod_shout", Source::Point(Vec3::ZERO));
        s.audio.play(&fs, shout());
        assert_eq!(s.audio.stats().misses, 1);
        let at = fx::sim::SpawnAt::Point { pos: Vec3::ZERO };
        let play = fx::sim::Play::at("fx/mod/shout.efx", at);
        assert!(s.fx.play(&fs, &play, 0.0).is_empty());

        // `parse_font_dat` takes any file of the right length.
        let font = vec![0u8; 20552];
        make_pk3(
            dir.path(),
            "zzz_mod.pk3",
            &[
                ("fonts/fontImage_12.dat", font.as_slice()),
                ("fonts/fontImage_16.dat", &font),
                ("fonts/fontImage_18.dat", &font),
                ("fonts/fontImage_24.dat", &font),
                ("fonts/fontImage_30.dat", &font),
                ("fonts/fontImage_32.dat", &font),
                (
                    "soundaliases/mod.csv",
                    b"name,file\nmod_shout,mod/shout.wav\n",
                ),
                (
                    "fx/mod/shout.efx",
                    b"Sound\n{\n\tsounds\n\t[\n\t\tmod_shout\n\t]\n}\n",
                ),
                (
                    "fx/iw_impacts.csv",
                    b"bullet_small_normal,concrete,fx/mod/hit.efx\n",
                ),
            ],
        );
        s.reopen(dir.path(), &mut fs);
        assert!(s.hud.is_some(), "fonts from the new pak");
        s.audio.play(&fs, shout());
        assert_eq!(s.audio.stats().misses, 1, "alias from the new pak");
        let sounds = s.fx.play(&fs, &play, 0.0);
        assert_eq!(sounds.len(), 1, "effect from the new pak");
        assert_eq!(sounds[0].alias, "mod_shout");

        let hit = net::events::GameEvent {
            event: fx::registry::EV_BULLET_HIT_SMALL,
            entity_num: 40,
            surf_type: 5, // concrete
            other_entity_num: 40,
            ..net::events::GameEvent::default()
        };
        let ctx = fx::registry::ResolveCtx {
            brass: &HashMap::new(),
            weapons: &[],
            eject_brass: false,
            configstrings: &[],
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            blood: true,
            muzzles: &HashMap::new(),
            shot_fallbacks: &HashMap::new(),
            view_flash: None,
            view_body: None,
        };
        match fx::registry::resolve(&hit, &ctx).as_slice() {
            [fx::registry::Resolved::Spawn { path, .. }] => assert_eq!(path, "fx/mod/hit.efx"),
            other => panic!("impact table from the new pak: {other:?}"),
        }
    }

    /// Under a picked mod, whose load put its zones' files over the iwds.
    #[test]
    fn a_vid_restart_keeps_a_cod4_levels_files() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        std::fs::create_dir(&main).unwrap();
        let iwd = vcod_common::testing::pk3_with(&[("a.txt", b"")]);
        std::fs::write(main.join("iw_00.iwd"), iwd).unwrap();
        let home = Home::from(root.path());
        let mut fs = cod4_fly::open_fs(&home, None, None).unwrap();
        fs.overlay("fx/zone.efx", Vec::new());
        let mut app = bare_app_on(fs);
        app.home = home;
        app.shell.force("fs_game", "mods/picked");
        app.switch_fs_game(app.fs_game_cvar(), app.fs_lists.clone());
        assert!(app.fs.contains("fx/zone.efx"));
    }

    /// The engine's collision map and clock stay; before the game is live nothing happens.
    #[test]
    fn a_vid_restart_in_a_game_restarts_the_cgame() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let mut cs = vec![String::new(); 8];
        cs[0] = "\\mapname\\mp_harbor".into();
        cs[7] = "m1carbine_mp".into();
        let (bsp, world, _) = reread_live_map(&fs, &cs).unwrap();
        let mut live = LivePhase::new(world, live_weapons(&fs, &cs[7]));
        live.clock.update(
            1000,
            play::clock::SnapTimes {
                newest: 5000,
                prev: None,
                num: 1,
            },
            0,
        );
        let time = live.clock.server_time();
        live.drawn_pos.insert(3, Vec3::ONE);
        live.seat_frac = 1.0;
        let mut phase = Phase::Live(Box::new(live));
        cs[7] = "m1carbine_mp kar98k_mp".into();
        let mut view = play::view::OnlineView::default();
        let mut input = play::input::PlayInput::default();
        let mut predictor = play::predict::Predictor::default();
        let mut fx = fx::sim::FxSystem::new();
        let mut hud = hud::Hud::new(&fs).unwrap();
        hud.chat.push("hello", 0);
        let mut restart = |phase: &mut Phase, hud: &mut hud::Hud| {
            restart_live_cgame(
                phase,
                &mut view,
                &mut input,
                &mut predictor,
                Some(hud),
                &mut fx,
                &mut fx::flame::FlameSystem::default(),
                &mut quick_chat::QuickChat::new(1),
                &fs,
                &cs,
            )
        };
        assert!(!restart(&mut Phase::Connecting, &mut hud));
        assert!(!hud.chat.is_empty());
        assert!(restart(&mut phase, &mut hud));
        let Phase::Live(live) = &phase else {
            panic!("not live")
        };
        assert_eq!(live.world.model_count(), bsp.models.len());
        assert_eq!(live.clock.server_time(), time);
        assert!(live.drawn_pos.is_empty());
        assert_eq!(live.seat_frac, 0.0);
        assert_eq!(live.weapons.iter().flatten().count(), 2);
        assert!(hud.chat.is_empty());
    }

    /// The gamestate's resets keep the ring until the new map is up.
    #[test]
    fn a_map_load_starts_a_fresh_cgame() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let mut hud = hud::Hud::new(&fs).unwrap();
        hud.chat.push("before the map change", 0);
        hud.on_gamestate();
        assert!(!hud.chat.is_empty(), "the gamestate parse keeps the ring");
        hud.chat.push("during the load", 1000);
        // A flamethrower still firing as the old map ended.
        let mut flame = fx::flame::FlameSystem::default();
        let nozzle = fx::flame::Nozzle {
            owner: 3,
            pos: Vec3::new(0.0, 0.0, 60.0),
            eye: Vec3::new(0.0, 0.0, 60.0),
            dir: Vec3::X,
            own_view: false,
            ps_velocity: Vec3::ZERO,
        };
        flame.step(100.0, 16.0, &[nozzle], Vec3::ZERO, None);
        assert!(!flame.is_empty());
        let mut quick_chat = quick_chat::QuickChat::with_a_line();
        fresh_cgame(
            &mut play::view::OnlineView::default(),
            &mut play::input::PlayInput::default(),
            &mut play::predict::Predictor::default(),
            Some(&mut hud),
            &mut flame,
            &mut quick_chat,
        );
        assert!(hud.chat.is_empty());
        assert!(quick_chat.drain(100.0).is_none(), "the last map's line");
        assert!(flame.is_empty(), "the new cgame starts its flame pool over");
    }

    /// `CL_InitCGame`'s `CM_LoadMap`, with no local server.
    #[test]
    fn a_mod_switch_in_a_game_reads_the_mods_map() {
        let Some(stock) = vcod_common::testing::game_fs() else {
            return;
        };
        let base = vcod_common::testing::game_dir().join("main");
        let harbor = stock.read("maps/mp/mp_harbor.bsp").unwrap();
        let mods = tempfile::tempdir().unwrap();
        let game = mods.path().join("modharbor");
        std::fs::create_dir(&game).unwrap();
        make_pk3(&game, "z_mod.pk3", &[("maps/mp/mp_carentan.bsp", &harbor)]);

        let mut cs = vec![String::new(); 8];
        cs[0] = "\\mapname\\mp_carentan".into();
        let models = |fs: &Pk3Fs| {
            let (bsp, world, _) = reread_live_map(fs, &cs).unwrap();
            assert_eq!(world.model_count(), bsp.models.len());
            (bsp.models.len(), bsp.entities.len())
        };
        let before = models(&Pk3Fs::open_search(&base, None, None, false).unwrap());
        let after = models(&Pk3Fs::open_search(&base, Some(&game), None, false).unwrap());
        let harbor = bsp::parse(&harbor).unwrap();
        assert_ne!(before, after);
        assert_eq!(after, (harbor.models.len(), harbor.entities.len()));
    }

    #[test]
    fn own_view_adds_delta_angles_and_flips_pitch() {
        // 90 degrees of yaw from delta alone, 45 more from the mouse; wire
        // pitch 10 degrees down reads as the camera looking down.
        let quarter = 16384;
        let (yaw, pitch, _) = own_view([1820, quarter / 2, 0], [0, quarter, 0]);
        assert!(
            (yaw.to_degrees() - 135.0).abs() < 0.01,
            "yaw {}",
            yaw.to_degrees()
        );
        assert!(
            (pitch.to_degrees() + 10.0).abs() < 0.01,
            "pitch {}",
            pitch.to_degrees()
        );
        // A delta sent as the unsigned 16-bit value wraps like a signed one.
        let (yaw, _, _) = own_view([0, 0, 0], [0, 65536 - quarter, 0]);
        assert!((yaw.to_degrees() + 90.0).abs() < 0.01);
        // Past straight down draws at the clamp, either way.
        for raw_pitch in [quarter - 100, 20_000, -20_000] {
            let (_, pitch, _) = own_view([raw_pitch, 0, 0], [0; 3]);
            assert!(
                (pitch.to_degrees().abs() - 87.89).abs() < 0.01,
                "pitch {}",
                pitch.to_degrees()
            );
        }
    }

    /// With the wire's sign.
    #[test]
    fn own_view_draws_the_kick_roll() {
        let mut input = play::input::PlayInput::default();
        input.kick = [0.0, 4.0, -2.0];
        let (_, _, roll) = own_view(input.cmd_angles(), [0, 0, 0]);
        assert!(
            (roll.to_degrees() + 2.0).abs() < 0.01,
            "roll {}",
            roll.to_degrees()
        );
    }

    /// A retail config's Latin-1 `ö` survives vcod's write and read back.
    #[test]
    fn a_config_that_is_not_utf8_reads_as_latin1_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        // Not vcod's header, so the stamp is current and nothing upgrades.
        let bytes = b"bind F1 \"say sch\xf6n\"\n".to_vec();
        std::fs::write(&path, &bytes).unwrap();

        let text = read_config(&path).expect("the config reads");
        let mut shell = console::shell::Shell::new();
        shell.exec_config(&text, &mut |_| None);
        assert_eq!(shell.bind("F1"), Some("say sch\u{f6}n"));

        let mut shell = console::shell::Shell::new();
        let mut config = config_file::ConfigFile::new(path.clone());
        load_profile_config(&mut shell, &Pk3Fs::empty(), &[], &mut config);
        assert_eq!(shell.bind("F1"), Some("say sch\u{f6}n"));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            bytes,
            "the profile's config was rewritten"
        );

        std::fs::write(&path, shell.config_text()).unwrap();
        let mut again = console::shell::Shell::new();
        again.exec_config(&read_config(&path).unwrap(), &mut |_| None);
        assert_eq!(again.bind("F1"), Some("say sch\u{f6}n"));

        std::fs::write(&path, "bind F1 \"say sch\u{f6}n\"\n").unwrap();
        let mut utf8 = console::shell::Shell::new();
        utf8.exec_config(&read_config(&path).unwrap(), &mut |_| None);
        assert_eq!(utf8.bind("F1"), Some("say sch\u{f6}n"));
    }

    #[test]
    fn a_config_complains_about_a_bad_line_alone() {
        let mut shell = console::shell::Shell::new();
        let ran = shell.exec_config("exec a.cfg\nexec b.cfg\nbnid w +forward", &mut |f| {
            (f == "a.cfg").then(Vec::new)
        });
        assert_eq!(
            ran.into_iter()
                .filter_map(config_warning)
                .collect::<Vec<_>>(),
            ["couldn't exec b.cfg", "Unknown command \"bnid\""],
            "a typo and a missing file are reported, `execing a.cfg` is not"
        );
    }

    /// The Internet and LAN lists.
    #[test]
    fn a_ui_restart_keeps_the_server_lists() {
        use frontend::browser::Source;
        let dir = tempfile::tempdir().unwrap();
        let fs = Pk3Fs::empty();
        let mut shell = console::shell::Shell::new();
        let mut ui = new_ui(&fs, &dir.path().into(), "main", "");
        let addr = std::net::SocketAddrV4::new([10, 0, 0, 1].into(), 28960);
        ui.browser.list_server(Source::Internet, addr);
        restart_ui(&mut ui, &mut shell, &fs, &dir.path().into(), "main");
        assert_eq!(ui.browser.listed(Source::Internet), vec![addr]);
    }

    /// cod11-gamma.md 1, 4: `r_gamma` only while the latched `r_ignorehwgamma` is 1.
    #[test]
    fn vid_restart_rebakes_images_on_intensity_and_ignored_hw_gamma() {
        use vcod_common::game::Game;
        let mut s = console::shell::Shell::new();
        let stock = image_gamma(&mut s, false, Game::Cod1);
        assert_eq!(stock, None, "the defaults bake nothing");

        s.execute("r_gamma 2; r_ignorehwgamma 1; r_intensity 2");
        assert!(
            !ignore_hw_gamma(&s),
            "r_ignorehwgamma waits for vid_restart"
        );
        assert_eq!(image_gamma(&mut s, false, Game::Cod1), stock);

        s.apply_latched_video();
        assert!(ignore_hw_gamma(&s));
        let both = image_gamma(&mut s, true, Game::Cod1).expect("a table");
        assert_eq!(
            both[64], 181,
            "r_intensity 2, then r_gamma 2: 128, then 181"
        );

        s.execute("r_gamma 1");
        let intensity = image_gamma(&mut s, true, Game::Cod1).expect("a table");
        assert_eq!(intensity[64], 128);
        assert_ne!(
            both, intensity,
            "a slider move rebakes under r_ignorehwgamma"
        );
        assert_eq!(
            image_gamma(&mut s, true, Game::Cod2),
            None,
            "r_intensity is CoD1's"
        );
    }
}
