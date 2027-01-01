//! The ten `scriptent` mover verbs (object model doc 9). Each builds a plan in
//! `crate::game::mover`; nothing is integrated here. Units and curves: cod11-movers.md.

use super::args::as_vector;
use crate::game::builtins::entity::entity_receiver;
use crate::game::host::GameHost;
use crate::game::mover::Ramp;
use glam::Vec3;
use vcod_gsc::{Cx, EntId, ErrorKind, Host, Value};

use super::{Builtin, Recv, Ret};

pub const NAMES: &[(&str, Builtin)] = &[
    ("moveto", move_to),
    ("movex", move_x),
    ("movey", move_y),
    ("movez", move_z),
    ("movegravity", move_gravity),
    ("rotateto", rotate_to),
    ("rotatepitch", rotate_pitch),
    ("rotateyaw", rotate_yaw),
    ("rotateroll", rotate_roll),
    ("rotatevelocity", rotate_velocity),
];

/// The classnames retail's own handlers accept. Anything else is the fatal
/// `entity N is not a script_brushmodel, script_model, or script_origin`
/// (movers doc, section 1), which cost the probe that measured it a run.
const MOVABLE: [&str; 3] = ["script_brushmodel", "script_model", "script_origin"];

/// The receiver past the class gate, and the `(duration, accel, decel)` triple every verb but
/// `moveGravity` ends with; `first` is the duration's index. [`ramped`] adds the triple's checks.
fn call(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    args: &[Value],
    first: usize,
    what: &'static str,
) -> Result<(EntId, Ramp), ErrorKind> {
    let id = movable(host, cx, recv)?;
    let Some(secs) = args.get(first).and_then(|v| cx.as_float(*v)) else {
        return Err(ErrorKind::BadType(what));
    };
    let accel = args
        .get(first + 1)
        .and_then(|v| cx.as_float(*v))
        .unwrap_or(0.0);
    let decel = args
        .get(first + 2)
        .and_then(|v| cx.as_float(*v))
        .unwrap_or(0.0);
    Ok((id, Ramp::new(secs, accel, decel)))
}

fn movable(host: &mut GameHost, cx: &mut Cx, recv: Recv) -> Result<EntId, ErrorKind> {
    let id = entity_receiver(recv)?;
    let classname = {
        let atom = cx.intern_folded("classname");
        match host.get_field(cx, id, atom) {
            Value::String(s) => cx.resolve(s).to_string(),
            _ => String::new(),
        }
    };
    // CoD4's gate takes a `light` too (0x809b658), the one game whose
    // spawn keeps one (cod4-world.md 3.5.2.1).
    let lights = host.profile.spawn.primary_light.is_some();
    if lights && classname == "light" {
        return Ok(id);
    }
    if !MOVABLE.contains(&classname.as_str()) {
        return Err(ErrorKind::BadType(if lights {
            "not a script_brushmodel, script_model, script_origin, or light"
        } else {
            "not a script_brushmodel, script_model, or script_origin"
        }));
    }
    Ok(id)
}

/// Whether the verb is a no-op: each verb returns right after the class
/// gate on a team slave (`flags & 4`; 1.1d `ScriptEntCmd_MoveTo` 0x6041c,
/// 1.5b 0x64746, UO 0x70865), arguments unread (cod11-movers.md 25).
fn slave(host: &mut GameHost, cx: &mut Cx, recv: Recv) -> Result<bool, ErrorKind> {
    let id = movable(host, cx, recv)?;
    Ok(host.ents.get(id).is_some_and(|e| e.team.slave))
}

/// [`call`] for a verb that checks its time and ramps ([`Ramp::check`]).
fn ramped(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    args: &[Value],
    first: usize,
    what: &'static str,
) -> Result<(EntId, Ramp), ErrorKind> {
    let (id, m) = call(host, cx, recv, args, first, what)?;
    m.check().map_err(ErrorKind::BadType)?;
    Ok((id, m))
}

