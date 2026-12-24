//! `vcod <map> --game cod4`: a stock CoD4 map in fly mode. The map comes
//! out of its zone (`vcod_cod4::map`), turns into the neutral world
//! (`vcod_cod4::mapworld`) and draws through the CoD2 world path, its
//! materials compiled by `vcod_cod4::materials`; images without zone
//! pixels load from `main/`'s iwds, which `fs` mounts. A watched session
//! (`play::cod4`) also asks for its entities' xmodels and weapons, out of
//! the map's zone and `common_mp`'s.

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use vcod_cod4::assets::Assets;
use vcod_cod4::install::Install;
use vcod_cod4::map::{Map, stub_name};
use vcod_cod4::mapworld::{LightmapImages, to_mapworld};
use vcod_cod4::source::Cod4Source;
use vcod_cod4::walk::{WalkOptions, walk};
use vcod_cod4::weapon_file::TextWeapon;
use vcod_cod4::zone::Zone;
use vcod_common::game_dir::main_dir;
use vcod_common::mapworld::MapWorld;
use vcod_common::material::MaterialLib;
use vcod_common::pk3::Pk3Fs;

use crate::cod4_audio::Cod4Sounds;
use crate::cod4_fx::Cod4Effects;
use crate::cod4_zones::{ZONES, ZoneCache};

/// A watched session's sounds and effects.
pub type Av = (Cod4Sounds, Cod4Effects);
/// Each entity model's surfaces' `XSurface.partBits`, by model name, in
/// its LOD's surface order; an empty entry for a model without a mesh.
pub type Parts = HashMap<String, Vec<[u32; 4]>>;
/// `(path, bytes)` files for the search path's overlay.
pub type OverlayFiles = Vec<(String, Vec<u8>)>;

/// A loaded CoD4 map: the world, its materials and where the camera starts.
pub struct Cod4Map {
    pub bsp: MapWorld,
    pub materials: MaterialLib,
    /// The first `mp_tdm_spawn`'s origin and yaw, else the bounds' centre.
    pub spawn: ([f32; 3], f32),
    /// The entity models asked for that a zone holds, by name, their
    /// materials in `materials`.
    pub models: HashMap<String, vcod_common::model::Model>,
    /// Each of `models`' surfaces' `partBits`, by model name: what an
    /// entity's `hidePart`s take off it (`Cod4Client::handle`).
    pub parts: Parts,
    /// The weapons asked for: world and projectile model names.
    pub weapons: HashMap<String, WeaponModels>,
    /// What a watched session's bodies are posed from: the player animtree,
    /// its clips and `models`. `None` in fly mode, or when no zone carries
    /// the tree.
    pub bodies: Option<vcod_cod4::anim::BodySource>,
    /// The sounds and effects (`cod4_audio`, `cod4_fx`): a watched
    /// session's, or fly mode's ([`FlyAv`]).
    pub av: Option<Av>,
    /// The map script's `ambientPlay` alias, which a server sends as
    /// configstring 821; fly mode plays it.
    pub ambient: Option<String>,
    /// The zones' loaded sounds as `.wav` files, for the search path's
    /// overlay (`cod4_audio::overlay_files`).
    pub sound_files: OverlayFiles,
    /// What a watched session predicts its own body through; `None` in
    /// fly mode.
    pub world: Option<Arc<crate::play::cod4_predict::Cod4World>>,
    /// The fog and vision sets (`cod4_look`): fly mode's from the map's
    /// script, a session's from its configstrings.
    pub look: crate::cod4_look::Cod4Look,
    /// What the HUD draws with, off the zones this load walked
    /// ([`hud_assets`]); `None` in fly mode.
    pub hud: Option<vcod_cod4::hud::HudAssets>,
}

/// What a weapon's item and missile draw, its held third-person gun and
/// its view weapon.
#[derive(Clone, Default)]
pub struct WeaponModels {
    /// `worldModel[0]`, what its item and a turret draw.
    pub world: Option<String>,
    /// `worldModel[16]`: the gun a player holds is the slot his entity's
    /// `weaponModel` (the camo) names, nothing on an empty one
    /// (cod4-client-view.md 4.7).
    pub worlds: Vec<Option<String>>,
    pub projectile: Option<String>,
    pub view: Option<Arc<crate::cod4_viewmodel::ViewDef>>,
    /// A turret weapon's `animHorRotateInc` (`WeaponDef` +2004), the
    /// gunner's column step; 0 for the rest.
    pub rotate_inc: f32,
    /// A turret weapon's `vertViewJitter` and `horizViewJitter`
    /// (`WeaponDef` +2032, +2028), the gunner's view jitter under a held
    /// trigger.
    pub view_jitter: [f32; 2],
    /// A turret weapon's gun clips, `idleAnim` and `fireAnim`,
    /// which `CG_GetMG42Anims` makes its anims 1 and 2
    /// (cod4-client-view.md 13); `None` off a turret weapon.
    pub gun_anims: Option<[Arc<vcod_common::xanim::XAnim>; 2]>,
    /// The same clips as 1.7's sampler reads them, for the gun's
    /// `tag_weapon` (`vcod_cod4::gunner_place::GunTree`).
    pub gun_parts: Option<[Arc<vcod_cod4::xanimcalc::Parts>; 2]>,
}

/// The xmodel a visual's model key names: `weapon:<name>` its
/// `worldModel[0]`, `weapon:<name>#<slot>` an item's camo slot (none on an
/// empty one, where 1.7 drops the connection: "No XModel loaded for item
/// index"), `projectile:<name>` its `projectileModel`, any other key itself.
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

/// What a session draws its entities with: xmodel and weapon names (the
/// gamestate's model configstrings and its weapon list).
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

/// The search path `new` in place of `fs`: where it reads other files, `r`
/// forgets every image it took off the last. One that reads the same keeps
/// the view weapon over a map change.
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
    pub iwds: vcod_cod4::net::pure::IwdLists,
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

