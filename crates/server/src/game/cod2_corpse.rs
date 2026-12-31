//! CoD2's side of a clone's move (`game::corpse`): `PlayerCmd_ClonePlayer`
//! (Mac 0x1c3574) launches the body queue's clone and `G_RunCorpse` (Mac
//! 0x1b0882) moves it each frame over the map's `CollisionWorld`.
//! `BodyEnd` (Mac 0x1c14d4) is the body queue's own fresh-bit think.
//! docs/research/cod2-combat.md 6.2.

use glam::Vec3;
use vcod_common::collision::CollisionWorld;
use vcod_common::net::msg::EsField;
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::rootdelta::{Build, Frame, rel_delta};

use super::bodies::Body;
use super::corpse::{CorpseAnim, CorpseWorld, Kinds, MINS, Sweep};
pub use super::corpse::{MAX_VELOCITY, Moved};

/// CoD2's clone falls with `TR_GRAVITY` and rests with `TR_INTERPOLATE`
/// in its own numbering.
const KINDS: Kinds = Kinds {
    rest: vcod_cod2::trajectory::TR_INTERPOLATE,
    fall: vcod_cod2::trajectory::TR_GRAVITY,
};

/// [`super::corpse::launch`] in CoD2's numbering.
pub fn launch(
    body: &mut Body,
    origin: Vec3,
    velocity: Vec3,
    now_ms: i32,
    max_velocity: f32,
    maxs: Vec3,
    p: &Cod1Wire,
) {
    super::corpse::launch(
        body,
        origin,
        velocity,
        now_ms,
        max_velocity,
        KINDS.fall,
        maxs,
        p,
    );
}

impl CorpseWorld for CollisionWorld {
    /// 0x815a534, read at 0x8107c71.
    const UNSTICK_RAISE: f32 = 64.0;

    fn kinds(&self, _: i32) -> Kinds {
        KINDS
    }

    fn sweep(&self, from: Vec3, to: Vec3, maxs: Vec3, mask: u32) -> Sweep {
        let tr = self.move_trace(from, to, MINS, maxs, mask);
        Sweep {
            fraction: tr.fraction,
            normal: tr.normal,
            startsolid: tr.startsolid,
            allsolid: tr.allsolid,
            entity: self.entity_num(&tr) as i32,
        }
    }

    fn no_drop(&self, at: Vec3) -> bool {
        self.point_contents(at) & vcod_common::contents::CONTENTS_NODROP != 0
    }
}

/// `G_RunCorpseMove` (lnxded 0x8107846, Mac 0x1b00ae) for one CoD2 body,
/// `delta` its death anim's root motion this frame
/// ([`vcod_common::rootdelta::rel_delta`]).
pub fn run(
    world: &CollisionWorld,
    body: &mut Body,
    now_ms: i32,
    delta: Vec3,
    p: &Cod1Wire,
) -> Moved {
    super::corpse::step(world, body, now_ms, delta, p)
}

