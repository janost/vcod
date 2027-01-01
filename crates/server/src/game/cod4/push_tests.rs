//! What rides, blocks and leaves a script mover on mp_countdown, whose brush model `*1` is a solid
//! slab, 32 by 32 by 16 units, 206 to 190 under its origin. All need `COD4_DIR`.

use glam::Vec3;
use vcod_cod4::pmove::button;
use vcod_common::net::msg::EsField;
use vcod_gsc::{EntId, Target, Value};

use super::missile::Missile4;
use super::turret_tests::Run;
use crate::game::builtins::{Ret, mover};
use crate::game::corpse::field_vec;
use crate::game::host::GameHost;

/// Open floor of the map, a player's rest over it.
const SPOT: Vec3 = Vec3::new(-109.0, -1284.0, -23.875);

type Verb = fn(&mut GameHost, &mut vcod_gsc::Cx, Option<Target>, &[Value]) -> Ret;

struct Slab {
    run: Run,
    id: EntId,
}

impl Slab {
    /// The slab with its top 60 over the floor, and `bots` players.
    fn start(bots: usize) -> Option<Slab> {
        let mut run = Run::start("mp_countdown", "war", bots)?;
        let id = run.level().rt.with_host(|h, cx| {
            let ids: Vec<EntId> = h.ents.iter_inuse().map(|(id, _)| id).collect();
            let name = |h: &mut GameHost, cx: &mut vcod_gsc::Cx, id| {
                let atom = cx.intern_folded("targetname");
                match vcod_gsc::Host::get_field(h, cx, id, atom) {
                    Value::String(s) => cx.resolve(s).to_string(),
                    _ => String::new(),
                }
            };
            ids.into_iter().find(|&id| name(h, cx, id) == "missile06")
        });
        let mut slab = Slab { run, id: id? };
        slab.verb(
            mover::move_to,
            &[vector(SPOT + Vec3::Z * 250.0), Value::Float(0.05)],
        );
        slab.ticks(4);
        Some(slab)
    }

    fn verb(&mut self, verb: Verb, args: &[Value]) {
        let id = self.id;
        let level = self.run.level();
        let done = (level.rt).with_host(|h, cx| verb(h, cx, Some(Target::Entity(id)), args));
        done.unwrap();
    }

    /// `n` frames, each with a cmd of every player that presses nothing.
    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            for slot in self.run.slots.clone() {
                if self.run.level().players[slot].is_some() {
                    self.run.think(slot, [0.0; 2], 0);
                }
            }
            self.run.tick();
        }
    }

    fn origin(&mut self) -> Vec3 {
        let id = self.id.0;
        let brushes = self.run.level().brushes();
        brushes.iter().find(|b| b.entity == id).unwrap().origin
    }

    /// A player's origin and ground.
    fn player(&mut self, slot: usize) -> (Vec3, i32) {
        let ps = self.run.level().pm_state(slot).unwrap();
        (ps.origin, ps.ground_entity_num)
    }

    fn put(&mut self, slot: usize, at: Vec3) {
        let level = self.run.level();
        level.set_view_pos(slot, (at + Vec3::Z * 60.0).into(), [0.0; 3]);
    }
}

fn vector(v: Vec3) -> Value {
    Value::Vector(v.into())
}

