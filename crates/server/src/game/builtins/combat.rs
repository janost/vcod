//! Combat builtins: the damage path's script half, the blast radius and a
//! real collision trace.

use super::args::{float, int};
use crate::game::builtins::client::client_receiver;
use crate::game::combat::{DFLAG_NO_KNOCKBACK, DFLAG_RADIUS};
use crate::game::host::{GameHost, SimOp};
use crate::game::script::CALLBACK_SETUP;
use crate::game::slot::ClientSlot;
use crate::game::temp_entity::{Scope, TempEntity};
use glam::Vec3;
use vcod_common::net::protocol::ENTITYNUM_WORLD;
use vcod_gsc::{ArrayKey, Cx, EntId, ErrorKind, Host, Target, Value};

use super::Builtin;

pub const NAMES: &[(&str, Builtin)] = &[
    ("bullettrace", bullet_trace),
    ("finishplayerdamage", finish_player_damage),
    ("obituary", obituary),
    ("radiusdamage", radius_damage),
    (
        "setplayerignoreradiusdamage",
        set_player_ignore_radius_damage,
    ),
    ("suicide", suicide),
];

/// `EV_OBITUARY`, the killfeed event
/// (`docs/research/cod11-events-and-fx.md` section 1).
use vcod_common::net::event_ids::EV_OBITUARY;

/// `self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags,
/// sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc)` (`.so` 0x4376c), where a
/// player's damage lands (combat doc, section 4.5): the health comes off the
/// host's vitals here, and everything the sim does with it (knockback,
/// the feedback fields, `EV_PAIN` or `EV_DEATH`) goes out as one `SimOp`.
/// A killing hit runs `player_die` (5.1): a grenade still cooking is dropped
/// live, and the callback into
/// `CodeCallback_PlayerKilled` is spawned so it runs before this builtin's
/// caller continues, which is what lets the stock damage callback read
/// `self.sessionstate` on its next line and find it `"dead"`. The follower
/// walk runs when that callback returns ([`GameHost::player_die_walk`]).
///
/// A bullet weapon's hit raises its two flesh impacts here and nowhere else,
/// so a hit the script refuses (friendly fire off) shows none. The 250 clamp
/// and `pm_time` of 4.5's knockback are the sim's.
pub fn finish_player_damage(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let slot = client_receiver(host, recv)?.index();
    let [
        inflictor,
        attacker,
        damage,
        dflags,
        mod_,
        weapon,
        point,
        dir,
        hitloc,
    ] = args
    else {
        return Err(ErrorKind::BadType(
            "finishPlayerDamage takes nine arguments",
        ));
    };
    let damage = int(Some(damage), "expected a number")?;
    let dflags = int(Some(dflags), "expected a number")?;
    // `iDamage <= 0` returns without doing anything (4.5).
    if damage <= 0 {
        return Ok(Value::Undefined);
    }
    let attacker_slot = match attacker {
        Value::Entity(a) => ClientSlot::of_entity(&host.ents, *a).map(ClientSlot::index),
        _ => None,
    };
    let dir = match dir {
        // `VectorNormalize2` into the knockback's copy (1.1d 0x43922 into
        // 0x3da68; 1.5b 0x3ee76, UO 0x47634; cod11-combat.md 4.5).
        Value::Vector(d) if host.profile.combat.stored_damage_dir => {
            vcod_common::x87::normalize2_stored(Vec3::from(*d)).into()
        }
        Value::Vector(d) => vcod_common::x87::normalize(Vec3::from(*d)).into(),
        _ => [0.0; 3],
    };
    let point = match point {
        Value::Vector(p) => *p,
        _ => [0.0; 3],
    };
    let bullet = match weapon {
        Value::String(w) => host
            .defs
            .weapon_index(cx.resolve(*w))
            .and_then(|i| host.weapons.get(i))
            .filter(|d| d.weapon_type == "bullet")
            .map(|d| d.sounds.rifle_bullet),
        _ => None,
    };
    if let Some(rifle_bullet) = bullet {
        // No attacker entity reads as `g_entities[ENTITYNUM_WORLD]` (4.5).
        let other = match attacker {
            Value::Entity(a) => a.0,
            _ => ENTITYNUM_WORLD,
        };
        let pair = crate::game::combat::flesh_impacts(point, dir, rifle_bullet, other, slot);
        for te in pair {
            host.add_temp_entity(cx, te);
        }
    }
    let attacker_ent = match attacker {
        Value::Entity(a) => Some(*a),
        _ => None,
    };
    // `finishPlayerDamage` hands `player_die` the attacker as the inflictor
    // for an entity inflictor and the world otherwise (4.4).
    let inflictor_ent = match inflictor {
        Value::Entity(_) => attacker_ent,
        _ => None,
    };
    let dead_yaw = dead_yaw(host, cx, slot, inflictor_ent, attacker_ent);
    let v = &mut host.clients[slot].vitals;
    // A client `player_die` already ran on (a blast that reaches it before
    // its end frame, 14.5) loses health as any other, clamped at -999
    // (0x43c5c), and dies no second time: `player_die` cleared `die`.
    let fatal = !v.dead && v.health - damage <= 0;
    v.health = (v.health - damage).max(-999);
    if fatal {
        host.die(slot);
    }
    host.client_sim_ops.push((
        slot,
        SimOp::Damaged {
            damage,
            point,
            dir,
            knockback: dflags & DFLAG_NO_KNOCKBACK == 0,
            attacker: attacker_slot,
            dead_yaw,
            fatal,
        },
    ));
    if fatal {
        drop_cooking_grenade(host, cx, slot);
        let weapon = gun_credit(host, cx, attacker_slot, *weapon).unwrap_or(*weapon);
        // Both start as `g_entities[ENTITYNUM_WORLD]` (0x43778) and only an
        // entity argument replaces them, so a fall's death names the world
        // twice (player-clip doc 8.10). An entity inflictor is replaced by
        // the attacker argument, `Scr_GetEntity(1)` (0x43827), so a
        // grenade's kill names the thrower twice (combat doc 4.4). What
        // retail does with an entity inflictor and no attacker entity is
        // not read; the world stands in.
        let world = Value::Entity(host.ents.world(cx));
        let attacker = match attacker {
            Value::Entity(_) => *attacker,
            _ => world,
        };
        let inflictor = match inflictor {
            Value::Entity(_) => attacker,
            _ => world,
        };
        notify_death(cx, recv, attacker);
        let killed = cx.func_ref(CALLBACK_SETUP, "CodeCallback_PlayerKilled");
        cx.spawn_then(
            killed,
            recv,
            host.callback_args(
                "CodeCallback_PlayerKilled",
                vec![
                    inflictor,
                    attacker,
                    Value::Int(damage),
                    *mod_,
                    weapon,
                    Value::Vector(dir),
                    *hitloc,
                ],
            ),
            slot as u32,
        );
    }
    Ok(Value::Undefined)
}

/// `player_die`'s kill credit (turrets doc 11): a killer on a gun has the
/// kill put on the gun's weapon, provided the weapon he was credited with
/// names one at all.
fn gun_credit(
    host: &GameHost,
    cx: &mut Cx,
    attacker: Option<usize>,
    weapon: Value,
) -> Option<Value> {
    let Value::String(name) = weapon else {
        return None;
    };
    host.defs
        .weapon_index(cx.resolve(name))
        .filter(|&i| i != 0)?;
    let attacker = attacker?;
    let rec = host.turrets.values().find(|r| r.owner == Some(attacker))?;
    Some(Value::String(cx.intern_exact(&rec.weapon)))
}

/// The z `player_die` raises the drop's origin by (combat doc, 5.1 step 5).
const DEATH_DROP_LIFT: f32 = 40.0;
/// The speed the three draws are scaled by (combat doc, 11.3).
const DEATH_DROP_SPEED: f32 = 160.0;

/// Combat doc, 5.1 step 5: a player killed with a grenade cooking drops it
/// live from `r.currentOrigin` with z raised, on whatever fuse was left. The
/// velocity is 11.3's arithmetic over three `rand()` draws, whose negative
/// constant puts x and y in (-480, -160] and z in (-160, 0]; the skew is
/// retail's and is not a random direction.
///
/// The origin is the player's `origin` field, `r.currentOrigin`: snapped
/// inside the dying player's own cmd, the unsnapped `ps.origin` everywhere
/// else (5.5). The fuse is the one `Server::replay_moves` mirrored.
fn drop_cooking_grenade(host: &mut GameHost, cx: &mut Cx, slot: usize) {
    let fuse = host.clients.get(slot).map(|c| c.grenade_ms).unwrap_or(0);
    if fuse == 0 {
        return;
    }
    host.clients[slot].grenade_ms = 0;
    let Some(player) = host.ents.handle(slot as u32) else {
        return;
    };
    let field = cx.intern_folded("origin");
    let Value::Vector(at) = host.get_field(cx, player, field) else {
        return;
    };
    let origin = Vec3::from(at) + Vec3::Z * DEATH_DROP_LIFT;
    // `self->s.weapon`: the grenade still in hand, since the drop runs ahead
    // of everything the death callback takes away.
    let weapon = host.clients[slot].weapons.current;
    let weapons = host.weapons.clone();
    let Some(def) = weapons.get(weapon as usize) else {
        return;
    };
    // `rand() * -2^-31`, one draw per component in retail's order.
    let (rx, ry, rz) = (-host.rand_unit(), -host.rand_unit(), -host.rand_unit());
    // Unrounded: `fire_grenade` truncates its `trDelta` and takes the
    // launch angles off it as it is (11.2).
    let velocity = Vec3::new(
        DEATH_DROP_SPEED * (2.0 * rx - 1.0),
        DEATH_DROP_SPEED * (2.0 * ry - 1.0),
        DEATH_DROP_SPEED * rz,
    );
    let name = def.projectile_model.clone().unwrap_or_default();
    let model = crate::configstrings::weapon_model_index(
        &host.configstrings,
        host.allocators.layout(),
        &name,
    );
    if model == 0 && !name.is_empty() {
        log::warn!(
            "the grenade client {slot} died holding carries {name:?}, which nothing precached"
        );
    }
    let now = host.level_time_ms;
    host.fire_grenade(
        cx,
        model,
        slot,
        weapon,
        origin,
        velocity,
        Vec3::ZERO,
        fuse,
        now,
    );
}

