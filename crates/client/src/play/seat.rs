//! The view from a United Offensive vehicle seat: `CG_VehicleView` (uo cgame 0x30040810) and the
//! riders a four-wheel turns with it (0x30040580). docs/research/coduo-vehicles.md, 5.

use crate::fx::sim::TagPose;
use glam::{Mat3, Vec3};
use vcod_common::net::msg::{EsField, PsField};
use vcod_common::pmove::aim::angles_to_axis_msvc;

/// `centity` +0x88, the vehicle entity's `surfType`: its file's type.
pub const CLASS_FOUR_WHEEL: i32 = 1;
pub const CLASS_TANK: i32 = 2;
pub const CLASS_ARTILLERY: i32 = 5;

/// The seat the view sits in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seat {
    /// `ps.vehPos`: 1 the driver, 2 the gunner, 3.. passengers.
    pub pos: i32,
    /// `ps.vehType`.
    pub kind: i32,
    /// The vehicle entity's `surfType` (`CLASS_*`).
    pub class: i32,
}

impl Seat {
    /// The four-wheel's seat 3, which keeps its own weapon (cgame
    /// 0x30008210).
    pub fn own_weapon(&self) -> bool {
        self.kind == 1 && self.pos == 3
    }

    /// The field of view in a seat that draws no gun, `None` for the jeep passenger, whose own
    /// weapon zooms as on foot (0x30046570, 0x3003ffc0). The driver's sight closes toward 70 by the
    /// sight's fraction.
    pub fn fov(&self, cg_fov: f32, frac: f32, weapon_has_sight: bool) -> Option<f32> {
        if self.own_weapon() {
            return None;
        }
        Some(if self.pos == 1 && weapon_has_sight {
            cg_fov - (cg_fov - 70.0) * frac
        } else {
            cg_fov
        })
    }
}

/// `0x300407c0`: the tag a seat's chase camera turns about.
fn pivot_tag(pos: i32) -> &'static str {
    match pos {
        2 => "tag_secondary_gun",
        3 => "tag_passenger",
        4 => "tag_passenger2",
        5 => "tag_passenger3",
        6 => "tag_passenger4",
        _ => "tag_turret",
    }
}

/// `BG_GetVehiclePosTag` (cgame 0x30008190).
fn seat_tag(pos: i32) -> &'static str {
    match pos {
        1 => "tag_player",
        2 => "tag_secondary_player",
        3 => "tag_passenger",
        4 => "tag_passenger2",
        5 => "tag_passenger3",
        6 => "tag_passenger4",
        _ => "tag_player",
    }
}

/// What the gunner's eye adds on top of its gun (0x30040810's seat-2 arm).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GunnerEye {
    /// The turn sway's offset ([`GunnerSway::step`]): `[1]` along the gun's
    /// left, `[2]` down its up.
    pub sway: [f32; 3],
    /// The firing shake's phase ([`shake_phase`]), `None` unless shaking.
    pub shake: Option<f32>,
    /// `cg.time`, the shake's yaw clock.
    pub time_ms: i32,
}

/// A 100 ms triangle at `cg.time`, 0 to 1 and back (0x3007c2b8).
pub fn shake_phase(time_ms: i32) -> f32 {
    let m = time_ms % 100;
    let m = if m > 50 { 100 - m } else { m };
    m as f32 * 0.02
}

/// `cg.snap`'s playerstate fires and the vehicle's `animMovetype` reads 0 (0x30040ae3..0x30040afa).
/// The seats leave 2 and 6 there and only an overheat's end writes 0, so a crewed vehicle shakes
/// only after its gun has overheated once.
pub fn gunner_shakes(ps_eflags: i32, vehicle_anim_movetype: i32) -> bool {
    ps_eflags & vcod_common::net::flags::EF_FIRING != 0 && vehicle_anim_movetype == 0
}

/// 0x3004d200, the constants pushed at 0x30040d08: a quarter of a degree at most.
fn shake_yaw(time_ms: i32) -> f32 {
    let t = f64::from(time_ms as f32) / 1000.0 * std::f64::consts::TAU;
    let a = f64::from(f32::from_bits(0x4015_6417));
    let b = f64::from(f32::from_bits(0x404c_a9d3));
    ((a * t).sin() * (b * t).cos()) as f32 * 0.25
}

