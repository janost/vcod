//! CoD4 1.7's level on the shared host: its zones as the asset source, its
//! scripts off the zones' rawfiles, its configstring layout and the state
//! its game module keeps beside the shared tables (docs/research/cod4-gsc.md).
//! [`load`] builds the host and runs the bootstrap.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use glam::Vec3;
use vcod_cod4::assets::misc::StringTable;
use vcod_cod4::install::Install;
use vcod_cod4::source::Cod4Source;
use vcod_common::asset_source::AssetSource;
use vcod_common::net::protocol::{Cod1Wire, CsLayout, CursorHints};
use vcod_gsc::ScriptSource;

use crate::defs::Defs;
use crate::game::combat::Attacker;
use crate::game::script::{Carry, LevelMap, ScriptRuntime};
use crate::server::MAX_CLIENTS;

mod archive;
pub mod bot_feed;
pub mod bullet;
pub mod clip;
pub mod combat;
pub mod corpse;
pub(crate) mod dvars;
pub mod entity_damage;
pub mod item;
pub mod level;
pub mod light;
pub mod missile;
pub mod push;
pub mod radius;
mod turret;
mod turret_place;
pub(crate) use turret::slew_home_x87;
mod use_key;
pub mod vehicle;
pub mod weapons;
pub mod wire;

#[cfg(test)]
pub(crate) mod boot;
#[cfg(test)]
pub(crate) mod census;
#[cfg(test)]
mod push_tests;
#[cfg(test)]
mod turret_tests;

/// 1.7's configstring blocks, from the first slot each indexer in `cod4_lnxded` writes to the last
/// it scans (cod4-handshake.md 5). An indexer that takes a name (0x80cae70, 0x80cac52) starts one
/// past its block's base; the status icon, head icon and menu loops start on it.
pub const CS_LAYOUT_COD4: CsLayout = CsLayout {
    ranges: [
        // Unrolled over 0x8d3..0x8da (0x80bc95d..0x80bca91).
        (2259, 2266), // StatusIcon
        // 0x8db up to 0x8ea (0x80bc62e, 0x80bc664).
        (2267, 2281), // HeadIcon
        // From 0x8ea, 32 slots (0x80cb1b2).
        (2283, 2313), // Tag
        // 0x33e plus 1..511 (0x80cac45, 0x80cad3d).
        (831, 1341), // Model
        // From 0x53e, 256 slots (0x80cb114).
        (1343, 1597), // SoundAlias
        // From 0x63e, 100 slots (0x80cb17f).
        (1599, 1697), // Effect
        // From 0x6a2, 256 slots (0x80bdfa5).
        (1699, 1953), // FxTag
        // From 0x7a2, 16 slots (0x80cb14a).
        (1955, 1969), // ShellShock
        // 0x7b2 up to 0x7d2 (0x80bcc6c, 0x80bcc7c).
        (1970, 2001), // Menu
        // From 0x135, 512 slots (0x80cb266).
        (310, 820), // Localized
        // From 0x7d2, 256 slots (0x80cb202).
        (2003, 2257), // Shader (server materials)
    ],
    // The mirrored dvars (flag 0x100): names from 0x14, 0x80 of them
    // (0x8175017..0x817502e), each value 0x80 past its name (0x8174378).
    cvar_names: (20, 147),
    cvar_values: 148,
    // `setHintString`'s 32 slots from 0x115 (0x80c6270, the bound at
    // 0x80c6267; `Too many different hintstring values`, 0x821f224).
    hint_strings: 277,
    match_timeout: None,
    // `callvote`'s time, string, yes and no at 0xd..0x10 (0x80ae074..0x80ae0d2).
    vote: 13,
    // Fog, the end time and the winner are the slots the captures carry
    // (cod4-handshake.md 5).
    fog: 9,
    level_start: 11,
    // `g_motd`'s value, after the worldspawn's `message` at 3 (0x80c82bd).
    motd: 10,
    winner: 19,
};

/// `SV_SetConfigstring` (0x8173e54) refuses an index above 2441, as the wire's
/// `vcod_cod4::net::parse::MAX_CONFIGSTRINGS`.
pub const MAX_CONFIGSTRINGS: usize = 2442;

/// The level time the match ends (`setGameEndTime`).
pub const CS_GAMEENDTIME: usize = 11;
/// The map centre `setMapCenter` writes.
pub const CS_MAPCENTER: usize = 12;
pub const CS_AMBIENT: usize = 821;
pub const CS_NORTHYAW: usize = 822;
pub const CS_MINIMAP: usize = 823;
pub const CS_VISIONSET_NAKED: usize = 824;
pub const CS_VISIONSET_NIGHT: usize = 825;
/// `beginLocationSelection`'s materials, three slots.
pub const CS_LOC_SEL_MTLS: usize = 827;
/// The weapon files, space-separated, `defaultweapon_mp` first.
pub const CS_WEAPONFILES: usize = 2258;
pub const CS_ITEMS: usize = 2314;
/// The items bitstring's 32 digits, four weapons each.
pub const MAX_WEAPONS: usize = 128;

/// The host's CoD1-shaped protocol for a CoD4 level: CoD2's shim with 1.7's
/// configstring blocks. The host builds its entities in these fields and
/// [`wire::ent4`] moves them into 1.7's `entityState_t`.
pub static COD4_HOST_PROTO: Cod1Wire = {
    use vcod_cod2::net::PROTOCOL_118 as P;
    let shim = P.as_cod1_shim();
    Cod1Wire {
        transport: P.transport,
        entity_fields: P.entity_fields,
        vehicle_fields: &[],
        vehicle_field_slots: &[],
        player_fields: P.player_fields,
        client_fields: P.client_fields,
        entity_slots: shim.entity_slots,
        player_slots: shim.player_slots,
        client_slots: shim.client_slots,
        pm_flags_to_v1: shim.pm_flags_to_v1,
        pm_flags_from_v1: shim.pm_flags_from_v1,
        map_restart_command: P.map_restart_command,
        eflags_to_v1: shim.eflags_to_v1,
        eflags_from_v1: shim.eflags_from_v1,
        event_from_v1: shim.event_from_v1,
        max_weapons: P.max_weapons,
        cursor_hints: CursorHints {
            // `cod4_lnxded` 0x826ce30.
            names: &[
                "HINT_NOICON",
                "HINT_ACTIVATE",
                "HINT_HEALTH",
                "HINT_FRIENDLY",
            ],
            health: 0,
            weapon: 0,
        },
        hud: P.hud,
        usercmd_weapon_bits: P.usercmd_weapon_bits,
        cs: CS_LAYOUT_COD4,
        et_events: P.et_events,
        event_to_v1: shim.event_to_v1,
        mod_to_v1: shim.mod_to_v1,
        pure_dlls: ["", ""],
        team_colour_codes: false,
    }
};

