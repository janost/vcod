//! The frame scheduler (docs/research/cod4-server-frame.md 9.7). `threads` stays in id order, which
//! is start order, so a thread is found by binary search. `NotifyIndex` and `ReadyIndex` stand in
//! for walks of every thread: each holds every thread that could qualify and some that stopped, so
//! a candidate is checked against the thread itself.

use std::cmp::Reverse;
use std::rc::Rc;

use crate::atom::Atom;
use crate::bytecode::Function;
use crate::value::{EntId, FuncRef, Value};

use super::interp::{Frame, Step, Suspend};
use super::{ErrorKind, Host, ScriptError, Target, Vm};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ThreadId(pub u32);

/// The script clock and every `wait` deadline are 24-bit and wrap after about 4.7 hours of
/// `level.time` (docs/research/cod11-gsc-language.md, "The script clock").
pub const CLOCK_MASK: i32 = 0x00ff_ffff;

#[derive(Debug)]
pub(crate) enum ThreadState {
    Runnable,
    /// The script clock reading ([`CLOCK_MASK`]-wrapped) at which this
    /// thread becomes runnable again.
    WaitingUntil(i32),
    /// CoD2's `waittillframeend`, reached at this clock reading: due then, behind every `wait` and
    /// notify wake due then, oldest first (docs/research/cod2-gsc-diff.md 3.2).
    FrameEnd(i32),
    WaitingNotify {
        target: Target,
        event: Atom,
        binds: Box<[u16]>,
        /// `waittillmatch`'s values, which the notify's first arguments
        /// must equal; empty for `waittill`.
        matches: Box<[Value]>,
        /// When it parked, for CoD2's newest-first wake.
        parked: u64,
    },
}

impl ThreadState {
    /// A parked thread's due time, and whether it parked at
    /// `waittillframeend`.
    fn due(&self) -> Option<(i32, bool)> {
        match *self {
            ThreadState::WaitingUntil(d) => Some((d, false)),
            ThreadState::FrameEnd(d) => Some((d, true)),
            _ => None,
        }
    }
}

/// A thread's place among those due at one clock reading: a `wait` or a notify's wake at the list's
/// head, a `waittillframeend` at its tail (cod2-gsc-diff.md 3.2).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Turn {
    Newest(Reverse<u64>),
    FrameEnd(u64),
}

/// The threads that registered an endon, or parked a `waittill`, on each (target, event), and some
/// that since stopped: check the thread before acting.
#[derive(Default)]
pub(crate) struct NotifyIndex {
    pub endons: crate::fxhash::FxHashMap<(Target, Atom), Vec<ThreadId>>,
    pub waits: crate::fxhash::FxHashMap<(Target, Atom), Vec<ThreadId>>,
    /// Entries pushed since the index was last rebuilt, and the count
    /// that rebuilds it.
    pushed: usize,
    rebuild_at: usize,
}

impl NotifyIndex {
    /// The entries of every thread's endons and `waittill`, which is all a
    /// notify could act on.
    fn rebuild(&mut self, threads: &[Thread]) {
        self.endons.clear();
        self.waits.clear();
        self.pushed = 0;
        for t in threads {
            for &(target, event, _) in &t.endons {
                self.endons.entry((target, event)).or_default().push(t.id);
                self.pushed += 1;
            }
            if let ThreadState::WaitingNotify { target, event, .. } = t.state {
                self.waits.entry((target, event)).or_default().push(t.id);
                self.pushed += 1;
            }
        }
        self.rebuild_at = 2 * self.pushed + 4096;
    }
}

/// What `step_runnable` picks by: a runnable thread's queue stamp, a parked one's due time and
/// turn. A key whose thread has moved on is dropped when it comes up.
#[derive(Default)]
pub(crate) struct ReadyIndex {
    /// `Runnable` threads, the latest queued first.
    runnable: std::collections::BTreeSet<(Reverse<u64>, ThreadId)>,
    /// `WaitingUntil` and `FrameEnd` threads by due time, then turn.
    timed: std::collections::BTreeSet<(i32, Turn, ThreadId)>,
}

