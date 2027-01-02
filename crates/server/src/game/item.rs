//! Items on the host: the component an item entity carries, the 32-slot
//! drop ring, `Drop_Weapon`'s and `Drop_Item`'s launch, `G_RunItem`'s
//! flight, the respawn, and the inventory the pickup arithmetic
//! (`crate::game::pickup`) runs on. Addresses are in
//! docs/research/cod11-items.md.

use crate::game::entity::{ENTITYNUM_WORLD, ObjectTable, ThinkFn};
use crate::game::host::{GameHost, WeaponOp};
use crate::game::pickup::{Dropped, Inventory};
use glam::{DVec3, Vec3};
use vcod_common::collision::{CONTENTS_NODROP, CollisionWorld};
use vcod_common::net::protocol::ENTITYNUM_NONE;
use vcod_common::net::trajectory::{TR_GRAVITY, TR_LINEAR, TR_STATIONARY, Trajectory};
use vcod_common::patch::Arith;
use vcod_common::pmove::weapon::NUM_AMMO;
use vcod_gsc::{Cx, EntId, ErrorKind, Host, Value};

/// What the `gentity_t` of a `bg_itemlist` entity carries beyond its fields.
/// The reserve is the entity's own `count` field (`ent+0x250`), so script
/// reads the same number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemState {
    /// `s.index`, the `bg_itemlist` row.
    pub index: u8,
    /// `ent+0x2cc`: 0 unset, -1 empty.
    pub clip: i32,
    /// `s.clientNum` while the dropper's lockout holds.
    pub owner: Option<u8>,
    /// `flags & 0x10`: freed after a pickup rather than kept hidden.
    pub dropped: bool,
    /// `svFlags & 1` after a pickup: off every snapshot, out of both passes.
    pub taken: bool,
    /// `delete()` took its touch and use functions (0x5da86, 0x5da90), 100 ms ahead of the free.
    pub deleted: bool,
    /// `s.groundEntityNum`: what the landing came to rest on, `ENTITYNUM_NONE`
    /// for a script spawn still to fall, 0 for a drop in the air and for a
    /// swap's drop, which never lands (docs/research/cod11-items.md 12.6).
    pub ground: i32,
    /// `spawnflags & 1` at the spawn: CoD2's `G_RunItem` never drops it (0x8107e20).
    pub hangs: bool,
    /// `s.pos` while it is not stationary, which is what `G_RunItem` flies;
    /// `None` at rest, where the wire carries the `origin` field.
    pub pos: Option<Trajectory>,
    /// `s.apos` while a `dropItem` spin runs; the landing stops it.
    pub apos: Option<Trajectory>,
    /// `clipmask`: `LaunchItem`'s 0x81, or 0, which `G_RunItem` reads as
    /// 0x491.
    pub clipmask: u32,
    /// `s.eFlags & 0x100`. `G_RunEntity` copies the pickup's or script's
    /// hide (`flags & 0x1000`) into it at the top of every frame (0x502e6),
    /// so the frame a respawn runs still carries it (section 14).
    pub nodraw: bool,
}

pub const DROP_RING: usize = 32;
pub const OWNER_LOCKOUT_MS: i32 = 1000;
pub const FREE_AFTER_PICKUP_MS: i32 = 100;
pub use vcod_common::net::event_ids::EV_ITEM_RESPAWN;
pub use vcod_common::net::flags::EF_NODRAW;
/// `Drop_Weapon`'s and `Drop_Item`'s horizontal launch speed (0x74d4c,
/// 0x74e5c); the vertical one is `200 + 50 * crandom()`.
const LAUNCH_SPEED: f32 = 150.0;
const LAUNCH_UP: f32 = 200.0;
const LAUNCH_UP_SPREAD: f32 = 50.0;
/// The tag drop's spin, degrees a second, times `crandom()` (0x74d54,
/// 0x74d68, 0x74d6c).
const SPIN: [f32; 3] = [50.0, 40.0, 60.0];
/// `LaunchItem`'s `clipmask` (0x4dca1) and the 0x491 `G_RunItem` falls back
/// to when the item has none (0x4eb7f).
pub const LAUNCH_CLIPMASK: u32 = 0x81;
pub const RUN_CLIPMASK: u32 = 0x491;
/// The mask of `Drop_Weapon`'s tag trace (0x4e126) and `G_BounceItem`'s
/// start-solid trace (0x4e95f).
pub const TAG_CLIPMASK: u32 = 0x411;
/// How far `G_BounceItem` looks down from a start-solid item (0x74e48).
const START_SOLID_DROP: f32 = 128.0;

/// `level+0x1d5c`, the dropped-item ring `GetFreeCueSpot` (0x4da44) fills; `cod4_lnxded`'s is at
/// 0x8370c04.
pub struct DropRing {
    pub(crate) slots: [Option<EntId>; DROP_RING],
}

impl Default for DropRing {
    fn default() -> Self {
        DropRing {
            slots: [None; DROP_RING],
        }
    }
}

impl DropRing {
    /// Takes the first of the first `cap` slots whose drop has no `holder`, or evicts the one `far`
    /// scores highest, the first with every drop spared (items doc 8; coduo-diff.md 12.1,
    /// cod2-combat.md 6.3, cod4-combat.md 6.1).
    pub fn claim(
        &mut self,
        new: EntId,
        cap: usize,
        holder: &dyn Fn(EntId) -> Option<EntId>,
        far: &dyn Fn(EntId) -> Option<f32>,
    ) -> Option<EntId> {
        let ring = &mut self.slots[..cap.clamp(1, DROP_RING)];
        if let Some(s) = ring
            .iter_mut()
            .find(|s| s.is_none_or(|id| holder(id).is_none()))
        {
            *s = Some(new);
            return None;
        }
        let mut pick = (0, -1.0f32);
        for (i, held) in ring.iter().enumerate() {
            let score = held.and_then(holder).map_or(Some(0.0), far);
            if let Some(score) = score.filter(|&s| s > pick.1) {
                pick = (i, score);
            }
        }
        if pick.1 < 0.0 {
            log::warn!(
                "Could not find a suitable weapon entity to free out of {cap} possible.  Using \
                 index zero."
            );
        }
        ring[pick.0].replace(new).and_then(holder)
    }
}

/// The drop a ring's `id` still names. `by_number`: 1.1d's ring holds numbers and tests only `inuse`,
/// so a reused number keeps its slot.
fn holder(ents: &ObjectTable, by_number: bool, id: EntId) -> Option<EntId> {
    match by_number {
        true => ents.handle(id.0),
        false => ents.get(id).map(|_| id),
    }
}

/// The eviction score for a drop at `at`: the squared distance to the nearest connected, playing
/// client, from 9.99998e11 with none (UO 0x54e04..0x54e9b, 1.5b 0x4bc4f, `cod2_lnxded` 0x810604c,
/// `cod4_lnxded` 0x80912e9).
pub(crate) fn nearest_player_sq(players: &[Vec3], at: Vec3) -> f32 {
    players
        .iter()
        .map(|p| p.distance_squared(at))
        .fold(f32::from_bits(0x5368_d487), f32::min)
}

/// `r.contents` of an item lying in the world: `G_SpawnItem` (0x4e778) and
/// `LaunchItem` (0x4dc97).
pub const CONTENTS_ITEM: i32 = 0x407c_0108;
/// `RespawnItem`'s (0x4ece9), without the 0x100.
pub const CONTENTS_RESPAWNED: i32 = 0x407c_0008;

/// An item's contents and its link, with the box its row takes.
pub fn link(host: &mut GameHost, cx: &mut Cx, id: EntId, contents: i32) {
    let Some(index) = host.ents.get(id).and_then(|e| e.item).map(|i| i.index) else {
        return;
    };
    let (mins, maxs) = bounds(crate::game::spawn::is_weapon_row(
        &host.defs,
        index as usize,
    ));
    let shape = crate::game::entity::LinkShape {
        kind: crate::game::entity::LinkKind::Item,
        contents,
        mins: mins.into(),
        maxs: maxs.into(),
    };
    host.link_shaped(cx, id, shape);
}

/// `G_SetModel` off the item's row, `G_SpawnItem`'s (1.1d 0x4e6a0, CoD2 0x8107394) and
/// `LaunchItem`'s (0x4dcbc, 0x810634d).
fn set_model(host: &mut GameHost, cx: &mut Cx, id: EntId, index: usize) {
    let fixed = (host.defs.static_items()).find_map(|(i, _, m)| (i == index).then(|| m.into()));
    let weapon = || {
        let w = host.weapons.get(index)?;
        // The row's model in UO's `BG_FillInWeaponItems` (game.mp.uo 0x30bf0).
        let model = w.pickup_model.as_ref().or(w.world_model.as_ref())?;
        Some(format!("xmodel/{model}"))
    };
    if let Some(model) = fixed.or_else(weapon) {
        let (field, model) = (cx.intern_folded("model"), cx.intern_exact(&model));
        let _ = host.write_field(cx, id, field, Value::String(model));
    }
}

/// Makes `id` an item of row `index`: placed, owned by nobody, not taken.
pub fn attach(host: &mut GameHost, cx: &mut Cx, id: EntId, index: usize) {
    set_model(host, cx, id, index);
    if let Some(e) = host.ents.get_mut(id) {
        e.item = Some(ItemState {
            index: index as u8,
            clip: 0,
            owner: None,
            dropped: false,
            taken: false,
            deleted: false,
            ground: ENTITYNUM_WORLD as i32,
            hangs: false,
            pos: None,
            apos: None,
            clipmask: 0,
            nodraw: false,
        });
    }
}

/// `G_SpawnItem` outside the map load (items doc 9), linked in place. Unless `spawnflags & 1` it
/// falls from this frame's `G_RunItem`; a weapon takes 90 degrees of roll.
pub fn spawn_in_place(host: &mut GameHost, cx: &mut Cx, id: EntId, index: usize, spawnflags: i32) {
    attach(host, cx, id, index);
    let suspended = spawnflags & 1 != 0;
    let roll = if !suspended && crate::game::spawn::is_weapon_row(&host.defs, index) {
        90.0
    } else {
        0.0
    };
    let angles = cx.intern_folded("angles");
    let _ = host.set_field(cx, id, angles, Value::Vector([0.0, 0.0, roll]));
    if let Some(i) = host.ents.get_mut(id).and_then(|e| e.item.as_mut()) {
        i.ground = if suspended { 0 } else { ENTITYNUM_NONE as i32 };
        i.hangs = suspended;
    }
    link(host, cx, id, CONTENTS_ITEM);
}

