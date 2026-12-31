//! What retail's `svs` and `sv` hold that no game module reads by its own
//! layout; each `Engine<G>` has one as its `core`, `C` being the game's client
//! slot.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::rc::Rc;
use vcod_common::net::huffman::Huffman;
use vcod_common::net::wire::Transport;

type NetSend = Box<dyn FnMut(SocketAddr, &[u8])>;

/// What a command that blocks the frame loop sends through and waits on:
/// `NET_OutOfBandPrint` at once, and `NET_Sleep(ms)` (cod2_lnxded
/// 0x80d5cc4: a `select` on the socket, so a packet ends it early).
pub struct NetNow {
    pub send: NetSend,
    pub sleep: Box<dyn FnMut(std::time::Duration)>,
}

pub struct EngineCore<C> {
    /// The wire's transport: version, netchan framing, codec, paks. CoD1
    /// keeps it in step with its `Cod1Wire` (`Server::set_protocol`).
    pub transport: &'static Transport,
    pub huff: Huffman,
    /// The datagrams this frame or packet produced, drained by the binary.
    pub outbox: Vec<(SocketAddr, Vec<u8>)>,
    /// The socket and the wait `SV_SpawnServer` uses mid-command; without
    /// it (a test) its OOB lines wait in the `outbox`.
    pub net_now: Option<NetNow>,
    /// The process's `rand()` stream: the challenges, the checksum feed and every draw the
    /// game borrows. CoD1's is glibc's, shared with its game host (map-cycle doc 4.8.1);
    /// CoD2's and CoD4's keep vcod's xorshift until a level's own is up.
    pub rng: LibcRand,
    /// `checksumFeed`, drawn at each spawn and sent in the gamestate.
    pub checksum_feed: i32,
    /// The configstring table: the game's writes as the engine sends them.
    pub configstrings: Vec<String>,
    /// The table as the clients last heard it, which is what a mid-level
    /// change is diffed against. Re-synced wherever a client is handed the
    /// whole table again.
    pub sent_configstrings: Vec<String>,
    /// The client slots, `sv_maxclients` of them; `None` is `CS_FREE`.
    pub clients: Vec<Option<C>>,
    /// Console lines waiting for `Cbuf_Execute`, drained by each server's
    /// `drain_console` (docs/research/cod11-map-cycle.md section 5.2).
    pub console: VecDeque<String>,
    /// `Cmd_Argv(1)` of the last line tokenized: the challenge of the status
    /// CoD1 and CoD2 push to their masters.
    pub argv1: String,
    /// The lines an `exec` or a `vstr` put ahead of the rest of the buffer
    /// (`Cbuf_InsertText`), until the line that did returns.
    pub inserted: Vec<String>,
    /// The frames the rest of the buffer still waits for a `wait`.
    pub console_waits: u32,
    /// The `exec`s and `vstr`s this drain has run ([`Self::over_execs`]).
    pub execs: u32,
    pub challenges: super::challenge::Challenges,
    /// The `getinfo`, `getstatus` and `getchallenge` limiter.
    pub limiter: super::ratelimit::RateLimiter,
    /// `ban.txt` and the stand-ins for the authorize server's list.
    pub bans: super::bans::BanFile,
    /// The heartbeat's masters; each game starts from its own list.
    pub masters: crate::master::Masters,
    /// `NET_StringToAdr` for the masters; a test swaps in its own.
    pub resolver: crate::master::Resolver,
    /// `rconPassword`'s attempts limiter.
    pub rcon: crate::rcon::Rcon,
    /// The game clock, `level.time` and every snapshot's `serverTime`. CoD1
    /// 1.1 and CoD2 step it one frame a tick; 1.5 advances it by
    /// `timescale` and keeps `svs.time` apart (`Server::svs_time_ms`).
    pub sv_time_ms: i32,
    /// The other times kept past a level.
    pub run: Run,
    /// A `quit` ran, or a failure no level survives: the flatline is in the
    /// outbox and the binary exits once it has flushed it.
    pub quit: bool,
    /// The load failure that left no level and no map to go back to
    /// ([`super::rotation::Loads`]): the loop ends the process on it.
    pub fatal: Option<anyhow::Error>,
    /// The map loads that worked and failed (`engine::rotation`).
    pub loads: super::rotation::Loads,
    /// The log said that `sv_maxRate` holds players' snapshots back.
    pub rate_cap_told: bool,
    /// The panics the boundaries caught (`engine::contain`).
    pub panics: super::contain::Panics,
}

