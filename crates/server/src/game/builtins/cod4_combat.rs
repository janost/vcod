//! CoD4 1.7's damage, death and drop builtins (docs/research/cod4-combat.md
//! 4..6): `finishPlayerDamage`, `obituary`, `clonePlayer`, `dropItem` and
//! the item and ammo queries the death path reaches. The playerstate half
//! of a hit and a kill goes to the level as a `Damage4`
//! (`game::cod4::combat`), applied when the gsc call returns; the push
//! lands on what the scripts read at once. `cod4_combat_ab` and
//! `cod4::capture_ab` check it against retail captures.

use super::args::{int, noop};
use crate::game::slot::ClientSlot;
use vcod_cod4::pmove::anim::{AnimInput, EventAnim, event_choices};
use vcod_common::net::msg::EsField;
use vcod_gsc::{Cx, EntId, ErrorKind, Target, Value};

use super::client::client_receiver;
use super::cod4_client::{weapon_arg, with_loadout};
use super::{Builtin, Recv, Ret};
use crate::game::cod4::combat::{AltAmmo, Damage4, HITLOC_NAMES, Item4, ev};
use crate::game::host::GameHost;
use crate::game::temp_entity::{Scope, TempEntity};

pub const NAMES: &[(&str, Builtin)] = &[
    ("finishplayerdamage", finish_player_damage),
    ("obituary", obituary),
    ("cloneplayer", clone_player),
    ("suicide", suicide),
    ("dropitem", drop_item),
    ("itemweaponsetammo", item_weapon_set_ammo),
    ("anyammoforweaponmodes", any_ammo_for_weapon_modes),
    ("startragdoll", start_ragdoll),
    ("isragdoll", is_ragdoll),
    // Rumble: client-side.
    ("playrumbleonentity", noop),
    ("isonladder", is_on_ladder),
    ("ismantling", is_mantling),
    ("getstance", get_stance),
    ("getplayerangles", get_player_angles),
    ("getxuid", super::client::get_guid),
    ("radiusdamage", crate::game::cod4::radius::radius_damage),
];

/// `self getPlayerAngles()` (0x80ab6c2): `ps.viewangles`.
fn get_player_angles(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    Ok(Value::Vector(host.cod4().clients[slot].view_angles))
}

/// 1.7's ragdoll `trType`s: `TR_RAGDOLL` 9, `TR_RAGDOLL_GRAVITY` 10,
/// `TR_RAGDOLL_INTERPOLATE` 11 (cod4-combat.md 5.1).
const TR_RAGDOLL: i32 = 9;
const TR_RAGDOLL_GRAVITY: i32 = 10;
const TR_RAGDOLL_INTERPOLATE: i32 = 11;

/// `ent startRagdoll(<int>)` (0x80c4f08; cod4-combat.md 5.1): retail drops the argument. The client
/// runs the ragdoll once it sees a ragdoll `trType`. Only a corpse carries a body here.
fn start_ragdoll(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let id = super::entity::entity_receiver(recv)?;
    let p = &crate::game::cod4::COD4_HOST_PROTO;
    if let Some(b) = host.bodies.body_mut(id.0) {
        for f in [EsField::PosTrType, EsField::AposTrType] {
            let ragdoll = match b.state.get(p, f) {
                1 => TR_RAGDOLL_INTERPOLATE,
                5 => TR_RAGDOLL_GRAVITY,
                _ => TR_RAGDOLL,
            };
            b.state.set(p, f, ragdoll);
        }
    }
    Ok(Value::Undefined)
}

/// `ent isRagdoll()` (0x80c4eb4).
fn is_ragdoll(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let id = super::entity::entity_receiver(recv)?;
    let p = &crate::game::cod4::COD4_HOST_PROTO;
    let tr = host
        .bodies
        .body_mut(id.0)
        .map_or(0, |b| b.state.get(p, EsField::PosTrType));
    Ok(Value::Int(
        (TR_RAGDOLL..=TR_RAGDOLL_INTERPOLATE).contains(&tr) as i32,
    ))
}

/// Where a hit leaves its victim, decided on the health it leaves
/// (`cod4_lnxded` 0x80ac8e9, 0x80acc2a; cod4-combat.md 4).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Hurt,
    /// Last Stand's first killing hit.
    Down,
    Killed,
}

/// `finishPlayerDamage`'s arguments, read in 1.7's order (0x80ac5f3 ..
/// 0x80ac6d0). The means of death, weapon and hit location keep their
/// script values for the callbacks.
struct Hit {
    inflictor: EntId,
    attacker: EntId,
    attacker_slot: Option<usize>,
    damage: i32,
    dflags: i32,
    means: Value,
    means_name: String,
    weapon: Value,
    weapon_num: usize,
    /// The impact point, the origin when the script passes none.
    point: [f32; 3],
    /// The direction normalized, `None` when the script passes none.
    dir: Option<[f32; 3]>,
    hit_loc: Value,
    head: bool,
    time_offset: i32,
}

