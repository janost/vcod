//! 1.7's `G_MoverTeam` (`cod4_lnxded` 0x809940c) and `G_RunClient` (0x80a66d6) on a CoD4 level: the
//! shared push (`crate::push`) over its players, dropped weapons, grenades and corpses
//! (docs/research/cod4-pmove.md 21).

use glam::Vec3;
use vcod_cod4::pmove::{self, PmWorld, Tr};
use vcod_common::collision::Pusher;
use vcod_common::movetrace::Body;
use vcod_common::net::msg::EsField;
use vcod_common::net::protocol::ENTITYNUM_NONE;
use vcod_common::patch::Arith;
use vcod_gsc::{Cx, EntId, Value};

use super::clip::{Body4, Cod4Clip};
use super::item::{ITEM_MAXS, ITEM_MINS};
use super::level::{Cod4Level, PsExt as _, ps};
use super::missile::{MASK_GRENADE, grenade_half};
use crate::game::corpse::put_vec;
use crate::game::host::GameHost;
use crate::game::mover::Step;
use crate::game::script::PassStop;
use crate::push::{ItemBody, ItemPush, Probe, PushRules, PushWorld, Rider, turned};

/// `bodies` holds the mantles' blockages: the push brings the players'.
impl PushWorld for Cod4Clip<'_> {
    fn arith(&self) -> Arith {
        Arith::Kept
    }

    fn world_holds(&self, at: Vec3, p: &Probe) -> bool {
        self.clip.trace(at, at, p.mins, p.maxs, p.mask).startsolid
    }

    fn model_holds(&self, model: Pusher, at: Vec3, p: &Probe) -> bool {
        let brush = (self.brushes.iter()).find(|b| Pusher::Model(b.model) == model);
        brush.is_some_and(|b| {
            let mut t = Tr::default();
            t.fold_brush(self.clip, b, at, at, p.mins, p.maxs, p.mask);
            t.startsolid
        })
    }

    fn spot_clear(
        &self,
        _: Pusher,
        _: Vec3,
        to: Vec3,
        p: &Probe,
        bodies: Option<(u32, &[Body])>,
    ) -> bool {
        let (pass, players) = bodies.unwrap_or((ENTITYNUM_NONE, &[]));
        let players = players.iter().map(|b| Body4 {
            entity: b.entity,
            origin: b.origin,
            mins: b.mins,
            maxs: b.maxs,
            contents: b.contents,
            owner: None,
        });
        let bodies: Vec<Body4> = players.chain(self.bodies.iter().copied()).collect();
        let world = Cod4Clip {
            bodies: &bodies,
            ..*self
        };
        !world.trace(to, to, p.mins, p.maxs, pass, p.mask).startsolid
    }
}

/// A dropped weapon, a grenade or a corpse as the push reads it.
pub fn loose_body(host: &GameHost, id: EntId) -> Option<ItemBody> {
    let c4 = host.cod4();
    if let Some(b) = host.bodies.body(id.0) {
        let c = b.moving?;
        // Contents 0x4000000 under a `clipmask`: only its ground takes it along, and any spot
        // fits (0x8099e72, 0x8098fca). No mask gives both.
        return Some(ItemBody {
            origin: c.origin,
            mins: crate::game::corpse::MINS,
            maxs: c.maxs,
            mask: 0,
            ground: b
                .state
                .get(&super::COD4_HOST_PROTO, EsField::GroundEntityNum),
            pass: None,
            normal: Vec3::ZERO,
        });
    }
    if let Some(it) = c4.items.iter().find(|i| i.id == id) {
        return Some(ItemBody {
            origin: it.origin,
            mins: ITEM_MINS,
            maxs: ITEM_MAXS,
            mask: host.profile.push.default_mask,
            ground: it.ground as i32,
            pass: None,
            normal: Vec3::ZERO,
        });
    }
    let m = c4.missiles.iter().find(|m| m.id == id)?;
    let half = Vec3::splat(grenade_half(m));
    Some(ItemBody {
        origin: m.origin,
        mins: -half,
        maxs: half,
        mask: MASK_GRENADE,
        ground: m.ground as i32,
        pass: Some((m.owner.and_then(|o| o.number())).unwrap_or(ENTITYNUM_NONE)),
        normal: m.surface_normal,
    })
}

/// `G_TryPushingEntity`'s writes: where it goes, its ground gone unless that is the mover. A
/// grenade's angles take the mover's turn and its surface normal turns with it
/// (0x8099045..0x809909c, 0x80992a7..0x80992ed).
pub fn place_loose(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    step: &Step,
    fit: Option<ItemPush>,
) {
    let ground = |g: u32| match fit {
        Some(ItemPush::Dropped) => ENTITYNUM_NONE,
        Some(ItemPush::At(_)) if g != step.number => ENTITYNUM_NONE,
        _ => g,
    };
    if let Some(ItemPush::At(at)) = fit
        && place_corpse(host, id, at)
    {
        return;
    }
    let c4 = host.cod4_mut();
    if let Some(it) = c4.items.iter_mut().find(|i| i.id == id) {
        it.ground = ground(it.ground);
        if let Some(ItemPush::At(at)) = fit {
            (it.origin, it.base) = (at, at);
        }
        return;
    }
    let Some(m) = c4.missiles.iter_mut().find(|m| m.id == id) else {
        return;
    };
    m.ground = ground(m.ground);
    if let Some(ItemPush::At(at)) = fit {
        let turn = step.moved.1;
        (m.origin, m.pos.base) = (at, at);
        (m.angles, m.apos.base) = (m.angles + turn, m.apos.base + turn);
        m.surface_normal = turned(PushRules::COD4, step, m.surface_normal).as_vec3();
    }
    link_grenade(host, cx, id);
}

