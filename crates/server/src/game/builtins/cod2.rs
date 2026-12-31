//! Builtins only CoD2's set answers (`BuiltinSet::cod2`): names CoD2 adds,
//! and CoD1 names whose CoD2 behaviour vcod has measured where CoD1's is
//! not. Addresses are cod2_lnxded's (cod2-gsc-diff.md section 1).

use super::args::{float, int, noop, string_or_localized, vector};
use crate::game::commands::Recipient;
use crate::game::host::{GameHost, HostExt, WeaponOp};
use crate::game::slot::ClientSlot;
use glam::Vec3;
use vcod_common::net::msg::EsField;
use vcod_common::{clipmap, x87};
use vcod_gsc::{Cx, EntId, ErrorKind, Value};

use super::client::client_receiver;
use super::entity::entity_receiver;
use super::precache::before_any_wait;
use super::{Builtin, Recv, Ret};

pub const NAMES: &[(&str, Builtin)] = &[
    // `developer` 1 records: as statements they never run below `developer_script 1`
    // (cod2-gsc-diff.md 1.1, 3.3). vcod still evaluates the arguments.
    ("assert", noop),
    ("assertex", noop),
    ("assertmsg", noop),
    ("issplitscreen", is_split_screen),
    ("istalking", is_talking),
    ("precacheitem", precache_item),
    // The console builtins, empty in the PC binary (cod2-gsc-diff.md 5.1).
    ("precacherumble", noop),
    ("playrumbleonpos", noop),
    ("playlooprumbleonpos", noop),
    ("stopallrumbles", noop),
    ("playrumble", noop),
    ("playlooprumble", noop),
    ("stoprumble", noop),
    ("matchend", noop),
    ("setplayerteamrank", noop),
    ("sendranks", noop),
    ("endparty", noop),
    // Developer statements, as `assert` above.
    ("print", noop),
    ("line", noop),
    ("bullettrace", bullet_trace),
    ("bullettracepassed", bullet_trace_passed),
    ("sighttracepassed", sight_trace_passed),
    ("physicstrace", physics_trace),
    ("closeingamemenu", close_in_game_menu),
    ("cloneplayer", clone_player),
    ("finishplayerdamage", finish_player_damage),
    ("freezecontrols", freeze_controls),
    ("obituary", obituary),
    ("dropitem", drop_item),
    ("getammocount", get_ammo_count),
    ("getcurrentoffhand", get_current_offhand),
    ("getcurrentweapon", get_current_weapon),
    ("giveweapon", give_weapon),
    ("getweaponmodel", get_weapon_model),
    ("mapexists", map_exists),
    ("ambientstop", super::env::ambient_stop),
    ("getplayerangles", get_player_angles),
    ("int", cast_int),
    ("playsound", play_sound),
    ("playsoundasmaster", play_sound_as_master),
    ("radiusdamage", radius_damage),
    ("setnormalhealth", set_normal_health),
    ("setstablemissile", set_stable_missile),
    ("showtoplayer", super::entity::show_to_player),
    ("setteamscore", set_team_score),
    ("setwaypoint", set_waypoint),
    ("setplayernamestring", super::hud::set_player_name_string),
    ("setmapnamestring", super::hud::set_map_name_string),
    ("setgametypestring", super::hud::set_game_type_string),
    ("setweaponclipammo", set_weapon_clip_ammo),
    ("shellshock", shell_shock),
    ("switchtooffhand", switch_to_offhand),
    ("updatescores", update_scores),
    ("tolower", super::string::to_lower),
    ("strtok", super::string::str_tok),
    ("issubstr", super::string::is_substr),
    ("getsubstr", super::string::get_substr),
    ("isstring", super::string::is_string),
    ("playerads", player_ads),
    ("kick", kick),
    ("ban", ban),
    ("map", load_map),
    ("allclientsprint", all_clients_print),
    ("clientprint", client_print),
    ("getanimlength", get_anim_length),
    ("animhasnotetrack", anim_has_notetrack),
    ("getnumparts", get_num_parts),
    ("getpartname", get_part_name),
    ("soundexists", sound_exists),
    // Constants of the binary (0x81105fc, 0x81105e8, 0x8110610).
    ("getclandescription", super::script_mods::empty_string),
    ("getclanmotto", super::script_mods::empty_string),
    ("getclanurl", super::script_mods::empty_string),
    ("enablegrenadebounce", super::entity::enable_grenade_bounce),
];

/// `self playerADS()` (0x80fac4a, CoD4 0x80ab916): `ps.fWeaponPosFrac`, 0 at the hip and 1 down
/// the sight.
pub(super) fn player_ads(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    Ok(Value::Float(match host.as_cod4() {
        Some(c4) => (c4.clients[slot].state.as_ref()).map_or(0.0, |ps| ps.weapon_pos_frac),
        None => host.cod2().clients[slot].ads,
    }))
}

/// `kick(n)` (0x8117022, CoD4 0x80bb5e8).
pub(super) fn kick(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    client_command(host, cx, "tempBanClient", args)
}

/// `ban(n)` (0x8117068, CoD4 0x80bb5a2).
pub(super) fn ban(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    client_command(host, cx, "banClient", args)
}

/// The console's command on client `n`.
fn client_command(host: &mut GameHost, cx: &Cx, command: &str, args: &[Value]) -> Ret {
    if args.is_empty() {
        return Ok(Value::Undefined);
    }
    let n = int(cx, args.first(), "kick and ban take a client number")?;
    host.console.push(format!("{command} {n}"));
    Ok(Value::Undefined)
}

/// `map(name[, savePersist])` (0x8116ab4, CoD4 0x80bb628): nothing for a map the server lacks, else `map_restart`'s
/// latch and the console's `map`.
pub(super) fn load_map(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let name = super::args::string(cx, args.first(), "map takes a map name")?;
    if !host.map_exists(&name) {
        return Ok(Value::Undefined);
    }
    let line = format!("map {name}");
    super::cvar::latch(host, cx, crate::game::host::LevelLatch::Map, &args[1..])?;
    host.console.push(line);
    Ok(Value::Undefined)
}

/// `clientPrint(player, text)` (0x81170ae, CoD4 0x80bbc20) and `allClientsPrint(text)` (0x8116d4c,
/// CoD4 0x80bbc8c): the command `e "<text>"`.
fn print_command(cx: &Cx, text: Option<&Value>) -> Result<String, ErrorKind> {
    let text = super::args::string(cx, text, "the print takes a string")?;
    Ok(format!("e \"{}\"", text.replace('"', "'")))
}

pub(super) fn client_print(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let Some(&Value::Entity(id)) = args.first() else {
        return Err(ErrorKind::BadType("clientPrint takes a player"));
    };
    let cmd = print_command(cx, args.get(1))?;
    if let Some(slot) = ClientSlot::of_entity(&host.ents, id) {
        host.client_commands.push(slot, cmd);
    }
    Ok(Value::Undefined)
}

pub(super) fn all_clients_print(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let cmd = print_command(cx, args.first())?;
    host.client_commands.push(Recipient::All, cmd);
    Ok(Value::Undefined)
}

/// `getAnimLength(anim)` (0x811116c): frames over the rate.
fn get_anim_length(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let name = super::script_mods::anim_name(cx, args.first())?;
    let clip = super::script_mods::cod2_clip(host, &name);
    clip.map(|c| Value::Float(c.duration()))
        .ok_or(ErrorKind::BadType(
            "non-primitive animation has no concept of length",
        ))
}

