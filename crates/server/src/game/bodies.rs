//! The body queue: the eight corpse entities a gametype's `cloneplayer`
//! fills. `docs/research/cod11-combat.md` section 5.2 is the source for the
//! size, the entity numbers, the fields copied off the dying player and the
//! `eFlags` toggle; 5.3 for the flight, the landing and what the client does with a body.

use super::corpse::put_vec;
use super::host::GameHost;
use super::item::{Ran, landing_lift, run_flight};
use crate::area::Link;
use glam::Vec3;
use vcod_common::game::Game;
use vcod_common::movetrace::CONTENTS_CORPSE;
// The inverted `EF_TELEPORT_BIT` makes the client restart the anim in a reused slot; the think at
// `level.time + 250` clears `EF_CORPSE_FRESH` (0x456DC; combat doc 5.2, 5.3).
use vcod_common::net::flags::{
    EF_CORPSE_FRESH, EF_DEAD, EF_HULL_VIEW_V22, EF_IN_VEHICLE_V22, EF_MOUNTED, EF_TELEPORT_BIT,
};
use vcod_common::net::msg::{EntityState, EsField};
use vcod_common::net::protocol::{Cod1Wire, ENTITYNUM_NONE};
use vcod_common::net::trajectory::{TR_GRAVITY, Trajectory};
use vcod_common::playerpose::EF_ADS;
use vcod_common::pmove::HALF_WIDTH;

/// The client resolves the body model through `clientNum` on the roster
/// (clientstate-wire-format.md).
pub use vcod_common::net::flags::ET_CORPSE;

/// `G_SpawnPlayerClone` indexes `&g_entities[64 + level->bodyQueIndex]` and
/// advances the index `(i + 1) & 7`, so the queue is eight entities starting
/// immediately past the 64 client slots (section 5.2).
pub const BODY_FIRST: u32 = 64;
pub const BODY_QUEUE_SIZE: usize = 8;

const CORPSE_FRESH_MS: i32 = 250;

/// What `player_die` flattens the dying entity's `maxs[2]` to before the clone copies the box
/// (section 5.1 item 13).
pub const DEAD_HEIGHT: f32 = 30.0;

/// The fields the clone and its flight place a body with, which a refresh
/// keeps.
const PLACE_FIELDS: [EsField; 14] = [
    EsField::PosTrType,
    EsField::PosTrTime,
    EsField::PosTrBase0,
    EsField::PosTrBase1,
    EsField::PosTrBase2,
    EsField::PosTrDelta0,
    EsField::PosTrDelta1,
    EsField::PosTrDelta2,
    EsField::AposTrBase0,
    EsField::AposTrBase1,
    EsField::AposTrBase2,
    EsField::GroundEntityNum,
    EsField::AposTrType,
    EsField::AposTrTime,
];

pub struct Body {
    pub state: EntityState,
    pub born_ms: i32,
    /// The client slot the body was cloned from, taken by the first
    /// `refresh_newborn` after its birth.
    source: Option<usize>,
    /// A [`BodyQueue::push_raw`] corpse's own fresh bit: its `eFlags`
    /// field index, the bit and the ms after birth it goes out.
    fresh: Option<(usize, i32, i32)>,
    /// `None` once a CoD2 or CoD4 clone is done moving.
    pub moving: Option<BodyMove>,
}

/// What a clone carries beyond its entity state: `r.currentOrigin`, `r.maxs` as the clone took it,
/// and on CoD2 and CoD4 the death anim's node time (`game::corpse`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyMove {
    pub origin: Vec3,
    pub maxs: Vec3,
    pub anim: Option<crate::game::corpse::CorpseAnim>,
}

/// Nothing frees a clone on a timer: it lives until the eighth subsequent
/// death reuses its slot (section 5.2). So there is no expiry here, only
/// reuse.
pub struct BodyQueue {
    slots: Vec<Option<Body>>,
    /// Per slot, the state of the `eFlags` toggle bit the last push left.
    /// It survives the slot being reused, the way the retail entity's own
    /// `s.eFlags` does.
    toggles: Vec<bool>,
    next: usize,
}

impl BodyQueue {
    pub fn new(size: usize) -> Self {
        BodyQueue {
            slots: (0..size).map(|_| None).collect(),
            toggles: vec![false; size],
            next: 0,
        }
    }