/// The turn sway (0x30015ca0) off a copy of the predicted playerstate holding `thompson_MP`, at
/// scale 2, on state of its own (0x300dc9dc..0x300dca00) that no seat change resets.
#[derive(Default)]
pub struct GunnerSway {
    st: vcod_common::pmove::aim::AimState,
    last_ms: Option<i32>,
}

impl GunnerSway {
    /// `frac` is the predicted `fWeaponPosFrac`, `time_ms` `cg.time`.
    pub fn step(
        &mut self,
        frac: f32,
        thompson: &vcod_common::weapon::WeaponDef,
        view: [f32; 3],
        time_ms: i32,
    ) -> [f32; 3] {
        let msec = self.last_ms.map_or(0, |t| time_ms.wrapping_sub(t));
        self.last_ms = Some(time_ms);
        vcod_common::pmove::aim::step_turn_sway(frac, thompson, &mut self.st, view, msec, 2.0)
    }
}

/// Where the seat puts the view, before the clip trace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeatCamera {
    pub pos: Vec3,
    /// Pitch and roll the refdef takes from the gun instead of the view, degrees, wire convention.
    pub gun_pitch_roll: Option<[f32; 2]>,
    /// The view the client's own angles snap to (trap 0xf7), pitch and yaw degrees.
    pub snap: Option<[f32; 2]>,
    /// Degrees the gunner's firing shake adds to the drawn yaw.
    pub yaw_shake: f32,
    /// The clip trace's start: `tag_body`, else the vehicle's origin, 20 up.
    pub trace_from: Vec3,
}

/// `CG_VehicleView` (0x30040810) without its trace. `view` is the predicted view, wire degrees;
/// `frac` the sight's fraction; `origin` the vehicle's drawn origin; `gunner` is read in seat 2
/// only.
pub fn camera(
    seat: Seat,
    view: [f32; 3],
    frac: f32,
    origin: Vec3,
    gunner: GunnerEye,
    tag: &mut dyn FnMut(&str) -> Option<TagPose>,
) -> Option<SeatCamera> {
    let trace_from = tag("tag_body").map_or(origin, |t| t.origin) + Vec3::Z * 20.0;
    let out = |pos| {
        Some(SeatCamera {
            pos,
            gun_pitch_roll: None,
            snap: None,
            yaw_shake: 0.0,
            trace_from,
        })
    };
    if seat.class == CLASS_ARTILLERY && frac == 0.0 {
        return out(tag("tag_chasecam")?.origin);
    }
    if seat.pos == 2 {
        let g = tag("tag_secondary_gun")?;
        let [f, l, u] = g.axis;
        let mut eye =
            tag("tag_secondary_view").map_or(f * -20.0 + u * 6.5, |t| t.origin - g.origin);
        // The shake pulls the eye back along the gun, half a unit at most.
        if let Some(t) = gunner.shake {
            eye += f * (t * -0.5);
        }
        let [sf, sl, su] = gunner.sway;
        let pos = g.origin + eye + f * sf + l * sl - u * su;
        let [pitch, yaw, roll] = axis_to_angles(g.axis);
        // 0x30040c3d: off by more than 0.4 degrees of pitch, the client's
        // angles are put on the gun's.
        let snap = (vcod_common::pmove::angle_normalize180(view[0] - pitch).abs() > 0.4)
            .then_some([pitch, yaw]);
        // After the snap the shake lifts the pitch and wanders the yaw
        // (0x30040ce8..0x30040d26).
        let (lift, yaw_shake) = gunner
            .shake
            .map_or((0.0, 0.0), |t| (t * 0.5, shake_yaw(gunner.time_ms)));
        return Some(SeatCamera {
            pos,
            gun_pitch_roll: Some([pitch - lift, roll]),
            snap,
            yaw_shake,
            trace_from,
        });
    }
    let four_wheel = seat.class == CLASS_FOUR_WHEEL;
    if seat.own_weapon() || (frac == 0.0) == four_wheel {
        if four_wheel && let Some(t) = tag(seat_tag(seat.pos)) {
            let [f, _, u] = t.axis;
            return out(t.origin - f * 12.0 + u * 32.0);
        }
        if let Some(t) = tag("tag_aimdownbarrel") {
            return out(t.origin);
        }
        let t = tag("tag_barrel")?;
        let [f, l, u] = t.axis;
        return out(t.origin + f * 30.0 - l * 3.0 + u * 10.0);
    }
    // The chase camera: the chasecam's offset from the pivot, taken into
    // the pivot's frame and turned by the view.
    let t = tag(pivot_tag(seat.pos))?;
    let [tf, tl, tu] = t.axis;
    let offset = match tag("tag_chasecam") {
        Some(c) => {
            let o = c.origin - t.origin;
            if four_wheel { o * 2.5 } else { o }
        }
        None => tf * -200.0 + tu * 32.0,
    };
    let local = Vec3::new(offset.dot(tf), offset.dot(tl), offset.dot(tu));
    let [rf, rl, ru] = angles_to_axis_msvc([view[0], view[1], 0.0]).map(Vec3::from);
    let mut rotated = rf * local.x + rl * local.y + ru * local.z;
    if seat.class == CLASS_TANK {
        rotated.z *= 0.75;
    }
    if four_wheel && frac != 0.0 {
        rotated -= ru * 135.0;
    }
    let len = offset.length();
    let dist = rotated.length();
    if dist > 2.0 * len {
        rotated *= 2.0 * len / dist;
    } else if dist < 0.5 * len && dist > 0.0 {
        rotated *= 0.5 * len / dist;
    }
    out(t.origin + rotated)
}

