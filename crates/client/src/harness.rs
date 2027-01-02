//! The live tests' and the CoD2 census's harness: a client thread and an
//! in-process server on one `sim` clock (`run_held`, `serve`), and the cap on
//! live servers at once (`live_slot`). The soaks share only the clock reads.

use std::time::{Duration, Instant};

/// How long a test waits for a name lookup or a process: on GitHub's Windows machine the
/// software renderer's tests have kept a lookup's thread waiting for over 20 s.
#[cfg(test)]
pub(crate) const HELPER_WAIT: Duration = Duration::from_secs(120);

/// How many live CoD4 servers this binary runs at once, each up to 0.8 GB at
/// the peak (docs/dev/testing.md, "CoD4 live tests").
#[cfg(test)]
fn live_slots() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("VCOD_LIVE_SLOTS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(5)
            .max(1)
    })
}

#[cfg(test)]
static LIVE: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

#[cfg(test)]
thread_local! {
    /// This thread holds a slot: a test's second server rides its first's.
    static HOLDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A slot of [`live_slots`], released on drop.
#[cfg(test)]
pub(crate) struct LiveSlot(bool);

/// Waits for a free slot before a test builds a live server. Take it before the
/// sim clock starts: a wait inside one would trip its stall asserts.
#[cfg(test)]
pub(crate) fn live_slot() -> LiveSlot {
    if HOLDS.get() {
        return LiveSlot(false);
    }
    let mut n = LIVE.0.lock().unwrap_or_else(|e| e.into_inner());
    while *n >= live_slots() {
        n = LIVE.1.wait(n).unwrap_or_else(|e| e.into_inner());
    }
    *n += 1;
    HOLDS.set(true);
    LiveSlot(true)
}

#[cfg(test)]
impl Drop for LiveSlot {
    fn drop(&mut self) {
        if self.0 {
            // The session's freed heap goes back before the next one's
            // comes: glibc keeps it, 2 GB by the run's end.
            vcod_common::laps::trim_heap();
            HOLDS.set(false);
            *LIVE.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
            LIVE.1.notify_one();
        }
    }
}

/// Held by a test whose client loads a whole level itself, about 1.2 GB
/// at the peak, where the others share `crash_world`: one at a time.
/// Taken before [`live_slot`].
#[cfg(test)]
pub(crate) fn level_load() -> std::sync::MutexGuard<'static, ()> {
    static LEVEL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LEVEL.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) use crate::frame_clock::wall as clk_now;

/// Sleeps on this thread's `sim` clock, else the wall clock.
pub(crate) fn clk_sleep(d: Duration) {
    if sim::sleep(d) {
        return;
    }
    std::thread::sleep(d);
}

/// [`Instant::elapsed`] on [`clk_now`].
pub(crate) fn since(t: Instant) -> Duration {
    clk_now().saturating_duration_since(t)
}

/// `root`'s `dirs`, the install's own.
#[cfg(test)]
pub(crate) fn link_dirs(install: &std::path::Path, root: &std::path::Path, dirs: &[&str]) {
    for d in dirs {
        #[cfg(unix)]
        std::os::unix::fs::symlink(install.join(d), root.join(d)).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(install.join(d), root.join(d)).unwrap();
    }
}

/// `root/main` with links to `install`'s stock iwds alone: a server would offer any other one it
/// holds as a download.
#[cfg(test)]
pub(crate) fn link_stock_iwds(install: &std::path::Path, root: &std::path::Path) {
    let main = install.join("main");
    std::fs::create_dir(root.join("main")).unwrap();
    for file in std::fs::read_dir(&main).unwrap().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let stem = name.strip_suffix(".iwd");
        if stem.is_some_and(|s| vcod_common::pk3::is_stock_iwd(&format!("main/{s}"))) {
            link_dirs(&main, &root.join("main"), &[&name]);
        }
    }
}

/// What [`serve`] runs a game's in-process server through.
pub(crate) trait Held {
    /// Ahead of a turn's packets.
    fn turn(&mut self) {}
    fn frame(&mut self, at: Instant);
    fn frame_ms(&self) -> u64;
    fn handle_packet(&mut self, from: std::net::SocketAddr, pkt: &[u8], now: Instant);
    fn take_outgoing(&mut self) -> Vec<(std::net::SocketAddr, Vec<u8>)>;
}

