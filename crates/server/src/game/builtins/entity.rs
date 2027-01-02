//! Entity builtins the map-load and spawn paths reach: lookup, spawn (both
//! the map-entity form and `ClientSpawn`), delete, visibility/solidity and
//! setModel. [`NAMES`] joins every game's set through
//! `builtins::set::implementations`.

use crate::configstrings::CsRange;
use crate::follow::SessionState;
use crate::game::entity::{FIRST_HUD_ELEM, ThinkFn};
use crate::game::host::{GameHost, LinkOp, SimOp, SpawnMode, SpawnRequest};
use crate::game::profile::DeleteFrees;
use crate::game::slot::ClientSlot;
use crate::game::trigger::{PLAYER_MAXS, PLAYER_MINS};
use crate::server::MAX_CLIENTS;
use glam::Vec3;
use std::rc::Rc;
use vcod_common::net::flags::Team;
use vcod_gsc::{ArrayKey, Cx, EntId, ErrorKind, Host, Target, Value};

/// The `delete` method (0x5da14) sets `think = G_FreeEntity` at `level.time + 100` rather than
/// freeing on the spot (object model doc 14; combat doc 14.7.2).
const DELETE_DEFER_MS: i32 = 100;

use super::{Builtin, Recv, Ret};

pub const NAMES: &[(&str, Builtin)] = &[
    ("getent", get_ent),
    ("getentarray", get_ent_array),
    ("spawn", spawn),
    ("spawnstruct", spawn_struct),
    ("getentbynum", get_ent_by_num),
    ("worldentnumber", |_, _, _, _| {
        Ok(Value::Int(
            vcod_common::net::protocol::ENTITYNUM_WORLD as i32,
        ))
    }),
    ("isplayernumber", is_player_number),
    ("getteamplayersalive", get_team_players_alive),
    ("getstarttime", |h, _, _, _| Ok(Value::Int(h.start_time_ms))),
    ("geteye", get_eye),
    ("localtoworldcoords", local_to_world_coords),
    ("delete", delete),
    ("show", show),
    ("hide", hide),
    ("solid", solid),
    ("notsolid", not_solid),
    ("setmodel", set_model),
    ("getorigin", get_origin),
    ("getentitynumber", get_entity_number),
    ("isplayer", is_player),
    ("isalive", is_alive),
    ("isdefined", is_defined),
    ("istouching", is_touching),
    ("placespawnpoint", place_spawnpoint),
    ("linkto", link_to),
    ("unlink", unlink),
    ("enablelinkto", enable_link_to),
    ("enablegrenadetouchdamage", enable_grenade_touch_damage),
    ("disablegrenadetouchdamage", disable_grenade_touch_damage),
    ("disablegrenadebounce", disable_grenade_bounce),
    ("enablegrenadebounce", enable_grenade_bounce),
    ("sethintstring", set_hint_string),
    ("setcursorhint", set_cursor_hint),
    ("useby", use_by),
];

/// `getEntArray`'s equality: a string field compares with the text of the value asked for
/// (`Scr_GetConstString`).
fn values_match(cx: &Cx, field: Value, want: Value) -> bool {
    match field {
        Value::String(x) => cx.as_string(want).is_some_and(|w| w == cx.resolve(x)),
        _ => field == want,
    }
}

/// The receiver of an entity method; anything else is a type error.
pub(crate) fn entity_receiver(recv: Recv) -> Result<EntId, ErrorKind> {
    match recv {
        Some(Target::Entity(id)) => Ok(id),
        _ => Err(ErrorKind::BadType("needs an entity receiver")),
    }
}

/// `getEntByNum(n)` (0x5d0a0): undefined past 1023 and for a free slot.
fn get_ent_by_num(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let n = super::args::int(cx, args.first(), "getEntByNum takes a number")?;
    let id = u32::try_from(n).ok().and_then(|n| host.ents.handle(n));
    let id = id.filter(|id| id.0 < FIRST_HUD_ELEM);
    Ok(id.map_or(Value::Undefined, Value::Entity))
}

/// `isPlayerNumber(n)` (0x5f030): whether `n` is one of the 64 client numbers, taken or not.
fn is_player_number(_: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let n = super::args::int(cx, args.first(), "isPlayerNumber takes a number")?;
    Ok(Value::Int((0..MAX_CLIENTS as i32).contains(&n).into()))
}

/// `getTeamPlayersAlive(team)` (0x5f258): the clients of `allies` or `axis` with health.
fn get_team_players_alive(host: &mut GameHost, cx: &mut Cx, _: Recv, args: &[Value]) -> Ret {
    let name = super::args::string(cx, args.first(), "getTeamPlayersAlive takes a team")?;
    let team = Team::from_script(&name).filter(|t| matches!(t, Team::Allies | Team::Axis));
    if team.is_none() {
        return Err(ErrorKind::Custom(format!(
            "Illegal team string '{name}'. Must be allies, or axis."
        )));
    }
    let mut slots = host.client_slots();
    slots.retain(|s| {
        host.clients[s.index()].vitals.health > 0 && host.client_team(cx, s.index()) == team
    });
    Ok(Value::Int(slots.len() as i32))
}

/// `ent getEye()` (0x5d710, 1.5b 0x5d3b0, UO 0x68635, CoD2 0x8111b18, CoD4 0x80c2eea):
/// `r.currentOrigin` 40 up, whatever the entity and its stance.
fn get_eye(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let origin = host.vec_field(cx, entity_receiver(recv)?, "origin");
    Ok(Value::Vector((origin + Vec3::Z * 40.0).to_array()))
}

/// `ent localToWorldCoords(point)` (0x5f574): `point` turned by the entity's angles and moved to
/// its origin.
fn local_to_world_coords(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let p = super::args::vector(args.first(), "localToWorldCoords takes a vector")?;
    let (origin, angles) = (
        host.vec_field(cx, id, "origin"),
        host.vec_field(cx, id, "angles"),
    );
    let [forward, left, up] = vcod_common::x87::angles_to_axis(angles).map(|a| a.as_dvec3());
    let p = p.as_dvec3();
    let turned = (forward * p.x + left * p.y + up * p.z).as_vec3();
    Ok(Value::Vector((origin + turned).to_array()))
}

/// `trigger setHintString(message [, args...])` (0x5dd58), a `trigger_use` only
/// (cod11-gametypes-re-bel.md 4). A plain `""` clears it, retail's 0xff.
fn set_hint_string(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    if host.triggers.get(id).map(|t| t.kind) != Some(crate::game::trigger::TriggerKind::Use) {
        return Err(ErrorKind::BadType(
            "The setHintString command only works on trigger_use entities.",
        ));
    }
    let index = match args.first() {
        Some(Value::String(a)) if cx.resolve(*a).is_empty() => -1,
        _ => {
            let text = super::message::construct(host, cx, args)?;
            crate::configstrings::hint_string_alloc(
                &mut host.configstrings,
                host.allocators.layout(),
                &text,
            )
            .ok_or(ErrorKind::BadType(
                "Too many different hintstring values. Max allowed is 32 different strings",
            ))?
        }
    };
    if let Some(t) = host.triggers.get_mut(id) {
        t.hint_string = index;
    }
    Ok(Value::Undefined)
}

/// `ent setCursorHint(name)` (1.1d 0x5a0e4, 1.5b 0x5dc99, UO 0x69777, CoD2 0x81122cc, CoD4
/// 0x80c6348): the name's number in the build's list; `HINT_INHERIT`, -1, on a use trigger only.
fn set_cursor_hint(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let name = super::args::string(cx, args.first(), "setCursorHint takes a hint type")?;
    let same = |n: &str| n.eq_ignore_ascii_case(&name);
    let used = host.triggers.get(id).map(|t| t.kind);
    let hint = if used == Some(crate::game::trigger::TriggerKind::Use) && same("HINT_INHERIT") {
        -1
    } else {
        let names = host.defs.proto.cursor_hints.names;
        let at = names.iter().position(|n| same(n)).ok_or_else(|| {
            let valid = names.join(", ");
            ErrorKind::Custom(format!(
                "{name} is not a valid hint type. Valid ones: {valid}"
            ))
        })?;
        at as i32 + 1
    };
    if let Some(e) = host.ents.get_mut(id) {
        e.cursor_hint = hint;
    }
    Ok(Value::Undefined)
}

/// `ent useBy(user)` (1.1d 0x5d774, 1.5b 0x5d413, UO 0x68698; combat doc 5.9.3): notifies
/// `"trigger"` on the spot, then calls the class's `ent->use`.
fn use_by(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let Some(&Value::Entity(user)) = args.first() else {
        return Err(ErrorKind::BadType("not an entity"));
    };
    let trigger = cx.intern_exact("trigger");
    cx.notify(Target::Entity(id), trigger, vec![Value::Entity(user)]);
    let now = host.level_time_ms;
    if let Some(life) = host.triggers.use_hurt(id, now) {
        if let Some(end) = life {
            let first = now + crate::game::entity::HURT_LIFE_FIRST_THINK_MS;
            host.ents.schedule(id, ThinkFn::HurtLife(end), first);
        }
    } else if let Some(ok) = crate::game::item::use_item(host, cx, id) {
        if !ok {
            return Err(ErrorKind::GameError(crate::game::teams::BAD_TEAMMASTER));
        }
    } else if !crate::game::trigger::use_multi(host, id)
        && !crate::game::damage_trigger::use_trigger(host, cx, id, user)
        && !crate::game::mover::door::use_binary(host, cx, id, Some(user))
        && !crate::game::mover::toggle_static(host, cx, id)
        && !crate::game::mover::use_binary(host, cx, id)
        && !crate::game::turret::use_by(host, cx, id, user)
    {
        crate::game::item::misc_spawner_use(host, cx, id);
    }
    Ok(Value::Undefined)
}