impl Hit {
    /// An undefined inflictor or attacker reads as the world (entity
    /// 1022, 0x80ac61e).
    fn read(
        host: &mut GameHost,
        cx: &mut Cx,
        args: &[Value],
        damage: i32,
    ) -> Result<Hit, ErrorKind> {
        let world = host.ents.world(cx);
        let entity_or_world = |v: &Value| match v {
            Value::Entity(e) => *e,
            _ => world,
        };
        let string = |cx: &Cx, v: &Value| match v {
            Value::String(s) => Some(cx.resolve(*s).to_string()),
            _ => None,
        };
        let attacker = entity_or_world(&args[1]);
        let attacker_slot = match args[1] {
            Value::Entity(a) => ClientSlot::of_entity(&host.ents, a).map(ClientSlot::index),
            _ => None,
        };
        let weapon_num = string(cx, &args[5])
            .and_then(|w| host.cod4().table.index(&w))
            .unwrap_or(0);
        let vector = |v: &Value| match v {
            Value::Vector(p) => Some(*p),
            _ => None,
        };
        Ok(Hit {
            inflictor: entity_or_world(&args[0]),
            attacker,
            attacker_slot,
            damage,
            dflags: int(args.get(3), "expected a number")?,
            means: args[4],
            means_name: string(cx, &args[4]).unwrap_or_default(),
            weapon: args[5],
            weapon_num,
            point: vector(&args[6]).unwrap_or_default(),
            dir: vector(&args[7]).map(|d| glam::Vec3::from(d).normalize_or_zero().to_array()),
            hit_loc: args[8],
            head: string(cx, &args[8]).as_deref() == Some(HITLOC_NAMES[2]),
            time_offset: args
                .get(9)
                .map(|v| int(Some(v), "expected a number"))
                .transpose()?
                .unwrap_or(0),
        })
    }

    /// The seven arguments both callbacks open with: inflictor, attacker,
    /// damage, means of death, weapon, direction (0 when none), hit
    /// location (0x80c293a, 0x80c2a64).
    fn callback_args(&self) -> Vec<Value> {
        vec![
            Value::Entity(self.inflictor),
            Value::Entity(self.attacker),
            Value::Int(self.damage),
            self.means,
            self.weapon,
            Value::Vector(self.dir.unwrap_or_default()),
            self.hit_loc,
        ]
    }

    /// The playerstate half the level applies when the call returns.
    fn op(&self, slot: usize, fatal: bool, death: Option<EventAnim>) -> Damage4 {
        Damage4 {
            slot,
            damage: self.damage,
            dflags: self.dflags,
            dir: self.dir,
            fatal,
            attacker: self.attacker_slot,
            death,
            dead_yaw: None,
        }
    }

    /// `rifleBullet` of a bullet weapon (`weapType` 0) fired as
    /// `MOD_PISTOL_BULLET`, `MOD_RIFLE_BULLET` or `MOD_HEAD_SHOT` (1, 2, 8:
    /// 0x80acaf8..0x80acde4), the only hits that raise flesh events.
    fn rifle_bullet(&self, host: &GameHost) -> Option<bool> {
        const BULLET_MEANS: [&str; 3] = ["MOD_PISTOL_BULLET", "MOD_RIFLE_BULLET", "MOD_HEAD_SHOT"];
        if self.weapon_num == 0 || !BULLET_MEANS.contains(&self.means_name.as_str()) {
            return None;
        }
        let c4 = host.cod4();
        let name = &c4.table.defs.get(self.weapon_num)?.name;
        let def = c4.weapon_files.get(name)?.pm.as_ref()?;
        (def.weap_type == 0).then_some(def.rifle_bullet)
    }
}

/// `self finishPlayerDamage(.., vPoint, vDir, sHitLoc, psOffsetTime)` (0x80ac58e; cod4-combat.md 4,
/// "Last Stand"). Nothing lands inside Last Stand's 500 ms. The playerstate's half goes to the
/// level as a [`Damage4`].
fn finish_player_damage(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    if args.len() < 9 {
        return Err(ErrorKind::BadType("finishPlayerDamage takes ten arguments"));
    }
    let now = host.level_time_ms;
    let client = &host.cod4().clients[slot];
    let shielded = client.last_stand && client.last_stand_time > now;
    let damage = int(args.get(2), "expected a number")?;
    if shielded || damage <= 0 {
        return Ok(Value::Undefined);
    }
    let hit = Hit::read(host, cx, args, damage)?;
    if host.clients[slot].vitals.dead {
        return Err(ErrorKind::Custom(
            "Trying to do damage to a client that is already dead".into(),
        ));
    }
    push_mirrors(host, slot, &hit);
    let outcome = {
        let client = &host.cod4().clients[slot];
        if host.clients[slot].vitals.health > damage {
            Outcome::Hurt
        } else if !client.last_stand && client.perks & PERK_PISTOL_DEATH != 0 {
            Outcome::Down
        } else {
            Outcome::Killed
        }
    };
    flesh_events(host, cx, slot, &hit, outcome == Outcome::Killed);
    host.clients[slot].vitals.health -= damage;
    if let Some(r) = recv {
        let event = cx.intern_folded("damage");
        cx.notify(
            r,
            event,
            vec![Value::Int(damage), Value::Entity(hit.attacker)],
        );
    }
    match outcome {
        Outcome::Hurt => host.cod4_mut().damage_ops.push(hit.op(slot, false, None)),
        Outcome::Down => go_down(host, cx, slot, recv, &hit),
        Outcome::Killed => kill(host, cx, slot, recv, &hit),
    }
    Ok(Value::Undefined)
}

/// The knockback `finishPlayerDamage` adds to `ps.velocity` first (0x80aca21), onto what the
/// scripts read before the level applies the [`Damage4`]: `getVelocity` and the killed callback's
/// `clonePlayer` (cod4-combat.md 4).
fn push_mirrors(host: &mut GameHost, slot: usize, hit: &Hit) {
    use crate::game::cod4::combat::{DFLAG_NO_KNOCKBACK, knockback};
    if hit.dflags & DFLAG_NO_KNOCKBACK != 0 {
        return;
    }
    let g = host.cvars.float("g_knockback");
    let c4 = host.cod4_mut();
    let client = &mut c4.clients[slot];
    let pm_flags = client.pm_flags;
    let Some(body) = client.corpse_source.as_mut() else {
        return;
    };
    let dir = hit.dir.unwrap_or_default();
    let e_flags = body.e_flags;
    knockback(&mut body.velocity, pm_flags, e_flags, hit.damage, dir, g);
    knockback(&mut client.velocity, pm_flags, e_flags, hit.damage, dir, g);
}

