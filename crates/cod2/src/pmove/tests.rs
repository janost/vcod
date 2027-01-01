//! One test per CoD2 rule, each against the value the decompile's
//! arithmetic gives (docs/research/cod2-movement.md).

use glam::Vec3;
use vcod_common::collision::{CollisionWorld, ramp_test_world, test_world};
use vcod_common::movetrace::MoveWorld;
use vcod_common::net::protocol::ENTITYNUM_WORLD;
use vcod_common::patch::Arith;

use super::*;

fn world(extra: &[(Vec3, Vec3)]) -> CollisionWorld {
    test_world(extra).under(Arith::Stored)
}

fn cmd(time: i32, buttons: i32, forward: i8, right: i8) -> UserCmd2 {
    UserCmd2 {
        server_time: time,
        buttons,
        forward_move: forward,
        right_move: right,
        ..Default::default()
    }
}

/// Runs `n` 50 ms cmds of `buttons`/`forward` from `ps`'s clock.
fn run(ps: &mut PlayerState, w: &CollisionWorld, n: usize, buttons: i32, forward: i8) {
    let mut old = cmd(ps.command_time, 0, 0, 0);
    for _ in 0..n {
        let c = cmd(ps.command_time + 50, buttons, forward, 0);
        player_step(ps, &c, &mut old, MoveWorld::bare(w), Rules::default(), 0.0);
    }
}

fn standing(w: &CollisionWorld) -> PlayerState {
    let mut ps = PlayerState::spawn(Vec3::new(0.0, 0.0, 0.125), 0.0, 1000);
    run(&mut ps, w, 2, 0, 0);
    assert!(ps.on_ground());
    ps
}

#[test]
fn the_clip_backs_off_a_thousandth_of_the_dot_either_way() {
    let n = Vec3::Z;
    let into = clip_velocity(Vec3::new(100.0, 0.0, -100.0), n);
    // backoff = -100 - |-100| * 0.001f, then in + n * -backoff, stored.
    let k = f64::from(f32::from_bits(0x3a83_126f));
    let back = (-(-100.0 - k * 100.0)) as f32;
    assert_eq!(into.z, (-100.0 + f64::from(back)) as f32);
    let out = clip_velocity(Vec3::new(0.0, 0.0, 100.0), n);
    let back = (-(100.0 - k * 100.0)) as f32;
    assert_eq!(out.z, (100.0 + f64::from(back)) as f32);
    // Q3's 1.001 overclip divides out of a plane; CoD2 multiplies by 0.999.
    assert!(out.z > 0.0999 && (out.z - 0.1).abs() < 1e-4, "{}", out.z);
}

#[test]
fn the_planes_sort_by_their_dot_a_tie_ahead_of_the_earlier() {
    let v = Vec3::new(1.0, 0.0, 0.0);
    let planes = [
        Vec3::new(0.5, 0.0, 0.0),
        Vec3::new(-1.0, 0.0, 0.0),
        Vec3::new(0.5, 0.0, 0.0),
        Vec3::new(-1.0, 0.0, 0.0),
    ];
    let (order, least) = slide::permute_planes(v, &planes);
    assert_eq!(&order[..4], &[3, 1, 2, 0]);
    assert_eq!(least, -1.0);
}

#[test]
fn a_turn_past_the_inertia_angle_accelerates_at_most_50() {
    let rules = Rules::default();
    let mut ps = PlayerState {
        velocity: Vec3::new(100.0, 0.0, 0.0),
        old_velocity: [100.0, 0.0],
        ..Default::default()
    };
    let back = Vec3::new(-1.0, 0.0, 0.0);
    // (100 - 150) points back: past 90 degrees, cut to `inertiaMax`.
    assert_eq!(moves::inertia_clamp(&ps, 150.0, back, &rules), 50.0);
    // (100 - 80) still points forward.
    assert_eq!(moves::inertia_clamp(&ps, 80.0, back, &rules), 80.0);
    assert_eq!(moves::inertia_clamp(&ps, 40.0, back, &rules), 40.0);
    ps.pm_type = pm_type::NOCLIP;
    assert_eq!(moves::inertia_clamp(&ps, 150.0, back, &rules), 150.0);
    ps.pm_type = pm_type::NORMAL;
    ps.old_velocity = [0.005, 0.0];
    assert_eq!(moves::inertia_clamp(&ps, 150.0, back, &rules), 150.0);
}

#[test]
fn old_velocity_eases_toward_the_velocity_by_the_frame() {
    let w = world(&[]);
    let mut ps = standing(&w);
    run(&mut ps, &w, 40, 0, 127);
    assert_eq!(ps.velocity.x, 190.0);
    ps.old_velocity = [0.0, 0.0];
    run(&mut ps, &w, 1, 0, 127);
    // old += (v - old) * min(frametime, 1), frametime 0.001f * 50 stored.
    let ft = (f64::from(f32::from_bits(0x3a83_126f)) * 50.0) as f32;
    assert!(
        (ps.old_velocity[0] - 190.0 * ft).abs() < 1e-3,
        "{:?}",
        ps.old_velocity
    );
}