/// The search path images load from: the install's `main/*.iwd`, and
/// under `fs_game` (`mods/<name>`) the level `map`'s `usermaps/<map>/`
/// and the mod's over them ([`Install::iwd_dirs`]).
pub fn open_fs(game_dir: &Path, fs_game: Option<&str>, map: Option<&str>) -> Result<Pk3Fs> {
    open_level_fs(game_dir, &ServerPath::of_mod(fs_game), map)
}

/// [`open_fs`] on a server ([`Install::open_iwds`]).
pub fn open_level_fs(game_dir: &Path, at: &ServerPath, map: Option<&str>) -> Result<Pk3Fs> {
    vcod_common::iwi::load_wavelet_tables(game_dir);
    let main = main_dir(game_dir);
    match Install::at(game_dir) {
        Some(i) => at.over(i).with_map(map).open_iwds(),
        None => Pk3Fs::open_iwd_layers(&main, &[]),
    }
    .with_context(|| format!("cannot open {}", main.display()))
}

/// Loads `zone/english/<map>.ff` (or a usermap's) from the install at
/// `game_dir`, with the entity assets `ents` names; a list naming none
/// loads fly mode ([`Mode::of`]).
/// Under `fs_game` its `mod.ff` loads too, and its assets win over the
/// map's and `common_mp`'s (cod4-fastfile.md 13).
///
/// A thread that set [`set_load_report`] hears how far the load has got.
#[cfg(any(test, feature = "testing"))]
pub fn load(
    game_dir: &Path,
    fs_game: Option<&str>,
    map: &str,
    ents: &EntityAssets,
) -> Result<Cod4Map> {
    load_from(
        game_dir,
        &ServerPath::of_mod(fs_game),
        map,
        Mode::of(ents),
        None,
        None,
    )
}

/// The stock zones every level's load walks whatever its map:
/// `common_mp` and the [`SOUND_ZONES`]. A join walks them while it waits
/// for the gamestate ([`walk_stock`]).
pub struct StockZones {
    common: Arc<Assets>,
    sound: Vec<Arc<Assets>>,
}

/// `<map>_load.ff` walked, and its `$levelbriefing` image name: the
/// connect screen's levelshot (`loadscreen_<map>` on the stock maps).
pub struct LoadZone {
    walked: vcod_cod4::walk::Walked,
    pub levelshot: Option<String>,
}

/// [`LoadZone`] for `map` (stock, or a usermap's) off the install at
/// `game_dir`; `None` when the map has no such zone or it does not walk.
pub fn walk_load_zone(game_dir: &Path, fs_game: Option<&str>, map: &str) -> Option<LoadZone> {
    let install = Install::at(game_dir)?
        .with_fs_game(fs_game)
        .with_map(Some(map));
    let f = install.zone_file("english", &format!("{map}_load"))?;
    let walked = Zone::open_path(&f.path)
        .and_then(|z| walk(z, WalkOptions::default()))
        .inspect_err(|e| log::warn!("cod4: {}: {e:#}", f.path.display()))
        .ok()?;
    let a = &walked.assets;
    let levelshot = a
        .materials
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case("$levelbriefing"))
        .and_then(|m| vcod_cod4::hud::colour_image(a, m));
    Some(LoadZone { walked, levelshot })
}

/// [`StockZones`] off the install at `game_dir`, each zone on a thread
/// of its own, or as the client's zone cache kept them ([`ZONES`]).
pub fn walk_stock(game_dir: &Path) -> Result<StockZones> {
    walk_stock_in(&ZONES, game_dir)
}