/// A bullet's two flesh events (0x80acb07, 0x80acca4; cod4-effects.md): `EV_BULLET_HIT` for
/// everyone but the victim, its scale the headshot bit plus 2 on a kill, and
/// `EV_BULLET_HIT_CLIENT_*` for him alone.
fn flesh_events(host: &mut GameHost, cx: &mut Cx, slot: usize, hit: &Hit, killed: bool) {
    let Some(rifle) = hit.rifle_bullet(host) else {
        return;
    };
    let event = |event, parm, scale, client_num, scope| TempEntity {
        event,
        parm,
        surf_type: 7,
        other: hit.attacker.0,
        attacker: 0,
        weapon: hit.weapon_num as i32,
        client_num,
        scale,
        origin: hit.point,
        scope,
        quake: None,
        origin2: None,
    };
    let dir_byte = vcod_common::net::events::dir_to_byte(hit.dir.unwrap_or_default());
    let scale = i32::from(hit.head) | i32::from(killed) << 1;
    let seen = event(ev::BULLET_HIT, dir_byte, scale, 0, Scope::AllBut(slot));
    let felt = event(
        ev::BULLET_HIT_CLIENT_SMALL + i32::from(rifle),
        0,
        0,
        slot as i32,
        Scope::Only(slot),
    );
    host.add_temp_entity(cx, seen);
    host.add_temp_entity(cx, felt);
}

/// Last Stand's arm (0x80acc2a): no damage for 500 ms and `CodeCallback_PlayerLastStand`
/// (0x80c293a) with the killed callback's arguments, `deathAnimDuration` 0. The end frame sets
/// `PM_LASTSTAND`.
fn go_down(host: &mut GameHost, cx: &mut Cx, slot: usize, recv: Recv, hit: &Hit) {
    let until = host.level_time_ms + 500;
    let c4 = host.cod4_mut();
    c4.clients[slot].last_stand = true;
    c4.clients[slot].last_stand_time = until;
    c4.damage_ops.push(hit.op(slot, false, None));
    let mut args = hit.callback_args();
    args.extend([Value::Int(hit.time_offset), Value::Int(0)]);
    let callback = cx.func_ref(
        crate::game::script::CALLBACK_SETUP,
        "CodeCallback_PlayerLastStand",
    );
    cx.spawn_then(callback, recv, args, slot as u32);
}

/// `player_die` for a killing hit: the death grenades, the death anim,
/// health 0, `death` with the attacker, then `CodeCallback_PlayerKilled`
/// with the time offset and the anim's duration (cod4-combat.md 4).
fn kill(host: &mut GameHost, cx: &mut Cx, slot: usize, recv: Recv, hit: &Hit) {
    death_grenades(host, cx, slot, recv, &hit.means_name);
    let death = draw_death_anim(host, slot);
    let mut op = hit.op(slot, true, death);
    if let Some(me) = host.ents.handle(slot as u32) {
        op.dead_yaw = dead_yaw(host, cx, me, hit.inflictor, hit.attacker);
    }
    host.cod4_mut().damage_ops.push(op);
    host.die(slot);
    host.clients[slot].vitals.health = 0;
    host.cod4_mut().callback = crate::game::host::Cod2CallbackArgs {
        time_offset: hit.time_offset,
        death_anim_duration: death.map_or(0, |d| d.duration),
    };
    if let Some(r) = recv {
        let event = cx.intern_folded("death");
        cx.notify(r, event, vec![Value::Entity(hit.attacker)]);
    }
    let killed = cx.func_ref(
        crate::game::script::CALLBACK_SETUP,
        "CodeCallback_PlayerKilled",
    );
    let args = host.callback_args("CodeCallback_PlayerKilled", hit.callback_args());
    cx.spawn_then(killed, recv, args, slot as u32);
    host.cod4_mut().callback = Default::default();
}

/// `player_die`'s `STAT_DEAD_YAW` (0x80b1cf5, 0x80b1ddc): toward the attacker, or after a death by
/// one's own hand toward an inflictor of another. `None` for neither: the body's own yaw stands
/// (0x80b1f44).
fn dead_yaw(
    host: &mut GameHost,
    cx: &mut Cx,
    me: EntId,
    inflictor: EntId,
    attacker: EntId,
) -> Option<i32> {
    let (from, to) = if attacker != me {
        (me, attacker)
    } else if inflictor != attacker {
        (attacker, inflictor)
    } else {
        return None;
    };
    let (a, b) = (
        host.vec_field(cx, from, "origin").to_array(),
        host.vec_field(cx, to, "origin").to_array(),
    );
    let dir = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    Some(crate::game::builtins::math::vectoyaw(dir) as f32 as i32)
}

/// `player_die`'s death anim: one of the clause's commands by `rand() % n`
/// off the level's stream, set on the corpse to come (cod4-combat.md 5,
/// 10.9).
pub(crate) fn draw_death_anim(host: &mut GameHost, slot: usize) -> Option<EventAnim> {
    let choices = death_choices(host, slot);
    if choices.is_empty() {
        return None;
    }
    let anim = choices[host.cod4_mut().rand() as usize % choices.len()];
    if let Some(corpse) = host.cod4_mut().clients[slot].corpse_source.as_mut() {
        corpse.legs_anim = anim.legs_anim;
        corpse.torso_anim = anim.torso_anim;
    }
    Some(anim)
}

/// The `death` event's commands, each as it would leave `slot`'s body.
pub(crate) fn death_choices(host: &GameHost, slot: usize) -> Vec<EventAnim> {
    let c4 = host.cod4();
    let (Some(d), Some(anims)) = (&c4.clients[slot].death_state, &c4.anims) else {
        return Vec::new();
    };
    let input = AnimInput {
        anims,
        player_anim_type: d.player_anim_type,
        weapon_class: d.weapon_class,
    };
    event_choices(&d.ps, d.buttons, &input, "death")
}