/// 1.7's tables. The weapon list is empty here: the level's weapons are
/// [`Cod4HostState::weapons`] and `table`. `modNames` in the order `cod4_lnxded` registers them (0x80a4109).
pub static COD4_DEFS: Defs = Defs {
    proto: &COD4_HOST_PROTO,
    weapons: std::borrow::Cow::Borrowed(""),
    mod_names: &[
        "MOD_UNKNOWN",
        "MOD_PISTOL_BULLET",
        "MOD_RIFLE_BULLET",
        "MOD_GRENADE",
        "MOD_GRENADE_SPLASH",
        "MOD_PROJECTILE",
        "MOD_PROJECTILE_SPLASH",
        "MOD_MELEE",
        "MOD_HEAD_SHOT",
        "MOD_CRUSH",
        "MOD_TELEFRAG",
        "MOD_FALLING",
        "MOD_SUICIDE",
        "MOD_TRIGGER_HURT",
        "MOD_EXPLOSIVE",
        "MOD_IMPACT",
    ],
    // The obituary's flagged means: CoD2's and `MOD_IMPACT`.
    mod_flagged: &[7, 8, 9, 11, 12, 15],
};

/// The zones a 1.7 server loads ahead of the map's (the three
/// `sv_referencedFFNames` lists, cod4-handshake.md 5).
pub const BASE_ZONES: [&str; 2] = ["code_post_gfx_mp", "common_mp"];

/// The zones walked for a level: the asset source over them and the
/// install's iwds, and their string tables by lowercased name.
pub struct Cod4Zones {
    pub source: Rc<Cod4Source>,
    pub string_tables: HashMap<String, Rc<StringTable>>,
    /// Every sound alias of all the server's zones, lowercased (`soundExists`): the level's load
    /// fills it, since the localized ones hold most and carry nothing else a script reads.
    pub sound_aliases: Rc<HashSet<String>>,
    /// Every weapon file the zones carry, lowercased, with the models its
    /// registration indexes: the 16 `worldModel`s then `projectileModel`
    /// ([`crate::game::builtins::cod4::register_weapon`]).
    pub weapon_files: HashMap<String, Rc<WeaponFile>>,
    /// Each xmodel's bone names in its order, by lowercased model name
    /// (`hidePart`'s bits).
    pub model_bones: HashMap<String, Rc<Vec<String>>>,
    /// Each xmodel's bones with no anim as 1.7's skeleton composes them
    /// (`vcod_cod4::skel`), model space, by lowercased model name
    /// (`getTagOrigin`).
    pub model_tags: HashMap<String, Rc<ModelTags>>,
    /// Each xmodel's bone parents and radius by lowercased name
    /// ([`ModelRig`]).
    pub model_rigs: HashMap<String, Rc<ModelRig>>,
    /// Each xmodel's collision surfaces (`collSurfs`, model space at the
    /// bind pose) by lowercased name, for models whose `collLod` is not
    /// negative: what `DObjGeomTraceline` traces on a vehicle.
    pub model_coll: HashMap<String, Arc<Vec<vcod_cod4::assets::model::XModelCollSurf>>>,
    /// Every xanim's length and notetracks, by lowercased name
    /// (`getAnimLength`, `animHasNotetrack`, `getNotetrackTimes`).
    pub anim_clips: HashMap<String, Rc<AnimClip>>,
    pub map: vcod_cod4::map::ServerMap,
    /// The map zone's clip map; `None` when it does not build.
    pub clip: Option<Arc<vcod_cod4::collision::ClipMap>>,
    /// The player animtree, its clips and every xmodel's skeleton and hit
    /// boxes, what the shots pose bodies with (`combat`); `None` when the
    /// tree does not load.
    pub bodies: Option<std::sync::Arc<vcod_cod4::anim::BodySource>>,
    /// `main/`'s iwds for the scripts' file reads, kept for the level's `fast_restart`s: a reopen
    /// indexes every file again (cod4-server-frame.md 9).
    pub iwds: std::cell::OnceCell<Rc<vcod_common::pk3::Pk3Fs>>,
    /// The mantle clips out of these zones, the mod's first.
    pub mantle: Option<&'static vcod_cod4::pmove::mantle::MantleAnims>,
}

impl Cod4Zones {
    /// [`BASE_ZONES`] then `map`'s zone, from `install`'s `zone/english/`.
    pub fn load(install: &Install, map: &str) -> anyhow::Result<Cod4Zones> {
        let mut zones = Vec::new();
        for z in BASE_ZONES {
            let path = install.zone("english", z);
            zones.push(vcod_cod4::walk::walk_file(&path, Default::default())?.assets);
        }
        let (m, walked) = vcod_cod4::map::ServerMap::load(install, "english", map)?;
        zones.push(walked.assets);
        Self::from_zones(install, zones, None, m)
    }

