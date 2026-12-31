//! What mods call on CoD1 and United Offensive and no stock script does (cod11-gsc-object-model.md
//! 23.10, coduo-diff.md 13.1). Bound only to CoD1's sets (`BuiltinSet::build`): CoD2 and CoD4 list
//! some of the names with rules of their own.

use vcod_common::weapon::WeaponDef;
use vcod_gsc::{Cx, ErrorKind, Value};

use super::args::{int, string};
use super::client::{add_ammo, client_receiver};
use super::{Builtin, Recv, Ret};
use crate::game::host::GameHost;

pub const NAMES: &[(&str, Builtin)] = &[
    ("getweaponmodel", get_weapon_model),
    ("getweaponclassname", get_weapon_class_name),
    ("getfractionstartammo", get_fraction_start_ammo),
    ("getfractionmaxammo", get_fraction_max_ammo),
    // UO's.
    ("giveclipammo", give_clip_ammo),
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