/// [`walk_stock`] through `cache`.
fn walk_stock_in(cache: &ZoneCache, game_dir: &Path) -> Result<StockZones> {
    let install = Install::at(game_dir).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            game_dir.display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let names: Vec<&str> = std::iter::once("common_mp").chain(SOUND_ZONES).collect();
    let mut walked = vcod_common::laps::par_map(&names, |name| {
        let path = install.zone("english", name);
        cache.walked(&path, true, || {
            Zone::open_path(&path)
                .and_then(|z| walk(z, WalkOptions { keep_bulk: true }))
                .with_context(|| path.display().to_string())
        })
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
    /// The free camera: the map's own effects, sounds and script fog, no
    /// entities, HUD, bodies or prediction world.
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

/// [`load`] in `mode`, over `stock` walked already, or with none walked
/// beside the map's zone, and over `load`, the map's `_load` zone the
/// connect screen walked ([`walk_load_zone`]), or walked here. The zones
/// the client's cache ([`ZONES`]) holds from the last level are not
/// walked again.
pub fn load_from(
    game_dir: &Path,
    at: &ServerPath,
    map: &str,
    mode: Mode,
    stock: Option<StockZones>,
    load: Option<LoadZone>,
) -> Result<Cod4Map> {
    load_from_in(&ZONES, game_dir, at, map, mode, stock, load)
}

/// [`load_from`] through `cache`.
fn load_from_in(
    cache: &ZoneCache,
    game_dir: &Path,
    at: &ServerPath,
    map: &str,
    mode: Mode,
    stock: Option<StockZones>,
    load: Option<LoadZone>,
) -> Result<Cod4Map> {
    let mut laps = vcod_common::laps::Laps::new(format!("cod4 map {map}"));
    let (install, mut m, zones) = walk_level(cache, game_dir, at, map, stock, &mut laps)?;
    let mut src = Cod4Source::open(&install)?;
    let level = level_assets(
        &mut m,
        &zones,
        map,
        mode,
        at.fs_game.as_deref(),
        &src,
        &mut laps,
    )?;
    // the entity and effect materials added since: a model's stub set
    // left unresolved read prepass key 3, no `floatZ`, and kept the
    // entity out of the depth prepass (cod4-client-perf.md 37)
    m.resolve_material_orders(&zones.by_priority());
    let (bsp, spawn) = build_level(&install, map, &m, zones, &mut src, &level, load, &mut laps)?;
    laps.finish();
    let LevelAssets {
        models,
        parts,
        weapons,
        bodies,
        av,
        sound_files,
        world,
        look,
        hud,
        ambient,
    } = level;
    Ok(Cod4Map {
        bsp,
        materials: vcod_cod4::materials::material_lib(&m),
        spawn,
        models,
        parts,
        weapons,
        bodies,
        av,
        ambient,
        sound_files,
        world,
        look,
        hud,
    })
}

/// The zones a level's load walked: the map's, `common_mp`, the
/// [`SOUND_ZONES`] and under `fs_game` its `mod.ff`.
struct LevelZones {
    map: Arc<Assets>,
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

/// The install under `at` and `map`, the map out of its zone with its
/// materials' order keys resolved, and the zones walked or taken from
/// `cache`, which then keeps only these.
fn walk_level(
    cache: &ZoneCache,
    game_dir: &Path,
    at: &ServerPath,
    map: &str,
    stock: Option<StockZones>,
    laps: &mut vcod_common::laps::Laps,
) -> Result<(Install, Map, LevelZones)> {
    let install = at
        .over(Install::at(game_dir).with_context(|| {
            format!(
                "{} has no zone/ directory: {}",
                game_dir.display(),
                vcod_common::game_dir::INSTALL_HINT
            )
        })?)
        .with_map(Some(map));
    report_load(0.05);
    let (map_zone, stock) = std::thread::scope(|s| {
        let stock = match stock {
            Some(z) => Ok(z),
            None => vcod_common::laps::joined(s.spawn(|| walk_stock_in(cache, game_dir))),
        };
        (map_zone(cache, &install, map), stock)
    });
    let (mut m, walked) = map_zone?;
    let StockZones { common, sound } = stock?;
    laps.lap("map and stock zones");
    report_load(0.6);
    let mod_zone = install
        .mod_zone()
        .map(|path| {
            cache.walked(&path, true, || {
                Zone::open_path(&path)
                    .and_then(|z| walk(z, WalkOptions { keep_bulk: true }))
                    .with_context(|| path.display().to_string())
            })
        })
        .transpose()?;
    if let Some(z) = &mod_zone {
        log::info!(
            "cod4: fs_game {}: mod.ff, {} menus, {} materials",
            at.fs_game.as_deref().unwrap_or_default(),
            z.menus.len(),
            z.materials.len()
        );
    }
    let used: Vec<&Arc<Assets>> = [&walked, &common]
        .into_iter()
        .chain(&sound)
        .chain(&mod_zone)
        .collect();
    cache.keep(&used);
    let zones = LevelZones {
        map: walked,
        common,
        sound,
        mod_zone,
    };
    // stub technique sets' keys for 1.7's material order (cod4-world.md 12)
    m.resolve_material_orders(&zones.by_priority());
    Ok((install, m, zones))
}

/// Map `map`'s zone through `cache`, and the map out of it.
fn map_zone(cache: &ZoneCache, install: &Install, map: &str) -> Result<(Map, Arc<Assets>)> {
    let path = install.zone_path("english", map)?;
    let a = cache.walked(&path, true, || Map::walk_zone(&path, map))?;
    let m = Map::from_assets(&a).with_context(|| map.to_string())?;
    Ok((m, a))
}

/// [`Cod4Map`]'s fields past the world, as `mode` asks for them.
struct LevelAssets {
    models: HashMap<String, vcod_common::model::Model>,
    parts: Parts,
    weapons: HashMap<String, WeaponModels>,
    bodies: Option<vcod_cod4::anim::BodySource>,
    av: Option<Av>,
    sound_files: OverlayFiles,
    world: Option<Arc<crate::play::cod4_predict::Cod4World>>,
    look: crate::cod4_look::Cod4Look,
    hud: Option<vcod_cod4::hud::HudAssets>,
    ambient: Option<String>,
}

/// The look, sounds and effects every level loads, and a session's HUD
/// assets, entity models, bodies and prediction world, whose weapon files
/// and `ragdoll.cfg` read off `src`'s iwds.
fn level_assets(
    m: &mut Map,
    zones: &LevelZones,
    map: &str,
    mode: Mode,
    fs_game: Option<&str>,
    src: &Cod4Source,
    laps: &mut vcod_common::laps::Laps,
) -> Result<LevelAssets> {
    let ambient = map_ambient(&zones.map, map);
    let by_priority = zones.by_priority();
    // the maps after the first release carry their vision set in their zone
    let mut visions = vcod_cod4::look::visions(&zones.common.raw_files);
    visions.extend(vcod_cod4::look::visions(&zones.map.raw_files));
    let Mode::Session(ents) = mode else {
        let fog = vcod_cod4::look::map_fog(&zones.map.raw_files, map);
        log::info!("{map}: script fog {fog:?}");
        let (av, sound_files) = sound_and_fx(m, &by_priority, map, &zones.sound, &[])?;
        return Ok(LevelAssets {
            models: HashMap::new(),
            parts: Parts::new(),
            weapons: HashMap::new(),
            bodies: None,
            av: Some(av),
            sound_files,
            world: None,
            look: crate::cod4_look::Cod4Look::fly(visions, map, fog),
            hud: None,
            ambient,
        });
    };
    let stock = std::iter::once(("common_mp", &*zones.common)).chain(
        SOUND_ZONES
            .into_iter()
            .zip(zones.sound.iter().map(|z| &**z)),
    );
    let mod_assets = zones.mod_zone.as_deref();
    let mut hud = hud_assets(stock, &zones.map, mod_assets);
    laps.lap("hud assets");
    let (models, weapons, parts) = entity_models(m, &by_priority, ents);
    laps.lap("entity models");
    let bodies = vcod_cod4::anim::BodySource::from_zones(&by_priority, models.clone())
        .inspect(|b| log::info!("cod4: {} player clips", b.clip_count()))
        .inspect_err(|e| log::warn!("cod4: player anims: {e:#}, players stay unposed"))
        .ok();
    laps.lap("player anims");
    // Under a mod the weapons come off its files (cod4-fastfile.md 13).
    let fs = src.iwds();
    let weapon_files = match fs_game {
        Some(_) => {
            let names = by_priority.iter().flat_map(|a| &a.weapons);
            let names = names.filter(|w| !w.name.starts_with(','));
            vcod_cod4::weapon_file::load_overlay(fs, fs, names.map(|w| w.name.clone()))
        }
        None => Vec::new(),
    };
    if !weapon_files.is_empty() {
        let n = weapon_files.len();
        log::info!("cod4: {n} weapon files read off the search path");
    }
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
    Ok(LevelAssets {
        models,
        parts,
        weapons,
        bodies,
        av: Some(av),
        sound_files,
        world,
        look: crate::cod4_look::Cod4Look::new(visions),
        hud: Some(hud),
        ambient,
    })
}

/// The world `m` draws as and where the camera starts: the zones join
/// `src` (the map's, the mod's, the `_load` zone `load` or walked here),
/// the light grid traces through the level's clip map.
#[allow(clippy::too_many_arguments)]
fn build_level(
    install: &Install,
    map: &str,
    m: &Map,
    zones: LevelZones,
    src: &mut Cod4Source,
    level: &LevelAssets,
    load: Option<LoadZone>,
    laps: &mut vcod_common::laps::Laps,
) -> Result<(MapWorld, ([f32; 3], f32))> {
    laps.lap("clip map");
    report_load(0.85);
    // the static models' light grid samples trace through the clip map
    let clip = match &level.world {
        Some(w) => Some(w.clip.clone()),
        None => vcod_cod4::collision::ClipMap::from_assets(&zones.map)
            .inspect_err(|e| log::warn!("cod4: clip map: {e:#}, grid corners untraced"))
            .ok()
            .map(Arc::new),
    };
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
    let bsp = build_world(map, m, src, clip, &light_def_images, laps)?;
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

/// The world the renderer draws off `m`, level `map`: its lightmap pages read off
/// `src`, the mapworld, the grid's model and entity lighting with sight
/// traced through `clip`, the reflection probes and each light def's
/// attenuation row (`light_def_images`, by def name).
fn build_world(
    map: &str,
    m: &Map,
    src: &Cod4Source,
    clip: Option<Arc<vcod_cod4::collision::ClipMap>>,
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
    let (mut bsp, built) = to_mapworld(m, &lightmaps).with_context(|| map.to_string())?;
    laps.lap("mapworld");
    // Whether the clip map blocks sight between two points.
    let blocked = Arc::new(move |a: [f32; 3], b: [f32; 3]| {
        clip.as_ref().is_some_and(|c| {
            let z = glam::Vec3::ZERO;
            c.trace(a.into(), b.into(), z, z, vcod_cod4::lightgrid::SIGHT_MASK)
                .fraction
                < 1.0
        })
    });
    bsp.model_lighting = vcod_cod4::mapworld::model_lighting(m, &*blocked);
    bsp.entity_lighting = vcod_cod4::mapworld::entity_lighter(m, blocked);
    laps.lap("lighting");
    bsp.reflection_probes = reflection_probes(src, m);
    bsp.model_lights = vcod_cod4::mapworld::model_lights(m, &|def| {
        let name = light_def_images.get(def)?;
        attenuation_row(src, name)
            .inspect_err(|e| log::warn!("cod4: light def {def}'s attenuation {name}: {e:#}"))
            .ok()
    });
    laps.lap("probes, lights");
    log::info!(
        "{map}: {} soups ({} static model), {} lightmap pages, {} cells",
        bsp.soups.len(),
        built.static_soups,
        built.tiles,
        bsp.cells.len()
    );
    Ok(bsp)
}

/// [`vcod_cod4::hud::HudAssets::load`]'s assets off zones walked already:
/// `stock` by name in its `HUD_ZONES` order, the map's, then the mod's.
/// The HUD reads no bulk data, so zones walked keeping it give the same
/// (`hud_assets_match_their_own_walk`).
fn hud_assets<'a>(
    stock: impl Iterator<Item = (&'a str, &'a Assets)>,
    map: &Assets,
    mod_zone: Option<&Assets>,
) -> vcod_cod4::hud::HudAssets {
    let stock: HashMap<&str, &Assets> = stock.collect();
    let mut out = vcod_cod4::hud::HudAssets::default();
    for name in vcod_cod4::hud::HUD_ZONES {
        match stock.get(name) {
            Some(a) => out.add(a),
            None => log::warn!("cod4 hud: {name} was not walked"),
        }
    }
    out.add(map);
    if let Some(m) = mod_zone {
        out.add(m);
    }
    out
}

/// A session's [`load_from`], drawing `ents`, with the level's HUD zones off its walks
/// (`Cod4Hud::read_level`), as `Cod4Client::prewarm` would read them
/// after it.
pub fn load_with_hud(
    game_dir: &Path,
    at: &ServerPath,
    map: &str,
    ents: &EntityAssets,
    stock: Option<StockZones>,
    load: Option<LoadZone>,
) -> Result<(Cod4Map, crate::cod4_hud::LevelZones)> {
    let mut m = load_from(game_dir, at, map, Mode::Session(ents), stock, load)?;
    let t0 = std::time::Instant::now();
    let z = crate::cod4_hud::Cod4Hud::read_level(&main_dir(game_dir), map, at, m.hud.take());
    vcod_common::laps::span(t0, || "cod4 hud".into());
    Ok((m, z))
}

/// What [`load`] tells of its progress.
type LoadReport = Box<dyn Fn(f32)>;

thread_local! {
    static LOAD_REPORT: std::cell::RefCell<Option<LoadReport>> =
        const { std::cell::RefCell::new(None) };
}

/// What this thread's [`load`] calls with the fraction it has loaded
/// (the loading screen's bar, `cod4_loading`).
pub fn set_load_report(f: Option<LoadReport>) {
    LOAD_REPORT.with(|r| *r.borrow_mut() = f);
}

fn report_load(f: f32) {
    LOAD_REPORT.with(|r| {
        if let Some(r) = &*r.borrow() {
            r(f);
        }
    });
}

/// The load screen load: `<map>_load.ff` (stock, or a usermap's) walked into
/// `src` with the load flags, over every other zone (cod4-fastfile.md 13).
/// Returns its `$levelbriefing` loading screen's image name once that
/// decodes; `None` when the map has no such zone or the image does not
/// decode.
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
            Zone::open_path(&f.path)
                .and_then(|z| walk(z, WalkOptions::default()))
                .inspect_err(|e| log::warn!("cod4: {}: {e:#}", f.path.display()))
                .ok()?
        }
    };
    src.add_zone_flagged(
        Arc::new(walked.assets),
        vcod_cod4::install::zone_flags::LOAD,
    );
    let name = src.material_image("$levelbriefing")?;
    let img = src
        .image(&name)
        .inspect_err(|e| log::warn!("cod4: {map}'s loading screen {name}: {e:#}"))
        .ok()?;
    log::info!(
        "cod4: {map}_load: loading screen {name} {}x{}",
        img.width,
        img.height
    );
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

/// The map's reflection probes as cubes, in its probe order; one that
/// does not decode reads black (`cod4-world.md` 9.7).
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

/// The map script's `ambientPlay` alias (`maps/mp/<map>.gsc`, a rawfile
/// of the map's zone: mp_crash's `ambient_crash`).
fn map_ambient(a: &Assets, map: &str) -> Option<String> {
    a.raw_files
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(&format!("maps/mp/{map}.gsc")))
        .and_then(|r| crate::play::cod2_sound::script_ambient(&String::from_utf8_lossy(&r.data)))
}

/// The level time fly mode starts the createfx ambience at: a level a
/// minute old, so the smoke and dust stand as a joining client sees them
/// rather than growing from nothing.
const FLY_LEVEL_MS: i32 = 60_000;

/// Fly mode's sounds and effects, a session's without a server: the map's
/// createfx effects and their sounds start on the first frame, the looping
/// elements run, and the map script's `ambientPlay` alias plays
/// (cod4-effects.md 11, cod4-sound.md).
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

    /// One frame at fx clock `now` (seconds): the first hands the alias
    /// table and the effects to their systems and starts the ambience,
    /// settled as at [`FLY_LEVEL_MS`].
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
            audio.set_ambient(fs, self.ambient.as_deref());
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

/// The zones a 1.7 client loads ahead of an MP map that carry sound
/// (`channels.def`, the shared aliases and their loaded sounds;
/// cod4-handshake.md 1).
const SOUND_ZONES: [&str; 3] = [
    "code_post_gfx_mp",
    "localized_code_post_gfx_mp",
    "localized_common_mp",
];

/// The front end's sound zones: the code zones, whose aliases hold
/// `mouse_click`, `mouse_over` and `music_mainmenu_mp`, then `ui_mp`
/// (cod4-front-end.md 8).
const FRONT_SOUND_ZONES: [&str; 3] = ["code_post_gfx_mp", "localized_code_post_gfx_mp", "ui_mp"];

/// The front end's sound aliases and loaded sounds, under `fs_game` its
/// `mod.ff` last, as the menus' `play` and `soundName` read them.
pub(crate) fn front_sounds(
    root: &Path,
    fs_game: Option<&str>,
) -> Result<vcod_cod4::sound::SoundSet> {
    let install = Install::at(root)
        .with_context(|| format!("{} is no CoD4 install", root.display()))?
        .with_fs_game(fs_game);
    let mut set = vcod_cod4::sound::SoundSet::default();
    let mod_zone = install.mod_zone().map(|_| "mod");
    for name in FRONT_SOUND_ZONES.into_iter().chain(mod_zone) {
        let path = install.zone_path("english", name)?;
        let z = Zone::open_path(&path)
            .and_then(|z| walk(z, WalkOptions { keep_bulk: true }))
            .with_context(|| path.display().to_string())?;
        set.add(&z.assets);
    }
    Ok(set)
}

/// `cod2_tracer::COD4`'s material.
const TRACER_MATERIAL: &str = crate::fx::cod2_tracer::COD4.material;

/// A watched session's sounds and effects out of `zones` (the map's and
/// `common_mp`), a mod's `weapon_files` over them, and [`SOUND_ZONES`]:
/// the effects' materials join the map's, the loaded sounds come back as
/// overlay files.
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
                    if let FxVisual::Material(Some(id)) | FxVisual::Mark([Some(id), _]) = v
                        && !a.materials[id.index()].name.starts_with(',')
                    {
                        m.add_material(a, *id);
                    }
                }
            }
        }
    }
    log::info!(
        "cod4: {} sound aliases, {} loaded sounds",
        set.aliases.len(),
        files.len()
    );
    Ok(((sounds, effects), files))
}