#[test]
fn the_jump_is_the_edge_of_the_key_against_oldcmd() {
    let w = world(&[]);
    let mut ps = standing(&w);
    let mut old = cmd(ps.command_time, button::JUMP, 0, 0);
    let c = cmd(ps.command_time + 50, button::JUMP, 0, 0);
    player_step(
        &mut ps,
        &c,
        &mut old,
        MoveWorld::bare(&w),
        Rules::default(),
        0.0,
    );
    assert!(ps.on_ground(), "a held key does not jump");
    let mut old = cmd(ps.command_time, 0, 0, 0);
    let c = cmd(ps.command_time + 50, button::JUMP, 0, 0);
    let t0 = c.server_time;
    player_step(
        &mut ps,
        &c,
        &mut old,
        MoveWorld::bare(&w),
        Rules::default(),
        0.0,
    );
    assert!(!ps.on_ground());
    assert_ne!(ps.pm_flags & pmf::JUMPING, 0);
    assert_eq!(ps.jump_origin_z, 0.125);
    assert_eq!(ps.jump_time, t0);
    assert_eq!(ps.aim_spread_scale, 64.0);
}

#[test]
fn a_free_jump_peaks_at_the_jump_height() {
    let w = world(&[]);
    let mut ps = standing(&w);
    let z0 = ps.origin.z;
    let mut old = cmd(ps.command_time, 0, 0, 0);
    let mut top = z0;
    for i in 0..30 {
        let b = if i == 0 { button::JUMP } else { 0 };
        let c = cmd(ps.command_time + 50, b, 0, 0);
        player_step(
            &mut ps,
            &c,
            &mut old,
            MoveWorld::bare(&w),
            Rules::default(),
            0.0,
        );
        top = top.max(ps.origin.z);
    }
    // vz = sqrt(2 * 800 * 39) under the slide's averaged gravity.
    assert!((top - z0 - 39.0).abs() < 0.05, "{}", top - z0);
    assert!(ps.on_ground());
    // The landing under 18 above the start runs the 1800 ms slowdown.
    assert_ne!(ps.pm_flags & pmf::JUMPING, 0);
}

#[test]
fn the_jump_step_never_reaches_past_the_jump_height() {
    // A 36-unit block met while rising: the airborne step climbs at most to
    // the jump's start plus `jump_height`, which clears it.
    let w = world(&[(Vec3::new(250.0, -64.0, 0.0), Vec3::new(600.0, 64.0, 36.0))]);
    let mut ps = standing(&w);
    let z0 = ps.origin.z;
    let mut old = cmd(ps.command_time, 0, 0, 0);
    let mut top = z0;
    let mut jumped = false;
    for _ in 0..60 {
        let b = if !jumped && ps.origin.x > 212.0 {
            button::JUMP
        } else {
            0
        };
        jumped |= b != 0;
        let c = cmd(ps.command_time + 50, b, 127, 0);
        player_step(
            &mut ps,
            &c,
            &mut old,
            MoveWorld::bare(&w),
            Rules::default(),
            0.0,
        );
        top = top.max(ps.origin.z);
    }
    assert!(jumped);
    assert!(top <= z0 + 39.0, "{}", top - z0);
    assert!(ps.origin.z >= 36.0 && ps.origin.x > 250.0, "{ps:?}");
}

#[test]
fn the_step_down_refuses_a_plane_under_0_3() {
    // At 75 degrees (normal z 0.26) the plain slide stands; at 60 (0.5) the body is snapped onto
    // the face.
    let slide_off = |deg: f32| {
        let w = ramp_test_world(deg, 0.0, 100.0);
        let mut ps = PlayerState::spawn(Vec3::ZERO, 0.0, 1000);
        let mw = MoveWorld::bare(&w);
        let (top, bottom) = (Vec3::new(50.0, 0.0, 1000.0), Vec3::new(50.0, 0.0, 0.0));
        let t = mw.box_trace(top, bottom, ps.mins, ps.maxs, MASK_PLAYERSOLID);
        assert!(t.fraction < 1.0 && t.normal.z < 0.7, "{deg}: {t:?}");
        ps.origin = fpu::lerp(top, bottom, t.fraction) + Vec3::Z * 0.01;
        ps.velocity = Vec3::new(-20.0, 0.0, 0.0);
        // As a walk over the face would leave it.
        ps.ground_entity_num = ENTITYNUM_WORLD as i32;
        let mut pml = Pml {
            frametime: 0.05,
            msec: 50,
            ground_plane: true,
            ..Default::default()
        };
        pml.ground_trace.normal = t.normal;
        let mut pm = Pmove::new(
            &mut ps,
            cmd(1050, 0, 0, 0),
            cmd(1000, 0, 0, 0),
            mw,
            Rules::default(),
        );
        let z = pm.ps.origin.z;
        slide::step_slide_move(&mut pm, &mut pml, false);
        z - pm.ps.origin.z
    };
    assert_eq!(slide_off(75.0), 0.0);
    let dropped = slide_off(60.0);
    assert!(dropped > 1.0, "{dropped}");
}

