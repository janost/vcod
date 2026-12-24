//! Line-of-sight gain for spatial voices.
//!
//! Retail 1.1 has none (research doc, section 11): this is a deliberate
//! divergence, like the audible `asphault` rows. One zero-extent trace per
//! voice every [`TRACE_EVERY_MS`], staggered by voice id, with the result
//! approached over some 80 ms so walls do not zip, at any frame rate.

use std::collections::HashMap;

use glam::Vec3;
use vcod_common::collision::CollisionWorld;

use crate::audio::voices::VoiceId;

/// Multiplicative gain on a blocked path, about -12 dB.
const OCCLUDED_GAIN: f32 = 0.25;

/// Fraction of the remaining gap closed per [`STEP_MS`].
const APPROACH: f32 = 0.35;
const STEP_MS: f32 = 1000.0 / 60.0;

/// A voice is traced again this long after its last trace.
const TRACE_EVERY_MS: f32 = 100.0;
/// A new voice's first interval is cut short by up to this many
/// [`STEP_MS`], by id, so voices born together part.
const STAGGER: u64 = 6;

/// Below this emitter distance nothing can stand between.
const NEAR_SQ: f32 = 16.0;

#[derive(Clone, Copy)]
struct State {
    /// Latest trace verdict.
    target: f32,
    /// What the mix actually sees this frame.
    smooth: f32,
    /// Until the next trace, ms.
    trace_in: f32,
}

#[derive(Default)]
pub struct Occlusion {
    states: HashMap<VoiceId, State>,
    #[cfg(test)]
    traces: usize,
}

impl Occlusion {
    /// Per-voice gain for this frame, `ms` after the last. Voices absent
    /// from `emitters` are forgotten; new ones are traced immediately.
    pub fn compute(
        &mut self,
        emitters: &[(VoiceId, Vec3)],
        listener: Vec3,
        world: &CollisionWorld,
        ms: f32,
    ) -> HashMap<VoiceId, f32> {
        self.states
            .retain(|id, _| emitters.iter().any(|(e, _)| e == id));
        for (id, pos) in emitters.iter() {
            let known = self.states.contains_key(id);
            let st = self.states.entry(*id).or_insert(State {
                target: 1.0,
                smooth: 1.0,
                trace_in: 0.0,
            });
            st.trace_in -= ms;
            if known && st.trace_in > 0.0 {
                continue;
            }
            st.trace_in = match known {
                true => (st.trace_in + TRACE_EVERY_MS).max(0.0),
                false => TRACE_EVERY_MS - (id % STAGGER) as f32 * STEP_MS,
            };
            #[cfg(test)]
            {
                self.traces += 1;
            }
            let target = if listener.distance_squared(*pos) < NEAR_SQ {
                Some(1.0)
            } else {
                let tr = world.box_trace(listener, *pos, Vec3::ZERO, Vec3::ZERO);
                // Inside solid geometry the fraction says nothing about the
                // path; keep whatever we believed before.
                if tr.startsolid {
                    None
                } else if tr.fraction >= 1.0 {
                    Some(1.0)
                } else {
                    Some(OCCLUDED_GAIN)
                }
            };
            if let Some(t) = target {
                st.target = t;
                if !known {
                    st.smooth = t;
                }
            }
        }
        let closed = 1.0 - (1.0 - APPROACH).powf(ms / STEP_MS);
        let mut out = HashMap::with_capacity(self.states.len());
        for (id, st) in &mut self.states {
            st.smooth += (st.target - st.smooth) * closed;
            out.insert(*id, st.smooth);
        }
        out
    }