/// Retail's C4 on the same slab (cod4-pmove.md 21): moved with it, turned about its origin, the
/// turn on its own angles.
#[test]
fn a_grenade_rides_and_turns_with_the_mover() {
    let Some(mut s) = Slab::start(1) else { return };
    let from = SPOT + Vec3::new(5.0, 0.0, 90.0);
    let id = (s
        .run
        .level()
        .fire_grenade_for_test(0, "c4_mp", from, Vec3::ZERO, 60_000))
    .unwrap();
    s.ticks(20);
    let c4 = |s: &mut Slab| -> Missile4 {
        let missiles = &s.run.level().rt.host.cod4().missiles;
        missiles.iter().find(|m| m.id == id).unwrap().clone()
    };
    let rest = c4(&mut s);
    assert_eq!(rest.ground, s.id.0, "at rest on the slab: {rest:?}");
    s.verb(mover::move_z, &[Value::Float(24.0), Value::Float(1.0)]);
    s.ticks(22);
    s.verb(mover::rotate_yaw, &[Value::Float(90.0), Value::Float(1.0)]);
    s.ticks(22);
    let now = c4(&mut s);
    let want = SPOT + Vec3::new(0.0, 5.0, 24.0 + rest.origin.z - SPOT.z);
    assert!(
        now.origin.distance(want) < 0.01,
        "{} for {want}",
        now.origin
    );
    let turn = now.angles - rest.angles;
    assert!((turn - Vec3::Y * 90.0).length() < 0.01, "turned {turn}");
    assert_eq!(now.ground, s.id.0);
}

/// `G_MoverTeam` shifts a blocked path by `level.time - level.previousTime` (0x8099cd8).
#[test]
fn a_blocked_mover_waits_the_frames_own_length() {
    let Some(mut s) = Slab::start(1) else { return };
    s.verb(mover::move_z, &[Value::Float(80.0), Value::Float(0.05)]);
    s.ticks(4);
    s.put(0, SPOT);
    s.ticks(4);
    let id = s.id;
    let level = s.run.level();
    level.set_sv_fps(40);
    let start = level.level_time();
    s.verb(mover::move_z, &[Value::Float(-100.0), Value::Float(1.0)]);
    let level = s.run.level();
    let path = |level: &mut super::level::Cod4Level, now: i32| {
        level.rt.host.movers.wire(id, now).unwrap().0.tr_time
    };
    let shifts = (1..=60).map(|k| {
        let was = path(level, start + 25 * k - 25);
        level.run_frame(start + 25 * k);
        path(level, start + 25 * k) - was
    });
    let shifts: Vec<i32> = shifts.collect();
    assert_eq!(shifts[0], 0, "it moves until it meets his head");
    assert_eq!(shifts[40..], [25; 20]);
}

/// `G_MoverTeam` crushes what fits nowhere under a `trType` 4 (0x80999d9), as retail's mp_crash
/// brush models did under `vibrate`, where another turn stops at him.
#[test]
fn a_vibrating_mover_crushes_who_fits_nowhere() {
    let Some(mut s) = Slab::start(1) else { return };
    let health = |s: &mut Slab| s.run.level().rt.client_vitals(0).health;
    let inside = s.origin() - Vec3::Z * 220.0;
    let (degrees, second) = (Value::Float(2.0), Value::Float(1.0));
    s.put(0, inside);
    s.verb(mover::rotate_pitch, &[degrees, second]);
    s.ticks(4);
    assert!(health(&mut s) > 0, "a blocked turn harms nobody");
    s.put(0, inside);
    s.verb(mover::vibrate, &[vector(Vec3::X), degrees, second, second]);
    s.ticks(4);
    assert!(health(&mut s) <= 0, "crushed");
}

/// `StuckInClient` (0x80a559e): retail parted two players set 4 apart by 27 to 30 units in about a
/// second on mp_crash and mp_overgrown, at 25 a second each (cod4-combat.md 17).
#[test]
fn two_players_inside_each_other_drift_apart() {
    let Some(mut s) = Slab::start(2) else { return };
    let apart = |s: &mut Slab| s.player(0).0.truncate().distance(s.player(1).0.truncate());
    // Clear of the slab.
    s.put(0, SPOT + Vec3::X * 200.0);
    s.put(1, SPOT + Vec3::X * 204.0);
    s.ticks(3);
    for slot in 0..2 {
        let ps = s.run.level().pm_state(slot).unwrap();
        let speed = ps.velocity.truncate().length();
        assert!((20.0..=25.1).contains(&speed), "{slot}: {speed}");
        assert_ne!(ps.pm_flags & vcod_cod4::pmove::pmf::TIME_LAND, 0, "{slot}");
    }
    s.ticks(22);
    let d = apart(&mut s);
    assert!((27.0..=32.0).contains(&d), "{d}");
    s.ticks(40);
    assert!(
        (apart(&mut s) - d).abs() < 3.0,
        "clear of each other they rest"
    );
}

