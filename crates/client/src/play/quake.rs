//! The earthquake shake on the drawn view (docs/research/cod11-combat.md
//! 17.2): four slots of `(start, scale, duration, radius,
//! origin)` the cgame fills off `EV_EARTHQUAKE` and every
//! `EV_FIRE_WEAPON_MG42`, and the strongest one shaking the refdef's
//! angles after `CG_CalcViewValues`.

use glam::Vec3;
use vcod_common::net::event_ids::{EV_EARTHQUAKE, EV_FIRE_WEAPON_MG42};
use vcod_common::net::events::GameEvent;
use vcod_common::net::msg::{EntityState, EsField};
use vcod_common::net::protocol::Cod1Wire;

/// One quake: what `0x30017dd0` copies into a slot.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quake {
    pub start_ms: i32,
    pub scale: f32,
    pub duration_ms: f32,
    pub radius: f32,
    pub origin: Vec3,
}

impl Quake {
    /// `0x30017d40`: `(strength, fade)` at `now` for an eye at `eye`, `None`
    /// before it starts or once it is over. `fade` is the scale run down
    /// over the duration, `strength` that by `1 - dist / radius` (divided
    /// instead outside the radius, which leaves it negative).
    fn strength(&self, now_ms: i32, eye: Vec3) -> Option<(f32, f32)> {
        let dt = now_ms.checked_sub(self.start_ms).filter(|d| *d >= 0)? as f32;
        if dt >= self.duration_ms {
            return None;
        }
        let near = 1.0 - eye.distance(self.origin) / self.radius;
        let fade = (1.0 - dt / self.duration_ms) * self.scale;
        let strength = if near < 0.0 { near / fade } else { near * fade };
        Some((strength, fade))
    }
}

/// The quake an event starts, if any: `CG_EntityPreEvent`'s two calls to
/// `0x30017dd0`. `es` is the event's entity, `None` for the playerstate's
/// ring; `origin` is where the event's body is drawn.
pub fn from_event(
    p: &Cod1Wire,
    ev: &GameEvent,
    es: Option<&EntityState>,
    origin: Vec3,
) -> Option<Quake> {
    let (scale, duration_ms, radius) = match ev.event {
        // 0x3001e936: a fixed 0.05 for 100 ms within 100 units.
        EV_FIRE_WEAPON_MG42 => (0.05, 100, 100.0),
        // `es.angles2[0]`, `es.time` and `es.angles2[1]`, as the
        // `earthquake` builtin (game 0x5f3d8) writes them.
        // United Offensive's builtin (game.mp.uo 0x7d8dd) writes the
        // duration as a float into `angles2[2]` (uo cgame 0x30023866).
        EV_EARTHQUAKE if p.is_uo() => {
            let es = es?;
            (
                es.get_f32(p, EsField::Angles2_0),
                es.get_f32(p, EsField::Angles2_2) as i32,
                es.get_f32(p, EsField::Angles2_1),
            )
        }
        EV_EARTHQUAKE => {
            let es = es?;
            (
                es.get_f32(p, EsField::Angles2_0),
                es.get(p, EsField::Time),
                es.get_f32(p, EsField::Angles2_1),
            )
        }
        _ => return None,
    };
    Some(Quake {
        start_ms: 0,
        scale,
        duration_ms: duration_ms as f32,
        radius,
        origin,
    })
}

/// `0x3020cff4`, the four slots, and `0x3020d084`, the phase.
pub struct Quakes {
    slots: [Quake; 4],
    /// Each slot's strength (`+0x1c`) as `0x30017d40` last stored it: on
    /// the slot's start, then on every shake that found it live.
    stored: [f32; 4],
    /// `refdef.vieworg` as the last shake saw it. Events run before the
    /// view, so a new quake measures its distance from last frame's eye.
    eye: Vec3,
    phase: f32,
    /// The cgame's own `rand()` state (`_holdrand`, per-thread data
    /// `+0x14`), for the phase. The other 33 `rand()` calls of the cgame
    /// draw from it too; vcod's draws are the phase's alone.
    seed: vcod_common::rng::MsvcRand,
}

