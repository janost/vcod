//! The playing client's own events, played off the prediction and not again off the snapshot that
//! confirms them, as Q3's `CG_CheckChangedPredictableEvents` does.

use vcod_common::net::event_ids::plays_ahead;
use vcod_common::net::events::{EVENT_RING, EventTracker, GameEvent};
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::net::snapshot::{Snapshot, ViewOwner};
use vcod_common::pmove::predict::Predicted;

use super::input::Stance;
use super::walk::Walked;

/// How many sequences back a played event is remembered: Q3's
/// `MAX_PREDICTED_EVENTS`. Divides 256, so `seq % REMEMBERED` survives the wrap.
const REMEMBERED: usize = 16;

/// `seq - from` on the wire's 8-bit ring, signed: negative is behind.
fn ahead(seq: i32, from: i32) -> i32 {
    i32::from((seq - from) as u8 as i8)
}

#[derive(Default)]
pub struct PredictedEvents {
    /// One past the newest sequence played, `None` while not predicting.
    played_to: Option<i32>,
    /// `(seq, event)` played, at `seq % REMEMBERED`.
    played: [Option<(i32, i32)>; REMEMBERED],
}

impl PredictedEvents {
    /// Not predicting: the snapshot drain plays the whole ring.
    pub fn stop(&mut self) {
        *self = PredictedEvents::default();
    }

    /// At the snapshot drain's own mark, so that what it has not played yet plays here, once. A
    /// no-op while tracking.
    pub fn start_after(&mut self, drained: Option<i32>) {
        if self.played_to.is_none() {
            self.played_to = drained.map(|s| s & 0xff);
        }
    }

    fn was_played(&self, seq: i32, event: i32) -> bool {
        self.played[seq as usize % REMEMBERED] == Some((seq, event))
    }

    fn record(&mut self, seq: i32, event: i32) {
        self.played[seq as usize % REMEMBERED] = Some((seq, event));
    }

    /// `(seq, event, parm)` off the predicted ring, oldest first: slots past the mark, and slots
    /// under it whose event is not the one played there.
    pub fn take_predicted(
        &mut self,
        pred_seq: i32,
        events: [i32; 4],
        parms: [i32; 4],
    ) -> Vec<(i32, i32, i32)> {
        let pred_seq = pred_seq & 0xff;
        let Some(mark) = self.played_to else {
            self.played_to = Some(pred_seq);
            return Vec::new();
        };
        // A respawn restarts the ring at 0 (docs/dev/traps.md, "Wire and netcode").
        if ahead(pred_seq, mark) < -EVENT_RING {
            self.stop();
            self.played_to = Some(pred_seq);
            return Vec::new();
        }
        let mut out = Vec::new();
        for s in pred_seq - EVENT_RING..pred_seq {
            let seq = s & 0xff;
            let slot = (s & 3) as usize;
            let event = events[slot];
            let changed = self.played[seq as usize % REMEMBERED]
                .is_some_and(|(at, e)| at == seq && e != event);
            if ahead(seq, mark) >= 0 || changed {
                self.record(seq, event);
                out.push((seq, event, parms[slot]));
            }
        }
        if ahead(pred_seq, mark) > 0 {
            self.played_to = Some(pred_seq);
        }
        out
    }

    /// False for the copy of an event played at `seq`, and for one [`REMEMBERED`] or more behind
    /// the prediction (`CG_CheckChangedPredictableEvents`, cgame 0x30028c8e): recording that one
    /// would overwrite a newer sequence's slot, which would play again.
    pub fn filter_snapshot(&mut self, seq: i32, event: i32) -> bool {
        let seq = seq & 0xff;
        let behind = self.played_to.map(|mark| ahead(seq, mark));
        if behind.is_some_and(|b| b <= -(REMEMBERED as i32)) {
            return false;
        }
        let below = behind.is_some_and(|b| b < 0);
        if below && self.was_played(seq, event) {
            return false;
        }
        self.record(seq, event);
        if self.played_to.is_some() && !below {
            self.played_to = Some((seq + 1) & 0xff);
        }
        true
    }
}

