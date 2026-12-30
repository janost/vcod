//! The live gates on what a CoD4 level builds in play, and on the tags its effects ride.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use glam::Vec3;

use super::cod4::Visual;
use super::input::Action;
use super::rig::{Rig, SOAKER, WAR, War, warm_counts};
use crate::harness::{clk_now, since};

/// cod4-client-perf.md 17 and 18: the bots, a surface's first bullet mark and a shot car's states
/// draw from what the level's load built; only the stand-in box may upload in play. Needs an
/// adapter.
#[test]
fn cod4_live_play_builds_nothing_the_load_left_out() {
    let war = War {
        sets: &[("sv_cheats", "1")],
        bots: 2,
        rig: SOAKER,
        ..WAR
    };
    let play = |rig: &mut Rig| {
        let c = rig.cod4_mut();
        assert!(c.menus_loaded(), "the script menus wait for a frame");
        assert!(c.effects_taken(), "the level's effects wait for a frame");
        let warm = Built::of(rig);
        assert!(warm.effects.0 > 0 && warm.effects.1 > 0, "no effect built");
        let bodies = see_bots(rig);
        assert!(bodies >= 2, "the bots were never posed ({bodies})");
        warm.holds(rig, "the bots");
        assert!(shoot_ground(rig) > 0, "no impact mark landed");
        warm.holds(rig, "a first mark");
        let states = shoot_car(rig).expect("no car spot found");
        for (bits, ms) in &states {
            println!("car state {bits:08x?}: its first frame's pump {ms:.1} ms");
        }
        assert!(states.len() >= 2, "the car never broke: {states:x?}");
        warm.holds(rig, "a shot car");
    };
    war.play(play, |_, _, _| true);
}

/// What the client has built so far.
struct Built {
    /// Mark shaders and fx images.
    effects: (usize, usize),
    /// Dynamic uploads, and the models they were for.
    uploads: usize,
    models: BTreeSet<String>,
}

impl Built {
    fn of(rig: &mut Rig) -> Built {
        Built {
            effects: warm_counts(&rig.r),
            uploads: rig.r.dynamic_uploads(),
            models: rig.cod4_mut().uploads().0,
        }
    }

    /// Nothing but the box was built since, whatever `what` needed.
    fn holds(&self, rig: &mut Rig, what: &str) {
        let now = Built::of(rig);
        let new: Vec<_> = now.models.difference(&self.models).collect();
        let boxed = usize::from(new.iter().any(|m| *m == "<box>"));
        assert_eq!(
            now.uploads,
            self.uploads + boxed,
            "{what}: {new:?} uploaded"
        );
        let built = "mark shaders and fx images";
        assert_eq!(now.effects, self.effects, "{what}: {built}");
    }
}

/// Plays three seconds past the first frame that posed two bodies; the most one frame posed.
fn see_bots(rig: &mut Rig) -> usize {
    let mut bodies = 0;
    let mut both_at = None;
    rig.play(Duration::from_secs(90), |rig| {
        if !rig.spawned() && rig.menu_open() {
            rig.answer_menu();
        }
        rig.frame().unwrap();
        bodies = bodies.max(rig.cod4_mut().uploads().1);
        if bodies >= 2 {
            both_at.get_or_insert_with(clk_now);
        }
        both_at.is_none_or(|t| since(t) < Duration::from_secs(3))
    });
    bodies
}

/// Fires at the ground ahead, in bursts, until a mark lands; the marks.
fn shoot_ground(rig: &mut Rig) -> usize {
    rig.play(Duration::from_secs(120), |rig| {
        if rig.spawned() && !rig.frozen() {
            rig.cam.pitch -= 0.05;
            rig.key(Action::Attack, (rig.time * 1000.0) as u32 % 800 < 200);
        } else if rig.menu_open() {
            rig.answer_menu();
        }
        rig.frame().unwrap();
        rig.r.mark_count() == 0
    });
    rig.key(Action::Attack, false);
    rig.r.mark_count()
}

/// Shoots up a car from 160 units off: each state drawn and the pump's wall ms of its first frame.
/// `None` when no car has a spot to stand at.
fn shoot_car(rig: &mut Rig) -> Option<Vec<([u32; 4], f32)>> {
    // (car number, its spot's eye, the point aimed at), once placed
    let mut target: Option<(u32, Vec3, Vec3)> = None;
    let mut placed_at: Option<Instant> = None;
    let mut states: Vec<([u32; 4], f32)> = Vec::new();
    rig.play(Duration::from_secs(120), |rig| {
        if rig.spawned() && !rig.frozen() {
            match target {
                None => {
                    target = car_spot(rig.cod4_mut());
                    if let Some((_, eye, aim)) = target {
                        let to = aim - eye;
                        rig.cod4_mut().session.command(&format!(
                            "setviewpos {} {} {} {}",
                            eye.x,
                            eye.y,
                            eye.z,
                            to.y.atan2(to.x).to_degrees()
                        ));
                        placed_at = Some(clk_now());
                    }
                }
                Some((_, eye, aim))
                    if placed_at.is_some_and(|t| since(t) > Duration::from_secs(2)) =>
                {
                    let to = aim - eye;
                    rig.cam.yaw = to.y.atan2(to.x);
                    rig.cam.pitch = to.z.atan2(to.truncate().length());
                    rig.key(Action::Attack, (rig.time * 1000.0) as u32 % 800 < 150);
                }
                Some(_) => {}
            }
        } else if rig.menu_open() {
            rig.answer_menu();
        }
        rig.frame().unwrap();
        let ms = rig.part("pump");
        if let Some((car, _, _)) = target
            && let Some(scene) = rig.cod4_mut().session.scene()
            && let Some(d) = scene.entities.iter().find(|d| {
                d.number == car
                    && matches!(&d.visual, Visual::Model(m) if m.starts_with("vehicle_80s_sedan1_"))
            })
            && !states.iter().any(|f| f.0 == d.part_bits)
        {
            states.push((d.part_bits, ms));
        }
        states.len() < 4 && placed_at.is_none_or(|t| since(t) < Duration::from_secs(20))
    });
    target.map(|_| states)
}