/// `animHasNotetrack(anim, note)` (0x81111ee), in the note's own case. The loader ends every clip's
/// list with an `end` (0x80c3e62).
fn anim_has_notetrack(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let note = super::args::string(cx, args.get(1), "animHasNotetrack takes a notetrack")?;
    let name = super::script_mods::anim_name(cx, args.first())?;
    let clip = super::script_mods::cod2_clip(host, &name);
    let has = clip.is_some_and(|c| note == "end" || c.notes.iter().any(|(n, _)| *n == note));
    Ok(Value::Int(i32::from(has)))
}

/// The part names of an `xmodel/<name>` argument, in the file's order; a model with no file is one
/// nameless part, as retail's default. Retail ends the server on a name without the `xmodel/`.
fn part_names(
    host: &GameHost,
    cx: &Cx,
    v: Option<&Value>,
) -> Result<Vec<Option<String>>, ErrorKind> {
    let name = super::args::string(cx, v, "that builtin takes a model name")?;
    let file = (name.get(..7).filter(|p| p.eq_ignore_ascii_case("xmodel/")))
        .map(|_| &name[7..])
        .ok_or_else(|| ErrorKind::Custom(format!("bad model name '{name}'")))?;
    let bones = (host.fs.as_deref()).and_then(|fs| vcod_common::model::load_bones(fs, file).ok());
    Ok(bones.map_or(vec![None], |b| {
        b.into_iter().map(|b| Some(b.name)).collect()
    }))
}

/// `getNumParts(model)` (0x81160e0).
fn get_num_parts(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    Ok(Value::Int(part_names(host, cx, args.first())?.len() as i32))
}

/// `getPartName(model, index)` (0x8116112).
fn get_part_name(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let parts = part_names(host, cx, args.first())?;
    let index = int(cx, args.get(1), "getPartName takes an index")?;
    match usize::try_from(index).ok().and_then(|i| parts.get(i)) {
        Some(Some(name)) => Ok(Value::String(cx.intern_exact(name))),
        Some(None) => Err(ErrorKind::BadType("bad model")),
        None => Err(ErrorKind::Custom(format!(
            "index out of range (0 - {})",
            parts.len() - 1
        ))),
    }
}

/// `soundExists(alias)` (0x8111cfa): a name of the level's alias table, in any case.
fn sound_exists(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let name = super::args::string(cx, args.first(), "soundExists takes an alias")?;
    let name = name.to_ascii_lowercase();
    if host.cod2().sound_aliases.is_none() {
        let map = host.cvars.get("mapname").to_string();
        let names = (host.fs.as_deref()).map(|fs| vcod_cod2::soundalias::names(fs, &map));
        host.cod2_mut().sound_aliases = Some(names.unwrap_or_default());
    }
    let names = host.cod2().sound_aliases.as_ref();
    let known = names.is_some_and(|n| n.contains(&name));
    Ok(Value::Int(i32::from(known)))
}

/// `isSplitScreen()` (`Scr_IsSplitscreen` 0x8117918).
fn is_split_screen(_host: &mut GameHost, _cx: &mut Cx, _recv: Recv, _args: &[Value]) -> Ret {
    Ok(Value::Int(0))
}

/// `self isTalking()` (`PlayerCmd_IsTalking`, CoD2 0x80fd15a, CoD4
/// 0x80a96f8): a voice frame relayed within `g_voiceChatTalkingDuration`
/// (500 ms) of `level.time`, a negative age not (cod2-voice.md 3).
pub(super) fn is_talking(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let window = host.cvars.int("g_voiceChatTalkingDuration");
    let now = host.level_time_ms;
    let on = host
        .last_voice_time(slot)
        .is_some_and(|t| (0..window).contains(&(now - t)));
    Ok(Value::Int(i32::from(on)))
}

/// `self freezeControls(bool)` (CoD2 0x80fd204, CoD4 0x80a89c8): the flag
/// the level turns into its pmove's `PMF_FROZEN`, CoD2 on every cmd, CoD4
/// in the end frame.
pub(super) fn freeze_controls(host: &mut GameHost, _: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let on = args
        .first()
        .ok_or(ErrorKind::BadType("freezeControls takes a boolean"))?
        .as_bool()?;
    host.clients[slot].life.frozen = on;
    Ok(Value::Undefined)
}

fn play_sound(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let event = vcod_common::net::event_ids::EV_SOUND_ALIAS;
    super::sound::play_sound_temp(host, cx, recv, args, event)
}

/// `self playSoundAsMaster(alias)` (0x8111d9c): the same under event 180.
fn play_sound_as_master(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let event = crate::game::cod2_wire::EV_SOUND_ALIAS_AS_MASTER;
    super::sound::play_sound_temp(host, cx, recv, args, event)
}

/// `getWeaponModel(name)` (0x8111078): the file's `worldModel`, `""` for a weapon the level has
/// not. While the level starts it registers the weapon, as every lookup by name does.
fn get_weapon_model(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let name = super::args::string(cx, args.first(), "getWeaponModel takes a weapon name")?;
    let known = register_weapon(host, &name).and_then(|i| host.weapon_name(i));
    let file = known.and_then(|name| host.cod2().weapon_files.file(&name));
    let model = file.and_then(|f| f.keys.get("worldModel"));
    Ok(Value::String(
        cx.intern_exact(model.map_or("", |m| m.as_str())),
    ))
}

/// `mapExists(name)` (0x8116da2): nothing without a name.
fn map_exists(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    if args.is_empty() {
        return Ok(Value::Undefined);
    }
    let name = super::args::string(cx, args.first(), "mapExists takes a map name")?;
    Ok(Value::Int(i32::from(host.map_exists(&name))))
}

/// `self shellShock(name, duration)` (0x81162a2): 1.1's, then on a player
/// with health the `shellshock` anim event (0x81163c5).
fn shell_shock(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    super::client::shell_shock(host, cx, recv, args)?;
    let slot = client_receiver(host, recv)?.index();
    if host.clients[slot].vitals.health > 0 {
        host.client_sim_ops
            .push((slot, crate::game::host::SimOp::ShellshockAnim));
    }
    Ok(Value::Undefined)
}

/// vcod's cap: the held mask is two words and the ammo and clip arrays 64 slots (cod2-protocol.md
/// 5.3, 14.1), and each weapon adds at most one slot.
pub const COD2_MAX_WEAPONS: usize = 63;

/// `G_GetWeaponIndexForName` (0x8120dd0; cod2-protocol.md 15.3): the index is the order the level
/// first named each weapon, registered on first use, a name with no file as the default weapon.
/// Past level init it only looks up. `None` for `none` or an empty name.
pub fn register_weapon(host: &mut GameHost, name: &str) -> Option<usize> {
    if name.is_empty() || name.eq_ignore_ascii_case("none") {
        return None;
    }
    // Shared code reaches here under `WeaponNumbering::Registered`.
    let weapons = &host.as_cod2()?.weapons;
    if let Some(i) = weapons.iter().position(|w| w.eq_ignore_ascii_case(name)) {
        return Some(i + 1);
    }
    if !host.initializing {
        return None;
    }
    if weapons.len() >= COD2_MAX_WEAPONS {
        log::warn!("{name}: more than {COD2_MAX_WEAPONS} weapons registered, not registered");
        return None;
    }
    let fs = host.fs.clone()?;
    let file = host.cod2_mut().weapon_files.get(&fs, name, || {
        let text = [name, vcod_cod2::weapon::DEFAULT_WEAPON]
            .iter()
            .find_map(|file| fs.read(&format!("weapons/mp/{file}")))?;
        let keys = vcod_common::xmodel::parse_weapon(&vcod_common::text::latin1(&text));
        Some(crate::game::host::WeaponFile {
            def: vcod_common::weapon::WeaponDef::from_map(&keys),
            keys,
            cod2_def: Default::default(),
        })
    })?;
    let (mut def, keys) = (file.def.clone(), &file.keys);
    // 1.1's loader floors `clipSize` at 1; CoD2's binoculars keep their 0, so clip slot 0 stays
    // empty (cod2-protocol.md 15.6).
    if keys.get("clipSize").is_some_and(|v| v.trim() == "0") {
        def.clip_size = 0;
    }
    def.offhand_class = keys.get("offhandClass").map_or(0, |c| {
        vcod_cod2::weapon::OFFHAND_CLASSES
            .iter()
            .position(|n| n.eq_ignore_ascii_case(c.trim()))
            .unwrap_or(0) as i32
    });
    host.cod2_mut().weapons.push(name.to_string());
    // The table keeps every def in index order; a level names a few dozen.
    let mut defs: Vec<_> = host.weapons.defs().iter().skip(1).cloned().collect();
    defs.resize(host.cod2().weapons.len() - 1, None);
    defs.push(Some(def));
    host.weapons = std::rc::Rc::new(crate::weapons::WeaponTable::cod2(
        &host.cod2().weapons,
        defs,
    ));
    g_register_weapon(host, keys);
    Some(host.cod2().weapons.len())
}