/// What one pass over the snapshots' events has played.
#[derive(Default)]
struct Pass {
    tracker: EventTracker,
    owner: Option<ViewOwner>,
}

impl Pass {
    /// The playerstate's ring. A view that starts over plays nothing of the one it comes with
    /// (cod11-spectator-follow.md 11.1).
    fn drain_ps(&mut self, snap: &Snapshot, p: &Cod1Wire) -> Vec<(i32, GameEvent)> {
        let owner = ViewOwner::of(p, snap);
        let was = self.owner.replace(owner);
        let out = self.tracker.drain_ps(snap, p);
        match was {
            Some(was) if owner.starts_over(was) => Vec::new(),
            _ => out,
        }
    }
}

/// The cgame's two passes over a snapshot's events: `CG_SetNextSnap`'s on arrival
/// (0x3002fc80), `CG_TransitionSnapshot`'s once `cg.time` reaches it (0x3002faa0).
#[derive(Default)]
pub struct SnapshotEvents {
    next: Pass,
    current: Pass,
}

impl SnapshotEvents {
    /// `own` is our clientNum, `None` in a demo. The prediction reads our ring, once a frame and
    /// off the newest snapshot alone (`CG_PredictPlayerState`, 0x30029a3f), as it arrives.
    fn drain(
        &mut self,
        walked: &Walked,
        p: &Cod1Wire,
        own: Option<i32>,
    ) -> Vec<(Option<i32>, GameEvent)> {
        let mut out = Vec::new();
        let mut reached = walked.current.iter().copied().peekable();
        for (i, snap) in walked.arrived.iter().enumerate() {
            while let Some(s) = reached.next_if(|s| s.message_num < snap.message_num) {
                self.reach(s, p, own, &mut out);
            }
            let ents = self.next.tracker.drain_entities(snap, p).into_iter();
            out.extend(ents.filter(|e| plays_ahead(e.event)).map(|e| (None, e)));
            if i + 1 == walked.arrived.len() {
                let ring = self.next.drain_ps(snap, p).into_iter();
                out.extend(
                    ring.filter(|(_, e)| own == Some(e.client_num))
                        .map(|(seq, e)| (Some(seq), e)),
                );
            }
        }
        for s in reached {
            self.reach(s, p, own, &mut out);
        }
        out
    }

    fn reach(
        &mut self,
        snap: &Snapshot,
        p: &Cod1Wire,
        own: Option<i32>,
        out: &mut Vec<(Option<i32>, GameEvent)>,
    ) {
        let ents = self.current.tracker.drain_entities(snap, p).into_iter();
        out.extend(ents.filter(|e| !plays_ahead(e.event)).map(|e| (None, e)));
        let ring = self.current.drain_ps(snap, p).into_iter();
        out.extend(
            ring.filter(|(_, e)| own != Some(e.client_num))
                .map(|(seq, e)| (Some(seq), e)),
        );
    }
}

/// The new slots of our predicted ring, then the snapshots' events less the copies the
/// prediction played. `own` is [`SnapshotEvents::drain`]'s. The frame we reach a state the client
/// does not predict still skips the copies, then tracking stops.
pub fn frame_events(
    tracked: &mut PredictedEvents,
    snaps: &mut SnapshotEvents,
    walked: &Walked,
    p: &Cod1Wire,
    own: Option<i32>,
    predicting: bool,
    predicted: Option<&Predicted>,
    ps_client: i32,
) -> Vec<GameEvent> {
    let mut evs = Vec::new();
    let ours = own == Some(ps_client);
    if !ours {
        tracked.stop();
    } else if let Some(pred) = predicted.filter(|_| predicting) {
        tracked.start_after(snaps.next.tracker.ps_sequence());
        evs.extend(
            tracked
                .take_predicted(pred.ring.seq, pred.ring.events, pred.ring.parms)
                .into_iter()
                .map(|(_, event, parm)| game_event(pred, ps_client, event, parm)),
        );
    }
    for (seq, mut ev) in snaps.drain(walked, p, own) {
        // The view left him since: what was the view's plays on his body.
        if seq.is_some() && ev.client_num != ps_client {
            ev.entity_num = ev.client_num as u32;
        }
        let own_slot = seq.filter(|_| ours && ev.client_num == ps_client);
        if own_slot.is_some_and(|s| !tracked.filter_snapshot(s, ev.event)) {
            continue;
        }
        evs.push(ev);
    }
    if !predicting {
        tracked.stop();
    }
    evs
}

