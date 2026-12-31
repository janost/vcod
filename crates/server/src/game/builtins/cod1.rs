//! What mods call on CoD1 and United Offensive and no stock script does (cod11-gsc-object-model.md
//! 23.10, coduo-diff.md 13.1). Bound only to CoD1's sets (`BuiltinSet::build`): CoD2 and CoD4 list
//! some of the names with rules of their own.

use vcod_common::rootdelta::{self, Build, RelDelta};
use vcod_common::weapon::WeaponDef;
use vcod_common::xanim::{self, XAnim};
use vcod_gsc::{Cx, EntId, ErrorKind, Host, Value};

use super::args::{float, int, string, vector};
use super::client::{add_ammo, client_receiver};
use super::entity::entity_receiver;
use super::{Builtin, Recv, Ret};
use crate::game::host::GameHost;
use crate::game::mover::door;
use crate::game::slot::ClientSlot;
use crate::game::turret::TurretRecord;

pub const NAMES: &[(&str, Builtin)] = &[
    ("getweaponmodel", get_weapon_model),
    ("getweaponclassname", get_weapon_class_name),
    ("getfractionstartammo", get_fraction_start_ammo),
    ("getfractionmaxammo", get_fraction_max_ammo),
    ("getnormalhealth", get_normal_health),
    ("setnormalhealth", set_normal_health),
    ("setwinningplayer", set_winning_player),
    ("setwinningteam", set_winning_team),
    ("lockdoor", lock_door),
    ("unlockdoor", unlock_door),
    ("isdoorlocked", is_door_locked),
    ("getbrushmodelcenter", get_brush_model_center),
    ("enablegrenadebounce", enable_grenade_bounce),
    ("getanimlength", get_anim_length),
    ("animhasnotetrack", anim_has_notetrack),
    ("getmovedelta", get_move_delta),
    ("getangledelta", get_angle_delta),
    ("getnumparts", get_num_parts),
    ("getpartname", get_part_name),
    ("ambientstop", super::env::ambient_stop),
    ("setreverb", set_reverb),
    ("setentertime", set_enter_time),
    // 1.5's.
    ("setrightarc", set_right_arc),
    ("setleftarc", set_left_arc),
    ("settoparc", set_top_arc),
    ("setbottomarc", set_bottom_arc),
    ("saysquad", super::client::say_squad),
    // `Scr_Prof_Begin` and `Scr_Prof_End` are empty.
    ("prof_begin", super::args::noop),
    ("prof_end", super::args::noop),
    // UO's.
    ("giveclipammo", give_clip_ammo),
    ("playfxonplayer", play_fx_on_player),
    ("setwind", set_wind),
];

/// The weapon argument's index and file. A name no file has is said on the console, `none` and ""
/// are not.
fn weapon_of(
    host: &mut GameHost,
    cx: &Cx,
    args: &[Value],
    function: &str,
) -> Result<Option<usize>, ErrorKind> {
    let name = string(cx, args.first(), "that builtin takes a weapon name")?;
    let index = host.weapon_index(&name);
    if index.is_none() && !name.is_empty() && !name.eq_ignore_ascii_case("none") {
        log::warn!("unknown weapon '{name}' in {function}");
    }
    Ok(index)
}

fn get_weapon_model(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let index = weapon_of(host, cx, args, "getWeaponModel")?;
    let model = index
        .and_then(|i| host.weapons.get(i)?.world_model.as_ref())
        .map_or(String::new(), |m| format!("xmodel/{m}"));
    Ok(Value::String(cx.intern_exact(&model)))
}

/// `radiantName`, off the alt weapons in turn where a file has none.
fn get_weapon_class_name(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let Some(first) = weapon_of(host, cx, args, "getWeaponClassname")? else {
        return Ok(Value::Undefined);
    };
    // The files name each other: a ring that leaves `first` out would hold retail's server.
    let mut seen = vec![first];
    while let Some(def) = seen.last().and_then(|&at| host.weapons.get(at)) {
        if !def.radiant_name.is_empty() {
            return Ok(Value::String(cx.intern_exact(&def.radiant_name)));
        }
        let alt = def.alt_weapon.clone();
        match host.weapon_index(&alt) {
            Some(alt) if !seen.contains(&alt) => seen.push(alt),
            _ => break,
        }
    }
    let name = host.weapon_name(first).unwrap_or_default();
    log::warn!("getWeaponClassname: '{name}' has no radiantName");
    Ok(Value::Undefined)
}

