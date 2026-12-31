//! What mods call on CoD1 and United Offensive and no stock script does (cod11-gsc-object-model.md
//! 23.10, coduo-diff.md 13.1), past what every game's mods share (`script_mods`). Bound only to
//! CoD1's sets (`BuiltinSet::build`): CoD2 and CoD4 list some of the names with rules of their own.

use vcod_common::net::cod1::CS_WIND_V22;
use vcod_gsc::{Cx, ErrorKind, Host, Value};

use super::args::{float, int, string, vector};
use super::client::{add_ammo, client_receiver};
use super::entity::entity_receiver;
use super::{Builtin, Recv, Ret};
use crate::game::host::GameHost;
use crate::game::mover::door;
use crate::game::slot::ClientSlot;

pub const NAMES: &[(&str, Builtin)] = &[
    ("getweaponmodel", get_weapon_model),
    ("getweaponclassname", get_weapon_class_name),
    ("setnormalhealth", set_normal_health),
    ("lockdoor", lock_door),
    ("unlockdoor", unlock_door),
    ("isdoorlocked", is_door_locked),
    ("ambientstop", super::env::ambient_stop),
    ("setreverb", set_reverb),
    // 1.5's.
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
    if !(1..=2).contains(&args.len()) {
        return Err(ErrorKind::BadType(USAGE));
    }
    let v = vector(args.first(), USAGE)?;
    let strength = float(cx, args.get(1), USAGE)?;
    let text = format!("{:.2} {:.2} {:.2} {strength:.2}", v.x, v.y, v.z);
    host.configstrings.set(CS_WIND_V22, text);
    Ok(Value::Undefined)
}