/// `CG_FireWeapon` kicks only for the view's own body (`0x30038bc8`), off the playerstate events
/// that run before `CG_KickAngles` steps the kick (0x30033d58).
pub fn view_kicks(evs: &[GameEvent], ps_client: i32) -> usize {
    evs.iter()
        .filter(|ev| ev.entity_num == u32::MAX || ev.entity_num == ps_client as u32)
        .map(|ev| super::recoil::fire_calls(ev.event))
        .sum()
}

fn on_view_body(ev: &GameEvent, view_body: Option<u32>) -> bool {
    view_body.is_some_and(|b| ev.entity_num == u32::MAX || ev.entity_num == b)
}

/// `CG_ItemPickup` (cgame 0x3001da80, called at 0x3001e0ff) acts on a weapon row only, items
/// 1..=`max_weapons` (docs/research/cod11-gsc-object-model.md, section 15). `PlayInput::picked_up`
/// decides whether it becomes the selection.
pub fn picked_up_weapon(ev: &GameEvent, view_body: Option<u32>, p: &Cod1Wire) -> Option<u8> {
    use vcod_common::net::event_ids::{EV_AMMO_PICKUP, EV_ITEM_PICKUP, EV_ITEM_PICKUP_QUIET};
    let pickup = matches!(
        ev.event,
        EV_ITEM_PICKUP | EV_ITEM_PICKUP_QUIET | EV_AMMO_PICKUP
    );
    let weapon = (1..=p.max_weapons as i32).contains(&ev.parm);
    (pickup && on_view_body(ev, view_body) && weapon).then_some(ev.parm as u8)
}

/// `EV_NOAMMO` (149) and `EV_DROPWEAPON` (196) run the out-of-ammo switch 0x300381b0 (arms
/// 0x3001e1d4 and 0x3001e1f9, gate 0x3001e21b, jump 0x3001e241).
pub fn runs_out_of_ammo(ev: &GameEvent, view_body: Option<u32>) -> bool {
    use vcod_common::net::event_ids::{EV_DROPWEAPON, EV_NOAMMO};
    matches!(ev.event, EV_NOAMMO | EV_DROPWEAPON) && on_view_body(ev, view_body)
}

/// The `cl_stance` an `EV_STANCE_FORCE_*` of its own client writes (cgame 0x3001df6d) while
/// `cl_stanceTemp` is 0 (`stance_temp` false).
pub fn forced_stance(ev: &GameEvent, own_client: i32, stance_temp: bool) -> Option<Stance> {
    use vcod_common::net::event_ids::{
        EV_STANCE_FORCE_CROUCH, EV_STANCE_FORCE_PRONE, EV_STANCE_FORCE_STAND,
    };
    if ev.client_num != own_client || stance_temp {
        return None;
    }
    match ev.event {
        EV_STANCE_FORCE_STAND => Some(Stance::Stand),
        EV_STANCE_FORCE_CROUCH => Some(Stance::Crouch),
        EV_STANCE_FORCE_PRONE => Some(Stance::Prone),
        _ => None,
    }
}

