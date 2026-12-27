//! The body queue: the eight corpse entities a gametype's `cloneplayer`
//! fills. `docs/research/cod11-combat.md` section 5.2 is the source for the
//! size, the entity numbers, the fields copied off the dying player and the
//! `eFlags` toggle; 5.3 for the settle and what the client does with a body.

use glam::Vec3;
use vcod_common::collision::CollisionWorld;
// The inverted `EF_TELEPORT_BIT` makes the client restart the anim in a reused slot; the think at
// `level.time + 250` clears `EF_CORPSE_FRESH` (0x456DC; combat doc 5.2, 5.3).
use vcod_common::net::flags::{EF_CORPSE_FRESH, EF_DEAD, EF_TELEPORT_BIT};
use vcod_common::net::msg::{EntityState, EsField};
use vcod_common::net::protocol::{Cod1Wire, ENTITYNUM_NONE, ENTITYNUM_WORLD};
use vcod_common::net::trajectory::{TR_GRAVITY, TR_STATIONARY};
use vcod_common::playerpose::EF_ADS;

/// The client resolves the body model through `clientNum` on the roster
/// (clientstate-wire-format.md).
pub use vcod_common::net::flags::ET_CORPSE;

/// `G_SpawnPlayerClone` indexes `&g_entities[64 + level->bodyQueIndex]` and
/// advances the index `(i + 1) & 7`, so the queue is eight entities starting
/// immediately past the 64 client slots (section 5.2).
pub const BODY_FIRST: u32 = 64;
pub const BODY_QUEUE_SIZE: usize = 8;

const CORPSE_FRESH_MS: i32 = 250;

/// The bounds the settle traces with. `player_die` flattens the dying
/// entity's `maxs[2]` to 30 before the clone copies the box (section 5.1
/// item 13); the width is the player's own.
const CORPSE_HEIGHT: f32 = 30.0;

/// How far the settle looks for ground below the body (`G_BounceItem` 0x4E916). One born higher
/// than this keeps its birth height: there is no per-frame item physics here.
const SETTLE_DROP: f32 = 128.0;

/// The lift `G_BounceItem` adds to the contact point before it settles
/// (0x4EA02, a random value in (0, 0.5]). Taken as its midpoint: nothing
/// reads the value back, and a constant keeps a body's origin reproducible.
const SETTLE_LIFT: f32 = 0.25;

/// The fields `clone_of` and `settle` place a body with, which a refresh
/// keeps from the clone.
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
    /// A clone's own move (`game::corpse`).
    pub cod2: Option<Cod2Corpse>,
}

/// What a CoD2 or CoD4 clone carries beyond its entity state: `r.currentOrigin`, `r.maxs` as the
/// clone took it, and the death anim's node time (`game::corpse`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cod2Corpse {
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

    /// Clones the dying player's entity state into the next slot. The body is refreshed from client
    /// `source` once, at the first snapshot build, so a death animation raised after this call
    /// still lands on the corpse.
    pub fn push(
        &mut self,
        state: EntityState,
        source: Option<usize>,
        now_ms: i32,
        collision: Option<&CollisionWorld>,
        p: &Cod1Wire,
    ) -> u32 {
        let i = self.next % self.slots.len();
        self.next += 1;
        self.toggles[i] = !self.toggles[i];
        let number = BODY_FIRST + i as u32;
        self.slots[i] = Some(Body {
            state: clone_of(&state, number, self.toggles[i], now_ms, collision, p),
            born_ms: now_ms,
            source,
            fresh: None,
            cod2: None,
        });
        number
    }

    /// A corpse the caller built whole: settled, no refresh from a sim, only the teleport bit
    /// flipped on each use of the slot (0x811eaa4; cod2-protocol.md 15.7). `fresh` is the `eFlags`
    /// bit its think takes out and the ms after birth it does.
    pub fn push_raw(
        &mut self,
        mut state: EntityState,
        now_ms: i32,
        collision: Option<&CollisionWorld>,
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
        settle(&mut state, collision, p);
        self.slots[i] = Some(Body {
            state,
            born_ms: now_ms,
            source: None,
            fresh: fresh.and_then(|(bit, ms)| Some((EsField::EFlags.slot(p)?, bit, ms))),
            cod2: None,
        });
        number
    }

    pub fn body_mut(&mut self, number: u32) -> Option<&mut Body> {
        number
            .checked_sub(BODY_FIRST)
            .and_then(|i| self.slots.get_mut(i as usize))
            .and_then(Option::as_mut)
    }

    /// A CoD2 corpse's `r.currentOrigin`, what script reads as its
    /// `origin` (`None` for a 1.1 body or an empty slot).
    pub fn cod2_origin(&self, number: u32) -> Option<Vec3> {
        let i = number.checked_sub(BODY_FIRST)? as usize;
        self.slots.get(i)?.as_ref()?.cod2.map(|c| c.origin)
    }

    /// A body's `pos.trBase` under `p`: a CoD4 corpse's `origin`, where
    /// `clonePlayer` put it (`None` for an empty slot).
    pub fn tr_base(&self, number: u32, p: &Cod1Wire) -> Option<Vec3> {
        let i = number.checked_sub(BODY_FIRST)? as usize;
        let b = self.slots.get(i)?.as_ref()?;
        let mut at = [0.0; 3];
        for (k, v) in at.iter_mut().enumerate() {
            let f = EsField::POS_TR_BASE[k].slot(p)?;
            *v = f32::from_bits(b.state.fields[f] as u32);
        }
        Some(Vec3::from(at))
    }

    /// Every CoD2 or CoD4 clone's entity number and move state, in slot
    /// order.
    pub fn corpses(&self) -> impl Iterator<Item = (u32, &Cod2Corpse)> + '_ {
        let live = self.slots.iter().enumerate();
        live.filter_map(|(i, b)| Some((BODY_FIRST + i as u32, b.as_ref()?.cod2.as_ref()?)))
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
        collision: Option<&CollisionWorld>,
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
                    collision,
                    p,
                );
                // Where it lay at the clone: a gunner's release teleports
                // the sim back to its mount spot after (turrets doc 8).
                for f in PLACE_FIELDS {
                    state.set(p, f, body.state.get(p, f));
                }
                body.state = state;
            }
        }
    }

    /// The think `cloneplayer` arms: 250 ms after a body is born its
    /// `eFlags` bit 0x800 goes out (`.so` 0x456DC).
    /// `ScriptRuntime::run_entity_pass` runs it on the body's own number.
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

