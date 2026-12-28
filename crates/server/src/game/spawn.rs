//! The map load: BSP entity lump to object table, following `G_CallSpawn`
//! and `G_ParseField` (docs/research/cod11-gsc-object-model.md section 7).

use crate::configstrings::CsRange;
use crate::game::builtins::cvar::{atof, atoi};
use crate::game::fields::{FieldType, Route};
use crate::game::host::GameHost;
use vcod_common::bsp::{field_value, spawn_string};
use vcod_common::x87::angles_to_axis;
use vcod_gsc::{Cx, EntId, ErrorKind, Host, Value};

/// The `spawns` table at 0x7eb30, dumped by `tools/re/dump_builtins.py`. A classname not in it
/// becomes a live, script-visible entity all the same, which keeps the gametype spawn markers
/// alive.
pub const SPAWN_CLASSNAMES: &[&str] = &[
    "info_null",
    "info_notnull",
    "func_door",
    "func_static",
    "func_rotating",
    "func_bobbing",
    "func_pendulum",
    "func_group",
    "func_door_rotating",
    "trigger_multiple",
    "trigger_hurt",
    "trigger_once",
    "target_location",
    "mp_target_location",
    "light",
    "misc_teleporter_dest",
    "misc_model",
    "misc_mg42",
    "misc_turret",
    "misc_spawner",
    "corona",
    "trigger_use",
    "trigger_damage",
    "trigger_lookat",
    "script_brushmodel",
    "script_model",
    "script_origin",
];

/// The `spawns` classnames whose `SP_` function only frees the entity (`SP_info_null` 0x531cc,
/// `SP_light` 0x53204, `SP_misc_model` 0x53224, `SP_corona` 0x53274; object model doc 13).
pub const SPAWN_FREES: &[&str] = &["info_null", "func_group", "light", "misc_model", "corona"];

/// Spawns every block after worldspawn in lump order (object model doc 7). A block whose `SP_`
/// function frees only moves a number to the free list and takes its `model`'s slot. The classname
/// match is case-sensitive.
pub fn spawn_entities_from_string(
    host: &mut GameHost,
    cx: &mut Cx,
    entities: &str,
) -> Result<(), ErrorKind> {
    // Keys go on in lump order (object model doc 7). A spawn function's own read is `spawn_string`
    // (strcmp, the first copy), one of an entity field `field_value` (folded, the last copy).
    let mut blocks = vcod_common::bsp::entity_blocks(entities);
    let world = blocks
        .next()
        .ok_or(ErrorKind::BadType("empty entity lump"))?
        .owned_pairs();
    // `SP_worldspawn` (0x61d05): `G_SpawnString("classname")`, `Q_stricmp`.
    if !spawn_string(&world, "classname").is_some_and(|c| c.eq_ignore_ascii_case("worldspawn")) {
        return Err(ErrorKind::BadType("first entity block is not worldspawn"));
    }
    // `SP_worldspawn` (0x61cec) writes 2, the start time, 3, 4 (`message`), `g_motd`, `g_gravity`
    // and 11, in that order.
    let layout = host.allocators.layout();
    // CoD2's `SP_worldspawn` (0x811b56a) opens with configstring 2, `cod`
    // (cod2-protocol.md 15.3).
    if let Some(cs2) = host.profile.spawn.worldspawn_cs2 {
        host.configstrings.set(2, cs2);
    }
    if host.profile.spawn.worldspawn_start_time {
        host.configstrings
            .set(layout.level_start, host.level_time_ms.to_string());
    }
    let slots = &host.profile.spawn;
    let (ambient, message, northyaw) =
        (slots.ambient_slot, slots.message_slot, slots.northyaw_slot);
    host.configstrings.set(ambient, worldspawn_ambient(&world));
    host.configstrings.set(
        message,
        spawn_string(&world, "message")
            .unwrap_or_default()
            .to_string(),
    );
    let motd = host.cvars.get("g_motd").to_string();
    host.configstrings.set(layout.motd, motd);
    // The map's `gravity` key or 800, over whatever `+set` put there
    // (cod15-movement.md, "ps.gravity").
    let gravity = spawn_string(&world, "gravity").unwrap_or("800");
    host.cvars.set("g_gravity", gravity);
    host.configstrings
        .set(northyaw, worldspawn_northyaw(&world));
    // `G_ParseScrVehicleInfo` runs ahead of every other alias of the level.
    let p = crate::tick_profile::phase("spawn/vehicle info");
    crate::game::vehicle::load_level(host);
    drop(p);
    for block in blocks {
        // `G_CallSpawn`'s `G_SpawnString("classname")` (0x615fe).
        let Some(classname) = spawn_string(&block.pairs, "classname") else {
            // `G_CallSpawn` warns and creates nothing.
            log::warn!("gsc: entity block with no classname, dropped");
            continue;
        };
        // Its spawn function is `G_FreeEntity`, which `G_CallSpawn` tests for ahead of `G_Spawn`: no
        // number and no model slot go (CoD2 0x811ab19, 1.7 0x80c88fe). The struct is made after
        // the pass.
        if host.profile.script_structs && classname == "script_struct" {
            host.script_structs_mut().push(block.owned_pairs());
            continue;
        }
        // CoD4's `SP_light` keeps one with a `pl#` key (cod4-world.md
        // 3.5.2.1).
        let light = (host.profile.spawn.primary_light).filter(|_| classname == "light");
        if light.is_none() && SPAWN_FREES.contains(&classname) {
            host.ents.spawn_freed()?;
            // All that the field pass leaves once the entity is gone.
            for (_, model) in (block.pairs.iter()).filter(|(k, _)| k.eq_ignore_ascii_case("model"))
            {
                index_model(host, model);
            }
            continue;
        }
        let pairs = block.owned_pairs();
        let id = host.ents.spawn(cx)?;
        for (k, v) in &pairs {
            parse_field(host, cx, id, k, v);
        }
        // `SP_script_vehicle_collmap` (0x8df52) only sets `eType` 14 and
        // contents 0: it never links, and the vehicle takes its `*N` below.
        if classname == "script_vehicle" && !host.vehicles.infos.list.is_empty() {
            let _p = crate::tick_profile::phase("spawn/vehicle");
            crate::game::vehicle::spawn(host, cx, id, pairs.clone(), true)?;
        }
        let spawnflags = field_value(&pairs, "spawnflags").map_or(0, atoi);
        // Only UO's spawn table has `trigger_mount` (`SP_trigger_mount`).
        let mount = (classname == "trigger_mount" && host.profile.spawn.trigger_mount).then_some(
            crate::game::trigger::TriggerKind::Mount {
                crouch: spawnflags & 1 != 0,
            },
        );
        let trig = crate::tick_profile::phase("spawn/trigger");
        if let Some(kind) = (host.profile.trigger_kind)(classname).or(mount) {
            if let Some(round) = round_trigger(host, &pairs, classname)? {
                let (shape, round) = round;
                // No `G_SpawnFloat("wait")` in cod2_lnxded: the field.
                let wait_ms = field_value(&pairs, "wait")
                    .map(atof)
                    .map_or(crate::game::trigger::MULTIPLE_DEFAULT_WAIT_MS, |s| {
                        (s * 1000.0) as i32
                    });
                host.triggers.register_round(id, shape, wait_ms, round);
            } else {
                register_trigger(host, &pairs, id, kind);
            }
            if kind == crate::game::trigger::TriggerKind::Hurt {
                crate::game::trigger::default_hurt_dmg(host, cx, id);
            }
            if kind == crate::game::trigger::TriggerKind::Damage {
                // `SP_trigger_damage`'s `health` 32000 (1.1d 0x65337).
                let health = cx.intern_folded("health");
                host.set_field(
                    cx,
                    id,
                    health,
                    Value::Int(crate::game::damage_trigger::FULL_HEALTH),
                )?;
            }
            crate::game::trigger::link(host, cx, id, spawnflags);
        }
        drop(trig);
        let p = crate::tick_profile::phase("spawn/link");
        link_script_entity(host, cx, &pairs, id, classname);
        drop(p);
        // CoD2's spawn table has neither `func_bobbing`/`func_pendulum` nor
        // `misc_spawner` (cod2-gsc-diff.md 2.4).
        if host.profile.spawn.sine_movers_and_spawner {
            crate::game::mover::spawn_sine(host, cx, id, classname, Some(&pairs));
            crate::game::mover::door::spawn(host, cx, id, classname, &pairs);
            crate::game::item::spawn_misc_spawner(host, cx, id, classname);
        }
        if let (Some(place), Some(weapon)) = (
            host.profile.spawn.weapon_pickup,
            classname.strip_prefix("weapon_"),
        ) {
            place(host, cx, id, weapon, spawnflags)?;
        }
        if let Some(item) = spawn_item_name(host, &pairs, classname) {
            host.register_item(&item.name)?;
            match item.row {
                Some(row) => {
                    crate::game::item::attach(host, id, row);
                    // `G_SpawnItem`'s `G_DObjUpdate` (1.1d 0x4e7a0) makes the
                    // item's object (cod11-server-handshake.md, "The entity line").
                    cx.reach(Value::Entity(id));
                    if host.profile.game == vcod_common::game::Game::Cod1 {
                        // `G_SpawnItem` during the load links nothing and
                        // leaves the rest to the think (0x4e7c3..0x4e7f6).
                        if let Some(e) = host.ents.get_mut(id) {
                            e.unlinked = true;
                        }
                        let at = host.level_time_ms + FINISH_SPAWNING_MS;
                        host.ents.schedule(
                            id,
                            crate::game::entity::ThinkFn::FinishSpawningItem,
                            at,
                        );
                    } else {
                        crate::game::item::link(host, cx, id, crate::game::item::CONTENTS_ITEM);
                        let _p = crate::tick_profile::phase("spawn/item drop");
                        drop_item_to_floor(host, cx, id, is_weapon_row(host.defs, row));
                    }
                }
                None => {
                    let _p = crate::tick_profile::phase("spawn/turret");
                    spawn_turret(host, cx, id, &item.name, &turret_keys(&pairs))?;
                    // `G_SpawnTurret`'s `G_DObjUpdate` (1.1d 0x52f70) makes
                    // the turret's object.
                    cx.reach(Value::Entity(id));
                }
            }
        }
        if light.is_some_and(|spawn| !spawn(host, cx, id, &pairs)) {
            host.free_entity(id);
        } else if let (Some(n), Some(world)) = (submodel_index(&pairs), &host.world) {
            // A trace that ends on the model's brushes names this entity,
            // which is what a player standing on it reads as its ground.
            world.collision.set_model_entity(n, id.0);
            // A restart puts a mover's brushes back where the map has them.
            world.collision.reset_model_pose(n);
            // A restart links what the last round deleted again. A collmap never links: its vehicle
            // carries the brushes.
            world
                .collision
                .set_model_linked(n, classname != "script_vehicle_collmap");
        }
    }
    let _p = crate::tick_profile::phase("spawn/collmaps");
    crate::game::vehicle::pair_collmaps(host, cx);
    Ok(())
}

