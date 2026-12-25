//! `ClientInactivityTimer` (1.1d 0x3fc44, 1.5b 0x38c8c, UO 0x4013c, CoD2 0x80f511e, CoD4
//! 0x80a4d56): `g_inactivity` seconds without a move or a shot drop a player, with a warning ten
//! seconds ahead (cod11-map-cycle.md 11).

use crate::follow::SessionState;
use crate::game::script::ScriptRuntime;

/// The reason `trap_DropClient` gets.
pub const DROPPED: &str = "GAME_DROPPEDFORINACTIVITY";

/// `client->inactivityTime` and `inactivityWarning`. No deadline until the
/// life's first cmd.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timer {
    deadline_ms: Option<i32>,
    warned: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Keep,
    Warn,
    Drop,
}

impl Timer {
    /// One cmd at `now` under a limit of `secs`, 0 for none.
    fn cmd(&mut self, now: i32, secs: i32, active: bool) -> Verdict {
        let left = match self.deadline_ms {
            Some(deadline) if secs != 0 && !active => deadline.wrapping_sub(now),
            _ => {
                let ms = if secs == 0 {
                    60_000
                } else {
                    secs.wrapping_mul(1000)
                };
                *self = Timer {
                    deadline_ms: Some(now.wrapping_add(ms)),
                    warned: false,
                };
                return Verdict::Keep;
            }
        };
        if left < 0 {
            Verdict::Drop
        } else if left < 10_000 && !self.warned {
            self.warned = true;
            Verdict::Warn
        } else {
            Verdict::Keep
        }
    }
}

impl ScriptRuntime {
    /// `ClientThink_real`'s timers for one cmd of a network client, `active` when it moves or
    /// fires: the warning, or true for a client to drop with [`DROPPED`], his cmd not thought.
    pub fn inactivity_timer(&mut self, slot: usize, active: bool) -> bool {
        let Some(state) = self.client_session(slot).map(|s| s.state) else {
            return false;
        };
        if state == SessionState::Intermission {
            return false;
        }
        let watching = state == SessionState::Spectator;
        let now = self.host.level_time_ms;
        let mut verdict = Verdict::Keep;
        if self.host.profile.spectator_inactivity {
            // `ClientSpectatorInactivityTimer` (UO 0x402c0): not in a private slot, nor
            // while the script holds `noInactivityKick`.
            let timed = watching && slot as i32 >= self.host.cvars.int("sv_privateClients");
            let secs = if timed {
                self.host.cvars.int("g_inactivityspectator")
            } else {
                0
            };
            let kept = self
                .client_field(slot, "noinactivitykick")
                .is_some_and(|v| vcod_common::text::atoi(&v) != 0);
            let timer = &mut self.host.clients[slot].life.watched;
            verdict = timer.cmd(now, secs, active || kept);
        }
        if !watching {
            let secs = self.host.cvars.int("g_inactivity");
            verdict = self.host.clients[slot].life.idle.cmd(now, secs, active);
        }
        if verdict == Verdict::Warn {
            self.host
                .command_to(slot, "c \"GAME_INACTIVEDROPWARNING\"".into());
        }
        verdict == Verdict::Drop
    }
}