    /// Clones the dying player's entity state into the next slot, `height` his box's top. The body
    /// is refreshed from client `source` once, at the first snapshot build, so a death animation
    /// raised after this call still lands on the corpse.
    pub fn push(
        &mut self,
        state: EntityState,
        source: Option<usize>,
        now_ms: i32,
        height: f32,
        p: &Cod1Wire,
    ) -> u32 {
        let i = self.next % self.slots.len();
        self.next += 1;
        self.toggles[i] = !self.toggles[i];
        let number = BODY_FIRST + i as u32;
        self.slots[i] = Some(Body {
            state: clone_of(&state, number, self.toggles[i], now_ms, p),
            born_ms: now_ms,
            source,
            fresh: None,
            moving: Some(BodyMove {
                origin: Vec3::from(state.origin(p)),
                maxs: Vec3::new(HALF_WIDTH, HALF_WIDTH, height),
                anim: None,
            }),
        });
        number
    }

    /// A corpse the caller built whole and launches itself: no refresh from a sim, only the
    /// teleport bit flipped on each use of the slot (0x811eaa4; cod2-protocol.md 15.7).
    /// `fresh` is the `eFlags` bit its think takes out and the ms after birth it does.
    pub fn push_raw(
        &mut self,
        mut state: EntityState,
        now_ms: i32,
        p: &Cod1Wire,
        fresh: Option<(i32, i32)>,
    ) -> u32 {
        let i = self.next % self.slots.len();
        self.next += 1;
        self.toggles[i] = !self.toggles[i];
        let number = BODY_FIRST + i as u32;
        state.number = number;
        if let Some(f) = EsField::EFlags.slot(p) {
            state.fields[f] = state.fields[f] & !0x2 | if self.toggles[i] { 0x2 } else { 0 };
        }
        self.slots[i] = Some(Body {
            state,
            born_ms: now_ms,
            source: None,
            fresh: fresh.and_then(|(bit, ms)| Some((EsField::EFlags.slot(p)?, bit, ms))),
            moving: None,
        });
        number
    }

    pub fn body_mut(&mut self, number: u32) -> Option<&mut Body> {
        number
            .checked_sub(BODY_FIRST)
            .and_then(|i| self.slots.get_mut(i as usize))
            .and_then(Option::as_mut)
    }

    pub fn body(&self, number: u32) -> Option<&Body> {
        let i = number.checked_sub(BODY_FIRST)? as usize;
        self.slots.get(i)?.as_ref()
    }

    /// A corpse's `r.currentOrigin`, what script reads as its `origin`.
    /// `None` for an empty slot or a CoD2 or CoD4 clone done moving.
    pub fn current_origin(&self, number: u32) -> Option<Vec3> {
        self.body(number)?.moving.map(|c| c.origin)
    }

    /// A body's `pos.trBase` or `apos.trBase` under `p`: a CoD4 corpse's
    /// `origin`, where `clonePlayer` put it, and any body's `angles`
    /// (`None` for an empty slot).
    pub fn tr_base(&self, number: u32, words: [EsField; 3], p: &Cod1Wire) -> Option<[f32; 3]> {
        let b = self.body(number)?;
        Some(words.map(|f| b.state.get_f32(p, f)))
    }

    /// `client->ps.velocity` as `cloneplayer` copies it, on a body not run since its birth.
    pub fn launch(&mut self, number: u32, velocity: Vec3, p: &Cod1Wire) {
        if let Some(b) = self.body_mut(number) {
            put_vec(&mut b.state, p, EsField::POS_TR_DELTA, velocity);
        }
    }

    /// Body `number`'s trajectory and place while it is in the air. One whose ground was freed is
    /// again (0x4eb24).
    fn flying(&self, number: u32, now_ms: i32, p: &Cod1Wire) -> Option<(Trajectory, BodyMove)> {
        let body = self.body(number)?;
        let mut pos = Trajectory::read(&body.state, p, Trajectory::POS);
        if pos.tr_type != TR_GRAVITY {
            if body.state.get(p, EsField::GroundEntityNum) != ENTITYNUM_NONE as i32 {
                return None;
            }
            (pos.tr_type, pos.tr_time) = (TR_GRAVITY, now_ms);
        }
        Some((pos, body.moving?))
    }

    /// What a frame of flight did to body `number`: a landing turns it onto the ground's plane
    /// (0x4EA44).
    fn place(&mut self, number: u32, pos: Trajectory, at: BodyMove, ran: Ran, p: &Cod1Wire) {
        let Some(body) = self.body_mut(number) else {
            return;
        };
        let e = &mut body.state;
        pos.write(e, p, Trajectory::POS);
        if let Ran::Landed { ground, normal } = ran {
            let angles = EsField::APOS_TR_BASE.map(|f| e.get_f32(p, f));
            let on = super::spawn::align_to_surface(angles, normal.into(), false);
            put_vec(e, p, EsField::APOS_TR_BASE, on.into());
            e.set(p, EsField::GroundEntityNum, ground as i32);
        }
        body.moving = Some(at);
    }

