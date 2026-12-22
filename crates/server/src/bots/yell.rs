//! Combat yells. A bot picks a stock quick message as a player does from
//! the `V` menu (CoD4's `B`): an `mr` on the `quickcommands`,
//! `quickstatements` or `quickresponses` script menu. The gametype script
//! plays the team's voice line, sets the head icon and prints the team chat
//! line (cod11-quick-chat.md, "The quick message menu"). Which row says
//! what is the game's own ([`Rows`]).

use std::collections::BTreeMap;

use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};

/// Ms a bot keeps quiet after its own yell.
const BOT_QUIET_MS: i32 = 8000;
/// Ms a team keeps quiet after any of its bots yelled, so a squad that sees
/// the same enemy sends one voice, not a chorus.
const TEAM_QUIET_MS: i32 = 2500;
/// The `wait 2` the stock scripts end a quick message with, inside their
/// one `menuresponse` loop, in ms: until it ends the bot's menu answers are
/// lost. CoD4 counts it in frames (`BotWorld::menu_wait_ms`).
pub(crate) const MENU_WAIT_MS: i32 = 2000;

/// What a bot has to yell about this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Yell {
    /// A one-life round (`sd`, `re`) starts: "Follow me!" or "Move in!".
    Advance,
    /// A new target in sight, not one it lost a moment ago: "Enemy spotted!".
    Spotted,
    /// A frag left the hand: "Grenade!".
    Grenade,
    /// The bot's hit was the last on an enemy who just died: "Enemy down!".
    Down,
    /// The first escort dealt a player's "Follow me": "Yes sir!".
    Yes,
}

impl Yell {
    /// The script menu the row is picked from.
    pub(crate) fn menu(self) -> &'static str {
        match self {
            Yell::Advance => "quickcommands",
            Yell::Spotted | Yell::Grenade | Yell::Down => "quickstatements",
            Yell::Yes => "quickresponses",
        }
    }

    /// Chance in 100 that the yell goes out at all.
    fn chance(self) -> u32 {
        match self {
            Yell::Advance => 40,
            Yell::Spotted => 30,
            Yell::Grenade => 70,
            Yell::Down => 40,
            Yell::Yes => 100,
        }
    }
}

/// The rows of a game's quick message menus ([`Yell::menu`]) that say each
/// yell, one drawn where there are more. A yell with none is one the game
/// has no line for: no bot sends it.
pub(crate) struct Rows {
    advance: &'static [u8],
    spotted: &'static [u8],
    grenade: &'static [u8],
    down: &'static [u8],
    yes: &'static [u8],
}

/// `_teams.gsc` on 1.1, 1.5 and UO: `quickcommands` 1 "Follow me", 2 "Move
/// in"; `quickstatements` 1 "Enemy spotted", 2 "Enemy down", 5 "Grenade";
/// `quickresponses` 1 "Yes sir".
pub(crate) const COD1: Rows = Rows {
    advance: &[1, 2],
    spotted: &[1],
    grenade: &[5],
    down: &[2],
    yes: &[1],
};

/// CoD2's `_quickmessages.gsc`, which numbers these rows as [`COD1`].
pub(crate) const COD2: Rows = Rows {
    advance: &[1, 2],
    spotted: &[1],
    grenade: &[5],
    down: &[2],
    yes: &[1],
};

/// CoD4's `_quickmessages.gsc` (`common_mp.ff`). Its `quickstatements` 2
/// is "Enemies spotted" and 5 "Watch your six", with no "Enemy down" or
/// "Grenade": `_battlechatter_mp.gsc` says those for every player.
pub(crate) const COD4: Rows = Rows {
    advance: &[1, 2],
    spotted: &[1],
    grenade: &[],
    down: &[],
    yes: &[1],
};

impl Rows {
    pub(crate) fn of(&self, yell: Yell) -> &'static [u8] {
        match yell {
            Yell::Advance => self.advance,
            Yell::Spotted => self.spotted,
            Yell::Grenade => self.grenade,
            Yell::Down => self.down,
            Yell::Yes => self.yes,
        }
    }
}

/// The driver's yell bookkeeping: who may yell now, and who was alive last
/// tick, for the deaths [`Yell::Down`] is credited on.
#[derive(Default)]
pub(crate) struct Gate {
    /// The gate's own generator, so a yell's roll moves no brain's draws.
    rng: u64,
    /// Per bot slot and per team, the time of its last yell.
    bot_last: BTreeMap<usize, i32>,
    team_last: BTreeMap<i32, i32>,
    /// When a `map_restart` last started the script's threads over.
    restarted: Option<i32>,
    /// Per slot, whether the body played last tick.
    alive: Vec<bool>,
}

