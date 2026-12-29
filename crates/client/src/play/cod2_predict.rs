//! CoD2 client-side prediction: `CG_PredictPlayerState` (Mac 0x1ddafa) replays the sent cmds on the
//! newest snapshot (cod2-movement.md 18).
//!
//! The arithmetic is the Linux server's stored floats (`Arith::Stored`), not the Windows client's
//! (cod2-movement.md 2): the result has to match what the server computes.
//!
//! `oldVelocity` is not on the wire: the value the last replay reached at the snapshot's
//! `commandTime` is carried over. Item pickups are not predicted.

use crate::play::cmds::KEPT_CMDS;
use crate::play::predict::{Correction, OldVelocity, angle_to_short};
use std::collections::VecDeque;

use glam::Vec3;
use vcod_cod2::es;
use vcod_cod2::net::events::{ET_ITEM, ET_PLAYER};
use vcod_cod2::net::flags::EF_TELEPORT_BIT;
use vcod_cod2::net::protocol::CS_LAYOUT_118;
use vcod_cod2::net::view::{Frame, SnapshotView};
use vcod_cod2::net::{PlayerState2, UserCmd2};
use vcod_cod2::pmove::weapon::{self, WeaponState, Weapons};
use vcod_cod2::pmove::{self, Bob, PlayerState, Rules, ev, pm_type};
use vcod_common::collision::CollisionWorld;
use vcod_common::movetrace::{Body, CONTENTS_BODY, MoveWorld};
use vcod_common::pmove::movers::place_models;

/// `CG_PredictPlayerState` interpolates instead (`snap->ps.pm_flags` byte 2 & 0x40): a spectator
/// following someone.
pub(crate) const PMF_FOLLOW: u32 = 0x40_0000;
/// The replay plays these and the snapshot's copy is skipped. Left to the snapshot: `EV_RESET_ADS`
/// (149, which draws and plays nothing) and the grenade suicide (197, the server's kill).
pub fn predicted_event(event: i32) -> bool {
    use vcod_cod2::pmove::weapon::ev as wev;
    (ev::FOOTSTEP_RUN..=ev::STEP_VIEW).contains(&event)
        || matches!(event, wev::NOAMMO | wev::EMPTY_OFFHAND)
        || (wev::RELOAD..=wev::FIRE_WEAPON).contains(&event)
        || (wev::FIRE_WEAPON_LASTSHOT..=wev::BINOCULAR_DROP).contains(&event)
}

/// What a frame's prediction gives the view.
#[derive(Clone, Debug)]
pub struct Predicted2 {
    /// The replayed state at the newest sent cmd.
    pub ps: PlayerState,
    pub ws: WeaponState,
    /// The state stepped on to the frame's own time (the cmd being built) when there is one, else
    /// `ps`.
    pub drawn: PlayerState,
    pub drawn_ws: WeaponState,
    /// `drawn.origin` less what is left of the correction.
    pub origin: Vec3,
    /// The move's events not fired before: (event, parm).
    pub events: Vec<(i32, i32)>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PredictStats {
    pub frames: u64,
    /// Replays whose cmd history no longer reached the snapshot's
    /// `commandTime`.
    pub misses: u64,
    /// Snapshots whose replay moved last frame's prediction: at all, and past
    /// [`crate::play::predict::MISS_EPSILON`].
    pub corrected: u64,
    pub missed: u64,
    /// The longest correction since [`Cod2Predictor::take_max`].
    pub max_correction: f32,
    pub cmds_run: u64,
}

#[derive(Default)]
pub struct Cod2Predictor {
    /// The server's ([`Self::read_mirror`]).
    pub rules: Rules,
    pub stats: PredictStats,
    /// Last frame's newest `commandTime`, the origin there, uncorrected and carried by the mover
    /// under it, and the frame's `cg.time`.
    last: Option<(i32, Vec3, i32)>,
    /// The snapshot last predicted from: its `commandTime` and teleport bit.
    from: Option<(i32, bool)>,
    correction: Correction,
    /// The last frame's local ms (`cg.oldTime`): a miss eases from there, so the frame that finds
    /// it already draws part of it.
    last_ms: Option<f64>,
    /// `oldVelocity` after each replayed cmd, oldest first.
    old_velocity: OldVelocity,
    /// The move events fired, by the cmd time that raised them.
    fired: VecDeque<(i32, i32, i32)>,
}

impl Cod2Predictor {
    /// The movement dvars off the server's mirror (`cs` its configstrings), the defaults for the
    /// rest (cod2-movement.md 13).
    pub fn read_mirror<'a>(&mut self, cs: impl Fn(usize) -> &'a [u8]) {
        let mut rules = Rules {
            mantle_anims: self.rules.mantle_anims,
            ..Rules::default()
        };
        super::mirror::each_float(&CS_LAYOUT_118, cs, |name, v| {
            rules.set(name, v);
        });
        self.rules = rules;
    }

