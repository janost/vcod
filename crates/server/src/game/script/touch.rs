//! The touch and use passes: triggers, items, look-at triggers and the
//! cursor hints.

use super::*;

impl ScriptRuntime {
    /// `G_TouchTriggers` (0x405b3) for one cmd, at the client's `origin` field: only a client at
    /// `ps.pm_type <= 1` touches anything (object model doc 8.2). The notifies mark waiting threads
    /// runnable; they run in this tick's script frame.
    pub fn touch_triggers(&mut self, slot: usize, now_ms: i32) {
        let origin = self.client_origin(slot);
        self.touch_triggers_at(slot, now_ms, origin);
    }

    /// `G_TouchTriggers` with its boxes on `origin`, `ps.origin`, while the
    /// client's `origin` field holds the snapped `r.currentOrigin` a hurt's
    /// callbacks read (`docs/research/cod11-combat.md` 5.5).
    pub fn touch_triggers_at(&mut self, slot: usize, now_ms: i32, origin: [f32; 3]) {
        let Some(client) = self.client_entity(slot) else {
            return;
        };
        if self.host.clients.get(slot).map(|c| c.pm_type).unwrap_or(0) > TOUCH_MAX_PM_TYPE {
            return;
        }
        let host = &mut self.host;
        let hits = self
            .vm
            .with_cx(|cx| crate::game::trigger::touched(host, cx, slot, origin));
        log::trace!(target: "touch_pass", "slot {slot} at {origin:?}: {hits:?}");
        // In the tree's order: each entity's two `"touch"` notifies (0x3fa42, 0x3fa61), then its
        // touch function.
        for id in hits {
            let Some(e) = self.host.ents.get(id) else {
                continue;
            };
            let item = e.item.is_some();
            self.host
                .engine_notifies
                .push((id, "touch", vec![Value::Entity(client)]));
            self.host
                .engine_notifies
                .push((client, "touch", vec![Value::Entity(id)]));
            if item {
                let host = &mut self.host;
                self.vm
                    .with_cx(|cx| crate::game::item::touch(host, cx, id, slot, true));
                continue;
            }
            if let Some(crate::game::trigger::TriggerKind::Door { parent }) =
                self.host.triggers.get(id).map(|t| t.kind)
            {
                let host = &mut self.host;
                self.vm.with_cx(|cx| {
                    crate::game::mover::door::touch_trigger(host, cx, parent, client)
                });
                continue;
            }
            // `Touch_Multi` skips its wait arm on a trigger whose think is
            // `enableLinkTo`'s `Think_GeneralLink` (0x65aa2).
            let linked = self.host.links.is_enabled(id);
            // `hurt_touch` reads the trigger's `dmg` and `spawnflags` at
            // every touch (cod11-combat.md 5.9).
            let is_hurt = self
                .host
                .triggers
                .get(id)
                .is_some_and(|t| t.kind == crate::game::trigger::TriggerKind::Hurt);
            let hurt = is_hurt.then(|| {
                let (dmg, flags) = (self.int_field(id, "dmg"), self.int_field(id, "spawnflags"));
                (dmg, self.host.triggers.arm_hurt(id, flags), flags)
            });
            let fire = self.host.triggers.fire(id, now_ms, linked);
            if !fire.fired() {
                continue;
            }
            // `Touch_Multi` arms the free off `level.time`, which inside a
            // cmd is still the last frame's.
            if fire == crate::game::trigger::Fire::Spent {
                let at = self.host.level_time_ms + crate::game::trigger::SPENT_FREE_MS;
                self.host
                    .ents
                    .schedule(id, crate::game::entity::ThinkFn::Free, at);
            }
            // A positive `wait` arms `multi_wait` unless it is armed already
            // (movers doc 17, step 2).
            use crate::game::trigger::TriggerKind;
            let wait = self.host.triggers.get(id).and_then(|t| {
                let multi = matches!(t.kind, TriggerKind::Multiple | TriggerKind::Once);
                (multi && t.wait_ms > 0).then_some(t.wait_ms)
            });
            if let Some(wait_ms) = wait
                && !linked
                && self.host.ents.get(id).is_some_and(|e| e.nextthink == 0)
            {
                crate::game::trigger::arm_multi_wait(&mut self.host, id, wait_ms);
            }
            if !self.host.queue_trigger(id, client) {
                self.host
                    .engine_notifies
                    .push((id, "trigger", vec![Value::Entity(client)]));
            }
            if let Some((damage, dflags, flags)) = hurt {
                // `G_PlaySoundAliasAtPoint` at the toucher's origin, a temp
                // entity taken ahead of the damage callback's.
                let sound = self.host.triggers.get(id).map_or(0, |t| t.sound);
                if flags & crate::game::trigger::HURT_SILENT == 0 && sound != 0 {
                    let at = self.client_origin(slot);
                    self.add_sound_at(at, sound);
                }
                self.deliver_world_hit(
                    slot,
                    id,
                    damage,
                    dflags,
                    crate::game::trigger::MOD_TRIGGER_HURT,
                );
            }
        }
    }