impl ReadyIndex {
    fn rebuild(&mut self, threads: &[Thread]) {
        self.runnable.clear();
        self.timed.clear();
        for t in threads {
            match t.state {
                ThreadState::Runnable => {
                    self.runnable.insert((Reverse(t.seq), t.id));
                }
                ThreadState::WaitingUntil(d) => {
                    self.timed.insert((d, Turn::Newest(Reverse(t.seq)), t.id));
                }
                ThreadState::FrameEnd(d) => {
                    self.timed.insert((d, Turn::FrameEnd(t.seq), t.id));
                }
                ThreadState::WaitingNotify { .. } => {}
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct Thread {
    pub id: ThreadId,
    pub frames: Vec<Frame>,
    pub state: ThreadState,
    /// Each with the depth of the call that registered it: under
    /// [`VmProfile::endons_end_with_call`] a return drops its call's.
    pub endons: Vec<(Target, Atom, usize)>,
    /// When it was last queued: among threads due at the same time, the
    /// latest queued runs first (`Vm::step_runnable`).
    pub seq: u64,
}

impl Vm {
    /// Runs `func` as a new thread to its first suspend; the function must be installed. A `wait`
    /// counts from the script clock ([`Vm::time`]). The id may already be dead on return.
    pub fn start_thread(
        &mut self,
        host: &mut dyn Host,
        func: FuncRef,
        recv: Option<Target>,
        args: Vec<Value>,
    ) -> ThreadId {
        let f = self
            .functions
            .get(&func)
            .cloned()
            .expect("start_thread target must be installed");
        // Errors are logged and kept in `Vm::aborts`: this signature has nowhere to put them.
        self.reach_all(recv, &args);
        self.spawn(host, f, recv, &args)
    }

    /// The host hands script a thread's `self` and arguments
    /// ([`crate::heap::Heap::reach`]).
    pub(crate) fn reach_all(&mut self, recv: Option<Target>, args: &[Value]) {
        if let Some(Target::Entity(e)) = recv {
            self.heap.reach(Value::Entity(e));
        }
        for &v in args {
            self.heap.reach(v);
        }
    }

    /// The new thread runs at once: scripts notify it a line or two later
    /// (`animscripts/predict.gsc`). Nesting counts against `interp::MAX_FRAMES`, and the run draws
    /// on the spawner's budget.
    pub(crate) fn spawn(
        &mut self,
        host: &mut dyn Host,
        f: Rc<Function>,
        recv: Option<Target>,
        args: &[Value],
    ) -> ThreadId {
        let frame = self.make_frame(f, recv, args);
        let id = ThreadId(self.next_thread);
        self.next_thread += 1;
        let seq = self.queue_seq();
        // `thread_index` searches on it.
        debug_assert!(self.threads.last().is_none_or(|t| t.id < id));
        self.threads.push(Thread {
            id,
            frames: vec![frame],
            state: ThreadState::Runnable,
            endons: Vec::new(),
            seq,
        });
        self.queue_ready(id);
        self.thread_returned = None;
        self.spawn_depth += 1;
        let returned = self.step_thread(host, id);
        self.spawn_depth -= 1;
        self.thread_returned = returned;
        id
    }

    /// For a host that frees an entity: retail never resumes a thread suspended in a frame whose
    /// `self` it was (`probe_stale_self`, `probe_self_free_hud`, cod11-gsc-language.md 9). One
    /// suspended in a frame on another object ends when it returns into a frame on `target`.
    pub fn kill_threads_of(&mut self, target: impl Into<Target>) {
        if self.rules.removed_entities {
            return;
        }
        let target = target.into();
        self.threads
            .retain(|t| t.frames.last().and_then(|f| f.recv) != Some(target));
    }

    /// `Scr_FreeEntityList`'s cut (`cod4_lnxded` 0x815d78a) for the removed entities `gone`: a
    /// thread in a `waittill` on one never wakes, and an `endon` on one is off.
    pub fn cancel_waits_on(&mut self, gone: &[EntId]) {
        if gone.is_empty() {
            return;
        }
        let on = |t: &Target| matches!(t, Target::Entity(e) if gone.contains(e));
        self.threads.retain(
            |t| !matches!(&t.state, ThreadState::WaitingNotify { target, .. } if on(target)),
        );
        for t in &mut self.threads {
            t.endons.retain(|e| !on(&e.0));
        }
    }

    /// Kills every thread with that endon, then turns every waiter runnable, in start order (newest
    /// first under `VmProfile::newest_waiter_first`), `args` bound to its locals. Nothing runs
    /// here. The event folds first: it may arrive in any spelling.
    pub fn notify(&mut self, target: impl Into<Target>, event: Atom, args: &[Value]) {
        self.reach_all(None, args);
        if let Err(e) = self.notify_from(None, target, event, args, &[]) {
            self.record_error(*e, false, &[]);
        }
    }

    /// [`Vm::notify`] from thread `from`, which its own endons do not kill (`probe_endon_self`).
    /// Stock `dm.gsc`'s `endMap` relies on it: `spawnIntermission` notifies "spawned" on the player
    /// whose thread opened with `self endon("spawned")`.
    ///
    /// A `waittillmatch` value that does not compare raises at the waiter's line, under the
    /// notifier's callers `below` (cod11-gsc-language.md 9.1.4); at `developer 1` nobody wakes.
    pub(crate) fn notify_from(
        &mut self,
        from: Option<ThreadId>,
        target: impl Into<Target>,
        event: Atom,
        args: &[Value],
        below: &[Frame],
    ) -> Result<(), Box<ScriptError>> {
        use Value::{Array, Entity, Struct};
        let target = target.into();
        let event = self.interner.fold_atom(event);
        let key = (target, event);
        // The threads with an endon on it, in start order; each checked
        // against its own endons, as a walk of every thread would.
        let mut cands = self.notify_index.endons.remove(&key).unwrap_or_default();
        cands.sort_unstable();
        cands.dedup();
        let mut keep = Vec::new();
        for id in cands {
            let Some(i) = self.thread_index(id) else {
                continue;
            };
            // The outermost call whose endon this is.
            let Some(d) = self.threads[i]
                .endons
                .iter()
                .filter(|&&(t, e, _)| t == target && e == event)
                .map(|e| e.2)
                .min()
            else {
                continue;
            };
            let parked = !self.threads[i].frames.is_empty();
            if Some(id) == from {
                keep.push(id);
            } else if self.rules.endons_end_with_call && d > 1 && parked {
                // CoD4: only that call ends; its caller reads `undefined`
                // from it and runs on (`probe_endon_return`).
                let seq = self.next_seq;
                self.next_seq += 1;
                let t = &mut self.threads[i];
                t.frames.truncate(d - 1);
                t.endons.retain(|e| e.2 < d);
                if let Some(f) = t.frames.last_mut() {
                    f.push(Value::Undefined);
                }
                t.state = ThreadState::Runnable;
                t.seq = seq;
                self.queue_ready(id);
            } else {
                let t = self.threads.remove(i);
                if self.rules.kill_mid_step {
                    self.killed.push(t.id);
                }
            }
        }
        if !keep.is_empty() {
            self.notify_index.endons.insert(key, keep);
        }

        // A waiter binds the arguments into its locals.
        for a in args {
            self.heap.share(*a);
        }
        // Queued newest first: the pick is last in, first out, so they resume in start order
        // (`probe_notify`, `probe_notify_frame`); on CoD2 the newest `waittill` resumes first.
        let mut cands = self.notify_index.waits.remove(&key).unwrap_or_default();
        cands.sort_unstable_by(|a, b| b.cmp(a));
        cands.dedup();
        let mut keep = Vec::new();
        let mut order: Vec<usize> = Vec::new();
        let mut errors = Vec::new();
        for &id in &cands {
            let Some(i) = self.thread_index(id) else {
                continue;
            };
            let ThreadState::WaitingNotify {
                target: wt,
                event: we,
                matches,
                ..
            } = &self.threads[i].state
            else {
                continue;
            };
            if *wt != target || *we != event {
                continue;
            }
            let equal = |(k, m): (usize, &Value)| match (m, args.get(k)) {
                (_, None) => Ok(false),
                // CoD2's `==` refuses an array, its notify compares one (0x807dac0).
                (
                    Array(_) | Entity(_) | Struct(_),
                    Some(a @ (Array(_) | Entity(_) | Struct(_))),
                ) => Ok(m == a),
                (m, Some(a)) => super::interp::values_equal(&self.interner, &self.rules, *m, *a),
            };
            let miss = (matches.iter().enumerate())
                .map(equal)
                .find(|r| *r != Ok(true));
            match miss {
                None => order.push(i),
                Some(r) => {
                    keep.push(id);
                    if let Err(kind) = r {
                        let frame = self.threads[i].frames.last();
                        let e = frame
                            .expect("a waiting thread keeps its frames")
                            .error(kind);
                        if !self.recover_errors {
                            self.notify_index.waits.insert(key, cands);
                            return Err(Box::new(e));
                        }
                        errors.push(e);
                    }
                }
            }
        }
        for e in errors {
            self.record_error(e, true, below);
        }
        if !keep.is_empty() {
            self.notify_index.waits.insert(key, keep);
        }
        if self.rules.newest_waiter_first {
            order.sort_by_key(|&i| match self.threads[i].state {
                ThreadState::WaitingNotify { parked, .. } => parked,
                _ => 0,
            });
        }
        for i in order {
            let t = &mut self.threads[i];
            let ThreadState::WaitingNotify { binds, .. } =
                std::mem::replace(&mut t.state, ThreadState::Runnable)
            else {
                unreachable!("matches_wait only true for WaitingNotify");
            };
            t.seq = self.next_seq;
            self.next_seq += 1;
            let frame = t
                .frames
                .last_mut()
                .expect("a waiting thread always retains its frame stack");
            for (arg_idx, &slot) in binds.iter().enumerate() {
                frame.locals[slot as usize] =
                    args.get(arg_idx).copied().unwrap_or(Value::Undefined);
            }
            let id = t.id;
            self.queue_ready(id);
        }
        Ok(())
    }

    /// Pushes thread `id`'s key as its state and stamp give it, rebuilding the index once the keys
    /// far outnumber the threads.
    fn queue_ready(&mut self, id: ThreadId) {
        let Some(i) = self.thread_index(id) else {
            return;
        };
        let t = &self.threads[i];
        let ready = &mut self.ready;
        match t.state {
            ThreadState::Runnable => {
                ready.runnable.insert((Reverse(t.seq), id));
            }
            ThreadState::WaitingUntil(d) => {
                ready.timed.insert((d, Turn::Newest(Reverse(t.seq)), id));
            }
            ThreadState::FrameEnd(d) => {
                ready.timed.insert((d, Turn::FrameEnd(t.seq), id));
            }
            ThreadState::WaitingNotify { .. } => {}
        }
        if ready.runnable.len() + ready.timed.len() > 2 * self.threads.len() + 4096 {
            ready.rebuild(&self.threads);
        }
    }

    /// The earliest due; among those due together the latest queued, a `waittillframeend` behind
    /// them. A runnable thread is due now. One due on `level` itself waits a frame, one behind the
    /// clock until it comes round again. With no `level` only a runnable thread counts.
    fn next_ready(&mut self, now: i32, level: Option<i32>) -> Option<(i32, Turn, ThreadId)> {
        let runnable = loop {
            let Some(&(Reverse(seq), id)) = self.ready.runnable.first() else {
                break None;
            };
            let live = self.thread_index(id).is_some_and(|i| {
                let t = &self.threads[i];
                matches!(t.state, ThreadState::Runnable) && t.seq == seq
            });
            if live {
                break Some((now, Turn::Newest(Reverse(seq)), id));
            }
            self.ready.runnable.pop_first();
        };
        let from = (now, Turn::Newest(Reverse(u64::MAX)), ThreadId(0));
        let timed = loop {
            let Some(level) = level else {
                break None;
            };
            let Some(&key) = self.ready.timed.range(from..).next() else {
                break None;
            };
            let (d, turn, id) = key;
            let live = self.thread_index(id).is_some_and(|i| {
                let t = &self.threads[i];
                match (t.state.due(), turn) {
                    (Some((due, false)), Turn::Newest(Reverse(seq))) => due == d && t.seq == seq,
                    (Some((due, true)), Turn::FrameEnd(seq)) => due == d && t.seq == seq,
                    _ => false,
                }
            });
            if live {
                break (d == now || d < level).then_some(key);
            }
            self.ready.timed.remove(&key);
        };
        let next = match (runnable, timed) {
            (Some(r), Some(t)) => Some(r.min(t)),
            (r, t) => r.or(t),
        }?;
        match next.1 {
            Turn::Newest(Reverse(seq)) if Some(next) == runnable => {
                self.ready.runnable.remove(&(Reverse(seq), next.2));
            }
            _ => {
                self.ready.timed.remove(&next);
            }
        }
        Some(next)
    }

    /// Rebuilds the index once the entries pushed reach twice the live ones of the last rebuild: a
    /// dead thread's or a freed entity's would pile up.
    pub(crate) fn notify_index_pushed(&mut self) {
        let index = &mut self.notify_index;
        index.pushed += 1;
        if index.pushed > index.rebuild_at.max(4096) {
            index.rebuild(&self.threads);
        }
    }

    /// The index of the thread `id` in `threads`, which holds them in start
    /// order and so in id order.
    pub(crate) fn thread_index(&self, id: ThreadId) -> Option<usize> {
        self.threads.binary_search_by_key(&id, |t| t.id).ok()
    }

    /// Steps thread `id`, if `Runnable`, to its suspend, return or error; the value it returned. A
    /// nested spawn's notify can remove the thread during the step, so every write-back looks `id`
    /// up again.
    fn step_thread(&mut self, host: &mut dyn Host, id: ThreadId) -> Option<Value> {
        let idx = self.thread_index(id)?;
        if !matches!(self.threads[idx].state, ThreadState::Runnable) {
            return None;
        }

        let mut frames = std::mem::take(&mut self.threads[idx].frames);
        if self.outer_frames.is_empty() {
            self.started = frames.last().map(Frame::pos);
        }
        let mut notifies = Vec::new();
        // A thread spawned mid-step runs on what its spawner has left, and
        // hands back what it did not use; any other step gets the budget.
        let nested = self.pool.take();
        let mut left = nested.unwrap_or(self.budget);
        let result = self.step_frames(host, &mut frames, &mut left, Some(id), &mut notifies);
        match nested {
            Some(_) => self.pool = Some(left),
            None => self.spent += u64::from(self.budget - left),
        }
        if self.spawn_depth == 0 {
            self.killed.clear();
        }
        let mut returned = None;

        match result {
            Ok(Step::Returned(v)) => {
                if let Some(idx) = self.thread_index(id) {
                    self.threads.remove(idx);
                }
                returned = Some(v);
            }
            Ok(Step::Suspend(Suspend::Wait { seconds })) => {
                // Rounded half up on the x87's wider product (docs/research/cod11-gsc-language.md,
                // "The script clock"); the opcode has refused a negative wait and one past 24 bits.
                let delay_ms = if self.rules.frame_waits {
                    let frames = (f64::from(seconds) * 20.0 + 0.5) as i32;
                    let frames = if frames == 0 && seconds > 0.0 {
                        1
                    } else {
                        frames
                    };
                    frames * self.frame_ms
                } else {
                    (f64::from(seconds) * 1000.0 + 0.5) as i32
                };
                let deadline = (self.now_ms + delay_ms) & CLOCK_MASK;
                let seq = self.queue_seq();
                if let Some(idx) = self.thread_index(id) {
                    self.threads[idx].frames = frames;
                    self.threads[idx].state = ThreadState::WaitingUntil(deadline);
                    self.threads[idx].seq = seq;
                    self.queue_ready(id);
                }
            }
            Ok(Step::Suspend(Suspend::FrameEnd)) => {
                let at = self.now_ms;
                let seq = self.queue_seq();
                if let Some(idx) = self.thread_index(id) {
                    self.threads[idx].frames = frames;
                    self.threads[idx].state = ThreadState::FrameEnd(at);
                    self.threads[idx].seq = seq;
                    self.queue_ready(id);
                }
            }
            Ok(Step::Suspend(Suspend::WaitTill {
                target,
                event,
                binds,
                matches,
            })) => {
                if let Some(idx) = self.thread_index(id) {
                    self.threads[idx].frames = frames;
                    self.threads[idx].state = ThreadState::WaitingNotify {
                        target,
                        event,
                        binds,
                        matches,
                        parked: self.next_wait,
                    };
                    self.next_wait += 1;
                    // Parked first: a rebuild this push sets off reads the
                    // threads' states, and would drop a waiter not yet parked.
                    self.notify_index
                        .waits
                        .entry((target, event))
                        .or_default()
                        .push(id);
                    self.notify_index_pushed();
                }
            }
            Ok(Step::Running) => {
                let (top, below) = frames
                    .split_last()
                    .expect("budget exhaustion always leaves a frame on top");
                self.record_error(top.error(ErrorKind::Budget), false, below);
                if let Some(idx) = self.thread_index(id) {
                    self.threads.remove(idx);
                }
            }
            Err(e) => {
                self.game_error |= matches!(e.kind, ErrorKind::GameError(_));
                let (_, below) = frames.split_last().expect("an error leaves its frame");
                self.record_error(e, false, below);
                if let Some(idx) = self.thread_index(id) {
                    self.threads.remove(idx);
                }
            }
        }

        // Attributed to the thread whose instructions queued them, so its
        // own endons do not kill it (`notify_from`).
        for (target, event, args) in notifies {
            self.reach_all(None, &args);
            if let Err(e) = self.notify_from(Some(id), target, event, &args, &[]) {
                self.record_error(*e, false, &[]);
            }
        }
        returned
    }

    /// vcod's cap on a pass's thread steps; the rest go first in the next pass (`Vm::deferred`).
    /// Retail stalls on a `wait 0` loop (`cod_lnxded` 0x80a5b8c;
    /// docs/research/cod11-gsc-language.md). `probe_wait0_loop` needs 1000.
    const MAX_THREADS_PER_FRAME: u32 = 10_000;

    /// vcod's cap on a pass's instructions, nested spawns counted; a pass stops within
    /// `MAX_PASS_INSTRUCTIONS + budget`. The heaviest stock pass runs 1.43 million.
    const MAX_PASS_INSTRUCTIONS: u64 = 10_000_000;

    fn queue_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }

    /// The `level.time` of the last frame [`Vm::run_frame`] ran, or what [`Vm::set_time`] set,
    /// wrapped to 24 bits.
    pub fn time(&self) -> i32 {
        self.now_ms
    }

    /// `Scr_InitSystem`'s clock: a level starts the script clock on its own
    /// `level.time`, before the gametype's `main` runs.
    pub fn set_time(&mut self, ms: i32) {
        self.now_ms = ms & CLOCK_MASK;
    }

    /// docs/research/cod11-gsc-language.md, "The script clock": each thread due before `level_ms`
    /// runs on its own due time. When `level.time` wraps, a thread due in the gap waits hours, as
    /// on retail. Returns this pass's errors.
    pub fn run_frame(&mut self, host: &mut dyn Host, level_ms: i32) -> &[ScriptError] {
        let before = self.aborts.len();
        self.step_runnable(host, Some(level_ms & CLOCK_MASK));
        // `Scr_SetTime` leaves the clock on `level.time` whether or not it
        // walked forward; a pass a cap cut short deferred what it left.
        self.now_ms = level_ms & CLOCK_MASK;
        if self.heap.collect_due() || self.interner.collect_due() {
            self.collect(host);
        }
        &self.aborts[before..]
    }

    /// `Scr_RunCurrentThreads`: the threads due on the clock itself and any a notify woke, before
    /// the clock walks.
    pub fn run_current(&mut self, host: &mut dyn Host) -> &[ScriptError] {
        let before = self.aborts.len();
        self.step_runnable(host, Some(self.now_ms));
        &self.aborts[before..]
    }

    /// The threads a notify woke since the last pass, and what they wake in turn; none due on the
    /// clock. CoD4's last pass of a frame.
    pub fn run_woken(&mut self, host: &mut dyn Host) -> &[ScriptError] {
        let before = self.aborts.len();
        self.step_runnable(host, None);
        &self.aborts[before..]
    }

    /// The pick both passes share ([`Self::next_ready`]; `probe_wait0_yield`, `probe_wait0_loop`,
    /// `probe_notify_frame`). A thread a client packet woke joins the next frame's first pass
    /// (`probe_threadorder`, cod11-gsc-language.md, "The packet pass").
    fn step_runnable(&mut self, host: &mut dyn Host, level: Option<i32>) {
        let mut steps = 0;
        let start = self.spent;
        let mut last = None;
        self.game_error = false;
        loop {
            let ran = self.spent - start;
            if steps >= Self::MAX_THREADS_PER_FRAME || ran >= Self::MAX_PASS_INSTRUCTIONS {
                self.defer_due(level);
                self.log_pass_cap(last, steps, ran);
                return;
            }
            let tid = match self.take_deferred() {
                Some(tid) => tid,
                None => {
                    let Some((at, _, tid)) = self.next_ready(self.now_ms, level) else {
                        return;
                    };
                    self.now_ms = at;
                    tid
                }
            };
            let Some(idx) = self.thread_index(tid) else {
                continue;
            };
            // A thread never resumes in a frame whose `self` was freed (`probe_stale_self`,
            // `probe_self_free_hud`).
            if !self.rules.removed_entities
                && let Some(Target::Entity(e)) =
                    self.threads[idx].frames.last().and_then(|f| f.recv)
                && !host.is_live(e)
            {
                self.threads.remove(idx);
                continue;
            }
            self.threads[idx].state = ThreadState::Runnable;
            self.step_thread(host, tid);
            last = Some(tid);
            steps += 1;
            // `G_Error` longjmps out of the frame.
            if self.game_error {
                return;
            }
        }
    }

    /// Names the thread behind a capped pass: the last one stepped, which a
    /// spin always is, or once that has ended the next one due.
    #[cold]
    fn log_pass_cap(&mut self, last: Option<ThreadId>, steps: u32, ran: u64) {
        let next = self.deferred.front().map(|&(id, _)| id);
        let top = [last, next]
            .into_iter()
            .flatten()
            .filter_map(|id| self.thread_index(id))
            .find_map(|i| self.threads[i].frames.last());
        let Some(e) = top.map(|f| f.error(ErrorKind::PassCap)) else {
            return;
        };
        self.log_repeating(&e, true, None, |vm, e| {
            format!(
                "script looks stuck in {}: one frame ran {steps} thread steps, {ran} \
                 instructions; other scripts wait for the next frame",
                vm.place(e)
            )
        });
    }

    /// The next thread a capped pass left, its runnable key taken out of
    /// the index; one that died or ran since is skipped.
    fn take_deferred(&mut self) -> Option<ThreadId> {
        while let Some((id, seq)) = self.deferred.pop_front() {
            let live = self.thread_index(id).is_some_and(|i| {
                let t = &self.threads[i];
                matches!(t.state, ThreadState::Runnable) && t.seq == seq
            });
            if live {
                self.ready.runnable.remove(&(Reverse(seq), id));
                return Some(id);
            }
        }
        None
    }

    /// Every thread still due this pass, in pick order, behind any an earlier capped pass left.
    /// They turn runnable, so the clock can move past their due times.
    fn defer_due(&mut self, level: Option<i32>) {
        let now = self.now_ms;
        let mut queued: std::collections::HashSet<ThreadId, crate::fxhash::FxBuildHasher> =
            self.deferred.iter().map(|&(id, _)| id).collect();
        while let Some((_, _, id)) = self.next_ready(now, level) {
            let Some(i) = self.thread_index(id) else {
                continue;
            };
            if queued.insert(id) {
                let t = &mut self.threads[i];
                t.state = ThreadState::Runnable;
                self.deferred.push_back((id, t.seq));
            }
        }
    }

    /// Runs `func` to its end on a fresh frame stack. A `wait` or `waittill` in it is an error, one
    /// in a thread it starts is not.
    pub fn call_now(
        &mut self,
        host: &mut dyn Host,
        func: FuncRef,
        recv: Option<Target>,
        args: Vec<Value>,
    ) -> Result<Value, ScriptError> {
        let f = self
            .functions
            .get(&func)
            .cloned()
            .ok_or_else(|| ScriptError {
                file: func.file,
                func: func.name,
                at: Default::default(),
                kind: ErrorKind::Custom("no such function".to_string()),
            })?;
        self.reach_all(recv, &args);
        let mut frames = vec![self.make_frame(f, recv, &args)];
        self.started = frames.last().map(Frame::pos);
        let mut notifies = Vec::new();
        let mut left = self.budget;
        // No real thread to register an `endon` against here (`None`); a
        // one-shot `call_now` script that calls `endon` simply drops it.
        let result = self.step_frames(host, &mut frames, &mut left, None, &mut notifies);
        // A notify fired before the failure below still had its effect.
        for (target, event, args) in notifies {
            self.notify(target, event, &args);
        }
        match result? {
            Step::Returned(v) => {
                self.interner.pin(v);
                Ok(v)
            }
            Step::Suspend(_) => {
                let top = frames
                    .last()
                    .expect("a suspend always leaves a frame on top");
                Err(top.error(ErrorKind::SuspendedInImmediateCall))
            }
            Step::Running => {
                let top = frames
                    .last()
                    .expect("budget exhaustion always leaves a frame on top");
                Err(top.error(ErrorKind::Budget))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::atom::Atom;
    use crate::value::{EntId, Value};
    use crate::vm::tests::{TestHost, vm_from};
    use crate::vm::{Cx, ErrorKind, Host, Target, Vm, VmProfile};

    fn vm_with(src: &str) -> Vm {
        vm_from(src, &VmProfile::COD1)
    }

    #[test]
    fn a_thread_that_dies_inside_start_thread_is_recorded() {
        let mut vm = vm_with(r#"main() { double("not an int"); }"#);
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        assert_eq!(vm.aborts().len(), 1, "the dead thread is recorded");
        let e = &vm.aborts()[0];
        assert_eq!(e.kind, ErrorKind::BadType("double wants an int"));
        assert_eq!(vm.describe(e), "test/script::main:1: double wants an int");
        assert_eq!(vm.thread_count(), 0);
    }

    /// `client-probes/probe_undef_if`, 1.1d and UO 1.51b.
    #[test]
    fn below_developer_1_a_thread_runs_on_past_an_error() {
        let mut vm = vm_with(
            r#"main() {
                x = 4;
                if (level.unset) { x = 100; } else { mark("else"); }
                mark(x);
                if (!level.unset) { mark("not"); } else { mark("not_else"); }
                mark(isDefined(level.unset + 1));
                mark(isDefined(!level.unset));
                mark(isDefined(level.unset.field));
                mark(isDefined(double("a")));
                wait level.unset;
                mark("end");
            }"#,
        );
        vm.set_recover_errors(true);
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        let want = [
            "Int(100)", "not", "Int(0)", "Int(0)", "Int(0)", "Int(0)", "end",
        ];
        assert_eq!(host.marks(&vm), want);
        assert_eq!(vm.aborts().len(), 8, "every error is still recorded");
        assert_eq!(vm.thread_count(), 0, "the thread ran to its end");
    }

    /// The log gets the loop's error once.
    #[test]
    fn the_abort_record_is_capped_but_the_count_is_not() {
        let mut vm =
            vm_with("main() { wait 0; for (i = 0; i < 100000; i++) x = level.unset + 1; done(); }");
        vm.set_recover_errors(true);
        vm.set_budget(2_000_000);
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        let errors = vm.run_frame(&mut host, 0);
        assert_eq!(errors.len(), Vm::MAX_RECORDED_ABORTS);
        assert!(host.called("done"));
        assert_eq!(vm.aborts().len(), Vm::MAX_RECORDED_ABORTS);
        assert_eq!(vm.abort_count(), 100_000);
        assert_eq!(vm.error_log.len(), 1);
    }

    /// A plain error leaves the pass running.
    #[test]
    fn a_game_error_in_a_nested_spawn_ends_the_pass() {
        for (call, ran) in [("fatal", false), ("double", true)] {
            let mut vm = vm_with(&format!(
                r#"other() {{ wait 0; done(); }}
                main() {{ wait 0; thread bad(); double("a"); }}
                bad() {{ {call}("a"); }}"#
            ));
            let mut host = TestHost::default();
            for f in ["other", "main"] {
                let f = vm.func_ref("test/script", f);
                vm.start_thread(&mut host, f, None, vec![]);
            }
            let done = |h: &TestHost| h.calls.iter().any(|(n, _)| n == "done");
            assert_eq!(vm.run_frame(&mut host, 0).len(), 2);
            assert_eq!(done(&host), ran, "{call}");
            vm.run_frame(&mut host, 50);
            assert!(done(&host), "{call}");
        }
    }

    #[test]
    fn a_loop_of_distinct_cast_errors_logs_as_one() {
        let mut vm = vm_with(
            r#"main() {
                for (i = 0; i < 5000; i++) { x = (int)("a" + i); }
                mark("end");
            }"#,
        );
        vm.set_recover_errors(true);
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        assert!(host.called("mark"));
        assert_eq!(vm.abort_count(), 5000);
        assert_eq!(vm.error_log.len(), 1);
        let (first, _, again) = vm.error_log.values().next().unwrap();
        assert!(first.contains("a0") && !first.contains("a1"), "{first}");
        assert_eq!(*again, 4999);
    }

    #[test]
    fn waittill_binds_the_notify_arguments_into_its_locals() {
        let mut vm = vm_with(
            r#"main() { self waittill("menuresponse", menu, response); got(menu, response); }"#,
        );
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, Some(Target::Entity(EntId(4, 0))), vec![]);
        vm.run_frame(&mut host, 0);

        let menu = vm.interner_mut().intern_exact("team_americangerman");
        let resp = vm.interner_mut().intern_exact("allies");
        let ev = vm.interner_mut().intern_folded("menuresponse");
        vm.notify(EntId(4, 0), ev, &[Value::String(menu), Value::String(resp)]);
        vm.run_frame(&mut host, 50);

        let (_, args) = host.calls.iter().find(|(n, _)| n == "got").unwrap();
        assert_eq!(args, &[Value::String(menu), Value::String(resp)]);
    }

    #[test]
    fn a_notify_on_another_entity_does_not_wake_the_waiter() {
        let mut vm = vm_with(r#"main() { self waittill("e"); done(); }"#);
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, Some(Target::Entity(EntId(1, 0))), vec![]);
        vm.run_frame(&mut host, 0);

        let ev = vm.interner_mut().intern_folded("e");
        vm.notify(EntId(2, 0), ev, &[]);
        vm.run_frame(&mut host, 50);
        assert!(!host.called("done"));
        assert_eq!(vm.thread_count(), 1, "still waiting");
    }

    /// Retail 1.7's `probe_endon_return` (cod4-gsc.md 4.2); the endon is notified after the called
    /// function returned, and while it still waits.
    #[test]
    fn cod4_endons_end_with_their_call() {
        let run = |scoped: bool| {
            let mut vm = vm_with(
                r#"main() { helper(); wait 1; returned(); inner(); done(); }
                   helper() { self endon("stop"); }
                   inner() { self endon("stop2"); wait 1; }"#,
            );
            vm.rules.endons_end_with_call = scoped;
            let mut host = TestHost::default();
            let f = vm.func_ref("test/script", "main");
            vm.start_thread(&mut host, f, Some(Target::Entity(EntId(7, 0))), vec![]);
            vm.run_frame(&mut host, 0);
            let stop = vm.interner_mut().intern_folded("stop");
            vm.notify(EntId(7, 0), stop, &[]);
            vm.run_frame(&mut host, 1050);
            let stop2 = vm.interner_mut().intern_folded("stop2");
            vm.notify(EntId(7, 0), stop2, &[]);
            vm.run_frame(&mut host, 1100);
            let called = |n: &str| host.calls.iter().any(|(c, _)| c == n);
            (called("returned"), called("done"), vm.thread_count())
        };
        assert_eq!(run(true), (true, true, 0));
        assert_eq!(run(false), (false, false, 0));
    }

    /// `brecourt.gsc` ships this shape. `pump` compiles first, so the waittill's spelling is not
    /// the canonical atom.
    #[test]
    fn a_notify_wakes_a_waittill_that_spelled_the_event_differently() {
        let mut vm = vm_with(
            r#"pump() { self notify("explode"); } main() { self waittill("EXPLODE"); done(); }"#,
        );
        let mut host = TestHost::default();
        let waiter = vm.func_ref("test/script", "main");
        let pump = vm.func_ref("test/script", "pump");
        vm.start_thread(&mut host, waiter, Some(Target::Entity(EntId(3, 0))), vec![]);
        vm.run_frame(&mut host, 0);
        assert_eq!(vm.thread_count(), 1, "waiting");

        vm.start_thread(&mut host, pump, Some(Target::Entity(EntId(3, 0))), vec![]);
        vm.run_frame(&mut host, 50);
        assert!(host.called("done"), "woken");
    }

    /// `waiter` compiles first, so `dier`'s `"PLAYERCONNECT"` is not the canonical spelling.
    #[test]
    fn a_host_notify_folds_the_event_name_it_was_given() {
        let mut vm = vm_with(
            r#"waiter() { self waittill("PlayerConnect"); done(); }
               dier() { self endon("PLAYERCONNECT"); wait 1; survived(); }"#,
        );
        let mut host = TestHost::default();
        let waiter = vm.func_ref("test/script", "waiter");
        let dier = vm.func_ref("test/script", "dier");
        vm.start_thread(&mut host, waiter, Some(Target::Entity(EntId(5, 0))), vec![]);
        vm.start_thread(&mut host, dier, Some(Target::Entity(EntId(5, 0))), vec![]);
        vm.run_frame(&mut host, 0);
        assert_eq!(vm.thread_count(), 2);

        let ev = vm.interner_mut().intern_exact("playerCONNECT");
        vm.notify(EntId(5, 0), ev, &[]);
        vm.run_frame(&mut host, 2000);
        assert!(host.called("done"), "waiter woken");
        assert!(!host.called("survived"), "endon killed the other thread");
        assert_eq!(vm.thread_count(), 0);
    }

    #[test]
    fn a_panicking_builtin_ends_only_its_thread() {
        for recover in [false, true] {
            let mut vm = vm_with(
                r#"main() { wait 0; boom(); mark("after"); }
                other() { wait 0; mark("b"); wait 0.05; mark("b2"); }"#,
            );
            vm.set_recover_errors(recover);
            crate::vm::contain_builtin_panics(true);
            let mut host = TestHost::default();
            for f in ["main", "other"] {
                let f = vm.func_ref("test/script", f);
                vm.start_thread(&mut host, f, None, vec![]);
            }
            let errs = vm.run_frame(&mut host, 0);
            assert_eq!(errs.len(), 1, "{errs:?}");
            assert_eq!(errs[0].kind, ErrorKind::Panic("boom".into()));
            assert_eq!(vm.thread_count(), 1, "only the panicking thread ended");
            assert!(vm.run_frame(&mut host, 50).is_empty());
            assert!(vm.run_frame(&mut host, 100).is_empty());
            crate::vm::contain_builtin_panics(false);
            assert_eq!(host.marks(&vm), ["b", "b2"], "recover {recover}");
        }
    }

    /// Plain recursion stops at the frame cap, whatever the budget. `main`'s
    /// `wait 0;` puts the error into `run_frame`'s returned ones.
    #[test]
    fn unbounded_recursion_ends_its_thread_at_the_frame_cap() {
        let locals: String = (0..1000).map(|i| format!("x{i} = 0; ")).collect();
        let src = format!("main() {{ wait 0; recurse(); }} recurse() {{ recurse(); {locals} }}");
        let mut vm = vm_with(&src);
        vm.set_budget(u32::MAX);
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        let errs = vm.run_frame(&mut host, 0);
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].kind, crate::vm::ErrorKind::StackOverflow);
        assert_eq!(vm.thread_count(), 0, "aborted, not left runnable");
    }

    /// As mp_toujane's two looping `connecting` waiters did live (cod2-protocol.md 15.5).
    #[test]
    fn cod2_notify_wakes_the_newest_waittill_first() {
        let mut vm = vm_with(
            r#"a() { for(;;) { self waittill("e"); first(); } }
               b() { for(;;) { self waittill("e"); second(); } }"#,
        );
        vm.rules.newest_waiter_first = true;
        let mut host = TestHost::default();
        let fa = vm.func_ref("test/script", "a");
        let fb = vm.func_ref("test/script", "b");
        vm.start_thread(&mut host, fa, Some(Target::Entity(EntId(1, 0))), vec![]);
        vm.start_thread(&mut host, fb, Some(Target::Entity(EntId(1, 0))), vec![]);
        vm.run_frame(&mut host, 0);
        let ev = vm.interner_mut().intern_folded("e");
        for at in [50, 100] {
            vm.notify(EntId(1, 0), ev, &[]);
            vm.run_frame(&mut host, at);
        }
        let order: Vec<&str> = host.calls.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(order, ["second", "first", "first", "second"]);
    }

    /// Retail 1.3, cod2-protocol.md 15.7; `_fx::soundfx` writes a field on it.
    #[test]
    fn cod2_thread_call_reads_an_unsuspended_return() {
        let src = r#"main() { r = thread seven(); got(r); w = thread later(); got(w); }
seven() { return 7; }
later() { wait 0.05; return 9; }"#;
        for (on, first) in [(true, Value::Int(7)), (false, Value::Undefined)] {
            let mut vm = vm_from(src, &VmProfile::COD2);
            vm.rules.thread_returns = on;
            let mut host = TestHost::default();
            let f = vm.func_ref("test/script", "main");
            vm.start_thread(&mut host, f, None, vec![]);
            vm.run_frame(&mut host, 0);
            let got: Vec<Value> = host.calls.iter().map(|(_, a)| a[0]).collect();
            assert_eq!(got, [first, Value::Undefined]);
        }
    }

    /// The rebuild once ran before the thread was parked: CoD4's stock killcam never ended.
    #[test]
    fn a_waittill_that_rebuilds_the_notify_index_is_still_woken() {
        // 4096 endons, then the `waittill` as the push past the threshold.
        let mut vm = vm_with(
            r#"waiter() { for (i = 0; i < 4096; i++) level endon("never"); level waittill("go"); seen(); }
            notifier() { wait 1; level notify("go"); }"#,
        );
        let mut host = TestHost::default();
        let waiter = vm.func_ref("test/script", "waiter");
        let notifier = vm.func_ref("test/script", "notifier");
        vm.start_thread(&mut host, waiter, None, vec![]);
        vm.start_thread(&mut host, notifier, None, vec![]);
        vm.run_frame(&mut host, 1050);
        assert!(host.called("seen"), "the waiter missed the notify");
    }

    /// A `wait 0` taken between frames waits for the next one.
    #[test]
    fn a_wait_0_between_frames_waits_for_the_next() {
        let mut vm = vm_with(r#"g() { wait 0; seen(); }"#);
        let mut host = TestHost::default();
        let g = vm.func_ref("test/script", "g");
        vm.set_time(1000);
        vm.start_thread(&mut host, g, None, vec![]);
        assert!(host.calls.is_empty(), "the wait 0 ran between frames");
        vm.run_frame(&mut host, 1050);
        assert!(host.called("seen"));
    }

    #[test]
    fn a_spawn_bomb_stops_at_the_frame_cap() {
        let mut vm = vm_with("main() { thread main(); }");
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        assert_eq!(vm.thread_count(), 0);
        assert_eq!(vm.abort_count(), 1);
        assert_eq!(vm.aborts()[0].kind, crate::vm::ErrorKind::StackOverflow);
    }

    #[test]
    fn spawned_threads_share_their_spawners_budget() {
        for src in [
            "main() { for (;;) thread g(); } g() { for (i = 0; i < 150000; i++) {} }",
            "main() { f(); } f() { for (i = 0; i < 100000; i++) thread f(); }",
        ] {
            let mut vm = vm_with(src);
            vm.set_budget(200_000);
            let mut host = TestHost::default();
            let f = vm.func_ref("test/script", "main");
            vm.start_thread(&mut host, f, None, vec![]);
            assert_eq!(vm.thread_count(), 0, "{src}");
            assert_eq!(vm.spent, 200_000, "{src}");
        }
    }

    #[test]
    fn a_pass_stops_at_its_instruction_ceiling() {
        let mut vm = vm_with(
            "main() { level.ran = 0; for (n = 0; n < 200; n++) thread spin(); } \
             spin() { wait 0.05; for (i = 0; i < 20000; i++) {} level.ran++; }",
        );
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        let before = vm.spent;
        vm.run_frame(&mut host, 100);
        let pass = vm.spent - before;
        assert!(pass >= Vm::MAX_PASS_INSTRUCTIONS, "{pass}");
        assert!(pass < Vm::MAX_PASS_INSTRUCTIONS + 1_000_000, "{pass}");
        assert_ne!(level_string(&mut vm, "ran"), "Int(200)");
        // The last thread stepped has ended: the log names the next one due.
        let (text, ..) = vm.error_log.values().next().expect("the cap is logged");
        assert!(text.contains("test/script::spin:1"), "{text}");
        for t in 1..4 {
            vm.run_frame(&mut host, 100 + 50 * t);
        }
        assert_eq!(level_string(&mut vm, "ran"), "Int(200)");
    }

    // Divergences kept on purpose (docs/research/cod11-gsc-language.md §10).

    /// CoD1: `main` is off `self.threads` once `killer`'s notify lands, but the step running its
    /// frames goes on to the `wait 5`; `done()` never runs.
    #[test]
    fn a_thread_killed_by_its_own_endon_mid_step_still_runs_to_its_next_suspend() {
        let mut vm = vm_with(
            r#"main() {
                self endon("die");
                self thread killer();
                sideEffectA();
                sideEffectB();
                wait 5;
                done();
            }
            killer() { self notify("die"); }"#,
        );
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, Some(Target::Entity(EntId(1, 0))), vec![]);

        assert_eq!(vm.thread_count(), 0, "killed by its own endon mid-step");
        assert!(host.called("sideeffecta"));
        assert!(host.called("sideeffectb"));
        assert!(
            !host.called("done"),
            "never resumed past its own wait to reach this"
        );
    }

    /// Retail's stock tdm (cod2-protocol.md 16.6).
    #[test]
    fn cod2_a_thread_killed_by_a_nested_spawn_s_notify_stops_at_once() {
        let mut vm = vm_with(
            r#"main() {
                self endon("die");
                self thread killer();
                sideEffectA();
            }
            killer() { self notify("die"); after(); }"#,
        );
        vm.rules.kill_mid_step = true;
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, Some(Target::Entity(EntId(1, 0))), vec![]);
        assert_eq!(vm.thread_count(), 0);
        assert!(host.called("after"), "the notifier runs on");
        assert!(!host.called("sideeffecta"));
    }

    /// Retail stalls the frame on it for good. The thread counts as no abort.
    #[test]
    fn a_wait_0_spin_ends_the_pass_at_the_cap() {
        let mut vm = vm_with(
            r#"main() { wait 0.05; done(); }
            spin() { wait 0.05; for (;;) wait 0; }"#,
        );
        let mut host = TestHost::default();
        let main = vm.func_ref("test/script", "main");
        let spin = vm.func_ref("test/script", "spin");
        vm.start_thread(&mut host, main, None, vec![]);
        vm.start_thread(&mut host, spin, None, vec![]);
        vm.run_frame(&mut host, 100);
        assert!(!host.called("done"));
        assert_eq!(vm.thread_count(), 2);
        for t in 3..7 {
            vm.run_frame(&mut host, 50 * t);
        }
        assert_eq!(vm.abort_count(), 0);
        let log: Vec<_> = vm.error_log.values().collect();
        let [(text, _, again)] = log[..] else {
            panic!("{log:?}");
        };
        assert!(text.contains("test/script::spin:2"), "{text}");
        assert_eq!(*again, 4);
    }

    #[test]
    fn a_capped_pass_defers_the_threads_still_due() {
        let mut vm = vm_with(
            r#"main() { level.n = 0; for (;;) { wait 0.05; level.n++; } }
            spin() { wait 0.05; for (;;) wait 0; }"#,
        );
        let mut host = TestHost::default();
        let main = vm.func_ref("test/script", "main");
        let spin = vm.func_ref("test/script", "spin");
        vm.start_thread(&mut host, main, None, vec![]);
        vm.start_thread(&mut host, spin, None, vec![]);
        for t in 1..=10 {
            vm.run_frame(&mut host, 50 * t + 50);
        }
        assert_eq!(vm.time(), 550);
        let n = level_string(&mut vm, "n");
        assert!(matches!(n.as_str(), "Int(4)" | "Int(5)"), "{n}");
        assert_eq!(vm.thread_count(), 2);
    }

    /// `probe_startclock`: a `wait 1` from `Callback_StartGameType` at 0 wakes at 1050. A string
    /// waits as the number it spells (cod11-gsc-language.md 9.1.2).
    #[test]
    fn a_wait_counts_from_the_script_clock_and_wakes_after_its_due_frame() {
        for (profile, wait) in [
            (VmProfile::COD1, "1"),
            (VmProfile::COD1, "\"1\""),
            (VmProfile::COD1_15, "\"1\""),
            (VmProfile::COD1_UO, "\"1\""),
        ] {
            let src = format!("main() {{ thread f(); }} f() {{ wait {wait}; done(); }}");
            let mut vm = vm_from(&src, &profile);
            let mut host = TestHost::default();
            let f = vm.func_ref("test/script", "main");
            vm.set_time(5_000);
            vm.call_now(&mut host, f, None, vec![]).unwrap();
            assert_eq!(vm.thread_count(), 1, "f is alive in its wait {wait}");

            vm.run_frame(&mut host, 5_000);
            vm.run_frame(&mut host, 6_000);
            assert!(
                !host.called("done"),
                "wait {wait}: due at 6_000, which runs the frame after"
            );
            vm.run_frame(&mut host, 6_050);
            assert!(host.called("done"), "wait {wait}: due now");
        }
    }

    /// `probe_startclock`'s settle frames, 100 ms apart: 100, 200, 200, 300, 300, then one per 50
    /// ms frame.
    #[test]
    fn a_frame_walks_the_clock_through_each_due_time() {
        let mut vm = vm_with("f() { for (;;) { wait 0.05; tick(); } }");
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "f");
        vm.start_thread(&mut host, f, None, vec![]);
        let mut seen = Vec::new();
        for level in [100, 200, 300, 350, 400] {
            let before = host.calls.len();
            vm.run_frame(&mut host, level);
            seen.extend(std::iter::repeat_n(level, host.calls.len() - before));
        }
        assert_eq!(seen, [100, 200, 200, 300, 300, 350, 400]);
    }

    /// The gap holds 16,777,210 and 9 (16,777,225 masked). A `wait 0.05` due on the target itself
    /// runs the frame after.
    #[test]
    fn the_wrap_frame_strands_the_threads_due_in_its_gap() {
        const WRAP: i32 = 1 << 24;
        let mut vm = vm_with(
            "a() { wait 0.01; gap(); } b() { wait 0.025; gap(); } \
             c() { wait 0.05; tick(); wait 0.05; tick(); }",
        );
        let mut host = TestHost::default();
        vm.set_time(WRAP - 16);
        assert_eq!(vm.time(), WRAP - 16);
        for name in ["a", "b", "c"] {
            let f = vm.func_ref("test/script", name);
            vm.start_thread(&mut host, f, None, vec![]);
        }
        let count = |host: &TestHost, n: &str| host.calls.iter().filter(|(c, _)| c == n).count();
        vm.run_frame(&mut host, WRAP + 34);
        assert_eq!(vm.time(), 34);
        assert_eq!((count(&host, "gap"), count(&host, "tick")), (0, 0));
        for level in [WRAP + 84, WRAP + 134, WRAP + 184] {
            vm.run_frame(&mut host, level);
        }
        assert_eq!(
            count(&host, "gap"),
            0,
            "stranded until the clock comes round"
        );
        assert_eq!(count(&host, "tick"), 2);
        // Each runs when a walk next crosses its due time: 16,777,210 at the
        // end of this turn, 9 only once the clock has wrapped again.
        vm.run_frame(&mut host, 2 * WRAP - 1);
        assert_eq!(count(&host, "gap"), 1);
        vm.run_frame(&mut host, 2 * WRAP + 5);
        assert_eq!(count(&host, "gap"), 1);
        vm.run_frame(&mut host, 2 * WRAP + 55);
        assert_eq!(count(&host, "gap"), 2);
    }

    /// `wait` refuses what retail's opcode refuses: a negative wait, one of 16777 s or more, past
    /// what the 24-bit clock holds, and on CoD2 a string (cod11-gsc-language.md 9.1.2).
    #[test]
    fn wait_refuses_negative_and_overlong_waits() {
        for (profile, src, msg) in [
            (
                VmProfile::COD1,
                "main() { wait -0.5; }",
                "negative wait of -0.5 is not allowed",
            ),
            (
                VmProfile::COD1,
                "main() { wait 16777; }",
                "wait of 16777 seconds is too long",
            ),
            (
                VmProfile::COD2,
                "main() { wait \"0.5\"; }",
                "cannot cast string to float",
            ),
        ] {
            let mut vm = vm_from(src, &profile);
            let mut host = TestHost::default();
            let f = vm.func_ref("test/script", "main");
            vm.start_thread(&mut host, f, None, vec![]);
            assert_eq!(vm.aborts().len(), 1, "{src}");
            assert_eq!(vm.aborts()[0].kind, ErrorKind::Custom(msg.into()));
        }
        let mut vm = vm_with("main() { wait 16776.999; done(); }");
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        assert!(vm.aborts().is_empty());
        assert_eq!(vm.thread_count(), 1);
    }

    /// `spawnkiller` runs `killed` on its own receiver, `again` re-enters itself through `bomb`,
    /// `spawnmissing` names a function nothing installed.
    #[derive(Default)]
    struct SpawnHost(TestHost);

    impl Host for SpawnHost {
        fn builtin(
            &mut self,
            cx: &mut Cx,
            name: Atom,
            recv: Option<Target>,
            _args: &[Value],
        ) -> Result<Value, ErrorKind> {
            match cx.resolve_folded(name) {
                "spawnkiller" => {
                    let f = cx.func_ref("test/script", "killed");
                    cx.spawn(f, recv, vec![]);
                    Ok(Value::Undefined)
                }
                "again" => {
                    let f = cx.func_ref("test/script", "bomb");
                    cx.spawn(f, recv, vec![]);
                    Ok(Value::Undefined)
                }
                "spawnmissing" => {
                    let f = cx.func_ref("test/script", "nosuchthing");
                    cx.spawn(f, recv, vec![]);
                    Ok(Value::Undefined)
                }
                "spawnkillerthen" => {
                    let f = cx.func_ref("test/script", "killed");
                    cx.spawn_then(f, recv, vec![], 1);
                    let f = cx.func_ref("test/script", "nosuchthing");
                    cx.spawn_then(f, recv, vec![], 2);
                    Ok(Value::Undefined)
                }
                "spawnchain" => {
                    let f = cx.func_ref("test/script", "step");
                    cx.spawn_then(f, recv, vec![Value::Int(1)], 10);
                    let f = cx.func_ref("test/script", "step");
                    cx.spawn(f, recv, vec![Value::Int(9)]);
                    Ok(Value::Undefined)
                }
                _ => Err(ErrorKind::MissingBuiltin(name)),
            }
        }

        /// Appends `<token>:<level.state>` to `level.returned`. A token of
        /// 10 or 11 chains one more `step` with the next token, up to 12.
        fn spawn_returned(&mut self, cx: &mut Cx, token: u32) {
            if (10..12).contains(&token) {
                let f = cx.func_ref("test/script", "step");
                let (n, level) = (token as i32 - 8, cx.level());
                cx.spawn_then(f, Some(level), vec![Value::Int(n)], token + 1);
            }
            let Target::Struct(level) = cx.level() else {
                unreachable!()
            };
            let (state, returned) = (cx.intern_folded("state"), cx.intern_folded("returned"));
            let render = |cx: &mut Cx, v| match v {
                Value::String(a) => cx.resolve(a).to_string(),
                _ => String::new(),
            };
            let now = cx.get_field(level, state);
            let now = render(cx, now);
            let so_far = cx.get_field(level, returned);
            let so_far = render(cx, so_far);
            let text = cx.intern_exact(&format!("{so_far}{token}:{now} "));
            cx.set_field(level, returned, Value::String(text));
        }

        fn get_field(&mut self, cx: &mut Cx, ent: EntId, field: Atom) -> Value {
            self.0.get_field(cx, ent, field)
        }

        fn set_field(
            &mut self,
            cx: &mut Cx,
            ent: EntId,
            field: Atom,
            value: Value,
        ) -> Result<(), ErrorKind> {
            self.0.set_field(cx, ent, field, value)
        }

        fn roots(&self, out: &mut Vec<Value>) {
            self.0.roots(out);
        }
    }

    /// Reads `level.<name>` back as a string.
    fn level_string(vm: &mut Vm, name: &str) -> String {
        let level = vm.level_id();
        vm.with_cx(|cx| {
            let f = cx.intern_folded(name);
            match cx.get_field(level, f) {
                Value::String(a) => cx.resolve(a).to_string(),
                other => format!("{other:?}"),
            }
        })
    }

    /// Stock `Callback_PlayerDamage` reads `self.sessionstate` right after `finishPlayerDamage`,
    /// which ran `CodeCallback_PlayerKilled`.
    #[test]
    fn a_thread_a_builtin_spawns_runs_before_the_builtin_returns_to_its_caller() {
        let mut vm = vm_with(
            r#"main() { level spawnkiller(); level.seen = level.state; }
               killed() { self.state = "dead"; wait 1; self.state = "buried"; }"#,
        );
        let mut host = SpawnHost::default();
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(level_string(&mut vm, "seen"), "dead");
        assert_eq!(level_string(&mut vm, "state"), "dead");
        vm.run_frame(&mut host, 1050);
        assert_eq!(level_string(&mut vm, "state"), "buried");
    }

    #[test]
    fn spawn_then_returns_to_the_host_after_its_thread_and_before_the_caller() {
        let mut vm = vm_with(
            r#"main() { level spawnkillerthen(); level.seen = level.returned; }
               killed() { self.state = "dead"; wait 1; self.state = "buried"; }"#,
        );
        let mut host = SpawnHost::default();
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(level_string(&mut vm, "seen"), "1:dead 2:dead ");
        assert_eq!(vm.aborts().len(), 1, "the missing function is recorded");
    }

    /// The loop shape of `G_RadiusDamage`, one damage callback per pass.
    #[test]
    fn a_spawn_from_the_hook_runs_before_the_rest_of_the_queue() {
        let mut vm = vm_with(
            r#"main() { level.state = ""; level spawnchain(); level.seen = level.state; }
               step(n) { self.state = self.state + n; wait 1; }"#,
        );
        let mut host = SpawnHost::default();
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(level_string(&mut vm, "seen"), "1239");
    }

    #[test]
    fn a_builtin_spawn_bomb_stops_at_the_frame_cap() {
        let mut vm = vm_with("main() { level again(); } bomb() { level again(); }");
        let mut host = SpawnHost::default();
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(vm.thread_count(), 0);
        assert_eq!(vm.abort_count(), 1);
        assert_eq!(vm.aborts()[0].kind, crate::vm::ErrorKind::StackOverflow);
    }

    #[test]
    fn a_builtin_spawn_of_an_uninstalled_function_is_recorded_not_a_panic() {
        let mut vm = vm_with(r#"main() { level spawnmissing(); level.seen = "ran on"; }"#);
        let mut host = SpawnHost::default();
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(vm.aborts().len(), 1);
        let described = vm.describe(&vm.aborts()[0]);
        assert!(described.contains("nosuchthing"), "{described}");
        assert_eq!(level_string(&mut vm, "seen"), "ran on");
    }

    #[test]
    fn cod4_scales_vectors_both_ways() {
        let mut vm = vm_from(
            r#"main() { v = (2, 4, 8); level.a = 2 * v; level.b = v * 0.5; level.c = v / 2; level.d = 3 / 2; level.e = v * (1, 0, 2); }
            bad() { v = (1, 0, 1); level.f = (1, 2, 3) / v; }"#,
            &VmProfile::COD4,
        );
        let mut host = TestHost::default();
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(vm.abort_count(), 0);
        assert_eq!(level_string(&mut vm, "a"), "Vector([4.0, 8.0, 16.0])");
        assert_eq!(level_string(&mut vm, "b"), "Vector([1.0, 2.0, 4.0])");
        assert_eq!(level_string(&mut vm, "c"), "Vector([1.0, 2.0, 4.0])");
        assert_eq!(level_string(&mut vm, "d"), "Float(1.5)");
        assert_eq!(level_string(&mut vm, "e"), "Vector([2.0, 0.0, 16.0])");
        let bad = vm.func_ref("test/script", "bad");
        vm.start_thread(&mut host, bad, None, vec![]);
        assert_eq!(vm.abort_count(), 1);
    }

    #[test]
    fn cod4_shifts_and_profile_statements() {
        let mut vm = vm_from(
            r#"main() { prof_begin("x"); level.a = 1 << 2 + 1; level.b = -16 >> 2; level.c = 1 < 1 << 1; prof_end("x"); }"#,
            &VmProfile::COD4,
        );
        let mut host = TestHost::default();
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(vm.abort_count(), 0);
        assert_eq!(level_string(&mut vm, "a"), "Int(8)");
        assert_eq!(level_string(&mut vm, "b"), "Int(-4)");
        assert_eq!(level_string(&mut vm, "c"), "Int(1)");
        assert!(host.calls.is_empty(), "{:?}", host.calls);
    }

    /// CoD2 divides two ints as floats (`Scr_EvalDivide`, Mac 0x9012c);
    /// CoD1 truncates.
    #[test]
    fn cod2_divides_ints_as_floats() {
        let src = r#"main() { level.q = 1500 / 1000; level.r = 7; level.r /= 2; }"#;
        let mut host = TestHost::default();
        let mut vm = vm_from(src, &VmProfile::COD2);
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(level_string(&mut vm, "q"), "Float(1.5)");
        assert_eq!(level_string(&mut vm, "r"), "Float(3.5)");
        let mut vm = vm_with(src);
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(level_string(&mut vm, "q"), "Int(1)");
    }

    /// `Scr_EvalMultiply` (cod2_lnxded 0x807e290): retail's server died on
    /// `anglesToForward(a) * 200` (cod2-protocol.md 16.5). CoD1's VM scales.
    #[test]
    fn cod2_refuses_a_vector_times_a_number() {
        let src = r#"main() { level.n = 2 * 1.5; v = (1, 2, 3); level.v = v * 2; }"#;
        let mut host = TestHost::default();
        let mut vm = vm_from(src, &VmProfile::COD2);
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(level_string(&mut vm, "n"), "Float(3.0)");
        assert_ne!(level_string(&mut vm, "v"), "Vector([2.0, 4.0, 6.0])");
        assert_eq!(vm.aborts().len(), 1);
        let mut vm = vm_with(src);
        let main = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, main, None, vec![]);
        assert_eq!(level_string(&mut vm, "v"), "Vector([2.0, 4.0, 6.0])");
    }

    /// `probe_c2a` on retail `cod2_lnxded` (cod2-gsc-diff.md 3.2).
    #[test]
    fn waittillframeend_runs_behind_the_frame_s_wait_0s() {
        let mut vm = vm_from(
            r#"main() {
                wait 0.05;
                mark("t0");
                thread fe("fe1");
                thread w0("w0a");
                thread fe("fe2");
                thread w05("w05");
                thread waiter();
                thread w0("w0b");
                level notify("go");
                mark("main_after_spawns");
                waittillframeend;
                mark("main_after_fe");
                wait 0.05;
                mark("next_frame");
            }
            fe(n) { mark(n + "_start"); waittillframeend; mark(n + "_end"); thread fe_nested(n); }
            fe_nested(n) { waittillframeend; mark(n + "_nested_end"); }
            w0(n) { mark(n + "_start"); wait 0; mark(n + "_end"); }
            w05(n) { wait 0.05; mark(n + "_end"); }
            waiter() { mark("waiter_start"); level waittill("go"); mark("waiter_woke"); waittillframeend; mark("waiter_fe"); }"#,
            &VmProfile::COD2,
        );
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        vm.run_frame(&mut host, 100);
        assert_eq!(
            host.marks(&vm),
            [
                "t0",
                "fe1_start",
                "w0a_start",
                "fe2_start",
                "waiter_start",
                "w0b_start",
                "main_after_spawns",
                "waiter_woke",
                "w0b_end",
                "w0a_end",
                "fe1_end",
                "fe2_end",
                "main_after_fe",
                "waiter_fe",
                "fe1_nested_end",
                "fe2_nested_end",
            ]
        );
        host.calls.clear();
        vm.run_frame(&mut host, 150);
        assert_eq!(host.marks(&vm), ["next_frame", "w05_end"]);
    }

    /// `probe_c2n`: a `wait 0` a frame-end waiter takes resumes ahead of
    /// the frame-end waiters still queued.
    #[test]
    fn a_wait_0_inside_the_frame_end_list_runs_before_the_rest_of_it() {
        let mut vm = vm_from(
            r#"main() { wait 0.05; thread fe1(); thread fe2(); mark("main_spawned"); }
            fe1() { waittillframeend; mark("fe1_end"); wait 0; mark("fe1_w0_end"); }
            fe2() { waittillframeend; mark("fe2_end"); }"#,
            &VmProfile::COD2,
        );
        let mut host = TestHost::default();
        let f = vm.func_ref("test/script", "main");
        vm.start_thread(&mut host, f, None, vec![]);
        vm.run_frame(&mut host, 100);
        assert_eq!(
            host.marks(&vm),
            ["main_spawned", "fe1_end", "fe1_w0_end", "fe2_end"]
        );
    }
}