/// `spawnDuplicate`'s `G_CallSpawn` on restored spawn vars (game.mp.uo 0x6e2c4): spawned as the
/// level spawns, after load. Only a vehicle keeps its vars.
pub fn spawn_from_vars(
    host: &mut GameHost,
    cx: &mut Cx,
    vars: &[(String, String)],
) -> Result<EntId, ErrorKind> {
    let id = host.ents.spawn(cx)?;
    for (k, v) in vars {
        parse_field(host, cx, id, k, v);
    }
    crate::game::vehicle::spawn(host, cx, id, vars.to_vec(), false)?;
    Ok(id)
}

/// `trap_SetBrushModel`'s contents, which its link files a brush entity
/// with before the spawn function writes its own (`cod_lnxded` 0x8089544).
const CONTENTS_BRUSH_SET: i32 = -1;

/// The submodel's box as `trap_SetBrushModel` sets `r.mins`/`r.maxs`. A
/// block with no `*N` leaves `s.index` 0, the world's model (movers doc 19).
fn brush_shape(host: &GameHost, block: &[(String, String)]) -> ([f32; 3], [f32; 3]) {
    let n = field_value(block, "model")
        .and_then(|m| m.strip_prefix('*'))
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    host.model_bounds
        .get(n)
        .copied()
        .unwrap_or(([0.0; 3], [0.0; 3]))
}

/// `SP_script_brushmodel` (0x60fb8): contents 1 and a link. `SP_script_model` (0x60ff4): contents
/// 0x2080 and a link, filed under its model's bounds. A `script_origin` has contents 0 and never
/// enters the tree.
pub fn link_script_entity(
    host: &mut GameHost,
    cx: &mut Cx,
    block: &[(String, String)],
    id: EntId,
    classname: &str,
) {
    use crate::game::entity::{LinkKind, LinkShape};
    match classname {
        "script_brushmodel" => {
            let (mins, maxs) = brush_shape(host, block);
            for contents in [CONTENTS_BRUSH_SET, CONTENTS_SCRIPT_BRUSHMODEL] {
                let shape = LinkShape {
                    kind: LinkKind::ScriptBrush,
                    contents,
                    mins,
                    maxs,
                };
                host.link_shaped(cx, id, shape);
            }
        }
        "script_model" => {
            // `SP_script_model`'s `G_DObjUpdate` (0x61002) makes the object
            // of one whose `model` key took a model index.
            if field_value(block, "model").is_some_and(|m| !m.is_empty() && !m.starts_with('*')) {
                cx.reach(Value::Entity(id));
            }
            link_script_model(host, cx, id);
        }
        _ => {}
    }
}

/// `r.contents` of a `script_brushmodel` (0x60fd4), which `notSolid` zeroes
/// and `solid` puts back.
pub const CONTENTS_SCRIPT_BRUSHMODEL: i32 = 1;

pub fn link_script_model(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    use crate::game::entity::{LinkKind, LinkShape};
    let shape = LinkShape {
        kind: LinkKind::ScriptModel,
        contents: 0x2080,
        mins: [0.0; 3],
        maxs: [0.0; 3],
    };
    host.link_shaped(cx, id, shape);
}

/// The `N` of a block's `"model" "*N"`, for a submodel (N > 0).
fn submodel_index(block: &[(String, String)]) -> Option<usize> {
    field_value(block, "model")?
        .strip_prefix('*')?
        .parse()
        .ok()
        .filter(|&n| n > 0)
}

/// `SP_worldspawn` (0x61cec): `ambienttrack` as `n\\<track>`, or `""` with
/// no such key (0x61d72..0x61daa). The gametype's `ambientPlay` overwrites it.
fn worldspawn_ambient(world: &[(String, String)]) -> String {
    match spawn_string(world, "ambienttrack") {
        Some(v) if !v.is_empty() => format!("n\\{v}"),
        _ => String::new(),
    }
}

/// `SP_worldspawn` (0x61cec): the `northyaw` key's raw text, or the literal
/// `"0"` when it is absent or empty; never a formatted number, so not
/// `Cx::format_number` (cod11-gsc-object-model.md 19).
fn worldspawn_northyaw(world: &[(String, String)]) -> String {
    match spawn_string(world, "northyaw") {
        Some(v) if !v.is_empty() => v.to_string(),
        _ => "0".to_string(),
    }
}

/// `SP_trigger_hurt` (0x64ef8): the `sound` key, `world_hurt_me` when it is absent (object model
/// doc 19). An empty key is kept; retail's answer to one is not measured.
fn trigger_hurt_sound(block: &[(String, String)]) -> String {
    spawn_string(block, "sound")
        .unwrap_or("world_hurt_me")
        .to_string()
}

/// A trigger's row off its submodel and keys, the `wait` key in seconds. With no brush model it has
/// a zero box and touches nothing. A `trigger_hurt`'s cadence and damage are read at each touch
/// ([`Triggers::arm_hurt`](crate::game::trigger::Triggers::arm_hurt)).
fn register_trigger(
    host: &mut GameHost,
    block: &[(String, String)],
    id: EntId,
    kind: crate::game::trigger::TriggerKind,
) {
    let model = field_value(block, "model")
        .and_then(|m| m.strip_prefix('*'))
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| host.model_bounds.get(*n as usize).is_some());
    let bounds = model
        .and_then(|n| host.model_bounds.get(n as usize).copied())
        .unwrap_or(([0.0; 3], [0.0; 3]));
    let shape = crate::game::trigger::TriggerShape {
        mins: bounds.0,
        maxs: bounds.1,
        model,
    };
    // `SP_trigger_multiple`'s `G_SpawnFloat("wait")` (1.1d 0x64c6f).
    let secs_ms = |key: &str, default: i32| -> i32 {
        spawn_string(block, key)
            .map(atof)
            .map_or(default, |s| (s * 1000.0) as i32)
    };
    if kind == crate::game::trigger::TriggerKind::Hurt {
        // CoD2's `SP_trigger_hurt` (0x811caba) reads the key and indexes
        // nothing (cod2-protocol.md 15.3).
        let sound = if host.profile.spawn.hurt_sound {
            crate::game::trigger::hurt_sound_index(host, &trigger_hurt_sound(block))
        } else {
            0
        };
        let spawnflags = field_value(block, "spawnflags").map_or(0, atoi);
        // `atof(G_SpawnString("life", "0"))`.
        let life = spawn_string(block, "life").map_or(0.0, atof);
        host.triggers
            .register_hurt(id, shape, sound, spawnflags, life);
        return;
    }
    if kind == crate::game::trigger::TriggerKind::Damage {
        let spec =
            crate::game::damage_trigger::spec_of(block, host.profile.combat.damage_trigger_teams);
        host.triggers.register_damage(id, shape, spec);
        return;
    }
    // Only `Touch_Multi` reads `wait` (movers doc 17); `random` is read by
    // nothing a script can see.
    use crate::game::trigger::{
        HINT_ACTIVATE, MULTIPLE_DEFAULT_WAIT_MS, ONCE_WAIT_MS, TriggerKind,
    };
    let wait_ms = match kind {
        TriggerKind::Multiple => secs_ms("wait", MULTIPLE_DEFAULT_WAIT_MS),
        TriggerKind::Once => ONCE_WAIT_MS,
        _ => 0,
    };
    host.triggers.register(id, kind, shape, wait_ms);
    if kind == TriggerKind::Use
        && let Some(e) = host.ents.get_mut(id)
    {
        e.cursor_hint = HINT_ACTIVATE;
    }
}

/// A CoD2 `trigger_radius` or `trigger_disk`'s box and radius (`SP_trigger_radius` 0x811c6e0,
/// `SP_trigger_disk` 0x811c880; [`crate::game::trigger::Round`]). A missing key fails the load, as
/// on retail.
fn round_trigger(
    host: &GameHost,
    block: &[(String, String)],
    classname: &str,
) -> Result<
    Option<(
        crate::game::trigger::TriggerShape,
        crate::game::trigger::Round,
    )>,
    ErrorKind,
