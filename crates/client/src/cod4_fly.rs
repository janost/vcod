//! Loads a CoD4 map out of its zone and, for a session, its models, weapons, sounds and HUD. Images
//! without zone pixels load from `main/`'s iwds, which `fs` mounts.

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use vcod_cod4::assets::Assets;
use vcod_cod4::assets::model::XModel;
use vcod_cod4::hud::HudAssets;
use vcod_cod4::install::Install;
use vcod_cod4::install::startup_zones;
use vcod_cod4::map::{Map, stub_name};
use vcod_cod4::mapworld::{LightmapImages, to_mapworld};
use vcod_cod4::source::Cod4Source;
use vcod_cod4::walk::{Keep, walk_file};
use vcod_cod4::weapon_file::TextWeapon;
use vcod_cod4::zone_cache::ZoneCache;
use vcod_common::game_dir::Home;
use vcod_common::mapworld::MapWorld;
use vcod_common::material::MaterialLib;
use vcod_common::pk3::Pk3Fs;

use crate::cod4_audio::Cod4Sounds;
use crate::cod4_fx::Cod4Effects;

/// A watched session's sounds and effects.
pub type Av = (Cod4Sounds, Cod4Effects);
/// By model name, its surfaces' in their LOD's order; empty for a model without a mesh.
pub type Parts = HashMap<String, Vec<Part>>;

/// What an entity model's surface has beside its mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Part {
    /// `XSurface.partBits`, what a `hidePart` takes it off by.
    pub bits: [u32; 4],
    /// The surface types a mark finds on it; `None` takes no mark (0x625510, cod4-effects.md 21.1).
    pub marks: Option<u32>,
}
/// Files by path for the search path's overlay.
pub type OverlayFiles = Vec<(String, vcod_common::pk3::Overlay)>;

/// What a session draws and predicts a level's entities with.
#[derive(Default)]
pub struct LevelParts {
    /// By name, their materials in [`Cod4Map::materials`].
    pub models: HashMap<String, vcod_common::model::Model>,
    /// What hides and marks a model's surfaces, by model name.
    pub parts: Parts,
    /// The weapons asked for: world and projectile model names.
    pub weapons: HashMap<String, WeaponModels>,
    /// The player animtree and its clips. `None` in fly mode, or when no zone carries the tree.
    pub bodies: Option<vcod_cod4::anim::BodySource>,
    pub av: Option<Av>,
    /// `None` in fly mode.
    pub world: Option<Arc<crate::play::cod4_predict::Cod4World>>,
    /// Fly mode's comes from the map's script, a session's from its configstrings.
    pub look: crate::cod4_look::Cod4Look,
}

/// A loaded CoD4 map: the world, its materials and where the camera starts.
pub struct Cod4Map {
    pub bsp: MapWorld,
    pub materials: MaterialLib,
    /// The first `mp_tdm_spawn`'s origin and yaw, else the bounds' centre.
    pub spawn: ([f32; 3], f32),
    pub level: LevelParts,
    /// The map script's `ambientPlay` alias, which a server sends as configstring 821.
    pub ambient: Option<String>,
    /// The zones' loaded sounds as `.wav` files, for the search path's overlay.
    pub sound_files: OverlayFiles,
    /// Off the zones this load walked; `None` in fly mode.
    pub hud: Option<HudAssets>,
}

#[derive(Clone, Default)]
pub struct WeaponModels {
    /// `worldModel[0]`, what its item and a turret draw.
    pub world: Option<String>,
    /// `worldModel[16]` by a player's `weaponModel` (the camo): nothing on an empty slot
    /// (cod4-client-view.md 4.7).
    pub worlds: Vec<Option<String>>,
    pub projectile: Option<String>,
    pub view: Option<Arc<crate::cod4_viewmodel::ViewDef>>,
    /// A turret weapon's `animHorRotateInc` (`WeaponDef` +2004), the
    /// gunner's column step; 0 for the rest.
    pub rotate_inc: f32,
    /// A turret weapon's (`WeaponDef` +2032, +2028), under a held trigger.
    pub view_jitter: [f32; 2],
    /// `idleAnim` and `fireAnim`, which `CG_GetMG42Anims` makes a gun's anims 1 and 2
    /// (cod4-client-view.md 13).
    pub gun_anims: Option<[Arc<vcod_common::xanim::XAnim>; 2]>,
    /// The same clips as 1.7's sampler reads them, for the gun's `tag_weapon`.
    pub gun_parts: Option<[Arc<vcod_cod4::xanimcalc::Parts>; 2]>,
}

/// `weapon:<name>` names its `worldModel[0]`, `weapon:<name>#<slot>` an item's camo slot (none on
/// an empty one, where 1.7 drops the connection), `projectile:<name>` its `projectileModel`, any
/// other key itself.
pub fn visual_model(weapons: &HashMap<String, WeaponModels>, key: &str) -> Option<String> {
    Some(match key.split_once(':') {
        Some(("weapon", w)) => match w.split_once('#') {
            Some((w, slot)) => {
                let slot: usize = slot.parse().ok()?;
                weapons.get(w)?.worlds.get(slot)?.clone()?
            }
            None => weapons.get(w)?.world.clone()?,
        },
        Some(("projectile", w)) => weapons.get(w)?.projectile.clone()?,
        _ => key.to_string(),
    })
}

use vcod_cod4::net::flags::WEAPCLASS_TURRET;

/// The gamestate's model configstrings and its weapon list.
#[derive(Clone, Debug, Default)]
pub struct EntityAssets {
    pub models: Vec<String>,
    pub weapons: Vec<String>,
}

impl EntityAssets {
    /// Every name of `other` is in here.
    pub fn holds(&self, other: &EntityAssets) -> bool {
        let all = |have: &[String], want: &[String]| {
            let have: std::collections::HashSet<&String> = have.iter().collect();
            want.iter().all(|n| have.contains(n))
        };
        all(&self.models, &other.models) && all(&self.weapons, &other.weapons)
    }
}

/// Where `new` reads other files, `r` forgets every image it took off the last. One that reads the
/// same keeps the view weapon over a map change.
pub fn swap_fs(fs: &mut Pk3Fs, new: Pk3Fs, r: Option<&mut crate::renderer::Renderer>) {
    if let Some(r) = r
        && !fs.reads_same(&new)
    {
        r.forget_images();
    }
    *fs = new;
}

/// What the joined server sets of a level's search path, or the player's
/// own mod with no list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerPath {
    pub fs_game: Option<String>,
    pub iwds: vcod_common::pk3::ServerPaks,
}

impl ServerPath {
    /// `fs_game` alone.
    pub fn of_mod(fs_game: Option<&str>) -> Self {
        ServerPath {
            fs_game: fs_game.map(str::to_string),
            ..Self::default()
        }
    }

    /// `install` under this path.
    pub fn over(&self, install: Install) -> Install {
        install
            .with_fs_game(self.fs_game.as_deref())
            .with_iwds(&self.iwds)
    }
}

/// The install's `main/*.iwd`, and under `fs_game` (`mods/<name>`) the level's `usermaps/<map>/`
/// and the mod's over them ([`Install::iwd_dirs`]).
pub fn open_fs(home: &Home, fs_game: Option<&str>, map: Option<&str>) -> Result<Pk3Fs> {
    open_level_fs(home, &ServerPath::of_mod(fs_game), map)
}

/// [`open_fs`] on a server ([`Install::open_iwds`]).
pub fn open_level_fs(home: &Home, at: &ServerPath, map: Option<&str>) -> Result<Pk3Fs> {
    vcod_common::iwi::load_wavelet_tables(home.install());
    match Install::at(home.clone()) {
        Some(i) => at.over(i).with_map(map).open_iwds(),
        None => Pk3Fs::open_dirs(
            vcod_common::game::Game::Cod4,
            home.layer("main"),
            None,
            false,
        ),
    }
    .with_context(|| format!("cannot open the iwds in {}", home.install().display()))
}

/// `zone/english/<map>.ff` or a usermap's; a list `ents` naming none loads fly mode ([`Mode::of`]).
/// An `fs_game`'s `mod.ff` wins over the map's and `common_mp`'s assets (cod4-fastfile.md 13).
#[cfg(any(test, feature = "testing"))]
pub fn load(home: &Home, fs_game: Option<&str>, map: &str, ents: &EntityAssets) -> Result<Cod4Map> {
    load_from(
        home,
        &ServerPath::of_mod(fs_game),
        map,
        Mode::of(ents),
        None,
        None,
    )
}

/// What every level's load walks whatever its map. A join walks them while it waits for the
/// gamestate ([`walk_stock`]).
pub struct StockZones {
    common: Arc<Assets>,
    sound: Vec<Arc<Assets>>,
}

/// The client's zones, shared by every load (docs/dev/assets.md). Off in the unit tests, whose
/// loads run side by side under one memory cap.
pub static ZONES: ZoneCache = ZoneCache::new(!cfg!(test));