/// `obituary(victim, attacker, weapon, meansOfDeath)` (`.so` 0x5a750): one
/// broadcast temp entity, encoded as `docs/research/cod11-hud-protocol.md`
/// sections 1 and 2 read it off the builtin. UO's (0x6a819) does nothing
/// under `sv_obituary 0` (its `g_obituary` vmCvar, INFERRED from the cvar
/// table's strings).
pub fn obituary(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    if host.profile.combat.obituary_cvar && super::cvar::atoi(host.cvars.get("sv_obituary")) == 0 {
        return Ok(Value::Undefined);
    }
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
    let (victim, weapon, means) = (*victim, *weapon, *means);
    // Only a player entity is named as the attacker; anything else is the
    // world, which is the branch retail takes on the script type.
    let attacker = match attacker {
        Value::Entity(a) if host.ents.get(*a).is_some_and(|e| e.client.is_some()) => a.0 as i32,
        _ => ENTITYNUM_WORLD as i32,
    };
    let defs = host.defs;
    let parm = match defs.mod_index(cx.resolve(means)) {
        Some(m) if defs.mod_flagged.contains(&m) => 0x80 | m,
        _ => defs
            .weapon_index(cx.resolve(weapon))
            .map_or(0, |i| i as i32),
    };
    let origin_atom = cx.intern_folded("origin");
    let origin = match host.get_field(cx, victim, origin_atom) {
        // UO's raises it at `vec3_origin` (0x6a819).
        _ if host.profile.combat.obituary_at_origin => [0.0; 3],
        Value::Vector(v) => v,
        _ => [0.0; 3],
    };
    host.add_temp_entity(
        cx,
        TempEntity {
            event: EV_OBITUARY,
            parm,
            surf_type: 0,
            other: victim.0,
            attacker,
            weapon: 0,
            origin,
            client_num: 0,
            scale: 0,
            scope: Scope::Broadcast,
            quake: None,
            origin2: None,
        },
    );
    Ok(Value::Undefined)
}

/// `player_die`'s `stats[1]` (combat doc 5.1 item 11, 1.1d 0x49c2c..
/// 0x49d01): `vectoyaw` toward the attacker unless he is the victim, else
/// toward the inflictor unless that is the victim, else the victim's own
/// `angles` yaw, truncated. `None` is the world, which stands at the
/// origin.
pub(crate) fn dead_yaw(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    inflictor: Option<EntId>,
    attacker: Option<EntId>,
) -> i32 {
    let me = host.ents.handle(slot as u32);
    let mut vector = |id: Option<EntId>, name: &str| {
        let Some(id) = id else {
            return [0.0; 3];
        };
        host.vec_field(cx, id, name).to_array()
    };
    let Some(toward) = [attacker, inflictor]
        .into_iter()
        .find(|e| *e != me || e.is_none())
    else {
        return vector(me, "angles")[1] as i32;
    };
    let (to, from) = (vector(toward, "origin"), vector(me, "origin"));
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    super::math::vectoyaw(d) as i32
}

/// The three effects a suicide has, for the two callers that need them: the
/// `suicide` builtin and `Cmd_Kill_f`. Writes the vitals, queues the sim's
/// `Damaged` op and returns `CodeCallback_PlayerKilled`'s arguments, the two
/// CoD2 adds among them,
/// leaving only the invocation to the caller: a builtin spawns the thread
/// so it runs before its own next instruction, while the client command has
/// nothing waiting on it and starts one.
///
/// `None` for a client that is already dead. The sim's damage is zero and the
/// knockback off, so the sim raises `EV_DEATH` and nothing else. The
/// callback gets what both retail callers hand `player_die`: the victim as
/// inflictor and attacker, damage 100000, weapon 0 (`"none"`), no direction
/// and hit location 0 (5.1), so the dead yaw is his own `angles` yaw.
pub fn suicide_effects(host: &mut GameHost, cx: &mut Cx, slot: usize) -> Option<Vec<Value>> {
    if host.clients.get(slot).map(|c| &c.vitals)?.dead {
        return None;
    }
    host.die(slot);
    let me = host.ents.handle(slot as u32);
    let dead_yaw = dead_yaw(host, cx, slot, me, me);
    host.client_sim_ops.push((
        slot,
        SimOp::Damaged {
            damage: 0,
            point: [0.0; 3],
            dir: [0.0; 3],
            knockback: false,
            attacker: Some(slot),
            dead_yaw,
            fatal: true,
        },
    ));
    drop_cooking_grenade(host, cx, slot);
    let me = Value::Entity(host.ents.handle(slot as u32)?);
    let none = Value::String(cx.intern_exact("none"));
    let args = vec![
        me,
        me,
        Value::Int(100000),
        Value::String(cx.intern_exact("MOD_SUICIDE")),
        none,
        Value::Undefined,
        none,
    ];
    Some(match host.as_cod2() {
        Some(_) => super::cod2::suicide_args(host, slot, args),
        None => host.callback_args("CodeCallback_PlayerKilled", args),
    })
}

/// `self suicide()` (`.so` 0x45358): the kill a player asks for. Retail
/// routes it through the same `player_die` every other death takes; here the
/// health comes off the vitals directly and the death callback is spawned
/// with `MOD_SUICIDE`, the same shape `finish_player_damage` uses for a
/// killing hit, follower walk included.
pub fn suicide(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Option<Target>,
    _args: &[Value],
) -> Result<Value, ErrorKind> {
    let slot = client_receiver(host, recv)?.index();
    let Some(args) = suicide_effects(host, cx, slot) else {
        return Ok(Value::Undefined);
    };
    notify_death(cx, recv, args[1]);
    let killed = cx.func_ref(CALLBACK_SETUP, "CodeCallback_PlayerKilled");
    cx.spawn_then(killed, recv, args, slot as u32);
    Ok(Value::Undefined)
}

/// `player_die`'s `Scr_Notify(self, "death", attacker)` ahead of
/// `Scr_PlayerKilled` (1.1 0x49a81, UO 0x4f9fe): what a stock
/// `self waittill("death")` (UO's rank icon, `_rank_gmi::RankHudDestroy`)
/// wakes on. Queued, so it lands once the calling thread's step returns,
/// after the killed callback's first run where retail raises it before.
fn notify_death(cx: &mut Cx, victim: Option<Target>, attacker: Value) {
    if let Some(victim) = victim {
        let death = cx.intern_folded("death");
        cx.notify(victim, death, vec![attacker]);
    }
}

/// `radiusDamage(origin, range, maxDamage, minDamage)` (`functions[72]`,
/// `.so` 0x5eef4): the blast a script sets off, with the world as the
/// attacker and `MOD_EXPLOSIVE` as the means of death.
///
/// The damage itself is [`crate::game::combat::Blast`], the same
/// `G_RadiusDamage` a grenade's blast goes through (combat doc, 14.1). The
/// builtin copies `setPlayerIgnoreRadiusDamage`'s flag into the word the
/// walk tests and zeroes that word when the walk ends (14.2); the flag
/// itself stays set.
///
/// The walk is retail's (14.5): the candidates are the client entities in
/// the blast's box when it goes off, each is tested for `takedamage` and
/// measured when its turn comes, and its `CodeCallback_PlayerDamage` runs to
/// its first `wait` before the next candidate is measured. Each callback is
/// a `spawn_then` whose return ([`blast_step`]) takes the next turn, so the
/// whole walk still ends before the calling thread's next line.
///
/// The position each victim is measured at is its `origin` field, the copy
/// `Server` mirrors from the sim every frame; its box and eye are the
/// standing ones, since the host does not carry a stance.
pub fn radius_damage(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    // Retail reads its four arguments by index (`Scr_GetVector(0)` and
    // `Scr_GetFloat(1)` to `(3)`), so anything past them is ignored rather
    // than refused.
    let [Value::Vector(origin), radius, max_damage, min_damage, ..] = args else {
        return Err(ErrorKind::BadType(
            "radiusDamage takes an origin, a range, a max damage and a min damage",
        ));
    };
    let blast = crate::game::combat::Blast::new(
        Vec3::from(*origin),
        float(Some(radius), "expected a number")?,
        float(Some(max_damage), "expected a number")?,
        float(Some(min_damage), "expected a number")?,
        None,
        None,
        "none",
        "MOD_EXPLOSIVE",
    )
    .rounded(host.profile.combat.blast_rounding)
    .at_entity_mid_clears(host.profile.combat.blast_at_entity_mid_clears);
    // United Offensive's builtin (0x6c229) takes an attacker and an
    // inflictor after the four, by count (`Scr_GetNumParam`): the attacker
    // the world when absent, the inflictor NULL (coduo-vehicles.md 11.2).
    // CoD4's is `game::cod4::radius::radius_damage`.
    let uo = host.profile.combat.radius_damage_attacker_args;
    let entity = |v: Option<&Value>| match v {
        Some(Value::Entity(e)) if uo => Some(*e),
        _ => None,
    };
    let (attacker, inflictor) = (entity(args.get(4)), entity(args.get(5)));
    let candidates = blast_candidates(host, cx, &blast);
    let by = attacker.and_then(|e| ClientSlot::of_entity(&host.ents, e));
    host.blast_noises.push((*origin, by.map(ClientSlot::index)));
    host.radius_ignore_active = host.ignore_radius_damage;
    host.blasts.push(ScriptBlast {
        blast,
        candidates,
        attacker,
        inflictor,
    });
    blast_step(host, cx);
    Ok(Value::Undefined)
}

/// `trap_EntitiesInBox` over the blast's box, in the area tree's order
/// (combat doc 14.7), kept to what the walk can damage: the clients, the
/// turrets and the `func_static`s with `takedamage`.
fn blast_candidates(
    host: &mut GameHost,
    cx: &mut Cx,
    blast: &crate::game::combat::Blast,
) -> Vec<EntId> {
    let (mins, maxs) = blast.search_box();
    let turrets: Vec<EntId> = host.blast_entities(cx).into_iter().map(|v| v.id).collect();
    host.area
        .entities_in_box(mins, maxs, -1)
        .into_iter()
        .filter_map(|n| host.ents.handle(n))
        .filter(|id| host.ents.get(*id).is_some_and(|e| e.client.is_some()) || turrets.contains(id))
        .collect()
}

/// One `radiusDamage` walk: the blast and the candidates whose turn has not
/// come yet, in walk order.
pub struct ScriptBlast {
    blast: crate::game::combat::Blast,
    candidates: Vec<EntId>,
    /// UO's attacker and inflictor arguments; the world and NULL without.
    attacker: Option<EntId>,
    inflictor: Option<EntId>,
}

/// The `spawn_then` token of a blast victim's damage callback. Every other
/// token is a slot (`GameHost::spawn_returned`).
pub const BLAST_TOKEN: u32 = u32::MAX;