    /// The level over zones already walked, in load order, the map's last,
    /// and a mod's `mod.ff`, whose assets win over all of them
    /// (cod4-fastfile.md 13).
    pub fn from_zones(
        install: &Install,
        mut zones: Vec<Arc<vcod_cod4::assets::Assets>>,
        mod_zone: Option<Arc<vcod_cod4::assets::Assets>>,
        map: vcod_cod4::map::ServerMap,
    ) -> anyhow::Result<Cod4Zones> {
        let mut source = Cod4Source::open(install)?;
        let mut string_tables = HashMap::new();
        let mut weapon_files = HashMap::new();
        let mut model_bones = HashMap::new();
        let clip = zones.split_last().and_then(|(a, base)| {
            let base: Vec<_> = mod_zone
                .iter()
                .chain(base.iter().rev())
                .map(|z| z.as_ref())
                .collect();
            vcod_cod4::collision::ClipMap::from_zones(a, &base)
                .map_err(|e| log::warn!("cod4: clip map: {e:#}"))
                .ok()
                .map(Arc::new)
        });
        let mut skeletons = HashMap::new();
        let mut anim_clips = HashMap::new();
        let mut model_coll = HashMap::new();
        let mut model_rigs = HashMap::new();
        for assets in mod_zone.iter().chain(&zones) {
            for x in &assets.xanims {
                let name = x.name.to_ascii_lowercase();
                if name.starts_with(',') || anim_clips.contains_key(&name) {
                    continue;
                }
                if let Err(e) = x.check_rates() {
                    log::warn!("cod4: script anim {e:#}");
                    continue;
                }
                let notes = x
                    .notify
                    .iter()
                    .map(|&(n, t)| (vcod_cod4::anim::script_string(assets, n).to_string(), t))
                    .collect();
                let length = if x.frequency == 0.0 {
                    0.0
                } else {
                    1.0 / x.frequency
                };
                let root = vcod_cod4::rootmotion::RootClip::of(x);
                anim_clips.insert(
                    name,
                    Rc::new(AnimClip {
                        length,
                        notes,
                        root,
                    }),
                );
            }
        }
        for assets in mod_zone.iter().chain(&zones) {
            for x in &assets.xmodels {
                if x.name.starts_with(',') || x.bone_names.is_empty() {
                    continue;
                }
                if let Ok(m) = vcod_cod4::anim::skeleton_model(assets, x) {
                    let key = x.name.to_ascii_lowercase();
                    model_rigs.entry(key.clone()).or_insert_with(|| {
                        Rc::new(ModelRig {
                            parents: m.bones.iter().map(|b| b.parent).collect(),
                            radius: x.radius,
                            skel: vcod_cod4::skel::SkelModel::of(x),
                            base: vcod_cod4::skel::base_mats(x),
                        })
                    });
                    skeletons.entry(key).or_insert(m);
                }
                if x.coll_lod >= 0 && !x.coll.is_empty() {
                    model_coll
                        .entry(x.name.to_ascii_lowercase())
                        .or_insert_with(|| x.coll.clone());
                }
            }
        }
        // Without the skeleton's arrays, the zone's `baseMat` stands in.
        let model_tags = skeletons
            .iter()
            .map(|(k, m): (&String, &vcod_common::model::Model)| {
                let posed = model_rigs
                    .get(k)
                    .and_then(|r| r.skel.as_ref())
                    .map(|s| s.base_pose());
                let tags = m
                    .bones
                    .iter()
                    .enumerate()
                    .map(|(i, b)| match posed.as_ref().and_then(|p| p.get(i)) {
                        Some(p) => (
                            b.name.clone(),
                            glam::Vec3::from(p.trans),
                            glam::Quat::from_array(p.quat).normalize(),
                        ),
                        None => (b.name.clone(), b.pos, b.rot),
                    })
                    .collect();
                (k.clone(), Rc::new(tags))
            })
            .collect();
        let refs: Vec<&vcod_cod4::assets::Assets> = mod_zone
            .iter()
            .chain(zones.iter().rev())
            .map(|a| a.as_ref())
            .collect();
        // `Mantle_CreateAnims`: the clips pmove's `Rules` take.
        let mantle = vcod_cod4::pmove::mantle::install(&refs);
        let bodies = vcod_cod4::anim::BodySource::from_zones(&refs, skeletons)
            .inspect_err(|e| log::warn!("cod4: player anims: {e:#}, shots meet no body"))
            .ok()
            .map(std::sync::Arc::new);
        // The first zone to name an asset keeps it: the mod's ahead.
        let has_mod = mod_zone.is_some();
        let mut mod_assets = None;
        zones.splice(0..0, mod_zone);
        for (i, assets) in zones.into_iter().enumerate() {
            for x in &assets.xmodels {
                // A model a zone takes from another carries a leading comma
                // and no bones of its own.
                if x.name.starts_with(',') || x.bone_names.is_empty() {
                    continue;
                }
                let names = x
                    .bone_names
                    .iter()
                    .map(|&i| vcod_cod4::anim::script_string(&assets, i).to_string())
                    .collect();
                model_bones
                    .entry(x.name.to_ascii_lowercase())
                    .or_insert_with(|| Rc::new(names));
            }
            for w in &assets.weapons {
                let model = |id: &vcod_cod4::assets::Id<_>| {
                    assets.xmodels[id.index()]
                        .name
                        .trim_start_matches(',')
                        .to_string()
                };
                let world_models: Vec<Option<String>> = w
                    .model_lists
                    .get("worldModel")
                    .into_iter()
                    .flatten()
                    .map(|m| m.as_ref().map(model))
                    .collect();
                let projectile = w.models.get("projectileModel").map(model);
                weapon_files
                    .entry(w.name.to_ascii_lowercase())
                    .or_insert_with(|| Rc::new(WeaponFile::of(w, world_models, projectile)));
            }
            for t in &assets.string_tables {
                string_tables
                    .entry(t.name.to_ascii_lowercase())
                    .or_insert_with(|| Rc::new(t.clone()));
            }
            if has_mod && i == 0 {
                // Over the zones that load after it too, by its flags.
                mod_assets = Some(assets);
            } else {
                source.add_zone(assets);
            }
        }
        if let Some(m) = mod_assets {
            source.add_zone_flagged(m, vcod_cod4::install::zone_flags::MOD);
        }
        if install.fs_game().is_some() {
            weapon_files = weapon_files_on_disk(&source, weapon_files);
        }
        Ok(Cod4Zones {
            source: Rc::new(source),
            string_tables,
            sound_aliases: Rc::default(),
            weapon_files,
            model_bones,
            model_tags,
            model_rigs,
            model_coll,
            anim_clips,
            map,
            clip,
            bodies,
            iwds: Default::default(),
            mantle,
        })
    }
}

/// One model's bones at its bind pose: name, model-space origin and turn.
pub type ModelTags = Vec<(String, glam::Vec3, glam::Quat)>;

/// What a DObj of one xmodel reads beside [`ModelTags`]: each bone's parent (-1 for a root) and the
/// radius, which `DObjGetBounds` (0x81ac44c) makes the entity's box on every axis.
#[derive(Debug)]
pub struct ModelRig {
    pub parents: Vec<i32>,
    pub radius: f32,
    /// What 1.7's DObj skeleton composes the bones from
    /// (`vcod_cod4::skel`); `None` when the zone's arrays are short.
    pub skel: Option<vcod_cod4::skel::SkelModel>,
    /// The zone's `baseMat`s, what a posed bone is told moved against
    /// (`XModelTraceLineAnimated`).
    pub base: Vec<vcod_cod4::skel::AnimMat>,
}

/// What registering one weapon file touches.
pub struct WeaponFile {
    /// `worldModel[0..16]`, `None` where one is empty (`getWeaponModel`).
    pub world_models: Vec<Option<String>>,
    /// The 16 `worldModel`s then `projectileModel`, the ones it has.
    pub models: Vec<String>,
    /// `altWeapon`, registered right after it.
    pub alt: Option<String>,
    /// The def fields the loadout reads.
    pub def: weapons::WeaponDef4,
    /// The def fields pmove's weapon half and the shots read.
    pub pm: Option<vcod_cod4::pmove::weapon::WeaponDef>,
    /// `useHintString` and `dropHintString` (+2012, +2016), which
    /// `G_RegisterWeapon` takes hint-string slots for, `None` when empty.
    pub use_hint: Option<String>,
    pub drop_hint: Option<String>,
    /// A turret's `playerSpread` (+1968), the gunner's spread in degrees.
    pub player_spread: f32,
}

impl WeaponFile {
    /// The file off a weapon's struct, its world models and projectile
    /// named.
    fn of(
        w: &vcod_cod4::assets::weapon::Weapon,
        world_models: Vec<Option<String>>,
        projectile: Option<String>,
    ) -> WeaponFile {
        let mut def = weapons::WeaponDef4::of(w);
        def.projectile_model = projectile.as_deref().map(str::to_ascii_lowercase);
        let models = world_models
            .iter()
            .flatten()
            .cloned()
            .chain(projectile)
            .collect();
        let alt = w
            .strings
            .get("altWeapon")
            .filter(|a| !a.is_empty())
            .map(|a| a.to_ascii_lowercase());
        let hint = |k: &str| w.strings.get(k).filter(|s| !s.is_empty()).cloned();
        WeaponFile {
            world_models,
            models,
            alt,
            def,
            pm: vcod_cod4::pmove::weapon::WeaponDef::of(w),
            use_hint: hint("useHintString"),
            drop_hint: hint("dropHintString"),
            player_spread: w
                .raw
                .get(1968..1972)
                .map_or(0.0, |b| f32::from_le_bytes(b.try_into().unwrap())),
        }
    }
}

