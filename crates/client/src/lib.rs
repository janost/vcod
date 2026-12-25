//! The client: every module and the window app (`Args`, `App`, `run`).
//! `main.rs` calls [`main`].

mod audio;
mod blob_shadow;
mod bloom;
mod camera;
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
mod hud;
mod hud_text;
mod input_events;
mod legs_probe;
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
mod shock_probe;
mod sky;
mod soft_particles;
mod ssao;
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
use std::time::Instant;
use vcod_common::asset_source::{AssetSource, RawFile};
use vcod_common::game_dir::resolve_ci;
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
use vcod_common::pk3::Pk3Fs;
use vcod_common::{bsp, collision, mesh, model, net, pmove, props, weapon};

use camera::FlyCamera;
use renderer::{DynamicModelInstance, Renderer};
use tell::unopened;

/// Window title and the version every surface names: the main menu, the
/// console, F3, the log and a panic report.
const TITLE: &str = concat!("vcod ", env!("VCOD_VERSION"));

/// The GPU backend the renderer picked, once it has one.
static BACKEND: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The localized strings off `fs` in the player's language.
fn load_strings(fs: &Pk3Fs, shell: &console::shell::Shell) -> vcod_common::localize::Localized {
    let chosen = shell.cvar("cl_language").unwrap_or("");
    vcod_common::localize::Localized::load(fs, vcod_common::ui_menu::language_of(chosen))
}