/// The end of `CG_VehicleView`: a ±8 box from `trace_from` to the camera, retraced under 0x11 when
/// it started in a 0x200 brush; a hit lifts the camera `(1 - fraction) * 32`, and a second trace
/// from the start brings it back inside.
pub fn clip(cam: &SeatCamera, trace: &mut dyn FnMut(Vec3, Vec3, u32) -> (f32, Vec3, bool)) -> Vec3 {
    let (mut fraction, mut end, startsolid) = trace(cam.trace_from, cam.pos, 0x211);
    if startsolid {
        (fraction, end, _) = trace(cam.trace_from, cam.pos, 0x11);
    }
    if fraction == 1.0 {
        return cam.pos;
    }
    let raised = end + Vec3::Z * ((1.0 - fraction) * 32.0);
    (_, end, _) = trace(cam.trace_from, raised, 0x11);
    end
}

/// UO's black at a change of seat or of the driver's view, `cg.time` throughout: `CG_CalcFov`'s
/// seat arms (uo cgame 0x3003ffc0) and `CG_DrawFlashFade` (0x3001a7c0); coduo-vehicles.md 5.1.
#[derive(Default)]
pub struct SeatFade {
    /// The seat last drawn, 0 on foot.
    seat: i32,
    /// When the driver's hip and sighted views last drew.
    drew: [i32; 2],
    last_ms: i32,
    screen: Screen,
}

#[derive(Default)]
enum Screen {
    #[default]
    Clear,
    /// Since when.
    Black(i32),
    /// From black, since when.
    Rising(i32),
}

impl SeatFade {
    /// The black's alpha this frame.
    pub fn step(&mut self, seat: Option<Seat>, sighted: bool, now: i32) -> f32 {
        match seat {
            // Goes by the arm of a man on foot, which touches nothing here.
            Some(s) if s.own_weapon() => {}
            Some(s) => {
                let drew = &mut self.drew[usize::from(sighted)];
                let new_view = s.pos == 1 && !(self.last_ms..=now).contains(drew);
                *drew = now;
                if new_view || self.seat != s.pos {
                    self.screen = Screen::Black(now);
                }
                if !new_view {
                    self.seat = s.pos;
                }
            }
            None => {
                if std::mem::take(&mut self.seat) > 0 {
                    self.screen = Screen::Black(now);
                }
            }
        }
        self.last_ms = now;
        if let Screen::Black(since) = self.screen
            && now.wrapping_sub(since) > 50
        {
            self.screen = Screen::Rising(now);
        }
        match self.screen {
            Screen::Clear => 0.0,
            Screen::Black(_) => 1.0,
            Screen::Rising(since) => {
                let left = 1.0 - now.wrapping_sub(since) as f32 / 700.0;
                if left <= 0.0 {
                    self.screen = Screen::Clear;
                }
                left.max(0.0)
            }
        }
    }
}