/// [`load_bodies`]' entity models, weapons and bodies.
#[cfg(test)]
pub(crate) type Bodies = (
    HashMap<String, vcod_common::model::Model>,
    HashMap<String, WeaponModels>,
    vcod_cod4::anim::BodySource,
);

/// A watched session's bodies without the world: the map's zone and
/// `common_mp`'s entity models, weapons and [`vcod_cod4::anim::BodySource`].
/// The replay gate's load; [`load`] builds the same beside the world.
#[cfg(test)]
pub fn load_bodies(game_dir: &Path, map: &str, ents: &EntityAssets) -> Result<Bodies> {
    let install = Install::at(game_dir).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            game_dir.display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let (mut m, walked) = Map::load(&install, "english", map)?;
    let path = install.zone("english", "common_mp");
    let common = Zone::open_path(&path)
        .and_then(|z| walk(z, WalkOptions { keep_bulk: true }))
        .with_context(|| path.display().to_string())?;
    let zones = [&walked.assets, &common.assets];
    let (models, weapons, _) = entity_models(&mut m, &zones, ents);
    let src = vcod_cod4::anim::BodySource::from_zones(&zones, models.clone())?;
    Ok((models, weapons, src))
}

/// A watched session's sounds and effects without the world, as [`load`]
/// builds them beside it. The replay gate's load.
#[cfg(test)]
pub fn load_av(game_dir: &Path, map: &str) -> Result<(Av, OverlayFiles)> {
    let install = Install::at(game_dir).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            game_dir.display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let (mut m, walked) = Map::load(&install, "english", map)?;
    let StockZones { common, sound } = walk_stock(game_dir)?;
    sound_and_fx(&mut m, &[&walked.assets, &common], map, &sound, &[])
}

