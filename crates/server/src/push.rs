//! `G_MoverPush` and `G_TryPushingEntity`: what a moving brush model does to
//! the players and items on it and in its way
//! (docs/research/cod11-movers.md, section 12).

use crate::area::Link;
use crate::game::combat::Pass;
use crate::game::host::GameHost;
use crate::game::mover::Step;
use glam::Vec3;
use vcod_common::collision::{CollisionWorld, MASK_PLAYERSOLID, Pusher};
use vcod_common::movetrace::{Body, CONTENTS_BODY, MoveWorld, body_trace};
use vcod_common::net::protocol::ENTITYNUM_NONE;
use vcod_common::patch::Arith;
// `ANGLE2SHORT`'s factor is rodata 0x75bf4.
use vcod_common::pmove::cmd::ANGLE2SHORT;
use vcod_gsc::Cx;

/// `G_TryPushingEntity`'s jitter step, and its reach is half the body's
/// width (`maxs.x * 0.5`, rodata 0x75bf8 and 0x75c08).
const JITTER_INC: f32 = 4.0;

/// Where a game's `G_MoverPush` leaves 1.1's.
#[derive(Clone, Copy, Debug)]
pub struct PushRules {
    /// The candidate and the spot tests trace a capsule, not a box, and the walk meets a node's own
    /// list ahead of its children's (CoD2's 0x810ed84, 0x805ef8c; cod2-movement.md 23).
    pub capsule: bool,
    /// The mask of an entity whose `clipmask` is 0.
    pub default_mask: u32,
    /// A push that a client blocks still tries the rest of the list, names the last blocker and
    /// links them all again (CoD2's 0x810f4f0).
    pub tries_all: bool,
}

impl PushRules {
    pub const COD1: PushRules = PushRules {
        capsule: false,
        default_mask: 0x11,
        tries_all: false,
    };
    /// CoD4 1.7's too (0x8098bba, 0x8099840, 0x8099a5b).
    pub const COD2: PushRules = PushRules {
        capsule: true,
        default_mask: 0x811,
        tries_all: true,
    };
}

/// A client as the push reads and moves him.
#[derive(Clone, Debug)]
pub struct Rider {
    pub slot: usize,
    /// `r.currentOrigin`.
    pub origin: Vec3,
    /// Where he is linked, which a push makes his origin.
    pub linked_at: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub contents: u32,
    /// `s.groundEntityNum`.
    pub ground: u32,
    /// `ps.delta_angles[1]`, in shorts.
    pub delta_yaw: i32,
    /// `r.ownerNum`: the vehicle he sits in.
    pub owner: Option<u32>,
    /// Whether a mover may take him along.
    pub pushable: bool,
}

impl Rider {
    /// `None` while the contents are 0.
    fn body(&self) -> Option<Body> {
        (self.contents != 0).then_some(Body {
            entity: self.slot as u32,
            origin: self.origin,
            mins: self.mins,
            maxs: self.maxs,
            contents: self.contents,
        })
    }

    fn place(&mut self, at: Vec3) {
        self.origin = at;
        self.linked_at = at;
    }
}

/// One push to undo if a later entity blocks the mover: `G_MoverTeam` puts
/// every record back and relinks it (0x55744..0x557ef). A team keeps one
/// list over all its parts ([`push_with`]).
pub enum Pushed {
    Client {
        slot: usize,
        origin: Vec3,
        delta_yaw: i32,
    },
    Item {
        id: vcod_gsc::EntId,
        origin: Vec3,
    },
}

/// One entity `G_MoverPush` keeps off its list.
enum Kept {
    /// An index into `riders`.
    Client(usize),
    Item(vcod_gsc::EntId, ItemBody),
}

