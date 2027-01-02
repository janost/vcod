//! CoD4 1.7's player methods the connect, the team and class menus and the
//! spawn reach (docs/research/cod4-gsc.md 7).
//! Each command's text is the walk capture's (`play-1.7-walk.txt`) where
//! the capture carries one.

use super::args::{int, noop};
use super::cod2::{freeze_controls, is_talking, update_scores};
use vcod_cod4::pmove::pmf;
use vcod_cod4::pmove::weapon::{FIRETYPE_SINGLESHOT, WeaponDef, ev, wf};
use vcod_gsc::{Cx, ErrorKind, Value};

use super::client::client_receiver;
use super::{Builtin, Recv, Ret};
use crate::game::host::GameHost;

pub const NAMES: &[(&str, Builtin)] = &[
    ("setclientdvar", super::client::set_client_cvar),
    ("setclientdvars", set_client_dvars),
    ("setrank", set_rank),
    ("closeingamemenu", close_in_game_menu),
    ("updatescores", update_scores),
    ("setteamscore", set_team_score),
    // No log line on 1.7's dedicated build (not measured).
    ("logstring", noop),
    ("addtestclient", add_test_client),
    // Rumble: client-side.
    ("stoprumble", noop),
    ("setperk", set_perk),
    ("unsetperk", unset_perk),
    ("hasperk", has_perk),
    ("istalking", is_talking),
    ("clearperks", clear_perks),
    ("giveweapon", give_weapon),
    ("takeweapon", take_weapon),
    ("takeallweapons", take_all_weapons),
    ("setspawnweapon", set_spawn_weapon),
    ("switchtoweapon", switch_to_weapon),
    ("switchtooffhand", switch_to_offhand),
    ("hasweapon", has_weapon),
    ("getcurrentweapon", get_current_weapon),
    ("getcurrentoffhand", get_current_offhand),
    ("playerads", super::cod2::player_ads),
    ("getweaponslist", get_weapons_list),
    ("getweaponslistprimaries", get_weapons_list_primaries),
    ("setweaponammoclip", set_weapon_ammo_clip),
    ("setweaponammostock", set_weapon_ammo_stock),
    ("getweaponammoclip", get_weapon_ammo_clip),
    ("getweaponammostock", get_weapon_ammo_stock),
    ("givemaxammo", give_max_ammo),
    ("givestartammo", give_start_ammo),
    ("setactionslot", set_action_slot),
    ("setoffhandsecondaryclass", set_offhand_secondary_class),
    ("getoffhandsecondaryclass", get_offhand_secondary_class),
    ("setmovespeedscale", set_move_speed_scale),
    ("isweaponcliponly", is_weapon_clip_only),
    ("weaponclass", weapon_class),
    ("weapontype", weapon_type),
    ("weaponisboltaction", weapon_is_bolt_action),
    ("weaponissemiauto", weapon_is_semi_auto),
    ("isweapondetonationtimed", is_weapon_detonation_timed),
    ("setspreadoverride", set_spread_override),
    ("resetspreadoverride", reset_spread_override),
    ("weaponclipsize", weapon_clip_size),
    ("weaponmaxammo", weapon_max_ammo),
    ("weaponstartammo", weapon_start_ammo),
    ("weaponinventorytype", weapon_inventory_type),
    ("weaponaltweaponname", weapon_alt_weapon_name),
    ("disableweapons", disable_weapons),
    ("enableweapons", enable_weapons),
    ("allowads", allow_ads),
    ("allowsprint", allow_sprint),
    ("allowjump", allow_jump),
    ("freezecontrols", freeze_controls),
    ("setpulsefx", set_pulse_fx),
    ("shellshock", shell_shock),
    ("setnormalhealth", set_normal_health),
    ("setstablemissile", set_stable_missile),
    ("showtoplayer", super::entity::show_to_player),
    ("stoplocalsound", super::sound::stop_local_sound),
    ("stopshellshock", stop_shell_shock),
    // The scoreboard's order within a team; vcod's scoreboard sorts by
    // score itself.
    ("setplayerteamrank", noop),
];

/// `self disableWeapons()` / `enableWeapons()`: `ps.weapFlags` 0x80
/// (the flag the weapon HUD hides on, cod4-hud.md 9).
fn disable_weapons(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    host.cod4_mut().clients[slot].weap_flags |= 0x80;
    Ok(Value::Undefined)
}

fn enable_weapons(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    host.cod4_mut().clients[slot].weap_flags &= !0x80;
    Ok(Value::Undefined)
}