/// The player's reserve for the weapon over `of` its file: 1 without the weapon or such ammo.
fn fraction(
    host: &mut GameHost,
    cx: &Cx,
    recv: Recv,
    args: &[Value],
    of: fn(&WeaponDef) -> u32,
) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let name = string(cx, args.first(), "that builtin takes a weapon name")?;
    let index = host.weapon_index(&name);
    let client = &host.clients[slot];
    let def = index
        .filter(|&i| client.weapons.holds(i))
        .and_then(|i| host.weapons.get(i));
    Ok(Value::Float(match def {
        Some(d) if of(d) > 0 => f32::from(client.ammo.ammo[d.ammo_index].max(0)) / of(d) as f32,
        _ => 1.0,
    }))
}

fn get_fraction_start_ammo(host: &mut GameHost, cx: &mut Cx, r: Recv, a: &[Value]) -> Ret {
    fraction(host, cx, r, a, |d| d.start_ammo)
}

fn get_fraction_max_ammo(host: &mut GameHost, cx: &mut Cx, r: Recv, a: &[Value]) -> Ret {
    fraction(host, cx, r, a, |d| d.max_ammo)
}

/// A player's health over his maximum; anything else answers its health as it is.
fn get_normal_health(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let health = host.float_field(cx, id, "health");
    let max = ClientSlot::of_entity(&host.ents, id)
        .map(|s| host.clients[s.index()].vitals.max_health as f32)
        .filter(|_| health != 0.0);
    Ok(Value::Float(max.map_or(health, |max| health / max)))
}

/// The share of a player's maximum, or of what a script last gave the entity as `health`; without
/// either the share itself. Truncated, and one under 1 changes nothing.
fn set_normal_health(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let share = f64::from(float(cx, args.first(), "setNormalHealth takes a number")?.min(1.0));
    let max = match ClientSlot::of_entity(&host.ents, id) {
        Some(s) => host.clients[s.index()].vitals.max_health,
        None => match host.ents.get(id).map_or(0, |e| e.max_health) {
            0 => 1,
            max => max,
        },
    };
    let health = (f64::from(max) * share) as i32;
    if health < 1 {
        log::warn!("ERROR: Cannot setnormalhealth to 0 or below.");
        return Ok(Value::Undefined);
    }
    let field = cx.intern_folded("health");
    host.set_field(cx, id, field, Value::Int(health))?;
    Ok(Value::Undefined)
}

fn entity(v: Option<&Value>) -> Result<EntId, ErrorKind> {
    match v {
        Some(Value::Entity(id)) => Ok(*id),
        Some(v) => Err(ErrorKind::Custom(format!(
            "cannot cast {} to entity",
            v.object_name()
        ))),
        None => Err(ErrorKind::BadType("that builtin takes an entity")),
    }
}

fn set_winner(host: &mut GameHost, winner: i32) -> Ret {
    let slot = host.allocators.layout().winner;
    host.configstrings.set(slot, format!("\\winner\\{winner}"));
    Ok(Value::Undefined)
}

fn set_winning_player(host: &mut GameHost, _: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let id = entity(args.first())?;
    set_winner(host, id.0 as i32 + 1)
}

fn set_winning_team(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let team = string(cx, args.first(), "setWinningTeam takes a team name")?;
    let winner = match &*team {
        "allies" => -2,
        "axis" => -1,
        "none" => 0,
        other => {
            return Err(ErrorKind::Custom(format!(
                "Illegal team string '{other}'. Must be allies, axis, or none."
            )));
        }
    };
    set_winner(host, winner)
}

fn lock_door(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    door::set_locked(host, entity_receiver(recv)?, true);
    Ok(Value::Undefined)
}

fn unlock_door(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    door::set_locked(host, entity_receiver(recv)?, false);
    Ok(Value::Undefined)
}

fn is_door_locked(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let state = door::binary_state(host, entity_receiver(recv)?);
    let locked = state.is_some_and(|(.., locked)| locked);
    Ok(Value::Int(i32::from(locked)))
}

/// The middle of the entity's last link, `r.absmin` and `r.absmax`.
fn get_brush_model_center(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let id = entity(args.first())?;
    let center = match host.area.last_link(id.0) {
        Some(l) => std::array::from_fn(|i| (l.absmin[i] + l.absmax[i]) * 0.5),
        None => host.vec_field(cx, id, "origin").to_array(),
    };
    Ok(Value::Vector(center))
}