/// Fly mode's sounds and effects without the world, as [`load`] builds
/// them. The gate's load.
#[cfg(test)]
pub fn load_fly_av(game_dir: &Path, map: &str) -> Result<(FlyAv, OverlayFiles)> {
    let install = Install::at(game_dir).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            game_dir.display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let (mut m, walked) = Map::load(&install, "english", map)?;
    let StockZones { common, sound } = walk_stock(game_dir)?;
    let (av, files) = sound_and_fx(&mut m, &[&walked.assets, &common], map, &sound, &[])?;
    let look = crate::cod4_look::Cod4Look::default();
    Ok((
        FlyAv::new(av, map_ambient(&walked.assets, map), look),
        files,
    ))
}

/// A watched session's prediction world without the rest: the map's clip
/// map and the weapons of its zone and `common_mp`. The replay gate's load.
#[cfg(test)]
pub fn load_world(game_dir: &Path, map: &str) -> Result<crate::play::cod4_predict::Cod4World> {
    let install = Install::at(game_dir).with_context(|| {
        format!(
            "{} has no zone/ directory: {}",
            game_dir.display(),
            vcod_common::game_dir::INSTALL_HINT
        )
    })?;
    let (_, walked) = Map::load(&install, "english", map)?;
    let path = install.zone("english", "common_mp");
    let common = Zone::open_path(&path)
        .and_then(|z| walk(z, WalkOptions { keep_bulk: false }))
        .with_context(|| path.display().to_string())?;
    let mut w = crate::play::cod4_predict::Cod4World::from_assets(
        &walked.assets,
        &[&walked.assets, &common.assets],
    )?;
    if let Ok(fs) = open_fs(game_dir, None, Some(map)) {
        w.read_ragdoll(&fs);
    }
    Ok(w)
}