/// `self allowADS(on)` (0x80ab852): `ps.weapFlags` 0x20 while off. The call that sets it runs
/// `PM_ExitAimDownSight` (0x805fcfe): `EV_RESET_ADS`, and the end frame takes the sight down.
fn allow_ads(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    const USAGE: &str = "USAGE: <player> allowads( <boolean> )";
    let slot = client_receiver(host, recv)?.index();
    let [on] = a else {
        return Err(ErrorKind::BadType(USAGE));
    };
    let on = int(cx, Some(on), USAGE)? != 0;
    let c = &mut host.cod4_mut().clients[slot];
    set_bit(&mut c.weap_flags, wf::NO_ADS, !on);
    if !on {
        c.events.push((ev::RESET_ADS, 0));
    }
    Ok(Value::Undefined)
}

/// `self allowSprint(on)` (0x80a889c): `ps.pm_flags` 0x40000 while off.
fn allow_sprint(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    allow_move(host, cx, recv, a, pmf::NO_SPRINT)
}

/// `self allowJump(on)` (0x80a8932): `ps.pm_flags` 0x80000 while off.
fn allow_jump(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    allow_move(host, cx, recv, a, pmf::NO_JUMP)
}

fn allow_move(host: &mut GameHost, cx: &Cx, recv: Recv, a: &[Value], bar: u32) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let on = int(cx, a.first(), "takes a boolean")? != 0;
    set_bit(&mut host.cod4_mut().clients[slot].barred_moves, bar, !on);
    Ok(Value::Undefined)
}

fn set_bit(word: &mut u32, bit: u32, on: bool) {
    *word = if on { *word | bit } else { *word & !bit };
}

/// `<hudelem> setPulseFX(letterTime, decayStart, decayDuration)` (`HECmd_SetPulseFX`): the owner's
/// next `soundID`, 1..31 round. An element no client owns takes 0, vcod's choice: 1.7's is not
/// measured.
fn set_pulse_fx(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let id = super::hud::hud_receiver(host, recv)?;
    let [l, s, d] = a else {
        return Err(ErrorKind::BadType(
            "USAGE: <hudelem> SetPulseFX( <speed>, <decayStart>, <decayDuration> );",
        ));
    };
    let mut t = [0; 3];
    for (o, v) in t.iter_mut().zip([l, s, d]) {
        *o = int(cx, Some(v), "setPulseFX takes times")?;
        if *o < 0 {
            return Err(ErrorKind::BadType("setPulseFX takes times of 0 or more"));
        }
    }
    let owner = host.ents.get(id).and_then(|e| e.hud).map_or(0, |h| h.owner) as usize;
    let sound = match host.cod4_mut().clients.get_mut(owner) {
        Some(c) => {
            c.hud_sound_id = (c.hud_sound_id + 1) % 32;
            if c.hud_sound_id == 0 {
                c.hud_sound_id = 1;
            }
            c.hud_sound_id
        }
        None => 0,
    };
    let now = host.level_time_ms;
    super::hud::with_hud(host, id, |h| {
        h.pulse = [now, t[0], t[1], t[2]];
        h.sound_id = sound;
    })?;
    Ok(Value::Undefined)
}

/// `self shellShock(name, duration)` (`GScr_ShellShock` 0x80c4a36; cod4-combat.md 10.8): the shared
/// scan over configstrings 1955.., then `PMF_SHELLSHOCKED` on a live player, which the end frame
/// sets.
fn shell_shock(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    super::client::shell_shock(host, cx, recv, a)?;
    let slot = client_receiver(host, recv)?.index();
    if host.clients[slot].vitals.health > 0 {
        host.cod4_mut().clients[slot].shock_pmf = Some(true);
    }
    Ok(Value::Undefined)
}

/// `self setNormalHealth(frac)` on a player (`ScrCmd_SetNormalHealth` 0x80c3aa2): the health
/// rounds, a result of 0 changes nothing, and the player is sent `J "0"`.
fn set_normal_health(host: &mut GameHost, _: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let frac = match a.first() {
        Some(Value::Int(i)) => *i as f32,
        Some(Value::Float(f)) => *f,
        _ => return Err(ErrorKind::BadType("setNormalHealth takes a number")),
    }
    .min(1.0);
    let max = host.clients[slot].vitals.max_health;
    let health = (f64::from(max) * f64::from(frac) + 0.5).floor() as i32;
    host.client_commands.push(to, "J \"0\"".into());
    if health > 0 {
        host.clients[slot].vitals.health = health;
    }
    Ok(Value::Undefined)
}

