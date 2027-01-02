//! United Offensive's vehicles on the server: the definition files, the
//! 64-slot pool, spawn, seats, the drive step, the guns and the damage
//! (docs/research/coduo-vehicles.md, "The server"). Addresses are
//! `game.mp.uo.i386.so`'s.

pub mod die;
pub mod fire;
pub mod info;
pub mod physics;
pub mod seat;
pub mod think;

use crate::configstrings::CsRange;
use crate::game::host::{ENTITYNUM_NONE, GameHost};
use crate::game::slot::ClientSlot;
use info::{VehicleInfo, VehicleInfos};
use std::collections::HashMap;
use vcod_common::fguard;
use vcod_common::net::flags::SOLID_BMODEL;
use vcod_common::net::msg::EsField;
use vcod_gsc::{Cx, EntId, ErrorKind, Host, Value};
// Both trajectories' type on a vehicle.
use vcod_common::net::trajectory::TR_INTERPOLATE;

/// The pool `G_SpawnVehicle` (0x8abfd) takes a slot of; past it retail's
/// `Com_Error "Hit max vehicle count"`.
pub const MAX_VEHICLES: usize = 64;
/// Seats 1..6: 1 the driver, 2 the gunner, 3.. passengers.
pub const MAX_SEATS: usize = 6;
/// `r.contents` at spawn (0x7c935), plus [`CONTENTS_USABLE`] under
/// spawnflag 1; a collmap's pairing makes it `0x800000 | 0x200000`.
pub const CONTENTS_VEHICLE: i32 = 0x2080;
pub const CONTENTS_USABLE: i32 = 0x0020_0000;
/// The bit a collmap's pairing adds, which the collision probes' mask
/// carries to meet another vehicle.
pub const CONTENTS_COLLMAP_BIT: i32 = 0x0080_0000;
pub const CONTENTS_COLLMAP: i32 = CONTENTS_COLLMAP_BIT | CONTENTS_USABLE;
/// `Scr_Vehicle_Init`'s first think, 50 ms after the spawn.
pub const THINK_MS: i32 = 50;

/// What the vehicle entity carries on the wire beyond its pose
/// (docs/research/coduo-vehicles.md 9, as the cgame reads it; 10.4 and
/// 11.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleWire {
    /// Turret pitch and yaw off the hull, the gunner's pitch.
    pub angles2: [f32; 3],
    /// Packed body pitch (an int 0..255), the gunner's yaw, packed roll.
    pub origin2: [f32; 3],
    pub leanf: f32,
    /// The travel clock; the wire keeps 16 bits.
    pub time: i32,
    /// `trunc(1000 * suspensionTravel)`; the wire keeps 6 bits.
    pub time2: i32,
    /// The seat mask, bit n for seat n.
    pub anim_movetype: i32,
    /// The driver's entity number, 1023 with none.
    pub other: i32,
    /// UO raw 0x100000 while driven, in vcod's 1.1 layout.
    pub driven_flag: bool,
    pub head_icon: [i32; 2],
    pub loop_sound: i32,
    /// `fTorsoPitch`, `fWaistPitch`: the gunner's vertical spans, written at
    /// every seat link.
    pub torso_pitch: f32,
    pub waist_pitch: f32,
    /// `s.weapon`: the turret weapon at spawn, the gun that fired last.
    pub weapon: i32,
}

impl Default for VehicleWire {
    fn default() -> Self {
        VehicleWire {
            angles2: [0.0; 3],
            origin2: [127.0, 0.0, 127.0],
            leanf: 0.0,
            time: 0,
            time2: 0,
            anim_movetype: 0,
            other: ENTITYNUM_NONE,
            driven_flag: false,
            head_icon: [0; 2],
            loop_sound: 0,
            torso_pitch: 0.0,
            waist_pitch: 0.0,
            weapon: 0,
        }
    }
}

/// Where the vehicle stands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub origin: [f32; 3],
    pub angles: [f32; 3],
}

/// The three guns' timers and the two MGs' heat (`rec+0x240..0x268`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Guns {
    /// Main, alt and gunner fire timers in ms, 50 off a think.
    pub timers: [i32; 3],
    /// Alt and gunner heat, 0..
    pub heat: [f32; 2],
    pub overheating: [bool; 2],
    /// `rec+0x2e4`/`0x2f0`: the MG loops' hold, ms.
    pub loop_hold: [i32; 2],
}

/// Which gun a fire call or a notify is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gun {
    Main,
    Alt,
    Gunner,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TurretTarget {
    Point([f32; 3]),
    Entity(EntId, [f32; 3]),
}

/// `joltBody(point, force, speedFrac, decel)` (0x8e5dc) as asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Jolt {
    pub from: [f32; 3],
    pub force: f32,
    pub speed_frac: f32,
    pub decel: f32,
}

/// One live vehicle: the pool slot's record.
#[derive(Clone)]
pub struct Vehicle {
    /// The pool slot, also `s.attackerEntityNum`.
    pub slot: usize,
    /// Into [`Vehicles::infos`].
    pub info: usize,
    /// The BSP block it spawned from, for `spawnDuplicate`
    /// (`G_BackupSpawnVars` 0x7a3d7).
    pub spawn_vars: Vec<(String, String)>,
    /// The four sound-blend entities `fn_7cebf` spawns: idle, engine and two
    /// for the guns' loops.
    pub blends: [Option<EntId>; 4],
    /// Each blend's `G_SetSoundBlend` state: the two aliases and the
    /// crossfade, `None` unlinked.
    pub sound_blends: [Option<(i32, i32, f32)>; 4],
    /// `rec+0x234`: the hint string's slot (configstring 1365 + n).
    pub hint_string: i32,
    pub seats: [Option<usize>; MAX_SEATS + 1],
    /// `ent+0x17e` 2: a player drives it, so it steps from
    /// `G_VehicleClientThink` every frame.
    pub driven: bool,
    /// The paired `script_vehicle_collmap`'s inline model, `s.index`.
    pub collmap: Option<u32>,
    /// `r.contents`.
    pub contents: i32,
    /// The weapon indices of the three guns, 0 for none.
    pub weapons: [usize; 3],
    /// The alt and gunner weapons' `loopFireSound`/`stopFireSound` aliases
    /// (`rec+0x2dc`, `0x2e0`, `0x2e8`, `0x2ec`).
    pub gun_sounds: [i32; 4],
    pub wire: VehicleWire,
    /// The wire fields as the last think found them: what the frame's
    /// first tag query posed the DObj with.
    pub posed_wire: VehicleWire,
    /// `r.currentOrigin` and `r.currentAngles`.
    pub pose: Pose,
    /// The record's physics and the entity fields the step owns
    /// (`physics`).
    pub phys: physics::Physics,
    pub guns: Guns,
    /// `ent+0x1f0`, the hull's forward speed's size; `rec+0xf4`'s x signed
    /// (what `vehMotion` reads), and the world velocity.
    pub speed: f32,
    pub forward_speed: f32,
    pub velocity: [f32; 3],
    /// `rec+0x390`: a driverless tank coasts on its last input until then.
    pub coast_until: i32,
    /// The driver's UO `eFlags` 0x200000 (the view turns with the hull),
    /// as the step left it.
    pub hull_view: bool,
    /// `rec+0x2c0`: `startEngineSound`/`stopEngineSound`.
    pub engine_on: bool,
    /// `rec+0x250`: `addVehicleToCompass`.
    pub on_compass: bool,
    /// `rec+0x284..0x2a0`: a script target for the turret
    /// (`setTurretTargetVec`/`Ent`), which a driver's aim overwrites.
    pub target: Option<TurretTarget>,
    /// `rec+0x28c`: where the driver's view meets the world, as the last
    /// think's reader found it; `None` with no driver.
    pub aim_point: Option<[f32; 3]>,
    /// `rec+0x270`: the last think's reader found the world between
    /// `tag_barrel` and `tag_flash`, so the guns fire straight from the
    /// barrel's root (`fire::prepare`).
    pub barrel_blocked: bool,
    /// `joltBody` calls not yet taken by the step.
    pub jolts: Vec<Jolt>,
    /// `nextthink`, and whether `Scr_Vehicle_Init` has run.
    pub next_think: i32,
    pub initialized: bool,
    /// Its health, once the script set it, ran out and its `death` went to
    /// the script: the hull burns until `_tankeffects_gmi`'s second blast
    /// deletes it (coduo-vehicles.md 15.2), what bots keep clear of.
    pub dead: bool,
    /// `takedamage` (+0x17d): set by the spawn (0x7c935), written by
    /// `setTakeDamage`; `G_Damage` and `G_RadiusDamage` skip a vehicle
    /// without it (coduo-vehicles.md 13).
    pub takedamage: bool,
    /// Its collision under the hull controls the last trace found
    /// ([`seat::hull_collision`]).
    pub hull: Option<std::sync::Arc<seat::HullCollision>>,
}