/// `getEntArray(value, key)` (`Scr_GetEntArray` 0x61980; object model doc 10), in ascending entity
/// number. The key resolves as `.name` does, radiant keys included. Without arguments it is every
/// entity in use.
pub fn get_ent_array(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    if args.is_empty() {
        let ids: Vec<EntId> = host.ents.iter_inuse().map(|(id, _)| id).collect();
        let arr = cx.new_array();
        for (n, id) in ids.into_iter().enumerate() {
            cx.set_index(arr, ArrayKey::Int(n as i32), Value::Entity(id));
        }
        return Ok(Value::Array(arr));
    }
    let usage = "getEntArray takes a value and a key";
    let &[want, key] = args else {
        return Err(ErrorKind::BadType(usage));
    };
    let lowered = super::args::string(cx, Some(&key), usage)?.to_ascii_lowercase();
    let field = cx.intern_folded(&lowered);

    // A text looked up by an engine field is answered from the walk the
    // table's last edits left (`EntArrays`).
    let memo = match want {
        Value::String(w) => host.plain_engine_slot(cx, field).map(|slot| (slot, w)),
        _ => None,
    };
    let profile = std::ptr::from_ref(host.profile) as usize;
    let stamp = |host: &GameHost, slot| (host.ents.edits(), host.ents.slot_edits(slot));
    let known = memo.and_then(|(slot, w)| {
        let at = stamp(host, slot);
        host.ent_arrays.get(at, profile, slot, cx.resolve(w))
    });
    let matched: Rc<[EntId]> = match known {
        Some(ids) => ids,
        None => {
            let ids: Vec<EntId> = host.ents.iter_inuse().map(|(id, _)| id).collect();
            let mut matched = Vec::new();
            for id in ids {
                let got = host.get_field(cx, id, field);
                if values_match(cx, got, want) {
                    matched.push(id);
                }
            }
            let matched: Rc<[EntId]> = matched.into();
            if let Some((slot, w)) = memo {
                let text = cx.resolve(w).to_string();
                let slot_edits = host.ents.slot_edits(slot);
                host.ent_arrays
                    .put(slot, &text, slot_edits, matched.clone());
            }
            matched
        }
    };
    let arr = cx.new_array();
    for (n, id) in matched.iter().enumerate() {
        cx.set_index(arr, ArrayKey::Int(n as i32), Value::Entity(*id));
    }
    Ok(Value::Array(arr))
}

/// The single-result form of `getEntArray`: `undefined` on a miss, and no unfiltered form.
pub fn get_ent(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    if args.len() != 2 {
        return Err(ErrorKind::BadType("getEnt takes a value and a key"));
    }
    let Value::Array(arr) = get_ent_array(host, cx, recv, args)? else {
        unreachable!("get_ent_array always returns an array");
    };
    if cx.array_len(arr) == 0 {
        Ok(Value::Undefined)
    } else {
        Ok(cx.get_index(arr, ArrayKey::Int(0)))
    }
}

/// Two builtins share the name: `spawn(classname, origin)` (0x5d268) and `self spawn(origin,
/// angles)` (0x455cc). The receiver tells them apart (object model doc 20).
pub fn spawn(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    match recv {
        Some(Target::Entity(id)) => client_spawn(host, cx, id, args),
        _ => spawn_entity(host, cx, args),
    }
}

/// `self spawn(origin, angles)` (0x455cc over `ClientSpawn` 0x4268c; object model doc 20). The sim
/// lives out of a builtin's reach, so its move leaves as a `SpawnRequest`. That the weapon set
/// clears here is inferred from the stock scripts' order.
fn client_spawn(host: &mut GameHost, cx: &mut Cx, id: EntId, args: &[Value]) -> Ret {
    let slot = ClientSlot::of_entity(&host.ents, id)
        .ok_or(ErrorKind::BadType("that entity is not a player"))?
        .index();
    let [Value::Vector(origin), Value::Vector(angles)] = args else {
        return Err(ErrorKind::BadType("spawn takes an origin and angles"));
    };
    let (mut origin, mut angles) = (*origin, *angles);

    let mode = match host.client_state(cx, slot) {
        Some(SessionState::Playing) => SpawnMode::Player,
        Some(SessionState::Intermission) => SpawnMode::Intermission,
        // A dead client is not simulated either, and no death goes
        // through this builtin.
        _ => SpawnMode::Spectator,
    };
    if mode == SpawnMode::Player
        && let Some(pin) = host
            .spawn_pins
            .as_ref()
            .and_then(|p| p.borrow_mut().get_mut(slot)?.pop_front().flatten())
    {
        (origin, angles) = pinned_spot(host, cx, pin);
    }

    // `ClientSpawn`'s `Scr_SetString(ent->classname, "player")` (0x4271d).
    let classname = cx.intern_folded("classname");
    let player = Value::String(cx.intern_exact("player"));
    host.set_field(cx, id, classname, player)?;
    // `ClientSpawn` runs a think before the builtin returns, so the thread reads the origin it
    // left. The sim moves in the frame's spawn pass; this is the same think on a fresh sim.
    let (moved, view_yaw, sim, touched) = spawn_think(host, cx, slot, mode, origin, angles);
    // The think's `ClientThink_real` ends in `ClientImpacts`, inside the
    // builtin.
    let touch = cx.intern_exact("touch");
    for (notified, other) in host.impacts(slot, &touched) {
        cx.notify(Target::Entity(notified), touch, vec![other]);
    }
    let c = &mut host.clients[slot];
    c.prone_cone = vcod_common::pmove::ProneCone::of(&sim.ps);
    (c.fatigue, c.ads) = (sim.ps.fatigue, sim.ps.ads_active);
    let origin_field = cx.intern_folded("origin");
    host.set_field(cx, id, origin_field, Value::Vector(moved))?;
    // `SetClientViewAngle` writes the spot's angles (0x4209f); a playing client's think leaves (0,
    // view yaw, 0) (0x405e2..0x40606; cod11-gametypes-re-bel.md 8.5).
    let read = match mode {
        SpawnMode::Player => [0.0, view_yaw, 0.0],
        _ => angles,
    };
    let angles_field = cx.intern_folded("angles");
    host.set_field(cx, id, angles_field, Value::Vector(read))?;

    host.clients[slot].weapons = crate::weapons::PlayerWeapons::default();
    if let Some(c4) = host.as_cod4_mut() {
        let state = crate::game::cod4::level::spawn_state(slot, moved, angles, mode);
        c4.clients[slot].spawned(angles, state);
    }
    // `ClientSpawn` leaves `pm_type` 0, so the next spawn's `positionWouldTelefrag` in this frame
    // sees the body.
    if mode == SpawnMode::Player {
        host.clients[slot].pm_type = 0;
    }
    // The `gclient_t` memset (0x42804) takes the client's objective copy too
    // (cod11-gametypes-re-bel.md 8.4).
    host.reset_client_objectives(slot);
    // CoD2's `ClientSpawn` stores 0x1000 in `ent->flags` (0x80f9202), in the
    // call: a `setStableMissile` after the spawn holds.
    if let Some(c2) = host.as_cod2_mut() {
        let ps = vcod_cod2::pmove::PlayerState::spawn(moved.into(), angles[1], 0);
        let c = &mut c2.clients[slot];
        c.flags = crate::game::cod2_cmds::FL_SPAWN;
        c.offhand = 0;
        c.view_angles = angles;
        c.body = (mode == SpawnMode::Player).then(|| crate::game::cod2_blast::BlastBody::of(&ps));
    }
    // The memset empties the ammo: queued, so it stays ordered with the gives that follow (object
    // model doc, "The spawn's memset and the weapon op queue").
    host.weapon_op(slot, crate::game::host::WeaponOp::TakeAll);
    host.clients[slot].life = Default::default();
    // The memset takes what the scripts queued for the old playerstate. CoD1's and CoD4's level
    // still runs a `setOrigin`, for its teleport bit.
    let cod2 = host.as_cod2().is_some();
    (host.client_sim_ops).retain_mut(|(s, op)| match op {
        _ if *s != slot => true,
        SimOp::SetOrigin { origin } if !cod2 => {
            *origin = moved;
            true
        }
        _ => false,
    });
    host.client_link_ops.retain(|(s, _)| *s != slot);
    // `ClientSpawn` stores `ent->flags` whole (1.1d 0x4276b).
    if let Some(e) = host.ents.get_mut(id) {
        e.grenades_pass = false;
    }
    // `ClientSpawn` never writes `ent->health` (combat doc 5.6): the entity keeps what it held
    // until the gametype writes it. `player_die` is the `die` pointer again (0x42753).
    let v = &mut host.clients[slot].vitals;
    v.dead = false;
    // `ClientSpawn` clears `takedamage` (0x4273c) and its own
    // `ClientEndFrame` call sets it again for a playing client.
    v.takedamage = mode == SpawnMode::Player;
    // `ClientSpawn` unlinks (0x42708) and its think links: a body in play, nothing for a spectator
    // or an intermission camera.
    host.area.unlink(slot as u32);
    let contents = if mode == SpawnMode::Player {
        vcod_common::movetrace::CONTENTS_BODY as i32
    } else {
        0
    };
    let playing = mode == SpawnMode::Player;
    // `ClientSpawn` writes the standing `playerMaxs` (0x427a5) and its think
    // copies pmove's box over it (gsc object model doc 22.3).
    host.clients[slot].height = sim.box_height();
    host.clients[slot].eye_offset = sim.eye_offset();
    host.link_client(slot, moved, host.client_box(slot), contents, playing);
    host.move_client_body(slot, playing.then_some(moved));
    host.client_spawns.push(SpawnRequest {
        slot,
        origin,
        yaw_deg: angles[1],
        angles,
        mode,
    });
    Ok(Value::Undefined)
}

/// A spawn pin's origin is a capture's `%g` print; its lost last bits steer the spawn think
/// (cod15-movement.md 4), so the spawnpoint it names lends its own origin. Its angles too where the
/// yaws agree rounded (cod4-gsc.md 9.1.1).
fn pinned_spot(
    host: &mut GameHost,
    cx: &mut Cx,
    (pin, yaw): ([f32; 3], [f32; 3]),
) -> ([f32; 3], [f32; 3]) {
    // Half a unit in the sixth significant digit.
    let near = |a: f32, b: f32| {
        let unit = 10f32.powi(b.abs().max(1e-3).log10().floor() as i32 - 5);
        (a - b).abs() <= unit * 0.5
    };
    let (field, angles) = (cx.intern_folded("origin"), cx.intern_folded("angles"));
    let ids: Vec<EntId> = host
        .ents
        .iter_inuse()
        .map(|(id, _)| id)
        .filter(|id| id.0 >= MAX_CLIENTS as u32)
        .collect();
    let mut found = ids
        .into_iter()
        .filter_map(|id| match host.get_field(cx, id, field) {
            Value::Vector(o) if (0..3).all(|i| near(o[i], pin[i])) => Some((id, o)),
            _ => None,
        });
    let (Some((id, o)), None) = (found.next(), found.next()) else {
        return (pin, yaw);
    };
    let turn = |a: f32| (f64::from(a) - f64::from(yaw[1]) + 0.5).rem_euclid(360.0);
    match host.get_field(cx, id, angles) {
        Value::Vector(a) if turn(a[1]) < 1.0 && a[0] == yaw[0] && a[2] == yaw[2] => (o, a),
        _ => (o, yaw),
    }
}