/// Configstrings 7 and 8, the whole list once, as `G_InitGame`'s tail (0x8109096) and `G_RunFrame`
/// write them (0x8106ec0, 0x8106f7c). A restart that registers the same list writes nothing
/// (cod2-map-cycle.md 3).
pub fn write_weapon_configstrings(host: &mut GameHost) {
    if host.as_cod2().is_none_or(|c2| c2.weapons.is_empty()) {
        return;
    }
    host.configstrings.set(
        vcod_cod2::net::protocol::CS_WEAPONS,
        host.cod2().weapons.join(" "),
    );
    let weapons = host.cod2().weapons.len();
    let digits: String = (0..host.defs.num_items().div_ceil(4))
        .map(|d| {
            let nibble = (0..4)
                .filter(|b| d * 4 + b <= weapons || host.items.has(d * 4 + b))
                .fold(0u32, |n, b| n | 1 << b);
            char::from_digit(nibble, 16).unwrap_or('0')
        })
        .collect();
    host.configstrings.set(8, digits);
}

/// `G_RegisterWeapon` (0x8107216), in its call order. Item 0's bit reads set on both live captures;
/// what sets it is not traced (cod2-protocol.md 15.3).
fn g_register_weapon(host: &mut GameHost, keys: &vcod_common::xmodel::WeaponKeys) {
    use crate::configstrings::CsRange;
    let layout = &vcod_cod2::net::PROTOCOL_118.cs;
    for key in ["useHintString", "dropHintString"] {
        if let Some(hint) = keys.get(key).filter(|h| !h.is_empty()) {
            crate::configstrings::hint_string_alloc(&mut host.configstrings, layout, hint);
        }
    }
    for key in ["worldModel", "projectileModel"] {
        if let Some(model) = keys.get(key).filter(|m| !m.is_empty()) {
            let _ = host
                .allocators
                .index(&mut host.configstrings, CsRange::Model, model);
        }
    }
}

/// `precacheItem(name)` (`Scr_PrecacheItem` 0x8114918): `G_FindItem` (0x80df226) tries the health
/// items ahead of the weapons.
fn precache_item(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    before_any_wait(host, "precacheItem")?;
    let name = string_or_localized(cx, args.first(), "precacheItem takes an item name")?;
    if crate::items::is_item(&host.defs, &name) {
        host.register_item(&name)?;
    } else if register_weapon(host, &name).is_none() {
        return Err(ErrorKind::Custom(format!("unknown item '{name}'")));
    }
    Ok(Value::Undefined)
}

/// `precacheTurret(weapon)` (0x811141a, 1.5b 0x5cacc, UO 0x67b4b, CoD4 0x80bcd46).
pub(super) fn precache_turret(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Recv,
    args: &[Value],
) -> Ret {
    before_any_wait(host, "precacheTurret")?;
    let name = string_or_localized(cx, args.first(), "precacheTurret takes a weapon name")?;
    if host.as_cod4().is_some() {
        super::cod4::weapon_index(host, &name)?;
    } else if host.weapon_index(&name).is_some_and(|i| i != 0) {
        host.register_item(&name)?;
    }
    Ok(Value::Undefined)
}

/// `G_SpawnTurret`'s tests of its weapon (0x810c6b2, CoD4 0x80b6e9a). Retail's unknown one ends
/// the server, here the script's thread.
fn turret_weapon(host: &mut GameHost, name: &str) -> Result<String, ErrorKind> {
    let turret = match host.ext {
        HostExt::Cod1 => Some(true),
        HostExt::Cod2(_) => {
            let i = host.weapon_index(name);
            i.map(|i| host.weapons.class(i) == "turret")
        }
        HostExt::Cod4(_) => {
            let i = super::cod4::weapon_index(host, name)?;
            let class = |i| host.cod4().table.get(i).map_or(0, |d| d.weap_class);
            i.map(|i| class(i) == crate::game::cod4::weapons::WEAPCLASS_TURRET)
        }
    };
    match turret {
        Some(true) => Ok(name.to_ascii_lowercase()),
        Some(false) => Err(ErrorKind::Custom(format!(
            "G_SpawnTurret: weapon '{name}' isn't a turret. This usually indicates that the weapon \
             failed to load."
        ))),
        None => Err(ErrorKind::Custom(format!(
            "bad weaponinfo '{name}' specified for turret"
        ))),
    }
}

/// `spawnTurret(classname, origin, weapon)` (0x811138c, 1.5b 0x5ca21, UO 0x67aa0, CoD4
/// 0x80c0f52): `G_SpawnTurret` with no spawn keys. The model comes from a later `setModel`.
pub(super) fn spawn_turret(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let classname = string_or_localized(cx, args.first(), "spawnTurret takes a classname")?;
    let origin = vector(args.get(1), "spawnTurret takes an origin")?.to_array();
    let weapon = string_or_localized(cx, args.get(2), "spawnTurret takes a weapon name")?;
    let weapon = turret_weapon(host, &weapon)?;
    use vcod_gsc::Host;
    let id = host.ents.spawn(cx)?;
    for (f, v) in [
        ("classname", Value::String(cx.intern_exact(&classname))),
        ("origin", Value::Vector(origin)),
    ] {
        let a = cx.intern_folded(f);
        host.set_field(cx, id, a, v)?;
    }
    crate::game::spawn::spawn_turret(host, cx, id, &weapon, &Default::default())?;
    Ok(Value::Entity(id))
}

/// `(start, end, hitCharacters, ignoreEnt)`.
fn trace_args(cx: &Cx, args: &[Value]) -> Result<(Vec3, Vec3, bool, Option<EntId>), ErrorKind> {
    const USAGE: &str = "a bullet trace takes a start, an end, hitCharacters and ignoreEnt";
    let start = vector(args.first(), USAGE)?.to_array();
    let end = vector(args.get(1), USAGE)?.to_array();
    let characters = int(cx, args.get(2), USAGE)? != 0;
    let ignore = match args.get(3) {
        Some(Value::Entity(id)) => Some(*id),
        _ => None,
    };
    Ok((start.into(), end.into(), characters, ignore))
}