/// A predicted ring event as `EventTracker::drain` gives the playerstate ring's, with the mount and
/// seat bits of its `eFlags`, which UO's fire loop reads (`audio::cues::fire_loop`).
pub fn game_event(pred: &Predicted, client_num: i32, event: i32, parm: i32) -> GameEvent {
    use vcod_common::net::flags::{
        EF_IN_VEHICLE_V22, EF_MOUNTED_DUCK, EF_MOUNTED_PRONE, EF_MOUNTED_STAND, ET_PLAYER,
    };
    use vcod_common::pmove::Stance as Pose;
    let mounted = match pred.ps.mounted {
        Some(Pose::Stand) => EF_MOUNTED_STAND,
        Some(Pose::Crouch) => EF_MOUNTED_DUCK,
        Some(Pose::Prone) => EF_MOUNTED_PRONE,
        None => 0,
    };
    let seated = if pred.ps.seat.is_some() {
        EF_IN_VEHICLE_V22
    } else {
        0
    };
    GameEvent {
        event,
        parm,
        client_num,
        weapon: i32::from(pred.ps.weapon),
        pos: pred.ps.origin.to_array(),
        e_type: ET_PLAYER,
        eflags: mounted | seated,
        ..GameEvent::default()
    }
}

#[cfg(test)]
mod tests {
    use super::super::walk::SnapshotWalk;
    use super::*;
    use crate::fx::registry::{EV_FIRE_WEAPON as FIRE, EV_PAIN as PAIN, EV_RELOAD as RELOAD};
    use vcod_common::net::snapshot::SnapshotRing;

    const PICKUP: i32 = 20;

    fn event(event: i32, parm: i32, entity_num: u32) -> GameEvent {
        GameEvent {
            event,
            parm,
            entity_num,
            client_num: 3,
            ..GameEvent::default()
        }
    }