/// `self setSpreadOverride(spread)` (0x80a9318): the hip spread's least and most, in degrees.
fn set_spread_override(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    const USAGE: &str = "USAGE: <player> setspreadoverride( <spread> )\n";
    let slot = client_receiver(host, recv)?.index();
    let [spread] = a else {
        return Err(ErrorKind::BadType(USAGE));
    };
    let spread = int(cx, Some(spread), USAGE)?;
    if spread <= 0 {
        return Err(ErrorKind::BadType("setspreadoverride: spread must be > 0"));
    }
    if spread > 63 {
        return Err(ErrorKind::BadType("setspreadoverride: spread must be < 64"));
    }
    host.cod4_mut().clients[slot].spread_override = Some(SpreadOverride::Set(spread as u32));
    Ok(Value::Undefined)
}

/// `self resetSpreadOverride()` (0x80a8bbe), whose count check comes last.
fn reset_spread_override(host: &mut GameHost, _: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    host.cod4_mut().clients[slot].spread_override = Some(SpreadOverride::Reset);
    if !a.is_empty() {
        return Err(ErrorKind::BadType(
            "USAGE: <player> resetspreadoverride()\n",
        ));
    }
    Ok(Value::Undefined)
}

/// `self setStableMissile(on)` (0x80c2c9e): his rockets fly without a wobble from the next shot on.
fn set_stable_missile(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)
        .map_err(|_| ErrorKind::Custom("Type should be a player".into()))?
        .index();
    let on = int(cx, a.first(), "setStableMissile takes a number")?;
    host.cod4_mut().clients[slot].stable_missile = on != 0;
    Ok(Value::Undefined)
}

/// `self stopShellShock()` (0x80c49cc): the three fields 0 and
/// `PMF_SHELLSHOCKED` off.
fn stop_shell_shock(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    super::client::stop_shell_shock(host, cx, recv, a)?;
    let slot = client_receiver(host, recv)?.index();
    host.cod4_mut().clients[slot].shock_pmf = Some(false);
    Ok(Value::Undefined)
}

use crate::game::cod4::SpreadOverride;
use crate::game::cod4::weapons::{self as w4, Loadout};

/// A weapon name argument's number; `None` for a name never registered
/// (`G_GetWeaponIndexForName` past the level's start finds no weapon, 0).
pub(super) fn weapon_arg(
    host: &GameHost,
    cx: &Cx,
    v: Option<&Value>,
) -> Result<Option<usize>, ErrorKind> {
    let name = super::args::string(cx, v, "takes a weapon name")?;
    Ok(host.cod4().table.index(&name))
}

fn known_weapon(host: &GameHost, cx: &Cx, v: Option<&Value>) -> Result<usize, ErrorKind> {
    weapon_arg(host, cx, v)?.ok_or_else(|| {
        let name = v.and_then(|v| cx.as_string(*v)).unwrap_or_default();
        ErrorKind::Custom(format!("unknown weapon '{name}'"))
    })
}

/// The receiver's slot, its loadout taken out for the call, and the
/// weapon table.
pub(super) fn with_loadout<R>(
    host: &mut GameHost,
    slot: usize,
    f: impl FnOnce(&mut Loadout, &w4::Cod4Weapons) -> R,
) -> R {
    let c4 = host.cod4_mut();
    let mut l = std::mem::take(&mut c4.clients[slot].loadout);
    let r = f(&mut l, &c4.table);
    c4.clients[slot].loadout = l;
    r
}

/// `self giveWeapon(name[, model])`: the weapon and its alt chain on `gunModel[model]` (the camo),
/// as the equipped offhand when it is the first (`C <index>`), a `J "1"` and the start ammo.
fn give_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let Some(weapon) = weapon_arg(host, cx, a.first())? else {
        return Ok(Value::Undefined);
    };
    let model = match a.get(1) {
        Some(&Value::Int(m)) => m.into(),
        _ => 0,
    };
    let given = with_loadout(host, slot, |l, t| {
        let had = l.has(weapon);
        let camo = t.get(weapon).map_or(0, |d| d.camo(model));
        let given = l.give(t, weapon, camo);
        if given.is_some() {
            l.initialize_ammo(t, weapon, had);
        }
        given
    });
    if let Some(offhand) = given {
        if let Some(o) = offhand {
            host.client_commands.push(to, format!("C {o}"));
        }
        host.client_commands.push(to, "J \"1\"".into());
    }
    Ok(Value::Undefined)
}

fn take_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    if let Some(weapon) = weapon_arg(host, cx, a.first())? {
        with_loadout(host, slot, |l, t| l.take(t, weapon));
    }
    Ok(Value::Undefined)
}

/// `self takeAllWeapons()`: every weapon, the current and offhand ones.
fn take_all_weapons(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    with_loadout(host, slot, |l, t| {
        let held: Vec<usize> = l.held().collect();
        for w in held {
            l.take(t, w);
        }
    });
    Ok(Value::Undefined)
}

