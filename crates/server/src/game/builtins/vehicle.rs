//! United Offensive's vehicle builtins: the 31 methods `ScriptVehicle_GetMethod`
//! (game.mp.uo 0x8df6e) adds at 0xaec80, `precacheVehicle` and
//! `getNumVehicles`, and the entity methods the stock vehicle scripts call
//! (`spawnDuplicate`, `verifyPosition`, `doDamage`, ...)
//! (docs/research/coduo-vehicles.md 13). UO MP hands a script no vehicle
//! node, so the path methods (`attachPath` .. `resumeSpeed`) only check
//! their arguments and raise their errors (17).

use super::args::as_float;
use super::entity::entity_receiver;
use crate::game::host::GameHost;
use crate::game::vehicle::{Gun, Jolt, TurretTarget};
use vcod_gsc::{Cx, EntId, ErrorKind, Host, Target, Value};

use super::Builtin;

pub const NAMES: &[(&str, Builtin)] = &[
    ("attachpath", attach_path),
    ("startpath", start_path),
    ("setswitchnode", set_switch_node),
    ("setwaitnode", set_wait_node),
    ("setwaitspeed", set_wait_speed),
    ("setspeed", set_speed),
    ("resumespeed", resume_speed),
    ("freevehicle", free_vehicle),
    ("precachevehicle", precache_vehicle),
    ("getnumvehicles", get_num_vehicles),
    ("joltbody", jolt_body),
    ("getwheelsurface", get_wheel_surface),
    ("getspeedmph", get_speed_mph),
    ("getvehicleowner", get_vehicle_owner),
    ("startenginesound", start_engine_sound),
    ("stopenginesound", stop_engine_sound),
    ("makevehicleusable", make_vehicle_usable),
    ("makevehicleunusable", make_vehicle_unusable),
    ("addvehicletocompass", add_vehicle_to_compass),
    ("removevehiclefromcompass", remove_vehicle_from_compass),
    ("setturrettargetvec", set_turret_target_vec),
    ("setturrettargetent", set_turret_target_ent),
    ("clearturrettarget", clear_turret_target),
    ("fireturret", fire_turret),
    ("firealtturret", fire_alt_turret),
    ("firegunner", fire_gunner),
    ("isturretready", is_turret_ready),
    ("get_fire_time", get_fire_time),
    ("getaltheat", get_alt_heat),
    ("getgunnerheat", get_gunner_heat),
    ("getaltoverheating", get_alt_overheating),
    ("getgunneroverheating", get_gunner_overheating),
    ("getdismountspot", get_dismount_spot),
    ("spawnduplicate", spawn_duplicate),
    ("unlinkfromworld", unlink_from_world),
    ("linkintoworld", link_into_world),
    ("verifyposition", verify_position),
    ("clearvehicleposition", clear_vehicle_position),
];

/// `fn_7c280`: the receiver must be a `script_vehicle` with a record.
fn vehicle(host: &GameHost, recv: Option<Target>) -> Result<EntId, ErrorKind> {
    let id = entity_receiver(recv)?;
    if host.vehicles.live.contains_key(&id) {
        Ok(id)
    } else {
        Err(ErrorKind::Custom("entity is not a script_vehicle".into()))
    }
}

/// `precacheVehicle(type)` (0x8b51c): `RegisterItem` on the three guns,
/// only while the level initializes.
fn precache_vehicle(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    if !host.initializing {
        return Err(ErrorKind::Custom(
            "precacheVehicle must be called before any wait statements in the level script".into(),
        ));
    }
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("precacheVehicle takes a vehicle type"));
    };
    let name = cx.resolve(*name).to_string();
    let Some(i) = host.vehicles.infos.find(&name) else {
        return Err(ErrorKind::Custom(format!(
            "Cannot find vehicle info for [{name}]"
        )));
    };
    let info = &host.vehicles.infos.list[i];
    let guns = [
        info.turret_weapon.clone(),
        info.turret_alt_weapon.clone(),
        info.gunner_weapon.clone(),
    ];
    for g in guns.iter().filter(|g| !g.is_empty()) {
        host.register_item(&g.to_ascii_lowercase())?;
    }
    Ok(Value::Undefined)
}