/// The rider leaves in mid ride, then the mover is deleted under the other.
#[test]
fn a_ride_outlives_its_rider_and_its_mover() {
    let Some(mut s) = Slab::start(2) else { return };
    s.put(0, SPOT + Vec3::Z * 62.0);
    s.ticks(8);
    let (from, ground) = s.player(0);
    let slab = s.origin();
    assert_eq!(ground, s.id.0 as i32, "on the slab");
    s.verb(mover::move_z, &[Value::Float(40.0), Value::Float(2.0)]);
    s.ticks(6);
    let (went, rode) = (s.origin() - slab, s.player(0).0 - from);
    assert!(
        went.z > 4.0 && (rode - went).length() < 0.01,
        "{rode} of {went}"
    );
    s.run.level().disconnect(0);
    s.put(1, SPOT + Vec3::Z * 80.0);
    s.ticks(20);
    assert_eq!(s.player(1).1, s.id.0 as i32, "he landed on it");
    let id = s.id;
    s.run.level().rt.host.free_entity(id);
    s.ticks(20);
    let (at, ground) = s.player(1);
    assert!(at.z < SPOT.z + 1.0 && ground == 1022, "{at} on {ground}");
}

/// Retail's corpse on mp_crash's crate (cod4-pmove.md 21.2): it lies on the brush model and goes
/// where that goes, its own angles unturned.
#[test]
fn a_corpse_lies_on_a_brush_model_and_rides_it() {
    let Some(mut s) = Slab::start(2) else { return };
    s.put(0, SPOT + Vec3::Z * 62.0);
    s.ticks(8);
    // A living player's clone plays his idle, which drags it nowhere.
    let rt = &mut s.run.level().rt;
    rt.install_for_test("clone() { self clonePlayer(1000); }");
    let ent = rt.client_entity(0).unwrap();
    rt.start_thread_for_test(ent, "clone");
    s.ticks(2);
    s.put(0, SPOT + Vec3::X * 200.0);
    s.ticks(20);
    let corpse = |s: &mut Slab| {
        let p = &super::COD4_HOST_PROTO;
        let bodies = &s.run.level().rt.host.bodies;
        let (n, c) = bodies.corpses().next().expect("a corpse");
        let e = &bodies.body(n).unwrap().state;
        let sent = field_vec(e, p, EsField::POS_TR_BASE);
        assert_eq!(sent, c.origin, "what a client draws");
        let ground = e.get(p, EsField::GroundEntityNum) as u32;
        (sent, field_vec(e, p, EsField::APOS_TR_BASE), ground)
    };
    let (rest, lay, ground) = corpse(&mut s);
    let top = SPOT.z + 60.0;
    assert_eq!(ground, s.id.0, "on the slab at {rest}");
    assert!((rest.z - top).abs() < 1.0, "{rest} for {top}");
    s.verb(mover::move_z, &[Value::Float(24.0), Value::Float(1.0)]);
    s.ticks(22);
    s.verb(mover::rotate_yaw, &[Value::Float(90.0), Value::Float(1.0)]);
    s.ticks(22);
    let off = rest - SPOT;
    let want = SPOT + Vec3::new(-off.y, off.x, off.z + 24.0);
    let (at, lies, ground) = corpse(&mut s);
    assert!(at.distance(want) < 0.01, "rode to {at} for {want}");
    assert_eq!((lies, ground), (lay, s.id.0));
    // Blocked by a head, the mover puts back what it took along.
    s.verb(mover::move_z, &[Value::Float(40.0), Value::Float(0.05)]);
    s.put(1, SPOT);
    s.ticks(4);
    let (slab, at) = (s.origin(), corpse(&mut s).0);
    s.verb(mover::move_z, &[Value::Float(-80.0), Value::Float(1.0)]);
    s.ticks(30);
    let went = s.origin() - slab;
    assert!(went.z < 0.0 && went.z > -80.0, "the head stops it: {went}");
    let now = corpse(&mut s).0;
    assert!((now - at - went).length() < 0.01, "{now}, {went} of {at}");
}