/// Every verb ends in `trap_LinkEntity`, whose snap rounds a component of `.angles` within a
/// thousandth of an integer (`link_snap`). A rotate sets the angles to its start first, a move the
/// `origin`.
fn linked(host: &mut GameHost, cx: &mut Cx, id: EntId, origin: Option<Vec3>, angles: Vec3) {
    if let Some(o) = origin {
        let atom = cx.intern_folded("origin");
        let _ = host.write_field(cx, id, atom, Value::Vector(o.into()));
    }
    let atom = cx.intern_folded("angles");
    let v = Value::Vector((host.profile.link_snap)(angles).into());
    let _ = host.write_field(cx, id, atom, v);
    crate::game::mover::relink(host, cx, id);
}

/// `self moveTo(destination, time [, accel, decel])`: an absolute point.
pub fn move_to(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    if slave(host, cx, recv)? {
        return Ok(Value::Undefined);
    }
    let (id, m) = ramped(host, cx, recv, args, 1, "moveTo takes a point and a time")?;
    let Some(dest) = args.first().and_then(as_vector) else {
        return Err(ErrorKind::BadType("moveTo takes a point and a time"));
    };
    let from = host.vec_field(cx, id, "origin");
    let now = host.level_time_ms;
    let start = host.movers.move_to(id, now, from, dest, m);
    let angles = host.vec_field(cx, id, "angles");
    linked(host, cx, id, Some(start), angles);
    Ok(Value::Undefined)
}

/// `self moveX(distance, time [, accel, decel])` and its two siblings: a
/// signed displacement along one axis, not a coordinate (movers doc, 3).
fn move_axis(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    args: &[Value],
    axis: usize,
    what: &'static str,
) -> Ret {
    if slave(host, cx, recv)? {
        return Ok(Value::Undefined);
    }
    let (id, m) = ramped(host, cx, recv, args, 1, what)?;
    let Some(d) = args.first().and_then(|v| cx.as_float(*v)) else {
        return Err(ErrorKind::BadType(what));
    };
    let from = host.vec_field(cx, id, "origin");
    let mut dest = from;
    dest[axis] += d;
    let now = host.level_time_ms;
    let start = host.movers.move_to(id, now, from, dest, m);
    let angles = host.vec_field(cx, id, "angles");
    linked(host, cx, id, Some(start), angles);
    Ok(Value::Undefined)
}

pub fn move_x(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    move_axis(host, cx, recv, args, 0, "moveX takes a distance and a time")
}

pub fn move_y(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    move_axis(host, cx, recv, args, 1, "moveY takes a distance and a time")
}

pub fn move_z(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    move_axis(host, cx, recv, args, 2, "moveZ takes a distance and a time")
}

/// `self moveGravity(velocity, time)`: an initial velocity in units per
/// second on a gravity trajectory. The time is when `movedone` comes, not
/// when the motion stops (movers doc, section 5).
pub fn move_gravity(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    if slave(host, cx, recv)? {
        return Ok(Value::Undefined);
    }
    let what = "moveGravity takes a velocity and a time";
    let (id, m) = call(host, cx, recv, args, 1, what)?;
    let Some(v) = args.first().and_then(as_vector) else {
        return Err(ErrorKind::BadType(what));
    };
    let from = host.vec_field(cx, id, "origin");
    let now = host.level_time_ms;
    host.movers.move_gravity(id, now, from, v, m.secs);
    let angles = host.vec_field(cx, id, "angles");
    linked(host, cx, id, None, angles);
    Ok(Value::Undefined)
}