#[test]
fn the_pitch_holds_at_85_degrees() {
    let w = world(&[]);
    let mut ps = standing(&w);
    let mut old = cmd(ps.command_time, 0, 0, 0);
    let mut c = cmd(ps.command_time + 50, 0, 0, 0);
    c.angles[0] = fpu::shorts(89.0);
    player_step(
        &mut ps,
        &c,
        &mut old,
        MoveWorld::bare(&w),
        Rules::default(),
        0.0,
    );
    assert_eq!(ps.view_angles[0], 15473.0 * 360.0 / 65536.0);
    assert_eq!(ps.delta_angles[0], 15473 - c.angles[0]);
    let mut c = cmd(ps.command_time + 50, 0, 0, 0);
    c.angles[0] = -fpu::shorts(89.0);
    ps.delta_angles = [0; 3];
    player_step(
        &mut ps,
        &c,
        &mut old,
        MoveWorld::bare(&w),
        Rules::default(),
        0.0,
    );
    assert_eq!(ps.view_angles[0], -15473.0 * 360.0 / 65536.0);
}

/// cod2-weapons.md, "The recoil".
#[test]
fn the_cmd_roll_rides_into_the_view() {
    let w = world(&[]);
    let mut ps = standing(&w);
    let mut old = cmd(ps.command_time, 0, 0, 0);
    let mut c = cmd(ps.command_time + 50, 0, 0, 0);
    c.angles[2] = fpu::shorts(-0.75);
    player_step(
        &mut ps,
        &c,
        &mut old,
        MoveWorld::bare(&w),
        Rules::default(),
        0.0,
    );
    assert_eq!(
        ps.view_angles[2],
        f32::from(c.angles[2] as i16) * 360.0 / 65536.0
    );
    assert!(ps.view_angles[2] < -0.7);
}

#[test]
fn the_stances_take_their_box_and_eye() {
    let w = world(&[]);
    let mut ps = standing(&w);
    run(&mut ps, &w, 10, button::CROUCH, 0);
    assert_eq!(ps.view_height_current, 40.0);
    assert_eq!(ps.effective_stance(), Stance::Crouch);
    assert_eq!(ps.e_flags & (ef::CROUCH | ef::PRONE), ef::CROUCH);
    run(&mut ps, &w, 12, button::PRONE, 0);
    assert_eq!(ps.view_height_current, 11.0);
    assert_eq!(ps.pm_flags & (pmf::PRONE | pmf::DUCKED), pmf::PRONE);
    assert_eq!(ps.e_flags & (ef::CROUCH | ef::PRONE), ef::PRONE);
    // Going prone started the jump slowdown's 1800 ms.
    assert_ne!(ps.pm_flags & pmf::JUMPING, 0);
    run(&mut ps, &w, 20, 0, 0);
    assert_eq!(ps.view_height_current, 60.0);
    assert_eq!(ps.effective_stance(), Stance::Stand);
}

#[test]
fn prone_needs_66_units_behind_the_view() {
    // CoD1's 54-unit body would lie down short of the wall; CoD2's 66 sweep is blocked under the
    // 64.8 sill and refused.
    let w = world(&[(Vec3::new(-80.0, -64.0, 0.0), Vec3::new(-50.0, 64.0, 128.0))]);
    let mut ps = standing(&w);
    run(&mut ps, &w, 12, button::PRONE, 0);
    assert_eq!(ps.pm_flags & pmf::PRONE, 0, "{ps:?}");
    assert_eq!(
        ps.events[((ps.event_sequence - 1) & 3) as usize],
        ev::STANCE_FORCE_STAND
    );
    // Facing away from it there is room.
    let w = world(&[(Vec3::new(50.0, -64.0, 0.0), Vec3::new(80.0, 64.0, 128.0))]);
    let mut ps = standing(&w);
    run(&mut ps, &w, 12, button::PRONE, 0);
    assert_ne!(ps.pm_flags & pmf::PRONE, 0);
}

#[test]
fn the_run_speeds_follow_the_stance() {
    let w = world(&[]);
    let speed = |buttons: i32| {
        let mut ps = standing(&w);
        run(&mut ps, &w, 12, buttons, 0);
        run(&mut ps, &w, 40, buttons, 127);
        ps.velocity.x
    };
    assert_eq!(speed(0), 190.0);
    // 123.5 and 28.5 as the stored scales leave them (190 / 127 per key unit, times 0.64999998 and
    // 0.15000001), snapped by `rint`.
    assert_eq!(speed(button::CROUCH), 123.0);
    assert_eq!(speed(button::PRONE), 28.0);
}

#[test]
fn a_spectator_flies_at_its_speed_times_the_spectate_scale() {
    let w = world(&[]);
    let mut ps = PlayerState::spawn(Vec3::new(0.0, 0.0, 100.0), 0.0, 1000);
    ps.pm_type = pm_type::SPECTATOR;
    run(&mut ps, &w, 40, 0, 127);
    assert!(
        (ps.velocity.length() - 380.0).abs() < 0.5,
        "{:?}",
        ps.velocity
    );
    assert_eq!(ps.view_height_current, 0.0);
    // The lean-right bit rises.
    let z = ps.origin.z;
    run(&mut ps, &w, 5, button::LEAN_RIGHT, 0);
    assert!(ps.origin.z > z);
}