/// `getNumVehicles()`: the live vehicles.
fn get_num_vehicles(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Int(host.vehicles.live.len() as i32))
}

/// `joltBody(point, force [, speedFrac, decel])` (0x8e5dc).
fn jolt_body(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    let (Some(Value::Vector(from)), Some(force)) = (args.first(), args.get(1).and_then(as_float))
    else {
        return Err(ErrorKind::BadType("joltBody takes a point and a force"));
    };
    let speed_frac = args.get(2).and_then(as_float).unwrap_or(0.0);
    if !(0.0..=1.0).contains(&speed_frac) {
        return Err(ErrorKind::Custom(
            "speed fraction must be from 0 to 1".into(),
        ));
    }
    let decel = args.get(3).and_then(as_float).unwrap_or(0.0) * crate::game::vehicle::info::MPH;
    if decel < 0.0 {
        return Err(ErrorKind::Custom("deceleration must be positive".into()));
    }
    if let Some(v) = host.vehicles.live.get_mut(&id) {
        v.jolts.push(Jolt {
            from: *from,
            force,
            speed_frac,
            decel,
        });
    }
    Ok(Value::Undefined)
}

/// The wheel names `getWheelSurface` takes, in `tag_wheel_*` order
/// (scr_const 0x88..0x92).
const WHEELS: [&str; 6] = [
    "front_left",
    "front_right",
    "back_left",
    "back_right",
    "middle_left",
    "middle_right",
];

/// `getWheelSurface(name)` (0x8e7c1): the surface type the wheel's last
/// suspension trace stored (`rec+0x158`), `"none"` for 0. A dedicated
/// server's `trap_SurfaceTypeToName` answers `"default"` for any other
/// (coduo-vehicles.md 17).
fn get_wheel_surface(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    // `Scr_GetConstString(0)` reads the name ahead of the kind test; a
    // number reads as its text and names no wheel.
    let name = match args.first() {
        Some(Value::String(s)) => Some(cx.resolve(*s).to_string()),
        Some(Value::Int(_) | Value::Float(_)) => None,
        _ => return Err(ErrorKind::BadType("getWheelSurface takes a wheel name")),
    };
    let v = &host.vehicles.live[&id];
    let info = host.vehicles.info_of(v);
    let four = info.kind == crate::game::vehicle::info::KIND_FOUR_WHEEL;
    if !four && info.kind != crate::game::vehicle::info::KIND_TANK {
        return Err(ErrorKind::Custom(format!(
            "Vehicle type [{}] has no wheels",
            info.name
        )));
    }
    let Some(i) = name.and_then(|n| WHEELS.iter().position(|w| *w == n)) else {
        return Err(ErrorKind::Custom(
            "Valid wheel names are: [front_left, front_right, back_left, back_right, middle_left, middle_right]"
                .into(),
        ));
    };
    if four && i > 3 {
        return Err(ErrorKind::Custom("Vehicle has no middle wheels".into()));
    }
    let surface = if v.phys.s.wheel_surface[i] == 0.0 {
        "none"
    } else {
        "default"
    };
    Ok(Value::String(cx.intern_exact(surface)))
}

/// `getSpeedMPH()` (0x8e97f): `speed` over 17.6.
fn get_speed_mph(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    let speed = cx.intern_folded("speed");
    let s = match host.get_field(cx, id, speed) {
        Value::Float(f) => f,
        Value::Int(i) => i as f32,
        _ => 0.0,
    };
    Ok(Value::Float(s / crate::game::vehicle::info::MPH))
}