#[cfg(test)]
impl Held for vcod_server::cod4::Cod4Server {
    fn turn(&mut self) {
        // The bots' graph lands on the frame that asks for it, not
        // when a build thread is done.
        if let Some(b) = self.bots_mut() {
            b.wait_for_graph();
        }
    }

    fn frame(&mut self, at: Instant) {
        self.tick_frames(at, 1);
    }

    fn frame_ms(&self) -> u64 {
        vcod_server::cod4::Cod4Server::frame_ms(self) as u64
    }

    fn handle_packet(&mut self, from: std::net::SocketAddr, pkt: &[u8], now: Instant) {
        vcod_server::cod4::Cod4Server::handle_packet(self, from, pkt, now);
    }

    fn take_outgoing(&mut self) -> Vec<(std::net::SocketAddr, Vec<u8>)> {
        vcod_server::cod4::Cod4Server::take_outgoing(self)
    }
}

impl Held for vcod_server::cod2::Cod2Server {
    fn turn(&mut self) {
        if let Some(b) = self.bots_mut() {
            b.wait_for_graph();
        }
    }

    /// The binary's frame: `Cbuf_Execute`, then `SV_Frame`.
    fn frame(&mut self, at: Instant) {
        self.drain_console();
        self.tick_frames(at, 1);
    }

    fn frame_ms(&self) -> u64 {
        vcod_server::cod2::FRAME_MS as u64
    }

    fn handle_packet(&mut self, from: std::net::SocketAddr, pkt: &[u8], now: Instant) {
        vcod_server::cod2::Cod2Server::handle_packet(self, from, pkt, now);
    }

    fn take_outgoing(&mut self) -> Vec<(std::net::SocketAddr, Vec<u8>)> {
        vcod_server::cod2::Cod2Server::take_outgoing(self)
    }
}

/// An in-process server's loop under `client`: each turn reads the packets sent (stamped
/// with their send time), runs every frame due by `clock` and sends its packets. `tick`
/// runs ahead of each frame; once it returns false the server goes quiet for good.
pub(crate) fn serve<S: Held, T>(
    sv: &mut S,
    sock: &std::net::UdpSocket,
    clock: &sim::Clock,
    client: &std::thread::JoinHandle<T>,
    tick: impl FnMut(&mut S, Instant, &mut Instant) -> bool,
) {
    serve_until(sv, sock, clock, || client.is_finished(), tick);
}

/// [`serve`] until `finished`.
pub(crate) fn serve_until<S: Held>(
    sv: &mut S,
    sock: &std::net::UdpSocket,
    clock: &sim::Clock,
    finished: impl Fn() -> bool,
    mut tick: impl FnMut(&mut S, Instant, &mut Instant) -> bool,
) {
    vcod_server::nav::testing::keep_graphs();
    let mut buf = [0u8; 4096];
    let mut quiet = false;
    let mut next = clock.now();
    let mut heard = next;
    while let Some(until) = clock.turn(&finished) {
        sv.turn();
        // What the client sent before it moved the clock.
        vcod_common::testing::loopback_delivered();
        if !quiet {
            vcod_common::net::recv_each(sock, &mut buf, |d, from| {
                sv.handle_packet(from, d, heard);
            });
        }
        while !quiet && next <= until {
            let at = next;
            if !tick(sv, at, &mut next) {
                quiet = true;
                break;
            }
            sv.frame(at);
            next += Duration::from_millis(sv.frame_ms());
            for (to, p) in sv.take_outgoing() {
                let _ = sock.send_to(&p, to);
            }
        }
        // The connectionless answers the packets queued.
        for (to, p) in sv.take_outgoing().into_iter().filter(|_| !quiet) {
            let _ = sock.send_to(&p, to);
        }
        heard = until;
        vcod_common::testing::loopback_delivered();
        clock.served(until);
    }
}

/// `client` against `sv` on one fresh [`sim`] clock: frames and packets land on
/// the same times run to run whatever the wall does. `tick` is [`serve`]'s.
pub(crate) fn run_held<S: Held, T: Send + 'static>(
    sv: &mut S,
    client: impl FnOnce(std::net::SocketAddr) -> T + Send + 'static,
    tick: impl FnMut(&mut S, Instant, &mut Instant) -> bool,
) -> T {
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    let addr = sock.local_addr().unwrap();
    let clock = sim::Clock::new();
    let handle = sim::spawn(&clock, move || client(addr));
    serve(sv, &sock, &clock, &handle, tick);
    handle.join().unwrap()
}