/// `bulletTrace(start, end, hitCharacters, ignoreEnt)` (`Scr_BulletTrace` 0x8113818) under the
/// mask 0x2802831, 0x802831 without characters.
fn bullet_trace(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let (start, end, characters, ignore) = trace_args(cx, args)?;
    let mut hit = super::combat::bullet_hit(host, cx, start, end, false, ignore).0;
    if characters {
        let limit = hit.map_or(1.0, |h| h.0);
        hit = player_hit(host, start, end, ignore, limit).or(hit);
    }
    let (fraction, normal, entity, surface) = match hit {
        Some((fraction, normal, entity, flags)) => {
            let material = (flags & clipmap::SURF_MATERIAL_MASK) >> 20;
            let name = clipmap::SURFACE_NAMES.get(material as usize);
            (fraction, normal, entity, *name.unwrap_or(&"default"))
        }
        None => (1.0, x87::vec3_normalize_stored(end - start).0, None, "none"),
    };
    let position = x87::lerp_stored(start, end, fraction);
    Ok(super::combat::trace_result(
        cx, fraction, position, entity, normal, surface,
    ))
}

/// The player a script's trace meets before `limit`: his box's capsule, not his bones, and no
/// surface (cod2-combat.md 9.7). One in noclip or ufo, or killed this frame, has no contents.
fn player_hit(
    host: &GameHost,
    start: Vec3,
    end: Vec3,
    ignore: Option<EntId>,
    mut limit: f32,
) -> Option<(f32, Vec3, Option<EntId>, u32)> {
    let mut hit = None;
    for (slot, c) in host.cod2().clients.iter().enumerate() {
        let Some(b) = c.body.filter(|_| !c.noclip && !c.ufo) else {
            continue;
        };
        let entity = slot as u32;
        if ignore.is_some_and(|i| i.0 == entity) || host.clients[slot].vitals.dead {
            continue;
        }
        let body = vcod_common::movetrace::Body {
            entity,
            origin: b.origin,
            mins: b.mins,
            maxs: b.maxs,
            contents: clipmap::CONTENTS_BODY,
        };
        let t = vcod_common::movetrace::body_trace(start, end, Vec3::ZERO, Vec3::ZERO, &body);
        if t.fraction < limit {
            limit = t.fraction;
            hit = Some((t.fraction, t.normal, host.ents.handle(entity), 0));
        }
    }
    hit
}

/// `bulletTracePassed(start, end, hitCharacters, ignoreEnt)` (`Scr_BulletTracePassed` 0x8113a4a)
/// under [`bullet_trace`]'s mask.
pub(crate) fn bullet_trace_passed(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Recv,
    args: &[Value],
) -> Ret {
    let (start, end, characters, ignore) = trace_args(cx, args)?;
    let mask = vcod_common::contents::cod2::MASK_SHOT & !clipmap::CONTENTS_BODY;
    let passed = crate::game::cod2_blast::trace_passed(host, cx, start, end, mask, ignore)
        && !(characters && player_hit(host, start, end, ignore, 1.0).is_some());
    Ok(Value::Int(i32::from(passed)))
}

/// Whether the world and the brush entities leave the line open, as `SV_SightTrace` (0x809de38)
/// and `SV_TracePassed` (0x809dbbe) ask them, with no 1/8 kept off a brush (cod2-combat.md 9.3).
pub(crate) fn sight_clear(host: &GameHost, start: Vec3, end: Vec3, mask: u32) -> bool {
    let clip = host.cod2().clip.as_ref();
    clip.is_none_or(|c| c.sees(start, end, mask))
        && (host.world.as_ref()).is_none_or(|w| w.collision.entity_sight_clear(start, end, mask))
}

/// `sightTracePassed(start, end, hitCharacters, ignoreEnt)` (`Scr_SightTracePassed` 0x8113b0c):
/// `G_SightTrace`. vcod's server holds no smoke for its `SV_FX_GetVisibility`.
fn sight_trace_passed(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    const MASK: u32 = vcod_common::contents::MASK_SIGHT & !clipmap::CONTENTS_BODY;
    let (start, end, characters, ignore) = trace_args(cx, args)?;
    let sees = sight_clear(host, start, end, MASK)
        && !(characters && player_hit(host, start, end, ignore, 1.0).is_some());
    Ok(Value::Int(i32::from(sees)))
}

/// `physicsTrace(start, end)` (`Scr_PhysicsTrace` 0x8113c0e): where a point stops on the world or a
/// brush entity.
fn physics_trace(host: &mut GameHost, _: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    const USAGE: &str = "physicsTrace takes a start and an end";
    let (start, end) = (vector(args.first(), USAGE)?, vector(args.get(1), USAGE)?);
    let fraction = host.world.as_ref().map_or(1.0, |w| {
        let t = w.collision.point_trace(start, end, 0x82_0011, false);
        t.fraction
    });
    let at = x87::lerp_stored(start, end, fraction);
    Ok(Value::Vector(at.to_array()))
}

/// `self closeInGameMenu()` (`PlayerCmd_CloseInGameMenu` 0x80fbed2): the reliable `K`.
fn close_in_game_menu(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?;
    host.client_commands.push(slot, "K".to_string());
    Ok(Value::Undefined)
}

/// `self getAmmoCount(weapon)` (`GScr_GetAmmoCount` 0x8111104): the reserve plus the clip, 0 for a
/// name no weapon file backs.
fn get_ammo_count(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let name = string_or_localized(cx, args.first(), "getAmmoCount takes a weapon name")?;
    let Some(index) = host.weapon_index(&name) else {
        return Ok(Value::Int(0));
    };
    let Some(def) = host.weapons.get(index) else {
        return Ok(Value::Int(0));
    };
    let a = &host.clients[slot].ammo;
    Ok(Value::Int(
        i32::from(a.ammo[def.ammo_index]) + i32::from(a.clip[def.clip_index]),
    ))
}

/// `self getCurrentOffhand()` (`PlayerCmd_getCurrentOffhand` 0x80fa030): `"none"` for a client not
/// playing.
fn get_current_offhand(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let offhand = host.cod2().clients[slot].offhand as usize;
    let name = if host.playing(cx, slot) && offhand > 0 {
        host.weapon_name(offhand)
    } else {
        None
    };
    let name = name.unwrap_or_else(|| "none".to_string());
    Ok(Value::String(cx.intern_exact(&name)))
}

/// `self getCurrentWeapon()`: 1.1's, over CoD2's weapon list.
fn get_current_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let index = host.clients[slot].weapons.current as usize;
    let name = host
        .weapon_name(index)
        .unwrap_or_else(|| "none".to_string());
    Ok(Value::String(cx.intern_exact(&name)))
}

/// `self getPlayerAngles()` (`PlayerCmd_getAngles` 0x80fa9ec): `ps.viewangles`.
fn get_player_angles(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    Ok(Value::Vector(host.cod2().clients[slot].view_angles))
}

/// `radiusDamage(origin, range, maxDamage, minDamage)` (`GScr_RadiusDamage` 0x8114cbe, Mac
/// 0x19947a). Extra arguments are ignored, as on retail.
fn radius_damage(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    const USAGE: &str = "radiusDamage takes an origin, a range, a max damage and a min damage";
    let blast = crate::game::cod2_blast::ScriptBlast2 {
        at: vector(args.first(), USAGE)?,
        radius: float(cx, args.get(1), USAGE)?,
        inner: float(cx, args.get(2), USAGE)?,
        outer: float(cx, args.get(3), USAGE)?,
    };
    crate::game::cod2_blast::radius_damage(host, cx, blast);
    Ok(Value::Undefined)
}

