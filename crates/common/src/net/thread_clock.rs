//! The clock a connection on this thread waits, paces and times out on: the wall's, or one a test
//! drives.

use std::cell::Cell;
use std::time::{Duration, Instant};

type ThreadClock = (fn() -> Instant, fn(Duration));

thread_local! {
    static CLOCK: Cell<Option<ThreadClock>> = const { Cell::new(None) };
}

/// Puts this thread's connections on `now` and `sleep` instead of the wall clock, so a test joins
/// in step with its server's clock, whatever the machine's speed.
pub fn set(now: fn() -> Instant, sleep: fn(Duration)) {
    CLOCK.set(Some((now, sleep)));
}

/// Now on this thread's clock.
pub fn now() -> Instant {
    CLOCK.get().map_or_else(Instant::now, |(now, _)| now())
}

/// Sleeps on this thread's clock.
pub fn sleep(d: Duration) {
    match CLOCK.get() {
        Some((_, sleep)) => sleep(d),
        None => std::thread::sleep(d),
    }
}