    /// `cmds` is oldest first, `pending` the cmd being built (drawn, never kept). Without the
    /// weapon table `defs` only the move runs, at `move_scale` (0 for none). `frame` is the one drawn,
    /// whose movers carry the body, with `snap`'s server time. `None` for a state the cgame
    /// interpolates (followed, intermission) or without a cmd.
    pub fn predict(
        &mut self,
        snap: &PlayerState2,
        cmds: &VecDeque<UserCmd2>,
        pending: Option<&UserCmd2>,
        world: &CollisionWorld,
        bodies: &[Body],
        frame: Option<(&Frame, i32)>,
        defs: Option<&dyn Weapons>,
        move_scale: f32,
        now_ms: f64,
    ) -> Option<Predicted2> {
        let old_ms = self.last_ms.replace(now_ms);
        let mut ps = PlayerState::from_wire(snap);
        let mut ws = WeaponState::from_wire(snap);
        let pm_flags = ps.pm_flags;
        if pm_flags & PMF_FOLLOW != 0 || ps.pm_type == pm_type::INTERMISSION {
            self.reset();
            return None;
        }
        self.stats.frames += 1;
        let teleport = ps.e_flags & EF_TELEPORT_BIT as u32 != 0;
        if self.from.is_some_and(|(_, t)| t != teleport) {
            self.reset();
        }
        let ct = ps.command_time;
        self.from = Some((ct, teleport));
        let Some(oldest) = cmds.front() else {
            self.stats.misses += 1;
            return None;
        };
        if oldest.server_time > ct && cmds.back().is_some_and(|c| c.server_time > ct) {
            // The oldest cmd runs the whole way (Mac 0x1ddf2c..0x1ddf75). Only
            // a full ring ever dropped a cmd past the snapshot.
            if cmds.len() >= KEPT_CMDS {
                self.stats.misses += 1;
            }
        }
        if let Some(v) = self.old_velocity.at(ct) {
            ps.old_velocity = v;
        }
        let mut old = cmds
            .iter()
            .rev()
            .find(|c| c.server_time == ct)
            .copied()
            .unwrap_or_else(|| UserCmd2 {
                server_time: ct,
                ..vcod_cod2::net::usercmd::default_usercmd(snap)
            });
        // `CG_AdjustPositionForMover` from the snapshot's time to `to`.
        let ride = |ps: &PlayerState, to: i32| {
            frame.map_or((Vec3::ZERO, Vec3::ZERO), |(f, at)| {
                f.ride(ps.ground_entity_num, at, to)
            })
        };
        // Last frame's prediction against this one's at the same cmd
        // (`CG_PredictPlayerState`'s `commandTime == oldPlayerState`'s).
        let last = self.last;
        let compared = |ps: &PlayerState| {
            let (_, _, old_time) = last.filter(|&(t, ..)| t == ps.command_time)?;
            Some(ps.origin + ride(ps, old_time).0)
        };
        let mut at_last = compared(&ps);
        let mut events = Vec::new();
        self.old_velocity.keep_from(ct);
        self.fired.retain(|(t, _, _)| *t > ct);
        // `CG_ClipMoveToEntities` passes over `ps.clientNum`.
        let pass = ps.client_num;
        let world_of = || MoveWorld::new(world, bodies, pass);
        let rules = self.rules;
        let step =
            |ps: &mut PlayerState, ws: &mut WeaponState, cmd: &UserCmd2, old: &mut UserCmd2| {
                if let Some((_, _, old_time)) = last.filter(|&(t, ..)| t == ps.command_time) {
                    let turned = angle_to_short(ride(ps, old_time).1.y);
                    ps.delta_angles[1] = ps.delta_angles[1].wrapping_add(turned);
                }
                match defs {
                    Some(d) => weapon::armed_step(ps, ws, cmd, old, world_of(), rules, d),
                    None => {
                        pmove::player_step(ps, cmd, old, world_of(), rules, move_scale);
                    }
                }
            };
        for cmd in cmds.iter().filter(|c| c.server_time > ct) {
            let seq = ps.event_sequence;
            step(&mut ps, &mut ws, cmd, &mut old);
            self.stats.cmds_run += 1;
            let t = cmd.server_time;
            for i in seq.max(ps.event_sequence - 4)..ps.event_sequence {
                let k = (i & 3) as usize;
                let (e, p) = (ps.events[k], ps.event_parms[k]);
                if predicted_event(e) && !self.fired.contains(&(t, e, p)) {
                    self.fired.push_back((t, e, p));
                    events.push((e, p));
                }
            }
            self.old_velocity.store(t, ps.old_velocity);
            at_last = compared(&ps).or(at_last);
        }
        if let (Some((_, before, _)), Some(after)) = (last, at_last) {
            let delta = after - before;
            let len = delta.length();
            self.stats.max_correction = self.stats.max_correction.max(len);
            if delta != Vec3::ZERO {
                self.stats.corrected += 1;
            }
            // `cg.predictedErrorTime = cg.oldTime` (Mac 0x1ddafa).
            if self.correction.note(delta, now_ms, old_ms) {
                self.stats.missed += 1;
            }
        }
        let time = frame.map_or(0, |(f, _)| f.time_ms);
        self.last = Some((ps.command_time, ps.origin + ride(&ps, time).0, time));
        let mut drawn = ps.clone();
        let mut drawn_ws = ws.clone();
        if let Some(p) = pending.filter(|p| p.server_time > ps.command_time) {
            let mut o = old;
            step(&mut drawn, &mut drawn_ws, p, &mut o);
        }
        let origin = drawn.origin + ride(&drawn, time).0 - self.correction.drawn(now_ms);
        Some(Predicted2 {
            ps,
            ws,
            drawn,
            drawn_ws,
            origin,
            events,
        })
    }

    /// The longest correction since the last call.
    pub fn take_max(&mut self) -> f32 {
        std::mem::take(&mut self.stats.max_correction)
    }

    #[cfg(test)]
    fn drawn_error(&self, now_ms: f64) -> f32 {
        self.correction.drawn(now_ms).length()
    }

    /// Forgets the last frame and any correction in flight.
    pub fn reset(&mut self) {
        self.last = None;
        self.from = None;
        self.correction.error = Vec3::ZERO;
        self.old_velocity.clear();
    }
}

use vcod_cod2::net::flags::{EF_NONSOLID_BMODEL, SOLID_BMODEL};

/// The brush models of `CG_BuildSolidList` (Mac 0x1dea06), linked in `world` where they are at the
/// snapshot's time, every other out of it. `index` 0 clips nothing: `CM_ContentsOfModel` reads 0
/// for the world's own model (cod2-movement.md 20, 20.1).
pub fn place_brush_models(snap: Option<&SnapshotView>, world: &CollisionWorld) {
    let placed = snap.into_iter().flat_map(|s| {
        let t = s.server_time.raw();
        let solid = s.entities.iter().filter(|e| {
            e.raw.i32_at(es!("solid")) == SOLID_BMODEL
                && e.eflags & EF_NONSOLID_BMODEL == 0
                && e.etype != ET_ITEM
        });
        solid.filter_map(move |e| {
            let model = usize::try_from(e.model_index).ok().filter(|&m| m != 0)?;
            let (origin, angles) = (e.pos.evaluate_f32(t), e.apos.evaluate_f32(t));
            Some((e.number, model, origin, angles))
        })
    });
    place_models(world, placed);
}