/// The clock a live test's client and server share. Only the client's sleeps
/// ([`clk_sleep`]) move it, and each waits until [`serve`] has caught up, so the two run
/// in lockstep. A client wait that does not sleep on it fails after [`STALL`].
pub(crate) mod sim {
    use std::cell::RefCell;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    /// The wall time the client may leave the clock still.
    pub(crate) const STALL: Duration = Duration::from_secs(600);

    #[derive(Clone)]
    pub(crate) struct Clock(Arc<(Mutex<State>, Condvar)>);

    struct State {
        now: Instant,
        /// What the server has run up to.
        served: Instant,
    }

    thread_local! {
        static CLOCK: RefCell<Option<Clock>> = const { RefCell::new(None) };
    }

    impl Clock {
        pub(crate) fn new() -> Clock {
            let t = Instant::now();
            let st = State { now: t, served: t };
            Clock(Arc::new((Mutex::new(st), Condvar::new())))
        }

        pub(crate) fn now(&self) -> Instant {
            self.0.0.lock().unwrap().now
        }

        /// Moves the clock on by `d` and waits for the server to catch
        /// up to it.
        fn sleep(&self, d: Duration) {
            let (m, cv) = &*self.0;
            let mut st = m.lock().unwrap();
            st.now += d;
            cv.notify_all();
            let want = st.now;
            let real = Instant::now();
            while st.served < want {
                assert!(
                    real.elapsed() < Duration::from_secs(60),
                    "the server stopped serving the clock"
                );
                st = cv.wait_timeout(st, Duration::from_millis(100)).unwrap().0;
            }
        }

        /// The server's turn: waits for the client to move the clock,
        /// and returns the time to run up to, or `None` once
        /// `finished` says the client is done.
        pub(crate) fn turn(&self, finished: impl Fn() -> bool) -> Option<Instant> {
            let (m, cv) = &*self.0;
            let mut st = m.lock().unwrap();
            let real = Instant::now();
            while st.served >= st.now {
                if finished() {
                    return None;
                }
                assert!(
                    real.elapsed() < STALL,
                    "the client left the clock still for {STALL:?}: a wait that does not sleep on it"
                );
                st = cv.wait_timeout(st, Duration::from_millis(50)).unwrap().0;
            }
            Some(st.now)
        }

        /// The machine stands still for `d`: the clock goes on, no side runs.
        #[cfg(test)]
        pub(crate) fn stand_still(&self, d: Duration) {
            self.0.0.lock().unwrap().now += d;
        }

        /// The server has run up to `t`.
        pub(crate) fn served(&self, t: Instant) {
            let (m, cv) = &*self.0;
            let mut st = m.lock().unwrap();
            st.served = st.served.max(t);
            cv.notify_all();
        }
    }

    pub(crate) fn spawn<T: Send + 'static>(
        clock: &Clock,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> std::thread::JoinHandle<T> {
        let c = clock.clone();
        std::thread::spawn(move || {
            install(Some(c));
            f()
        })
    }

    /// Puts this thread on `clock` (`None`: back on the wall), the
    /// join's waits and deadlines too, a frame a wait as a client
    /// reads its packets once a frame.
    pub(crate) fn install(clock: Option<Clock>) {
        CLOCK.with(|x| *x.borrow_mut() = clock);
        vcod_common::net::thread_clock::set(super::clk_now, |_| {
            super::clk_sleep(Duration::from_millis(16))
        });
    }

    /// This thread's clock, for a thread it starts to run on too.
    pub(crate) fn current() -> Option<Clock> {
        CLOCK.with(|c| c.borrow().clone())
    }

    /// This thread's clock, if it runs on one.
    pub(crate) fn now() -> Option<Instant> {
        CLOCK.with(|c| c.borrow().as_ref().map(Clock::now))
    }

    pub(crate) fn sleep(d: Duration) -> bool {
        CLOCK.with(|c| c.borrow().as_ref().map(|c| c.sleep(d)).is_some())
    }
}