/// `ents`' models and weapons out of `zones` (the first holding one
/// whole, not as a stub, wins), and the entity models' surfaces'
/// `partBits`; each model's materials join the map's.
fn entity_models(
    m: &mut Map,
    zones: &[&Assets],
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
        let x: &vcod_cod4::assets::model::XModel = &a.xmodels[id.index()];
        stub_name(&x.name).to_string()
    };
    for w in &ents.weapons {
        let Some((a, def)) = zones
            .iter()
            .find_map(|a| Some((*a, a.weapons.iter().find(|d| &d.name == w)?)))
        else {
            continue;
        };
        let worlds: Vec<Option<String>> = def
            .model_lists
            .get("worldModel")
            .map(|l| l.iter().map(|id| id.map(|id| model_name(a, id))).collect())
            .unwrap_or_default();
        let world = worlds.first().cloned().flatten();
        let projectile = def
            .models
            .get("projectileModel")
            .map(|&id| model_name(a, id));
        let view = view_def(m, a, def, zones, &mut clips);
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
            let Some((a, x)) = whole_xmodel(zones, &g.model) else {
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
    let mut missing = std::collections::HashSet::new();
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
            missing.insert(name);
            continue;
        };
        let skinned = vcod_cod4::anim::model_parts(a, x, [0; 4], |id| {
            let i = add_whole_material(m, zones, a, id) as usize;
            m.materials[i].name.clone()
        });
        match skinned {
            Ok(Some((model, bits))) => {
                if bits.iter().any(|b| *b != [0; 4]) {
                    parts.insert(name.clone(), bits);
                }
                models.insert(name, model);
            }
            Ok(None) => {
                parts.insert(name, Vec::new());
            }
            Err(e) => log::warn!("cod4: xmodel {name}: {e:#}"),
        }
    }
    log::info!(
        "cod4: {} entity models, {} weapons, {} models in no zone",
        models.len(),
        weapons.len(),
        missing.len()
    );
    (models, weapons, parts)
}

/// Zone `a`'s material `id` in `m`, taken whole from the first of `zones`
/// that holds it when `a` has only its stub: the map zone's own
/// `weapon_saw_mg_setup` names `,mc/mtl_weapon_saw`, whose techset and
/// images only `common_mp` carries, and the stub drew black.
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
/// A clip decoded once per name (lowercase), `None` where no zone holds
/// it whole or it does not decode.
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

/// The first of `zones` holding xmodel `name` whole, not as a stub.
fn whole_xmodel<'a>(
    zones: &[&'a Assets],
    name: &str,
) -> Option<(&'a Assets, &'a vcod_cod4::assets::model::XModel)> {
    zones.iter().find_map(|a| {
        let x = a.xmodels.iter().find(|x| x.name == name)?;
        Some((*a, x))
    })
}