impl Gate {
    /// A bot gone from `slot`: the next one there starts unquieted.
    pub(crate) fn forget(&mut self, slot: usize) {
        self.bot_last.remove(&slot);
    }

    /// The script's threads start over at `now`: no menu loop waits out an
    /// earlier yell.
    pub(crate) fn restarted(&mut self, now: i32) {
        self.restarted = Some(now);
    }

    /// Whether the script's menu loop may still wait out the last yell of
    /// the bot in `slot` at `now`, `wait` ms of it
    /// (`BotWorld::menu_wait_ms`): a menu answer sent now is lost.
    pub(crate) fn holds_menus(&self, slot: usize, now: i32, wait: i32) -> bool {
        let last = self.bot_last.get(&slot);
        let last = last.filter(|&&t| self.restarted.is_none_or(|r| t > r));
        // The loop runs again in the frame the wait ends in: one past it.
        quiet(last, wait + 1, now)
    }

    /// The row of `rows` that says `yell`, which the bot in `slot` sends at
    /// `now` (level ms), or `None`: the game has no line for it, the bot is
    /// not on a side (DM's `none`), quiet after its own or its team's last
    /// yell, or the roll said no.
    pub(crate) fn pass(
        &mut self,
        slot: usize,
        team: i32,
        yell: Yell,
        rows: &Rows,
        now: i32,
    ) -> Option<u8> {
        let rows = rows.of(yell);
        if rows.is_empty() || (team != TEAM_AXIS && team != TEAM_ALLIES) {
            return None;
        }
        if quiet(self.bot_last.get(&slot), BOT_QUIET_MS, now)
            || quiet(self.team_last.get(&team), TEAM_QUIET_MS, now)
        {
            return None;
        }
        if self.rng == 0 {
            self.rng = 0x9e37_79b9_7f4a_7c15;
        }
        let mut roll = || crate::game::host::rand_int(&mut self.rng) as u32;
        if roll() % 100 >= yell.chance() {
            return None;
        }
        let row = rows[roll() as usize % rows.len()];
        self.bot_last.insert(slot, now);
        self.team_last.insert(team, now);
        Some(row)
    }

    /// The slots whose body played last tick and does not now, given each
    /// slot's `playing` this tick; remembers `playing` for the next.
    pub(crate) fn deaths(&mut self, playing: Vec<bool>) -> Vec<usize> {
        let died = playing
            .iter()
            .enumerate()
            .filter(|&(s, &now)| !now && self.alive.get(s).copied().unwrap_or(false))
            .map(|(s, _)| s)
            .collect();
        self.alive = playing;
        died
    }
}