/// `G_MoverPush` (0x550f0) over `step.listed` in area-tree order (cod11-movers.md 12): all
/// unlinked first, each pushed and relinked on its turn. Returns the slots a `TR_SINE` pusher
/// crushed (21), or `Err` with the player who fits nowhere, everything pushed before him put back.
pub fn push_with(
    host: &mut GameHost,
    cx: &mut Cx,
    step: &Step,
    riders: &mut [Rider],
    world: &CollisionWorld,
    pushed: &mut Vec<Pushed>,
) -> Result<Vec<usize>, usize> {
    let rules = host.profile.push;
    let amove = step.to.1 - step.from.1;
    let yaw_short = (amove.y * ANGLE2SHORT) as i32 & 0xffff;
    let seats: Vec<(u32, u32)> = riders
        .iter()
        .filter_map(|r| Some((r.slot as u32, r.owner?)))
        .collect();

    // The list is filtered once, against the mover where it now is.
    let kept: Vec<Kept> = step
        .listed
        .iter()
        .filter_map(|&n| {
            let link = host.area.last_link(n);
            if let Some(i) = riders.iter().position(|r| r.slot as u32 == n) {
                let owners = Owners {
                    host,
                    seats: &seats,
                };
                return listed_client(&owners, step, &riders[i], link, world)
                    .then_some(Kept::Client(i));
            }
            let id = host.ents.handle(n)?;
            let body = crate::game::item::push_body(host, cx, id)?;
            let owners = Owners {
                host,
                seats: &seats,
            };
            item_in_way(&owners, step, n, &body, link, world).then_some(Kept::Item(id, body))
        })
        .collect();
    for k in &kept {
        host.area.unlink(match k {
            Kept::Client(i) => riders[*i].slot as u32,
            Kept::Item(id, _) => id.0,
        });
    }
    // A kept player is out of the tree until its turn relinks it, so it
    // blocks nobody listed ahead of it.
    let mut out: Vec<usize> = kept
        .iter()
        .filter_map(|k| match k {
            Kept::Client(i) => Some(*i),
            Kept::Item(..) => None,
        })
        .collect();

    let mut crushed = Vec::new();
    let mut blocker = None;
    for k in &kept {
        match k {
            Kept::Item(id, body) => {
                let fit = fit_item(rules, step, body, world);
                if let Some(ItemPush::At(_)) = fit {
                    pushed.push(Pushed::Item {
                        id: *id,
                        origin: body.origin,
                    });
                }
                // One that fits nowhere is relinked where it is (0x555d4).
                crate::game::item::place_pushed(host, cx, *id, step, fit);
            }
            Kept::Client(i) => {
                let i = *i;
                out.retain(|&o| o != i);
                let bodies: Vec<Body> = riders
                    .iter()
                    .enumerate()
                    .filter(|(o, _)| *o != i && !out.contains(o))
                    .filter_map(|(_, o)| o.body())
                    .collect();
                let r = &mut riders[i];
                match try_push(rules, step, r, &bodies, world) {
                    None if crate::game::mover::is_sine(host, step.ent) => {
                        crushed.push(r.slot);
                        continue;
                    }
                    None => {
                        blocker = Some(r.slot);
                        if rules.tries_all {
                            out.push(i);
                            continue;
                        }
                        break;
                    }
                    Some(Fit::Stays) => r.ground = ENTITYNUM_NONE,
                    Some(Fit::At(at)) => {
                        // Pushed off whatever else it stood on.
                        if r.ground != step.number {
                            r.ground = ENTITYNUM_NONE;
                        }
                        pushed.push(Pushed::Client {
                            slot: r.slot,
                            origin: r.origin,
                            delta_yaw: r.delta_yaw,
                        });
                        r.place(at);
                        r.delta_yaw = (r.delta_yaw + yaw_short) & 0xffff;
                    }
                }
                link_client(host, r);
            }
        }
    }
    if blocker.is_none() || rules.tries_all {
        for k in &kept {
            match k {
                Kept::Client(i) => link_client(host, &riders[*i]),
                Kept::Item(id, _) => host.link_entity(cx, *id),
            }
        }
    }
    if let Some(slot) = blocker {
        undo(host, cx, riders, pushed);
        return Err(slot);
    }
    Ok(crushed)
}