/// `<map>_load.ff` walked, and its `$levelbriefing` image name: the connect screen's levelshot.
pub struct LoadZone {
    walked: vcod_cod4::walk::WalkedFile,
    pub levelshot: Option<String>,
}

/// `None` when the map has no such zone or it does not walk.
pub fn walk_load_zone(home: &Home, fs_game: Option<&str>, map: &str) -> Option<LoadZone> {
    let install = Install::at(home.clone())?
        .with_fs_game(fs_game)
        .with_map(Some(map));
    let f = install.zone_file("english", &format!("{map}_load"))?;
    let walked = walk_file(&f.path, Keep::None)
        .inspect_err(|e| log::warn!("cod4: {}: {e:#}", f.path.display()))
        .ok()?;
    let a = &walked.assets;
    let levelshot = a
        .materials
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case("$levelbriefing"))
        .and_then(|m| vcod_cod4::hud::colour_image(a, m))
        .map(|c| c.image);
    Some(LoadZone { walked, levelshot })
}

/// Each zone on a thread of its own, or as [`ZONES`] kept it.
pub fn walk_stock(home: &Home) -> Result<StockZones> {
    walk_stock_in(&ZONES, home)
}

/// [`walk_stock`] through `cache`.
fn walk_stock_in(cache: &ZoneCache, home: &Home) -> Result<StockZones> {
    let install = Install::at(home.clone()).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            home.install().display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let names: Vec<&str> = std::iter::once("common_mp").chain(sound_zones()).collect();
    let mut walked = vcod_common::laps::par_map(&names, |name| {
        let path = install.zone("english", name);
        let walk = || walk_file(&path, Keep::All);
        Ok(cache.walked(&path, Keep::All, walk)?.assets)
    })
    .into_iter()
    .collect::<Result<Vec<_>>>()?;
    let sound = walked.split_off(1);
    let common = walked.pop().expect("common_mp walked");
    Ok(StockZones { common, sound })
}

/// What a level loads besides its world.
#[derive(Clone, Copy, Debug)]
pub enum Mode<'a> {
    /// The free camera: the map's own effects, sounds and script fog only.
    Fly,
    /// A watched or played session, which draws `ents`.
    Session(&'a EntityAssets),
}

impl<'a> Mode<'a> {
    /// [`Mode::Fly`] when `ents` names nothing, as [`load`] reads it.
    #[cfg(any(test, feature = "testing"))]
    pub fn of(ents: &'a EntityAssets) -> Self {
        if ents.models.is_empty() && ents.weapons.is_empty() {
            Mode::Fly
        } else {
            Mode::Session(ents)
        }
    }
}

/// `stock` and `load` (the map's `_load` zone) are walked here when the caller has not walked them;
/// what [`ZONES`] holds from the last level is not walked again.
pub fn load_from(
    home: &Home,
    at: &ServerPath,
    map: &str,
    mode: Mode,
    stock: Option<StockZones>,
    load: Option<LoadZone>,
) -> Result<Cod4Map> {
    load_from_in(&ZONES, home, at, map, mode, stock, load)
}

/// [`load_from`] through `cache`.
fn load_from_in(
    cache: &ZoneCache,
    home: &Home,
    at: &ServerPath,
    map: &str,
    mode: Mode,
    stock: Option<StockZones>,
    load: Option<LoadZone>,
) -> Result<Cod4Map> {
    let mut laps = vcod_common::laps::Laps::new(format!("cod4 map {map}"));
    let (install, mut m, zones) = walk_level(cache, home, at, map, stock, &mut laps)?;
    let ambient = map_ambient(&zones.map, map);
    let mut src = Cod4Source::open(&install)?;
    let (mut level, hud, sound_files) = level_assets(
        &mut m,
        &zones,
        map,
        mode,
        at.fs_game.as_deref(),
        &src,
        &mut laps,
    )?;
    // A model's stub set left unresolved reads prepass key 3, no `floatZ`, which keeps the entity
    // out of the depth prepass (cod4-client-perf.md 37).
    m.resolve_material_orders(&zones.by_priority());
    let (bsp, spawn) = build_level(
        &install, map, &m, zones, &mut src, &mut level, load, &mut laps,
    )?;
    laps.finish();
    Ok(Cod4Map {
        bsp,
        materials: vcod_cod4::materials::material_lib(&m),
        spawn,
        level,
        ambient,
        sound_files,
        hud,
    })
}

struct LevelZones {
    map: Arc<Assets>,
    /// [`Install::is_stock_zone`] of the map's.
    stock_map: bool,
    common: Arc<Assets>,
    sound: Vec<Arc<Assets>>,
    mod_zone: Option<Arc<Assets>>,
}

impl LevelZones {
    /// Highest priority first: the mod's, the map's, `common_mp`'s.
    fn by_priority(&self) -> Vec<&Assets> {
        self.mod_zone
            .iter()
            .chain([&self.map, &self.common])
            .map(|z| &**z)
            .collect()
    }
}

/// The map with its materials' order keys resolved, and the zones walked or taken from `cache`,
/// which then keeps only these.
fn walk_level(
    cache: &ZoneCache,
    home: &Home,
    at: &ServerPath,
    map: &str,
    stock: Option<StockZones>,
    laps: &mut vcod_common::laps::Laps,
) -> Result<(Install, Map, LevelZones)> {
    let install = at
        .over(Install::at(home.clone()).with_context(|| {
            format!(
                "{} has no zone/ directory: {}",
                home.install().display(),
                vcod_common::game_dir::INSTALL_HINT
            )
        })?)
        .with_map(Some(map));
    report_load(0.05)?;
    let (map_zone, stock) = std::thread::scope(|s| {
        let stock = match stock {
            Some(z) => Ok(z),
            None => vcod_common::laps::joined(s.spawn(|| walk_stock_in(cache, home))),
        };
        (map_zone(cache, &install, map), stock)
    });
    let (mut m, walked) = map_zone?;
    let StockZones { common, sound } = stock?;
    laps.lap("map and stock zones");
    report_load(0.6)?;
    let mod_zone = install
        .mod_zone()
        .map(|path| {
            let walk = || walk_file(&path, Keep::All);
            anyhow::Ok(cache.walked(&path, Keep::All, walk)?.assets)
        })
        .transpose()?;
    let used: Vec<&Arc<Assets>> = [&walked, &common]
        .into_iter()
        .chain(&sound)
        .chain(&mod_zone)
        .collect();
    // A load called off leaves the cache to the one started after it.
    report_load(0.6)?;
    cache.keep(&used);
    let zones = LevelZones {
        map: walked,
        stock_map: install.is_stock_zone(map),
        common,
        sound,
        mod_zone,
    };
    m.resolve_static_models(&zones.by_priority())?;
    // stub technique sets' keys for 1.7's material order (cod4-world.md 12)
    m.resolve_material_orders(&zones.by_priority());
    Ok((install, m, zones))
}

fn map_zone(cache: &ZoneCache, install: &Install, map: &str) -> Result<(Map, Arc<Assets>)> {
    let path = install.zone_path("english", map)?;
    let walk = || Map::walk_zone(&path, map, Keep::All);
    let a = cache.walked(&path, Keep::All, walk)?.assets;
    let m = Map::from_assets(&a).with_context(|| map.to_string())?;
    Ok((m, a))
}

/// The weapon files and `ragdoll.cfg` read off `src`'s iwds.
fn level_assets(
    m: &mut Map,
    zones: &LevelZones,
    map: &str,
    mode: Mode,
    fs_game: Option<&str>,
    src: &Cod4Source,
    laps: &mut vcod_common::laps::Laps,
) -> Result<(LevelParts, Option<HudAssets>, OverlayFiles)> {
    let by_priority = zones.by_priority();
    // the maps after the first release carry their vision set in their zone
    let mut visions = vcod_cod4::look::visions(&zones.common.raw_files);
    visions.extend(vcod_cod4::look::visions(&zones.map.raw_files));
    let Mode::Session(ents) = mode else {
        let fog = vcod_cod4::look::map_fog(&zones.map.raw_files, map);
        let (av, sound_files) = sound_and_fx(m, &by_priority, map, &zones.sound, &[])?;
        let level = LevelParts {
            av: Some(av),
            look: crate::cod4_look::Cod4Look::fly(visions, map, fog),
            ..Default::default()
        };
        return Ok((level, None, sound_files));
    };
    let mut hud = hud_assets(zones);
    laps.lap("hud assets");
    // Under a mod the weapons come off its files (cod4-fastfile.md 13).
    let fs = src.iwds();
    let weapon_files = match fs_game {
        Some(_) => {
            let names = by_priority.iter().flat_map(|a| &a.weapons);
            let names = names.filter(|w| !w.name.starts_with(','));
            let names = names.map(|w| w.name.clone());
            let mut files = vcod_cod4::weapon_file::load_overlay(fs, fs, names);
            settle_names(&mut files, &by_priority, &ents.weapons);
            files
        }
        None => Vec::new(),
    };
    let (models, weapons, parts) = entity_models(m, &by_priority, &weapon_files, ents);
    laps.lap("entity models");
    let bodies = vcod_cod4::anim::BodySource::from_zones(&by_priority, models.clone())
        .inspect_err(|e| log::warn!("cod4: player anims: {e:#}, players stay unposed"))
        .ok();
    laps.lap("player anims");
    hud.overlay_weapon_files(&weapon_files);
    let (av, sound_files) = sound_and_fx(m, &by_priority, map, &zones.sound, &weapon_files)?;
    laps.lap("sound and fx");
    let world = crate::play::cod4_predict::Cod4World::from_assets(&zones.map, &by_priority)
        .inspect_err(|e| log::warn!("cod4: clip map: {e:#}, no prediction"))
        .ok()
        .map(|mut w| {
            w.overlay_weapon_files(&weapon_files);
            if !w.read_ragdoll(fs) {
                log::warn!("cod4: no ragdoll.cfg, corpses keep their death anims");
            }
            Arc::new(w)
        });
    let level = LevelParts {
        models,
        parts,
        weapons,
        bodies,
        av: Some(av),
        world,
        look: crate::cod4_look::Cod4Look::new(visions),
    };
    Ok((level, Some(hud), sound_files))
}