/// `self setStableMissile(on)` (`Scr_SetStableMissile` 0x811225a): `ent->flags` 0x20000, which
/// `fire_rocket` copies onto the rocket to keep it from wobbling (cod2-combat.md 2.6).
fn set_stable_missile(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)
        .map_err(|_| ErrorKind::Custom("Type should be a player".into()))?
        .index();
    let on = int(cx, args.first(), "setStableMissile takes a number")?;
    let flags = &mut host.cod2_mut().clients[slot].flags;
    if on != 0 {
        *flags |= crate::game::cod2_cmds::FL_STABLE_MISSILE;
    } else {
        *flags &= !crate::game::cod2_cmds::FL_STABLE_MISSILE;
    }
    Ok(Value::Undefined)
}

/// `int(x)` (`GScr_CastInt` 0x811400a; cod2-gsc-diff.md 7): a float truncates, one out of range or
/// NaN gives `i32::MIN`, the integer indefinite. CoD4's `cvttss2si` gives the same.
pub(super) fn cast_int(_host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    match args.first() {
        Some(Value::Int(n)) => Ok(Value::Int(*n)),
        Some(Value::Float(f)) if (-2_147_483_648.0..2_147_483_648.0).contains(f) => {
            Ok(Value::Int(*f as i32))
        }
        Some(Value::Float(_)) => Ok(Value::Int(i32::MIN)),
        Some(Value::String(s)) => Ok(Value::Int(super::cvar::atoi(cx.resolve(*s)))),
        Some(v) => Err(ErrorKind::Custom(format!(
            "cannot cast {} to int",
            type_name(v)
        ))),
        None => Err(ErrorKind::BadType("int takes one argument")),
    }
}

/// `self setNormalHealth(fraction)` (`ScrCmd_SetNormalHealth` 0x8111fd2): a player's health rounds
/// and he is sent `I "0"`, any other entity's truncates. A result below 1 changes nothing.
fn set_normal_health(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    use vcod_gsc::Host;
    let id = super::entity::entity_receiver(recv)?;
    let f = float(cx, args.first(), "setNormalHealth takes a number")?.min(1.0);
    let health = if let Some(to) = ClientSlot::of_entity(&host.ents, id) {
        let max = host.clients[to.index()].vitals.max_health;
        host.client_commands.push(to, "I \"0\"".to_string());
        (0.5 + max as f32 * f).floor() as i32
    } else {
        let field = cx.intern_folded("maxhealth");
        match host.get_field(cx, id, field) {
            Value::Int(m) if m != 0 => (m as f32 * f) as i32,
            _ => f as i32,
        }
    };
    if health < 1 {
        log::warn!("ERROR: Cannot setnormalhealth to 0 or below.");
        return Ok(Value::Undefined);
    }
    let field = cx.intern_folded("health");
    host.set_field(cx, id, field, Value::Int(health))?;
    Ok(Value::Undefined)
}

/// `setTeamScore(team, n)` (`GScr_SetTeamScore` 0x8115dda): sent to every client as `H <n>`
/// (allies) or `G <n>` (axis), where 1.1 wrote configstrings 5 and 6.
fn set_team_score(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let team = super::args::string(cx, args.first(), "setTeamScore takes a team")?;
    let (i, letter) = match &*team {
        "axis" => (0, 'G'),
        "allies" => (1, 'H'),
        _ => {
            return Err(ErrorKind::Custom(format!(
                "Illegal team string '{team}'. Must be allies, or axis."
            )));
        }
    };
    let n = int(cx, args.get(1), "setTeamScore takes a number")?;
    host.team_scores[i] = n;
    // `SV_GameSendServerCommand(-1, ..)`: the engine's clients, also those a restarted level has
    // not yet connected (cod2-map-cycle.md 2).
    host.client_commands.push(
        crate::game::commands::Recipient::All,
        format!("{letter} {n}"),
    );
    host.ranks_dirty = true;
    Ok(Value::Undefined)
}

/// `hudelem setWaypoint(bool)` (`HECmd_SetWaypoint` 0x81044c0; cod2-hud.md 19): the argument as a
/// float in `value`.
fn set_waypoint(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = super::hud::hud_receiver(host, recv)?;
    let on = int(cx, args.first(), "setWaypoint takes a boolean")?;
    super::hud::with_hud(host, id, |h| {
        h.elem_type = HE_TYPE_WAYPOINT;
        h.value = on as f32;
    })?;
    Ok(Value::Undefined)
}

pub const HE_TYPE_WAYPOINT: i32 = 13;

/// `self setWeaponClipAmmo(weapon, n)` (`PlayerCmd_SetWeaponClipAmmo` 0x80fc91e): clamped to
/// `0..=clipSize`; an unknown name does nothing.
fn set_weapon_clip_ammo(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let name = string_or_localized(cx, args.first(), "setWeaponClipAmmo takes a weapon name")?;
    let rounds = int(cx, args.get(1), "setWeaponClipAmmo takes a round count")?;
    let Some(index) = host.weapon_index(&name) else {
        return Ok(Value::Undefined);
    };
    let Some(def) = host.weapons.get(index) else {
        return Ok(Value::Undefined);
    };
    let rounds = rounds.clamp(0, def.clip_size.min(i16::MAX as u32) as i32) as i16;
    let clip_index = def.clip_index;
    host.weapon_op(slot, WeaponOp::SetClip(clip_index, rounds));
    Ok(Value::Undefined)
}

/// `self switchToOffhand(weapon)` (`PlayerCmd_switchToOffhand` 0x80fa2ac): for a held weapon the
/// reliable `C <index>` and true, else false. An unknown name is an error.
fn switch_to_offhand(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let name = string_or_localized(cx, args.first(), "switchToOffhand takes a weapon name")?;
    let Some(index) = host.weapon_index(&name) else {
        return Err(ErrorKind::Custom(format!("unknown weapon '{name}'")));
    };
    if !host.clients[slot].weapons.holds(index) {
        return Ok(Value::Int(0));
    }
    host.client_commands.push(to, format!("C {index}"));
    Ok(Value::Int(1))
}

/// `self updateScores()` (`GScr_UpdateScores` 0x81169a2): to this client alone, `H` allies then `G`
/// axis.
pub(super) fn update_scores(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = super::client::client_receiver(host, recv)?;
    let [axis, allies] = host.team_scores;
    host.client_commands.push(slot, format!("H {allies}"));
    host.client_commands.push(slot, format!("G {axis}"));
    Ok(Value::Undefined)
}

/// The type name a cast error spells, 1.1's names; CoD2's table is not read.
fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Undefined => "undefined",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::String(_) => "string",
        Value::Localized(_) => "localized string",
        Value::Vector(_) => "vector",
        Value::Entity(_) | Value::Struct(_) | Value::Array(_) => "object",
        Value::Function(_) => "function",
        _ => "value",
    }
}