/// `self setSpawnWeapon(name)`: a held weapon becomes `ps.weapon`, its
/// `weaponold` bit set, and the client is told `a <index>` (the capture's
/// `a 27`).
fn set_spawn_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let Some(weapon) = weapon_arg(host, cx, a.first())? else {
        return Ok(Value::Undefined);
    };
    let ok = with_loadout(host, slot, |l, _| {
        let ok = l.has(weapon);
        if ok {
            l.weapon = weapon;
            l.set_old(weapon);
        }
        ok
    });
    if ok {
        host.client_commands.push(to, format!("a {weapon}"));
    }
    Ok(Value::Undefined)
}

/// `self switchToWeapon(name)`: `a <index>` for a held weapon, true; the
/// client's own switch moves `ps.weapon`.
fn switch_to_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let weapon = known_weapon(host, cx, a.first())?;
    let held = host.cod4().clients[slot].loadout.has(weapon);
    if held {
        host.client_commands.push(to, format!("a {weapon}"));
    }
    Ok(Value::Int(i32::from(held)))
}

/// `self switchToOffhand(name)`: a held offhand becomes the equipped one,
/// `C <index>`; true when held.
fn switch_to_offhand(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let to = client_receiver(host, recv)?;
    let slot = to.index();
    let weapon = known_weapon(host, cx, a.first())?;
    let held = host.cod4().clients[slot].loadout.has(weapon);
    if held {
        host.cod4_mut().clients[slot].loadout.offhand = weapon;
        host.client_commands.push(to, format!("C {weapon}"));
    }
    Ok(Value::Int(i32::from(held)))
}

fn has_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let held =
        weapon_arg(host, cx, a.first())?.is_some_and(|w| host.cod4().clients[slot].loadout.has(w));
    Ok(Value::Int(i32::from(held)))
}

fn weapon_name(host: &GameHost, cx: &mut Cx, w: usize) -> Value {
    let name = host
        .cod4()
        .table
        .get(w)
        .map_or("none".to_string(), |d| d.name.clone());
    Value::String(cx.intern_exact(&name))
}

fn get_current_weapon(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let w = host.cod4().clients[slot].loadout.weapon;
    Ok(weapon_name(host, cx, w))
}

fn get_current_offhand(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let w = host.cod4().clients[slot].loadout.offhand;
    Ok(weapon_name(host, cx, w))
}

/// `self getWeaponsList()`: every held weapon's name, lowest number first.
fn get_weapons_list(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    held_weapons(host, cx, recv, |_| true)
}

/// `self getWeaponsListPrimaries()` (0x80abdd0): those of `inventoryType` 0, `primary`, which
/// a sidearm is too.
fn get_weapons_list_primaries(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    held_weapons(host, cx, recv, |d| d.inventory_type == 0)
}

/// The names of the weapons held that `keep` takes, by weapon number.
fn held_weapons(
    host: &GameHost,
    cx: &mut Cx,
    recv: Recv,
    keep: fn(&w4::WeaponDef4) -> bool,
) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let c4 = host.cod4();
    let held: Vec<usize> = (c4.clients[slot].loadout.held())
        .filter(|&w| c4.table.get(w).is_some_and(keep))
        .collect();
    let out = cx.new_array();
    for (i, w) in held.into_iter().enumerate() {
        let v = weapon_name(host, cx, w);
        cx.set_index(out, vcod_gsc::ArrayKey::Int(i as i32), v);
    }
    Ok(Value::Array(out))
}

fn set_weapon_ammo_clip(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let n = int(cx, a.get(1), "setWeaponAmmoClip takes a count")?;
    if let Some(w) = weapon_arg(host, cx, a.first())? {
        with_loadout(host, slot, |l, t| {
            let d = &t.defs[w];
            l.ammoclip[d.clip_slot] = n.clamp(0, d.clip_size.max(0));
        });
    }
    Ok(Value::Undefined)
}

/// `self setWeaponAmmoStock(name, count)`: the ammo slot (a clip-only
/// weapon's clip), clamped to 0 and the player's max.
fn set_weapon_ammo_stock(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let n = int(cx, a.get(1), "setWeaponAmmoStock takes a count")?;
    if let Some(w) = weapon_arg(host, cx, a.first())? {
        with_loadout(host, slot, |l, t| {
            let d = &t.defs[w];
            if d.clip_only {
                l.ammoclip[d.clip_slot] = n.min(d.clip_size).max(0);
            } else {
                let max = l.ammo_max(t, w);
                l.ammo[d.ammo_slot] = n.min(max).max(0);
            }
        });
    }
    Ok(Value::Undefined)
}

fn get_weapon_ammo_clip(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let n = weapon_arg(host, cx, a.first())?.map_or(0, |w| {
        let c4 = host.cod4();
        c4.clients[slot].loadout.ammoclip[c4.table.defs[w].clip_slot]
    });
    Ok(Value::Int(n))
}