#[test]
fn the_cmd_is_chopped_at_66_and_oldcmd_comes_back_as_sent() {
    let w = world(&[]);
    let mut ps = standing(&w);
    let t = ps.command_time;
    let c = cmd(t + 150, button::JUMP, 0, 0);
    let mut old = cmd(t, 0, 0, 0);
    player_step(
        &mut ps,
        &c,
        &mut old,
        MoveWorld::bare(&w),
        Rules::default(),
        0.0,
    );
    assert_eq!(ps.command_time, t + 150);
    // The caller's oldcmd is the cmd as sent: the jump the step cleared off
    // its own copy stays held for the next cmd's edge test.
    assert_eq!(old, c);
    // The jump fired on the first 66 ms step only.
    assert_eq!(ps.jump_time, t + 66);
}

#[test]
fn the_lean_ramps_to_half_standing() {
    let w = world(&[]);
    let mut ps = standing(&w);
    run(&mut ps, &w, 10, button::LEAN_RIGHT, 0);
    assert_eq!(ps.leanf, 0.5);
    run(&mut ps, &w, 10, 0, 0);
    assert_eq!(ps.leanf, 0.0);
}

#[test]
fn the_flat_cmd_scale_is_speed_over_127() {
    let ps = PlayerState::default();
    let s = moves::cmd_scale_flat(&ps, 127, 0, &Rules::default());
    assert_eq!(s, (127.0f64 * 190.0 / (127.0 * 127.0)) as f32);
    assert_eq!(moves::jump_curve(&ps, &Rules::default()), 1.0);
}

/// The excess goes into `delta_angles`, so the next cmd reads the edge off the short grid and is
/// left alone (cod2-turrets.md 5).
#[test]
fn a_gunners_view_is_held_inside_the_turret_clamp() {
    let w = world(&[]);
    let mut ps = standing(&w);
    ps.e_flags |= ef::TURRET;
    ps.view_angle_clamp_base = [0.0, 233.1];
    ps.view_angle_clamp_range = [15.0, 45.0];
    let short = |deg: f32| (deg * 65536.0 / 360.0) as i32 & 0xffff;
    let mut old = cmd(ps.command_time, 0, 0, 0);
    let mut look = |ps: &mut PlayerState, pitch: f32, yaw: f32| {
        let mut c = cmd(ps.command_time + 50, 0, 0, 0);
        c.angles = [short(pitch), short(yaw), 0];
        player_step(ps, &c, &mut old, MoveWorld::bare(&w), Rules::default(), 0.0);
    };
    look(&mut ps, 40.0, 233.1 + 70.0);
    assert_eq!(ps.view_angles[0], 15.0);
    assert!(
        (ps.view_angles[1] - (233.1 + 45.0)).abs() < 1e-3,
        "{:?}",
        ps.view_angles
    );
    let held = ps.delta_angles;
    look(&mut ps, 40.0, 233.1 + 70.0);
    assert_eq!(
        ps.delta_angles, held,
        "the edge reads back inside the clamp"
    );
    assert!(
        (ps.view_angles[0] - 15.0).abs() < 0.01,
        "{:?}",
        ps.view_angles
    );
    // Inside the arcs nothing moves.
    let before = ps.delta_angles;
    look(&mut ps, 30.0, 233.1 + 50.0);
    assert_eq!(ps.delta_angles, before);
    assert!(ps.view_angles[0] < 15.0);
}