/// `None` on foot or off a UO server.
pub fn of_snapshot(
    p: &vcod_common::net::protocol::Cod1Wire,
    s: &vcod_common::net::snapshot::Snapshot,
) -> Option<(Seat, u32, [f32; 3])> {
    use vcod_common::net::flags::{EF_IN_VEHICLE_V22, ET_VEHICLE_V22};
    let int = |n: PsField| s.ps.get(p, n);
    if !p.is_uo() || int(PsField::EFlags) & EF_IN_VEHICLE_V22 == 0 {
        return None;
    }
    let num = u32::try_from(int(PsField::ViewlockedEntNum)).ok()?;
    let ent = s
        .entities
        .get(&num)
        .filter(|e| e.get(p, EsField::EType) == ET_VEHICLE_V22)?;
    let seat = Seat {
        pos: int(PsField::VehPos),
        kind: int(PsField::VehType),
        class: ent.get(p, EsField::SurfType),
    };
    Some((seat, num, ent.angles(p)))
}

/// cgame 0x3003392b, first person: never in a tank's seats 1 and 2 nor a four-wheel's 2 and 3; in a
/// four-wheel's others only with the sight up, when the view leaves the seat for the chase camera.
/// `frac` is the predicted `fWeaponPosFrac`.
pub fn own_body_drawn(seat: Seat, frac: f32) -> bool {
    match seat.class {
        CLASS_FOUR_WHEEL => !matches!(seat.pos, 2 | 3) && frac != 0.0,
        CLASS_TANK => !matches!(seat.pos, 1 | 2),
        _ => true,
    }
}

/// `BG_PlayerStateToEntityState` (game 0x28004), enough for `entities::build_instances` to pose it,
/// with the seat packed into `surfType` and the vehicle in `otherEntityNum`.
pub fn own_body(
    p: &vcod_common::net::protocol::Cod1Wire,
    ps: &vcod_common::net::msg::PlayerState,
) -> vcod_common::net::msg::EntityState {
    use vcod_common::net::flags::{EF_DEAD, ET_PLAYER, PM_DEAD};
    use vcod_common::net::msg::EntityState;
    use vcod_common::net::trajectory::TR_INTERPOLATE;
    let int = |n: PsField| ps.get(p, n);
    let mut e = EntityState::null(p);
    e.number = int(PsField::ClientNum) as u32;
    let mut set = |f: EsField, v: i32| e.set(p, f, v);
    set(EsField::EType, ET_PLAYER);
    set(EsField::ClientNum, int(PsField::ClientNum));
    let dead = if int(PsField::PmType) >= PM_DEAD {
        EF_DEAD
    } else {
        0
    };
    set(EsField::EFlags, int(PsField::EFlags) & !EF_DEAD | dead);
    set(EsField::PosTrType, TR_INTERPOLATE);
    set(EsField::AposTrType, TR_INTERPOLATE);
    for (axis, (o, a)) in ps.origin(p).iter().zip(ps.viewangles(p)).enumerate() {
        set(EsField::POS_TR_BASE[axis], o.to_bits() as i32);
        set(EsField::APOS_TR_BASE[axis], a.to_bits() as i32);
    }
    for (to, from) in [
        (EsField::LegsAnim, PsField::LegsAnim),
        (EsField::TorsoAnim, PsField::TorsoAnim),
        (EsField::Weapon, PsField::Weapon),
        (EsField::GroundEntityNum, PsField::GroundEntityNum),
        (EsField::Leanf, PsField::Leanf),
        (EsField::FTorsoHeight, PsField::FTorsoHeight),
        (EsField::FTorsoPitch, PsField::FTorsoPitch),
        (EsField::FWaistPitch, PsField::FWaistPitch),
    ] {
        set(to, int(from));
    }
    // The wire's byte, signed, as a float (spectate.rs's `to_entity`).
    set(
        EsField::Angles2_1,
        f32::from(int(PsField::MovementDir) as u8 as i8).to_bits() as i32,
    );
    set(EsField::OtherEntityNum, int(PsField::ViewlockedEntNum));
    set(
        EsField::SurfType,
        int(PsField::VehPos) & 7
            | (int(PsField::VehType) & 7) << 3
            | (int(PsField::VehMotion) & 3) << 6,
    );
    e
}