/// Where `ClientSpawn`'s think on the client's last cmd leaves a spawn at `origin` (1.5b 0x3cf35,
/// UO 0x45409; 1.1d's null cmd), the view yaw in degrees, the sim and what the move touched. The
/// spot itself with no world.
fn spawn_think(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    mode: SpawnMode,
    origin: [f32; 3],
    angles: [f32; 3],
) -> ([f32; 3], f32, crate::spectate::ClientSim, Vec<u32>) {
    let last = host.clients[slot].last_cmd;
    let yaw_deg = angles[1];
    let mut sim = crate::spectate::ClientSim::spectator(origin, yaw_deg, last.angles);
    sim.ps.rules = vcod_common::pmove::MoveRules::for_protocol(host.defs.proto);
    match mode {
        SpawnMode::Player => sim.become_player(origin, yaw_deg, last.angles),
        SpawnMode::Spectator => {
            let refused = host.clients[slot].no_spectate;
            sim.become_spectator(origin, yaw_deg, last.angles, refused)
        }
        SpawnMode::Intermission => return (origin, yaw_deg, sim, Vec::new()),
    }
    sim.set_spawn_view(angles, last.angles);
    let bodies = host.move_bodies(cx, slot);
    // CoD4's level runs its own spawn think on its 1.7 pmove
    // (`game::cod4::level`): the script reads the spot.
    let world = host
        .world
        .as_ref()
        .filter(|_| host.profile.game != vcod_common::game::Game::Cod4)
        .map(|w| vcod_common::movetrace::MoveWorld::new(&w.collision, &bodies, slot as u32));
    let moved = world.is_some();
    let (think, touched) = sim.spawn_think_on(&last, host.level_time_ms, world);
    let view = vcod_common::pmove::cmd::view_angles(think.angles, sim.delta_angles());
    let at = if moved { sim.origin() } else { origin };
    (at, view[1], sim, touched)
}

/// `spawn(classname, origin [, spawnflags [, radius, height]])` (0x5d268): a live entity with the
/// fields set, numbered after everything already in the table. An item classname makes an item
/// (`dm.gsc`'s `dropHealth` spawns `item_health`).
fn spawn_entity(host: &mut GameHost, cx: &mut Cx, args: &[Value]) -> Ret {
    const USAGE: &str = "spawn takes a classname, an origin and optional spawnflags";
    // Retail reads no argument past the flags but a `trigger_radius`'s two.
    let [cls, Value::Vector(at), more @ ..] = args else {
        return Err(ErrorKind::BadType(USAGE));
    };
    let at = *at;
    let flags = match more.first() {
        Some(flags) => super::args::int(cx, Some(flags), USAGE)?,
        None => 0,
    };
    let name = super::args::string(cx, Some(cls), USAGE)?.into_owned();
    let cls = cx.intern_exact(&name);
    let id = host.ents.spawn(cx)?;
    let cn = cx.intern_folded("classname");
    host.set_field(cx, id, cn, Value::String(cls))?;
    let og = cx.intern_folded("origin");
    host.set_field(cx, id, og, Value::Vector(at))?;
    if flags != 0 {
        let sf = cx.intern_folded("spawnflags");
        host.set_field(cx, id, sf, Value::Int(flags))?;
    }
    // `GScr_Spawn` (1.1d 0x5d308, 1.5b 0x5c9f5, UO 0x67948, CoD2 0x8111366, 1.7 0x80bf638) leaves
    // the entity behind.
    let unable = || ErrorKind::Custom(format!("unable to spawn \"{name}\" entity"));
    if host.as_cod4().is_some() {
        if let Some(weapon) = name.strip_prefix("weapon_") {
            let index = super::cod4::weapon_index(host, weapon)?.filter(|&i| i > 0);
            super::cod4::spawn_weapon(host, cx, id, index.ok_or_else(unable)?, flags & 1 != 0);
            return Ok(Value::Entity(id));
        }
    } else if let Some(index) = host.item_of_class(&name) {
        let defs = host.defs.clone();
        if let Some(item) = crate::items::item_name(&defs, index) {
            host.register_item(item)?;
        }
        // It falls from this frame's item pass, so the landing aligns the angles the script writes
        // after `spawn` returns.
        crate::game::item::spawn_in_place(host, cx, id, index, flags);
        return Ok(Value::Entity(id));
    }
    if !(host.profile.spawn.classes.iter()).any(|c| c.contains(&name.as_str())) {
        return Err(unable());
    }
    if name == "script_model" {
        crate::game::spawn::link_script_model(host, cx, id);
    } else if name == "script_brushmodel" {
        crate::game::spawn::link_script_entity(host, cx, &[], id, &name);
    } else if name == "trigger_radius" {
        use crate::game::trigger::{MULTIPLE_DEFAULT_WAIT_MS, Round, TriggerShape};
        const USAGE: &str =
            "USAGE: spawn( \"trigger_radius\", <origin>, <spawnflags>, <radius>, <height> )";
        let [_, r, h, ..] = more else {
            return Err(ErrorKind::BadType(USAGE));
        };
        let r = super::args::float(cx, Some(r), USAGE)?;
        let h = super::args::float(cx, Some(h), USAGE)?;
        let shape = TriggerShape::boxed([-r, -r, 0.0], [r, r, h]);
        host.triggers.register_round(
            id,
            shape,
            MULTIPLE_DEFAULT_WAIT_MS,
            Round {
                radius: r,
                outside: false,
            },
        );
        crate::game::trigger::link(host, cx, id, flags);
    } else if let Some(kind) = (host.profile.trigger_kind)(&name) {
        let pairs = [("spawnflags".to_string(), flags.to_string())];
        crate::game::spawn::spawn_trigger(host, cx, &pairs, id, &name, kind)?;
    } else if !crate::game::mover::door::spawn(host, cx, id, &name, &[]) {
        crate::game::mover::spawn_sine(host, cx, id, &name, None);
    }
    Ok(Value::Entity(id))
}

/// `spawnStruct()`: a bare struct, unrelated to the entity table.
pub fn spawn_struct(_host: &mut GameHost, cx: &mut Cx, _recv: Recv, _args: &[Value]) -> Ret {
    Ok(Value::Struct(cx.new_struct()))
}

/// `delete()` notifies `"death"`, unlinks the clip and frees the entity as `DeleteFrees` says. A
/// `getEntArray` still sees one whose free is `DELETE_DEFER_MS` out (object model doc 14).
pub fn delete(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let client = host.ents.get(id).is_some_and(|e| e.client.is_some());
    if client && host.profile.delete_refuses_client {
        return Err(ErrorKind::Custom("Cannot delete a client entity".into()));
    }
    let death = cx.intern_exact("death");
    cx.notify(Target::Entity(id), death, vec![Value::Entity(id)]);
    for slot in 0..host.clients.len() {
        if host.clients[slot].life.linked_to == Some(id) {
            super::super::link::release_client(host, cx, slot);
        }
    }
    unlink_and_free(host, id);
    Ok(Value::Undefined)
}

/// `delete()`'s unlink and free ([`delete`]). A client keeps his entity: its slot is the
/// connection's until the drop.
pub(crate) fn unlink_and_free(host: &mut GameHost, id: EntId) {
    link_submodel(host, id, false);
    // The unlink (0x5da81) is now; the slot's reuse waits.
    let client = host.ents.get(id).is_some_and(|e| e.client.is_some());
    if let Some(e) = host.ents.get_mut(id).filter(|_| !client) {
        e.unlinked = true;
        if let Some(i) = &mut e.item {
            i.deleted = true;
        }
        host.area.unlink(id.0);
    }
    host.unlink_world_copy(id);
    if client {
        return;
    }
    match host.profile.delete_frees {
        DeleteFrees::InCall => host.free_entity(id),
        DeleteFrees::Later => {
            let at = host.level_time_ms + DELETE_DEFER_MS;
            host.ents.schedule(id, ThinkFn::Free, at);
        }
    }
}

fn set_hidden(host: &mut GameHost, recv: Recv, mask: impl FnOnce(u64) -> u64) -> Ret {
    let id = entity_receiver(recv)?;
    let e = host
        .ents
        .get_mut(id)
        .ok_or(ErrorKind::BadType("no such entity"))?;
    e.hidden_from = mask(e.hidden_from);
    Ok(Value::Undefined)
}

/// Links or unlinks the brushes of an entity whose BSP `model` key is the `*N`
/// spelling of a BSP submodel; any other model, and any host with no map
/// loaded, is a no-op.
fn link_submodel(host: &mut GameHost, id: EntId, linked: bool) {
    let Some(n) = host.ents.get(id).and_then(|e| e.brush_model) else {
        return;
    };
    let n = n as usize;
    // Model 0 is the world clip itself: a stock `notsolid()` on a `"*0"` entity would take every
    // world brush out of every trace.
    if n == 0 {
        return;
    }
    if let Some(world) = &host.world
        && world.collision.model_linked(n) != linked
    {
        world.collision.set_model_linked(n, linked);
        host.brush_links = host.brush_links.wrapping_add(1);
    }
}

/// The wire reads the flag, the clip reads the link: a submodel's brushes are in the world only
/// through its entity (cod11-mantle.md, "A submodel's brushes are its entity's").
fn set_solid(host: &mut GameHost, cx: &mut Cx, recv: Recv, solid: bool) -> Ret {
    let id = entity_receiver(recv)?;
    let e = host
        .ents
        .get_mut(id)
        .ok_or(ErrorKind::BadType("no such entity"))?;
    e.solid = solid;
    // The `script_brushmodel` arm writes `r.contents` and links nothing
    // (0x61378, 0x612b8; combat doc 2.7).
    let brush = e
        .link
        .is_some_and(|l| l.kind == crate::game::entity::LinkKind::ScriptBrush);
    let model = e
        .link
        .is_some_and(|l| l.kind == crate::game::entity::LinkKind::ScriptModel);
    if brush {
        let contents = if solid {
            crate::game::spawn::CONTENTS_SCRIPT_BRUSHMODEL
        } else {
            0
        };
        host.set_link_contents(id, contents);
        host.list_brush4(cx, id, solid);
    }
    if model && host.profile.solid_writes_models {
        host.set_link_contents(id, if solid { 0x2080 } else { 0 });
        host.link_entity(cx, id);
    }
    link_submodel(host, id, solid);
    Ok(Value::Undefined)
}

/// `hide()`/`show()` and `solid()`/`notSolid()` flip real flags on the
/// entity, not script-struct keys: `_load.gsc` hides every exploder model
/// at load, and a hidden entity goes out with `EF_NODRAW`.
pub fn hide(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    set_hidden(host, recv, |_| u64::MAX)
}

pub fn show(host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    set_hidden(host, recv, |_| 0)
}