/// `G_TryPushingEntity`'s `trap_LinkEntity` of a pushed player, at
/// `r.currentOrigin`, unsnapped.
fn link_client(host: &mut GameHost, r: &Rider) {
    host.link_client(
        r.slot,
        r.linked_at.into(),
        (r.mins.into(), r.maxs.into()),
        r.contents as i32,
        true,
    );
}

/// `G_MoverTeam`'s walk back over the records, newest first: each entity
/// back where it was pushed from, a player's yaw delta
/// back, and a relink.
fn undo(host: &mut GameHost, cx: &mut Cx, riders: &mut [Rider], pushed: &[Pushed]) {
    for p in pushed.iter().rev() {
        match p {
            Pushed::Client {
                slot,
                origin,
                delta_yaw,
            } => {
                if let Some(r) = riders.iter_mut().find(|r| r.slot == *slot) {
                    r.place(*origin);
                    r.delta_yaw = *delta_yaw;
                    link_client(host, r);
                }
            }
            // Its ground stays `ENTITYNUM_NONE` (0x557b6 restores no ground).
            Pushed::Item { id, origin } => {
                crate::game::item::restore_pushed(host, cx, *id, *origin);
            }
        }
    }
}

/// `G_MoverPush`'s box test (0x5540e..0x5548f): a listed entity whose link
/// box misses the pusher's moved box is dropped before its trace. Boxes that
/// only touch miss.
fn overlaps_moved(step: &Step, link: Option<Link>) -> bool {
    let (Some((mins, maxs)), Some(l)) = (step.moved_box, link) else {
        return false;
    };
    (0..3).all(|i| l.absmin[i] < maxs[i] && l.absmax[i] > mins[i])
}

/// `r.ownerNum` as the per-entity clip reads it: a seated client's is his
/// vehicle, a driven UO vehicle's its driver (coduo-vehicles.md 13). Nothing
/// else linked under the push masks has one.
struct Owners<'a> {
    host: &'a GameHost,
    /// Each seated client's slot and vehicle.
    seats: &'a [(u32, u32)],
}

impl Owners<'_> {
    fn of(&self, n: u32) -> Option<u32> {
        if let Some(&(_, vehicle)) = self.seats.iter().find(|(s, _)| *s == n) {
            return Some(vehicle);
        }
        let id = self.host.ents.handle(n)?;
        self.host.vehicles.live.get(&id)?.seats[1].map(|s| s as u32)
    }
}

/// `G_MoverPush`'s candidate trace (game.mp 0x554ee): a `trap_Trace` of
/// the entity's box at its `r.currentOrigin` that does not move, passing the
/// entity itself, kept only when it names the pusher (0x55515).
fn names_pusher(
    owners: &Owners,
    step: &Step,
    me: u32,
    at: Vec3,
    shape: (Vec3, Vec3),
    mask: u32,
    world: &CollisionWorld,
) -> bool {
    first_named(owners, step, me, at, shape, mask, world) == Some(step.number)
}