/// Under a set `fs_game` `BG_LoadWeaponDef` reads `weapons/mp/<name>` off the search path
/// (cod4-fastfile.md 13). The zone's struct stands in for a name whose file and
/// `defaultweapon_mp`'s both fail.
fn weapon_files_on_disk(
    source: &Cod4Source,
    mut zone: HashMap<String, Rc<WeaponFile>>,
) -> HashMap<String, Rc<WeaponFile>> {
    let files = vcod_cod4::weapon_file::load_overlay(source, source.iwds(), zone.keys().cloned());
    let mut out = HashMap::new();
    for (name, t) in files {
        let world = t
            .model_lists
            .get("worldModel")
            .cloned()
            .unwrap_or_else(|| vec![None; 16]);
        let projectile = t.models.get("projectileModel").cloned();
        let mut f = WeaponFile::of(&t.weapon, world, projectile);
        if let Some(guns) = t.model_lists.get("gunModel") {
            f.def.gun_models = weapons::gun_bits(guns.iter().map(Option::is_some));
        }
        zone.remove(&name);
        out.insert(name, Rc::new(f));
    }
    out.extend(zone);
    out
}

/// The scripts a CoD4 level compiles: a directory's loose `.gsc` first,
/// when one is named (the probe override, as `fs_game` makes retail read
/// loose files), then the zones' rawfiles.
pub struct Cod4Scripts {
    assets: Rc<dyn AssetSource>,
    overrides: Option<PathBuf>,
}

impl Cod4Scripts {
    pub fn new(assets: Rc<dyn AssetSource>, overrides: Option<PathBuf>) -> Cod4Scripts {
        Cod4Scripts { assets, overrides }
    }
}

impl ScriptSource for Cod4Scripts {
    fn read(&self, canonical: &str) -> Option<String> {
        let path = format!("{canonical}.gsc");
        if let Some(dir) = &self.overrides
            && let Some(rel) = vcod_common::game_dir::confined_rel_path(&path)
            && let Ok(text) = std::fs::read(dir.join(rel))
        {
            return Some(vcod_common::text::latin1(&text));
        }
        let bytes = self.assets.read(&path)?;
        Some(vcod_common::text::latin1(&bytes))
    }
}

/// One `tableLookup` column's index: the table it was built on, and each
/// cell's lowercased text to the first row holding it.
pub type TableIndex = (Rc<StringTable>, HashMap<String, usize>);

/// What CoD4's game module keeps on the host that CoD1's has no field for
/// ([`crate::game::host::GameHost::cod4`]).
pub struct Cod4HostState {
    /// Where a map vote looks its map up.
    pub install: Option<Install>,
    pub string_tables: HashMap<String, Rc<StringTable>>,
    pub sound_aliases: Rc<HashSet<String>>,
    /// `tableLookup`'s index by table and search column: each cell's
    /// lowercased text to the first row holding it, built on the first
    /// lookup in that column of the table it holds.
    pub table_index: HashMap<(String, usize), TableIndex>,
    /// Each slot's stats block (`getStat`/`setStat`): the client's own
    /// once its `stats` packets are in, a fresh profile's before.
    pub stats: Vec<vcod_cod4::net::stats::Stats>,
    /// The weapons the level named, index 1 first (configstring
    /// [`CS_WEAPONFILES`]).
    pub weapons: Vec<String>,
    /// The same weapons' defs and ammo slots, by number.
    pub table: weapons::Cod4Weapons,
    /// Every weapon file the zones carry and the models it registers
    /// ([`Cod4Zones::weapon_files`]; `precacheItem` refuses others).
    pub weapon_files: HashMap<String, Rc<WeaponFile>>,
    pub model_bones: HashMap<String, Rc<Vec<String>>>,
    /// `s.partBits` of each entity `hidePart` touched, by number, with the
    /// handle it was set on: one bit per bone of its model.
    pub part_bits: HashMap<u32, (vcod_gsc::EntId, [u32; 4])>,
    /// `script_struct` blocks in lump order, for the load to turn into
    /// `level.struct` once the spawn pass is done.
    pub script_structs: Vec<Vec<(String, String)>>,
    pub clients: Vec<Cod4ClientState>,
    /// The tenth and later arguments of the damage and killed callbacks
    /// (`timeOffset`, `deathAnimDuration`), set around each call.
    pub callback: crate::game::host::Cod2CallbackArgs,
    /// What `finishPlayerDamage` did to each victim's playerstate, for the
    /// level to apply (`combat::Damage4`).
    pub damage_ops: Vec<combat::Damage4>,
    /// The live grenades `player_die` drops, for the level to fire
    /// (`combat::DeathGrenade4`).
    pub death_grenades: Vec<combat::DeathGrenade4>,
    pub items: Vec<combat::Item4>,
    /// The map's weapons until `FinishSpawningItem` places them, each with its level time. No
    /// client is sent or touches one before.
    pub placing: Vec<(i32, combat::Item4)>,
    /// The grenades in the world and the fuses' burst entities
    /// (`missile`).
    pub missiles: Vec<missile::Missile4>,
    pub bursts: Vec<missile::Burst4>,
    /// The clients a bullet's antilag moved (`G_AntiLagRewindClientPos`
    /// at 0x808a71c) at their rewound `r.currentOrigin`, until its restore
    /// (0x808a99a): what a `dropItem` inside the round's damage reads.
    pub antilag: HashMap<usize, glam::Vec3>,
    /// The bodies a script's tag read posed first in a frame (slot, level time, the eased
    /// controls): 1.7 eases the controls once in a frame, at the first pose, whoever asks
    /// (cod4-combat.md 3.3).
    pub script_poses: Vec<(usize, i32, vcod_common::playerpose::Controllers)>,
    pub clip: Option<Arc<vcod_cod4::collision::ClipMap>>,
    /// The process's glibc `rand()`, seeded by `G_InitGame`'s `srand` (0x80b56ee) at each load
    /// (cod4-combat.md 10.9). The scripts' `randomInt` and `randomFloat` draw elsewhere.
    pub rand: vcod_common::rng::GlibcRand,
    /// The effect entities `spawnFx` and `playLoopedFx` made, by handle
    /// (`builtins::cod4_script`); the level sends each while it lives.
    pub fx: HashMap<vcod_gsc::EntId, Fx4>,
    /// Every xanim the zones carry, by lowercased name
    /// ([`Cod4Zones::anim_clips`]).
    pub anim_clips: HashMap<String, Rc<AnimClip>>,
    /// The player animtree with its script, once the level has loaded them.
    pub anims: Option<Arc<vcod_common::animtree::PlayerAnims>>,
    /// Each body queue corpse's `legsAnim`, by entity number
    /// (`getCorpseAnim`).
    pub corpse_anims: HashMap<u32, u32>,
    pub model_tags: HashMap<String, Rc<ModelTags>>,
    pub model_rigs: HashMap<String, Rc<ModelRig>>,
    pub model_coll: HashMap<String, Arc<Vec<vcod_cod4::assets::model::XModelCollSurf>>>,
    /// `level.teamHasRadar` by team (none, axis, allies).
    pub team_radar: [bool; 3],
    /// `detonate`'s grenades, each with its new parent (`Some(None)` the
    /// world, `None` unchanged), for the next missile pass.
    pub detonations: Vec<(vcod_gsc::EntId, Option<Option<usize>>)>,
    /// `spawnPlane`'s planes, each with its `teamAndOwnerIndex`
    /// (`vehicle`).
    pub planes: HashMap<vcod_gsc::EntId, u32>,
    pub helis: Vec<vehicle::Heli4>,
    /// `physicsLaunch`'s entities: the launch's level time, contact point
    /// and force, which the client's physics flies from (`TR_PHYSICS`).
    pub physics: HashMap<vcod_gsc::EntId, (i32, [f32; 3], [f32; 3])>,
    /// `fireWeapon`'s rounds, for the level's next vehicle pass.
    pub vehicle_shots: Vec<vehicle::VehShot>,
    /// The missile attractors and repulsors' 32 slots (0x8361a80,
    /// `missile::Attractor`).
    pub attractors: [Option<missile::Attractor>; missile::MAX_ATTRACTORS],
    /// The bodies the level's last frame linked, what the script traces cut.
    pub trace_bodies: Vec<clip::Body4>,
    /// The linked brush entities, ascending by number: each frame collects them and
    /// [`GameHost::pose_clip`] moves one.
    pub brushes: Rc<Vec<clip::Brush4>>,
    /// Each model and attachment set's box (`entity_damage::shot_boxes`):
    /// its surfaces and tags never change.
    pub(crate) box_bounds: entity_damage::BoxBounds,
    /// The same frame's playing bodies posed (`combat::PosedBody4`), what
    /// the locational script traces score instead of their boxes.
    pub posed_bodies: Vec<combat::PosedBody4>,
    /// The map's comworld lights ([`Cod4Zones::map`]), what a `pl#` key
    /// names.
    pub primary_lights: Rc<Vec<vcod_cod4::map::PrimaryLight>>,
    /// The `light` entities `SP_light` kept, each with its light's index
    /// and what it sends (`light::spawn`).
    pub light_ents: HashMap<vcod_gsc::EntId, (u16, vcod_cod4::light_entity::LightState)>,
}