/// Whether `now` is inside the `ms` after `last`. A clock that went back (a
/// restart) ends any quiet.
fn quiet(last: Option<&i32>, ms: i32, now: i32) -> bool {
    last.is_some_and(|&t| (0..ms).contains(&now.wrapping_sub(t)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::script::{TEAM_NONE, TEAM_SPECTATOR};

    /// Every row of `rows` that `yell` sent over many tries, each past
    /// every quiet.
    fn rows_sent(yell: Yell, rows: &Rows) -> Vec<u8> {
        let mut g = Gate::default();
        let sent: std::collections::BTreeSet<u8> = (0..400)
            .filter_map(|t| g.pass(t, TEAM_ALLIES, yell, rows, t as i32 * BOT_QUIET_MS))
            .collect();
        sent.into_iter().collect()
    }

    /// A gate whose bot 7 on the axis side just yelled, and when.
    fn after_a_yell() -> (Gate, i32) {
        let mut g = Gate::default();
        let now = (0..1000)
            .map(|t| t * BOT_QUIET_MS)
            .find(|&now| g.pass(7, TEAM_AXIS, Yell::Grenade, &COD1, now).is_some())
            .expect("a grenade yell passes some roll");
        (g, now)
    }

    #[test]
    fn rows_are_the_stock_menus_rows() {
        for (game, down, grenade) in [
            (&COD1, &[2][..], &[5][..]),
            (&COD2, &[2], &[5]),
            (&COD4, &[], &[]),
        ] {
            assert_eq!(rows_sent(Yell::Advance, game), [1, 2]);
            assert_eq!(rows_sent(Yell::Spotted, game), [1]);
            assert_eq!(rows_sent(Yell::Down, game), down);
            assert_eq!(rows_sent(Yell::Grenade, game), grenade);
            assert_eq!(rows_sent(Yell::Yes, game), [1]);
        }
        assert_eq!(Yell::Yes.menu(), "quickresponses");
    }

    /// A yell the game has no line for keeps nobody quiet and draws no roll.
    #[test]
    fn a_yell_without_a_line_leaves_the_gate_alone() {
        let mut g = Gate::default();
        for t in 0..200 {
            assert_eq!(g.pass(1, TEAM_AXIS, Yell::Grenade, &COD4, t), None);
        }
        assert_eq!(g.rng, 0);
        assert_eq!(g.pass(1, TEAM_AXIS, Yell::Yes, &COD4, 200), Some(1));
    }

    /// The script's menu loop is held for its `wait 2`, by the bot's own
    /// yell alone.
    #[test]
    fn a_yell_holds_the_bots_menus_for_2_s() {
        let (g, now) = after_a_yell();
        let held = |slot, now| g.holds_menus(slot, now, MENU_WAIT_MS);
        assert!(held(7, now) && held(7, now + 2000));
        assert!(!held(7, now + 2001) && !held(7, now - 1));
        assert!(!held(6, now));
    }

    /// A `map_restart` ends the wait with the thread that ran it; the bot
    /// still keeps quiet.
    #[test]
    fn a_restart_ends_the_hold_and_not_the_quiet() {
        let (mut g, now) = after_a_yell();
        g.restarted(now);
        assert!(!g.holds_menus(7, now + 50, MENU_WAIT_MS));
        assert_eq!(g.pass(7, TEAM_ALLIES, Yell::Yes, &COD1, now + 50), None);
        let later = now + BOT_QUIET_MS;
        assert!(g.pass(7, TEAM_ALLIES, Yell::Yes, &COD1, later).is_some());
        assert!(g.holds_menus(7, later + 50, MENU_WAIT_MS));
    }

    /// "Yes sir" always passes the roll: only the quiet holds it.
    #[test]
    fn a_yes_passes_every_roll() {
        let mut g = Gate::default();
        for t in 0..200 {
            assert_eq!(
                g.pass(t, TEAM_AXIS, Yell::Yes, &COD1, t as i32 * BOT_QUIET_MS),
                Some(1)
            );
        }
    }

    #[test]
    fn a_bot_and_its_team_keep_quiet_after_a_yell() {
        let (mut g, now) = after_a_yell();
        for s in 0..50 {
            assert_eq!(
                g.pass(s, TEAM_AXIS, Yell::Grenade, &COD1, now + TEAM_QUIET_MS - 1),
                None
            );
        }
        // The other side is not held.
        assert!((0..50).any(|s| {
            g.pass(s, TEAM_ALLIES, Yell::Grenade, &COD1, now + 1)
                .is_some()
        }));
        // Past the team's quiet the bot itself still holds off for its own.
        for t in TEAM_QUIET_MS..BOT_QUIET_MS {
            assert_eq!(g.pass(7, TEAM_AXIS, Yell::Grenade, &COD1, now + t), None);
        }
    }

    #[test]
    fn a_restart_clock_ends_the_quiet() {
        let (mut g, now) = after_a_yell();
        // Any time before the yell reads as a clock gone back.
        assert!((1..200).any(|t| {
            g.pass(7, TEAM_AXIS, Yell::Grenade, &COD1, now - t)
                .is_some()
        }));
    }

    #[test]
    fn no_yell_off_the_two_sides() {
        let mut g = Gate::default();
        for t in 0..200 {
            let now = t * BOT_QUIET_MS;
            assert_eq!(g.pass(1, TEAM_NONE, Yell::Grenade, &COD1, now), None);
            assert_eq!(g.pass(1, TEAM_SPECTATOR, Yell::Grenade, &COD1, now), None);
        }
    }

    #[test]
    fn a_death_is_a_body_that_played_last_tick() {
        let mut g = Gate::default();
        // The first tick knows no one alive: no death off an empty table.
        assert!(g.deaths(vec![false, true, true]).is_empty());
        assert_eq!(g.deaths(vec![false, false, true]), [1]);
        assert!(g.deaths(vec![true, false, true]).is_empty());
    }
}
