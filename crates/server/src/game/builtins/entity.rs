//! Entity builtins the map-load and spawn paths reach: lookup, spawn (both
//! the map-entity form and `ClientSpawn`), delete, visibility/solidity and
//! setModel. [`NAMES`] joins every game's set through
//! `builtins::set::implementations`.

use crate::configstrings::CsRange;
use crate::game::entity::{FIRST_HUD_ELEM, ThinkFn};
use crate::game::host::{GameHost, LinkOp, SpawnMode, SpawnRequest};
use crate::game::slot::ClientSlot;
use crate::game::trigger::{PLAYER_MAXS, PLAYER_MINS};
use crate::server::MAX_CLIENTS;
use glam::Vec3;
use std::rc::Rc;
use vcod_gsc::{ArrayKey, Cx, EntId, ErrorKind, Host, Target, Value};

/// `delete()`'s deferred-free window: the `delete` entity method (0x5da14,
/// unnamed in either of `game.mp.i386.so`'s symbol tables) sets `think =
/// G_FreeEntity` with `nextthink = level.time + 100` rather than freeing on
/// the spot (docs/research/cod11-gsc-object-model.md section 14, from
/// disassembly). `probe_delete`'s capture is consistent with a defer
/// somewhere in (0, 150] ms; `probe_entnum`'s pins 100
/// (docs/research/cod11-combat.md 14.7.2).
const DELETE_DEFER_MS: i32 = 100;

use super::Builtin;

pub const NAMES: &[(&str, Builtin)] = &[
    ("getent", get_ent),
    ("getentarray", get_ent_array),
    ("spawn", spawn),
    ("spawnstruct", spawn_struct),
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
    ("sethintstring", set_hint_string),
    ("useby", use_by),
];

/// `getEntArray`'s equality. String atoms are interned exactly
/// (`Cx::intern_exact`), so two spellings of one text are two different
/// atoms; comparing resolved text rather than the atom itself is what makes
/// two equal-looking strings match.
fn values_match(cx: &Cx, a: Value, b: Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => cx.resolve(x) == cx.resolve(y),
        _ => a == b,
    }
}

/// The receiver a call like `ent hide()` carries; anything else is a type
/// error, the same shape a field access on a non-entity would raise. Shared
/// with the other families whose builtins are entity methods, so there is
/// one definition of what a valid receiver is.
pub(crate) fn entity_receiver(recv: Option<Target>) -> Result<EntId, ErrorKind> {
    match recv {
        Some(Target::Entity(id)) => Ok(id),
        _ => Err(ErrorKind::BadType("needs an entity receiver")),
    }
}

