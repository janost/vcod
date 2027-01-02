//! `DeathmatchScoreboardMessage` and `player_die`'s follower walk, which
//! sends it. Both run inside the VM: the walk right after the killed callback
//! returns, so its `b` lands where retail's does in the reliable stream.

use crate::follow::SessionState;
use crate::game::host::GameHost;
use vcod_common::net::flags::Team;
use vcod_gsc::{Cx, Host, Value};

/// What `Server` mirrors of one connected client slot before any script
/// entry that can kill (`HostClient::roster`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RosterSlot {
    /// `CS_CONNECTED`, no gamestate sent yet.
    pub connecting: bool,
    /// In the world: the game's `CON_CONNECTED`, which `ClientBegin` sets
    /// and which a chat line's recipient needs.
    pub active: bool,
    /// The slot this client's follow is on, the `spectatorClient` the walk
    /// compares.
    pub following: Option<usize>,
    /// `cl->ping`, which `SV_CalcPings` copies into `ps.ping`.
    pub ping: i32,
    /// A vcod bot (`--bots`), which never votes.
    pub bot: bool,
}

/// One client's row before `SortRanks`.
#[derive(Clone)]
pub struct Row {
    pub slot: usize,
    pub connecting: bool,
    pub spectator: bool,
    pub score: i64,
    pub deaths: i64,
    pub ping: i32,
    /// The 1-based `CsRange::StatusIcon` index, 0 for none.
    pub icon: usize,
}

/// The rows' text stops at the first row that would take it past this
/// many bytes, and `numRows` counts only the rows written: 1.1, 1.5, UO
/// (cod11-hud-protocol.md 3) and CoD2 (cod2-protocol.md 3.4) alike.
const BOARD_BYTES: usize = 1024;
/// What 1.7 keeps of a server command (cod4-hud.md 7.2).
const COD4_COMMAND_BYTES: usize = 1023;

/// The rows that fit `room` bytes whole, joined, and how many they are.
fn rows_within(rows: impl IntoIterator<Item = String>, room: usize) -> (usize, String) {
    let mut body = String::new();
    let mut count = 0;
    for row in rows {
        if body.len() + row.len() > room {
            break;
        }
        body.push_str(&row);
        count += 1;
    }
    (count, body)
}

/// CoD4's `b <count> <axis> <allies> <limit>` and the `rows` the command
/// holds whole. Retail counts the rows its own cut loses too, which its
/// client reads as client 0 with zeros (cod4-hud.md 7.2).
fn cod4_text(
    rows: impl IntoIterator<Item = String>,
    [axis, allies]: [i32; 2],
    limit: i32,
) -> String {
    let head = |count: usize| format!("b {count} {axis} {allies} {limit}");
    let (count, body) = rows_within(rows, COD4_COMMAND_BYTES - head(64).len());
    head(count) + &body
}

/// `b <numRows> <axis> <allies>{ <client> <score> <ping> <time> <icon>}*` (cod11-hud-protocol.md
/// 3), up to [`BOARD_BYTES`]. `ping` is `-1` for a client still connecting, else capped at 999.
pub fn text(rows: Vec<Row>, scores: [i32; 2]) -> String {
    text_capped(rows, scores, BOARD_BYTES)
}

fn text_capped(mut rows: Vec<Row>, [axis, allies]: [i32; 2], cap: usize) -> String {
    // `CalculateRanks` lists the slots in order and glibc's `qsort` sorts them by `SortRanks`
    // (cod11-hud-protocol.md 3).
    crate::game::item::msort(&mut rows, |a, b| sort_ranks(a, b) <= 0);
    let rows = rows.iter().map(|r| {
        let ping = if r.connecting { -1 } else { r.ping.min(999) };
        format!(" {} {} {ping} {} {}", r.slot, r.score, r.deaths, r.icon)
    });
    let (count, body) = rows_within(rows, cap);
    format!("b {count} {axis} {allies}{body}")
}