/// The entity a position test of `me`'s box names, `None` for the world (which clips first,
/// 0x80916f4) or nothing: the first in the walk's order the box is inside, skipping `me`,
/// what `me` owns and what `me`'s owner owns (0x8090f18; movers doc 12.5).
fn first_named(
    owners: &Owners,
    step: &Step,
    me: u32,
    at: Vec3,
    (mins, maxs): (Vec3, Vec3),
    mask: u32,
    world: &CollisionWorld,
) -> Option<u32> {
    if world.world_box_position_test(at, mins, maxs, mask) {
        return None;
    }
    let host = owners.host;
    let capsule = host.profile.push.capsule;
    let pass = Pass {
        ent: me,
        owner: owners.of(me),
    };
    let (lo, hi) = (at + mins, at + maxs);
    let met = if capsule {
        host.area.entities_in_box(lo.into(), hi.into(), mask as i32)
    } else {
        host.area.trace_order(lo.into(), hi.into(), mask as i32)
    };
    for n in met {
        if pass.skips(n, owners.of(n)) {
            continue;
        }
        let inside = match entity_clip(host, step, n) {
            Some(pusher) => {
                world
                    .pusher_trace(pusher, at, at, mins, maxs, mask, !capsule)
                    .startsolid
            }
            None if capsule => host.area.last_link(n).is_some_and(|l| {
                let body = Body {
                    entity: n,
                    origin: Vec3::ZERO,
                    mins: Vec3::from(l.absmin) + 1.0,
                    maxs: Vec3::from(l.absmax) - 1.0,
                    contents: mask,
                };
                body_trace(at, at, mins, maxs, &body).startsolid
            }),
            // `CM_TempBoxModel` over the link box less its unit. A position test counts a
            // face it touches, as Q3's `CM_TestBoxInBrush` (not measured).
            None => host.area.last_link(n).is_some_and(|l| {
                (0..3).all(|k| lo[k] <= l.absmax[k] - 1.0 && hi[k] >= l.absmin[k] + 1.0)
            }),
        };
        if inside {
            return Some(n);
        }
    }
    None
}

/// What an entity clips a trace with when it is a brush model (`r.bmodel`,
/// `SV_ClipMoveToEntity` 0x8090f18): the pusher, a submodel, a world copy
/// or a UO vehicle's collmap. `None` for a box.
fn entity_clip(host: &GameHost, step: &Step, n: u32) -> Option<Pusher> {
    if n == step.number {
        return Some(step.pusher);
    }
    let id = host.ents.handle(n)?;
    match host.ents.get(id).and_then(|e| e.brush_model) {
        Some(0) => Some(Pusher::Copy(n)),
        Some(m) => Some(Pusher::Model(m as usize)),
        None => host
            .vehicles
            .live
            .get(&id)
            .and_then(|v| v.collmap)
            .map(|_| Pusher::Copy(n)),
    }
}

/// Whether `G_MoverPush` keeps a listed player: one standing on the mover,
/// or one whose box the mover's box now overlaps and whose candidate trace
/// names the mover (0x55405, 0x5540e, 0x554ee).
fn listed_client(
    owners: &Owners,
    step: &Step,
    r: &Rider,
    link: Option<Link>,
    world: &CollisionWorld,
) -> bool {
    if !r.pushable || r.contents & CONTENTS_BODY == 0 {
        return false;
    }
    // `r.currentOrigin` is `ps.origin` again past the cmd's touch pass
    // (0x405c7), unsnapped.
    r.ground == step.number
        || overlaps_moved(step, link)
            && names_pusher(
                owners,
                step,
                r.slot as u32,
                r.origin,
                (r.mins, r.maxs),
                MASK_PLAYERSOLID,
                world,
            )
}

/// Where the mover's move and turn take a point: moved, then turned about the mover's moved
/// origin (`G_TryPushingEntity`, 0x54956-0x54aae). 1.1d rounds once, off the x87 stack;
/// 1.5b and UO store `org`, `org2` and `org2 - org` (cod11-movers.md 21.4).
fn carried(step: &Step, at: Vec3, arith: Arith) -> Vec3 {
    let moved = at + (step.to.0 - step.from.0);
    let amove = step.to.1 - step.from.1;
    if amove == Vec3::ZERO {
        return moved;
    }
    let axis = vcod_common::x87::rotation_matrix(amove);
    if arith != Arith::Kept {
        // `G_RotatePoint` sums each row on the stack and stores it.
        let org = moved - step.to.0;
        let o = org.as_dvec3();
        let org2 = (axis[0].as_dvec3() * o.x + axis[1].as_dvec3() * o.y + axis[2].as_dvec3() * o.z)
            .as_vec3();
        return moved + (org2 - org);
    }
    let org = (moved - step.to.0).as_dvec3();
    let org2 = axis[0].as_dvec3() * org.x + axis[1].as_dvec3() * org.y + axis[2].as_dvec3() * org.z;
    (moved.as_dvec3() + (org2 - org)).as_vec3()
}