/// `ent showToPlayer(player)` (CoD2 0x8112178, CoD4 0x80c4252): his bit alone goes, so it shows
/// a hidden entity to him and changes nothing on one that shows.
pub fn show_to_player(host: &mut GameHost, _cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let Some(&Value::Entity(player)) = args.first() else {
        return Err(ErrorKind::BadType("not an entity"));
    };
    let Some(slot) = ClientSlot::of_entity(&host.ents, player) else {
        return Err(ErrorKind::BadType(
            "showToClient error: param must be a client entity",
        ));
    };
    set_hidden(host, recv, |mask| mask & !(1 << slot.index()))
}

pub fn solid(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    set_solid(host, cx, recv, true)
}

pub fn not_solid(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    set_solid(host, cx, recv, false)
}

/// `setModel(name)`: drops the links of children on a tag the new model lacks (`G_DObjUpdate`),
/// then links the entity under the new model's bounds (0x5db16; combat doc 14.7). 1.7's (0x80c3c6c)
/// links nothing.
pub fn set_model(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let text = super::args::string(cx, args.first(), "setModel takes a model name")?.into_owned();
    let mut name = cx.intern_exact(&text);
    // `G_SetModel` takes "" as no model and registers nothing (0x6702c). A
    // name it finds reads back as the precached spelling.
    if !text.is_empty() {
        let slot = host.allocators.index_precached(
            &mut host.configstrings,
            CsRange::Model,
            &text,
            host.initializing,
        )?;
        name = cx.intern_exact(&host.configstrings[slot]);
    }
    let field = cx.intern_folded("model");
    host.set_field(cx, id, field, Value::String(name))?;
    super::super::link::model_changed(host, cx, id);
    crate::game::spawn::turret_model_changed(host, cx, id);
    crate::game::vehicle::model_changed(host, cx, id);
    if host.as_cod4().is_some() {
        return Ok(Value::Undefined);
    }
    if id.0 < crate::server::MAX_CLIENTS as u32 {
        if let Some(link) = host.area.last_link(id.0) {
            host.area.link(id.0, &link);
        }
    } else {
        host.link_entity(cx, id);
    }
    Ok(Value::Undefined)
}

/// `getOrigin()`, the receiver's origin slot, read the way a `.origin`
/// script access is.
pub fn get_origin(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let origin = cx.intern_folded("origin");
    Ok(host.get_field(cx, id, origin))
}

/// `getEntityNumber()`. A HUD element is not a gentity, it has its own field
/// table, so asking for its entity number is a type error
/// (docs/research/cod11-gsc-object-model.md section 3).
pub fn get_entity_number(_host: &mut GameHost, _cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    if id.0 >= FIRST_HUD_ELEM {
        return Err(ErrorKind::BadType(
            "getEntityNumber on a HUD element, not a gentity",
        ));
    }
    Ok(Value::Int(id.0 as i32))
}

/// `self placeSpawnpoint()` (0x5bedc; object model doc 16): a player capsule down onto the floor,
/// resting where the third trace ends (16.3). Retail passes an entity off the second trace; ours
/// has no identity to pass.
pub fn place_spawnpoint(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    let origin_field = cx.intern_folded("origin");
    let Value::Vector(origin) = host.get_field(cx, id, origin_field) else {
        return Err(ErrorKind::BadType("a spawnpoint needs an origin"));
    };
    // No collision loaded (every unit test, and any host built without a
    // map): the entity stays where the entity lump put it.
    let Some(world) = host.world.clone() else {
        return Ok(Value::Undefined);
    };
    let (placed, solid) = placed_origin(&world.collision, origin);
    if solid {
        log::warn!(
            "gsc: spawn point entity {} is in solid at ({}, {}, {})",
            id.0,
            origin[0] as i32,
            origin[1] as i32,
            origin[2] as i32
        );
    }
    host.set_field(cx, id, origin_field, Value::Vector(placed))?;
    Ok(Value::Undefined)
}

/// Where [`place_spawnpoint`] puts a spawnpoint at `origin`, and whether the
/// spot is in solid. A gate that pins a retail spawn pick
/// (`Server::pin_spawns`) places the map's point with it.
pub fn placed_origin(
    collision: &vcod_common::collision::CollisionWorld,
    origin: [f32; 3],
) -> ([f32; 3], bool) {
    let start = Vec3::from(origin);
    let (mins, maxs) = (Vec3::from(PLAYER_MINS), Vec3::from(PLAYER_MAXS));
    let up = collision.box_trace(
        start,
        start + Vec3::new(0.0, 0.0, CEILING_CHECK),
        mins,
        maxs,
    );
    let down = collision.box_trace(
        up.endpos,
        up.endpos - Vec3::new(0.0, 0.0, DROP_DISTANCE),
        mins,
        maxs,
    );
    // The third trace tests where the spawnpoint ended up, and it shares
    // the drop's result buffer: `G_SetOrigin` (0x5c086) reads its endpoint.
    let test = collision.box_trace(down.endpos, down.endpos, mins, maxs);
    (test.endpos.into(), test.startsolid)
}

/// How far above its origin `placeSpawnpoint` looks for a ceiling, and how
/// far below the result it looks for the floor. Both measured off the
/// literals at 0x5bf45 and 0x5bf91.
const CEILING_CHECK: f32 = 128.0;
const DROP_DISTANCE: f32 = 262144.0;

/// `isPlayer(ent)`: whether `ent` is a live client's entity, retail's
/// `ent->client` read; a handle to a client who left is the VM's dead
/// entity type there and reads 0.
pub fn is_player(host: &mut GameHost, _cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    // `isPlayer` (0x5efd4) answers 0 for anything but an entity: a death with no attacker hands the
    // callbacks `undefined` (0x5cb30), and `dm.gsc` asks about it with no guard.
    let Some(Value::Entity(id)) = args.first() else {
        return Ok(Value::Int(0));
    };
    let live = host.ents.get(*id).is_some_and(|e| e.client.is_some());
    Ok(Value::Int(i32::from(live)))
}

/// `isAlive(ent)` (0x5cf8c; object model doc 23.5): 0 for a non-entity, else `health > 0`. A
/// client's health is on the host's vitals, not in the field table.
pub fn is_alive(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let Some(Value::Entity(id)) = args.first() else {
        return Ok(Value::Int(0));
    };
    let id = *id;
    let alive = match (host.ents.get(id), ClientSlot::of_entity(&host.ents, id)) {
        (_, Some(slot)) => host.clients[slot.index()].vitals.health > 0,
        (Some(_), None) => {
            let health = cx.intern_folded("health");
            matches!(host.get_field(cx, id, health), Value::Int(n) if n > 0)
        }
        (None, None) => false,
    };
    Ok(Value::Int(alive as i32))
}

/// `isDefined(x)`: false for a missing argument, `undefined` itself, and a
/// handle whose slot is free or reused, as on retail: a handle carries its
/// slot's generation (`ObjectTable`; gsc-language doc, section 9).
pub fn is_defined(host: &mut GameHost, _cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let defined = match args.first() {
        None | Some(Value::Undefined) => false,
        Some(Value::Entity(id)) => host.ents.get(*id).is_some(),
        Some(_) => true,
    };
    Ok(Value::Int(defined as i32))
}

/// `isTouching(other)`: a box (a client's capsule) against a trigger's
/// brushes, else a box overlap (`trigger::entity_contact`).
pub fn is_touching(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let a = entity_receiver(recv)?;
    let Some(Value::Entity(b)) = args.first() else {
        return Err(ErrorKind::BadType("isTouching takes an entity"));
    };
    let b = *b;
    Ok(Value::Int(
        crate::game::trigger::entity_contact(host, cx, a, b) as i32,
    ))
}

/// `self linkTo(parent [, tag [, originOffset, anglesOffset]])` (0x59cc4; object model doc 23.2),
/// through `crate::game::link`. The sim owns a client's playerstate, so his edge is queued.
pub fn link_to(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let child = entity_receiver(recv)?;
    let Some(&Value::Entity(parent)) = args.first() else {
        return Err(ErrorKind::BadType("linkTo needs an entity to link to"));
    };
    let classname = super::super::link::classname(host, cx, child);
    if !super::super::link::has_link_bit(host, child, &classname) {
        return Err(ErrorKind::Custom(format!(
            "entity (classname: '{classname}') does not currently support linkTo"
        )));
    }
    let tag = match args.get(1) {
        None => None,
        tag => Some(super::args::string(cx, tag, "linkTo's tag must be a string")?.into_owned()),
    };
    let offset = if args.len() > 2 {
        match (args.get(2), args.get(3)) {
            (Some(Value::Vector(o)), Some(Value::Vector(a))) => Some((*o, *a)),
            _ => return Err(ErrorKind::BadType("linkTo's offsets must be two vectors")),
        }
    } else {
        None
    };
    let tag = tag.as_deref();
    match ClientSlot::of_entity(&host.ents, child) {
        Some(slot) => {
            super::super::link::link_client(host, cx, child, parent, tag, offset).map(|l| {
                host.clients[slot.index()].life.linked_to = Some(parent);
                host.client_link_ops.push((slot.index(), LinkOp::Link(l)));
            })
        }
        None => super::super::link::link(host, cx, child, parent, tag, offset),
    }
    .map(|()| Value::Undefined)
    .map_err(|e| ErrorKind::Custom(e.message()))
}

/// `self unlink()` (0x5d594), `G_EntUnlink`: the entity stays where the link
/// last put it. A no-op on an unlinked entity: `G_EntUnlink` does nothing
/// without a link record.
pub fn unlink(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    if let Some(slot) = ClientSlot::of_entity(&host.ents, id) {
        super::super::link::release_client(host, cx, slot.index());
        host.client_link_ops.push((slot.index(), LinkOp::Unlink));
    } else {
        super::super::link::unlink(host, id);
    }
    Ok(Value::Undefined)
}

/// `self enableLinkTo()` (0x5d5d0, `crate::game::link::enable`).
pub fn enable_link_to(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let id = entity_receiver(recv)?;
    super::super::link::enable(host, cx, id)
        .map(|()| Value::Undefined)
        .map_err(ErrorKind::Custom)
}

/// `trigger enableGrenadeTouchDamage()` (1.1d 0x5de94, UO 0x69bd4) and its `disable` twin
/// (0x5def0), a `trigger_damage` only: the `flags` 0x8000 bit (combat doc 14.8).
pub fn enable_grenade_touch_damage(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Recv,
    _args: &[Value],
) -> Ret {
    set_grenade_touch(host, recv, true)
}

pub fn disable_grenade_touch_damage(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Recv,
    _args: &[Value],
) -> Ret {
    set_grenade_touch(host, recv, false)
}

/// `ent disableGrenadeBounce()` (1.1d 0x5df8c, UO 0x69ccb, CoD2 0x81126e8): a thrown grenade flies
/// through him or it (cod11-combat.md 12.1).
fn disable_grenade_bounce(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    set_grenades_pass(host, recv, true)
}

