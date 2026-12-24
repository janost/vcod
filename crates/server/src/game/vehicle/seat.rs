//! Getting in, out and around a vehicle (docs/research/coduo-vehicles.md
//! 1 and 11): the use key's pick, `VEH_LinkPlayer` (0x8998d),
//! `VEH_UnlinkPlayer` (0x89fb2), `G_VEH_CycleSlot` (0x8da1e), and where a
//! seated player sits each frame (`G_PlayerVehiclePositionAndBlend`
//! 0x9048f). The host keeps the vehicle's half; what the player's sim must
//! do comes out as [`SeatOp`]s, which the server applies in the cmd that
//! raised them.

use super::info::{KIND_FOUR_WHEEL, KIND_TANK};
use super::{MAX_SEATS, Vehicle};
use crate::game::host::{ENTITYNUM_NONE, GameHost};
use glam::{Quat, Vec3};
use std::rc::Rc;
use std::sync::Arc;
use vcod_common::collision::{ModelSurf, ModelTri};
use vcod_common::skeleton::{PoseBuffer, Skeleton};
use vcod_gsc::{Cx, EntId, Host, Value};

/// The use key reaches this far along the view (`G_GetActivateEnt`).
const USE_REACH: f32 = 128.0;
/// `G_IsVehicleUsable`: no boarding past 100 units/s.
const BOARD_SPEED: f32 = 100.0;
/// No boarding while falling faster (-80, 0xa70cc).
const BOARD_FALL: f32 = -80.0;
/// `client+0x468c`'s windows: a change waits 250 ms, a seat's stamp sits
/// 1500 ms ahead, and a tank refuses an exit within 1500 ms of it.
const CHANGE_GAP_MS: i32 = 250;
const STAMP_AHEAD_MS: i32 = 1500;
const TANK_EXIT_DELAY_MS: i32 = 1500;
/// `GMI_GAME_VEHICLE_DELAY_IGNORE` at most once per 500 ms.
const DELAY_MESSAGE_MS: i32 = 500;
/// A tank driver's exit inside its coast window pops up at 200.
const EXIT_POP: f32 = 200.0;
/// A player's `r.mins`/`r.maxs`, what the dismount search fits.
pub const PLAYER_BOX: ([f32; 3], [f32; 3]) = (
    [
        -vcod_common::pmove::HALF_WIDTH,
        -vcod_common::pmove::HALF_WIDTH,
        0.0,
    ],
    [
        vcod_common::pmove::HALF_WIDTH,
        vcod_common::pmove::HALF_WIDTH,
        vcod_common::pmove::HEIGHT_STAND,
    ],
);

/// A rider's clocks (`client+0x468c`, `0x4690`, `0x4730`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RiderClock {
    pub stamp: i32,
    pub message: i32,
    pub cycles: i32,
    /// The level time of an exit press that found no dismount spot: vcod
    /// searches once a frame, as the hull stands still while the frame's
    /// cmds run.
    pub blocked_at: Option<i32>,
}

/// What a seat change does to the player's sim and playerstate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SeatOp {
    /// `VEH_LinkPlayer`'s player half: `SetClientOrigin` at the seat tag
    /// (+1 z, the teleport bit), `SetClientViewAngle` at the view tag, the
    /// seat bits, `viewlocked_entNum`, the sight flag off.
    Enter {
        slot: usize,
        vehicle: u32,
        seat: i32,
        kind: i32,
        origin: [f32; 3],
        view: [f32; 3],
        angles: [f32; 3],
        /// `BG_GetVehiclePosOffset(type, requested)`, the link's offset.
        link_offset: [f32; 3],
    },
    /// `VEH_UnlinkPlayer`'s: the bits off, `viewlocked_entNum` 1023,
    /// `vehPos` 0 (`vehType` kept), the sight off; a voluntary exit moves
    /// the body to the dismount spot (+1 z) and maybe pops it up.
    Exit {
        slot: usize,
        origin: Option<[f32; 3]>,
        velocity: Option<[f32; 3]>,
    },
}

impl SeatOp {
    /// The client whose sim the op changes.
    pub fn slot(&self) -> usize {
        match *self {
            SeatOp::Enter { slot, .. } | SeatOp::Exit { slot, .. } => slot,
        }
    }
}

/// A vehicle model loaded once: its skeleton for the tags and the model
/// for its collision surfaces.
pub struct Rig {
    pub skel: Skeleton,
    pub model: vcod_common::model::Model,
}