fn enable_grenade_bounce(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let e = host.ents.get_mut(entity_receiver(recv)?);
    e.ok_or(ErrorKind::BadType("no such entity"))?.grenades_pass = false;
    Ok(Value::Undefined)
}

/// An anim argument's clip, `None` for a blend node of its tree (`main`, `torso`).
fn clip(host: &GameHost, cx: &Cx, v: Option<&Value>) -> Result<Option<XAnim>, ErrorKind> {
    let name = match v {
        Some(&Value::Anim(a)) => cx.resolve(a),
        Some(v) => {
            return Err(ErrorKind::Custom(format!(
                "cannot cast {} to anim",
                v.type_name()
            )));
        }
        None => return Err(ErrorKind::BadType("that builtin takes an anim")),
    };
    let Some(fs) = &host.fs else { return Ok(None) };
    Ok(xanim::load(&**fs, name).ok())
}

fn get_anim_length(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    match clip(host, cx, args.first())? {
        Some(clip) => Ok(Value::Float(clip.duration())),
        None => Err(ErrorKind::BadType(
            "non-primitive animation has no concept of length",
        )),
    }
}

/// The loader ends every clip's notes with `end`. Retail's server crashes on a blend node.
fn anim_has_notetrack(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let clip = clip(host, cx, args.first())?;
    let note = string(cx, args.get(1), "animHasNotetrack takes a note's name")?;
    let has = clip.is_some_and(|c| *note == *"end" || c.notes.iter().any(|(n, _)| *n == *note));
    Ok(Value::Int(i32::from(has)))
}

/// `(anim, start = 0, end = 1)`: the root's motion between the two times. The end is read first.
fn delta(host: &GameHost, cx: &Cx, args: &[Value]) -> Result<RelDelta, ErrorKind> {
    let time = |i: usize, or: f32, range: &'static str| match args.get(i) {
        None => Ok(or),
        v => match float(cx, v, range)? {
            t if (0.0..=1.0).contains(&t) => Ok(t),
            _ => Err(ErrorKind::BadType(range)),
        },
    };
    let end = time(2, 1.0, "end time must be between 0 and 1")?;
    let start = time(1, 0.0, "start time must be between 0 and 1")?;
    let build = Build::of(host.defs.proto);
    Ok(match clip(host, cx, args.first())? {
        Some(clip) => rootdelta::rel_delta(&clip, start, end, build),
        None => RelDelta::NONE,
    })
}

fn get_move_delta(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    Ok(Value::Vector(delta(host, cx, args)?.travel.to_array()))
}

fn get_angle_delta(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let build = Build::of(host.defs.proto);
    Ok(Value::Float(delta(host, cx, args)?.yaw(build)))
}

/// A model argument's bone names, `None` for a model no pak has: retail's stand-in for it has one
/// nameless bone. A name without `xmodel/` ends retail's level.
fn parts(
    host: &GameHost,
    cx: &Cx,
    v: Option<&Value>,
) -> Result<Option<Vec<vcod_common::model::Bone>>, ErrorKind> {
    let name = string(cx, v, "that builtin takes a model")?;
    let model = match name.split_at_checked(7) {
        Some((dir, model))
            if dir.eq_ignore_ascii_case("xmodel/") || dir.eq_ignore_ascii_case("xmodel\\") =>
        {
            model
        }
        _ => return Err(ErrorKind::Custom(format!("bad model name '{name}'"))),
    };
    let bones = (host.fs.as_ref()).map(|fs| vcod_common::model::load_bones(&**fs, model));
    Ok(bones.and_then(Result::ok))
}

fn get_num_parts(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let bones = parts(host, cx, args.first())?;
    Ok(Value::Int(bones.map_or(1, |b| b.len() as i32)))
}

fn get_part_name(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let bones = parts(host, cx, args.first())?;
    let index = int(cx, args.get(1), "getPartName takes an index")?;
    let count = bones.as_ref().map_or(1, Vec::len);
    let Some(index) = usize::try_from(index).ok().filter(|&i| i < count) else {
        return Err(ErrorKind::Custom(format!(
            "index out of range (0 - {})",
            count as i32 - 1
        )));
    };
    match bones {
        Some(bones) => Ok(Value::String(cx.intern_exact(&bones[index].name))),
        None => Err(ErrorKind::BadType("bad model")),
    }
}