/// `CG_BuildSolidList` (Mac 0x1dea06) and `CG_ClipMoveToEntities` (Mac 0x1de5b8, cod2-movement.md
/// 20), where the frame draws them, but for the brush models ([`place_brush_models`]).
pub fn solid_bodies(frame: &Frame, own: i32) -> Vec<Body> {
    frame
        .snap
        .entities
        .iter()
        .filter(|e| e.number as i32 != own && e.etype != ET_ITEM)
        .filter_map(|e| {
            let solid = e.raw.i32_at(es!("solid"));
            if solid == 0 || solid == SOLID_BMODEL {
                return None;
            }
            let contents = if e.etype == ET_PLAYER {
                CONTENTS_BODY
            } else {
                1
            };
            Some(body_of_solid(
                e.number,
                frame.entity_origin(e),
                solid,
                contents,
            ))
        })
        .collect()
}

/// A body with `CG_ClipMoveToEntities`' temp box of a packed `solid`.
pub fn body_of_solid(entity: u32, origin: Vec3, solid: i32, contents: u32) -> Body {
    let (mins, maxs) = crate::cod2_names::unpack_solid(solid);
    Body {
        entity,
        origin,
        mins,
        maxs,
        contents,
    }
}

/// The gun's `tag_player` in the world, the barrel turned about `tag_aim` to where the view looks
/// off the gun's `angles` (`CG_mg42_DoControllers`).
pub fn gunner_eye(aim: Vec3, player: Vec3, origin: Vec3, angles: Vec3, view: [f32; 3]) -> Vec3 {
    use vcod_common::pmove::aim::angle_subtract;
    use vcod_common::turretpose::angles_quat;
    let barrel = angles_quat([
        angle_subtract(view[0], angles.x),
        angle_subtract(view[1], angles.y),
        0.0,
    ]);
    origin + angles_quat(angles.to_array()) * (aim + barrel * (player - aim))
}

/// `CG_CalcViewValues`' first person eye (Mac 0x1d3b28): height, vertical bob (0x7a0c8), `dips`
/// (the landing's and the step's), horizontal bob (0x7a1b2), lean (`AddLeanToPosition` 0x2923c), at
/// least 8 over the origin.
pub fn first_person_eye(
    ps: &PlayerState,
    origin: Vec3,
    bob: &Bob,
    (land, step): (f32, f32),
) -> Vec3 {
    let mut eye = origin + Vec3::Z * ps.view_height_current;
    // `BG_GetBobCycle`: the low byte as a phase past a whole turn.
    let cycle = (f64::from(f32::from(ps.bob_cycle as u8) / 255.0) * std::f64::consts::PI * 2.0
        + std::f64::consts::TAU) as f32;
    // `BG_GetSpeed` off a ladder: the flat speed.
    let speed = ps.velocity.truncate().length();
    let bob = (speed * bob.amplitude(ps.view_height_target)).min(bob.max);
    let vertical = bob
        * ((cycle + cycle).sin()
            + ((f64::from(cycle) * 4.0 + std::f64::consts::FRAC_PI_2).sin() as f32) * 0.2)
        * 0.75;
    eye.z += vertical;
    let [_, right, _] = vcod_common::x87::angle_vectors(Vec3::from_array(ps.view_angles));
    eye += right * (bob * cycle.sin());
    eye.z += land;
    eye.z += step;
    // `AddLeanToPosition`: eased by `(2 - |leanf|) * leanf`, 20 units along
    // the right of the yaw rolled 16 times the ease.
    let lean = ps.leanf;
    if lean != 0.0 {
        let f = (2.0 - lean.abs()) * lean;
        let [_, right, _] =
            vcod_common::x87::angle_vectors(Vec3::new(0.0, ps.view_angles[1], 16.0 * f));
        eye += right * (f * 20.0);
    }
    eye.z = eye.z.max(origin.z + 8.0);
    eye
}