/// `getVehicleOwner()` (0x8e9cb): the driver, or nothing.
fn get_vehicle_owner(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    let driver = host.vehicles.live[&id].seats[1];
    Ok(driver
        .and_then(|slot| host.ents.handle(slot as u32))
        .map_or(Value::Undefined, Value::Entity))
}

fn set_engine(host: &mut GameHost, recv: Option<Target>, on: bool) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    host.vehicles.live.get_mut(&id).unwrap().engine_on = on;
    Ok(Value::Undefined)
}

fn start_engine_sound(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_engine(host, recv, true)
}

fn stop_engine_sound(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_engine(host, recv, false)
}

/// `makeVehicleUsable()` (0x8ea21): contents and spawnflags gain the use bit.
fn make_vehicle_usable(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    let v = host.vehicles.live.get_mut(&id).unwrap();
    v.contents |= crate::game::vehicle::CONTENTS_USABLE;
    Ok(Value::Undefined)
}

/// `makeVehicleUnusable()` (0x8ea63): refused while driven.
fn make_vehicle_unusable(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    let v = host.vehicles.live.get_mut(&id).unwrap();
    if v.seats[1].is_some() {
        return Err(ErrorKind::Custom("Vehicle is already in use".into()));
    }
    v.contents &= !crate::game::vehicle::CONTENTS_USABLE;
    Ok(Value::Undefined)
}

fn set_compass(host: &mut GameHost, recv: Option<Target>, on: bool) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    host.vehicles.live.get_mut(&id).unwrap().on_compass = on;
    Ok(Value::Undefined)
}

fn add_vehicle_to_compass(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_compass(host, recv, true)
}

fn remove_vehicle_from_compass(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_compass(host, recv, false)
}

/// The turret methods' shared health check.
fn living_vehicle(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
) -> Result<EntId, ErrorKind> {
    let id = vehicle(host, recv)?;
    if health_of(host, cx, id) <= 0 {
        return Err(ErrorKind::Custom(
            "Vehicle must have health to control the turret".into(),
        ));
    }
    Ok(id)
}

pub(crate) fn health_of(host: &mut GameHost, cx: &mut Cx, id: EntId) -> i32 {
    let health = cx.intern_folded("health");
    match host.get_field(cx, id, health) {
        Value::Int(h) => h,
        Value::Float(f) => f as i32,
        _ => 0,
    }
}

fn set_turret_target_vec(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = living_vehicle(host, cx, recv)?;
    let Some(Value::Vector(p)) = args.first() else {
        return Err(ErrorKind::BadType("setTurretTargetVec takes a vector"));
    };
    host.vehicles.live.get_mut(&id).unwrap().target = Some(TurretTarget::Point(*p));
    Ok(Value::Undefined)
}

fn set_turret_target_ent(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = living_vehicle(host, cx, recv)?;
    let Some(Value::Entity(e)) = args.first() else {
        return Err(ErrorKind::BadType("setTurretTargetEnt takes an entity"));
    };
    let offset = match args.get(1) {
        Some(Value::Vector(o)) => *o,
        _ => [0.0; 3],
    };
    host.vehicles.live.get_mut(&id).unwrap().target = Some(TurretTarget::Entity(*e, offset));
    Ok(Value::Undefined)
}

fn clear_turret_target(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    host.vehicles.live.get_mut(&id).unwrap().target = None;
    Ok(Value::Undefined)
}

/// The three fire methods (`CMD_VEH_FireTurret` 0x8ee02,
/// `CMD_VEH_FireAltTurret` 0x8f57e, `G_VEH_FireGunner` 0x8fc7a): a shell
/// gun spawns its shell inside the call; a bullet gun queues the shot for
/// the server, which traces it against the bodies.
fn fire(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    gun: Gun,
) -> Result<Value, ErrorKind> {
    let id = living_vehicle(host, cx, recv)?;
    if crate::game::vehicle::fire::fires_shell(host, id, gun) {
        if let Some(shot) = crate::game::vehicle::fire::prepare(host, cx, id, gun) {
            crate::game::vehicle::fire::launch_shell(host, cx, &shot);
        }
    } else {
        host.vehicles.fire_ops.push((id, gun));
    }
    Ok(Value::Undefined)
}

