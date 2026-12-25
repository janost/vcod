//! Seeded noise for the readers of outside bytes. An input may not panic,
//! run for seconds or take [`MEMORY`]; the last two end the process, so an
//! endless loop still names its input.
#![allow(unsafe_code)]

use crate::rng::xorshift;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::fmt;
use std::io::{Write, stderr};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

/// An input still running this long after the clock last looked is hung.
const PATIENCE: Duration = Duration::from_secs(5);
/// Bytes one input's parse may hold, on the thread that runs it.
const MEMORY: isize = 256 << 20;
const UNBOUNDED: isize = isize::MAX / 2;

/// The input a thread runs, named so that a person can run it again.
struct Case {
    name: String,
    seed: u64,
    times: u32,
    round: AtomicU32,
}

impl fmt::Display for Case {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Case {
            name, seed, times, ..
        } = self;
        let round = self.round.load(Relaxed);
        write!(
            f,
            "{name}: round {round} (VCOD_FUZZ_SEED={seed} VCOD_FUZZ_ROUNDS={times})"
        )
    }
}

thread_local! {
    static LEFT: Cell<isize> = const { Cell::new(UNBOUNDED) };
    static CASE: Cell<Option<&'static Case>> = const { Cell::new(None) };
}

struct Budget;

#[global_allocator]
static BUDGET: Budget = Budget;

/// Takes `n` bytes off the thread's budget. Past it the caller answers null,
/// which ends the process.
fn take(n: usize) -> bool {
    let left = LEFT.try_with(|l| {
        l.set(l.get() - n as isize);
        l.get()
    });
    if left.unwrap_or(0) >= 0 {
        return true;
    }
    LEFT.set(UNBOUNDED);
    if let Some(case) = CASE.get() {
        let _ = writeln!(stderr(), "{case} takes over {MEMORY} bytes");
    }
    false
}

fn give(n: usize) {
    let _ = LEFT.try_with(|l| l.set(l.get() + n as isize));
}

// SAFETY: each call is `System`'s own, or null before it is made.
unsafe impl GlobalAlloc for Budget {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if !take(l.size()) {
            return std::ptr::null_mut();
        }
        unsafe { System.alloc(l) }
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if !take(l.size()) {
            return std::ptr::null_mut();
        }
        unsafe { System.alloc_zeroed(l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        give(l.size());
        if !take(size) {
            return std::ptr::null_mut();
        }
        unsafe { System.realloc(p, l, size) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        give(l.size());
        unsafe { System.dealloc(p, l) }
    }
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |v| v.parse().expect(name))
}

/// Runs `parse` over seeded mutations of `good` (bit flips, edge bytes and
/// words, odd numbers, truncation, splices), `rounds` times
/// `VCOD_FUZZ_ROUNDS` of them, drawn from the name and `VCOD_FUZZ_SEED`.
pub fn fuzz(name: &str, good: &[u8], rounds: u32, mut parse: impl FnMut(&[u8])) {
    let seed = env("VCOD_FUZZ_SEED", 0);
    let times = env("VCOD_FUZZ_ROUNDS", 1) as u32;
    let case: &'static Case = Box::leak(Box::new(Case {
        name: name.to_string(),
        seed,
        times,
        round: AtomicU32::new(0),
    }));
    let mut noise = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, c| {
        (h ^ c as u64).wrapping_mul(0x0100_0000_01b3)
    }) ^ seed;
    // Hung up when this function is left, by a panic too.
    let (_running, over) = channel::<()>();
    std::thread::spawn(move || {
        let mut last = u32::MAX;
        while over.recv_timeout(PATIENCE) == Err(RecvTimeoutError::Timeout) {
            let round = case.round.load(Relaxed);
            if round == last {
                let _ = writeln!(stderr(), "{case} is still running after {PATIENCE:?}");
                std::process::exit(101);
            }
            last = round;
        }
    });
    CASE.set(Some(case));
    for round in 0..rounds * times {
        case.round.store(round, Relaxed);
        let input = mutate(good, &mut noise);
        LEFT.set(MEMORY);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| parse(&input)));
        LEFT.set(UNBOUNDED);
        if let Err(e) = r {
            let why = e
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| e.downcast_ref::<&str>().copied())
                .unwrap_or("?");
            panic!(
                "{case} panicked: {why}\ninput ({} bytes): {:02x?}",
                input.len(),
                &input[..input.len().min(256)]
            );
        }
    }
    CASE.set(None);
}

/// A reader of a file from a pak: its name, a file it takes, and one run,
/// which says whether it took the file.
pub type Reader = (&'static str, Vec<u8>, fn(&[u8]) -> bool);

/// [`fuzz`] over each of a crate's `readers`.
pub fn fuzz_files(readers: &[Reader], rounds: u32) {
    for (name, good, read) in readers {
        assert!(read(good), "{name}: refuses the good file");
        fuzz(name, good, rounds, |b| {
            read(b);
        });
    }
}

/// One to four random edits of `good`, drawn from `seed`.
fn mutate(good: &[u8], seed: &mut u64) -> Vec<u8> {
    const BYTES: [u8; 6] = [0, 1, 0x7f, 0x80, 0xfe, 0xff];
    const WORDS: [u32; 6] = [0, 1, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff, 0x0001_0000];
    const NUMBERS: [&str; 6] = ["-1", "0", "65536", "4294967296", "1e30", "nan"];
    let mut b = good.to_vec();
    let mut pick = |n: usize| (xorshift(seed) % n.max(1) as u64) as usize;
    for _ in 0..1 + pick(4) {
        let at = pick(b.len());
        match pick(8) {
            _ if b.is_empty() => b.push(BYTES[pick(BYTES.len())]),
            0 | 1 => b[at] ^= 1 << pick(8),
            2 => b[at] = BYTES[pick(BYTES.len())],
            3 => {
                let w = WORDS[pick(WORDS.len())].to_le_bytes();
                let end = (at + 4).min(b.len());
                b[at..end].copy_from_slice(&w[..end - at]);
            }
            4 => b.truncate(at),
            5 => {
                let len = pick(64).min(b.len() - at);
                let piece = b[at..at + len].to_vec();
                let to = pick(b.len());
                b.splice(to..to, piece);
            }
            // A text's number, or a run of its binary, gives way to another.
            6 => {
                let digit = |b: &u8| b.is_ascii_digit() || *b == b'.';
                let at = at + b[at..].iter().position(digit).unwrap_or(0);
                let len = b[at..].iter().take_while(|b| digit(b)).count();
                b.splice(at..at + len, NUMBERS[pick(NUMBERS.len())].bytes());
            }
            _ => {
                let len = pick(b.len() - at + 1);
                b.drain(at..at + len);
            }
        }
    }
    b
}