/// `AxisToAngles`: wire pitch, yaw and roll of a `[forward, left, up]`.
pub fn axis_to_angles(axis: [Vec3; 3]) -> [f32; 3] {
    let [f, l, _] = axis;
    let yaw = f.y.atan2(f.x).to_degrees();
    let pitch = -f.z.atan2((f.x * f.x + f.y * f.y).sqrt()).to_degrees();
    let [_, l0, u0] = angles_to_axis_msvc([pitch, yaw, 0.0]).map(Vec3::from);
    let roll = l.dot(u0).atan2(l.dot(l0)).to_degrees();
    [pitch, yaw, roll]
}

/// 0x30040580: all riders but the gunner and the passenger with its own weapon have their view
/// turned with the vehicle: the pitch while `fWeaponPosFrac` is 0, the yaw while `eFlags` 0x200000
/// (look along the hull) is set.
#[derive(Default)]
pub struct FourWheelTurn {
    /// The vehicle's axis last frame.
    prev: Option<Mat3>,
}

impl FourWheelTurn {
    /// Forgets the vehicle: out of a seat, or in one this does not turn.
    pub fn reset(&mut self) {
        self.prev = None;
    }

    /// Pitch and yaw degrees; `None` when nothing is written.
    pub fn step(
        &mut self,
        view: [f32; 3],
        vehicle_angles: [f32; 3],
        sight_down: bool,
        hull_yaw: bool,
    ) -> Option<[f32; 2]> {
        let cur = mat(angles_to_axis_msvc(vehicle_angles).map(Vec3::from));
        let prev = self.prev.replace(cur)?;
        // Rows are the axes: V' = V * prev^T * cur.
        let v = mat(angles_to_axis_msvc(view).map(Vec3::from));
        let turned = v * prev.transpose() * cur;
        let rows = [turned.row(0), turned.row(1), turned.row(2)];
        let [pitch, yaw, _] = axis_to_angles(rows);
        let pitch = if sight_down { view[0] } else { pitch };
        let yaw = if hull_yaw { yaw } else { view[1] };
        Some([pitch, yaw])
    }
}

/// The roll 0x30040580 writes into the predicted `viewangles[2]`, degrees: the view before the
/// turn, taken into the vehicle's frame, its roll negated (0x30040770..0x3004078e).
pub fn seat_roll(view: [f32; 3], vehicle_angles: [f32; 3]) -> f32 {
    let v = mat(angles_to_axis_msvc(view).map(Vec3::from));
    let cur = mat(angles_to_axis_msvc(vehicle_angles).map(Vec3::from));
    let local = v * cur.transpose();
    -axis_to_angles([local.row(0), local.row(1), local.row(2)])[2]
}