fn fire_turret(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    fire(host, cx, recv, Gun::Main)
}

fn fire_alt_turret(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    fire(host, cx, recv, Gun::Alt)
}

fn fire_gunner(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    fire(host, cx, recv, Gun::Gunner)
}

/// `isTurretReady()` (0x901db) and `get_fire_time()` (0x90255): only on a
/// driven vehicle.
fn driven_timer(host: &GameHost, recv: Option<Target>) -> Result<i32, ErrorKind> {
    let id = vehicle(host, recv)?;
    let v = &host.vehicles.live[&id];
    if !v.driven {
        return Err(ErrorKind::Custom("Vehicle is not player driven".into()));
    }
    Ok(v.guns.timers[0])
}

fn is_turret_ready(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Int(i32::from(driven_timer(host, recv)? < 1)))
}

fn get_fire_time(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Int(driven_timer(host, recv)?))
}

fn guns(host: &GameHost, recv: Option<Target>) -> Result<crate::game::vehicle::Guns, ErrorKind> {
    let id = vehicle(host, recv)?;
    Ok(host.vehicles.live[&id].guns)
}

fn get_alt_heat(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Float(guns(host, recv)?.heat[0]))
}

fn get_gunner_heat(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Float(guns(host, recv)?.heat[1]))
}

fn get_alt_overheating(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Int(i32::from(guns(host, recv)?.overheating[0])))
}

fn get_gunner_overheating(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Int(i32::from(guns(host, recv)?.overheating[1])))
}

/// `getDismountSpot()` (0x903c6): the dismount search from the vehicle's
/// own origin; the origin when it finds nothing.
fn get_dismount_spot(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    let origin = host.vec_field(cx, id, "origin").to_array();
    let spot = crate::game::vehicle::dismount_spot(
        host,
        id,
        origin,
        ([-15.0, -15.0, 15.0], [15.0, 15.0, 70.0]),
        None,
        None,
    );
    Ok(Value::Vector(spot.unwrap_or(origin)))
}

/// `spawnDuplicate()` (0x6e2c4): the spawn re-run on the backed-up spawn
/// vars, a fresh entity, its collmap paired at once.
fn spawn_duplicate(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    let Some(vars) = host.vehicles.live.get(&id).map(|v| v.spawn_vars.clone()) else {
        return Err(ErrorKind::Custom(
            "spawnduplicate: entity has no spawn vars".into(),
        ));
    };
    let dup = crate::game::spawn::spawn_from_vars(host, cx, &vars)?;
    Ok(Value::Entity(dup))
}

/// `unlinkFromWorld()` (0x69286) and `linkIntoWorld()` (0x692b7):
/// `trap_UnlinkEntity`, `trap_LinkEntity`.
fn unlink_from_world(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    crate::game::vehicle::set_linked(host, cx, id, false);
    Ok(Value::Undefined)
}

fn link_into_world(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    crate::game::vehicle::set_linked(host, cx, id, true);
    Ok(Value::Undefined)
}

/// `verifyPosition([reset])` (0x692e8) on a vehicle; the reset and any other
/// entity's trace are not ported (coduo-vehicles.md 16).
fn verify_position(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    let clear = crate::game::vehicle::position_clear(host, cx, id);
    Ok(Value::Int(i32::from(clear)))
}

/// `clearVehiclePosition()` (0x6950e): whatever stands in the vehicle's box
/// (mask 0x4000100: corpses and dropped items) is deleted as `delete()`
/// does it: notified `death` with itself, unlinked and freed 100 ms on (a
/// dead player's corpse link is only notified).
fn clear_vehicle_position(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    for e in crate::game::vehicle::clutter_in_box(host, cx, id) {
        crate::game::builtins::entity::delete(host, cx, Some(Target::Entity(e)), &[])?;
    }
    Ok(Value::Undefined)
}