    /// [`GameHost::free_ground_refs`] over the bodies.
    pub fn free_ground_refs(&mut self, num: i32, p: &Cod1Wire) {
        for b in self.bodies_mut() {
            if b.state.get(p, EsField::GroundEntityNum) == num {
                b.state
                    .set(p, EsField::GroundEntityNum, ENTITYNUM_NONE as i32);
            }
        }
    }

    /// Every clone's entity number and move state, in slot order.
    pub fn corpses(&self) -> impl Iterator<Item = (u32, &BodyMove)> + '_ {
        let live = self.slots.iter().enumerate();
        live.filter_map(|(i, b)| Some((BODY_FIRST + i as u32, b.as_ref()?.moving.as_ref()?)))
    }

    /// The [`Self::corpses`] whose think has not run: what leaves their `eFlags` bit leaves the
    /// `r.contents` bit the bullet masks share (`BodyEnd`; cod2-combat.md 6.2, cod4-combat.md 5.3).
    pub fn fresh_corpses(&self) -> impl Iterator<Item = (u32, &BodyMove)> + '_ {
        let fresh = |n| {
            let b = self.body(n)?;
            b.fresh.filter(|&(i, bit, _)| b.state.fields[i] & bit != 0)
        };
        self.corpses().filter(move |&(n, _)| fresh(n).is_some())
    }

    /// Every live body, in slot order.
    pub fn bodies_mut(&mut self) -> impl Iterator<Item = &mut Body> {
        self.slots.iter_mut().flatten()
    }

    /// Re-reads every body born since the last call from its source client's sim, keeping its place
    /// and facing. A body cloned inside a cmd was born on the last frame's `level.time`, so the
    /// source, not the stamp, marks it new.
    pub fn refresh_newborn(
        &mut self,
        mut from_sim: impl FnMut(usize) -> Option<EntityState>,
        p: &Cod1Wire,
    ) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let Some(body) = slot else { continue };
            if let Some(fresh) = body.source.take().and_then(&mut from_sim) {
                let mut state = clone_of(
                    &fresh,
                    BODY_FIRST + i as u32,
                    self.toggles[i],
                    body.born_ms,
                    p,
                );
                // Where it lay at the clone: a gunner's release teleports
                // the sim back to its mount spot after (turrets doc 8).
                for f in PLACE_FIELDS {
                    state.set(p, f, body.state.get(p, f));
                }
                // A dead rider or gunner is put out after his clone, which kept these bits.
                let f = EsField::EFlags;
                let kept = body.state.get(p, f) & (EF_HULL_VIEW_V22 | EF_MOUNTED);
                state.set(p, f, state.get(p, f) | kept);
                body.state = state;
            }
        }
    }

    /// The think `cloneplayer` arms: 250 ms after a body is born its
    /// `eFlags` bit 0x800 goes out (`.so` 0x456DC).
    /// [`run`] runs it on the body's turn.
    pub fn run_think(&mut self, number: u32, now_ms: i32, p: &Cod1Wire) {
        let Some(index) = EsField::EFlags.slot(p) else {
            return;
        };
        let Some(body) = number
            .checked_sub(BODY_FIRST)
            .and_then(|i| self.slots.get_mut(i as usize))
            .and_then(Option::as_mut)
        else {
            return;
        };
        let age = now_ms.wrapping_sub(body.born_ms);
        match body.fresh {
            Some((i, bit, ms)) if age >= ms => body.state.fields[i] &= !bit,
            Some(_) => {}
            None if age >= CORPSE_FRESH_MS => body.state.fields[index] &= !EF_CORPSE_FRESH,
            None => {}
        }
    }

    /// [`BodyQueue::run_think`] for all eight.
    pub fn run_thinks(&mut self, now_ms: i32, p: &Cod1Wire) {
        for i in 0..BODY_QUEUE_SIZE as u32 {
            self.run_think(BODY_FIRST + i, now_ms, p);
        }
    }

    /// `G_FreeEntity` on body `number`, a script's `delete` of the entity
    /// `cloneplayer` returned: off the wire until the queue reuses the slot.
    pub fn free(&mut self, number: u32) {
        if let Some(slot) = number
            .checked_sub(BODY_FIRST)
            .and_then(|i| self.slots.get_mut(i as usize))
        {
            *slot = None;
        }
    }

    /// The live bodies, by entity number. No `Cod1Wire`: a body's fields are
    /// resolved once, at the push.
    pub fn entities(&self) -> impl Iterator<Item = (u32, EntityState)> + '_ {
        self.slots
            .iter()
            .flatten()
            .map(|b| (b.state.number, b.state.clone()))
    }
}