/// `self giveWeapon(weapon)` (`PlayerCmd_giveWeapon` 0x80f9b8c, `G_GivePlayerWeapon` 0x8120b26):
/// 1.1's give, into the first empty of CoD2's two slots. Not done: the script error with both slots
/// full; the weapon is given with no slot.
fn give_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let name = string_or_localized(cx, args.first(), "giveWeapon takes a weapon name")?;
    let had = host
        .weapon_index(&name)
        .is_some_and(|i| host.clients[slot].weapons.holds(i));
    let before = host.clients[slot].weapons;
    let rounds = host.clients[slot].ammo;
    super::client::give_weapon(host, cx, recv, args)?;
    let Some(index) = host.weapon_index(&name) else {
        return Ok(Value::Undefined);
    };
    let weapons = host.weapons.clone();
    let offhand = weapons.offhand_class(index) != 0;
    let w = &mut host.clients[slot].weapons;
    w.slots = before.slots;
    if !had
        && !offhand
        && matches!(weapons.slot(index), 1 | 2)
        && let Some(s) = crate::game::pickup::empty_slot_for(&before, 1)
    {
        w.slots[s] = index as u8;
    }
    if !had && offhand {
        give_offhand(host, slot, index);
    }
    if let Some(def) = weapons.get(index) {
        let (a, c) = (def.ammo_index, def.clip_index);
        let (mut ammo, mut clip) = (i32::from(rounds.ammo[a]), i32::from(rounds.clip[c]));
        let count = def.start_ammo as i32 - ammo;
        if count > 0 {
            ammo += count;
            if !had || def.clip_only {
                let moved = (def.clip_size as i32 - clip).min(ammo);
                ammo -= moved;
                clip += moved;
            }
            ammo = if def.clip_only {
                0
            } else {
                ammo.min(def.max_ammo as i32)
            };
            clip = clip.min(def.clip_size as i32);
        }
        // Over the 1.1 give's full clip and `startAmmo`.
        host.weapon_op(slot, WeaponOp::SetClip(c, clip as i16));
        if !def.clip_only {
            host.weapon_op(slot, WeaponOp::SetAmmo(a, ammo as i16));
        }
    }
    // A weapon the player lacked: `I "1"` after the give (0x80f9b8c,
    // cod2-protocol.md 15.5).
    if !had && host.clients[slot].weapons.holds(index) {
        host.client_commands.push(to, "I \"1\"".to_string());
    }
    Ok(Value::Undefined)
}

/// `G_GivePlayerWeapon`'s offhand arm (0x8120e44, Mac 0x1c930a): an offhand still holding rounds
/// stays; an empty one gives way to [`first_available_offhand`] of its class, else to `index`. A
/// change is sent as `C <index>`.
pub(crate) fn give_offhand(host: &mut GameHost, slot: usize, index: usize) {
    let current = usize::from(host.cod2().clients[slot].offhand);
    let next = if current == 0 {
        index
    } else if weapon_ammo(host, slot, current) > 0 {
        return;
    } else {
        let class = host.weapons.offhand_class(current);
        first_available_offhand(host, slot, class).unwrap_or(index)
    };
    host.cod2_mut().clients[slot].offhand = next as u8;
    host.command_to(slot, format!("C {next}"));
}

/// `BG_WeaponAmmo` (Mac 0x7a8f4): the weapon's reserve and clip together.
fn weapon_ammo(host: &GameHost, slot: usize, weapon: usize) -> i32 {
    let (Some(def), Some(a)) = (
        host.weapons.get(weapon),
        host.clients.get(slot).map(|c| &c.ammo),
    ) else {
        return 0;
    };
    i32::from(a.ammo[def.ammo_index]) + i32::from(a.clip[def.clip_index])
}

/// `BG_GetFirstAvailableOffhand` (Mac 0x7b9f4): the lowest held weapon of `class` with rounds.
fn first_available_offhand(host: &GameHost, slot: usize, class: i32) -> Option<usize> {
    (1..host.weapons.defs().len()).find(|&i| {
        host.weapons.offhand_class(i) == class
            && host.clients[slot].weapons.holds(i)
            && weapon_ammo(host, slot, i) != 0
    })
}

pub(crate) fn g_knockback(host: &GameHost) -> f32 {
    match host.cvars.get("g_knockback") {
        "" => 1000.0,
        v => super::cvar::atof(v),
    }
}

/// `self finishPlayerDamage(.., vPoint, vDir, sHitLoc, psOffsetTime)`
/// (`PlayerCmd_finishPlayerDamage` 0x80fb170, Mac 0x1c2e32): 1.1's with a tenth argument. The
/// playerstate's half goes out as a `SimOp` for `Cod2Level`.
fn finish_player_damage(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    use crate::game::host::SimOp;
    use crate::game::temp_entity::{Scope, TempEntity};
    let slot = client_receiver(host, recv)?.index();
    if args.len() < 9 {
        return Err(ErrorKind::BadType("finishPlayerDamage takes ten arguments"));
    }
    let (inflictor, attacker, mod_, weapon, hitloc) =
        (&args[0], &args[1], &args[4], &args[5], &args[8]);
    let damage = int(cx, args.get(2), "expected a number")?;
    let dflags = int(cx, args.get(3), "expected a number")?;
    let time_offset = args
        .get(9)
        .map(|v| int(cx, Some(v), "expected a number"))
        .transpose()?
        .unwrap_or(0);
    if damage < 1 {
        return Ok(Value::Undefined);
    }
    let point = match &args[6] {
        Value::Vector(p) => *p,
        _ => [0.0; 3],
    };
    let dir: [f32; 3] = match &args[7] {
        // `Vec3NormalizeTo` (lnxded 0x80fb170's call), its stores and all.
        Value::Vector(d) => vcod_cod2::pmove::vec3_normalize_to(glam::Vec3::from(*d)).into(),
        _ => [0.0; 3],
    };
    let attacker_slot = match attacker {
        Value::Entity(a) => ClientSlot::of_entity(&host.ents, *a).map(ClientSlot::index),
        _ => None,
    };
    let world = host.ents.world(cx);
    let attacker_ent = match attacker {
        Value::Entity(a) => *a,
        _ => world,
    };
    let knockback = dflags & crate::game::cod2_combat::DFLAG_NO_KNOCKBACK == 0;
    let g = g_knockback(host);
    if let Some(b) = host.cod2_mut().clients[slot].body.as_mut()
        && knockback
    {
        vcod_cod2::pmove::push(&mut b.velocity, b.flags, damage, dir.into(), g);
    }
    // A god (`ent->flags` 1) is knocked back and nothing more.
    let flags = host.cod2().clients[slot].flags;
    if flags & crate::game::cod2_cmds::FL_GODMODE != 0 {
        host.client_sim_ops.push((
            slot,
            SimOp::Damaged {
                damage,
                point,
                dir,
                knockback,
                attacker: attacker_slot,
                dead_yaw: 0,
                fatal: false,
            },
        ));
        return Ok(Value::Undefined);
    }
    // A bullet weapon's two flesh impacts.
    let rifle = match weapon {
        Value::String(w) => host
            .weapon_index(cx.resolve(*w))
            .and_then(|i| host.weapons.get(i))
            .filter(|d| d.weapon_type == "bullet")
            .map(|d| d.sounds.rifle_bullet),
        _ => None,
    };
    if let Some(rifle) = rifle {
        let byte = vcod_common::net::events::dir_to_byte(dir);
        let large = i32::from(rifle);
        // In 1.1's numbering, which the snapshot maps to CoD2's 182/183
        // and 185/186 (`cod2_wire::event_to_cod2`).
        use vcod_common::net::event_ids as v1;
        for (event, scope, client_num, scale) in [
            (
                v1::EV_BULLET_HIT_SMALL + large,
                Scope::AllBut(slot),
                0,
                byte,
            ),
            (
                v1::EV_BULLET_HIT_CLIENT_SMALL + large,
                Scope::Only(slot),
                slot as i32,
                0,
            ),
        ] {
            host.add_temp_entity(
                cx,
                TempEntity {
                    event,
                    parm: if scale != 0 { byte } else { 0 },
                    surf_type: 7,
                    other: attacker_ent.0,
                    attacker: 0,
                    weapon: 0,
                    client_num,
                    scale,
                    origin: point,
                    scope,
                    quake: None,
                    origin2: None,
                },
            );
        }
    }
    let v = &mut host.clients[slot].vitals;
    // A demigod keeps one point.
    let damage = if flags & crate::game::cod2_cmds::FL_DEMI_GODMODE != 0 && v.health <= damage {
        v.health - 1
    } else {
        damage
    };
    let fatal = !v.dead && v.health - damage <= 0;
    v.health = (v.health - damage).max(-999);
    if let Some(r) = recv {
        let event = cx.intern_exact("damage");
        cx.notify(
            r,
            event,
            vec![Value::Int(damage), Value::Entity(attacker_ent)],
        );
    }
    host.client_sim_ops.push((
        slot,
        SimOp::Damaged {
            damage,
            point,
            dir,
            knockback,
            attacker: attacker_slot,
            dead_yaw: dead_yaw(host, slot, attacker_slot),
            fatal,
        },
    ));
    if !fatal {
        return Ok(Value::Undefined);
    }
    host.die(slot);
    let duration = draw_death_anim(host, slot);
    host.cod2_mut().callback = crate::game::host::Cod2CallbackArgs {
        time_offset,
        death_anim_duration: duration,
    };
    // An entity inflictor reads as the attacker argument and no entity as
    // the world, as 1.1's (`Scr_GetEntity(1)`, Mac 0x1c2e32).
    let attacker_v = Value::Entity(attacker_ent);
    let inflictor_v = match inflictor {
        Value::Entity(_) => attacker_v,
        _ => Value::Entity(world),
    };
    if let Some(r) = recv {
        let death = cx.intern_exact("death");
        cx.notify(r, death, vec![attacker_v]);
    }
    // `player_die` (lnxded 0x810175a): a weapon killed by an attacker on a
    // turret reads as the turret's weapon (cod2-turrets.md 11).
    let held = match weapon {
        Value::String(w) => host.weapon_index(cx.resolve(*w)).is_some_and(|i| i != 0),
        _ => false,
    };
    let gun_weapon = attacker_slot
        .filter(|_| held)
        .and_then(|a| host.turrets.values().find(|r| r.owner == Some(a)))
        .map(|r| r.weapon.clone());
    let weapon = match gun_weapon {
        Some(name) => Value::String(cx.intern_exact(&name)),
        None => *weapon,
    };
    let killed = cx.func_ref(
        crate::game::script::CALLBACK_SETUP,
        "CodeCallback_PlayerKilled",
    );
    cx.spawn_then(
        killed,
        recv,
        host.callback_args(
            "CodeCallback_PlayerKilled",
            vec![
                inflictor_v,
                attacker_v,
                Value::Int(damage),
                *mod_,
                weapon,
                Value::Vector(dir),
                *hitloc,
            ],
        ),
        slot as u32,
    );
    host.cod2_mut().callback = Default::default();
    Ok(Value::Undefined)
}