> {
    if !host.profile.spawn.round_triggers {
        return Ok(None);
    }
    let key = |k: &str| -> Result<f32, ErrorKind> {
        spawn_string(block, k)
            .map(crate::game::builtins::cvar::atof)
            .ok_or_else(|| {
                ErrorKind::Custom(format!(
                    "{k} not specified for trigger_radius at ({})",
                    field_value(block, "origin").unwrap_or("")
                ))
            })
    };
    // rodata 0x815ebd0: a disk's radius grows by 64; 0xc7c35000 is -100000.
    const DISK_GROW: f32 = 64.0;
    const DISK_HALF_HEIGHT: f32 = 100_000.0;
    let (r, lo, hi) = match classname {
        "trigger_radius" => {
            let r = key("radius")?;
            (r, 0.0, key("height")?)
        }
        "trigger_disk" => {
            let r = key("radius")? + DISK_GROW;
            (r, -DISK_HALF_HEIGHT, DISK_HALF_HEIGHT)
        }
        _ => return Ok(None),
    };
    let shape = crate::game::trigger::TriggerShape::boxed([-r, -r, lo], [r, r, hi]);
    Ok(Some((shape, crate::game::trigger::Round { radius: r })))
}

/// `G_SpawnTurret`'s sound aliases off the `weaponinfo` weapon file, in its order: two on CoD1
/// (0x52c84; object model doc 19), four on CoD2 (0x810c6b2; cod2-turrets.md 2).
fn turret_sound_aliases(
    fs: Option<&dyn vcod_common::asset_source::AssetSource>,
    weaponinfo: &str,
    player_sounds: bool,
) -> Vec<String> {
    let Some(fs) = fs else {
        return Vec::new();
    };
    let Some(bytes) = fs.read(&format!("weapons/mp/{weaponinfo}")) else {
        return Vec::new();
    };
    let map = vcod_common::xmodel::parse_weapon(&vcod_common::text::latin1(&bytes));
    let keys: &[&str] = if player_sounds {
        &[
            "loopFireSound",
            "loopFireSoundPlayer",
            "stopFireSound",
            "stopFireSoundPlayer",
        ]
    } else {
        &["loopFireSound", "stopFireSound"]
    };
    keys.iter()
        .filter_map(|k| map.get(k))
        .filter(|v| !v.is_empty())
        .cloned()
        .collect()
}

/// `G_SpawnTurret`'s own bound (`docs/research/cod11-turrets.md`'s turret
/// record table). A misc_mg42/misc_turret past the 32nd spawns as an entity
/// with no record, rather than retail's fatal `Com_Error`.
const MAX_TURRETS: usize = 32;

/// `weapons/mp/{weaponinfo}`, parsed into a [`crate::game::turret::TurretDef`].
/// Reads the same file `turret_sound_aliases` already read for the alias
/// names, keyed by the entity's own `weaponinfo` value.
fn turret_def(
    fs: Option<&dyn vcod_common::asset_source::AssetSource>,
    weaponinfo: &str,
) -> Option<crate::game::turret::TurretDef> {
    let bytes = fs?.read(&format!("weapons/mp/{weaponinfo}"))?;
    crate::game::turret::TurretDef::parse(&vcod_common::text::latin1(&bytes))
}

/// The arc and `damage` spawn keys off the raw BSP pairs, the first copy of each (`G_SpawnString`,
/// 1.1d 0x61390, CoD2 0x80f415e). Script never sees them, so `host.get_field` cannot.
fn turret_keys(pairs: &[(String, String)]) -> crate::game::turret::TurretKeys {
    let f = |key: &str| -> Option<f32> { spawn_string(pairs, key).map(atof) };
    crate::game::turret::TurretKeys {
        left: f("leftarc"),
        right: f("rightarc"),
        top: f("toparc"),
        bottom: f("bottomarc"),
        damage: f("damage").map(|v| v as i32),
    }
}

fn register_sound_alias(host: &mut GameHost, name: String) {
    if let Err(e) = host
        .allocators
        .index(&mut host.configstrings, CsRange::SoundAlias, &name)
    {
        log::warn!("gsc: sound alias {name:?} not indexed: {e:?}");
    }
}

/// A placed weapon's `radiantName` and the weapon it names, 1.1's 23, then UO's own. A table, since
/// four are no transform of the file name (object model doc 17).
const RADIANT_NAMES: &[(&str, &str)] = &[
    ("mpweapon_bar", "bar_mp"),
    ("mpweapon_bren", "bren_mp"),
    ("mpweapon_colt", "colt_mp"),
    ("mpweapon_enfield", "enfield_mp"),
    ("mpweapon_fg42", "fg42_mp"),
    ("mpweapon_fraggrenade", "fraggrenade_mp"),
    ("mpweapon_kar98k", "kar98k_mp"),
    ("mpweapon_kar98k_scoped", "kar98k_sniper_mp"),
    ("mpweapon_luger", "luger_mp"),
    ("mpweapon_m1carbine", "m1carbine_mp"),
    ("mpweapon_m1garand", "m1garand_mp"),
    ("mpweapon_mk1britishfrag", "mk1britishfrag_mp"),
    ("mpweapon_mosinnagant", "mosin_nagant_mp"),
    ("mpweapon_mosinnagantsniper", "mosin_nagant_sniper_mp"),
    ("mpweapon_mp40", "mp40_mp"),
    ("mpweapon_mp44", "mp44_mp"),
    ("mpweapon_panzerfaust", "panzerfaust_mp"),
    ("mpweapon_ppsh", "ppsh_mp"),
    ("mpweapon_russiangrenade", "rgd-33russianfrag_mp"),
    ("mpweapon_springfield", "springfield_mp"),
    ("mpweapon_sten", "sten_mp"),
    ("mpweapon_stielhandgranate", "stielhandgranate_mp"),
    ("mpweapon_thompson", "thompson_mp"),
    ("mpweapon_bazooka", "bazooka_mp"),
    ("mpweapon_binoculars_artillery", "binoculars_artillery_mp"),
    ("mpweapon_binoculars", "binoculars_mp"),
    ("mpweapon_dp28", "dp28_mp"),
    ("mpweapon_flamethrower", "flamethrower_mp"),
    ("mpweapon_flashgrenade", "flashgrenade_mp"),
    ("mpweapon_gewehr43", "gewehr43_mp"),
    ("mpweapon_mg34", "mg34_mp"),
    ("mpweapon_panzerschreck", "panzerschreck_mp"),
    ("mpweapon_satchelcharge", "satchelcharge_mp"),
    ("mpweapon_smokegrenade", "smokegrenade_mp"),
    ("mpweapon_sten_silenced", "sten_silenced_mp"),
    ("mpweapon_svt40", "svt40_mp"),
    ("mpweapon_tt33", "tt33_mp"),
    ("mpweapon_webley", "webley_mp"),
];

/// CoD2's and CoD4's placement, at the spawn (CoD1's is [`finish_spawning_item`]): traced 4096
/// down, the item rests one unit clear of the floor because its box does (`FinishSpawningItem`
/// 0x4e284). `weapon` adds 90 degrees of roll (items doc 9).
pub fn drop_item_to_floor(host: &mut GameHost, cx: &mut Cx, id: EntId, weapon: bool) {
    const DROP: f32 = 4096.0;
    const R: f32 = 1.0;
    let Some(world) = host.world.clone() else {
        return;
    };
    let origin = cx.intern_folded("origin");
    let Value::Vector(from) = host.get_field(cx, id, origin) else {
        return;
    };
    let to = [from[0], from[1], from[2] - DROP];
    let tr = world.collision.box_trace(
        from.into(),
        to.into(),
        [-R, -R, -R].into(),
        [R, R, R].into(),
    );
    // Retail retries once and then complains; an item ours cannot place keeps the mapper's origin.
    if tr.startsolid || tr.allsolid {
        return;
    }
    let end: [f32; 3] = tr.endpos.into();
    let _ = host.set_field(cx, id, origin, Value::Vector(end));

    // The alignment runs only when the drop hit something: a trace that
    // reached its end has no surface to lie on.
    if tr.fraction >= 1.0 {
        return;
    }
    let angles = cx.intern_folded("angles");
    let Value::Vector(radiant) = host.get_field(cx, id, angles) else {
        return;
    };
    let aligned = align_to_surface(radiant, tr.normal.into(), weapon);
    let _ = host.set_field(cx, id, angles, Value::Vector(aligned));
}

/// How far `FinishSpawningItem`'s second trace starts below the item
/// (rodata 0x74db8).
const RETRY_DROP: f32 = 15.0;

/// What `FinishSpawningItem` waits after `G_SpawnItem` at the load
/// (`level.time + 200`, 0x4e7dc).
pub const FINISH_SPAWNING_MS: i32 = 200;

/// CoD1's `FinishSpawningItem` (1.1d 0x4e284; items doc 14.9), a map item's think: suspended under
/// `spawnflags & 1`, else dropped to the floor, from 15 lower when that starts solid. One that
/// starts solid twice is printed and freed.
pub fn finish_spawning_item(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    const DROP: f32 = 4096.0;
    let Some(index) = host.ents.get(id).and_then(|e| e.item).map(|i| i.index) else {
        return;
    };
    let weapon = is_weapon_row(host.defs, index as usize);
    let flags = cx.intern_folded("spawnflags");
    let spawnflags = match host.get_field(cx, id, flags) {
        Value::Int(f) => f,
        _ => 0,
    };
    let origin = cx.intern_folded("origin");
    let Value::Vector(from) = host.get_field(cx, id, origin) else {
        return;
    };
    let placed = if spawnflags & 1 != 0 {
        Some((0, None))
    } else if let Some(world) = host.world.clone() {
        let (mins, maxs) = crate::game::item::bounds(weapon);
        let from = glam::Vec3::from(from);
        let to = from - glam::Vec3::Z * DROP;
        let trace = |start| {
            world
                .collision
                .item_trace(start, to, mins, maxs, crate::game::item::TAG_CLIPMASK)
        };
        let mut tr = trace(from);
        if tr.startsolid {
            tr = trace(from - glam::Vec3::Z * RETRY_DROP);
        }
        (!tr.startsolid).then(|| (world.collision.entity_num(&tr) as i32, Some(tr)))
    } else {
        Some((ENTITYNUM_WORLD_I32, None))
    };
    let Some((ground, tr)) = placed else {
        let class = cx.intern_folded("classname");
        let classname = match host.get_field(cx, id, class) {
            Value::String(c) => cx.resolve(c).to_string(),
            _ => String::new(),
        };
        // `vtos`: each component as `%i`.
        let [x, y, z] = from.map(|c| c as i32);
        log::info!("FinishSpawningItem: {classname} startsolid at ({x} {y} {z})");
        host.free_entity(id);
        return;
    };
    if let Some(e) = host.ents.get_mut(id) {
        e.unlinked = false;
        if let Some(i) = e.item.as_mut() {
            i.ground = ground;
        }
    }
    if let Some(tr) = tr {
        let end: [f32; 3] = tr.endpos.into();
        let _ = host.set_field(cx, id, origin, Value::Vector(end));
        if tr.fraction < 1.0 {
            let angles = cx.intern_folded("angles");
            if let Value::Vector(radiant) = host.get_field(cx, id, angles) {
                let aligned = align_to_surface(radiant, tr.normal.into(), weapon);
                let _ = host.set_field(cx, id, angles, Value::Vector(aligned));
            }
        }
    }
    crate::game::item::link(host, cx, id, crate::game::item::CONTENTS_ITEM);
}