/// `CG_InterpolatePlayerState(0)` (Mac 0x1dd8b2, cod2-movement.md 18).
pub fn interpolated(f: &Frame) -> PlayerState {
    let mut ps = PlayerState::from_wire(&f.snap.ps.raw);
    let a = PlayerState::from_wire(&f.older_ps().raw);
    let t = f.frac;
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    for i in 0..3 {
        ps.origin[i] = lerp(a.origin[i], ps.origin[i]);
        ps.velocity[i] = lerp(a.velocity[i], ps.velocity[i]);
        let (from, mut to) = (a.view_angles[i], ps.view_angles[i]);
        let mut d = to - from;
        if d > 180.0 {
            to -= 360.0;
            d = to - from;
        }
        if d < -180.0 {
            d = to + 360.0 - from;
        }
        ps.view_angles[i] = from + t * d;
    }
    ps.view_height_current = lerp(a.view_height_current, ps.view_height_current);
    ps.leanf = lerp(a.leanf, ps.leanf);
    let next = ps.bob_cycle + if ps.bob_cycle < a.bob_cycle { 256 } else { 0 };
    ps.bob_cycle = a.bob_cycle + ((next - a.bob_cycle) as f32 * t) as i32;
    ps
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_cod2::net::delta::field_index;
    use vcod_cod2::net::events::ET_SCRIPTMOVER;
    use vcod_cod2::net::fields::{ENTITY_STATE_FIELDS, PLAYER_STATE_FIELDS};
    use vcod_cod2::net::view::{ConfigStrings, EntityView, PlayerView, SnapshotView};
    use vcod_cod2::pmove::weapon::WeaponParams;
    use vcod_common::net::Msec;
    use vcod_common::patch::Arith;

    fn entity(n: u32, words: &[(&str, u32)]) -> EntityView {
        let mut es = vcod_cod2::net::EntityState2::null(n);
        for &(name, v) in words {
            es.f[field_index(&ENTITY_STATE_FIELDS, name)] = v;
        }
        EntityView::new(&es)
    }

    fn snapshot(time: i32, entities: Vec<EntityView>) -> SnapshotView {
        SnapshotView {
            message_num: 0,
            server_time: Msec::from_raw(time),
            snap_flags: 0,
            ps: PlayerView::new(&PlayerState2::default(), 0),
            entities,
            clients: Vec::new(),
        }
    }

    #[test]
    fn a_gunners_eye_rides_tag_player_about_tag_aim() {
        let (aim, player) = (Vec3::new(0.0, 0.0, 10.0), Vec3::new(-20.0, 0.0, 10.0));
        let gun = Vec3::new(100.0, 0.0, 0.0);
        let close = |a: Vec3, b: Vec3| a.distance(b) < 1e-3;
        let ahead = gunner_eye(aim, player, gun, Vec3::ZERO, [0.0, 0.0, 0.0]);
        assert!(close(ahead, Vec3::new(80.0, 0.0, 10.0)), "{ahead}");
        let left = gunner_eye(aim, player, gun, Vec3::ZERO, [0.0, 90.0, 0.0]);
        assert!(close(left, Vec3::new(100.0, -20.0, 10.0)), "{left}");
        // The gun turned 90: the same view is straight down its barrel.
        let turned = gunner_eye(
            aim,
            player,
            gun,
            Vec3::new(0.0, 90.0, 0.0),
            [0.0, 90.0, 0.0],
        );
        assert!(close(turned, Vec3::new(100.0, -20.0, 10.0)), "{turned}");
    }

    #[test]
    fn the_move_events_are_the_predicted_ones() {
        assert!(predicted_event(ev::FOOTSTEP_RUN));
        assert!(predicted_event(ev::FOOTSTEP_RUN + 5));
        assert!(predicted_event(ev::JUMP));
        assert!(predicted_event(ev::LANDING_PAIN + 3));
        assert!(predicted_event(ev::STEP_VIEW));
        assert!(predicted_event(ev::FOLIAGE_SOUND));
        assert!(!predicted_event(0));
        assert!(!predicted_event(149), "EV_RESET_ADS plays off the snapshot");
        assert!(predicted_event(158), "EV_FIRE_WEAPON");
        assert!(predicted_event(160) && predicted_event(150) && predicted_event(172));
        assert!(!predicted_event(147) && !predicted_event(159) && !predicted_event(197));
    }

    #[test]
    fn the_eye_bobs_with_speed_and_leans_aside() {
        let mut ps = PlayerState::spawn(Vec3::ZERO, 0.0, 0);
        assert_eq!(
            first_person_eye(&ps, Vec3::ZERO, &Bob::default(), (0.0, 0.0)),
            Vec3::new(0.0, 0.0, 60.0)
        );
        // A full run bobs, at most `bg_bobMax`.
        ps.velocity = Vec3::new(190.0, 0.0, 0.0);
        ps.bob_cycle = 64;
        let e = first_person_eye(&ps, Vec3::ZERO, &Bob::default(), (0.0, 0.0));
        assert!(e.distance(Vec3::new(0.0, 0.0, 60.0)) > 0.5, "{e}");
        assert!(e.distance(Vec3::new(0.0, 0.0, 60.0)) < 8.0 * 1.2 + 8.0);
        // A full lean right puts the eye 20 units to the right, at yaw 0 -y.
        ps.velocity = Vec3::ZERO;
        ps.leanf = 1.0;
        let e = first_person_eye(&ps, Vec3::ZERO, &Bob::default(), (0.0, 0.0));
        assert!(e.y < -15.0, "{e}");
    }

    /// `CG_InterpolatePlayerState`: the yaw goes the short way past 180, the bob cycle over its
    /// wrap as an int. `CG_SetNextSnap` (Mac 0x1dee08) then says which changes lerp nothing.
    #[test]
    fn the_interpolated_playerstate_lerps_the_eye_and_the_bob() {
        let snap = |x: f32, vx: f32, yaw: f32, bob: i32| {
            let mut raw = PlayerState2::default();
            let mut set = |n: &str, v: u32| raw.f[field_index(&PLAYER_STATE_FIELDS, n)] = v;
            set("origin[0]", x.to_bits());
            set("velocity[0]", vx.to_bits());
            set("viewangles[1]", yaw.to_bits());
            set("bobCycle", bob as u32);
            set("viewHeightCurrent", 60f32.to_bits());
            set("viewHeightTarget", 60);
            SnapshotView {
                ps: PlayerView::new(&raw, 0),
                ..snapshot(0, Vec::new())
            }
        };
        let (prev, next) = (snap(0.0, 180.0, 170.0, 200), snap(10.0, 190.0, -170.0, 4));
        let cs = ConfigStrings::default();
        let f = Frame {
            snap: &next,
            prev: Some(&prev),
            time_ms: 0,
            frac: 0.5,
            configstrings: &cs,
        };
        let ps = interpolated(&f);
        assert_eq!(ps.origin.x, 5.0);
        assert_eq!(ps.velocity.x, 185.0);
        assert_eq!(ps.view_angles[1], 180.0);
        assert_eq!(ps.bob_cycle, 230);
        let eye = first_person_eye(&ps, ps.origin, &Bob::default(), (0.0, 0.0));
        assert!(eye.distance(Vec3::new(5.0, 0.0, 60.0)) > 0.5, "{eye}");
        let first = interpolated(&Frame { prev: None, ..f });
        assert_eq!((first.origin.x, first.bob_cycle), (10.0, 4));

        use vcod_cod2::{net::flags::PMF_OWN_VIEW, ps};
        let teleported = |view: u32| {
            move |ps: &mut PlayerState2| {
                ps.f[ps!("pm_flags")] = view;
                ps.f[ps!("eFlags")] = EF_TELEPORT_BIT as u32;
            }
        };
        type Change<'a> = &'a dyn Fn(&mut PlayerState2);
        let cases: [(&str, (f32, f32), Change); 5] = [
            (
                "teleported, followed",
                (10.0, -170.0),
                &teleported(PMF_FOLLOW),
            ),
            (
                "teleported, own body",
                (10.0, -170.0),
                &teleported(PMF_OWN_VIEW as u32),
            ),
            ("teleported, in no body", (5.0, 180.0), &teleported(0)),
            ("another player", (10.0, -170.0), &|ps| {
                ps.f[ps!("clientNum")] = 3
            }),
            ("a respawn", (10.0, -170.0), &|ps| ps.stats[5] = 1),
        ];
        for (case, drawn, change) in cases {
            let mut raw = next.ps.raw.clone();
            change(&mut raw);
            let next = SnapshotView {
                ps: PlayerView::new(&raw, 0),
                ..next.clone()
            };
            let f = Frame { snap: &next, ..f };
            let yaw = crate::cod2_viewmodel::view_angles(&f)[1];
            assert_eq!((interpolated(&f).origin.x, yaw), drawn, "{case}");
        }
    }

    fn mirror<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(usize) -> &'a [u8] {
        let (first, values) = (CS_LAYOUT_118.cvar_names.0, CS_LAYOUT_118.cvar_values);
        let at = move |i: usize, base| i.checked_sub(base).and_then(|k| pairs.get(k));
        move |i| {
            let name = at(i, first).map(|p| p.0);
            let value = at(i, values).map(|p| p.1);
            name.or(value).unwrap_or("").as_bytes()
        }
    }

    /// On the default dvars the jump is corrected.
    #[test]
    fn a_jump_is_predicted_with_the_servers_dvars() {
        let world = vcod_common::collision::test_world(&[]).under(Arith::Stored);
        let play = |mut p: Cod2Predictor| {
            let mut rules = Rules::default();
            assert!(rules.set("jump_height", 100.0) && rules.set("jump_slowdownEnable", 0.0));
            let mut ps = PlayerState::spawn(Vec3::new(0.0, 0.0, 0.125), 0.0, 1000);
            let mut old = UserCmd2 {
                server_time: 1000,
                ..Default::default()
            };
            let mut cmds = VecDeque::from([old]);
            for k in 1..60 {
                let jump = k % 20 > 5 && k % 20 < 8;
                let cmd = UserCmd2 {
                    server_time: 1000 + k * 50,
                    forward_move: 127,
                    buttons: if jump { pmove::button::JUMP } else { 0 },
                    ..Default::default()
                };
                // The snapshot is two cmds behind the newest.
                cmds.push_back(cmd);
                if let Some(c) = cmds.len().checked_sub(3).filter(|&i| i > 0) {
                    let c = cmds[c];
                    let w = MoveWorld::new(&world, &[], 0);
                    pmove::player_step(&mut ps, &c, &mut old, w, rules, 0.0);
                }
                let snap = ps.to_wire(&PlayerState2::default());
                p.predict(
                    &snap,
                    &cmds,
                    None,
                    &world,
                    &[],
                    None,
                    None,
                    0.0,
                    f64::from(k) * 50.0,
                );
            }
            assert_eq!(p.stats.misses, 0);
            p.stats.missed
        };
        let mut read = Cod2Predictor::default();
        read.read_mirror(mirror(&[
            ("jump_height", "100"),
            ("jump_slowdownEnable", "0"),
        ]));
        assert_eq!(play(read), 0);
        assert!(play(Cod2Predictor::default()) > 0);
    }

    #[test]
    fn a_history_gap_is_replayed_by_the_oldest_cmd() {
        let world = vcod_common::collision::test_world(&[]).under(Arith::Stored);
        let ps = PlayerState::spawn(Vec3::new(0.0, 0.0, 0.125), 0.0, 1000);
        let snap = ps.to_wire(&PlayerState2::default());
        let run = |oldest: i32, step: usize| {
            let cmds: VecDeque<UserCmd2> = (oldest..=2320)
                .step_by(step)
                .map(|t| UserCmd2 {
                    server_time: t,
                    forward_move: 127,
                    ..Default::default()
                })
                .collect();
            let mut p = Cod2Predictor::default();
            let v = p.predict(&snap, &cmds, None, &world, &[], None, None, 0.0, 0.0);
            (cmds.len(), v.unwrap().ps.origin.x, p.stats.misses)
        };
        let (_, full, misses) = run(1008, 8);
        assert_eq!(misses, 0);
        let (kept, x, misses) = run(1300, 4);
        assert_eq!((kept, misses), (KEPT_CMDS, 1));
        assert!(full > 50.0 && (x - full).abs() < 12.0, "{x}, {full}");
    }

    #[test]
    fn the_mirrors_rules_keep_their_domain() {
        let long = "x".repeat(100);
        let pairs = [
            ("JUMP_HEIGHT", "1e9"),
            ("", "1"),
            ("friction", "nan"),
            ("stopspeed", "fast"),
            (long.as_str(), "1"),
            ("g_teamname_allies", "3"),
            ("mantle_view_yawcap", "0"),
        ];
        let mut p = Cod2Predictor::default();
        // A former read's value goes.
        p.rules.inertia_max = 1.0;
        p.read_mirror(mirror(&pairs));
        let want = Rules {
            jump_height: 128.0,
            mantle_view_yawcap: 0.0,
            ..Rules::default()
        };
        assert_eq!(p.rules, want);
    }

    #[test]
    fn a_correction_eases_out_over_the_decay() {
        let mut p = Cod2Predictor {
            correction: Correction {
                error: Vec3::new(10.0, 0.0, 0.0),
                error_ms: 1000.0,
            },
            ..Default::default()
        };
        assert_eq!(p.drawn_error(1000.0), 0.0, "f = 1 is outside (0, 1)");
        assert!((p.drawn_error(1050.0) - 5.0).abs() < 1e-4);
        assert_eq!(p.drawn_error(1100.0), 0.0);
        p.reset();
        assert_eq!(p.drawn_error(1050.0), 0.0);
    }

    /// One retail capture of `crates/cod2/tests/fixtures/moves/` or `combat/`. The weapon held is
    /// the header's `probe_weapon`, else the kar98k.
    struct Capture {
        map: String,
        weapons: Option<Vec<String>>,
        weapon: String,
        cmds: Vec<UserCmd2>,
        snaps: Vec<PlayerState2>,
    }

    fn parse(text: &str) -> Capture {
        let (mut map, mut cmds, mut snaps) = (String::new(), Vec::new(), Vec::new());
        let mut weapons = None;
        let mut weapon = "kar98k_mp".to_string();
        let mut ps = PlayerState2::default();
        for line in text.lines() {
            if let Some((_, rest)) = line
                .strip_prefix('#')
                .and_then(|l| l.split_once("probe_weapon "))
            {
                weapon = rest
                    .split(|c: char| c == ',' || c == ')' || c.is_whitespace())
                    .next()
                    .unwrap()
                    .to_string();
            }
            let mut w = line.split_whitespace();
            match w.next() {
                Some("#") => match w.next() {
                    Some("map") => map = w.next().unwrap().to_string(),
                    Some("weapons") => weapons = Some(w.map(str::to_string).collect()),
                    _ => {}
                },
                Some("c") => {
                    let n: Vec<i64> = w
                        .enumerate()
                        .map(|(k, t)| {
                            if k == 1 {
                                i64::from_str_radix(t, 16).unwrap()
                            } else {
                                t.parse().unwrap()
                            }
                        })
                        .collect();
                    cmds.push(UserCmd2 {
                        server_time: n[0] as i32,
                        buttons: n[1] as i32,
                        weapon: n[2] as u8,
                        off_hand_index: n[3] as u8,
                        angles: [n[4] as i32, n[5] as i32, n[6] as i32],
                        forward_move: n[7] as i8,
                        right_move: n[8] as i8,
                    });
                }
                Some("s") => {
                    let _ = (w.next(), w.next());
                    for kv in w {
                        let (k, v) = kv.split_once('=').unwrap();
                        let v = u32::from_str_radix(v, 16).unwrap();
                        // `S[i]`, `A[i]` and `C[i]`: the stats, reserve and
                        // clip arrays (`e` and `e-` entity lines are skipped).
                        let slot = |k: &str| k[2..k.len() - 1].parse::<usize>().unwrap();
                        match k.as_bytes()[0] {
                            b'S' if k.starts_with("S[") => ps.stats[slot(k)] = v as i32,
                            b'A' if k.starts_with("A[") => ps.ammo[slot(k)] = v as i32,
                            b'C' if k.starts_with("C[") => ps.ammoclip[slot(k)] = v as i32,
                            _ => ps.f[field_index(&PLAYER_STATE_FIELDS, k)] = v,
                        }
                    }
                    snaps.push(ps.clone());
                }
                _ => {}
            }
        }
        Capture {
            map,
            weapons,
            weapon,
            cmds,
            snaps,
        }
    }

    /// `probe_moves.gsc`'s captures log no weapons: they hand out their one weapon as weapon 3 with
    /// ammo and clip index 2 (moves_ab).
    fn table(fs: &vcod_common::pk3::Pk3Fs, cap: &Capture) -> Vec<Option<WeaponParams>> {
        match &cap.weapons {
            Some(n) => weapon::table(fs, &n.iter().map(String::as_str).collect::<Vec<_>>()),
            None => {
                let def = vcod_cod2::weapon::load(fs, &cap.weapon).unwrap().def;
                vec![
                    None,
                    None,
                    None,
                    Some(WeaponParams::from_def(&def, 2, 2, 0)),
                ]
            }
        }
    }

    fn world_of(fs: &vcod_common::pk3::Pk3Fs, map: &str) -> CollisionWorld {
        let data = fs.read(&format!("maps/mp/{map}.d3dbsp")).unwrap();
        let b = vcod_cod2::d3dbsp::D3dBsp::parse(&data).unwrap();
        let w = vcod_cod2::world::game_world(&b);
        vcod_cod2::map::collision_world(&b, &w, &vcod_common::collision::StaticModels::default())
            .unwrap()
    }

    fn fixtures(sub: &str) -> String {
        format!(
            "{}/../cod2/tests/fixtures/{sub}",
            vcod_common::manifest_dir!()
        )
    }

    /// The playerstate words the prediction must land on; a 16-bit timer as its low half.
    const PREDICTED: &[&str] = &[
        "origin[0]",
        "origin[1]",
        "origin[2]",
        "pm_flags",
        "weapon",
        "weaponstate",
        "weaponTime",
        "weaponDelay",
        "weapAnim",
        "fWeaponPosFrac",
        "holdBreathScale",
        "holdBreathTimer",
    ];

    fn wire_word(ps: &PlayerState2, n: &str) -> u32 {
        let i = field_index(&PLAYER_STATE_FIELDS, n);
        match PLAYER_STATE_FIELDS[i].bits {
            -16 | 16 => ps.f[i] & 0xffff,
            _ => ps.f[i],
        }
    }

    /// The mantles included (cod2-movement.md 9). The replay started from `oldVelocity` 0, as
    /// retail's client would, is printed only.
    #[test]
    fn retail_captures_predict_bit_for_bit() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let dir = fixtures("moves");
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| {
                let p = e.ok()?.path();
                (p.extension()? == "txt").then(|| p.file_stem()?.to_str().map(String::from))?
            })
            .map(|n| format!("{dir}/{n}"))
            .collect();
        names.sort();
        assert!(names.len() >= 10, "captures: {names:?}");
        // The frag's own blast knocks him back server-side (moves_ab's GAPS).
        for n in ["rifle", "smg", "bar", "pistol", "switch", "breath"] {
            names.push(format!("{}/{n}", fixtures("combat")));
        }
        let mut worlds = std::collections::BTreeMap::new();
        let mut bad = Vec::new();
        let rules = Rules {
            mantle_anims: vcod_cod2::pmove::mantle::anims(&fs),
            ..Rules::default()
        };
        let mut sighted = 0;
        for path in &names {
            let name = path.rsplit('/').next().unwrap();
            let cap = parse(&std::fs::read_to_string(format!("{path}.txt")).unwrap());
            let defs = table(&fs, &cap);
            let world = worlds
                .entry(cap.map.clone())
                .or_insert_with(|| world_of(&fs, &cap.map));
            let ct = |ps: &PlayerState2| ps.i32("commandTime");
            // From the first snapshot whose cmd is logged with one before it.
            let start = cap
                .snaps
                .iter()
                .position(|s| cap.cmds.iter().skip(1).any(|c| c.server_time == ct(s)))
                .unwrap();
            let (mut rows, mut wrong, mut wrong_zero) = (0, 0, 0);
            let mut p = Cod2Predictor {
                rules,
                ..Default::default()
            };
            let mut ring = VecDeque::new();
            for k in start..cap.snaps.len() - 1 {
                let (snap, next) = (&cap.snaps[k], &cap.snaps[k + 1]);
                ring.clear();
                ring.extend(
                    cap.cmds
                        .iter()
                        .filter(|c| c.server_time <= ct(next))
                        .copied(),
                );
                let ms = f64::from(k as i32 * 50);
                let pred = p
                    .predict(snap, &ring, None, world, &[], None, Some(&defs), 0.0, ms)
                    .unwrap();
                rows += 1;
                assert_eq!(pred.ps.command_time, ct(next));
                let mut got = pred.ps.to_wire(snap);
                pred.ws.write_wire(&mut got);
                sighted += usize::from(pred.ws.pos_frac > 0.0 && pred.ws.pos_frac < 1.0);
                let diff: Vec<_> = PREDICTED
                    .iter()
                    .filter(|n| wire_word(&got, n) != wire_word(next, n))
                    .map(|n| {
                        format!(
                            "{n} {:x} retail {:x}",
                            wire_word(&got, n),
                            wire_word(next, n)
                        )
                    })
                    .collect();
                if !diff.is_empty() {
                    wrong += 1;
                    if wrong == 1 {
                        bad.push(format!("{name} row {k}: {}", diff.join(", ")));
                    }
                }
                // Retail's own start: `oldVelocity` 0 every replay.
                let mut q = Cod2Predictor {
                    rules,
                    ..Default::default()
                };
                let pz = q
                    .predict(snap, &ring, None, world, &[], None, Some(&defs), 0.0, 0.0)
                    .unwrap();
                let origin = |ps: &PlayerState2| {
                    [0, 1, 2]
                        .map(|i| ps.f[field_index(&PLAYER_STATE_FIELDS, &format!("origin[{i}]"))])
                };
                wrong_zero +=
                    usize::from(pz.ps.origin.to_array().map(f32::to_bits) != origin(next));
            }
            eprintln!(
                "{name:<13} rows {rows:>4} wrong {wrong:>3} (oldVelocity 0 origin: {wrong_zero}) \
                 corrections {}",
                p.stats.missed
            );
        }
        assert!(
            sighted > 10,
            "the captures raise a sight: {sighted} rows mid-rise"
        );
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// The rifle capture's kar98k. `CG_PredictPlayerState` (Mac 0x1ddafa) runs `PM_Weapon` every
    /// frame too.
    #[test]
    fn the_sight_rises_every_frame_between_snapshots() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let cap =
            parse(&std::fs::read_to_string(format!("{}/rifle.txt", fixtures("combat"))).unwrap());
        let defs = table(&fs, &cap);
        let world = world_of(&fs, &cap.map);
        let pos = |ps: &PlayerState2| ps.f32("fWeaponPosFrac");
        let ct = |ps: &PlayerState2| ps.i32("commandTime");
        let k = (0..cap.snaps.len() - 1)
            .find(|&k| {
                let (a, b) = (pos(&cap.snaps[k]), pos(&cap.snaps[k + 1]));
                a > 0.0 && b < 1.0 && b > a
            })
            .expect("a snapshot mid-rise");
        let (snap, next) = (&cap.snaps[k], &cap.snaps[k + 1]);
        let between: Vec<_> = cap
            .cmds
            .iter()
            .filter(|c| c.server_time > ct(snap) && c.server_time <= ct(next))
            .copied()
            .collect();
        assert!(between.len() >= 3, "{} cmds", between.len());
        let mut p = Cod2Predictor::default();
        let mut last = pos(snap);
        let mut ring: VecDeque<_> = cap
            .cmds
            .iter()
            .filter(|c| c.server_time <= ct(snap))
            .copied()
            .collect();
        for cmd in &between {
            // A frame halfway to this cmd draws a cmd being built then.
            let mut built = *cmd;
            built.server_time = (ring.back().unwrap().server_time + cmd.server_time) / 2;
            let half = p
                .predict(
                    snap,
                    &ring,
                    Some(&built),
                    &world,
                    &[],
                    None,
                    Some(&defs),
                    0.0,
                    0.0,
                )
                .unwrap();
            assert!(
                half.drawn_ws.pos_frac > last,
                "{} after {last}",
                half.drawn_ws.pos_frac
            );
            ring.push_back(*cmd);
            let pred = p
                .predict(snap, &ring, None, &world, &[], None, Some(&defs), 0.0, 0.0)
                .unwrap();
            assert!(
                pred.ws.pos_frac > half.drawn_ws.pos_frac,
                "{} after {last}",
                pred.ws.pos_frac
            );
            last = pred.ws.pos_frac;
        }
        assert_eq!(
            last.to_bits(),
            pos(next).to_bits(),
            "lands on the next snapshot's"
        );
        // Without the table the sight holds the snapshot's.
        let held = p
            .predict(snap, &ring, None, &world, &[], None, None, 0.0, 0.0)
            .unwrap();
        assert_eq!(held.ws.pos_frac, pos(snap));
    }

    /// 0x66010f: x 15, `1 - mins.z` 1, `32 + maxs.z` 102 (cod2-protocol.md 15.6), from the server's
    /// (-15,-15,0)..(15,15,70).
    #[test]
    fn a_packed_body_clips_a_unit_inside_its_box() {
        let b = body_of_solid(1, Vec3::ZERO, 0x66010f, CONTENTS_BODY);
        assert_eq!(b.mins, Vec3::new(-14.0, -14.0, 1.0));
        assert_eq!(b.maxs, Vec3::new(14.0, 14.0, 69.0));
    }

    #[test]
    fn the_solid_list_keeps_bodies_and_solids_but_self_items_and_brushes() {
        let ent = |n: u32, etype: u32, solid: u32, x: f32| {
            let words = [
                ("eType", etype),
                ("solid", solid),
                ("pos.trBase[0]", x.to_bits()),
            ];
            entity(n, &words)
        };
        let snap = snapshot(
            1000,
            vec![
                ent(0, 1, 0x66010f, 0.0),
                ent(1, 1, 0x66010f, 100.0),
                ent(2, 3, 0x66010f, 200.0),
                ent(3, 6, 0xff_ffff, 300.0),
                ent(4, 0, 0x30080a, 400.0),
                ent(5, 1, 0, 500.0),
            ],
        );
        let cs = ConfigStrings::default();
        let frame = Frame {
            snap: &snap,
            prev: None,
            time_ms: 1000,
            frac: 0.0,
            configstrings: &cs,
        };
        let got: Vec<_> = solid_bodies(&frame, 0)
            .iter()
            .map(|b| (b.entity, b.origin.x, b.contents))
            .collect();
        assert_eq!(got, [(1, 100.0, CONTENTS_BODY), (4, 400.0, 1)]);
    }

    /// The walk capture with a standing body half a run ahead: the capsules meet 15 + 14 apart in
    /// the plane.
    #[test]
    fn a_body_ahead_stops_the_replay() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let cap =
            parse(&std::fs::read_to_string(format!("{}/walk.txt", fixtures("moves"))).unwrap());
        let world = world_of(&fs, &cap.map);
        let defs = table(&fs, &cap);
        let ct = |ps: &PlayerState2| ps.i32("commandTime");
        let snap = cap
            .snaps
            .iter()
            .find(|s| cap.cmds.iter().skip(1).any(|c| c.server_time == ct(s)))
            .unwrap();
        let start = PlayerState::from_wire(snap).origin;
        let ring: VecDeque<_> = cap
            .cmds
            .iter()
            .filter(|c| c.server_time <= ct(snap) + 1500)
            .copied()
            .collect();
        let run = |bodies: &[Body]| {
            Cod2Predictor::default()
                .predict(
                    snap,
                    &ring,
                    None,
                    &world,
                    bodies,
                    None,
                    Some(&defs),
                    0.0,
                    0.0,
                )
                .unwrap()
                .ps
                .origin
        };
        let free = run(&[]);
        let ahead = start + (free - start).with_z(0.0) * 0.5;
        let body = body_of_solid(1, ahead, 0x66010f, CONTENTS_BODY);
        let stopped = run(&[body]);
        let gap = (ahead - stopped).truncate().length();
        assert!(
            free.distance(start) > 50.0,
            "the walk runs {free} from {start}"
        );
        assert!(
            (28.8..29.2).contains(&gap),
            "stopped {gap} short of the body"
        );
        // The own client's number is passed over.
        let own = body_of_solid(0, ahead, 0x66010f, CONTENTS_BODY);
        assert_eq!(run(&[own]), free);
    }

    /// `CG_BuildSolidList` (Mac 0x1dea06) and the brush model arm of `CG_ClipMoveToEntities`.
    #[test]
    fn a_brush_model_clips_only_where_the_snapshot_has_it() {
        let world = vcod_common::collision::submodel_test_world(
            "{\n\"classname\" \"script_brushmodel\"\n\"model\" \"*1\"\n}\n",
            &[([-64.0, -64.0, 0.0], [64.0, 64.0, 16.0])],
        );
        let height = |snap: Option<&SnapshotView>| {
            place_brush_models(snap, &world);
            let (top, zero) = (Vec3::new(0.0, 0.0, 500.0), Vec3::ZERO);
            world.box_trace(top, -top, zero, zero).endpos.z.round()
        };
        assert_eq!(height(None), 0.0, "before a snapshot");
        let slab = |index: i32, z: f32, eflags: u32| {
            let words = [
                ("eType", ET_SCRIPTMOVER as u32),
                ("solid", SOLID_BMODEL as u32),
                ("index", index as u32),
                ("eFlags", eflags),
                ("pos.trBase[2]", z.to_bits()),
            ];
            entity(177, &words)
        };
        let shown = |entities| height(Some(&snapshot(1000, entities)));
        assert_eq!(shown(vec![slab(1, 100.0, 0)]), 116.0, "moved");
        assert_eq!(shown(vec![]), 0.0, "deleted");
        assert_eq!(shown(vec![slab(1, 0.0, 0)]), 16.0, "back after a restart");
        assert_eq!(shown(vec![slab(1, 0.0, 1)]), 0.0, "a trigger");
        for (index, z) in [(0, 100.0), (-1, 100.0), (9999, 100.0), (1, f32::NAN)] {
            assert_eq!(shown(vec![slab(index, z, 0)]), 0.0, "index {index} at {z}");
        }
    }

    /// `CG_AdjustPositionForMover` in `CG_PredictPlayerState` (Mac 0x1ddafa): a slab slides and
    /// turns, rises or sinks, and the server carries the player on it.
    #[test]
    fn a_mover_carries_its_rider() {
        let world = vcod_common::collision::submodel_test_world(
            "",
            &[([-64.0, -64.0, 0.0], [64.0, 64.0, 16.0])],
        )
        .under(Arith::Stored);
        for (speed, spin) in [
            (Vec3::X * 100.0, 90.0),
            (Vec3::Z * 24.0, 0.0),
            (Vec3::Z * -24.0, 0.0),
            (Vec3::Z * 100.0, 0.0),
            (Vec3::Z * -100.0, 0.0),
        ] {
            rides(&world, speed, spin);
        }
    }

    /// A player who presses nothing on a slab at `speed` units and `spin` degrees a second.
    fn rides(world: &CollisionWorld, speed: Vec3, spin: f32) {
        let linear = vcod_cod2::trajectory::TR_LINEAR as u32;
        let slab = entity(
            177,
            &[
                ("eType", ET_SCRIPTMOVER as u32),
                ("solid", SOLID_BMODEL as u32),
                ("index", 1),
                ("pos.trType", linear),
                ("pos.trTime", 1000),
                // Clear of the test world's floor all the way down.
                ("pos.trBase[2]", 100f32.to_bits()),
                ("pos.trDelta[0]", speed.x.to_bits()),
                ("pos.trDelta[2]", speed.z.to_bits()),
                ("apos.trType", linear),
                ("apos.trTime", 1000),
                ("apos.trDelta[1]", spin.to_bits()),
            ],
        );
        let at = |t: i32| (t - 1000) as f32 / 1000.0;
        let spot = |t: i32| speed * at(t) + Vec3::Z * 116.125;
        let cs = ConfigStrings::default();
        let mut p = Cod2Predictor::default();
        let mut cmds = VecDeque::new();
        let mut old_time = None;
        for t in (1100..1600).step_by(10) {
            cmds.push_back(UserCmd2 {
                server_time: t,
                ..Default::default()
            });
            let (from, to) = (t / 50 * 50, t / 50 * 50 + 50);
            let [prev, next] = [from, to].map(|t| snapshot(t, vec![slab]));
            let f = Frame {
                snap: &next,
                prev: Some(&prev),
                time_ms: t,
                frac: at(t - from + 1000) * 20.0,
                configstrings: &cs,
            };
            place_brush_models(Some(&next), world);
            let mut ps = PlayerState::spawn(spot(to), 0.0, to - 60);
            ps.ground_entity_num = 177;
            ps.delta_angles[1] = angle_to_short(spin * at(to));
            let snap = ps.to_wire(&PlayerState2::default());
            let v = p
                .predict(
                    &snap,
                    &cmds,
                    None,
                    world,
                    &[],
                    Some((&f, to)),
                    None,
                    0.0,
                    f64::from(t),
                )
                .unwrap();
            assert_eq!(v.ps.ground_entity_num, 177, "{speed}: off the slab at {t}");
            let off = v.origin - spot(t);
            assert!(off.length() < 0.01, "{speed}: {off} off at {t}");
            // The first frames' cmds do not reach back to the snapshot.
            if let Some(old) = old_time.replace(t).filter(|_| t > 1200) {
                let (turned, yaw) = (v.drawn.view_angles[1], spin * at(old));
                assert!((turned - yaw).abs() < 0.02, "{turned} for {yaw} at {t}");
            }
        }
        assert_eq!(p.stats.missed, 0, "{speed}");
    }
}