/// CoD2's half of a `suicide` (0x80fbbb4) and of the console's `kill`: god and demigod go first. A
/// hit whose damage callback ran the `suicide` keeps its own two extra arguments.
pub(super) fn suicide_args(host: &mut GameHost, slot: usize, args: Vec<Value>) -> Vec<Value> {
    use crate::game::cod2_cmds::{FL_DEMI_GODMODE, FL_GODMODE};
    host.cod2_mut().clients[slot].flags &= !(FL_GODMODE | FL_DEMI_GODMODE);
    let ours = crate::game::host::Cod2CallbackArgs {
        time_offset: 0,
        death_anim_duration: draw_death_anim(host, slot),
    };
    let hit = std::mem::replace(&mut host.cod2_mut().callback, ours);
    let args = host.callback_args("CodeCallback_PlayerKilled", args);
    host.cod2_mut().callback = hit;
    args
}

/// `player_die`'s `BG_AnimScriptEvent(ps, ANIM_ET_DEATH, 0, 1)` (0x80d96ee): `rand() % count` off
/// the game's `rand()`; a clause with no anims draws nothing. Returns the `deathAnimDuration`.
fn draw_death_anim(host: &mut GameHost, slot: usize) -> i32 {
    let choices = death_choices(host, slot);
    let (anim, duration) = if choices.is_empty() {
        (0, 0)
    } else {
        let drawn = choices[host.cod2().rand.rand() as usize % choices.len()];
        host.cod2_mut()
            .death_pins
            .get_mut(slot)
            .and_then(|q| q.pop_front())
            .and_then(|pin| choices.iter().find(|a| a.0 == pin))
            .copied()
            .unwrap_or(drawn)
    };
    host.cod2_mut().clients[slot].death_anim = anim;
    duration
}

/// The anims the `death` event could pick for `slot`, each as wire index and duration.
pub(crate) fn death_choices(host: &GameHost, slot: usize) -> Vec<(i32, i32)> {
    let c2 = host.cod2();
    match (&c2.clients[slot].anim_conditions, &c2.anims) {
        (Some(has), Some(table)) => vcod_cod2::pmove::anim::event_choices(has, table, "death"),
        _ => Vec::new(),
    }
}

/// `player_die`'s `stats[1]` (Mac 0x1c4a7c): the yaw from the victim to
/// its attacker, the victim's own view yaw when it killed itself or no
/// client did. The inflictor's place is not read apart from the attacker's.
fn dead_yaw(host: &GameHost, slot: usize, attacker: Option<usize>) -> i32 {
    let own = host.cod2().clients[slot].view_angles[1] as i32;
    let Some(a) = attacker.filter(|&a| a != slot) else {
        return own;
    };
    let origin = |s: usize| -> Option<[f32; 3]> {
        let p = vcod_cod2::net::PROTOCOL_118.as_cod1_shim();
        let e = host.clients.get(s).map(|c| &c.entity_state)?.as_ref()?;
        Some([0, 1, 2].map(|k| f32::from_bits(e.get(p, EsField::POS_TR_BASE[k]) as u32)))
    };
    let (Some(to), Some(from)) = (origin(a), origin(slot)) else {
        return own;
    };
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    vcod_cod2::pmove::aim::vectoangles(d)[1] as i32
}

/// `self cloneplayer(deathAnimDuration)` (`PlayerCmd_ClonePlayer`, Mac 0x1c3574): a corpse in the
/// body queue, falling at the player's velocity ([`crate::game::cod2_corpse`]).
fn clone_player(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(state) = host.clients[slot].entity_state.clone() else {
        return Ok(Value::Undefined);
    };
    let p = vcod_cod2::net::PROTOCOL_118.as_cod1_shim();
    let mut e = vcod_common::net::msg::EntityState::null(p);
    let get = |f: EsField| state.get(p, f);
    let mut set = |f: EsField, v: i32| e.set(p, f, v);
    set(EsField::EType, vcod_common::net::flags::ET_CORPSE);
    set(EsField::ClientNum, slot as i32);
    set(EsField::EFlags, (get(EsField::EFlags) & !0x2) | 0xa_0000);
    // A callback thread can run before the playerstate takes the death event, so the clone gets its
    // anims here: the death anim on the legs, none on the torso, each toggled.
    let toggle = vcod_cod2::pmove::anim::ANIM_TOGGLEBIT;
    let flip = |w: i32| (w & toggle) ^ toggle;
    let death = host.cod2().clients[slot].death_anim;
    if death != 0 && get(EsField::LegsAnim) & !toggle != death {
        set(EsField::LegsAnim, death | flip(get(EsField::LegsAnim)));
        set(EsField::TorsoAnim, flip(get(EsField::TorsoAnim)));
    } else {
        set(EsField::LegsAnim, get(EsField::LegsAnim));
        set(EsField::TorsoAnim, get(EsField::TorsoAnim));
    }
    // `G_SetAngle(clone, player r.currentAngles)`: the last think's view yaw, not the body's `apos`
    // (cod2-protocol.md 15.7).
    let yaw = host.cod2().clients[slot].view_angles[1];
    for axis in 0..3 {
        set(EsField::POS_TR_BASE[axis], get(EsField::POS_TR_BASE[axis]));
        let a = if axis == 1 { yaw } else { 0.0 };
        set(EsField::APOS_TR_BASE[axis], a.to_bits() as i32);
    }
    let now = host.level_time_ms;
    // The think at `deathAnimDuration` takes the fresh-corpse bit out (cod2-player-anims.md 10).
    let duration = match args.first() {
        Some(Value::Int(d)) => *d,
        Some(Value::Float(d)) => *d as i32,
        _ => 0,
    };
    let number = host.bodies.push_raw(e, now, p, Some((0x8_0000, duration)));
    // `G_SetOrigin` from `ps.origin`, not a shot's rewound `r.currentOrigin`.
    // `player_die` lowers `r.maxs` to 30 only after the callback; `host.die` already has.
    let (origin, maxs, velocity) = match host.cod2().clients[slot].body {
        Some(b) => (b.ps_origin, b.maxs, b.velocity),
        // Dead before the call: stock `tdm`'s callback waits out the frame ahead of it. The entity
        // state's origin is truncated.
        None => (
            host.vec_field(cx, entity_receiver(recv)?, "origin"),
            host.client_box(slot).1.into(),
            crate::game::corpse::field_vec(&state, p, EsField::POS_TR_DELTA),
        ),
    };
    let max_velocity = match host.cvars.get("g_clonePlayerMaxVelocity") {
        "" => crate::game::cod2_corpse::MAX_VELOCITY,
        v => super::cvar::atof(v),
    };
    if let Some(body) = host.bodies.body_mut(number) {
        crate::game::cod2_corpse::launch(body, origin, velocity, now, max_velocity, maxs, p);
    }
    Ok(Value::Entity(host.ents.spawn_body(cx, number)))
}