/// The material swap that makes `base` draw as `camo` (each differing
/// material's map name, slot 0's then the camo's), the camo's materials
/// joining the map's; `None` unless both are whole with the same bones
/// and the same vertices, weights and triangles surface by surface, or when one of
/// `base`'s materials would take two names.
fn camo_swap(
    m: &mut Map,
    zones: &[&Assets],
    base: &str,
    camo: &str,
) -> Option<Vec<(String, String)>> {
    let (ab, xb) = whole_xmodel(zones, base)?;
    let (ac, xc) = whole_xmodel(zones, camo)?;
    let bones = |a: &Assets, x: &vcod_cod4::assets::model::XModel| -> Vec<String> {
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

/// `def`'s view weapon out of `a` (the zone holding the weapon): its
/// `gunModel[]`, `handModel`, `knifeModel` and `rocketModel` names and its
/// 33 view clips out of `zones` (`CG_RegisterWeapon`,
/// `CG_CreateWeaponViewModelXAnim`); `None` without a gun, hands or idle.
/// A camo slot sharing slot 0's mesh swaps its materials in
/// ([`camo_swap`]); any other is its own model.
fn view_def(
    m: &mut Map,
    a: &Assets,
    def: &vcod_cod4::assets::weapon::Weapon,
    zones: &[&Assets],
    clips: &mut Clips,
) -> Option<Arc<crate::cod4_viewmodel::ViewDef>> {
    use crate::cod4_viewmodel::ViewGun;
    let name = |id: vcod_cod4::assets::Id<vcod_cod4::assets::model::XModel>| {
        stub_name(&a.xmodels[id.index()].name).to_string()
    };
    let slots: Vec<Option<String>> = def
        .model_lists
        .get("gunModel")?
        .iter()
        .map(|id| id.map(name))
        .collect();
    let base = slots.first().cloned().flatten()?;
    let hands = def.models.get("handModel").map(|&id| name(id));
    let knife = def.models.get("knifeModel").map(|&id| name(id));
    let rocket = def.models.get("rocketModel").map(|&id| name(id));
    let hide_tags = def.hide_tags(a);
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
        hands,
        knife,
        rocket,
        anims,
        parts,
        ads_down: anim_name(32).is_some(),
        clip_name: def.strings.get("clipName").cloned().unwrap_or_default(),
        numbers: crate::cod4_viewmodel::ViewNumbers::from_weapon(def),
        note_sounds: note_sounds(a, def),
    }))
}

