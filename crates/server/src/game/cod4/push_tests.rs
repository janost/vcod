//! What rides, blocks and leaves a script mover on mp_countdown, whose brush model `*1` is a solid
//! slab, 32 by 32 by 16 units, 206 to 190 under its origin. All need `COD4_DIR`.

use glam::Vec3;
use vcod_gsc::{EntId, Target, Value};

use super::missile::Missile4;
use super::turret_tests::Run;
use crate::game::builtins::{Ret, mover};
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
        let brushes = &self.run.level().brushes;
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