/// The zones join `src`; the light grid traces through the level's clip map.
fn build_level(
    install: &Install,
    map: &str,
    m: &Map,
    zones: LevelZones,
    src: &mut Cod4Source,
    level: &mut LevelParts,
    load: Option<LoadZone>,
    laps: &mut vcod_common::laps::Laps,
) -> Result<(MapWorld, ([f32; 3], f32))> {
    laps.lap("clip map");
    report_load(0.85)?;
    // the static models' light grid samples trace through the clip map
    let clip = match &level.world {
        Some(w) => Some(w.clip.clone()),
        None => vcod_cod4::collision::ClipMap::from_zones(&zones.map, &zones.by_priority())
            .inspect_err(|e| log::warn!("cod4: clip map: {e:#}, grid corners untraced"))
            .ok()
            .map(Arc::new),
    };
    // Whether the clip map blocks sight between two points.
    let blocked = Arc::new(move |a: [f32; 3], b: [f32; 3]| {
        clip.as_ref()
            .is_some_and(|c| vcod_cod4::lightgrid::blocked(c, a, b))
    });
    if let Some((_, fx)) = &mut level.av {
        fx.light = vcod_cod4::mapworld::effect_light(m, blocked.clone());
    }
    // each light def's attenuation image, by def name
    let assets = &zones.map;
    let light_def_images: HashMap<String, String> = assets
        .light_defs
        .iter()
        .filter_map(|d| {
            let img = &assets.images[d.image?.index()];
            Some((d.name.clone(), img.name.trim_start_matches(',').to_string()))
        })
        .collect();
    src.add_zone_flagged(zones.map, vcod_cod4::install::zone_flags::MAP);
    if let Some(z) = zones.mod_zone {
        src.add_zone_flagged(z, vcod_cod4::install::zone_flags::MOD);
    }
    // Only the zone's assets are kept; the connect screen read its image
    // off the walk (`walk_load_zone`).
    load_zone(install, map, src, load);
    laps.lap("load zone");
    let bsp = build_world(map, m, src, blocked, &light_def_images, laps)?;
    let spawn = m
        .entities
        .iter()
        .find(|e| {
            e.iter()
                .any(|(k, v)| k == "classname" && v == "mp_tdm_spawn")
        })
        .and_then(|e| {
            let get = |key: &str| e.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
            let origin = vcod_common::bsp::parse_vec3(get("origin")?)?;
            let yaw = get("angles")
                .and_then(|a| a.split_whitespace().nth(1)?.parse().ok())
                .unwrap_or(0.0);
            Some((origin, yaw))
        })
        .unwrap_or_else(|| ([0, 1, 2].map(|k| (m.mins[k] + m.maxs[k]) * 0.5), 0.0));
    Ok((bsp, spawn))
}