    /// No collision world (fly mode): everything open.
    pub fn reset(&mut self) {
        self.states.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::collision::test_world;

    fn wall_world() -> CollisionWorld {
        test_world(&[(Vec3::new(-8.0, -512.0, -16.0), Vec3::new(8.0, 512.0, 160.0))])
    }

    #[test]
    fn behind_the_wall_is_quiet_after_settling() {
        let mut o = Occlusion::default();
        let world = wall_world();
        let listener = Vec3::new(-64.0, 0.0, 48.0);
        let hidden = Vec3::new(64.0, 0.0, 48.0);
        let open = Vec3::new(-64.0, 700.0, 48.0);
        let voices = [(1u64, hidden), (2u64, open)];
        let mut gains = HashMap::new();
        for _ in 0..24 {
            gains = o.compute(&voices, listener, &world, STEP_MS);
        }
        assert!(
            (gains[&1] - OCCLUDED_GAIN).abs() < 0.01,
            "hidden: {:?}",
            gains[&1]
        );
        assert!((gains[&2] - 1.0).abs() < 1e-4, "open: {:?}", gains[&2]);
    }

    #[test]
    fn the_gain_approaches_rather_than_snapping() {
        let mut o = Occlusion::default();
        let world = wall_world();
        let listener = Vec3::new(-64.0, 0.0, 48.0);
        let open = Vec3::new(-64.0, 700.0, 48.0);
        let hidden = Vec3::new(64.0, 0.0, 48.0);
        let mut at = |pos| o.compute(&[(7u64, pos)], listener, &world, STEP_MS)[&7];
        assert_eq!(at(open), 1.0);
        // Wall slides onto the path: by the next trace the mix has begun
        // moving toward the muffled target, without snapping to it.
        let mut moved = 1.0;
        for _ in 0..STAGGER + 1 {
            moved = at(hidden);
            if moved < 1.0 {
                break;
            }
        }
        assert!(
            moved > OCCLUDED_GAIN + 0.05 && moved < 1.0,
            "transition frame: {moved}"
        );
    }

    /// The same half second at 62.5 and at 500 fps: the same gain and the
    /// same number of traces, some ten a second.
    #[test]
    fn a_wall_takes_the_same_time_at_any_frame_rate() {
        let world = wall_world();
        let listener = Vec3::new(-64.0, 0.0, 48.0);
        let open = Vec3::new(-64.0, 700.0, 48.0);
        let hidden = Vec3::new(64.0, 0.0, 48.0);
        let run = |ms: f32, frames: usize| {
            let mut o = Occlusion::default();
            // Born behind the wall, then out in the open by the next trace.
            o.compute(&[(5u64, hidden)], listener, &world, 0.0);
            let mut gain = 0.0;
            for _ in 0..frames {
                gain = o.compute(&[(5u64, open)], listener, &world, ms)[&5];
            }
            (gain, o.traces)
        };
        let ((slow, a), (fast, b)) = (run(16.0, 5), run(2.0, 40));
        assert!((slow - fast).abs() < 0.05, "80 ms in: {slow} and {fast}");
        assert!(slow > 0.5 && slow < 0.99, "on its way: {slow}");
        assert_eq!((a, b), (2, 2));
        let ((slow, a), (fast, b)) = (run(16.0, 30), run(2.0, 240));
        assert!((slow - fast).abs() < 0.01, "480 ms in: {slow} and {fast}");
        assert_eq!((a, b), (6, 6));
    }

    #[test]
    fn an_emitter_on_the_listener_is_never_occluded() {
        let mut o = Occlusion::default();
        let world = wall_world();
        let listener = Vec3::new(-64.0, 0.0, 48.0);
        let gains = o.compute(&[(9u64, listener)], listener, &world, STEP_MS);
        assert_eq!(gains[&9], 1.0);
    }

    #[test]
    fn reset_reopens_everything_and_forgets() {
        let mut o = Occlusion::default();
        let world = wall_world();
        let listener = Vec3::new(-64.0, 0.0, 48.0);
        for _ in 0..24 {
            let hidden = Vec3::new(64.0, 0.0, 48.0);
            o.compute(&[(1u64, hidden)], listener, &world, STEP_MS);
        }
        o.reset();
        assert!(o.states.is_empty());
    }
}