/// `SortRanks` (1.1d 0x50078, 1.5b 0x4f818, UO 0x58e44): a connecting client after anyone, another
/// connecting one too, which is no order, so glibc's merge puts the right run's first; spectators
/// after the rest, by slot.
fn sort_ranks(a: &Row, b: &Row) -> i32 {
    use std::cmp::Ordering::*;
    if a.connecting {
        return 1;
    }
    if b.connecting {
        return -1;
    }
    let ord = match (a.spectator, b.spectator) {
        (true, true) => a.slot.cmp(&b.slot),
        (true, false) => Greater,
        (false, true) => Less,
        (false, false) => b.score.cmp(&a.score).then(a.deaths.cmp(&b.deaths)),
    };
    ord as i32
}

#[cfg(test)]
thread_local! {
    static BUILT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The scoreboards built on this thread, every game's.
#[cfg(test)]
pub(crate) fn built() -> u32 {
    BUILT.get()
}

pub(crate) fn count_build() {
    #[cfg(test)]
    BUILT.set(BUILT.get() + 1);
}

impl GameHost {
    /// `client->spectatorClient` (CoD2 1.3 +0x27a8, CoD4 1.7 +0x3074), a killcam's client included.
    pub fn following(&self, slot: usize) -> Option<usize> {
        self.clients[slot].roster?.following
    }

    pub fn set_following(&mut self, slot: usize, target: Option<usize>) {
        if let Some(r) = self.clients[slot].roster.as_mut() {
            r.following = target;
        }
    }

    /// `DeathmatchScoreboardMessage` (0x459c0), off the script's own client fields. Tokens 2 and 3
    /// are the team scores, axis before allies (map-cycle doc 6.3).
    pub fn scoreboard(&mut self, cx: &mut Cx) -> String {
        count_build();
        if self.as_cod4().is_some() {
            return self.cod4_scoreboard(cx);
        }
        let roster: Vec<(usize, bool, i32)> = self
            .clients
            .iter()
            .map(|c| &c.roster)
            .enumerate()
            .filter_map(|(slot, r)| r.map(|r| (slot, r.connecting, r.ping)))
            .collect();
        let mut rows = Vec::with_capacity(roster.len());
        for (slot, connecting, ping) in roster {
            let team = self.client_team(cx, slot);
            let mut field = |name: &str| self.client_field(cx, slot, name);
            let num = |v: Option<String>| v.and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let score = num(field("score"));
            let deaths = num(field("deaths"));
            let spectator = team == Some(Team::Spectator);
            let icon = field("statusicon").filter(|n| !n.is_empty());
            rows.push(Row {
                slot,
                connecting,
                spectator,
                score,
                deaths,
                ping,
                icon: status_icon_index(
                    &self.configstrings,
                    self.allocators.layout(),
                    icon.as_deref(),
                ),
            });
        }
        text(rows, self.team_scores)
    }

    /// 1.7's (0x80aef64; cod4-hud.md 7): `b <rows> <team 1> <team 2> <score limit>`, then per
    /// client in `SortRanks`' order number, score, ping (-1 connecting), deaths, status icon, kills
    /// and assists.
    fn cod4_scoreboard(&mut self, cx: &mut Cx) -> String {
        let gametype = self.cvars.get("g_gametype").to_string();
        let limit = ["scorelimit", "roundlimit"]
            .map(|l| self.cvars.int(&format!("scr_{gametype}_{l}")))
            .into_iter()
            .find(|&l| l != 0)
            .unwrap_or(0);
        let mut rows = Vec::new();
        for slot in 0..self.clients.len() {
            let Some(r) = self.clients[slot].roster else {
                continue;
            };
            let team = self.client_team(cx, slot);
            let mut field = |name: &str| self.client_field(cx, slot, name);
            let num = |v: Option<String>| v.and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let [score, deaths, kills, assists] =
                ["score", "deaths", "kills", "assists"].map(|f| num(field(f)));
            let spectator = team == Some(Team::Spectator);
            let icon = field("statusicon").filter(|n| !n.is_empty());
            let layout = self.allocators.layout();
            let icon = status_icon_index(&self.configstrings, layout, icon.as_deref());
            let ping = if r.connecting { -1 } else { r.ping };
            rows.push((
                (r.connecting, spectator, -score, deaths, slot),
                format!(" {slot} {score} {ping} {deaths} {icon} {kills} {assists}"),
            ));
        }
        rows.sort_by_key(|r| r.0);
        cod4_text(rows.into_iter().map(|r| r.1), self.team_scores, limit)
    }

    /// `player_die`'s walk (combat doc 5.1 step 9), run once the victim's
    /// `CodeCallback_PlayerKilled` has returned: every spectator following
    /// the victim is sent the scoreboard, behind what that callback queued.
    pub(super) fn player_die_walk(&mut self, cx: &mut Cx, victim: usize) {
        for slot in 0..self.clients.len() {
            let Some(r) = self.clients[slot].roster else {
                continue;
            };
            if r.following == Some(victim)
                && self.client_state(cx, slot) == Some(SessionState::Spectator)
            {
                let text = self.scoreboard(cx);
                self.command_to(slot, text);
            }
        }
    }

    /// One field off a client's entity, rendered the way string
    /// concatenation renders it. `None` when the slot holds no client entity.
    pub(crate) fn client_field(&mut self, cx: &mut Cx, slot: usize, name: &str) -> Option<String> {
        let ent = self.ents.handle(u32::try_from(slot).ok()?)?;
        self.ents.get(ent)?.client.as_ref()?;
        let atom = cx.intern_folded(name);
        match self.get_field(cx, ent, atom) {
            Value::Undefined => Some(String::new()),
            v => Some(cx.format_number(v).unwrap_or_default()),
        }
    }
}

/// A client's `.statusicon` as the 1-based index into `CsRange::StatusIcon`, 0 for none or one
/// nothing precached (cod11-hud-protocol.md 3).
pub(crate) fn status_icon_index(
    configstrings: &[String],
    layout: &vcod_common::net::protocol::CsLayout,
    name: Option<&str>,
) -> usize {
    let Some(name) = name else { return 0 };
    let (first, last) = layout.bounds(crate::configstrings::CsRange::StatusIcon);
    configstrings
        .get(first..=last)
        .and_then(|range| range.iter().position(|cs| cs == name))
        .map_or(0, |i| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(slot: usize, score: i64) -> Row {
        Row {
            slot,
            connecting: false,
            spectator: false,
            score,
            deaths: 0,
            ping: 50,
            icon: 0,
        }
    }

    #[test]
    fn connecting_clients_sort_as_glibc_merges_them() {
        let mut rows: Vec<Row> = (0..6).map(|s| row(s, 0)).collect();
        for r in &mut rows[..3] {
            r.connecting = true;
        }
        rows[3].spectator = true;
        rows[4].spectator = true;
        let slots: Vec<String> = text(rows, [0, 0])
            .split(' ')
            .skip(4)
            .step_by(5)
            .map(str::to_string)
            .collect();
        assert_eq!(slots, ["5", "3", "4", "2", "1", "0"]);
    }

    /// 1.1 `game_mp_x86.dll` 0x2001d21c, CoD2 Mac 0x1a4f98.
    #[test]
    fn a_board_stops_at_its_last_whole_row() {
        // Each row " <slot> 1000000000000 50 0 0" is 26 or 27 bytes.
        let rows = || {
            (0..64)
                .map(|s| row(s, 1_000_000_000_000))
                .collect::<Vec<_>>()
        };
        let full = text_capped(rows(), [0, 0], usize::MAX);
        assert!(full.starts_with("b 64 0 0 "));
        let cut = text(rows(), [0, 0]);
        let body = cut.splitn(5, ' ').nth(4).unwrap();
        let n: usize = cut.split(' ').nth(1).unwrap().parse().unwrap();
        assert!(n < 64);
        assert!(body.len() < 1024);
        assert_eq!(body.split(' ').count(), n * 5);
        // The rows kept are the full board's first `n`.
        assert!(full.splitn(5, ' ').nth(4).unwrap().starts_with(body));

        let rows = (0..64).map(|s| format!(" {s} 12500 999 25 1 40 12"));
        let command = cod4_text(rows, [7500, 7490], 7500);
        let kept = &command[..command.len().min(1023)];
        let args: Vec<String> = kept.split(' ').map(str::to_string).collect();
        let board = vcod_cod4::hud::Scores::parse(&args);
        assert!((30..64).contains(&board.rows.len()), "CoD4: {command}");
        for (slot, r) in (0..).zip(&board.rows) {
            let got = (r.client, r.score, r.kills, r.assists);
            assert_eq!(got, (slot, 12500, 40, 12), "CoD4: a false row in {command}");
        }
    }
}