/// Times on [`EngineCore::sv_time_ms`]' clock that outlive a level, gone
/// together when it starts again ([`EngineCore::restart_clock`]).
#[derive(Default)]
pub struct Run {
    /// How far 1.5's `svs.time` runs ahead of the game clock: the frames
    /// a `timescale` under 1 held the game still (cod15-protocol-diff.md,
    /// section 12). Always 0 on the other games.
    pub paused_ms: i32,
    /// The temporary bans, stamped on each game's clock (1.5's `tempBan*`
    /// table, 0x83ccd84, on the game clock).
    pub temp_bans: super::bans::TempBans,
    /// `sv.start_frameTime`: `svs.time` past the frames the last spawn or
    /// restart ran ([`EngineCore::restarted`]).
    restart_frame: Option<i32>,
}

/// How many `exec`s and `vstr`s one drain of the console runs, whatever their
/// nesting. Retail has no limit: a config that execs itself hangs it.
pub const MAX_EXECS: u32 = 64;

impl<C> EngineCore<C> {
    /// A spawn or an in-place restart is done, its spawn frames run.
    pub fn restarted(&mut self) {
        self.run.restart_frame = Some(self.sv_time_ms.wrapping_add(self.run.paused_ms));
    }

    /// Whether the level spawned or restarted in this frame: another in-place
    /// restart does nothing (cod11-map-cycle.md 4, cod2-map-cycle.md 1.2,
    /// cod4-map-cycle.md 2).
    pub fn restarted_this_frame(&self) -> bool {
        self.run.restart_frame == Some(self.sv_time_ms.wrapping_add(self.run.paused_ms))
    }

    /// Opens a frame's drain of [`Self::console`]: false while a `wait` holds it.
    pub fn open_drain(&mut self) -> bool {
        self.execs = 0;
        self.console_waits = self.console_waits.saturating_sub(1);
        self.console_waits == 0
    }

    /// Counts an `exec` or `vstr`, `what`, of this drain. Past
    /// [`MAX_EXECS`] it may not run, and the line to print comes back:
    /// empty after the first.
    pub fn over_execs(&mut self, what: &str) -> Option<String> {
        self.execs = self.execs.saturating_add(1);
        match self.execs.cmp(&(MAX_EXECS + 1)) {
            std::cmp::Ordering::Less => None,
            std::cmp::Ordering::Equal => Some(format!(
                "{what}: skipped, over {MAX_EXECS} exec and vstr commands at once\n"
            )),
            std::cmp::Ordering::Greater => Some(String::new()),
        }
    }

    /// `svs.time` back to 0, as `SV_Shutdown`'s cleared `svs` leaves it.
    pub(super) fn restart_clock(&mut self) {
        self.sv_time_ms = 0;
        self.run = Run::default();
        self.masters.restart_clock();
    }