fn get_weapon_ammo_stock(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let n = weapon_arg(host, cx, a.first())?.map_or(0, |w| {
        let c4 = host.cod4();
        let d = &c4.table.defs[w];
        let l = &c4.clients[slot].loadout;
        if d.clip_only {
            l.ammoclip[d.clip_slot]
        } else {
            l.ammo[d.ammo_slot]
        }
    });
    Ok(Value::Int(n))
}

/// `self giveMaxAmmo(name)`: a held weapon's ammo slot up to the max.
fn give_max_ammo(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    if let Some(w) = weapon_arg(host, cx, a.first())? {
        with_loadout(host, slot, |l, t| {
            if l.has(w) {
                let give = l.ammo_max(t, w) - l.ammo[t.defs[w].ammo_slot];
                if give > 0 {
                    l.add_ammo(t, w, give, false);
                }
            }
        });
    }
    Ok(Value::Undefined)
}

fn give_start_ammo(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    if let Some(w) = weapon_arg(host, cx, a.first())? {
        with_loadout(host, slot, |l, t| {
            if l.has(w) {
                l.initialize_ammo(t, w, false);
            }
        });
    }
    Ok(Value::Undefined)
}

/// `self setActionSlot(n, "weapon"|"altMode"|"nightvision"|"", [weapon])`:
/// `ps.actionSlotType[n - 1]` (the capture's 3 for `nightvision`, 2 for
/// `altMode`) and a weapon's number in its param.
fn set_action_slot(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let n = int(cx, a.first(), "setActionSlot takes a slot")?;
    if !(1..=4).contains(&n) {
        return Err(ErrorKind::Custom(format!(
            "Invalid slot ({n}) given, expecting 1 - 4\n"
        )));
    }
    let i = (n - 1) as usize;
    let kind = super::args::string(cx, a.get(1), "setActionSlot takes an option")?;
    let kind = kind.to_ascii_lowercase();
    let (ty, param) = match kind.as_str() {
        "weapon" => {
            let w = weapon_arg(host, cx, a.get(2))?.ok_or_else(|| {
                ErrorKind::Custom("Unknown weapon name given to setActionSlot.\n".into())
            })?;
            (w4::ACTIONSLOT_WEAPON, w as u32)
        }
        "altmode" => (w4::ACTIONSLOT_ALTWEAPON, 0),
        "nightvision" => (w4::ACTIONSLOT_NIGHTVISION, 0),
        "" => (w4::ACTIONSLOT_NOTHING, 0),
        _ => {
            return Err(ErrorKind::Custom(
                "Invalid option: expected \"weapon\", \"altweapon\", or \"nightvision\".\n".into(),
            ));
        }
    };
    let l = &mut host.cod4_mut().clients[slot].loadout;
    l.action_slot_type[i] = ty;
    if ty == w4::ACTIONSLOT_WEAPON {
        l.action_slot_param[i] = param;
    }
    Ok(Value::Undefined)
}

/// `self setOffhandSecondaryClass("smoke"|"flash")`: `ps.offhandSecondary`
/// 0 or 1.
fn set_offhand_secondary_class(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let v = match &*super::args::string(cx, a.first(), "Incorrect number of parameters.\n")? {
        "smoke" => 0,
        "flash" => 1,
        _ => {
            return Err(ErrorKind::Custom(
                "Must specify either 'smoke' or 'flash' class to set secondary offhand to.\n"
                    .into(),
            ));
        }
    };
    host.cod4_mut().clients[slot].loadout.offhand_secondary = v;
    Ok(Value::Undefined)
}

fn get_offhand_secondary_class(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let v = host.cod4().clients[slot].loadout.offhand_secondary;
    let name = if v == 1 { "flash" } else { "smoke" };
    Ok(Value::String(cx.intern_exact(name)))
}

/// `self setMoveSpeedScale(scale)`: `ps.moveSpeedScaleMultiplier` (the
/// capture's 0.95 for a rifle class).
fn set_move_speed_scale(host: &mut GameHost, _: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let v = match a.first() {
        Some(&Value::Int(i)) => i as f32,
        Some(&Value::Float(f)) => f,
        _ => return Err(ErrorKind::BadType("setMoveSpeedScale takes a number")),
    };
    host.cod4_mut().clients[slot].loadout.move_speed_scale = v;
    Ok(Value::Undefined)
}

/// One def field of a named weapon; an unknown name is retail's error.
fn def_of<R>(
    host: &GameHost,
    cx: &Cx,
    a: &[Value],
    f: impl FnOnce(&w4::WeaponDef4) -> R,
) -> Result<R, ErrorKind> {
    let w = known_weapon(host, cx, a.first())?;
    Ok(f(&host.cod4().table.defs[w]))
}