/// The corpse `cloneplayer` builds: the fields combat doc 5.2 names, onto an empty state. `toggle`
/// is the slot's inverted `eFlags` anim bit. [`settle`] does the launch and the landing here.
fn clone_of(
    state: &EntityState,
    number: u32,
    toggle: bool,
    now_ms: i32,
    collision: Option<&CollisionWorld>,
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
    // Retail copies `ps->eFlags`; the entity's word adds `EF_DEAD` and
    // `EF_ADS` on top (`BG_PlayerStateToEntityState`), so they come off.
    set(
        EsField::EFlags,
        (get(EsField::EFlags) & !(EF_TELEPORT_BIT | EF_DEAD | EF_ADS))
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
    settle(&mut e, collision, p);
    e
}

/// One downward trace instead of retail's launch and bounce (0x4EB18, 0x4E858), then its turn onto
/// the ground's plane (0x4EA44). The body rests even without ground: a retail client sinks one left
/// under `TR_GRAVITY` (combat doc 5.3).
fn settle(e: &mut EntityState, collision: Option<&CollisionWorld>, p: &Cod1Wire) {
    e.set(p, EsField::PosTrType, TR_STATIONARY);
    e.set(p, EsField::PosTrTime, 0);
    e.set(p, EsField::GroundEntityNum, ENTITYNUM_WORLD as i32);
    for axis in 0..3 {
        e.set(p, EsField::POS_TR_DELTA[axis], 0);
    }
    let Some(collision) = collision else { return };
    // `pos.trBase` is the player's origin, at the feet, so the trace box
    // stands on the start point.
    let start = Vec3::from(e.origin(p));
    let half = vcod_common::pmove::HALF_WIDTH;
    let trace = collision.box_trace(
        start,
        start - Vec3::Z * SETTLE_DROP,
        Vec3::new(-half, -half, 0.0),
        Vec3::new(half, half, CORPSE_HEIGHT),
    );
    // One born inside geometry traces the same way down (0x4E916) and lies on what is below that.
    if trace.allsolid || trace.fraction >= 1.0 {
        return;
    }
    let endpos = trace.endpos + Vec3::Z * SETTLE_LIFT;
    let angles = EsField::APOS_TR_BASE.map(|f| e.get_f32(p, f));
    let angles = super::spawn::align_to_surface(angles, trace.normal.into(), false);
    for axis in 0..3 {
        e.set_f32(p, EsField::POS_TR_BASE[axis], endpos[axis]);
        e.set_f32(p, EsField::APOS_TR_BASE[axis], angles[axis]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::protocol::PROTOCOL_V1;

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
        let n = q.push(dying(p, 4), None, 1000, None, p);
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
        q.push(dying(p, 4), None, 1000, None, p);
        assert_eq!(q.entities().count(), 1);
        q.push(dying(p, 5), None, 1000 + 300_000, None, p);
        assert_eq!(q.entities().count(), 2, "a body has no lifetime");
    }

    #[test]
    fn a_third_body_reuses_the_oldest_slot() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(2);
        let first = q.push(dying(p, 1), None, 0, None, p);
        q.push(dying(p, 2), None, 100, None, p);
        let third = q.push(dying(p, 3), None, 200, None, p);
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
        let angles = |collision: &CollisionWorld, yaw: f32| {
            let mut e = dying(p, 4);
            e.set_f32(p, EsField::PosTrBase2, 120.0);
            e.set_f32(p, EsField::AposTrBase1, yaw);
            let mut q = BodyQueue::new(1);
            q.push(e, None, 1000, Some(collision), p);
            let (_, body) = q.entities().next().unwrap();
            EsField::APOS_TR_BASE.map(|f| body.get_f32(p, f))
        };
        let level = vcod_common::collision::test_world(&[]);
        assert_eq!(angles(&level, 90.0), [0.0, 90.0, 0.0], "on a level floor");
        // Rising 20 degrees along +x.
        let ramp = vcod_common::collision::ramp_test_world(20.0, -200.0, 200.0);
        for (yaw, want) in [
            (0.0, [340.0, 0.0, 0.0]),
            (90.0, [0.0, 90.0, -20.0]),
            (180.0, [20.0, 180.0, 0.0]),
        ] {
            let got = angles(&ramp, yaw);
            let off = |i: usize| (got[i] - want[i]).abs();
            assert!((0..3).all(|i| off(i) < 0.01), "yaw {yaw}: {got:?}");
        }
    }

    /// `client-probes/probe_corpseslope`: each corpse pushed where retail cloned it. Left out: a
    /// clone still walking (UO's 4), and one stuck in a wall that retail left hanging (6).
    #[test]
    fn a_corpse_rests_on_a_slope_like_retail() {
        use vcod_common::net::protocol::{PROTOCOL_V6, PROTOCOL_V22};
        use vcod_common::testing::{game_fs_11, game_fs_15, uo_fs};
        for (fs, p, map, tag) in [
            (game_fs_11(), &PROTOCOL_V1, "mp_carentan", ""),
            (game_fs_15(), &PROTOCOL_V6, "mp_carentan", "-1.5"),
            (uo_fs(), &PROTOCOL_V22, "mp_foy", "-uo"),
        ] {
            let Some(fs) = fs else { continue };
            let path = fs.resolve_map(map).unwrap();
            let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
            let world = crate::world::World::from_bsp(&bsp, Some(&fs));
            let fixture = format!("tests/fixtures/dyingpose/{map}-dm-corpseslope{tag}.txt");
            let text = std::fs::read_to_string(fixture).unwrap();
            let vecs = |l: &str| -> Vec<[f32; 3]> {
                l.split('(')
                    .skip(1)
                    .map(|v| {
                        let v = v.split(')').next().unwrap();
                        let v: Vec<f32> = v.split(", ").map(|x| x.parse().unwrap()).collect();
                        [v[0], v[1], v[2]]
                    })
                    .collect()
            };
            let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("PROBE")).collect();
            let slopes: Vec<&[&str]> = lines
                .chunk_by(|_, b| !b.starts_with("PROBE slope"))
                .collect();
            assert_eq!(slopes.len(), 8, "{map}{tag}");
            let mut off = Vec::new();
            let left_out = if p.is_uo() { 4 } else { 6 };
            for (_, slope) in slopes.iter().enumerate().filter(|(n, _)| *n != left_out) {
                let (from, last) = (vecs(slope[1]), vecs(slope[8]));
                let mut e = dying(p, 4);
                for i in 0..3 {
                    e.set_f32(p, EsField::POS_TR_BASE[i], from[0][i]);
                    e.set_f32(p, EsField::APOS_TR_BASE[i], from[1][i] / 100.0);
                }
                let mut q = BodyQueue::new(1);
                q.push(e, None, 1000, Some(&world.collision), p);
                let (_, body) = q.entities().next().unwrap();
                let read = |f: [EsField; 3]| f.map(|f| body.get_f32(p, f));
                let at = read(EsField::POS_TR_BASE);
                let angles = read(EsField::APOS_TR_BASE);
                // Up to a unit of random lift.
                let lies = (0..3).all(|i| {
                    (at[i] - last[0][i]).abs() < 1.0
                        && (angles[i] - last[1][i] / 100.0).abs() < 0.05
                });
                if !lies {
                    let (from, rests) = (slope[0], slope[8]);
                    off.push(format!("{from}: {rests}, ours {at:?} {angles:?}"));
                }
            }
            assert!(off.is_empty(), "{map}{tag}: {off:#?}");
        }
    }

    /// Combat doc 5.2.
    #[test]
    fn a_slots_anim_toggle_flips_on_every_push() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(1);
        q.push(dying(p, 1), None, 0, None, p);
        let first = q.entities().next().unwrap().1.field_i32(p, "eFlags");
        q.push(dying(p, 2), None, 100, None, p);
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
        q.push(dying(p, 4), Some(4), 1000, None, p);
        let mut fresh = dying(p, 4);
        fresh.fields[EntityState::field_index(p, "legsAnim").unwrap()] = 18;
        let number = q.entities().next().unwrap().0;

        q.refresh_newborn(|slot| (slot == 4).then(|| fresh.clone()), None, p);
        let (n, body) = q.entities().next().unwrap();
        assert_eq!(n, number, "the refresh keeps the body's own number");
        assert_eq!(body.number, number);
        assert_eq!(body.field_i32(p, "legsAnim"), 18);
        assert_eq!(body.field_i32(p, "eType"), ET_CORPSE);

        // The source is spent: a later frame does not re-read it.
        fresh.fields[EntityState::field_index(p, "legsAnim").unwrap()] = 999;
        q.refresh_newborn(|_| Some(fresh.clone()), None, p);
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
        q.push(dead, Some(4), 1000, None, p);
        let mut released = dying(p, 4);
        set(&mut released, "pos.trBase[0]", -40.0);
        set(&mut released, "pos.trBase[1]", 0.0);
        set(&mut released, "apos.trBase[1]", 229.0);
        released.fields[EntityState::field_index(p, "legsAnim").unwrap()] = 18;
        q.refresh_newborn(|_| Some(released.clone()), None, p);
        let body = q.entities().next().unwrap().1;
        assert_eq!(body.origin(p)[..2], [32.0, 16.0]);
        assert_eq!(body.field_f32(p, "apos.trBase[1]"), 90.0);
        assert_eq!(body.field_i32(p, "legsAnim"), 18);
    }

    /// The numbers of the retail hit fixtures.
    #[test]
    fn the_queue_is_eight_slots_starting_at_sixty_four() {
        let p = &PROTOCOL_V1;
        assert_eq!((BODY_FIRST, BODY_QUEUE_SIZE), (64, 8));
        let mut q = BodyQueue::new(BODY_QUEUE_SIZE);
        let numbers: Vec<u32> = (0..4)
            .map(|i| q.push(dying(p, i), None, 0, None, p))
            .collect();
        assert_eq!(numbers, vec![64, 65, 66, 67]);
    }

    /// A retail client clips a body against nothing, so one under `TR_GRAVITY` sinks.
    #[test]
    fn a_body_reaches_the_wire_settled() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(1);
        q.push(dying(p, 0), None, 5000, None, p);
        let body = q.entities().next().unwrap().1;
        assert_eq!(body.field_i32(p, "groundEntityNum"), ENTITYNUM_WORLD as i32);
        assert_eq!(body.field_i32(p, "pos.trType"), TR_STATIONARY);
        assert_eq!(body.field_i32(p, "pos.trTime"), 0);
        assert_eq!(body.field_i32(p, "pos.trDuration"), 0);
        for axis in 0..3 {
            assert_eq!(body.field_f32(p, &format!("pos.trDelta[{axis}]")), 0.0);
        }
    }

    /// The test world's floor is a plane at z = 0.
    #[test]
    fn a_body_born_above_the_floor_lands_on_it() {
        let p = &PROTOCOL_V1;
        let world = vcod_common::collision::test_world(&[]);
        let mut q = BodyQueue::new(1);
        let mut fell = dying(p, 0);
        fell.fields[EntityState::field_index(p, "pos.trBase[2]").unwrap()] =
            40.0f32.to_bits() as i32;
        q.push(fell, None, 5000, Some(&world), p);
        let z = q.entities().next().unwrap().1.origin(p)[2];
        assert!(
            (z - SETTLE_LIFT).abs() < 0.5,
            "a body dropped from z=40 rested at {z}"
        );
    }

    #[test]
    fn a_body_on_the_floor_stays_where_it_fell() {
        let p = &PROTOCOL_V1;
        let world = vcod_common::collision::test_world(&[]);
        let mut q = BodyQueue::new(1);
        let mut standing = dying(p, 0);
        standing.fields[EntityState::field_index(p, "pos.trBase[2]").unwrap()] =
            0.125f32.to_bits() as i32;
        q.push(standing, None, 5000, Some(&world), p);
        let z = q.entities().next().unwrap().1.origin(p)[2];
        assert!(
            (-0.1..1.0).contains(&z),
            "a body on the floor rested at {z}"
        );
    }

    /// Combat doc 5.2.
    #[test]
    fn the_fresh_corpse_bit_lasts_two_hundred_and_fifty_ms() {
        let p = &PROTOCOL_V1;
        let mut q = BodyQueue::new(1);
        q.push(dying(p, 0), None, 5000, None, p);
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
