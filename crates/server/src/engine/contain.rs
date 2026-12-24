//! What the dedicated server does about a panic one of its boundaries
//! caught (`vcod_common::contain`; docs/dev/server-tick.md, "Panics").

use std::time::{Duration, Instant};
use vcod_common::contain::{PANIC_WINDOW, Recent};

/// At most one connectionless panic is logged this often.
const OOB_LOG_EVERY: Duration = Duration::from_secs(1);

/// What a client sees when its own packet panicked the server.
pub const PANIC_DROP_REASON: &str = "server error";

/// Turns the boundaries on for this thread, the script VM's builtin one
/// with them. The binary's loop calls it once its level is up.
pub fn enable() {
    vcod_common::contain::enable();
    vcod_gsc::vm::contain_builtin_panics(true);
}

/// The engine's record of what it caught.
#[derive(Default)]
pub struct Panics {
    /// The level panics.
    pub(crate) recent: Recent,
    /// Set once the level panicked too often; the binary exits on it.
    pub(crate) fatal: Option<String>,
    oob_logged: Option<Instant>,
    oob_suppressed: u32,
}

impl Panics {
    /// Whether a connectionless panic at `now` stays out of the log.
    pub(crate) fn oob_quiet(&self, now: Instant) -> bool {
        self.oob_logged
            .is_some_and(|t| now.saturating_duration_since(t) < OOB_LOG_EVERY)
    }

    /// A connectionless packet's panic: logged at most once per
    /// [`OOB_LOG_EVERY`], with the count of those left out since.
    pub(crate) fn oob_panicked(&mut self, from: std::net::SocketAddr, msg: &str, now: Instant) {
        if self.oob_quiet(now) {
            self.oob_suppressed += 1;
            return;
        }
        let more = std::mem::take(&mut self.oob_suppressed);
        log::error!(
            "connectionless packet from {from} panicked ({msg}); dropped it ({more} more not logged)"
        );
        self.oob_logged = Some(now);
    }
}

impl<G: super::GameModule> super::Engine<G> {
    /// A panic left the level in an unknown state: the current map loads
    /// again through the console, as `map <name>` would, or after a panic
    /// inside a load the last map that ran. Where the level panicked too
    /// often already ([`Recent::note`]), or no map is named, the binary
    /// exits ([`Self::fatal`]).
    pub(crate) fn level_panicked(&mut self, what: &str, msg: &str, now: Instant) {
        let level_ms = self.core.sv_time_ms;
        let named = self
            .core
            .configstrings
            .first()
            .and_then(|cs| vcod_common::net::info_value_for_key(cs, "mapname"))
            .filter(|m| !m.is_empty())
            .map(str::to_string);
        let map = match self.core.loads.good().cloned() {
            Some((map, gametype)) if !G::level_up(self) => {
                self.push_console(&format!("g_gametype {gametype}"));
                Some(map)
            }
            good => named.or(good.map(|(map, _)| map)),
        };
        let again = self.core.panics.recent.note(now);
        match map {
            Some(map) if again => {
                log::error!(
                    "{what} panicked at level time {level_ms} ({msg}); loading {map} again"
                );
                self.push_console(&format!("map {map}"));
            }
            _ => {
                self.core.panics.fatal = Some(format!(
                    "{what} panicked at level time {level_ms} ({msg}), {} times in {} s",
                    self.core.panics.recent.count(),
                    PANIC_WINDOW.as_secs()
                ));
            }
        }
    }

    /// Why the binary has to exit: the level panicked too often, or no
    /// level loads ([`super::GameModule::take_fatal`]). The server is shut
    /// down for it, the clients' last messages in the outbox.
    pub fn fatal(&mut self) -> Option<anyhow::Error> {
        let panicked = self.core.panics.fatal.take().map(anyhow::Error::msg);
        let e = panicked.or_else(|| G::take_fatal(self))?;
        let down = vcod_common::contain::catch(false, || G::shutdown(self, "EXE_SERVERQUIT"));
        if let Err(msg) = down {
            log::error!("the shutdown panicked ({msg})");
        }
        self.core.quit = true;
        Some(e)
    }
}

/// The test-only panics the boundaries' tests arm.
#[cfg(test)]
pub(crate) mod inject {
    use std::cell::Cell;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(crate) enum Site {
        ClientPacket,
        Frame,
        /// The head of a console command, rcon's too.
        Console,
    }

    thread_local! {
        static ARMED: Cell<Option<Site>> = const { Cell::new(None) };
    }

    /// The next time `site` runs on this thread it panics.
    pub(crate) fn arm(site: Site) {
        ARMED.set(Some(site));
    }

    pub(crate) fn fire(site: Site) {
        if ARMED.get() == Some(site) {
            ARMED.set(None);
            panic!("injected panic at {site:?}");
        }
    }
}