fn is_weapon_clip_only(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Int(i32::from(def_of(host, cx, a, |d| d.clip_only)?)))
}

/// `weaponClass(name)` (0x80bd81a): `"none"` for a name no weapon has,
/// `"none"` itself included, never an error (cod4-combat.md 10.10).
fn weapon_class(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let name = match weapon_arg(host, cx, a.first())? {
        Some(w) if w != 0 => {
            let c = host.cod4().table.defs[w].weap_class;
            w4::WEAP_CLASSES.get(c as usize).copied().unwrap_or("")
        }
        _ => "none",
    };
    Ok(Value::String(cx.intern_exact(name)))
}

/// `weaponType(name)` (0x80bd866), its names at 0x826c8e8.
fn weapon_type(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let t = def_of(host, cx, a, |d| d.weap_type)?;
    let name = ["bullet", "grenade", "projectile", "binoculars"]
        .get(t as usize)
        .copied()
        .unwrap_or("");
    Ok(Value::String(cx.intern_exact(name)))
}

/// `weaponIsBoltAction(name)` (0x80bd676).
fn weapon_is_bolt_action(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    pm_flag(host, cx, a, |d| d.bolt_action)
}

/// `weaponIsSemiAuto(name)` (0x80bd6c0): `fireType` 1 alone, so a burst weapon is not.
fn weapon_is_semi_auto(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    pm_flag(host, cx, a, |d| d.fire_type == FIRETYPE_SINGLESHOT)
}

/// `isWeaponDetonationTimed(name)` (0x80bd59e): 0 for a name with no weapon too.
fn is_weapon_detonation_timed(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    if weapon_arg(host, cx, a.first())?.is_none() {
        return Ok(Value::Int(0));
    }
    pm_flag(host, cx, a, |d| d.timed_detonation)
}

/// A yes or no off the def pmove reads of a named weapon.
fn pm_flag(host: &GameHost, cx: &Cx, a: &[Value], f: fn(&WeaponDef) -> bool) -> Ret {
    let name = def_of(host, cx, a, |d| d.name.clone())?;
    let file = host.cod4().weapon_files.get(&name);
    let on = file.and_then(|w| w.pm.as_ref()).is_some_and(f);
    Ok(Value::Int(i32::from(on)))
}

fn weapon_clip_size(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Int(def_of(host, cx, a, |d| d.clip_size)?))
}

fn weapon_max_ammo(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Int(def_of(host, cx, a, |d| d.max_ammo)?))
}

fn weapon_start_ammo(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    Ok(Value::Int(def_of(host, cx, a, |d| d.start_ammo)?))
}

fn weapon_inventory_type(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let t = def_of(host, cx, a, |d| d.inventory_type)?;
    let name = ["primary", "offhand", "item", "altmode"]
        .get(t as usize)
        .copied()
        .unwrap_or("");
    Ok(Value::String(cx.intern_exact(name)))
}

fn weapon_alt_weapon_name(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let alt = def_of(host, cx, a, |d| d.alt)?;
    Ok(weapon_name(host, cx, alt))
}

/// `bg_perkNames` (0x820de40), the perk bits' order. A name past it (`specialty_null`, the
/// `specialty_weapon_*` class slots) sets no bit.
pub const PERKS: [&str; 20] = [
    "specialty_gpsjammer",
    "specialty_bulletaccuracy",
    "specialty_fastreload",
    "specialty_rof",
    "specialty_holdbreath",
    "specialty_bulletpenetration",
    "specialty_grenadepulldeath",
    "specialty_pistoldeath",
    "specialty_quieter",
    "specialty_parabolic",
    "specialty_longersprint",
    "specialty_detectexplosive",
    "specialty_explosivedamage",
    "specialty_exposeenemy",
    "specialty_bulletdamage",
    "specialty_extraammo",
    "specialty_twoprimaries",
    "specialty_armorvest",
    "specialty_fraggrenade",
    "specialty_specialgrenade",
];

/// The receiver's slot and the perk's bit, `None` for a name off the table.
fn perk_arg(
    host: &GameHost,
    cx: &Cx,
    recv: Recv,
    a: &[Value],
) -> Result<(usize, Option<u32>), ErrorKind> {
    let slot = client_receiver(host, recv)?.index();
    let name = super::args::string(cx, a.first(), "takes a perk name")?;
    let bit = PERKS
        .iter()
        .position(|p| p.eq_ignore_ascii_case(&name))
        .map(|i| 1u32 << i);
    Ok((slot, bit))
}

