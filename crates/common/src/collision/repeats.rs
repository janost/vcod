//! A thread's last sweeps and their answers. Bots ask many of theirs again
//! within a tick, and so does a nav graph build, where a walk pinned on a wall
//! runs the same ticks over. An answer rides only its inputs and the collision
//! a [`Stamp`](super::live::Stamp) names.

use super::{CollisionWorld, Pusher, Trace};
use glam::Vec3;
use std::cell::RefCell;

/// The table's slots, one answer each, picked by the inputs' hash.
const SLOTS: usize = 4096;

/// A sweep's inputs bit for bit (start, end, mins, maxs, mask, the
/// `statics` and `boxed` flags with the skipped pusher's kind, the pusher),
/// and the world's stamp, 0 for an empty slot.
type Key = ([u32; 15], u64);

thread_local! {
    static TABLE: RefCell<Vec<(Key, Trace)>> = const { RefCell::new(Vec::new()) };
}

impl CollisionWorld {
    /// The kept answer for these inputs, or `trace`'s.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn repeated(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
        statics: bool,
        skip: Option<Pusher>,
        boxed: bool,
        trace: impl FnOnce() -> Trace,
    ) -> Trace {
        let skip = match skip {
            None => 0,
            Some(Pusher::Model(m)) => 1 << 2 | (m as u64) << 32,
            Some(Pusher::Copy(e)) => 2 << 2 | u64::from(e) << 32,
        };
        let flags = skip | u64::from(statics) | u64::from(boxed) << 1;
        let mut words = [0; 15];
        for (i, v) in [start, end, mins, maxs].iter().enumerate() {
            words[i * 3..][..3].copy_from_slice(&v.to_array().map(f32::to_bits));
        }
        words[12] = mask;
        words[13] = flags as u32;
        words[14] = (flags >> 32) as u32;
        let h = words
            .iter()
            .fold(0u32, |h, &w| (h ^ w).wrapping_mul(0x0100_0193));
        let slot = (h ^ h >> 16) as usize % SLOTS;
        // Read before the sweep: a change ends in its stamp, so a sweep that
        // met half of one is kept under a stamp no later lookup reads.
        let key = (words, self.stamp.get());
        let kept = TABLE.with_borrow(|t| t.get(slot).filter(|(k, _)| *k == key).map(|(_, t)| *t));
        if let Some(kept) = kept {
            return kept;
        }
        let answer = trace();
        TABLE.with_borrow_mut(|t| {
            if t.is_empty() {
                t.resize(SLOTS, (([0; 15], 0), Trace::clear(Vec3::ZERO)));
            }
            t[slot] = (key, answer);
        });
        answer
    }
}
