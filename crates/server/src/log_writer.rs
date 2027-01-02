//! The thread that writes the server's logs, its own on stderr and
//! `games_mp.log`: a write waits for the file system's commit while another
//! program fills the disk, and the tick must not (docs/dev/server-tick.md,
//! "What may wait"). One queue, so each log keeps its order. The thread starts
//! with the first line.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, Once};
use std::time::Duration;

/// Bytes of lines that wait for the disk before [`push`] waits too: a quarter of an
/// hour of a full server's, far past any stall of a disk that still works.
pub const BOUND: usize = 1 << 20;

type Write = Box<dyn FnOnce() + Send>;

struct Queue {
    writes: VecDeque<(usize, Write)>,
    /// Of the lines pushed and not yet written, the one in the writer's hand too.
    bytes: usize,
    pushed: u64,
    written: u64,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    writes: VecDeque::new(),
    bytes: 0,
    pushed: 0,
    written: 0,
});
/// A line came or was written.
static MOVED: Condvar = Condvar::new();

/// Queues `write`, which puts a line of `bytes` into its log. It must not log:
/// the writer would wait for itself. At [`BOUND`] the caller waits for the disk,
/// so no line is lost.
pub fn push(bytes: usize, write: impl FnOnce() + Send + 'static) {
    static THREAD: Once = Once::new();
    THREAD.call_once(|| {
        std::thread::Builder::new()
            .name("log writer".into())
            .spawn(run)
            .expect("start the log writer");
    });
    let full = |q: &mut Queue| q.bytes > 0 && q.bytes + bytes > BOUND;
    let mut q = MOVED.wait_while(QUEUE.lock().unwrap(), full).unwrap();
    q.writes.push_back((bytes, Box::new(write)));
    q.bytes += bytes;
    q.pushed += 1;
    MOVED.notify_all();
}

fn run() {
    let mut q = QUEUE.lock().unwrap();
    loop {
        let Some((bytes, write)) = q.writes.pop_front() else {
            q = MOVED.wait(q).unwrap();
            continue;
        };
        drop(q);
        write();
        q = QUEUE.lock().unwrap();
        q.bytes -= bytes;
        q.written += 1;
        MOVED.notify_all();
    }
}

/// Waits until every line pushed before the call is written.
pub fn wait() {
    let q = QUEUE.lock().unwrap();
    let last = q.pushed;
    drop(MOVED.wait_while(q, |q| q.written < last));
}

/// [`wait`], for at most `limit`.
pub fn wait_at_most(limit: Duration) {
    let q = QUEUE.lock().unwrap();
    let last = q.pushed;
    drop(MOVED.wait_timeout_while(q, limit, |q| q.written < last));
}