/// The innermost walk's next turns, up to the first victim the blast
/// reaches, whose damage callback is queued to run before the walk goes on;
/// or, with no candidate left, the walk's end.
pub fn blast_step(host: &mut GameHost, cx: &mut Cx) {
    let origin_field = cx.intern_folded("origin");
    loop {
        let Some(walk) = host.blasts.last_mut() else {
            return;
        };
        if walk.candidates.is_empty() {
            host.blasts.pop();
            host.radius_ignore_active = false;
            return;
        }
        let id = walk.candidates.remove(0);
        let Some(slot) = ClientSlot::of_entity(&host.ents, id).map(ClientSlot::index) else {
            if host.ents.get(id).is_some() {
                blast_entity(host, cx, id);
            }
            continue;
        };
        if !host.clients[slot].vitals.takedamage || host.radius_ignore_active {
            continue;
        }
        let Value::Vector(stands) = host.get_field(cx, id, origin_field) else {
            continue;
        };
        let link = Vec3::from(host.clients[slot].link_origin);
        let victim = standing_victim(slot, Vec3::from(stands), link);
        let bodies = blast_bodies(host, cx);
        let world = host.world.clone();
        let models = host.blast_models(cx, id);
        let (fs, anims) = (host.fs.clone(), host.anims.clone());
        let mut bones = match (fs.as_deref(), anims.as_deref()) {
            (Some(fs), Some(anims)) => Some(crate::game::combat::BoneTraceCtx {
                fs,
                anims,
                rigs: &mut host.hit_rigs,
                arith: vcod_common::patch::Arith::for_protocol(host.defs.proto),
                now_ms: host.dobj_time_ms,
                posed: Some(&mut host.dobj_posed),
            }),
            _ => None,
        };
        let walk = host.blasts.last().expect("the walk this turn came from");
        let Some(hit) = walk.blast.hit(
            &victim,
            world.as_deref().map(|w| &w.collision),
            &models,
            &bodies,
            bones.as_mut(),
        ) else {
            continue;
        };
        // A rider takes a tenth; with no inflictor even a tank's driver does.
        let inflictor = host.blasts.last().and_then(|w| w.inflictor);
        let Some(damage) = host
            .vehicles
            .occupant_damage(slot, inflictor, hit.damage, DFLAG_RADIUS)
        else {
            continue;
        };
        let (mod_, none) = (cx.intern_exact("MOD_EXPLOSIVE"), cx.intern_exact("none"));
        // The inflictor is NULL and the attacker `g_entities[ENTITYNUM_WORLD]`
        // (combat doc, 14.2), so the callbacks get `undefined` and the world,
        // unless UO's call named them. The weapon is the inflictor's, else
        // the attacker's (`G_DamageClient` 0x4fd4b).
        let world_ent = host.ents.world(cx);
        let walk = host.blasts.last().expect("the walk this turn came from");
        let (attacker, inflictor) = (walk.attacker, walk.inflictor);
        let weapon = match inflictor.or(attacker) {
            Some(e) => {
                let w = crate::game::vehicle::inflictor_weapon(host, Some(e));
                let w = host.weapon_name(w).unwrap_or_else(|| "none".into());
                cx.intern_exact(&w)
            }
            None => none,
        };
        let args = vec![
            inflictor.map_or(Value::Undefined, Value::Entity),
            Value::Entity(attacker.unwrap_or(world_ent)),
            Value::Int(damage),
            Value::Int(DFLAG_RADIUS),
            Value::String(mod_),
            Value::String(weapon),
            Value::Vector(hit.point),
            Value::Vector(hit.dir),
            Value::String(none),
        ];
        let callback = cx.func_ref(CALLBACK_SETUP, "CodeCallback_PlayerDamage");
        let args = host.callback_args("CodeCallback_PlayerDamage", args);
        cx.spawn_then(callback, Some(Target::Entity(id)), args, BLAST_TOKEN);
        return;
    }
}

/// Every playing body, posed as the last end frame left it, at the origin a
/// `setOrigin` this frame may have moved it to. A client killed since then
/// is a corpse (`player_die`'s contents) and stops nothing.
fn blast_bodies(host: &mut GameHost, cx: &mut Cx) -> Vec<crate::game::combat::HitBody> {
    let origin_field = cx.intern_folded("origin");
    let mut bodies = Vec::new();
    if !host.profile.combat.bodies_shield_blasts {
        return bodies;
    }
    for (other, body) in host
        .clients
        .iter()
        .map(|c| c.body.clone())
        .collect::<Vec<_>>()
        .into_iter()
        .enumerate()
    {
        let Some(mut body) = body else { continue };
        if host.clients[other].vitals.dead {
            continue;
        }
        let Some(handle) = host.ents.handle(other as u32) else {
            continue;
        };
        let Value::Vector(at) = host.get_field(cx, handle, origin_field) else {
            continue;
        };
        body.origin = Vec3::from(at);
        bodies.push(body);
    }
    bodies
}

/// A turret's or a `func_static`'s turn in the walk: measured where it now
/// stands, damaged through `G_Damage`'s entity arm with the world as the
/// attacker, and no callback to wait for, so the walk goes straight on. The notifies wake
/// their waiters after the builtin returns, as retail's did
/// (`probe_victims`, combat doc 14.6).
fn blast_entity(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    let Some(victim) = host.blast_entities(cx).into_iter().find(|v| v.id == id) else {
        return;
    };
    let bodies = blast_bodies(host, cx);
    let world = host.world.clone();
    let models = host.blast_models(cx, id);
    let (fs, anims) = (host.fs.clone(), host.anims.clone());
    let mut bones = match (fs.as_deref(), anims.as_deref()) {
        (Some(fs), Some(anims)) => Some(crate::game::combat::BoneTraceCtx {
            fs,
            anims,
            rigs: &mut host.hit_rigs,
            arith: vcod_common::patch::Arith::for_protocol(host.defs.proto),
            now_ms: host.dobj_time_ms,
            posed: Some(&mut host.dobj_posed),
        }),
        _ => None,
    };
    let walk = host.blasts.last().expect("the walk this turn came from");
    let Some(damage) = walk.blast.entity_damage(
        &victim,
        world.as_deref().map(|w| &w.collision),
        &models,
        &bodies,
        bones.as_mut(),
    ) else {
        return;
    };
    let attacker = walk.attacker.unwrap_or_else(|| host.ents.world(cx));
    let hit = victim.hit(&walk.blast, attacker);
    for (event, args) in host.damage_nonclient(cx, id, damage, attacker, &hit) {
        let event = cx.intern_folded(event);
        cx.notify(Target::Entity(id), event, args);
    }
}

/// A client as a blast candidate, standing: the box and the eye height
/// `CanDamage` needs (combat doc, 14.3), which is all a script-side victim
/// has, its stance living on the sim rather than on the host. `link_origin`
/// is where its last link put it: a cmd's snapped origin, or a `setOrigin`'s.
fn standing_victim(
    slot: usize,
    origin: Vec3,
    link_origin: Vec3,
) -> crate::game::combat::BlastVictim {
    use vcod_common::pmove::{HALF_WIDTH, Stance};
    crate::game::combat::BlastVictim {
        slot,
        origin,
        link_origin,
        mins: Vec3::new(-HALF_WIDTH, -HALF_WIDTH, 0.0),
        maxs: Vec3::new(HALF_WIDTH, HALF_WIDTH, Stance::Stand.height()),
        eye: origin + Vec3::Z * Stance::Stand.view_height(),
    }
}

/// `setPlayerIgnoreRadiusDamage(bool)` (`functions[73]`, `.so` 0x5ef6c): one
/// flag on the level, which the `radiusDamage` builtin above is the only
/// reader of (combat doc, 14.2).
pub fn set_player_ignore_radius_damage(
    host: &mut GameHost,
    _cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let Some(v) = args.first() else {
        return Err(ErrorKind::BadType(
            "setPlayerIgnoreRadiusDamage takes a boolean",
        ));
    };
    host.ignore_radius_damage = v.as_bool()?;
    Ok(Value::Undefined)
}

/// `bulletTrace(start, end, hitCharacters, ignoreEnt)`, the corpus's own
/// arity (`bulletTrace(loc, (loc-(0,0,5000)), false, undefined)`,
/// `bullettrace(nGunPos, nPlayerPos, 1, eMG42)`). `hitCharacters` lets a
/// living body's bones stop the trace; `ignoreEnt` is passed.
///
/// The result is a `Value::Array`, not a struct: `LoadIndex`/`StoreIndex`
/// (`vcod_gsc::interp`) are what the corpus indexes a bullet trace result
/// with (`["position"]` 31 call sites, `["fraction"]` 13, `["entity"]` 8,
/// `["surfacetype"]` 3 in the extracted corpus), and array keys intern
/// exactly, not folded, matching how any other string index does.
///
/// The five keys and what each arm writes: docs/research/cod11-combat.md 2.7.
pub fn bullet_trace(
    host: &mut GameHost,
    cx: &mut Cx,
    _recv: Option<Target>,
    args: &[Value],
) -> Result<Value, ErrorKind> {
    let (
        Some(Value::Vector(from)),
        Some(Value::Vector(to)),
        Some(hit_characters),
        Some(ignore_ent),
    ) = (args.first(), args.get(1), args.get(2), args.get(3))
    else {
        return Err(ErrorKind::BadType(
            "bulletTrace takes a start, an end, hitCharacters and ignoreEnt",
        ));
    };
    let (from, to) = (*from, *to);
    let ignore = match ignore_ent {
        Value::Entity(id) => Some(*id),
        _ => None,
    };

    let arr = cx.new_array();
    let position = ArrayKey::Str(cx.intern_exact("position"));
    let fraction = ArrayKey::Str(cx.intern_exact("fraction"));
    let entity = ArrayKey::Str(cx.intern_exact("entity"));
    let surfacetype = ArrayKey::Str(cx.intern_exact("surfacetype"));
    let normal = ArrayKey::Str(cx.intern_exact("normal"));

    let start = Vec3::new(from[0], from[1], from[2]);
    let end = Vec3::new(to[0], to[1], to[2]);
    let (hit, point) = bullet_hit(host, cx, start, end, hit_characters.as_bool()?, ignore);
    cx.set_index(arr, fraction, Value::Float(hit.map_or(1.0, |h| h.0)));
    cx.set_index(arr, position, Value::Vector(point.to_array()));
    // A hit's `surfacetype` is `trap_SurfaceTypeToName`'s, on a
    // dedicated server the null renderer's `"default"` whatever the
    // surface (`cod_lnxded` 0x806dbc8; the probe_surfside capture).
    let ent = hit
        .and_then(|h| h.2)
        .map_or(Value::Undefined, Value::Entity);
    cx.set_index(arr, entity, ent);
    match hit {
        Some((_, n, _, _)) => {
            cx.set_index(arr, normal, Value::Vector(n.to_array()));
            let name = Value::String(cx.intern_exact("default"));
            cx.set_index(arr, surfacetype, name);
        }
        None => {
            let dir = (end - start).normalize_or_zero();
            cx.set_index(arr, normal, Value::Vector(dir.to_array()));
            let none = Value::String(cx.intern_exact("none"));
            cx.set_index(arr, surfacetype, none);
        }
    }
    Ok(Value::Array(arr))
}