/// The nearest destructible sedan the client draws and an eye 160 units off it, on the floor with
/// room to stand, that sees its doors: (its entity number, the eye, the point aimed at).
fn car_spot(c: &mut crate::cod4_client::Cod4Client) -> Option<(u32, Vec3, Vec3)> {
    use super::cod4::Visual;
    let world = c.session.world()?.clone();
    let scene = c.session.scene()?;
    let mut cars: Vec<_> = scene
        .entities
        .iter()
        .filter(|d| matches!(&d.visual, Visual::Model(m) if m.starts_with("vehicle_80s_sedan1_")))
        .map(|d| (d.number, d.origin))
        .collect();
    cars.sort_by(|a, b| a.1.distance(scene.eye).total_cmp(&b.1.distance(scene.eye)));
    cars.iter().find_map(|&(n, car)| {
        (0..16).find_map(|k| {
            let y = (k as f32 * 22.5).to_radians();
            let spot = car + Vec3::new(y.cos(), y.sin(), 0.0) * 160.0;
            let (top, bottom) = (spot + Vec3::Z * 64.0, spot - Vec3::Z * 128.0);
            let down = world.clip.trace(
                top,
                bottom,
                Vec3::ZERO,
                Vec3::ZERO,
                vcod_cod4::pmove::MASK_PLAYERSOLID,
            );
            if down.startsolid || down.fraction >= 1.0 {
                return None;
            }
            let floor = top.lerp(bottom, down.fraction) + Vec3::Z * 0.125;
            if (floor.z - car.z).abs() > 32.0 {
                return None;
            }
            let (lo, hi) = (Vec3::new(-16.0, -16.0, 0.0), Vec3::new(16.0, 16.0, 70.0));
            if world
                .clip
                .trace(floor, floor, lo, hi, vcod_cod4::pmove::MASK_PLAYERSOLID)
                .startsolid
            {
                return None;
            }
            let aim = car + Vec3::Z * 22.0;
            let eye = floor + Vec3::Z * 60.0;
            let t = world.clip.trace(
                eye,
                aim,
                Vec3::ZERO,
                Vec3::ZERO,
                vcod_common::contents::cod4::MASK_SHOT,
            );
            (t.fraction == 1.0).then_some((n, eye, aim))
        })
    })
}

/// Under `gsc/player_fx`: another's drawn head, ours in third person, and over our feet in first
/// (cod4-client-view.md 16.4). Needs an adapter.
#[test]
fn cod4_live_an_effect_rides_a_players_tag() {
    let war = War {
        sets: &[("sv_cheats", "1")],
        gsc: Some("player_fx"),
        bots: 1,
        rig: SOAKER,
        ..WAR
    };
    let Some(seen) = war.play(ridden_heads, |_, _, _| true) else {
        return;
    };
    // In first person the head is 60 over our feet, not a drawn one's.
    let cases = [
        ("another player", 1.0),
        ("us in first person", 15.0),
        ("us in third person", 1.0),
    ];
    for ((who, near), off) in cases.into_iter().zip(seen) {
        let off = off.unwrap_or_else(|| panic!("no effect rode {who}"));
        assert!(off < near, "the effect on {who} is {off} off the head");
    }
}

/// How far the ridden tag stood at most from the head of another player, and from ours in first and
/// in third person; `None` for one nothing rode.
fn ridden_heads(rig: &mut Rig) -> [Option<f32>; 3] {
    let mut spawned = None;
    let mut seen = [None; 3];
    rig.play(Duration::from_secs(60), |rig| {
        if rig.spawned() {
            spawned = spawned.or(Some(clk_now()));
        } else if rig.menu_open() {
            rig.answer_menu();
        }
        // Four seconds in first person, then in third.
        let played = spawned.map_or(Duration::ZERO, since);
        let third = played > Duration::from_secs(4);
        rig.shell
            .force("cg_thirdPerson", if third { "1" } else { "0" });
        rig.frame().unwrap();
        for (b, at) in rig.fx.ridden() {
            let c = rig.sess.cod4_mut().unwrap();
            let own = c.session.viewed_client() == Some(b.entity);
            let k = usize::from(own) + usize::from(own && third);
            let off = c.head_of(b.entity).unwrap().distance(at.unwrap());
            seen[k] = Some(seen[k].map_or(off, |o: f32| o.max(off)));
        }
        played < Duration::from_secs(8)
    });
    seen
}