/// `GScr_GetVehicleNodeIndex` (0x9836c): a node is a class-2 object, and
/// only `getVehicleNode`, `getVehicleNodeArray` and `getAllVehicleNodes`
/// (0x984d2..0x98726) make one. UO MP registers none of the three, so an
/// entity is never a node and anything else is not an entity
/// (coduo-vehicles.md 17).
fn vehicle_node(args: &[Value], i: usize) -> ErrorKind {
    match args.get(i) {
        Some(Value::Entity(_)) => ErrorKind::Custom("Not a vehicle node".into()),
        _ => ErrorKind::BadType("not an entity"),
    }
}

/// `ent+0x17e == 2` (`CMD_VEH_*`'s shared test): a player has driven it.
fn path_usable(host: &GameHost, id: EntId) -> Result<(), ErrorKind> {
    if host.vehicles.live[&id].driven {
        return Err(ErrorKind::Custom(
            "Vehicle is invalid on path after it's been used".into(),
        ));
    }
    Ok(())
}

fn mph_arg(args: &[Value], i: usize) -> Result<f32, ErrorKind> {
    args.get(i)
        .and_then(as_float)
        .map(|x| x * crate::game::vehicle::info::MPH)
        .ok_or(ErrorKind::BadType("vehicle speeds take a number"))
}

/// `attachPath(node)` (0x8dfe9): the node is read ahead of the use test.
fn attach_path(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    vehicle(host, recv)?;
    Err(vehicle_node(args, 0))
}

/// `startPath()` (0x8e21c): no node was ever attached.
fn start_path(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    path_usable(host, id)?;
    Err(ErrorKind::Custom(
        "Can't start path on a vehicle that hasn't been attached".into(),
    ))
}

/// `setSwitchNode(from, to)` (0x8e299): both nodes ahead of the use test.
fn set_switch_node(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    vehicle(host, recv)?;
    Err(vehicle_node(args, 0))
}

/// `setWaitNode(node)` (0x8e328): the use test, then the node.
fn set_wait_node(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    path_usable(host, id)?;
    Err(vehicle_node(args, 0))
}

/// `setWaitSpeed(mph)` (0x8e394): stores `rec+0x23c`, which only the path
/// think (0x88561) reads.
fn set_wait_speed(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    path_usable(host, id)?;
    if mph_arg(args, 0)? < 0.0 {
        return Err(ErrorKind::Custom(
            "Cannot have a negative wait speed on a vehicle".into(),
        ));
    }
    Ok(Value::Undefined)
}

/// `setSpeed(mph, accel)` (0x8e435): stores `rec+0x274..0x27c` for the
/// path think alone, both read ahead of either test.
fn set_speed(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    path_usable(host, id)?;
    let (speed, accel) = (mph_arg(args, 0)?, mph_arg(args, 1)?);
    if speed < 0.0 {
        return Err(ErrorKind::Custom(
            "Cannot set negative speed on vehicle".into(),
        ));
    }
    if accel < 0.0 {
        return Err(ErrorKind::Custom(
            "Cannot set negative acceleration on vehicle".into(),
        ));
    }
    Ok(Value::Undefined)
}

/// `resumeSpeed(accel)` (0x8e52e): as `setSpeed`'s second half.
fn resume_speed(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    path_usable(host, id)?;
    if mph_arg(args, 0)? < 0.0 {
        return Err(ErrorKind::Custom(
            "Cannot set negative acceleration on vehicle".into(),
        ));
    }
    Ok(Value::Undefined)
}