/// An item as `G_MoverPush` sees it. Only a placed or dropped item still on
/// the ground is listed: a taken one has contents 0, and the box query's
/// mask 0x2000180 takes an item by its contents' 0x100.
pub struct ItemBody {
    pub origin: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    /// `clipmask`, or [`PushRules::default_mask`] when it is 0 (0x554b3).
    pub mask: u32,
    /// `s.groundEntityNum`.
    pub ground: i32,
}

/// What a push does to an item. A mover never stalls on one: `G_MoverPush`
/// relinks an `eType` 3 entity that fits nowhere and goes on (0x555d4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ItemPush {
    /// Moved to the spot. Its ground is `ENTITYNUM_NONE` unless it stood on
    /// the mover.
    At(Vec3),
    /// Left where it is with its ground `ENTITYNUM_NONE`, so `G_RunItem`
    /// drops it.
    Dropped,
}

/// `G_MoverPush`'s test for one listed item: it stands on the mover, or its
/// link box overlaps the mover's moved box and its candidate trace under
/// its own push mask names the mover.
fn item_in_way(
    owners: &Owners,
    step: &Step,
    me: u32,
    item: &ItemBody,
    link: Option<Link>,
    world: &CollisionWorld,
) -> bool {
    item.ground == step.number as i32
        || overlaps_moved(step, link)
            && names_pusher(
                owners,
                step,
                me,
                item.origin,
                (item.mins, item.maxs),
                item.mask,
                world,
            )
}

/// `G_TryPushingEntity` for an item in the way: `None` when it fits
/// nowhere. An item is 2 units wide, under the jitter's reach, so the only
/// fallback is its own spot.
pub fn fit_item(
    rules: PushRules,
    step: &Step,
    item: &ItemBody,
    world: &CollisionWorld,
) -> Option<ItemPush> {
    let here = item.origin;
    // The sweep is the players' (see `try_push`): a zero-length box is
    // never inside terrain.
    let clear = |p: Vec3| {
        let t = world.item_trace(p, p, item.mins, item.maxs, item.mask);
        if t.startsolid || t.allsolid {
            return false;
        }
        if rules.capsule {
            return true;
        }
        if world.box_position_test(p, item.mins, item.maxs, item.mask) {
            return false;
        }
        let sweep = world.box_trace_except(here, p, item.mins, item.maxs, item.mask, step.pusher);
        !sweep.startsolid && sweep.fraction >= 1.0
    };
    let target = carried(step, here, world.arith());
    if clear(target) {
        Some(ItemPush::At(target))
    } else if clear(here) {
        Some(ItemPush::Dropped)
    } else {
        None
    }
}

/// Where a push leaves a body.
enum Fit {
    At(Vec3),
    /// Its own spot is still clear: a rider the mover slid out from under,
    /// left in the air.
    Stays,
}