/// `ENTITYNUM_WORLD`, the ground of an item placed with no map loaded.
const ENTITYNUM_WORLD_I32: i32 = 1022;

/// Whether a `bg_itemlist` row is a weapon's, `giType` 1.
pub(crate) fn is_weapon_row(defs: &crate::defs::Defs, row: usize) -> bool {
    matches!(
        crate::game::pickup::item_kind(defs, row),
        Some(crate::game::pickup::ItemKind::Weapon(_))
    )
}

/// Where an unmanned barrel comes to rest: `turret_think_init` (0x5268c) swings the stock down by 3
/// degrees until it meets the world (protocol-1.1.md, "A turret's `angles2[0]` is where its barrel
/// came to rest"). The ray stops on SOLID, retail's mask is 0x11.
fn settle_turret_pitch(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    bones: Option<&[vcod_common::model::Bone]>,
) -> f32 {
    let (Some(world), Some(bones)) = (host.world.clone(), bones) else {
        return DEFAULT_TURRET_PITCH;
    };
    let (origin_at, angles_at) = (cx.intern_folded("origin"), cx.intern_folded("angles"));
    let Value::Vector(origin) = host.get_field(cx, id, origin_at) else {
        return DEFAULT_TURRET_PITCH;
    };
    let Value::Vector(angles) = host.get_field(cx, id, angles_at) else {
        return DEFAULT_TURRET_PITCH;
    };
    let tag = |n: &str| bones.iter().find(|b| b.name == n).map(|b| b.pos);
    // `turret_think_init` returns before the sweep when either lookup fails.
    let (Some(aim), Some(butt)) = (tag("tag_aim"), tag("tag_butt")) else {
        return DEFAULT_TURRET_PITCH;
    };
    sweep_rest_pitch(&world.collision, origin, angles, aim, butt)
}

/// A turret's `model` as a model name. The key is the pak path, which UO's mp_foy spells
/// `xmodel\mg42_bipod`: Q3's `FS_HashFileName` folds `\` into `/`.
fn turret_model(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<String> {
    let model_at = cx.intern_folded("model");
    let Value::String(model) = host.get_field(cx, id, model_at) else {
        return None;
    };
    let model = cx.resolve(model).replace('\\', "/");
    Some(model.trim_start_matches("xmodel/").to_string())
}

/// The bones of a turret's `model`, `None` with no paks or a model that does
/// not load. A CoD4 model is the zones' (its bind-pose tags,
/// `Cod4HostState::model_tags`), never a pak's.
fn turret_bones(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
) -> Option<Vec<vcod_common::model::Bone>> {
    let model = turret_model(host, cx, id)?;
    if let crate::game::host::HostExt::Cod4(c4) = &host.ext {
        let tags = c4.model_tags.get(&model.to_ascii_lowercase());
        if tags.is_none() {
            log::warn!("turret model {model}: not in the zones");
        }
        return Some(
            tags?
                .iter()
                .map(|(name, pos, rot)| vcod_common::model::Bone {
                    name: name.clone(),
                    parent: -1,
                    pos: *pos,
                    rot: *rot,
                    local_pos: *pos,
                    local_rot: *rot,
                    hit_mins: glam::Vec3::ZERO,
                    hit_maxs: glam::Vec3::ZERO,
                    hit_location: 0,
                })
                .collect(),
        );
    }
    let fs = host.fs.clone()?;
    vcod_common::model::load_bones(&*fs, &model)
        .map_err(|e| log::warn!("turret model {model}: {e}"))
        .ok()
}

/// `G_SpawnTurret`'s seed (0x75a10), which a sweep that hits nothing leaves in place.
const DEFAULT_TURRET_PITCH: f32 = -90.0;

/// The sweep itself, geometry only: the first of 31 steps of -3 degrees whose
/// segment from `tag_aim` to the swung `tag_butt`, both taken into the
/// turret's frame, meets the world.
fn sweep_rest_pitch(
    collision: &vcod_common::collision::CollisionWorld,
    origin: [f32; 3],
    angles: [f32; 3],
    aim: glam::Vec3,
    butt: glam::Vec3,
) -> f32 {
    const STEP: f32 = -3.0;
    const STEPS: i32 = 30;

    let ent = angles_to_axis(angles.into());
    let to_world = |v: glam::Vec3| glam::Vec3::from(origin) + transform(v, &ent);
    let start = to_world(aim);
    for i in 0..=STEPS {
        let pitch = i as f32 * STEP;
        let swung = aim
            + transform(
                butt - aim,
                &angles_to_axis(glam::Vec3::new(pitch, 0.0, 0.0)),
            );
        if !collision.line_clear(start, to_world(swung)) {
            return pitch;
        }
    }
    DEFAULT_TURRET_PITCH
}

/// `MatrixTransformVector` (0x3e220): the vector's components scale the axes.
pub(crate) fn transform(v: glam::Vec3, axis: &[glam::Vec3; 3]) -> glam::Vec3 {
    axis[0] * v.x + axis[1] * v.y + axis[2] * v.z
}

/// A landed item's angles (`FinishSpawningItem` 0x4e284; items doc 14): the surface normal is the
/// new up, the mapper's yaw survives and his roll does not. Then 90 degrees of roll for a weapon.
pub fn align_to_surface(radiant: [f32; 3], normal: [f32; 3], weapon: bool) -> [f32; 3] {
    const WEAPON_ROLL: f32 = 90.0;
    let up = normal;
    let right = cross(up, angle_forward(radiant));
    let forward = cross(right, up);
    let mut out = axis_to_angles([forward, right, up]);
    if weapon {
        out[2] += WEAPON_ROLL;
    }
    out
}

/// `CrossProduct` (0x3d86c): each component's two products and their
/// difference on the x87 stack, rounded to a float once.
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let (a, b) = (a.map(f64::from), b.map(f64::from));
    [
        (a[1] * b[2] - a[2] * b[1]) as f32,
        (a[2] * b[0] - a[0] * b[2]) as f32,
        (a[0] * b[1] - a[1] * b[0]) as f32,
    ]
}

/// `AngleVectors`' forward, the only one of the three the item path asks for.
/// The module scales by a double pi/180 (rodata 0x72930) and rounds the
/// radians, the sine and the cosine to floats (0x3b234..0x3b271).
pub(crate) fn angle_forward(angles: [f32; 3]) -> [f32; 3] {
    let sin_cos = |deg: f32| {
        let rad = f64::from((f64::from(deg) * (std::f64::consts::PI / 180.0)) as f32);
        (rad.sin() as f32, rad.cos() as f32)
    };
    let (sp, cp) = sin_cos(angles[0]);
    let (sy, cy) = sin_cos(angles[1]);
    [cp * cy, cp * sy, -sp]
}

/// `AxisToAngles` (0x3c808): yaw and pitch off the forward axis, roll off the right one once it has
/// been rotated back through both.
pub(crate) fn axis_to_angles(axis: [[f32; 3]; 3]) -> [f32; 3] {
    let [fwd, right, _up] = axis;
    let (pitch, yaw);
    if fwd[1] == 0.0 && fwd[0] == 0.0 {
        yaw = 0.0;
        // As read: the comparison is against 90 itself, so a normalised axis
        // always takes the 90 arm.
        pitch = if fwd[2] > 90.0 { 270.0 } else { 90.0 };
        return [pitch, yaw, 0.0];
    }
    // `fpatan` and the scaling run on the x87 stack; each angle is stored once, after the divide by
    // pi, and the length before its `fpatan`. The f32 path is a last bit off.
    let degrees = |y: f32, x: f32, scale: f64| {
        ((f64::from(y).atan2(f64::from(x)) * scale) / std::f64::consts::PI) as f32
    };
    let mut y = degrees(fwd[1], fwd[0], 180.0);
    if y < 0.0 {
        y += 360.0;
    }
    let len = (f64::from(fwd[0]) * f64::from(fwd[0]) + f64::from(fwd[1]) * f64::from(fwd[1])).sqrt()
        as f32;
    let mut p = degrees(fwd[2], len, -180.0);
    if p < 0.0 {
        p += 360.0;
    }
    yaw = y;
    pitch = p;

    // Not wrapped into [0, 360), unlike yaw and pitch: a negative roll stays negative.
    let (sy, cy) = (-yaw).to_radians().sin_cos();
    let (x, ry) = (right[0] * cy - right[1] * sy, right[0] * sy + right[1] * cy);
    // By -pitch, right-handed about +y; the opposite turn is up to a quarter degree off on a tilted
    // landing (items doc 14).
    let (sp, cp) = (-pitch).to_radians().sin_cos();
    let (rx, rz) = (x * cp + right[2] * sp, right[2] * cp - x * sp);
    if ry == 0.0 && rz == 0.0 {
        return [pitch, yaw, -90.0];
    }
    let len = (rx * rx + ry * ry).sqrt();
    let raw = -rz.atan2(len).to_degrees();
    let roll = if ry >= 0.0 {
        -raw
    } else if raw >= 0.0 {
        raw - 180.0
    } else {
        raw + 180.0
    };
    [pitch, yaw, roll]
}

