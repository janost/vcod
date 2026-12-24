//! Panic containment for the binaries: a boundary around the work one input
//! owns catches a panic, so it costs that input rather than the process.
//! The server's boundaries are `vcod_server::engine::contain`'s, the
//! client's `App::guarded`. Off unless the thread that runs them turned it
//! on ([`enable`]): the tests and an in-process server see a panic unwind.

use std::any::Any;
use std::cell::Cell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    /// Boundaries this thread is inside of.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    /// This thread makes something its starter does without ([`job`]).
    static JOB: Cell<bool> = const { Cell::new(false) };
    /// Inside a boundary whose panics are not logged just now.
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Panics tolerated in [`PANIC_WINDOW`]; one more ends the process.
const MAX_PANICS: usize = 3;
pub const PANIC_WINDOW: Duration = Duration::from_secs(60);

/// Turns the boundaries on for this thread.
pub fn enable() {
    ON.set(true);
}

/// Whether a panic raised now on this thread is caught.
pub fn catching() -> bool {
    DEPTH.get() > 0
}

/// Whether a panic hook logs a caught panic.
pub fn loud() -> bool {
    !QUIET.get()
}

/// Marks this thread as a background job whose panic costs only what it
/// makes: its starter drops the `join`'s error.
pub fn job() {
    JOB.set(true);
}

/// Whether this thread is a [`job`].
pub fn in_job() -> bool {
    JOB.get()
}

/// Marks `f` as a scope whose panics are caught, for a thread that catches
/// them itself (the server's bots' worker, `bots::driver::par`).
pub fn caught_scope<R>(f: impl FnOnce() -> R) -> R {
    DEPTH.set(DEPTH.get() + 1);
    let r = f();
    DEPTH.set(DEPTH.get() - 1);
    r
}

/// Runs `f`. With the boundaries on, a panic in it comes back as its
/// message, logged by the hook unless `quiet`. The caller discards or
/// resets what `f` was changing.
pub fn catch<R>(quiet: bool, f: impl FnOnce() -> R) -> Result<R, String> {
    if !ON.get() {
        return Ok(f());
    }
    let was = QUIET.replace(quiet);
    let r = caught_scope(|| catch_unwind(AssertUnwindSafe(f)));
    QUIET.set(was);
    r.map_err(|p| message(&*p))
}

/// A panic payload's text.
pub fn message(p: &(dyn Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a non-text panic".into())
}

/// When the panics of the last [`PANIC_WINDOW`] came.
#[derive(Default)]
pub struct Recent(VecDeque<Instant>);

impl Recent {
    /// Counts a panic at `now`: whether the process may go on.
    pub fn note(&mut self, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= PANIC_WINDOW)
        {
            self.0.pop_front();
        }
        self.0.push_back(now);
        self.0.len() <= MAX_PANICS
    }

    /// How many came in the window up to the last one noted.
    pub fn count(&self) -> usize {
        self.0.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fourth_panic_in_a_minute_is_one_too_many() {
        let t = Instant::now();
        let mut p = Recent::default();
        for k in 0..3 {
            assert!(p.note(t + Duration::from_secs(k)));
        }
        assert!(!p.note(t + Duration::from_secs(59)));
        let mut p = Recent::default();
        for k in 0..4 {
            assert!(p.note(t + Duration::from_secs(30 * k)), "{k}");
        }
    }
}