    #[test]
    fn an_own_weapon_pickup_names_the_weapon() {
        use vcod_common::net::event_ids::{EV_AMMO_PICKUP, EV_ITEM_PICKUP};
        use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V22};
        let (v1, uo) = (&PROTOCOL_V1, &PROTOCOL_V22);
        let me = Some(3);
        assert_eq!(
            picked_up_weapon(&event(EV_ITEM_PICKUP, 6, 3), me, v1),
            Some(6)
        );
        assert_eq!(
            picked_up_weapon(&event(EV_AMMO_PICKUP, 6, u32::MAX), me, v1),
            Some(6)
        );
        // Health, another player, no body, not a pickup.
        assert_eq!(
            picked_up_weapon(&event(EV_ITEM_PICKUP, 68, 3), me, v1),
            None
        );
        assert_eq!(picked_up_weapon(&event(EV_ITEM_PICKUP, 6, 5), me, v1), None);
        assert_eq!(
            picked_up_weapon(&event(EV_ITEM_PICKUP, 6, 3), None, v1),
            None
        );
        assert_eq!(picked_up_weapon(&event(FIRE, 6, 3), me, v1), None);
        // UO's 68 is a weapon row, its small health 131.
        assert_eq!(
            picked_up_weapon(&event(EV_ITEM_PICKUP, 68, 3), me, uo),
            Some(68)
        );
        assert_eq!(
            picked_up_weapon(&event(EV_ITEM_PICKUP, 131, 3), me, uo),
            None
        );
    }

    #[test]
    fn an_own_dry_trigger_or_drop_runs_the_out_of_ammo_switch() {
        use vcod_common::net::event_ids::{EV_DROPWEAPON, EV_NOAMMO};
        let me = Some(3);
        assert!(runs_out_of_ammo(&event(EV_NOAMMO, 0, u32::MAX), me));
        assert!(runs_out_of_ammo(&event(EV_DROPWEAPON, 0, 3), me));
        assert!(!runs_out_of_ammo(&event(EV_NOAMMO, 0, 5), me));
        assert!(!runs_out_of_ammo(&event(EV_NOAMMO, 0, 3), None));
        assert!(!runs_out_of_ammo(&event(RELOAD, 0, 3), me));
    }

    /// 0x3001df6d.
    #[test]
    fn a_forced_stance_event_sets_our_stance() {
        use vcod_common::net::event_ids::{
            EV_STANCE_FORCE_CROUCH, EV_STANCE_FORCE_PRONE, EV_STANCE_FORCE_STAND,
        };
        let ev = |event: i32, client_num: i32| GameEvent {
            event,
            client_num,
            ..GameEvent::default()
        };
        assert_eq!(
            forced_stance(&ev(EV_STANCE_FORCE_STAND, 2), 2, false),
            Some(Stance::Stand)
        );
        assert_eq!(
            forced_stance(&ev(EV_STANCE_FORCE_CROUCH, 2), 2, false),
            Some(Stance::Crouch)
        );
        assert_eq!(
            forced_stance(&ev(EV_STANCE_FORCE_PRONE, 2), 2, false),
            Some(Stance::Prone)
        );
        assert_eq!(
            forced_stance(&ev(EV_STANCE_FORCE_CROUCH, 5), 2, false),
            None
        );
        assert_eq!(forced_stance(&ev(FIRE, 2), 2, false), None);
        // `cl_stanceTemp` non-zero leaves `cl_stance` alone (0x3001dee5).
        assert_eq!(forced_stance(&ev(EV_STANCE_FORCE_CROUCH, 2), 2, true), None);
    }

    /// `net/snapshots-follow-stance{,-uo}.bin`: the followed body's 141s (UO 143) come in the
    /// follower's own ring (cod11-mantle.md, "The forced-stance events").
    #[test]
    fn a_follower_keeps_its_stance_through_the_followed_bodys_events() {
        use vcod_common::net::event_ids::{
            EV_STANCE_FORCE_CROUCH, EV_STANCE_FORCE_PRONE, EV_STANCE_FORCE_STAND,
        };
        use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V22};
        use vcod_common::testing::{fixture_frames, fixture_gamestate};
        for (p, tag) in [
            (PROTOCOL_V1, "follow-stance"),
            (PROTOCOL_V22, "follow-stance-uo"),
        ] {
            let (gs, snaps) = (
                format!("net/gamestate-{tag}.bin"),
                format!("net/snapshots-{tag}.bin"),
            );
            let own = fixture_gamestate(&p, &gs).client_num;
            assert_eq!(own, 1, "{tag}");
            let mut tracker = EventTracker::new();
            let mut stance = Vec::new();
            for frame in fixture_frames(&p, &gs, &snaps) {
                for ev in tracker.drain(&frame.snapshot, &p) {
                    if matches!(
                        ev.event,
                        EV_STANCE_FORCE_STAND | EV_STANCE_FORCE_CROUCH | EV_STANCE_FORCE_PRONE
                    ) {
                        assert_eq!((ev.entity_num, ev.client_num), (u32::MAX, 0), "{tag}");
                        assert_eq!(forced_stance(&ev, own, false), None, "{tag}");
                        stance.push(ev.event);
                    }
                }
            }
            assert!(
                stance.contains(&EV_STANCE_FORCE_CROUCH),
                "{tag}: {stance:?}"
            );
            if tag == "follow-stance" {
                assert!(stance.contains(&EV_STANCE_FORCE_STAND), "{tag}: {stance:?}");
            }
        }
    }

    /// A shot strikes as its snapshot arrives and a script's effect plays when `cg.time` gets
    /// there (0x3002fc80, 0x3002faa0); a ring we predict arrives, a followed one is waited for.
    #[test]
    fn events_wait_for_the_drawn_snapshot_but_for_shots_and_our_own_ring() {
        use vcod_common::net::event_ids::{EV_BULLET_HIT_LARGE, EV_PLAY_FX};
        use vcod_common::net::msg::{EntityState, EsField, PlayerState, PsField};
        use vcod_common::net::protocol::PROTOCOL_V1;
        let p = &PROTOCOL_V1;
        let snap = |num: u32, ps: i32| {
            let mut ps_now = PlayerState::null(p);
            ps_now.set(p, PsField::ClientNum, ps);
            ps_now.set(p, PsField::EventSequence, num as i32);
            ps_now.set(p, PsField::EVENTS[0], RELOAD);
            let entities = [EV_PLAY_FX, EV_BULLET_HIT_LARGE].map(|ev| {
                let mut e = EntityState::null(p);
                e.number = 100 + ev as u32;
                e.set(p, EsField::EType, p.et_events + ev);
                (e.number, e)
            });
            Snapshot {
                server_time: vcod_common::net::Msec::from_raw(num as i32 * 50),
                message_num: num,
                delta_num: -1,
                snap_flags: 0,
                ps: ps_now,
                entities: entities.into_iter().filter(|_| num == 1).collect(),
                clients: Default::default(),
            }
        };
        // A frame that reads `arrives` and draws from message `at` on.
        #[derive(Default)]
        struct Frames(SnapshotRing, SnapshotWalk, SnapshotEvents);
        impl Frames {
            fn frame(&mut self, arrives: Vec<Snapshot>, at: u32, own: Option<i32>) -> Vec<i32> {
                let Frames(ring, walk, snaps) = self;
                arrives.into_iter().for_each(|s| ring.insert(s));
                let at = ring.get(at).unwrap();
                let walked = walk.frame(ring, Some((at, ring.newest().unwrap())));
                let evs = snaps.drain(&walked, &PROTOCOL_V1, own);
                evs.iter().map(|(_, ev)| ev.event).collect()
            }
        }
        let events = |own: i32, ps: i32| {
            let (mut f, own) = (Frames::default(), Some(own));
            assert!(f.frame(vec![snap(0, ps)], 0, own).is_empty());
            let arrived = f.frame(vec![snap(1, ps)], 0, own);
            let reached = f.frame(vec![], 1, own);
            assert!(f.frame(vec![], 0, own).is_empty(), "the clock stepped back");
            (arrived, reached)
        };
        assert_eq!(
            events(3, 3),
            (vec![EV_BULLET_HIT_LARGE, RELOAD], vec![EV_PLAY_FX]),
            "our own ring"
        );
        assert_eq!(
            events(3, 5),
            (vec![EV_BULLET_HIT_LARGE], vec![EV_PLAY_FX, RELOAD]),
            "a followed player's"
        );

        for own in [None, Some(3)] {
            let mut f = Frames::default();
            for (num, seq, ps, spawns, plays, case) in [
                (2, 40, 5, 0, 0, "the first view"),
                (3, 41, 5, 0, 1, "his shot"),
                (4, 44, 3, 0, 0, "another player"),
                (5, 45, 3, 0, 1, "the next shot"),
                (6, 48, 3, 1, 0, "a respawn"),
                (7, 49, 3, 1, 1, "a shot of the new life"),
            ] {
                let mut s = snap(num, ps);
                s.ps.set(p, PsField::EventSequence, seq);
                for f in PsField::EVENTS {
                    s.ps.set(p, f, RELOAD);
                }
                s.ps.arrays.stats[5] = spawns;
                let played = f.frame(vec![s], num, own).len();
                assert_eq!(played, plays, "{case}, own {own:?}");
            }
        }

        // Frames longer than a snapshot (0x300302c0). Message 1 alone has the effect and the hit.
        let at = |num: u32, mut s: Snapshot, seq: i32| {
            s.message_num = num;
            s.ps.set(p, PsField::EventSequence, seq);
            s
        };
        let both = [EV_BULLET_HIT_LARGE, EV_PLAY_FX];
        let mut f = Frames::default();
        assert_eq!(f.frame(vec![at(1, snap(1, 5), 0)], 1, None), both);
        assert_eq!(
            f.frame(vec![at(2, snap(0, 5), 0), at(3, snap(1, 5), 0)], 3, None),
            both,
            "gone and back at its number in one frame"
        );
        assert_eq!(
            f.frame(
                vec![
                    at(4, snap(0, 5), 0),
                    at(5, snap(1, 5), 0),
                    at(6, snap(0, 5), 0)
                ],
                6,
                None
            ),
            both,
            "come and gone in one frame"
        );
        let stall = |f: &mut Frames, own| {
            let ring = (7..27).map(|n| at(n, snap(0, 5), n as i32 - 6)).collect();
            f.frame(ring, 26, own).len()
        };
        assert_eq!(
            stall(&mut f, None),
            20,
            "a followed player's ring, each snapshot's"
        );
        let mut f = Frames::default();
        f.frame(vec![at(6, snap(0, 5), 0)], 6, Some(5));
        assert_eq!(
            stall(&mut f, Some(5)),
            4,
            "ours, the newest snapshot's four"
        );
    }

    const FOOTSTEP: i32 = 1;

    fn tracking(at: i32) -> PredictedEvents {
        let mut e = PredictedEvents::default();
        e.start_after(Some(at));
        e
    }

    #[test]
    fn plays_each_sequence_once() {
        let mut e = tracking(0);
        let ring = [FIRE, RELOAD, 0, 0];
        assert_eq!(
            e.take_predicted(1, ring, [0; 4]),
            [(0, FIRE, 0)],
            "the slot below the sequence"
        );
        assert!(e.take_predicted(1, ring, [0; 4]).is_empty(), "replayed");
        assert_eq!(e.take_predicted(2, ring, [0, 7, 0, 0]), [(1, RELOAD, 7)]);

        // More than a ring behind: the newest four, across the wrap.
        let mut e = tracking(250);
        let got = e.take_predicted(1, [10, 11, 12, 13], [0; 4]);
        assert_eq!(got, [(253, 11, 0), (254, 12, 0), (255, 13, 0), (0, 10, 0)]);
    }

    #[test]
    fn first_sight_plays_nothing() {
        let mut e = PredictedEvents::default();
        assert!(e.take_predicted(3, [FIRE; 4], [0; 4]).is_empty());
        assert_eq!(e.take_predicted(4, [FIRE; 4], [0; 4]), [(3, FIRE, 0)]);
    }

    #[test]
    fn snapshot_copy_is_skipped() {
        let mut e = tracking(0);
        let ring = [FIRE, RELOAD, FIRE, 0];
        e.take_predicted(3, ring, [0; 4]);
        assert!((0..3).all(|s| !e.filter_snapshot(s, ring[s as usize])));
        // The drain's ring walk hands negative sequences across the wrap.
        let mut e = tracking(254);
        e.take_predicted(1, [FIRE; 4], [0; 4]);
        assert!([-2, -1, 0].into_iter().all(|s| !e.filter_snapshot(s, FIRE)));
    }

    #[test]
    fn a_hitch_skips_what_was_played_and_plays_the_rest() {
        let mut e = tracking(10);
        let ring = [FIRE, RELOAD, FIRE, RELOAD];
        let played: Vec<_> = e.take_predicted(16, ring, [0; 4]);
        assert_eq!(
            played.iter().map(|p| p.0).collect::<Vec<_>>(),
            [12, 13, 14, 15]
        );
        assert!(e.filter_snapshot(11, ring[3]), "never played");
        for s in 12..=14 {
            assert!(!e.filter_snapshot(s, ring[(s & 3) as usize]), "{s}");
        }
        assert!(e.take_predicted(16, ring, [0; 4]).is_empty());
    }

    /// 68 and 84 share a slot: recording 68 would make 84's shot play again. A UO winded sprint
    /// puts five fatigue events in one snapshot.
    #[test]
    fn a_snapshot_a_window_behind_is_skipped_and_not_recorded() {
        let mut e = tracking(64);
        for seq in 65..=85 {
            let ring: [i32; 4] = std::array::from_fn(|i| if i == 0 { FIRE } else { PAIN });
            e.take_predicted(seq, ring, [0; 4]);
        }
        assert!(!e.filter_snapshot(68, FIRE), "17 behind the prediction");
        assert!(!e.filter_snapshot(84, FIRE), "played by the prediction");
    }

    /// docs/dev/traps.md, "Wire and netcode".
    #[test]
    fn sequence_going_back_resets() {
        let mut e = tracking(0);
        e.take_predicted(40, [FIRE; 4], [0; 4]);
        assert!(e.take_predicted(1, [FIRE; 4], [0; 4]).is_empty());
        assert!(e.filter_snapshot(0, FIRE), "the drain plays the new life's");
        assert_eq!(e.take_predicted(2, [FIRE; 4], [0; 4]), [(1, FIRE, 0)]);

        // A misprediction a few behind is not a reset.
        let mut e = tracking(0);
        e.take_predicted(10, [FIRE; 4], [0; 4]);
        assert!(e.take_predicted(9, [FIRE; 4], [0; 4]).is_empty());
        assert!(e.take_predicted(10, [FIRE; 4], [0; 4]).is_empty());
    }

    #[test]
    fn server_only_events_still_play() {
        let mut e = tracking(0);
        e.take_predicted(3, [FIRE, FIRE, FIRE, 0], [0; 4]);
        assert!(e.filter_snapshot(3, PAIN), "above the mark");
        assert!(
            e.take_predicted(4, [FIRE, FIRE, FIRE, PAIN], [0; 4])
                .is_empty()
        );
        assert_eq!(
            e.take_predicted(5, [FIRE, FIRE, FIRE, PAIN], [0; 4]),
            [(4, FIRE, 0)]
        );
    }

    #[test]
    fn a_server_event_under_a_predicted_one_plays() {
        let mut e = tracking(0);
        e.take_predicted(2, [FIRE, FIRE, 0, 0], [0; 4]);
        assert!(e.filter_snapshot(1, PICKUP));
        assert!(e.take_predicted(2, [FIRE, PICKUP, 0, 0], [0; 4]).is_empty());

        // The replay on the new snapshot sees it first.
        let mut e = tracking(0);
        e.take_predicted(2, [FIRE, FIRE, 0, 0], [0; 4]);
        assert_eq!(
            e.take_predicted(2, [FIRE, PICKUP, 0, 0], [0; 4]),
            [(1, PICKUP, 0)]
        );
        assert!(!e.filter_snapshot(1, PICKUP));
    }

    /// UO numbers the ring its own way (its `EV_FIRE_WEAPON` 163 is 1.1's `EV_EJECT_BRASS`): read
    /// raw, the slot looks changed.
    #[test]
    fn a_uo_snapshot_confirming_a_shot_plays_nothing_more() {
        use vcod_common::net::event_ids::event_v1_to_v22;
        use vcod_common::net::msg::PlayerState;
        use vcod_common::net::protocol::PROTOCOL_V22;
        use vcod_common::pmove::predict::from_wire;
        let p = &PROTOCOL_V22;
        let mut e = tracking(0);
        assert_eq!(e.take_predicted(1, [FIRE, 0, 0, 0], [0; 4]), [(0, FIRE, 0)]);
        let mut w = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            w.fields[PlayerState::field_index(p, name).unwrap()] = v;
        };
        set("events[0]", event_v1_to_v22(FIRE));
        set("eventSequence", 1);
        let ring = from_wire(p, &w, None).ring;
        assert!(
            e.take_predicted(ring.seq, ring.events, ring.parms)
                .is_empty()
        );
        // The drain maps the snapshot's copy to 1.1's numbering.
        assert!(!e.filter_snapshot(0, FIRE));
    }

    /// Automatic fire and footsteps at a few hundred ms of round trip.
    #[test]
    fn twelve_ahead_every_copy_is_skipped_once() {
        let mut e = tracking(0);
        let event_at = |s: i32| if s % 3 == 0 { FOOTSTEP } else { FIRE };
        let mut ring = [0; 4];
        for s in 0..12 {
            ring[(s & 3) as usize] = event_at(s);
            assert_eq!(e.take_predicted(s + 1, ring, [0; 4]), [(s, event_at(s), 0)]);
        }
        for s in 0..12 {
            assert!(!e.filter_snapshot(s, event_at(s)), "copy of {s} replayed");
        }
    }

    #[test]
    fn not_predicting_filters_nothing() {
        let mut e = tracking(0);
        e.take_predicted(3, [FIRE; 4], [0; 4]);
        e.stop();
        assert!((0..3).all(|s| e.filter_snapshot(s, FIRE)));
        // Back to predicting: from the drain's mark, not the stale one.
        e.stop();
        e.start_after(Some(5));
        assert_eq!(
            e.take_predicted(7, [0, FIRE, RELOAD, 0], [0; 4]),
            [(5, FIRE, 0), (6, RELOAD, 0)]
        );
        e.start_after(Some(0));
        assert!(!e.filter_snapshot(6, RELOAD), "a no-op while tracking");
    }
}