/// The item's box: `G_SpawnItem` (0x4e6e1) and `LaunchItem` give a weapon
/// (-1, -1, -1) to (1, 1, 1) and any other row (-1, -1, 0) to (1, 1, 2).
pub fn bounds(weapon: bool) -> (Vec3, Vec3) {
    if weapon {
        (Vec3::splat(-1.0), Vec3::splat(1.0))
    } else {
        (Vec3::new(-1.0, -1.0, 0.0), Vec3::new(1.0, 1.0, 2.0))
    }
}

/// `rand() / 2^31` as each module divides it: 1.1d by -2^31, a uniform in (-1, 0]; 1.5b and UO [0,
/// 1) (items doc 14.2). Exact in f64. A pinned draw (`Server::pin_item_draws`) goes first.
fn unit_draw(host: &mut GameHost) -> f64 {
    let r = match host.item_draw_pins.pop_front() {
        Some(r) => r,
        None => host.rand_int(),
    };
    let u = f64::from(r) / 2_147_483_648.0;
    // CoD2's `crandom` is `2 * rand() / 2^31 - 1` (Mac 0x2cf1a, rodata
    // 0x3261e8), [-1, 1).
    if host.profile.items.negative_unit_draw {
        -u
    } else {
        u
    }
}

/// `2 * unit_draw() - 1` as compiled: (-3, -1] on 1.1d, not Q3's (-1, 1), so every spin runs
/// negative. Every caller keeps it on the x87 stack through its constants and rounds to a float
/// once (items doc 14.7).
pub fn crandom(host: &mut GameHost) -> f64 {
    2.0 * unit_draw(host) - 1.0
}

/// `G_BounceItem`'s lift over `floor`, `0.5 + 0.5 * unit_draw()`:
/// (0, 0.5] on 1.1d, [0.5, 1) on 1.5b and UO (items doc 14.2).
pub(super) fn landing_lift(host: &mut GameHost, now_ms: i32, floor: Vec3) -> f32 {
    match host.test_item_lift.as_mut() {
        Some(f) => f(now_ms, floor.into()),
        None => (0.5 + 0.5 * unit_draw(host)) as f32,
    }
}

/// What one `G_RunItem` did to an item in the air.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ran {
    /// Still in the air, at the sweep's end.
    Flew,
    /// Met something that is not ground: moved off it along its normal and
    /// dropped again from rest.
    Nudged,
    /// Came to rest on `ground`, aligned to `normal`.
    Landed { ground: u32, normal: Vec3 },
    /// Met something with its origin in `CONTENTS_NODROP`, and is freed.
    NoDrop,
}

/// What the sweep of an item's box met.
pub struct Swept {
    pub fraction: f32,
    pub normal: Vec3,
    pub startsolid: bool,
    pub entity: u32,
}

/// `G_RunItem`'s step on CoD2 (0x8107de6) and CoD4 (0x80908bc) from `origin` toward `to`, the arc
/// 50 ms ahead. A stop returns the velocity that eases the item there over those 50 ms; one at once
/// rests it on a face whose normal climbs, else frees it, as does a rest in `nodrop`.
/// `Arith::Stored` is CoD2's.
pub fn run_ahead(
    origin: &mut Vec3,
    mut to: Vec3,
    arith: Arith,
    sweep: impl Fn(Vec3, Vec3) -> Swept,
    nodrop: impl Fn(Vec3) -> bool,
) -> (Option<Vec3>, Ran) {
    let stored = arith == Arith::Stored;
    let store = |v: DVec3| if stored { v.as_vec3().as_dvec3() } else { v };
    let lerp = |a: Vec3, b: Vec3, f: f32| {
        store(a.as_dvec3() + (b.as_dvec3() - a.as_dvec3()) * f64::from(f))
    };
    let from = *origin;
    // Under 0.1 squared off, it aims a unit lower.
    if (to.as_dvec3() - from.as_dvec3()).length_squared() < f64::from(0.1f32) {
        to.z -= 1.0;
    }
    let mut tr = sweep(from, to);
    if tr.fraction >= 1.0 {
        *origin = to;
        return (None, Ran::Flew);
    }
    let mut end = lerp(from, to, tr.fraction);
    // A start barely off a wall slides once along it, one in solid does not (cod2-combat.md 6.3,
    // cod4-combat.md 6.1).
    if !tr.startsolid && tr.fraction < 0.01 && tr.normal.z < 0.5 {
        let n = tr.normal.as_dvec3();
        let k = 1.0 - store(to.as_dvec3() - from.as_dvec3()).dot(n);
        let k = if stored { f64::from(k as f32) } else { k };
        to = (to.as_dvec3() + n * k).as_vec3();
        let along = end.as_vec3();
        tr = sweep(along, to);
        end = lerp(along, to, tr.fraction);
    }
    // 20 times the move: CoD4's x comes off the stack, every other axis off its store.
    let step = end - from.as_dvec3();
    let x = if stored {
        f64::from(step.x as f32)
    } else {
        step.x
    };
    let [y, z] = [step.y, step.z].map(|v| f64::from(v as f32));
    let ease = (DVec3::new(x, y, z) * 20.0).as_vec3();
    *origin = end.as_vec3();
    let ran = if tr.fraction >= 0.01 {
        Ran::Flew
    } else if tr.normal.z <= 0.0 || nodrop(*origin) {
        Ran::NoDrop
    } else {
        Ran::Landed {
            ground: tr.entity,
            normal: tr.normal,
        }
    };
    (Some(ease), ran)
}

/// `G_RunItem` (0x4eb18) and `G_BounceItem` (0x4e858) for a flying item. Every item's
/// `physicsBounce` is 0, so a floor stops it and a wall drops it straight down. `lift` is drawn
/// only on a landing and is handed the sweep's end.
pub fn run_flight(
    world: &CollisionWorld,
    pos: &mut Trajectory,
    origin: &mut Vec3,
    (mins, maxs): (Vec3, Vec3),
    mask: u32,
    now_ms: i32,
    lift: &mut dyn FnMut(Vec3) -> f32,
) -> Ran {
    // f32: itemdrop_ab holds the arc to the hundredth, not the bit.
    let to = pos.evaluate_f32(now_ms);
    let mut tr = world.item_trace(*origin, to, mins, maxs, mask);
    *origin = tr.endpos;
    if tr.startsolid {
        tr.fraction = 0.0;
    }
    if tr.fraction >= 1.0 {
        return Ran::Flew;
    }
    if world.point_contents(*origin) & CONTENTS_NODROP != 0 {
        return Ran::NoDrop;
    }
    if tr.startsolid {
        let down = *origin - Vec3::Z * START_SOLID_DROP;
        tr = world.item_trace(*origin, down, mins, maxs, TAG_CLIPMASK);
    }
    pos.delta = Vec3::ZERO;
    if tr.normal.z > 0.0 {
        let mut end = tr.endpos;
        end.z += lift(end);
        *origin = end;
        *pos = stationary(end);
        return Ran::Landed {
            ground: world.entity_num(&tr),
            normal: tr.normal,
        };
    }
    *origin += tr.normal;
    pos.base = *origin;
    pos.tr_time = now_ms;
    Ran::Nudged
}

/// `G_SetOrigin`'s trajectory: stationary at `at`, time and delta cleared.
fn stationary(at: Vec3) -> Trajectory {
    Trajectory {
        tr_type: TR_STATIONARY,
        tr_time: 0,
        tr_duration: 0,
        base: at,
        delta: Vec3::ZERO,
    }
}

/// [`run_item`] over every item, for tests with no entity pass. It runs after the frame's script
/// threads, as retail's entity loop does.
#[cfg(test)]
pub fn run_items(host: &mut GameHost, cx: &mut Cx, now_ms: i32) {
    let ids: Vec<EntId> = host
        .ents
        .iter_inuse()
        .filter(|(_, e)| e.item.is_some())
        .map(|(id, _)| id)
        .collect();
    for id in ids {
        run_item(host, cx, id, now_ms);
    }
}

/// [`run_items`] for one entity, on its turn in `G_RunFrame`'s entity loop.
/// Returns whether `id` is an item this arm ran.
pub fn run_item(host: &mut GameHost, cx: &mut Cx, id: EntId, now_ms: i32) -> bool {
    // A linked item takes the runner's link arm instead (0x50385).
    if host.links.contains(id) {
        return false;
    }
    let Some(mut st) = host.ents.get(id).and_then(|e| e.item) else {
        return false;
    };
    let world = host.world.clone();
    let origin_atom = cx.intern_folded("origin");
    let angles_atom = cx.intern_folded("angles");
    {
        // `flags` 0x1000, which both the pickup and `ScrCmd_Hide` set (section 14.3).
        st.nodraw = st.taken || host.ents.get(id).is_some_and(|e| e.hidden());
        // CoD2's lets go of ground that moves too, and starts from rest (0x8107df2..0x8107e6a).
        let own = host.profile.items.own_flight;
        let loose =
            st.ground == ENTITYNUM_NONE as i32 || own && host.moves(st.ground as u32, now_ms);
        if loose && !(own && st.hangs) && st.pos.is_none_or(|p| p.tr_type != TR_GRAVITY) {
            let from = st.pos.filter(|_| !own);
            st.pos = Some(Trajectory {
                tr_type: TR_GRAVITY,
                tr_time: now_ms,
                tr_duration: 0,
                base: from.map_or_else(|| host.vec_field(cx, id, "origin"), |p| p.base),
                delta: from.map_or(Vec3::ZERO, |p| p.delta),
            });
        }
        if let (Some(mut pos), Some(world)) = (st.pos, world.as_deref()) {
            let weapon = crate::game::spawn::is_weapon_row(&host.defs, st.index as usize);
            let mask = if st.clipmask != 0 {
                st.clipmask
            } else {
                RUN_CLIPMASK
            };
            let mut origin = host.vec_field(cx, id, "origin");
            let ran = if host.profile.items.own_flight {
                crate::game::cod2_items::run_flight(
                    &world.collision,
                    &mut pos,
                    &mut origin,
                    bounds(weapon),
                    mask,
                    now_ms,
                )
            } else {
                run_flight(
                    &world.collision,
                    &mut pos,
                    &mut origin,
                    bounds(weapon),
                    mask,
                    now_ms,
                    &mut |floor| landing_lift(host, now_ms, floor),
                )
            };
            let _ = host.set_field(cx, id, origin_atom, Value::Vector(origin.into()));
            // `G_RunItem` links whatever still flies (1.1d 0x4ec19, 1.5b 0x4d7c4), so CoD1's deleted
            // in the air stays on the wire until its free. CoD2 frees in the call (0x8111f0a).
            if host.ents.get(id).is_some_and(|e| e.unlinked)
                && let Some(e) = host.ents.get_mut(id)
            {
                e.unlinked = false;
            }
            match ran {
                Ran::Flew | Ran::Nudged => st.pos = Some(pos),
                Ran::Landed { ground, normal } => {
                    st.pos = None;
                    st.apos = None;
                    st.ground = ground as i32;
                    let current = host.vec_field(cx, id, "angles").to_array();
                    let aligned =
                        crate::game::spawn::align_to_surface(current, normal.into(), weapon);
                    let _ = host.set_field(cx, id, angles_atom, Value::Vector(aligned));
                }
                Ran::NoDrop => {
                    host.free_entity(id);
                    return true;
                }
            }
        }
        let due = |think| {
            host.ents.get(id).is_some_and(|e| {
                e.think == Some(think) && e.nextthink != 0 && e.nextthink <= now_ms
            })
        };
        let respawn = due(ThinkFn::RespawnItem);
        let finish = due(ThinkFn::FinishSpawningItem);
        if let Some(e) = host.ents.get_mut_quiet(id) {
            if respawn || finish {
                // `G_RunThink` clears the think before it runs it.
                e.think = None;
                e.nextthink = 0;
            }
            e.item = Some(st);
        }
        if respawn {
            respawn_item(host, cx, id);
        }
        if finish {
            crate::game::spawn::finish_spawning_item(host, cx, id);
        }
    }
    true
}