/// Where a player can go: the carried spot, the first clear jitter around it in
/// `G_TryPushingEntity`'s order, or his own spot. `None` for nowhere.
fn try_push(
    rules: PushRules,
    step: &Step,
    r: &Rider,
    bodies: &[Body],
    world: &CollisionWorld,
) -> Option<Fit> {
    let (here, mins, maxs) = (r.origin, r.mins, r.maxs);
    let mw = MoveWorld::new(world, bodies, r.slot as u32);
    // `G_TryPushingEntity` moves `r.currentOrigin` (0x54956), which keeps
    // `ps.origin`'s fraction through every push.
    let target = carried(step, here, world.arith());
    let pusher = step.pusher;
    // Retail's test is one `trap_Trace` at the spot (0x54b3b). Ours also sweeps there: a
    // zero-length capsule is never `startsolid` under terrain (movers doc 12).
    let clear = |p: Vec3| {
        let t = mw.box_trace(p, p, mins, maxs, MASK_PLAYERSOLID);
        if t.startsolid || t.allsolid {
            return false;
        }
        if rules.capsule {
            return true;
        }
        if world.box_position_test(p, mins, maxs, MASK_PLAYERSOLID) {
            return false;
        }
        let sweep = world.box_trace_except(here, p, mins, maxs, MASK_PLAYERSOLID, pusher);
        !sweep.startsolid && sweep.fraction >= 1.0
    };
    if clear(target) {
        return Some(Fit::At(target));
    }
    let reach = maxs.x * 0.5;
    if reach > JITTER_INC {
        let mut z = 0.0;
        while z < reach {
            for fz in if z == 0.0 { vec![0.0] } else { vec![-z, z] } {
                let mut x = JITTER_INC;
                while x < reach {
                    for fx in [-x, x] {
                        let mut y = JITTER_INC;
                        while y < reach {
                            for fy in [-y, y] {
                                let p = target + Vec3::new(fx, fy, fz);
                                if clear(p) {
                                    return Some(Fit::At(p));
                                }
                            }
                            y += JITTER_INC;
                        }
                    }
                    x += JITTER_INC;
                }
            }
            z += JITTER_INC;
        }
    }
    clear(here).then_some(Fit::Stays)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(moved: (Vec3, Vec3)) -> Step {
        Step {
            ent: vcod_gsc::EntId(100, 0),
            number: 100,
            pusher: vcod_common::collision::Pusher::Model(1),
            from: (Vec3::ZERO, Vec3::ZERO),
            to: (Vec3::X, Vec3::ZERO),
            listed: vec![1],
            moved_box: Some(moved),
        }
    }

    /// `absmin >= maxs` or `absmax <= mins` on any axis (0x5540e..0x5548f).
    #[test]
    fn the_box_test_drops_a_box_that_only_touches() {
        let s = step((Vec3::new(0.0, 0.0, 0.0), Vec3::new(64.0, 64.0, 8.0)));
        let player = |x: f32| {
            Some(Link::boxed(
                [x, 32.0, 8.0],
                [-15.0, -15.0, 0.0],
                [15.0, 15.0, 70.0],
                0x2000000,
            ))
        };
        // absmin.x = 80 - 15 - 1 = 64: touching the max face.
        assert!(!overlaps_moved(&s, player(80.0)));
        assert!(overlaps_moved(&s, player(79.9)));
        // absmax.x = -16 + 15 + 1 = 0: touching the min face.
        assert!(!overlaps_moved(&s, player(-16.0)));
        assert!(overlaps_moved(&s, player(-15.9)));
        // Standing on the top face: absmin.z = 8 + 0 - 1 = 7 overlaps.
        assert!(overlaps_moved(&s, player(32.0)));
        assert!(!overlaps_moved(&s, None));
    }

    /// 0x8090f18: another rider of the same vehicle does not name his trace, a
    /// stranger standing in him does.
    #[test]
    fn the_candidate_trace_passes_what_the_pass_owner_owns() {
        let mut host = GameHost::new(&crate::game::profile::COD1_11, vec![String::new(); 2048]);
        let world = vcod_common::collision::test_world(&[]);
        let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
        let at = Vec3::new(0.0, 0.0, 0.125);
        let body = Link::boxed(at.into(), mins.into(), maxs.into(), CONTENTS_BODY as i32);
        let (me, other) = (1, 2);
        host.area.link(me, &body);
        host.area.link(other, &body);
        let s = step((Vec3::ZERO, Vec3::ONE));
        let named = |seats: &[(u32, u32)]| {
            let owners = Owners { host: &host, seats };
            first_named(&owners, &s, me, at, (mins, maxs), MASK_PLAYERSOLID, &world)
        };
        assert_eq!(named(&[]), Some(other));
        assert_eq!(named(&[(me, 300), (other, 300)]), None);
        // The owner itself is not passed: only what it owns.
        assert_eq!(named(&[(me, other)]), Some(other));
    }

    /// The retail rest spots `tag` logged for slots 1 and 2 in a pushcand
    /// capture (`PROBE <tag> <slot> (x, y, z)`).
    fn rest_spots(fixture: &str, tag: &str) -> [Vec3; 2] {
        [1, 2].map(|slot| {
            let head = format!("PROBE {tag} {slot} (");
            let l = fixture
                .lines()
                .find_map(|l| l.strip_prefix(&head))
                .expect("the tag in the fixture");
            let v: Vec<f32> = l
                .trim_end_matches(')')
                .split(", ")
                .map(|c| c.parse().unwrap())
                .collect();
            Vec3::new(v[0], v[1], v[2])
        })
    }

    /// `StuckInClient` shoves the pairs apart first, and one of each rests with his capsule clear
    /// of the slab's sloped brush but his box in it (movers doc 12, "The candidate trace").
    #[test]
    fn on_15_and_uo_a_body_whose_box_is_under_the_slab_stalls_it() {
        // A UO install's `main/` is 1.5's, so both run there.
        let cases = [
            (
                vcod_common::testing::game_fs_15(),
                include_str!("../tests/fixtures/movers/mp_carentan-dm-pushcand-1.5.txt"),
            ),
            (
                vcod_common::testing::uo_fs(),
                include_str!("../tests/fixtures/movers/mp_carentan-dm-pushcand-uo.txt"),
            ),
        ];
        let mut ran = 0;
        for (fs, fixture) in cases {
            let Some(fs) = fs else { continue };
            ran += 1;
            let p = crate::server::install_protocol(&fs);
            let bsp_path = fs.resolve_map("mp_carentan").unwrap();
            let bsp = vcod_common::bsp::parse(&fs.read(&bsp_path).unwrap()).unwrap();
            let world = crate::world::World::from_bsp(&bsp, Some(&fs)).collision;
            world.set_arith(Arith::for_protocol(p));
            let (mins, maxs) = (Vec3::new(-15.0, -15.0, 0.0), Vec3::new(15.0, 15.0, 70.0));
            let slab = Pusher::Model(5);
            let rules = crate::game::profile::COD1_15.push;
            let rider = |slot: usize, origin: Vec3| Rider {
                slot,
                origin,
                linked_at: origin,
                mins,
                maxs,
                contents: CONTENTS_BODY,
                ground: ENTITYNUM_NONE,
                delta_yaw: 0,
                owner: None,
                pushable: true,
            };
            let push = Step {
                number: 177,
                pusher: slab,
                from: (Vec3::ZERO, Vec3::ZERO),
                to: (Vec3::new(0.0, -8.0, 0.0), Vec3::ZERO),
                ..step((Vec3::ZERO, Vec3::ZERO))
            };
            for tag in ["after_stack", "after_half"] {
                let spots = rest_spots(fixture, tag);
                // The slab at rest: where pmove left them.
                world.set_model_pose(5, Vec3::ZERO, Vec3::ZERO);
                let under: Vec<Vec3> = spots
                    .into_iter()
                    .filter(|&at| {
                        world
                            .pusher_trace(slab, at, at, mins, maxs, MASK_PLAYERSOLID, true)
                            .startsolid
                    })
                    .collect();
                assert_eq!(under.len(), 1, "{tag}: one of {spots:?} under the slab");
                let at = under[0];
                let capsule = world.move_trace(at, at, mins, maxs, MASK_PLAYERSOLID);
                assert!(!capsule.startsolid, "{tag}: the capsule at {at} is clear");
                world.set_model_pose(5, push.to.0, Vec3::ZERO);
                assert!(
                    try_push(rules, &push, &rider(2, at), &[], &world).is_none(),
                    "{tag}: the slab finds {at} a spot"
                );
            }
            let alone = rest_spots(fixture, "set_alone")[0];
            assert!(matches!(
                try_push(rules, &push, &rider(1, alone), &[], &world),
                Some(Fit::At(at)) if at == alone - Vec3::Y * 8.0
            ));
            world.set_model_pose(5, Vec3::ZERO, Vec3::ZERO);
        }
        if ran == 0 {
            eprintln!("no 1.5 or UO install under COD_DIR: skipping");
        }
    }
}