/// `self suicide()` (`PlayerCmd_Suicide`): 100000 damage, `MOD_SUICIDE`. The stock team and
/// spectator switches kill a live player this way, so it draws the death anim (cod4-combat.md 5).
fn suicide(host: &mut GameHost, cx: &mut Cx, recv: Recv, _args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    if host
        .clients
        .get(slot)
        .map(|c| &c.vitals)
        .is_none_or(|v| v.dead)
    {
        return Ok(Value::Undefined);
    }
    death_grenades(host, cx, slot, recv, "MOD_SUICIDE");
    let death = draw_death_anim(host, slot);
    host.cod4_mut().damage_ops.push(Damage4 {
        slot,
        damage: 0,
        dflags: crate::game::cod4::combat::DFLAG_NO_KNOCKBACK,
        dir: None,
        fatal: true,
        attacker: Some(slot),
        death,
        dead_yaw: None,
    });
    host.die(slot);
    host.clients[slot].vitals.health = 0;
    let Some(me) = host.ents.handle(slot as u32) else {
        return Ok(Value::Undefined);
    };
    let me = Value::Entity(me);
    if let Some(r) = recv {
        let event = cx.intern_folded("death");
        cx.notify(r, event, vec![me]);
    }
    host.cod4_mut().callback = crate::game::host::Cod2CallbackArgs {
        time_offset: 0,
        death_anim_duration: death.map_or(0, |d| d.duration),
    };
    let none = Value::String(cx.intern_exact("none"));
    let killed = cx.func_ref(
        crate::game::script::CALLBACK_SETUP,
        "CodeCallback_PlayerKilled",
    );
    let args = host.callback_args(
        "CodeCallback_PlayerKilled",
        vec![
            me,
            me,
            Value::Int(100_000),
            Value::String(cx.intern_exact("MOD_SUICIDE")),
            none,
            Value::Undefined,
            none,
        ],
    );
    cx.spawn_then(killed, recv, args, slot as u32);
    host.cod4_mut().callback = Default::default();
    Ok(Value::Undefined)
}

/// `perks` bit 7, `specialty_pistoldeath`; bit 6, `specialty_grenadepulldeath`.
const PERK_PISTOL_DEATH: u32 = 0x80;
const PERK_GRENADE_PULL_DEATH: u32 = 0x40;

/// `G_crandom` (0x80cb57a): `rand() * 2^-31` doubled less 1 on the stack,
/// stored as a float.
fn g_crandom(host: &mut GameHost) -> f32 {
    let r = host.cod4_mut().rand();
    (f64::from(r) * f64::from(1.0f32 / 2_147_483_648.0) * 2.0 - 1.0) as f32
}

/// `player_die`'s death grenades (0x80b1af7): the one held, with its time left, then Martyrdom's,
/// but not for a suicide. The three `G_crandom`s of each are drawn here, ahead of the death anim's
/// draw; the level fires them.
pub(crate) fn death_grenades(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    recv: Recv,
    mod_name: &str,
) {
    let origin = match recv {
        Some(Target::Entity(id)) => {
            let f = cx.intern_folded("origin");
            match vcod_gsc::Host::get_field(host, cx, id, f) {
                Value::Vector(o) => glam::Vec3::from(o),
                _ => return,
            }
        }
        _ => return,
    };
    let spot = origin + glam::Vec3::Z * 40.0;
    let velocity = |host: &mut GameHost| {
        let v = [g_crandom(host), g_crandom(host), g_crandom(host)];
        glam::Vec3::from(v.map(|x| x * 160.0))
    };
    let c = &host.cod4().clients[slot];
    let (held, perks) = (c.held_grenade, c.perks);
    if let Some((weapon, time)) = held {
        let velocity = velocity(host);
        host.cod4_mut()
            .death_grenades
            .push(crate::game::cod4::combat::DeathGrenade4 {
                slot,
                weapon,
                spot,
                velocity,
                time,
            });
    }
    if mod_name == "MOD_SUICIDE" || perks & PERK_GRENADE_PULL_DEATH == 0 {
        return;
    }
    let name = match host.cvars.get("perk_grenadeDeath") {
        "" => "frag_grenade_short_mp".to_string(),
        n => n.to_string(),
    };
    let Some(weapon) = host.cod4().table.index(&name) else {
        log::warn!("cod4: perk_grenadeDeath {name} is no weapon");
        return;
    };
    let fuse = host
        .cod4()
        .weapon_files
        .get(&name)
        .and_then(|f| f.pm.as_ref())
        .map_or(0, |d| d.fuse_time);
    let velocity = velocity(host);
    host.cod4_mut()
        .death_grenades
        .push(crate::game::cod4::combat::DeathGrenade4 {
            slot,
            weapon: weapon as u32,
            spot,
            velocity,
            time: fuse,
        });
}

/// `obituary(victim, attacker, sWeapon, sMeansOfDeath)` (`GScr_Obituary`): the parm is the weapon's
/// number, or `0x80 |` the means of death for a melee, headshot, crush, fall, suicide or
/// `MOD_IMPACT`.
fn obituary(host: &mut GameHost, cx: &mut Cx, _recv: Recv, args: &[Value]) -> Ret {
    let (Some(Value::Entity(victim)), Some(attacker), Some(Value::String(weapon)), Some(means)) =
        (args.first(), args.get(1), args.get(2), args.get(3))
    else {
        return Err(ErrorKind::BadType(
            "obituary takes a victim, an attacker, a weapon name and a means of death",
        ));
    };
    let attacker = match attacker {
        Value::Entity(a) => a.0 as i32,
        _ => 1022,
    };
    let means = match means {
        Value::String(m) => host.defs.mod_index(cx.resolve(*m)).unwrap_or(0),
        _ => 0,
    };
    let parm = if host.defs.mod_flagged.contains(&means) {
        0x80 | means
    } else {
        host.cod4().table.index(cx.resolve(*weapon)).unwrap_or(0) as i32
    };
    host.add_temp_entity(
        cx,
        TempEntity {
            event: ev::OBITUARY,
            parm,
            surf_type: 0,
            other: victim.0,
            attacker,
            weapon: 0,
            client_num: 0,
            scale: 0,
            origin: [0.0; 3],
            scope: Scope::Broadcast,
            quake: None,
            origin2: None,
        },
    );
    Ok(Value::Undefined)
}