impl Default for Quakes {
    /// A cgame start: the DLL never calls `srand` (0x3004b17c has no
    /// caller) and its CRT creates the thread's data with `_holdrand` 1
    /// (0x3004d759), so the first phase is the LCG's first draw from 1
    /// (combat doc 17.2).
    fn default() -> Self {
        Quakes {
            slots: Default::default(),
            stored: Default::default(),
            eye: Vec3::ZERO,
            phase: 0.0,
            seed: Default::default(),
        }
    }
}

impl Quakes {
    /// `0x30017dd0` at `now`: a non-positive scale is dropped; a free slot
    /// (not started yet, or over) takes it, else the weakest slot by its
    /// stored strength weaker than it does, else it is dropped.
    pub fn start(&mut self, mut q: Quake, now_ms: i32) {
        // `!(scale > 0)`, so a NaN is dropped too.
        if q.scale.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return;
        }
        q.start_ms = now_ms;
        // A zero duration is over at once, and keeps the stack slot's
        // uninitialised strength; zero stands in for it.
        let strength = q.strength(now_ms, self.eye).map_or(0.0, |(s, _)| s);
        let free = self.slots.iter().position(|s| {
            s.start_ms > now_ms || (s.start_ms as f32 + s.duration_ms) <= now_ms as f32
        });
        let slot = free.or_else(|| {
            let mut best = None;
            let mut min = strength;
            for (i, &s) in self.stored.iter().enumerate() {
                if s < min {
                    min = s;
                    best = Some(i);
                }
            }
            best
        });
        if let Some(i) = slot {
            self.slots[i] = q;
            self.stored[i] = strength;
        }
    }

    /// A map load: no slot carries over (cg.time starts again).
    pub fn reset(&mut self) {
        self.slots = Default::default();
        self.stored = Default::default();
    }

    /// `0x30017f00`: the shake to add to the view's pitch, yaw and roll,
    /// wire degrees, for an eye at `eye`. The strongest slot wins, capped
    /// at 1 and scaled once more by its fade; with none the phase is
    /// re-drawn every frame.
    pub fn shake(&mut self, now_ms: i32, eye: Vec3) -> [f32; 3] {
        self.shake_with(now_ms, eye, false).0
    }

    /// United Offensive's shake (uo cgame 0x3001b550): [`Self::shake`]'s
    /// angles, and first an offset to the eye of up to 0.8 units an axis
    /// times the capped strength, three `rand()` draws a shaking frame
    /// (coduo-diff.md 19.1.1).
    pub fn shake_uo(&mut self, now_ms: i32, eye: Vec3) -> ([f32; 3], Vec3) {
        self.shake_with(now_ms, eye, true)
    }

    fn shake_with(&mut self, now_ms: i32, eye: Vec3, jitter: bool) -> ([f32; 3], Vec3) {
        self.eye = eye;
        let (mut strength, mut fade) = (0.0f32, 0.0f32);
        for (s, stored) in self.slots.iter().zip(&mut self.stored) {
            if let Some((st, f)) = s.strength(now_ms, eye) {
                *stored = st;
                if st > strength {
                    (strength, fade) = (st, f);
                }
            }
        }
        if strength <= 0.0 {
            self.phase = (self.seed.unit() * 2.0 - 1.0) * std::f32::consts::PI;
            return ([0.0; 3], Vec3::ZERO);
        }
        let strength = strength.min(1.0);
        let offset = if jitter {
            let reach = strength * 0.8;
            let mut axis = || (self.seed.unit() * 2.0 - 1.0) * reach;
            Vec3::new(axis(), axis(), axis())
        } else {
            Vec3::ZERO
        };
        let amp = strength * fade;
        // Stored as a float, then multiplied out in x87 precision.
        let t = f64::from((f64::from(now_ms) * f64::from(0.001_666_666_7f32)) as f32);
        let wave = |freq: f32, gain: f32| {
            ((t * f64::from(freq) + f64::from(self.phase)).sin() as f32) * amp * gain
        };
        // 8, 15 and 12 PI over 600 ms: 150, 80 and 100 ms periods.
        let angles = [
            wave(25.132_742, 18.0),
            wave(47.123_89, 16.0),
            wave(37.699_112, 10.0),
        ];
        (angles, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::protocol::PROTOCOL_V22;

    fn quake(scale: f32, duration_ms: f32, radius: f32) -> Quake {
        Quake {
            start_ms: 0,
            scale,
            duration_ms,
            radius,
            origin: Vec3::ZERO,
        }
    }

    /// Strength is scale by time left by distance left; the fade is the
    /// first two alone.
    #[test]
    fn strength_falls_with_time_and_distance() {
        let mut q = quake(0.5, 1000.0, 400.0);
        q.start_ms = 1000;
        assert_eq!(q.strength(999, Vec3::ZERO), None);
        assert_eq!(q.strength(1000, Vec3::ZERO), Some((0.5, 0.5)));
        assert_eq!(
            q.strength(1500, Vec3::new(200.0, 0.0, 0.0)),
            Some((0.125, 0.25))
        );
        assert_eq!(q.strength(2000, Vec3::ZERO), None);
        let (outside, _) = q.strength(1500, Vec3::new(800.0, 0.0, 0.0)).unwrap();
        assert!(outside < 0.0);
    }

    /// The strongest live slot shakes the view, at most its fade times
    /// 18, 16 and 10 degrees; nothing live shakes nothing.
    #[test]
    fn the_strongest_quake_shakes_within_its_amplitude() {
        let mut qs = Quakes::default();
        assert_eq!(qs.shake(500, Vec3::ZERO), [0.0; 3]);
        qs.start(quake(0.3, 3000.0, 850.0), 1000);
        qs.start(quake(0.05, 100.0, 100.0), 1000);
        let mut peak = [0.0f32; 3];
        for t in (1000..1150).step_by(5) {
            let s = qs.shake(t, Vec3::ZERO);
            for (p, v) in peak.iter_mut().zip(s) {
                *p = p.max(v.abs());
            }
        }
        // At the start: strength 0.3, fade 0.3, so 0.09 a unit of gain.
        for (p, gain) in peak.iter().zip([18.0f32, 16.0, 10.0]) {
            assert!(*p <= 0.09 * gain + 1e-4 && *p > 0.06 * gain, "{peak:?}");
        }
        assert_eq!(qs.shake(4000, Vec3::ZERO), [0.0; 3]);
        assert_eq!(qs.shake(1100, Vec3::new(900.0, 0.0, 0.0)), [0.0; 3]);
    }

    /// UO's shake moves the eye by `(2 rand() / 32768 - 1) * 0.8 *
    /// strength` an axis, x, y then z, and draws the phase only on a frame
    /// with no quake, as 1.1's does.
    #[test]
    fn a_uo_shake_jitters_the_eye_within_its_strength() {
        let mut qs = Quakes::default();
        // Strength 0.5 at the start: half the 0.8 reach.
        qs.start(quake(0.5, 1000.0, 1000.0), 0);
        let (angles, offset) = qs.shake_uo(0, Vec3::ZERO);
        let mut seed = vcod_common::rng::MsvcRand::default();
        let mut axis = || (seed.unit() * 2.0 - 1.0) * 0.4;
        assert_eq!(offset, Vec3::new(axis(), axis(), axis()));
        assert_eq!(qs.phase, 0.0, "no phase draw on a shaking frame");
        let mut plain = Quakes::default();
        plain.start(quake(0.5, 1000.0, 1000.0), 0);
        assert_eq!(plain.shake(0, Vec3::ZERO), angles);
        // Over: no offset, and the next draw goes to the phase.
        assert_eq!(qs.shake_uo(2000, Vec3::ZERO).1, Vec3::ZERO);
        let want = (seed.unit() * 2.0 - 1.0) * std::f32::consts::PI;
        assert_eq!(qs.phase, want);
    }

    /// A fresh cgame's first frame without a quake draws the phase off
    /// `_holdrand` 1: msvcrt's first `rand()` is 41.
    #[test]
    fn a_fresh_cgame_draws_its_first_phase_from_holdrand_one() {
        let mut qs = Quakes::default();
        qs.shake(0, Vec3::ZERO);
        let want = (41.0f32 * (1.0 / 32768.0) * 2.0 - 1.0) * std::f32::consts::PI;
        assert_eq!(qs.phase, want);
        // the second draw is 18467, as msvcrt's sequence from 1 goes
        assert_eq!(qs.seed.next(), 18467);
    }

    /// With every slot live, a new quake replaces the weakest one weaker
    /// than itself, and a weaker one is dropped.
    #[test]
    fn a_full_table_keeps_the_strongest() {
        let mut qs = Quakes::default();
        for scale in [0.4, 0.2, 0.3, 0.5] {
            qs.start(quake(scale, 5000.0, 1000.0), 100);
        }
        qs.start(quake(0.1, 5000.0, 1000.0), 100);
        let scales = |qs: &Quakes| qs.slots.map(|s| s.scale);
        assert_eq!(scales(&qs), [0.4, 0.2, 0.3, 0.5]);
        qs.start(quake(0.25, 5000.0, 1000.0), 100);
        assert_eq!(scales(&qs), [0.4, 0.25, 0.3, 0.5]);
        qs.start(quake(0.0, 5000.0, 1000.0), 100);
        assert_eq!(scales(&qs), [0.4, 0.25, 0.3, 0.5]);
    }

    /// UO's `earthquake` sends the duration as a float in `angles2[2]`.
    #[test]
    fn a_uo_earthquake_reads_its_duration_off_angles2() {
        use vcod_common::net::event_ids::EV_EARTHQUAKE;
        let p = &PROTOCOL_V22;
        let mut es = EntityState::null(p);
        for (name, v) in [
            ("angles2[0]", 0.5f32),
            ("angles2[1]", 600.0),
            ("angles2[2]", 1500.0),
        ] {
            es.fields[EntityState::field_index(p, name).unwrap()] = v.to_bits() as i32;
        }
        let ev = GameEvent {
            event: EV_EARTHQUAKE,
            parm: 0,
            entity_num: 70,
            client_num: -1,
            weapon: 0,
            surf_type: 0,
            pos: [0.0; 3],
            dir: [0.0; 3],
            scale: 0,
            other_entity_num: u32::MAX,
            attacker_entity_num: -1,
            e_type: 0,
            eflags: 0,
        };
        let q = from_event(p, &ev, Some(&es), Vec3::ZERO).unwrap();
        assert_eq!((q.scale, q.duration_ms, q.radius), (0.5, 1500.0, 600.0));
    }

    /// The retail UO server's `earthquake(0.4, 1.5, origin, 600)` from
    /// `client-probes/probe_uofx.gsc`, as a spectator captured it.
    #[test]
    fn the_uo_capture_earthquake_shakes_as_its_builtin_asked() {
        let p = &PROTOCOL_V22;
        let mut tracker = vcod_common::net::events::EventTracker::new();
        let mut quakes = Vec::new();
        for f in vcod_common::testing::fixture_frames(
            p,
            "net/gamestate-uo-quake.bin",
            "net/snapshots-uo-quake.bin",
        ) {
            for ev in tracker.drain(&f.snapshot, p) {
                let es = f.snapshot.entities.get(&ev.entity_num);
                quakes.extend(from_event(p, &ev, es, Vec3::ZERO));
            }
        }
        let q: Vec<_> = quakes
            .iter()
            .map(|q| (q.scale, q.duration_ms, q.radius))
            .collect();
        assert_eq!(q, [(0.4, 1500.0, 600.0)]);
    }
}