/// `self setPerk(name)`: the bit in the playerstate's `perks` and the session's (0x80ad509,
/// 0x80ad51f), as the two below clear it in both.
fn set_perk(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let (slot, bit) = perk_arg(host, cx, recv, a)?;
    let c = &mut host.cod4_mut().clients[slot];
    c.perks |= bit.unwrap_or(0);
    c.session_perks |= bit.unwrap_or(0);
    Ok(Value::Undefined)
}

fn unset_perk(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let (slot, bit) = perk_arg(host, cx, recv, a)?;
    let c = &mut host.cod4_mut().clients[slot];
    c.perks &= !bit.unwrap_or(0);
    c.session_perks &= !bit.unwrap_or(0);
    Ok(Value::Undefined)
}

fn has_perk(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let (slot, bit) = perk_arg(host, cx, recv, a)?;
    let on = bit.is_some_and(|b| host.cod4().clients[slot].perks & b != 0);
    Ok(Value::Int(i32::from(on)))
}

fn clear_perks(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let c = &mut host.cod4_mut().clients[slot];
    (c.perks, c.session_perks) = (0, 0);
    Ok(Value::Undefined)
}

/// `addTestClient()`: `undefined`, retail's answer with no free slot. The
/// CoD4 engine installs no test client, and the shared handler is CoD2's.
fn add_test_client(_: &mut GameHost, _: &mut Cx, _: Recv, _: &[Value]) -> Ret {
    Ok(Value::Undefined)
}

/// `setTeamScore(team, score)`: `H <score>` (allies) or `G <score>` (axis) to everyone; no
/// configstring, unlike CoD1's (not measured).
fn set_team_score(host: &mut GameHost, cx: &mut Cx, _: Recv, a: &[Value]) -> Ret {
    let (i, letter) = match &*super::args::string(cx, a.first(), "setTeamScore takes a team")? {
        "allies" => (1, 'H'),
        "axis" => (0, 'G'),
        t => {
            return Err(ErrorKind::Custom(format!(
                "Illegal team string '{t}'. Must be allies, or axis."
            )));
        }
    };
    let n = match a.get(1) {
        Some(&Value::Int(n)) => n,
        Some(&Value::Float(f)) => f as i32,
        _ => return Err(ErrorKind::BadType("setTeamScore takes a number")),
    };
    host.team_scores[i] = n;
    host.client_commands.push(
        crate::game::commands::Recipient::All,
        format!("{letter} {n}"),
    );
    host.ranks_dirty = true;
    Ok(Value::Undefined)
}

/// `self setClientDvars(name, value, ...)`: one reliable `v` with every pair as ` <name>
/// "<value>"`, a `"` in a value turned `'`. An odd count or a localized value is an error.
fn set_client_dvars(host: &mut GameHost, cx: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?;
    if !a.len().is_multiple_of(2) {
        return Err(ErrorKind::Custom(
            "Not enough parameters to setclientdvar() - must be an even number of parameters (dvar, value, dvar, value, etc.)".into(),
        ));
    }
    let mut out = String::from("v");
    for pair in a.chunks(2) {
        let name = super::args::string(cx, pair.first(), "setClientDvars takes dvar names")?;
        let value =
            super::args::string(cx, pair.get(1), "setClientDvars takes no localized value")?
                .replace('"', "'");
        out.push_str(&format!(" {name} \"{value}\""));
    }
    host.client_commands.push(slot, out);
    Ok(Value::Undefined)
}

/// `self setRank(rank[, prestige])`: the client state's `rank` and
/// `prestige`, each below 256.
fn set_rank(host: &mut GameHost, _: &mut Cx, recv: Recv, a: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let int = |v: Option<&Value>| match v {
        Some(&Value::Int(i)) => Ok(i),
        _ => Err(ErrorKind::BadType("setRank takes ints")),
    };
    let rank = int(a.first())?;
    if !(0..256).contains(&rank) {
        return Err(ErrorKind::Custom(format!(
            "'{rank}' is an illegal rank value.  Must be less than 256.\n"
        )));
    }
    let prestige = match a.get(1) {
        None => None,
        v => Some(int(v)?),
    };
    if prestige.is_some_and(|p| !(0..256).contains(&p)) {
        return Err(ErrorKind::Custom(format!(
            "'{}' is an illegal prestige value.  Must be less than 256.\n",
            prestige.unwrap()
        )));
    }
    let c = &mut host.cod4_mut().clients[slot];
    c.rank = rank as u8;
    if let Some(p) = prestige {
        c.prestige = p as u8;
    }
    Ok(Value::Undefined)
}

/// `self closeInGameMenu()`: the reliable `L` (the capture's `u`, `L` pair
/// ahead of each menu answer's own commands).
fn close_in_game_menu(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?;
    host.client_commands.push(slot, "L".into());
    Ok(Value::Undefined)
}