/// `G_MoverTeam`'s undo (0x8099acd..0x8099b50): a grenade's angles keep the turn.
pub fn restore_loose(host: &mut GameHost, cx: &mut Cx, id: EntId, was: &ItemBody) {
    if place_corpse(host, id, was.origin) {
        return;
    }
    let c4 = host.cod4_mut();
    if let Some(it) = c4.items.iter_mut().find(|i| i.id == id) {
        (it.origin, it.base) = (was.origin, was.origin);
    } else if let Some(m) = c4.missiles.iter_mut().find(|m| m.id == id) {
        (m.origin, m.pos.base) = (was.origin, was.origin);
        m.surface_normal = was.normal;
        link_grenade(host, cx, id);
    }
}

/// `r.currentOrigin` and `pos.trBase` of the corpse `id`, if it is one.
fn place_corpse(host: &mut GameHost, id: EntId, at: Vec3) -> bool {
    let Some(b) = host.bodies.body_mut(id.0) else {
        return false;
    };
    put_vec(
        &mut b.state,
        &super::COD4_HOST_PROTO,
        EsField::POS_TR_BASE,
        at,
    );
    if let Some(c) = &mut b.moving {
        c.origin = at;
    }
    true
}

/// A grenade's `r.currentOrigin` where the scripts read it, and its link there.
fn link_grenade(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    if let Some(m) = host.cod4().missiles.iter().find(|m| m.id == id) {
        let at = Value::Vector(m.origin.to_array());
        let origin = cx.intern_folded("origin");
        let _ = host.write_field(cx, id, origin, at);
        host.link_entity(cx, id);
    }
}

impl Cod4Level {
    /// `G_RunFrame`'s entity loop (0x80b600a an entity) but the corpses, the items, the missiles
    /// and the vehicles, which run after it: each mover's push and each linked client's
    /// `G_RunClient` on its turn.
    pub(super) fn run_entities(&mut self, now_ms: i32) {
        let links = (self.players.iter().enumerate())
            .filter_map(|(slot, p)| Some((slot, p.as_ref()?.link_to.as_ref()?.parent)))
            .collect();
        let mut pass = self.rt.begin_entity_pass(links);
        let world = self.rt.host.world.clone();
        let collision = world.as_deref().map(|w| &w.collision);
        while let Some(stop) = self.rt.run_entity_pass(&mut pass, collision, &[], now_ms) {
            match stop {
                PassStop::Push(step) => self.push_mover(step),
                PassStop::Client(slot) => self.run_client_link(slot),
                PassStop::Team(..) => unreachable!("CoD4 chains no team"),
                PassStop::Blast(_) => unreachable!("CoD4's missiles are its own"),
            }
        }
    }

    fn push_mover(&mut self, mut step: Step) {
        let Some(clip) = self.clip.clone() else {
            return;
        };
        let before: Vec<Rider> = (0..self.players.len())
            .filter_map(|slot| self.rider(slot))
            .collect();
        let mut riders = before.clone();
        // The tree holds no dropped weapon and no corpse.
        let host = &self.rt.host;
        (step.listed).extend(host.cod4().items.iter().map(|i| i.id.0));
        (step.listed).extend(host.bodies.corpses().map(|(n, _)| n));
        let blocks: Vec<Body4> = self.mantle_blocks.boxes().collect();
        let world = Cod4Clip {
            clip: &clip,
            bodies: &blocks,
            brushes: &self.brush_entities(),
        };
        self.rt.push_mover(&step, &mut riders, &world);
        for (r, was) in riders.iter().zip(&before) {
            let Some(p) = self.players[r.slot].as_mut() else {
                continue;
            };
            p.ps.setf(ps!("delta_angles[1]"), r.delta_yaw);
            if r.origin != was.origin {
                self.move_client(r.slot, r.origin);
            }
        }
    }

    /// The client in `slot` as the push reads him, while he plays.
    fn rider(&self, slot: usize) -> Option<Rider> {
        let b = self.body(slot)?;
        let ps = &self.players[slot].as_ref()?.ps;
        Some(Rider {
            slot,
            origin: b.origin,
            linked_at: b.origin,
            mins: b.mins,
            maxs: b.maxs,
            contents: b.contents,
            ground: ps.word(ps!("groundEntityNum")),
            delta_yaw: f32::from_bits(ps.word(ps!("delta_angles[1]"))),
            owner: None,
            pushable: true,
        })
    }

    /// `G_RunClient` on a linked client: at his offset in the parent's frame.
    fn run_client_link(&mut self, slot: usize) {
        let Some(link) = (self.players[slot].as_ref()).and_then(|p| p.link_to.clone()) else {
            return;
        };
        // A `delete()` lets its children go inside the call (`G_FreeEntity`); ours frees later.
        let deleted = (self.rt.host.ents.get(link.parent)).is_none_or(|e| e.unlinked);
        match self.rt.linked_spot(&link).filter(|_| !deleted) {
            Some(at) => {
                if let Some(ps) = self.move_client(slot, at) {
                    self.relink(slot, &ps);
                }
            }
            None => {
                if let Some(p) = self.players[slot].as_mut() {
                    p.link_to = None;
                }
            }
        }
    }

    /// The engine's write of a client's origin, onto the playerstate it returns and what the
    /// scripts read.
    fn move_client(&mut self, slot: usize, at: Vec3) -> Option<pmove::PlayerState> {
        let p = self.players[slot].as_mut()?;
        for (k, v) in ps!(3 "origin").into_iter().zip(at.to_array()) {
            p.ps.setf(k, v);
        }
        let ps = pmove::PlayerState::from_wire(&p.ps);
        self.publish_place(slot, &ps);
        Some(ps)
    }
}