/// The level's vehicles: the files, the pool and each live vehicle.
#[derive(Clone)]
pub struct Vehicles {
    pub infos: VehicleInfos,
    pub slots: [Option<EntId>; MAX_VEHICLES],
    pub live: HashMap<EntId, Vehicle>,
    /// `freeVehicle`'s corpses by their new handle: the record as the free
    /// left it, for the wire and the collmap (section 17).
    pub corpses: HashMap<EntId, Vehicle>,
    /// `fireTurret`, `fireAltTurret` and `fireGunner` calls on a bullet gun
    /// this frame, for the server to trace (it holds the bodies); a shell
    /// gun fires inside the call (`fire::launch_shell`).
    pub fire_ops: Vec<(EntId, Gun)>,
    /// Vehicles whose health ran out outside a builtin, for
    /// `Scr_Vehicle_Die` ([`die::drain`]).
    pub deaths: Vec<die::Death>,
    /// The deaths whose riders are being walked, innermost last.
    pub dying: Vec<die::Walk>,
    /// The walk's unlink notifies, for whichever context runs it to raise.
    pub die_notifies: Vec<(EntId, &'static str, Vec<Value>)>,
    /// A rider the walk put out, by slot: his origin under `G_SetOrigin`'s
    /// lift (`ps.origin`), until the next mirror of his origin.
    pub lifted: HashMap<usize, [f32; 3]>,
    /// Riders put out where they sat whose entity state still carries the
    /// seat bit, until their next end frame's mirror.
    pub stale_seated: std::collections::HashSet<usize>,
    /// Bodies the steps struck this frame, for the server to push
    /// (`VEH_PlayerCollision`).
    pub strikes: Vec<(EntId, physics::ClientStrike)>,
    /// When each client was last run over (`client+0x4728`).
    pub crushed: HashMap<usize, i32>,
    /// Each rider's seat clocks, by client slot.
    pub riders: HashMap<usize, seat::RiderClock>,
    /// What seat changes this cmd did to the players' sims.
    pub seat_ops: Vec<seat::SeatOp>,
    /// The gunners whose MG is overheated (`pm_flags` 0x800000).
    pub overheated_gunners: Vec<usize>,
    /// Each vehicle model's skeleton and collision, for its tags and the
    /// locational trace.
    pub rigs: HashMap<String, Option<std::sync::Arc<seat::Rig>>>,
    /// Stuck kills landed since the level loaded, for the bot gates.
    pub stuck_kills: u32,
    /// Each step's record as its think's drive left it, while a test
    /// keeps one (`Server::test_log_vehicle_thinks`).
    pub think_log: Option<Vec<ThinkLog>>,
}

/// One think's record, where `tools/re/gdb_vehicle.py` reads retail's.
#[derive(Clone, Copy, Debug)]
pub struct ThinkLog {
    pub entity: u32,
    pub time: i32,
    pub state: physics::State,
    pub jolt: physics::Jolt,
}

impl Default for Vehicles {
    fn default() -> Self {
        Vehicles {
            infos: VehicleInfos::default(),
            slots: [None; MAX_VEHICLES],
            live: HashMap::new(),
            corpses: HashMap::new(),
            fire_ops: Vec::new(),
            deaths: Vec::new(),
            dying: Vec::new(),
            die_notifies: Vec::new(),
            lifted: HashMap::new(),
            stale_seated: std::collections::HashSet::new(),
            riders: HashMap::new(),
            strikes: Vec::new(),
            crushed: HashMap::new(),
            overheated_gunners: Vec::new(),
            seat_ops: Vec::new(),
            rigs: HashMap::new(),
            stuck_kills: 0,
            think_log: None,
        }
    }
}

impl Vehicles {
    /// Drops the seat ops pending for `slot` alone: a spawn or a disconnect
    /// settles that client's seat itself, and the other riders' ops still
    /// land.
    pub fn drop_seat_ops(&mut self, slot: usize) {
        self.seat_ops.retain(|op| op.slot() != slot);
    }

    pub fn info_of(&self, v: &Vehicle) -> &std::rc::Rc<VehicleInfo> {
        &self.infos.list[v.info]
    }

    /// The vehicle entities in pool-slot order.
    pub fn in_slot_order(&self) -> Vec<EntId> {
        self.slots.iter().flatten().copied().collect()
    }

    /// The vehicle `slot`'s client sits in, and the seat.
    pub fn seat_of(&self, client: usize) -> Option<(EntId, usize)> {
        self.live.iter().find_map(|(&id, v)| {
            (1..=MAX_SEATS)
                .find(|&s| v.seats[s] == Some(client))
                .map(|s| (id, s))
        })
    }

    /// The slots of every vehicle's riders.
    pub fn seated(&self) -> Vec<usize> {
        self.live
            .values()
            .flat_map(|v| v.seats.iter().flatten().copied())
            .collect()
    }

    /// The slots that drive a tank: no round from outside reaches one
    /// ([`Self::occupant_damage`]), and the engine sends his body to nobody
    /// (section 11.4).
    pub fn tank_drivers(&self) -> Vec<usize> {
        self.live
            .values()
            .filter(|v| self.info_of(v).kind == info::KIND_TANK)
            .filter_map(|v| v.seats[1])
            .collect()
    }