pub const ET_FX: u32 = 8;
pub const ET_LOOP_FX: u32 = 9;

/// One effect entity as it goes out: `un1` the effect id, its place and
/// angles, `time2` the start `triggerFx` set, and a loop's
/// `lerp.u.loopFx` cull distance and period.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx4 {
    pub etype: u32,
    pub fx: i32,
    pub origin: [f32; 3],
    pub angles: [f32; 3],
    pub time2: i32,
    pub cull: f32,
    pub period_ms: i32,
}

impl Fx4 {
    pub fn entity(&self, n: u32) -> vcod_cod4::net::delta::EntityState {
        use missile::ET_GENERAL;
        use vcod_cod4::es_word;
        use vcod_cod4::net::delta::EntityState;
        let mut e = EntityState::default();
        e.0[0] = n;
        e.0[1] = self.etype;
        e.0[es_word!(ET_GENERAL, "un1")] = self.fx as u32;
        e.0[es_word!(ET_GENERAL, "time2")] = self.time2 as u32;
        for k in 0..3 {
            e.0[es_word!(ET_GENERAL, 3 "lerp.pos.trBase")[k]] = self.origin[k].to_bits();
            e.0[es_word!(ET_GENERAL, 3 "lerp.apos.trBase")[k]] = self.angles[k].to_bits();
        }
        if self.etype == ET_LOOP_FX {
            e.0[es_word!(ET_LOOP_FX, "lerp.u.loopFx.cullDist")] = self.cull.to_bits();
            e.0[es_word!(ET_LOOP_FX, "lerp.u.loopFx.period")] = self.period_ms as u32;
        }
        e
    }
}

/// One xanim's length in seconds (`1 / frequency`) and its notetracks,
/// each with its time as a fraction of the clip.
#[derive(Clone, Debug, Default)]
pub struct AnimClip {
    pub length: f32,
    pub notes: Vec<(String, f32)>,
    /// The root's motion, for a corpse's death anim (`corpse`).
    pub root: Option<vcod_cod4::rootmotion::RootClip>,
}

/// The minimap's frame as `GScr_SetMiniMap` keeps it: north off
/// configstring 822, the upper left corner and the world size along the
/// map's axes off 823.
pub struct Compass {
    pub north: [f32; 2],
    pub upper_left: [f32; 2],
    pub world_size: [f32; 2],
}

impl Compass {
    /// The world point under a location cursor (`usercmd.selectedLocation`), summed in
    /// `ClientThink_real`'s order (0x80a662f): each side's fraction of the minimap, `(c + 128) /
    /// 255`, turned onto the map's axes from the upper left corner. The height is 0.
    pub fn world_point(&self, cursor: [u8; 2]) -> [f32; 3] {
        let [across, down] = std::array::from_fn(|k| {
            (f32::from(cursor[k] as i8) + 128.0) / 255.0 * self.world_size[k]
        });
        let [cos, sin] = self.north;
        let [left, top] = self.upper_left;
        [
            across * sin + left - down * cos,
            top - across * cos - down * sin,
            0.0,
        ]
    }
}

/// The radius of entity `id`'s DObj: its models' xmodel radii summed, base then attachments
/// (0x81ac948). `None` with no model, which makes no DObj (cod4-collision.md 3.4.1.5.1).
pub fn dobj_radius(
    host: &crate::game::host::GameHost,
    cx: &vcod_gsc::Cx,
    id: vcod_gsc::EntId,
    model: &str,
) -> Option<f32> {
    if model.is_empty() {
        return None;
    }
    let rigs = &host.cod4().model_rigs;
    let radius = |m: &str| {
        rigs.get(&m.to_ascii_lowercase())
            .map_or(0.0, |r| f64::from(r.radius))
    };
    let attached = host.ents.get(id).map_or(&[][..], |e| &e.attachments[..]);
    let sum = attached
        .iter()
        .fold(radius(model), |r, &(m, _)| r + radius(cx.resolve(m)));
    Some(sum as f32)
}