/// `self clonePlayer(deathAnimDuration)` (`PlayerCmd_ClonePlayer`; cod4-combat.md 5, 5.2): a corpse
/// in the body queue from 64, falling in the live body's box (`game::cod4::corpse`).
fn clone_player(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let p = &crate::game::cod4::COD4_HOST_PROTO;
    // The clone's think, `BodyEnd`, takes the fresh bit out
    // `deathAnimDuration` after its birth (cod4-combat.md 5).
    let duration = match args.first() {
        Some(Value::Int(d)) => *d,
        Some(Value::Float(d)) => *d as i32,
        _ => 0,
    };
    let Some(c) = host.cod4().clients[slot].corpse_source else {
        return Ok(Value::Undefined);
    };
    let mut e = vcod_common::net::msg::EntityState::null(p);
    let mut set = |f: EsField, v: i32| e.set(p, f, v);
    set(EsField::EType, vcod_common::net::flags::ET_CORPSE);
    set(EsField::ClientNum, slot as i32);
    // `EF_DEAD` and the fresh corpse's 0x80000.
    set(EsField::EFlags, (c.e_flags | 0xa_0000) as i32);
    set(EsField::LegsAnim, c.legs_anim as i32);
    set(EsField::TorsoAnim, c.torso_anim as i32);
    set(EsField::AposTrBase1, c.yaw.to_bits() as i32);
    let now = host.level_time_ms;
    let number = host
        .bodies
        .push_raw(e, now, None, p, Some((0x8_0000, duration)));
    // The level's corpse pass lands it and moves it by its death anim (cod4-combat.md 5.2).
    if let Some(b) = host.bodies.body_mut(number) {
        crate::game::cod4::corpse::launch(
            b,
            glam::Vec3::from(c.origin),
            glam::Vec3::from(c.velocity),
            c.height,
            now,
            p,
        );
    }
    let id = host.ents.spawn_body(cx, number);
    host.cod4_mut().corpse_anims.insert(id.0, c.legs_anim);
    Ok(Value::Entity(id))
}

/// `r.currentOrigin` and the yaw of `r.currentAngles` of the client in
/// `slot` at the call: where its last cmd left it, or where a round's
/// antilag holds it through the damage (cod4-combat.md 6.1).
pub(crate) fn current_place(host: &GameHost, slot: usize, c: &CorpseSource) -> (glam::Vec3, f32) {
    let origin = host.cod4().antilag.get(&slot).copied();
    (origin.unwrap_or(glam::Vec3::from(c.origin)), c.yaw)
}

/// What `clonePlayer` reads of a client: its body as the death left it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CorpseSource {
    /// `r.currentOrigin`, the origin the last cmd left.
    pub origin: [f32; 3],
    /// `ps.velocity`, the clone's launch.
    pub velocity: [f32; 3],
    /// `r.maxs[2]` as the last cmd linked the body: the clone's box.
    pub height: f32,
    /// `r.currentAngles[1]`: the view yaw the last cmd left.
    pub yaw: f32,
    pub e_flags: u32,
    pub legs_anim: u32,
    pub torso_anim: u32,
}

/// What the `death` event's clauses and commands read of a client.
#[derive(Clone, Debug, PartialEq)]
pub struct DeathState {
    /// Its `pm_type` is the dead body's already.
    pub ps: vcod_cod4::pmove::PlayerState,
    pub buttons: u32,
    /// The held weapon's `playerAnimType` and `weapClass`.
    pub player_anim_type: i32,
    pub weapon_class: i32,
}

/// `self dropItem(name [, tag])` (`PlayerCmd_dropItem`, `Drop_Weapon`): a weapon held with ammo to
/// hand over, at the hand's tag; see [`launch_weapon`].
fn drop_item(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(weapon) = weapon_arg(host, cx, args.first())? else {
        return Ok(Value::Undefined);
    };
    let has = with_loadout(host, slot, |l, t| {
        let d = t.get(weapon);
        l.has(weapon) && d.is_some_and(|d| l.ammoclip[d.clip_slot] > 0 || l.ammo[d.ammo_slot] > 0)
    });
    if !has {
        with_loadout(host, slot, |l, t| l.take(t, weapon));
        return Ok(Value::Undefined);
    }
    let tag = match args.get(1) {
        Some(Value::String(s)) => cx.resolve(*s).to_string(),
        _ => "tag_weapon_right".to_string(),
    };
    let Some(id) = launch_weapon(host, cx, slot, weapon, Some(&tag), None)? else {
        return Ok(Value::Undefined);
    };
    with_loadout(host, slot, |l, t| l.take(t, weapon));
    Ok(Value::Entity(id))
}