/// The Radiant classname that places a weapon, the reverse of [`radiant_weapon`]; script reads it
/// off a drop (items doc 12.6). `None` for the weapons no map can place: most pistols and every
/// mounted MG.
pub fn radiant_name(weapon: &str) -> Option<&'static str> {
    RADIANT_NAMES
        .iter()
        .find(|(_, w)| *w == weapon)
        .map(|(radiant, _)| *radiant)
}

/// The weapon a `mpweapon_*` Radiant classname places, for callers outside
/// the spawn path.
pub fn radiant_weapon(classname: &str) -> Option<&'static str> {
    RADIANT_NAMES
        .iter()
        .find(|(radiant, _)| *radiant == classname)
        .map(|(_, weapon)| *weapon)
}

/// The item a block registers before any script runs (object model doc 17): a `bg_itemlist`
/// classname's, or a gun's `weaponinfo` through `SP_turret` (0x533b0). A gun without the key is
/// fatal on retail; here it is no item.
fn spawn_item_name(
    host: &mut GameHost,
    pairs: &[(String, String)],
    classname: &str,
) -> Option<SpawnItem> {
    if let Some(row) = host.item_of_class(classname) {
        let fixed = || crate::items::item_name(host.defs, row).map(str::to_string);
        let name = host.weapon_name(row).or_else(fixed)?;
        return Some(SpawnItem {
            name,
            row: Some(row),
        });
    }
    if classname == "misc_mg42" || classname == "misc_turret" {
        // `SP_turret`'s `G_SpawnString("weaponinfo")` (1.1d 0x533c8).
        return spawn_string(pairs, "weaponinfo").map(|name| SpawnItem {
            name: name.to_string(),
            row: None,
        });
    }
    None
}

/// What a spawned entity registers. `row`: the `bg_itemlist` row, `None` for a gun, which also
/// registers sound aliases.
struct SpawnItem {
    name: String,
    row: Option<usize>,
}

/// `G_ParseField`: the entity field table first, case-insensitively, then
/// the radiant key set, then drop. The three cases are what decides which
/// BSP keys script can see at all.
fn parse_field(host: &mut GameHost, cx: &mut Cx, id: EntId, key: &str, raw: &str) {
    let folded = key.to_ascii_lowercase();
    let ty = match (host.profile.route_entity)(&folded) {
        Route::Engine { ty, .. } => ty,
        Route::Client(_) => return,
        Route::Script => match host.radiant_keys.get(&folded) {
            Some(&ty) => ty,
            None => return,
        },
    };
    if ty == FieldType::ModelIndex
        && let Some(n) = raw.strip_prefix('*')
    {
        // A brush model: the number goes to `s.index` and the model byte
        // stays 0, so `.model` reads "" (movers doc, section 11).
        if let Some(e) = host.ents.get_mut(id) {
            e.brush_model = n.parse().ok();
        }
        return;
    }
    if ty == FieldType::ModelIndex {
        index_model(host, raw);
    }
    let Some(value) = convert(cx, ty, raw) else {
        return;
    };
    let atom = cx.intern_folded(&folded);
    let _ = host.set_field(cx, id, atom, value);
}

/// `G_ParseField` (0x61505) stores the index of a `model` key; the name is the storage here, so only
/// the slot is taken. A brush model's `*N` and an empty name (index 0; `G_ModelIndex`, UO 0x77b37)
/// take none.
fn index_model(host: &mut GameHost, raw: &str) {
    if raw.is_empty() || raw.starts_with('*') {
        return;
    }
    if let Err(e) = host
        .allocators
        .index(&mut host.configstrings, CsRange::Model, raw)
    {
        log::warn!("gsc: model {raw:?} not indexed: {e:?}");
    }
}

/// `sscanf(raw, "%f %f %f")`: the components read in order up to the first
/// that is not a number, each its longest numeric prefix as `%f` takes it;
/// the rest stay 0.
fn scan_vector(raw: &str) -> [f32; 3] {
    let mut out = [0.0; 3];
    let mut rest = raw;
    for v in &mut out {
        let t = rest.trim_start();
        let len = t
            .char_indices()
            .take_while(|&(i, c)| {
                c.is_ascii_digit()
                    || c == '.'
                    || ((c == '-' || c == '+') && i == 0)
                    || ((c == 'e' || c == 'E') && i > 0)
                    || ((c == '-' || c == '+') && t[..i].ends_with(['e', 'E']))
            })
            .count();
        if !t[..len].bytes().any(|b| b.is_ascii_digit()) {
            break;
        }
        *v = atof(&t[..len]);
        rest = &t[len..];
        // `%f %f`: the space directive skips blanks; anything else ends it.
        if !rest.starts_with(char::is_whitespace) {
            break;
        }
    }
    out
}

/// `G_ParseField`'s conversions, one per field type. `strtol` reads 0 for a text with no leading
/// number, as mp_foy's `"script_idnumber" "foo"` does on retail UO
/// (`client-probes/probe_spawnint`).
pub(crate) fn convert(cx: &mut Cx, ty: FieldType, raw: &str) -> Option<Value> {
    Some(match ty {
        FieldType::Int => Value::Int(atoi(raw)),
        FieldType::Float => Value::Float(atof(raw)),
        FieldType::Vector | FieldType::YawVector => Value::Vector(scan_vector(raw)),
        // A model name is the storage here; `setModel` allocates the index on demand.
        FieldType::CString | FieldType::IString | FieldType::ModelIndex => {
            Value::String(cx.intern_exact(raw))
        }
        // No entity field is an enum: the three that are all live on HUD
        // elements, which no BSP entity block builds.
        FieldType::Entity | FieldType::Object | FieldType::Enum(_) => return None,
    })
}

/// `G_SpawnTurret` on `id` for the turret weapon `weaponinfo`: `SP_turret` with the entity's spawn
/// keys, or CoD2's `spawnTurret` builtin (0x811138c) with none (cod2-turrets.md 2).
pub(crate) fn spawn_turret(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    weaponinfo: &str,
    keys: &crate::game::turret::TurretKeys,
) -> Result<(), ErrorKind> {
    let cod2_rules = host.profile.spawn.turret_weapon_and_player_sounds;
    // CoD2's `G_SpawnTurret` takes the weapon's index first
    // (lnxded 0x810c6b2, cod2-turrets.md 2).
    if cod2_rules {
        // CoD4 numbers its weapons in registration order too
        // (`G_GetWeaponIndexForName`, cod4-gsc.md 9.2).
        if matches!(host.ext, crate::game::host::HostExt::Cod4(_)) {
            crate::game::builtins::cod4::register_weapon(host, weaponinfo)?;
        } else {
            host.weapon_index(weaponinfo);
        }
    }
    for alias in turret_sound_aliases(host.fs.as_deref().map(|f| f as _), weaponinfo, cod2_rules) {
        register_sound_alias(host, alias);
    }
    let bones = turret_bones(host, cx, id);
    let rest = settle_turret_pitch(host, cx, id, bones.as_deref());
    let Some(def) = turret_def(host.fs.as_deref().map(|f| f as _), weaponinfo) else {
        return Ok(());
    };
    if host.turrets.len() >= MAX_TURRETS {
        // Retail's `Com_Error` here is fatal (turrets doc, the record table).
        log::error!("G_SpawnTurret: max number of turrets ({MAX_TURRETS}) exceeded");
        return Ok(());
    }
    let mut rec = crate::game::turret::TurretRecord::new(weaponinfo, def, *keys, rest);
    // `G_SpawnTurret` zeroes `angles2` and thinks `turret_think_init` 100 ms
    // on (0x52fd2).
    rec.angles2 = [0.0; 3];
    rec.init_at = Some(host.level_time_ms + 100);
    rec.tags = bones
        .as_deref()
        .and_then(crate::game::turret::TurretTags::from_bones);
    rec.gun = bones
        .as_deref()
        .and_then(crate::game::turret::GunRig::from_bones);
    rec.model = turret_model(host, cx, id)
        .unwrap_or_default()
        .to_ascii_lowercase();
    host.turrets.insert(id, rec);
    host.link_turret(cx, id);
    let health = cx.intern_folded("health");
    if matches!(
        host.get_field(cx, id, health),
        Value::Int(0) | Value::Undefined
    ) {
        let full = Value::Int(crate::game::turret::TURRET_HEALTH);
        host.set_field(cx, id, health, full)?;
    }
    Ok(())
}

