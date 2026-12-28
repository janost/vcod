//! The player lists: the call vote menu's kick list, `uiScript voteKick` and
//! 1.5's `voteTempBan` (cod11-votes.md section 5), and CoD2's mute list and
//! `uiScript mutePlayer` (cod2-voice.md 5).

use std::time::{Duration, Instant};

use vcod_common::text::clean_str;

use super::feeder::List;
use super::{Ui, UiEffect};
use crate::console::shell::{Shell, quotable};

/// `UI_FeederCount` rebuilds the list at most this often (ui_mp_x86.dll
/// 0x4000c66b, `realTime + 3000`).
const REFRESH: Duration = Duration::from_millis(3000);

impl Ui {
    /// Whether an open menu shows a player or mute list. Only such a
    /// listbox asks `UI_FeederCount` (0x4000c65e), so the 3 s clock runs
    /// while one is shown.
    pub fn player_list_shown(&self, shell: &Shell) -> bool {
        self.open.iter().any(|&m| {
            self.menus[m].items.iter().enumerate().any(|(i, item)| {
                matches!(List::of(item), Some(List::Players | List::Mutes))
                    && self.shown(m, i, shell)
            })
        })
    }

    /// `UI_BuildPlayerList` (0x40008ed0) when the last build is 3 s old:
    /// `names` gives the snapshot's client names in slot order, raw. Call once
    /// a frame while connected and [`Self::player_list_shown`].
    pub fn offer_players(&mut self, now: Instant, names: impl FnOnce() -> Vec<String>) {
        if self.players_due.is_some_and(|due| now <= due) {
            return;
        }
        self.players_due = Some(now + REFRESH);
        self.players = names().iter().map(|n| clean_str(n)).collect();
        self.player_clients.clear();
    }

    /// CoD2's `UI_BuildPlayerList` (Mac 0x14f5e2) on the same 3 s clock
    /// (`UI_FeederCount`, Mac 0x156946): every client with a name, by
    /// number, the names cleaned; the mute list's rows.
    pub fn offer_clients(&mut self, now: Instant, rows: impl FnOnce() -> Vec<(u32, String)>) {
        if self.players_due.is_some_and(|due| now <= due) {
            return;
        }
        self.players_due = Some(now + REFRESH);
        let rows = rows();
        self.players = rows.iter().map(|(_, n)| clean_str(n)).collect();
        self.player_clients = rows.iter().map(|&(c, _)| c).collect();
    }

    /// `CL_IsPlayerMuted` for the mute list's column, read live as the list
    /// draws: bit `n` for client `n`.
    pub fn set_muted(&mut self, muted: u64) {
        self.muted = muted;
    }

    /// `uiScript voteKick` (0x4000afc7) and 1.5's `voteTempBan` (1.5
    /// 0x4000b3b1): `callvote <kind> "<name>"` off the selected row, `kind`
    /// `kick` or `tempBanUser`; nothing when the row is past the list.
    pub(super) fn vote_player(&self, kind: &str, out: &mut Vec<UiEffect>) {
        if let Some(name) = self.players.get(self.player_row) {
            let name = quotable(name);
            out.push(UiEffect::Command(format!("callvote {kind} \"{name}\"")));
        }
    }

    /// The mute list's selected client, for a test.
    #[cfg(test)]
    pub(super) fn selected_client(&self) -> Option<u32> {
        self.player_clients.get(self.player_row).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_name_drops_colours_and_controls() {
        assert_eq!(clean_str("^1Able^7\u{7f}"), "Able");
        assert_eq!(clean_str("a^^b"), "a^");
    }
}