/// `RespawnItem` (1.1d 0x4ec7c; items doc 14.8), a taken item's think and every placed item's `use`
/// (`Use_Item` 0x4efc8). A pick that is no item gets the hide, the event and the think cleared, not
/// the link. False on the team branch's `G_Error`, which lands in `game_error`.
pub fn respawn_item(host: &mut GameHost, cx: &mut Cx, id: EntId) -> bool {
    use crate::game::teams::{BAD_TEAMMASTER, Pick, respawn_pick};
    let target = match respawn_pick(host, cx, id) {
        Pick::Ent(t) => t,
        Pick::Freed => return true,
        Pick::BadTeammaster => {
            host.game_error = Some(BAD_TEAMMASTER.to_string());
            return false;
        }
    };
    if let Some(e) = host.ents.get_mut(target) {
        if let Some(i) = e.item.as_mut() {
            i.taken = false;
        }
        e.hidden_from = 0;
        e.events.add(EV_ITEM_RESPAWN, 0);
        e.nextthink = 0;
    }
    link(host, cx, target, CONTENTS_RESPAWNED);
    true
}

/// `Use_Item`, the `use` `G_SpawnItem` installs (1.1d 0x4e7af) on a placed
/// or script-spawned item; a dropped one has none. `None` for an entity
/// with no such `use`, else whether it ran without a `G_Error`.
pub fn use_item(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<bool> {
    host.ents
        .get(id)
        .and_then(|e| e.item)
        .filter(|i| !i.dropped && !i.deleted)?;
    Some(respawn_item(host, cx, id))
}

/// A listed item as `crate::push::push_with` sees it, `None` for an entity that
/// is not an item lying in the world.
pub fn push_body(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<crate::push::ItemBody> {
    if host.as_cod4().is_some() {
        return crate::game::cod4::push::loose_body(host, id);
    }
    let st = host.ents.get(id)?.item.filter(|i| !i.taken)?;
    let (mins, maxs) = bounds(crate::game::spawn::is_weapon_row(
        &host.defs,
        st.index as usize,
    ));
    Some(crate::push::ItemBody {
        origin: host.vec_field(cx, id, "origin"),
        mins,
        maxs,
        mask: if st.clipmask != 0 {
            st.clipmask
        } else {
            host.profile.push.default_mask
        },
        ground: st.ground,
        pass: None,
        normal: Vec3::ZERO,
    })
}

/// What a push did to an item, written back and relinked (movers doc 12). A pushed item loses its
/// ground unless it stood on the mover, and the next `run_items` drops it; one that fits nowhere is
/// only relinked.
pub fn place_pushed(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    step: &crate::game::mover::Step,
    fit: Option<crate::push::ItemPush>,
) {
    if host.as_cod4().is_some() {
        return crate::game::cod4::push::place_loose(host, cx, id, step, fit);
    }
    let Some(mut st) = host.ents.get(id).and_then(|e| e.item) else {
        return;
    };
    match fit {
        None => {}
        Some(crate::push::ItemPush::Dropped) => st.ground = ENTITYNUM_NONE as i32,
        Some(crate::push::ItemPush::At(at)) => {
            if st.ground != step.number as i32 {
                st.ground = ENTITYNUM_NONE as i32;
            }
            if let Some(pos) = st.pos.as_mut() {
                pos.base = at;
            }
        }
    }
    if let Some(e) = host.ents.get_mut(id) {
        e.item = Some(st);
    }
    match fit {
        // The `origin` write links it.
        Some(crate::push::ItemPush::At(at)) => {
            let origin = cx.intern_folded("origin");
            let _ = host.set_field(cx, id, origin, Value::Vector(at.into()));
        }
        _ => host.link_entity(cx, id),
    }
}

/// `G_MoverTeam`'s undo of an item push: `origin` and `s.pos.trBase` back
/// to `at`, the ground left as the push wrote it, and a relink (0x55750..
/// 0x557de).
pub fn restore_pushed(host: &mut GameHost, cx: &mut Cx, id: EntId, was: &crate::push::ItemBody) {
    if host.as_cod4().is_some() {
        return crate::game::cod4::push::restore_loose(host, cx, id, was);
    }
    let at = was.origin;
    if let Some(pos) = host
        .ents
        .get_mut(id)
        .and_then(|e| e.item.as_mut())
        .and_then(|st| st.pos.as_mut())
    {
        pos.base = at;
    }
    let origin = cx.intern_folded("origin");
    let _ = host.set_field(cx, id, origin, Value::Vector(at.into()));
}

/// The player as the pickup arithmetic sees it, off the host's mirrors.
pub fn inventory(host: &GameHost, slot: usize) -> Inventory {
    let v = host.clients[slot].vitals;
    let a = host.clients[slot].ammo;
    Inventory {
        weapons: host.clients[slot].weapons,
        ammo: a.ammo,
        clip: a.clip,
        health: v.health,
        max_health: v.max_health,
        alive: v.health > 0 && !v.dead,
    }
}

/// What a pickup or a drop changed, back onto the host: the weapons and
/// health directly, the ammo as ops for the sim.
pub fn write_back(host: &mut GameHost, slot: usize, before: &Inventory, after: &Inventory) {
    host.clients[slot].weapons = after.weapons;
    // CoD2's `BG_TakePlayerWeapon` (Mac 0x7bec4) empties the hand when it
    // takes the weapon in it; 1.1's leaves `ps.weapon` for pmove.
    let w = &mut host.clients[slot].weapons;
    if host.profile.items.take_empties_hand && w.current != 0 && !w.holds(w.current.into()) {
        w.current = 0;
    }
    for i in 0..NUM_AMMO {
        if after.ammo[i] != before.ammo[i] {
            host.weapon_op(slot, WeaponOp::SetAmmo(i, after.ammo[i]));
        }
        if after.clip[i] != before.clip[i] {
            host.weapon_op(slot, WeaponOp::SetClip(i, after.clip[i]));
        }
    }
    host.clients[slot].vitals.health = after.health;
}

/// Where a dropped weapon starts.
pub enum DropAt {
    /// `dropItem`'s: launched off the dropper, from `tag` on its model.
    Thrown { tag: String },
    /// `Drop_Weapon` with no tag, then put at rest where the item it was swapped for lay. UO does
    /// that only for a dropped item; off a placed one the drop goes on the floor under its launch,
    /// or flies on (coduo-diff.md 12.1). CoD2's takes the ground and the hanging of `taken` too
    /// (cod2-combat.md 6.3).
    Swap {
        origin: [f32; 3],
        angles: [f32; 3],
        taken: ItemState,
    },
}

/// How far below its launch UO's swap looks for a floor (0xa02d8).
const SWAP_FLOOR_DROP: f32 = 256.0;

/// `LaunchItem` (0x4db98): a new item at `origin`, flying at `velocity` from this frame, locked to
/// `owner` for [`OWNER_LOCKOUT_MS`], and in the drop ring. An owner that is no client (a
/// `misc_spawner`) is `None`.
pub(crate) fn launch(
    host: &mut GameHost,
    cx: &mut Cx,
    index: usize,
    origin: Vec3,
    velocity: Vec3,
    owner: Option<u8>,
) -> Result<EntId, ErrorKind> {
    let weapon_rows = host.profile.items.weapon_rows;
    let name = match crate::items::item_name(&host.defs, index) {
        Some(n) => n.to_string(),
        // CoD2's rows are its weapon list; that the classname is `weapon_` and the name is not
        // measured.
        None if weapon_rows => host.weapon_name(index).unwrap_or_default(),
        None => String::new(),
    };
    let classname = if weapon_rows {
        format!("weapon_{name}")
    } else {
        let radiant = host.weapons.get(index).map(|d| &d.radiant_name);
        radiant.filter(|r| !r.is_empty()).unwrap_or(&name).clone()
    };
    let classname = cx.intern_exact(&classname);
    // CoD2's weapons are registered by `precacheItem` (`register_weapon`).
    // Registered before the spawn, so a refusal leaves no entity behind.
    if host.profile.weapons == crate::game::profile::WeaponNumbering::Fixed {
        host.register_item(&name)?;
    }
    let id = host.ents.spawn(cx)?;
    for (field, value) in [
        ("classname", Value::String(classname)),
        ("origin", Value::Vector(origin.into())),
        ("angles", Value::Vector([0.0; 3])),
    ] {
        let atom = cx.intern_folded(field);
        host.set_field(cx, id, atom, value)?;
    }
    set_model(host, cx, id, index);
    // `LaunchItem`'s `G_DObjUpdate` (1.1d 0x4dcc5) makes the drop's object.
    cx.reach(Value::Entity(id));
    let now = host.level_time_ms;
    if let Some(e) = host.ents.get_mut(id) {
        e.item = Some(ItemState {
            index: index as u8,
            clip: 0,
            owner,
            dropped: true,
            taken: false,
            deleted: false,
            ground: 0,
            hangs: false,
            pos: Some(Trajectory {
                tr_type: TR_GRAVITY,
                tr_time: now,
                tr_duration: 0,
                base: origin,
                delta: velocity,
            }),
            apos: None,
            clipmask: LAUNCH_CLIPMASK,
            nodraw: false,
        });
    }
    link(host, cx, id, CONTENTS_ITEM);
    host.ents
        .schedule(id, ThinkFn::ClearOwner, now + OWNER_LOCKOUT_MS);
    hold_drop(host, cx, id);
    Ok(id)
}

/// The new drop `id`'s slot in the drop ring, freeing the drop it evicts:
/// at the next frame's think on 1.1d, 1.5b and UO, at once on CoD2
/// (`ItemRules::drop_ring_free_now`).
fn hold_drop(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    let rules = &host.profile.items;
    let mut scores = std::collections::HashMap::new();
    let mut cap = DROP_RING;
    if rules.drop_ring_farthest {
        cap = host
            .cvars
            .int("g_maxDroppedWeapons")
            .clamp(1, DROP_RING as i32) as usize;
        let players = playing_origins(host, cx);
        let held: Vec<EntId> = host.drop_ring.slots.iter().flatten().copied().collect();
        for e in held {
            let at = host.vec_field(cx, e, "origin");
            scores.insert(e, nearest_player_sq(&players, at));
        }
    }
    let (ents, by_number) = (&host.ents, rules.drop_ring_by_number);
    let holder = |id| holder(ents, by_number, id);
    let far = |e: EntId| Some(scores.get(&e).copied().unwrap_or(0.0));
    let old = host.drop_ring.claim(id, cap, &holder, &far);
    match old {
        Some(old) if rules.drop_ring_free_now => host.free_entity(old),
        Some(old) => host
            .ents
            .schedule(old, ThinkFn::Free, host.level_time_ms + 1),
        None => {}
    }
}

/// `r.currentOrigin` of every client the ring's score counts: connected (`client+0x4520`, 1.5b
/// `+0x20e8`, CoD2 `+0x26c4`, is 2) and playing. CoD1's is the one at his last link, CoD2's and
/// CoD4's the one his last think stored.
pub(crate) fn playing_origins(host: &mut GameHost, cx: &mut Cx) -> Vec<Vec3> {
    let mut out = Vec::new();
    for slot in 0..host.clients.len() {
        if !host.clients[slot].roster.is_some_and(|r| r.active) {
            continue;
        }
        let Some(player) = host.ents.handle(slot as u32) else {
            continue;
        };
        if !host.playing(cx, slot) {
            continue;
        }
        if host.profile.game == vcod_common::game::Game::Cod1 {
            out.push(Vec3::from(host.clients[slot].link_origin));
        } else {
            out.push(host.vec_field(cx, player, "origin"));
        }
    }
    out
}

/// `Drop_Weapon`'s and `Drop_Item`'s launch off player `slot` (section 8):
/// from the player's `origin` raised by half its box, along its `angles`
/// yaw at [`LAUNCH_SPEED`], climbing at `200 + 50 * crandom()`.
fn launch_off(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    index: usize,
) -> Result<EntId, ErrorKind> {
    let player = host
        .ents
        .handle(slot as u32)
        .ok_or(ErrorKind::BadType("no such player"))?;
    let yaw = host.vec_field(cx, player, "angles").to_array()[1];
    if host.profile.items.cvar_launch {
        return crate::game::cod2_items::launch_off(host, cx, slot, index, yaw);
    }
    let yaw = yaw.to_radians();
    let up = (f64::from(LAUNCH_UP) + f64::from(LAUNCH_UP_SPREAD) * crandom(host)) as f32;
    let velocity = Vec3::new(yaw.cos() * LAUNCH_SPEED, yaw.sin() * LAUNCH_SPEED, up);
    let mut origin = host.vec_field(cx, player, "origin");
    origin.z += host.clients.get(slot).map(|c| c.height).unwrap_or(0.0) * 0.5;
    launch(host, cx, index, origin, velocity, Some(slot as u8))
}

/// `SP_misc_spawner` (1.1d 0x53498, 1.5b 0x5393d, UO 0x5d2af; combat doc 5.9) for a map block.
/// Without a `spawnitem`, as for every script `spawn` of one, it warns and leaves the entity
/// unlinked with no `use`.
pub fn spawn_misc_spawner(host: &mut GameHost, cx: &mut Cx, id: EntId, classname: &str) {
    if classname != "misc_spawner" {
        return;
    }
    let field = cx.intern_folded("spawnitem");
    if !matches!(host.get_field(cx, id, field), Value::String(_)) {
        log::warn!("misc_spawner {} has no spawnitem", id.0);
        return;
    }
    host.misc_spawners.insert(id);
    host.link_entity(cx, id);
}

/// `misc_spawner_use` (1.1d 0x53468, 1.5b 0x538f3, UO 0x5d265), a map
/// spawner's `useBy`: `misc_spawner_think` 100 ms on, and a link. Returns
/// false for anything without it.
pub fn misc_spawner_use(host: &mut GameHost, cx: &mut Cx, id: EntId) -> bool {
    if !host.misc_spawners.contains(&id) {
        return false;
    }
    let at = host.level_time_ms + crate::game::entity::MISC_SPAWNER_THINK_MS;
    host.ents.schedule(id, ThinkFn::MiscSpawner, at);
    host.link_entity(cx, id);
    true
}

/// `misc_spawner_think` (1.1d 0x533fc, 1.5b 0x5385c, UO 0x5d1ce): `Drop_Item` (1.1d 0x4ed30) off
/// the spawner's `r.currentOrigin` along its yaw, with no owner. A name `BG_FindItem` misses drops
/// nothing.
pub fn misc_spawner_think(host: &mut GameHost, cx: &mut Cx, id: EntId) {
    let field = cx.intern_folded("spawnitem");
    let Value::String(name) = host.get_field(cx, id, field) else {
        return;
    };
    let name = cx.resolve(name).to_string();
    let Some(index) = crate::items::classname_index(&host.weapons, &name) else {
        log::warn!("misc_spawner {} failed to drop {name}", id.0);
        return;
    };
    let yaw = host.vec_field(cx, id, "angles").to_array()[1].to_radians();
    let up = (f64::from(LAUNCH_UP) + f64::from(LAUNCH_UP_SPREAD) * crandom(host)) as f32;
    let velocity = Vec3::new(yaw.cos() * LAUNCH_SPEED, yaw.sin() * LAUNCH_SPEED, up);
    let origin = host.vec_field(cx, id, "origin");
    if let Err(e) = launch(host, cx, index, origin, velocity, None) {
        log::warn!("misc_spawner {} failed to drop {name}: {e:?}", id.0);
    }
}

/// `Drop_Item(player, item, 0, 0)` (0x4ed30), `dropItem`'s arm for a
/// `bg_itemlist` row that is not a weapon: launched off the player with no
/// tag, no spin and zero angles.
pub fn drop_item(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    index: usize,
) -> Result<EntId, ErrorKind> {
    launch_off(host, cx, slot, index)
}

/// `Drop_Weapon` (0x4dd40) for a weapon `crate::game::pickup::drop_weapon` took off `slot`. A
/// thrown drop starts at `tag` on the dropper's posed model, else at the launch's mid-height; its
/// angles are the dropper's own, not the tag's (0x4e1e7).
pub fn launch_weapon(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    d: Dropped,
    at: DropAt,
) -> Result<EntId, ErrorKind> {
    let id = match &at {
        DropAt::Thrown { tag } => {
            let id = launch_off(host, cx, slot, d.weapon as usize)?;
            let player = host
                .ents
                .handle(slot as u32)
                .ok_or(ErrorKind::BadType("no such player"))?;
            if host.profile.items.tag_drops {
                // CoD2's start waits for the body's pose; its angles are the player's and its spin
                // `cod2_items::spin`.
                host.as_cod2_mut()
                    .ok_or_else(|| crate::game::host::wrong_game("dropitem"))?
                    .tag_drops
                    .push(crate::game::cod2_items::TagDrop {
                        item: id,
                        slot,
                        tag: tag.clone(),
                    });
                let angles = host.vec_field(cx, player, "angles").to_array();
                let atom = cx.intern_folded("angles");
                host.set_field(cx, id, atom, Value::Vector(angles))?;
                let spin = crate::game::cod2_items::spin(host);
                let now = host.level_time_ms;
                if let Some(i) = host.ents.get_mut(id).and_then(|e| e.item.as_mut()) {
                    i.apos = Some(Trajectory {
                        tr_type: TR_LINEAR,
                        tr_time: now,
                        tr_duration: 0,
                        base: angles.into(),
                        delta: spin,
                    });
                }
                return finish_drop(host, cx, id, d);
            }
            if let Some(start) = tag_start(host, cx, player, slot, tag) {
                let origin = cx.intern_folded("origin");
                host.set_field(cx, id, origin, Value::Vector(start.into()))?;
                if let Some(pos) = host
                    .ents
                    .get_mut(id)
                    .and_then(|e| e.item.as_mut())
                    .and_then(|i| i.pos.as_mut())
                {
                    pos.base = start;
                }
            }
            let angles = host.vec_field(cx, player, "angles").to_array();
            let atom = cx.intern_folded("angles");
            host.set_field(cx, id, atom, Value::Vector(angles))?;
            let spin = SPIN.map(|k| (f64::from(k) * crandom(host)) as f32);
            let spin = Vec3::from(spin);
            let now = host.level_time_ms;
            if let Some(i) = host.ents.get_mut(id).and_then(|e| e.item.as_mut()) {
                i.apos = Some(Trajectory {
                    tr_type: TR_LINEAR,
                    tr_time: now,
                    tr_duration: 0,
                    base: angles.into(),
                    delta: spin,
                });
            }
            id
        }
        DropAt::Swap {
            origin,
            angles,
            taken,
        } => {
            let id = launch_off(host, cx, slot, d.weapon as usize)?;
            let rest = if taken.dropped || !host.defs.proto.is_uo() {
                Some((*origin, Some(*angles)))
            } else {
                swap_floor(host, cx, id).map(|o| (o, None))
            };
            if let Some((origin, angles)) = rest {
                let atom = cx.intern_folded("origin");
                host.set_field(cx, id, atom, Value::Vector(origin))?;
                if let Some(angles) = angles {
                    let atom = cx.intern_folded("angles");
                    host.set_field(cx, id, atom, Value::Vector(angles))?;
                }
                let own = host.profile.items.own_flight;
                if let Some(i) = host.ents.get_mut(id).and_then(|e| e.item.as_mut()) {
                    i.pos = None;
                    if own {
                        (i.ground, i.hangs) = (taken.ground, taken.hangs);
                    }
                }
            }
            id
        }
    };
    finish_drop(host, cx, id, d)
}

/// UO's floor for a swap off a placed item (0x53f7c..0x54030): a box trace
/// [`SWAP_FLOOR_DROP`] down from the drop's launch under its `clipmask`;
/// the end when it meets something, else `None` and the drop flies on.
fn swap_floor(host: &mut GameHost, cx: &mut Cx, id: EntId) -> Option<[f32; 3]> {
    let world = host.world.clone()?;
    let start = host.vec_field(cx, id, "origin");
    let (mins, maxs) = bounds(true);
    let end = start - Vec3::Z * SWAP_FLOOR_DROP;
    let tr = world
        .collision
        .box_sweep(start, end, mins, maxs, LAUNCH_CLIPMASK, None);
    (tr.fraction < 1.0).then(|| tr.endpos.to_array())
}

/// A dropped weapon's rounds: the reserve in `count`, the clip beside it.
fn finish_drop(
    host: &mut GameHost,
    cx: &mut Cx,
    id: EntId,
    d: Dropped,
) -> Result<EntId, ErrorKind> {
    let count = cx.intern_folded("count");
    host.set_field(cx, id, count, Value::Int(d.count))?;
    if let Some(i) = host.ents.get_mut(id).and_then(|e| e.item.as_mut()) {
        i.clip = d.clip;
    }
    Ok(id)
}

/// Where a thrown drop starts: `tag` on the posed dropper, swept from the box's centre with the
/// item's box so it never starts inside a wall. A `setOrigin` in the same thread has already moved
/// it on CoD1 (items doc 14.1.1, 14.1.2).
fn tag_start(
    host: &mut GameHost,
    cx: &mut Cx,
    player: EntId,
    slot: usize,
    tag: &str,
) -> Option<Vec3> {
    let body = host.clients.get(slot).map(|c| &c.dobj)?.clone()?;
    let world = host.world.clone()?;
    let (origin, at) = match crate::game::link::world_tag_origin(host, cx, player, tag) {
        Some(at) => (host.vec_field(cx, player, "origin"), at),
        None => {
            let at = body.origin + crate::game::link::client_bone(host, slot, tag)?.0;
            (body.origin, at)
        }
    };
    let centre = origin + (body.mins + body.maxs) * 0.5;
    let (mins, maxs) = bounds(true);
    Some(
        world
            .collision
            .item_trace(centre, at, mins, maxs, TAG_CLIPMASK)
            .endpos,
    )
}

/// What the use key and the cursor hint found: an item to take, a turret to
/// man or a `trigger_use` to fire.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Activate {
    Item(EntId),
    Turret(EntId),
    /// A `trigger_use`: contents 0x200000 puts it on the same list
    /// (docs/research/cod11-gametypes-re-bel.md 4).
    Trigger(EntId),
    /// A United Offensive vehicle the player can board
    /// (docs/research/coduo-vehicles.md 1).
    Vehicle(EntId),
    /// A `func_door` or `func_door_rotating`, whose contents -1 put it on
    /// the list (cod11-movers.md 26).
    Door(EntId),
}

impl Activate {
    pub fn id(self) -> EntId {
        use Activate::*;
        let (Item(id) | Turret(id) | Trigger(id) | Vehicle(id) | Door(id)) = self;
        id
    }
}

/// `G_GetActivateEnt`'s query box about the muzzle (`.rodata` 0x7544c,
/// 0x75450, 0x75454; items doc 2.1).
const ACTIVATE_BOX: [f32; 3] = [192.0, 192.0, 96.0];
/// Its contents mask: items, turrets and `trigger_use` all carry 0x200000.
const CONTENTS_ACTIVATE: i32 = 0x20_0000;

/// `G_GetActivateEnt` (items doc 2.1): the best usable entity in reach that the muzzle sees past
/// the world. A turret `G_IsTurretUsable` refuses is cut before the trace here, after it on retail
/// (turrets doc 13).
pub fn activate_ent(
    host: &mut GameHost,
    cx: &mut Cx,
    slot: usize,
    eye: [f32; 3],
    view: [f32; 3],
) -> Option<Activate> {
    use crate::game::pickup::{activate_score, can_grab, item_kind};
    let muzzle = glam::Vec3::from(eye).trunc().to_array();
    let forward = crate::game::spawn::angle_forward(view);
    let inv = inventory(host, slot);
    let weapons = host.weapons.clone();
    let player = host
        .ents
        .handle(slot as u32)
        .map_or([0.0; 3], |c| host.vec_field(cx, c, "origin").to_array());
    let grenade_ms = host.clients.get(slot).map(|c| c.grenade_ms).unwrap_or(0);
    let on_ground = host.clients.get(slot).map(|c| c.on_ground).unwrap_or(false);
    // In the tree's order (0x4f224), which the stable score sort keeps for ties. The centre is the
    // link's box's.
    let lo = std::array::from_fn(|i| muzzle[i] - ACTIVATE_BOX[i]);
    let hi = std::array::from_fn(|i| muzzle[i] + ACTIVATE_BOX[i]);
    let walk = host.area.entities_in_box(lo, hi, CONTENTS_ACTIVATE);
    let mut scored: Vec<(Activate, f32, [f32; 3])> = Vec::new();
    let mut aimed = None;
    for n in walk {
        if n as usize == slot {
            continue;
        }
        let (Some(id), Some(link)) = (host.ents.handle(n), host.area.last_link(n)) else {
            continue;
        };
        let mut centre: [f32; 3] = std::array::from_fn(|i| (link.absmin[i] + link.absmax[i]) * 0.5);
        let hit = if let Some(item) = host.ents.get(id).and_then(|e| e.item) {
            let grabbable = !item.taken
                && item_kind(&host.defs, item.index as usize).is_some_and(|kind| {
                    can_grab(
                        &inv,
                        kind,
                        item.owner.map(usize::from),
                        slot,
                        false,
                        &weapons,
                    )
                });
            if !grabbable {
                continue;
            }
            Activate::Item(id)
        } else if host.turrets.contains_key(&id) {
            let origin = host.vec_field(cx, id, "origin").to_array();
            let yaw = host.vec_field(cx, id, "angles").to_array()[1];
            let rec = &host.turrets[&id];
            if !crate::game::turret::usable(rec, origin, yaw, player, grenade_ms, on_ground) {
                continue;
            }
            Activate::Turret(id)
        } else if host
            .triggers
            .get(id)
            .is_some_and(|t| t.kind == crate::game::trigger::TriggerKind::Use)
        {
            Activate::Trigger(id)
        } else if crate::game::mover::door::binary_state(host, id).is_some() {
            Activate::Door(id)
        } else if host.vehicles.live.contains_key(&id) {
            use crate::game::vehicle::seat;
            // UO 0x56e85: the view must stop on it, and there it is scored.
            let (met, at) =
                *aimed.get_or_insert_with(|| seat::aimed_at(host, cx, slot, muzzle, forward));
            if met != n || !seat::usable(host, cx, id, slot) {
                continue;
            }
            centre = at;
            Activate::Vehicle(id)
        } else {
            continue;
        };
        if let Some(s) = activate_score(muzzle, forward, centre) {
            scored.push((hit, s, centre));
        }
    }
    msort(&mut scored, |a, b| (a.1 - b.1) as i32 <= 0);
    let world = host.world.clone();
    scored.into_iter().find_map(|(hit, _, c)| {
        if matches!(hit, Activate::Vehicle(_)) {
            return Some(hit);
        }
        let blocked = world.as_ref().is_some_and(|w| {
            let tr = w.collision.point_trace(
                muzzle.into(),
                c.into(),
                vcod_common::collision::CONTENTS_SOLID | vcod_common::collision::CONTENTS_GLASS,
                false,
            );
            tr.fraction < 1.0 && w.collision.entity_num(&tr) == ENTITYNUM_WORLD
        });
        (!blocked).then_some(hit)
    })
}

/// glibc's `qsort` on a short list: a merge sort that takes from the left run while `le(left,
/// right)`. The comparator (0x50f88) truncates the score difference, so scores under 1.0 apart keep
/// their walk order (items doc 2.1).
pub(crate) fn msort<T: Clone>(v: &mut [T], le: impl Fn(&T, &T) -> bool + Copy) {
    if v.len() <= 1 {
        return;
    }
    let mid = v.len() / 2;
    msort(&mut v[..mid], le);
    msort(&mut v[mid..], le);
    let (left, right) = (v[..mid].to_vec(), v[mid..].to_vec());
    let (mut i, mut j) = (0, 0);
    for slot in v.iter_mut() {
        let take_left = j == right.len() || (i < left.len() && le(&left[i], &right[j]));
        *slot = if take_left {
            i += 1;
            left[i - 1].clone()
        } else {
            j += 1;
            right[j - 1].clone()
        };
    }
}

/// `Touch_Item` (section 7) for `slot` on item `id`, `touched` for the walk
/// and not the use key: the arithmetic, then its writes.
pub fn touch(host: &mut GameHost, cx: &mut Cx, id: EntId, slot: usize, touched: bool) {
    use crate::game::pickup::{ItemCounts, ItemKind, ItemView};
    let Some(state) = host.ents.get(id).and_then(|e| e.item) else {
        return;
    };
    if state.taken || state.deleted {
        return;
    }
    let count_atom = cx.intern_folded("count");
    let count = match host.get_field(cx, id, count_atom) {
        Value::Int(n) => n,
        _ => 0,
    };
    let mut counts = ItemCounts {
        count,
        clip: state.clip,
    };
    let index = usize::from(state.index);
    let name = host.weapon_name(index).unwrap_or_else(|| {
        let atom = cx.intern_folded("classname");
        match host.get_field(cx, id, atom) {
            Value::String(s) => cx.resolve(s).to_string(),
            _ => String::new(),
        }
    });
    let before = inventory(host, slot);
    let mut inv = before;
    let pools = host.cvars.on("g_weaponAmmoPools");
    let weapons = host.weapons.clone();
    let out = crate::game::pickup::touch_item(
        &mut inv,
        &ItemView {
            index,
            owner: state.owner.map(usize::from),
            name: &name,
        },
        &mut counts,
        slot,
        touched,
        &weapons,
        pools,
        &mut || host.rand_int(),
    );
    // `G_GivePlayerWeapon` picks the offhand before the item's rounds are in.
    if out.taken && weapons.offhand_class(index) != 0 && !before.weapons.holds(index) {
        crate::game::builtins::cod2::give_offhand(host, slot, index);
    }
    write_back(host, slot, &before, &inv);
    let _ = host.set_field(cx, id, count_atom, Value::Int(counts.count));
    if let Some(i) = host.ents.get_mut_quiet(id).and_then(|e| e.item.as_mut()) {
        i.clip = counts.clip;
    }
    if let Some(line) = out.log {
        log::debug!("script: {line}");
        // 1.1's line as is; the others' `Weapon;%d;%d;%s;%s` and `Item;...` with the GUID (0), the
        // slot, the cleaned name and the item (map-cycle doc 9).
        let text = if host.logs_1_1() {
            line.clone()
        } else {
            let (word, item) = line.split_once(": ").map_or(("", ""), |(w, rest)| {
                (w, rest.split_once(' ').map_or("", |(_, i)| i))
            });
            let name = crate::game::say::clean_name(host.client_name(slot));
            format!("{word};0;{slot};{name};{item}")
        };
        host.log_printf(format!("{text}\n"));
        host.keep_script_line(line);
    }
    for c in out.commands {
        host.command_to(slot, c);
    }
    if !out.taken {
        return;
    }
    let kind = crate::game::pickup::item_kind(&host.defs, index);
    if host.as_cod2().is_some() {
        // `CG_MenuShowNotify`'s element (cod2-combat.md 6.3.4): the health bar, the offhand
        // icons (0x810592b) or the ammo counter (0x810596e).
        let element = match kind {
            Some(ItemKind::Weapon(w)) if weapons.offhand_class(w as usize) != 0 => 4,
            Some(ItemKind::Weapon(_)) => 1,
            _ => 0,
        };
        host.command_to(slot, format!("I \"{element}\""));
    }
    let origin = host.vec_field(cx, id, "origin").to_array();
    let angles_atom = cx.intern_folded("angles");
    let angles = host.vec_field_at(cx, id, angles_atom).to_array();
    let swapped = out.drop.and_then(|d| {
        let at = DropAt::Swap {
            origin,
            angles,
            taken: state,
        };
        launch_weapon(host, cx, slot, d, at)
            .inspect_err(|e| {
                log::warn!(
                    "client {slot}: swap drop of weapon {} failed, the weapon is lost: {e:?}",
                    d.weapon
                )
            })
            .ok()
    });
    if let Some(player) = host.ents.handle(slot as u32) {
        let args = match kind {
            Some(ItemKind::Weapon(_)) => vec![
                Value::Entity(player),
                swapped.map_or(Value::Undefined, Value::Entity),
            ],
            _ => vec![Value::Entity(player)],
        };
        host.engine_notifies.push((id, "trigger", args));
    }
    if let Some(event) = out.event {
        host.client_sim_ops.push((
            slot,
            crate::game::host::SimOp::Event {
                event,
                parm: i32::from(state.index),
            },
        ));
    }
    // CoD2's `Touch_Item` frees a placed item too (0x8105feb).
    if host.profile.game == vcod_common::game::Game::Cod2 {
        host.free_entity(id);
        return;
    }
    let respawn = respawn_secs(host, cx, id, state.index as usize);
    if let Some(e) = host.ents.get_mut(id) {
        if let Some(i) = e.item.as_mut() {
            i.taken = true;
        }
        e.think = None;
        e.nextthink = 0;
    }
    // Contents 0 and a link (0x4d90c, 0x4da33): out of the tree.
    link(host, cx, id, 0);
    let now = host.level_time_ms;
    if state.dropped {
        host.ents
            .schedule(id, ThinkFn::Free, now + FREE_AFTER_PICKUP_MS);
    } else if let Some(secs) = respawn {
        host.ents
            .schedule(id, ThinkFn::RespawnItem, respawn_at(now, secs));
    }
}

fn respawn_at(now: i32, secs: i32) -> i32 {
    now.saturating_add(secs.saturating_mul(1000))
}

/// `Touch_Item`'s respawn (items doc 7): `g_weaponRespawn` for a `spawnflags & 8` weapon, else -1;
/// a non-zero `wait` replaces it, a non-zero `random` adds `crandom() * random`, at least 1. `None`
/// for no respawn.
fn respawn_secs(host: &mut GameHost, cx: &mut Cx, id: EntId, index: usize) -> Option<i32> {
    use crate::game::pickup::{ItemKind, item_kind};
    let mut field = |name: &str| {
        let atom = cx.intern_folded(name);
        match host.get_field(cx, id, atom) {
            Value::Int(i) => i as f32,
            Value::Float(f) => f,
            _ => 0.0,
        }
    };
    let spawnflags = field("spawnflags") as i32;
    let wait = field("wait");
    let random = field("random");
    if wait == -1.0 {
        return None;
    }
    let mut secs = match item_kind(&host.defs, index)? {
        ItemKind::Weapon(_) if spawnflags & 8 != 0 => host.cvars.int("g_weaponrespawn"),
        ItemKind::Weapon(_) | ItemKind::Health { .. } => -1,
        ItemKind::Ammo => 40,
    };
    if wait != 0.0 {
        secs = wait as i32;
    }
    if random != 0.0 {
        secs += (crandom(host) * f64::from(random)) as i32;
        secs = secs.max(1);
    }
    (secs > 0).then_some(secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::profile::{COD1_11, COD1_15, COD1_UO};
    use crate::game::testing::{fixture, floor_host};

    /// Items doc 14.2.
    #[test]
    fn the_landing_lift_reads_each_patchs_range() {
        for (profile, lo, hi) in [
            (&COD1_11, 0.0, 0.5),
            (&COD1_15, 0.5, 1.0),
            (&COD1_UO, 0.5, 1.0),
        ] {
            let mut host = GameHost::new(profile, vec![String::new(); 2048]);
            for _ in 0..1000 {
                let l = landing_lift(&mut host, 0, Vec3::ZERO);
                assert!(l > lo - 1e-6 && l <= hi, "{l} outside ({lo}, {hi}]");
            }
        }
    }

    #[test]
    fn an_unregistered_launch_leaves_no_entity() {
        let (mut vm, mut host) = fixture();
        host.initializing = false;
        let index = crate::items::classname_index(&host.weapons, "item_health").unwrap();
        let before = host.ents.iter_inuse().count();
        let r = vm.with_cx(|cx| launch(&mut host, cx, index, Vec3::ZERO, Vec3::ZERO, None));
        assert!(r.is_err());
        assert_eq!(host.ents.iter_inuse().count(), before);
    }

    /// `LaunchItem`'s `G_SetModel` and `G_DObjUpdate` give it them; a UO weapon lies as its
    /// `pickupModel`, unless that is empty.
    #[test]
    fn a_launched_item_has_a_model_and_an_object() {
        let file = |text: &str| {
            let map = vcod_common::xmodel::parse_weapon(&format!("WEAPONFILE\\{text}"));
            Some(vcod_common::weapon::WeaponDef::from_map(&map))
        };
        let defs = vec![
            None,
            file("worldModel\\xmodel/held\\pickupModel\\xmodel/lies"),
            file("worldModel\\xmodel/held\\pickupModel\\"),
        ];
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&COD1_UO, vec![String::new(); 2048]);
        let table = crate::weapons::WeaponTable::from_defs(defs).with_list(COD1_UO.defs);
        host.weapons = std::rc::Rc::new(table);
        let health = crate::items::classname_index(&host.weapons, "item_health").unwrap();
        for (index, lies) in [
            (health, "xmodel/health_medium"),
            (1, "xmodel/lies"),
            (2, "xmodel/held"),
        ] {
            let id = vm
                .with_cx(|cx| launch(&mut host, cx, index, Vec3::ZERO, Vec3::ZERO, None))
                .unwrap();
            assert!(vm.heap().reached(id));
            vm.with_cx(|cx| {
                let field = cx.intern_folded("model");
                let Value::String(model) = host.get_field(cx, id, field) else {
                    panic!("the drop has a model");
                };
                assert_eq!(cx.resolve(model), lies, "row {index}");
            });
        }
    }

    #[test]
    fn a_huge_respawn_wait_is_far_off() {
        assert_eq!(respawn_at(5000, 20), 25_000);
        assert!(respawn_at(5000, 3_000_000) > 5000 + 1_000_000);
        assert!(respawn_at(i32::MAX - 10, 1) > 0);
    }

    #[test]
    fn the_activate_sort_ties_scores_under_a_unit_apart() {
        let mut v = vec![('a', 5.0_f32), ('b', 4.5), ('c', 3.0)];
        msort(&mut v, |x, y| (x.1 - y.1) as i32 <= 0);
        assert_eq!(v.iter().map(|x| x.0).collect::<String>(), "cab");
    }

    /// Every drop scored alike.
    fn claim(ring: &mut DropRing, ents: &ObjectTable, by_number: bool, id: EntId) -> Option<EntId> {
        let held = |e| holder(ents, by_number, e);
        ring.claim(id, DROP_RING, &held, &|_| Some(0.0))
    }

    #[test]
    fn the_thirty_third_drop_evicts_slot_zero() {
        let mut vm = vcod_gsc::Vm::new();
        let mut ents = crate::game::entity::ObjectTable::new();
        let mut ring = DropRing::default();
        let ids: Vec<EntId> = (0..33)
            .map(|_| vm.with_cx(|cx| ents.spawn(cx).unwrap()))
            .collect();
        for id in &ids[..32] {
            assert_eq!(claim(&mut ring, &ents, false, *id), None);
        }
        assert_eq!(claim(&mut ring, &ents, false, ids[32]), Some(ids[0]));
        ents.free(ids[5]);
        let next = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(claim(&mut ring, &ents, false, next), None);
    }

    /// `G_FreeEntityRefs` cleared the slot at the free.
    #[test]
    fn a_deleted_drop_frees_its_ring_slot_and_a_reused_number_is_never_evicted() {
        let mut vm = vcod_gsc::Vm::new();
        let mut ents = crate::game::entity::ObjectTable::new();
        let mut ring = DropRing::default();
        let first = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(claim(&mut ring, &ents, false, first), None);
        for _ in 0..31 {
            let id = vm.with_cx(|cx| ents.spawn(cx).unwrap());
            assert_eq!(claim(&mut ring, &ents, false, id), None);
        }
        ents.free(first);
        let reuse = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(reuse.0, first.0);
        let a = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(claim(&mut ring, &ents, false, a), None);
        let b = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(claim(&mut ring, &ents, false, b), Some(a));
    }

    /// 1.1's slot-0 rule frees the one at his feet (coduo-diff.md 12.1).
    #[test]
    fn a_full_uo_ring_evicts_the_drop_farthest_from_the_players() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD1_UO, vec![String::new(); 2048]);
        host.cvars.set("g_maxDroppedWeapons", "3.0");
        let index = crate::items::classname_index(&host.weapons, "item_health").unwrap();
        host.clients[0].roster = Some(crate::game::scoreboard::RosterSlot {
            active: true,
            ..Default::default()
        });
        host.clients[0].link_origin = [0.0, 0.0, 0.0];
        let ids = vm.with_cx(|cx| {
            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            let state = Value::String(cx.intern_exact("playing"));
            let atom = cx.intern_folded("sessionstate");
            host.set_field(cx, player, atom, state).unwrap();
            [[0.0, 10.0], [2000.0, 0.0], [1000.0, 0.0], [500.0, 0.0]].map(|[x, y]| {
                launch(&mut host, cx, index, Vec3::new(x, y, 0.0), Vec3::ZERO, None).unwrap()
            })
        });
        let freeing =
            |host: &GameHost, id: EntId| host.ents.get(id).unwrap().think == Some(ThinkFn::Free);
        assert!(freeing(&host, ids[1]), "the drop 2000 off is evicted");
        for id in [ids[0], ids[2], ids[3]] {
            assert!(!freeing(&host, id));
        }
    }

    /// cod2-combat.md 6.3.
    #[test]
    fn a_full_cod2_ring_frees_the_drop_farthest_from_the_players_at_once() {
        let mut vm = vcod_gsc::Vm::new();
        let mut host = GameHost::new(&crate::game::profile::COD2, vec![String::new(); 2048]);
        host.cvars.set("g_maxDroppedWeapons", "16");
        host.clients[0].roster = Some(crate::game::scoreboard::RosterSlot {
            active: true,
            ..Default::default()
        });
        let ids = vm.with_cx(|cx| {
            let origin = cx.intern_folded("origin");
            let player = host.ents.spawn_client(cx, 0, None).unwrap();
            let state = Value::String(cx.intern_exact("playing"));
            let atom = cx.intern_folded("sessionstate");
            host.set_field(cx, player, atom, state).unwrap();
            host.set_field(cx, player, origin, Value::Vector([5000.0, 0.0, 0.0]))
                .unwrap();
            (0..17)
                .map(|i| {
                    let id = host.ents.spawn(cx).unwrap();
                    let x = if i == 7 {
                        0.0
                    } else {
                        5000.0 + 10.0 * i as f32
                    };
                    host.set_field(cx, id, origin, Value::Vector([x, 0.0, 0.0]))
                        .unwrap();
                    hold_drop(&mut host, cx, id);
                    id
                })
                .collect::<Vec<_>>()
        });
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(host.ents.get(*id).is_none(), i == 7, "drop {i}");
        }
    }

    /// `GetFreeCueSpot` tests only `inuse` (0x4da8c).
    #[test]
    fn on_1_1_a_reused_ring_number_is_held_and_evicted() {
        let mut vm = vcod_gsc::Vm::new();
        let mut ents = crate::game::entity::ObjectTable::new();
        let mut ring = DropRing::default();
        let first = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(claim(&mut ring, &ents, true, first), None);
        for _ in 0..31 {
            let id = vm.with_cx(|cx| ents.spawn(cx).unwrap());
            assert_eq!(claim(&mut ring, &ents, true, id), None);
        }
        ents.free(first);
        let reuse = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(reuse.0, first.0);
        let a = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(claim(&mut ring, &ents, true, a), Some(reuse));
    }

    /// `clientNum` 254 is a placed item's.
    #[test]
    fn a_placed_item_is_on_the_wire_until_it_is_taken() {
        let (mut vm, mut host) = fixture();
        let fg = crate::defs::V1.weapon_index("fg42_mp").unwrap();
        let id = vm.with_cx(|cx| {
            let id = host.ents.spawn(cx).unwrap();
            let cn = cx.intern_folded("classname");
            let v = Value::String(cx.intern_exact("mpweapon_fg42"));
            host.set_field(cx, id, cn, v).unwrap();
            attach(&mut host, cx, id, fg);
            id
        });
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let ents = vm.with_cx(|cx| crate::game::wire::packet_entities(&mut host, cx, p));
        let e = &ents[&id.0];
        assert_eq!(e.field_i32(p, "eType"), 3);
        assert_eq!(e.field_i32(p, "index"), fg as i32);
        assert_eq!(e.field_i32(p, "clientNum"), 254);
        host.ents.get_mut(id).unwrap().item.as_mut().unwrap().taken = true;
        let ents = vm.with_cx(|cx| crate::game::wire::packet_entities(&mut host, cx, p));
        assert!(!ents.contains_key(&id.0));
    }

    /// Items doc 12.6, 14.
    #[test]
    fn a_thrown_drop_flies_and_names_its_dropper_until_the_lockout_clears() {
        let (mut vm, mut host) = fixture();
        let fg = crate::defs::V1.weapon_index("fg42_mp").unwrap() as u8;
        let d = Dropped {
            weapon: fg,
            count: 70,
            clip: 20,
        };
        host.level_time_ms = 5000;
        let (id, swap) = vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 3, None).unwrap();
            let f = cx.intern_folded("angles");
            host.set_field(cx, c, f, Value::Vector([0.0, 90.0, 0.0]))
                .unwrap();
            let tag = "tag_weapon_right".to_string();
            let id = launch_weapon(&mut host, cx, 3, d, DropAt::Thrown { tag }).unwrap();
            let at = DropAt::Swap {
                origin: [826.0, 2274.0, -22.8],
                angles: [0.0, 270.0, 90.0],
                taken: host.ents.get(id).unwrap().item.unwrap(),
            };
            (id, launch_weapon(&mut host, cx, 3, d, at).unwrap())
        });
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let ents = vm.with_cx(|cx| crate::game::wire::packet_entities(&mut host, cx, p));
        let e = &ents[&id.0];
        assert_eq!(e.field_i32(p, "clientNum"), 3);
        assert_eq!(e.field_i32(p, "groundEntityNum"), 0);
        let pos = Trajectory::read(e, p, Trajectory::POS);
        assert_eq!((pos.tr_type, pos.tr_time), (TR_GRAVITY, 5000));
        assert!(pos.delta.x.abs() < 1e-3 && (pos.delta.y - 150.0).abs() < 1e-3);
        assert!(
            pos.delta.z > 50.0 && pos.delta.z <= 150.0,
            "{}",
            pos.delta.z
        );
        let apos = Trajectory::read(e, p, Trajectory::APOS);
        assert_eq!(apos.tr_type, TR_LINEAR);
        assert_eq!(apos.base, Vec3::new(0.0, 90.0, 0.0));
        assert!(apos.delta.cmplt(Vec3::ZERO).all(), "{:?}", apos.delta);
        assert_eq!(ents[&swap.0].field_i32(p, "groundEntityNum"), 0);
        assert_eq!(
            Trajectory::read(&ents[&swap.0], p, Trajectory::POS).tr_type,
            TR_STATIONARY
        );
        vm.with_cx(|cx| host.run_entity_thinks(cx, 5000 + OWNER_LOCKOUT_MS));
        let ents = vm.with_cx(|cx| crate::game::wire::packet_entities(&mut host, cx, p));
        assert_eq!(ents[&id.0].field_i32(p, "clientNum"), 254);
    }

    /// Frames of the item pass until `id` stops flying or is freed; the
    /// frame it stopped on.
    fn fly(vm: &mut vcod_gsc::Vm, host: &mut GameHost, id: EntId, from: i32) -> i32 {
        let mut now = from;
        for _ in 0..100 {
            now += 50;
            host.level_time_ms = now;
            vm.with_cx(|cx| run_items(host, cx, now));
            if host
                .ents
                .get(id)
                .and_then(|e| e.item)
                .is_none_or(|i| i.pos.is_none())
            {
                return now;
            }
        }
        panic!("item {id:?} never came down");
    }

    fn vec_field(vm: &mut vcod_gsc::Vm, host: &mut GameHost, id: EntId, name: &str) -> [f32; 3] {
        vm.with_cx(|cx| {
            let f = cx.intern_folded(name);
            match host.get_field(cx, id, f) {
                Value::Vector(v) => v,
                _ => panic!("{name} is not a vector"),
            }
        })
    }

    /// `delete()` takes the touch function either way; `linkto_ab` has retail's rows of the one in
    /// the air. CoD2 has nothing left to link (cod2-combat.md 6.3).
    #[test]
    fn an_item_deleted_at_rest_leaves_the_wire_and_one_in_the_air_stays() {
        use crate::game::profile;
        for (profile, lands, stays) in [
            (&profile::COD1_11, false, true),
            (&profile::COD1_11, true, false),
            (&profile::COD2, false, false),
        ] {
            let (mut vm, mut host) = floor_host(vcod_common::collision::test_world(&[]));
            host.profile = profile;
            let index = crate::items::classname_index(&host.weapons, "item_health").unwrap();
            let id = vm.with_cx(|cx| {
                host.ents.spawn_client(cx, 0, None).unwrap();
                let at = Vec3::new(0.0, 0.0, 200.0);
                launch(&mut host, cx, index, at, Vec3::ZERO, None).unwrap()
            });
            let now = if lands {
                fly(&mut vm, &mut host, id, 0)
            } else {
                0
            };
            let p = &vcod_common::net::protocol::PROTOCOL_V1;
            let sent = vm.with_cx(|cx| {
                crate::game::builtins::entity::unlink_and_free(&mut host, id);
                host.level_time_ms = now + 50;
                run_items(&mut host, cx, now + 50);
                touch(&mut host, cx, id, 0, true);
                crate::game::wire::packet_entities(&mut host, cx, p).contains_key(&id.0)
            });
            assert_eq!(sent, stays, "{:?}, lands: {lands}", profile.game);
            let item = host.ents.get(id).and_then(|e| e.item);
            assert!(item.is_none_or(|i| !i.taken));
        }
    }

    #[test]
    fn a_thrown_drop_lands_ahead_facing_the_droppers_yaw_with_the_weapon_roll() {
        let (mut vm, mut host) = floor_host(vcod_common::collision::test_world(&[]));
        let carbine = crate::defs::V1.weapon_index("m1carbine_mp").unwrap() as u8;
        let d = Dropped {
            weapon: carbine,
            count: 400,
            clip: 15,
        };
        host.clients[0].height = 70.0;
        let id = vm.with_cx(|cx| {
            let c = host.ents.spawn_client(cx, 0, None).unwrap();
            for (name, v) in [
                ("origin", [16.0, -32.0, 0.125]),
                ("angles", [0.0, 45.0, 0.0]),
            ] {
                let f = cx.intern_folded(name);
                host.set_field(cx, c, f, Value::Vector(v)).unwrap();
            }
            let tag = "tag_weapon_right".to_string();
            launch_weapon(&mut host, cx, 0, d, DropAt::Thrown { tag }).unwrap()
        });
        fly(&mut vm, &mut host, id, 0);
        let o = vec_field(&mut vm, &mut host, id, "origin");
        let rest = 1.0 + vcod_common::collision::SURFACE_CLIP_EPSILON;
        assert!(o[2] > rest && o[2] <= rest + 0.5, "z {}", o[2]);
        assert!(
            (o[0] - 16.0 - (o[1] + 32.0)).abs() < 1e-2,
            "off the yaw: {o:?}"
        );
        assert!(o[0] > 16.0 + 40.0, "landed short: {o:?}");
        let a = vec_field(&mut vm, &mut host, id, "angles");
        assert!(a[0].abs() < 1e-3, "pitch {}", a[0]);
        assert!((a[1] - 45.0).abs() < 1e-3, "yaw {}", a[1]);
        assert!((a[2] - 90.0).abs() < 1e-3, "roll {}", a[2]);
        let i = host.ents.get(id).unwrap().item.unwrap();
        assert_eq!(i.ground, ENTITYNUM_WORLD as i32);
        assert!(i.apos.is_none());
    }

    #[test]
    fn a_wall_drops_the_item_straight_down() {
        let wall = (Vec3::new(64.0, -512.0, 0.0), Vec3::new(80.0, 512.0, 512.0));
        let world = vcod_common::collision::test_world(&[wall]);
        let mut pos = Trajectory {
            tr_type: TR_GRAVITY,
            tr_time: 0,
            tr_duration: 0,
            base: Vec3::new(0.0, 0.0, 48.0),
            delta: Vec3::new(150.0, 0.0, 100.0),
        };
        let mut origin = pos.base;
        let mut now = 0;
        let ran = loop {
            now += 50;
            let ran = run_flight(
                &world,
                &mut pos,
                &mut origin,
                bounds(true),
                0x81,
                now,
                &mut |_| 0.25,
            );
            if ran != Ran::Flew {
                break ran;
            }
        };
        assert_eq!(ran, Ran::Nudged);
        let face = 64.0 - 1.0 - vcod_common::collision::SURFACE_CLIP_EPSILON;
        assert!((origin.x - (face - 1.0)).abs() < 1e-2, "x {}", origin.x);
        assert_eq!(
            (pos.tr_type, pos.tr_time, pos.delta),
            (TR_GRAVITY, now, Vec3::ZERO)
        );
        assert_eq!(pos.base, origin);
        let x = origin.x;
        let ran = loop {
            now += 50;
            let ran = run_flight(
                &world,
                &mut pos,
                &mut origin,
                bounds(true),
                0x81,
                now,
                &mut |_| 0.25,
            );
            if ran != Ran::Flew {
                break ran;
            }
        };
        assert!(matches!(ran, Ran::Landed { .. }));
        assert_eq!(origin.x, x);
    }

    /// The nodrop test runs only on a contact.
    #[test]
    fn a_landing_inside_nodrop_frees_the_item() {
        use vcod_common::collision::{CONTENTS_NODROP, CONTENTS_SOLID, synthetic_world};
        let world = synthetic_world(
            &[
                ("textures/test/solid", CONTENTS_SOLID, 0),
                ("textures/test/nodrop", CONTENTS_NODROP, 0),
            ],
            &[
                (0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0]),
                (1, [100.0, -64.0, 0.0], [300.0, 64.0, 64.0]),
                (1, [-64.0, -64.0, 40.0], [64.0, 64.0, 80.0]),
            ],
        );
        let run = |base: Vec3, delta: Vec3| {
            let mut pos = Trajectory {
                tr_type: TR_GRAVITY,
                tr_time: 0,
                tr_duration: 0,
                base,
                delta,
            };
            let mut origin = base;
            let mut now = 0;
            loop {
                now += 50;
                let ran = run_flight(
                    &world,
                    &mut pos,
                    &mut origin,
                    bounds(true),
                    0x81,
                    now,
                    &mut |_| 0.25,
                );
                if ran != Ran::Flew {
                    return ran;
                }
            }
        };
        assert_eq!(run(Vec3::new(200.0, 0.0, 48.0), Vec3::ZERO), Ran::NoDrop);
        assert!(matches!(
            run(Vec3::new(0.0, 0.0, 60.0), Vec3::ZERO),
            Ran::Landed { .. }
        ));
    }

    /// `cod2_lnxded` 0x8107f7e tests `startsolid` (`trace_t` +0x23).
    #[test]
    fn a_cod2_item_that_starts_in_solid_does_not_slide_along_a_wall() {
        let wall = (Vec3::new(5.0, -64.0, 0.0), Vec3::new(64.0, 64.0, 128.0));
        let behind = (Vec3::new(-64.0, -64.0, 0.0), Vec3::new(0.0, 64.0, 128.0));
        let run = |brushes: &[(Vec3, Vec3)]| {
            let world = vcod_common::collision::test_world(brushes);
            let base = Vec3::new(0.5, 0.0, 64.0);
            let mut pos = Trajectory {
                tr_type: TR_LINEAR,
                tr_time: 0,
                tr_duration: 0,
                base,
                delta: Vec3::new(20_000.0, 0.0, 0.0),
            };
            let mut origin = base;
            let (b, mask) = (bounds(true), RUN_CLIPMASK);
            crate::game::cod2_items::run_flight(&world, &mut pos, &mut origin, b, mask, 0)
        };
        assert_eq!(run(&[wall]), Ran::Flew, "the slide's sweep is clear");
        assert_eq!(run(&[wall, behind]), Ran::NoDrop);
    }

    /// `G_RunEntity` mirrors `flags` 0x1000 into `eFlags` 0x100.
    #[test]
    fn a_hidden_item_goes_out_with_nodraw() {
        use crate::game::builtins::entity::{hide, show};
        use vcod_gsc::Target;
        let (mut vm, mut host) = fixture();
        host.weapons = std::rc::Rc::new(crate::game::pickup::tests_table());
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let id = vm.with_cx(|cx| {
            let id = host.ents.spawn(cx).unwrap();
            let f = cx.intern_folded("classname");
            let v = Value::String(cx.intern_exact("mpweapon_kar98k"));
            host.set_field(cx, id, f, v).unwrap();
            let index = crate::items::classname_index(&host.weapons, "mpweapon_kar98k").unwrap();
            spawn_in_place(&mut host, cx, id, index, 1);
            id
        });
        let mut sent = |shown: Option<bool>, now: i32| {
            vm.with_cx(|cx| {
                match shown {
                    Some(false) => hide(&mut host, cx, Some(Target::Entity(id)), &[]).unwrap(),
                    Some(true) => show(&mut host, cx, Some(Target::Entity(id)), &[]).unwrap(),
                    None => Value::Undefined,
                };
                host.level_time_ms = now;
                run_items(&mut host, cx, now);
                let ents = crate::game::wire::packet_entities(&mut host, cx, p);
                ents[&id.0].field_i32(p, "eFlags")
            })
        };
        assert_eq!(sent(None, 1000), 16);
        assert_eq!(sent(Some(false), 1050), 16 | EF_NODRAW);
        assert_eq!(sent(Some(true), 1100), 16);
    }

    /// The health pack's `random` 0.5 has a one-second floor.
    #[test]
    fn a_taken_item_respawns_on_its_flags_and_fields() {
        let (mut vm, mut host) = fixture();
        host.weapons = std::rc::Rc::new(crate::game::pickup::tests_table());
        let colt = crate::defs::V1.weapon_index("colt_mp").unwrap();
        host.clients[0].weapons.give(colt, 3);
        host.clients[0].vitals.max_health = 100;
        host.clients[0].vitals.health = 40;
        host.cvars.set("g_weaponrespawn", "5.5");
        host.level_time_ms = 1000;
        let (weapon, health, plain) = vm.with_cx(|cx| {
            host.ents.spawn_client(cx, 0, None).unwrap();
            let mut make = |cls: &str, flags: i32, random: f32| {
                let id = host.ents.spawn(cx).unwrap();
                let f = cx.intern_folded("classname");
                let v = Value::String(cx.intern_exact(cls));
                host.set_field(cx, id, f, v).unwrap();
                let f = cx.intern_folded("spawnflags");
                host.set_field(cx, id, f, Value::Int(flags)).unwrap();
                let f = cx.intern_folded("random");
                host.set_field(cx, id, f, Value::Float(random)).unwrap();
                let index = crate::items::classname_index(&host.weapons, cls).unwrap();
                spawn_in_place(&mut host, cx, id, index, flags);
                id
            };
            (
                make("mpweapon_colt", 8 | 1, 0.0),
                make("item_health", 1, 0.5),
                make("item_health", 1, 0.0),
            )
        });
        vm.with_cx(|cx| {
            touch(&mut host, cx, weapon, 0, true);
            touch(&mut host, cx, health, 0, true);
            host.clients[0].vitals.health = 40;
            touch(&mut host, cx, plain, 0, true);
        });
        let taken = |host: &GameHost, id: EntId| host.ents.get(id).unwrap().item.unwrap().taken;
        assert_eq!(
            (
                taken(&host, weapon),
                taken(&host, health),
                taken(&host, plain)
            ),
            (true, true, true)
        );
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        for now in (1050..=6000).step_by(50) {
            host.level_time_ms = now;
            vm.with_cx(|cx| run_items(&mut host, cx, now));
            let ents = vm.with_cx(|cx| crate::game::wire::packet_entities(&mut host, cx, p));
            assert_eq!(ents.contains_key(&health.0), now >= 2000, "health at {now}");
            assert_eq!(
                ents.contains_key(&weapon.0),
                now >= 6000,
                "colt at {now}, `g_weaponrespawn 5.5`"
            );
            if now == 2000 {
                let e = &ents[&health.0];
                assert_eq!(e.field_i32(p, "eFlags"), 16 | EF_NODRAW);
                assert_eq!(e.field_i32(p, "eventSequence"), 1);
                assert_eq!(e.field_i32(p, "events[0]"), EV_ITEM_RESPAWN);
            }
            if now == 2050 {
                assert_eq!(ents[&health.0].field_i32(p, "eFlags"), 16);
            }
        }
        assert!(taken(&host, plain));
        let d = host.weapons.get(colt).unwrap().clone();
        for (pools, goes) in [("2", false), ("0.0", true)] {
            host.cvars.set("g_weaponAmmoPools", pools);
            host.clients[0].ammo.ammo[d.ammo_index] = d.max_ammo as i16 - 1;
            vm.with_cx(|cx| touch(&mut host, cx, weapon, 0, true));
            assert_eq!(taken(&host, weapon), goes, "`g_weaponAmmoPools {pools}`");
        }
    }
}