/// The language check (CoDMP.exe 0x4a9b10) at start-up and each
/// `vid_restart`: `cl_languagesavailable`, and a `cl_language` whose strings
/// load (front-end doc 1). CoD 1 only.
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
    shell.force_set("cl_languagesavailable", &count.to_string());
    if let Some(v) = set {
        shell.force_set("cl_language", &v);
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
    /// Pk3 subdirectory: main for CoD1, uo for United Offensive
    #[arg(long, default_value = "main")]
    mod_dir: String,
    /// Which game the folder holds: cod1, cod2 or cod4. Default: found from
    /// the files.
    #[arg(long)]
    game: Option<vcod_common::game::Game>,
    /// Load only the install's stock retail paks (the patch's numbered paks,
    /// their `localized_*` ones, UO's map pack) and ignore every other pk3:
    /// third-party maps, `zzz_*` mods, downloads. Downloads nothing, lists no
    /// mods, and Start New Server starts a `--vanilla` server. `vc_vanilla`
    /// reads 1.
    #[arg(long)]
    vanilla: bool,
    /// CoD4: the mod a map loads under, `mods/<name>`: its `mod.ff` and
    /// iwds over the stock ones. A joined server's own `fs_game` wins.
    #[arg(long)]
    fs_game: Option<String>,
    /// Spawn as a soldier and walk (first person) instead of flying
    #[arg(long)]
    walk: bool,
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
const GAME_FLAGS: [(&str, &[vcod_common::game::Game]); 9] = {
    use vcod_common::game::Game::{Cod1, Cod2, Cod4};
    [
        ("vanilla", &[Cod1]),
        ("walk", &[Cod1]),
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

/// The map every mode reads: the renderer builds from it, entities resolve
/// submodels in it. `None` while `--connect` is between maps.
struct World {
    /// The parsed map until a renderer has loaded it, then `None`: only a
    /// renderer rebuild reads it again, through `source`.
    bsp: Option<MapWorld>,
    /// Where a rebuild reads the map again.
    source: MapSource,
    /// The map's model count, its world and inline (brush) models.
    models: usize,
    /// The map's base name (`mp_carentan`), which a levelshot is named by.
    name: String,
    /// The fog a load with no server draws: CoD2 fly mode's map script
    /// `setExpFog` (`vcod_cod2::world::script_fog`).
    fog: Option<net::FogParams>,
    /// A CoD4 map's own materials (`cod4_fly`), which the renderer draws
    /// with in place of the game's library.
    materials: Option<vcod_common::material::MaterialLib>,
}

impl World {
    /// `bsp` kept for a renderer still to come, else only what a rebuild
    /// needs to read it again.
    fn new(name: String, bsp: MapWorld, keep: bool, source: MapSource) -> World {
        World {
            models: bsp.models.len(),
            bsp: keep.then_some(bsp),
            source,
            name,
            fog: None,
            materials: None,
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
    fn read(&self, fs: &Pk3Fs, game_dir: &std::path::Path) -> Result<MapWorld> {
        let file = |path: &str| fs.read(path).with_context(|| format!("cannot read {path}"));
        match self {
            MapSource::File { path, cod2 } => {
                let data = file(path)?;
                let mut bsp = match cod2 {
                    true => vcod_cod2::world::from_bytes(&data),
                    false => mapworld::load(&data),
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
                cod4_fly::load_from(game_dir, at, map, cod4_fly::Mode::Fly, None, None)
                    .map(|m| m.bsp)
                    .with_context(|| format!("cannot load CoD4 map '{map}'"))
            }
        }
    }
}

/// Where `--connect` is between connecting and drawing a map.
enum Phase {
    Connecting,
    Loading {
        loader: loading::MapLoader,
    },
    /// Boxed to keep the variants a similar size.
    Live(Box<LivePhase>),
}

/// Everything `--connect` needs to draw a map.
struct LivePhase {
    world: collision::CollisionWorld,
    /// Configstring 7's weapons, for prediction.
    weapons: Vec<Option<weapon::WeaponDef>>,
    scene: entities::EntityScene,
    events: net::events::EventTracker,
    /// Our own ring's events already played off the prediction.
    predicted_events: play::events::PredictedEvents,
    /// `cl.serverTime`: entities, the HUD and the cmds run on it.
    clock: play::clock::ServerClock,
    last_loop_snap: Option<u32>,
    /// `ET_FX` replay timers (`fx::looped`).
    looped_fx: fx::looped::LoopedFx,
    /// UO wheel and tread dust marks (`fx::vehicle_trails`).
    vehicle_trails: fx::vehicle_trails::VehicleTrails,
    /// Last frame's `entity_pos`, what prediction clips (docs/research/cod11-player-clip.md).
    drawn_pos: HashMap<u32, Vec3>,
    /// Last frame's interpolated UO vehicle angles: a seat's prediction runs
    /// before this frame's entities are lerped (uo cgame 0x30036070 ahead of
    /// 0x3001f810), so it reads the centity's `lerpAngles` of the frame before.
    drawn_vehicle_angles: HashMap<u32, [f32; 3]>,
    /// A UO four-wheel's turn carried onto its riders' view.
    seat_turn: play::seat::FourWheelTurn,
    /// A UO gunner's eye lag.
    gunner_sway: play::seat::GunnerSway,
    /// UO's turret view sway, on state of its own (0x300dc9c0..0x300dca0c).
    turret_sway: play::seat::GunnerSway,
    /// Last frame's predicted sight fraction in a UO seat, which decides
    /// whether the ridden body draws there (`play::seat::own_body_drawn`).
    seat_frac: f32,
}

/// The live phase off `bsp` and its props (`placed`), with the weapons
/// configstring 7 (`weapons_cs`) names read off `fs`.
fn live_phase(
    fs: &Pk3Fs,
    bsp: &MapWorld,
    placed: &props::Placed,
    weapons_cs: &str,
) -> Result<Phase> {
    Ok(Phase::Live(Box::new(LivePhase::new(
        client_world(fs, bsp, placed)?,
        live_weapons(fs, weapons_cs),
    ))))
}

/// The client's collision map off `bsp` and its props, what `CM_LoadMap`
/// (CoDMP.exe 0x419c90) loads for the cgame. `placed` is decoded once for
/// it and the renderer's props (`Renderer::load_world_placed`).
fn client_world(
    fs: &Pk3Fs,
    bsp: &MapWorld,
    placed: &props::Placed,
) -> Result<collision::CollisionWorld> {
    let world = collision::CollisionWorld::try_with_statics(bsp, &placed.static_models())?;
    // Predict as the retail Windows client does, not as the server, and as
    // the install's own exe (UO's builds some patches otherwise).
    world.set_arith(vcod_common::patch::Arith::for_client());
    world.set_uo_client(net::protocol::install_protocol(fs).is_uo());
    // A brush model clips only through its snapshot entity
    // (`pmove::movers::SnapshotMovers::place`), as retail's cgame meets it.
    for model in 1..world.model_count() {
        world.set_model_linked(model, false);
    }
    Ok(world)
}

/// Read once per cgame: it parses configstring 7 in its weapon setup
/// (0x3000ef10) and `CG_ConfigStringModified` has no case for it
/// (docs/research/cod11-hud-protocol.md, after the configstring table).
fn live_weapons(fs: &Pk3Fs, weapons_cs: &str) -> Vec<Option<weapon::WeaponDef>> {
    vcod_common::weapon_table::from_configstring(fs, weapons_cs)
}

impl LivePhase {
    fn new(world: collision::CollisionWorld, weapons: Vec<Option<weapon::WeaponDef>>) -> LivePhase {
        LivePhase {
            world,
            weapons,
            scene: entities::EntityScene::new(),
            events: net::events::EventTracker::new(),
            predicted_events: play::events::PredictedEvents::default(),
            clock: play::clock::ServerClock::default(),
            last_loop_snap: None,
            looped_fx: fx::looped::LoopedFx::default(),
            vehicle_trails: fx::vehicle_trails::VehicleTrails::default(),
            drawn_pos: HashMap::new(),
            drawn_vehicle_angles: HashMap::new(),
            seat_turn: play::seat::FourWheelTurn::default(),
            gunner_sway: play::seat::GunnerSway::default(),
            turret_sway: play::seat::GunnerSway::default(),
            seat_frac: 0.0,
        }
    }

    /// An in-game `vid_restart`'s fresh cgame over the engine's state:
    /// the collision map (`world`) and `cl.serverTime` (`clock`) stay, the
    /// rest starts over and configstring 7 is parsed again as it stands
    /// (docs/research/cod11-front-end.md section 17, "The cgame restart").
    fn restart_cgame(self, weapons: Vec<Option<weapon::WeaponDef>>) -> LivePhase {
        LivePhase {
            clock: self.clock,
            ..LivePhase::new(self.world, weapons)
        }
    }
}

enum Mode {
    /// No map and no server: the main menu, or the full-screen console when
    /// no menu is up, as retail's is when disconnected. A CoD1 install
    /// reopens main each frame none is up (`App::cod1_front_end`).
    Idle,
    /// `vcod <map>`: a free camera over a CoD1, CoD2 or CoD4 map, no server.
    Fly(FlyCamera),
    /// A CoD2 or CoD4 session, online or a demo (`App::session`'s
    /// `Cod2Client` or `Cod4Client`): the camera follows its frames, or
    /// flies until the first one.
    Cod2(FlyCamera),
    /// Position follows the interpolated playerstate. The client joins
    /// through the stock menus and plays or spectates as the snapshot says.
    Online {
        /// Boxed to keep the variants a similar size.
        net: Box<net::NetClient<net::UdpTransport>>,
        cam: FlyCamera,
        /// Boxed to keep the variants a similar size.
        input: Box<play::input::PlayInput>,
        clock: play::cmds::CmdClock,
        ring: play::cmds::CmdRing,
        /// Boxed to keep the variants a similar size.
        predictor: Box<play::predict::Predictor>,
        /// Boxed to keep the variants a similar size.
        view: Box<play::view::OnlineView>,
        phase: Phase,
        /// Boxed to keep the variants a similar size.
        join: Box<play::join::Join>,
    },
    Walk {
        /// Boxed to keep the variants a similar size.
        world: Box<collision::CollisionWorld>,
        /// Boxed to keep the variants a similar size.
        ps: Box<pmove::PlayerState>,
        input: pmove::PmInput,
        /// The binds' held keys and kept stance, folded into `input` each
        /// frame. Boxed to keep the variants a similar size.
        keys: Box<offline_binds::OfflineKeys>,
        /// `None` when the anims failed to load; the viewmodel then draws
        /// statically. Boxed to keep the variants a similar size.
        view_weapon: Option<Box<viewmodel::ViewWeapon>>,
        /// Minimal configstring table so weapon cues resolve through the same
        /// path as `--connect`: CS 7 carries [`WALK_LOADOUT`].
        configstrings: Vec<String>,
        /// Active index into [`WALK_LOADOUT`].
        weapon_slot: usize,
        /// Rounds behind the clip; refilled per weapon from its file.
        reserve: u32,
        /// A weapon bind's pick, latched until the next redraw loads it.
        switch_to: Option<usize>,
        /// Rigs already loaded, so switching back to a weapon is a lookup.
        rigs: viewmodel::RigCache,
        /// Press edges latched until the next redraw; `ads_held`/`fire_held`
        /// are level, read off `keys` each frame.
        fire_edge: bool,
        fire_held: bool,
        reload_edge: bool,
        ads_held: bool,
        /// The gun's sway, which a scope overlay is centred on.
        gun_aim: hud::scope::GunAim,
    },
}

impl Mode {
    /// `vid_restart` leaves the offline viewer's sounds playing; a game
    /// (CoD1, or CoD2 in docs/research/cod2-sound.md section 9) stops them.
    fn keeps_sounds_on_vid_restart(&self) -> bool {
        matches!(self, Mode::Fly(_) | Mode::Walk { .. })
    }

    /// No game's frame runs, so nothing in it steps the audio: the menus,
    /// and a CoD1 server still connecting or loading.
    fn menu_sounds(&self) -> bool {
        match self {
            Mode::Idle => true,
            Mode::Online { phase, .. } => !matches!(phase, Phase::Live(_)),
            Mode::Fly(_) | Mode::Cod2(_) | Mode::Walk { .. } => false,
        }
    }
}

/// The walk-mode arsenal, picked by `weaponslot N` and the weapon cycle:
/// every retail archetype (semi pistol, full-auto SMGs, auto rifle,
/// big-clip bolt rifle) plus kar98k as the baseline and its scoped twin.
/// Files carry `semiAuto`, `startAmmo`, `adsBobFactor`.
const WALK_LOADOUT: [&str; 7] = [
    "colt_mp",
    "thompson_mp",
    "mp40_mp",
    "mp44_mp",
    "enfield_mp",
    "kar98k_mp",
    "kar98k_sniper_mp",
];

/// The free camera's frame once its view is set, `Mode::Fly`'s and
/// `Mode::Cod2`'s alike: the listener, the effects' step and draw, CoD2's
/// clouds and world HUD, then the frame.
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
    /// `view` is the draw's angles, fov and view weapon, `fly_fov` the
    /// camera's own; `fx_ms` takes the effects' time.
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
        // no CollisionWorld in fly mode, so usePhysics fx don't collide
        let fx_t0 = Instant::now();
        let mut prof = frame_prof::span(frame_prof::Stage::FxStep);
        fx.step(dt, time, None);
        if session.live() {
            // Delayed `playfx` and the hits the step raised.
            fx.spawn_chained(fs, time);
            if let Some(c) = session.cod4_mut() {
                c.play_chained_fx_bodies(fx);
            }
        }
        prof.next(frame_prof::Stage::Sound);
        audio.step(&session.entity_positions(), &session.entity_angles(), None);
        prof.next(frame_prof::Stage::FxDraw);
        // `fx_draw 0` runs the effects and draws none of them
        let draw_fx = shell.cvar_f32("fx_draw") != 0.0;
        let quads = match draw_fx {
            true => fx.build_quads(cam.pos, cam_right, cam_up, time),
            false => Vec::new(),
        };
        r.set_fx_quads(fs, quads, time);
        // CoD2's snow (fx::cod2_cloud), tested against the map's roofs
        let clouds = match draw_fx {
            true => fx.clouds(cam.pos, cam_right, cam_up, time),
            false => Default::default(),
        };
        r.set_fx_clouds(fs, session.map_name(), &clouds, time);
        r.set_marks(
            fs,
            &fx.take_marks(time),
            &[],
            time,
            shell.cvar_f32("cg_marks") != 0.0,
        );
        let mut lights = fx.lights(cam.pos, time);
        // CoD4's `r_dlightLimit` (0, 2 or 4 in the menu, at most 4: iw3mp.exe
        // 0x62b34d); vcod keeps the nearest, retail the most important.
        if let Some(limit) = shell.cvar("r_dlightLimit") {
            lights.truncate(limit.trim().parse::<usize>().unwrap_or(4).min(4));
        }
        r.set_fx_lights(&lights);
        drop(prof);
        *fx_ms = fx_t0.elapsed().as_secs_f32() * 1000.0;
        let view_proj =
            if (draw_yaw, draw_pitch, draw_roll, world_fov) == (cam.yaw, cam.pitch, 0.0, fly_fov) {
                cam.view_proj(fly_fov, aspect)
            } else {
                camera::view_proj_from(cam.pos, draw_yaw, draw_pitch, draw_roll, world_fov, aspect)
            };
        // CoD2's waypoints and head icons, under the 2D HUD.
        session.world_hud(
            hud_quads,
            view_proj,
            (draw_yaw, draw_pitch, draw_roll),
            r.screen_size(),
        );
        (
            renderer::Frame {
                view_proj,
                eye: cam.pos,
                fwd: cam_forward,
                up: Vec3::Z,
                time,
                fov_x: world_fov,
                cull,
                hud_lines: Vec::new(),
            },
            cod2_vm,
        )
    }
}

/// F3 overlay text, top line first. A free function because the caller holds
/// the renderer borrowed out of `App`.
#[expect(clippy::too_many_arguments)]
fn hud_lines(
    mode: &Mode,
    // `Mode::Cod2`'s camera tag: the game the session plays.
    cam_tag: &str,
    // The online entity scene; fly/walk have none.
    scene: Option<&entities::EntityScene>,
    stats: &hud_text::HudStats,
    // (build_instances, render, fx step+build_quads) ms
    cpu_ms: (f32, f32, f32),
    // (events drained, of those unrecognized)
    ev_counts: (u64, u64),
    // (particles, pending marks, lights)
    fx_counts: (usize, usize, usize),
    // (hud quads, hud build+upload ms, Hud::unknown); zeros outside Online
    hud_counts: (usize, f32, u64),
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
    let (hud_quads, hud_ms, hud_unknown) = hud_counts;
    lines.push(format!("hud q{hud_quads} {hud_ms:.2}ms unk {hud_unknown}"));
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
        Mode::Cod2(cam) => lines.push(cam_line(cam_tag, cam.pos, cam.yaw, cam.pitch)),
        Mode::Walk { ps, .. } => {
            lines.push(cam_line("walk", ps.origin, ps.yaw, ps.pitch));
            lines.push(format!(
                "vel {:4.0}  ground {}",
                ps.velocity.length(),
                ps.on_ground as u8
            ));
        }
        Mode::Online {
            net,
            cam,
            predictor,
            phase,
            ..
        } => {
            lines.push(cam_line("online", cam.pos, cam.yaw, cam.pitch));
            let error = predictor.drawn_error();
            lines.push(format!(
                "pred {} miss {} err {:.1}",
                if error.is_some() { "on" } else { "off" },
                predictor.misses,
                error.unwrap_or(0.0)
            ));
            lines.push(format!(
                "net: {:?}  drops {}",
                net.state(),
                net.packet_drops()
            ));
            if let (Phase::Live(live), Some(snap)) = (phase, net.snapshots().newest()) {
                let c = &live.clock;
                let st = c.stats;
                lines.push(format!(
                    "clock: behind {:3}  reset {} fast {} +{} -{}  extrap {}",
                    snap.server_time - c.server_time(),
                    st.resets,
                    st.fast,
                    st.ahead,
                    st.back,
                    st.extrapolated
                ));
            }
            if let Some(snap) = net.snapshots().newest() {
                lines.push(format!(
                    "snap: ents {}  players {}  age {:3} ms",
                    snap.entities.len(),
                    snap.clients.len(),
                    net.snapshot_age().as_millis()
                ));
            }
            lines.push(format!(
                "interp miss/s {:4.1}  anim restarts/s {:4.1}",
                stats.misses_per_s, stats.restarts_per_s
            ));
            if let Some(scene) = scene
                && scene.stats.pending_assemblies > 0
            {
                lines.push(format!(
                    "loading: {} assemblies pending",
                    scene.stats.pending_assemblies
                ));
            }
            if let Some((got, size)) = net.download_progress() {
                lines.push(format!("download: {got}/{size} bytes"));
            }
            let (ev_seen, ev_unknown) = ev_counts;
            lines.push(format!("ev {ev_seen} unk {ev_unknown}"));
        }
    }
    lines
}

/// The client binary's entry point (`src/main.rs`).
pub fn main() -> Result<()> {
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
    // Flags no player gives by hand.
    if args.list || args.no_audio || args.net_probe.is_some() || args.probe_demo.is_some() {
        fatal::set_scripted();
    }
    quit::install();
    use vcod_common::game::Game;
    let game = Game::resolve(args.game, &args.game_dir);
    args.mod_dir = vcod_common::game_dir::spelled(&args.game_dir, &args.mod_dir);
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
    // Where 1.1's `main/codkey` sits (`net::cdkey`).
    net::cdkey::set_install(&args.game_dir);
    // Where the CD key menus save the key the registry would hold.
    if let Some(dir) = vcod_common::game_dir::user_config_dir() {
        net::cdkey::set_config_dir(dir);
    }
    // Where a CoD4 join reads and writes its profile's stats.
    play::cod4_profile::set_context(&args.game_dir, "");
    // `vcod <map>` on CoD2 flies over it: no walk, server, probe or list.
    let cod2_fly = game == Game::Cod2
        && args.map.is_some()
        && !args.walk
        && args.connect.is_none()
        && args.net_probe.is_none()
        && !args.list;
    // CoD4 flies over a stock map's zone (cod4_fly), or watches a capture
    // or a server (play::cod4) over the map its gamestate names.
    let cod4_watch = game == Game::Cod4
        && (args.capture.is_some() || args.connect.is_some())
        && !args.walk
        && args.net_probe.is_none()
        && !args.list;
    let cod4_fly = game == Game::Cod4
        && args.map.is_some()
        && !args.walk
        && !cod4_watch
        && args.net_probe.is_none()
        && !args.list;
    // `--connect` to a CoD2 server spectates or plays (play::cod2), drawn
    // in fly mode.
    let cod2_connect = game == Game::Cod2
        && args.connect.is_some()
        && args.net_probe.is_none()
        && !args.walk
        && !args.list;
    if game == Game::Cod2
        && let Some(path) = &args.probe_demo
    {
        vcod_cod2::model::register();
        let dir = args.game_dir.join(&args.mod_dir);
        let fs = vcod_common::asset_source::open_game_fs(game, &dir, None)
            .with_context(|| format!("cannot open game data in {}", dir.display()))?;
        return play::cod2::demo_probe(path, &fs, args.probe_timedemo);
    }
    if game == Game::Cod4
        && let Some(addr) = &args.net_probe
    {
        let addr = std::net::SocketAddr::V4(net::master::resolve(addr)?);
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
            Some(&args.game_dir),
        );
    }
    if game == Game::Cod2
        && let Some(addr) = &args.net_probe
    {
        vcod_cod2::model::register();
        let dir = args.game_dir.join(&args.mod_dir);
        let fs = vcod_common::asset_source::open_game_fs(game, &dir, None)
            .with_context(|| format!("cannot open game data in {}", dir.display()))?;
        let join = args.probe.probe_team.clone().map(|team| play::cod2::Join {
            team,
            weapon: args.probe.probe_weapon.clone(),
        });
        return play::cod2::probe(addr, args.probe.probe_secs, &fs, join);
    }
    // Bare `vcod --game cod2` opens CoD2's main menu (frontend::cod2).
    let cod2_menu = game == Game::Cod2
        && args.map.is_none()
        && args.connect.is_none()
        && args.net_probe.is_none()
        && !args.walk
        && !args.list;
    // `--walk` and `--list` are refused by then (`GAME_FLAGS`).
    let cod2 = cod2_fly || cod2_connect || cod2_menu;
    // Bare `vcod` on a CoD4 install opens 1.7's main menu (cod4_front).
    let cod4_menu = game == Game::Cod4
        && args.map.is_none()
        && !cod4_watch
        && args.net_probe.is_none()
        && !args.walk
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
        let fs = match Pk3Fs::open_search(&dir, None, None, args.vanilla) {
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

    let chosen = vcod_common::game_dir::chosen_by(given(&matches)("game_dir"));
    vcod_common::game_dir::check_install(&args.game_dir, game, &args.mod_dir, chosen)?;
    let mut fs = if cod4_fly || cod4_watch || cod4_menu {
        cod4_fly::open_fs(&args.game_dir, args.fs_game.as_deref(), args.map.as_deref())
    } else if cod2 {
        vcod_cod2::model::register();
        vcod_common::iwi::load_wavelet_tables(&args.game_dir);
        vcod_common::asset_source::open_game_fs(game, &dir, None)
    } else {
        Pk3Fs::open_search(&dir, None, None, args.vanilla)
    }
    .with_context(|| format!("cannot open game data in {}", dir.display()))?;

    if args.list {
        for name in fs.find_maps() {
            println!("{name}");
        }
        return Ok(());
    }

    let wrong_patch = match game {
        Game::Cod1 => net::protocol::patch_warning_of(fs.paks()),
        _ => vcod_common::game_dir::patch_warning(&args.game_dir, game),
    };

    // The config's binds and cvars, or the defaults when there is none yet.
    // On CoD2 the active profile's (`players/active.txt`) holds it, seeded
    // from the mod directory's until the profile has one of its own
    // (cod2-fonts-menus.md 4.1).
    let profile = cod2
        .then(|| frontend::profiles::active_profile(&dir.join("players")))
        .flatten();
    // CoD4's sits in the active profile (`players/profiles/active.txt`),
    // seeded from the `config_mp.cfg` 1.7 wrote there until vcod has
    // written its own (cod4-front-end.md 3).
    let cod4_profile = (game == Game::Cod4)
        .then(|| play::cod4_menus::front::active_profile(&args.game_dir))
        .flatten()
        .and_then(|p| play::cod4_menus::front::profile_dir(&args.game_dir, &p));
    let config_path = match (&profile, &cod4_profile) {
        (Some(p), _) => dir.join("players").join(p).join(CONFIG_FILE),
        (None, Some(d)) => d.join(CONFIG_FILE),
        (None, None) => dir.join(CONFIG_FILE),
    };
    let mut shell = console::shell::Shell::new();
    let retail_config = cod4_profile
        .as_ref()
        .map(|d| d.join("config_mp.cfg"))
        .filter(|p| p.exists());
    let mut config = config_file::ConfigFile::new(config_path);
    let own_config = config.read();
    let had_config = own_config.is_some();
    let config_text =
        own_config.or_else(|| read_config(&retail_config.unwrap_or(dir.join(CONFIG_FILE))));
    if let Some(text) = &config_text {
        let mut read = |file: &str| {
            exec_text(
                &fs,
                config.path().parent(),
                file,
                console::shell::Origin::Config,
            )
        };
        for effect in shell.exec_config(text, &mut read) {
            if let console::shell::Effect::Print(line) = effect {
                log::warn!("{CONFIG_FILE}: {line}");
            }
        }
    }
    let uo = game == Game::Cod1 && net::protocol::install_protocol(&fs).is_uo();
    let retail = config_text.is_none()
        && game != Game::Cod4
        && retail_config::take(&mut shell, config.path(), uo);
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

    // A live CoD4 join runs beside the window, which draws the connect
    // screen meanwhile (`cod4_loading`).
    let mut cod4_loading = None;
    let cod4_session = match (&args.capture, &args.connect) {
        _ if !cod4_watch => None,
        (Some(path), _) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            Some(play::cod4::Cod4Session::open_capture(&text)?)
        }
        (None, Some(addr)) => {
            let server = addr.clone();
            let addr = std::net::SocketAddr::V4(net::master::resolve(addr)?);
            let name = shell.cvar("name").unwrap_or("vcod").to_string();
            // `cl_allowDownload` and `cl_wwwDownload`, on by default as
            // 1.7's (cod4-handshake.md 11).
            let allow = shell.cvar("cl_allowDownload").is_none_or(|v| v != "0");
            let www = shell.cvar("cl_wwwDownload").is_none_or(|v| v != "0");
            cod4_loading = Some(cod4_loading::Loader::start(cod4_loading::JoinArgs {
                addr,
                server,
                name,
                password: shell.cvar("password").unwrap_or("").to_string(),
                join: play::cod4_menus::Join {
                    team: args.team.clone(),
                    class: args.class.clone(),
                },
                game_dir: args.game_dir.clone(),
                allow_download: allow,
                www_download: www,
                max_packets: shell.cvar_f32("cl_maxpackets") as i32,
            }));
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

    // Fly and walk need their map up front; online learns it from the
    // server inside the loop and loads through the same path as a map change.
    // With neither, the window opens on the console.
    // A CoD2 `--connect` loads its map once the window's connect has the
    // gamestate (`App::connect_cod2`).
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
        // A joined server's `fs_game` (configstring 1) over `--fs-game`:
        // its mod's zone and iwds load before the map (cod4-fastfile.md 13).
        let at = match &cod4_session {
            Some(s) => s.server_path(),
            None => cod4_fly::ServerPath::of_mod(args.fs_game.as_deref()),
        };
        // Under a mod the level's `usermaps/<map>/` iwds join it too.
        if cod4_session.is_some() || at.fs_game.is_some() {
            fs = cod4_fly::open_level_fs(&args.game_dir, &at, Some(map))?;
        }
        let mode = ents
            .as_ref()
            .map_or(cod4_fly::Mode::Fly, cod4_fly::Mode::Session);
        let mut c = cod4_fly::load_from(&args.game_dir, &at, map, mode, None, None)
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
            let all = fs.find_maps();
            let needle = map.to_lowercase();
            let similar: Vec<String> = all
                .iter()
                .filter(|m| m.to_lowercase().contains(&needle))
                .cloned()
                .collect();
            let suggestions = if similar.is_empty() { all } else { similar };
            let hint = vcod_common::game_dir::uo_map_hint(&args.game_dir, &args.mod_dir)
                .map_or(String::new(), |h| format!(" ({h})"));
            bail!(
                "map '{map}' not found{hint}; similar: {}",
                suggestions.join(", ")
            );
        };
        let t0 = Instant::now();
        let data = fs
            .read(&path)
            .with_context(|| format!("cannot read {path}"))?;
        let mut bsp = if cod2 {
            vcod_cod2::world::from_bytes(&data)
        } else {
            mapworld::load(&data)
        }
        .with_context(|| format!("cannot parse {path}"))?;
        bsp.name = path.clone();
        // A viewer is for looking at maps, broken ones included: say what
        // the game would refuse and load it anyway.
        if !cod2
            && let Some(e) = props::static_model_error(
                &bsp.entities,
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

    let mut rigs = viewmodel::RigCache::default();
    let (viewmodel, view_weapon) = if args.walk && local.is_some() {
        rigs.load(&fs, "kar98k_mp", None).unwrap_or_else(|| {
            log::warn!("no viewmodel; walking without one");
            (Arc::from([]), None)
        })
    } else {
        (Arc::from([]), None)
    };

    let hud = if net_client.is_some() {
        match hud::Hud::new(&fs) {
            Ok(hud) => Some(hud),
            Err(e) => {
                log::warn!("hud: {e}, disabling the on-screen HUD");
                None
            }
        }
    } else {
        None
    };
    // Fly and walk have no aliases, but `.efx` spawns carry cues and need a listener.
    let audio_opts = audio::AudioOpts {
        enabled: !args.no_audio,
        volume: shell.cvar_f32("mss_volume"),
        rate: audio::bank::mixer_rate(shell.cvar_f32("mss_khz") as i32),
    };
    // CoD4's aliases come off its zones (`cod4_audio`) once the session
    // runs; its search path has no `soundaliases/`.
    let mut audio = match game {
        Game::Cod4 => audio::AudioSystem::with_aliases(&fs, audio_opts, Default::default()),
        _ => audio::AudioSystem::new(&fs, audio_opts),
    };
    if !audio.enabled() {
        println!("audio: silent (no output device, or --no-audio)");
    }

    // Fly mode over a CoD4 map: its effects, sounds, fog and vision set
    // without a session.
    let cod4_fog = cod4_map
        .as_ref()
        .and_then(|c| c.look.fly_fog)
        .map(|f| f.params());
    let cod4_fly = match cod4_session {
        None => cod4_map.as_mut().and_then(|c| {
            let look = std::mem::take(&mut c.look);
            Some(cod4_fly::FlyAv::new(c.av.take()?, c.ambient.take(), look))
        }),
        Some(_) => None,
    };
    let cod4_ents = cod4_map
        .as_mut()
        .map(|c| {
            (
                std::mem::take(&mut c.models),
                std::mem::take(&mut c.weapons),
                c.bodies.take(),
                c.av.take(),
                c.world.take(),
                std::mem::take(&mut c.look),
                std::mem::take(&mut c.parts),
            )
        })
        .unwrap_or_default();
    let (mode, world, title) = if let Some(net) = net_client {
        (
            online_mode(net, args.team.clone(), args.weapon.clone()),
            None,
            format!("{} — connecting", version_tag()),
        )
    } else if let Some((map, bsp, source)) = local {
        audio.on_gamestate(&map);
        // CoD2 runs no script in fly mode: the map's own fog call stands in
        let fog = if cod2_fly {
            fs.load::<RawFile>(&format!("maps/mp/{map}.gsc"))
                .ok()
                .and_then(|g| vcod_cod2::world::script_fog(&g.text()))
        } else {
            cod4_fog
        };
        if let Some(f) = fog {
            log::info!("{map}: script fog {f:?}");
        }
        // No server to send configstring 3; every stock MP map ships an
        // `ambient_<map>` alias (iw_sound.csv), unknown names just stay silent.
        // CoD2's are named by the map script's `ambientPlay`.
        let ambient = match cod2_fly {
            true => fs
                .load::<RawFile>(&format!("maps/mp/{map}.gsc"))
                .ok()
                .and_then(|g| play::cod2_sound::script_ambient(&g.text()))
                .unwrap_or_default(),
            false => format!("ambient_{map}"),
        };
        audio.set_ambient(&fs, Some(&ambient));
        let mode = if args.walk {
            walk_mode(&map, &bsp, &fs, view_weapon, rigs)?
        } else {
            let spawn = match &cod4_map {
                Some(c) => Some(c.spawn),
                None => bsp::find_spawn(&bsp.entities),
            };
            let cam = match (args.pos.clone(), spawn) {
                (Some(cam), _) => cam,
                (None, Some((origin, yaw))) => {
                    FlyCamera::new(Vec3::from(origin) + Vec3::Z * 60.0, yaw)
                }
                (None, None) => {
                    let (min, max) = mesh::map_bounds(&bsp);
                    let center = (Vec3::from(min) + Vec3::from(max)) * 0.5;
                    log::warn!("no player spawn found, starting at the center of the map");
                    FlyCamera::new(center, 0.0)
                }
            };
            // A watched CoD4 session drives the camera.
            match cod4_session.is_some() {
                true => Mode::Cod2(cam),
                false => Mode::Fly(cam),
            }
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
        viewmodel,
        hud,
        cod4_fly,
        cod4_loading,
        session: match (cod2, cod4_session) {
            (_, Some(s)) => session::Session::Cod4(Box::new(cod4_client::Cod4Client::new(
                s,
                cod4_ents.0,
                cod4_ents.6,
                cod4_ents.1,
                cod4_ents.2,
                cod4_ents.3,
                cod4_ents.4,
                cod4_ents.5,
            ))),
            (true, None) => session::Session::Cod2(Box::new(cod2_client::Cod2Client::new(None))),
            (false, None) if cod4_menu => session::Session::Cod4Menu(Box::new(
                cod4_front::Cod4Front::new(args.game_dir.clone()),
            )),
            (false, None) => session::Session::Cod1,
        },
        ..App::new(&args, game, fs, shell, config, audio)
    };
    // A CoD2 `--connect` runs the handshake and its downloads beside the
    // window, as the console's `connect` does, under the connect screen.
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

/// `r_gamma` in retail's 0.5..3 range; an out-of-range value is written
/// back to the cvar, as retail's ramp rebuild does (docs/research/cod11-gamma.md).
fn gamma_cvar(shell: &mut console::shell::Shell) -> f32 {
    let g = shell.cvar_f32("r_gamma");
    if g < gamma::GAMMA_MIN {
        shell.execute("set r_gamma 0.5");
        gamma::GAMMA_MIN
    } else if g > gamma::GAMMA_MAX {
        shell.execute("set r_gamma 3.0");
        gamma::GAMMA_MAX
    } else {
        g
    }
}

/// The cvars the samplers follow, as one key: `r_textureMode` and CoD4's
/// mip mode and anisotropy pair.
fn texture_mode_key(shell: &console::shell::Shell) -> String {
    [
        "r_textureMode",
        "r_texFilterMipMode",
        "r_texFilterAnisoMin",
        "r_texFilterAnisoMax",
    ]
    .map(|n| shell.cvar(n).unwrap_or_default())
    .join("|")
}

/// `filter` under CoD4's `r_texFilterMipMode` (iw3mp.exe 0x62a005), which
/// forces the mip blend over `r_textureMode`, and the anisotropy pair
/// (`TextureFilter::cod4_aniso`); unchanged off CoD4.
fn cod4_filter(
    shell: &console::shell::Shell,
    filter: texture_settings::TextureFilter,
) -> texture_settings::TextureFilter {
    let Some(mip_mode) = shell.cvar("r_texFilterMipMode") else {
        return filter;
    };
    let forced = match mip_mode {
        m if m.eq_ignore_ascii_case("Force Bilinear") => "GL_LINEAR_MIPMAP_NEAREST",
        m if m.eq_ignore_ascii_case("Force Trilinear") => "GL_LINEAR_MIPMAP_LINEAR",
        _ => "",
    };
    let filter = texture_settings::TextureFilter::by_name(forced).unwrap_or(filter);
    let aniso = |n| atoi_msvc(shell.cvar(n).unwrap_or("1"));
    filter.cod4_aniso(aniso("r_texFilterAnisoMin"), aniso("r_texFilterAnisoMax"))
}

/// `r_picmip`, `r_picmip2`, `r_texturebits`, `r_simpleMipMaps` and
/// `r_weightMipMaps`, and `r_textureMode`, whose unknown names keep `prev`;
/// on CoD4 its picmip dvars and [`cod4_filter`].
fn texture_cvars(
    shell: &console::shell::Shell,
    prev: texture_settings::TextureFilter,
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
        shell.cvar("r_textureMode").unwrap_or_default(),
        prev,
    );
    // CoD4's picmip dvars, mip mode and anisotropy (cod4-front-end.md 9)
    if shell.cvar("r_picmip_bump").is_some() {
        t.set_cod4_picmip(
            ["r_picmip", "r_picmip_bump", "r_picmip_spec"].map(|n| shell.cvar_f32(n)),
        );
        t.filter = cod4_filter(shell, t.filter);
    }
    t
}

/// `vc_hdr` as latched: the scene format the next renderer builds with.
fn hdr_cvar(shell: &console::shell::Shell) -> bool {
    shell.cvar_f32("vc_hdr") != 0.0
}

/// `r_ignorehwgamma`, latched: with 1 retail has no device ramp and bakes
/// `r_gamma` into textures as they load (docs/research/cod11-gamma.md).
fn ignore_hw_gamma(shell: &console::shell::Shell) -> bool {
    shell.cvar_f32("r_ignorehwgamma") != 0.0
}

/// The table the next world load bakes into uncompressed images: CoD1's
/// `r_intensity` (latched), then `r_gamma` of that moment with
/// `r_ignorehwgamma 1` (`gamma::texture_table`).
fn image_gamma(
    shell: &mut console::shell::Shell,
    ignore_hw: bool,
    game: vcod_common::game::Game,
) -> Option<[u8; 256]> {
    let scale = match game {
        vcod_common::game::Game::Cod1 => shell.cvar_f32("r_intensity"),
        _ => 1.0,
    };
    gamma::texture_table(scale, ignore_hw.then(|| gamma_cvar(shell)))
}

/// `Com_Frame`'s shortest frame in ms (CoDMP.exe 0x438040): `1000 /
/// com_maxfps` when it is above 0, else 1. Nothing lifts it, `timedemo`
/// included; the `dedicated` test never holds on a client.
fn frame_min_ms(maxfps: i32) -> u64 {
    if maxfps > 0 {
        (1000 / maxfps) as u64
    } else {
        1
    }
}

/// `--exec-after`'s `"SECS LINE"` arguments as a queue; one whose SECS
/// does not parse runs at once.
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
    renderer::Cod4Options {
        // `R_UsingGlow` wants both (cod4-world.md 11.4)
        glow: cvar_on(shell, "r_glow") && cvar_on(shell, "r_glow_allowed"),
        specular: cvar_on(shell, "r_specular"),
        water: cvar_on(shell, "r_drawWater"),
        zfeather: cvar_on(shell, "r_zFeather"),
        dof: cvar_on(shell, "r_dof_enable"),
        distortion: cvar_on(shell, "r_distortion"),
        fog: cvar_on(shell, "r_fog"),
        normal_maps: cvar_on(shell, "r_vc_normalMaps"),
        film: cvar_on(shell, "r_vc_film"),
    }
}

/// A switch cvar, on unless set to 0 (on when unregistered: the CoD4
/// Options dvars exist only on a CoD4 install).
fn cvar_on(shell: &console::shell::Shell, name: &str) -> bool {
    shell
        .cvar(name)
        .is_none_or(|v| vcod_common::text::cvar_float(v) != 0.0)
}

/// `--window`'s `WxH`.
fn parse_window_size(s: &str) -> Result<(u32, u32), String> {
    video::parse_size(s)
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or_else(|| format!("{s:?} is not WxH"))
}

/// The video mode `--window` (`window`) or else the cvars ask for
/// ([`video::video_mode`]).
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

/// The video mode the cvars ask for ([`video::video_mode`]).
fn video_mode(shell: &console::shell::Shell) -> video::VideoMode {
    let int = |name| shell.cvar_f32(name) as i32;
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

/// CoD2's `r_mode` and `r_displayRefresh` as enum dvars over the primary
/// display's modes ([`video::cod2_mode_lists`]), what the graphics menu's
/// `dvarEnumList` items step through.
fn set_cod2_mode_lists(
    shell: &mut console::shell::Shell,
    monitor: Option<winit::monitor::MonitorHandle>,
) {
    let modes: Vec<_> = monitor
        .map(|m| {
            m.video_modes()
                .map(|v| video::MonitorMode {
                    size: v.size().into(),
                    refresh_mhz: v.refresh_rate_millihertz(),
                    bit_depth: v.bit_depth(),
                })
                .collect()
        })
        .unwrap_or_default();
    let (sizes, rates) = video::cod2_mode_lists(&modes);
    log::debug!(
        "cod2: {} video modes, {} refresh rates",
        sizes.len(),
        rates.len()
    );
    shell.set_enum_domain("r_mode", sizes);
    if shell.cvar("r_displayRefresh").is_none() {
        shell.execute(&format!(
            "seta r_displayRefresh \"{}\"",
            rates.first().map_or("", |r| r)
        ));
    }
    shell.set_enum_domain("r_displayRefresh", rates);
}

/// Puts `window` in `mode`: windowed at its size, borderless over the
/// monitor it is on, or that monitor switched to its mode closest to the
/// size (the monitor's own size when `r_mode` names none). Wayland has no
/// exclusive fullscreen, so there it is borderless.
fn apply_video_mode(window: &Window, mode: video::VideoMode) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Fullscreen;
    let monitor = window
        .current_monitor()
        .or_else(|| window.primary_monitor());
    let wayland = window
        .window_handle()
        .is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Wayland(_)));
    let exclusive = || {
        let monitor = monitor.as_ref()?;
        let want = mode.size.unwrap_or_else(|| monitor.size().into());
        let modes: Vec<_> = monitor.video_modes().collect();
        let infos: Vec<_> = modes
            .iter()
            .map(|m| video::MonitorMode {
                size: m.size().into(),
                refresh_mhz: m.refresh_rate_millihertz(),
                bit_depth: m.bit_depth(),
            })
            .collect();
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
            window.set_fullscreen(None);
            if let Some((w, h)) = mode.size {
                let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(w, h));
            }
        }
        video::Fullscreen::Exclusive if !wayland => {
            let full = exclusive().unwrap_or(Fullscreen::Borderless(monitor));
            window.set_fullscreen(Some(full));
        }
        video::Fullscreen::Borderless | video::Fullscreen::Exclusive => {
            window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
        }
    }
}