/// What `.model`'s collision surfaces add to the script model `id`'s own empty box when it pushes
/// (`G_MoverTeam` 0x8099d7b, `XModelGetStaticBounds` 0x81c7676).
pub fn model_box(
    host: &mut crate::game::host::GameHost,
    cx: &mut vcod_gsc::Cx,
    id: vcod_gsc::EntId,
) -> Option<(Vec3, Vec3)> {
    let field = cx.intern_folded("model");
    let vcod_gsc::Value::String(model) = vcod_gsc::Host::get_field(host, cx, id, field) else {
        return None;
    };
    let surfs = host
        .cod4()
        .model_coll
        .get(&cx.resolve(model).to_ascii_lowercase())?;
    let own = (Vec3::ZERO, Vec3::ZERO);
    Some((surfs.iter()).fold(own, |(lo, hi), s| {
        (lo.min(s.mins.into()), hi.max(s.maxs.into()))
    }))
}

/// `G_LogPrintf` (0x80b43c4) from the game: `text` queued with
/// `level.time` for `games_mp.log` (`engine::gamelog`).
pub fn log_printf(host: &mut crate::game::host::GameHost, text: String) {
    host.log_printf(text);
}

/// A client's `I_CleanStr`'d name and GUID, as `G_Say` and the weapon
/// pickup's log lines read them (`pers.netname`, `SV_GetGuid`).
pub fn log_client(host: &crate::game::host::GameHost, slot: usize) -> (String, String) {
    let name = host.client_name(slot);
    let guid = match &host.ext {
        crate::game::host::HostExt::Cod4(c) => c.clients.get(slot).map(|c| c.guid.clone()),
        _ => None,
    };
    (crate::game::say::clean_name(name), guid.unwrap_or_default())
}

/// [`Compass`] off the level's configstrings, `None` before `setMiniMap`.
pub fn compass(host: &crate::game::host::GameHost) -> Option<Compass> {
    let yaw = crate::game::builtins::cvar::atof(&host.configstrings[CS_NORTHYAW]).to_radians();
    let north = [yaw.cos(), yaw.sin()];
    let mm = &host.configstrings[CS_MINIMAP];
    let rest = mm.rsplitn(5, ' ').collect::<Vec<_>>();
    if rest.len() < 5 {
        return None;
    }
    let n = |i: usize| rest[i].parse::<f32>().ok();
    let (ux, uy, lx, ly) = (n(3)?, n(2)?, n(1)?, n(0)?);
    let (dx, dy) = (lx - ux, ly - uy);
    Some(Compass {
        north,
        upper_left: [ux, uy],
        world_size: [
            dx * north[1] - dy * north[0],
            -dx * north[0] - dy * north[1],
        ],
    })
}

/// The seed a level's [`Cod4HostState::rand`] starts from unless the
/// server hands one in: retail's is the wall clock's milliseconds.
pub const GAME_SEED: u32 = 0x5eed;

/// `sv_fps`'s default and domain (`Dvar_RegisterInt` at 0x81735c8:
/// 20, 10..1000, no flags; cod4-server-frame.md 8).
pub const SV_FPS_DEFAULT: i32 = 20;
pub const SV_FPS_DOMAIN: std::ops::RangeInclusive<i32> = 10..=1000;

/// `sv_fps` as the server reads it: a value out of the domain, which the
/// console refuses, reads as the default.
pub fn sv_fps(cvars: &crate::cvars::Cvars) -> i32 {
    let fps = cvars.int("sv_fps");
    if SV_FPS_DOMAIN.contains(&fps) {
        fps
    } else {
        SV_FPS_DEFAULT
    }
}

/// The frame `sv_fps` gives: `1000 / sv_fps` in integer milliseconds, as
/// `SV_FrameInternal` divides it (0x81770c4), so 30 steps 33.
pub fn frame_ms(cvars: &crate::cvars::Cvars) -> i32 {
    1000 / sv_fps(cvars)
}

impl Cod4HostState {
    pub fn rand(&mut self) -> i32 {
        self.rand.next_u31() as i32
    }

    /// `G_FreeEntity` clears every `EntHandle` on the freed entity (0x80cc1d7), a missile's
    /// `r.ownerNum` and `parent` among them (cod4-combat.md 10.3.1).
    pub fn free_owner_refs(&mut self, freed: Attacker) {
        for m in &mut self.missiles {
            m.owner = m.owner.filter(|&o| o != freed);
        }
    }
}

/// What a script last did to `ps.spreadOverride`, for the end frame to write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpreadOverride {
    /// `setSpreadOverride`: state 2.
    Set(u32),
    /// `resetSpreadOverride`: state 1 and `aimSpreadScale` 255, from which the spread closes to the
    /// weapon's own.
    Reset,
}

/// One client's fields beside the shared tables, made anew at his connect.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cod4ClientState {
    pub rank: u8,
    pub prestige: u8,
    /// The playerstate's `perks`, one bit a `PERKS` row
    /// (`builtins::cod4_client::PERKS`).
    pub perks: u32,
    /// The same bits in the session's client state, which a spawn keeps (0x3064; cod4-gsc.md 7.3).
    pub session_perks: u32,
    /// Weapons, ammo and clips.
    pub loadout: weapons::Loadout,
    /// The `ps.weapFlags` bits the scripts own: `disableWeapons`' 0x80, `allowADS`' 0x20.
    pub weap_flags: u32,
    /// The `ps.pm_flags` bits the scripts own: `allowSprint`'s and `allowJump`'s.
    pub barred_moves: u32,
    /// `setStableMissile`: `ent->flags` 0x20000, which `fire_rocket` hands to the rocket.
    pub stable_missile: bool,
    /// The events the scripts raised on his playerstate this frame, number and parm, for the end
    /// frame to add.
    pub events: Vec<(u32, u32)>,
    /// `ps.hudElemLastAssignedSoundID`, which `setPulseFX` steps.
    pub hud_sound_id: i32,
    /// `PMF_SHELLSHOCKED` as `shellShock` (on) or `stopShellShock` (off)
    /// left it, for the end frame to write.
    pub shock_pmf: Option<bool>,
    pub dof: Option<[f32; 6]>,
    /// `setViewModelDepthOfField`'s start and end, for the end frame to write.
    pub viewmodel_dof: Option<[f32; 2]>,
    pub spread_override: Option<SpreadOverride>,
    /// `ps.locationSelectionInfo` as `beginLocationSelection` (or 0, the
    /// end) left it, for the end frame to write.
    pub location_selection: Option<u32>,
    /// `gclient_s.lastWeapon`: the weapon `G_ClientDoPerFrameNotifies`
    /// last announced with `weapon_change`.
    pub last_weapon: usize,
    /// What that pass last saw of the other three pairs.
    pub edges: FrameEdges,
    /// `gclient_s.lastStand` and `lastStandTime`: Last Stand's down state
    /// and the time before which no damage lands.
    pub last_stand: bool,
    pub last_stand_time: i32,
    /// The grenade the playerstate held after its last cmd (`grenadeTimeLeft`
    /// not 0): the weapon and the time left, what `player_die` drops.
    pub held_grenade: Option<(u32, i32)>,
    /// `gclient_s.lastVoiceTime`: the level time a voice frame of this
    /// client's was last relayed (`G_BroadcastVoice`, cod4-voice.md 3),
    /// `None` before one; a spawn keeps it.
    pub last_voice_time: Option<i32>,
    /// The GUID the client's `getchallenge` named (`getGuid`, the log's
    /// lines); empty for a bot.
    pub guid: String,
    /// The body as the last cmd or end frame left it, what `clonePlayer` and
    /// `dropItem` read.
    pub corpse_source: Option<crate::game::builtins::cod4_combat::CorpseSource>,
    /// The body as the last cmd or end frame left it, what `player_die` draws the death anim by.
    pub death_state: Option<crate::game::builtins::cod4_combat::DeathState>,
    /// `pm_flags` after the last cmd (`isOnLadder`).
    pub pm_flags: u32,
    /// `ps.viewangles` (`getPlayerAngles`).
    pub view_angles: [f32; 3],
    /// `ps.velocity` after the last cmd (`getVelocity`).
    pub velocity: [f32; 3],
    /// The playerstate after the last cmd, what a script's `radiusDamage`
    /// measures the client by (`radius::step`).
    pub state: Option<vcod_cod4::pmove::PlayerState>,
    /// The last cmd's buttons and the ones pressed since the last end frame
    /// (`client->buttons`, `buttonsSinceLastFrame`).
    pub buttons: u32,
    pub buttons_since: u32,
}