/// A vehicle posed as its wire fields have it this frame, for its tags.
pub struct Posed {
    rig: Rc<Rig>,
    worlds: Vec<(Vec3, Quat)>,
    pub origin: Vec3,
    pub rot: Quat,
    pub kind: i32,
}

impl Posed {
    /// A tag's world origin and rotation.
    pub fn tag(&self, name: &str) -> Option<(Vec3, Quat)> {
        let (p, r) = *self.worlds.get(self.rig.skel.bone_index(name)?)?;
        Some((self.origin + self.rot * p, self.rot * r))
    }

    /// Where seat `seat`'s rider sits: the seat tag shifted by
    /// `BG_GetVehiclePosOffset` in the tag's axes.
    pub fn seat(&self, seat: i32) -> Option<(Vec3, Quat)> {
        vcod_common::vehiclepose::seat_frame(
            &self.rig.skel,
            &self.worlds,
            (self.origin, self.rot),
            self.kind,
            seat,
        )
    }

    /// The model's collision triangles where the posed bones carry them, in
    /// the vehicle's own frame.
    pub fn collision(
        &self,
    ) -> (
        Vec<vcod_common::collision::ModelTri>,
        Vec<vcod_common::collision::ModelSurf>,
    ) {
        let (mut out, mut surfs) = (Vec::new(), Vec::new());
        vcod_common::vehiclepose::posed_collision_surfs(
            &self.rig.model,
            &self.worlds,
            &mut out,
            &mut surfs,
        );
        (out, surfs)
    }
}

pub(super) fn model_name(host: &mut GameHost, cx: &mut Cx, id: EntId) -> String {
    let atom = cx.intern_folded("model");
    match host.get_field(cx, id, atom) {
        Value::String(s) => cx.resolve(s).to_string(),
        _ => String::new(),
    }
}

/// The vehicle's rig, loaded once per model.
fn rig(host: &mut GameHost, model: &str) -> Option<Rc<Rig>> {
    if let Some(s) = host.vehicles.rigs.get(model) {
        return s.clone();
    }
    let rig = host.fs.clone().and_then(|fs| {
        let name = model.replace('\\', "/");
        let name = name.trim_start_matches("xmodel/");
        vcod_common::model::load(&*fs, name)
            .map_err(|e| log::warn!("vehicle model {name}: {e}"))
            .ok()
            .map(|m| {
                Rc::new(Rig {
                    skel: Skeleton::build(&[&m]),
                    model: m,
                })
            })
    });
    host.vehicles.rigs.insert(model.to_string(), rig.clone());
    rig
}