impl super::cod2::Cod2Level {
    /// Every CoD2 corpse's frame (`G_RunCorpse`): the death anim's step, the move with that step's
    /// root motion, then the anim update, which starts a death anim the corpse's tree does not play
    /// yet at 0.
    pub fn run_corpses(&mut self) {
        let now = self.level_time();
        let p = vcod_cod2::net::PROTOCOL_118.as_cod1_shim();
        let world = self.world.clone();
        let fs = self.rt.host.fs.clone();
        // `0.001 * level.frametime`, stored (lnxded 0x811e394).
        let dtime = (f64::from(0.001f32) * f64::from(self.frametime_ms() as f32)) as f32;
        let mut freed = Vec::new();
        let numbers: Vec<u32> = self
            .rt
            .host
            .bodies
            .bodies_mut()
            .map(|b| b.state.number)
            .collect();
        for n in numbers {
            let Some(body) = self.rt.host.bodies.body_mut(n) else {
                continue;
            };
            let Some(c) = body.moving else { continue };
            let legs = body.state.get(p, EsField::LegsAnim);
            let owner = body.state.get(p, EsField::ClientNum) as usize;
            let clip = |wire: i32, combat: &mut super::cod2_combat::Combat| {
                fs.as_ref().and_then(|fs| combat.anim_clip(&**fs, wire))
            };
            let mut delta = Vec3::ZERO;
            let mut anim = c.anim;
            if let Some(a) = &mut anim
                && let Some(x) = clip(a.wire, &mut self.combat)
            {
                let old = a.time;
                let f = vcod_cod2::rootdelta::frequency(&x);
                a.time = vcod_cod2::rootdelta::step_time(old, dtime, 1.0, f, x.looping);
                delta = rel_delta(&x, old, a.time, Frame::New, Build::Cod2).travel;
            }
            let Some(body) = self.rt.host.bodies.body_mut(n) else {
                continue;
            };
            if let Some(c) = &mut body.moving {
                c.anim = anim;
            }
            if run(&world.collision, body, now, delta, p) == Moved::Freed {
                freed.push(n);
                continue;
            }
            // The lerp frame's setter: a new legs anim restarts at 0. The clone of a man whose own
            // end frame has started his death anim took it over at its end (`BG_RunLerpFrameRate`).
            if let Some(c) = &mut body.moving
                && c.anim.is_none_or(|a| a.wire != legs)
            {
                let ended = c.anim.is_none() && self.combat.plays_death(owner, legs);
                c.anim = Some(CorpseAnim {
                    wire: legs,
                    time: if ended { 1.0 } else { 0.0 },
                });
            }
        }
        for n in freed {
            self.rt.host.bodies.free(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::bodies::BodyQueue;
    use vcod_common::collision::test_world;
    use vcod_common::net::msg::EntityState;

    fn proto() -> &'static Cod1Wire {
        vcod_cod2::net::PROTOCOL_118.as_cod1_shim()
    }

    /// Where a corpse thrown from `at` lies 16 frames on, and its trajectory type.
    fn thrown(world: &CollisionWorld, at: Vec3, velocity: Vec3, delta: Vec3) -> (Vec3, i32) {
        let p = proto();
        let mut q = BodyQueue::new(2);
        let n = q.push_raw(EntityState::null(p), 1000, p, None);
        let body = q.body_mut(n).unwrap();
        let maxs = Vec3::new(15.0, 15.0, 30.0);
        launch(body, at, velocity, 1000, MAX_VELOCITY, maxs, p);
        for k in 1..=16 {
            run(world, body, 1000 + 50 * k, delta, p);
        }
        let origin = body.moving.expect("still moving").origin;
        (origin, body.state.get(p, EsField::PosTrType))
    }

    /// The moves no capture has: a wall, and a death anim's drag off a floor's edge.
    #[test]
    fn a_corpse_stops_at_a_wall_and_drops_off_an_edge_it_is_dragged_over() {
        let floor = test_world(&[]);
        let wall = test_world(&[(Vec3::new(40.0, -64.0, 0.0), Vec3::new(56.0, 64.0, 128.0))]);
        for (case, world, at, velocity, delta, want, tr) in [
            (
                "a wall in the way",
                &wall,
                Vec3::new(0.0, 0.0, 64.0),
                Vec3::new(400.0, 0.0, 50.0),
                Vec3::ZERO,
                Vec3::new(23.875, 0.0, 0.125),
                KINDS.rest,
            ),
            (
                "dragged over the floor's edge",
                &floor,
                Vec3::new(1000.0, 0.0, 0.125),
                Vec3::ZERO,
                Vec3::new(4.0, 0.0, 0.0),
                Vec3::new(1041.0, 0.0, -24.875),
                KINDS.fall,
            ),
        ] {
            let (got, kind) = thrown(world, at, velocity, delta);
            assert!(got.distance(want) < 0.01, "{case}: {got}");
            assert_eq!(kind, tr, "{case}");
        }
    }
}