/// `LaunchItem` (0x80910ec; cod4-combat.md 6.1): three `crandom` draws, z, then x, then y; the
/// client's weapons are left alone. `taking` is the item a swap picks up, which the cap leaves.
/// `None` before the client's first end frame.
pub(crate) fn launch_weapon(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    weapon: usize,
    tag: Option<&str>,
    taking: Option<EntId>,
) -> Result<Option<EntId>, ErrorKind> {
    use crate::game::cod4::item::{ITEM_MAXS, ITEM_MINS, MASK_ITEM};
    let Some(c) = host.cod4().clients[slot].corpse_source else {
        return Ok(None);
    };
    let id = host
        .ents
        .spawn(cx)
        .map_err(|_| ErrorKind::Custom("G_Spawn: no free entities".into()))?;
    hold_dropped(host, cx, id, taking);
    let name = host.cod4().table.defs[weapon].name.clone();
    let classname = cx.intern_folded("classname");
    let class = Value::String(cx.intern_exact(&format!("weapon_{name}")));
    let _ = vcod_gsc::Host::set_field(host, cx, id, classname, class);
    let yaw = c.yaw;
    let fwd = glam::Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
    // The live box: the killed callback drops before `player_die` lowers
    // `r.maxs[2]` to 30 (gdb at 0x80918ed read 70, cod4-combat.md 6.1).
    let (mins, mut maxs) = host.client_box(slot);
    maxs[2] = c.height;
    let (mins, maxs) = (glam::Vec3::from(mins), glam::Vec3::from(maxs));
    let (origin, _) = current_place(host, slot, &c);
    let mut base = origin;
    base.z = (f64::from(maxs.z - mins.z) * 0.5 + f64::from(origin.z)) as f32;
    let (forward, up_base) = (
        host.cvars.float("g_dropForwardSpeed"),
        host.cvars.float("g_dropUpSpeedBase"),
    );
    let (up_rand, horz) = (
        host.cvars.float("g_dropUpSpeedRand"),
        host.cvars.float("g_dropHorzSpeedRand"),
    );
    // `crandom` (0x8194626): `2 rand() / 2^31 - 1` on the stack, times the
    // float dvar and added to the stored axis.
    let mut crandom =
        || f64::from(host.cod4_mut().rand()) * f64::from(1.0f32 / 2_147_483_648.0) * 2.0 - 1.0;
    let mut delta = fwd * forward;
    delta.z = (crandom() * f64::from(up_rand) + f64::from(up_base) + f64::from(delta.z)) as f32;
    delta.x = (crandom() * f64::from(horz) + f64::from(delta.x)) as f32;
    delta.y = (crandom() * f64::from(horz) + f64::from(delta.y)) as f32;
    let hand = tag
        .and_then(|t| super::cod4_script::posed_body_tag(host, slot as u32, t).map(|(at, _)| at));
    if let (Some(at), Some(clip)) = (hand, host.cod4().clip.as_deref()) {
        let mid = ((mins.as_dvec3() + maxs.as_dvec3()) * 0.5 + origin.as_dvec3()).as_vec3();
        let world = crate::game::cod4::clip::Cod4Clip {
            clip,
            bodies: &[],
            brushes: &host.cod4().trace_brushes,
        };
        let tr = vcod_cod4::pmove::PmWorld::trace(
            &world,
            mid,
            at,
            ITEM_MINS,
            ITEM_MAXS,
            slot as u32,
            MASK_ITEM,
        );
        let (m, a) = (mid.as_dvec3(), at.as_dvec3());
        base = (m + (a - m) * f64::from(tr.fraction)).as_vec3();
    }
    let now = host.level_time_ms;
    let model = host.cod4().clients[slot].loadout.weapon_models[weapon];
    let ((clip, stock), alt) = dropped_ammo(host, slot, weapon);
    host.cod4_mut().items.push(Item4 {
        id,
        weapon: weapon as u32,
        model,
        owner: slot as u32,
        clear_owner_at: now + 1000,
        tr_type: crate::game::cod4::missile::TR_GRAVITY,
        start_ms: now,
        duration_ms: 0,
        base,
        delta,
        origin: base,
        angles: glam::Vec3::new(0.0, yaw, 0.0),
        ground: 0,
        clip,
        stock,
        alt,
    });
    Ok(Some(id))
}

/// `Drop_Weapon`'s counts (0x809171b..0x8091825): the clip, and the reserve less what its ammo slot
/// keeps without the weapon (0x805f538); then the same for the `altWeapon`, held or not.
fn dropped_ammo(host: &GameHost, slot: usize, weapon: usize) -> ((i32, i32), AltAmmo) {
    let c4 = host.cod4();
    let (l, t) = (&c4.clients[slot].loadout, &c4.table);
    let counts = |w: usize| {
        t.get(w).map_or((0, 0), |d| {
            let stock = (l.ammo[d.ammo_slot] - l.kept_without(t, w)).max(0);
            (l.ammoclip[d.clip_slot], stock)
        })
    };
    let alt = match t.get(weapon).map_or(0, |d| d.alt) {
        0 => AltAmmo::default(),
        a => {
            let (clip, stock) = counts(a);
            AltAmmo {
                weapon: a as u32,
                clip,
                stock,
            }
        }
    };
    (counts(weapon), alt)
}