/// A prone body put on a ramp eases its pitches toward the ramp's at 70 a
/// second (`PM_UpdatePronePitch` 0x80e7c00): 3.5 a 50 ms cmd, then held.
#[test]
fn the_prone_pitches_ease_onto_the_ground_at_70_a_second() {
    let w = ramp_test_world(10.0, 0.0, 600.0);
    let mut ps = PlayerState::spawn(Vec3::new(-300.0, 0.0, 0.125), 0.0, 1000);
    run(&mut ps, &w, 14, button::PRONE, 0);
    assert_ne!(ps.pm_flags & pmf::PRONE, 0, "{ps:?}");
    assert_eq!((ps.prone_direction_pitch, ps.prone_torso_pitch), (0.0, 0.0));
    let x = 300.0f32;
    ps.origin = Vec3::new(x, 0.0, x * 10f32.to_radians().tan() + 0.5);
    let n = Vec3::new(-(10f32.to_radians().sin()), 0.0, 10f32.to_radians().cos());
    // `PitchForYawOnNormal` answers in 0..360; uphill is nose up.
    let want = vcod_common::pmove::pitch_for_yaw_on_normal(0.0, n) - 360.0;
    assert!(want < -9.0 && want > -11.0, "{want}");
    run(&mut ps, &w, 1, button::PRONE, 0);
    assert!(ps.on_ground());
    assert!((ps.prone_direction_pitch + 3.5).abs() < 1e-5, "{ps:?}");
    assert_eq!(ps.prone_torso_pitch, ps.prone_direction_pitch);
    run(&mut ps, &w, 4, button::PRONE, 0);
    assert!(
        (ps.prone_direction_pitch - want).abs() < 0.02,
        "{} against {want}",
        ps.prone_direction_pitch
    );
    // Turned side-on, the torso eases back toward level; the body keeps
    // its heading's pitch.
    let body = ps.prone_direction_pitch;
    let mut p = ps.clone();
    p.view_angles[1] = 90.0;
    let pml = Pml {
        frametime: 0.05,
        ground_plane: true,
        ground_trace: Tr {
            normal: n,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pm = Pmove::new(
        &mut p,
        UserCmd2::default(),
        UserCmd2::default(),
        MoveWorld::bare(&w),
        Rules::default(),
    );
    pm.ps.ground_entity_num = 0;
    stance::update_prone_pitch(&mut pm, &pml);
    assert_eq!(p.prone_direction_pitch, body);
    assert!((p.prone_torso_pitch - (body + 3.5)).abs() < 1e-4, "{p:?}");
}

/// On ground steeper than a 0.7 normal a prone body raises
/// `EV_STANCE_FORCE_CROUCH` every frame (0x8155144).
#[test]
fn a_prone_body_on_a_steep_plane_is_forced_to_crouch() {
    let w = world(&[]);
    let mut ps = standing(&w);
    ps.pm_flags |= pmf::PRONE;
    let steep = Vec3::new(-(50f32.to_radians().sin()), 0.0, 50f32.to_radians().cos());
    for (n, forced) in [(steep, true), (Vec3::Z, false)] {
        let mut p = ps.clone();
        let seq = p.event_sequence;
        let pml = Pml {
            frametime: 0.05,
            ground_plane: true,
            ground_trace: Tr {
                normal: n,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pm = Pmove::new(
            &mut p,
            UserCmd2::default(),
            UserCmd2::default(),
            MoveWorld::bare(&w),
            Rules::default(),
        );
        stance::update_prone_pitch(&mut pm, &pml);
        assert_eq!(p.event_sequence - seq, i32::from(forced));
        if forced {
            assert_eq!(p.events[(seq & 3) as usize], ev::STANCE_FORCE_CROUCH);
            assert_eq!(p.pm_flags & pmf::REFUSED, 0);
        }
    }
}

/// A world clip whose foliage (contents 2) fills `lo..hi`; nothing else.
struct Bush {
    lo: Vec3,
    hi: Vec3,
}

impl vcod_common::collision::WorldClip for Bush {
    fn trace(
        &self,
        start: Vec3,
        _end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
    ) -> vcod_common::clipmap::ClipTrace {
        let inside = mask & crate::collision::CONTENTS_FOLIAGE != 0
            && (start + mins).cmplt(self.hi).all()
            && (start + maxs).cmpgt(self.lo).all();
        vcod_common::clipmap::ClipTrace {
            fraction: if inside { 0.0 } else { 1.0 },
            contents: if inside { 2 } else { 0 },
            startsolid: inside,
            allsolid: inside,
            ..vcod_common::clipmap::ClipTrace::clear()
        }
    }

    fn point_contents(&self, _p: Vec3) -> u32 {
        0
    }

    fn shot_mask(&self) -> u32 {
        vcod_common::contents::cod2::MASK_SHOT
    }

    fn has_ladder(&self) -> bool {
        false
    }
}

/// `PM_FoliageSounds` (0x80e6784).
#[test]
fn a_run_through_foliage_rustles_every_half_second() {
    let mut w = world(&[]);
    w.set_world_clip(std::sync::Arc::new(Bush {
        lo: Vec3::new(-64.0, -512.0, 0.0),
        hi: Vec3::new(4096.0, 512.0, 64.0),
    }));
    let mut ps = standing(&w);
    let mut old = cmd(ps.command_time, 0, 0, 0);
    let mut rustles = Vec::new();
    for _ in 0..40 {
        let seq = ps.event_sequence;
        let c = cmd(ps.command_time + 50, 0, 127, 0);
        player_step(
            &mut ps,
            &c,
            &mut old,
            MoveWorld::bare(&w),
            Rules::default(),
            1.0,
        );
        if (seq..ps.event_sequence).any(|i| ps.events[(i & 3) as usize] == ev::FOLIAGE_SOUND) {
            assert_eq!(ps.foliage_sound_time, ps.command_time);
            rustles.push(ps.command_time);
        }
    }
    assert!(rustles.len() >= 3, "{rustles:?}");
    // At full run speed the interval is 500: the next cmd past it.
    for p in rustles.windows(2).skip(1) {
        assert_eq!(p[1] - p[0], 550, "{rustles:?}");
    }
    // Stopped: the timer survives 500 ms, then goes to 0.
    let last = ps.foliage_sound_time;
    for _ in 0..16 {
        run(&mut ps, &w, 1, 0, 0);
        let want = if ps.command_time > last + 500 {
            0
        } else {
            last
        };
        assert_eq!(ps.foliage_sound_time, want, "at {}", ps.command_time);
    }
    // Out of the bush nothing rustles.
    let bare = world(&[]);
    let mut ps = standing(&bare);
    let mut old = cmd(ps.command_time, 0, 0, 0);
    for _ in 0..20 {
        let c = cmd(ps.command_time + 50, 0, 127, 0);
        player_step(
            &mut ps,
            &c,
            &mut old,
            MoveWorld::bare(&bare),
            Rules::default(),
            1.0,
        );
    }
    assert_eq!(ps.foliage_sound_time, 0);
}

#[test]
fn a_prone_move_leaves_the_sight_unless_the_weapon_is_busy() {
    use weapon::{ev as wev, state};
    let w = world(&[]);
    let mut prone = standing(&w);
    run(&mut prone, &w, 14, button::PRONE, 0);
    assert_ne!(prone.pm_flags & pmf::PRONE, 0);
    // One cmd that starts the forward key, from `weaponstate` `s`.
    let step = |s: i32| {
        let mut ps = prone.clone();
        let mut ws = rifle_up();
        (ws.state, ws.weapon_time, ws.pos_frac) = (s, 500, 1.0);
        ps.pm_flags |= pmf::SIGHT | pmf::PRONE_STILL;
        let seq = ps.event_sequence;
        let mut old = cmd(ps.command_time, button::PRONE, 0, 0);
        old.weapon = 1;
        let c = UserCmd2 {
            weapon: 1,
            ..cmd(ps.command_time + 50, button::PRONE, 127, 0)
        };
        weapon::armed_step(
            &mut ps,
            &mut ws,
            &c,
            &mut old,
            MoveWorld::bare(&w),
            Rules::default(),
            &rifle(),
        );
        let evs: Vec<i32> = (seq..ps.event_sequence)
            .map(|i| ps.events[(i & 3) as usize])
            .collect();
        (ps, ws, evs)
    };
    // Ready: `PM_ExitAimDownSight`'s event, both sight flags off.
    let (ps, _, evs) = step(state::READY);
    assert_eq!(evs, [wev::RESET_ADS]);
    assert_eq!(ps.pm_flags & (pmf::SIGHT | pmf::PRONE_STILL), 0);
    // Firing keeps the sight and raises nothing.
    let (ps, _, evs) = step(state::FIRING);
    assert!(evs.is_empty());
    assert_ne!(ps.pm_flags & pmf::PRONE_STILL, 0);
    // The binoculars are cut off first.
    let (_, ws, evs) = step(state::BINOCULARS_HOLD);
    assert_eq!(evs, [wev::RESET_ADS, wev::BINOCULAR_EXIT, wev::RESET_ADS]);
    assert_eq!((ws.state, ws.weapon_time), (state::READY, 0));
    assert_eq!(ws.pos_frac, 0.0);
}

/// `mantle_view_yawcap`'s domain takes a 0, on which retail's fold never
/// ends.
#[test]
fn a_mantle_view_cap_of_zero_holds_the_view_on_the_mantle() {
    let w = world(&[]);
    for cap in [0.0, 1e-30, 60.0] {
        let mut ps = standing(&w);
        ps.mantle.yaw = 10.0;
        ps.view_angles[1] = 170.0;
        let rules = Rules {
            mantle_view_yawcap: cap,
            ..Rules::default()
        };
        let c = cmd(ps.command_time, 0, 0, 0);
        mantle::cap_view(&mut Pmove::new(&mut ps, c, c, MoveWorld::bare(&w), rules));
        assert_eq!(ps.view_angles[1], 10.0 + cap);
    }
}

fn rifle() -> Vec<Option<weapon::WeaponParams>> {
    vec![
        None,
        Some(weapon::WeaponParams {
            ammo_index: 1,
            clip_index: 1,
            clip_size: 30,
            fire_time: 100,
            aim_down_sight: true,
            ads_in_rate: 0.004,
            ads_out_rate: 0.004,
            hip_spread_decay_rate: 2.0,
            hip_spread_prone_decay: 1.0,
            hip_spread_move_add: 5.0,
            ..Default::default()
        }),
    ]
}

fn rifle_up() -> weapon::WeaponState {
    let mut ws = weapon::WeaponState {
        weapon: 1,
        held: 0b10,
        ..Default::default()
    };
    ws.clip[1] = 30;
    ws
}

/// `n` cmds of `ms` with the rifle, each against the raw cmd before it.
fn run_armed(
    ps: &mut PlayerState,
    ws: &mut weapon::WeaponState,
    w: &CollisionWorld,
    (n, ms): (usize, i32),
    buttons: i32,
    forward: i8,
) {
    let mut old = cmd(ps.command_time, 0, forward, 0);
    old.weapon = 1;
    for _ in 0..n {
        let c = UserCmd2 {
            weapon: 1,
            ..cmd(ps.command_time + ms, buttons, forward, 0)
        };
        let world = MoveWorld::bare(w);
        weapon::armed_step(ps, ws, &c, &mut old, world, Rules::default(), &rifle());
    }
}

/// The sight flag and the spread read the cmd the prone sight zeroed (0x80e8b64 before 0x80e8d17
/// and 0x80ecb42).
#[test]
fn a_prone_player_aims_with_the_forward_key_held() {
    let w = world(&[]);
    let mut ps = standing(&w);
    run(&mut ps, &w, 14, button::PRONE, 0);
    let mut ws = rifle_up();
    run_armed(&mut ps, &mut ws, &w, (4, 50), button::PRONE, 127);
    assert_ne!(ps.velocity, Vec3::ZERO, "crawling at first");
    run_armed(
        &mut ps,
        &mut ws,
        &w,
        (10, 50),
        button::PRONE | button::ADS,
        127,
    );
    assert_ne!(ps.pm_flags & pmf::SIGHT, 0);
    assert_eq!(ps.velocity, Vec3::ZERO);
    assert_eq!(ws.pos_frac, 1.0);
    assert!(ps.aim_spread_scale < 255.0, "{}", ps.aim_spread_scale);
}

/// Retail's recordings of the shot and the throw (cod2-movement.md 4.1): 30 units a second, 0
/// while the gun works, 30 after. A change of guns sets the flag and the next cmd clears it.
#[test]
fn a_prone_player_with_the_forward_key_held_lies_still_while_his_gun_works() {
    use weapon::state::*;
    let w = world(&[]);
    let gun = weapon::WeaponParams {
        ammo_index: 1,
        clip_index: 1,
        clip_size: 30,
        fire_time: 300,
        melee_damage: 50,
        melee_time: 600,
        melee_delay: 200,
        drop_time: 300,
        raise_time: 300,
        quick_drop_time: 200,
        quick_raise_time: 200,
        ..Default::default()
    };
    let other = weapon::WeaponParams {
        clip_index: 2,
        ..gun.clone()
    };
    let swing_at_once = weapon::WeaponParams {
        melee_delay: 0,
        ..gun.clone()
    };
    let frag = weapon::WeaponParams {
        weap_type: 1,
        offhand_class: 1,
        ammo_index: 3,
        clip_index: 3,
        clip_size: 1,
        fire_time: 400,
        hold_fire_time: 200,
        fuse_time: 3500,
        ..Default::default()
    };
    let defs = vec![
        None,
        Some(gun),
        Some(other),
        Some(frag),
        Some(swing_at_once),
    ];
    let shot: &[i32] = &[FIRING];
    let throw = &[OFFHAND_PREPARE, OFFHAND_HOLD, OFFHAND_START];
    for (what, weapon, buttons, then, held) in [
        ("fires", 1, button::ATTACK, 1, shot),
        ("throws", 1, weapon::key::FRAG, 1, throw),
        (
            "swings",
            1,
            weapon::key::MELEE,
            1,
            &[MELEE_INIT, MELEE_RELAX],
        ),
        ("swings at once", 4, weapon::key::MELEE, 4, &[MELEE_RELAX]),
        ("changes his gun", 1, 0, 2, &[]),
    ] {
        let mut ps = standing(&w);
        run(&mut ps, &w, 14, button::PRONE, 0);
        let mut ws = weapon::WeaponState {
            weapon,
            held: 0b11110,
            ..Default::default()
        };
        ws.clip[1..4].fill(30);
        let mut old = cmd(ps.command_time, 0, 127, 0);
        old.weapon = weapon;
        let (mut seen, mut flagged) = (Vec::new(), 0);
        for i in 0..50 {
            let acting = (10..20).contains(&i);
            let c = UserCmd2 {
                weapon: if i < 10 { weapon } else { then },
                ..cmd(
                    ps.command_time + 50,
                    button::PRONE | if acting { buttons } else { 0 },
                    127,
                    0,
                )
            };
            let (from, state) = (ps.origin, ws.state);
            weapon::armed_step(
                &mut ps,
                &mut ws,
                &c,
                &mut old,
                MoveWorld::bare(&w),
                Rules::default(),
                &defs,
            );
            flagged += usize::from(ps.pm_flags & pmf::PRONE_STILL != 0);
            let speed = (ps.origin - from).length() / 0.05;
            if held.contains(&state) {
                assert_eq!(speed, 0.0, "{what}, cmd {i} in state {state}");
                seen.push(state);
            } else if i > 3 {
                assert!(speed > 20.0, "{what}, cmd {i} in state {state}: {speed}");
            }
        }
        seen.dedup();
        assert!(held.iter().all(|s| seen.contains(s)), "{what}: {seen:?}");
        // The gun's way down and its way up show the flag for a cmd each.
        assert!(!held.is_empty() || flagged == 2, "{what}: {flagged}");
        assert_eq!((ws.state, ws.weapon), (READY, then), "{what}");
    }
}

/// `PM_UpdateAimDownSightLerp` (0x80ecc9c) under a held sight key.
#[test]
fn a_hit_takes_a_scope_down_under_the_dvar() {
    let w = world(&[]);
    for (on, count, overlay, down) in [
        (true, 40, 1, true),
        (false, 40, 1, false),
        (true, 0, 1, false),
        (true, 40, 0, false),
    ] {
        let mut defs = rifle();
        defs[1].as_mut().unwrap().ads_overlay_reticle = overlay;
        let mut ps = standing(&w);
        let mut ws = rifle_up();
        ws.pos_frac = 1.0;
        ps.damage_count = count;
        let mut old = cmd(ps.command_time, 0, 0, 0);
        old.weapon = 1;
        let c = UserCmd2 {
            weapon: 1,
            ..cmd(ps.command_time + 50, button::ADS, 0, 0)
        };
        let rules = Rules {
            scope_exit_on_damage: on,
            ..Rules::default()
        };
        let world = MoveWorld::bare(&w);
        weapon::armed_step(&mut ps, &mut ws, &c, &mut old, world, rules, &defs);
        let got = (ws.pos_frac, ps.pm_flags & pmf::SIGHT != 0);
        let want = (if down { 0.0 } else { 1.0 }, !down);
        assert_eq!(got, want, "dvar {on}, {count}, overlay {overlay}");
    }
}

/// `PM_UpdateAimDownSightLerp` (Mac 0x7c762) under a held sight key: the
/// sight rises in the reload's last `adsReloadTransTime` ms.
#[test]
fn a_held_sight_key_raises_the_sight_at_the_end_of_a_reload() {
    use weapon::state;
    let w = world(&[]);
    for (segmented, last) in [(false, state::RELOADING), (true, state::RELOAD_END)] {
        let mut defs = rifle();
        let gun = defs[1].as_mut().unwrap();
        gun.segmented_reload = segmented;
        (gun.reload_time, gun.reload_empty_time) = (1000, 1000);
        (gun.reload_start_time, gun.reload_end_time) = (1000, 1000);
        gun.reload_ammo_add = 1;
        gun.ads_reload_trans_time = 300;
        let mut ps = standing(&w);
        let mut ws = rifle_up();
        (ws.clip[1], ws.ammo[1]) = (29, 1);
        let mut old = cmd(ps.command_time, 0, 0, 0);
        old.weapon = 1;
        let mut step = |buttons: i32| {
            let c = UserCmd2 {
                weapon: 1,
                ..cmd(ps.command_time + 50, buttons | button::ADS, 0, 0)
            };
            let world = MoveWorld::bare(&w);
            weapon::armed_step(
                &mut ps,
                &mut ws,
                &c,
                &mut old,
                world,
                Rules::default(),
                &defs,
            );
            (ws.state, ws.weapon_time, ws.pos_frac)
        };
        step(weapon::key::RELOAD);
        let rise = (0..100).map(|_| step(0)).find(|s| s.2 > 0.0).unwrap();
        assert_eq!((rise.0, rise.1), (last, 250), "segmented {segmented}");
        let ready = (0..10).map(|_| step(0)).find(|s| s.0 == state::READY);
        assert_eq!(ready.unwrap().2, 1.0, "aimed when it ends");
    }
}

/// A linked player fires (0x80e907b).
#[test]
fn a_talking_or_frozen_player_does_not_fire() {
    let w = world(&[]);
    let fired = |pm_type, pm_flags, buttons| {
        let mut ps = standing(&w);
        ps.pm_type = pm_type;
        ps.pm_flags |= pm_flags;
        let mut ws = rifle_up();
        let keys = button::ATTACK | buttons;
        run_armed(&mut ps, &mut ws, &w, (10, 50), keys, 0);
        (30 - ws.clip[1], ps.e_flags & ef::FIRING != 0)
    };
    assert_eq!(fired(pm_type::NORMAL, 0, 0), (5, true));
    assert_eq!(fired(pm_type::NORMAL_LINKED, 0, 0), (5, true));
    assert_eq!(fired(pm_type::NORMAL, 0, button::TALK), (0, false));
    assert_eq!(fired(pm_type::NORMAL, pmf::FROZEN, 0), (0, false));
}

#[test]
fn a_long_cmd_runs_the_weapon_for_all_of_it() {
    let w = world(&[]);
    let mut ps = standing(&w);
    let mut ws = rifle_up();
    (ws.state, ws.weapon_time) = (weapon::state::FIRING, 500);
    run_armed(&mut ps, &mut ws, &w, (1, 450), 0, 0);
    assert_eq!(ws.weapon_time, 50);
}

/// The mounted arm interrupts in place of `PM_Weapon` (0x80e9138): the toggle flips cmd by cmd.
#[test]
fn a_gunner_restarts_the_idle_every_step() {
    let w = world(&[]);
    let mut ps = standing(&w);
    ps.e_flags |= ef::TURRET;
    let mut ws = rifle_up();
    ws.weapon_time = 300;
    let mut toggles = Vec::new();
    for _ in 0..3 {
        run_armed(&mut ps, &mut ws, &w, (1, 50), button::ATTACK, 0);
        toggles.push(ws.weap_anim);
    }
    assert_eq!(toggles, [0x200, 0, 0x200]);
    assert_eq!((ws.state, ws.weapon_time), (weapon::state::READY, 0));
    ps.pm_type = pm_type::NORMAL_LINKED;
    ws.weapon_time = 300;
    run_armed(&mut ps, &mut ws, &w, (3, 50), button::ATTACK, 0);
    assert_eq!((ws.weap_anim, ws.weapon_time), (0x200, 300));
    assert_eq!(ws.clip[1], 30);
}

#[test]
fn hostile_playerstate_angles_step() {
    let w = world(&[]);
    for bad in [1e30f32, -1e30, 1e10, f32::INFINITY, f32::NAN] {
        let base = standing(&w);
        let mut turret = base.clone();
        turret.e_flags |= 0x300;
        turret.view_angle_clamp_base = [bad, bad];
        turret.view_angle_clamp_range = [0.0, 0.0];
        let mut prone = base.clone();
        prone.pm_flags |= pmf::PRONE;
        prone.prone_direction = bad;
        prone.prone_direction_pitch = bad;
        prone.prone_torso_pitch = bad;
        let mut view = base;
        view.view_angles = [bad, bad, bad];
        for ps in [turret, prone, view] {
            let mut ps = PlayerState::from_wire(&ps.to_wire(&crate::net::PlayerState2::default()));
            run(&mut ps, &w, 2, 0, 0);
            run(&mut ps, &w, 2, 0, 127);
            // The raw state, as a caller that builds it without the wire would.
        }
        let mut raw = standing(&w);
        raw.pm_flags |= pmf::PRONE;
        raw.prone_direction = bad;
        raw.view_angles[1] = bad;
        run(&mut raw, &w, 2, 0, 0);
    }
}