#[cfg(test)]
mod tests {
    use super::super::cod4::tests::cod4_host;
    use super::*;

    #[test]
    fn perks_set_their_table_bits() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let (mut host, me) = cod4_host(cx);
            let p = |cx: &mut Cx, n: &str| [Value::String(cx.intern_exact(n))];
            let reload = p(cx, "Specialty_FastReload");
            let null = p(cx, "specialty_null");
            let vest = p(cx, "specialty_armorvest");
            set_perk(&mut host, cx, me, &reload).unwrap();
            set_perk(&mut host, cx, me, &vest).unwrap();
            set_perk(&mut host, cx, me, &null).unwrap();
            assert_eq!(host.cod4().clients[0].perks, 1 << 2 | 1 << 17);
            assert_eq!(has_perk(&mut host, cx, me, &reload), Ok(Value::Int(1)));
            assert_eq!(has_perk(&mut host, cx, me, &null), Ok(Value::Int(0)));
            unset_perk(&mut host, cx, me, &reload).unwrap();
            assert_eq!(host.cod4().clients[0].perks, 1 << 17);
            clear_perks(&mut host, cx, me, &[]).unwrap();
            assert_eq!(host.cod4().clients[0].perks, 0);
        });
    }

    #[test]
    fn set_rank_keeps_rank_and_prestige_under_256() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let (mut host, me) = cod4_host(cx);
            let i = Value::Int;
            set_rank(&mut host, cx, me, &[i(255), i(3)]).unwrap();
            set_rank(&mut host, cx, me, &[i(12)]).unwrap();
            let c = &host.cod4().clients[0];
            assert_eq!((c.rank, c.prestige), (12, 3));
            assert!(set_rank(&mut host, cx, me, &[i(256)]).is_err());
            assert!(set_rank(&mut host, cx, me, &[i(-1)]).is_err());
            assert!(set_rank(&mut host, cx, me, &[i(40), i(256)]).is_err());
            let c = &host.cod4().clients[0];
            assert_eq!((c.rank, c.prestige), (12, 3));
        });
    }

    #[test]
    fn set_client_dvars_pairs_its_arguments() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let (mut host, me) = cod4_host(cx);
            let a = [
                Value::String(cx.intern_exact("cg_hudGrenadeIconHeight")),
                Value::Int(25),
                Value::String(cx.intern_exact("ui_x")),
                Value::String(cx.intern_exact("say \"hi\"")),
            ];
            set_client_dvars(&mut host, cx, me, &a).unwrap();
            assert!(set_client_dvars(&mut host, cx, me, &a[..3]).is_err());
            let key = [a[0], Value::Localized(cx.intern_exact("MP_KEY"))];
            assert!(
                set_client_dvars(&mut host, cx, me, &key).is_err(),
                "a localized value"
            );
            let sent: Vec<&str> = host.client_commands.iter().map(|c| c.1.as_str()).collect();
            assert_eq!(sent, ["v cg_hudGrenadeIconHeight \"25\" ui_x \"say 'hi'\""]);
        });
    }

    #[test]
    fn set_action_slot_takes_its_four_slots_and_options() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let (mut host, me) = cod4_host(cx);
            let m16 = super::super::cod4::register_weapon(&mut host, "m16_mp").unwrap();
            let v = |cx: &mut Cx, t: &str| Value::String(cx.intern_exact(t));
            let (weapon, alt, night, none) = (
                v(cx, "weapon"),
                v(cx, "altMode"),
                v(cx, "nightvision"),
                v(cx, ""),
            );
            let (gun, nope, odd) = (v(cx, "m16_mp"), v(cx, "nope_mp"), v(cx, "zoom"));
            let i = Value::Int;
            set_action_slot(&mut host, cx, me, &[i(1), night]).unwrap();
            set_action_slot(&mut host, cx, me, &[i(2), alt]).unwrap();
            set_action_slot(&mut host, cx, me, &[i(4), weapon, gun]).unwrap();
            let l = &host.cod4().clients[0].loadout;
            assert_eq!(l.action_slot_type[..], [3, 2, 0, 1]);
            assert_eq!(l.action_slot_param[3], m16 as u32);
            set_action_slot(&mut host, cx, me, &[i(1), none]).unwrap();
            assert_eq!(host.cod4().clients[0].loadout.action_slot_type[0], 0);
            for bad in [
                vec![i(0), night],
                vec![i(5), night],
                vec![i(3), weapon, nope],
                vec![i(3), odd],
            ] {
                assert!(set_action_slot(&mut host, cx, me, &bad).is_err(), "{bad:?}");
            }
        });
    }
}