/// `G_RunEntity` on body `n`, a `physicsObject` (0x503e8): `G_RunItem`'s flight and landing, and
/// the think. One that comes down in `CONTENTS_NODROP` is freed. CoD2 and CoD4 move theirs
/// themselves (`game::corpse`).
pub fn run(host: &mut GameHost, n: u32, now_ms: i32) {
    let p = host.defs.proto;
    if host.profile.game == Game::Cod1
        && let Some(world) = host.world.clone()
        && let Some((mut pos, mut at)) = host.bodies.flying(n, now_ms, p)
    {
        let ran = run_flight(
            &world.collision,
            &mut pos,
            &mut at.origin,
            (super::corpse::MINS, at.maxs),
            super::corpse::CLIPMASK,
            now_ms,
            &mut |floor| landing_lift(host, now_ms, floor),
        );
        if ran == Ran::NoDrop {
            if let Some(id) = host.ents.handle(n) {
                host.free_entity(id);
            }
            return;
        }
        host.bodies.place(n, pos, at, ran, p);
        link(host, n);
    }
    host.bodies.run_think(n, now_ms, p);
    // The free a `delete` armed.
    if let Some(id) = host.ents.handle(n) {
        let _ = host.run_entity_think(id, now_ms);
    }
}

/// `trap_LinkEntity` on body `n`. Only UO's `cloneplayer` gives one contents (0x48d1d): no trace
/// asks for them, `clearVehiclePosition` finds its corpses by them (coduo-vehicles.md 16).
pub fn link(host: &mut GameHost, n: u32) {
    if host.defs.proto.is_uo()
        && let Some(at) = host.bodies.body_mut(n).and_then(|b| b.moving)
    {
        let (mins, maxs) = (super::corpse::MINS.into(), at.maxs.into());
        let link = Link::boxed(at.origin.into(), mins, maxs, CONTENTS_CORPSE as i32);
        host.area.link(n, &link);
    }
}