    pub fn new(
        transport: &'static Transport,
        max_clients: usize,
        seed: u64,
        masters: crate::master::Masters,
    ) -> Self {
        EngineCore {
            transport,
            huff: Huffman::new(),
            outbox: Vec::new(),
            net_now: None,
            rng: LibcRand::xorshift(seed),
            checksum_feed: 0,
            configstrings: Vec::new(),
            sent_configstrings: Vec::new(),
            clients: (0..max_clients).map(|_| None).collect(),
            console: VecDeque::new(),
            argv1: String::new(),
            inserted: Vec::new(),
            console_waits: 0,
            execs: 0,
            challenges: Default::default(),
            limiter: Default::default(),
            bans: Default::default(),
            masters,
            resolver: crate::master::resolve,
            rcon: Default::default(),
            sv_time_ms: 0,
            run: Default::default(),
            quit: false,
            fatal: None,
            loads: Default::default(),
            rate_cap_told: false,
            panics: Default::default(),
        }
    }
}

/// One `rand()` draw off `rng`: xorshift64*'s top 31 bits, 0..2^31 like
/// glibc's, so `(rand() << 16) ^ rand()` wraps into the sign bit and the
/// challenges come out signed like retail's.
pub fn rand_from(rng: &mut u64) -> i32 {
    (vcod_common::rng::xorshift(rng) >> 33) as i32
}

/// A libc `rand()` stream as a handle: [`LibcRand::share`] hands out the same
/// stream, as retail's game module calls its engine's libc. CoD1's is glibc's
/// (`vcod_common::rng::GlibcRand`), the xorshift variant vcod's own.
#[derive(Debug)]
pub struct LibcRand(Rc<RefCell<Stream>>);

#[derive(Clone, Debug, PartialEq)]
enum Stream {
    Glibc(vcod_common::rng::GlibcRand),
    Xorshift(u64),
}

impl LibcRand {
    /// glibc's generator after `srand(seed)`.
    pub fn glibc(seed: u32) -> Self {
        Self::of(Stream::Glibc(vcod_common::rng::GlibcRand::new(seed)))
    }

    /// vcod's xorshift64* from `state`, which must not be 0 (the state
    /// xorshift never leaves).
    pub fn xorshift(state: u64) -> Self {
        Self::of(Stream::Xorshift(state))
    }

    fn of(s: Stream) -> Self {
        LibcRand(Rc::new(RefCell::new(s)))
    }

    /// Another handle on the same stream.
    pub fn share(&self) -> Self {
        LibcRand(Rc::clone(&self.0))
    }

    /// A new stream that draws what this one would from here on.
    pub fn fork(&self) -> Self {
        Self::of(self.0.borrow().clone())
    }

    /// `rand()`: `0..2^31`.
    pub fn rand(&mut self) -> i32 {
        match &mut *self.0.borrow_mut() {
            Stream::Glibc(g) => g.next_u31() as i32,
            Stream::Xorshift(s) => rand_from(s),
        }
    }

    /// A uniform draw in `[0, 1)`: one `rand()` over 2^31 on glibc's
    /// stream, the whole xorshift word on vcod's
    /// ([`crate::game::host::rand_unit`]).
    pub fn unit(&mut self) -> f32 {
        match &mut *self.0.borrow_mut() {
            Stream::Glibc(g) => {
                let u = f64::from(g.next_u31()) / 2_147_483_648.0;
                // Above 2^31 - 64 the quotient rounds to 1 as f32.
                (u as f32).min(f32::from_bits(0x3f7f_ffff))
            }
            Stream::Xorshift(s) => crate::game::host::rand_unit(s),
        }
    }

    /// `srand(seed)`: glibc's takes the low 32 bits; the xorshift stream
    /// restarts at `seed | 1`.
    pub fn srand(&mut self, seed: u64) {
        let mut s = self.0.borrow_mut();
        *s = match &*s {
            Stream::Glibc(_) => Stream::Glibc(vcod_common::rng::GlibcRand::new(seed as u32)),
            Stream::Xorshift(_) => Stream::Xorshift(seed | 1),
        };
    }
}

/// Two handles are equal when their streams would draw alike from here.
impl PartialEq for LibcRand {
    fn eq(&self, other: &Self) -> bool {
        *self.0.borrow() == *other.0.borrow()
    }
}