/// `gclient_s` +0x3174..0x3176: whether `G_ClientDoPerFrameNotifies` last
/// saw the client firing, under night vision and sprinting
/// (cod4-combat.md 10.2.2, 10.2.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameEdges {
    pub firing: bool,
    pub night_vision: bool,
    pub sprinting: bool,
}

impl Cod4ClientState {
    /// `ClientSpawn`'s memset of the client (0x80a7cc9; cod4-combat.md 10.2.3.2), the view then at
    /// the spot's `angles` and the playerstate the spawn's. The end frame rewrites the body's
    /// mirrors.
    pub fn spawned(&mut self, angles: [f32; 3], state: vcod_cod4::pmove::PlayerState) {
        let old = std::mem::take(self);
        *self = Cod4ClientState {
            view_angles: angles,
            state: Some(state),
            rank: old.rank,
            prestige: old.prestige,
            guid: old.guid,
            last_voice_time: old.last_voice_time,
            buttons: old.buttons,
            corpse_source: old.corpse_source,
            death_state: old.death_state,
            session_perks: old.session_perks,
            loadout: weapons::Loadout {
                move_speed_scale: old.loadout.move_speed_scale,
                ..Default::default()
            },
            ..Default::default()
        };
    }
}

impl Default for Cod4HostState {
    fn default() -> Self {
        Cod4HostState {
            install: None,
            string_tables: HashMap::new(),
            sound_aliases: Rc::default(),
            table_index: HashMap::new(),
            stats: vec![vcod_cod4::net::stats::Stats::fresh(); MAX_CLIENTS],
            weapons: Vec::new(),
            table: weapons::Cod4Weapons::new(),
            weapon_files: HashMap::new(),
            model_bones: HashMap::new(),
            part_bits: HashMap::new(),
            script_structs: Vec::new(),
            clients: vec![Cod4ClientState::default(); MAX_CLIENTS],
            callback: Default::default(),
            damage_ops: Vec::new(),
            death_grenades: Vec::new(),
            items: Vec::new(),
            placing: Vec::new(),
            missiles: Vec::new(),
            bursts: Vec::new(),
            antilag: HashMap::new(),
            script_poses: Vec::new(),
            clip: None,
            rand: vcod_common::rng::GlibcRand::new(GAME_SEED),
            fx: HashMap::new(),
            anim_clips: HashMap::new(),
            anims: None,
            corpse_anims: HashMap::new(),
            model_tags: HashMap::new(),
            model_rigs: HashMap::new(),
            model_coll: HashMap::new(),
            team_radar: [false; 3],
            detonations: Vec::new(),
            planes: HashMap::new(),
            helis: Vec::new(),
            physics: HashMap::new(),
            primary_lights: Rc::default(),
            light_ents: HashMap::new(),
            vehicle_shots: Vec::new(),
            attractors: [None; missile::MAX_ATTRACTORS],
            trace_bodies: Vec::new(),
            posed_bodies: Vec::new(),
            brushes: Rc::default(),
            box_bounds: Default::default(),
        }
    }
}

/// Runs the bootstrap: the gametype's `main`, the map's, then `CodeCallback_StartGameType`, each to
/// its first wait. `overrides` is a probe directory [`Cod4Scripts`] reads first; `fresh_mirror`
/// starts 1.7's dvar mirror empty.
pub fn load(
    zones: &Cod4Zones,
    install: &Install,
    map: &str,
    gametype: &str,
    cvars: crate::cvars::Cvars,
    fresh_mirror: bool,
    overrides: Option<PathBuf>,
    now_ms: i32,
) -> anyhow::Result<ScriptRuntime> {
    load_with(
        zones,
        install,
        map,
        gametype,
        cvars,
        fresh_mirror,
        overrides,
        now_ms,
        Carry::default(),
        None,
        GAME_SEED,
    )
}

/// The entity string with the clip map's inline models: each one's bounds, which `SV_SetBrushModel`
/// gives a brush entity, and its brushes' planes, which a trigger's touch and `isTouching` test.
fn brush_models(entities: String, clip: Option<&vcod_cod4::collision::ClipMap>) -> LevelMap {
    let Some(clip) = clip else {
        return LevelMap::of_parts(entities, Vec::new(), Vec::new());
    };
    let bounds = clip
        .submodels
        .iter()
        .map(|m| (m.mins.to_array(), m.maxs.to_array()))
        .collect();
    let hulls = (0..clip.submodels.len())
        .map(|i| {
            clip.submodel_brush_planes(i)
                .into_iter()
                .map(|planes| crate::game::trigger::BrushHull { planes })
                .collect()
        })
        .collect();
    LevelMap::of_parts(entities, bounds, hulls)
}