/// `setReverb(room, wet = 0.5, fade = 0)`: the usage text says 1 for the fade, the code sends 0.
fn set_reverb(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    const USAGE: &str = "USAGE: player setReverb(\"roomtype\", wetlevel = 0.5, fadetime = 1);\n\
                         wetlevel is a float from 0 (no effect) to 1 (full effect), fadetime is in \
                         sec and just modifies wetlevel\n";
    let to = client_receiver(host, recv)?;
    if !(1..=3).contains(&args.len()) {
        return Err(ErrorKind::BadType(USAGE));
    }
    let number = |i: usize, or: f32| match args.get(i) {
        None => Ok(or),
        v => float(cx, v, USAGE),
    };
    let (fade, wet) = (number(2, 0.0)?, number(1, 0.5)?);
    let room = string(cx, args.first(), USAGE)?;
    let [wet, fade] = [wet, fade].map(|f| cx.format_number(Value::Float(f)).unwrap_or_default());
    host.client_commands
        .push(to, format!("r \"{room}\" {wet} {fade}"));
    Ok(Value::Undefined)
}

/// Stores the client's `+0x2154` (UO `+0x458c`), which nothing in the three modules reads.
fn set_enter_time(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    client_receiver(host, recv)?;
    int(cx, args.first(), "setEnterTime takes a number")?;
    Ok(Value::Undefined)
}

/// The gun and its new arc, never negative.
fn arc<'h>(
    host: &'h mut GameHost,
    cx: &Cx,
    recv: Recv,
    args: &[Value],
) -> Result<(&'h mut TurretRecord, f32), ErrorKind> {
    let gun = host.turrets.get_mut(&entity_receiver(recv)?);
    let gun = gun.ok_or(ErrorKind::BadType("entity is not a turret"))?;
    let degrees = float(cx, args.first(), "a turret's arc is a number")?;
    Ok((gun, degrees.max(0.0)))
}

fn set_right_arc(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let (gun, degrees) = arc(host, cx, recv, args)?;
    gun.yaw_range[0] = -degrees;
    Ok(Value::Undefined)
}

fn set_left_arc(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let (gun, degrees) = arc(host, cx, recv, args)?;
    gun.yaw_range[1] = degrees;
    Ok(Value::Undefined)
}

fn set_top_arc(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let (gun, degrees) = arc(host, cx, recv, args)?;
    gun.pitch_range[0] = -degrees;
    Ok(Value::Undefined)
}

fn set_bottom_arc(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let (gun, degrees) = arc(host, cx, recv, args)?;
    gun.pitch_range[1] = degrees;
    Ok(Value::Undefined)
}

/// `giveClipAmmo(weapon, clips)`: tops a held weapon's reserve up to that many clips, then fills
/// the clip from it.
fn give_clip_ammo(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let name = string(cx, args.first(), "giveClipAmmo takes a weapon name")?;
    let clips = int(cx, args.get(1), "giveClipAmmo takes a number of clips")?;
    let weapons = host.weapons.clone();
    let index = host.weapon_index(&name);
    let client = &host.clients[slot];
    let def = index
        .filter(|&i| client.weapons.holds(i))
        .and_then(|i| weapons.get(i));
    if let Some(def) = def {
        let held = i32::from(client.ammo.ammo[def.ammo_index]);
        let add = clips.wrapping_mul(def.clip_size as i32).wrapping_sub(held);
        if add > 0 {
            add_ammo(host, slot, def, add, true);
        }
    }
    Ok(Value::Undefined)
}

/// Sets the server's own `cg_atmos`, which no client is sent.
fn play_fx_on_player(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let id = int(cx, args.first(), "playFxOnPlayer takes an effect id")?;
    if id > 79 {
        return Err(ErrorKind::Custom(format!("effect id {id} is invalid\n")));
    }
    host.cvars.set("cg_atmos", &id.to_string());
    Ok(Value::Undefined)
}

fn set_wind(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    const USAGE: &str = "USAGE: SetWind <vector angles> <strength>";
    const CS_WIND: usize = 12;
    if !(1..=2).contains(&args.len()) {
        return Err(ErrorKind::BadType(USAGE));
    }
    let v = vector(args.first(), USAGE)?;
    let strength = float(cx, args.get(1), USAGE)?;
    let text = format!("{:.2} {:.2} {:.2} {strength:.2}", v.x, v.y, v.z);
    host.configstrings.set(CS_WIND, text);
    Ok(Value::Undefined)
}