/// What a `bulletTrace` segment meets first: fraction, normal, entity and
/// surface flags, `None` for a clear segment, and the point it ends at.
pub(crate) type BulletHit = (Option<(f32, Vec3, Option<EntId>, u32)>, Vec3);

/// `bulletTrace`'s trace without its result array: the world, the script
/// models and, with `hit_characters`, the bodies.
pub(crate) fn bullet_hit(
    host: &mut GameHost,
    cx: &mut Cx,
    start: Vec3,
    end: Vec3,
    hit_characters: bool,
    ignore: Option<EntId>,
) -> BulletHit {
    let world = bullet_world(host, start, end);
    bullet_entities(host, cx, (start, end), hit_characters, ignore, world)
}

/// Whether [`bullet_hit`]'s segment meets nothing. Without
/// `hit_characters`, a segment the world stops skips the entity pass,
/// which could only shorten it; the pass's model lookups still run, as
/// their loads and touches are the pass's ([`GameHost::touch_shot_models`]).
pub(crate) fn bullet_passed(
    host: &mut GameHost,
    cx: &mut Cx,
    start: Vec3,
    end: Vec3,
    hit_characters: bool,
    ignore: Option<EntId>,
) -> bool {
    let world = bullet_world(host, start, end);
    if world.0.is_some() && !hit_characters {
        let _p = crate::tick_profile::phase("bullet/models");
        host.touch_shot_models(cx);
        return false;
    }
    let (hit, _) = bullet_entities(host, cx, (start, end), hit_characters, ignore, world);
    hit.is_none()
}

/// [`bullet_hit`]'s world trace: what it meets and the point it ends at.
fn bullet_world(host: &mut GameHost, start: Vec3, end: Vec3) -> BulletHit {
    let _p = crate::tick_profile::phase("bullet/world");
    let t = host.world.as_ref().map(|w| {
        let t = w.collision.shot_trace(start, end);
        (t, w.collision.entity_num(&t))
    });
    // A brush entity's clip names its entity, a world copy's included.
    let hit = t.filter(|(t, _)| t.fraction < 1.0).map(|(t, n)| {
        let ent = (n < vcod_common::net::protocol::ENTITYNUM_WORLD)
            .then(|| host.ents.handle(n))
            .flatten();
        (t.fraction, t.normal, ent, t.surface_flags)
    });
    (hit, t.map_or(end, |(t, _)| t.endpos))
}

/// [`bullet_hit`]'s entity pass over the world trace's answer.
fn bullet_entities(
    host: &mut GameHost,
    cx: &mut Cx,
    (start, end): (Vec3, Vec3),
    hit_characters: bool,
    ignore: Option<EntId>,
    (mut hit, mut point): BulletHit,
) -> BulletHit {
    // The world trace's own end point, unless the entity pass lowers the
    // fraction (1.5b 0x8099b18; cod11-combat.md 2.7).
    let arith = vcod_common::patch::Arith::for_protocol(host.defs.proto);
    let mut _p = crate::tick_profile::phase("bullet/models");
    let limit = hit.map_or(1.0, |h| h.0);
    let mask = vcod_common::collision::MASK_SHOT;
    if let Some(e) = script_model_hit(host, cx, (start, end), mask, ignore, limit) {
        point = crate::game::combat::trace_point(start, end, e.0, arith);
        hit = Some(e);
    }
    // `hitCharacters` keeps `CONTENTS_BODY` in the mask (0x5abfd): a body
    // the segment scores a bone of stops it, with no surface (3.2).
    if hit_characters {
        _p = crate::tick_profile::phase("bullet/bodies");
        let limit = hit.map_or(1.0, |h| h.0);
        if let Some((slot, f)) = body_hit(host, start, end, ignore, limit) {
            let ent = host.ents.handle(slot as u32);
            hit = Some((f, (start - end).normalize_or_zero(), ent, 0));
            // The entity pass's own end point (3.1, "The arithmetic on 1.5
            // and UO").
            point = crate::game::combat::trace_point(start, end, f, arith);
        }
    }
    (hit, point)
}

/// The body a `bulletTrace` segment scores a bone of closer than `limit`,
/// passing `ignore` and a body seated in a vehicle it drives: slot and
/// fraction. A body counts while its link carries `CONTENTS_BODY`, the
/// trace's mask, not while it has health: a `suicide()` that stays
/// `playing` is a corpse from `player_die`'s relink and a body again once
/// its end frame links it (combat doc 5.1.2; `ClientSim::hit_body`).
fn body_hit(
    host: &mut GameHost,
    start: Vec3,
    end: Vec3,
    ignore: Option<EntId>,
    limit: f32,
) -> Option<(usize, f32)> {
    let bodies: Vec<crate::game::combat::HitBody> = host
        .clients
        .iter()
        .filter_map(|c| c.body.as_ref())
        // The relink a death makes lands at once, ahead of the mirror.
        .filter(|b| {
            host.area
                .last_link(b.slot as u32)
                .is_some_and(|l| l.contents & vcod_common::movetrace::CONTENTS_BODY as i32 != 0)
        })
        .filter(|b| ignore.is_none_or(|i| i.0 as usize != b.slot))
        .cloned()
        .collect();
    let (fs, anims) = (host.fs.clone(), host.anims.clone());
    let mut bones = match (fs.as_deref(), anims.as_deref()) {
        (Some(fs), Some(anims)) => Some(crate::game::combat::BoneTraceCtx {
            fs,
            anims,
            rigs: &mut host.hit_rigs,
            arith: vcod_common::patch::Arith::for_protocol(host.defs.proto),
            // A thread runs ahead of the frame's anim update and traces the
            // pose the DObjs were last advanced to: on 1.1d the first pass,
            // on 1.5 and UO their one (combat doc 3.6, cod11-turrets.md 13.7).
            now_ms: host.dobj_time_ms,
            posed: Some(&mut host.dobj_posed),
        }),
        _ => None,
    };
    crate::game::combat::trace_bodies(
        start,
        end,
        usize::MAX,
        &bodies,
        limit,
        &crate::game::combat::BULLET_PRIORITY,
        bones.as_mut(),
    )
    .map(|(slot, f, _)| (slot, f))
}