/// One key on an open chat field: `None` while it stays open, `Some(None)`
/// when Escape (or Enter on an empty line) closes it, `Some(Some(line))`
/// when Enter sends `line`. The field is 256 bytes and a quote would end
/// the argument, so neither gets in.
fn chat_field_key(
    field: &mut hud::ChatField,
    code: KeyCode,
    text: Option<&str>,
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
                if (' '..='~').contains(&c) && c != '"' && field.text.len() < 255 {
                    field.text.push(c);
                }
            }
        }
    }
    None
}

/// A config file's text, decoded lossily as `exec` decodes: `None` when
/// there is none, or with a warning when it exists but cannot be read.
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

/// A CoD2 profile's config into `shell`: vcod's when the file is there, else
/// what the retail one holds over what is set now, written at once. A file
/// that fails to read is never overwritten.
fn load_profile_config(
    shell: &mut console::shell::Shell,
    fs: &Pk3Fs,
    config: &mut config_file::ConfigFile,
) {
    let write = match config.read() {
        Some(text) => {
            let dir = config.path().parent();
            let mut read = |file: &str| exec_text(fs, dir, file, console::shell::Origin::Config);
            let _ = shell.exec_config(&text, &mut read);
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
    game_dir: &std::path::Path,
    fs_game: &Option<String>,
    mod_dir: &str,
    shell: &console::shell::Shell,
) -> Vec<std::path::PathBuf> {
    let base = config_path
        .parent()
        .map_or_else(|| game_dir.to_path_buf(), std::path::Path::to_path_buf);
    let fs_game_cvar = net::download::mod_dir(shell.cvar("fs_game").unwrap_or(""), mod_dir);
    let mut dirs: Vec<_> = fs_game
        .iter()
        .chain(&fs_game_cvar)
        .map(|g| resolve_ci(game_dir, g.as_ref()))
        .chain([base])
        .map(|d| d.join("demos"))
        .collect();
    dirs.dedup();
    dirs
}

/// `exec`'s file: the search path's, else the one under `config_dir`
/// (vcod's own fallback), which a rooted, `..` or drive name never reaches.
/// `.cfg` is added when the name has no extension, as `Cmd_Exec_f` does. The
/// player's own lines read any name; a menu's or a server's only a `.cfg`,
/// since any other file under `main/` (`codkey`) is not console text.
fn exec_text(
    fs: &Pk3Fs,
    config_dir: Option<&std::path::Path>,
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
    fs.read(&file)
        .or_else(|| std::fs::read(vcod_common::game_dir::confined(config_dir?, &file)?).ok())
}

/// `record [name]` on `net` (CoDMP.exe 0x40e540): the file in `dir`, its
/// refusals and progress printed as retail prints them.
fn start_record<T: net::Transport>(
    net: &mut net::NetClient<T>,
    dir: &std::path::Path,
    name: Option<&str>,
) {
    // Refused before the file is made, as retail checks first.
    if net.is_recording() {
        console::log::print("Already recording.");
        return;
    }
    let Some((path, name)) = play::demos::record_path(dir, name, net.protocol()) else {
        console::log::print("ERROR: couldn't open.");
        return;
    };
    let file = match std::fs::create_dir_all(dir).and_then(|_| std::fs::File::create(&path)) {
        Ok(f) => f,
        Err(e) => {
            console::log::print(&format!("ERROR: couldn't open {}: {e}", path.display()));
            return;
        }
    };
    match net.start_recording(Box::new(std::io::BufWriter::new(file)), &name) {
        Ok(()) => console::log::print(&format!("recording to {}.", path.display())),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            console::log::print(&format!("{e}"));
        }
    }
}

/// A client joining `net` through the stock menus, answering them with
/// `team` and `weapon` when given.
fn online_mode(
    net: net::NetClient<net::UdpTransport>,
    team: Option<String>,
    weapon: Option<String>,
) -> Mode {
    Mode::Online {
        net: Box::new(net),
        cam: FlyCamera::new(Vec3::ZERO, 0.0),
        input: Box::default(),
        clock: play::cmds::CmdClock::default(),
        ring: play::cmds::CmdRing::default(),
        predictor: Box::default(),
        view: Box::default(),
        phase: Phase::Connecting,
        join: Box::new(play::join::Join::new(team, weapon)),
    }
}

/// The camera's (yaw, pitch, roll) in radians for our own playerstate: the
/// raw cmd angles plus `delta_angles`, which is the view the server builds
/// (docs/protocol-1.1.md, "View angles"). Wire pitch is down-positive, the
/// camera's up-positive; roll keeps the wire's sign (positive tilts the head
/// right). Pitch is drawn clamped at retail's limit; the cmd still carries
/// the raw angle.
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

/// Retail's view pitch clamp, 87.9 degrees in short units
/// (docs/research/cod11-gsc-object-model.md, the defender fixture's
/// `viewangles[0]`).
const PITCH_CLAMP_SHORT: i16 = 16000;

/// UO's in a vehicle seat (coduo-vehicles.md 3).
const SEAT_PITCH_CLAMP: i16 = 12000;

/// Reads every effect the level can play off its events, with their
/// sprite images and mark materials, and uploads the models it registers,
/// at the map load: not in the frame that first plays or draws one
/// (cod11-client-soak.md).
fn prewarm_level(
    fx: &mut fx::sim::FxSystem,
    r: &mut renderer::Renderer,
    fs: &Pk3Fs,
    net: &net::NetClient<net::UdpTransport>,
    live: &mut LivePhase,
) {
    let t0 = Instant::now();
    let mut laps = vcod_common::laps::Laps::new("cod1 level prewarm");
    let p = net.protocol();
    let models = live.scene.prewarm(r, fs, net.configstrings(), p);
    laps.lap("models");
    let paths = fx::registry::level_effects(net.configstrings(), &p.cs, &live.weapons, p.is_uo());
    let (mut marks, mut sprites, fx_models) = fx.preload_cod1(fs, paths.iter().map(String::as_str));
    laps.lap("effects");
    for m in &fx_models {
        live.scene.fx_model(r, fs, m);
    }
    laps.lap("effect models");
    sprites.insert(fx::sim::TRACER_SHADER.to_string());
    // The blob shadows and the coronas draw through the mark pass.
    marks.insert(blob_shadow::SHADOW_SHADER.to_string());
    marks.insert(corona::SHADER.to_string());
    r.prewarm_marks(fs, marks.iter().map(String::as_str));
    laps.lap("marks");
    r.prewarm_fx(fs, sprites.iter().map(String::as_str));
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

/// Loads every viewmodel rig configstring 8 registers and uploads its
/// models, at the map load and on each CS 8 change; rigs already cached
/// cost a lookup.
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

/// Synthetic muzzle for playerState-ring fire events (`entity_num ==
/// u32::MAX` in `net::events`): the ridden body is `skip_num`, never drawn,
/// so it has no real muzzle. 20 forward, 4 right, 3 down of the camera,
/// aimed down the view forward. Same shape as `BuiltScene::muzzles` entries.
fn view_muzzle(cam_pos: Vec3, forward: Vec3, right: Vec3, up: Vec3) -> (Vec3, Vec3) {
    (cam_pos + forward * 20.0 + right * 4.0 - up * 3.0, forward)
}

/// The load of `map`: the paks its gamestate references and the client lacks,
/// and what the player reads when no pak holds the map.
fn map_loader(
    net: &net::NetClient<net::UdpTransport>,
    map: &str,
    game_dir: &std::path::Path,
    dirs: &[&str],
    allow_download: bool,
    vanilla: bool,
) -> loading::MapLoader {
    // A demo sets no pak list (`CL_SystemInfoChanged` returns first while
    // one plays, CoDMP.exe 0x415eb0), so nothing is fetched, and a map
    // missing here fails as `CM_LoadMap` does (0x419c90).
    let systeminfo = net.configstring(1).to_string();
    if net.is_demo() {
        return loading::MapLoader::without_downloads(map.to_string(), couldnt_load(map))
            .for_systeminfo(systeminfo);
    }
    // The pak candidates in search order; `MapLoader` caps them.
    let exists = |rel: &std::path::Path| resolve_ci(game_dir, rel).exists();
    // The base dir's own base under it (`main/` under `uo/`), then the rest.
    let dir_paths: Vec<std::path::PathBuf> = dirs
        .iter()
        .enumerate()
        .flat_map(|(i, d)| match i {
            0 => vcod_common::pk3::base_dirs(&resolve_ci(game_dir, d.as_ref())),
            _ => vec![resolve_ci(game_dir, d.as_ref())],
        })
        .collect();
    let mut paks =
        vcod_common::pk3::search_paks(&dir_paths.iter().map(|p| p.as_path()).collect::<Vec<_>>());
    if vanilla {
        let install = net::protocol::install_protocol_of(&paks);
        paks.retain(|p| vcod_common::pk3::is_vanilla_pak(p, &install.transport));
    }
    let local: Vec<i32> = paks.iter().map(|p| p.checksum).collect();
    let have = |c: i32| local.contains(&c);
    let proto = net.protocol();
    // Retail fetches no stock pak; say which ones this install lacks, as a
    // 1.1 install on a 1.5 server does (cod15-protocol-diff.md, "Paks").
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
            .map(|(name, rel)| (format!("{name}.pk3"), resolve_ci(game_dir, &rel)))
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

/// [`App::restart_ui`]'s front end: `ui_menuFiles` back to its default,
/// a fresh UI off `fs`, the server lists of `ui` carried over.
fn restart_ui(
    ui: &mut frontend::Ui,
    shell: &mut console::shell::Shell,
    fs: &Pk3Fs,
    game_dir: &std::path::Path,
    mod_dir: &str,
) {
    shell.execute("set ui_menuFiles ui_mp/menus.txt");
    let browser = std::mem::take(&mut ui.browser);
    *ui = new_ui(
        fs,
        game_dir,
        mod_dir,
        shell.cvar("cl_language").unwrap_or(""),
    );
    ui.set_browser(browser);
}

/// The front end off `fs`, with the favourites file and the Mods menu's
/// directory listing under `game_dir`.
fn new_ui(fs: &Pk3Fs, game_dir: &std::path::Path, mod_dir: &str, language: &str) -> frontend::Ui {
    use vcod_common::net::server_cache::Layout;
    // Each game's own cache file and shape (cod11-front-end.md 8).
    let layout = match fs.game() {
        vcod_common::game::Game::Cod2 => Layout::Cod2,
        _ => match vcod_common::net::protocol::install_protocol(fs)
            .transport
            .version
        {
            6 => Layout::Cod15,
            22 => Layout::Uo,
            _ => Layout::Cod11,
        },
    };
    let mut ui = frontend::Ui::new(fs, language)
        .with_server_cache(game_dir.join(layout.file_name()), layout);
    if fs.game() == vcod_common::game::Game::Cod2 {
        ui.set_profiles_dir(game_dir.join(mod_dir).join("players"));
    }
    // `--vanilla` loads no mod, so the Mods menu lists none.
    if fs.vanilla() {
        ui
    } else {
        ui.with_mod_root(game_dir.to_path_buf(), mod_dir.to_string())
    }
}

/// The search path's directories: `<game_dir>/<mod_dir>`, then the
/// connection's `fs_game` directory over it.
fn search_dirs(
    game_dir: &std::path::Path,
    mod_dir: &str,
    fs_game: &Option<String>,
) -> (std::path::PathBuf, Option<std::path::PathBuf>) {
    (
        resolve_ci(game_dir, mod_dir.as_ref()),
        fs_game.as_ref().map(|g| resolve_ci(game_dir, g.as_ref())),
    )
}

/// The directories a download may land in, the same two.
fn download_dirs<'a>(mod_dir: &'a str, fs_game: &'a Option<String>) -> Vec<&'a str> {
    std::iter::once(mod_dir).chain(fs_game.as_deref()).collect()
}

/// `cl_allowDownload`, which a server's systeminfo sets like any other key
/// (`system_info_changed`).
fn allow_download(shell: &console::shell::Shell) -> bool {
    shell.cvar_f32("cl_allowDownload") != 0.0
}

/// Reopens the pk3 search path after a download. Everything read off the old
/// one is read again or dropped to reload lazily, since a new pak may carry
/// files the old ones lacked or replace one under the same name. The GPU
/// half is `Renderer::reopen`, the viewmodel rig `OnlineView::reopen`.
#[expect(clippy::too_many_arguments)]
fn reopen_fs(
    base: &std::path::Path,
    game: Option<&std::path::Path>,
    pure: Option<&[i32]>,
    fs: &mut Pk3Fs,
    shell: &console::shell::Shell,
    localized: &mut vcod_common::localize::Localized,
    hud: &mut Option<hud::Hud>,
    audio: &mut audio::AudioSystem,
    fx: &mut fx::sim::FxSystem,
    quick_chat: &mut quick_chat::QuickChat,
) -> Result<()> {
    let cod2 = fs.game() == vcod_common::game::Game::Cod2;
    let new = match cod2 {
        true => Pk3Fs::open_iwd(base, game)?,
        false => Pk3Fs::open_search(base, game, pure, fs.vanilla())?,
    };
    new.keep_fake_checksum(fs);
    *fs = new;
    *localized = load_strings(fs, shell);
    match hud {
        Some(h) => {
            if let Err(e) = h.reopen(fs) {
                log::warn!("hud: {e}, keeping the fonts already loaded");
            }
        }
        None if !cod2 => *hud = hud::Hud::new(fs).ok(),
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

/// `maps/mp/<map>.bsp` off the search path, parsed ([`MapWorld`]'s asset
/// kind): what `CM_LoadMap` (CoDMP.exe 0x419c90) and `R_LoadWorldMap` read.
fn read_map(fs: &dyn AssetSource, map: &str) -> Result<MapWorld> {
    mapworld::find(fs, map).with_context(|| format!("cannot load map '{map}'"))
}

/// `CM_LoadMap`'s drop on a bad `misc_model` (CoDMP.exe 0x41f780,
/// xmodel-v14-format.md 5.3.2.3): the engine's text, `\x15` marking it
/// literal for `Com_Error`'s localization.
fn static_model_drop(entities: &str, uo: bool) -> Result<()> {
    match props::static_model_error(entities, uo) {
        Some(e) => bail!("\u{15}{e}"),
        None => Ok(()),
    }
}

/// The serverinfo's map, its collision map and its props off `fs`: the
/// CPU half of [`App::reload_live_map`].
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

/// The CPU half of [`App::restart_cgame`]: a live game's cgame state
/// starts over as `CL_InitCGame` (CoDMP.exe 0x4049c0) loads a fresh cgame
/// (docs/research/cod11-front-end.md section 17, "The cgame restart").
/// False, touching nothing, before the game is live.
#[expect(clippy::too_many_arguments)]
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
    if !matches!(phase, Phase::Live(_)) {
        return false;
    }
    let Phase::Live(live) = std::mem::replace(phase, Phase::Connecting) else {
        unreachable!()
    };
    let weapons = live_weapons(fs, configstrings.get(7).map_or("", String::as_str));
    *phase = Phase::Live(Box::new(live.restart_cgame(weapons)));
    fresh_cgame(view, input, predictor, hud, fx, flame, quick_chat);
    true
}

/// What a freshly loaded cgame starts without, past the live phase: the
/// view, the HUD with its chat ring, the effects, UO's flame pool, the
/// waiting quick chat and the prediction.
/// `CL_InitCGame` (CoDMP.exe 0x4049c0) runs on a `vid_restart` and on every
/// gamestate's `CL_DownloadsComplete` (0x40ffb0), which frees the old
/// cgame first (docs/research/cod11-front-end.md section 17).
fn fresh_cgame(
    view: &mut play::view::OnlineView,
    input: &mut play::input::PlayInput,
    predictor: &mut play::predict::Predictor,
    hud: Option<&mut hud::Hud>,
    fx: &mut fx::sim::FxSystem,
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
    fx.restart_cgame();
    *flame = fx::flame::FlameSystem::default();
    quick_chat.clear();
}

/// What `CG_Init` (cgame 0x30022f90) does with the gamestate besides the
/// live phase: the 140/204 mirror written into the console's cvars
/// (0x30023106) and the shellshocks registered (0x30021a3a), where a file
/// that fails is a `CG_Error` that drops the game. `Err` is its text.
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

/// The HUD between servers. Retail's disconnect (`Com_Error`'s
/// `ERR_DISCONNECT` arm, CoDMP.exe 0x4358a0) shuts the cgame down after
/// `CL_Disconnect`, so the chat ring goes with the game, not at the next
/// map load (docs/research/cod11-front-end.md section 17).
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
) -> Result<Phase> {
    let mut laps = vcod_common::laps::Laps::new(format!("cod1 map {map}"));
    let bsp = read_map(fs, map)?;
    static_model_drop(&bsp.entities, net.protocol().is_uo())?;
    laps.lap("bsp");
    // The ambient rides configstring 3 (docs/research/cod11-sound-system.md,
    // section 9); a fresh gamestate may have changed it.
    audio.set_ambient(fs, net::info_value_for_key(net.configstring(3), "n"));
    *title = format!("{} — {map}", version_tag());
    fatal::playing(|p| p.title.clone_from(title));
    if let Some(window) = window {
        window.set_title(title);
    }
    laps.lap("ambient");
    let placed = props::Placed::load(fs, &bsp.entities);
    let phase = live_phase(fs, &bsp, &placed, net.configstring(7))
        .with_context(|| format!("cannot load map '{map}'"))?;
    laps.lap("collision and weapons");
    r.load_world_placed(&bsp, fs, Some(&placed))?;
    drop(placed);
    laps.lap("renderer");
    laps.finish();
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

/// `size == 0` means no block has named the pak's size yet.
fn loading_text(map: &str, progress: Option<loading::Progress>) -> String {
    match progress {
        None => format!("Loading {map}"),
        Some(p) => {
            let size_kb = if p.size == 0 {
                "?".to_string()
            } else {
                format!("{}", p.size as u64 / 1024)
            };
            format!(
                "Downloading {map}: pak {}/{}  {} / {} KB",
                p.pak,
                p.paks,
                p.received / 1024,
                size_kb
            )
        }
    }
}

fn walk_mode(
    map: &str,
    bsp: &MapWorld,
    fs: &Pk3Fs,
    view_weapon: Option<Box<viewmodel::ViewWeapon>>,
    rigs: viewmodel::RigCache,
) -> Result<Mode> {
    let Some((origin, yaw)) = bsp::find_spawn(&bsp.entities) else {
        bail!("map {map} has no player spawn; run without --walk to fly");
    };
    let world =
        collision::CollisionWorld::try_with_statics(bsp, &props::static_models(fs, &bsp.entities))
            .with_context(|| format!("cannot load map '{map}'"))?;
    if world.brushes.is_empty() && world.tris.is_empty() {
        bail!("no collidable geometry in {map}; run without --walk to fly");
    }

    let mut ps = pmove::PlayerState::spawn(Vec3::from(origin) + Vec3::Z * 2.0, yaw);
    let drop = world.box_trace(
        ps.origin,
        ps.origin - Vec3::Z * 4096.0,
        ps.mins(),
        ps.maxs(),
    );
    if drop.startsolid {
        // CoD spawns anyway; pmove usually pushes out of solid in the first frames.
        log::warn!("spawn point is inside solid geometry, spawning there anyway");
    } else if drop.fraction < 1.0 {
        ps.origin = drop.endpos;
    } else {
        log::warn!("no ground within 4096 units below the spawn point");
    }

    let mut configstrings = vec![String::new(); 8];
    // `entityState.weapon` is 1-based into CS 7; walk mode carries the loadout.
    configstrings[7] = WALK_LOADOUT.join(" ");
    let start_slot = WALK_LOADOUT
        .iter()
        .position(|&w| w == "kar98k_mp")
        .unwrap_or(0);
    let reserve = view_weapon.as_ref().map_or(0, |w| w.def.start_ammo);

    Ok(Mode::Walk {
        world: Box::new(world),
        ps: Box::new(ps),
        input: pmove::PmInput::default(),
        keys: Box::default(),
        view_weapon,
        configstrings,
        weapon_slot: start_slot,
        reserve,
        switch_to: None,
        rigs,
        fire_edge: false,
        fire_held: false,
        reload_edge: false,
        ads_held: false,
        gun_aim: hud::scope::GunAim::default(),
    })
}

struct App {
    title: String,
    world: Option<World>,
    /// The install's game. A CoD4 search path is an iwd one, whose
    /// `Pk3Fs::game` reads CoD2, so a CoD4 check reads this.
    game: vcod_common::game::Game,
    fs: Pk3Fs,
    /// Where downloads land and the pk3 path reopens from.
    game_dir: std::path::PathBuf,
    mod_dir: String,
    /// The `fs_game` the search path was last opened with, layered over
    /// `mod_dir`; the cvar ([`App::fs_game_cvar`]) is what it follows.
    fs_game: Option<String>,
    /// A pure server's `sv_paks`: only paks with these checksums load.
    fs_pure: Option<Vec<i32>>,
    /// `fs_checksumFeed`: the gamestate feed of the last `FS_Restart`.
    fs_feed: i32,
    /// The last server connected to: the connecting screen's text and what
    /// `reconnect` reconnects to.
    connect_addr: Option<String>,
    /// `--team` / `--weapon`, the stock menu answers for every connect.
    team: Option<String>,
    weapon: Option<String>,
    console: console::Console,
    shell: console::shell::Shell,
    config: config_file::ConfigFile,
    /// Whether the mouse was captured when the console opened; closing it
    /// captures it again.
    grab_before_console: bool,
    /// Bound keys whose press reached the binds and that are still down:
    /// what `Key_ClearStates` lets go ([`Self::clear_held_keys`]).
    keys_down: Vec<String>,
    /// The release commands a [`Self::clear_held_keys`] ran, applied at
    /// the next `about_to_wait`.
    key_releases: Vec<console::shell::Effect>,
    mode: Mode,
    viewmodel: Arc<[model::Model]>,
    /// The fly camera's binds (`offline_binds::fly`); walk keeps its own
    /// in `Mode::Walk`.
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
    /// Online frames without a straddling snapshot pair. Cumulative; the
    /// overlay shows the rate.
    interp_misses: u64,
    /// Cumulative events drained, and those with an unrecognized code.
    ev_seen: u64,
    ev_unknown: u64,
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
    /// `r_ignorehwgamma` as of the last window start or `vid_restart`
    /// (retail latches it): textures bake `r_gamma` at each world load and
    /// the frame pass only clamps.
    ignore_hw_gamma: bool,
    /// The texture settings the current renderer was built with.
    textures: texture_settings::TextureSettings,
    /// `r_textureMode` as last seen: a change swaps the renderer's
    /// samplers, or prints `bad filter name` (`GL_TextureMode`, 0x4ea530).
    texture_mode_seen: String,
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
    /// A CoD4 join in flight: the connect screen draws while it runs
    /// (`cod4_loading`), and its session and map take over once loaded.
    cod4_loading: Option<cod4_loading::Loader>,
    /// `--window`'s size, over the cvars' video mode ([`video_mode_or`]).
    window_size: Option<(u32, u32)>,
    /// `--exec`'s lines, run at the end of `resumed`.
    exec: Vec<String>,
    /// `--exec-in-game`'s, run after the first frame that draws a game.
    exec_in_game: Vec<String>,
    /// `--exec-after`'s queue: seconds after the last one ran, the line.
    exec_after: std::collections::VecDeque<(f32, String)>,
    /// When the `--exec-in-game` lines or the last `--exec-after` one ran.
    exec_after_last: Option<std::time::Instant>,
    /// `VCOD_SOAK`'s player (`play::cod1_soak`).
    soak: Option<play::cod1_soak::Soak>,
    /// The menus hold the mouse over a game: the cursor shows and moves
    /// over them and the view does not turn ([`Self::sync_menu_mouse`]).
    menu_mouse: bool,
    /// Whether the OS cursor shows over the window ([`Self::sync_os_cursor`]).
    os_cursor: bool,
    /// The OS pointer is locked to the window and its motion arrives as raw
    /// deltas, for the view or the UI cursor ([`Self::sync_capture`]).
    captured: bool,
    /// The window has the focus (retail's `activeApp`, CoDMP.exe
    /// 0x16bdd98): without it the mouse is let go whatever wants it.
    focused: bool,
    /// The `vcod-server` Start New Server launched; dropping it kills it,
    /// so it goes with the client.
    server_process: Option<frontend::create::ServerProcess>,
    /// `connect` by host name, waiting for the address.
    lookup: Option<frontend::scan::Lookup>,
    /// The CoD4 front end while a CoD4 game is up (`cod4_front`).
    cod4_parked: Option<Box<cod4_front::Cod4Front>>,
    /// `rcon`'s socket while not connected; its `print` replies are polled
    /// each loop.
    rcon: console::rcon::RconSocket,
    /// CoD2's and CoD4's `rcon login` password and `rcon host` address.
    cod4_rcon: console::rcon::Cod4Rcon,
    /// The playing demo's `timedemo` count.
    timedemo: play::demos::TimeDemo,
    /// Nested `exec`s running.
    exec_depth: u8,
    error: Option<anyhow::Error>,
    /// What [`App::tell_player`] has still to show.
    told: std::collections::VecDeque<String>,
    /// The panics that ended a game ([`App::contain_game`]).
    panics: vcod_common::contain::Recent,
    /// The game's session: CoD2's or CoD4's client or CoD4's main menu,
    /// or CoD1's (whose state is
    /// `mode`, `world` and `hud`).
    session: session::Session,
    /// [`Self::leave`] ran.
    left: bool,
    /// The wheel's turn not yet a whole notch.
    wheel: console::keys::WheelNotches,
}

impl App {
    /// The app with no game up, before its window: `run` sets what the
    /// command line starts.
    fn new(
        args: &Args,
        game: vcod_common::game::Game,
        fs: Pk3Fs,
        shell: console::shell::Shell,
        config: config_file::ConfigFile,
        audio: audio::AudioSystem,
    ) -> App {
        use vcod_common::game::Game;
        let console = if game == Game::Cod4 {
            let font = fs.dirs().first().and_then(|d| cod4_hud::console_font(d));
            if font.is_none() {
                log::warn!("console: the zones lack fonts/consoleFont, drawing no text");
            }
            console::Console::with_font(font)
        } else {
            console::Console::new(&fs)
        };
        let language = shell.cvar("cl_language").unwrap_or("").to_string();
        // Retail keeps the favourites beside CoDMP.exe; vcod shares the file.
        let ui = match game {
            Game::Cod4 => frontend::Ui::without_menus(&fs),
            _ => new_ui(&fs, &args.game_dir, &args.mod_dir, &language),
        };
        let localized = vcod_common::localize::Localized::load(&fs, "english");
        App {
            title: version_tag(),
            world: None,
            game,
            fs,
            game_dir: args.game_dir.clone(),
            mod_dir: args.mod_dir.clone(),
            fs_game: None,
            fs_pure: None,
            fs_feed: 0,
            connect_addr: args.connect.clone(),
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
            interp_misses: 0,
            ev_seen: 0,
            ev_unknown: 0,
            foreign_events: HashSet::new(),
            build_ms: 0.0,
            render_ms: 0.0,
            fx_ms: 0.0,
            look_zoom: (1.0, false),
            modifiers: Default::default(),
            mouse: Default::default(),
            ignore_hw_gamma: false,
            textures: texture_settings::TextureSettings::default(),
            texture_mode_seen: String::new(),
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
            exec: args.exec.clone(),
            exec_in_game: args.exec_in_game.clone(),
            exec_after: exec_after_queue(&args.exec_after),
            exec_after_last: None,
            soak: play::cod1_soak::Soak::from_env(),
            menu_mouse: false,
            os_cursor: true,
            captured: false,
            focused: true,
            server_process: None,
            lookup: None,
            cod4_parked: None,
            rcon: Default::default(),
            cod4_rcon: Default::default(),
            timedemo: Default::default(),
            exec_depth: 0,
            error: None,
            told: Default::default(),
            panics: Default::default(),
            session: session::Session::Cod1,
            left: false,
            wheel: console::keys::WheelNotches::default(),
        }
    }

    /// The quit, once: what is unsaved is written and every server hears of
    /// it. Retail's goes through `CL_Disconnect`: without the `disconnect`
    /// the server holds the slot, and anything it owns, until `sv_timeout`.
    fn leave(&mut self) {
        if std::mem::replace(&mut self.left, true) {
            return;
        }
        self.config.flush(&self.shell);
        if let Some(why) = self.config.take_failure() {
            console::log::print(&why);
        }
        frame_prof::flush();
        if let Some(soak) = &mut self.soak {
            soak.flush();
        }
        if let Mode::Online { net, .. } = &mut self.mode {
            net.disconnect();
        }
        if let Some(l) = self.cod4_loading.take() {
            l.leave();
        }
        self.session.shutdown();
        // Its drop has a launched server say `quit` to its players.
        self.server_process = None;
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, err: anyhow::Error) {
        self.error = Some(err);
        event_loop.exit();
    }

    /// `CL_AdjustAngles` (CoDMP.exe 0x40ade0) online, then `CL_MouseMove`
    /// (0x40b240) once a frame: the motion since the last frame, or with
    /// `m_filter` its mean with the last frame's, turns the view or,
    /// online, moves the cmd (`MouseLook::moves`).
    fn mouse_frame(&mut self) {
        let filter = self.shell.cvar_f32("m_filter") as i32 != 0;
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
        if let Mode::Online { input, .. } = &mut self.mode {
            let speeds = play::input::AngleSpeeds {
                yaw: self.shell.cvar_f32("cl_yawspeed"),
                pitch: self.shell.cvar_f32("cl_pitchspeed"),
                anglespeedkey: self.shell.cvar_f32("cl_anglespeedkey"),
            };
            input.adjust_angles(frame_ms, speeds);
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
            freelook: self.shell.cvar_f32("cl_freelook") as i32 != 0,
            accel: self.shell.cvar_f32("cl_mouseAccel"),
            frame_ms,
        };
        match &mut self.mode {
            Mode::Idle => {}
            Mode::Fly(cam) => cam.look(look.degrees(dx, dy, self.look_zoom.0, false)),
            // The session's zoom and shellshock scale the turn.
            Mode::Cod2(cam) => {
                cam.look(
                    self.session
                        .turn(look.degrees(dx, dy, self.look_zoom.0, false)),
                )
            }
            Mode::Online { join, .. } if join.stray_catcher() => {}
            Mode::Online { input, .. } => {
                let (zoom, mounted) = self.look_zoom;
                let (mlook, strafe) = input.mlook_strafe();
                input.mouse_move(look.moves(dx, dy, zoom, mounted, mlook, strafe));
            }
            Mode::Walk { ps, .. } => {
                // the same turn and pitch clamp as FlyCamera::look
                let [pitch, yaw] = look.degrees(dx, dy, 1.0, false);
                ps.yaw += yaw.to_radians();
                ps.pitch =
                    (ps.pitch - pitch.to_radians()).clamp(camera::PITCH_MIN, camera::PITCH_MAX);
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
        if grabbed && self.focused && !self.captured {
            self.grabbed = false;
        }
    }

    /// Captures the OS pointer while the view or the menus take the mouse,
    /// as retail's `IN_Frame` (CoDMP.exe 0x461a80) keeps it captured unless
    /// the console is down in a window or the window lost the focus; a
    /// menu's cursor then moves by the raw deltas, never by the OS pointer
    /// (docs/research/cod11-front-end.md section 13).
    fn sync_capture(&mut self) {
        let fullscreen = self
            .window
            .as_ref()
            .is_some_and(|w| w.fullscreen().is_some());
        let menus = (self.ui.active() || self.session.cod4_front_active())
            && !self.bypass_mouse()
            && (!self.console.open || fullscreen);
        let want = self.focused && (self.grabbed || menus);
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

    /// The OS cursor shows only while the pointer is free, as
    /// `IN_DeactivateMouse` (CoDMP.exe 0x4616b0) shows it; a menu draws the
    /// UI's own cursor either way (`UI_Refresh`).
    fn sync_os_cursor(&mut self) {
        let show = !self.captured;
        if show != self.os_cursor
            && let Some(window) = &self.window
        {
            window.set_cursor_visible(show);
            self.os_cursor = show;
        }
    }

    /// The press `mp_QuickMessage`'s stray UI catcher swallows; held keys
    /// let go as `_UI_KeyEvent`'s `trap_Key_ClearStates` (0x4000d768) has
    /// them.
    fn eat_stray_key(&mut self) -> bool {
        let Mode::Online { join, .. } = &mut self.mode else {
            return false;
        };
        if !join.take_stray_key() {
            return false;
        }
        self.clear_held_keys();
        true
    }

    /// On grab release or focus loss, so no held key stays latched. Prone
    /// and the `--connect` stance stay, neither is a held key. The scoreboard drops, Tab is held too.
    fn clear_held_keys(&mut self) {
        match &mut self.mode {
            Mode::Idle => {}
            Mode::Fly(_) => self.input.release_all(),
            Mode::Cod2(_) => {
                self.input.release_all();
                self.session.release_keys();
            }
            Mode::Online { input, .. } => input.release_all(),
            Mode::Walk {
                keys,
                fire_edge,
                reload_edge,
                ..
            } => {
                keys.release_all();
                *fire_edge = false;
                *reload_edge = false;
            }
        }
        if let Some(hud) = &mut self.hud {
            hud.scoreboard.hide();
        }
        self.session.hide_scoreboard();
        // `Key_ClearStates` (CoDMP.exe 0x40e260): each held key's release
        // goes through `CL_KeyEvent` in key number order, so a `+` bind's
        // `-` half runs.
        let mut down = std::mem::take(&mut self.keys_down);
        down.sort_by_key(|k| console::keys::number(k));
        for key in down {
            let effects = self.shell.key_event(&key, false);
            self.key_releases.extend(effects);
        }
    }

    /// The chat field's keys while it is open, online only. Enter sends
    /// `say "<line>"` the way the console's field does (CoDMP.exe 0x40d40b);
    /// Escape drops the line. False when the key is not the field's.
    fn chat_key(&mut self, code: KeyCode, text: Option<&str>) -> bool {
        if let Some(taken) = self.session.chat_key(code, text) {
            return taken;
        }
        let Mode::Online { net, .. } = &mut self.mode else {
            return false;
        };
        let Some(hud) = &mut self.hud else {
            return false;
        };
        let Some(field) = &mut hud.chat_field else {
            return false;
        };
        if let Some(line) = chat_field_key(field, code, text) {
            if let Some(cmd) = line.and_then(|l| play::cod2::chat_command(field.team, &l)) {
                net.send_reliable(&cmd);
            }
            hud.chat_field = None;
        }
        true
    }

    /// Keys, mouse buttons and the wheel go through the binds: online, in
    /// a CoD2 or CoD4 session (`Mode::Cod2`, `play::cod2_input`) and in
    /// the offline modes (`offline_binds`).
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

    /// Whether the front end takes the mouse and keys: with no game up, or
    /// as the in-game main menu.
    fn menu_active(&self) -> bool {
        !self.console.open && self.ui.active()
    }

    /// `_UI_Init` again: a fresh front end off the search path, with
    /// `ui_menuFiles` set back to its default first (0x4000d324). The
    /// server lists carry over, as retail's survive in `servercache.dat`.
    /// In a live game the cgame starts again too; an error is its drop
    /// ([`load_script_menus`]).
    fn restart_ui(&mut self) -> Result<(), String> {
        restart_ui(
            &mut self.ui,
            &mut self.shell,
            &self.fs,
            &self.game_dir,
            &self.mod_dir,
        );
        // The cgame starts again with the UI and loads its menus back.
        if let Mode::Online {
            net,
            phase: Phase::Live(_),
            ..
        } = &self.mode
        {
            return load_script_menus(
                &mut self.ui,
                &self.fs,
                &self.shell,
                net.configstrings(),
                &net.protocol().cs,
            );
        }
        Ok(())
    }

    /// `vid_restart`'s UI half: `CL_Vid_Restart_f` (CoDMP.exe 0x40fbe0)
    /// always shuts the UI down and starts it again, so the UI and the
    /// script menus load again (under a latched `cl_language`'s directory)
    /// and come back closed, the main menu aside with no game up.
    fn vid_restart_ui(&mut self) {
        if let Err(e) = self.restart_ui() {
            self.disconnect(Some(e));
            return;
        }
        match &mut self.mode {
            // CoD2's UI comes back closed too (cod2-sound.md section 9).
            Mode::Online { .. } | Mode::Cod2(_) => self.after_menu(),
            Mode::Idle => self.enter_menu(None),
            Mode::Fly(_) | Mode::Walk { .. } => {}
        }
    }

    /// The main menu, or the error popup over it when `error` says why the
    /// game ended. The map set is the `menu` one too while no game is up.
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
                        && let Mode::Online { net, .. } = &mut self.mode
                    {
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
                UiEffect::StartServer(req) => self.start_server(&req),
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

    /// Start New Server: runs `vcod-server` beside this executable with the
    /// menu's settings, its output in `vcod-server.log` beside the config.
    /// Dedicated No joins it once it answers (`poll_server`); LAN and
    /// Internet leave the client in the front end. A server started
    /// earlier goes first; one still starting is the one the click meant.
    fn start_server(&mut self, req: &frontend::create::StartServer) {
        use frontend::create;
        if self.server_starting() {
            return;
        }
        if matches!(self.mode, Mode::Online { .. }) {
            self.disconnect(None);
        }
        self.stop_server();
        let player_mod = self.fs_game_cvar();
        let shell = &self.shell;
        let launched = (|| {
            let exe = create::server_exe()?;
            let port = create::free_port(28960).context("no free UDP port from 28960")?;
            let value = |n: &str| shell.cvar(n).map(str::to_string);
            let dirs = (
                self.game_dir.as_path(),
                self.mod_dir.as_str(),
                player_mod.as_deref(),
                self.fs.vanilla(),
            );
            let args = create::server_args(req, port, dirs, &value);
            let log = self.config.path().with_file_name("vcod-server.log");
            log::info!("starting {} {}", exe.display(), args.join(" "));
            create::ServerProcess::spawn(&exe, &args, &req.map, port, log, req.dedicated == 0)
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

    /// Ends the server Start New Server launched while the client goes on.
    pub(crate) fn stop_server(&mut self) {
        if let Some(server) = self.server_process.take() {
            server.stop();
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

    /// Once a loop: Dedicated No's server is joined once it answers
    /// `getinfo`; a dedicated one's start, and the end of either before
    /// that, is told.
    fn poll_server(&mut self) {
        use frontend::create::JoinStep;
        let Some(server) = self.server_process.as_mut() else {
            return;
        };
        let (port, log) = (server.port, server.log.display().to_string());
        match server.poll(Instant::now()) {
            JoinStep::Wait => {}
            JoinStep::Up if server.joined => self.connect(format!("127.0.0.1:{port}")),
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

    /// The line over the menu or the game while a name is looked up or a
    /// server starts, which Esc ends ([`Self::cancel_wait`]).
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

    /// Opening the console lets go of the game's keys and the mouse, as
    /// retail's key catcher does; closing it captures the mouse again if it
    /// was captured before.
    fn toggle_console(&mut self) {
        self.console.toggle();
        if self.console.open {
            self.grab_before_console = self.grabbed;
            self.set_grab(false);
            self.clear_held_keys();
        } else if self.grab_before_console && !(self.ui.active() && !self.bypass_mouse()) {
            self.set_grab(true);
        }
    }

    /// A line typed into the console.
    fn console_line(&mut self, event_loop: &ActiveEventLoop, line: &str) {
        let in_game = matches!(
            &self.mode,
            Mode::Online { net, .. } if net.state() == net::NetState::Active
        );
        if let Some(cmd) = self.console.run_line(line, in_game) {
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
            let step = (self.shell.cvar_f32("cg_scoreboardScrollStep") as i32).clamp(1, 8);
            if self.session.cod4_scoreboard_key(key, step) {
                return;
            }
        }
        let board = match (&mut self.hud, &self.mode) {
            (Some(hud), Mode::Online { .. }) => Some(&mut hud.scoreboard),
            _ if self.session.live() => self.session.scoreboard_mut(),
            _ => None,
        };
        if let Some(board) = board
            && let Some(down) = board_takes(key, pressed, board.held())
        {
            let step = self.shell.cvar_f32("cg_scoreboardScrollStep") as i32;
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
        let effects = self.shell.key_event(key, pressed);
        self.apply(event_loop, effects);
    }

    /// A `+button` bind's edge offline: the fly camera's keys (a session
    /// that leaves the bind, as a CoD4 capture does, flies by them too), or
    /// walk's.
    fn offline_button(&mut self, action: play::input::Action, down: bool) {
        use play::input::Action;
        match &mut self.mode {
            Mode::Walk {
                keys,
                fire_edge,
                reload_edge,
                ..
            } => {
                let was = keys.key(action, down);
                if down && !was {
                    match action {
                        Action::Attack => *fire_edge = true,
                        Action::Reload => *reload_edge = true,
                        _ => {}
                    }
                }
            }
            _ => {
                self.input.key(action, down);
            }
        }
    }

    /// A one-shot bind offline: the stance and sight ones, and walk's
    /// weapon picks.
    fn offline_impulse(&mut self, action: play::input::Action) {
        match &mut self.mode {
            Mode::Walk {
                keys,
                weapon_slot,
                switch_to,
                ..
            } => {
                if let Some(pick) = offline_binds::impulse(keys, action) {
                    let len = WALK_LOADOUT.len();
                    let from = switch_to.filter(|&s| s < len).unwrap_or(*weapon_slot);
                    *switch_to = Some(pick.index(from, len));
                }
            }
            _ => {
                offline_binds::impulse(&mut self.input, action);
            }
        }
    }

    /// `IN_CenterView` (CoDMP.exe 0x40ab60, Mac 0x1875f0, iw3mp.exe
    /// 0x462d10): the view's pitch goes to 0.
    fn center_view(&mut self) {
        match &mut self.mode {
            Mode::Online { input, net, .. } => {
                let delta = net
                    .snapshots()
                    .newest()
                    .map_or(0, |s| s.ps.get(net.protocol(), PsField::DeltaAngles0));
                input.center_view(delta);
            }
            Mode::Cod2(cam) => cam.pitch = 0.0,
            Mode::Idle | Mode::Fly(_) | Mode::Walk { .. } => {}
        }
    }

    /// Carries out what the console's commands asked for.
    fn apply(&mut self, event_loop: &ActiveEventLoop, effects: Vec<console::shell::Effect>) {
        use console::shell::Effect;
        let mut queue = std::collections::VecDeque::from(effects);
        while let Some(effect) = queue.pop_front() {
            // A CoD2 session takes the gameplay binds (play::cod2_input).
            if self.session.apply(&effect, &self.shell, self.start) {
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
                    match (&mut self.mode, self.session.record(&dir, name.as_deref())) {
                        (_, Some(reply)) => console::log::print(&reply),
                        (Mode::Online { net, .. }, _) => start_record(net, &dir, name.as_deref()),
                        _ => console::log::print("You must be in a level to record."),
                    }
                }
                Effect::StopRecord => match (&mut self.mode, self.session.stop_record()) {
                    (_, Some(reply)) => console::log::print(&reply),
                    (Mode::Online { net, .. }, _) if net.is_recording() => {
                        match net.stop_recording() {
                            Ok(_) => console::log::print("Stopped demo."),
                            Err(e) => console::log::print(&format!("ERROR: {e}")),
                        }
                    }
                    _ => console::log::print("Not recording a demo."),
                },
                Effect::Demo { name, timedemo } => {
                    if self.game == vcod_common::game::Game::Cod4 {
                        self.play_cod4_demo(&name, timedemo);
                    } else if self.fs.game() == vcod_common::game::Game::Cod2 {
                        self.play_cod2_demo(&name, timedemo);
                    } else {
                        self.play_demo(&name);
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
                    } else {
                        console::log::print("Not connected to a server.");
                    }
                }
                Effect::Quit => event_loop.exit(),
                Effect::ShellShock(args) => match &mut self.mode {
                    Mode::Online { view, .. } => view.shock_command = Some(args),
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
                    Mode::Online { net, .. } if net.state() != net::NetState::Disconnected => {
                        net.send_reliable(&line)
                    }
                    _ => console::log::print("Not connected to a server."),
                },
                // `CL_ForwardCommandToServer`: a key-up command goes nowhere,
                // a `+` one or one with no server is unknown.
                Effect::Unknown { word, line } => match &mut self.mode {
                    _ if word.starts_with('-') => {}
                    Mode::Online { net, .. }
                        if net.state() != net::NetState::Disconnected && !word.starts_with('+') =>
                    {
                        net.send_reliable(&line)
                    }
                    _ => console::log::print(&format!("Unknown command \"{word}\"")),
                },
                Effect::Button(action, down) if !matches!(self.mode, Mode::Online { .. }) => {
                    self.offline_button(action, down)
                }
                Effect::Impulse(action) if !matches!(self.mode, Mode::Online { .. }) => {
                    self.offline_impulse(action)
                }
                Effect::Button(action, down) => {
                    let freelook = self.shell.cvar_f32("cl_freelook") as i32 != 0;
                    if let Mode::Online { input, .. } = &mut self.mode {
                        input.key(action, down);
                        if action == play::input::Action::MLook && !down && !freelook {
                            self.center_view();
                        }
                    }
                }
                Effect::CenterView => self.center_view(),
                Effect::Impulse(action) => {
                    if let Mode::Online { input, net, .. } = &mut self.mode {
                        // A held board takes both first (cgame 0x30038040).
                        if let (
                            play::input::Action::NextWeapon | play::input::Action::PrevWeapon,
                            Some(hud),
                        ) = (action, &mut self.hud)
                        {
                            let step = self.shell.cvar_f32("cg_scoreboardScrollStep") as i32;
                            if hud
                                .scoreboard
                                .take_cycle(action == play::input::Action::NextWeapon, step)
                            {
                                continue;
                            }
                        }
                        // In a UO seat `weapnext` and `weapprev` ask for the
                        // next or previous seat (uo cgame 0x300474c0,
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
                        let delay = self.shell.cvar_f32("cg_weaponCycleDelay") as i32;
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
                    if let Mode::Online { input, net, .. } = &mut self.mode {
                        let names = net.configstrings().get(7).map_or("", String::as_str);
                        let index = |name: &str| {
                            names
                                .split(' ')
                                .position(|n| n.eq_ignore_ascii_case(name))
                                .and_then(|i| u8::try_from(i + 1).ok())
                        };
                        if input.weapon_command(&arg, index)
                            && let Some(hud) = &mut self.hud
                        {
                            hud.weapon_selected();
                        }
                    }
                }
                // The server never pushes scores: send `score` on the down
                // edge unless one went out in the last 2 s, and every 2 s
                // while the board is up (see the redraw tick;
                // docs/research/cod11-hud-protocol.md, sections 3.1 and 4).
                Effect::Scores(down) => {
                    if let (Mode::Online { net, .. }, Some(hud)) = (&mut self.mode, &mut self.hud) {
                        let now = (Instant::now() - self.start).as_secs_f64();
                        if !down {
                            hud.scoreboard.release(now);
                        } else if hud.scoreboard.press(now) {
                            net.send_reliable("score");
                        }
                    }
                }
                Effect::MessageMode { team } => {
                    if let (Mode::Online { input, .. }, Some(hud)) = (&mut self.mode, &mut self.hud)
                    {
                        input.release_all();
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
                    if let Mode::Online { net, .. } = &mut self.mode {
                        net.set_userinfo(self.shell.userinfo());
                    }
                    self.session.set_userinfo(&self.shell.userinfo());
                }
                Effect::SaveConfig => self.config.mark(),
                Effect::Exec { file, origin } => self.exec_file(event_loop, &file, origin),
                // after the exec'd file, ahead of what was queued behind it
                Effect::Then { rest, origin } => {
                    for e in self.shell.execute_as(&rest, origin).into_iter().rev() {
                        queue.push_front(e);
                    }
                }
                // CoD2's; a CoD1 client has no such command.
                Effect::OpenScriptMenu { .. } => {}
                // cgame 0x300140e0: only with the client's own view
                // (`pm_flags` 0x40000); CoDMP.exe 0x4034f9 adds `CA_ACTIVE`.
                // The UI closes every menu, then opens `quickmessage` only
                // if its menus still hold it, which `ui_load` drops.
                Effect::QuickMessage => {
                    let mut out = Vec::new();
                    if self
                        .session
                        .quick_message(&mut self.ui, &self.shell, &mut out)
                    {
                        self.ui_pending.extend(out);
                        self.grab_before_console = false;
                        self.sync_menu_mouse();
                    } else if let Mode::Online {
                        net, join, phase, ..
                    } = &mut self.mode
                        && matches!(phase, Phase::Live(_))
                        && net.snapshots().newest().is_some_and(|s| {
                            s.ps.get(net.protocol(), PsField::PmFlags)
                                & vcod_common::net::flags::PMF_OWN_VIEW
                                != 0
                        })
                    {
                        let mut out = Vec::new();
                        if self.ui.open_quick_message(&self.shell, &mut out) {
                            join.quick_message_opened();
                        } else {
                            join.quick_message_missing();
                        }
                        self.ui_pending.extend(out);
                    }
                }
                Effect::UiLoad => {
                    let list = self.shell.cvar("ui_menuFiles").unwrap_or("").to_string();
                    let mut out = Vec::new();
                    let language = self.shell.cvar("cl_language").unwrap_or("").to_string();
                    self.ui
                        .reload(&self.fs, &list, &language, &self.shell, &mut out);
                    self.ui_pending.extend(out);
                }
                Effect::SndRestart => {
                    // `snd_restart` (CoDMP.exe 0x40fdf0): refused under a
                    // listen server, else Miles shut down and started again,
                    // which re-registers the `mss_*` cvars (0x44fe60), then
                    // `vid_restart` (0x40fe0c calls 0x40fbe0).
                    if self.refuse_restart("Listen server cannot sound restart.") {
                        continue;
                    }
                    self.shell.apply_latched_sound();
                    let rate = audio::bank::mixer_rate(self.shell.cvar_f32("mss_khz") as i32);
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

    /// `vid_restart` (`CL_Vid_Restart_f`, CoDMP.exe 0x40fbe0): the sounds,
    /// the latched video cvars, the UI, the window and, in a live game, the
    /// cgame ([`Self::restart_cgame`]). `stop_sounds` is false under
    /// `snd_restart`, whose restored streams stand for the stop.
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
        if !matches!(self.mode, Mode::Online { .. }) {
            self.switch_fs_game(self.fs_game_cvar());
        }
        check_language(&mut self.shell, &self.fs);
        // `cl_language` is latched: a new one takes effect here
        if self.fs.game() == vcod_common::game::Game::Cod1 {
            self.localized = load_strings(&self.fs, &self.shell);
        }
        self.vid_restart_ui();
        self.ignore_hw_gamma = ignore_hw_gamma(&self.shell);
        // Retail's `vid_restart` reloads every image; vcod rebuilds only
        // when what they load through moved: the format, the MSAA, an image
        // setting or the baked table (`r_intensity`, `r_gamma` under
        // `r_ignorehwgamma 1`; cod11-gamma.md 4).
        self.shell.cod4_set_picmip();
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
            apply_video_mode(&w, video_mode_or(self.window_size, &self.shell));
            self.refresh_mode_lists(&w);
        }
        self.restart_cgame();
    }

    /// The mode lists again off the monitor the window is on: before the
    /// first window a Wayland session may name no monitor at all, which
    /// left Video Mode and Refresh Rate empty and greyed in a window.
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

    /// CoD4's `r_applyPicmip` (`R_ApplyPicmip`, iw3mp.exe 0x5f2c80):
    /// `R_SetPicmip` (0x617520), then every material's file-loaded images
    /// at a picmip that moved are reloaded (0x5f2c20), with no UI restart.
    /// vcod reloads by rebuilding the renderer, as a `vid_restart` that
    /// moved an image setting does.
    fn apply_picmip(&mut self, event_loop: &ActiveEventLoop) {
        if self.game != vcod_common::game::Game::Cod4 {
            return;
        }
        self.shell.cod4_set_picmip();
        let textures = self.texture_settings();
        if self.renderer.is_some() && textures != self.textures {
            self.rebuild_renderer(event_loop);
        }
    }

    /// `CL_Vid_Restart_f`'s `S_StopAllSounds(1)` (CoDMP.exe 0x44fa40), with
    /// a game or without one: the main menu's music and its click go too
    /// (docs/research/cod11-front-end.md section 17, "The cgame restart").
    /// The offline viewer has no retail counterpart and keeps its ambient.
    fn vid_restart_stop_sounds(&mut self) {
        if !self.mode.keeps_sounds_on_vid_restart() {
            self.audio.stop_all();
        }
    }

    /// A renderer for `window` with the current world, submodels and
    /// viewmodel loaded into it. A CoD2 session is read on its own thread
    /// meanwhile: the world's materials take long on a software adapter.
    fn build_renderer(&mut self, window: Arc<Window>) -> Result<Renderer> {
        self.session.park();
        let r = self.build_renderer_now(window);
        self.session.finish_pump();
        r
    }

    /// [`texture_cvars`] with the install's custom mip rule: 1.1's and
    /// 1.5's client refuses an image over a `#N` level of the wrong size,
    /// UO's filters the level.
    fn texture_settings(&self) -> texture_settings::TextureSettings {
        let mut t = texture_cvars(&self.shell, self.textures.filter);
        let cod1 = self.game == vcod_common::game::Game::Cod1;
        t.refuse_bad_levels = cod1 && !net::protocol::install_protocol(&self.fs).is_uo();
        // 0x4ebf20 reads its integer (0x4ec256)
        t.color_mips = cod1 && self.shell.cvar_f32("r_colorMipLevels") as i32 != 0;
        t
    }

    fn build_renderer_now(&mut self, window: Arc<Window>) -> Result<Renderer> {
        self.textures = self.texture_settings();
        self.texture_mode_seen = texture_mode_key(&self.shell);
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
        if let Some(w) = &mut self.world {
            if let Some(lib) = &w.materials {
                r.set_material_lib(lib.clone());
            }
            // the start's parse, else the map read again; dropped once loaded
            let bsp = match w.bsp.take() {
                Some(bsp) => bsp,
                None => w.source.read(&self.fs, &self.game_dir)?,
            };
            r.load_world(&bsp, &self.fs)?;
            if w.fog.is_some() {
                r.set_fog(w.fog, 0.0);
            }
            // Offline there is no snapshot to place the brush models, so
            // every one stands where the map put it.
            if !matches!(self.mode, Mode::Online { .. }) {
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
        Ok(r)
    }

    /// `vid_restart` with a changed `vc_hdr`, MSAA, image setting or baked
    /// image table (or CoD4's `r_applyPicmip`): every world pipeline targets
    /// the scene format and samples the images, so the renderer is rebuilt
    /// and the map reloaded into it. The entity scene's model handles index the old renderer, so
    /// a live game starts a fresh one, as a gamestate does.
    fn rebuild_renderer(&mut self, event_loop: &ActiveEventLoop) {
        let Some(window) = self.window.clone() else {
            return;
        };
        // the old surface must go before the new one is made
        self.renderer = None;
        match self.build_renderer(window) {
            Ok(r) => self.renderer = Some(r),
            Err(e) => return self.fail(event_loop, e),
        }
        if let Mode::Online {
            phase: Phase::Live(live),
            ..
        } = &mut self.mode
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

    /// `r_textureMode` is read every frame (`RE_BeginFrame` tests its
    /// modified flag, 0x4de1db) and applied to every mipmapped image in
    /// place; vcod swaps the renderer's shared samplers. CoD4's
    /// `r_texFilterMipMode`, `r_texFilterAnisoMin` and
    /// `r_texFilterAnisoMax` are read every frame too
    /// (`RB_UpdateBackEndDvarOptions`, iw3mp.exe 0x6154e0).
    fn texture_mode_changed(&mut self) {
        let seen = texture_mode_key(&self.shell);
        if seen == self.texture_mode_seen {
            return;
        }
        self.texture_mode_seen = seen;
        let mode = self.shell.cvar("r_textureMode").unwrap_or_default();
        match texture_settings::TextureFilter::by_name(mode) {
            None => console::log::print("bad filter name"),
            Some(f) => {
                let f = cod4_filter(&self.shell, f);
                self.textures.filter = f;
                if let Some(r) = &mut self.renderer {
                    r.set_texture_filter(f);
                }
            }
        }
    }

    /// `exec <file>`: the file from the paks (`default_mp.cfg` lives in
    /// `localized_english_pak0.pk3`) or else beside the config, run as
    /// console text. A file that execs itself stops at a fixed depth.
    fn exec_file(
        &mut self,
        event_loop: &ActiveEventLoop,
        file: &str,
        origin: console::shell::Origin,
    ) {
        self.exec_nested(event_loop, file, origin);
        if self.exec_depth == 0 {
            self.shell.execs_done();
        }
    }

    fn exec_nested(
        &mut self,
        event_loop: &ActiveEventLoop,
        file: &str,
        origin: console::shell::Origin,
    ) {
        // The config itself, with what changed since it was written.
        if file.to_ascii_lowercase().contains("vcod_mp") {
            self.config.flush(&self.shell);
        }
        let text = exec_text(&self.fs, self.config.path().parent(), file, origin);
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

    /// The drawn `serverTime` (`VCOD_FRAME_DIGEST`'s line,
    /// `--exec-in-game`): `None` with no game drawn.
    fn digest_time(&self) -> Option<i32> {
        if self.session.live() {
            return self.session.frame_time();
        }
        match &self.mode {
            Mode::Online {
                phase: Phase::Live(live),
                ..
            } => live.clock.delta().map(|_| live.clock.server_time()),
            _ => None,
        }
    }

    /// Where demos go and are looked for: the server's or the player's mod
    /// directory, then the base one the config sits in, each's `demos/`.
    fn demo_dirs(&self) -> Vec<std::path::PathBuf> {
        demo_dirs(
            self.config.path(),
            &self.game_dir,
            &self.fs_game,
            &self.mod_dir,
            &self.shell,
        )
    }

    /// `demo <name>` (CoDMP.exe 0x40eb40): leaves any server, then plays
    /// the file through the online mode with nothing sent
    /// (docs/research/cod11-demos.md).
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
        if matches!(self.mode, Mode::Online { .. }) {
            self.disconnect(None);
        }
        log::info!("playing {}", path.display());
        let net = net::NetClient::play_demo(net::UdpTransport::none(), Instant::now(), proto, data);
        if self.hud.is_none() {
            self.hud = hud::Hud::new(&self.fs)
                .map_err(|e| log::warn!("hud: {e}, disabling the on-screen HUD"))
                .ok();
            self.localized = load_strings(&self.fs, &self.shell);
        }
        self.unload_world();
        self.ui.close_all();
        self.mode = online_mode(net, None, None);
        self.connect_addr = None;
        self.timedemo = Default::default();
        self.set_title(format!("{} — demo {name}", version_tag()));
        if self.console.open {
            self.toggle_console();
        }
    }

    /// `demo <name>` / `timedemo <name>` on a CoD2 install (`CL_PlayDemo_f`,
    /// Mac 0x14c288): `demos/<name>.dm_1` (a name already ending so kept)
    /// out of [`Self::demo_dirs`], any game left first, the session read
    /// to its gamestate and its map loaded as a server's
    /// (docs/research/cod2-demos.md). A missing file is
    /// `EXE_ERR_NOT_FOUND`.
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
                s.write_timedemo_csv(csv_dir, r_mode);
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

    /// `Com_Frame`'s wait (CoDMP.exe 0x437f40): a frame starts once the
    /// millisecond clock has moved `frame_min_ms(com_maxfps)` past the last.
    fn pace_frame(&mut self) {
        let _pace = frame_prof::span(frame_prof::Stage::Pace);
        let min = frame_min_ms(self.shell.cvar_f32("com_maxfps") as i32);
        loop {
            let now_ms = (Instant::now() - self.start).as_millis() as u64;
            if now_ms >= self.frame_ms + min {
                self.frame_ms = now_ms;
                return;
            }
            let due = self.start + std::time::Duration::from_millis(self.frame_ms + min);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
    }

    /// `CL_DemoCompleted` (CoDMP.exe 0x40e920): the `timedemo` line, the
    /// disconnect, then `CL_NextDemo` (0x40ed80), which runs `nextdemo`
    /// once and clears it.
    fn demo_completed(&mut self, event_loop: &ActiveEventLoop, now_ms: i32) {
        let line = (self.shell.cvar_f32("timedemo") != 0.0)
            .then(|| self.timedemo.report(now_ms))
            .flatten();
        self.demo_finished(event_loop, line);
    }

    /// `CL_DemoCompleted`'s tail on either game: the `timedemo` line when
    /// there is one, the disconnect, then `nextdemo`.
    fn demo_finished(&mut self, event_loop: &ActiveEventLoop, timedemo: Option<String>) {
        if let Some(line) = timedemo {
            console::log::print(&line);
        }
        self.disconnect(None);
        let effects = self.shell.run_nextdemo();
        self.apply(event_loop, effects);
    }

    /// `rcon` (CoDMP.exe 0x40f880): to the server once its `connectResponse`
    /// came, else to `rconAddress` (port 28960 when it names none). CoD2 and
    /// CoD4 log in instead (`Session::login_rcon`).
    fn rcon(&mut self, args: &[String]) {
        use console::rcon;
        if let Some(lines) = self
            .session
            .login_rcon(&mut self.cod4_rcon, &mut self.rcon, args)
        {
            lines.iter().for_each(|l| console::log::print(l));
            return;
        }
        let password = self.shell.cvar("rconPassword").unwrap_or("");
        let Some(packet) = rcon::packet(password, args) else {
            console::log::print(rcon::TOO_LONG);
            return;
        };
        if let Mode::Online { net, .. } = &mut self.mode
            && matches!(
                net.state(),
                net::NetState::LoadingGamestate | net::NetState::Active
            )
        {
            net.send_oob(&packet);
            return;
        }
        let address = self.shell.cvar("rconAddress").unwrap_or("");
        if address.is_empty() {
            console::log::print(rcon::NOT_CONNECTED);
            return;
        }
        match net::master::parse_address(address) {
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

    /// `connect`: joins `addr` the way `--connect` does, a host name once a
    /// helper thread has its address (`poll_lookup`). Like retail's
    /// `CL_Connect_f`, the join closes the console.
    fn connect(&mut self, addr: String) {
        self.lookup = None;
        if net::master::is_host_name(&addr) {
            let lookup = frontend::scan::Lookup::start(&addr);
            console::log::print(&lookup.line());
            self.lookup = Some(lookup);
            return;
        }
        let to = net::master::parse_address(&addr);
        self.join_server(addr, to);
    }

    /// Leaves any server and joins `to`, typed as `addr`.
    fn join_server(&mut self, addr: String, to: Option<std::net::SocketAddrV4>) {
        let Some(to) = to else {
            self.tell_player(net::master::not_found(&addr));
            return;
        };
        if matches!(self.mode, Mode::Online { .. }) {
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
        // A CoD4 install's search path reads as CoD2's (`iw_*.iwd`); its
        // session says which it is.
        if matches!(
            self.session,
            session::Session::Cod4(_) | session::Session::Cod4Menu(_)
        ) {
            let password = self.shell.cvar("password").unwrap_or("").to_string();
            return self.connect_cod4(addr, password);
        }
        if self.fs.game() == vcod_common::game::Game::Cod2 {
            return self.connect_cod2(addr);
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
        if self.hud.is_none() {
            self.hud = hud::Hud::new(&self.fs)
                .map_err(|e| log::warn!("hud: {e}, disabling the on-screen HUD"))
                .ok();
            self.localized = load_strings(&self.fs, &self.shell);
        }
        self.unload_world();
        self.ui.close_all();
        self.mode = online_mode(net, self.team.clone(), self.weapon.clone());
        self.connect_addr = Some(addr);
        self.set_title(format!("{} — connecting", version_tag()));
        if self.console.open {
            self.toggle_console();
        }
    }

    /// The panic boundary around one window or loop event's work, as
    /// `Com_Error(ERR_DROP)` is retail's: a panic with a game up costs that
    /// game ([`Self::contain_game`]). The renderer comes back whole, its map
    /// gone with the game; a panic or an error in its build ends vcod.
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

    /// Runs `f`; true once a panic in it has dropped the game, a demo or a
    /// join for the main menu, the reason in the error popup, and the
    /// renderer, which it may have left mid-frame. The panic goes on, and
    /// ends vcod, with none of them up, when the drop panics too, and when
    /// too many came in a row (`contain::Recent`), so none repeats for ever.
    fn contain_game(&mut self, f: impl FnOnce(&mut Self)) -> bool {
        use vcod_common::contain;
        // `f` may have taken the game's state apart before it panicked, or
        // started the game.
        let up = self.game_or_join();
        let Err(why) = contain::catch(false, || f(self)) else {
            return false;
        };
        // A setting changed in the last second is kept, whether vcod goes on
        // or ends. A marked config holds only finished changes: the mark
        // comes after them, and what reads a whole config into the shell
        // writes and unmarks it first (`config_file`).
        let kept = contain::catch(false, || self.config.flush(&self.shell));
        if kept.is_err() || !(up || self.game_or_join()) || !self.panics.note(Instant::now()) {
            // Logged where it was raised.
            std::panic::resume_unwind(Box::new(why));
        }
        log::error!("the game ends on a panic: {why}");
        let dropped = contain::catch(false, || {
            self.renderer = None;
            // What the disconnect leaves alone and `f` may have been changing.
            // A menu script or an exec cut short leaves its count of
            // nested ones up, which would refuse the error popup.
            self.ui.close_all();
            if self.game != vcod_common::game::Game::Cod4 {
                restart_ui(
                    &mut self.ui,
                    &mut self.shell,
                    &self.fs,
                    &self.game_dir,
                    &self.mod_dir,
                );
            }
            self.ui_pending.clear();
            self.key_releases.clear();
            self.exec_depth = 0;
            self.shell.execs_done();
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

    /// Leaves the server (`CL_Disconnect`) for the main menu, with
    /// `reason` in the error popup when the server or the load is what
    /// ended it. `Com_Error` localizes the reason as a message before it
    /// reaches `com_errorMessage` (CoDMP.exe 0x435a40,
    /// docs/research/cod11-front-end.md section 15).
    fn disconnect(&mut self, reason: Option<String>) {
        self.end_game(reason, false);
    }

    /// [`Self::disconnect`], `notice` titling a CoD4 reason as the server's
    /// notice.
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
        if let Mode::Online { net, .. } = &mut self.mode {
            net.disconnect();
        }
        self.leave_cod2();
        self.config.flush(&self.shell);
        self.shell.forget_server_cvars();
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
        // Leaving the game stops the server Dedicated No started, as
        // retail's error path shuts its own down on every disconnect
        // (front-end doc section 18). A dedicated one keeps running.
        self.stop_joined_server();
        if let Some(reason) = &reason {
            log::error!("{reason}");
        }
        self.unload_world();
        // CoD4's search path is its own (`cod4_front::leave_cod4`).
        let cod4 = matches!(
            self.session,
            session::Session::Cod4(_) | session::Session::Cod4Menu(_)
        );
        if !cod4 {
            self.leave_fs_game();
        }
        self.mode = Mode::Idle;
        self.set_grab(false);
        self.set_title(version_tag());
        self.enter_menu(reason.as_deref().map(|r| (r, notice)));
    }

    /// Off a server's pure list at a disconnect. `CL_Disconnect` leaves
    /// the `fs_game` cvar, so a server's mod stays until a systeminfo or the
    /// Mods menu names another (docs/research/cod11-front-end.md, section 16).
    fn leave_fs_game(&mut self) {
        self.switch_fs_game(self.fs_game_cvar());
    }

    /// `cl_avidemo`'s fixed frame step, queueing its silent shot
    /// (`screenshot::avidemo`).
    fn avidemo(&mut self) -> Option<std::time::Duration> {
        let frames = self.shell.cvar_f32("cl_avidemo") as i32;
        if frames == 0 {
            return None;
        }
        let timescale = match self.shell.cvar("timescale") {
            Some(_) => self.shell.cvar_f32("timescale"),
            None => 1.0,
        };
        let f = screenshot::avidemo(
            self.game,
            net::protocol::install_protocol(&self.fs).is_uo(),
            frames,
            timescale,
            self.client_active(),
            self.shell.cvar_f32("cl_forceavidemo") != 0.0,
        )?;
        if let Some(shot) = f.shot {
            self.shot = Some(screenshot::Command::Screen(shot));
        }
        Some(f.step)
    }

    /// `cls.state` at `CA_ACTIVE`: a game or a demo past its first
    /// snapshot.
    fn client_active(&self) -> bool {
        match &self.mode {
            Mode::Online { net, .. } => net.state() == net::NetState::Active,
            _ => self.session.cod4_in_game() || self.session.frame_time().is_some(),
        }
    }

    /// `fs_homepath/<fs_gamedir>`, where shots write: the mod's folder
    /// under `fs_game`, else the base game's.
    fn gamedir(&self) -> std::path::PathBuf {
        let game = self.fs_game.as_deref().unwrap_or(&self.mod_dir);
        resolve_ci(&self.game_dir, game.as_ref())
    }

    /// The `fs_game` cvar as the directory to layer over `mod_dir`: the
    /// Mods menu's pick or the last systeminfo's, whichever forced it last.
    fn fs_game_cvar(&self) -> Option<String> {
        net::download::mod_dir(self.shell.cvar("fs_game").unwrap_or(""), &self.mod_dir)
    }

    /// The search path opened again over `game`, the `fs_game` directory, under
    /// the pure list `pure`, and all that was read off the old one dropped or
    /// read again ([`reopen_fs`]). The fake checksum, the menus and the map
    /// are the caller's.
    fn reopen_search_path(&mut self, game: Option<String>, pure: Option<Vec<i32>>) -> Result<()> {
        self.fs_game = game;
        self.fs_pure = pure;
        let (base, game) = search_dirs(&self.game_dir, &self.mod_dir, &self.fs_game);
        reopen_fs(
            &base,
            game.as_deref(),
            self.fs_pure.as_deref(),
            &mut self.fs,
            &self.shell,
            &mut self.localized,
            &mut self.hud,
            &mut self.audio,
            &mut self.fx,
            &mut self.quick_chat,
        )?;
        if let Some(r) = &mut self.renderer {
            r.reopen(&self.fs);
        }
        if let Mode::Online { view, .. } = &mut self.mode {
            view.reopen();
        }
        Ok(())
    }

    /// Reopens the search path over `game` (no pure list) and rebuilds the
    /// front end off it, as retail's `FS_Restart` and UI reload do. Nothing
    /// happens when that is the search path already.
    fn switch_fs_game(&mut self, game: Option<String>) {
        let pure = self.fs_pure.take();
        if self.fs_game == game && pure.is_none() {
            return;
        }
        // `vid_restart` restarts on a modified `fs_game`; a disconnect
        // leaving the pure list does not.
        let restart = self.fs_game != game;
        match self.reopen_search_path(game, None) {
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

    /// `CL_Vid_Restart_f` refuses while `sv_running` (CoDMP.exe 0x40fbf8);
    /// the server Dedicated No started stands in for retail's own; a
    /// dedicated one is another process, as retail's would be.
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

    /// CoD2's `Com_ChangePlayerProfile` (Mac 0x111936): `players/active.txt`
    /// names the profile, `com_playerProfile` holds it and its config file
    /// takes over, run when it has one, else written from what is set now.
    /// Retail resets every dvar first; vcod keeps what the file does not set.
    fn load_profile(&mut self, name: &str) {
        let players = self.game_dir.join(&self.mod_dir).join("players");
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
        load_profile_config(&mut self.shell, &self.fs, &mut self.config);
        log::info!("player profile {name}: {}", self.config.path().display());
    }

    /// The Mods menu's `RunMod` (and `Quake3` with `None`): `fs_game` and a
    /// `vid_restart`, which brings the main menu back up off the mod's
    /// paks. In a game, `vid_restart` keeps the connection: the search path
    /// reopens under the server's pure list, the UI reloads closed and the
    /// cgame half sends `cp` again (CoDMP.exe 0x40fbe0,
    /// docs/research/cod11-front-end.md section 17).
    fn run_mod(&mut self, game: Option<String>) {
        log::info!("fs_game {}", game.as_deref().unwrap_or("(none)"));
        self.shell.force("fs_game", game.as_deref().unwrap_or(""));
        // `RunMod` sets `fs_game` before the `vid_restart` that refuses, so
        // the pick waits for the next restart or the end of the game.
        if self.refuse_vid_restart() {
            return;
        }
        self.vid_restart_stop_sounds();
        if !matches!(self.mode, Mode::Online { .. }) {
            self.switch_fs_game(game);
            self.enter_menu(None);
            return;
        }
        if game != self.fs_game {
            if let Err(e) = self.reopen_search_path(game, self.fs_pure.clone()) {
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
        if let Mode::Online { view, .. } = &mut self.mode {
            view.reopen();
        }
        self.restart_cgame();
    }

    /// A live game's map read again off the reopened search path, as
    /// `vid_restart`'s `CL_InitCGame` (CoDMP.exe 0x4049c0) has the cgame's
    /// `CG_Init` (0x30022f90) load the collision map and the world anew: a
    /// mod's own `maps/mp/<map>.bsp` replaces the stock one. The live state
    /// starts fresh, as the cgame's does; snapshots keep flowing.
    fn reload_live_map(&mut self) -> Result<()> {
        let Mode::Online {
            net,
            phase: phase @ Phase::Live(_),
            ..
        } = &mut self.mode
        else {
            return Ok(());
        };
        let (bsp, world, placed) = reread_live_map(&self.fs, net.configstrings())?;
        if let Phase::Live(live) = phase {
            live.world = world;
        }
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

    /// An in-game `vid_restart`'s cgame half: `CL_ShutdownCGame` (CoDMP.exe
    /// 0x401a20) frees the cgame module and `CL_InitCGame` (0x4049c0)
    /// loads a fresh one, so the HUD, the kick, the effects, the event
    /// rings and the prediction start over; then `CL_SendPureChecksums`
    /// (0x40fac0) sends `cp`. Only past `CA_LOADING`, as retail
    /// (docs/research/cod11-front-end.md section 17, "The cgame restart").
    fn restart_cgame(&mut self) {
        let Mode::Online {
            net,
            view,
            input,
            predictor,
            phase,
            join,
            ..
        } = &mut self.mode
        else {
            return;
        };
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
            .set_ambient(&self.fs, net::info_value_for_key(net.configstring(3), "n"));
        if let Some(r) = &mut self.renderer {
            r.clear_marks();
            r.set_screen_blend(None);
            if let Phase::Live(live) = &*phase {
                r.set_hud_weapons(Some(&live.weapons));
            }
            prewarm_viewmodels(view, r, &self.fs, net.configstrings());
            if let Phase::Live(live) = &mut *phase {
                prewarm_level(&mut self.fx, r, &self.fs, net, live);
            }
        }
        let feed = net.gamestate().map_or(0, |g| g.checksum_feed);
        net.send_reliable(&self.fs.pure_command(feed, net.protocol().pure_dlls));
        if let Err(e) = cgame_init(view, join, &mut self.shell, &self.fs, net, &mut self.config) {
            self.disconnect(Some(e));
        }
    }

    /// A CoD4 session's map change, before the frame: a gamestate naming
    /// another map starts its load on a worker under the loading screen
    /// (`Cod4Client::start_map_load`, the zones over the gamestate's models
    /// and weapons); once it lands the session takes its parts and the
    /// world and the prewarm go to the GPU here.
    fn cod4_level(&mut self) -> Result<()> {
        let Some(c) = self.session.cod4_mut() else {
            return Ok(());
        };
        if let Some(map) = c.session.take_map_change() {
            vcod_common::laps::begin_load(format!("cod4 map change {map}"));
            // The client's frame, which ends them, waits for the load.
            self.audio.stop_all();
            c.start_map_load(&self.game_dir, map);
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

    /// The CoD4 level's first-use builds before its first frame, while the
    /// loading screen is still up ([`cod4_client::Cod4Client::prewarm`]).
    fn cod4_prewarm(&mut self) {
        let (Some(c), Some(r)) = (self.session.cod4_mut(), &mut self.renderer) else {
            return;
        };
        let mut cx = session::ClientFrame {
            fs: &self.fs,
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

    /// The CoD4 join's end, once it comes: its session and loaded map
    /// take over as the start-up's do (the search path under the level's
    /// `fs_game`, the session's parts, the world, the camera).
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
        let fs = cod4_fly::open_level_fs(&self.game_dir, &at, Some(&map_name))?;
        cod4_fly::swap_fs(&mut self.fs, fs, self.renderer.as_mut());
        for (path, wav) in std::mem::take(&mut map.sound_files) {
            self.fs.overlay(&path, wav);
        }
        let mut client = cod4_client::Cod4Client::new(
            session,
            std::mem::take(&mut map.models),
            std::mem::take(&mut map.parts),
            std::mem::take(&mut map.weapons),
            map.bodies.take(),
            map.av.take(),
            map.world.take(),
            std::mem::take(&mut map.look),
        );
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
        self.mode = Mode::Cod2(FlyCamera::new(Vec3::from(origin) + Vec3::Z * 60.0, yaw));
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

    /// Esc in a game with no menu up, as `CL_KeyEvent` does it
    /// (docs/research/cod11-front-end.md section 13): once the game is live
    /// the `g_scriptMainMenu` script menu (`UI_SetActiveMenu` case 2; vcod
    /// falls back to the in-game main menu when the server named none it
    /// loaded), before that the main menu. The game keeps running.
    fn escape_in_game(&mut self) {
        let Mode::Online {
            net, join, phase, ..
        } = &mut self.mode
        else {
            return;
        };
        let mut out = Vec::new();
        // A demo's Esc opens the main menu (`UI_SetActiveMenu` 1,
        // CoDMP.exe 0x40dc30).
        if matches!(phase, Phase::Live(_)) && !net.is_demo() {
            match join
                .main_menu(net.configstrings(), &self.shell)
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

    /// No game up on a CoD1 install, whose key handler and frame follow
    /// CoDMP.exe's with no game: the main menu, or the console over it.
    fn cod1_front_end(&self) -> bool {
        matches!(self.mode, Mode::Idle)
            && self.game == vcod_common::game::Game::Cod1
            && self.cod4_loading.is_none()
    }

    /// `UI_SetActiveMenu` 1 with no game up: the main menu, and the error
    /// popup over it while `com_errorMessage` holds one.
    fn reopen_main(&mut self) {
        let mut out = Vec::new();
        self.ui.set_active_main(&self.shell, &mut out);
        self.ui_pending.extend(out);
    }

    /// Esc in a CoD2 game with no menu up: `UI_SetActiveMenu` case 2
    /// (Mac 0x15118e) opens the menu `g_scriptMainMenu` names, else the
    /// main menu over the game.
    fn escape_in_cod2(&mut self) {
        let mut out = Vec::new();
        if !self.session.escape(&mut self.ui, &self.shell, &mut out) {
            return;
        }
        self.ui_pending.extend(out);
        self.grab_before_console = false;
        self.sync_menu_mouse();
    }

    /// The CoD2 session's script menus, once a frame: each gamestate
    /// loads the precached ones into the UI (closing what was up), the
    /// `v` the session left to the player set cvars, its `t`, `u` and `K`
    /// go through [`frontend::cod2::menu_command`], and a refused `t` is
    /// offered again.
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
        matches!(&self.mode, Mode::Online { net, .. } if net.is_demo())
            || self.session.playing_demo()
    }

    /// A key under 128 or MOUSE1 in a demo with no menu, console or chat
    /// field up is Esc, and clears `nextdemo` (CoDMP.exe 0x40dc30).
    fn demo_key(&mut self) {
        self.shell.execute("set nextdemo \"\"");
        self.escape();
    }

    /// Esc with no menu up: the in-game menus online, a mouse release
    /// offline.
    fn escape(&mut self) {
        // A CoD4 session's menus took Esc first (`Cod4Client::menu_key`):
        // here it frees the mouse. On the connect screen it calls the join
        // off.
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
        } else if matches!(self.mode, Mode::Online { .. }) {
            self.escape_in_game();
        } else {
            self.set_grab(false);
            self.clear_held_keys();
        }
    }

    /// `togglemenu`, and Esc under the console: Esc in a game. A CoD4
    /// session's script menus take it first (`Cod4Client::menu_key`), then
    /// it frees the mouse.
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

    /// `cl_bypassMouseInput` 1, which the quick message menus set: the
    /// mouse stays on the view and its buttons reach the binds
    /// (CoDMP.exe 0x40b0a0, 0x40dfa7).
    fn bypass_mouse(&self) -> bool {
        self.shell.cvar_f32("cl_bypassMouseInput") == 1.0
    }

    /// Whether a key goes to the open menus: every key, unless
    /// `cl_bypassMouseInput` passes on the ones the focused menu has no
    /// `execKey` for (CoDMP.exe 0x40dfa7, UI `vmMain` 14). Esc always
    /// reaches the menus (0x40ddca).
    fn menu_takes_key(&self, code: KeyCode) -> bool {
        self.menu_active()
            && (code == KeyCode::Escape
                || self.shell.cvar_f32("cl_bypassMouseInput") == 0.0
                || self.ui.wants_key(code))
    }

    /// Whether the open menus take the mouse's motion, buttons and wheel.
    fn menu_takes_mouse(&self) -> bool {
        self.menu_active() && !self.bypass_mouse()
    }

    /// Gives the mouse to the menus over a game while they hold it, and
    /// back to the view once they let go; the held keys let go as the
    /// menus take it.
    fn sync_menu_mouse(&mut self) {
        if !self.in_game() {
            self.menu_mouse = false;
            return;
        }
        // The UI sets the bypass back to 0 once no menu has the focus
        // (0x4000a170), so a menu closed without its `onClose` does not
        // leave it on.
        if !self.ui.active() && self.shell.cvar_f32("cl_bypassMouseInput") != 0.0 {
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

    /// The last menu over a game closed (Back to Game, Esc): the mouse goes
    /// back to the game unless the menus or the console still hold it.
    fn after_menu(&mut self) {
        if self.in_game() && !(self.ui.active() && !self.bypass_mouse()) && !self.console.open {
            self.menu_mouse = false;
            self.set_grab(true);
        }
    }
}

/// The cgame's script menu precache at its start (cgame_mp_x86.dll
/// 0x3002c060): each menu configstrings 1180..1211 name loads into the UI.
/// A missing file is the cgame's `Com_Error(ERR_DROP)`, whose text is the
/// error the caller drops the game with.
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
        let mut attrs = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(winit::dpi::LogicalSize::new(1600.0, 900.0));
        // CoD4 1.7's lists are built alike (`%ix%i` of at least 640 x 480,
        // `%i Hz`; iw3mp.exe 0x5f42f0, 0x5f4305, 0x5f43f5).
        if matches!(
            self.fs.game(),
            vcod_common::game::Game::Cod2 | vcod_common::game::Game::Cod4
        ) {
            let monitor = event_loop
                .primary_monitor()
                .or_else(|| event_loop.available_monitors().next());
            set_cod2_mode_lists(&mut self.shell, monitor);
        }
        let mode = video_mode_or(self.window_size, &self.shell);
        self.ignore_hw_gamma = ignore_hw_gamma(&self.shell);
        if let Some((w, h)) = mode.size {
            attrs = attrs.with_inner_size(winit::dpi::PhysicalSize::new(w, h));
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
        // Full screen once the window knows its monitor.
        if mode.fullscreen != video::Fullscreen::Windowed {
            apply_video_mode(&window, mode);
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
    /// `about_to_wait`'s work. The loop runs `ControlFlow::Poll`, so this
    /// sees a signal within a frame.
    fn loop_turn(&mut self, event_loop: &ActiveEventLoop) {
        if quit::requested() {
            event_loop.exit();
        }
        self.poll_server();
        self.poll_lookup();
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
        for line in self.session.take_menu_console() {
            self.ui_pending.push(frontend::UiEffect::Command(line));
        }
        // `CL_Frame` (CoDMP.exe 0x4112c0..0x4112e9): disconnected, with
        // the UI's key catcher down and no server running, the client
        // stops its sounds and reopens the main menu every frame.
        if self.cod1_front_end() && !self.ui.active() && self.ui.has_menu("main") {
            self.audio.stop_all();
            self.reopen_main();
        }
        let pending = std::mem::take(&mut self.ui_pending);
        self.ui_effects(event_loop, pending);
        let releases = std::mem::take(&mut self.key_releases);
        self.apply(event_loop, releases);
        // The CoD4 front end's option pages read the console as it is now,
        // the menus' own lines and anything typed included, as in a game.
        if let Some(f) = self.session.cod4_front_mut().filter(|f| f.active()) {
            f.sync(&self.shell);
        }
        self.config.tick(&self.shell, Instant::now());
        self.show_told();
        self.sync_menu_mouse();
        self.sync_capture();
        // Last, so the events that come while it sleeps are read before the
        // next frame draws.
        self.pace_frame();
    }

    fn on_window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(r) = &mut self.renderer {
                    r.resize(size.width, size.height);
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
                self.focused = focused;
                self.sync_capture();
            }
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(event_loop, position),
            WindowEvent::MouseInput { state, button, .. } => {
                self.on_mouse_input(event_loop, state, button)
            }
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(event_loop, delta),
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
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
                && self
                    .session
                    .cod4_menu_mouse(Some([dx, dy]), None, r.screen_size())
            {
                return;
            }
            if self.grabbed {
                self.mouse.add(dx, dy);
            }
        }
    }
}

/// Whether a held scoreboard takes the edge of `key`, and scrolls down for
/// it: the wheel's and the page keys' presses, `cg_scoreboardScrollStep`
/// items each (cgame 0x30027180). A release goes on to its bind.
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

/// The cgame's key text for `cmd` (0x30046940), for a command in its bind
/// table only (`hud::bind_commands`).
fn bound_key(
    shell: &console::shell::Shell,
    loc: &vcod_common::localize::Localized,
    p: &net::protocol::Cod1Wire,
    cmd: &str,
) -> Option<String> {
    hud::bind_commands(p)
        .iter()
        .any(|c| c.eq_ignore_ascii_case(cmd))
        .then(|| shell.key_text(cmd, loc))
        .flatten()
}

/// `cg_fov` as cgame reads it, clamped to 80..160 (0x30032e20).
fn cg_fov(shell: &console::shell::Shell) -> f32 {
    shell.cvar_f32("cg_fov").clamp(weapon::CG_FOV, 160.0)
}

/// `CL_SystemInfoChanged` (CoDMP.exe 0x415eb0) at a gamestate or a `d 1`:
/// every systeminfo key becomes a client cvar (`rate` and `snaps` among
/// them). A demo sets none.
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

/// What a forced cvar set asks for: a userinfo cvar goes back to the
/// server as a userinfo change, an archived one into the config, as
/// `cvar_modifiedFlags` does. A demo's connection sends nothing.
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

/// The `sc_*` dvars as the cookies read them, each clamped to its
/// registered range (cod2-materials.md 9.8).
fn cookie_settings(shell: &console::shell::Shell) -> renderer::CookieSettings {
    let f = |name: &str, lo: f32, hi: f32| shell.cvar_f32(name).clamp(lo, hi);
    let n = |name: &str| f(name, 0.0, 24.0) as i32;
    renderer::CookieSettings {
        enable: shell.cvar_f32("sc_enable") != 0.0,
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
mod tests {
    use super::*;

    /// The board eats a page key's press alone: its release still ends what
    /// the key held before the board came up.
    #[test]
    fn a_held_board_takes_presses_and_no_release() {
        for (key, down) in [("PGUP", false), ("MWHEELUP", false), ("KP_PGDN", true)] {
            assert_eq!(board_takes(key, true, true), Some(down), "{key}");
            assert_eq!(board_takes(key, false, true), None, "{key} let go");
            assert_eq!(board_takes(key, true, false), None, "{key}, no board");
        }
        assert_eq!(board_takes("W", true, true), None);
    }

    /// A probe flag needs `--net-probe`; a default-valued one (`--probe-secs`
    /// unset) does not trip the rule; the rest of the line parses as before.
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
    }

    /// Every flag of the table is one of the command line's and is refused
    /// on the games that would ignore it.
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

    /// The CoD2 and CoD4 probes refuse a flag they would drop.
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

    /// A forced `nan` or `inf` reads 0, so the clamps hold it: the picture
    /// and the view stay, and the config gets a number back.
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

    /// `exec`'s disk fallback reads a file beside the config, in a
    /// subdirectory too, and nothing a rooted, `..` or drive name points at.
    #[test]
    fn exec_reads_only_under_the_config_directory() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        std::fs::create_dir_all(main.join("cfgs")).unwrap();
        std::fs::write(main.join("mine.cfg"), "a").unwrap();
        std::fs::write(main.join("cfgs/sub.cfg"), "b").unwrap();
        std::fs::write(root.path().join("secret"), "s").unwrap();
        std::fs::write(root.path().join("secret.txt"), "s").unwrap();
        let fs = Pk3Fs::empty();
        use console::shell::Origin;
        let read = |f: &str| exec_text(&fs, Some(&main), f, Origin::Console);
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
        // The CD key file and any other that is no config, on disk or on
        // the search path: not for a line the player did not write.
        std::fs::write(main.join("codkey"), "k").unwrap();
        let mut fs = Pk3Fs::empty();
        fs.overlay("codkey", b"k".to_vec());
        fs.overlay("ui/x.cfg", b"x".to_vec());
        fs.overlay("pak.txt", b"p".to_vec());
        std::fs::write(main.join("my.txt"), "t").unwrap();
        for origin in [Origin::Menu, Origin::Event, Origin::Server] {
            let read = |f: &str| exec_text(&fs, Some(&main), f, origin);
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
            let read = |f: &str| exec_text(&fs, Some(&main), f, origin);
            assert_eq!(read("my.txt").as_deref(), Some(&b"t"[..]), "{origin:?}");
            assert_eq!(read("pak.txt").as_deref(), Some(&b"p"[..]), "{origin:?}");
            assert_eq!(read("mine").as_deref(), Some(&b"a"[..]), ".cfg added");
            assert_eq!(read("codkey"), None, "codkey.cfg, which is not there");
            assert_eq!(read("../secret.txt"), None, "still confined");
        }
    }

    /// A CoD2 session's `vid_restart` stops its sounds as retail's
    /// `SND_StopSounds(1)` does; the offline fly camera keeps them.
    #[test]
    fn only_the_offline_viewer_keeps_sounds_on_vid_restart() {
        let cam = || FlyCamera::new(Vec3::ZERO, 0.0);
        assert!(Mode::Fly(cam()).keeps_sounds_on_vid_restart());
        assert!(!Mode::Cod2(cam()).keeps_sounds_on_vid_restart());
        assert!(!Mode::Idle.keeps_sounds_on_vid_restart());
    }

    /// The chat field takes printable keys but no quote, Backspace
    /// edits, Enter hands the line over and Escape drops it.
    #[test]
    fn the_chat_field_types_and_hands_over_its_line() {
        let mut f = hud::ChatField::default();
        for t in ["h", "i", "\"", "!"] {
            assert_eq!(chat_field_key(&mut f, KeyCode::KeyA, Some(t)), None);
        }
        assert_eq!(chat_field_key(&mut f, KeyCode::Backspace, None), None);
        assert_eq!(f.text, "hi");
        assert_eq!(
            chat_field_key(&mut f, KeyCode::Enter, None),
            Some(Some("hi".to_string()))
        );
        assert_eq!(chat_field_key(&mut f, KeyCode::Enter, None), Some(None));
        f.text = "x".into();
        assert_eq!(chat_field_key(&mut f, KeyCode::Escape, None), Some(None));
    }

    /// `Com_Frame`'s integer wait: retail's default 85 is 11 ms frames
    /// (90 fps), past 1000 no wait at all, and 0 or less the 1 ms floor.
    #[test]
    fn com_maxfps_paces_in_whole_milliseconds() {
        assert_eq!(frame_min_ms(85), 11);
        assert_eq!(frame_min_ms(125), 8);
        assert_eq!(frame_min_ms(2000), 0);
        assert_eq!(frame_min_ms(0), 1);
        assert_eq!(frame_min_ms(-5), 1);
    }

    /// A demo whose map no pak holds drops with retail's text, not a wait
    /// on a download.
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

    /// A bad static model drops the load with the engine's own text, which
    /// the error popup shows as it is (xmodel-v14-format.md 5.3.2.3).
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
    fn bare_app(game: vcod_common::game::Game) -> App {
        bare_app_on(game, Pk3Fs::empty())
    }

    /// [`bare_app`] over `fs`.
    pub(crate) fn bare_app_on(game: vcod_common::game::Game, fs: Pk3Fs) -> App {
        // A folder that is not there: nothing of it is read or written.
        let dir = std::path::Path::new("/nonexistent/vcod-test");
        let args = Args::parse_from(["vcod".as_ref(), "--game-dir".as_ref(), dir.as_os_str()]);
        let opts = audio::AudioOpts {
            enabled: false,
            volume: 1.0,
            rate: 0,
        };
        let audio = match game {
            vcod_common::game::Game::Cod4 => {
                audio::AudioSystem::with_aliases(&fs, opts, Default::default())
            }
            _ => audio::AudioSystem::new(&fs, opts),
        };
        let shell = console::shell::Shell::new();
        let config = config_file::ConfigFile::new(dir.join(CONFIG_FILE));
        App::new(&args, game, fs, shell, config, audio)
    }

    /// The quit writes the config and says `disconnect` once, however often
    /// it is asked, a server still loading its map included.
    #[test]
    fn a_quit_leaves_the_server_and_writes_the_config_once() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, server) = app_in_game();
        app.config = config_file::ConfigFile::new(dir.path().join(CONFIG_FILE));
        app.config.mark();
        while server.set_nonblocking(true).is_ok() && server.recv(&mut [0; 2048]).is_ok() {}
        app.leave();
        assert!(app.config.path().exists());
        std::fs::remove_file(app.config.path()).unwrap();
        // Loopback delivers in the send.
        let packets = || std::iter::from_fn(|| server.recv(&mut [0; 2048]).ok()).count();
        assert_eq!(packets(), 3, "`CL_Disconnect` sends it three times");
        app.config.mark();
        app.leave();
        assert_eq!(packets(), 0);
        assert!(!app.config.path().exists());
    }

    /// The frame steps the audio itself where no game's does: in the menu
    /// and while a CoD1 server connects or loads.
    #[test]
    fn the_menu_and_the_connect_screen_step_the_audio() {
        assert!(Mode::Idle.menu_sounds());
        let (app, _server) = app_in_game();
        assert!(app.mode.menu_sounds(), "connecting");
        assert!(!Mode::Fly(FlyCamera::new(Vec3::ZERO, 0.0)).menu_sounds());
    }

    /// [`bare_app`] in a CoD1 game of the server returned, which answered
    /// the handshake.
    pub(crate) fn app_in_game() -> (App, std::net::UdpSocket) {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let addr = server.local_addr().unwrap().to_string();
        let mut net = net::NetClient::connect(&addr).unwrap();
        let mut buf = [0u8; 2048];
        for (ask, answer) in [
            ("getchallenge", "challengeResponse 7"),
            ("connect", "connectResponse"),
        ] {
            net.pump();
            let from = loop {
                let (n, from) = server.recv_from(&mut buf).expect(ask);
                if buf[4..n].starts_with(ask.as_bytes()) {
                    break from;
                }
            };
            let answer = [b"\xff\xff\xff\xff", answer.as_bytes()].concat();
            server.send_to(&answer, from).unwrap();
        }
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
            Mode::Online { input, .. } => input.build(100, &Default::default()).angles[0],
            _ => unreachable!(),
        };
        if let Mode::Online { input, .. } = &mut app.mode {
            input.mouse([20.0, 0.0]);
        }
        assert_ne!(pitch(&mut app), 0);
        press(&mut app);
        assert_eq!(pitch(&mut app), 0, "CoD1 and UO");

        let mut cam = FlyCamera::new(Vec3::ZERO, 0.0);
        (cam.pitch, cam.yaw) = (0.3, 1.0);
        app.mode = Mode::Cod2(cam);
        press(&mut app);
        let Mode::Cod2(cam) = &app.mode else {
            unreachable!()
        };
        assert_eq!((cam.pitch, cam.yaw), (0.0, 1.0), "CoD2 and CoD4");
    }

    /// Turns the boundary on for one test's thread.
    fn contained(app: &mut App, f: impl FnOnce(&mut App)) -> bool {
        vcod_common::contain::enable();
        app.contain_game(f)
    }

    /// A panic with a game up drops the game whole, the renderer with it,
    /// and shows why over the main menu; vcod goes on.
    #[test]
    fn a_panic_in_a_game_ends_the_game_not_the_client() {
        use fatal::inject::{Site, arm, fire};
        let (mut app, server) = app_in_game();
        app.exec_depth = 2;
        app.ui_pending
            .push(frontend::UiEffect::Command("quit".into()));
        arm(Site::Frame);
        assert!(contained(&mut app, |_| fire(Site::Frame)));
        assert!(matches!(app.mode, Mode::Idle));
        assert!(!app.game_or_join());
        assert!(app.renderer.is_none(), "rebuilt by `guarded`");
        assert_eq!(app.exec_depth, 0);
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

    /// `connect <name>` in a game: a name nobody knows is told and the game
    /// goes on, and so does one Esc calls off; a known one is joined.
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
        assert!(matches!(app.mode, Mode::Online { .. }));
        assert_eq!(app.connect_addr, None);
        assert!(app.told[0].starts_with("No server found under the name"));

        app.connect("localhost".into());
        assert!(app.cancel_wait() && !app.cancel_wait());
        app.poll_lookup();
        assert_eq!(app.connect_addr, None);

        let other = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let name = format!("localhost:{}", other.local_addr().unwrap().port());
        app.connect(name.clone());
        settle(&mut app);
        assert!(matches!(app.mode, Mode::Online { .. }));
        assert_eq!(app.connect_addr, Some(name));
    }

    /// Start New Server says that it starts and Esc ends it; a dedicated
    /// server that stops at once is told with what its log says.
    #[test]
    fn a_launched_server_that_stops_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = bare_app(vcod_common::game::Game::Cod1);
        // This test binary stands in: it ends on an option it does not know.
        let exe = std::env::current_exe().unwrap();
        let launch = |app: &mut App| {
            let log = dir.path().join("vcod-server.log");
            let args = ["--no-such-option".to_string()];
            let s = frontend::create::ServerProcess::spawn(&exe, &args, "mp_x", 1, log, false);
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

    /// A CoD2 join's connect screen: the address and the way out over
    /// black, no console over it and none taking its keys, and Esc back at
    /// the main menu at once.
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
        app.enter_cod2(joined).unwrap();
        assert!(app.joining() && !app.session.live());
        loads_once_announced(&mut app, "mp_x");
        next_map(&mut app, "mp_y");
        loads_once_announced(&mut app, "mp_y");
        next_map(&mut app, "mp_y");
        assert!(app.cod2_level().is_ok());
        assert!(!app.session.level_pending(), "the same map stays loaded");
    }

    /// A setting changed just before a panic is on disk after it, with a game
    /// to go back from or none. A config that was only half read when the
    /// panic came is not written over the file it was read from.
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

    /// A panic out of a menu's script, with its counts of nested opens up:
    /// the popup still opens.
    #[test]
    fn a_panic_in_a_menu_script_still_shows_its_popup() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (game, _server) = app_in_game();
        let mut app = bare_app_on(vcod_common::game::Game::Cod1, fs);
        app.mode = game.mode;
        assert!(contained(&mut app, |app| {
            app.ui.cut_short();
            panic!("a bug")
        }));
        assert!(app.ui.active(), "no menu opens any more");
        assert!(app.ui.has_menu("error_popmenu"));
    }

    /// A map's draw panics with the frame begun: the renderer goes with the
    /// game, half its frame encoded.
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
            let frame = renderer::Frame {
                view_proj: glam::Mat4::IDENTITY,
                eye: Vec3::ZERO,
                fwd: Vec3::X,
                up: Vec3::Z,
                time: 0.0,
                fov_x: camera::DEFAULT_FOV_DEG,
                cull: renderer::CullMode::On,
                hud_lines: Vec::new(),
            };
            app.renderer.as_mut().unwrap().render(frame, None);
        }));
        assert!(app.renderer.is_none());
        assert!(!app.game_or_join());
        let why = app.ui.cvar("com_errorMessage", &app.shell).unwrap();
        assert!(why.contains("injected panic at Draw"), "{why}");
    }

    /// The panic of a game that goes on panicking, and one with no game up,
    /// ends vcod as it always did; so does one with the boundary off, which
    /// every test runs under.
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
        assert!(matches!(app.mode, Mode::Online { .. }));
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

    fn make_pk3(dir: &std::path::Path, file: &str, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::fs::File::create(dir.join(file)).unwrap());
        for (name, content) in entries {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(content).unwrap();
        }
        z.finish().unwrap();
    }

    /// The state `reopen_fs` rebuilds, as it stands when a download lands:
    /// loaded off the old paks, the aliases filtered for the current map.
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
                dir,
                None,
                None,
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

    /// A precached script menu with no file drops the game with the
    /// cgame's text (cgame_mp_x86.dll 0x3002c060).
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

    /// A downloaded pak can carry the menus and strings the paks before it
    /// lacked; a miss cached against the old search path must not outlive it.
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
    } }"#,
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

    /// The fonts, the sound aliases, the effect files and the impact table
    /// are read off the search path too, and a miss there must not outlive
    /// it either.
    #[test]
    fn reopen_reads_fonts_aliases_and_effects_off_the_new_paks() {
        use audio::cues::{Cue, Source};
        let dir = tempfile::tempdir().unwrap();
        make_pk3(dir.path(), "pak0.pk3", &[("readme.txt", b"")]);
        let mut fs = Pk3Fs::open(dir.path()).unwrap();
        let mut s = Reopened::load(&fs);
        assert!(s.hud.is_none(), "no fonts in the old paks");
        let shout = || Cue {
            alias: "mod_shout".to_string(),
            source: Source::Point(Vec3::ZERO),
            delay_s: 0.0,
        };
        s.audio.play(&fs, shout());
        assert_eq!(s.audio.stats().misses, 1);
        let at = fx::sim::SpawnAt::Point { pos: Vec3::ZERO };
        assert!(s.fx.spawn(&fs, "fx/mod/shout.efx", at, 0.0).is_empty());

        // `parse_font_dat` takes any file of the right length.
        let font = vec![0u8; 20552];
        make_pk3(
            dir.path(),
            "zzz_mod.pk3",
            &[
                ("fonts/fontImage_12.dat", &font),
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
        let sounds = s.fx.spawn(&fs, "fx/mod/shout.efx", at, 0.0);
        assert_eq!(sounds.len(), 1, "effect from the new pak");
        assert_eq!(sounds[0].alias, "mod_shout");

        let hit = net::events::GameEvent {
            event: fx::registry::EV_BULLET_HIT_SMALL,
            parm: 0,
            entity_num: 40,
            client_num: -1,
            weapon: 0,
            surf_type: 5, // concrete
            pos: [0.0; 3],
            dir: [0.0; 3],
            scale: 0,
            other_entity_num: 40,
            attacker_entity_num: -1,
            e_type: 0,
            eflags: 0,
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
            weapon_flash: &HashMap::new(),
            view_flash: None,
            view_body: None,
        };
        match fx::registry::resolve(&hit, &ctx).as_slice() {
            [fx::registry::Resolved::Spawn { path, .. }] => assert_eq!(path, "fx/mod/hit.efx"),
            other => panic!("impact table from the new pak: {other:?}"),
        }
    }

    /// A map the renderer loaded is not kept; a rebuild reads it again
    /// through its source, the same map each game's load parsed.
    #[test]
    fn a_dropped_world_reads_its_map_again() {
        let dir = std::path::Path::new("");
        let shape = |m: &MapWorld| {
            (
                m.verts.len(),
                m.indices.len(),
                m.models.len(),
                m.materials.len(),
            )
        };
        if let Some(fs) = vcod_common::testing::game_fs() {
            let bsp = read_map(&fs, "mp_harbor").unwrap();
            let want = shape(&bsp);
            let w = World::new(
                "mp_harbor".into(),
                bsp,
                false,
                MapSource::Cod1("mp_harbor".into()),
            );
            assert!(w.bsp.is_none());
            assert_eq!(w.models, want.2);
            assert_eq!(shape(&w.source.read(&fs, dir).unwrap()), want);
            let path = fs.resolve_map("mp_harbor").unwrap();
            let file = MapSource::File { path, cod2: false };
            assert_eq!(shape(&file.read(&fs, dir).unwrap()), want);
        }
        if let Some(fs) = vcod_common::testing::cod2_fs() {
            let path = "maps/mp/mp_toujane.d3dbsp";
            let (_, bsp) = cod2_front::parse_map(&fs.read(path).unwrap(), path).unwrap();
            let source = MapSource::Cod2("mp_toujane".into());
            assert_eq!(shape(&source.read(&fs, dir).unwrap()), shape(&bsp));
            let file = MapSource::File {
                path: path.into(),
                cod2: true,
            };
            assert_eq!(shape(&file.read(&fs, dir).unwrap()), shape(&bsp));
        }
    }

    /// An in-game `vid_restart` starts the cgame over on the engine's
    /// collision map and clock, parses configstring 7 as it stands and
    /// empties the cgame's chat; before the game is live it does nothing.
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
        live.clock.update(1000, 5000, 1, 0);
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

    /// A disconnect frees the cgame, chat ring and all.
    #[test]
    fn leaving_a_server_drops_the_chat_ring() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let mut hud = hud::Hud::new(&fs).unwrap();
        hud.chat.push("last words", 0);
        leave_server_hud(&mut hud);
        assert!(hud.chat.is_empty());
    }

    /// A map change loads a fresh cgame as `vid_restart` does: the chat
    /// ring the gamestate's resets keep goes once the new map is up.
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
            &mut fx::sim::FxSystem::new(),
            &mut flame,
            &mut quick_chat,
        );
        assert!(hud.chat.is_empty());
        assert!(quick_chat.drain(100.0).is_none(), "the last map's line");
        assert!(flame.is_empty(), "the new cgame starts its flame pool over");
    }

    /// A Mods pick in a game reads the map again off the mod's paks, as
    /// `CL_InitCGame`'s `CM_LoadMap` does with no local server: a mod that
    /// ships its own `maps/mp/mp_carentan.bsp` replaces the stock geometry
    /// and collision.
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

    /// The view kick's roll rides cmd.angles[2] into the drawn roll, with
    /// the wire's sign.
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

    #[test]
    fn view_muzzle_offsets_20_forward_4_right_3_down() {
        let cam_pos = Vec3::new(100.0, 200.0, 300.0);
        let forward = Vec3::X;
        let right = Vec3::Y;
        let up = Vec3::Z;
        let (pos, dir) = view_muzzle(cam_pos, forward, right, up);
        assert_eq!(pos, Vec3::new(120.0, 204.0, 297.0));
        assert_eq!(dir, forward);
    }

    /// A config holding a byte that is not UTF-8 (a retail config's
    /// Latin-1 `ö`) runs as Latin-1, at startup and as a CoD2 profile's,
    /// the profile's file not overwritten, and the `ö` survives vcod's
    /// write and read back. A UTF-8 file reads as UTF-8.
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
        load_profile_config(&mut shell, &Pk3Fs::empty(), &mut config);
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

    /// The gamestate's search path restart and `vid_restart` rebuild the
    /// UI through [`restart_ui`], which keeps the Internet and LAN lists.
    #[test]
    fn a_ui_restart_keeps_the_server_lists() {
        use frontend::browser::Source;
        let dir = tempfile::tempdir().unwrap();
        let fs = Pk3Fs::empty();
        let mut shell = console::shell::Shell::new();
        let mut ui = new_ui(&fs, dir.path(), "main", "");
        let addr = std::net::SocketAddrV4::new([10, 0, 0, 1].into(), 28960);
        ui.browser.list_server(Source::Internet, addr);
        restart_ui(&mut ui, &mut shell, &fs, dir.path(), "main");
        assert_eq!(ui.browser.listed(Source::Internet), vec![addr]);
    }

    /// What a `vid_restart` rebakes into uncompressed images: a latched
    /// `r_intensity` once applied, and `r_gamma` only while the latched
    /// `r_ignorehwgamma` is 1 (cod11-gamma.md 1, 4).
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