/// `self rotateTo(angles, time [, accel, decel])`: an absolute angle set.
pub fn rotate_to(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    if slave(host, cx, recv)? {
        return Ok(Value::Undefined);
    }
    let what = "rotateTo takes angles and a time";
    let (id, m) = ramped(host, cx, recv, args, 1, what)?;
    let Some(dest) = args.first().and_then(as_vector) else {
        return Err(ErrorKind::BadType(what));
    };
    let from = host.vec_field(cx, id, "angles");
    // Each target component is taken to within 180 of `r.currentAngles`,
    // `AngleSubtract(dest, cur) + cur` on the x87 stack (0x60ad0..0x60afb).
    let near = |d: f32, c: f32| {
        let mut a = vcod_common::fguard::turns64(f64::from(d) - f64::from(c));
        while a > 180.0 {
            a -= 360.0;
        }
        while a < -180.0 {
            a += 360.0;
        }
        (a + f64::from(c)) as f32
    };
    let dest = Vec3::new(
        near(dest.x, from.x),
        near(dest.y, from.y),
        near(dest.z, from.z),
    );
    let now = host.level_time_ms;
    let start = host.movers.rotate_to(id, now, from, dest, m);
    linked(host, cx, id, None, start);
    Ok(Value::Undefined)
}

/// `self rotateYaw(degrees, time [, accel, decel])` and its two siblings: a
/// signed delta on one axis, which is what a second call on one entity
/// measured (movers doc, section 3).
fn rotate_axis(
    host: &mut GameHost,
    cx: &mut Cx,
    recv: Recv,
    args: &[Value],
    axis: usize,
    what: &'static str,
) -> Ret {
    if slave(host, cx, recv)? {
        return Ok(Value::Undefined);
    }
    let (id, m) = ramped(host, cx, recv, args, 1, what)?;
    let Some(d) = args.first().and_then(|v| cx.as_float(*v)) else {
        return Err(ErrorKind::BadType(what));
    };
    let from = host.vec_field(cx, id, "angles");
    let mut dest = from;
    dest[axis] += d;
    let now = host.level_time_ms;
    let start = host.movers.rotate_to(id, now, from, dest, m);
    linked(host, cx, id, None, start);
    Ok(Value::Undefined)
}

pub fn rotate_pitch(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let what = "rotatePitch takes an angle and a time";
    rotate_axis(host, cx, recv, args, 0, what)
}

pub fn rotate_yaw(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let what = "rotateYaw takes an angle and a time";
    rotate_axis(host, cx, recv, args, 1, what)
}

pub fn rotate_roll(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    let what = "rotateRoll takes an angle and a time";
    rotate_axis(host, cx, recv, args, 2, what)
}

/// `self rotateVelocity(degreesPerSecond, time, accel, decel)`: the angle
/// covered is the velocity times the duration, which is where a `(0,180,0)`
/// over two seconds landing back on zero came from.
pub fn rotate_velocity(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    if slave(host, cx, recv)? {
        return Ok(Value::Undefined);
    }
    let what = "rotateVelocity takes a velocity and a time";
    let (id, m) = ramped(host, cx, recv, args, 1, what)?;
    let Some(v) = args.first().and_then(as_vector) else {
        return Err(ErrorKind::BadType(what));
    };
    let from = host.vec_field(cx, id, "angles");
    let now = host.level_time_ms;
    let start = host.movers.rotate_velocity(id, now, from, v, m);
    linked(host, cx, id, None, start);
    Ok(Value::Undefined)
}