    /// Where the `radiusDamage` calls since the last ask went off, and the
    /// client each named as its attacker.
    pub fn take_blast_noises(&mut self) -> Vec<([f32; 3], Option<usize>)> {
        std::mem::take(&mut self.host.blast_noises)
    }

    /// The bomb plant and defuse sounds since the last ask: where each
    /// player stood and his slot.
    pub fn take_objective_noises(&mut self) -> Vec<([f32; 3], usize)> {
        (self.host.objective_noises.drain(..))
            .map(|(at, slot, _)| (at, slot))
            .collect()
    }

    /// Engine code that needs the host and the VM's context together,
    /// outside a builtin: a vehicle's seat change or step. A thread it
    /// spawns is dropped (`Cx::spawn`), so it raises notifies instead.
    pub fn with_host<R>(&mut self, f: impl FnOnce(&mut GameHost, &mut vcod_gsc::Cx) -> R) -> R {
        let host = &mut self.host;
        self.vm.with_cx(|cx| f(host, cx))
    }

    /// The buttons of the last cmd `item_pass` saw from `slot`, which its
    /// use edge is taken against.
    pub fn client_old_buttons(&self, slot: usize) -> u8 {
        self.host
            .clients
            .get(slot)
            .map(|c| c.old_buttons)
            .unwrap_or(0)
    }