    /// `G_DamageClient`'s rider branch (0x4fd4b) for `client`, out of every
    /// seat `Some(damage)`: [`rider_damage`].
    pub fn occupant_damage(
        &self,
        client: usize,
        inflictor: Option<EntId>,
        damage: i32,
        dflags: i32,
    ) -> Option<i32> {
        let Some((veh, seat)) = self.seat_of(client) else {
            return Some(damage);
        };
        let kind = self.info_of(&self.live[&veh]).kind;
        rider_damage(kind, seat, veh, inflictor, damage, dflags)
    }
}

/// `G_DamageClient`'s rider branch (0x4fd4b; coduo-vehicles.md 13): a blast is scaled, then a
/// tank's driver takes only what his own tank deals (`G_IsVehicleOccupantInvulnerable` 0x8b96b) or
/// what has no inflictor. `None` when the hit is dropped.
pub fn rider_damage(
    kind: i32,
    seat: usize,
    veh: EntId,
    inflictor: Option<EntId>,
    damage: i32,
    dflags: i32,
) -> Option<i32> {
    let mut damage = damage;
    if dflags & crate::game::combat::DFLAG_RADIUS != 0 {
        // x87 under a 0xc00 control word: the f32 scale times the damage,
        // truncated.
        damage = (f64::from(occupant_radius_scale(kind)) * f64::from(damage)).trunc() as i32;
    }
    if kind == info::KIND_TANK && seat == 1 && inflictor.is_some_and(|i| i != veh) {
        return None;
    }
    Some(damage)
}

/// `G_ParseScrVehicleInfo` at the top of `G_InitGame` (0x586cf): the files,
/// then their aliases ahead of every other alias of the level. United
/// Offensive only.
pub fn load_level(host: &mut GameHost) {
    if !host.profile.vehicles {
        return;
    }
    let Some(fs) = host.fs.clone() else {
        return;
    };
    let mut infos = VehicleInfos::load(&fs);
    infos.register_sounds(|alias| sound_alias(host, alias));
    host.vehicles = Vehicles {
        infos,
        // A restart's, carried (`ModelCaches`).
        rigs: std::mem::take(&mut host.vehicles.rigs),
        ..Vehicles::default()
    };
}

/// `G_SoundAliasIndex`: the alias's number, 0 when the block is full.
fn sound_alias(host: &mut GameHost, alias: &str) -> i32 {
    match host
        .allocators
        .index(&mut host.configstrings, CsRange::SoundAlias, alias)
    {
        Ok(slot) => (slot - host.allocators.layout().sounds()) as i32,
        Err(e) => {
            log::warn!("vehicle sound alias {alias:?} not indexed: {e:?}");
            0
        }
    }
}

fn field_string(host: &mut GameHost, cx: &mut Cx, id: EntId, name: &str) -> String {
    let atom = cx.intern_folded(name);
    match host.get_field(cx, id, atom) {
        Value::String(s) => cx.resolve(s).to_string(),
        _ => String::new(),
    }
}

pub(crate) fn set_field(host: &mut GameHost, cx: &mut Cx, id: EntId, name: &str, v: Value) {
    let atom = cx.intern_folded(name);
    if let Err(e) = host.set_field(cx, id, atom, v) {
        log::warn!("vehicle {}: {name}: {e:?}", id.0);
    }
}

/// `BG_GetWeaponIndexForName`: case-insensitive, 0 for none.
fn weapon_index(host: &GameHost, name: &str) -> usize {
    if name.is_empty() {
        return 0;
    }
    host.defs
        .weapon_index(&name.to_ascii_lowercase())
        .unwrap_or(0)
}

/// `SP_script_vehicle` (0x8dec6) on an entity whose fields are parsed. `spawn_vars` is the BSP
/// block, or the backup a `spawnDuplicate` restores. The collmap pairs here only after load:
/// [`pair_collmaps`] runs once for the BSP pass.
pub fn spawn(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    spawn_vars: Vec<(String, String)>,
    loading: bool,
) -> Result<(), ErrorKind> {
    // `SP_script_vehicle`'s `G_SpawnFloat("delay", g_vehicleBurnTime)`
    // (game.mp.uo 0x9dec6): the first `strcmp` copy over the field pass's.
    let delay = match vcod_common::bsp::spawn_string(&spawn_vars, "delay") {
        Some(v) => crate::game::builtins::cvar::atof(v),
        None => host.cvars.float("g_vehicleBurnTime"),
    };
    set_field(host, cx, id, "delay", Value::Float(delay));
    let vehicletype = field_string(host, cx, id, "vehicletype");
    let Some(slot) = host.vehicles.slots.iter().position(Option::is_none) else {
        log::error!("Hit max vehicle count [{MAX_VEHICLES}]");
        return Ok(());
    };
    let Some(info_index) = host.vehicles.infos.find(&vehicletype) else {
        let targetname = field_string(host, cx, id, "targetname");
        log::error!("Can't find info for script vehicle [{targetname}]");
        return Ok(());
    };
    let info = host.vehicles.infos.list[info_index].clone();
    let spawnflags = vcod_common::bsp::field_value(&spawn_vars, "spawnflags")
        .map_or(0, crate::game::builtins::cvar::atoi);
    let weapons = [
        weapon_index(host, &info.turret_weapon),
        weapon_index(host, &info.turret_alt_weapon),
        weapon_index(host, &info.gunner_weapon),
    ];
    let contents = CONTENTS_VEHICLE
        | if spawnflags & 1 != 0 {
            CONTENTS_USABLE
        } else {
            0
        };
    // `RegisterItem` on the three guns: their models, nothing else.
    for w in [
        &info.turret_weapon,
        &info.turret_alt_weapon,
        &info.gunner_weapon,
    ] {
        if !w.is_empty() {
            host.register_item(&w.to_ascii_lowercase())?;
        }
    }
    let hint_string = crate::configstrings::hint_string_alloc(
        &mut host.configstrings,
        host.allocators.layout(),
        &info.use_hint_string,
    )
    .unwrap_or(-1);
    // B1 and B2 only with both of their aliases, B3 and B4 always (the
    // test on those two is a null check that never fires, 0x7d1e4).
    let mut blends = [None; 4];
    let wanted = [
        info.sound_index[0] != 0 && info.sound_index[1] != 0,
        info.sound_index[2] != 0 && info.sound_index[3] != 0,
        true,
        true,
    ];
    for (b, want) in blends.iter_mut().zip(wanted) {
        if want {
            match host.ents.spawn(cx) {
                // Its broadcast flag never reaches the cull: the snapshot builder tests a blend as
                // its vehicle (`crate::game::wire::sound_blend_vehicle`).
                Ok(e) => *b = Some(e),
                Err(err) => log::error!("vehicle sound blend: {err:?}"),
            }
        }
    }
    let mut gun_sounds = [0; 4];
    for (k, w) in [weapons[1], weapons[2]].into_iter().enumerate() {
        let Some(def) = host.weapons.get(w).cloned() else {
            continue;
        };
        for (j, alias) in [&def.sounds.loop_fire, &def.sounds.stop_fire]
            .into_iter()
            .enumerate()
        {
            if let Some(a) = alias.as_deref().filter(|a| !a.is_empty()) {
                gun_sounds[k * 2 + j] = sound_alias(host, a);
            }
        }
    }
    let wire = VehicleWire {
        weapon: weapons[0] as i32,
        ..VehicleWire::default()
    };
    let pose = Pose {
        origin: host.vec_field(cx, id, "origin").to_array(),
        angles: host.vec_field(cx, id, "angles").to_array(),
    };
    let model_name = field_string(host, cx, id, "model");
    // Parses the mesh here, not in the frame of the first trace or rider.
    seat::rig(host, &model_name);
    let phys = physics::Physics::spawn(
        pose.origin.into(),
        pose.angles.into(),
        vehicle_model(host, &model_name),
    );
    host.vehicles.slots[slot] = Some(id);
    host.vehicles.live.insert(
        id,
        Vehicle {
            slot,
            info: info_index,
            spawn_vars,
            blends,
            // `fn_7cebf` links each blend as it spawns it, silent; only the
            // think's `G_SetSoundBlend` unlinks one (0x87480).
            sound_blends: blends.map(|b| b.map(|_| (0, 0, 0.0))),
            hint_string,
            seats: [None; MAX_SEATS + 1],
            driven: false,
            collmap: None,
            contents,
            weapons,
            gun_sounds,
            wire,
            posed_wire: wire,
            pose,
            phys,
            guns: Guns::default(),
            speed: 0.0,
            forward_speed: 0.0,
            velocity: [0.0; 3],
            coast_until: 0,
            hull_view: true,
            engine_on: true,
            on_compass: false,
            target: None,
            jolts: Vec::new(),
            aim_point: None,
            barrel_blocked: false,
            next_think: host.level_time_ms + THINK_MS,
            initialized: false,
            dead: false,
            takedamage: true,
            hull: None,
        },
    );
    if !loading {
        pair_collmap(host, cx, id);
    }
    link(host, cx, id);
    Ok(())
}

#[cfg(test)]
impl Vehicle {
    /// A bare record in pool slot `slot`, for a test that needs only a live
    /// vehicle.
    pub fn for_test(slot: usize) -> Vehicle {
        Vehicle {
            slot,
            info: 0,
            spawn_vars: Vec::new(),
            blends: [None; 4],
            sound_blends: [None; 4],
            hint_string: 0,
            seats: [None; MAX_SEATS + 1],
            driven: false,
            collmap: None,
            contents: 0,
            weapons: [0; 3],
            gun_sounds: [0; 4],
            wire: VehicleWire::default(),
            posed_wire: VehicleWire::default(),
            pose: Pose::default(),
            phys: physics::Physics::spawn(
                glam::Vec3::ZERO,
                glam::Vec3::ZERO,
                physics::VehicleModel::default(),
            ),
            guns: Guns::default(),
            speed: 0.0,
            forward_speed: 0.0,
            velocity: [0.0; 3],
            coast_until: 0,
            hull_view: true,
            engine_on: true,
            on_compass: false,
            target: None,
            aim_point: None,
            barrel_blocked: false,
            jolts: Vec::new(),
            next_think: 0,
            initialized: false,
            dead: false,
            takedamage: true,
            hull: None,
        }
    }
}

/// `setModel` on a vehicle: the suspension reads the wheel tags off the
/// DObj every step (0x7c488), so a jeep's wreck settles on its death
/// model's wheels (coduo-vehicles.md 17.6).
pub(crate) fn model_changed(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    if !host.vehicles.live.contains_key(&id) {
        return;
    }
    let name = field_string(host, cx, id, "model");
    let model = vehicle_model(host, &name);
    if let Some(v) = host.vehicles.live.get_mut(&id) {
        v.phys.model = model;
    }
}

/// The wheel and gun tags the step reads off the vehicle's model.
fn vehicle_model(host: &mut GameHost, model: &str) -> physics::VehicleModel {
    let Some(fs) = host.fs.clone() else {
        return physics::VehicleModel::default();
    };
    let name = model.replace('\\', "/");
    let name = name.trim_start_matches("xmodel/");
    match vcod_common::model::load_bones(&*fs, name) {
        Ok(bones) => physics::VehicleModel::from_bones(&bones),
        Err(e) => {
            log::warn!("vehicle model {name}: {e}");
            physics::VehicleModel::default()
        }
    }
}

/// Every linked vehicle's collision as a trace meets it, posed by the controls just before the clip
/// (`coduo_lnxded` 0x809a72a; coduo-vehicles.md 13). A driven one is owned by its driver.
pub fn placed_models(host: &mut GameHost, cx: &mut Cx) -> Vec<crate::game::combat::PlacedModel> {
    let mut out = Vec::new();
    for id in host.vehicles.in_slot_order() {
        // A wreck's `setContents(0)` before its blast takes it out (coduo-vehicles.md 15.2).
        if host
            .ents
            .get(id)
            .is_none_or(|e| e.unlinked || e.link.as_ref().is_some_and(|l| l.contents == 0))
        {
            continue;
        }
        let Some((origin, rot, hull)) = seat::hull_collision(host, cx, id) else {
            continue;
        };
        let v = &host.vehicles.live[&id];
        let (owner, takes_damage) = (v.seats[1].map(|s| s as u32), v.takedamage);
        let model = seat::model_name(host, cx, id);
        let bounds = host
            .model_bounds_of(&model)
            .map(|(lo, hi)| (glam::Vec3::from(lo), glam::Vec3::from(hi)));
        out.push(crate::game::combat::PlacedModel {
            id,
            origin,
            axis: glam::Mat3::from_quat(rot),
            mesh: crate::game::combat::ModelMesh::Hull(hull),
            owner,
            takes_damage,
            body: false,
            bounds,
        });
    }
    out
}

/// Files the vehicle in the area tree, where a blast's walk and `verifyPosition` find it: with a
/// collmap its brush model's bounds (a cube of their radius once turned, `coduo_lnxded` 0x8099dee),
/// else the file's box.
pub fn link(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    use crate::game::entity::LinkKind;
    let Some(v) = host.vehicles.live.get(&id) else {
        return;
    };
    let info = host.vehicles.info_of(v);
    let (kind, (mins, maxs)) = match v
        .collmap
        .and_then(|n| host.model_bounds.get(n as usize).copied())
    {
        Some(b) => (LinkKind::Vehicle, b),
        None => (LinkKind::Item, (info.mins, info.maxs)),
    };
    let shape = crate::game::entity::LinkShape {
        kind,
        contents: v.contents,
        mins,
        maxs,
    };
    if host.ents.get(id).is_some_and(|e| e.unlinked) {
        if let Some(e) = host.ents.get_mut(id) {
            e.link = Some(shape);
        }
        return;
    }
    host.link_shaped(cx, id, shape);
}

/// Puts the vehicle's copy of its collmap's brushes where it stands, naming it on their hits. One
/// inline model serves every vehicle of its model (`VEH_SetupCollmap` 0x7d3e2); the collmap entity
/// itself never links.
pub fn pose_collmap(host: &GameHost, id: EntId) {
    let (Some(v), Some(w)) = (host.vehicles.live.get(&id), host.world.as_ref()) else {
        return;
    };
    let Some(n) = v.collmap else {
        return;
    };
    let n = n as usize;
    w.collision.set_model_linked(n, false);
    let linked = host.ents.get(id).is_some_and(|e| !e.unlinked);
    w.collision.set_model_instance(
        id.0,
        n,
        linked.then(|| {
            (
                v.pose.origin.into(),
                v.pose.angles.into(),
                v.contents as u32,
            )
        }),
    );
}

/// `G_SetupScrVehicles` (0x8ab36) after the BSP pass: each vehicle in slot
/// order takes its collmap.
pub fn pair_collmaps(host: &mut GameHost, cx: &mut Cx) {
    for id in host.vehicles.in_slot_order() {
        pair_collmap(host, cx, id);
    }
}

/// `VEH_SetupCollmap` (0x7d3e2): the first `script_vehicle_collmap` whose `targetname` is the
/// vehicle's model name, case folded, gives it its `*N` and [`CONTENTS_COLLMAP`].
pub fn pair_collmap(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    let model = field_string(host, cx, id, "model");
    let ids: Vec<EntId> = host.ents.iter_inuse().map(|(e, _)| e).collect();
    for e in ids {
        if field_string(host, cx, e, "classname") != "script_vehicle_collmap" {
            continue;
        }
        if !field_string(host, cx, e, "targetname").eq_ignore_ascii_case(&model) {
            continue;
        }
        let n = host.ents.get(e).and_then(|g| g.brush_model).unwrap_or(0);
        if n == 0 {
            log::warn!("WARNING: Cannot use empty vehicle collmap for [{model}]");
            return;
        }
        if let Some(v) = host.vehicles.live.get_mut(&id) {
            v.collmap = Some(n);
            v.contents = CONTENTS_COLLMAP;
        }
        pose_collmap(host, id);
        link(host, cx, id);
        return;
    }
}

/// `G_FreeVehicle` (0x8ad7d) ahead of the vehicle's own `G_FreeEntity`:
/// the blend entities go first, in order, then the slot.
pub fn free(host: &mut GameHost, id: EntId) {
    let v = match host.vehicles.corpses.remove(&id) {
        Some(v) => v,
        None => match free_record(host, id) {
            Some(v) => v,
            None => return,
        },
    };
    if let (Some(n), Some(w)) = (v.collmap, host.world.as_ref()) {
        w.collision.set_model_instance(id.0, n as usize, None);
    }
}

/// `G_FreeVehicle`'s record half. Retail leaves the riders on the freed record and faults in their
/// next think; vcod puts each out where he sits, `isInVehicle` still 1 until his end frame
/// (coduo-vehicles.md 17.4.1).
fn free_record(host: &mut GameHost, id: EntId) -> Option<Vehicle> {
    let mut v = host.vehicles.live.remove(&id)?;
    // A corpse keeps the record and is never traced by its hull.
    v.hull = None;
    host.vehicles.slots[v.slot] = None;
    for slot in v.seats.into_iter().flatten() {
        host.vehicles.stale_seated.insert(slot);
        host.vehicles.riders.remove(&slot);
        host.vehicles.seat_ops.push(seat::SeatOp::Exit {
            slot,
            origin: None,
            velocity: None,
        });
    }
    for b in v.blends.into_iter().flatten() {
        host.free_entity(b);
    }
    Some(v)
}

/// `freeVehicle` (0x8e72f; coduo-vehicles.md 17): `death` with no argument, then
/// `Scr_FreeEntityNum`: every handle out goes dead, and the entity stays where it stands with its
/// collmap under a new handle, a `script_vehicle_corpse`.
pub fn free_to_corpse(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    set_field(host, cx, id, "health", Value::Int(0));
    let Some(mut v) = free_record(host, id) else {
        return;
    };
    set_field(host, cx, id, "speed", Value::Float(0.0));
    v.wire.driven_flag = false;
    v.wire.loop_sound = 0;
    if let (Some(e), crate::game::fields::Route::Engine { slot, .. }) = (
        host.ents.get_mut(id),
        crate::game::fields::route_entity("classname"),
    ) {
        e.engine[slot] = Value::String(cx.intern_exact("script_vehicle_corpse"));
    }
    let death = cx.intern_exact("death");
    cx.notify(vcod_gsc::Target::Entity(id), death, Vec::new());
    // These are gentity storage on retail and outlive the object; vcod keeps them with the
    // script's.
    let kept: Vec<(vcod_gsc::Atom, Value)> = ["vehicletype", "capturing", "vehicle_owner"]
        .iter()
        .map(|n| {
            let a = cx.intern_folded(n);
            (a, host.get_field(cx, id, a))
        })
        .collect();
    let Some(new) = host.ents.reissue(cx, id) else {
        return;
    };
    for (a, value) in kept {
        if value != Value::Undefined {
            let _ = host.set_field(cx, new, a, value);
        }
    }
    host.vehicles.corpses.insert(new, v);
}

/// The vehicle entity's own fields on the wire (0x7c935, the think's
/// writes; docs/research/coduo-vehicles.md 12). Its pose rides `pos` and
/// `apos` at `TR_INTERPOLATE`.
pub fn write_wire(host: &GameHost, id: EntId, model: i32, set: &mut dyn FnMut(EsField, i32)) {
    let (v, corpse) = match host.vehicles.live.get(&id) {
        Some(v) => (v, false),
        None => match host.vehicles.corpses.get(&id) {
            Some(v) => (v, true),
            None => return,
        },
    };
    let info = host.vehicles.info_of(v);
    let f = |x: f32| x.to_bits() as i32;
    let et = if corpse {
        vcod_common::net::flags::ET_VEHICLE_CORPSE_V22
    } else {
        vcod_common::net::flags::ET_VEHICLE_V22
    };
    set(EsField::EType, crate::game::wire::ET_RAW | et);
    set(
        EsField::EFlags,
        if v.wire.driven_flag {
            vcod_common::net::flags::EF_IN_VEHICLE_V22
        } else {
            0
        },
    );
    // A corpse stands still: `G_FreeVehicle` zeroes both trTypes.
    if !corpse {
        set(EsField::PosTrType, TR_INTERPOLATE);
        set(EsField::AposTrType, TR_INTERPOLATE);
    }
    set(EsField::Xmodel, model);
    if let Some(n) = v.collmap {
        set(EsField::Index, n as i32);
        set(EsField::Solid, SOLID_BMODEL);
    }
    set(EsField::SurfType, info.kind);
    set(EsField::Weapon, v.wire.weapon);
    set(EsField::AttackerEntityNum, v.slot as i32);
    set(EsField::OtherEntityNum, v.wire.other);
    set(EsField::AnimMovetype, v.wire.anim_movetype);
    set(EsField::Origin2_0, v.wire.origin2[0] as i32);
    set(EsField::Origin2_1, f(v.wire.origin2[1]));
    set(EsField::Origin2_2, v.wire.origin2[2] as i32);
    for (i, a) in v.wire.angles2.iter().enumerate() {
        set(EsField::ANGLES2[i], f(*a));
    }
    set(EsField::Leanf, f(v.wire.leanf));
    set(EsField::Time, v.wire.time);
    set(EsField::Time2, v.wire.time2);
    set(EsField::FTorsoPitch, f(v.wire.torso_pitch));
    set(EsField::FWaistPitch, f(v.wire.waist_pitch));
    set(EsField::IHeadIcon, v.wire.head_icon[0]);
    set(EsField::IHeadIconTeam, v.wire.head_icon[1]);
    set(EsField::LoopSound, v.wire.loop_sound);
}

/// `r.svFlags`-free link state: `unlinkFromWorld` and `linkIntoWorld`.
pub fn set_linked(host: &mut GameHost, cx: &mut Cx, id: EntId, linked: bool) {
    if let Some(e) = host.ents.get_mut(id).filter(|e| e.client.is_none()) {
        e.unlinked = !linked;
    }
    if linked {
        link(host, cx, id);
    } else {
        host.area.unlink(id.0);
    }
    pose_collmap(host, id);
}

/// The weapon an inflictor carries in `s.weapon`, which `G_DamageClient`
/// hands the damage callback: a vehicle's last gun, a player's weapon.
pub fn inflictor_weapon(host: &GameHost, id: Option<EntId>) -> usize {
    let Some(id) = id else {
        return 0;
    };
    if let Some(v) = host.vehicles.live.get(&id) {
        return v.wire.weapon as usize;
    }
    ClientSlot::of_entity(&host.ents, id)
        .and_then(|slot| host.clients.get(slot.index()))
        .map_or(0, |c| c.weapons.current as usize)
}

/// `G_IsVehicleImmune` (0x8b893): bullets need `bulletDamage`, grenades
/// `grenadeDamage`, projectiles and artillery `projectileDamage`; water,
/// explosives and collisions always land; every other means never does.
pub fn immune(info: &VehicleInfo, mod_: &str) -> bool {
    match mod_ {
        "MOD_PISTOL_BULLET" | "MOD_RIFLE_BULLET" => !info.bullet_damage,
        "MOD_GRENADE" | "MOD_GRENADE_SPLASH" => !info.grenade_damage,
        "MOD_PROJECTILE" | "MOD_PROJECTILE_SPLASH" | "MOD_ARTILLERY" | "MOD_ARTILLERY_SPLASH" => {
            !info.projectile_damage
        }
        "MOD_WATER" | "MOD_EXPLOSIVE" | "MOD_COLLISION" => false,
        _ => true,
    }
}

/// `Scr_Vehicle_DamageScale` (0x8ccad): the front, side or rear scale by the hit's direction off
/// the physics pose. A grenade's splash takes its weapon's positive `vehiclescale`
/// (`inflictor_scale`). `maxs` is `r.maxs`.
pub fn damage_scale(
    info: &VehicleInfo,
    origin: [f32; 3],
    angles: [f32; 3],
    maxs: [f32; 3],
    point: [f32; 3],
    mod_: &str,
    inflictor_scale: f32,
) -> f32 {
    let b = match mod_ {
        "MOD_PISTOL_BULLET" | "MOD_RIFLE_BULLET" => 0.01 * info.dmg_scale_bullet,
        _ => 1.0,
    };
    let (dx, dy) = (point[0] - origin[0], point[1] - origin[1]);
    let len = (dx * dx + dy * dy).sqrt();
    let v = if len > 0.0 {
        [dx / len, dy / len]
    } else {
        [0.0, 0.0]
    };
    let [f, l, _] = vcod_common::x87::angles_to_axis(angles.into()).map(|v| v.to_array());
    let fwd = v[0] * f[0] + v[1] * f[1];
    // The axis' second row is the left; only its size is read.
    let right = v[0] * l[0] + v[1] * l[1];
    let forward_wins = fwd.abs() >= right.abs();
    let front_or_back = |d: f32| {
        0.01 * if d < 0.0 {
            info.dmg_scale_behind
        } else {
            info.dmg_scale_front
        }
    };
    match mod_ {
        "MOD_GRENADE_SPLASH" => {
            let b = if inflictor_scale > 0.0 {
                inflictor_scale
            } else {
                1.0
            };
            let under = point[2] - 10.0 < origin[2] + 0.5 * maxs[2]
                && (point[0] - origin[0]).powi(2)
                    + (point[1] - origin[1]).powi(2)
                    + (point[2] - origin[2]).powi(2)
                    < (0.8 * maxs[1]).powi(2);
            if under {
                0.01 * info.dmg_scale_under * b
            } else {
                b
            }
        }
        "MOD_PROJECTILE_SPLASH"
        | "MOD_MORTAR_SPLASH"
        | "MOD_DYNAMITE_SPLASH"
        | "MOD_ARTILLERY_SPLASH" => {
            let (d, a, c) = if forward_wins {
                (fwd, front_or_back(fwd), 0.01 * info.dmg_scale_side)
            } else {
                (right, 0.01 * info.dmg_scale_side, front_or_back(fwd))
            };
            0.7 * ((1.0 - d.abs()) * c + d.abs() * a) * b
        }
        _ => {
            if !forward_wins {
                0.01 * info.dmg_scale_side * b
            } else if fwd >= 0.0 {
                0.01 * info.dmg_scale_front * b
            } else if -fwd >= 20f32.to_radians().cos() {
                0.01 * info.dmg_scale_behind * b
            } else {
                0.01 * info.dmg_scale_side * b
            }
        }
    }
}

/// `G_VehicleOccupantRadiusDamageScale` (0x8ba86): an occupant takes a
/// tenth of a blast, a fifth in artillery.
pub fn occupant_radius_scale(kind: i32) -> f32 {
    if kind == info::KIND_ARTILLERY {
        0.2
    } else {
        0.1
    }
}

/// `G_Damage` (0x4fedb) as `doDamage` reaches it for a vehicle or a player; every other entity goes
/// down `builtins::uo::do_damage`'s arm. A missing attacker is the world for a vehicle and
/// undefined in a player's callback.
pub fn g_damage(
    host: &mut GameHost,
    cx: &mut Cx,
    target: EntId,
    inflictor: Option<EntId>,
    attacker: Option<EntId>,
    point: [f32; 3],
    damage: i32,
    dflags: i32,
    mod_: &str,
) {
    // A player's own origin: a rider the die walk lifted reads unlifted.
    let lifted = ClientSlot::of_entity(&host.ents, target)
        .and_then(|slot| host.vehicles.lifted.get(&slot.index()));
    let origin = match lifted {
        Some(o) => *o,
        None => host.vec_field(cx, target, "origin").to_array(),
    };
    let d = glam::Vec3::from(origin) - glam::Vec3::from(point);
    let dir = d.normalize_or_zero().to_array();
    // `doDamage` hands `G_Damage` no direction for a source on the origin
    // (0x68f54's zero length), and the player callback reads it undefined.
    let has_dir = d.length() != 0.0;
    if host.vehicles.live.contains_key(&target) {
        for (event, args) in vehicle_damage(
            host, cx, target, inflictor, attacker, dir, point, damage, dflags, mod_,
        ) {
            let event = cx.intern_exact(event);
            cx.notify(vcod_gsc::Target::Entity(target), event, args);
        }
        die_at_once(host, cx, target, die::DIE_TOKEN);
        return;
    }
    let Some(slot) = ClientSlot::of_entity(&host.ents, target).map(ClientSlot::index) else {
        return;
    };
    if !host
        .clients
        .get(slot)
        .map(|c| &c.vitals)
        .is_some_and(|v| v.takedamage)
    {
        return;
    }
    let Some(damage) = host
        .vehicles
        .occupant_damage(slot, inflictor, damage, dflags)
    else {
        return;
    };
    let weapon = inflictor_weapon(host, inflictor);
    let weapon = host.defs.weapon_name(weapon).unwrap_or("none").to_string();
    // `G_DamageClient` passes the raw pointers on: no world stands in for a
    // missing attacker here, unlike the generic arm (coduo-diff.md 22).
    let args = vec![
        inflictor.map_or(Value::Undefined, Value::Entity),
        attacker.map_or(Value::Undefined, Value::Entity),
        Value::Int(damage),
        Value::Int(dflags),
        Value::String(cx.intern_exact(mod_)),
        Value::String(cx.intern_exact(&weapon)),
        Value::Vector(point),
        if has_dir {
            Value::Vector(dir)
        } else {
            Value::Undefined
        },
        Value::String(cx.intern_exact("none")),
    ];
    let callback = cx.func_ref(
        crate::game::script::CALLBACK_SETUP,
        "CodeCallback_PlayerDamage",
    );
    cx.spawn(callback, Some(vcod_gsc::Target::Entity(target)), args);
}

/// The die callback of vehicle `id`, if the `G_Damage` a builtin just dealt killed it: the riders'
/// probe hits run before the builtin goes on. Whether one is queued.
pub fn die_at_once(host: &mut GameHost, cx: &mut Cx, id: EntId, token: u32) -> bool {
    let Some(i) = host.vehicles.deaths.iter().position(|d| d.id == id) else {
        return false;
    };
    let death = host.vehicles.deaths.remove(i);
    die::begin(host, death);
    die_next(host, cx, token)
}

/// The walk's next rider callback, spawned to run before the calling builtin goes on; its return
/// comes back through `GameHost::spawn_returned` under `token`. `false` at the walk's end.
pub fn die_next(host: &mut GameHost, cx: &mut Cx, token: u32) -> bool {
    let next = die::step(host, cx);
    for (on, event, args) in std::mem::take(&mut host.vehicles.die_notifies) {
        let event = cx.intern_exact(event);
        cx.notify(vcod_gsc::Target::Entity(on), event, args);
    }
    let Some((victim, args)) = next else {
        return false;
    };
    let callback = cx.func_ref(
        crate::game::script::CALLBACK_SETUP,
        "CodeCallback_PlayerDamage",
    );
    cx.spawn_then(
        callback,
        Some(vcod_gsc::Target::Entity(victim)),
        args,
        token,
    );
    true
}

/// `G_Damage`'s vehicle branch: a blast under 100 is dropped. At 0 health `Scr_Vehicle_Die` is
/// queued: a builtin walks it at once ([`die_at_once`]), the frame's other paths at
/// `ScriptRuntime::vehicle_deaths`.
pub fn vehicle_damage(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    inflictor: Option<EntId>,
    attacker: Option<EntId>,
    dir: [f32; 3],
    point: [f32; 3],
    damage: i32,
    dflags: i32,
    mod_: &str,
) -> Vec<(&'static str, Vec<Value>)> {
    let Some(v) = host.vehicles.live.get(&id).filter(|v| v.takedamage) else {
        return Vec::new();
    };
    let info = host.vehicles.info_of(v).clone();
    if immune(&info, mod_) {
        return Vec::new();
    }
    if dflags & crate::game::combat::DFLAG_RADIUS != 0 && damage < 100 {
        return Vec::new();
    }
    let origin = host.vec_field(cx, id, "origin").to_array();
    let (pose, maxs) = host
        .vehicles
        .live
        .get(&id)
        .map_or(((origin, [0.0; 3]), info.maxs), |v| {
            let maxs = v
                .collmap
                .and_then(|n| host.model_bounds.get(n as usize))
                .map_or(info.maxs, |b| b.1);
            ((v.phys.s.origin.into(), v.phys.s.angles.into()), maxs)
        });
    // `s.weapon` of the inflictor: a thrown grenade's own weapon file.
    let thrown = inflictor
        .and_then(|i| host.missiles.weapon_of(i))
        .and_then(|w| host.weapons.get(w as usize));
    let inflictor_scale = thrown.map_or(0.0, |d| d.vehicle_scale);
    let scale = damage_scale(&info, pose.0, pose.1, maxs, point, mod_, inflictor_scale);
    // The f32 scale times the damage, `fistp` under a 0xc00 control word
    // (0x4ffbf..0x4ffd1): truncated; the generic arm then lifts 0 to 1.
    let damage = ((f64::from(scale) * f64::from(damage)).trunc() as i32).max(1);
    let health = crate::game::builtins::vehicle::health_of(host, cx, id);
    let left = health - damage;
    let world = host.ents.world(cx);
    let attacker = attacker.unwrap_or(world);
    let inflictor = inflictor.unwrap_or(world);
    set_field(host, cx, id, "health", Value::Int(left.max(-999)));
    let mut notifies = vec![(
        "damage",
        vec![
            Value::Int(damage),
            Value::Entity(attacker),
            Value::Vector(dir),
            Value::Vector(point),
            Value::String(cx.intern_exact(mod_)),
            Value::Entity(inflictor),
        ],
    )];
    if left < 1 {
        notifies.push(("death", vec![Value::Entity(attacker)]));
        host.vehicles.deaths.push(die::Death { id, attacker, dir });
        // A hull struck before its `init_tank` gave it health has no
        // `death` waiter yet and burns nowhere.
        if health >= 1
            && let Some(v) = host.vehicles.live.get_mut(&id)
        {
            v.dead = true;
        }
    } else {
        // `Scr_Vehicle_Pain` (0x8d1ca): a grenade or a launcher in the attacker's hand,
        // `MOD_EXPLOSIVE`, or anything over 200 but a collision jolts the hull.
        let held = inflictor_weapon(host, Some(attacker));
        let heavy = host
            .weapons
            .get(held)
            .is_some_and(|d| matches!(d.weapon_type.as_str(), "grenade" | "projectile"));
        if heavy || mod_ == "MOD_EXPLOSIVE" || (damage > 200 && mod_ != "MOD_COLLISION") {
            let now = host.level_time_ms;
            if let Some(v) = host.vehicles.live.get_mut(&id) {
                let d = glam::Vec3::from(dir);
                v.phys.jolt(&info, d, 1.0, 0.0, 0.0, now);
            }
        }
        // The driver takes the damage as feedback alone, its direction unnormalised, or none when
        // the vehicle is its own attacker.
        let driver = host.vehicles.live.get(&id).map_or(-1, |v| v.wire.other);
        if (0..host.clients.len() as i32).contains(&driver) {
            let from = (attacker != id).then(|| std::array::from_fn(|i| origin[i] - point[i]));
            host.client_sim_ops.push((
                driver as usize,
                crate::game::host::SimOp::VehiclePain { damage, from },
            ));
        }
    }
    notifies
}

/// `VEH_GetMinsMaxs` (UO 0x8d5a6): the vehicle file's box scaled by 1.2
/// (0xa75f4) and padded by 50 across and 20 up (`tv(-50, -50, 0)`,
/// `tv(50, 50, 20)`), relative to its origin (coduo-vehicles.md 16).
fn search_box(host: &GameHost, id: EntId) -> Option<([f32; 3], [f32; 3])> {
    let v = host.vehicles.live.get(&id)?;
    let info = host.vehicles.info_of(v);
    const LO: [f32; 3] = [-50.0, -50.0, 0.0];
    const HI: [f32; 3] = [50.0, 50.0, 20.0];
    Some((
        std::array::from_fn(|i| info.mins[i] * 1.2 + LO[i]),
        std::array::from_fn(|i| info.maxs[i] * 1.2 + HI[i]),
    ))
}

/// `verifyPosition` on a vehicle (0x692e8): nothing but itself under mask
/// 0x2800000 (players and collmaps) in [`search_box`] times 1.2 again
/// (0xa2e08), its bottom 32 lower (0xa2e0c).
pub fn position_clear(host: &mut GameHost, cx: &mut Cx, id: EntId) -> bool {
    const MASK: i32 = vcod_common::movetrace::CONTENTS_BODY as i32 | CONTENTS_COLLMAP_BIT;
    let origin = host.vec_field(cx, id, "origin").to_array();
    let Some((lo, hi)) = search_box(host, id) else {
        return true;
    };
    let mut lo: [f32; 3] = std::array::from_fn(|i| lo[i] * 1.2 + origin[i]);
    lo[2] -= 32.0;
    let hi = std::array::from_fn(|i| hi[i] * 1.2 + origin[i]);
    let found = host.area.entities_in_box(lo, hi, MASK);
    found.into_iter().all(|n| n == id.0)
}

/// `clearVehiclePosition`'s victims (0x6950e): `trap_EntitiesInBox` over
/// [`search_box`] under mask 0x4000100 (corpses and dropped items), at most
/// ten, in the area tree's order.
pub fn clutter_in_box(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Vec<EntId> {
    const MASK: i32 = 0x4000100;
    let origin = host.vec_field(cx, id, "origin").to_array();
    let Some((lo, hi)) = search_box(host, id) else {
        return Vec::new();
    };
    let lo = std::array::from_fn(|i| lo[i] + origin[i]);
    let hi = std::array::from_fn(|i| hi[i] + origin[i]);
    host.area
        .entities_in_box(lo, hi, MASK)
        .into_iter()
        .take(10)
        .filter_map(|n| host.ents.handle(n))
        .collect()
}

/// `VEH_FindValidDismountSpot` (0x88dee; coduo-vehicles.md 11.2): a grid off the side the vehicle is
/// not driving toward, or the one the player is on; [`fixed_dismount_spot`] on one that never moves.
/// `velocity` is the vehicle's, `from` the player's origin, `rider` the body passed.
pub fn dismount_spot(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    from: [f32; 3],
    (mins, maxs): ([f32; 3], [f32; 3]),
    velocity: Option<[f32; 3]>,
    rider: Option<usize>,
) -> Option<[f32; 3]> {
    use glam::Vec3;
    let solid = vcod_common::collision::MASK_PLAYERSOLID;
    let info = host.vehicles.info_of(host.vehicles.live.get(&id)?);
    if info.max_speed <= 0.0 {
        // The script method passes entity 0 (0x90434).
        return fixed_dismount_spot(host, cx, id, (mins, maxs), rider.unwrap_or(0));
    }
    let models = host.model_bodies(cx);
    let v = host.vehicles.live.get(&id)?;
    let info = host.vehicles.info_of(v);
    let world = host.world.as_ref()?;
    let col = &world.collision;
    let origin = Vec3::from(v.pose.origin);
    // `AngleVectors` of the record's whole angles (`rec+0xd0`): on a
    // slope the spot tilts with the hull.
    let [fwd, right, _] = vcod_common::x87::angle_vectors(v.pose.angles.into());
    let vel = Vec3::from(velocity.unwrap_or([0.0; 3]));
    let mut d = if vel.length() > 0.0 {
        -vel
    } else {
        Vec3::from(from) - origin
    };
    d.z = 0.0;
    if d.length() < 1e-5 {
        d = Vec3::X;
    }
    let (mut rr, mut ff) = (right.dot(d), fwd.dot(d));
    let side = 60.0 + info.maxs[0] + maxs[1];
    let len = maxs[0] + info.collision_front_dist.max(info.collision_back_dist) + 100.0;
    if ff.abs() < rr.abs() {
        let k = side / rr.abs();
        rr *= k;
        ff *= k;
        ff = if ff < 0.0 {
            ff.min(-maxs[0])
        } else {
            ff.max(maxs[0])
        };
    } else {
        let k = len / ff.abs();
        rr *= k;
        ff *= k;
    }
    rr = fguard::clamp(rr, -side, side);
    ff = fguard::clamp(ff, -len, len);
    let (pmins, pmaxs) = (Vec3::from(mins), Vec3::from(maxs));
    let body_at = |p: Vec3| {
        host.clients
            .iter()
            .filter_map(|c| c.body.as_ref())
            .filter(|b| Some(b.slot) != rider)
            .any(|b| {
                let (lo, hi) = (b.origin + b.mins, b.origin + b.maxs);
                (0..3).all(|i| p[i] + pmins[i] <= hi[i] && lo[i] <= p[i] + pmaxs[i])
            })
    };
    let mw = vcod_common::movetrace::MoveWorld::new(col, &models, id.0);
    let ok = |p: Vec3| {
        if body_at(p) {
            return false;
        }
        let drop = mw.box_trace(p, p - Vec3::Z * 256.0, pmins, pmaxs, solid);

        if drop.startsolid || drop.allsolid || drop.fraction >= 1.0 {
            return false;
        }
        let lift = Vec3::Z * 30.0;
        let short = Vec3::new(pmaxs.x, pmaxs.y, pmaxs.z - 30.0);
        let mut tr = match v.collmap {
            Some(_) => col.box_trace_except(
                origin + lift,
                p + lift,
                pmins,
                short,
                solid,
                Some(vcod_common::collision::Pusher::Copy(id.0)),
            ),
            None => col.move_trace(origin + lift, p + lift, pmins, short, solid),
        };
        for m in &models {
            vcod_common::collision::clip_entity_box(
                &mut tr,
                origin + lift,
                p + lift,
                pmins,
                short,
                m.origin + m.mins,
                m.origin + m.maxs,
                m.contents,
                m.entity,
                col.arith(),
            );
        }
        !tr.startsolid && (tr.fraction >= 1.0 || col.entity_num(&tr) == id.0)
    };
    for k in 0..4 {
        let base = origin + Vec3::Z * 4.0 + fwd * ff + right * rr;
        let mut p = base;
        for dx in (-80..=60).step_by(20) {
            for dy in (-80..=60).step_by(20) {
                for h in [0.0, 32.0] {
                    let q = p + Vec3::Z * h;
                    if ok(q) {
                        return Some(q.to_array());
                    }
                }
                p = base + Vec3::new(dx as f32, dy as f32, 0.0);
            }
        }
        if k % 2 == 0 {
            ff = -ff;
        } else {
            rr = -rr;
        }
    }
    None
}

/// [`dismount_spot`] of a vehicle with `maxSpeed` 0 (0x897ec), the Flak 88: its `tag_detach`, else
/// over its middle, raised by 4 up to seven times until `slot`'s box is clear there.
fn fixed_dismount_spot(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    (mins, maxs): ([f32; 3], [f32; 3]),
    slot: usize,
) -> Option<[f32; 3]> {
    use glam::Vec3;
    const MASK: u32 = 0x281_0011;
    let bodies = host.move_bodies(cx, slot);
    let tag = seat::posed(host, cx, id).and_then(|p| p.tag("tag_detach"));
    let v = host.vehicles.live.get(&id)?;
    let over = v.pose.origin[2] + host.vehicles.info_of(v).maxs[2] * 0.5 + 48.0;
    let spot = tag.map_or(Vec3::from(v.pose.origin).with_z(over), |(at, _)| at);
    // The trace passes the vehicle the player owns with him.
    let seated = host.vehicles.seat_of(slot).is_some_and(|(of, _)| of == id);
    let pass = if seated { id.0 } else { slot as u32 };
    let world = host.world.as_ref()?;
    let mw = vcod_common::movetrace::MoveWorld::new(&world.collision, &bodies, pass);
    (0..8)
        .map(|i| spot + Vec3::Z * (4 * i) as f32)
        .find(|&p| {
            let tr = mw.box_trace(p, p, mins.into(), maxs.into(), MASK);
            !tr.startsolid && tr.fraction >= 1.0
        })
        .map(|p| p.to_array())
}

/// The vehicle a sound-blend entity belongs to and its blend state, when it
/// is linked.
pub fn sound_blend(host: &GameHost, id: EntId) -> Option<(EntId, (i32, i32, f32))> {
    host.vehicles.live.iter().find_map(|(&veh, v)| {
        let k = v.blends.iter().position(|b| *b == Some(id))?;
        Some((veh, v.sound_blends[k]?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::combat::DFLAG_RADIUS;
    use info::{KIND_ARTILLERY, KIND_FOUR_WHEEL, KIND_TANK};

    const TANK: EntId = EntId(186, 0);
    const SHOOTER: EntId = EntId(1, 0);

    #[test]
    fn a_tank_driver_takes_only_what_his_own_tank_inflicts() {
        assert_eq!(rider_damage(KIND_TANK, 1, TANK, Some(SHOOTER), 40, 0), None);
        assert_eq!(
            rider_damage(KIND_TANK, 1, TANK, Some(SHOOTER), 500, DFLAG_RADIUS),
            None
        );
        assert_eq!(
            rider_damage(KIND_TANK, 1, TANK, Some(TANK), 40, 0),
            Some(40)
        );
        assert_eq!(rider_damage(KIND_TANK, 1, TANK, None, 40, 0), Some(40));
        // The gunner and a jeep's driver are in the open.
        assert_eq!(
            rider_damage(KIND_TANK, 2, TANK, Some(SHOOTER), 40, 0),
            Some(40)
        );
        assert_eq!(
            rider_damage(KIND_FOUR_WHEEL, 1, TANK, Some(SHOOTER), 40, 0),
            Some(40)
        );
    }

    #[test]
    fn freeing_a_vehicle_puts_its_riders_out() {
        let mut host = GameHost::new(&crate::game::profile::COD1_UO, vec![String::new(); 2048]);
        let mut v = Vehicle::for_test(0);
        v.seats[1] = Some(3);
        v.seats[2] = Some(5);
        host.vehicles.slots[0] = Some(TANK);
        host.vehicles.live.insert(TANK, v);
        host.vehicles.riders.insert(3, seat::RiderClock::default());
        free(&mut host, TANK);
        let exit = |slot| seat::SeatOp::Exit {
            slot,
            origin: None,
            velocity: None,
        };
        assert_eq!(host.vehicles.seat_ops, vec![exit(3), exit(5)]);
        assert!(host.vehicles.riders.is_empty());
        assert_eq!(host.vehicles.stale_seated, [3, 5].into());
        assert_eq!(host.vehicles.seat_of(3), None);
    }

    /// `SV_LinkEntity` (UO 0x8099dee) for `svFlags` 4 and a DObj: the order of a blast's walk
    /// hangs on it (combat doc 14.7).
    #[test]
    fn a_vehicle_is_filed_under_its_models_bounds_not_its_hulls() {
        let mut host = GameHost::new(&crate::game::profile::COD1_UO, vec![String::new(); 2048]);
        let bounds = Some(([-40.0, -30.0, 0.0], [40.0, 30.0, 50.0]));
        host.xmodel_bounds.insert("xmodel/jeep".into(), bounds);
        host.vehicles.infos.list.push(Default::default());
        host.model_bounds = vec![
            ([0.0; 3], [0.0; 3]),
            ([-60.0, -80.0, 0.0], [60.0, 80.0, 0.0]),
        ];
        vcod_gsc::Vm::new().with_cx(|cx| {
            let id = host.ents.spawn(cx).unwrap();
            let model = Value::String(cx.intern_exact("xmodel/jeep"));
            set_field(&mut host, cx, id, "model", model);
            set_field(
                &mut host,
                cx,
                id,
                "origin",
                Value::Vector([500.0, 0.0, 0.0]),
            );
            set_field(&mut host, cx, id, "angles", Value::Vector([0.0, 45.0, 0.0]));
            let mut v = Vehicle::for_test(0);
            (v.collmap, v.contents) = (Some(1), CONTENTS_COLLMAP);
            host.vehicles.live.insert(id, v);
            link(&mut host, cx, id);
            assert_eq!(host.area.filed(id.0), Some(([460.0, -30.0], [540.0, 30.0])));
            let world = host.area.last_link(id.0).unwrap();
            assert_eq!((world.absmin[0], world.absmax[1]), (399.0, 101.0));
        });
    }

    #[test]
    fn a_freed_record_drops_its_hull() {
        let mut host = GameHost::new(&crate::game::profile::COD1_UO, vec![String::new(); 2048]);
        let mut v = Vehicle::for_test(0);
        v.hull = Some(std::sync::Arc::new(seat::HullCollision::for_test()));
        host.vehicles.live.insert(TANK, v);
        assert!(free_record(&mut host, TANK).unwrap().hull.is_none());
    }

    #[test]
    fn a_rider_takes_a_truncated_tenth_of_a_blast_a_fifth_in_artillery() {
        let blast = |kind, damage| rider_damage(kind, 2, TANK, Some(SHOOTER), damage, DFLAG_RADIUS);
        assert_eq!(blast(KIND_TANK, 100), Some(10));
        // 0.1f is a hair over a tenth: 30 lands on 3, 19 truncates to 1.
        assert_eq!(blast(KIND_TANK, 30), Some(3));
        assert_eq!(blast(KIND_FOUR_WHEEL, 19), Some(1));
        assert_eq!(blast(KIND_FOUR_WHEEL, 9), Some(0));
        assert_eq!(blast(KIND_ARTILLERY, 99), Some(19));
    }
}
