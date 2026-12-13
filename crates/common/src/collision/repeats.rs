//! A thread's repeated sweeps answered from a table: while [`memoize_traces`]
//! runs, `trace_shape` keeps each answer by its inputs and the world it
//! swept, and a sweep asked again gets the kept one. A nav graph build
//! repeats about a quarter of its sweeps (a walk pinned on a wall runs the
//! same ticks over), and a sweep's answer rides only its inputs and the
//! world's collision: the caller vouches that no world it traces changes,
//! or is dropped and another made in its place, while the table is on.

use super::{CollisionWorld, Pusher, Trace};
use glam::Vec3;
use std::cell::RefCell;

/// The table's slots, one answer each, picked by the inputs' hash.
const SLOTS: usize = 4096;

/// An empty slot's key: no world lives at address 0.
const EMPTY: Key = ([0; 15], 0);

/// A sweep's inputs bit for bit (start, end, mins, maxs, mask, the
/// `statics` and `boxed` flags with the skipped pusher's kind, the pusher),
/// and the world it swept.
type Key = ([u32; 15], usize);

type Table = Box<[(Key, Trace)]>;

thread_local! {
    static TABLE: RefCell<Option<Table>> = const { RefCell::new(None) };
}

/// Runs `f` with this thread's sweeps memoized (a fresh table), as the
/// thread had them before after it.
pub fn memoize_traces<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Table>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TABLE.set(self.0.take());
        }
    }
    let _restore = Restore(TABLE.replace(Some(
        vec![(EMPTY, Trace::clear(Vec3::ZERO)); SLOTS].into_boxed_slice(),
    )));
    f()
}

/// Whether this thread's sweeps are memoized ([`memoize_traces`]).
pub fn traces_memoized() -> bool {
    TABLE.with_borrow(Option::is_some)
}

impl CollisionWorld {
    /// `trace`'s answer for these inputs: the kept one under
    /// [`memoize_traces`], else `trace` run (and kept).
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
        let key = || {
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
            let world = self as *const CollisionWorld as usize;
            let mut h = world as u32;
            for w in words {
                h = (h ^ w).wrapping_mul(0x0100_0193);
            }
            ((h ^ h >> 16) as usize % SLOTS, (words, world))
        };
        // Off: `None`. On: the kept answer, or the slot to keep it in.
        let kept = TABLE.with_borrow(|t| {
            let t = t.as_ref()?;
            let (slot, key) = key();
            let (k, tr) = &t[slot];
            Some(if *k == key { Ok(*tr) } else { Err((slot, key)) })
        });
        let (slot, key) = match kept {
            None => return trace(),
            Some(Ok(tr)) => return tr,
            Some(Err(at)) => at,
        };
        let tr = trace();
        TABLE.with_borrow_mut(|t| {
            if let Some(t) = t {
                t[slot] = (key, tr);
            }
        });
        tr
    }
}
