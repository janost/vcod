//! Mover pushes, team moves, blocked doors and link anchors.

use super::*;

impl ScriptRuntime {
    /// `G_MoverPush` over the players and the listed items; a blocked push holds the mover a frame.
    /// A player a sine mover crushes takes 99999 `MOD_CRUSH` (game.mp 0x55617) before the mover's
    /// end-of-period test.
    pub fn push_mover(
        &mut self,
        step: &crate::game::mover::Step,
        riders: &mut [crate::push::Rider],
        world: &dyn crate::push::PushWorld,
    ) {
        let host = &mut self.host;
        let crushed = self
            .vm
            .with_cx(|cx| crate::push::push_with(host, cx, step, riders, world, &mut Vec::new()));
        let crushed = match crushed {
            Ok(crushed) => crushed,
            Err(obstacle) => {
                let host = &mut self.host;
                self.vm
                    .with_cx(|cx| crate::game::mover::stall(host, cx, step));
                self.door_blocked(step.ent, obstacle);
                return;
            }
        };
        for slot in crushed {
            self.deliver_world_hit(slot, step.ent, CRUSH_DAMAGE, 0, "MOD_CRUSH");
        }
        let host = &mut self.host;
        self.vm
            .with_cx(|cx| crate::game::mover::reached(host, cx, step.ent));
    }

    /// `G_MoverTeam` (0x55684) for a moving team master: the parts push in chain order under one
    /// pushed list. A block puts everything back, holds every part a frame and calls the master's
    /// `blocked`; else every part's `reached` runs, then the master's think.
    pub fn team_move(
        &mut self,
        master: EntId,
        first: Option<crate::game::mover::Step>,
        riders: &mut [crate::push::Rider],
        world: &vcod_common::collision::CollisionWorld,
    ) {
        use crate::game::mover::{self, door};
        let parts = door::chain(&self.host, master);
        let mut pushed = Vec::new();
        let mut steps: Vec<mover::Step> = Vec::new();
        for (i, &part) in parts.iter().enumerate() {
            let step = if i == 0 {
                first.clone()
            } else {
                let host = &mut self.host;
                let (done, step) = self.vm.with_cx(|cx| mover::evaluate_part(host, cx, part));
                for d in done {
                    self.host.engine_notifies.push((d.ent, d.event, Vec::new()));
                }
                step
            };
            let Some(step) = step else {
                continue;
            };
            let host = &mut self.host;
            let result = self
                .vm
                .with_cx(|cx| crate::push::push_with(host, cx, &step, riders, world, &mut pushed));
            steps.push(step.clone());
            match result {
                Ok(crushed) => {
                    for slot in crushed {
                        self.deliver_world_hit(slot, part, CRUSH_DAMAGE, 0, "MOD_CRUSH");
                    }
                }
                Err(obstacle) => {
                    let host = &mut self.host;
                    self.vm
                        .with_cx(|cx| mover::stall_team(host, cx, &parts, &steps));
                    self.door_blocked(master, obstacle);
                    return;
                }
            }
        }
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            for &part in &parts {
                mover::reached_part(host, cx, part);
            }
            mover::run_think(host, cx, master);
        });
    }

    /// `ent->blocked(ent, obstacle)` for a door team stopped by the player in
    /// `slot`: `Blocked_Door`'s or `Blocked_DoorRotate`'s damage, then the
    /// team turns back.
    fn door_blocked(&mut self, master: EntId, slot: usize) {
        use crate::game::mover::door;
        if !door::has_blocked(&self.host, master) {
            return;
        }
        let dead = self
            .host
            .clients
            .get(slot)
            .map(|c| &c.vitals)
            .is_some_and(|v| v.health <= 0);
        for dmg in door::blocked_damage(&self.host, master, dead) {
            self.deliver_world_hit(slot, master, dmg, 0, "MOD_CRUSH");
        }
        let host = &mut self.host;
        self.vm.with_cx(|cx| door::reverse(host, cx, master));
    }

    /// Where a link parent is this frame, `None` once freed. Retail runs the parent ahead of its
    /// child (0x50939), so a mover parent's origin is read at the level time, a frame ahead of the
    /// `.origin` script reads (movers doc 13); its angles stay `r.currentAngles`, which can sit a
    /// quantization off `apos` (12.1).
    pub fn link_anchor(&mut self, id: EntId) -> Option<([f32; 3], [f32; 3])> {
        let origin = self.entity_origin_of(id)?;
        let host = &mut self.host;
        let angles = self
            .vm
            .with_cx(|cx| host.vec_field(cx, id, "angles").to_array());
        let pose = self.host.movers.pose_at(id, self.host.level_time_ms);
        let origin = pose.and_then(|p| p.0).map_or(origin, |v| v.to_array());
        Some((origin, angles))
    }

    /// Where `G_SetFixedLink` puts a linked client, `None` once the parent is freed or its model has
    /// lost the tag (object model doc 23.2; CoD2's 0x811e1e2).
    pub fn linked_spot(&mut self, link: &crate::game::link::ClientLink) -> Option<glam::Vec3> {
        use crate::game::link::{Frame, tag_frame};
        let (origin, angles) = self.link_anchor(link.parent)?;
        let base = Frame::from_pose(origin, angles);
        let (host, tag) = (&mut self.host, link.tag.as_deref());
        let on = (self.vm).with_cx(|cx| tag_frame(host, cx, link.parent, base, tag, true));
        let Frame { axis, origin } = on.ok()?;
        let [x, y, z] = link.offset;
        Some(origin + axis[0] * x + axis[1] * y + axis[2] * z)
    }
}