/// `trigger setHintString(message [, args...])` (0x5dd58): the string the
/// cursor hint shows over a `trigger_use`, packed by `Scr_ConstructMessageString`
/// and stored as a hint-string configstring slot. A plain `""` clears it
/// (retail's 0xff). Only a `trigger_use` takes one
/// (docs/research/cod11-gametypes-re-bel.md 4).
fn set_hint_string(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    if host.triggers.get(id).map(|t| t.kind) != Some(crate::game::trigger::TriggerKind::Use) {
        return Err(ErrorKind::BadType(
            "The setHintString command only works on trigger_use entities.",
        ));
    }
    let index = match args.first() {
        Some(Value::String(a)) if cx.resolve(*a).is_empty() => -1,
        _ => {
            let text = super::message::construct(host, cx, args);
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

/// `ent useBy(user)` (1.1d 0x5d774, 1.5b 0x5d413, UO 0x68698): notifies
/// `"trigger"` on `ent` with `user` on the spot, then calls `ent->use`: a
/// `trigger_hurt`'s `hurt_use` toggles the touch and under a `life` key
/// arms `hurt_think`'s free, a `trigger_multiple`'s or `trigger_once`'s
/// `Use_Multi` arms its wait or spends it, a `trigger_damage`'s
/// `Use_trigger_damage` activates it, a `func_static`'s `Use_Static`
/// toggles its link, a gun's `turret_use` mounts a player user, a sine
/// mover's `Use_BinaryMover` runs it to the world origin and back, and a
/// map `misc_spawner`'s `misc_spawner_use` drops its item 100 ms on
/// (cod11-combat.md 5.9.3).
fn use_by(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    let Some(&Value::Entity(user)) = args.first() else {
        return Err(ErrorKind::BadType("not an entity"));
    };
    let trigger = cx.intern_folded("trigger");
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

/// `getEntArray(value, key)`. `Scr_GetEntArray` (0x61980) walks slots
/// 0..level.num_entities, skips a slot whose `inuse` is clear, and appends
/// matches, so the result is ascending entity number
/// (docs/research/cod11-gsc-object-model.md section 10). The key names a
/// field and is resolved exactly as `.name` is: engine table, then client
/// table, then the entity's script struct. The corpus passes six distinct
/// keys and two of them are radiant keys, so a special case for the engine
/// table would be wrong.
///
/// `getEntArray()` with no arguments is the second form: every entity in
/// use, no filter. `Scr_GetEntArray` branches on the parameter count at
/// 0x61989 and runs the same slot walk with the field compare dropped;
/// `_gameobjects::main` is the caller in the stock corpus.
pub fn get_ent_array(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    if args.is_empty() {
        let ids: Vec<EntId> = host.ents.iter_inuse().map(|(id, _)| id).collect();
        let arr = cx.new_array();
        for (n, id) in ids.into_iter().enumerate() {
            cx.set_index(arr, ArrayKey::Int(n as i32), Value::Entity(id));
        }
        return Ok(Value::Array(arr));
    }
    let [want, Value::String(key)] = args else {
        return Err(ErrorKind::BadType("getEntArray takes a value and a key"));
    };
    let (want, key) = (*want, *key);
    // `cx.resolve(key)` inside `cx.intern_folded(...)`'s argument would
    // double-borrow cx; lowercase into an owned local first.
    let lowered = cx.resolve(key).to_ascii_lowercase();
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

/// The single-result form of `getEntArray`: `undefined` on a miss, which is
/// what every `isDefined(getEnt(...))` in the corpus tests. `Scr_GetEnt` is
/// its own function on retail and takes no unfiltered form, so the argument
/// check is here rather than shared with `get_ent_array`.
pub fn get_ent(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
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

/// Two retail builtins share the name `spawn`, in two different tables:
/// `spawn(classname, origin)` is free function 8 (0x5d268) and
/// `self spawn(origin, angles)` is player method 40 (0x455cc). Retail picks
/// by call form; one name reaches dispatch here, so the receiver is what
/// tells them apart. `Op::CallBuiltin` only supplies a receiver for an actual
/// method call, so a free `spawn(...)` inside a client's own thread still
/// lands on the free form. Object model doc, section 20.
pub fn spawn(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    match recv {
        Some(Target::Entity(id)) => client_spawn(host, cx, id, args),
        _ => spawn_entity(host, cx, args),
    }
}

/// `self spawn(origin, angles)` on a client: the wrapper at 0x455cc, which
/// rejects a receiver with no `ent->client` and then calls `ClientSpawn`
/// (0x4268c). Moves the client to the spawn point and restarts its movement
/// in whatever mode the script's `sessionstate` put it in. Object model doc,
/// section 20.
///
/// Clearing the weapon set here is inferred from the stock scripts' ordering,
/// not read out of `ClientSpawn`; the doc section says why it has to happen.
/// The sim itself lives in `Server`, out of a builtin's reach, so the move
/// leaves as a queued `SpawnRequest`.
fn client_spawn(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let slot = ClientSlot::of_entity(&host.ents, id)
        .ok_or(ErrorKind::BadType("that entity is not a player"))?
        .index();
    let [Value::Vector(origin), Value::Vector(angles)] = args else {
        return Err(ErrorKind::BadType("spawn takes an origin and angles"));
    };
    let (mut origin, mut angles) = (*origin, *angles);

    let state = cx.intern_folded("sessionstate");
    let mode = match host.get_field(cx, id, state) {
        Value::String(s) => match cx.resolve(s) {
            "playing" => SpawnMode::Player,
            "intermission" => SpawnMode::Intermission,
            // A dead client is not simulated either, and no death goes
            // through this builtin.
            _ => SpawnMode::Spectator,
        },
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
    // `ClientSpawn`'s own `ClientThink_real` runs before the builtin returns,
    // so the spawning thread reads the origin the think left. The sim moves
    // in the frame's spawn pass (`Server`); this is the same think on a
    // fresh sim, for script and the link.
    let (moved, view_yaw, cone, (height, eye_offset), touched) =
        spawn_think(host, slot, mode, origin, angles[1]);
    // The think's `ClientThink_real` ends in `ClientImpacts`, inside the
    // builtin.
    let touch = cx.intern_folded("touch");
    for (notified, other) in host.impacts(slot, &touched) {
        cx.notify(Target::Entity(notified), touch, vec![other]);
    }
    host.clients[slot].prone_cone = cone;
    let origin_field = cx.intern_folded("origin");
    host.set_field(cx, id, origin_field, Value::Vector(moved))?;
    // `SetClientViewAngle` writes the spot's angles (0x4209f); a playing
    // client's think then leaves (0, view yaw, 0) (0x405e2..0x40606), the
    // yaw `SHORT2ANGLE` of its cmd, 0 on 1.1's null one
    // (cod11-gametypes-re-bel.md 8.5).
    let read = match mode {
        SpawnMode::Player => [0.0, view_yaw, 0.0],
        _ => angles,
    };
    let angles_field = cx.intern_folded("angles");
    host.set_field(cx, id, angles_field, Value::Vector(read))?;

    host.clients[slot].weapons = crate::weapons::PlayerWeapons::default();
    if let Some(c4) = host.as_cod4_mut() {
        c4.clients[slot].spawned();
    }
    // `ClientSpawn` leaves `pm_type` 0 in the call, so the next spawn's
    // `positionWouldTelefrag` in the same frame sees this body; the copy here
    // was the last move's, a dead body's (object model doc, section 20).
    if mode == SpawnMode::Player {
        host.clients[slot].pm_type = 0;
    }
    // The `gclient_t` memset (0x42804) takes the client's objective copy
    // with it; the next frame's filter refills only the live records
    // (docs/research/cod11-gametypes-re-bel.md, 8.4).
    host.reset_client_objectives(slot);
    // CoD2's `ClientSpawn` stores 0x1000 in `ent->flags` (0x80f9202), in the
    // call: a `setStableMissile` after the spawn holds.
    if let Some(c2) = host.as_cod2_mut() {
        c2.clients[slot].flags = crate::game::cod2_cmds::FL_SPAWN;
    }
    // `ClientSpawn`'s memset empties the ammo here, in the call, and the
    // script's gives that follow land on it. It goes in the weapon op queue
    // so it stays ordered with them: a pass that drains the queue before the
    // frame's spawn pass (a vehicle round's callbacks) has already applied
    // the loadout, which the spawn pass then keeps (cod11-gsc-object-model.md
    // 20, "The spawn's memset and the weapon op queue").
    host.weapon_op(slot, crate::game::host::WeaponOp::TakeAll);
    host.clients[slot].life = Default::default();
    // The memset takes what the scripts queued for the old playerstate too,
    // which a level applies after its spawns: CoD2's every op, and 1.5's and
    // UO's `disableWeapon`.
    let cod2 = host.as_cod2().is_some();
    (host.client_sim_ops).retain(|(s, op)| {
        *s != slot || !(cod2 || matches!(op, crate::game::host::SimOp::WeaponDisabled(_)))
    });
    // `ClientSpawn` never writes `ent->health` (combat doc 5.6): a spawn in
    // any mode keeps what the entity held, a spectator spawned after a death
    // its negative health, until the gametype writes it. `player_die` is
    // the `die` pointer again (0x42753).
    let v = &mut host.clients[slot].vitals;
    v.dead = false;
    // `ClientSpawn` clears `takedamage` (0x4273c) and its own
    // `ClientEndFrame` call sets it again for a playing client.
    v.takedamage = mode == SpawnMode::Player;
    // `ClientSpawn` unlinks (0x42708) and its own `ClientThink_real` links
    // at the spawn point: a body in play, nothing for a spectator or an
    // intermission camera.
    host.area.unlink(slot as u32);
    let contents = if mode == SpawnMode::Player {
        vcod_common::movetrace::CONTENTS_BODY as i32
    } else {
        0
    };
    let playing = mode == SpawnMode::Player;
    // `ClientSpawn` writes the standing `playerMaxs` (0x427a5) and its think
    // copies pmove's box over it (gsc object model doc 22.3).
    host.clients[slot].height = height;
    host.clients[slot].eye_offset = eye_offset;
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

/// A spawn pin's origin is a capture's `%g` print of a placed spawnpoint,
/// six digits of a float whose last bits steer the spawn think (a fall from
/// rest ties `PmoveSingle`'s velocity clamp, cod15-movement.md 4): the
/// entity it names lends its own origin. It lends its angles too where the
/// pin's yaw is theirs rounded, as the stock scripts pass
/// `spawnPoint.angles`: a CoD4 spot's yaw of 270 that the capture's view
/// reads as -90 sends the body's first frames otherwise (cod4-gsc.md 9.1.1).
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

/// Where `ClientSpawn`'s think on the client's last cmd leaves a spawn at
/// `origin` (1.5b 0x3cf35, UO 0x45409; 1.1d's null cmd), and the view yaw
/// its cmd gives, degrees, and the prone cone it leaves (1.5's and UO's
/// held prone lies down), and what its move touched: the arms of
/// `Server`'s spawn pass on a fresh sim, among the other live players.
/// The spot itself with no world.
fn spawn_think(
    host: &GameHost,
    slot: usize,
    mode: SpawnMode,
    origin: [f32; 3],
    yaw_deg: f32,
) -> (
    [f32; 3],
    f32,
    Option<vcod_common::pmove::ProneCone>,
    (f32, glam::Vec3),
    Vec<u32>,
) {
    let last = host.clients[slot].last_cmd;
    let mut sim = crate::spectate::ClientSim::spectator(origin, yaw_deg, last.angles);
    sim.ps.rules = vcod_common::pmove::MoveRules::for_protocol(host.defs.proto);
    match mode {
        SpawnMode::Player => sim.become_player(origin, yaw_deg, last.angles),
        SpawnMode::Spectator => sim.become_spectator(origin, yaw_deg, last.angles),
        SpawnMode::Intermission => {
            return (
                origin,
                yaw_deg,
                None,
                (vcod_common::pmove::HEIGHT_STAND, sim.eye_offset()),
                Vec::new(),
            );
        }
    }
    let bodies = host.move_bodies(slot);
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
    let cone = vcod_common::pmove::ProneCone::of(&sim.ps);
    let build = (sim.ps.box_height(), sim.eye_offset());
    (
        if moved { sim.origin() } else { origin },
        view[1],
        cone,
        build,
        touched,
    )
}

/// `spawn(classname, origin [, spawnflags])` (0x5d268): a live entity with
/// the fields set, numbered after everything already in the table. An item
/// classname makes an item (`dm.gsc`'s `dropHealth` spawns `item_health`).
fn spawn_entity(host: &mut GameHost, cx: &mut Cx, args: &[Value]) -> Result<Value, ErrorKind> {
    let num = super::args::as_float;
    // CoD4's `spawn("trigger_radius", origin, flags, radius, height)`: the
    // stock claymore and C4 detection triggers (`_weapons.gsc`,
    // cod4-hud.md 16.2).
    let mut round = None;
    let (cls, at, flags) = match args {
        [Value::String(cls), Value::Vector(at)] => (*cls, *at, 0),
        [Value::String(cls), Value::Vector(at), Value::Int(flags)] => (*cls, *at, *flags),
        [
            Value::String(cls),
            Value::Vector(at),
            Value::Int(flags),
            r,
            h,
        ] if host.profile.game == vcod_common::game::Game::Cod4
            && num(r).is_some()
            && num(h).is_some() =>
        {
            round = num(r).zip(num(h));
            (*cls, *at, *flags)
        }
        _ => {
            return Err(ErrorKind::BadType(
                "spawn takes a classname, an origin and optional spawnflags",
            ));
        }
    };
    let id = host.ents.spawn(cx)?;
    let cn = cx.intern_folded("classname");
    host.set_field(cx, id, cn, Value::String(cls))?;
    let og = cx.intern_folded("origin");
    host.set_field(cx, id, og, Value::Vector(at))?;
    if flags != 0 {
        let sf = cx.intern_folded("spawnflags");
        host.set_field(cx, id, sf, Value::Int(flags))?;
    }
    // `G_SpawnItem` for a `bg_itemlist` classname: registered and an item
    // now, falling from this frame's item pass, so the angles the script
    // writes after `spawn` returns are what the landing aligns.
    let name = cx.resolve(cls).to_string();
    if let Some(index) = crate::items::classname_index(host.defs, &name) {
        let item = crate::items::item_name(host.defs, index)
            .unwrap_or(&name)
            .to_string();
        host.register_item(&item)?;
        crate::game::item::spawn_in_place(host, cx, id, index, flags);
    } else if name == "script_model" {
        crate::game::spawn::link_script_model(host, cx, id);
    } else if name == "script_brushmodel" {
        crate::game::spawn::link_script_entity(host, cx, &[], id, &name);
    } else if let Some((r, h)) = round.filter(|_| name == "trigger_radius") {
        use crate::game::trigger::{MULTIPLE_DEFAULT_WAIT_MS, Round, TriggerShape};
        let shape = TriggerShape::boxed([-r, -r, 0.0], [r, r, h]);
        host.triggers
            .register_round(id, shape, MULTIPLE_DEFAULT_WAIT_MS, Round { radius: r });
        crate::game::trigger::link(host, cx, id, flags);
    } else if name == "trigger_damage" {
        crate::game::damage_trigger::spawn_scripted(host, cx, id, flags);
    } else if name == "trigger_hurt" {
        crate::game::trigger::spawn_scripted_hurt(host, cx, id, flags);
    } else if let Some(
        kind @ (crate::game::trigger::TriggerKind::Multiple
        | crate::game::trigger::TriggerKind::Once),
    ) = crate::game::trigger::kind_of(&name)
    {
        crate::game::trigger::spawn_scripted_multi(host, cx, id, kind, flags);
    } else if !crate::game::mover::door::spawn(host, cx, id, &name, &[]) {
        crate::game::mover::spawn_sine(host, cx, id, &name, None);
    }
    Ok(Value::Entity(id))
}

/// `spawnStruct()`: a bare struct, unrelated to the entity table.
pub fn spawn_struct(
    _host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    Ok(Value::Struct(cx.new_struct()))
}

/// `delete()` defers the free rather than performing it now: it arms the
/// entity's think for `DELETE_DEFER_MS` out, so a later `getEntArray` still
/// sees it until that think comes due (`ScriptRuntime::run_frame`'s think
/// pass). `_load.gsc`'s exploder threads end with one. The clip goes now:
/// a `script_brushmodel`'s brushes are in the world only through its link
/// (`SP_script_brushmodel`, game.mp 0x60fb8), and retail's `G_FreeEntity`
/// unlinks, which is how `_gameobjects::main` takes carentan's bombzone
/// clips out of every gametype but sd (docs/research/cod11-mantle.md, "A
/// submodel's brushes are its entity's"). It notifies `"death"` with the
/// entity first (cod11-gsc-object-model.md 14), which ends a stock
/// `point endon("death")` on a deleted `bas` spawn point. CoD4's number
/// joins the free list in the call (`HostProfile::delete_queues_number`).
pub fn delete(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    let client = host.ents.get(id).is_some_and(|e| e.client.is_some());
    if client && host.profile.delete_refuses_client {
        return Err(ErrorKind::Custom("Cannot delete a client entity".into()));
    }
    let death = cx.intern_folded("death");
    cx.notify(Target::Entity(id), death, vec![Value::Entity(id)]);
    if host.profile.delete_queues_number {
        host.ents.queue_number(id);
    }
    unlink_and_free(host, id);
    Ok(Value::Undefined)
}

/// `delete()`'s unlink, and its free armed [`DELETE_DEFER_MS`] out. A
/// client keeps his entity: its slot is the connection's until the drop.
pub(crate) fn unlink_and_free(host: &mut GameHost, id: EntId) {
    link_submodel(host, id, false);
    // The unlink (0x5da81) is now; the slot's reuse waits.
    let client = host.ents.get(id).is_some_and(|e| e.client.is_some());
    if let Some(e) = host.ents.get_mut(id).filter(|_| !client) {
        e.unlinked = true;
        host.area.unlink(id.0);
    }
    host.unlink_world_copy(id);
    if client {
        return;
    }
    host.ents
        .schedule(id, ThinkFn::Free, host.level_time_ms + DELETE_DEFER_MS);
}

fn set_hidden(host: &mut GameHost, recv: Option<Target>, hidden: bool) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    let e = host
        .ents
        .get_mut(id)
        .ok_or(ErrorKind::BadType("no such entity"))?;
    e.hidden = hidden;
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
    // Model 0 is the world clip itself, not a submodel; unlinking it would
    // take every world brush out of every trace, and a stock `notsolid()` on
    // a `"*0"` entity would do exactly that.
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

/// The flag is what the wire build reads; the link is what the clip reads,
/// since a submodel's brushes are in the world only through its entity
/// (docs/research/cod11-mantle.md, "A submodel's brushes are its entity's").
/// `_load.gsc` `notsolid()`s every `exploder` brush model at map load, which
/// is the only place three stock maps lose that collision.
fn set_solid(host: &mut GameHost, recv: Option<Target>, solid: bool) -> Result<Value, ErrorKind> {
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
    }
    // CoD4's write a `script_model`'s too: 0 (`cod4_lnxded` 0x809a053) or
    // 0x2080 (0x809a186), which rounds meet (cod4-combat.md 13.1).
    if model && matches!(host.ext, crate::game::host::HostExt::Cod4(_)) {
        host.set_link_contents(id, if solid { 0x2080 } else { 0 });
    }
    link_submodel(host, id, solid);
    Ok(Value::Undefined)
}

/// `hide()`/`show()` and `solid()`/`notSolid()` flip real flags on the
/// entity, not script-struct keys: `_load.gsc` hides every exploder model
/// at load, and a hidden entity goes out with `EF_NODRAW`.
pub fn hide(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_hidden(host, recv, true)
}

pub fn show(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_hidden(host, recv, false)
}

pub fn solid(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_solid(host, recv, true)
}

pub fn not_solid(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_solid(host, recv, false)
}

/// `setModel(name)` allocates a model configstring slot and stores the name,
/// so `.model` reads back what was set, then drops the links of children on
/// a tag the new model lacks (`G_DObjUpdate`, `link::model_changed`), and
/// links the entity (0x5db16): a `script_model` is filed under its new
/// model's bounds from here (combat doc 14.7). 1.7's (0x80c3c6c) links
/// nothing: the entity keeps its place until its next link
/// (cod4-collision.md 3.4.1.5.1).
pub fn set_model(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    let Some(Value::String(name)) = args.first() else {
        return Err(ErrorKind::BadType("setModel takes a model name"));
    };
    let mut name = *name;
    let text = cx.resolve(name).to_string();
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
pub fn get_origin(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    let origin = cx.intern_folded("origin");
    Ok(host.get_field(cx, id, origin))
}

/// `getEntityNumber()`. A HUD element is not a gentity, it has its own field
/// table, so asking for its entity number is a type error
/// (docs/research/cod11-gsc-object-model.md section 3).
pub fn get_entity_number(
    _host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    if id.0 >= FIRST_HUD_ELEM {
        return Err(ErrorKind::BadType(
            "getEntityNumber on a HUD element, not a gentity",
        ));
    }
    Ok(Value::Int(id.0 as i32))
}

/// `self placeSpawnpoint()` (entity method 37, `game.mp.i386.so` 0x5bedc):
/// drops a spawnpoint onto the floor at map load. All three of retail's
/// traces are `trap_TraceCapsule` with `playerMins`/`playerMaxs` and mask
/// 0x2810011 (docs/research/cod11-gsc-object-model.md, section 16): up 128
/// from the origin, down 262144 from there, and a zero-length test at the
/// endpoint, which feeds the "in solid" warning and whose own endpoint is
/// where the spawnpoint goes (16.3: on 1.1d that end is the drop's moved
/// by `cm_endpos`'s rounding, up to a float step). A point drop put
/// mp_harbor's entity 241 below the world (`tests/placespawn_ab.rs`).
///
/// The one thing not carried is the `gentity_t+0x7c` word retail keeps off
/// the second trace: ours carries no entity identity.
pub fn place_spawnpoint(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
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
            placed[0] as i32,
            placed[1] as i32,
            placed[2] as i32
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
pub fn is_player(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    // A non-entity answers false rather than refusing: retail's `isPlayer`
    // (0x5efd4) opens with `Scr_GetType(0)` and jumps straight to
    // `Scr_AddInt(0)` for anything but type 7, so `isPlayer(undefined)` is 0.
    // VERIFIED, the type compare and both `Scr_AddInt` arms. It matters
    // because a death with no attacker hands the callbacks `undefined`
    // (`Scr_PlayerKilled` 0x5cb30) and `dm.gsc:492` calls this on it unguarded.
    let Some(Value::Entity(id)) = args.first() else {
        return Ok(Value::Int(0));
    };
    let live = host.ents.get(*id).is_some_and(|e| e.client.is_some());
    Ok(Value::Int(i32::from(live)))
}

/// `isAlive(ent)` (`.so` 0x5cf8c): 0 for an argument that is not an entity,
/// otherwise `health > 0` (docs/research/cod11-gsc-object-model.md, 23.5). A
/// client's health lives on the host's vitals array, not the generic field
/// table; any other entity reads its `health` field as an int.
pub fn is_alive(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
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
pub fn is_defined(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let defined = match args.first() {
        None | Some(Value::Undefined) => false,
        Some(Value::Entity(id)) => host.ents.get(*id).is_some(),
        Some(_) => true,
    };
    Ok(Value::Int(defined as i32))
}

/// `isTouching(other)`: a box (a client's capsule) against a trigger's
/// brushes, else a box overlap (`trigger::entity_contact`).
pub fn is_touching(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let a = entity_receiver(recv)?;
    let Some(Value::Entity(b)) = args.first() else {
        return Err(ErrorKind::BadType("isTouching takes an entity"));
    };
    let b = *b;
    Ok(Value::Int(
        crate::game::trigger::entity_contact(host, cx, a, b) as i32,
    ))
}

/// `self linkTo(parent [, tag [, originOffset, anglesOffset]])` (0x59cc4).
///
/// On a client the offset is the gap it already stands at, in the parent's
/// frame, which is what retail's fixed-link arm re-applies off the parent
/// every frame; the sim owns the playerstate, so this only queues the edge
/// (docs/research/cod11-gsc-object-model.md, 23.2). A client takes no tag.
///
/// Anything else goes through `crate::game::link`, gated on the receiver's
/// link bit (`link::has_link_bit`, 23.2). A turret's record reads the gun's
/// own pose, so the barrel and its gunner follow the link.
pub fn link_to(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let child = entity_receiver(recv)?;
    let Some(&Value::Entity(parent)) = args.first() else {
        return Err(ErrorKind::BadType("linkTo needs an entity to link to"));
    };
    if let Some(slot) = ClientSlot::of_entity(&host.ents, child) {
        return link_client(host, cx, slot, child, parent);
    }
    let classname = super::super::link::classname(host, cx, child);
    if !super::super::link::has_link_bit(host, child, &classname) {
        return Err(ErrorKind::Custom(format!(
            "entity (classname: '{classname}') does not currently support linkTo"
        )));
    }
    let tag = match args.get(1) {
        Some(Value::String(t)) => Some(cx.resolve(*t).to_string()),
        Some(_) => return Err(ErrorKind::BadType("linkTo's tag must be a string")),
        None => None,
    };
    let offset = if args.len() > 2 {
        match (args.get(2), args.get(3)) {
            (Some(Value::Vector(o)), Some(Value::Vector(a))) => Some((*o, *a)),
            _ => return Err(ErrorKind::BadType("linkTo's offsets must be two vectors")),
        }
    } else {
        None
    };
    super::super::link::link(host, cx, child, parent, tag.as_deref(), offset)
        .map(|()| Value::Undefined)
        .map_err(|e| ErrorKind::Custom(e.message()))
}

/// [`link_to`] on a client.
fn link_client(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: ClientSlot,
    child: EntId,
    parent: EntId,
) -> Result<Value, ErrorKind> {
    let origin = cx.intern_folded("origin");
    let at = |host: &mut GameHost, cx: &mut Cx, id| host.vec_field_at(cx, id, origin).to_array();
    let child = at(host, cx, child);
    let anchor = at(host, cx, parent);
    let angles = cx.intern_folded("angles");
    let parent_angles = host.vec_field_at(cx, parent, angles).to_array();
    // In the parent's own frame, so a turning parent swings the child round
    // with it (docs/research/cod11-movers.md, section 13).
    let d = glam::Vec3::from(child) - glam::Vec3::from(anchor);
    let axis = vcod_common::x87::angles_to_axis(parent_angles.into());
    let offset = [d.dot(axis[0]), d.dot(axis[1]), d.dot(axis[2])];
    host.client_link_ops
        .push((slot.index(), LinkOp::Link { parent, offset }));
    Ok(Value::Undefined)
}

/// `self unlink()` (0x5d594), `G_EntUnlink`: the entity stays where the link
/// last put it. A no-op on an unlinked entity: `G_EntUnlink` does nothing
/// without a link record.
pub fn unlink(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    if let Some(slot) = ClientSlot::of_entity(&host.ents, id) {
        host.client_link_ops.push((slot.index(), LinkOp::Unlink));
    } else {
        super::super::link::unlink(host, id);
    }
    Ok(Value::Undefined)
}

/// `self enableLinkTo()` (0x5d5d0, `crate::game::link::enable`).
pub fn enable_link_to(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let id = entity_receiver(recv)?;
    super::super::link::enable(host, cx, id)
        .map(|()| Value::Undefined)
        .map_err(ErrorKind::Custom)
}

/// `trigger enableGrenadeTouchDamage()` (1.1d 0x5de94, UO 0x69bd4) and
/// its `disable` twin (0x5def0): the `flags` 0x8000 bit
/// `G_GrenadeTouchTriggerDamage` keeps (combat doc 14.8). Anything but a
/// `trigger_damage` is a script error.
pub fn enable_grenade_touch_damage(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_grenade_touch(host, recv, true)
}

pub fn disable_grenade_touch_damage(
    host: &mut GameHost,
    _cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    set_grenade_touch(host, recv, false)
}

fn set_grenade_touch(
    host: &mut GameHost,
    recv: Option<Target>,
    on: bool,
) -> Result<Value, ErrorKind> {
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

    /// `setModel` links (0x5db16): a `script_model` spawned with no model
    /// is filed under its world box, and from its `setModel` under the
    /// model's bounds about its origin (combat doc 14.7).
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

    /// The two `spawn`s the one name dispatches. A receiver picks the
    /// `ClientSpawn` form: it moves the client, queues the sim's move with
    /// the mode `sessionstate` names, and clears the weapon set the loadout
    /// is about to refill. No receiver still allocates a map entity.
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

            // The other two modes go through the same builtin: the
            // `sessionstate` string is the whole of what tells them apart
            // (map-cycle doc, 6.1). None of the three writes health
            // (`probe_victims`, combat doc 5.6).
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

    /// Two players spawned in one frame: the second spawn's
    /// `positionWouldTelefrag` sees the first body on its spot, though the
    /// first's last move left it dead (`pm_type` 6). Read stale, both took
    /// one spawn point and stood wedged in each other.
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

    /// `dropHealth()`'s `spawn("item_health", origin)` makes an item: row 68
    /// registered and on the wire as an `ET_ITEM` no dropper owns.
    #[test]
    fn a_script_spawned_item_health_is_an_item_on_the_wire() {
        let (mut vm, mut host) = fixture();
        let id = vm.with_cx(|cx| {
            let cls = Value::String(cx.intern_exact("item_health"));
            let at = Value::Vector([10.0, 20.0, 30.0]);
            let Value::Entity(id) = spawn(&mut host, cx, None, &[cls, at]).unwrap() else {
                panic!("spawn returns the entity");
            };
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

    /// `dropHealth()`'s shape: `spawn("item_health", ..)`, then a random yaw
    /// written into `.angles` before the frame ends. The pack falls from the
    /// item pass, so the landing aligns the script's yaw to the slope rather
    /// than the script's write flattening an earlier alignment.
    #[test]
    fn a_script_spawned_item_health_lands_on_the_slope_facing_the_scripts_yaw() {
        let (mut vm, mut host) = fixture();
        host.world = Some(Rc::new(World {
            collision: vcod_common::collision::ramp_test_world(10.0, 0.0, 512.0),
            vis: vcod_common::mapworld::Visibility::none(),
            spawn: ([0.0, 0.0, 64.0], 0.0),
            spawn_points: Vec::new(),
            spawns: Vec::new(),
            hazards: Vec::new(),
            rubble: Vec::new(),
            nav_cover: Vec::new(),
            nav_goals: Vec::new(),
            prop_areas: None,
        }));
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

    /// `spawn` on an entity that is not a player is retail's
    /// `entity %i is not a player`, not a silently ignored move.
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

    /// `placeSpawnpoint` drops the entity onto the floor: the test world's
    /// floor is at z = 0, so a spawnpoint hovering at 100 lands there.
    #[test]
    fn placespawnpoint_drops_the_spawnpoint_onto_the_floor() {
        let (mut vm, mut host) = fixture();
        host.world = Some(Rc::new(World {
            collision: vcod_common::collision::test_world(&[]),
            vis: vcod_common::mapworld::Visibility::none(),
            spawn: ([0.0, 0.0, 64.0], 0.0),
            spawn_points: Vec::new(),
            spawns: Vec::new(),
            hazards: Vec::new(),
            rubble: Vec::new(),
            nav_cover: Vec::new(),
            nav_goals: Vec::new(),
            prop_areas: None,
        }));
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let origin = cx.intern_folded("origin");
            host.set_field(cx, e, origin, Value::Vector([0.0, 0.0, 100.0]))
                .unwrap();
            place_spawnpoint(&mut host, cx, Some(Target::Entity(e)), &[]).unwrap();
            let Value::Vector(placed) = host.get_field(cx, e, origin) else {
                panic!("a spawnpoint keeps a vector origin");
            };
            assert!(
                placed[2].abs() < 1.0,
                "expected the floor at z = 0, got {placed:?}"
            );
        });
    }

    /// The drop is a player-sized capsule, not a point: a spawnpoint 10
    /// units short of a 40-unit ledge lands on the ledge, which the capsule's
    /// 15-unit radius overhangs, where a point would fall past it to the
    /// floor. The same shape stops a spawnpoint that starts inside a floor
    /// brush from dropping out of the world, which is what mp_harbor's
    /// entity 241 did (`crates/server/tests/placespawn_ab.rs`).
    #[test]
    fn placespawnpoint_drops_a_player_capsule() {
        let (mut vm, mut host) = fixture();
        host.world = Some(Rc::new(World {
            collision: vcod_common::collision::test_world(&[(
                Vec3::new(20.0, -64.0, 0.0),
                Vec3::new(100.0, 64.0, 40.0),
            )]),
            vis: vcod_common::mapworld::Visibility::none(),
            spawn: ([0.0, 0.0, 64.0], 0.0),
            spawn_points: Vec::new(),
            spawns: Vec::new(),
            hazards: Vec::new(),
            rubble: Vec::new(),
            nav_cover: Vec::new(),
            nav_goals: Vec::new(),
            prop_areas: None,
        }));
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
        World {
            collision: vcod_common::collision::submodel_test_world(
                "{\n\"classname\" \"script_brushmodel\"\n\"model\" \"*1\"\n\"origin\" \"200 0 0\"\n}",
                &[([-8.0, -8.0, 0.0], [8.0, 8.0, 64.0])],
            ),
            vis: vcod_common::mapworld::Visibility::none(),
            spawn: ([0.0, 0.0, 64.0], 0.0),
            spawn_points: Vec::new(),
            spawns: Vec::new(),
            hazards: Vec::new(),
            rubble: Vec::new(),
            nav_cover: Vec::new(),
            nav_goals: Vec::new(),
            prop_areas: None,
        }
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

    /// `notSolid()` has to reach the clip, not just the flag: a submodel's
    /// brushes are in the world only through its entity, so this is the
    /// unlink `_load.gsc` performs on every `exploder` brush model and
    /// `_utility.gsc`'s `brush_show` undoes.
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

    /// An entity whose `model` is an xmodel name owns no brushes, so
    /// `notSolid()` on one must not unlink submodel 1, or any script model
    /// standing near a door would take the door out of the clip.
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

    /// No collision loaded is every unit test and any host built without a
    /// map, and it must leave the entity where the entity lump put it rather
    /// than dropping it 262144 units into nothing.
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

    /// `getEntArray(value, key)` walks slots in ascending entity number and
    /// keeps the ones whose field equals the value: `Scr_GetEntArray`
    /// 0x61980, which loops 0..level.num_entities filtering on `inuse`.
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

    /// A kept answer (`EntArrays`) follows every change the walk would
    /// see: a write into or out of the text, a spawn, a free, and a write
    /// through a plain mutable reach.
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
        });
    }

    /// `getEntArray()` with no arguments is every entity in use, in the same
    /// ascending order, no filter: `_gameobjects::main` opens with it.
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

    /// The key is resolved the same way a plain `.name` read is, so a radiant
    /// key works as a key. The corpus passes six: targetname, classname,
    /// script_noteworthy, target, export and team.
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

    /// The key argument is a string value, so it is matched exactly, not
    /// folded; the field name it names is then folded like any field name.
    #[test]
    fn get_ent_array_returns_an_empty_array_when_nothing_matches() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let want = Value::String(cx.intern_exact("nothing"));
            let key = Value::String(cx.intern_exact("classname"));
            let Value::Array(arr) = get_ent_array(&mut host, cx, None, &[want, key]).unwrap()
            else {
                panic!()
            };
            assert_eq!(cx.array_len(arr), 0);
        });
    }

    /// `getEnt` is the single-result form and yields `undefined` on a miss,
    /// which is what every `isDefined(getEnt(...))` in the corpus tests.
    #[test]
    fn get_ent_yields_undefined_on_a_miss() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let want = Value::String(cx.intern_exact("nope"));
            let key = Value::String(cx.intern_exact("targetname"));
            assert_eq!(
                get_ent(&mut host, cx, None, &[want, key]).unwrap(),
                Value::Undefined
            );
        });
    }

    /// `spawn(classname, origin)` makes a live entity with both fields set,
    /// numbered after everything already in the table.
    #[test]
    fn spawn_sets_classname_and_origin() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let cls = Value::String(cx.intern_exact("script_origin"));
            let at = Value::Vector([64.0, 0.0, 0.0]);
            let Value::Entity(e) = spawn(&mut host, cx, None, &[cls, at]).unwrap() else {
                panic!()
            };
            assert_eq!(e, EntId(72, 0));
            let o = cx.intern_folded("origin");
            assert_eq!(host.get_field(cx, e, o), Value::Vector([64.0, 0.0, 0.0]));
        });
    }

    /// `delete()` defers the free: the entity stays in iteration until its
    /// think comes due, `DELETE_DEFER_MS` past the call, and only then does
    /// a later `getEntArray` stop seeing it. `_load.gsc`'s exploder threads
    /// end with one.
    #[test]
    fn delete_defers_the_free_until_its_think_is_due() {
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
    }

    /// `hide`/`show` and `solid`/`notSolid` flip real flags on the entity, not
    /// script-struct keys: `_load.gsc` hides every exploder model at load and
    /// a hidden entity goes out with `EF_NODRAW`.
    #[test]
    fn hide_and_notsolid_flip_entity_flags() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let t = Some(Target::Entity(e));
            assert!(!host.ents.get(e).unwrap().hidden);
            hide(&mut host, cx, t, &[]).unwrap();
            assert!(host.ents.get(e).unwrap().hidden);
            show(&mut host, cx, t, &[]).unwrap();
            assert!(!host.ents.get(e).unwrap().hidden);
            not_solid(&mut host, cx, t, &[]).unwrap();
            assert!(!host.ents.get(e).unwrap().solid);
        });
    }

    /// `isPlayer` answers for a live client's entity only: a map entity
    /// and a handle to a client who left (the VM's dead entity type on
    /// retail) read 0 (BUG-114).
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

    /// `isAlive` reads a client's health off the host's vitals array, a
    /// non-entity argument answers 0, and any other entity reads its own
    /// `health` field.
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

    /// A handle to a freed slot reads undefined: `sd.gsc:1850` (the plant) and
    /// `2019` (the defuse) test `isDefined(other.progressbackground)` on the
    /// handle an abort `destroy()`ed, and make a fresh element only on false.
    /// The same for a `delete()`d entity once its deferred free has run.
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

    /// `getEntityNumber` on a HUD element is a type error: HUD elements have
    /// their own field table and are not gentities
    /// (docs/research/cod11-gsc-object-model.md section 3).
    #[test]
    fn get_entity_number_refuses_a_hud_element() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let hud = Some(Target::Entity(EntId(FIRST_HUD_ELEM, 0)));
            assert!(get_entity_number(&mut host, cx, hud, &[]).is_err());
        });
    }

    /// `setModel` allocates a model configstring slot and stores the name,
    /// so `.model` reads back what was set.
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

    /// `istouching` is a box overlap, not a distance: a player standing in a
    /// bombzone 200 units wide is touching it well past the old 32-unit
    /// origin comparison's reach, and one clear of the zone's edge plus the
    /// player's own half-width is not. The boundary is the sum of the two
    /// boxes' half-extents (100 + 15 = 115), not the zone's edge alone.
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

    /// Against a trigger's brushes `istouching` is the touch pass's contact,
    /// not the submodel's box: mp_hurtgen's minefield `*2` is an L of
    /// brushes, and `_minefields.gsc`'s re-check half a second after the
    /// click killed bots that had walked out of the brush but not out of its
    /// box.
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

    /// A client's side of `istouching` is its capsule, not its box
    /// (`trap_EntityContactCapsule`, object-model doc 22.2): against a
    /// 45-degree wall the box's corner reaches 15 * sqrt 2 where the
    /// capsule reaches 15.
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

    /// Client against client is capsule against capsule
    /// (`CM_TestCapsuleInCapsule`, object-model doc 22.2): two players 22
    /// apart on each axis overlap as boxes but their radius 15 capsules sit
    /// 31.1 apart. A side whose `r.contents` is 0 is never touched.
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

    /// A non-brush argument is contacted through its temp box model, whose
    /// `r.contents` must meet the mask of -1 (`cod_lnxded` 0x8054648,
    /// object-model doc 22.2): a player standing on a `script_origin`
    /// (contents 0) is not touching it, on a `script_model` (0x2080) is.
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
        });
    }

    /// A client's side of `istouching` is the stance box its last cmd left
    /// in `r.maxs` (object-model doc 22.3): a trigger 60 up meets a
    /// standing player only, and a player stacked 60 over a crouched or
    /// prone one clears it.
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

    /// `linkTo` takes the offset the client already stands at and `unlink`
    /// releases it; both are edges the sim applies (object-model doc, 23.2).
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
                    LinkOp::Link {
                        parent: zone,
                        offset: [10.0, 0.0, 0.0]
                    }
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