/// `light_def_images` is each light def's attenuation image by def name; the grid's sight traces
/// through `clip`.
fn build_world(
    map: &str,
    m: &Map,
    src: &Cod4Source,
    blocked: Arc<
        impl Fn([f32; 3], [f32; 3]) -> bool + Send + Sync + std::panic::RefUnwindSafe + 'static,
    >,
    light_def_images: &HashMap<String, String>,
    laps: &mut vcod_common::laps::Laps,
) -> Result<MapWorld> {
    let lightmaps = m
        .lightmaps
        .iter()
        .enumerate()
        .map(|(i, [p, s])| {
            let image = |n: &Option<String>| {
                let n = n
                    .as_deref()
                    .with_context(|| format!("lightmap {i} lacks an image"))?;
                src.image(n)
            };
            Ok(LightmapImages {
                primary: image(p)?,
                secondary: image(s)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    laps.lap("lightmap images");
    let (mut bsp, _) = to_mapworld(m, &lightmaps).with_context(|| map.to_string())?;
    laps.lap("mapworld");
    bsp.model_lighting = vcod_cod4::mapworld::model_lighting(m, &*blocked);
    bsp.entity_lighting = vcod_cod4::mapworld::entity_lighter(m, blocked);
    laps.lap("lighting");
    bsp.reflection_probes = reflection_probes(src, m);
    bsp.outdoor = outdoor(src, m)
        .inspect_err(|e| log::warn!("cod4: rain and snow fall through roofs: {e:#}"))
        .ok();
    bsp.model_lights = vcod_cod4::mapworld::model_lights(m, &|def| {
        let name = light_def_images.get(def)?;
        attenuation_row(src, name)
            .inspect_err(|e| log::warn!("cod4: light def {def}'s attenuation {name}: {e:#}"))
            .ok()
    });
    laps.lap("probes, lights");
    Ok(bsp)
}

/// The HUD reads no bulk data, so zones walked keeping it give the same.
fn hud_assets(zones: &LevelZones) -> HudAssets {
    let mut out = stock_hud(zones);
    out.add(&zones.map, zones.stock_map);
    if let Some(m) = &zones.mod_zone {
        out.add(m, false);
    }
    out
}

/// The stock zones' share of [`hud_assets`] and the walks it was built of.
static STOCK_HUD: Mutex<Option<(Vec<Weak<Assets>>, HudAssets)>> = Mutex::new(None);

/// Built once for as long as [`ZONES`] hands out the same walks.
fn stock_hud(zones: &LevelZones) -> HudAssets {
    let stock: Vec<&Arc<Assets>> = std::iter::once(&zones.common).chain(&zones.sound).collect();
    let mut kept = STOCK_HUD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((of, hud)) = &*kept
        && stock
            .iter()
            .map(|z| Arc::as_ptr(z))
            .eq(of.iter().map(Weak::as_ptr))
    {
        return hud.clone();
    }
    let by_name: HashMap<&str, &Arc<Assets>> = std::iter::once("common_mp")
        .chain(sound_zones())
        .zip(stock.iter().copied())
        .collect();
    let mut out = HudAssets::default();
    for name in vcod_cod4::hud::hud_zones() {
        match by_name.get(name) {
            Some(a) => out.add(a, true),
            None => log::warn!("cod4 hud: {name} was not walked"),
        }
    }
    *kept = Some((stock.into_iter().map(Arc::downgrade).collect(), out.clone()));
    out
}

/// [`load_from`] for a session, with the HUD zones `Cod4Client::prewarm` would read after it.
pub fn load_with_hud(
    home: &Home,
    at: &ServerPath,
    map: &str,
    ents: &EntityAssets,
    stock: Option<StockZones>,
    load: Option<LoadZone>,
) -> Result<(Cod4Map, crate::cod4_hud::LevelZones)> {
    let mut m = load_from(home, at, map, Mode::Session(ents), stock, load)?;
    let t0 = std::time::Instant::now();
    let z = crate::cod4_hud::Cod4Hud::read_level(home, map, at, m.hud.take());
    vcod_common::laps::span(t0, || "cod4 hud".into());
    Ok((m, z))
}

/// Told what [`load`] has loaded, answers whether it goes on.
type LoadReport = Box<dyn Fn(f32) -> bool>;

thread_local! {
    static LOAD_REPORT: std::cell::RefCell<Option<LoadReport>> =
        const { std::cell::RefCell::new(None) };
}

/// What this thread's [`load`] calls with the fraction it has loaded. Its no fails the load with
/// `conn::Cancelled`.
pub fn set_load_report(f: Option<LoadReport>) {
    LOAD_REPORT.with(|r| *r.borrow_mut() = f);
}

fn report_load(f: f32) -> Result<()> {
    let go_on = LOAD_REPORT.with(|r| r.borrow().as_ref().is_none_or(|r| r(f)));
    match go_on {
        true => Ok(()),
        false => Err(vcod_cod4::net::conn::Cancelled.into()),
    }
}

/// `<map>_load.ff` walked into `src` with the load flags, over every other zone (cod4-fastfile.md
/// 13). Returns its `$levelbriefing` image name once that decodes.
fn load_zone(
    install: &Install,
    map: &str,
    src: &mut Cod4Source,
    walked: Option<LoadZone>,
) -> Option<String> {
    let walked = match walked {
        Some(z) => z.walked,
        None => {
            let f = install.zone_file("english", &format!("{map}_load"))?;
            walk_file(&f.path, Keep::None)
                .inspect_err(|e| log::warn!("cod4: {}: {e:#}", f.path.display()))
                .ok()?
        }
    };
    src.add_zone_flagged(walked.assets, vcod_cod4::install::zone_flags::LOAD);
    let name = src.material_image("$levelbriefing")?;
    src.image(&name)
        .inspect_err(|e| log::warn!("cod4: {map}'s loading screen {name}: {e:#}"))
        .ok()?;
    Some(name)
}

/// A light def's attenuation image's first row, RGBA (cod4-world.md 3.5).
fn attenuation_row(src: &Cod4Source, name: &str) -> Result<Vec<[u8; 4]>> {
    let img = src.image(name)?;
    let vcod_common::assets::ImageData::Rgba8(px) = img.data else {
        anyhow::bail!("a compressed attenuation image");
    };
    Ok(px
        .as_chunks::<4>()
        .0
        .iter()
        .take(img.width as usize)
        .copied()
        .collect())
}

/// The zone's `$outdoor` (cod4-effects.md 13.1).
fn outdoor(src: &Cod4Source, m: &Map) -> Result<vcod_common::mapworld::OutdoorMap> {
    use vcod_common::mapworld::OutdoorMap;
    let name = m.outdoor_image.as_deref().context("no outdoor image")?;
    let img = src.image(name)?;
    let vcod_common::assets::ImageData::Rgba8(px) = img.data else {
        anyhow::bail!("a compressed outdoor image");
    };
    let [w, h, _] = OutdoorMap::SIZE;
    anyhow::ensure!(
        (img.width, img.height) == (w, h),
        "an outdoor image of {}x{}",
        img.width,
        img.height
    );
    let [mins, maxs] = m.outdoor_box.map(glam::Vec3::from);
    Ok(OutdoorMap {
        mins,
        maxs,
        heights: px.iter().step_by(4).copied().collect(),
    })
}

/// In the map's probe order; one that does not decode reads black (`cod4-world.md` 9.7).
fn reflection_probes(src: &Cod4Source, m: &Map) -> Vec<vcod_common::mapworld::ProbeCube> {
    m.reflection_probes
        .iter()
        .map(|name| {
            let faces = name
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("a probe without an image"))
                .and_then(|n| src.zone_cube(n));
            match faces {
                Ok(faces) => vcod_common::mapworld::ProbeCube {
                    size: faces[0][0].width,
                    faces: faces
                        .into_iter()
                        .map(|f| {
                            f.into_iter()
                                .map(|l| match l.data {
                                    vcod_common::assets::ImageData::Rgba8(px) => px,
                                    _ => unreachable!("decode_zone_cube decodes RGBA"),
                                })
                                .collect()
                        })
                        .collect(),
                },
                Err(e) => {
                    log::warn!("cod4: reflection probe {name:?}: {e:#}");
                    vcod_common::mapworld::ProbeCube::default()
                }
            }
        })
        .collect()
}

/// The map script's `ambientPlay` alias.
fn map_ambient(a: &Assets, map: &str) -> Option<String> {
    a.raw_files
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(&format!("maps/mp/{map}.gsc")))
        .and_then(|r| crate::play::cod2_sound::script_ambient(&vcod_common::text::latin1(&r.data)))
}

/// Fly mode starts a minute into the level, so the smoke and dust stand as a joining client sees
/// them.
const FLY_LEVEL_MS: i32 = 60_000;

/// Fly mode's sounds and effects, a session's without a server (cod4-effects.md 11, cod4-sound.md).
pub struct FlyAv {
    sounds: Cod4Sounds,
    effects: Cod4Effects,
    ambient: Option<String>,
    started: bool,
    /// The map's vision set, which the frame hands the renderer.
    pub look: crate::cod4_look::Cod4Look,
}

impl FlyAv {
    pub fn new(
        (sounds, effects): Av,
        ambient: Option<String>,
        look: crate::cod4_look::Cod4Look,
    ) -> FlyAv {
        FlyAv {
            sounds,
            effects,
            ambient,
            started: false,
            look,
        }
    }

    /// `now` is on the fx clock, seconds. The first frame starts the ambience, settled as at
    /// [`FLY_LEVEL_MS`].
    pub fn frame(
        &mut self,
        fs: &Pk3Fs,
        audio: &mut crate::audio::AudioSystem,
        fx: &mut crate::fx::sim::FxSystem,
        now: f64,
    ) {
        if !self.started {
            self.started = true;
            if let Some(t) = self.sounds.take_table() {
                audio.set_cod4_aliases(t);
            }
            if let Some(all) = self.effects.take_effects() {
                for (k, v) in all {
                    fx.insert(&k, v);
                }
            }
            audio.crossfade_ambient(fs, "", self.ambient.as_deref(), 0);
        }
        let mut sounds = self.effects.start_ambience(fx, fs, (FLY_LEVEL_MS, now));
        sounds.extend(self.effects.run_loops(fx, fs, now));
        audio.play_fx(fs, sounds);
        let loops = crate::cod4_audio::loop_sounds(
            &[],
            &|_| String::new(),
            &self.effects.client_sounds,
            &crate::play::cod4::origin_of,
        );
        audio.set_loop_aliases(fs, &loops);
    }
}

/// What a 1.7 client loads ahead of an MP map that carries sound (cod4-handshake.md 1).
fn sound_zones() -> impl Iterator<Item = &'static str> {
    startup_zones(&["ui_mp", "common_mp"])
}

/// `cod2_tracer::COD4`'s material.
const TRACER_MATERIAL: &str = crate::fx::cod2_tracer::COD4.material;

/// `weapon_files` are a mod's, over the zones'. The effects' materials join the map's, the loaded
/// sounds come back as overlay files.
fn sound_and_fx(
    m: &mut Map,
    zones: &[&Assets],
    map: &str,
    sound_zones: &[Arc<Assets>],
    weapon_files: &[(String, TextWeapon)],
) -> Result<(Av, OverlayFiles)> {
    let mut set = vcod_cod4::sound::SoundSet::default();
    for z in sound_zones {
        set.add(z);
        // The tracer's beam (`CG_RegisterGraphics`' `gfx_tracer`,
        // cod4-effects.md 12) lives in `localized_common_mp`.
        if let Some(i) = z.materials.iter().position(|mt| mt.name == TRACER_MATERIAL) {
            m.add_material(z, vcod_cod4::assets::Id::new(i));
        }
    }
    // The map's own lists last: a later zone's list replaces an earlier's.
    for a in zones.iter().rev() {
        set.add(a);
    }
    let files = crate::cod4_audio::overlay_files(&set);
    let weapons = Arc::new(crate::cod4_audio::weapons_from(zones, weapon_files));
    let sounds = Cod4Sounds::new(&set, weapons.clone());
    let effects = Cod4Effects::new(zones, weapons, map);
    // Every effect's materials, whole in a zone, for the fx draw.
    for a in zones {
        for fx in a.fx.iter().filter(|f| !f.name.starts_with(',')) {
            for e in &fx.elems {
                for v in &e.visuals {
                    use vcod_cod4::assets::fx::FxVisual;
                    let mut add = |id: vcod_cod4::assets::Id<_>| {
                        let whole = !a.materials[id.index()].name.starts_with(',');
                        whole.then(|| m.add_material(a, id))
                    };
                    match v {
                        FxVisual::Material(Some(id)) => drop(add(*id)),
                        FxVisual::Mark([on_model, Some(id)]) => {
                            let on_model = on_model.and_then(&mut add);
                            let pair = add(*id).map(|i| (i, on_model));
                            if let Some(p) = pair.filter(|p| !m.mark_materials.contains(p)) {
                                m.mark_materials.push(p);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    // the signs over heads and the waypoints, which a script names (cod4-hud.md 17.3)
    for a in zones
        .iter()
        .copied()
        .chain(sound_zones.iter().map(|z| &**z))
    {
        for (i, mt) in a.materials.iter().enumerate() {
            if mt.in_scene() && !mt.name.starts_with(',') {
                m.add_material(a, vcod_cod4::assets::Id::new(i));
            }
        }
    }
    Ok(((sounds, effects), files))
}

/// [`load_bodies`]' entity models, weapons and bodies.
#[cfg(test)]
pub(crate) type Bodies = (
    HashMap<String, vcod_common::model::Model>,
    HashMap<String, WeaponModels>,
    vcod_cod4::anim::BodySource,
);

/// A session's entity models, weapons and bodies without the world, for the replay gate.
#[cfg(test)]
pub fn load_bodies(home: &Home, map: &str, ents: &EntityAssets) -> Result<Bodies> {
    let install = Install::at(home.clone()).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            home.install().display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let (mut m, walked) = Map::load(&install, "english", map)?;
    let path = install.zone("english", "common_mp");
    let common = walk_file(&path, Keep::All)?;
    let zones: [&Assets; 2] = [&walked.assets, &common.assets];
    let (models, weapons, _) = entity_models(&mut m, &zones, &[], ents);
    let src = vcod_cod4::anim::BodySource::from_zones(&zones, models.clone())?;
    Ok((models, weapons, src))
}

/// As [`load`] builds them, without the world, for the replay gate.
#[cfg(test)]
pub fn load_av(home: &Home, map: &str) -> Result<(Av, OverlayFiles)> {
    let install = Install::at(home.clone()).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            home.install().display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let (mut m, walked) = Map::load(&install, "english", map)?;
    let StockZones { common, sound } = walk_stock(home)?;
    sound_and_fx(&mut m, &[&walked.assets, &common], map, &sound, &[])
}

/// As [`load`] builds them, without the world, for the gate.
#[cfg(test)]
pub fn load_fly_av(home: &Home, map: &str) -> Result<(FlyAv, OverlayFiles)> {
    let install = Install::at(home.clone()).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            home.install().display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let (mut m, walked) = Map::load(&install, "english", map)?;
    let StockZones { common, sound } = walk_stock(home)?;
    let (av, files) = sound_and_fx(&mut m, &[&walked.assets, &common], map, &sound, &[])?;
    let look = crate::cod4_look::Cod4Look::default();
    Ok((
        FlyAv::new(av, map_ambient(&walked.assets, map), look),
        files,
    ))
}

/// The prediction world alone, for the replay gate.
#[cfg(test)]
pub fn load_world(home: &Home, map: &str) -> Result<crate::play::cod4_predict::Cod4World> {
    let install = Install::at(home.clone()).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            home.install().display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let (_, walked) = Map::load(&install, "english", map)?;
    let path = install.zone("english", "common_mp");
    let common = walk_file(&path, Keep::None)?;
    let mut w = crate::play::cod4_predict::Cod4World::from_assets(
        &walked.assets,
        &[&walked.assets, &common.assets],
    )?;
    if let Ok(fs) = open_fs(home, None, Some(map)) {
        w.read_ragdoll(&fs);
    }
    Ok(w)
}

/// A mod's `files` (cod4-fastfile.md 13) with every model, clip and effect they name spelled as the
/// first of `zones` holding it spells it. A name no zone holds stays the zone weapon's, or nothing
/// without one, and is logged for a weapon of `listed`. The zone's gun keeps its `hideTags`.
fn settle_names(files: &mut [(String, TextWeapon)], zones: &[&Assets], listed: &[String]) {
    fn held<'a>(names: impl Iterator<Item = &'a String>) -> HashMap<String, &'a str> {
        let mut out = HashMap::new();
        for n in names.filter(|n| !n.starts_with(',')) {
            out.entry(n.to_ascii_lowercase()).or_insert(n.as_str());
        }
        out
    }
    let models = held(zones.iter().flat_map(|a| &a.xmodels).map(|x| &x.name));
    let clips = held(zones.iter().flat_map(|a| &a.xanims).map(|x| &x.name));
    let effects = held(zones.iter().flat_map(|a| &a.fx).map(|f| &f.name));
    for (name, t) in files {
        let stock = zones.iter().find_map(|a| zone_weapon(a, name));
        let listed = listed.iter().any(|w| w.eq_ignore_ascii_case(name));
        let pick = |file: &str, held: &HashMap<String, &str>, stock: Option<&String>| {
            if let Some(n) = held.get(&file.to_ascii_lowercase()) {
                return Some(n.to_string());
            }
            if listed && stock.is_none_or(|s| !s.eq_ignore_ascii_case(file)) {
                log::warn!("cod4: weapons/mp/{name}: no zone holds {file}");
            }
            stock.cloned()
        };
        t.effects = (t.effects.iter())
            .filter_map(|(&k, f)| {
                let stock = stock.as_ref().and_then(|s| s.effects.get(k));
                Some((k, pick(f, &effects, stock)?))
            })
            .collect();
        t.models = (t.models.iter())
            .filter_map(|(&k, f)| {
                let stock = stock.as_ref().and_then(|s| s.models.get(k));
                Some((k, pick(f, &models, stock)?))
            })
            .collect();
        let gun = |t: &TextWeapon| {
            let gun = t.model_lists.get("gunModel")?.first()?.as_ref()?;
            Some(gun.to_ascii_lowercase())
        };
        let named = gun(t);
        for (k, slots) in &mut t.model_lists {
            for (i, slot) in slots.iter_mut().enumerate() {
                let stock = (stock.as_ref()).and_then(|s| s.model_lists.get(k)?.get(i)?.as_ref());
                *slot = slot.as_ref().and_then(|f| pick(f, &models, stock));
            }
        }
        if let Some(stock) = stock.as_ref().filter(|_| gun(t) != named) {
            t.hide_tags = stock.hide_tags.clone();
        }
        for (i, slot) in t.weapon.xanims.iter_mut().enumerate() {
            let stock = (stock.as_ref()).and_then(|s| s.weapon.xanims.get(i)?.as_ref());
            *slot = (slot.as_ref().filter(|f| !f.is_empty())).and_then(|f| pick(f, &clips, stock));
        }
    }
}

fn zone_weapon(a: &Assets, name: &str) -> Option<TextWeapon> {
    let mut weapons = a.weapons.iter();
    let w = weapons.find(|d| d.name.eq_ignore_ascii_case(name))?;
    Some(TextWeapon::of_zone(a, w))
}

/// `weapon_files`, a mod's, go over the zones' weapons. The first of `zones` holding a model or
/// weapon whole, not as a stub, wins. The models' materials join the map's.
fn entity_models(
    m: &mut Map,
    zones: &[&Assets],
    weapon_files: &[(String, TextWeapon)],
    ents: &EntityAssets,
) -> (
    HashMap<String, vcod_common::model::Model>,
    HashMap<String, WeaponModels>,
    Parts,
) {
    let mut models: HashMap<String, vcod_common::model::Model> = HashMap::new();
    let mut parts = Parts::new();
    let mut weapons = HashMap::new();
    let mut clips = HashMap::new();
    let model_name = |a: &Assets, id: vcod_cod4::assets::Id<_>| {
        let x: &XModel = &a.xmodels[id.index()];
        stub_name(&x.name).to_string()
    };
    for w in &ents.weapons {
        let zone;
        let file = weapon_files.iter().find(|(n, _)| n.eq_ignore_ascii_case(w));
        let named = match file {
            Some((_, t)) => t,
            None => match zones.iter().find_map(|a| zone_weapon(a, w)) {
                Some(t) => {
                    zone = t;
                    &zone
                }
                None => continue,
            },
        };
        let def = &named.weapon;
        let worlds = named.model_lists.get("worldModel").cloned();
        let worlds = worlds.unwrap_or_default();
        let world = worlds.first().cloned().flatten();
        let projectile = named.models.get("projectileModel").cloned();
        let view = view_def(m, named, zones, &mut clips);
        let gun_clips = (def.weap_class() == WEAPCLASS_TURRET)
            .then(|| {
                let mut anim = |n: usize| {
                    let name = def.xanims.get(n).cloned().flatten()?;
                    decode_clip(zones, &mut clips, &name)
                };
                Some([anim(1)?, anim(3)?])
            })
            .flatten();
        let gun_anims = gun_clips
            .as_ref()
            .map(|c| c.each_ref().map(|c| c.0.clone()));
        let gun_parts = gun_clips.map(|c| c.map(|c| c.1));
        weapons.insert(
            w.clone(),
            WeaponModels {
                world: world.clone(),
                worlds,
                projectile: projectile.clone(),
                view,
                rotate_inc: def.anim_hor_rotate_inc(),
                view_jitter: {
                    let (horiz, vert) = def.view_jitter();
                    [vert, horiz]
                },
                gun_anims,
                gun_parts,
            },
        );
    }
    // The effects' model elements draw as entity models too
    // (`FX_DrawElem_Model`, cod4-effects.md 9).
    let fx_models = zones.iter().flat_map(|a| {
        a.fx.iter()
            .flat_map(|f| &f.elems)
            .flat_map(|e| &e.visuals)
            .filter_map(move |v| match v {
                vcod_cod4::assets::fx::FxVisual::Model(Some(id)) => Some(model_name(a, *id)),
                _ => None,
            })
    });
    // The map's dynamic entities draw as entity models (`vcod_cod4::dynent`).
    let dynents = zones
        .iter()
        .flat_map(|a| vcod_cod4::dynent::model_names(a))
        .chain(fx_models);
    let wanted = ents.models.iter().cloned().chain(dynents).chain(
        weapons
            .values()
            .flat_map(|w| {
                let v = w.view.as_ref();
                let part = |f: fn(&crate::cod4_viewmodel::ViewDef) -> &Option<String>| {
                    v.and_then(|v| f(v).clone())
                };
                [
                    w.projectile.clone(),
                    part(|v| &v.hands),
                    part(|v| &v.knife),
                    part(|v| &v.rocket),
                ]
                .into_iter()
                .chain(w.worlds.iter().cloned())
            })
            .flatten(),
    );
    // Each view gun under its `hideTags`, keyed by `ViewGun::key`; a camo
    // that swaps slot 0's materials draws slot 0's.
    for v in weapons.values().filter_map(|w| w.view.as_ref()) {
        for g in v.guns.iter().flatten().filter(|g| g.swap.is_empty()) {
            if models.contains_key(&g.key) {
                continue;
            }
            let Some((a, x)) = vcod_cod4::map::whole_xmodel(zones, &g.model) else {
                log::debug!("cod4: no zone holds xmodel {}", g.model);
                continue;
            };
            let hide = vcod_cod4::anim::hide_part_bits(a, x, &v.hide_tags);
            let skinned = vcod_cod4::anim::model_hiding(a, x, hide, |id| {
                let i = add_whole_material(m, zones, a, id) as usize;
                m.materials[i].name.clone()
            });
            match skinned {
                Ok(Some(model)) => {
                    models.insert(g.key.clone(), model);
                }
                Ok(None) => {}
                Err(e) => log::warn!("cod4: xmodel {}: {e:#}", g.model),
            }
        }
    }
    for name in wanted {
        if name.is_empty() || models.contains_key(&name) {
            continue;
        }
        let found = zones.iter().find_map(|a| {
            let x = a.xmodels.iter().find(|x| x.name == name)?;
            Some((*a, x))
        });
        let Some((a, x)) = found else {
            log::debug!("cod4: no zone holds xmodel {name}");
            continue;
        };
        let mut marks = Vec::new();
        let skinned = vcod_cod4::anim::model_parts(a, x, [0; 4], |id| {
            let i = add_whole_material(m, zones, a, id) as usize;
            let mat = &m.materials[i];
            marks.push((!mat.nomarks).then_some(mat.surface_types));
            mat.name.clone()
        });
        match skinned {
            Ok(Some((model, surfaces))) => {
                let part = |(s, marks): (&vcod_cod4::anim::SurfacePart, Option<u32>)| Part {
                    bits: s.bits,
                    marks: marks.filter(|_| !s.deformed),
                };
                parts.insert(name.clone(), surfaces.iter().zip(marks).map(part).collect());
                models.insert(name, model);
            }
            Ok(None) => {
                parts.insert(name, Vec::new());
            }
            Err(e) => log::warn!("cod4: xmodel {name}: {e:#}"),
        }
    }
    (models, weapons, parts)
}

/// Whole from the first of `zones` when `a` has only a stub: the map zone names
/// `,mc/mtl_weapon_saw`, whose techset and images only `common_mp` carries.
fn add_whole_material(
    m: &mut Map,
    zones: &[&Assets],
    a: &Assets,
    id: vcod_cod4::assets::Id<vcod_cod4::assets::material::Material>,
) -> u32 {
    if let Some(name) = a.materials[id.index()].name.strip_prefix(',') {
        for z in zones {
            if let Some(i) = z.materials.iter().position(|x| x.name == name) {
                return m.add_material(z, vcod_cod4::assets::Id::new(i));
            }
        }
    }
    m.add_material(a, id)
}

/// A clip decoded for the shared sampler and as 1.7's sampler reads it.
type Clip = (
    Arc<vcod_common::xanim::XAnim>,
    Arc<vcod_cod4::xanimcalc::Parts>,
);
/// By lowercase name, `None` where no zone holds it whole or it does not decode.
type Clips = HashMap<String, Option<Clip>>;

/// Clip `n` out of the first of `zones` holding it whole, decoded once.
fn decode_clip(zones: &[&Assets], clips: &mut Clips, n: &str) -> Option<Clip> {
    clips
        .entry(n.to_ascii_lowercase())
        .or_insert_with(|| {
            let found = zones.iter().find_map(|z| {
                let x = z.xanims.iter().find(|x| x.name.eq_ignore_ascii_case(n))?;
                Some((*z, x))
            });
            let (z, x) = found?;
            vcod_cod4::xanimcalc::Parts::of(z, x)
                .inspect_err(|e| log::warn!("cod4 weapon anim {n}: {e:#}"))
                .ok()
                .map(|p| (Arc::new(vcod_cod4::anim::clip_of(z, x, &p)), Arc::new(p)))
        })
        .clone()
}

/// Each differing material's map name, slot 0's then the camo's. `None` unless both models are
/// whole and the same but for materials, or when one of `base`'s would take two names.
fn camo_swap(
    m: &mut Map,
    zones: &[&Assets],
    base: &str,
    camo: &str,
) -> Option<Vec<(String, String)>> {
    let (ab, xb) = vcod_cod4::map::whole_xmodel(zones, base)?;
    let (ac, xc) = vcod_cod4::map::whole_xmodel(zones, camo)?;
    let bones = |a: &Assets, x: &XModel| -> Vec<String> {
        let s = |n: &u16| vcod_cod4::anim::script_string(a, *n).to_string();
        x.bone_names.iter().map(s).collect()
    };
    let same_mesh = |p: &vcod_cod4::assets::model::XSurface,
                     q: &vcod_cod4::assets::model::XSurface| {
        p.verts.is_some()
            && (&p.verts, &p.verts_blend, &p.tris) == (&q.verts, &q.verts_blend, &q.tris)
    };
    let surfaces = xb.surfaces.len() == xc.surfaces.len()
        && xb
            .surfaces
            .iter()
            .zip(&xc.surfaces)
            .all(|(p, q)| same_mesh(p, q));
    if !surfaces || xb.materials.len() != xc.materials.len() || bones(ab, xb) != bones(ac, xc) {
        return None;
    }
    let mut swap: Vec<(String, String)> = Vec::new();
    for (b, c) in xb.materials.iter().zip(&xc.materials) {
        let (Some(b), Some(c)) = (b, c) else {
            continue;
        };
        let mut map_name = |a: &Assets, id| {
            let i = add_whole_material(m, zones, a, id) as usize;
            m.materials[i].name.clone()
        };
        let from = map_name(ab, *b);
        let to = map_name(ac, *c);
        match swap.iter().find(|(f, _)| *f == from) {
            Some((_, t)) if *t != to => return None,
            Some(_) => {}
            None if from != to => swap.push((from, to)),
            None => {}
        }
    }
    Some(swap)
}

/// `CG_RegisterWeapon` and `CG_CreateWeaponViewModelXAnim`; `None` without a gun, hands or idle. A
/// camo slot sharing slot 0's mesh swaps its materials in ([`camo_swap`]).
fn view_def(
    m: &mut Map,
    w: &TextWeapon,
    zones: &[&Assets],
    clips: &mut Clips,
) -> Option<Arc<crate::cod4_viewmodel::ViewDef>> {
    use crate::cod4_viewmodel::ViewGun;
    let def = &w.weapon;
    let slots = w.model_lists.get("gunModel")?;
    let base = slots.first().cloned().flatten()?;
    let model = |field: &str| w.models.get(field).cloned();
    let hide_tags = w.hide_tags.clone();
    // A gun that hides parts is its own model in the session's map.
    let key_of = |model: &str| match hide_tags.as_slice() {
        [] => model.to_string(),
        t => format!("{model}#{}", t.join(",")),
    };
    let base_key = key_of(&base);
    let guns = slots
        .iter()
        .map(|slot| {
            let model = slot.clone()?;
            let swap = (model != base)
                .then(|| camo_swap(m, zones, &base, &model))
                .flatten();
            Some(match swap {
                Some(swap) => ViewGun {
                    key: base_key.clone(),
                    model,
                    swap,
                },
                None => ViewGun {
                    key: key_of(&model),
                    model,
                    swap: Vec::new(),
                },
            })
        })
        .collect();
    let anim_name = |n: usize| {
        def.xanims
            .get(n)
            .cloned()
            .flatten()
            .filter(|s| !s.is_empty())
    };
    let idle = anim_name(1)?;
    let mut clip = |n: &str| decode_clip(zones, clips, n);
    let (anims, parts) = (0..33)
        .map(|n| match n {
            0 => None,
            _ => clip(&anim_name(n).unwrap_or_else(|| idle.clone())),
        })
        .map(|c| c.map(|(c, p)| (Some(c), Some(p))).unwrap_or_default())
        .unzip();
    Some(Arc::new(crate::cod4_viewmodel::ViewDef {
        guns,
        hide_tags,
        hands: model("handModel"),
        knife: model("knifeModel"),
        rocket: model("rocketModel"),
        anims,
        parts,
        ads_down: anim_name(32).is_some(),
        clip_name: def.strings.get("clipName").cloned().unwrap_or_default(),
        numbers: crate::cod4_viewmodel::ViewNumbers::from_weapon(def),
        note_sounds: w.note_sounds.clone(),
    }))
}

#[cfg(test)]
mod tests {
    /// Not off the player's own iwd in the mod's directory.
    #[test]
    fn weapon_files_read_through_the_servers_iwd_list() {
        use vcod_cod4::net::pure::iwd_checksum;
        use vcod_common::{game::Game, pk3::ServerPaks};
        let root = tempfile::tempdir().unwrap();
        let (main, game) = (root.path().join("main"), root.path().join("mods/m"));
        for d in [&main, &game, &root.path().join("zone")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let write = |iwd: std::path::PathBuf, sound: &str| {
            let text = format!("WEAPONFILE\\fireSound\\{sound}");
            let entries = [("weapons/mp/ak47_mp", text.as_bytes())];
            std::fs::write(&iwd, vcod_common::testing::pk3_with(&entries)).unwrap();
            let crcs = vcod_common::pak_checksum::entry_crcs(std::fs::File::open(iwd).unwrap());
            iwd_checksum(&crcs.unwrap(), 0)
        };
        let stock = write(main.join("iw_00.iwd"), "stock");
        let server = write(game.join("a.iwd"), "server");
        write(game.join("z_own.iwd"), "own");
        let sound = |iwds: ServerPaks| {
            let at = super::ServerPath {
                fs_game: Some("mods/m".into()),
                iwds,
            };
            let install = at.over(super::Install::at(root.path()).unwrap());
            let src = super::Cod4Source::open(&install).unwrap();
            let files = vcod_cod4::weapon_file::load_overlay(src.iwds(), src.iwds(), []);
            crate::cod4_audio::weapons_from(&[], &files)["ak47_mp"].sounds["fireSound"].clone()
        };
        assert_eq!(sound(ServerPaks::default()), "own");
        let list = ServerPaks::of(&format!("\\sv_iwds\\{stock} {server}"), Game::Cod4);
        assert_eq!(sound(list), "server");
    }

    /// What two loads of one level compare.
    #[derive(PartialEq)]
    struct Level {
        verts: usize,
        soups: usize,
        indices: Vec<u16>,
        soup_order: Vec<u64>,
        entities: String,
        materials: Vec<String>,
        spawn: ([f32; 3], f32),
        sounds: Vec<(String, usize)>,
        ambient: Option<String>,
    }

    impl From<super::Cod4Map> for Level {
        fn from(m: super::Cod4Map) -> Level {
            let mut materials: Vec<String> = m.materials.names().map(str::to_string).collect();
            materials.sort_unstable();
            // the overlay takes the files by path, in any order
            let sounds = m.sound_files.iter();
            let mut sounds: Vec<_> = sounds.map(|(n, b)| (n.clone(), b.size())).collect();
            sounds.sort_unstable();
            Level {
                verts: m.bsp.verts.len(),
                soups: m.bsp.soups.len(),
                indices: m.bsp.indices,
                soup_order: m.bsp.soup_order,
                entities: m.bsp.entities,
                materials,
                spawn: m.spawn,
                sounds,
                ambient: m.ambient,
            }
        }
    }

    /// cod4-client-perf.md 34.7. A load drops the zone of another map, a stand-in here.
    #[test]
    fn a_map_loaded_again_reuses_its_walks_and_builds_the_same_level() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let root = install.root();
        let cache = super::ZoneCache::new(true);
        let load = || -> Level {
            super::load_from_in(
                &cache,
                &root.into(),
                &Default::default(),
                "mp_crash",
                super::Mode::Fly,
                None,
                None,
            )
            .unwrap()
            .into()
        };
        let kept = |path: &std::path::Path| {
            let walk = || anyhow::bail!("walked again");
            cache
                .walked(path, super::Keep::All, walk)
                .ok()
                .map(|w| w.assets)
        };
        let i = vcod_cod4::install::Install::at(root).unwrap();
        let map_path = i.zone_path("english", "mp_crash").unwrap();
        let common_path = i.zone("english", "common_mp");
        let other = tempfile::NamedTempFile::new().unwrap();
        let walk = || Ok(vcod_cod4::walk::WalkedFile::default());
        cache.walked(other.path(), super::Keep::All, walk).unwrap();
        assert!(kept(other.path()).is_some());
        let first = load();
        assert!(first.soups > 0 && !first.materials.is_empty() && !first.sounds.is_empty());
        assert!(kept(other.path()).is_none(), "another map's zone is kept");
        let zones = [&map_path, &common_path].map(|p| kept(p).expect("the zone was not kept"));
        // the second load builds off the very walks the first kept
        assert!(load() == first, "the second load built another level");
        for (p, z) in [&map_path, &common_path].into_iter().zip(&zones) {
            let again = kept(p).expect("the zone was dropped");
            assert!(std::sync::Arc::ptr_eq(&again, z), "{p:?} walked again");
        }
        // The next load walks its zone while this one, called off, is on its last step before the
        // cache's clean-up.
        let next = tempfile::NamedTempFile::new().unwrap();
        cache.walked(next.path(), super::Keep::All, walk).unwrap();
        let steps = std::cell::Cell::new(0);
        super::set_load_report(Some(Box::new(move |_| steps.replace(steps.get() + 1) < 2)));
        let called_off = super::load_from_in(
            &cache,
            &root.into(),
            &Default::default(),
            "mp_crash",
            super::Mode::Fly,
            None,
            None,
        );
        super::set_load_report(None);
        let e = called_off.err().expect("a called off load fails");
        assert!(e.is::<vcod_cod4::net::conn::Cancelled>(), "{e:#}");
        assert!(kept(next.path()).is_some(), "the next load's zone is gone");
    }

    /// Its HUD, bodies' tree and prediction world load.
    #[test]
    fn a_session_naming_no_entities_is_no_fly_mode() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let none = super::EntityAssets::default();
        let m = super::load_from(
            install.home(),
            &Default::default(),
            "mp_crash",
            super::Mode::Session(&none),
            None,
            None,
        )
        .unwrap();
        assert!(m.hud.is_some() && m.level.world.is_some() && m.level.bodies.is_some());
        assert!(m.ambient.is_some());
    }

    /// The live render tests return before their load where no adapter is found. One map at a time.
    #[test]
    fn the_render_tests_maps_build_their_session_levels() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let none = super::EntityAssets::default();
        for map in [
            "mp_backlot",
            "mp_bloc",
            "mp_carentan",
            "mp_crossfire",
            "mp_overgrown",
        ] {
            let m = super::load_from(
                install.home(),
                &Default::default(),
                map,
                super::Mode::Session(&none),
                None,
                None,
            )
            .unwrap_or_else(|e| panic!("{map}: {e:#}"));
            assert!(!m.bsp.soups.is_empty(), "{map}: no world geometry");
            assert!(
                m.hud.is_some() && m.level.world.is_some() && m.level.bodies.is_some(),
                "{map}"
            );
            // backlot's, bloc's and overgrown's bricks are common_mp's
            let at = |o: [f32; 3]| o.map(f32::to_bits);
            let drawn: std::collections::HashSet<_> =
                m.bsp.static_lods.iter().map(|l| at(l.origin)).collect();
            let clip = &m.level.world.as_ref().unwrap().clip;
            let unseen = |c: &&vcod_cod4::collision::StaticModel| {
                c.contents != 0 && !drawn.contains(&at(c.origin.into()))
            };
            let unseen = clip.static_models.iter().filter(unseen).count();
            assert_eq!(
                unseen, 0,
                "{map}: models that stop rounds and are not drawn"
            );
        }
    }

    /// The load keeps the zones' bulk data and the stock zones' share, the HUD's own walk neither.
    #[test]
    fn hud_assets_match_their_own_walk() {
        use std::collections::HashMap;
        use std::fmt::Debug;
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let ents = super::EntityAssets {
            models: vec!["body_mp_usmc_cqb".into()],
            weapons: Vec::new(),
        };
        // the level before leaves nothing of its own in the stock zones' share
        super::load(install.home(), None, "mp_shipment", &ents).unwrap();
        let m = super::load(install.home(), None, "mp_crash", &ents).unwrap();
        let shared = m.hud.expect("a session's load builds the HUD's assets");
        let own = super::HudAssets::load(&install, "mp_crash").unwrap();
        fn sorted<K: Debug, V: Debug>(m: &HashMap<K, V>) -> Vec<String> {
            let mut v: Vec<String> = m.iter().map(|kv| format!("{kv:?}")).collect();
            v.sort();
            v
        }
        assert!(!own.images.is_empty() && !own.localize.is_empty());
        assert_eq!(shared.images, own.images);
        assert_eq!(shared.localize, own.localize);
        assert_eq!(shared.tables, own.tables);
        assert_eq!(shared.gametypes, own.gametypes);
        assert_eq!(shared.gametype_order, own.gametype_order);
        assert_eq!(sorted(&shared.kill_icons), sorted(&own.kill_icons));
        assert_eq!(sorted(&shared.rank_icons), sorted(&own.rank_icons));
        assert_eq!(sorted(&shared.rank_levels), sorted(&own.rank_levels));
        assert_eq!(sorted(&shared.weapon_hud), sorted(&own.weapon_hud));
        assert!(shared.script_menus == own.script_menus, "the menus");
        for (a, b) in [
            (format!("{:?}", shared.fonts), format!("{:?}", own.fonts)),
            (format!("{:?}", shared.arenas), format!("{:?}", own.arenas)),
        ] {
            assert_eq!(a, b);
        }
    }

    /// cod4-fastfile.md 13: the whole weapon off `weapons/mp/<name>`, loaded with the level.
    #[cfg(unix)]
    #[test]
    fn a_mods_weapon_files_give_the_models_and_the_effects() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let root = tempfile::tempdir().unwrap();
        for d in ["main", "zone"] {
            std::os::unix::fs::symlink(install.root().join(d), root.path().join(d)).unwrap();
        }
        let game = root.path().join("mods/m");
        std::fs::create_dir_all(&game).unwrap();
        let own = "WEAPONFILE\\gunModel\\ViewModel_M4_mp\\gunModel2\\no_such_gun\\handModel\\\
                   viewmodel_base_viewhands\\worldModel\\Weapon_M4_mp\\idleAnim\\viewmodel_m4_idle\\\
                   fireAnim\\no_such_clip\\projectileModel\\projectile_rpg7\\\
                   hideTags\\TAG_ACOG\r\ntag_none\\notetrackSoundMap\\Clip my_clip\\\
                   viewFlashEffect\\MuzzleFlashes/saw_flash_view\\worldFlashEffect\\no_such_fx";
        let entries = ["ak47_mp", "mine_mp"].map(|n| (format!("weapons/mp/{n}"), own));
        let mut entries: Vec<_> = entries
            .iter()
            .map(|(n, t)| (&n[..], t.as_bytes()))
            .collect();
        entries.push(("weapons/mp/m16_mp", b"no weapon file"));
        std::fs::write(game.join("a.iwd"), vcod_common::testing::pk3_with(&entries)).unwrap();
        let ents = super::EntityAssets {
            models: Vec::new(),
            weapons: ["ak47_mp", "mine_mp", "m16_mp"].map(String::from).into(),
        };
        let effects = |l: &super::LevelParts, w: &str| {
            let (sounds, _) = l.av.as_ref().unwrap();
            sounds.weapons[w].effects.clone()
        };
        let level = |g| {
            super::load(&root.path().into(), g, "mp_crash", &ents)
                .unwrap()
                .level
        };
        let stock = level(None);
        let stock_view = stock.weapons["ak47_mp"].view.clone().unwrap();
        assert_eq!(
            stock_view.guns[0].as_ref().unwrap().model,
            "viewmodel_ak47_mp"
        );
        assert!(!stock.weapons.contains_key("mine_mp"), "no zone names it");

        let l = level(Some("mods/m"));
        for name in ["ak47_mp", "mine_mp"] {
            let w = &l.weapons[name];
            let v = w.view.as_ref().unwrap();
            let gun = v.guns[0].as_ref().unwrap();
            assert_eq!(gun.model, "viewmodel_m4_mp", "{name}");
            assert_eq!(gun.key, "viewmodel_m4_mp#tag_acog,tag_none", "{name}");
            assert_eq!(v.note_sounds, [("clip".into(), "my_clip".into())]);
            assert_eq!(w.world.as_deref(), Some("weapon_m4_mp"), "{name}");
            assert_eq!(w.projectile.as_deref(), Some("projectile_rpg7"), "{name}");
            for m in [&gun.key[..], "weapon_m4_mp", "projectile_rpg7"] {
                assert!(l.models.contains_key(m), "{name}: {m} loads with the level");
            }
            let effects = effects(&l, name);
            assert_eq!(effects["viewFlashEffect"], "muzzleflashes/saw_flash_view");
            assert!(
                !effects.contains_key("viewShellEjectEffect"),
                "{name} names none"
            );
        }
        let world = |l, name| effects(l, name).get("worldFlashEffect").cloned();
        assert_eq!(world(&l, "ak47_mp"), world(&stock, "ak47_mp"));
        assert_eq!(world(&l, "mine_mp"), None);
        // Names no zone holds: the zone weapon's, nothing without one.
        let clip = |v: &crate::cod4_viewmodel::ViewDef| v.anims[3].as_ref().map(|c| c.name.clone());
        let [ak, mine] = ["ak47_mp", "mine_mp"].map(|n| l.weapons[n].view.clone().unwrap());
        let camo = |v: &crate::cod4_viewmodel::ViewDef| v.guns[1].as_ref().map(|g| g.model.clone());
        assert_eq!(camo(&ak), camo(&stock_view));
        assert_eq!(clip(&ak), clip(&stock_view));
        assert_eq!(camo(&mine), None);
        // A broken file reads as `defaultweapon_mp`'s, whose gun no zone holds.
        let gun = |l: &super::LevelParts| l.weapons["m16_mp"].view.clone().unwrap().guns[0].clone();
        assert_eq!(gun(&l), gun(&stock), "the zone's gun with its hideTags");
    }

    /// `mods/ModWarfare`, the install's stock example mod (cod4-fastfile.md 13).
    #[test]
    fn cod4_fly_loads_under_a_mod() {
        let Some(install) = vcod_cod4::testing::cod4_mod_install() else {
            return;
        };
        let g = Some("mods/ModWarfare");
        let dir = install.iwd_dirs().pop().unwrap().path;
        let fs = super::open_fs(install.home(), g, None).unwrap();
        let stock = super::open_fs(install.home(), None, None).unwrap();
        let mod_iwd = vcod_common::pk3::Pk3Fs::open_iwd(&dir, None).unwrap();
        let logo = "images/logo_cod2.iwi";
        assert_eq!(fs.read(logo), mod_iwd.read(logo));
        assert_ne!(stock.read(logo), mod_iwd.read(logo));
        let m = super::load(install.home(), g, "mp_crash", &Default::default()).unwrap();
        assert!(!m.bsp.soups.is_empty());
        // `mp_crash_load.ff`'s `$levelbriefing` decodes off the iwds.
        let walked = super::walk_load_zone(install.home(), g, "mp_crash").unwrap();
        let mut src = vcod_cod4::source::Cod4Source::open(&install).unwrap();
        let shot = super::load_zone(&install, "mp_crash", &mut src, None);
        assert_eq!(shot.as_deref(), Some("loadscreen_mp_crash"));

        assert_eq!(walked.levelshot.as_deref(), Some("loadscreen_mp_crash"));
    }

    /// cod4-effects.md 9.
    #[test]
    fn effect_model_elements_load_with_the_entity_models() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let (models, _, _) =
            super::load_bodies(install.home(), "mp_crash", &Default::default()).unwrap();
        let common = install.zone("english", "common_mp");
        let a = super::walk_file(&common, super::Keep::None).unwrap().assets;
        let named: std::collections::BTreeSet<String> =
            a.fx.iter()
                .flat_map(|f| &f.elems)
                .flat_map(|e| &e.visuals)
                .filter_map(|v| match v {
                    vcod_cod4::assets::fx::FxVisual::Model(Some(id)) => {
                        let x = &a.xmodels[id.index()];
                        (!x.name.starts_with(',')).then(|| x.name.clone())
                    }
                    _ => None,
                })
                .collect();
        assert!(named.len() > 5, "{named:?}");
        let missing: Vec<_> = named.iter().filter(|n| !models.contains_key(*n)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    /// cod4-effects.md 11: the map script's `ambient_crash`, and 36 createfx effects, settled on
    /// the first frames.
    #[test]
    fn cod4_fly_mode_runs_the_maps_effects_and_ambient() {
        use crate::audio::{AudioOpts, AudioSystem};
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let (mut av, files) = super::load_fly_av(install.home(), "mp_crash").unwrap();
        assert_eq!(av.ambient.as_deref(), Some("ambient_crash"));
        let mut fs = super::open_fs(install.home(), None, None).unwrap();
        for (p, w) in files {
            fs.overlay(&p, w);
        }
        let mut a = AudioSystem::with_aliases(
            &fs,
            AudioOpts {
                enabled: false,
                volume: 1.0,
                rate: 44100,
            },
            Default::default(),
        );
        a.on_gamestate("mp_crash");
        let mut fx = crate::fx::sim::FxSystem::new();
        let mut now = 100.0f64;
        let mut heard = std::collections::HashSet::new();
        let mut parts = Vec::new();
        for i in 0..180 {
            av.frame(&fs, &mut a, &mut fx, now);
            fx.step(1.0 / 60.0, now, None);
            for (row, gain) in a.mix() {
                if gain > 0.01 {
                    heard.insert(row.name.clone());
                }
            }
            a.step(&Default::default(), &Default::default(), None);
            if i % 60 == 0 {
                parts.push(fx.counts().0);
            }
            now += 1.0 / 60.0;
        }
        println!("heard {heard:?}, particles {parts:?}");
        assert!(heard.contains("ambient_crash"), "{heard:?}");
        assert!(av.effects.loopers() > 50, "{}", av.effects.loopers());
        assert!(parts.iter().all(|&p| p > 300), "{parts:?}");
    }
}