/// `LaunchItem`'s hold (0x8091174): the first empty of the first `g_maxDroppedWeapons` slots; in a
/// full list the item farthest from its nearest playing client goes. Never one a pickup is taking
/// or with `avoidDropCleanup`; with none left, slot 0's.
fn hold_dropped(host: &mut GameHost, cx: &mut Cx, id: EntId, taking: Option<EntId>) {
    let n = host
        .cvars
        .int("g_maxDroppedWeapons")
        .clamp(2, crate::game::cod4::MAX_DROPPED_WEAPONS as i32) as usize;
    let held = |host: &GameHost, e: Option<EntId>| {
        e.filter(|&e| host.ents.get(e).is_some() && host.cod4().items.iter().any(|i| i.id == e))
    };
    let free = (0..n).find(|&k| held(host, host.cod4().dropped_weapons[k]).is_none());
    let slot = free.unwrap_or_else(|| {
        // Each playing client's `r.currentOrigin` (`sess.connected` 2,
        // `sessionState` 0: 0x8091288, 0x8091291).
        let (state, origin) = (cx.intern_folded("sessionstate"), cx.intern_folded("origin"));
        let players: Vec<glam::Vec3> = (0..host.cod4().clients.len())
            .filter_map(|c| {
                let e = host.ents.handle(c as u32)?;
                host.ents.get(e)?.client.as_ref()?;
                let playing = matches!(vcod_gsc::Host::get_field(host, cx, e, state),
                    Value::String(s) if cx.resolve(s) == "playing");
                match vcod_gsc::Host::get_field(host, cx, e, origin) {
                    Value::Vector(v) if playing => Some(glam::Vec3::from(v)),
                    _ => None,
                }
            })
            .collect();
        // The largest of each item's nearest squared distance (1e12 with no
        // one playing), the first slot on a tie (0x80912e9).
        let mut best: Option<(usize, f32)> = None;
        for k in 0..n {
            let Some(e) = host.cod4().dropped_weapons[k] else {
                continue;
            };
            let Some(it) = host.cod4().items.iter().find(|i| i.id == e) else {
                continue;
            };
            let avoid = host
                .cod4()
                .table
                .get(it.weapon as usize)
                .is_some_and(|d| d.avoid_drop_cleanup);
            if Some(e) == taking || avoid {
                continue;
            }
            let near = players
                .iter()
                .map(|p| it.origin.distance_squared(*p))
                .fold(999_998_029_824.0f32, f32::min);
            if best.is_none_or(|(_, d)| near > d) {
                best = Some((k, near));
            }
        }
        let k = best.map_or_else(
            || {
                log::warn!(
                    "Could not find a suitable weapon entity to free out of {n} possible.  \
                     Using index zero."
                );
                0
            },
            |(k, _)| k,
        );
        if let Some(e) = host.cod4().dropped_weapons[k] {
            host.cod4_mut().items.retain(|i| i.id != e);
            host.free_entity(e);
        }
        k
    });
    host.cod4_mut().dropped_weapons[slot] = Some(id);
}

/// `item itemWeaponSetAmmo(clip, stock [, alt])` (0x80c4c96): the counts ammo slot `alt` hands its
/// taker, the clip capped at `clipSize`.
fn item_weapon_set_ammo(host: &mut GameHost, _: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let Some(Target::Entity(id)) = recv else {
        return Ok(Value::Undefined);
    };
    let (clip, stock) = (
        int(args.first(), "expected a number")?,
        int(args.get(1), "expected a number")?,
    );
    if clip < 0 || stock < 0 {
        return Err(ErrorKind::Custom("Ammo count must not be negative".into()));
    }
    let alt = match args.get(2) {
        None => 0,
        Some(v) => int(Some(v), "expected a number")?,
    };
    if !(0..=1).contains(&alt) {
        // The bound tested is 1; the line names the slot count (0x80c4da1).
        return Err(ErrorKind::Custom(
            "Value out of range.  Allowed values: 0 to 2".into(),
        ));
    }
    let c4 = host.cod4_mut();
    let Some(it) = c4.items.iter_mut().find(|i| i.id == id) else {
        return Ok(Value::Undefined);
    };
    let (weapon, slot_clip, slot_stock) = if alt == 0 {
        (it.weapon, &mut it.clip, &mut it.stock)
    } else {
        (it.alt.weapon, &mut it.alt.clip, &mut it.alt.stock)
    };
    if let Some(d) = c4.table.get(weapon as usize).filter(|_| weapon != 0) {
        *slot_stock = stock;
        *slot_clip = clip.min(d.clip_size);
    }
    Ok(Value::Undefined)
}

/// `self anyAmmoForWeaponModes(name)`: rounds in the clip or the reserve
/// of the weapon or its alt.
fn any_ammo_for_weapon_modes(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let Some(weapon) = weapon_arg(host, cx, args.first())? else {
        return Ok(Value::Int(0));
    };
    let any = with_loadout(host, slot, |l, t| {
        let mut w = weapon;
        for _ in 0..4 {
            let Some(d) = t.get(w) else { break };
            if l.ammoclip[d.clip_slot] > 0 || l.ammo[d.ammo_slot] > 0 {
                return true;
            }
            w = d.alt;
            if w == 0 || w == weapon {
                break;
            }
        }
        false
    });
    Ok(Value::Int(i32::from(any)))
}

/// `self isOnLadder()` (0x80c5040): `pm_flags`' ladder bit as the last cmd left it.
fn is_on_ladder(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let pm = host.cod4().clients[slot].pm_flags;
    Ok(Value::Int(i32::from(
        pm & vcod_cod4::pmove::pmf::LADDER != 0,
    )))
}

/// `self isMantling()` (0x80c4fc8): `pm_flags`' mantle bit as the last cmd
/// left it.
fn is_mantling(host: &mut GameHost, _: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    let slot = client_receiver(host, recv)?.index();
    let pm = host.cod4().clients[slot].pm_flags;
    Ok(Value::Int(i32::from(
        pm & vcod_cod4::pmove::pmf::MANTLE != 0,
    )))
}