/// The nearest live `script_model` or UO vehicle a segment crosses under
/// `mask` closer than `best`: fraction, world normal, entity. A vehicle
/// the ignored entity drives is passed, as the trace's pass rule has it.
pub(crate) fn script_model_hit(
    host: &mut GameHost,
    cx: &mut Cx,
    (start, end): (Vec3, Vec3),
    mask: u32,
    ignore: Option<EntId>,
    best: f32,
) -> Option<(f32, Vec3, Option<EntId>, u32)> {
    let mut hit = None;
    let mut best = best;
    for m in host.shot_models(cx) {
        if Some(m.id) == ignore || ignore.is_some_and(|i| m.owner == Some(i.0)) {
            continue;
        }
        if let Some((f, n, flags)) = m.clip(start, end, mask, best) {
            best = f;
            hit = Some((f, n, Some(m.id), flags));
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::combat::Hit;
    use crate::game::host::{ClientEvent, Vitals};
    use crate::game::script::ScriptRuntime;
    use crate::game::testing::fixture;
    use crate::world::World;
    use std::rc::Rc;

    const CALLBACKS: &str = r#"
        main() {}
        CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
            self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
            self.seen = self.sessionstate;
            self.left = self.health;
        }
        CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {
            self.sessionstate = "dead";
            self.mod = sMeansOfDeath;
            self.killer = eAttacker getEntityNumber();
            wait 2;
            self.sessionstate = "buried";
        }
    "#;

    fn hit(damage: i32) -> Hit {
        Hit {
            victim: 0,
            attacker: Some(crate::game::combat::Attacker::Client(1)),
            inflictor: None,
            damage,
            dflags: 0,
            mod_: "MOD_RIFLE_BULLET",
            weapon: "m1carbine_mp".into(),
            point: [0.0; 3],
            dir: [1.0, 0.0, 0.0],
            hitloc: "torso_upper",
        }
    }

    fn two_clients() -> ScriptRuntime {
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, CALLBACKS);
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "victim".into(),
        });
        rt.push_client_event(ClientEvent::Connect {
            slot: 1,
            name: "killer".into(),
        });
        rt.run_frame(0);
        rt
    }

    /// The stock gametypes' own shape for a death with no player behind it:
    /// `sd.gsc:782` calls `attacker getEntityNumber()` ahead of any test,
    /// and `dm.gsc:492` calls `isPlayer(attacker)` unguarded.
    const WORLD_BLAST: &str = r#"
        main() {}
        CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
            self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
        }
        CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {
            level.playercam = eAttacker getEntityNumber();
            level.was_player = isPlayer(eAttacker);
            level.finished = 1;
        }
        mine() { radiusDamage((0,0,0), 300, 2000, 50); }
    "#;

    /// A blast a script sets off names the world as the attacker, and the
    /// world is an *entity*: retail hands `g_entities[ENTITYNUM_WORLD]` over,
    /// so `getEntityNumber` answers 1022, `isPlayer(attacker)` answers false
    /// and the death runs on. Passing `undefined` instead aborted `sd.gsc`'s
    /// killed callback at line 782 on every bomb kill.
    #[test]
    fn a_world_blast_names_the_world_entity_as_the_attacker() {
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, WORLD_BLAST);
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "victim".into(),
        });
        rt.run_frame(0);
        rt.host.clients[0].vitals = Vitals {
            health: 100,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        rt.place_client(0, [0.0, 0.0, 0.0]);
        let victim = rt.client_entity(0).expect("the client has an entity");
        rt.start_thread_for_test(victim, "mine");
        rt.run_frame(0);

        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.level_field("playercam"), Value::Int(1022));
        assert_eq!(rt.level_field("was_player"), Value::Int(0));
        assert_eq!(
            rt.level_field("finished"),
            Value::Int(1),
            "the callback has to run past the isPlayer call, not abort on it"
        );
        assert!(rt.client_vitals(0).dead, "2000 damage at zero range kills");
    }

    /// `player_die`'s drop goes through UO's `fire_grenade`, which reads the
    /// explosion type and `takeDamage` off the weapon (coduo-diff.md 21.1).
    #[test]
    fn a_uo_death_drops_the_grenade_its_weapon_file_describes() {
        use crate::weapons::WeaponTable;
        use vcod_common::weapon::WeaponDef;
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        for (kind, take_damage, blasts, shootable, scale) in [
            ("grenade", "0", 1, false, 0),
            ("smoke", "0", 0, false, 1),
            ("rocket", "1", 1, true, 2),
        ] {
            let mut rt = ScriptRuntime::for_test_as(
                &crate::game::profile::COD1_UO,
                CALLBACK_SETUP,
                "main() {} die() { self suicide(); } \
                 CodeCallback_PlayerKilled(i, a, damage, mod, weapon, dir, hitloc) {}",
            );
            let keys = [("projExplosionType", kind), ("takeDamage", take_damage)];
            let map = keys.map(|(k, v)| (k.to_string(), v.to_string()));
            let def = WeaponDef::from_map(&map.into_iter().collect());
            rt.host.weapons = Rc::new(WeaponTable::from_defs(vec![None, Some(def)]));
            rt.host.missiles.uo = true;
            let victim = rt.spawn_client_for_test(0, [0.0; 3]);
            rt.host.clients[0].weapons.current = 1;
            rt.host.clients[0].grenade_ms = 4000;
            rt.start_thread_for_test(victim, "die");
            assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());

            let ms = &mut rt.host.missiles;
            assert_eq!(!ms.shot_targets().is_empty(), shootable, "{kind}");
            let (n, _) = ms.entities(p).next().expect("a dropped grenade");
            let gone_off: usize = (50..=4000)
                .step_by(50)
                .map(|t| ms.run(None, &[], &[], None, t).exploded.len())
                .sum();
            assert_eq!(gone_off, blasts, "{kind}: blasts");
            let (_, e) = ms.entities(p).find(|(m, _)| *m == n).unwrap();
            assert_eq!(e.field_i32(p, "_union.scale"), scale, "{kind}: type");
            assert_eq!(rt.host.area.last_link(n).is_some(), shootable, "{kind}");
        }
    }

    const DEAD_YAW: &str = r#"
        main() {}
        CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
            self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
        }
        CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
        own_frag() { self finishPlayerDamage(self, self, 500, 0, "MOD_GRENADE_SPLASH", "none", self.origin, (0, 0, 1), "none"); }
        own_touch() { self finishPlayerDamage(undefined, self, 500, 0, "MOD_GRENADE_SPLASH", "none", self.origin, (0, 0, 1), "none"); }
        world_blast() { radiusDamage(self.origin, 300, 2000, 50); }
        by_him() { self finishPlayerDamage(level.him, level.him, 500, 0, "MOD_RIFLE_BULLET", "none", self.origin, (1, 0, 0), "none"); }
    "#;

    /// `player_die`'s three arms for `stats[1]` (combat doc 5.1 item 11):
    /// toward the attacker unless he is the victim, then toward the
    /// inflictor `finishPlayerDamage` handed over (the attacker again for
    /// an entity inflictor, the world otherwise), then the victim's own
    /// `angles` yaw. The world stands at the origin.
    #[test]
    fn a_death_faces_what_player_die_reads() {
        let yaw_after = |thread: &str| {
            let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, DEAD_YAW);
            for (slot, name) in [(0, "victim"), (1, "killer")] {
                rt.push_client_event(ClientEvent::Connect {
                    slot,
                    name: name.into(),
                });
            }
            rt.run_frame(0);
            rt.host.clients[0].vitals = Vitals {
                health: 100,
                max_health: 100,
                dead: false,
                takedamage: true,
            };
            rt.place_client(0, [100.0, 100.0, 0.0]);
            rt.place_client(1, [100.0, 300.0, 0.0]);
            rt.set_client_yaw(0, 37.9);
            let victim = rt.client_entity(0).unwrap();
            let him = Value::Entity(rt.client_entity(1).unwrap());
            rt.set_level_field_for_test("him", him);
            rt.start_thread_for_test(victim, thread);
            rt.run_frame(0);
            assert!(rt.aborts().is_empty(), "{thread}: {:?}", rt.aborts());
            rt.host
                .client_sim_ops
                .iter()
                .find_map(|(slot, op)| match op {
                    SimOp::Damaged {
                        dead_yaw,
                        fatal: true,
                        ..
                    } if *slot == 0 => Some(*dead_yaw),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{thread}: no death"))
        };
        assert_eq!(yaw_after("by_him"), 90, "the attacker due north");
        assert_eq!(yaw_after("own_frag"), 37, "his own yaw, truncated");
        // (-100, -100) from the victim to the world's origin.
        assert_eq!(yaw_after("own_touch"), 225);
        assert_eq!(yaw_after("world_blast"), 225);
    }

    const WEAPON_CALLBACKS: &str = r#"
        main() {}
        CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
            self.hurtby = sWeapon;
            self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
        }
        CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {
            self.killedby = sWeapon;
        }
    "#;

    /// `player_die`'s replacement (turrets doc 11, 12.6): a kill by a
    /// mounted gunner names the gun's weapon to the killed callback, while
    /// the damage callback still sees the gunner's own.
    #[test]
    fn a_gunners_kill_is_credited_to_the_gun() {
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, WEAPON_CALLBACKS);
        for (slot, name) in [(0, "victim"), (1, "gunner")] {
            rt.push_client_event(ClientEvent::Connect {
                slot,
                name: name.into(),
            });
        }
        rt.run_frame(0);
        let def = crate::game::turret::TurretDef::parse(
            "WEAPONFILE\\weaponClass\\turret\\damage\\60\\fireTime\\0.05",
        )
        .unwrap();
        let mut rec = crate::game::turret::TurretRecord::new(
            "mg42_bipod_stand_mp",
            def,
            Default::default(),
            0.0,
        );
        rec.owner = Some(1);
        rec.busy = 1;
        rt.host.turrets.insert(vcod_gsc::EntId(298, 0), rec);
        for health in [100, 10] {
            rt.host.clients[0].vitals = Vitals {
                health,
                max_health: 100,
                dead: false,
                takedamage: true,
            };
            rt.deliver_hits(vec![hit(53)]);
        }
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(
            rt.client_field(0, "hurtby").as_deref(),
            Some("m1carbine_mp")
        );
        assert_eq!(
            rt.client_field(0, "killedby").as_deref(),
            Some("mg42_bipod_stand_mp")
        );
    }

    /// A killing `finishPlayerDamage` starts `CodeCallback_PlayerKilled`
    /// before it returns, so a script reading `self.sessionstate` on the
    /// next line sees what the callback wrote. Whole path through the VM:
    /// the test script defines the two callbacks, the host delivers one hit.
    #[test]
    fn a_fatal_finishplayerdamage_runs_the_killed_callback_first() {
        let mut rt = two_clients();
        rt.host.clients[0].vitals = Vitals {
            health: 10,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        rt.deliver_hits(vec![hit(45)]);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.client_field(0, "seen").as_deref(), Some("dead"));
        assert_eq!(
            rt.client_field(0, "mod").as_deref(),
            Some("MOD_RIFLE_BULLET")
        );
        assert_eq!(rt.client_field(0, "killer").as_deref(), Some("1"));
        assert_eq!(rt.client_field(0, "left").as_deref(), Some("0"));
        assert_eq!(rt.client_vitals(0).health, 0);
        assert!(rt.client_vitals(0).dead);
        let ops = rt.take_sim_ops();
        assert_eq!(ops.len(), 1);
        assert!(matches!(
            ops[0],
            (
                0,
                SimOp::Damaged {
                    fatal: true,
                    damage: 45,
                    attacker: Some(1),
                    knockback: true,
                    ..
                }
            )
        ));
        // Drained: nothing is applied twice.
        assert!(rt.take_sim_ops().is_empty());
    }

    /// A surviving hit takes the health off, queues its op and starts no
    /// killed callback. A hit on a player already dead, before its end frame
    /// clears `takedamage`, takes health below zero and kills no second
    /// time (combat doc, 14.5); after it, nothing reaches the player.
    #[test]
    fn a_surviving_hit_takes_health_and_a_dead_player_only_until_its_end_frame() {
        let mut rt = two_clients();
        rt.host.clients[0].vitals = Vitals {
            health: 100,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        rt.deliver_hits(vec![hit(67)]);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.client_vitals(0).health, 33);
        assert!(!rt.client_vitals(0).dead);
        assert_eq!(rt.client_field(0, "left").as_deref(), Some("33"));
        assert_eq!(
            rt.client_field(0, "mod").as_deref(),
            Some("Undefined"),
            "no killed callback ran"
        );
        let ops = rt.take_sim_ops();
        assert!(matches!(ops[0].1, SimOp::Damaged { fatal: false, .. }));

        rt.deliver_hits(vec![hit(67)]);
        assert!(rt.client_vitals(0).dead);
        assert_eq!(rt.client_vitals(0).health, 0);
        rt.deliver_hits(vec![hit(67)]);
        assert_eq!(rt.client_vitals(0).health, -67);
        let ops = rt.take_sim_ops();
        assert!(matches!(
            ops[..],
            [
                (_, SimOp::Damaged { fatal: true, .. }),
                (_, SimOp::Damaged { fatal: false, .. })
            ]
        ));
        rt.deliver_hits(vec![hit(2000)]);
        assert_eq!(rt.client_vitals(0).health, -999, "clamped");
        rt.take_sim_ops();
        // The dead arm of its end frame.
        rt.set_client_takedamage(0, false);
        rt.deliver_hits(vec![hit(67)]);
        assert!(rt.take_sim_ops().is_empty(), "nothing reached it");
        assert_eq!(rt.client_vitals(0).health, -999);
    }

    /// Every `radiusDamage` is a noise the bots hear, whoever it hurt.
    #[test]
    fn radiusdamage_is_heard() {
        const SCRIPT: &str = r#"
            main() {
                wait 1;
                radiusDamage((10, 20, 30), 300, 2000, 50);
                radiusDamage((40, 50, 60), 300, 2000, 50);
            }
            CodeCallback_PlayerConnect() {}
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.run_frame(1100);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(
            rt.take_blast_noises(),
            [([10.0, 20.0, 30.0], None), ([40.0, 50.0, 60.0], None)]
        );
        assert!(rt.take_blast_noises().is_empty(), "heard twice");
    }

    /// A UO `radiusDamage` naming a client its attacker is that client's
    /// noise, which he does not hear (a tank's death blast is its
    /// killer's); one naming another entity is nobody's.
    #[test]
    fn a_uo_radiusdamage_is_its_attacking_clients_noise() {
        const SCRIPT: &str = r#"
            main() {
                wait 1;
                players = getentarray("noclass", "classname");
                radiusDamage((10, 20, 30), 300, 2000, 50, players[0]);
                radiusDamage((40, 50, 60), 300, 2000, 50, spawn("script_origin", (6000, 0, 0)));
            }
            CodeCallback_PlayerConnect() {}
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.host.set_profile(&crate::game::profile::COD1_UO);
        rt.spawn_client_for_test(3, [5000.0, 0.0, 0.0]);
        rt.run_frame(1100);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(
            rt.take_blast_noises(),
            [([10.0, 20.0, 30.0], Some(3)), ([40.0, 50.0, 60.0], None)]
        );
    }

    /// `radiusDamage` runs `CodeCallback_PlayerDamage` on every live client
    /// inside the radius, inline, before the calling thread's next line:
    /// the near client takes the falloff's damage and dies of it, the one
    /// 1000 units out takes nothing, and the flags the script is handed
    /// carry `DFLAG_RADIUS`. The attacker is the world entity.
    ///
    /// The second blast is the dead check: a second later the dead client's
    /// end frame has cleared `takedamage`, so its callback ran once.
    #[test]
    fn radiusdamage_damages_every_live_client_inside_the_radius() {
        const SCRIPT: &str = r#"
            main() {
                wait 1;
                radiusDamage((0, 0, 0), 300, 2000, 50);
                wait 1;
                radiusDamage((0, 0, 0), 300, 2000, 50);
            }
            CodeCallback_PlayerConnect() {}
            CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
                if (!isdefined(self.hits))
                    self.hits = 0;
                self.hits = self.hits + 1;
                self.took = iDamage;
                self.flags = iDFlags;
                self.mod = sMeansOfDeath;
                self.killer = isdefined(eAttacker);
                self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
            }
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "victim".into(),
        });
        rt.push_client_event(ClientEvent::Connect {
            slot: 1,
            name: "killer".into(),
        });
        rt.run_frame(50);
        for slot in [0, 1] {
            rt.host.clients[slot].vitals = Vitals {
                health: 100,
                max_health: 100,
                dead: false,
                takedamage: true,
            };
        }
        rt.place_client(0, [100.0, 0.0, 0.0]);
        rt.place_client(1, [1000.0, 0.0, 0.0]);
        rt.run_frame(1100);
        // The dead arm of the victim's end frame.
        rt.set_client_takedamage(0, false);
        rt.run_frame(2200);

        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        // 2000 - (2000 - 50) * 100/300, the linear falloff.
        assert_eq!(rt.client_field(0, "took").as_deref(), Some("1350"));
        assert_eq!(rt.client_field(0, "flags").as_deref(), Some("1"));
        assert_eq!(rt.client_field(0, "mod").as_deref(), Some("MOD_EXPLOSIVE"));
        assert_eq!(
            rt.client_field(0, "killer").as_deref(),
            Some("1"),
            "the world set this blast off, and the world is an entity"
        );
        assert_eq!(rt.client_field(0, "hits").as_deref(), Some("1"));
        assert_eq!(rt.client_vitals(0).health, 0);
        assert!(rt.client_vitals(0).dead);

        assert_eq!(
            rt.client_field(1, "took").as_deref(),
            Some("Undefined"),
            "1000 units out, past the radius"
        );
        assert_eq!(rt.client_vitals(1).health, 100);
        assert!(!rt.client_vitals(1).dead);
    }

    /// A live player standing between a scripted blast and another player
    /// shields it (combat doc, 14.4): its body is where script last put it,
    /// so a blocker `setOrigin`ed onto the line in the same frame as the
    /// blast stops every probe, and the victim behind it, inside the radius
    /// but past the second chance's reach, takes nothing. Moved off the line
    /// on the next frame, it lets the full falloff through. With no paks the
    /// body is its link box.
    #[test]
    fn a_body_in_the_line_shields_a_scripted_blast() {
        const SCRIPT: &str = r#"
            main() {
                wait 1;
                // Never spawned, so still G_InitGentity's "noclass".
                players = getentarray("noclass", "classname");
                for (i = 0; i < players.size; i++)
                {
                    if (players[i] getEntityNumber() == 1)
                        players[i] setorigin((50, 0, 0));
                }
                radiusDamage((0, 0, 8), 300, 20, 20);
                wait 1;
                for (i = 0; i < players.size; i++)
                {
                    if (players[i] getEntityNumber() == 1)
                        players[i] setorigin((50, 200, 0));
                }
                radiusDamage((0, 0, 8), 300, 20, 20);
            }
            CodeCallback_PlayerConnect() {}
            CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
                if (!isdefined(self.hits))
                    self.hits = 0;
                self.hits = self.hits + 1;
                self.took = iDamage;
            }
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.host.world = Some(Rc::new(World {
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
        for (slot, name) in [(0, "victim"), (1, "blocker")] {
            rt.push_client_event(ClientEvent::Connect {
                slot,
                name: name.into(),
            });
        }
        rt.run_frame(50);
        let feet = [[100.0, 0.0, 0.0], [300.0, 300.0, 0.0]];
        for slot in [0, 1] {
            rt.host.clients[slot].vitals = Vitals {
                health: 100,
                max_health: 100,
                dead: false,
                takedamage: true,
            };
            rt.place_client(slot, feet[slot]);
            rt.set_client_body(
                slot,
                Some(crate::game::combat::HitBody {
                    slot,
                    origin: Vec3::from(feet[slot]),
                    mins: crate::game::trigger::PLAYER_MINS.into(),
                    maxs: crate::game::trigger::PLAYER_MAXS.into(),
                    pose: Default::default(),
                }),
            );
        }
        rt.run_frame(1100);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(
            rt.client_field(0, "took").as_deref(),
            Some("Undefined"),
            "the blocker's body stopped every probe"
        );
        assert_eq!(rt.client_field(1, "took").as_deref(), Some("20"));
        rt.run_frame(2200);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.client_field(0, "took").as_deref(), Some("20"));
        assert_eq!(rt.client_field(0, "hits").as_deref(), Some("1"));
    }

    /// `probe_blastloop`'s rows on retail (combat doc, 14.5, 14.7). Both
    /// stand across one split and link in slot order, so the walk takes
    /// slot 1 first. A 100-health player in front of a 1000-health one, a
    /// lethal flat 200: with the front one walked first it dies before the
    /// back one is measured and its corpse shields nothing, so the back one
    /// takes 200; with the back one walked first the live front body stops
    /// every probe and it takes nothing. The death relinks the dead one to
    /// the head of the list, so a second blast in the same frame takes it
    /// first, and still reaches it, its health going below zero; after its
    /// end frame nothing does.
    #[test]
    fn a_blast_walks_its_victims_one_callback_at_a_time() {
        const SCRIPT: &str = r#"
            main() {
                level.log = "";
                wait 1;
                radiusDamage((0, 0, 8), 300, 200, 200);
                level.log = level.log + "|";
                radiusDamage((0, 0, 8), 300, 20, 20);
                wait 1;
                radiusDamage((0, 0, 8), 300, 20, 20);
            }
            CodeCallback_PlayerConnect() {}
            CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
                level.log = level.log + " " + self getEntityNumber() + ":" + iDamage;
                self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
            }
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
        "#;
        // `front` is the slot standing 50 units out, the other stands at 100.
        for front in [0, 1] {
            let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
            rt.host.world = Some(Rc::new(World {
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
            for (slot, name) in [(0, "a"), (1, "b")] {
                rt.push_client_event(ClientEvent::Connect {
                    slot,
                    name: name.into(),
                });
            }
            rt.run_frame(50);
            for slot in [0, 1] {
                let x = if slot == front { 50.0 } else { 100.0 };
                let health = if slot == front { 100 } else { 1000 };
                rt.host.clients[slot].vitals = Vitals {
                    health,
                    max_health: 100,
                    dead: false,
                    takedamage: true,
                };
                rt.place_client(slot, [x, 0.0, 0.0]);
                rt.set_client_body(
                    slot,
                    Some(crate::game::combat::HitBody {
                        slot,
                        origin: Vec3::new(x, 0.0, 0.0),
                        mins: crate::game::trigger::PLAYER_MINS.into(),
                        maxs: crate::game::trigger::PLAYER_MAXS.into(),
                        pose: Default::default(),
                    }),
                );
            }
            rt.run_frame(1100);
            assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
            let back = 1 - front;
            assert_eq!(rt.client_vitals(front).health, -20);
            assert!(rt.client_vitals(front).dead);
            // The dead arm of its end frame.
            rt.set_client_takedamage(front, false);
            rt.run_frame(2200);
            let want = if front == 0 {
                " 0:200| 0:20 1:20 1:20"
            } else {
                " 1:200 0:200| 1:20 0:20 0:20"
            };
            assert_eq!(rt.level_field_str("log"), want, "front {front}");
            let back_left = if front == 0 { 1000 - 40 } else { 1000 - 240 };
            assert_eq!(rt.client_vitals(back).health, back_left);
        }
    }

    /// `probe_blastmove` on retail (combat doc 14.5): what the first
    /// victim's callback does reaches the rest of the same walk. A victim it
    /// sets down out of range is passed by; one it pulls into range from
    /// outside the blast's box was never listed; `setPlayerIgnoreRadiusDamage`
    /// set inside it spares nobody the walk already started on, and the next
    /// blast reaches nobody; a nested blast runs its whole walk inside the
    /// callback.
    #[test]
    fn a_callback_reaches_the_rest_of_its_walk() {
        const SCRIPT: &str = r#"
            main() {
                level.log = "";
                wait 1;
                players = getentarray("noclass", "classname");
                for (i = 0; i < players.size; i++)
                    level.p[players[i] getEntityNumber()] = players[i];
                level.mode = "park";
                level.first = 0;
                radiusDamage((0, 0, 8), 300, 20, 20);
                level.log = level.log + "|";
                wait 0.5;
                level.p[0] setorigin((50, 0, 0));
                level.p[1] setorigin((2000, 0, 0));
                wait 0.5;
                level.mode = "pull";
                level.first = 0;
                radiusDamage((0, 0, 8), 300, 20, 20);
                level.log = level.log + "|";
                wait 0.5;
                level.p[1] setorigin((100, 0, 0));
                wait 0.5;
                level.mode = "ignore";
                level.first = 0;
                radiusDamage((0, 0, 8), 300, 20, 20);
                level.log = level.log + "|";
                radiusDamage((0, 0, 8), 300, 20, 20);
                level.log = level.log + "|";
                setPlayerIgnoreRadiusDamage(false);
                level.mode = "nested";
                level.first = 0;
                radiusDamage((0, 0, 8), 300, 20, 20);
            }
            CodeCallback_PlayerConnect() {}
            CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
                level.log = level.log + " " + self getEntityNumber() + ":" + iDamage;
                if (level.first)
                    return;
                level.first = 1;
                other = level.p[1 - self getEntityNumber()];
                if (level.mode == "park")
                    other setorigin((2000, 0, 0));
                else if (level.mode == "pull")
                    other setorigin((100, 0, 0));
                else if (level.mode == "ignore")
                    setPlayerIgnoreRadiusDamage(true);
                else if (level.mode == "nested")
                    radiusDamage(other.origin + (0, 0, 30), 40, 5, 5);
                level.log = level.log + " done";
            }
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.host.world = Some(Rc::new(World {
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
        for (slot, name) in [(0, "a"), (1, "b")] {
            rt.push_client_event(ClientEvent::Connect {
                slot,
                name: name.into(),
            });
        }
        rt.run_frame(50);
        for (slot, x) in [(0, 50.0), (1, 100.0)] {
            rt.host.clients[slot].vitals = Vitals {
                health: 1000,
                max_health: 100,
                dead: false,
                takedamage: true,
            };
            rt.place_client(slot, [x, 0.0, 0.0]);
        }
        for t in (100..=3050).step_by(50) {
            rt.run_frame(t);
        }
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        let log = rt.level_field_str("log");
        let rows: Vec<&str> = log.split('|').map(str::trim).collect();
        let first = rows[0].split(':').next().unwrap();
        assert_eq!(rows[0], format!("{first}:20 done"), "park: {log}");
        assert_eq!(rows[1], "0:20 done", "pull: {log}");
        let ignore: Vec<&str> = rows[2].split(' ').collect();
        assert_eq!(ignore.len(), 3, "ignore: both hit, {log}");
        assert_eq!(rows[3], "", "the flag set in the walk holds: {log}");
        let nested: Vec<&str> = rows[4].split(' ').collect();
        assert_eq!(nested.len(), 4, "nested: {log}");
        assert!(
            nested[1].ends_with(":5"),
            "the nested walk runs first: {log}"
        );
        assert_eq!(nested[2], "done", "{log}");
    }

    /// `probe_blastorder` on retail (combat doc 14.7): four players set down
    /// round mp_carentan's second split by `setOrigin`, then moved one at a
    /// time, a flat blast after each. The walk is the area tree's, each
    /// `setOrigin` putting its player at the head of the node it lands in.
    #[test]
    fn radiusdamage_walks_its_victims_in_the_area_trees_order() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let bytes = fs.read("maps/mp/mp_carentan.bsp").unwrap();
        let bsp = vcod_common::bsp::parse(&bytes).unwrap();
        const SCRIPT: &str = r#"
            main() {
                level.log = "";
                wait 1;
                // Never spawned, so still G_InitGentity's "noclass".
                players = getentarray("noclass", "classname");
                for (i = 0; i < players.size; i++)
                    level.p[players[i] getEntityNumber()] = players[i];
                level.p[0] setorigin((-290, 2430, -32));
                level.p[1] setorigin((-260, 2480, -32));
                level.p[2] setorigin((-230, 2380, -32));
                level.p[3] setorigin((-230, 2540, -32));
                blast();
                level.p[0] setorigin((-290, 2440, -32));
                blast();
                level.p[2] setorigin((-200, 2430, -32));
                blast();
                level.p[1] setorigin((-290, 2380, -32));
                blast();
            }
            blast() {
                level.log = level.log + "|";
                radiusDamage((-176.8, 2473.1, 7), 500, 20, 20);
            }
            CodeCallback_PlayerConnect() {}
            CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
                level.log = level.log + self getEntityNumber();
            }
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.host.area = crate::area::AreaTree::for_map(&bsp, &fs);
        rt.host.world = Some(Rc::new(World {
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
        for slot in 0..4 {
            rt.push_client_event(ClientEvent::Connect {
                slot,
                name: format!("p{slot}"),
            });
        }
        rt.run_frame(50);
        // In play at the far end of the map, as sd's spawns left them.
        for slot in 0..4 {
            rt.host.clients[slot].vitals = Vitals {
                health: 1000,
                max_health: 100,
                dead: false,
                takedamage: true,
            };
            rt.place_client(slot, [2000.0 + 100.0 * slot as f32, -1000.0, 0.0]);
        }
        rt.run_frame(1100);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.level_field_str("log"), "|1032|0132|2013|2031");
    }

    /// `probe_victims`' `fpd` rows (combat doc, 4.4): an entity inflictor
    /// reaches the killed callback as the attacker argument, and none at
    /// all as the world.
    #[test]
    fn a_kill_names_the_attacker_as_its_inflictor() {
        const SCRIPT: &str = r#"
            main() {
                level.log = "";
                wait 0.1;
                nade = spawn("script_origin", (0, 0, 0));
                // Never spawned, so still G_InitGentity's "noclass".
                p = getentarray("noclass", "classname");
                p[0] finishPlayerDamage(nade, p[1], 500, 0, "MOD_GRENADE_SPLASH", "none", (0, 0, 0), (0, 0, 1), "none");
                p[1] finishPlayerDamage(undefined, p[0], 500, 0, "MOD_RIFLE_BULLET", "none", (0, 0, 0), (0, 0, 1), "none");
            }
            CodeCallback_PlayerConnect() {}
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {
                level.log = level.log + " " + eInflictor getEntityNumber() + ":" + eAttacker getEntityNumber();
            }
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        for (slot, name) in [(0, "a"), (1, "b")] {
            rt.push_client_event(ClientEvent::Connect {
                slot,
                name: name.into(),
            });
        }
        rt.run_frame(50);
        for slot in [0, 1] {
            rt.host.clients[slot].vitals = Vitals {
                health: 100,
                max_health: 100,
                dead: false,
                takedamage: true,
            };
        }
        rt.run_frame(150);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.level_field_str("log"), " 1:1 1022:0");
    }

    /// `probe_victims`' turret rows (combat doc, 14.6): three flat 60s take
    /// a turret from 100 to 40, -20 and -80, each raising `"damage"` with
    /// the world as the attacker, and every one at or below 0 `"death"` as
    /// well. Neither waiter runs before the builtin's caller goes on, and
    /// `"death"`'s, queued last, runs first.
    #[test]
    fn a_blast_damages_a_turret_and_notifies_it() {
        const SCRIPT: &str = r#"
            main() {
                level.log = "";
                wait 0.1;
                t = getentarray("misc_mg42", "classname")[0];
                t thread watch();
                t thread watchDeath();
                for (i = 0; i < 3; i++) {
                    radiusDamage(t.origin + (0, 70, 32), 300, 60, 60);
                    level.log = level.log + " h" + t.health;
                    wait 0.05;
                }
            }
            watch() {
                for (;;) {
                    self waittill("damage", amount, attacker);
                    level.log = level.log + " d" + amount + ":" + attacker getEntityNumber();
                }
            }
            watchDeath() {
                for (;;) {
                    self waittill("death", attacker);
                    level.log = level.log + " x" + attacker getEntityNumber();
                }
            }
            CodeCallback_PlayerConnect() {}
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.host.world = Some(Rc::new(World {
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
        rt.place_turret([0.0, 0.0, 8.0]);
        for t in [50, 100, 150, 200, 250] {
            rt.run_frame(t);
        }
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(
            rt.level_field_str("log"),
            " h40 d60:1022 h-20 x1022 d60:1022 h-80 x1022 d60:1022"
        );
    }

    /// `setPlayerIgnoreRadiusDamage` (combat doc, 14.2) is a level flag the
    /// `radiusDamage` builtin alone reads: with it set the same blast that
    /// killed the near client above damages nobody, and clearing it lets the
    /// next one through.
    #[test]
    fn an_ignoring_level_takes_no_client_damage() {
        const SCRIPT: &str = r#"
            main() {
                wait 1;
                setPlayerIgnoreRadiusDamage(true);
                radiusDamage((0, 0, 0), 300, 2000, 50);
                wait 1;
                setPlayerIgnoreRadiusDamage(false);
                radiusDamage((0, 0, 0), 300, 2000, 50);
            }
            CodeCallback_PlayerConnect() {}
            CodeCallback_PlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc) {
                self.took = iDamage;
                self finishPlayerDamage(eInflictor, eAttacker, iDamage, iDFlags, sMeansOfDeath, sWeapon, vPoint, vDir, sHitLoc);
            }
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {}
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "victim".into(),
        });
        rt.run_frame(50);
        rt.host.clients[0].vitals = Vitals {
            health: 100,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        rt.place_client(0, [100.0, 0.0, 0.0]);

        rt.run_frame(1100);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(
            rt.client_field(0, "took").as_deref(),
            Some("Undefined"),
            "the flag skipped every candidate with a client"
        );
        assert_eq!(rt.client_vitals(0).health, 100);

        rt.run_frame(2200);
        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.client_field(0, "took").as_deref(), Some("1350"));
    }

    /// `bulletTrace` runs a real trace against the collision world when the
    /// server has one, and reports a clean miss when it does not: there is
    /// no map in a unit test, so `fraction` is 1 and `position` is the end
    /// point. The result is indexed as an array, matching how the corpus
    /// reads it back.
    #[test]
    fn bullettrace_with_no_world_reports_a_clean_miss() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let from = Value::Vector([0.0, 0.0, 0.0]);
            let to = Value::Vector([100.0, 0.0, 0.0]);
            let args = [from, to, Value::Int(0), Value::Undefined];
            let Value::Array(arr) = bullet_trace(&mut host, cx, None, &args).unwrap() else {
                panic!()
            };
            let f = ArrayKey::Str(cx.intern_exact("fraction"));
            assert_eq!(cx.get_index(arr, f), Value::Float(1.0));
            let p = ArrayKey::Str(cx.intern_exact("position"));
            assert_eq!(cx.get_index(arr, p), Value::Vector([100.0, 0.0, 0.0]));
        });
    }

    /// `["normal"]` on a miss is the segment's own direction, normalised,
    /// and `["surfacetype"]` is `"none"` (0x5ad50..0x5adb3).
    #[test]
    fn bullettrace_miss_carries_the_segment_direction_as_its_normal() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let from = Value::Vector([0.0, 0.0, 0.0]);
            let to = Value::Vector([0.0, 0.0, -18.0]);
            let args = [from, to, Value::Int(0), Value::Undefined];
            let Value::Array(arr) = bullet_trace(&mut host, cx, None, &args).unwrap() else {
                panic!()
            };
            let n = ArrayKey::Str(cx.intern_exact("normal"));
            assert_eq!(cx.get_index(arr, n), Value::Vector([0.0, 0.0, -1.0]));
            let st = ArrayKey::Str(cx.intern_exact("surfacetype"));
            let Value::String(name) = cx.get_index(arr, st) else {
                panic!("surfacetype is a string on a miss")
            };
            assert_eq!(cx.resolve(name), "none");
        });
    }

    /// With a real collision world, a trace straight down through the test
    /// floor (`vcod_common::collision::test_world`, top at z=0) stops short
    /// of the end point: `fraction < 1`, `["normal"]` is the floor's and
    /// `["surfacetype"]` the dedicated server's `"default"`.
    #[test]
    fn bullettrace_with_a_world_hits_real_geometry() {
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
            let from = Value::Vector([0.0, 0.0, 100.0]);
            let to = Value::Vector([0.0, 0.0, -100.0]);
            let args = [from, to, Value::Int(0), Value::Undefined];
            let Value::Array(arr) = bullet_trace(&mut host, cx, None, &args).unwrap() else {
                panic!()
            };
            let f = ArrayKey::Str(cx.intern_exact("fraction"));
            let Value::Float(fraction) = cx.get_index(arr, f) else {
                panic!()
            };
            assert!(fraction < 1.0, "expected a hit, got fraction {fraction}");
            let n = ArrayKey::Str(cx.intern_exact("normal"));
            assert_eq!(cx.get_index(arr, n), Value::Vector([0.0, 0.0, 1.0]));
            let st = ArrayKey::Str(cx.intern_exact("surfacetype"));
            let Value::String(name) = cx.get_index(arr, st) else {
                panic!("surfacetype is a string on a hit")
            };
            assert_eq!(cx.resolve(name), "default");
        });
    }

    /// A linked `script_model` stops a `bulletTrace` on its xmodel's
    /// collision, placed at the entity's origin and angles, and the result
    /// names it; the same entity as `ignoreEnt` lets the trace through.
    #[test]
    fn bullettrace_clips_a_script_model_s_collision() {
        let (mut vm, mut host) = fixture();
        // A wall facing -X in the model's frame at x = 10.
        let wall = vcod_common::collision::ModelTri {
            tri: [
                Vec3::new(10.0, -50.0, 0.0),
                Vec3::new(10.0, -50.0, 100.0),
                Vec3::new(10.0, 150.0, 0.0),
            ],
            contents: 1,
            surface_flags: 0,
        };
        host.xmodel_collision.insert(
            "xmodel/test_wall".into(),
            Some((std::sync::Arc::from(vec![wall]), Default::default())),
        );
        vm.with_cx(|cx| {
            let id = host.ents.spawn(cx).unwrap();
            for (name, v) in [
                ("classname", Value::String(cx.intern_exact("script_model"))),
                ("model", Value::String(cx.intern_exact("xmodel/test_wall"))),
                ("origin", Value::Vector([100.0, 0.0, 0.0])),
                ("angles", Value::Vector([0.0, 90.0, 0.0])),
            ] {
                let field = cx.intern_folded(name);
                host.set_field(cx, id, field, v).unwrap();
            }
            // Yawed 90 about the origin, the wall stands across +Y at y = 10.
            let from = Value::Vector([100.0, 0.0, 50.0]);
            let to = Value::Vector([100.0, 200.0, 50.0]);
            let args = [from, to, Value::Int(0), Value::Undefined];
            let Value::Array(arr) = bullet_trace(&mut host, cx, None, &args).unwrap() else {
                panic!()
            };
            let key = |cx: &mut Cx, k: &str| ArrayKey::Str(cx.intern_exact(k));
            let k = key(cx, "position");
            let Value::Vector(p) = cx.get_index(arr, k) else {
                panic!()
            };
            assert!((p[1] - (10.0 - 0.125)).abs() < 1e-3, "{p:?}");
            let k = key(cx, "normal");
            let Value::Vector(n) = cx.get_index(arr, k) else {
                panic!()
            };
            assert!(Vec3::from(n).abs_diff_eq(-Vec3::Y, 1e-5), "{n:?}");
            let k = key(cx, "entity");
            assert_eq!(cx.get_index(arr, k), Value::Entity(id));

            let args = [from, to, Value::Int(0), Value::Entity(id)];
            let Value::Array(arr) = bullet_trace(&mut host, cx, None, &args).unwrap() else {
                panic!()
            };
            let k = key(cx, "fraction");
            assert_eq!(cx.get_index(arr, k), Value::Float(1.0));

            let mut met = |mask| {
                let (from, to) = (Vec3::new(100.0, 0.0, 50.0), Vec3::new(100.0, 200.0, 50.0));
                crate::game::cod2_combat::entity_hit(&mut host, cx, from, to, mask, 1.0, None)
                    .map(|h| h.2)
            };
            let (solid, missile_clip) = (1, 0x80);
            assert_eq!(met(solid), Some(id), "under a mask the surface meets");
            assert_eq!(met(missile_clip), None, "under a mask it does not");
        });

        // The weapon traces and the missiles meet the same model, which
        // takes no damage until UO's `setTakeDamage` (combat doc, 2.7).
        let models = vm.with_cx(|cx| host.shot_models(cx));
        let ids: Vec<_> = models.iter().map(|m| (m.id, m.takes_damage)).collect();
        assert_eq!(ids.len(), 1);
        assert!(!ids[0].1);
        host.script_takedamage.insert(ids[0].0);
        let models = vm.with_cx(|cx| host.shot_models(cx));
        assert!(models[0].takes_damage);
    }

    /// The killfeed's two namespaces: an ordinary means of death sends the
    /// weapon's configstring 7 index, a flagged one sends `0x80 | mod`.
    #[test]
    fn obituary_encodes_a_weapon_index_or_a_flagged_mod() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let victim = host.ents.spawn_client(cx, 3, None).unwrap();
            let attacker = host.ents.spawn_client(cx, 5, None).unwrap();
            let origin = cx.intern_folded("origin");
            host.set_field(cx, victim, origin, Value::Vector([10.0, 20.0, 30.0]))
                .unwrap();
            let weapon = Value::String(cx.intern_exact("m1carbine_mp"));
            let args = |m: &str, cx: &mut Cx| {
                [
                    Value::Entity(victim),
                    Value::Entity(attacker),
                    weapon,
                    Value::String(cx.intern_exact(m)),
                ]
            };

            let a = args("MOD_RIFLE_BULLET", cx);
            obituary(&mut host, cx, None, &a).unwrap();
            let te = &host.temp_entities.last().unwrap().te;
            assert_eq!(te.event, EV_OBITUARY);
            assert_eq!(te.parm, 12, "m1carbine_mp is configstring 7's index 12");
            assert_eq!(te.other, 3);
            assert_eq!(te.attacker, 5);
            assert_eq!(te.origin, [10.0, 20.0, 30.0]);
            assert_eq!(te.scope, Scope::Broadcast);

            let a = args("MOD_HEAD_SHOT", cx);
            obituary(&mut host, cx, None, &a).unwrap();
            assert_eq!(host.temp_entities.last().unwrap().te.parm, 0x88);

            let a = args("MOD_SUICIDE", cx);
            obituary(&mut host, cx, None, &a).unwrap();
            assert_eq!(host.temp_entities.last().unwrap().te.parm, 0x96);
        });
    }

    /// An attacker that is not a player is `ENTITYNUM_WORLD`: the client
    /// draws the victim alone. Retail takes the same branch for anything
    /// whose script type is not a player entity.
    #[test]
    fn a_non_player_attacker_is_entitynum_world() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let victim = host.ents.spawn_client(cx, 1, None).unwrap();
            let weapon = Value::String(cx.intern_exact("m1carbine_mp"));
            let m = Value::String(cx.intern_exact("MOD_FALLING"));
            let args = [Value::Entity(victim), Value::Undefined, weapon, m];
            obituary(&mut host, cx, None, &args).unwrap();
            let te = &host.temp_entities.last().unwrap().te;
            assert_eq!(te.attacker, 1022);
            assert_eq!(te.parm, 0x95);
        });
    }

    /// `suicide` is a death with no attacker but the player itself: the
    /// vitals go to zero, the sim gets a fatal `Damaged` with no damage and
    /// no knockback, and `CodeCallback_PlayerKilled` runs before the calling
    /// thread continues: the same ordering a fatal `finishPlayerDamage`
    /// gets. The callback sees `player_die`'s arguments from the builtin's
    /// call (0x453e5): damage 100000, `MOD_SUICIDE`, weapon 0 as `"none"`,
    /// no direction and hit location `"none"`, whatever the player holds.
    #[test]
    fn suicide_kills_the_player_and_runs_the_killed_callback() {
        const SCRIPT: &str = r#"
            main() { precacheItem("m1carbine_mp"); }
            CodeCallback_PlayerConnect() {
                self giveWeapon("m1carbine_mp");
                self setSpawnWeapon("m1carbine_mp");
                self suicide();
                self.after = self.sessionstate;
            }
            CodeCallback_PlayerKilled(eInflictor, eAttacker, iDamage, sMeansOfDeath, sWeapon, vDir, sHitLoc) {
                self.sessionstate = "dead";
                self.mod = sMeansOfDeath;
                self.weap = sWeapon;
                self.dmg = iDamage;
                self.dir = isDefined(vDir);
                self.loc = sHitLoc;
                self.killer = eAttacker getEntityNumber();
            }
        "#;
        let mut rt = ScriptRuntime::for_test_at(CALLBACK_SETUP, SCRIPT);
        rt.host.clients[0].vitals = Vitals {
            health: 100,
            max_health: 100,
            dead: false,
            takedamage: true,
        };
        rt.push_client_event(ClientEvent::Connect {
            slot: 0,
            name: "victim".into(),
        });
        rt.run_frame(0);

        assert!(rt.aborts().is_empty(), "{:?}", rt.aborts());
        assert_eq!(rt.client_field(0, "after").as_deref(), Some("dead"));
        assert_eq!(rt.client_field(0, "mod").as_deref(), Some("MOD_SUICIDE"));
        assert_eq!(rt.client_field(0, "weap").as_deref(), Some("none"));
        assert_eq!(rt.client_field(0, "dmg").as_deref(), Some("100000"));
        assert_eq!(rt.client_field(0, "dir").as_deref(), Some("0"));
        assert_eq!(rt.client_field(0, "loc").as_deref(), Some("none"));
        assert_eq!(rt.client_field(0, "killer").as_deref(), Some("0"));
        assert_eq!(rt.client_vitals(0).health, 0);
        assert!(rt.client_vitals(0).dead);
        let ops = rt.take_sim_ops();
        assert_eq!(ops.len(), 1);
        let (
            slot,
            SimOp::Damaged {
                damage,
                knockback,
                fatal,
                ..
            },
        ) = ops[0]
        else {
            panic!("a killing hit queues a Damaged op");
        };
        assert_eq!((slot, damage, knockback, fatal), (0, 0, false, true));
    }
}