/// `ent enableGrenadeBounce()` (CoD2 0x81126ba).
fn enable_grenade_bounce(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    set_grenades_pass(host, recv, false)
}

fn set_grenades_pass(host: &mut GameHost, recv: Recv, pass: bool) -> Ret {
    let e = host.ents.get_mut(entity_receiver(recv)?);
    e.ok_or(ErrorKind::BadType("no such entity"))?.grenades_pass = pass;
    Ok(Value::Undefined)
}

fn set_grenade_touch(host: &mut GameHost, recv: Recv, on: bool) -> Ret {
    let id = entity_receiver(recv)?;
    match host.triggers.get_mut(id).and_then(|t| t.spec.as_mut()) {
        Some(spec) => {
            spec.grenade_touch = on;
            Ok(Value::Undefined)
        }
        None => Err(ErrorKind::Custom(
            "Currently on supported on damage triggers".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::testing::fixture;
    use crate::world::World;
    use std::rc::Rc;

    /// 0x5db16; combat doc 14.7.
    #[test]
    fn set_model_refiles_a_script_model_under_its_model_bounds() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let (mut vm, mut host) = fixture();
        host.fs = Some(Rc::new(fs));
        host.initializing = true;
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let origin = cx.intern_folded("origin");
            host.set_field(cx, e, origin, Value::Vector([100.0, 0.0, 0.0]))
                .unwrap();
            crate::game::spawn::link_script_model(&mut host, cx, e);
            assert_eq!(host.area.filed(e.0), Some(([99.0, -1.0], [101.0, 1.0])));
            let name = Value::String(cx.intern_exact("xmodel/weapon_panzerfaust_ammo"));
            set_model(&mut host, cx, Some(Target::Entity(e)), &[name]).unwrap();
            let (lo, hi) = host.area.filed(e.0).unwrap();
            assert_ne!((lo, hi), ([99.0, -1.0], [101.0, 1.0]));
            assert!(lo[0] < 100.0 && hi[0] > 100.0, "{lo:?} {hi:?}");
            // The world box stays the origin's.
            assert_eq!(host.area.last_link(e.0).unwrap().absmax, [101.0, 1.0, 1.0]);
        });
    }

    #[test]
    fn a_receiver_picks_client_spawn_and_no_receiver_the_map_entity() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 2, None).unwrap();
            let t = Some(Target::Entity(e));
            let state = cx.intern_folded("sessionstate");
            let playing = Value::String(cx.intern_exact("playing"));
            host.set_field(cx, e, state, playing).unwrap();
            host.clients[2].weapons.give(4, 3);

            let at = Value::Vector([10.0, 20.0, 30.0]);
            let angles = Value::Vector([0.0, 90.0, 0.0]);
            spawn(&mut host, cx, t, &[at, angles]).unwrap();

            assert_eq!(host.client_spawns.len(), 1);
            let s = &host.client_spawns[0];
            assert_eq!(
                (s.slot, s.origin, s.yaw_deg, s.mode),
                (2, [10.0, 20.0, 30.0], 90.0, SpawnMode::Player)
            );
            assert_eq!(
                host.clients[2].weapons,
                crate::weapons::PlayerWeapons::default()
            );
            let origin = cx.intern_folded("origin");
            assert_eq!(host.get_field(cx, e, origin), at);

            // Map-cycle doc 6.1; none of the three writes health (combat doc 5.6).
            host.clients[2].vitals.health = -20;
            for (state_name, mode) in [
                ("spectator", SpawnMode::Spectator),
                ("intermission", SpawnMode::Intermission),
            ] {
                let v = Value::String(cx.intern_exact(state_name));
                host.set_field(cx, e, state, v).unwrap();
                spawn(&mut host, cx, t, &[at, angles]).unwrap();
                assert_eq!(host.client_spawns.last().unwrap().mode, mode);
                assert_eq!(host.clients[2].vitals.health, -20);
            }

            // No receiver is still the free function.
            let cls = Value::String(cx.intern_exact("script_model"));
            let Value::Entity(made) = spawn(&mut host, cx, None, &[cls, at]).unwrap() else {
                panic!("the free form returns the entity it made");
            };
            assert_eq!(made, EntId(crate::game::entity::FIRST_MAP_ENTITY, 0));
            assert_eq!(host.client_spawns.len(), 3);
        });
    }

    /// Read stale, `pm_type` 6 let both take one spawn point.
    #[test]
    fn a_spawned_player_blocks_its_spot_in_the_same_frame() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn_client(cx, 0, None).unwrap();
            let state = cx.intern_folded("sessionstate");
            let playing = Value::String(cx.intern_exact("playing"));
            host.set_field(cx, e, state, playing).unwrap();
            host.clients[0].pm_type = 6;

            let at = [10.0, 20.0, 30.0];
            let args = [Value::Vector(at), Value::Vector([0.0, 90.0, 0.0])];
            spawn(&mut host, cx, Some(Target::Entity(e)), &args).unwrap();

            let ask = [Value::Vector(at)];
            let hit = super::super::client::position_would_telefrag(&mut host, cx, None, &ask);
            assert_eq!(hit.unwrap(), Value::Int(1));
        });
    }

    #[test]
    fn a_script_spawned_item_health_is_an_item_on_the_wire() {
        let (mut vm, mut host) = fixture();
        let id = vm.with_cx(|cx| {
            let cls = Value::String(cx.intern_exact("item_health"));
            let at = Value::Vector([10.0, 20.0, 30.0]);
            let Value::Entity(id) = spawn(&mut host, cx, None, &[cls, at]).unwrap() else {
                panic!("spawn returns the entity");
            };
            let field = cx.intern_folded("model");
            let Value::String(model) = host.get_field(cx, id, field) else {
                panic!("the item has a model");
            };
            assert_eq!(cx.resolve(model), "xmodel/health_medium");
            let unknown = Value::String(cx.intern_exact("nosuch_class"));
            let text = "unable to spawn \"nosuch_class\" entity".into();
            let refused = spawn(&mut host, cx, None, &[unknown, at]);
            assert_eq!(refused, Err(ErrorKind::Custom(text)));
            id
        });
        assert_eq!(host.ents.get(id).unwrap().item.unwrap().index, 68);
        assert_eq!(&host.configstrings[8][17..], "1");
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let ents = vm.with_cx(|cx| crate::game::wire::packet_entities(&mut host, cx, p));
        let e = &ents[&id.0];
        assert_eq!(e.field_i32(p, "eType"), 3);
        assert_eq!(e.field_i32(p, "index"), 68);
        assert_eq!(e.field_i32(p, "clientNum"), 254);
        assert_eq!(e.field_i32(p, "groundEntityNum"), 1023, "not landed yet");
    }

    /// The pack falls from the item pass, after the script's yaw.
    #[test]
    fn a_script_spawned_item_health_lands_on_the_slope_facing_the_scripts_yaw() {
        let (mut vm, mut host) = fixture();
        host.world = Some(Rc::new(World::bare(
            vcod_common::collision::ramp_test_world(10.0, 0.0, 512.0),
        )));
        host.level_time_ms = 1_000;
        vm.with_cx(|cx| {
            let cls = Value::String(cx.intern_exact("item_health"));
            let at = Value::Vector([256.0, 0.0, 200.0]);
            let Value::Entity(id) = spawn(&mut host, cx, None, &[cls, at]).unwrap() else {
                panic!("spawn returns the entity");
            };
            let (origin, angles) = (cx.intern_folded("origin"), cx.intern_folded("angles"));
            host.set_field(cx, id, angles, Value::Vector([0.0, 30.0, 0.0]))
                .unwrap();
            assert_eq!(host.get_field(cx, id, origin), at, "landed inside spawn");

            for t in (1_000..2_500).step_by(50) {
                crate::game::item::run_items(&mut host, cx, t);
            }
            let Value::Vector(o) = host.get_field(cx, id, origin) else {
                panic!("the item has an origin");
            };
            assert!(o[2] < 60.0, "still in the air at {}", o[2]);
            let Value::Vector(a) = host.get_field(cx, id, angles) else {
                panic!("the item has angles");
            };
            let slope = 10f32.to_radians();
            let normal = [-slope.sin(), 0.0, slope.cos()];
            let f = crate::game::spawn::angle_forward(a);
            let along: f32 = (0..3).map(|i| f[i] * normal[i]).sum();
            assert!(along.abs() < 1e-3, "{a:?} does not lie on the slope");
            assert!(
                (a[1] - 30.0).abs() < 1.5,
                "yaw {} is not the script's",
                a[1]
            );
            assert!(a[2].abs() < 15.0, "roll {} took a weapon's", a[2]);
        });
    }

    #[test]
    fn client_spawn_refuses_a_non_client_receiver() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let prop = host.ents.spawn(cx).unwrap();
            let at = Value::Vector([0.0; 3]);
            assert!(spawn(&mut host, cx, Some(Target::Entity(prop)), &[at, at]).is_err());
            assert!(host.client_spawns.is_empty());
        });
    }

    /// The capsule's 15-unit radius overhangs the ledge, where a point would fall past it.
    #[test]
    fn placespawnpoint_drops_a_player_capsule() {
        let (mut vm, mut host) = fixture();
        host.world = Some(Rc::new(World::bare(vcod_common::collision::test_world(&[
            (Vec3::new(20.0, -64.0, 0.0), Vec3::new(100.0, 64.0, 40.0)),
        ]))));
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let origin = cx.intern_folded("origin");
            host.set_field(cx, e, origin, Value::Vector([10.0, 0.0, 100.0]))
                .unwrap();
            place_spawnpoint(&mut host, cx, Some(Target::Entity(e)), &[]).unwrap();
            let Value::Vector(placed) = host.get_field(cx, e, origin) else {
                panic!("a spawnpoint keeps a vector origin");
            };
            assert!(
                (placed[2] - 40.0).abs() < 1.0,
                "expected the ledge top at z = 40, got {placed:?}"
            );
        });
    }

    /// The submodel test world: model 0's floor plus a door brush local
    /// (-8..8)^2 x 0..64 placed by a `script_brushmodel` at (200, 0, 0), so
    /// its solid face is at x = 192.
    fn brushmodel_world() -> World {
        World::bare(vcod_common::collision::submodel_test_world(
            "{\n\"classname\" \"script_brushmodel\"\n\"model\" \"*1\"\n\"origin\" \"200 0 0\"\n}",
            &[([-8.0, -8.0, 0.0], [8.0, 8.0, 64.0])],
        ))
    }

    /// A point sweep at door height that only the submodel can stop.
    fn brushmodel_clips(world: &World) -> bool {
        world
            .collision
            .box_trace(
                Vec3::new(150.0, 0.0, 32.0),
                Vec3::new(250.0, 0.0, 32.0),
                Vec3::ZERO,
                Vec3::ZERO,
            )
            .fraction
            < 1.0
    }

    /// `_load.gsc` does it to every `exploder` brush model.
    #[test]
    fn notsolid_takes_a_brush_models_brushes_out_of_the_clip() {
        let (mut vm, mut host) = fixture();
        host.world = Some(Rc::new(brushmodel_world()));
        let world = host.world.clone().unwrap();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            host.ents.get_mut(e).unwrap().brush_model = Some(1);
            let t = Some(Target::Entity(e));

            assert!(brushmodel_clips(&world), "linked at load");

            not_solid(&mut host, cx, t, &[]).unwrap();
            assert!(!host.ents.get(e).unwrap().solid);
            assert!(!brushmodel_clips(&world), "notSolid must unlink");

            solid(&mut host, cx, t, &[]).unwrap();
            assert!(host.ents.get(e).unwrap().solid);
            assert!(brushmodel_clips(&world), "solid must relink");
        });
    }

    #[test]
    fn notsolid_on_an_xmodel_entity_leaves_the_submodels_alone() {
        let (mut vm, mut host) = fixture();
        host.world = Some(Rc::new(brushmodel_world()));
        let world = host.world.clone().unwrap();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let model = cx.intern_folded("model");
            let name = Value::String(cx.intern_exact("xmodel/fx"));
            host.set_field(cx, e, model, name).unwrap();
            not_solid(&mut host, cx, Some(Target::Entity(e)), &[]).unwrap();
            assert!(brushmodel_clips(&world));
        });
    }

    #[test]
    fn placespawnpoint_without_a_world_leaves_the_origin_alone() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let origin = cx.intern_folded("origin");
            let at = Value::Vector([1.0, 2.0, 3.0]);
            host.set_field(cx, e, origin, at).unwrap();
            place_spawnpoint(&mut host, cx, Some(Target::Entity(e)), &[]).unwrap();
            assert_eq!(host.get_field(cx, e, origin), at);
        });
    }

    /// `Scr_GetEntArray` 0x61980.
    #[test]
    fn get_ent_array_returns_ascending_entity_number() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            for name in ["b", "a", "c"] {
                let id = host.ents.spawn(cx).unwrap();
                let f = cx.intern_folded("classname");
                let v = cx.intern_exact("script_origin");
                host.set_field(cx, id, f, Value::String(v)).unwrap();
                let t = cx.intern_folded("targetname");
                let n = cx.intern_exact(name);
                host.set_field(cx, id, t, Value::String(n)).unwrap();
            }
            let cls = Value::String(cx.intern_exact("script_origin"));
            let key = Value::String(cx.intern_exact("classname"));
            let Value::Array(arr) = get_ent_array(&mut host, cx, None, &[cls, key]).unwrap() else {
                panic!("not an array");
            };
            assert_eq!(cx.array_len(arr), 3);
            let t = cx.intern_folded("targetname");
            let mut got = Vec::new();
            for i in 0..3 {
                let Value::Entity(e) = cx.get_index(arr, ArrayKey::Int(i)) else {
                    panic!()
                };
                let field = host.get_field(cx, e, t);
                let name = match field {
                    Value::String(a) => cx.resolve(a).to_string(),
                    v => panic!("{v:?}"),
                };
                got.push(name);
            }
            // Spawn order, not alphabetical: entity number decides.
            assert_eq!(got, ["b", "a", "c"]);
        });
    }

    #[test]
    fn get_ent_array_answers_follow_the_table() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let t = cx.intern_folded("targetname");
            assert!(
                host.plain_engine_slot(cx, t).is_some(),
                "the answer is kept"
            );
            let name = |cx: &mut Cx, n: &str| Value::String(cx.intern_exact(n));
            let mut ids = Vec::new();
            for n in ["x", "y", "x"] {
                let id = host.ents.spawn(cx).unwrap();
                let v = name(cx, n);
                host.set_field(cx, id, t, v).unwrap();
                ids.push(id);
            }
            let ask = |host: &mut GameHost, cx: &mut Cx| -> Vec<EntId> {
                let (x, key) = (name(cx, "x"), name(cx, "targetname"));
                let Value::Array(arr) = get_ent_array(host, cx, None, &[x, key]).unwrap() else {
                    panic!("not an array");
                };
                (0..cx.array_len(arr) as i32)
                    .map(|i| match cx.get_index(arr, ArrayKey::Int(i)) {
                        Value::Entity(e) => e,
                        v => panic!("{v:?}"),
                    })
                    .collect()
            };
            assert_eq!(ask(&mut host, cx), [ids[0], ids[2]]);
            let x = name(cx, "x");
            host.set_field(cx, ids[1], t, x).unwrap();
            assert_eq!(ask(&mut host, cx), [ids[0], ids[1], ids[2]]);
            let z = name(cx, "z");
            host.set_field(cx, ids[0], t, z).unwrap();
            assert_eq!(ask(&mut host, cx), [ids[1], ids[2]]);
            let late = host.ents.spawn(cx).unwrap();
            let x = name(cx, "x");
            host.set_field(cx, late, t, x).unwrap();
            assert_eq!(ask(&mut host, cx), [ids[1], ids[2], late]);
            host.ents.free(ids[2]);
            assert_eq!(ask(&mut host, cx), [ids[1], late]);
            let Some(crate::game::fields::Route::Engine { slot, .. }) =
                Some(crate::game::fields::route_entity("targetname"))
            else {
                panic!("targetname is an engine field");
            };
            host.ents.get_mut(late).unwrap().engine[slot] = name(cx, "y");
            assert_eq!(ask(&mut host, cx), [ids[1]]);
            let (none, key) = (name(cx, "none"), name(cx, "targetname"));
            assert_eq!(
                get_ent(&mut host, cx, None, &[none, key]).unwrap(),
                Value::Undefined
            );
            let Value::Array(arr) = get_ent_array(&mut host, cx, None, &[none, key]).unwrap()
            else {
                panic!("not an array");
            };
            assert_eq!(cx.array_len(arr), 0);
        });
    }

    #[test]
    fn get_ent_array_with_no_arguments_is_every_entity() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let want: Vec<EntId> = (0..3).map(|_| host.ents.spawn(cx).unwrap()).collect();
            let Value::Array(arr) = get_ent_array(&mut host, cx, None, &[]).unwrap() else {
                panic!("not an array");
            };
            assert_eq!(cx.array_len(arr), want.len());
            let got: Vec<Value> = (0..want.len() as i32)
                .map(|i| cx.get_index(arr, ArrayKey::Int(i)))
                .collect();
            let want: Vec<Value> = want.into_iter().map(Value::Entity).collect();
            assert_eq!(got, want);
        });
    }

    #[test]
    fn get_ent_array_keys_on_script_defined_fields_too() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let a = host.ents.spawn(cx).unwrap();
            let b = host.ents.spawn(cx).unwrap();
            let k = cx.intern_folded("script_noteworthy");
            let v = cx.intern_exact("loud");
            host.set_field(cx, a, k, Value::String(v)).unwrap();
            let _ = b;
            let want = Value::String(cx.intern_exact("loud"));
            let key = Value::String(cx.intern_exact("script_noteworthy"));
            let Value::Array(arr) = get_ent_array(&mut host, cx, None, &[want, key]).unwrap()
            else {
                panic!()
            };
            assert_eq!(cx.array_len(arr), 1);
        });
    }

    #[test]
    fn delete_defers_the_free_until_its_think_is_due() {
        use crate::game::profile;
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            unlink_and_free(&mut host, e);
            assert_eq!(
                host.ents.iter_inuse().count(),
                1,
                "delete() must not free immediately"
            );
            host.run_entity_thinks(cx, host.level_time_ms + DELETE_DEFER_MS);
            assert_eq!(host.ents.iter_inuse().count(), 0);
        });
        // CoD1's numbers go back as the thinks run, CoD2's and CoD4's as the script deletes.
        for (profile, first) in [
            (&profile::COD1_11, 72),
            (&profile::COD2, 73),
            (&profile::COD4, 73),
        ] {
            let mut host = GameHost::new(profile, vec![String::new(); 2048]);
            vm.with_cx(|cx| {
                let [a, b] = [0; 2].map(|_| host.ents.spawn(cx).unwrap());
                unlink_and_free(&mut host, b);
                unlink_and_free(&mut host, a);
                host.ents.set_clock(DELETE_DEFER_MS);
                host.run_entity_thinks(cx, DELETE_DEFER_MS);
                host.ents.set_clock(500);
                let next = host.ents.spawn(cx).unwrap();
                assert_eq!(next.0, first, "{:?}", profile.game);
            });
        }
    }

    #[test]
    fn is_player_reads_the_live_client() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let ask = |host: &mut GameHost, cx: &mut Cx, v: Value| {
                is_player(host, cx, None, &[v]).unwrap()
            };
            let map_ent = Value::Entity(host.ents.spawn(cx).unwrap());
            assert_eq!(ask(&mut host, cx, map_ent), Value::Int(0));
            let player = host.ents.spawn_client(cx, 3, None).unwrap();
            assert_eq!(ask(&mut host, cx, Value::Entity(player)), Value::Int(1));
            host.ents.free_client(3);
            assert_eq!(ask(&mut host, cx, Value::Entity(player)), Value::Int(0));
            assert_eq!(
                ask(&mut host, cx, Value::Entity(EntId(5, 0))),
                Value::Int(0)
            );
        });
    }

    #[test]
    fn is_alive_reads_health_and_refuses_nothing() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            host.clients[0].vitals.health = 100;
            assert_eq!(
                is_alive(&mut host, cx, None, &[Value::Entity(player)]).unwrap(),
                Value::Int(1)
            );
            host.clients[0].vitals.health = 0;
            assert_eq!(
                is_alive(&mut host, cx, None, &[Value::Entity(player)]).unwrap(),
                Value::Int(0)
            );
            assert_eq!(
                is_alive(&mut host, cx, None, &[Value::Undefined]).unwrap(),
                Value::Int(0)
            );
            let prop = host.ents.spawn(cx).unwrap();
            let h = cx.intern_folded("health");
            host.set_field(cx, prop, h, Value::Int(50)).unwrap();
            assert_eq!(
                is_alive(&mut host, cx, None, &[Value::Entity(prop)]).unwrap(),
                Value::Int(1)
            );
        });
    }

    /// `sd.gsc` tests `isDefined(other.progressbackground)` on a handle it `destroy()`ed, and makes
    /// a fresh element only on false.
    #[test]
    fn is_defined_reads_zero_on_a_freed_hud_elem_and_a_freed_entity() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let hud = super::super::hud::new_hud_elem(&mut host, cx, None, &[]).unwrap();
            assert_eq!(
                is_defined(&mut host, cx, None, &[hud]).unwrap(),
                Value::Int(1)
            );
            let Value::Entity(hud_id) = hud else { panic!() };
            super::super::hud::destroy(&mut host, cx, Some(Target::Entity(hud_id)), &[]).unwrap();
            assert_eq!(
                is_defined(&mut host, cx, None, &[hud]).unwrap(),
                Value::Int(0)
            );

            let e = host.ents.spawn(cx).unwrap();
            let ent = Value::Entity(e);
            unlink_and_free(&mut host, e);
            assert_eq!(
                is_defined(&mut host, cx, None, &[ent]).unwrap(),
                Value::Int(1),
                "delete() defers the free, so the handle still reads defined"
            );
            host.run_entity_thinks(cx, host.level_time_ms + DELETE_DEFER_MS);
            assert_eq!(
                is_defined(&mut host, cx, None, &[ent]).unwrap(),
                Value::Int(0)
            );
        });
    }

    /// Object model doc 3.
    #[test]
    fn get_entity_number_refuses_a_hud_element() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let hud = Some(Target::Entity(EntId(FIRST_HUD_ELEM, 0)));
            assert!(get_entity_number(&mut host, cx, hud, &[]).is_err());
        });
    }

    #[test]
    fn set_model_allocates_a_configstring_and_stores_the_name() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let name = Value::String(cx.intern_exact("xmodel/fx"));
            set_model(&mut host, cx, Some(Target::Entity(e)), &[name]).unwrap();
            assert_eq!(host.configstrings[269], "xmodel/fx");
            let m = cx.intern_folded("model");
            match host.get_field(cx, e, m) {
                Value::String(a) => assert_eq!(cx.resolve(a), "xmodel/fx"),
                v => panic!("{v:?}"),
            }
        });
    }

    /// The boundary is the sum of both half-extents, 100 + 15 = 115.
    #[test]
    fn is_touching_overlaps_boxes() {
        let (mut vm, mut host) = crate::game::testing_world_fixture();
        vm.with_cx(|cx| {
            let zone = host.ents.spawn(cx).unwrap();
            let origin = cx.intern_folded("origin");
            host.set_field(cx, zone, origin, Value::Vector([0.0, 0.0, 0.0]))
                .unwrap();
            host.triggers.register(
                zone,
                crate::game::trigger::TriggerKind::Multiple,
                crate::game::trigger::TriggerShape::boxed(
                    [-100.0, -100.0, 0.0],
                    [100.0, 100.0, 64.0],
                ),
                crate::game::trigger::MULTIPLE_DEFAULT_WAIT_MS,
            );
            host.link_trigger(cx, zone);

            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            let inside = Some(Target::Entity(player));
            host.set_field(cx, player, origin, Value::Vector([90.0, 0.0, 0.0]))
                .unwrap();
            assert_eq!(
                is_touching(&mut host, cx, inside, &[Value::Entity(zone)]),
                Ok(Value::Int(1)),
                "90 is inside a box that reaches 100, well past the old 32-unit test"
            );

            host.set_field(cx, player, origin, Value::Vector([116.0, 0.0, 0.0]))
                .unwrap();
            assert_eq!(
                is_touching(&mut host, cx, inside, &[Value::Entity(zone)]),
                Ok(Value::Int(0)),
                "116 clears the zone's 100 reach plus the player's own 15"
            );
        });
    }

    /// Retail CoD2's and CoD4's rows (cod2-gsc-diff.md 5.2.0): a standing player at nine offsets.
    #[test]
    fn a_script_spawns_a_radius_trigger() {
        use crate::game::profile::{COD1_11, COD2, COD4};
        let offsets = [
            [0.0, 0.0, 0.0],
            [40.0, 0.0, 0.0],
            [40.0, 40.0, 0.0],
            [57.0, 57.0, 0.0],
            [78.9, 0.0, 0.0],
            [79.1, 0.0, 0.0],
            [0.0, 0.0, 40.0],
            [0.0, 0.0, 75.0],
            [0.0, 0.0, 69.9],
        ];
        // The radius, the height, where it is touched and whether the touch notifies.
        let rows = [
            (64.0, 64.0, [1, 1, 1, 0, 1, 0, 1, 0, 1], true),
            (30.5, 64.0, [1, 1, 0, 0, 0, 0, 1, 0, 1], true),
            (0.0, 64.0, [1, 0, 0, 0, 0, 0, 1, 0, 1], true),
            (-64.0, 64.0, [1, 1, 0, 0, 0, 0, 1, 0, 1], false),
            (64.0, 0.0, [0, 0, 0, 0, 0, 0, 1, 0, 1], true),
            (64.0, -64.0, [0, 0, 0, 0, 0, 0, 0, 0, 1], true),
        ];
        for profile in [&COD2, &COD4, &COD1_11] {
            let mut vm = vcod_gsc::Vm::new();
            let mut host = GameHost::new(profile, vec![String::new(); 2048]);
            vm.with_cx(|cx| {
                let player = host.ents.spawn_client(cx, 0, None).unwrap();
                let class = |cx: &mut Cx, name| Value::String(cx.intern_exact(name));
                let (round, plain) = (class(cx, "trigger_radius"), class(cx, "script_origin"));
                let (zero, sixty) = (Value::Int(0), Value::Int(64));
                let at = Value::Vector([0.0; 3]);
                let args = [plain, at, zero, sixty, sixty];
                assert!(spawn(&mut host, cx, None, &args).is_ok(), "two unread");
                if std::ptr::eq(profile, &COD1_11) {
                    let refused = spawn(&mut host, cx, None, &[round, at, zero, sixty, sixty]);
                    let text = "unable to spawn \"trigger_radius\" entity";
                    assert_eq!(refused, Err(ErrorKind::Custom(text.into())));
                    return;
                }
                let args = [round, at, zero, sixty, sixty];
                for n in 2..5 {
                    let refused = spawn(&mut host, cx, None, &args[..n]);
                    assert!(
                        matches!(refused, Err(ErrorKind::BadType(u)) if u.contains("<radius>"))
                    );
                }
                for (r, h, touches, notifies) in rows {
                    for (at, touch) in offsets.into_iter().zip(touches) {
                        let args = [
                            round,
                            Value::Vector(at),
                            zero,
                            Value::Float(r),
                            Value::Float(h),
                        ];
                        let Ok(Value::Entity(id)) = spawn(&mut host, cx, None, &args) else {
                            panic!("{r} by {h}");
                        };
                        for (a, b) in [(player, id), (id, player)] {
                            let of = Some(Target::Entity(a));
                            let got = is_touching(&mut host, cx, of, &[Value::Entity(b)]);
                            assert_eq!(got, Ok(Value::Int(touch)), "{r} by {h} at {at:?}");
                        }
                        let fires = crate::game::trigger::touched(&mut host, cx, 0, [0.0; 3]);
                        // 1.7 alone looks past 52 over his origin.
                        let listed = at[2] < 52.0 || std::ptr::eq(profile, &COD4);
                        let want = touch == 1 && notifies && listed;
                        assert_eq!(
                            fires.contains(&id),
                            want,
                            "{r} by {h} at {at:?}, the notify"
                        );
                        host.free_entity(id);
                    }
                }
            });
        }
    }

    /// Retail CoD2 on a copied map (cod2-gsc-diff.md 5.2.0): a disk of 200 and a man 15 wide.
    #[test]
    fn a_disk_is_touched_from_outside_its_circle() {
        use crate::game::profile::COD2;
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&COD2, vec![String::new(); 2048]);
        vm.with_cx(|cx| {
            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            // How far off, whether he touches it and whether the touch notifies.
            for (off, touch, notifies) in [
                (0, 0, false),
                (214, 0, false),
                (215, 1, true),
                (290, 1, true),
                (320, 1, false),
            ] {
                let lump = format!(
                    "{{\n\"classname\" \"worldspawn\"\n}}\n\
                     {{\n\"classname\" \"trigger_disk\"\n\"origin\" \"{off} 0 3000\"\n\
                     \"radius\" \"200\"\n}}\n"
                );
                crate::game::spawn::spawn_entities_from_string(&mut host, cx, &lump).unwrap();
                let (disk, _) = host.triggers.iter().next().unwrap();
                let of = Some(Target::Entity(player));
                let got = is_touching(&mut host, cx, of, &[Value::Entity(disk)]);
                assert_eq!(got, Ok(Value::Int(touch)), "{off} off");
                let fires = crate::game::trigger::touched(&mut host, cx, 0, [0.0; 3]);
                assert_eq!(fires.contains(&disk), notifies, "{off} off, the notify");
                host.free_entity(disk);
            }
        });
    }

    /// mp_hurtgen's minefield `*2` is an L of brushes.
    #[test]
    fn is_touching_a_brush_trigger_tests_its_brushes() {
        use crate::game::trigger::BrushHull;
        let cube = |lo: [f32; 3], hi: [f32; 3]| BrushHull {
            planes: (0..3)
                .flat_map(|i| {
                    let mut n = Vec3::ZERO;
                    n[i] = 1.0;
                    [(-n, -lo[i]), (n, hi[i])]
                })
                .collect(),
        };
        let (mut vm, mut host) = crate::game::testing_world_fixture();
        host.model_brushes = vec![
            Vec::new(),
            vec![
                cube([0.0, 0.0, 0.0], [100.0, 20.0, 64.0]),
                cube([0.0, 0.0, 0.0], [20.0, 100.0, 64.0]),
            ],
        ];
        vm.with_cx(|cx| {
            let field = host.ents.spawn(cx).unwrap();
            let origin = cx.intern_folded("origin");
            host.set_field(cx, field, origin, Value::Vector([0.0; 3]))
                .unwrap();
            host.triggers.register(
                field,
                crate::game::trigger::TriggerKind::Multiple,
                crate::game::trigger::TriggerShape {
                    mins: [0.0; 3],
                    maxs: [100.0, 100.0, 64.0],
                    model: Some(1),
                },
                crate::game::trigger::MULTIPLE_DEFAULT_WAIT_MS,
            );
            host.link_trigger(cx, field);
            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            let touching = |host: &mut GameHost, cx: &mut Cx, at: [f32; 3]| {
                host.set_field(cx, player, origin, Value::Vector(at))
                    .unwrap();
                let a = is_touching(
                    host,
                    cx,
                    Some(Target::Entity(player)),
                    &[Value::Entity(field)],
                );
                let b = is_touching(
                    host,
                    cx,
                    Some(Target::Entity(field)),
                    &[Value::Entity(player)],
                );
                assert_eq!(a, b, "{at:?}: either way round");
                a
            };
            assert_eq!(
                touching(&mut host, cx, [80.0, 30.0, 0.0]),
                Ok(Value::Int(1)),
                "within 15 of the long arm"
            );
            assert_eq!(
                touching(&mut host, cx, [70.0, 70.0, 0.0]),
                Ok(Value::Int(0)),
                "in the box, clear of both brushes"
            );
        });
    }

    /// The capsule reaches 15, the box's corner 15 * sqrt 2 (object model doc 22.2).
    #[test]
    fn is_touching_tests_a_clients_capsule_against_an_angled_brush() {
        use crate::game::trigger::BrushHull;
        let s = std::f32::consts::FRAC_1_SQRT_2;
        // The half space x + y <= 0 cut down to a slab, its angled face
        // through the origin.
        let wedge = BrushHull {
            planes: vec![
                (Vec3::new(-1.0, 0.0, 0.0), 200.0),
                (Vec3::new(0.0, -1.0, 0.0), 200.0),
                (Vec3::new(0.0, 0.0, -1.0), 0.0),
                (Vec3::new(0.0, 0.0, 1.0), 64.0),
                (Vec3::new(s, s, 0.0), 0.0),
            ],
        };
        let (mut vm, mut host) = crate::game::testing_world_fixture();
        host.model_brushes = vec![Vec::new(), vec![wedge]];
        vm.with_cx(|cx| {
            let field = host.ents.spawn(cx).unwrap();
            let origin = cx.intern_folded("origin");
            host.set_field(cx, field, origin, Value::Vector([0.0; 3]))
                .unwrap();
            host.triggers.register(
                field,
                crate::game::trigger::TriggerKind::Multiple,
                crate::game::trigger::TriggerShape {
                    mins: [-200.0, -200.0, 0.0],
                    maxs: [200.0, 200.0, 64.0],
                    model: Some(1),
                },
                crate::game::trigger::MULTIPLE_DEFAULT_WAIT_MS,
            );
            host.link_trigger(cx, field);
            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            // 18 from the face along its normal: inside the box's 21.2,
            // outside the capsule's 15.
            let at = [18.0 * s, 18.0 * s, 0.0];
            host.set_field(cx, player, origin, Value::Vector(at))
                .unwrap();
            for (a, b) in [(player, field), (field, player)] {
                assert_eq!(
                    is_touching(&mut host, cx, Some(Target::Entity(a)), &[Value::Entity(b)]),
                    Ok(Value::Int(0)),
                    "the capsule clears the face"
                );
            }
            let near = [12.0 * s, 12.0 * s, 0.0];
            host.set_field(cx, player, origin, Value::Vector(near))
                .unwrap();
            assert_eq!(
                is_touching(
                    &mut host,
                    cx,
                    Some(Target::Entity(player)),
                    &[Value::Entity(field)]
                ),
                Ok(Value::Int(1)),
                "12 from the face is inside the radius"
            );
        });
    }

    /// `CM_TestCapsuleInCapsule` (object model doc 22.2): 22 apart on each axis the boxes overlap,
    /// the capsules do not.
    #[test]
    fn is_touching_one_client_against_another_is_capsule_against_capsule() {
        let (mut vm, mut host) = crate::game::testing_world_fixture();
        vm.with_cx(|cx| {
            let origin = cx.intern_folded("origin");
            let a = host.ents.spawn_client(cx, 0, None).unwrap();
            let b = host.ents.spawn_client(cx, 1, None).unwrap();
            let place = |host: &mut GameHost, cx: &mut Cx, id: EntId, at: [f32; 3]| {
                host.set_field(cx, id, origin, Value::Vector(at)).unwrap();
                let slot = id.0 as usize;
                host.link_client(slot, at, host.client_box(slot), 0x0200_0000, true);
            };
            let touching = |host: &mut GameHost, cx: &mut Cx| {
                is_touching(host, cx, Some(Target::Entity(a)), &[Value::Entity(b)])
            };
            place(&mut host, cx, a, [0.0; 3]);
            place(&mut host, cx, b, [22.0, 22.0, 0.0]);
            assert_eq!(
                touching(&mut host, cx),
                Ok(Value::Int(0)),
                "the corners clear"
            );
            place(&mut host, cx, b, [21.0, 21.0, 0.0]);
            assert_eq!(
                touching(&mut host, cx),
                Ok(Value::Int(1)),
                "29.7 is inside 30"
            );
            // Stacked: the lower top sphere at 55, the upper bottom one at 84.
            place(&mut host, cx, b, [0.0, 0.0, 69.0]);
            assert_eq!(touching(&mut host, cx), Ok(Value::Int(1)));
            place(&mut host, cx, b, [10.0, 0.0, 0.0]);
            host.area.set_contents(1, 0);
            assert_eq!(touching(&mut host, cx), Ok(Value::Int(0)), "no contents");
        });
    }

    /// `cod_lnxded` 0x8054648 (object model doc 22.2): a `script_origin` has contents 0, a
    /// `script_model` 0x2080.
    #[test]
    fn is_touching_a_non_brush_partner_needs_its_contents() {
        let (mut vm, mut host) = crate::game::testing_world_fixture();
        vm.with_cx(|cx| {
            let origin = cx.intern_folded("origin");
            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            host.set_field(cx, player, origin, Value::Vector([0.0; 3]))
                .unwrap();
            let prop = host.ents.spawn(cx).unwrap();
            host.set_field(cx, prop, origin, Value::Vector([4.0, 0.0, 8.0]))
                .unwrap();
            let touching = |host: &mut GameHost, cx: &mut Cx| {
                is_touching(
                    host,
                    cx,
                    Some(Target::Entity(player)),
                    &[Value::Entity(prop)],
                )
            };
            assert_eq!(touching(&mut host, cx), Ok(Value::Int(0)), "contents 0");
            crate::game::spawn::link_script_model(&mut host, cx, prop);
            assert_eq!(
                touching(&mut host, cx),
                Ok(Value::Int(1)),
                "contents 0x2080"
            );
            use crate::game::profile;
            for (profile, still) in [
                (&profile::COD1_11, 1),
                (&profile::COD2, 0),
                (&profile::COD4, 0),
            ] {
                host.set_profile(profile);
                not_solid(&mut host, cx, Some(Target::Entity(prop)), &[]).unwrap();
                let game = profile.game;
                assert_eq!(
                    touching(&mut host, cx),
                    Ok(Value::Int(still)),
                    "notSolid {game:?}"
                );
                // A move meanwhile links it with no contents.
                host.link_entity(cx, prop);
                solid(&mut host, cx, Some(Target::Entity(prop)), &[]).unwrap();
                assert_eq!(touching(&mut host, cx), Ok(Value::Int(1)), "solid {game:?}");
            }
        });
    }

    /// Object model doc 22.3.
    #[test]
    fn is_touching_follows_the_stance_box() {
        use vcod_common::pmove::{HEIGHT_STAND, Stance};
        let (mut vm, mut host) = crate::game::testing_world_fixture();
        vm.with_cx(|cx| {
            let origin = cx.intern_folded("origin");
            let zone = host.ents.spawn(cx).unwrap();
            host.set_field(cx, zone, origin, Value::Vector([0.0, 0.0, 60.0]))
                .unwrap();
            host.triggers.register(
                zone,
                crate::game::trigger::TriggerKind::Multiple,
                crate::game::trigger::TriggerShape::boxed([-8.0; 3], [8.0; 3]),
                crate::game::trigger::MULTIPLE_DEFAULT_WAIT_MS,
            );
            host.link_trigger(cx, zone);
            let a = host.ents.spawn_client(cx, 0, None).unwrap();
            let b = host.ents.spawn_client(cx, 1, None).unwrap();
            let place = |host: &mut GameHost, cx: &mut Cx, id: EntId, at: [f32; 3]| {
                host.set_field(cx, id, origin, Value::Vector(at)).unwrap();
                let slot = id.0 as usize;
                host.link_client(slot, at, host.client_box(slot), 0x0200_0000, true);
            };
            place(&mut host, cx, a, [0.0; 3]);
            place(&mut host, cx, b, [0.0, 0.0, 60.0]);
            let touching = |host: &mut GameHost, cx: &mut Cx, other: EntId| {
                is_touching(host, cx, Some(Target::Entity(a)), &[Value::Entity(other)])
            };
            assert_eq!(touching(&mut host, cx, zone), Ok(Value::Int(1)), "standing");
            assert_eq!(touching(&mut host, cx, b), Ok(Value::Int(1)), "standing");
            for stance in [Stance::Crouch, Stance::Prone] {
                host.clients[0].height = stance.height();
                assert_eq!(
                    touching(&mut host, cx, zone),
                    Ok(Value::Int(0)),
                    "{stance:?}"
                );
                assert_eq!(touching(&mut host, cx, b), Ok(Value::Int(0)), "{stance:?}");
            }
            host.clients[0].height = HEIGHT_STAND;
            assert_eq!(touching(&mut host, cx, zone), Ok(Value::Int(1)));
        });
    }

    /// Object model doc 23.2.
    #[test]
    fn link_to_queues_the_offset_and_unlink_queues_the_release() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            let o = cx.intern_folded("origin");
            host.set_field(cx, player, o, Value::Vector([10.0, 0.0, 0.0]))
                .unwrap();
            let zone = host.ents.spawn(cx).unwrap();
            host.set_field(cx, zone, o, Value::Vector([0.0, 0.0, 0.0]))
                .unwrap();
            link_to(
                &mut host,
                cx,
                Some(Target::Entity(player)),
                &[Value::Entity(zone)],
            )
            .unwrap();
            assert_eq!(
                host.client_link_ops,
                vec![(
                    0,
                    LinkOp::Link(crate::game::link::ClientLink {
                        parent: zone,
                        tag: None,
                        offset: [10.0, 0.0, 0.0]
                    })
                )]
            );
            unlink(&mut host, cx, Some(Target::Entity(player)), &[]).unwrap();
            assert_eq!(host.client_link_ops[1], (0, LinkOp::Unlink));
            assert!(
                link_to(
                    &mut host,
                    cx,
                    Some(Target::Entity(player)),
                    &[Value::Undefined]
                )
                .is_err(),
                "linkTo needs an entity to link to"
            );
            // Retail gates on the receiver's svFlags 0x20, which no spawn
            // function set on a bare `spawn()`ed entity with no classname.
            assert!(
                link_to(
                    &mut host,
                    cx,
                    Some(Target::Entity(zone)),
                    &[Value::Entity(zone)]
                )
                .is_err()
            );
            // `unlink()` on an unlinked player is a no-op, not an error.
            assert!(unlink(&mut host, cx, Some(Target::Entity(player)), &[]).is_ok());
        });
    }
}