/// A matrix whose rows are `axis`.
fn mat(axis: [Vec3; 3]) -> Mat3 {
    Mat3::from_cols(axis[0], axis[1], axis[2]).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_body_carries_the_lean_and_the_body_pitches() {
        use vcod_common::net::msg::PlayerState;
        use vcod_common::net::protocol::PROTOCOL_V1;
        let p = &PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            let i = PlayerState::field_index(p, name).expect(name);
            ps.fields[i] = v;
        };
        set("leanf", (-0.5f32).to_bits() as i32);
        set("fTorsoPitch", 12.5f32.to_bits() as i32);
        set("fWaistPitch", 4.0f32.to_bits() as i32);
        set("fTorsoHeight", 2.0f32.to_bits() as i32);
        // A leftward movement direction travels as its unsigned byte.
        set("movementDir", 0xd3);
        let e = own_body(p, &ps);
        assert_eq!(e.field_f32(p, "leanf"), -0.5);
        assert_eq!(e.field_f32(p, "fTorsoPitch"), 12.5);
        assert_eq!(e.field_f32(p, "fWaistPitch"), 4.0);
        assert_eq!(e.field_f32(p, "fTorsoHeight"), 2.0);
        assert_eq!(e.field_f32(p, "angles2[1]"), -45.0);
    }

    fn pose(origin: Vec3, angles: [f32; 3]) -> TagPose {
        TagPose {
            origin,
            axis: angles_to_axis_msvc(angles).map(Vec3::from),
        }
    }

    #[test]
    fn axis_to_angles_inverts_angles_to_axis() {
        for a in [[10.0, 30.0, 0.0], [-20.0, -150.0, 15.0], [5.0, 90.0, -40.0]] {
            let b = axis_to_angles(angles_to_axis_msvc(a).map(Vec3::from));
            for i in 0..3 {
                assert!((a[i] - b[i]).abs() < 1e-3, "{a:?} {b:?}");
            }
        }
    }

    /// The camera orbits `tag_turret` by the view.
    #[test]
    fn a_tank_driver_rides_the_chase_camera() {
        let seat = Seat {
            pos: 1,
            kind: 2,
            class: CLASS_TANK,
        };
        let turret = Vec3::new(0.0, 0.0, 100.0);
        let mut tag = |name: &str| match name {
            "tag_turret" => Some(pose(turret, [0.0; 3])),
            "tag_chasecam" => Some(pose(turret + Vec3::new(-200.0, 0.0, 40.0), [0.0; 3])),
            _ => None,
        };
        let ahead = camera(
            seat,
            [0.0, 0.0, 0.0],
            0.0,
            Vec3::ZERO,
            GunnerEye::default(),
            &mut tag,
        )
        .unwrap();
        assert!((ahead.pos - (turret + Vec3::new(-200.0, 0.0, 30.0))).length() < 1e-3);
        let back = camera(
            seat,
            [0.0, 180.0, 0.0],
            0.0,
            Vec3::ZERO,
            GunnerEye::default(),
            &mut tag,
        )
        .unwrap();
        assert!((back.pos - (turret + Vec3::new(200.0, 0.0, 30.0))).length() < 1e-2);
        // Sighted, the driver looks down the barrel.
        let mut tag = |name: &str| match name {
            "tag_aimdownbarrel" => Some(pose(Vec3::new(5.0, 6.0, 7.0), [0.0; 3])),
            _ => None,
        };
        let sighted = camera(
            seat,
            [0.0; 3],
            1.0,
            Vec3::ZERO,
            GunnerEye::default(),
            &mut tag,
        )
        .unwrap();
        assert_eq!(sighted.pos, Vec3::new(5.0, 6.0, 7.0));
    }

    /// The eye is `tag_secondary_view`.
    #[test]
    fn the_gunner_looks_along_its_gun() {
        let seat = Seat {
            pos: 2,
            kind: 2,
            class: CLASS_TANK,
        };
        let mut tag = |name: &str| match name {
            "tag_secondary_gun" => Some(pose(Vec3::ZERO, [-10.0, 45.0, 0.0])),
            "tag_secondary_view" => Some(pose(Vec3::new(1.0, 2.0, 3.0), [0.0; 3])),
            _ => None,
        };
        let on_gun = camera(
            seat,
            [-10.0, 45.0, 0.0],
            0.0,
            Vec3::ZERO,
            GunnerEye::default(),
            &mut tag,
        )
        .unwrap();
        assert_eq!(on_gun.pos, Vec3::new(1.0, 2.0, 3.0));
        assert!(on_gun.snap.is_none());
        let off = camera(
            seat,
            [20.0, 90.0, 0.0],
            0.0,
            Vec3::ZERO,
            GunnerEye::default(),
            &mut tag,
        )
        .unwrap();
        let [p, y] = off.snap.unwrap();
        assert!((p + 10.0).abs() < 1e-3 && (y - 45.0).abs() < 1e-3);
    }

    /// Up to half a unit back along the gun and half a degree up, on a 100 ms triangle.
    #[test]
    fn the_gunner_shakes_and_sways_on_its_gun() {
        assert_eq!(
            [0, 25, 50, 75, 100, 150].map(shake_phase),
            [0.0, 0.5, 1.0, 0.5, 0.0, 1.0]
        );
        let seat = Seat {
            pos: 2,
            kind: 2,
            class: CLASS_TANK,
        };
        let mut tag = |name: &str| match name {
            "tag_secondary_gun" => Some(pose(Vec3::ZERO, [0.0; 3])),
            "tag_secondary_view" => Some(pose(Vec3::new(-10.0, 0.0, 5.0), [0.0; 3])),
            _ => None,
        };
        let eye = GunnerEye {
            sway: [0.0, 1.0, 2.0],
            shake: Some(1.0),
            time_ms: 50,
        };
        let cam = camera(seat, [0.0; 3], 0.0, Vec3::ZERO, eye, &mut tag).unwrap();
        assert!(
            (cam.pos - Vec3::new(-10.5, 1.0, 3.0)).length() < 1e-4,
            "{}",
            cam.pos
        );
        assert_eq!(cam.gun_pitch_roll.unwrap()[0], -0.5);
        assert!(cam.yaw_shake.abs() <= 0.25);
        assert!(gunner_shakes(vcod_common::net::flags::EF_FIRING, 0));
        assert!(!gunner_shakes(vcod_common::net::flags::EF_FIRING, 6));
        assert!(!gunner_shakes(0, 0));
    }

    /// Only a jeep driver's, with the sight up (the chase camera).
    #[test]
    fn the_own_body_draws_where_the_view_leaves_the_seat() {
        let seat = |pos, class| Seat {
            pos,
            kind: class,
            class,
        };
        assert!(!own_body_drawn(seat(1, CLASS_FOUR_WHEEL), 0.0));
        assert!(own_body_drawn(seat(1, CLASS_FOUR_WHEEL), 1.0));
        assert!(!own_body_drawn(seat(3, CLASS_FOUR_WHEEL), 1.0));
        assert!(own_body_drawn(seat(4, CLASS_FOUR_WHEEL), 0.5));
        assert!(!own_body_drawn(seat(1, CLASS_TANK), 1.0));
        assert!(!own_body_drawn(seat(2, CLASS_TANK), 0.0));
        assert!(own_body_drawn(seat(1, CLASS_ARTILLERY), 0.0));
    }

    /// The jeep capture's driver: seat 1 of a four-wheel in `surfType`, the jeep in
    /// `otherEntityNum`.
    #[test]
    fn the_own_body_carries_the_seat() {
        use vcod_common::net::protocol::PROTOCOL_V22;
        let p = &PROTOCOL_V22;
        let frames = vcod_common::testing::fixture_frames(
            p,
            "net/gamestate-uo-jeep.bin",
            "net/snapshots-uo-jeep.bin",
        );
        let gunner_of = |s: &vcod_common::net::snapshot::Snapshot| {
            s.entities
                .values()
                .find(|e| e.field_i32(p, "eType") == 1 && e.field_i32(p, "surfType") & 7 == 2)
                .cloned()
        };
        let s = &frames
            .iter()
            .rev()
            .map(|f| &f.snapshot)
            .find(|s| gunner_of(s).is_some() && of_snapshot(p, s).is_some())
            .expect("a crewed frame");
        let (seat, num, _) = of_snapshot(p, s).unwrap();
        let e = own_body(p, &s.ps);
        assert_eq!(e.number, s.ps.field_i32(p, "clientNum") as u32);
        assert_eq!(e.field_i32(p, "otherEntityNum"), num as i32);
        assert_eq!(e.field_i32(p, "surfType") & 7, seat.pos);
        assert_eq!(e.field_i32(p, "surfType") >> 3 & 7, seat.kind);
        assert_eq!(e.origin(p), s.ps.origin(p));
        // The gunner's entity in the same capture packs the same way.
        let gunner = gunner_of(s).unwrap();
        assert_eq!(gunner.field_i32(p, "otherEntityNum"), num as i32);
    }

    #[test]
    fn the_black_comes_with_a_new_seat_and_the_driver_s_new_view() {
        let seat = |pos, class| {
            Some(Seat {
                pos,
                kind: class,
                class,
            })
        };
        let (driver, gunner) = (seat(1, CLASS_TANK), seat(2, CLASS_TANK));
        let (jeep, rider) = (seat(1, CLASS_FOUR_WHEEL), seat(3, CLASS_FOUR_WHEEL));
        // From a second in the first view, a frame of 20 ms into the other.
        let turns = |from: (Option<Seat>, bool), to: (Option<Seat>, bool)| {
            let mut f = SeatFade::default();
            for now in (20..2000).step_by(20) {
                f.step(from.0, from.1, now);
            }
            f.step(to.0, to.1, 2000) == 1.0
        };
        for (from, to, black, what) in [
            ((None, false), (driver, false), true, "getting in"),
            ((driver, false), (gunner, false), true, "the next seat"),
            ((driver, false), (driver, true), true, "the driver's sight"),
            ((driver, true), (driver, false), true, "and back"),
            ((gunner, false), (gunner, true), false, "the gunner's"),
            ((driver, true), (driver, true), false, "nothing new"),
            ((gunner, false), (None, false), true, "getting out"),
            ((None, false), (rider, false), false, "a jeep's passenger"),
            ((jeep, false), (rider, false), false, "to his seat"),
            ((None, false), (None, true), false, "on foot"),
        ] {
            assert_eq!(turns(from, to), black, "{what}");
        }
        for start in [1000i32, i32::MAX - 20] {
            let mut f = SeatFade::default();
            let mut at = |ms: i32| f.step(gunner, false, start.wrapping_add(ms));
            let alphas = [0, 40, 100, 450].map(&mut at);
            assert_eq!(alphas, [1.0, 1.0, 1.0, 0.5], "from {start}");
        }
    }

    #[test]
    fn the_turn_sway_runs_over_the_clocks_wrap() {
        let mut gun = crate::play::recoil::tests::carbine();
        gun.aim.sway_max_angle = [30.0; 2];
        gun.aim.sway_lerp_speed = [6.0; 2];
        gun.aim.sway_horiz_scale = [0.1; 2];
        let sway = |start: i32| {
            let mut s = GunnerSway::default();
            (0..10).fold([0.0; 3], |_, i: i32| {
                let view = [0.0, i as f32 * 5.0, 0.0];
                s.step(0.0, &gun, view, start.wrapping_add(i * 16))
            })
        };
        assert_eq!(sway(i32::MAX - 70), sway(1000));
        assert_ne!(sway(1000), [0.0; 3]);
    }

    #[test]
    fn a_clipped_camera_rises_by_what_was_cut() {
        let cam = SeatCamera {
            pos: Vec3::new(100.0, 0.0, 0.0),
            gun_pitch_roll: None,
            snap: None,
            yaw_shake: 0.0,
            trace_from: Vec3::ZERO,
        };
        let mut wall = |a: Vec3, b: Vec3, _mask: u32| {
            let f = if b.x > 50.0 { 50.0 / (b.x - a.x) } else { 1.0 };
            (f, a + (b - a) * f, false)
        };
        let at = clip(&cam, &mut wall);
        assert_eq!(at.x, 50.0);
        assert!(at.z > 0.0);
    }

    #[test]
    fn a_four_wheel_turns_its_riders() {
        let mut t = FourWheelTurn::default();
        assert!(
            t.step([0.0, 30.0, 0.0], [0.0, 0.0, 0.0], false, true)
                .is_none()
        );
        let [p, y] = t
            .step([0.0, 30.0, 0.0], [0.0, 10.0, 0.0], false, true)
            .unwrap();
        assert!(p.abs() < 1e-3 && (y - 40.0).abs() < 1e-3, "{p} {y}");
        // Without the hull flag the yaw stays.
        let [_, y] = t
            .step([0.0, 30.0, 0.0], [0.0, 20.0, 0.0], false, false)
            .unwrap();
        assert_eq!(y, 30.0);
    }

    /// The hull's roll straight ahead, its opposite looking back, its pitch looking aside.
    #[test]
    fn a_four_wheel_rolls_its_riders_with_the_hull() {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let r = seat_roll([0.0, 30.0, 0.0], [0.0, 30.0, 10.0]);
        assert!(near(r, 10.0), "{r}");
        let r = seat_roll([0.0, 210.0, 0.0], [0.0, 30.0, 10.0]);
        assert!(near(r, -10.0), "{r}");
        let r = seat_roll([-20.0, 75.0, 0.0], [0.0, 75.0, 0.0]);
        assert!(near(r, 0.0), "{r}");
        // A nose-up hull (wire pitch -8) rolls a view to its left by 8 one way
        // and a view to its right by 8 the other.
        let left = seat_roll([0.0, 120.0, 0.0], [-8.0, 30.0, 0.0]);
        let right = seat_roll([0.0, -60.0, 0.0], [-8.0, 30.0, 0.0]);
        assert!(
            near(left.abs(), 8.0) && near(left, -right),
            "{left} {right}"
        );
    }
}