/// [`load`] with `carry`'s `game[]`, `pers[]`, compiled scripts and seed, and on a `fast_restart`
/// the last level's configstrings (cod4-map-cycle.md 2).
pub fn load_with(
    zones: &Cod4Zones,
    install: &Install,
    map: &str,
    gametype: &str,
    mut cvars: crate::cvars::Cvars,
    fresh_mirror: bool,
    overrides: Option<PathBuf>,
    now_ms: i32,
    mut carried: Carry,
    configstrings: Option<Vec<String>>,
    seed: u32,
) -> anyhow::Result<ScriptRuntime> {
    let kept_weapons = carried.cod4_weapons.take();
    let fs = match zones.iwds.get() {
        Some(fs) => fs.clone(),
        None => {
            let _p = crate::tick_profile::phase("console/iwds");
            let fs = Rc::new(vcod_common::pk3::Pk3Fs::open_iwd(
                &vcod_common::game_dir::main_dir(install.root()),
                None,
            )?);
            zones.iwds.get_or_init(|| fs.clone());
            fs
        }
    };
    let assets: Rc<dyn AssetSource> = zones.source.clone();
    cvars.set("g_gametype", gametype);
    cvars.set("mapname", map);
    dvars::register(&mut cvars);
    // 1.7's mirror block: the engine's mirrored dvars, then the scripts'
    // `makeDvarServerInfo`.
    if fresh_mirror {
        cvars.remirror(&CS_LAYOUT_COD4, &[]);
    }
    let m = &zones.map;
    let brushes = crate::tick_profile::phase("console/brush models");
    let carry = Carry {
        map: Some(Arc::new(brush_models(
            m.entity_string.clone(),
            zones.clip.as_deref(),
        ))),
        // A `fast_restart` hands on the last level's tree; only
        // `SV_SpawnServer` builds one (0x8174ca6).
        area: Some(match (carried.area, zones.clip.as_deref()) {
            (Some(area), _) => area,
            (None, Some(clip)) if !clip.submodels.is_empty() => crate::area::AreaTree::cod4(
                clip.submodels[0].mins.to_array(),
                clip.submodels[0].maxs.to_array(),
                clip.static_models
                    .iter()
                    .map(|s| (s.contents, s.absmin.to_array(), s.absmax.to_array())),
            ),
            (None, _) => crate::area::AreaTree::cod4(m.mins, m.maxs, []),
        }),
        ..carried
    };
    drop(brushes);
    let _p = crate::tick_profile::phase("console/game init");
    let install = install.clone();
    let tables = zones.string_tables.clone();
    let sound_aliases = zones.sound_aliases.clone();
    let weapon_files = zones.weapon_files.clone();
    let model_bones = zones.model_bones.clone();
    let model_tags = zones.model_tags.clone();
    let model_rigs = zones.model_rigs.clone();
    let model_coll = zones.model_coll.clone();
    let anim_clips = zones.anim_clips.clone();
    let clip = zones.clip.clone();
    let primary_lights = Rc::new(zones.map.primary_lights.clone());
    ScriptRuntime::load_game_with(
        &crate::game::profile::COD4,
        Box::new(Cod4Scripts::new(assets.clone(), overrides)),
        fs,
        map,
        gametype,
        configstrings.unwrap_or_else(|| vec![String::new(); MAX_CONFIGSTRINGS]),
        cvars,
        zones.clip.clone().map(clip::level_world),
        Rc::new(crate::weapons::WeaponTable::empty(
            crate::game::profile::COD4.defs,
        )),
        now_ms,
        carry,
        move |host| {
            host.allocators = crate::configstrings::Allocators::with_constants(
                &CS_LAYOUT_COD4,
                vcod_cod4::net::constant_cs::CONSTANT_CONFIGSTRINGS,
            );
            host.assets = Some(assets);
            let c4 = host.cod4_mut();
            c4.install = Some(install);
            c4.string_tables = tables;
            c4.sound_aliases = sound_aliases;
            c4.weapon_files = weapon_files;
            c4.model_bones = model_bones;
            c4.model_tags = model_tags;
            c4.model_rigs = model_rigs;
            c4.model_coll = model_coll;
            c4.anim_clips = anim_clips;
            c4.clip = clip;
            c4.primary_lights = primary_lights;
            // `G_InitGame`'s `srand`, ahead of the spawn pass's draws.
            c4.rand = vcod_common::rng::GlibcRand::new(seed);
            // `G_SetupWeaponDef` (0x80a2bfe): `defaultweapon_mp` is weapon 1 before any script
            // runs; a `fast_restart` keeps the last level's weapons (cod4-handshake.md 2.1.3).
            match kept_weapons {
                Some((names, table)) => {
                    let c4 = host.cod4_mut();
                    c4.weapons = names;
                    c4.table = table;
                }
                None => {
                    if let Err(e) =
                        crate::game::builtins::cod4::register_weapon(host, "defaultweapon_mp")
                    {
                        log::warn!("cod4: defaultweapon_mp: {e:?}");
                    }
                }
            }
        },
    )
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn the_servers_configstring_blocks_match_the_wires() {
        let wire = vcod_cod4::net::wire::CS_LAYOUT_17;
        let from_base = [0, 1, 8];
        for (k, (ours, theirs)) in CS_LAYOUT_COD4.ranges.iter().zip(wire.ranges).enumerate() {
            let first = theirs.0 + usize::from(!from_base.contains(&k));
            assert_eq!(*ours, (first, theirs.1), "block {k}");
        }
        assert_eq!(CS_LAYOUT_COD4.hint_strings, wire.hint_strings);
        assert_eq!(
            MAX_CONFIGSTRINGS,
            vcod_cod4::net::parse::MAX_CONFIGSTRINGS as usize
        );
    }
}

#[cfg(test)]
mod weapon_file_tests {
    use super::*;

    fn file(clip: u32) -> Vec<u8> {
        format!("WEAPONFILE\\clipSize\\{clip}").into_bytes()
    }

    /// `weapon_files_on_disk` over a temp install whose `fs_game` iwd
    /// holds `entries`, with a zone carrying `M16_MP` at clip 1.
    fn on_disk(entries: &[(&str, &[u8])]) -> HashMap<String, i32> {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("zone")).unwrap();
        std::fs::create_dir_all(root.path().join("main")).unwrap();
        let mod_dir = root.path().join("mods/mixed");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let iwd = vcod_common::testing::pk3_with(entries);
        std::fs::write(mod_dir.join("z_mod.iwd"), iwd).unwrap();
        let install = vcod_cod4::install::Install::at(root.path())
            .unwrap()
            .with_fs_game(Some("mods/mixed"));
        let source = Cod4Source::open(&install).unwrap();
        let types = vcod_cod4::pmove::anim::PLAYER_ANIM_TYPES;
        let t = vcod_cod4::weapon_file::parse("M16_MP", &file(1), &types).unwrap();
        let zone = Rc::new(WeaponFile::of(&t.weapon, vec![None; 16], None));
        let zone = HashMap::from([("m16_mp".to_string(), zone)]);
        weapon_files_on_disk(&source, zone)
            .into_iter()
            .map(|(k, f)| (k, f.def.clip_size))
            .collect()
    }

    #[test]
    fn a_mods_weapon_files_replace_the_zones_by_lowercased_name() {
        let gun = file(30);
        let default = file(7);
        let out = on_disk(&[
            ("weapons/mp/My_Gun_MP", &gun),
            ("weapons/mp/M16_mp", b"not a weapon file"),
            ("weapons/mp/defaultweapon_mp", &default),
        ]);
        let want = [("defaultweapon_mp", 7), ("m16_mp", 7), ("my_gun_mp", 30)];
        assert_eq!(out, want.map(|(k, v)| (k.to_string(), v)).into());
        let out = on_disk(&[("weapons/mp/M16_mp", b"not a weapon file")]);
        assert_eq!(out, [("m16_mp".to_string(), 1)].into());
    }
}