/// `obituary(victim, attacker, sWeapon, sMeansOfDeath)` (`GScr_Obituary`, Mac 0x1980cc): the parm
/// is the weapon's index, or `0x80 |` the means of death for melee, a headshot, a crush, a fall or
/// a suicide.
fn obituary(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let (
        Some(Value::Entity(victim)),
        Some(attacker),
        Some(Value::String(weapon)),
        Some(Value::String(means)),
    ) = (args.first(), args.get(1), args.get(2), args.get(3))
    else {
        return Err(ErrorKind::BadType(
            "obituary takes a victim, an attacker, a weapon name and a means of death",
        ));
    };
    let attacker = match attacker {
        Value::Entity(a) => a.0 as i32,
        _ => 1022,
    };
    let means = host.defs.mod_index(cx.resolve(*means)).unwrap_or(0);
    let parm = if host.defs.mod_flagged.contains(&means) {
        0x80 | means
    } else {
        let name = cx.resolve(*weapon).to_string();
        host.weapon_index(&name).map_or(0, |i| i as i32)
    };
    host.add_temp_entity(
        cx,
        crate::game::temp_entity::TempEntity {
            // 1.1's number; the snapshot sends CoD2's 198.
            event: vcod_common::net::event_ids::EV_OBITUARY,
            parm,
            surf_type: 0,
            other: victim.0,
            attacker,
            weapon: 0,
            client_num: 0,
            scale: 0,
            origin: [0.0; 3],
            scope: crate::game::temp_entity::Scope::Broadcast,
            quake: None,
            origin2: None,
        },
    );
    Ok(Value::Undefined)
}

/// `self dropItem(name [, tag])` (`PlayerCmd_dropItem`, Mac 0x1c053c): 1.1's on CoD2's weapon rows,
/// with CoD2's launch (`game::cod2_items`).
fn drop_item(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    super::client::drop_item(host, cx, recv, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::commands::one;
    use crate::game::testing::fixture;
    use vcod_gsc::Target;

    #[test]
    fn a_cod2_level_registers_at_most_63_weapons() {
        let mut host = GameHost::new(&crate::game::profile::COD2, vec![String::new(); 2048]);
        host.initializing = true;
        host.cod2_mut().weapons = (1..=COD2_MAX_WEAPONS).map(|i| format!("w{i}")).collect();
        assert_eq!(register_weapon(&mut host, "w5"), Some(5));
        assert_eq!(register_weapon(&mut host, "one_too_many_mp"), None);
        assert_eq!(host.cod2().weapons.len(), COD2_MAX_WEAPONS);
        let defs = (1..=COD2_MAX_WEAPONS)
            .map(|i| {
                Some(vcod_common::weapon::WeaponDef {
                    ammo_name: format!("a{i}"),
                    clip_name: format!("c{i}"),
                    ..Default::default()
                })
            })
            .collect();
        let t = crate::weapons::WeaponTable::cod2(&host.cod2().weapons, defs);
        let n = vcod_common::pmove::weapon::NUM_AMMO;
        assert!(
            t.defs()
                .iter()
                .flatten()
                .all(|d| d.ammo_index < n && d.clip_index < n)
        );
    }

    #[test]
    fn int_truncates_parses_and_refuses() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let s = Value::String(cx.intern_exact("12x"));
            assert_eq!(
                cast_int(&mut host, cx, None, &[Value::Float(-3.9)]),
                Ok(Value::Int(-3))
            );
            assert_eq!(cast_int(&mut host, cx, None, &[s]), Ok(Value::Int(12)));
            assert_eq!(
                cast_int(&mut host, cx, None, &[Value::Int(7)]),
                Ok(Value::Int(7))
            );
            assert!(cast_int(&mut host, cx, None, &[Value::Vector([0.0; 3])]).is_err());
        });
    }

    #[test]
    fn a_team_score_is_a_command_to_everyone() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            host.connect_client(cx, 0, "a").unwrap();
            let allies = Value::String(cx.intern_exact("allies"));
            set_team_score(&mut host, cx, None, &[allies, Value::Int(4)]).unwrap();
            assert_eq!(host.team_scores, [0, 4]);
            let all = crate::game::commands::Recipient::All;
            assert_eq!(host.client_commands, [(all, "H 4".to_string())]);
            assert_eq!(host.configstrings[6], "");
            let bad = Value::String(cx.intern_exact("spectator"));
            assert!(set_team_score(&mut host, cx, None, &[bad, Value::Int(1)]).is_err());
        });
    }

    #[test]
    fn update_scores_refuses_a_non_player() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            host.connect_client(cx, 0, "a").unwrap();
            let cls = Value::String(cx.intern_exact("script_model"));
            let Value::Entity(ent) =
                super::super::entity::spawn(&mut host, cx, None, &[cls, Value::Vector([0.0; 3])])
                    .unwrap()
            else {
                panic!("spawn returns the entity");
            };
            assert!(update_scores(&mut host, cx, Some(Target::Entity(ent)), &[]).is_err());
            assert!(host.client_commands.is_empty());
            let player = host.ents.handle(0).unwrap();
            update_scores(&mut host, cx, Some(Target::Entity(player)), &[]).unwrap();
            assert_eq!(
                host.client_commands,
                [(one(0), "H 0".to_string()), (one(0), "G 0".to_string())]
            );
        });
    }

    #[test]
    fn set_waypoint_marks_the_element() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let Value::Entity(id) =
                super::super::hud::new_hud_elem(&mut host, cx, None, &[]).unwrap()
            else {
                panic!("newHudElem returns an object");
            };
            set_waypoint(&mut host, cx, Some(Target::Entity(id)), &[Value::Int(1)]).unwrap();
            let h = host.ents.get(id).unwrap().hud.unwrap();
            assert_eq!((h.elem_type, h.value), (HE_TYPE_WAYPOINT, 1.0));
        });
    }
}