/// `freeVehicle()` (0x8e72f): `G_FreeVehicle`, then the entity stays as
/// `eType` 13 `script_vehicle_corpse`, notified `death` and handed a new
/// script object (coduo-vehicles.md 17).
fn free_vehicle(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = vehicle(host, recv)?;
    crate::game::vehicle::free_to_corpse(host, cx, id);
    Ok(Value::Undefined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::vehicle::Vehicle;
    use crate::game::vehicle::info::VehicleInfo;
    use vcod_gsc::Vm;

    fn uo() -> (Vm, GameHost) {
        let mut host = GameHost::new(&crate::game::profile::COD1_UO, vec![String::new(); 2048]);
        host.vehicles
            .infos
            .list
            .push(std::rc::Rc::new(VehicleInfo::default()));
        (Vm::new(), host)
    }

    /// A live vehicle record on a fresh entity, its receiver.
    fn vehicle_on(host: &mut GameHost, cx: &mut Cx) -> Option<Target> {
        let id = host.ents.spawn(cx).unwrap();
        host.vehicles.slots[0] = Some(id);
        host.vehicles.live.insert(id, Vehicle::for_test(0));
        Some(Target::Entity(id))
    }

    fn message(r: Result<Value, ErrorKind>) -> String {
        match r {
            Err(ErrorKind::Custom(m)) => m,
            Err(ErrorKind::BadType(m)) => format!("type: {m}"),
            other => panic!("{other:?}"),
        }
    }

    /// `verifyPosition`'s box on a hull 140 square and 100 high: 160.8 to
    /// each side, 32 below it and 168 above (coduo-vehicles.md 16).
    #[test]
    fn a_vehicle_s_spot_is_free_once_nobody_stands_in_the_padded_box() {
        const BODY: i32 = 0x2000000;
        const COLLMAP: i32 = 0x800000;
        let (mut vm, mut host) = uo();
        host.vehicles.infos.list[0] = std::rc::Rc::new(VehicleInfo {
            mins: [-70.0, -70.0, 0.0],
            maxs: [70.0, 70.0, 100.0],
            ..VehicleInfo::default()
        });
        vm.with_cx(|cx| {
            let v = vehicle_on(&mut host, cx);
            let own = entity_receiver(v).unwrap().0;
            let hull = ([-70.0, -70.0, 0.0], [70.0, 70.0, 100.0]);
            let player = ([-15.0, -15.0, 0.0], [15.0, 15.0, 70.0]);
            for (case, ent, at, (mins, maxs), contents, clear) in [
                ("its own link", own, [0.0; 3], hull, COLLMAP, 1),
                ("a player at 170", 0, [170.0, 0.0, 0.0], player, BODY, 0),
                ("a player at 180", 0, [180.0, 0.0, 0.0], player, BODY, 1),
                ("a player 90 below", 0, [0.0, 0.0, -90.0], player, BODY, 0),
                ("a player 110 below", 0, [0.0, 0.0, -110.0], player, BODY, 1),
                ("a corpse", 0, [0.0; 3], player, 0x4000000, 1),
                ("a hull at 220", 900, [220.0, 0.0, 0.0], hull, COLLMAP, 0),
                ("a hull at 240", 900, [240.0, 0.0, 0.0], hull, COLLMAP, 1),
            ] {
                let link = crate::area::Link::boxed(at, mins, maxs, contents);
                host.area.link(ent, &link);
                let got = verify_position(&mut host, cx, v, &[]).unwrap();
                assert_eq!(got, Value::Int(clear), "{case}");
                host.area.unlink(ent);
            }
        });
    }

    /// The path methods' order (coduo-vehicles.md 17): `attachPath` and
    /// `setSwitchNode` read the node before the use test, `setWaitNode`
    /// and the speeds test use first; a driven vehicle tells them apart.
    #[test]
    fn the_path_methods_raise_in_retail_s_order() {
        let (mut vm, mut host) = uo();
        vm.with_cx(|cx| {
            let v = vehicle_on(&mut host, cx);
            let node = Value::Entity(host.ents.spawn(cx).unwrap());
            let n = |r| message(r);
            assert_eq!(
                n(attach_path(&mut host, cx, v, &[node])),
                "Not a vehicle node"
            );
            assert_eq!(
                n(attach_path(&mut host, cx, v, &[Value::Int(1)])),
                "type: not an entity"
            );
            assert_eq!(
                n(start_path(&mut host, cx, v, &[])),
                "Can't start path on a vehicle that hasn't been attached"
            );
            assert!(set_wait_speed(&mut host, cx, v, &[Value::Int(5)]).is_ok());
            assert_eq!(
                n(set_speed(
                    &mut host,
                    cx,
                    v,
                    &[Value::Int(5), Value::Int(-1)]
                )),
                "Cannot set negative acceleration on vehicle"
            );
            let Some(Target::Entity(id)) = v else {
                unreachable!()
            };
            host.vehicles.live.get_mut(&id).unwrap().driven = true;
            let used = "Vehicle is invalid on path after it's been used";
            assert_eq!(
                n(attach_path(&mut host, cx, v, &[node])),
                "Not a vehicle node"
            );
            assert_eq!(
                n(set_switch_node(&mut host, cx, v, &[node, node])),
                "Not a vehicle node"
            );
            assert_eq!(n(set_wait_node(&mut host, cx, v, &[node])), used);
            assert_eq!(n(start_path(&mut host, cx, v, &[])), used);
            assert_eq!(n(set_wait_speed(&mut host, cx, v, &[Value::Int(-5)])), used);
            assert_eq!(n(resume_speed(&mut host, cx, v, &[Value::Int(-5)])), used);
            // A receiver with no vehicle record fails before any of it.
            let other = Some(Target::Entity(host.ents.spawn(cx).unwrap()));
            assert_eq!(
                n(attach_path(&mut host, cx, other, &[node])),
                "entity is not a script_vehicle"
            );
        });
    }

    /// `joltBody`'s speed fraction is held to 0..1 and its deceleration to
    /// 0 or more, in mph; a good jolt queues for the step.
    #[test]
    fn jolt_body_checks_its_fraction_and_deceleration() {
        let (mut vm, mut host) = uo();
        vm.with_cx(|cx| {
            let v = vehicle_on(&mut host, cx);
            let at = Value::Vector([1.0, 2.0, 3.0]);
            let jolt = |host: &mut GameHost, cx: &mut Cx, frac: f32, decel: f32| {
                jolt_body(
                    host,
                    cx,
                    v,
                    &[at, Value::Int(100), Value::Float(frac), Value::Float(decel)],
                )
            };
            assert!(jolt(&mut host, cx, 1.5, 0.0).is_err());
            assert!(jolt(&mut host, cx, 0.5, -1.0).is_err());
            jolt(&mut host, cx, 0.5, 2.0).unwrap();
            let Some(Target::Entity(id)) = v else {
                unreachable!()
            };
            let j = &host.vehicles.live[&id].jolts;
            assert_eq!(j.len(), 1);
            assert_eq!(
                (j[0].speed_frac, j[0].decel),
                (0.5, 2.0 * crate::game::vehicle::info::MPH)
            );
        });
    }

    /// `makeVehicleUnusable` is refused while a driver sits in seat 1.
    #[test]
    fn a_driven_vehicle_cannot_be_made_unusable() {
        let (mut vm, mut host) = uo();
        vm.with_cx(|cx| {
            let v = vehicle_on(&mut host, cx);
            make_vehicle_usable(&mut host, cx, v, &[]).unwrap();
            let Some(Target::Entity(id)) = v else {
                unreachable!()
            };
            let usable = crate::game::vehicle::CONTENTS_USABLE;
            host.vehicles.live.get_mut(&id).unwrap().seats[1] = Some(2);
            assert!(make_vehicle_unusable(&mut host, cx, v, &[]).is_err());
            assert_ne!(host.vehicles.live[&id].contents & usable, 0);
            host.vehicles.live.get_mut(&id).unwrap().seats[1] = None;
            make_vehicle_unusable(&mut host, cx, v, &[]).unwrap();
            assert_eq!(host.vehicles.live[&id].contents & usable, 0);
        });
    }
}
