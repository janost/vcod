//! What moves in a world's collision, and the stamp that names how it
//! stands. A write needs a [`Change`], and a change ends in a new stamp, so
//! no answer kept under the old one ([`super::repeats`]) is found again.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{RwLock, RwLockReadGuard};

/// No two worlds and no two states of one share a value; 0 is none's.
pub(super) struct Stamp(AtomicU64);

impl Stamp {
    fn next() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    pub(super) fn new() -> Stamp {
        Stamp(AtomicU64::new(Stamp::next()))
    }

    pub(super) fn get(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }

    pub(super) fn change(&self) -> Change<'_> {
        Change(self)
    }
}

/// Leave to write; its end takes the new stamp, after the last write.
pub(super) struct Change<'a>(&'a Stamp);

impl Drop for Change<'_> {
    fn drop(&mut self) {
        self.0.0.store(Stamp::next(), Ordering::Release);
    }
}

/// One value of it: a flag is 0 or 1.
pub(super) struct Live(AtomicU8);

impl Live {
    pub(super) fn new(v: u8) -> Live {
        Live(AtomicU8::new(v))
    }

    pub(super) fn get(&self) -> u8 {
        self.0.load(Ordering::Acquire)
    }

    pub(super) fn on(&self) -> bool {
        self.get() != 0
    }

    pub(super) fn set(&self, _: &Change, v: u8) {
        self.0.store(v, Ordering::Release);
    }
}

impl Clone for Live {
    fn clone(&self) -> Live {
        Live::new(self.get())
    }
}

/// A list of it. A trace asks [`Self::any`] first and skips the lock, whose
/// reader count every thread of a nav build would else write on every trace.
pub(super) struct LiveList<T> {
    items: RwLock<Vec<T>>,
    any: AtomicBool,
}

impl<T> LiveList<T> {
    pub(super) fn new() -> LiveList<T> {
        LiveList {
            items: RwLock::new(Vec::new()),
            any: AtomicBool::new(false),
        }
    }

    pub(super) fn any(&self) -> bool {
        self.any.load(Ordering::Acquire)
    }

    pub(super) fn read(&self) -> RwLockReadGuard<'_, Vec<T>> {
        self.items.read().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn edit<R>(&self, _: &Change, f: impl FnOnce(&mut Vec<T>) -> R) -> R {
        let mut items = self.items.write().unwrap_or_else(|e| e.into_inner());
        let out = f(&mut items);
        self.any.store(!items.is_empty(), Ordering::Release);
        out
    }
}

impl<T: Clone> Clone for LiveList<T> {
    fn clone(&self) -> LiveList<T> {
        let items = self.read().clone();
        LiveList {
            any: AtomicBool::new(!items.is_empty()),
            items: RwLock::new(items),
        }
    }
}