/// The server's pose of a vehicle: the DObj with `Scr_Vehicle_Controller`'s
/// controls (0x8c2d2) from the wire fields, at the vehicle's origin and
/// angles.
pub fn posed(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<Posed> {
    posed_as(host, cx, id, false)
}

/// [`posed`] with the controls the frame's think started from, the pose a
/// DObj cached before the step keeps for the rest of the frame.
pub fn posed_as(host: &mut GameHost, cx: &mut Cx, id: EntId, cached: bool) -> Option<Posed> {
    let model = model_name(host, cx, id);
    let rig = rig(host, &model)?;
    let (pose_now, origin, rot) = controls(host, id, cached)?;
    Some(pose_rig(rig, &pose_now, origin, rot))
}

/// The controls `Scr_Vehicle_Controller` poses vehicle `id` by, from its
/// wire fields (those the frame's think started from when `cached`), and
/// its origin and rotation.
fn controls(
    host: &GameHost,
    id: EntId,
    cached: bool,
) -> Option<(vcod_common::vehiclepose::VehiclePose, Vec3, Quat)> {
    let v = host.vehicles.live.get(&id)?;
    let wire = if cached { v.posed_wire } else { v.wire };
    let kind = host.vehicles.info_of(v).kind;
    let fields = vcod_common::vehiclepose::VehicleFields {
        body_packed: [wire.origin2[0] as i32, wire.origin2[2] as i32],
        turret: [wire.angles2[0], wire.angles2[1]],
        gunner: [wire.angles2[2], wire.origin2[1]],
        steer: wire.leanf,
        tread_ms: wire.time,
        kind,
        gunner_spans: [wire.torso_pitch, wire.waist_pitch],
    };
    Some((
        vcod_common::vehiclepose::lerp(&fields, &fields, 0.0),
        Vec3::from(v.pose.origin),
        vcod_common::turretpose::angles_quat(v.pose.angles),
    ))
}

fn pose_rig(
    rig: Rc<Rig>,
    pose_now: &vcod_common::vehiclepose::VehiclePose,
    origin: Vec3,
    rot: Quat,
) -> Posed {
    let skel = &rig.skel;
    let mut pose = PoseBuffer::new(skel);
    vcod_common::vehiclepose::apply_hull(&mut pose, skel, pose_now);
    Posed {
        worlds: pose.bone_worlds(skel),
        origin,
        rot,
        kind: pose_now.kind,
        rig,
    }
}

/// A vehicle's collision in its own frame ([`Posed::collision`]).
#[derive(Clone, Debug)]
pub struct HullTris {
    pub tris: Arc<[ModelTri]>,
    pub surfs: Arc<[ModelSurf]>,
}

/// [`HullTris`] and the model and hull controls they were posed for.
#[derive(Clone, Debug)]
pub struct HullCollision {
    model: String,
    key: [u32; 16],
    hull: HullTris,
}

#[cfg(test)]
impl HullCollision {
    pub fn for_test() -> HullCollision {
        HullCollision {
            model: String::new(),
            key: [0; 16],
            hull: HullTris {
                tris: Vec::new().into(),
                surfs: Vec::new().into(),
            },
        }
    }
}

/// [`posed`]'s collision in the vehicle's own frame, with its origin and
/// rotation: posed again only when the model or the hull's controls
/// changed since the last ask (`Vehicle::hull`), as every round and
/// blast victim asks for every vehicle.
pub fn hull_collision(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
) -> Option<(Vec3, Quat, HullTris)> {
    let model = model_name(host, cx, id);
    let rig = rig(host, &model)?;
    let (pose_now, origin, rot) = controls(host, id, false)?;
    let key = vcod_common::vehiclepose::hull_key(&pose_now);
    let v = host.vehicles.live.get_mut(&id)?;
    if let Some(h) = &v.hull
        && h.key == key
        && h.model == model
    {
        return Some((origin, rot, h.hull.clone()));
    }
    let (tris, surfs) = pose_rig(rig, &pose_now, origin, rot).collision();
    let hull = HullTris {
        tris: tris.into(),
        surfs: surfs.into(),
    };
    v.hull = Some(HullCollision {
        model,
        key,
        hull: hull.clone(),
    });
    Some((origin, rot, hull))
}

/// `vectoangles` of a rotation's forward, roll 0 (`Axis4ToAngles`, the
/// roll overwritten).
fn view_of(rot: Quat) -> [f32; 3] {
    let f = rot * Vec3::X;
    let yaw = f.y.atan2(f.x).to_degrees();
    let pitch = (-f.z).atan2(f.x.hypot(f.y)).to_degrees();
    let norm = |a: f32| if a < 0.0 { a + 360.0 } else { a };
    [norm(pitch), norm(yaw), 0.0]
}

/// The free-seat search 0x88c78: from `start` stepping forward (or back),
/// wrapping 6 to 1, never `start` itself; seat 2 needs a gunner's seat,
/// seat n from 3 a passenger count over n - 3.
pub fn next_free_seat(
    v: &Vehicle,
    has_gunner: bool,
    passengers: i32,
    start: usize,
    back: bool,
) -> Option<usize> {
    let valid = |s: usize| match s {
        1 => true,
        2 => has_gunner,
        s => passengers > s as i32 - 3,
    };
    let mut s = start;
    for _ in 0..=MAX_SEATS {
        s = if back {
            if s <= 1 { MAX_SEATS } else { s - 1 }
        } else if s >= MAX_SEATS {
            1
        } else {
            s + 1
        };
        if s == start {
            return None;
        }
        if valid(s) && v.seats[s].is_none() {
            return Some(s);
        }
    }
    None
}

fn free_seat(host: &GameHost, id: EntId, start: usize, back: bool) -> Option<usize> {
    let v = host.vehicles.live.get(&id)?;
    let info = host.vehicles.info_of(v);
    next_free_seat(v, info.has_gunner, info.num_passengers, start, back)
}

fn team(host: &mut GameHost, cx: &mut Cx, slot: usize) -> String {
    let Some(ent) = host.ents.handle(slot as u32) else {
        return String::new();
    };
    let atom = cx.intern_folded("sessionteam");
    match host.get_field(cx, ent, atom) {
        Value::String(s) => cx.resolve(s).to_string(),
        _ => String::new(),
    }
}

/// `G_IsVehicleUsable` (0x8b673): not seated, a seat free, the vehicle slow
/// and alive and usable, no grenade in hand, and every rider a teammate.
pub fn usable(host: &mut GameHost, cx: &mut Cx, id: EntId, slot: usize) -> bool {
    if host.vehicles.seat_of(slot).is_some() || free_seat(host, id, 0, false).is_none() {
        return false;
    }
    let Some(v) = host.vehicles.live.get(&id) else {
        return false;
    };
    if v.contents & super::CONTENTS_USABLE == 0 || v.speed > BOARD_SPEED {
        return false;
    }
    let riders: Vec<usize> = v.seats.iter().flatten().copied().collect();
    if crate::game::builtins::vehicle::health_of(host, cx, id) < 1 {
        return false;
    }
    if host.clients.get(slot).map(|c| c.grenade_ms).unwrap_or(0) != 0 {
        return false;
    }
    let mine = team(host, cx, slot);
    riders.into_iter().all(|r| {
        let theirs = team(host, cx, r);
        theirs == mine && (theirs == "axis" || theirs == "allies")
    })
}

/// The use key's vehicle (`G_GetActivateEnt`'s vehicle arm): the usable
/// vehicle the view's 128-unit ray meets first, before the world, and how
/// far along.
pub fn aimed_vehicle(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    eye: [f32; 3],
    view: [f32; 3],
) -> Option<(EntId, f32)> {
    let fwd = Vec3::from(crate::game::spawn::angle_forward(view));
    let eye = Vec3::from(eye);
    let wall = host.world.as_ref().map_or(USE_REACH, |w| {
        let tr = w.collision.point_trace(
            eye,
            eye + fwd * USE_REACH,
            vcod_common::collision::CONTENTS_SOLID,
            false,
        );
        tr.fraction * USE_REACH
    });
    let mut best: Option<(EntId, f32)> = None;
    for id in host.vehicles.in_slot_order() {
        if host.ents.get(id).is_none_or(|e| e.unlinked) {
            continue;
        }
        let Some(v) = host.vehicles.live.get(&id) else {
            continue;
        };
        let info = host.vehicles.info_of(v);
        let rot = vcod_common::turretpose::angles_quat(v.pose.angles);
        let o = Vec3::from(v.pose.origin);
        let (lo, hi) = (Vec3::from(info.mins), Vec3::from(info.maxs));
        let local_eye = rot.inverse() * (eye - o);
        let local_dir = rot.inverse() * fwd;
        let Some(t) = ray_box(local_eye, local_dir, lo, hi) else {
            continue;
        };
        if t > USE_REACH || t > wall + 1.0 || best.is_some_and(|(_, b)| b <= t) {
            continue;
        }
        if usable(host, cx, id, slot) {
            best = Some((id, t));
        }
    }
    best
}

/// The entry distance of a ray into a box, 0 from inside.
fn ray_box(o: Vec3, d: Vec3, lo: Vec3, hi: Vec3) -> Option<f32> {
    let (mut t0, mut t1) = (0.0f32, f32::MAX);
    for i in 0..3 {
        if d[i].abs() < 1e-6 {
            if o[i] < lo[i] || o[i] > hi[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo[i] - o[i]) / d[i], (hi[i] - o[i]) / d[i]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

fn clock(host: &mut GameHost, slot: usize) -> &mut RiderClock {
    host.vehicles.riders.entry(slot).or_default()
}

fn send(host: &mut GameHost, slot: usize, cmd: &str) {
    host.command_to(slot, cmd.to_string());
}

/// Raised for the next frame's threads, as an engine notify from a cmd.
fn notify(host: &mut GameHost, on: EntId, event: &'static str, args: Vec<Value>) {
    host.engine_notifies.push((on, event, args));
}

/// `Scr_Vehicle_Use` (0x8dc43) for a player not seated: `VEH_LinkPlayer`
/// at the first free seat, then the change count reset.
pub fn board(host: &mut GameHost, cx: &mut Cx, id: EntId, slot: usize, on_ground: bool, fall: f32) {
    link_player(host, cx, id, slot, 0, on_ground, fall);
    clock(host, slot).cycles = 0;
}

/// `VEH_LinkPlayer` (0x8998d). `requested` 0 takes the first free seat.
pub fn link_player(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    slot: usize,
    requested: usize,
    on_ground: bool,
    fall: f32,
) {
    let now = host.level_time_ms;
    let Some(player) = host.ents.handle(slot as u32) else {
        return;
    };
    // The owner lock (a bought tank's), on an empty driver's seat.
    let owner_atom = cx.intern_folded("vehicle_owner");
    if let Value::Entity(owner) = host.get_field(cx, id, owner_atom)
        && host.ents.get(owner).is_some_and(|e| e.client.is_some())
        && owner != player
        && host
            .vehicles
            .live
            .get(&id)
            .is_some_and(|v| v.seats[1].is_none())
    {
        send(host, slot, "e \"GMI_GAME_VEHICLE_NOT_OWNER\"");
        return;
    }
    let c = *clock(host, slot);
    if !(on_ground || fall >= BOARD_FALL) || c.stamp > now - CHANGE_GAP_MS {
        return;
    }
    let Some(v) = host.vehicles.live.get(&id) else {
        return;
    };
    let info = host.vehicles.info_of(v).clone();
    let tank = info.kind == KIND_TANK;
    let stamp = if tank && c.cycles == 0 {
        now
    } else {
        now + STAMP_AHEAD_MS
    };
    let clock = clock(host, slot);
    (clock.stamp, clock.blocked_at) = (stamp, None);
    let seat = if requested != 0 && host.vehicles.live[&id].seats[requested].is_none() {
        Some(requested)
    } else {
        free_seat(host, id, 0, false)
    };
    let Some(seat) = seat else {
        log::error!("VEH_LinkPlayer: Vehicle is full");
        return;
    };
    let posed = posed(host, cx, id);
    let seat_tag = vcod_common::vehiclepose::seat_tag(seat as i32).unwrap_or("tag_player");
    let view_tag = match seat {
        1 => "tag_player",
        2 => "tag_secondary_gun",
        _ => "tag_body",
    };
    let pose = host.vehicles.live[&id].pose;
    let origin = posed
        .as_ref()
        .and_then(|p| p.tag(seat_tag))
        .map_or(pose.origin, |(o, _)| o.to_array());
    let view = posed
        .as_ref()
        .and_then(|p| p.tag(view_tag))
        .map_or([0.0, pose.angles[1], 0.0], |(_, r)| view_of(r));
    host.vehicles.stale_seated.remove(&slot);
    let v = host.vehicles.live.get_mut(&id).unwrap();
    v.seats[seat] = Some(slot);
    v.wire.anim_movetype |= 1 << seat;
    if seat == 1 {
        v.driven = true;
        v.wire.driven_flag = true;
        v.wire.other = slot as i32;
    }
    v.wire.torso_pitch = info.gunner.vert_up;
    v.wire.waist_pitch = info.gunner.vert_down;
    let angles = v.pose.angles;
    host.vehicles.seat_ops.push(SeatOp::Enter {
        slot,
        vehicle: id.0,
        seat: seat as i32,
        kind: info.kind,
        origin,
        view,
        angles,
        link_offset: vcod_common::vehiclepose::seat_offset(info.kind, requested as i32).to_array(),
    });
    send(host, slot, "v cl_run 1");
    send(host, slot, "v cl_stance 0");
    notify(
        host,
        id,
        "activated",
        vec![Value::Int(seat as i32), Value::Entity(player)],
    );
    notify(
        host,
        player,
        "vehicle_activated",
        vec![Value::Int(seat as i32), Value::Entity(id)],
    );
}

/// `VEH_UnlinkPlayer` (0x89fb2). A voluntary exit (the use key) can be
/// refused: a tank inside its delay, or no dismount spot. Returns whether
/// the player is out. `from` and `bounds` are the player's origin and box.
pub fn unlink_player(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    voluntary: bool,
    from: [f32; 3],
    bounds: ([f32; 3], [f32; 3]),
) -> bool {
    let now = host.level_time_ms;
    let Some((id, seat)) = host.vehicles.seat_of(slot) else {
        return true;
    };
    let Some(player) = host.ents.handle(slot as u32) else {
        return false;
    };
    let info = host.vehicles.info_of(&host.vehicles.live[&id]).clone();
    let c = *clock(host, slot);
    let alive = crate::game::builtins::vehicle::health_of(host, cx, id) >= 1;
    if alive
        && voluntary
        && c.stamp > now - TANK_EXIT_DELAY_MS
        && c.cycles <= 1
        && info.kind == KIND_TANK
    {
        send(host, slot, "e \"GMI_GAME_VEHICLE_EXIT_DELAY\"");
        return false;
    }
    let mut spot = None;
    if voluntary {
        if c.blocked_at != Some(now) {
            let velocity = host.vehicles.live[&id].velocity;
            spot = super::dismount_spot(host, id, from, bounds, Some(velocity), Some(slot));
        }
        if spot.is_none() {
            clock(host, slot).blocked_at = Some(now);
            send(host, slot, "e \"GMI_GAME_VEHICLE_UNLINK_BLOCKED\"");
            return false;
        }
    }
    let v = host.vehicles.live.get_mut(&id).unwrap();
    v.seats[seat] = None;
    v.wire.anim_movetype &= !(1 << seat);
    if seat == 1 {
        v.wire.driven_flag = false;
        v.wire.other = ENTITYNUM_NONE;
        v.wire.head_icon[0] = 0;
        // A tank coasts on for 3 s after its driver leaves.
        if info.kind == KIND_TANK {
            v.coast_until = now + 3000;
            v.phys.driver_left(&info, now);
        }
    }
    if v.wire.other == slot as i32 {
        v.wire.other = ENTITYNUM_NONE;
    }
    let pop = voluntary && now < v.coast_until;
    // `isInVehicle` reads the entity state's bit, which only a dismount's
    // `SetClientOrigin` updates before the end frame
    // (`PlayerCmd_isInVehicle` 0x46ca0).
    if spot.is_none() {
        host.vehicles.stale_seated.insert(slot);
    }
    host.vehicles.seat_ops.push(SeatOp::Exit {
        slot,
        origin: spot,
        velocity: pop.then_some([0.0, 0.0, EXIT_POP]),
    });
    send(host, slot, "v cl_run 1");
    send(host, slot, "v cl_stance 0");
    notify(host, id, "deactivated", vec![Value::Entity(player)]);
    notify(host, player, "vehicle_deactivated", vec![Value::Entity(id)]);
    true
}

/// `G_VEH_CycleSlot` (0x8da1e), `nextvehslot` / `prevvehslot`: a forced
/// exit and an entry at the next free seat, 1750 ms apart at the most.
pub fn cycle(host: &mut GameHost, cx: &mut Cx, slot: usize, back: bool) {
    let now = host.level_time_ms;
    let Some((id, seat)) = host.vehicles.seat_of(slot) else {
        return;
    };
    if free_seat(host, id, 0, false).is_none() {
        return;
    }
    let kind = host.vehicles.info_of(&host.vehicles.live[&id]).kind;
    if kind == KIND_TANK && clock(host, slot).cycles == 0 {
        clock(host, slot).stamp = 0;
    }
    let c = *clock(host, slot);
    if c.stamp > now - CHANGE_GAP_MS {
        if c.message < now - DELAY_MESSAGE_MS {
            send(host, slot, "e \"GMI_GAME_VEHICLE_DELAY_IGNORE\"");
            clock(host, slot).message = now;
        }
        return;
    }
    {
        let c = clock(host, slot);
        c.stamp = 0;
        c.cycles += 1;
    }
    unlink_player(host, cx, slot, false, [0.0; 3], ([0.0; 3], [0.0; 3]));
    let Some(next) = free_seat(host, id, seat, back) else {
        return;
    };
    clock(host, slot).stamp = 0;
    // A cycle's ground test passes: the seated body falls at 0.
    link_player(host, cx, id, slot, next, false, 0.0);
    clock(host, slot).stamp = now + STAMP_AHEAD_MS;
}

/// `ClientEndFrame`'s `vehMotion`: 1 under 20 units/s, else 2 forward and
/// 3 back, off the hull's own forward speed.
pub fn motion(forward_speed: f32) -> i32 {
    if forward_speed.abs() < 20.0 {
        1
    } else if forward_speed > 0.0 {
        2
    } else {
        3
    }
}

/// Whether the engine's snapshot build leaves a seated player out for
/// everyone (`coduo_lnxded` 0x8096b97): a tank's driver.
pub fn hidden_rider(kind: i32, seat: i32) -> bool {
    kind == KIND_TANK && seat == 1
}

/// `BG_AllowPlayerWeaponAtVehiclePos`: only a four-wheel's seat 3 fires
/// the rider's own weapon.
pub fn own_weapon(kind: i32, seat: i32) -> bool {
    kind == KIND_FOUR_WHEEL && seat == 3
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::commands::one;
    use crate::game::vehicle::info::VehicleInfo;
    use vcod_gsc::Vm;

    /// A UO host with one live vehicle of `info` in pool slot 0, health
    /// 100, and client entities in `slots`.
    fn rig(info: VehicleInfo, slots: &[usize]) -> (Vm, GameHost, EntId) {
        let mut host = GameHost::new(&crate::game::profile::COD1_UO, vec![String::new(); 2048]);
        host.vehicles.infos.list.push(Rc::new(info));
        let mut vm = Vm::new();
        let id = vm.with_cx(|cx| {
            for &s in slots {
                host.ents.spawn_client(cx, s, None).unwrap();
            }
            let id = host.ents.spawn(cx).unwrap();
            let health = cx.intern_folded("health");
            host.set_field(cx, id, health, Value::Int(100)).unwrap();
            id
        });
        host.vehicles.slots[0] = Some(id);
        host.vehicles.live.insert(id, Vehicle::for_test(0));
        (vm, host, id)
    }

    fn tank() -> VehicleInfo {
        VehicleInfo {
            kind: KIND_TANK,
            has_gunner: true,
            num_passengers: 0,
            ..VehicleInfo::default()
        }
    }

    fn sent(host: &GameHost, slot: usize, text: &str) -> usize {
        host.client_commands
            .iter()
            .filter(|(s, t)| *s == one(slot) && t == text)
            .count()
    }

    /// The search wraps 6 to 1 forward and 1 to 6 back, never lands on
    /// its start, takes seat 2 only with a gunner's seat and seat n from 3
    /// only under the passenger count, and passes a taken seat.
    #[test]
    fn the_free_seat_search_wraps_both_ways() {
        let mut v = Vehicle::for_test(0);
        assert_eq!(next_free_seat(&v, true, 0, 0, false), Some(1));
        assert_eq!(next_free_seat(&v, true, 0, 1, false), Some(2));
        assert_eq!(next_free_seat(&v, false, 0, 1, false), None);
        assert_eq!(next_free_seat(&v, false, 2, 1, false), Some(3));
        assert_eq!(next_free_seat(&v, false, 2, 4, false), Some(1));
        assert_eq!(next_free_seat(&v, false, 2, 1, true), Some(4));
        assert_eq!(next_free_seat(&v, true, 4, 1, true), Some(6));
        assert_eq!(next_free_seat(&v, true, 0, 2, true), Some(1));
        v.seats[1] = Some(0);
        assert_eq!(next_free_seat(&v, true, 0, 0, false), Some(2));
        assert_eq!(next_free_seat(&v, true, 0, 2, false), None);
        v.seats[2] = Some(1);
        assert_eq!(next_free_seat(&v, true, 0, 0, false), None);
    }

    /// A tank's first entry stamps now, so a use within 1500 ms is the
    /// exit delay's and a forced exit is not; an entry inside 250 ms of
    /// the rider's stamp is refused.
    #[test]
    fn a_tank_refuses_an_exit_inside_its_delay() {
        let (mut vm, mut host, id) = rig(tank(), &[3, 4]);
        vm.with_cx(|cx| {
            host.level_time_ms = 10_000;
            board(&mut host, cx, id, 3, true, 0.0);
            assert_eq!(host.vehicles.seat_of(3), Some((id, 1)));
            assert_eq!(host.vehicles.riders[&3].stamp, 10_000);
            assert!(host.vehicles.live[&id].driven);
            let bounds = PLAYER_BOX;
            host.level_time_ms = 11_400;
            assert!(!unlink_player(&mut host, cx, 3, true, [0.0; 3], bounds));
            assert_eq!(sent(&host, 3, "e \"GMI_GAME_VEHICLE_EXIT_DELAY\""), 1);
            assert_eq!(host.vehicles.seat_of(3), Some((id, 1)));
            // A forced exit goes whatever the clock.
            assert!(unlink_player(&mut host, cx, 3, false, [0.0; 3], bounds));
            assert_eq!(host.vehicles.seat_of(3), None);
            assert_eq!(host.vehicles.live[&id].wire.other, ENTITYNUM_NONE);
            // Inside 250 ms of a stamp no entry is taken.
            clock(&mut host, 4).stamp = 11_300;
            board(&mut host, cx, id, 4, true, 0.0);
            assert_eq!(host.vehicles.seat_of(4), None);
            host.level_time_ms = 11_551;
            board(&mut host, cx, id, 4, true, 0.0);
            assert_eq!(host.vehicles.seat_of(4), Some((id, 1)));
            assert_eq!(host.vehicles.riders[&4].stamp, 11_551);
        });
    }

    /// A blocked exit searches once a frame: a second press in it is told
    /// the same without a search, the next frame's searches again, and so
    /// does a rider who took a new seat.
    #[test]
    fn a_blocked_exit_searches_once_a_frame() {
        let info = VehicleInfo {
            kind: KIND_FOUR_WHEEL,
            num_passengers: 2,
            ..VehicleInfo::default()
        };
        let (mut vm, mut host, id) = rig(info, &[3]);
        vm.with_cx(|cx| {
            let press = |host: &mut GameHost, cx: &mut Cx| {
                unlink_player(host, cx, 3, true, [0.0; 3], PLAYER_BOX)
            };
            let open = || {
                Some(Rc::new(crate::world::World {
                    collision: vcod_common::collision::test_world(&[]),
                    vis: vcod_common::mapworld::Visibility::none(),
                    spawn: ([0.0; 3], 0.0),
                    spawn_points: Vec::new(),
                    spawns: Vec::new(),
                    hazards: Vec::new(),
                    rubble: Vec::new(),
                    nav_cover: Vec::new(),
                    nav_goals: Vec::new(),
                    prop_areas: None,
                }))
            };
            host.level_time_ms = 10_000;
            board(&mut host, cx, id, 3, true, 0.0);
            // No world has no spot; the open floor has one.
            assert!(!press(&mut host, cx));
            host.world = open();
            assert!(!press(&mut host, cx));
            let blocked = "e \"GMI_GAME_VEHICLE_UNLINK_BLOCKED\"";
            assert_eq!(sent(&host, 3, blocked), 2);
            host.level_time_ms = 10_050;
            assert!(press(&mut host, cx));

            host.level_time_ms = 20_000;
            host.world = None;
            board(&mut host, cx, id, 3, true, 0.0);
            assert!(!press(&mut host, cx));
            host.world = open();
            unlink_player(&mut host, cx, 3, false, [0.0; 3], PLAYER_BOX);
            clock(&mut host, 3).stamp = 0;
            board(&mut host, cx, id, 3, true, 0.0);
            assert!(press(&mut host, cx));
        });
    }

    /// No boarding while falling past -80 units/s off the ground.
    #[test]
    fn a_falling_body_does_not_board() {
        let (mut vm, mut host, id) = rig(tank(), &[3]);
        vm.with_cx(|cx| {
            host.level_time_ms = 5000;
            board(&mut host, cx, id, 3, false, -81.0);
            assert_eq!(host.vehicles.seat_of(3), None);
            board(&mut host, cx, id, 3, false, -80.0);
            assert_eq!(host.vehicles.seat_of(3), Some((id, 1)));
        });
    }

    /// `nextvehslot` inside 250 ms of the stamp says the delay at most once
    /// per 500 ms and moves nothing; past it the rider goes to the next
    /// free seat, the count up and the stamp 1500 ms ahead. A tank's first
    /// cycle clears the stamp, so it is never held.
    #[test]
    fn a_cycle_waits_out_the_change_gap() {
        let info = VehicleInfo {
            kind: KIND_FOUR_WHEEL,
            has_gunner: false,
            num_passengers: 2,
            ..VehicleInfo::default()
        };
        let (mut vm, mut host, id) = rig(info, &[3]);
        vm.with_cx(|cx| {
            host.level_time_ms = 10_000;
            board(&mut host, cx, id, 3, true, 0.0);
            assert_eq!(host.vehicles.riders[&3].stamp, 11_500);
            let delay = "e \"GMI_GAME_VEHICLE_DELAY_IGNORE\"";
            for at in [11_000, 11_200, 11_501] {
                host.level_time_ms = at;
                cycle(&mut host, cx, 3, false);
                assert_eq!(host.vehicles.seat_of(3), Some((id, 1)), "{at}");
            }
            assert_eq!(sent(&host, 3, delay), 2);
            host.level_time_ms = 11_751;
            cycle(&mut host, cx, 3, false);
            assert_eq!(host.vehicles.seat_of(3), Some((id, 3)));
            let c = host.vehicles.riders[&3];
            assert_eq!((c.cycles, c.stamp), (1, 11_751 + STAMP_AHEAD_MS));
            // Back from 3 past seat 2, which it has none of, to 1.
            host.level_time_ms = 14_000;
            cycle(&mut host, cx, 3, true);
            assert_eq!(host.vehicles.seat_of(3), Some((id, 1)));
        });

        let (mut vm, mut host, id) = rig(tank(), &[3]);
        vm.with_cx(|cx| {
            host.level_time_ms = 10_000;
            board(&mut host, cx, id, 3, true, 0.0);
            host.level_time_ms = 10_010;
            cycle(&mut host, cx, 3, false);
            assert_eq!(host.vehicles.seat_of(3), Some((id, 2)));
        });
    }
}