/// `ps.eFlags`, `legsAnim` and `torsoAnim` of the call (0x80acfcc, 0x80ad1b6, 0x80ad1c2).
#[test]
fn a_living_players_clone_has_the_anims_his_last_cmd_left() {
    let Some(mut s) = Slab::start(1) else { return };
    s.put(0, SPOT + Vec3::X * 200.0);
    s.ticks(4);
    let words = |s: &mut Slab| {
        let ps = s.run.level().pm_state(0).unwrap();
        (ps.e_flags | 0xa_0000, ps.legs_anim, ps.torso_anim)
    };
    let stood = words(&mut s);
    s.run.think(0, [0.0; 2], button::CROUCH);
    let crouched = words(&mut s);
    assert!(stood.0 != crouched.0 && stood.1 != crouched.1, "{stood:x?}");
    let rt = &mut s.run.level().rt;
    rt.install_for_test("clone() { self clonePlayer(1000); }");
    let ent = rt.client_entity(0).unwrap();
    rt.start_thread_for_test(ent, "clone");
    let p = &super::COD4_HOST_PROTO;
    let (n, _) = rt.host.bodies.corpses().next().expect("a corpse");
    let e = &rt.host.bodies.body(n).unwrap().state;
    let clone =
        [EsField::EFlags, EsField::LegsAnim, EsField::TorsoAnim].map(|f| e.get(p, f) as u32);
    assert_eq!(clone, [crouched.0, crouched.1, crouched.2]);
}

/// `r.contents` stays 0x2000000 while he crawls (0x80a6fbd): a mover takes him along, a script's
/// trace meets him after a cmd and a blast hurts him.
#[test]
fn a_player_in_last_stand_is_still_a_body() {
    let Some(mut s) = Slab::start(1) else { return };
    s.put(0, SPOT + Vec3::Z * 62.0);
    s.ticks(8);
    let c4 = s.run.level().rt.host.cod4_mut();
    c4.clients[0].last_stand = true;
    s.ticks(4);
    let ps = s.run.level().pm_state(0).unwrap();
    assert_eq!(ps.pm_type, vcod_cod4::pmove::pm_type::LASTSTAND);
    let (from, slab) = (s.player(0).0, s.origin());
    s.verb(mover::move_z, &[Value::Float(24.0), Value::Float(1.0)]);
    s.ticks(10);
    let (went, rode) = (s.origin() - slab, s.player(0).0 - from);
    assert!(
        went.z > 4.0 && (rode - went).length() < 0.01,
        "{rode} of {went}"
    );
    s.run.think(0, [0.0; 2], 0);
    let rt = &mut s.run.level().rt;
    rt.install_for_test(
        "aim() {\n\
             at = self.origin + (0, 0, 8);\n\
             level.open = sightTracePassed(at + (0, 100, 0), at - (0, 100, 0), true, undefined);\n\
             level.past = sightTracePassed(at + (0, 100, 0), at - (0, 100, 0), true, self);\n\
         }\n",
    );
    let ent = rt.client_entity(0).unwrap();
    rt.start_thread_for_test(ent, "aim");
    let line = ["open", "past"].map(|f| rt.level_field_str(f));
    assert_eq!(line, ["0", "1"], "a sight line through him, and past him");
    // The slab's model has more brushes, which stop a blast.
    s.put(0, SPOT + Vec3::X * 200.0);
    s.ticks(8);
    let health = |s: &mut Slab| s.run.level().rt.client_vitals(0).health;
    let (whole, at) = (health(&mut s), s.player(0).0 + Vec3::new(80.0, 0.0, 20.0));
    assert!(s.run.level().burst_for_test(0, "frag_grenade_mp", at));
    s.ticks(2);
    let left = health(&mut s);
    assert!(left < whole, "the blast: {left} of {whole}");
}