    /// `Cmd_Activate_f` for one cmd (items doc 2): on the use key's rising edge, the item, turret
    /// or `trigger_use` the aim picks, for a living player only. `fall` is `ps.velocity[2]`, which
    /// a UO vehicle's seat reads.
    pub fn item_pass(
        &mut self,
        slot: usize,
        buttons: u8,
        eye: [f32; 3],
        view: [f32; 3],
        fall: f32,
    ) {
        let Some(client) = self.client_entity(slot) else {
            return;
        };
        let old = std::mem::replace(&mut self.host.clients[slot].old_buttons, buttons);
        let pressed = buttons & !old & vcod_common::net::msg::BUTTON_USE != 0;
        // `G_IsVehicleUnusable` first: a rider's press is the vehicle's use,
        // the exit (game.mp.uo 0x4dffb).
        if pressed
            && let Some((veh, _)) = self.host.vehicles.seat_of(slot)
            && self.host.vehicles.live[&veh].contents & crate::game::vehicle::CONTENTS_USABLE != 0
        {
            let host = &mut self.host;
            self.vm.with_cx(|cx| {
                // `ps.origin`, which the cmd's touch pass left in the
                // entity's `origin`.
                let from = host.vec_field(cx, client, "origin").to_array();
                crate::game::vehicle::seat::unlink_player(
                    host,
                    cx,
                    slot,
                    true,
                    from,
                    crate::game::vehicle::seat::PLAYER_BOX,
                )
            });
            return;
        }
        // The busy byte (0x4848e) has no `pm_type` gate: a gunner's press asks for the release and
        // nothing else (turrets doc 4.1).
        let mut release_asked = false;
        if pressed
            && let Some(rec) = self
                .host
                .turrets
                .values_mut()
                .find(|r| r.owner == Some(slot))
        {
            rec.busy = 2;
            release_asked = true;
        }
        if self.host.clients.get(slot).map(|c| c.pm_type).unwrap_or(0) > TOUCH_MAX_PM_TYPE {
            return;
        }
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            if !pressed || release_asked {
                return;
            }
            let v = host.clients[slot].vitals;
            if v.health <= 0 || v.dead {
                return;
            }
            match crate::game::item::activate_ent(host, cx, slot, eye, view) {
                Some(Activate::Item(id)) => {
                    host.engine_notifies
                        .push((id, "touch", vec![Value::Entity(client)]));
                    crate::game::item::touch(host, cx, id, slot, false);
                }
                Some(Activate::Turret(turret)) => {
                    host.turret_ops.push(TurretOp::Mount { slot, turret });
                }
                // `trigger` goes out on the spot (0x48547), not through the trigger queue, and no
                // `wait` gates it (cod11-gametypes-re-bel.md 4).
                Some(Activate::Trigger(id)) => {
                    host.engine_notifies
                        .push((id, "trigger", vec![Value::Entity(client)]))
                }
                // `G_CheckForCursorHints` (0x4f7d0) gives a door no hint unless it is shut or a
                // toggle sits open.
                Some(Activate::Door(id)) => {
                    use crate::game::mover::door::{Class, POS1, POS1_ROTATE, POS2, POS2_ROTATE};
                    let usable = match crate::game::mover::door::binary_state(host, id) {
                        Some((Class::Slide, s, toggle, _)) => s == POS1 || (s == POS2 && toggle),
                        Some((Class::Rotate, s, toggle, _)) => {
                            s == POS1_ROTATE || (s == POS2_ROTATE && toggle)
                        }
                        _ => false,
                    };
                    if usable {
                        crate::game::mover::door::try_door(host, cx, id, client);
                    }
                }
                Some(Activate::Vehicle(veh)) => {
                    let on_ground = host.clients.get(slot).map(|c| c.on_ground).unwrap_or(false);
                    crate::game::vehicle::seat::board(host, cx, veh, slot, on_ground, fall);
                }
                None => {}
            }
        });
    }

    /// `ClientEndFrame`'s aim trace (`G_CheckForPreventFriendlyFire` 0x4f88c; object model doc
    /// 23.1): the first lookat the view enters is stored for `isLookingAt` and fired, on every
    /// frame it is aimed at. A dead client is skipped too, where retail's gate is not read.
    pub fn aim_lookat(&mut self, slot: usize, now_ms: i32) {
        let Some(client) = self.client_entity(slot) else {
            if let Some(c) = self.host.clients.get_mut(slot) {
                c.life.lookat = None;
            }
            return;
        };
        if self.host.clients.get(slot).map(|c| c.pm_type).unwrap_or(0) > TOUCH_MAX_PM_TYPE {
            self.host.clients[slot].life.lookat = None;
            return;
        }
        let (eye, aim, rifle) = self.host.clients[slot].aim;
        let host = &mut self.host;
        let hit = self
            .vm
            .with_cx(|cx| crate::game::trigger::aim_trace(host, cx, slot, eye, aim, rifle, now_ms));
        self.host.clients[slot].life.lookat = hit;
        if let Some(id) = hit {
            self.fire_lookat(client, id, now_ms);
        }
    }

    /// `G_Trigger` on the lookat trigger `id` that `client`'s look met.
    pub(crate) fn fire_lookat(&mut self, client: EntId, id: EntId, now_ms: i32) {
        if self.host.triggers.fire(id, now_ms, false).fired()
            && !self.host.queue_trigger(id, client)
        {
            self.host
                .engine_notifies
                .push((id, "trigger", vec![Value::Entity(client)]));
        }
    }

    /// `G_CheckForCursorHints` (0x4f59c; items doc 2.3): the hint, 0 for none, and its string:
    /// `None` leaves it as it was, as a dead player and a gunner do (turrets doc 4.3), `Some(-1)`
    /// is no string.
    pub fn cursor_hint_pass(
        &mut self,
        slot: usize,
        eye: [f32; 3],
        view: [f32; 3],
    ) -> (i32, Option<i32>) {
        let h = self.cursor_hints(slot, eye, view, None);
        (h.hint, h.string)
    }

    /// [`crate::game::trigger::mount_boxes`]: what the server's point
    /// contents add to pmove's and the hint's.
    pub fn mount_boxes(&mut self) -> Vec<vcod_common::movetrace::ContentsBox> {
        let host = &mut self.host;
        self.vm
            .with_cx(|cx| crate::game::trigger::mount_boxes(host, cx))
    }

    /// [`Self::cursor_hint_pass`] with UO's LMG arm (coduo-movement.md 11): one sighted with the
    /// bipod down reads 0, one held near a mount 7. An activate entity's hint replaces the 7 and
    /// keeps the mount's value; its own hint above 0 replaces its kind's (0x4f828).
    pub fn cursor_hints(
        &mut self,
        slot: usize,
        eye: [f32; 3],
        view: [f32; 3],
        lmg: Option<LmgHint<'_>>,
    ) -> CursorHint {
        let hint = |hint, string| CursorHint {
            hint,
            val: 0,
            string,
        };
        let v = self
            .host
            .clients
            .get(slot)
            .map(|c| &c.vitals)
            .copied()
            .unwrap_or_default();
        if self.client_entity(slot).is_none() || v.health <= 0 || v.dead {
            return hint(0, None);
        }
        if self.host.turrets.values().any(|r| r.owner == Some(slot)) {
            return hint(0, None);
        }
        // `G_CheckForCursorHints` skips everything for a rider (0x575bb).
        if self.host.vehicles.seat_of(slot).is_some() {
            return hint(0, Some(-1));
        }
        if self.host.clients.get(slot).map(|c| c.pm_type).unwrap_or(0) > TOUCH_MAX_PM_TYPE {
            return hint(0, Some(-1));
        }
        let mut miss = hint(0, Some(-1));
        if let Some(l) = lmg {
            if l.sighted {
                return miss;
            }
            let (sin, cos) = l.yaw_deg.to_radians().sin_cos();
            let point = glam::Vec3::from(l.origin)
                + glam::Vec3::new(cos, sin, 0.0) * LMG_PROBE_AHEAD
                + glam::Vec3::Z;
            if let Some(val) = crate::game::trigger::lmg_mount(&self.host, l.boxes, point) {
                let string = l
                    .hint_string
                    .and_then(|name| {
                        crate::configstrings::hint_string_index(
                            &self.host.configstrings,
                            self.host.allocators.layout(),
                            name,
                        )
                    })
                    .unwrap_or(-1);
                miss = CursorHint {
                    hint: HINT_LMG,
                    val,
                    string: Some(string),
                };
            }
        }
        let host = &mut self.host;
        let hit = self
            .vm
            .with_cx(|cx| crate::game::item::activate_ent(host, cx, slot, eye, view));
        let Some(hit) = hit else {
            return miss;
        };
        let own = self.host.ents.get(hit.id()).map_or(0, |e| e.cursor_hint);
        let shown = |hint: i32| if hint != 0 && own > 0 { own } else { hint };
        let val = miss.val;
        let found = |hint: i32, string: i32| CursorHint {
            hint: shown(hint),
            val,
            string: Some(string),
        };
        let id = match hit {
            Activate::Turret(id) => {
                let string = self.host.turrets[&id]
                    .def
                    .use_hint_string
                    .as_deref()
                    .and_then(|name| {
                        crate::configstrings::hint_string_index(
                            &self.host.configstrings,
                            self.host.allocators.layout(),
                            name,
                        )
                    });
                return found(HINT_MG42, string.unwrap_or(-1));
            }
            Activate::Trigger(id) => {
                let Some(t) = self.host.triggers.get(id) else {
                    return miss;
                };
                return found(own, t.hint_string);
            }
            Activate::Item(id) => id,
            // The door arm (0x4f7d0): 4, or 5 locked, on a shut door or an
            // open toggle; any other state is no hint.
            Activate::Door(id) => {
                use crate::game::mover::door::{Class, POS1, POS1_ROTATE, POS2, POS2_ROTATE};
                return match crate::game::mover::door::binary_state(&self.host, id) {
                    Some((Class::Slide, s, toggle, locked))
                        if s == POS1 || (s == POS2 && toggle) =>
                    {
                        found(if locked { 5 } else { 4 }, -1)
                    }
                    Some((Class::Rotate, s, toggle, locked))
                        if s == POS1_ROTATE || (s == POS2_ROTATE && toggle) =>
                    {
                        found(if locked { 5 } else { 4 }, -1)
                    }
                    _ => miss,
                };
            }
            // `hintActivate` with the vehicle file's `useHintString`.
            Activate::Vehicle(id) => {
                let string = self
                    .host
                    .vehicles
                    .live
                    .get(&id)
                    .map_or(-1, |v| v.hint_string);
                return found(HINT_ACTIVATE, string);
            }
        };
        let Some(item) = self.host.ents.get(id).and_then(|e| e.item) else {
            return miss;
        };
        let Some(kind) = crate::game::pickup::item_kind(&self.host.defs, item.index as usize)
        else {
            return miss;
        };
        let owned = self.host.clients[slot].weapons.holds(item.index as usize);
        CursorHint {
            hint: shown(crate::game::pickup::cursor_hint(
                self.host.defs.proto,
                kind,
                owned,
            )),
            ..miss
        }
    }
}