/// `notetrackSoundMap` (the notetrack sound step, `iw3mp.exe` 0x454a70)
/// up to the first empty key; a pair with no value is left out.
fn note_sounds(a: &Assets, def: &vcod_cod4::assets::weapon::Weapon) -> Vec<(String, String)> {
    def.notetrack_sound_map()
        .into_iter()
        .take_while(|&(key, _)| key != 0)
        .filter(|&(_, value)| value != 0)
        .map(|(key, value)| {
            let s = |i| vcod_cod4::anim::script_string(a, i).to_string();
            (s(key).to_ascii_lowercase(), s(value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    /// A mod's weapon files come off the iwds the server lists: not off the
    /// player's own iwd in the mod's directory.
    #[test]
    fn weapon_files_read_through_the_servers_iwd_list() {
        use vcod_cod4::net::pure::{IwdLists, iwd_checksum};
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
        let sound = |iwds: IwdLists| {
            let at = super::ServerPath {
                fs_game: Some("mods/m".into()),
                iwds,
            };
            let install = at.over(super::Install::at(root.path()).unwrap());
            let src = super::Cod4Source::open(&install).unwrap();
            let files = vcod_cod4::weapon_file::load_overlay(src.iwds(), src.iwds(), []);
            crate::cod4_audio::weapons_from(&[], &files)["ak47_mp"].sounds["fireSound"].clone()
        };
        assert_eq!(sound(IwdLists::default()), "own");
        let list = IwdLists::of(&format!("\\sv_iwds\\{stock} {server}"));
        assert_eq!(sound(list), "server");
    }

    /// What two loads of one level compare: the world's draw lists and
    /// entity text, the materials, the spawn, the sound files and the
    /// ambient alias.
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
            let mut sounds: Vec<_> = sounds.map(|(n, b)| (n.clone(), b.len())).collect();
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

    /// A map loaded again takes its zone and the stock zones from the
    /// cache, the walks the first load kept, and builds the same level; a
    /// load drops the zone of another map, a stand-in here
    /// (cod4-client-perf.md 34.7; the cache's own rules are
    /// `cod4_zones`' tests). Vacuous without `COD4_DIR`.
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
                root,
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
            cache.walked(path, true, walk).ok()
        };
        let i = vcod_cod4::install::Install::at(root).unwrap();
        let map_path = i.zone_path("english", "mp_crash").unwrap();
        let common_path = i.zone("english", "common_mp");
        let other = tempfile::NamedTempFile::new().unwrap();
        let walk = || Ok(crate::cod4_zones::empty_walk());
        cache.walked(other.path(), true, walk).unwrap();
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
    }

    /// A session whose gamestate precaches no model or weapon still loads
    /// as a session: its HUD, bodies' tree and prediction world. Vacuous
    /// without `COD4_DIR`.
    #[test]
    fn a_session_naming_no_entities_is_no_fly_mode() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let none = super::EntityAssets::default();
        let m = super::load_from(
            install.root(),
            &Default::default(),
            "mp_crash",
            super::Mode::Session(&none),
            None,
            None,
        )
        .unwrap();
        assert!(m.hud.is_some() && m.world.is_some() && m.bodies.is_some());
        assert!(m.ambient.is_some());
    }

    /// The session levels of the stock maps the live render tests play
    /// beside mp_crash and mp_crossfire build without a renderer: those
    /// tests return before their load where no adapter is found. One map
    /// at a time. Vacuous without `COD4_DIR`.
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
                install.root(),
                &Default::default(),
                map,
                super::Mode::Session(&none),
                None,
                None,
            )
            .unwrap_or_else(|e| panic!("{map}: {e:#}"));
            assert!(!m.bsp.soups.is_empty(), "{map}: no world geometry");
            assert!(
                m.hud.is_some() && m.world.is_some() && m.bodies.is_some(),
                "{map}"
            );
        }
    }

    /// A session's load builds the HUD's assets off the zones it walked
    /// for the map (keeping bulk data) as the HUD's own walk of them
    /// (dropping it) reads them. Vacuous without `COD4_DIR`.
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
        let m = super::load(install.root(), None, "mp_crash", &ents).unwrap();
        let shared = m.hud.expect("a session's load builds the HUD's assets");
        let own = vcod_cod4::hud::HudAssets::load(&install, "mp_crash").unwrap();
        fn sorted<K: Debug, V: Debug>(m: &HashMap<K, V>) -> Vec<String> {
            let mut v: Vec<String> = m.iter().map(|kv| format!("{kv:?}")).collect();
            v.sort();
            v
        }
        let keys = |m: &HashMap<String, _>| {
            let mut k: Vec<String> = m.keys().cloned().collect();
            k.sort();
            k
        };
        assert!(!own.images.is_empty() && !own.localize.is_empty());
        assert_eq!(shared.images, own.images);
        assert_eq!(shared.localize, own.localize);
        assert_eq!(shared.tables, own.tables);
        assert_eq!(shared.gametypes, own.gametypes);
        assert_eq!(shared.gametype_order, own.gametype_order);
        assert_eq!(sorted(&shared.kill_icons), sorted(&own.kill_icons));
        assert_eq!(sorted(&shared.windows), sorted(&own.windows));
        assert_eq!(sorted(&shared.compass), sorted(&own.compass));
        assert_eq!(sorted(&shared.rank_icons), sorted(&own.rank_icons));
        assert_eq!(sorted(&shared.rank_levels), sorted(&own.rank_levels));
        assert_eq!(sorted(&shared.weapon_hud), sorted(&own.weapon_hud));
        assert_eq!(sorted(&shared.weapon_info), sorted(&own.weapon_info));
        assert_eq!(keys(&shared.script_menus), keys(&own.script_menus));
        for (a, b) in [
            (format!("{:?}", shared.fonts), format!("{:?}", own.fonts)),
            (format!("{:?}", shared.stance), format!("{:?}", own.stance)),
            (
                format!("{:?}", shared.killcam),
                format!("{:?}", own.killcam),
            ),
            (format!("{:?}", shared.arenas), format!("{:?}", own.arenas)),
        ] {
            assert_eq!(a, b);
        }
    }

    /// Fly mode under `fs_game mods/ModWarfare`, the install's stock
    /// example mod: the map loads with `mod.ff` beside it and its
    /// `_load` zone's loading screen, and the search path reads the mod's
    /// iwd over `main/`'s (cod4-fastfile.md 13).
    /// Vacuous without `COD4_DIR` or the mod.
    #[test]
    fn cod4_fly_loads_under_a_mod() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let g = Some("mods/ModWarfare");
        let Some(dir) = install.clone().with_fs_game(g).game_dir() else {
            return;
        };
        let fs = super::open_fs(install.root(), g, None).unwrap();
        let stock = super::open_fs(install.root(), None, None).unwrap();
        let mod_iwd = vcod_common::pk3::Pk3Fs::open_iwd(&dir, None).unwrap();
        let logo = "images/logo_cod2.iwi";
        assert_eq!(fs.read(logo), mod_iwd.read(logo));
        assert_ne!(stock.read(logo), mod_iwd.read(logo));
        let m = super::load(install.root(), g, "mp_crash", &Default::default()).unwrap();
        assert!(!m.bsp.soups.is_empty());
        // `mp_crash_load.ff`'s `$levelbriefing` decodes off the iwds.
        let walked = super::walk_load_zone(install.root(), g, "mp_crash").unwrap();
        let i = install.with_fs_game(g);
        let mut src = vcod_cod4::source::Cod4Source::open(&i).unwrap();
        let shot = super::load_zone(&i, "mp_crash", &mut src, None);
        assert_eq!(shot.as_deref(), Some("loadscreen_mp_crash"));

        assert_eq!(walked.levelshot.as_deref(), Some("loadscreen_mp_crash"));
    }

    /// The effects' model elements load with the entity models, so the
    /// fx system's debris finds its xmodel (cod4-effects.md 9): every
    /// model element of mp_crash's and `common_mp`'s effects whose xmodel
    /// a zone holds whole. Vacuous without `COD4_DIR`.
    #[test]
    fn effect_model_elements_load_with_the_entity_models() {
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let (models, _, _) =
            super::load_bodies(install.root(), "mp_crash", &Default::default()).unwrap();
        let common = super::Zone::open_path(&install.zone("english", "common_mp")).unwrap();
        let a = super::walk(common, super::WalkOptions { keep_bulk: false })
            .unwrap()
            .assets;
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

    /// Fly mode over mp_crash plays what a session on it does (C4-19's
    /// createfx ambience, cod4-effects.md 11): the map script's
    /// `ambient_crash` reaches the mixer, and the 36 createfx effects
    /// stand settled on the first frames and keep running. Vacuous
    /// without `COD4_DIR`.
    #[test]
    fn cod4_fly_mode_runs_the_maps_effects_and_ambient() {
        use crate::audio::{AudioOpts, AudioSystem};
        let Some(install) = vcod_cod4::testing::cod4_install() else {
            return;
        };
        let (mut av, files) = super::load_fly_av(install.root(), "mp_crash").unwrap();
        assert_eq!(av.ambient.as_deref(), Some("ambient_crash"));
        let mut fs = super::open_fs(install.root(), None, None).unwrap();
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