/// `self getStance()` (0x80c42d2): `"prone"` under `pm_flags` 0x1, else
/// `"crouch"` under 0x2, else `"stand"`, as the last cmd left them.
fn get_stance(host: &mut GameHost, cx: &mut Cx, recv: Recv, _: &[Value]) -> Ret {
    use vcod_cod4::pmove::pmf;
    let slot = client_receiver(host, recv)?.index();
    let pm = host.cod4().clients[slot].pm_flags;
    let stance = if pm & pmf::PRONE != 0 {
        "prone"
    } else if pm & pmf::DUCKED != 0 {
        "crouch"
    } else {
        "stand"
    };
    Ok(Value::String(cx.intern_exact(stance)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pm_flags` 0x4.
    #[test]
    fn is_mantling_reads_the_mantle_bit() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD4, vec![String::new(); 2048]);
        vm.with_cx(|cx| {
            host.connect_client(cx, 0, "a").unwrap();
            let me = Some(Target::Entity(host.ents.handle(0).unwrap()));
            host.cod4_mut().clients[0].pm_flags = vcod_cod4::pmove::pmf::MANTLE;
            assert_eq!(is_mantling(&mut host, cx, me, &[]), Ok(Value::Int(1)));
            assert_eq!(is_on_ladder(&mut host, cx, me, &[]), Ok(Value::Int(0)));
            host.cod4_mut().clients[0].pm_flags = vcod_cod4::pmove::pmf::LADDER;
            assert_eq!(is_mantling(&mut host, cx, me, &[]), Ok(Value::Int(0)));
            assert_eq!(is_on_ladder(&mut host, cx, me, &[]), Ok(Value::Int(1)));
        });
    }

    fn item(host: &mut GameHost, cx: &mut Cx, x: f32) -> EntId {
        let id = host.ents.spawn(cx).unwrap();
        host.cod4_mut().items.push(Item4 {
            id,
            weapon: 27,
            model: 0,
            owner: 64,
            clear_owner_at: 0,
            tr_type: 0,
            start_ms: 0,
            duration_ms: 0,
            base: glam::Vec3::new(x, 0.0, 0.0),
            delta: glam::Vec3::ZERO,
            origin: glam::Vec3::new(x, 0.0, 0.0),
            angles: glam::Vec3::ZERO,
            ground: 0,
            clip: 0,
            stock: 0,
            alt: Default::default(),
        });
        id
    }

    /// An m16 (clip 30) with a launcher alt (clip 1) on the host's table.
    fn m16_with_alt(host: &mut GameHost) -> (usize, usize) {
        use crate::game::cod4::weapons::WeaponDef4;
        let def = |name: &str, clip| WeaponDef4 {
            name: name.into(),
            ammo_name: name.into(),
            clip_name: name.into(),
            max_ammo: 90,
            clip_size: clip,
            ..Default::default()
        };
        let t = &mut host.cod4_mut().table;
        let m16 = t.register(WeaponDef4 {
            alt_name: Some("gl_m16".into()),
            ..def("m16", 30)
        });
        (m16, t.register(def("gl_m16", 1)))
    }

    /// 0x80c4c96.
    #[test]
    fn item_weapon_set_ammo_fills_the_alt_slot() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD4, vec![String::new(); 2048]);
        vm.with_cx(|cx| {
            let (m16, gl) = m16_with_alt(&mut host);
            let id = item(&mut host, cx, 0.0);
            let it = host.cod4_mut().items.last_mut().unwrap();
            it.weapon = m16 as u32;
            it.alt.weapon = gl as u32;
            let me = Some(Target::Entity(id));
            let set = |host: &mut GameHost, cx: &mut Cx, a: &[i32]| {
                let args: Vec<Value> = a.iter().map(|&v| Value::Int(v)).collect();
                item_weapon_set_ammo(host, cx, me, &args)
            };
            assert!(set(&mut host, cx, &[40, 60]).is_ok());
            assert!(set(&mut host, cx, &[3, 2, 1]).is_ok());
            assert!(set(&mut host, cx, &[1, 1, 2]).is_err());
            assert!(set(&mut host, cx, &[-1, 0]).is_err());
            let it = host.cod4().items.last().unwrap();
            assert_eq!((it.clip, it.stock), (30, 60));
            assert_eq!((it.alt.clip, it.alt.stock), (1, 2));
        });
    }

    /// 0x809171b..0x8091825.
    #[test]
    fn a_drop_carries_the_alt_modes_rounds() {
        let mut host = GameHost::new(&crate::game::profile::COD4, vec![String::new(); 2048]);
        let (m16, gl) = m16_with_alt(&mut host);
        let c4 = host.cod4_mut();
        let table = std::mem::take(&mut c4.table);
        let l = &mut c4.clients[0].loadout;
        l.give(&table, m16, 0);
        let (d, a) = (&table.defs[m16], &table.defs[gl]);
        (l.ammoclip[d.clip_slot], l.ammo[d.ammo_slot]) = (12, 60);
        (l.ammoclip[a.clip_slot], l.ammo[a.ammo_slot]) = (1, 2);
        c4.table = table;
        let alt = AltAmmo {
            weapon: gl as u32,
            clip: 1,
            stock: 2,
        };
        assert_eq!(dropped_ammo(&host, 0, m16), ((12, 60), alt));
    }

    /// cod4-combat.md 6.1; none plays, so every item ties.
    #[test]
    fn a_full_dropped_weapons_list_frees_one_for_the_new_item() {
        let Some(mut rt) = crate::game::cod4::boot::booted_for_test() else {
            return;
        };
        rt.with_host(|host, cx| {
            host.cvars.set("g_maxDroppedWeapons", "2");
            let a = item(host, cx, 0.0);
            hold_dropped(host, cx, a, None);
            let b = item(host, cx, 100.0);
            hold_dropped(host, cx, b, None);
            assert_eq!(host.cod4().dropped_weapons[..3], [Some(a), Some(b), None]);
            let c = item(host, cx, 200.0);
            hold_dropped(host, cx, c, None);
            assert!(host.ents.get(a).is_none(), "the first item freed");
            assert!(host.cod4().items.iter().all(|i| i.id != a));
            assert_eq!(host.cod4().dropped_weapons[..2], [Some(c), Some(b)]);
            // A swap picking `c` up drops `d`: `b` goes instead.
            let d = item(host, cx, 300.0);
            hold_dropped(host, cx, d, Some(c));
            assert!(host.ents.get(b).is_none() && host.ents.get(c).is_some());
            assert_eq!(host.cod4().dropped_weapons[..2], [Some(c), Some(d)]);
            // A slot whose item went (picked up) is empty again.
            host.cod4_mut().items.retain(|i| i.id != c);
            let e = item(host, cx, 400.0);
            hold_dropped(host, cx, e, None);
            assert!(host.ents.get(d).is_some());
            assert_eq!(host.cod4().dropped_weapons[..2], [Some(e), Some(d)]);
        });
    }
}