/// CoD4's `self vibrate(direction, amplitude, period, time)` (0x809bad0): a rocking of `amplitude`
/// degrees, its top toward `direction` in the world. Nothing is linked. The error for a period of
/// 0, by which 1.7 divides, is vcod's own.
pub fn vibrate(host: &mut GameHost, cx: &mut Cx, recv: Recv, args: &[Value]) -> Ret {
    const USAGE: &str = "illegal call to vibrate()";
    let id = movable(host, cx, recv)?;
    let [direction, amplitude, period, secs] = args else {
        return Err(ErrorKind::BadType(USAGE));
    };
    let direction = as_vector(direction).ok_or(ErrorKind::BadType(USAGE))?;
    let number = |v| super::args::float(cx, Some(v), USAGE);
    let (amplitude, period, secs) = (number(amplitude)?, number(period)?, number(secs)?);
    if (period * 1000.0) as i32 == 0 {
        return Err(ErrorKind::BadType("vibrate: the period is 0"));
    }
    let from = host.vec_field(cx, id, "angles");
    let [forward, right, _] = vcod_common::x87::angle_vectors_libm(from);
    let push = vcod_common::x87::normalize_to(direction) * amplitude;
    let along = |axis| vcod_common::x87::dot(axis, push) as f32;
    let sway = Vec3::new(along(forward), 0.0, along(right));
    let now = host.level_time_ms;
    host.movers.vibrate(id, now, from, sway, period, secs);
    Ok(Value::Undefined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::testing::fixture;
    use vcod_common::net::trajectory::Trajectory;
    use vcod_gsc::Target;

    /// A `script_origin` at a known spot, the shape every test here starts
    /// from.
    fn mover(host: &mut GameHost, cx: &mut Cx, origin: [f32; 3]) -> EntId {
        let e = host.ents.spawn(cx).unwrap();
        let class = cx.intern_folded("classname");
        let v = Value::String(cx.intern_exact("script_origin"));
        host.set_field(cx, e, class, v).unwrap();
        let o = cx.intern_folded("origin");
        host.set_field(cx, e, o, Value::Vector(origin)).unwrap();
        let a = cx.intern_folded("angles");
        host.set_field(cx, e, a, Value::Vector([0.0; 3])).unwrap();
        e
    }

    /// A retail trace: script reads one frame behind the trajectory (movers doc 2, 4, 8).
    #[test]
    fn moveto_reproduces_the_retail_per_frame_trace() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = mover(&mut host, cx, [100.0, 0.0, 100.0]);
            host.level_time_ms = 1050;
            let dest = Value::Vector([600.0, 0.0, 100.0]);
            move_to(
                &mut host,
                cx,
                Some(Target::Entity(e)),
                &[dest, Value::Int(1)],
            )
            .unwrap();

            // The threads read each frame ahead of its entity pass, and a
            // notify the pass raises reaches them on the next frame.
            let mut done = crate::game::mover::run(&mut host, cx);
            for frame in 22..=45 {
                host.level_time_ms = frame * 50;
                let x = host.vec_field(cx, e, "origin").x;
                let want = (100.0 + 0.5 * (frame - 22) as f32 * 50.0).min(600.0);
                assert!(
                    (x - want).abs() < 0.01,
                    "level time {}: x {x} want {want}",
                    frame * 50
                );
                assert_eq!(
                    !done.is_empty(),
                    frame * 50 >= 2100,
                    "movedone at level time {}",
                    frame * 50
                );
                done.extend(crate::game::mover::run(&mut host, cx));
            }
            assert_eq!(done.len(), 1, "one movedone: {done:?}");
            assert_eq!(done[0], crate::game::mover::MOVEDONE);
        });
    }

    #[test]
    fn an_origin_write_after_a_move_stands() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = mover(&mut host, cx, [100.0, 0.0, 100.0]);
            let t = Some(Target::Entity(e));
            let dest = Value::Vector([600.0, 0.0, 100.0]);
            move_to(&mut host, cx, t, &[dest, Value::Int(1)]).unwrap();
            host.level_time_ms = 1050;
            crate::game::mover::run(&mut host, cx);
            assert!((host.vec_field(cx, e, "origin").x - 600.0).abs() < 0.01);
            let origin = cx.intern_folded("origin");
            let b = [0.0, 300.0, 50.0];
            host.set_field(cx, e, origin, Value::Vector(b)).unwrap();
            let angles = cx.intern_folded("angles");
            host.set_field(cx, e, angles, Value::Vector([0.0, 45.0, 0.0]))
                .unwrap();
            for frame in 22..26 {
                host.level_time_ms = frame * 50;
                crate::game::mover::run(&mut host, cx);
                assert_eq!(host.vec_field(cx, e, "origin"), Vec3::from(b));
            }
            let (pos, _) = host.movers.wire(e, host.level_time_ms).unwrap();
            assert_eq!(pos.base, Vec3::from(b));

            // Written during the move: the written group rests, the other runs to its notify.
            let secs = Value::Int(2);
            let half = Value::Float(0.5);
            let ramps = [Value::Int(90), secs, half, half];
            let spin = [Value::Vector([0.0, 45.0, 0.0]), secs];
            let fall = [Value::Vector([20.0, 0.0, 300.0]), secs];
            let sway = [
                Value::Vector([1.0, 1.0, 0.0]),
                Value::Int(5),
                half,
                Value::Int(1),
            ];
            let writes: [(&str, Builtin, &[Value], &str, i32); 8] = [
                ("moveX", move_x, &ramps[..2], "origin", 1000),
                ("moveX speeding up", move_x, &ramps, "origin", 250),
                ("moveX slowing down", move_x, &ramps, "origin", 1750),
                ("moveGravity", move_gravity, &fall, "origin", 1000),
                ("rotateYaw", rotate_yaw, &ramps[..2], "angles", 1000),
                ("rotateYaw slowing down", rotate_yaw, &ramps, "angles", 1750),
                ("rotateVelocity", rotate_velocity, &spin, "angles", 1000),
                ("vibrate", vibrate, &sway, "angles", 500),
            ];
            for (name, verb, args, field, at) in writes {
                let e = mover(&mut host, cx, [100.0, 0.0, 100.0]);
                let t = Some(Target::Entity(e));
                let start = host.level_time_ms;
                verb(&mut host, cx, t, args).unwrap();
                let moves = field == "origin";
                let (other, done): (Builtin, _) = match moves {
                    true => (rotate_yaw, "rotatedone"),
                    false => (move_x, "movedone"),
                };
                other(&mut host, cx, t, &ramps[..2]).unwrap();
                let mut notifies = Vec::new();
                while host.level_time_ms < start + 2200 {
                    host.level_time_ms += 50;
                    notifies.extend(crate::game::mover::run(&mut host, cx));
                    if host.level_time_ms == start + at {
                        let field = cx.intern_folded(field);
                        host.set_field(cx, e, field, Value::Vector(b)).unwrap();
                        let (pos, apos) = host.movers.wire(e, start + at).unwrap();
                        let (group, runs) = if moves { (pos, apos) } else { (apos, pos) };
                        let rest = Trajectory {
                            base: b.into(),
                            ..Trajectory::default()
                        };
                        assert_eq!(group, rest, "{name}: the written group");
                        assert_eq!(runs.tr_type, 3, "{name}: the other group");
                    }
                }
                assert_eq!(host.vec_field(cx, e, field), Vec3::from(b), "{name}");
                assert_eq!(notifies, [done], "{name}");
            }
        });
    }

    /// UO's windmills (movers doc 9.1).
    #[test]
    fn a_mover_that_only_turns_is_sent_and_pushes_at_its_origin() {
        use vcod_common::net::protocol::PROTOCOL_V1;
        let (mut vm, mut host) = fixture();
        host.world = Some(std::rc::Rc::new(crate::world::World::bare(
            vcod_common::collision::ramp_test_world(10.0, 0.0, 512.0),
        )));
        let sent = |host: &mut GameHost, cx: &mut Cx, e: EntId| {
            let ents = crate::game::wire::packet_entities(host, cx, &PROTOCOL_V1);
            let read = |words| Trajectory::read(&ents[&e.0], &PROTOCOL_V1, words);
            (read(Trajectory::POS), read(Trajectory::APOS))
        };
        let turn = Value::Vector([0.0, 360.0, 0.0]);
        let verbs: [(&str, Builtin, Value); 5] = [
            ("rotateTo", rotate_to, Value::Vector([0.0, 90.0, 0.0])),
            ("rotatePitch", rotate_pitch, Value::Int(-360)),
            ("rotateYaw", rotate_yaw, Value::Int(360)),
            ("rotateRoll", rotate_roll, Value::Int(360)),
            ("rotateVelocity", rotate_velocity, turn),
        ];
        vm.with_cx(|cx| {
            for (name, verb, by) in verbs {
                let [a, b] = [[4356.0, -8724.0, 1162.0], [300.0, 200.0, 100.0]];
                let class = Value::String(cx.intern_exact("script_brushmodel"));
                let spawned = crate::game::builtins::entity::spawn(
                    &mut host,
                    cx,
                    None,
                    &[class, Value::Vector(a)],
                );
                let Value::Entity(e) = spawned.unwrap() else {
                    panic!("spawn returns the entity");
                };
                let t = Some(Target::Entity(e));
                host.level_time_ms = 1000;
                verb(&mut host, cx, t, &[by, Value::Int(10)]).unwrap();
                let (pos, apos) = sent(&mut host, cx, e);
                assert_eq!(pos.base, Vec3::from(a), "{name}");
                assert_eq!((pos.tr_type, apos.tr_type), (0, 3), "{name}");

                let pushed_about = |host: &mut GameHost, cx: &mut Cx| {
                    host.level_time_ms += 50;
                    let step = crate::game::mover::evaluate(host, cx, e, false).unwrap();
                    let (lo, hi) = step.moved_box.unwrap();
                    (lo + hi) * 0.5
                };
                assert!(pushed_about(&mut host, cx).distance(a.into()) < 1.0);
                let origin = cx.intern_folded("origin");
                host.set_field(cx, e, origin, Value::Vector(b)).unwrap();
                let (pos, apos) = sent(&mut host, cx, e);
                assert_eq!(
                    pos.base,
                    Vec3::from(b),
                    "{name}, `.origin` written mid-turn"
                );
                assert_eq!(apos.tr_type, 3, "{name} goes on turning");
                let at = pushed_about(&mut host, cx);
                assert!(at.distance(b.into()) < 1.0, "{name} pushes about {at}");

                move_x(&mut host, cx, t, &[Value::Int(100), Value::Int(1)]).unwrap();
                let (pos, _) = sent(&mut host, cx, e);
                assert_eq!(
                    (pos.tr_type, pos.base),
                    (3, b.into()),
                    "{name}, then a move"
                );

                // Rolled upright by an `.angles` write, its clip leaves the spot beside it.
                let world = host.world.clone().unwrap();
                let angles = cx.intern_folded("angles");
                for (roll, stands) in [(0.0, true), (90.0, false)] {
                    host.set_field(cx, e, angles, Value::Vector([0.0, 0.0, roll]))
                        .unwrap();
                    let at = Vec3::from(b) + Vec3::Y * 300.0;
                    let [from, to] = [at + Vec3::Z * 8.0, at - Vec3::Z * 4.0];
                    let hit = (world.collision).entity_trace(from, to, u32::MAX, 1.0, None);
                    assert_eq!(hit.is_some(), stands, "{name}, then rolled {roll}");
                }
            }
        });
    }

    /// `m vibrate((1, 1, 0), 5, 0.5, 1)` at yaw 30 on retail 1.7 (cod4-gsc.md 9.5.1): the pitch and
    /// roll scripts read frame by frame, ten a period, and one `rotatedone` a period past the time.
    #[test]
    fn vibrate_reproduces_the_retail_per_frame_trace() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = mover(&mut host, cx, [0.0; 3]);
            let t = Some(Target::Entity(e));
            let yaw = Value::Vector([0.0, 30.0, 0.0]);
            let a = cx.intern_folded("angles");
            host.set_field(cx, e, a, yaw).unwrap();
            let toward = Value::Vector([1.0, 1.0, 0.0]);
            let args = |period| [toward, Value::Int(5), Value::Float(period), Value::Int(1)];
            assert!(vibrate(&mut host, cx, t, &args(0.5)[..3]).is_err());
            assert!(vibrate(&mut host, cx, t, &args(0.0)).is_err());
            host.level_time_ms = 4450;
            vibrate(&mut host, cx, t, &args(0.5)).unwrap();
            let half = [
                (0.0, 0.0),
                (2.83878, -0.76065),
                (4.59325, -1.23076),
                (4.59325, -1.23076),
                (2.83878, -0.76065),
            ];
            for frame in 0..=31 {
                host.level_time_ms = 4450 + frame * 50;
                let done = crate::game::mover::run(&mut host, cx);
                let (sway, k) = (half[frame as usize % 5], frame / 5 % 2 * -2 + 1);
                let (pitch, roll) = if frame < 30 { sway } else { (0.0, 0.0) };
                let want = Vec3::new(pitch * k as f32, 30.0, roll * k as f32);
                let got = host.vec_field(cx, e, "angles");
                assert!(got.distance(want) < 0.01, "frame {frame}: {got} for {want}");
                assert_eq!(done.len(), usize::from(frame == 30), "frame {frame}");
            }
        });
    }

    #[test]
    fn rotateto_a_huge_angle_returns() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            for (angle, want) in [(1e30, None), (f32::INFINITY, None), (540.0, Some(180.0))] {
                let e = mover(&mut host, cx, [0.0; 3]);
                let t = Some(Target::Entity(e));
                let dest = Value::Vector([angle, 0.0, 0.0]);
                host.level_time_ms = 1000;
                rotate_to(&mut host, cx, t, &[dest, Value::Int(1)]).unwrap();
                host.level_time_ms = 2050;
                crate::game::mover::run(&mut host, cx);
                let x = host.vec_field(cx, e, "angles").x;
                assert!((-180.0..=180.0).contains(&x), "{angle}: {x}");
                assert!(want.is_none_or(|w| w == x), "{angle}: {x}");
            }
        });
    }

    #[test]
    fn the_axis_verbs_take_deltas() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = mover(&mut host, cx, [100.0, 0.0, 100.0]);
            let t = Some(Target::Entity(e));

            move_x(&mut host, cx, t, &[Value::Int(500), Value::Int(2)]).unwrap();
            host.level_time_ms = 2050;
            crate::game::mover::run(&mut host, cx);
            assert!((host.vec_field(cx, e, "origin").x - 600.0).abs() < 0.01);

            for (start, want) in [(2050, 90.0), (5000, 180.0)] {
                host.level_time_ms = start;
                rotate_yaw(&mut host, cx, t, &[Value::Int(90), Value::Int(2)]).unwrap();
                host.level_time_ms = start + 2050;
                crate::game::mover::run(&mut host, cx);
                let yaw = host.vec_field(cx, e, "angles").y;
                assert!((yaw - want).abs() < 0.01, "yaw {yaw} want {want}");
            }
        });
    }

    #[test]
    fn a_mover_verb_is_refused_on_anything_but_the_three_classes() {
        let (mut vm, mut host) = fixture();
        vm.with_cx(|cx| {
            let e = mover(&mut host, cx, [0.0; 3]);
            let t = Some(Target::Entity(e));

            let v = Value::Vector([250.0, 250.0, 250.0]);
            assert!(move_gravity(&mut host, cx, t, &[v, Value::Int(12)]).is_ok());
            let full = [v, Value::Int(1), Value::Int(0), Value::Int(0)];
            assert!(rotate_velocity(&mut host, cx, t, &full).is_ok());
            // Accel and decel are optional, as on every rotate (0x60e4d).
            assert!(rotate_velocity(&mut host, cx, t, &full[..2]).is_ok());
            assert!(rotate_velocity(&mut host, cx, t, &full[..1]).is_err());
            assert!(move_gravity(&mut host, cx, t, &[v]).is_err());
            assert!(move_gravity(&mut host, cx, None, &[v, Value::Int(12)]).is_err());

            let item = host.ents.spawn(cx).unwrap();
            let class = cx.intern_folded("classname");
            let w = Value::String(cx.intern_exact("mpweapon_panzerfaust"));
            host.set_field(cx, item, class, w).unwrap();
            assert!(
                move_z(
                    &mut host,
                    cx,
                    Some(Target::Entity(item)),
                    &[Value::Int(96), Value::Int(2)]
                )
                .is_err()
            );
        });
    }
}