/// A turret's tags once a `setModel` gave it a model (`G_DObjUpdate`): a
/// `spawnTurret` gun has none until then.
pub(crate) fn turret_model_changed(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    if !host.turrets.contains_key(&id) {
        return;
    }
    let bones = turret_bones(host, cx, id);
    // `turret_think_init` sweeps the rest pitch off the DObj a frame after
    // the spawn, so a model set before then still settles it.
    let pending = host.turrets.get(&id).is_some_and(|r| r.init_at.is_some());
    let rest = pending.then(|| settle_turret_pitch(host, cx, id, bones.as_deref()));
    let tags = bones
        .as_deref()
        .and_then(crate::game::turret::TurretTags::from_bones);
    let gun = bones
        .as_deref()
        .and_then(crate::game::turret::GunRig::from_bones);
    let model = turret_model(host, cx, id)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if let Some(rec) = host.turrets.get_mut(&id) {
        rec.tags = tags;
        rec.gun = gun;
        rec.model = model;
        if let Some(rest) = rest {
            rec.rest_pitch = rest;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::align_to_surface;
    use crate::game::fields::parse_radiant_keys;
    use crate::game::testing::fixture;
    use crate::items::Items;
    use vcod_gsc::{EntId, Host, Value};

    #[test]
    fn a_short_vector_key_keeps_what_it_read() {
        use crate::game::fields::FieldType;
        let (mut vm, _host) = fixture();
        vm.with_cx(|cx| {
            let mut v = |raw: &str| super::convert(cx, FieldType::Vector, raw);
            assert_eq!(v("100 200"), Some(Value::Vector([100.0, 200.0, 0.0])));
            assert_eq!(v("1 2 3"), Some(Value::Vector([1.0, 2.0, 3.0])));
            assert_eq!(v("1.5x 2"), Some(Value::Vector([1.5, 0.0, 0.0])));
            assert_eq!(v("x 2 3"), Some(Value::Vector([0.0; 3])));
        });
    }

    /// 40 behind the aim tag and 16 up, the stock clears z = 0 until sin(pitch) <= -0.4, -23.6
    /// degrees.
    #[test]
    fn the_rest_pitch_is_the_first_step_whose_stock_reaches_the_floor() {
        let world = vcod_common::collision::test_world(&[]);
        let aim = glam::Vec3::new(0.0, 0.0, 16.0);
        let butt = glam::Vec3::new(-40.0, 0.0, 16.0);
        for yaw in [0.0, 90.0, 229.0] {
            assert_eq!(
                super::sweep_rest_pitch(&world, [0.0, 0.0, 0.0], [0.0, yaw, 0.0], aim, butt),
                -24.0,
                "yaw {yaw} turns the turret, it does not change how far the stock has to fall"
            );
        }
    }

    #[test]
    fn a_sweep_that_hits_nothing_keeps_the_spawn_seed() {
        let world = vcod_common::collision::test_world(&[]);
        let aim = glam::Vec3::new(0.0, 0.0, 16.0);
        let butt = glam::Vec3::new(-40.0, 0.0, 16.0);
        assert_eq!(
            super::sweep_rest_pitch(&world, [0.0, 0.0, 4096.0], [0.0, 0.0, 0.0], aim, butt),
            super::DEFAULT_TURRET_PITCH,
        );
    }

    /// `G_CallSpawn`'s fourth case (object model doc 7): `_spawnlogic.gsc` looks for
    /// `mp_deathmatch_spawn`.
    #[test]
    fn an_unknown_classname_still_spawns_a_live_entity() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"mp_deathmatch_spawn\"\n\"origin\" \"1 2 3\"\n}\n",
            )
            .unwrap();
            let (id, _) = host.ents.iter_inuse().next().unwrap();
            assert_eq!(id, EntId(72, 0));
            let cn = cx.intern_folded("classname");
            let cn_val = host.get_field(cx, id, cn);
            let cn_atom = match cn_val {
                Value::String(a) => a,
                v => panic!("classname is {v:?}"),
            };
            assert_eq!(cx.resolve(cn_atom), "mp_deathmatch_spawn");
            let o = cx.intern_folded("origin");
            assert_eq!(host.get_field(cx, id, o), Value::Vector([1.0, 2.0, 3.0]));
        });
    }

    #[test]
    fn a_map_item_and_a_modelled_script_model_have_objects_from_the_spawn() {
        let (mut vm, mut host) = fixture();
        let ids = vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"script_model\"\n\"model\" \"xmodel/probe_crate\"\n}\n\
                 {\n\"classname\" \"script_model\"\n}\n\
                 {\n\"classname\" \"item_health\"\n}\n",
            )
            .unwrap();
            host.ents.iter_inuse().map(|(id, _)| id).collect::<Vec<_>>()
        });
        let reached: Vec<bool> = ids.iter().map(|&id| vm.heap().reached(id)).collect();
        assert_eq!(reached, [true, false, true]);
    }

    /// `G_ParseField`'s third case.
    #[test]
    fn an_unknown_key_is_dropped_not_stashed() {
        let (mut vm, mut host) = fixture();
        host.radiant_keys = parse_radiant_keys("int script_exploder");
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"script_model\"\n\"_lightmapsamplesize\" \"8\"\n\
                 \"script_exploder\" \"4\"\n}\n",
            )
            .unwrap();
            let (id, _) = host.ents.iter_inuse().next().unwrap();
            let junk = cx.intern_folded("_lightmapsamplesize");
            assert_eq!(host.get_field(cx, id, junk), Value::Undefined);
            let sx = cx.intern_folded("script_exploder");
            assert_eq!(host.get_field(cx, id, sx), Value::Int(4));
        });
    }

    #[test]
    fn radiant_keys_convert_by_their_declared_type() {
        let (mut vm, mut host) = fixture();
        host.radiant_keys =
            parse_radiant_keys("int script_exploder\nstring script_noteworthy\nfloat script_delay");
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"script_model\"\n\"script_exploder\" \"7\"\n\
                 \"script_noteworthy\" \"loud\"\n\"script_delay\" \"1.5\"\n}\n",
            )
            .unwrap();
            let (id, _) = host.ents.iter_inuse().next().unwrap();
            let ex = cx.intern_folded("script_exploder");
            let delay = cx.intern_folded("script_delay");
            let note = cx.intern_folded("script_noteworthy");
            assert_eq!(host.get_field(cx, id, ex), Value::Int(7));
            assert_eq!(host.get_field(cx, id, delay), Value::Float(1.5));
            match host.get_field(cx, id, note) {
                Value::String(a) => assert_eq!(cx.resolve(a), "loud"),
                v => panic!("script_noteworthy is {v:?}"),
            }
        });
    }

    /// mp_foy's base walls; retail UO reads `isdefined` and 0 (`client-probes/probe_spawnint`).
    #[test]
    fn an_int_key_that_spells_no_number_reads_zero() {
        let (mut vm, mut host) = fixture();
        host.radiant_keys = parse_radiant_keys("int script_idnumber\nint script_exploder");
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"script_brushmodel\"\n\"script_idnumber\" \"foo\"\n\
                 \"script_exploder\" \"12abc\"\n}\n",
            )
            .unwrap();
            let (id, _) = host.ents.iter_inuse().next().unwrap();
            let idn = cx.intern_folded("script_idnumber");
            let ex = cx.intern_folded("script_exploder");
            assert_eq!(host.get_field(cx, id, idn), Value::Int(0));
            assert_eq!(host.get_field(cx, id, ex), Value::Int(12));
        });
    }

    #[test]
    fn worldspawn_is_first_and_consumes_no_number() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"script_origin\"\n\"targetname\" \"a\"\n}\n\
                 {\n\"classname\" \"script_origin\"\n\"targetname\" \"b\"\n}\n",
            )
            .unwrap();
            let ids: Vec<_> = host.ents.iter_inuse().map(|(i, _)| i).collect();
            assert_eq!(ids, vec![EntId(72, 0), EntId(73, 0)]);
        });
    }

    /// `G_SpawnEntitiesFromString`'s `G_Error`.
    #[test]
    fn a_missing_worldspawn_is_an_error() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            assert!(
                super::spawn_entities_from_string(
                    &mut host,
                    cx,
                    "{\n\"classname\" \"script_origin\"\n}\n",
                )
                .is_err()
            );
        });
    }

    /// carentan's bombzone clip is 177 on retail's wire (object model doc 23.2).
    #[test]
    fn a_brush_model_names_its_entity_to_the_clip() {
        let lump = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"script_brushmodel\"\n\"model\" \"*1\"\n\"origin\" \"200 0 0\"\n}\n";
        let collision = vcod_common::collision::submodel_test_world(
            lump,
            &[([-8.0, -8.0, 0.0], [8.0, 8.0, 64.0])],
        );
        let (mut vm, mut host) = fixture();
        host.world = Some(std::rc::Rc::new(crate::world::World {
            collision,
            vis: vcod_common::mapworld::Visibility::none(),
            spawn: ([0.0, 0.0, 64.0], 0.0),
            spawn_points: Vec::new(),
            spawns: Vec::new(),
            hazards: Vec::new(),
            rubble: Vec::new(),
            nav_cover: Vec::new(),
            nav_goals: Vec::new(),
            level: None,
        }));
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, lump))
            .unwrap();
        let collision = &host.world.as_ref().unwrap().collision;
        let down = |x: f32| {
            let t = collision.box_trace(
                glam::Vec3::new(x, 0.0, 100.0),
                glam::Vec3::new(x, 0.0, -100.0),
                glam::Vec3::ZERO,
                glam::Vec3::ZERO,
            );
            collision.entity_num(&t)
        };
        assert_eq!(down(200.0), crate::game::entity::FIRST_MAP_ENTITY);
        assert_eq!(down(0.0), crate::game::entity::ENTITYNUM_WORLD);
    }

    #[test]
    fn a_placed_item_health_is_an_item_of_row_sixty_eight() {
        let (mut vm, mut host) = fixture();
        let lump = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"item_health\"\n\"origin\" \"0 0 0\"\n}\n";
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, lump))
            .unwrap();
        let (_, e) = host.ents.iter_inuse().next().unwrap();
        let item = e.item.expect("the entity carries the item component");
        assert_eq!(item.index, 68);
        assert!(!item.dropped);
    }

    /// `fg42_mp` is index 6 and `fg42_semi_mp` 7, so nibble 1 is `c`.
    #[test]
    fn a_placed_fg42_sets_its_own_bit_and_its_alt_fires() {
        let (mut vm, mut host) = fixture();
        host.weapons = std::rc::Rc::new(crate::game::pickup::tests_table());
        let lump = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"mpweapon_fg42\"\n\"origin\" \"0 0 0\"\n}\n";
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, lump))
            .unwrap();
        assert_eq!(host.items.bitstring().chars().nth(1), Some('c'));
    }

    /// mp_carentan's mounted mg42s.
    #[test]
    fn a_mounted_mg42_registers_the_item_named_by_its_weaponinfo_key() {
        let (mut vm, mut host) = fixture();
        let lump = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"misc_mg42\"\n\"weaponinfo\" \"mg42_bipod_stand_mp\"\n}\n";
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, lump))
            .unwrap();
        // mg42_bipod_stand_mp is configstring 7 index 16, nibble 4 (bits
        // 16-19), bit 16 alone: 0b0001 = 1.
        assert_eq!(host.items.bitstring().chars().nth(4), Some('1'));
    }

    /// Three drop an underscore from their own file name; `rgd-33russianfrag_mp`'s is no spelling
    /// of it at all.
    #[test]
    fn placed_weapons_whose_radiant_name_is_not_a_simple_transform_still_register() {
        let (mut vm, mut host) = fixture();
        let lump = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"mpweapon_mosinnagant\"\n}\n\
                    {\n\"classname\" \"mpweapon_mosinnagantsniper\"\n}\n\
                    {\n\"classname\" \"mpweapon_kar98k_scoped\"\n}\n\
                    {\n\"classname\" \"mpweapon_russiangrenade\"\n}\n";
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, lump))
            .unwrap();

        let mut expected = Items::default();
        expected
            .register(
                "mosin_nagant_mp",
                &crate::weapons::WeaponTable::empty(),
                true,
            )
            .unwrap();
        expected
            .register(
                "mosin_nagant_sniper_mp",
                &crate::weapons::WeaponTable::empty(),
                true,
            )
            .unwrap();
        expected
            .register(
                "kar98k_sniper_mp",
                &crate::weapons::WeaponTable::empty(),
                true,
            )
            .unwrap();
        expected
            .register(
                "rgd-33russianfrag_mp",
                &crate::weapons::WeaponTable::empty(),
                true,
            )
            .unwrap();
        assert_eq!(host.items.bitstring(), expected.bitstring());
    }

    #[test]
    fn the_spawn_classname_table_is_the_dumped_one() {
        assert_eq!(super::SPAWN_CLASSNAMES.len(), 27);
        assert!(super::SPAWN_CLASSNAMES.contains(&"script_origin"));
        assert!(super::SPAWN_CLASSNAMES.contains(&"trigger_multiple"));
        assert!(!super::SPAWN_CLASSNAMES.contains(&"mp_deathmatch_spawn"));
        assert!(!super::SPAWN_CLASSNAMES.contains(&"worldspawn"));
    }

    /// The index happens while the fields are parsed, before the classname is dispatched (object
    /// model doc 7).
    #[test]
    fn entity_model_keys_take_model_slots_in_lump_order() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/barrels\"\n}\n\
                 {\n\"classname\" \"script_model\"\n\"model\" \"xmodel/crate_misc1\"\n}\n\
                 {\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/barrels\"\n}\n",
            )
            .unwrap();
        });
        assert_eq!(host.ents.iter_inuse().count(), 1);
        assert_eq!(host.configstrings[269], "xmodel/barrels");
        assert_eq!(host.configstrings[270], "xmodel/crate_misc1");
        assert_eq!(host.configstrings[271], "");
    }

    /// Both gate maps' lumps carry them.
    #[test]
    fn a_brush_model_takes_no_model_slot() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"trigger_hurt\"\n\"model\" \"*1\"\n}\n\
                 {\n\"classname\" \"misc_model\"\n\"model\" \"xmodel/barrels\"\n}\n",
            )
            .unwrap();
        });
        assert_eq!(host.configstrings[269], "xmodel/barrels");
    }

    /// The placed block's own `model` key is the panzerfaust's world model, so the rocket is the
    /// slot the registration adds.
    #[test]
    fn a_placed_weapon_precaches_its_world_and_projectile_models() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (mut vm, mut host) = fixture();
        host.fs = Some(std::rc::Rc::new(fs));
        let lump = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"mpweapon_panzerfaust\"\n\
                     \"model\" \"xmodel/weapon_panzerfaust_ammo\"\n}\n";
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, lump))
            .unwrap();
        assert_eq!(host.configstrings[269], "xmodel/weapon_panzerfaust_ammo");
        assert_eq!(host.configstrings[270], "xmodel/weapon_panzerfaust_rocket");
        assert_eq!(host.configstrings[271], "");
    }

    /// The registration keeps the weapon file's `xmodel/` prefix and `WeaponDef` strips it.
    #[test]
    fn a_thrown_grenades_projectile_model_resolves_to_its_slot() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let def = vcod_common::weapon::load(&fs, "stielhandgranate_mp").unwrap();
        let name = def.projectile_model.expect("the frag names a projectile");
        let (_vm, mut host) = fixture();
        host.fs = Some(std::rc::Rc::new(fs));
        host.register_item("stielhandgranate_mp").unwrap();
        assert_ne!(
            crate::configstrings::weapon_model_index(
                &host.configstrings,
                host.allocators.layout(),
                &name
            ),
            0,
            "{name:?} is not in the model range the registration filled"
        );
    }

    /// Measured on the retail server (object model doc 13).
    #[test]
    fn a_freeing_classname_leaves_its_number_as_the_game_frees_it() {
        // CoD2 and CoD4 hand a freed number out again after 500 ms, so there the blocks between
        // take theirs, but a `script_struct` (cod2-protocol.md 15.1, cod4-combat.md 14).
        for (profile, want) in [
            (&crate::game::profile::COD1_11, vec![72, 73, 74]),
            (&crate::game::profile::COD2, vec![72, 78]),
            (&crate::game::profile::COD4, vec![72, 78]),
        ] {
            let mut vm = vcod_gsc::Vm::new();
            let mut host = super::GameHost::new(profile, vec![String::new(); 2816]);
            vm.with_cx(|cx| {
                super::spawn_entities_from_string(
                    &mut host,
                    cx,
                    "{\n\"classname\" \"worldspawn\"\n}\n\
                     {\n\"classname\" \"script_origin\"\n\"targetname\" \"a\"\n}\n\
                     {\n\"classname\" \"misc_model\"\n}\n\
                     {\n\"classname\" \"light\"\n}\n\
                     {\n\"classname\" \"corona\"\n}\n\
                     {\n\"classname\" \"info_null\"\n}\n\
                     {\n\"classname\" \"func_group\"\n}\n\
                     {\n\"classname\" \"script_struct\"\n\"model\" \"crate\"\n}\n\
                     {\n\"classname\" \"script_origin\"\n\"targetname\" \"b\"\n}\n",
                )
                .unwrap();
            });
            let ids: Vec<_> = host.ents.iter_inuse().map(|(i, _)| i.0).collect();
            assert_eq!(ids, want, "{:?}", profile.game);
            let slotted = host.configstrings.to_vec().iter().any(|c| c == "crate");
            assert!(!slotted || !profile.script_structs, "{:?}", profile.game);
        }
    }

    #[test]
    fn the_freeing_classnames_are_a_subset_of_the_spawn_table() {
        assert_eq!(super::SPAWN_FREES.len(), 5);
        for cn in super::SPAWN_FREES {
            assert!(super::SPAWN_CLASSNAMES.contains(cn), "{cn} not in spawns");
        }
        // `misc_teleporter_dest`'s SP_ function is empty, not a free, and
        // `info_notnull` keeps its entity: both measured live.
        assert!(!super::SPAWN_FREES.contains(&"misc_teleporter_dest"));
        assert!(!super::SPAWN_FREES.contains(&"info_notnull"));
    }

    /// Pinned against the committed retail capture.
    #[test]
    fn mp_pavlov_opens_the_model_block_with_its_lumps_first_model() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let capture = std::fs::read_to_string(vcod_common::manifest_path!(
            "/tests/fixtures/configstrings/mp_pavlov-dm.txt"
        ))
        .expect("the committed retail capture");
        let retail_269 = capture
            .lines()
            .find_map(|l| l.strip_prefix("269 "))
            .expect("slot 269 in the capture");

        let bytes = fs.read("maps/mp/mp_pavlov.bsp").expect("mp_pavlov.bsp");
        let bsp = vcod_common::bsp::parse(&bytes).unwrap();
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, &bsp.entities))
            .unwrap();
        assert_eq!(host.configstrings[269], retail_269);
    }

    /// The order retail's `getEntArray` returned (`probe_ents`, object model doc 10).
    #[test]
    fn mp_pavlov_loads_its_entities_in_lump_order() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let bytes = fs.read("maps/mp/mp_pavlov.bsp").expect("mp_pavlov.bsp");
        let bsp = vcod_common::bsp::parse(&bytes).unwrap();
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(&mut host, cx, &bsp.entities).unwrap();
            let cn = cx.intern_folded("classname");
            let tn = cx.intern_folded("targetname");
            let ids: Vec<EntId> = host.ents.iter_inuse().map(|(id, _)| id).collect();
            let mut names = Vec::new();
            for id in ids {
                let is_origin = matches!(host.get_field(cx, id, cn), Value::String(a)
                    if cx.resolve(a) == "script_origin");
                if !is_origin {
                    continue;
                }
                names.push(match host.get_field(cx, id, tn) {
                    Value::String(a) => cx.resolve(a).to_string(),
                    v => format!("{v:?}"),
                });
            }
            assert_eq!(names, ["auto5", "auto4", "auto3", "auto6"]);
        });
    }

    /// `SP_worldspawn` 0x61cec: no numeric parse at any point.
    #[test]
    fn worldspawns_northyaw_is_copied_verbatim_into_cs_11() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n\"northyaw\" \"90\"\n}\n",
            )
        })
        .unwrap();
        assert_eq!(host.configstrings[11], "90");
    }

    /// 0x61df6-0x61e0a.
    #[test]
    fn worldspawn_sets_g_gravity_from_its_key_or_800() {
        for (block, want) in [
            ("{\n\"classname\" \"worldspawn\"\n}\n", "800"),
            (
                "{\n\"classname\" \"worldspawn\"\n\"gravity\" \"350\"\n}\n",
                "350",
            ),
        ] {
            let (mut vm, mut host) = fixture();
            host.cvars.set("g_gravity", "400");
            vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, block))
                .unwrap();
            assert_eq!(host.cvars.get("g_gravity"), want);
        }
    }

    /// 0x61dcc, 0x61dde.
    #[test]
    fn worldspawn_writes_the_message_and_the_motd() {
        let (mut vm, mut host) = fixture();
        host.cvars.set("g_motd", "be nice");
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n\"message\" \"Carentan\"\n\
                 \"ambienttrack\" \"a\"\n}\n",
            )
        })
        .unwrap();
        assert_eq!(host.configstrings[4], "Carentan");
        assert_eq!(host.configstrings[14], "be nice");
        let slots: Vec<usize> = host
            .configstrings
            .writes()
            .iter()
            .map(|(i, _)| *i)
            .collect();
        assert_eq!(slots, [13, 3, 4, 14, 11]);
    }

    /// mp_carentan's own case.
    #[test]
    fn a_missing_northyaw_key_writes_the_literal_zero() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(&mut host, cx, "{\n\"classname\" \"worldspawn\"\n}\n")
        })
        .unwrap();
        assert_eq!(host.configstrings[11], "0");
    }

    #[test]
    fn the_entity_lump_registers_its_triggers() {
        let (mut vm, mut host) = crate::game::testing_world_fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"trigger_multiple\"\n\"model\" \"*1\"\n\"wait\" \"2\"\n}\n\
                 {\n\"classname\" \"script_model\"\n\"model\" \"xmodel/barrels\"\n}\n\
                 {\n\"classname\" \"trigger_hurt\"\n\"model\" \"*2\"\n}\n",
            )
            .unwrap();
        });
        assert_eq!(host.triggers.len(), 2);
        let kinds: Vec<_> = host.triggers.iter().map(|(_, t)| t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                crate::game::trigger::TriggerKind::Multiple,
                crate::game::trigger::TriggerKind::Hurt
            ]
        );
        let (_, first) = host.triggers.iter().next().unwrap();
        assert_eq!(first.wait_ms, 2000, "the wait key is seconds on the wire");
        assert_eq!(first.shape.mins, [-16.0, -16.0, 0.0], "submodel 1's box");
        assert_eq!(
            first.shape.model,
            Some(1),
            "and the model its brushes come from"
        );
    }

    /// Object model doc 7.
    #[test]
    fn a_blocks_keys_apply_in_lump_order() {
        let (mut vm, mut host) = fixture();
        let names = vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"script_model\"\n\"model\" \"xmodel/b_second\"\n\
                 \"model\" \"xmodel/a_first\"\n\"TargetName\" \"one\"\n\"targetname\" \"two\"\n}\n\
                 {\n\"classname\" \"script_origin\"\n\"targetname\" \"three\"\n\"TARGETNAME\" \"four\"\n}\n",
            )
            .unwrap();
            let targetname = cx.intern_folded("targetname");
            let ids: Vec<EntId> = host.ents.iter_inuse().map(|(id, _)| id).collect();
            ids.into_iter()
                .map(|id| match host.get_field(cx, id, targetname) {
                    Value::String(s) => cx.resolve(s).to_string(),
                    v => format!("{v:?}"),
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(names, ["two", "four"]);
        let slot = |name: &str| host.configstrings.iter().position(|s| s == name);
        let (b, a) = (slot("xmodel/b_second"), slot("xmodel/a_first"));
        assert!(b.is_some() && a.is_some(), "both model keys index");
        assert!(b < a, "in the lump's order");
    }

    /// Object model doc 7.
    #[test]
    fn spawn_string_reads_the_first_copy_and_the_field_the_last() {
        let (mut vm, mut host) = fixture();
        let target = vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n\"Gravity\" \"700\"\n\
                 \"gravity\" \"500\"\n\"gravity\" \"600\"\n}\n\
                 {\n\"classname\" \"trigger_hurt\"\n\"sound\" \"hurt_first\"\n\
                 \"Sound\" \"hurt_folded\"\n\"sound\" \"hurt_last\"\n\
                 \"targetname\" \"a\"\n\"TargetName\" \"b\"\n}\n",
            )
            .unwrap();
            let targetname = cx.intern_folded("targetname");
            let id = host.ents.iter_inuse().map(|(id, _)| id).next().unwrap();
            match host.get_field(cx, id, targetname) {
                Value::String(s) => cx.resolve(s).to_string(),
                v => format!("{v:?}"),
            }
        });
        assert_eq!(host.cvars.get("g_gravity"), "500");
        assert_eq!(host.configstrings[525], "hurt_first");
        assert_eq!(target, "b");
    }

    /// 0x64ef8.
    #[test]
    fn a_trigger_hurt_with_no_sound_key_registers_the_default_alias() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"trigger_hurt\"\n}\n",
            )
        })
        .unwrap();
        assert_eq!(host.configstrings[525], "world_hurt_me");
    }

    #[test]
    fn a_trigger_hurts_own_sound_key_overrides_the_default() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            super::spawn_entities_from_string(
                &mut host,
                cx,
                "{\n\"classname\" \"worldspawn\"\n}\n\
                 {\n\"classname\" \"trigger_hurt\"\n\"sound\" \"custom_hurt\"\n}\n",
            )
        })
        .unwrap();
        assert_eq!(host.configstrings[525], "custom_hurt");
        assert_eq!(host.configstrings[526], "");
    }

    /// `G_SpawnTurret` 0x52c84; mp_carentan's two mounted mg42s share 526 and 527.
    #[test]
    fn a_mounted_mg42_registers_its_weapon_files_loop_and_cooldown_aliases() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (mut vm, mut host) = fixture();
        host.fs = Some(std::rc::Rc::new(fs));
        let lump = "{\n\"classname\" \"worldspawn\"\n}\n\
                    {\n\"classname\" \"trigger_hurt\"\n}\n\
                    {\n\"classname\" \"misc_mg42\"\n\"weaponinfo\" \"mg42_bipod_stand_mp\"\n}\n\
                    {\n\"classname\" \"misc_mg42\"\n\"weaponinfo\" \"mg42_bipod_stand_mp\"\n}\n";
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, lump))
            .unwrap();
        assert_eq!(host.configstrings[525], "world_hurt_me");
        assert_eq!(host.configstrings[526], "weap_mg42_loop");
        assert_eq!(host.configstrings[527], "weap_mg42_cooldown");
        assert_eq!(host.configstrings[528], "");
    }

    /// The retail captures' values.
    #[test]
    fn both_gate_maps_reproduce_the_residual_configstrings() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let fs = std::rc::Rc::new(fs);
        let cases: &[(&str, &[(usize, &str)])] = &[
            ("mp_pavlov", &[(11, "90"), (525, "world_hurt_me")]),
            (
                "mp_carentan",
                &[
                    (11, "0"),
                    (525, "world_hurt_me"),
                    (526, "weap_mg42_loop"),
                    (527, "weap_mg42_cooldown"),
                ],
            ),
        ];
        for (map, expected) in cases {
            let (mut vm, mut host) = fixture();
            host.fs = Some(fs.clone());
            let bytes = fs.read(&format!("maps/mp/{map}.bsp")).unwrap();
            let bsp = vcod_common::bsp::parse(&bytes).unwrap();
            vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, &bsp.entities))
                .unwrap();
            for (slot, value) in *expected {
                assert_eq!(host.configstrings[*slot], *value, "{map} cs[{slot}]");
            }
        }
    }

    /// The muzzle needs `tag_flash` ahead of `tag_player`.
    #[test]
    fn carentans_turrets_carry_their_model_tags() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let fs = std::rc::Rc::new(fs);
        let (mut vm, mut host) = fixture();
        host.fs = Some(fs.clone());
        let bytes = fs.read("maps/mp/mp_carentan.bsp").unwrap();
        let bsp = vcod_common::bsp::parse(&bytes).unwrap();
        vm.with_cx(|cx| super::spawn_entities_from_string(&mut host, cx, &bsp.entities))
            .unwrap();
        assert_eq!(host.turrets.len(), 2);
        for rec in host.turrets.values() {
            let tags = rec.tags.expect("every tag on the stock model");
            assert!(tags.flash.x > tags.player.x, "{tags:?}");
        }
    }

    /// Only `AngleVectors`' forward feeds the alignment, and it does not depend on the mapper's
    /// roll.
    #[test]
    fn a_flat_floor_keeps_the_yaw_and_adds_the_weapon_roll() {
        let out = align_to_surface([0.0, 90.0, 180.0], [0.0, 0.0, 1.0], true);
        assert!(out[0].abs() < 1e-3, "pitch {}", out[0]);
        assert!((out[1] - 90.0).abs() < 1e-3, "yaw {}", out[1]);
        assert!((out[2] - 90.0).abs() < 1e-3, "roll {}", out[2]);
    }

    /// The retail capture's panzerfaust on carentan's slope: pitch 359.09, roll 89.65.
    #[test]
    fn a_tilted_floor_tips_the_item_and_leaves_the_roll_inside_one_turn() {
        let tilt = 2f32.to_radians();
        let out = align_to_surface([0.0, 90.0, 180.0], [0.0, -tilt.sin(), tilt.cos()], true);
        assert!(
            out[2] > 0.0 && out[2] < 180.0,
            "roll {} left its turn",
            out[2]
        );
        assert!(
            (out[0] - 358.0).abs() < 1.0,
            "pitch {} is not the tilt",
            out[0]
        );
    }
}