/// The corpse `cloneplayer` builds: the fields combat doc 5.2 names, onto an empty state. `toggle`
/// is the slot's inverted `eFlags` anim bit.
fn clone_of(
    state: &EntityState,
    number: u32,
    toggle: bool,
    now_ms: i32,
    p: &Cod1Wire,
) -> EntityState {
    let mut e = EntityState::null(p);
    e.number = number;
    let get = |name: EsField| state.get(p, name);
    let mut set = |f: EsField, v: i32| e.set(p, f, v);
    set(EsField::EType, ET_CORPSE);
    set(EsField::ClientNum, get(EsField::ClientNum));
    set(EsField::LegsAnim, get(EsField::LegsAnim));
    set(EsField::TorsoAnim, get(EsField::TorsoAnim));
    // Retail copies `ps->eFlags`, UO's less the seat bit (0x48ba9); the
    // entity's word adds `EF_DEAD` and `EF_ADS`, so they come off.
    set(
        EsField::EFlags,
        (get(EsField::EFlags) & !(EF_TELEPORT_BIT | EF_DEAD | EF_ADS | EF_IN_VEHICLE_V22))
            | if toggle { EF_TELEPORT_BIT } else { 0 }
            | EF_CORPSE_FRESH,
    );
    set(EsField::GroundEntityNum, ENTITYNUM_NONE as i32);
    set(EsField::PosTrType, TR_GRAVITY);
    set(EsField::PosTrTime, now_ms);
    for axis in 0..3 {
        for f in [
            EsField::POS_TR_BASE[axis],
            EsField::POS_TR_DELTA[axis],
            EsField::APOS_TR_BASE[axis],
        ] {
            set(f, get(f));
        }
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::protocol::PROTOCOL_V1;
    use vcod_common::net::trajectory::TR_STATIONARY;
    use vcod_gsc::{Host, Value};

    fn dying(p: &Cod1Wire, slot: u32) -> EntityState {
        let mut e = EntityState::null(p);
        e.number = slot;
        let set = |e: &mut EntityState, n: &str, v: i32| {
            e.fields[EntityState::field_index(p, n).unwrap()] = v;
        };
        set(&mut e, "eType", 1);
        set(&mut e, "clientNum", slot as i32);
        set(&mut e, "legsAnim", 700);
        set(&mut e, "torsoAnim", 512);
        // The dying entity's word: 0x10 off the playerstate, `EF_DEAD` and
        // `EF_ADS` added by the entity copy.
        set(&mut e, "eFlags", 16 | EF_DEAD | EF_ADS);
        set(&mut e, "pos.trBase[0]", 32.0f32.to_bits() as i32);
        e
    }

    #[test]
    fn a_body_keeps_the_dead_players_anims_client_num_and_place() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(2);
        let n = q.push(dying(p, 4), None, 1000, DEAD_HEIGHT, p);
        let (num, body) = q.entities().next().unwrap();
        assert_eq!(num, n);
        assert_eq!(body.number, n);
        assert_eq!(body.field_i32(p, "eType"), ET_CORPSE);
        assert_eq!(body.field_i32(p, "clientNum"), 4);
        assert_eq!(body.field_i32(p, "legsAnim"), 700);
        assert_eq!(body.field_i32(p, "torsoAnim"), 512);
        assert_eq!(body.origin(p)[0], 32.0);
    }

    /// The dm hit fixture's first corpse is on the wire 190 s after its death
    /// (`playerstate/mp_carentan-dm-hit-target.txt`, in git at 3d5a0e8a4).
    #[test]
    fn a_body_outlives_any_timer_and_only_reuse_frees_it() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(2);
        q.push(dying(p, 4), None, 1000, DEAD_HEIGHT, p);
        assert_eq!(q.entities().count(), 1);
        q.push(dying(p, 5), None, 1000 + 300_000, DEAD_HEIGHT, p);
        assert_eq!(q.entities().count(), 2, "a body has no lifetime");
    }

    #[test]
    fn a_third_body_reuses_the_oldest_slot() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(2);
        let first = q.push(dying(p, 1), None, 0, DEAD_HEIGHT, p);
        q.push(dying(p, 2), None, 100, DEAD_HEIGHT, p);
        let third = q.push(dying(p, 3), None, 200, DEAD_HEIGHT, p);
        assert_eq!(third, first, "the third push reuses the first slot");
        assert_eq!(q.entities().count(), 2);
        let states: Vec<_> = q.entities().collect();
        let reused = states.iter().find(|(n, _)| *n == first).unwrap();
        assert_eq!(reused.1.field_i32(p, "clientNum"), 3);
    }

    /// Combat doc 5.3 (0x4EA44).
    #[test]
    fn a_body_lies_along_the_ground_under_it() {
        let p = &PROTOCOL_V1;
        // Rising 20 degrees along +x.
        let ramp = vcod_common::collision::ramp_test_world(20.0, -200.0, 200.0);
        let (_, mut host) = crate::game::testing::floor_host(ramp);
        for (yaw, want) in [
            (0.0, [340.0, 0.0, 0.0]),
            (90.0, [0.0, 90.0, -20.0]),
            (180.0, [20.0, 180.0, 0.0]),
        ] {
            let mut e = dying(p, 4);
            e.set_f32(p, EsField::PosTrBase2, 120.0);
            e.set_f32(p, EsField::AposTrBase1, yaw);
            let n = host.bodies.push(e, None, 0, DEAD_HEIGHT, p);
            for now in (0..=1000).step_by(50) {
                run(&mut host, n, now);
            }
            let got = host.bodies.tr_base(n, EsField::APOS_TR_BASE, p).unwrap();
            let off = |i: usize| (got[i] - want[i]).abs();
            assert!((0..3).all(|i| off(i) < 0.01), "yaw {yaw}: {got:?}");
        }
    }

    /// `probe_corpseslope` and `probe_corpsefly`: each clone thrown as retail's first snapshot of
    /// it shows, then run against every later one and the script's reads (combat doc 5.3).
    #[test]
    fn a_clone_flies_and_lands_like_retail() {
        use vcod_common::net::protocol::{PROTOCOL_V6, PROTOCOL_V22};
        use vcod_common::testing::{game_fs_11, game_fs_15, uo_fs};
        let v1 = ["mp_carentan", "mp_carentan"];
        for (fs, p, maps, tag, lifts) in [
            (game_fs_11(), &PROTOCOL_V1, v1, "", 0.0..=0.5),
            (game_fs_15(), &PROTOCOL_V6, v1, "-1.5", 0.5..=1.0),
            (
                uo_fs(),
                &PROTOCOL_V22,
                ["mp_foy", "mp_carentan"],
                "-uo",
                0.5..=1.0,
            ),
        ] {
            let Some(fs) = fs else { continue };
            for (probe, map) in ["corpseslope", "corpsefly"].into_iter().zip(maps) {
                let path = fs.resolve_map(map).unwrap();
                let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
                let world = crate::world::World::from_bsp(&bsp, Some(&fs));
                let log = format!("tests/fixtures/dyingpose/{map}-dm-{probe}{tag}.txt");
                let off = replay(p, world, &format!("{probe}{tag}"), &log, lifts.clone());
                assert!(off.is_empty(), "{probe}{tag}: {off:#?}");
            }
        }
    }

    /// A clone's place and angles as script reads them after each frame.
    type Reads = Vec<(i32, [f32; 3], [f32; 3])>;

    fn replay(
        p: &'static Cod1Wire,
        world: crate::world::World,
        tag: &str,
        log: &str,
        lifts: std::ops::RangeInclusive<f32>,
    ) -> Vec<String> {
        let frames = vcod_common::testing::fixture_frames(
            p,
            &format!("net/gamestate-{tag}.bin"),
            &format!("net/snapshots-{tag}.bin"),
        );
        let corpse = |e: &EntityState| e.get(p, EsField::EType) == ET_CORPSE;
        // UO's wire turns an angle past 180 negative.
        let close = |a: &[f32; 3], b: &[f32; 3], by: f32| {
            let off = |(a, b): (&f32, &f32)| (a - b).abs();
            a.iter()
                .zip(b)
                .map(off)
                .all(|d| d.min((d - 360.0).abs()) < by)
        };
        let flags = |e: &EntityState| e.get(p, EsField::EFlags) & EF_TELEPORT_BIT;
        let mut vm = vcod_gsc::Vm::new();
        let profile = crate::game::profile::HostProfile::cod1(p);
        let mut host = GameHost::new(profile, vec![String::new(); 2048]);
        host.world = Some(std::rc::Rc::new(world));
        // Where each clone came to rest and the frame it first lay there.
        let mut rests: Vec<(i32, Vec3)> = Vec::new();
        for f in &frames {
            for e in f.snapshot.entities.values().filter(|e| corpse(e)) {
                let at = Vec3::from(e.origin(p));
                if !rests.iter().any(|r| r.1 == at) {
                    rests.push((f.snapshot.server_time.raw(), at));
                }
            }
        }
        host.test_item_lift = Some(Box::new(move |now, floor| {
            let floor = Vec3::from(floor);
            let on =
                |r: &&(i32, Vec3)| r.0 == now && r.1.truncate().distance(floor.truncate()) < 0.01;
            let mut found = rests.iter().filter(on).map(|r| r.1.z - floor.z);
            found.find(|l| lifts.contains(l)).unwrap_or(f32::NAN)
        }));
        // Each clone's log lines: the frame, `origin` and `angles` times 100.
        let text = std::fs::read_to_string(log).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("PROBE")).collect();
        let clones = lines.chunk_by(|_, b| b.starts_with("PROBE body"));
        let logged: Vec<Reads> = clones
            .filter(|c| c.len() > 1)
            .map(|c| {
                let line = |l: &&str| {
                    let words: Vec<&str> = l.split(' ').collect();
                    let n = |i: usize| -> f32 {
                        words[4 + i].trim_matches(['(', ')', ',']).parse().unwrap()
                    };
                    let turn = [3, 4, 5].map(|i| n(i) / 100.0);
                    (words[3].parse().unwrap(), [0, 1, 2].map(n), turn)
                };
                c[1..].iter().map(line).collect()
            })
            .collect();
        let mut off = Vec::new();
        let mut live = std::collections::BTreeMap::new();
        let mut reads: Vec<Reads> = vec![Vec::new(); logged.len()];
        for f in &frames {
            let now = f.snapshot.server_time.raw();
            for (&n, theirs) in f.snapshot.entities.iter().filter(|(_, e)| corpse(e)) {
                let (index, mut at) = match live.get(&n) {
                    Some(&(flag, index, at)) if flag == flags(theirs) => (index, at),
                    _ => {
                        // The one the long fall killed is dm's own clone, which no line logs.
                        let clone = logged.iter().position(|l| l[0].0 == now);
                        let Some((index, &(born, origin, angles))) =
                            clone.map(|i| (i, &logged[i][0]))
                        else {
                            host.bodies.push(theirs.clone(), None, now, DEAD_HEIGHT, p);
                            live.insert(n, (flags(theirs), usize::MAX, now));
                            continue;
                        };
                        let mut state = theirs.clone();
                        // One born in solid came down on its first frame.
                        if state.get(p, EsField::PosTrType) != TR_GRAVITY {
                            put_vec(&mut state, p, EsField::POS_TR_BASE, origin.into());
                            put_vec(&mut state, p, EsField::APOS_TR_BASE, angles.into());
                        }
                        let height = vcod_common::pmove::Stance::Stand.height();
                        let number = host.bodies.push(state, None, born, height, p);
                        assert_eq!(number, n);
                        vm.with_cx(|cx| host.ents.spawn_body(cx, n));
                        (index, born - 50)
                    }
                };
                if index == usize::MAX {
                    continue;
                }
                while at < now {
                    let id = host.ents.handle(n).unwrap();
                    let mut read = |field: &str| {
                        vm.with_cx(|cx| {
                            let field = cx.intern_folded(field);
                            match host.get_field(cx, id, field) {
                                Value::Vector(v) => v,
                                v => panic!("{v:?}"),
                            }
                        })
                    };
                    at += 50;
                    reads[index].push((at, read("origin"), read("angles")));
                    run(&mut host, n, at);
                }
                live.insert(n, (flags(theirs), index, at));
                let ours = &host.bodies.body_mut(n).unwrap().state;
                let ints = [
                    EsField::PosTrType,
                    EsField::PosTrTime,
                    EsField::GroundEntityNum,
                ];
                let same = ints.iter().all(|&f| ours.get(p, f) == theirs.get(p, f));
                let near = |fields: [EsField; 3], by: f32| {
                    let at = |e: &EntityState| fields.map(|f| e.get_f32(p, f));
                    close(&at(ours), &at(theirs), by)
                };
                if !(same
                    && near(EsField::POS_TR_BASE, 0.001)
                    && near(EsField::POS_TR_DELTA, 0.001)
                    && near(EsField::APOS_TR_BASE, 0.05))
                {
                    let show = |e: &EntityState| {
                        let turn = EsField::APOS_TR_BASE.map(|f| e.get_f32(p, f));
                        let ground = e.get(p, EsField::GroundEntityNum);
                        format!(
                            "{:?} {turn:?} on {ground}",
                            Trajectory::read(e, p, Trajectory::POS)
                        )
                    };
                    off.push(format!(
                        "{n} at {now}: {}, retail {}",
                        show(ours),
                        show(theirs)
                    ));
                }
            }
        }
        for (theirs, ours) in logged.iter().zip(&reads) {
            assert!(
                !ours.is_empty(),
                "{tag}: no snapshot of the clone at {}",
                theirs[0].0
            );
            for (time, origin, angles) in theirs {
                let Some((_, at, turn)) = ours.iter().find(|r| r.0 == *time) else {
                    continue;
                };
                // The log rounds to the hundredth.
                if !close(at, origin, 0.0101) || !close(turn, angles, 0.05) {
                    off.push(format!(
                        "script at {time}: {at:?} {turn:?}, retail {origin:?} {angles:?}"
                    ));
                }
            }
        }
        off
    }

    /// 0x4ec47, 0x4eb24.
    #[test]
    fn no_drop_frees_a_body_and_a_freed_ground_drops_it() {
        use vcod_common::collision::{CONTENTS_NODROP, CONTENTS_SOLID, synthetic_world};
        let p = &PROTOCOL_V1;
        let world = synthetic_world(
            &[
                ("textures/test/solid", CONTENTS_SOLID, 0),
                ("textures/test/nodrop", CONTENTS_NODROP, 0),
            ],
            &[
                (0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0]),
                (1, [100.0, -64.0, 0.0], [300.0, 64.0, 64.0]),
            ],
        );
        let (mut vm, mut host) = crate::game::testing::floor_host(world);
        let mut clone = |x: f32, z: f32| {
            let mut e = dying(p, 0);
            e.set_f32(p, EsField::PosTrBase0, x);
            e.set_f32(p, EsField::PosTrBase2, z);
            let n = host.bodies.push(e, None, 0, DEAD_HEIGHT, p);
            let id = vm.with_cx(|cx| host.ents.spawn_body(cx, n));
            for now in (0..=1000).step_by(50) {
                run(&mut host, n, now);
            }
            (n, host.ents.get(id).is_some())
        };
        assert_eq!(clone(200.0, 40.0), (64, false), "in the no-drop box");
        let (n, lives) = clone(0.0, 40.0);
        assert!(lives, "beside it");
        let ours = |host: &GameHost| host.bodies.entities().next().unwrap().1;
        assert_eq!(ours(&host).get(p, EsField::PosTrType), TR_STATIONARY);
        // As if it had come down on the entity, 200 up.
        let body = host.bodies.body_mut(n).unwrap();
        body.state.set(p, EsField::GroundEntityNum, 300);
        body.moving.as_mut().unwrap().origin.z += 200.0;
        body.state.set_f32(p, EsField::PosTrBase2, 200.0);
        run(&mut host, n, 1050);
        assert_eq!(ours(&host).origin(p)[2], 200.0, "at rest on it");
        host.free_ground_refs(300);
        for now in (1100..=2500).step_by(50) {
            run(&mut host, n, now);
        }
        assert!(ours(&host).origin(p)[2] < 1.0, "back on the floor");
    }

    /// Combat doc 5.2.
    #[test]
    fn a_slots_anim_toggle_flips_on_every_push() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(1);
        q.push(dying(p, 1), None, 0, DEAD_HEIGHT, p);
        let first = q.entities().next().unwrap().1.field_i32(p, "eFlags");
        q.push(dying(p, 2), None, 100, DEAD_HEIGHT, p);
        let second = q.entities().next().unwrap().1.field_i32(p, "eFlags");
        assert_ne!(first & EF_TELEPORT_BIT, second & EF_TELEPORT_BIT);
        // Everything but that bit is the player's own eFlags, plus the
        // fresh-corpse marker every push sets.
        let rest = !(EF_TELEPORT_BIT | EF_CORPSE_FRESH);
        assert_eq!(first & rest, 16);
        assert_eq!(second & rest, 16);
        assert_eq!(first & EF_CORPSE_FRESH, EF_CORPSE_FRESH);
    }

    #[test]
    fn refresh_newborn_takes_the_sims_anims_once() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(2);
        q.push(dying(p, 4), Some(4), 1000, DEAD_HEIGHT, p);
        let mut fresh = dying(p, 4);
        fresh.fields[EntityState::field_index(p, "legsAnim").unwrap()] = 18;
        let number = q.entities().next().unwrap().0;

        q.refresh_newborn(|slot| (slot == 4).then(|| fresh.clone()), p);
        let (n, body) = q.entities().next().unwrap();
        assert_eq!(n, number, "the refresh keeps the body's own number");
        assert_eq!(body.number, number);
        assert_eq!(body.field_i32(p, "legsAnim"), 18);
        assert_eq!(body.field_i32(p, "eType"), ET_CORPSE);

        // The source is spent: a later frame does not re-read it.
        fresh.fields[EntityState::field_index(p, "legsAnim").unwrap()] = 999;
        q.refresh_newborn(|_| Some(fresh.clone()), p);
        assert_eq!(q.entities().next().unwrap().1.field_i32(p, "legsAnim"), 18);
    }

    /// Turrets doc 8.
    #[test]
    fn refresh_newborn_keeps_the_place_it_was_cloned_at() {
        let p = &PROTOCOL_V1;
        let set = |e: &mut EntityState, n: &str, v: f32| {
            e.fields[EntityState::field_index(p, n).unwrap()] = v.to_bits() as i32;
        };
        let mut q = BodyQueue::new(1);
        let mut dead = dying(p, 4);
        set(&mut dead, "pos.trBase[1]", 16.0);
        set(&mut dead, "apos.trBase[1]", 90.0);
        // The driver of a jeep on a mine.
        let seated = EF_IN_VEHICLE_V22 | EF_HULL_VIEW_V22;
        dead.set(p, EsField::EFlags, seated);
        q.push(dead, Some(4), 1000, DEAD_HEIGHT, p);
        let flags = |q: &BodyQueue| q.entities().next().unwrap().1.get(p, EsField::EFlags);
        assert_eq!(flags(&q) & seated, EF_HULL_VIEW_V22, "the clone");
        let mut released = dying(p, 4);
        set(&mut released, "pos.trBase[0]", -40.0);
        set(&mut released, "pos.trBase[1]", 0.0);
        set(&mut released, "apos.trBase[1]", 229.0);
        released.fields[EntityState::field_index(p, "legsAnim").unwrap()] = 18;
        q.refresh_newborn(|_| Some(released.clone()), p);
        let body = q.entities().next().unwrap().1;
        assert_eq!(body.origin(p)[..2], [32.0, 16.0]);
        assert_eq!(body.field_f32(p, "apos.trBase[1]"), 90.0);
        assert_eq!(flags(&q) & seated, EF_HULL_VIEW_V22, "once refreshed");
        assert_eq!(body.field_i32(p, "legsAnim"), 18);
    }

    /// Combat doc 5.2.
    #[test]
    fn the_fresh_corpse_bit_lasts_two_hundred_and_fifty_ms() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(1);
        q.push(dying(p, 0), None, 5000, DEAD_HEIGHT, p);
        let flags = |q: &BodyQueue| q.entities().next().unwrap().1.field_i32(p, "eFlags");
        assert_eq!(flags(&q) & EF_CORPSE_FRESH, EF_CORPSE_FRESH);
        q.run_thinks(5200, p);
        assert_eq!(
            flags(&q) & EF_CORPSE_FRESH,
            EF_CORPSE_FRESH,
            "the marker is cleared 250 ms in, not before"
        );
        q.run_thinks(5250, p);
        assert_eq!(flags(&q) & EF_CORPSE_FRESH, 0);
        // The slot's own anim toggle is untouched by the think.
        assert_eq!(flags(&q) & EF_TELEPORT_BIT, EF_TELEPORT_BIT);
    }
}
