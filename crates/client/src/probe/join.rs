//! The stock team and weapon menu handshake every capture that spawns goes through.

use super::*;

/// The stage gates were all taken with a client joining allies.
const DEFAULT_JOIN_TEAM: &str = "allies";

/// How long after the weapon answer the capture is taken, so the spawn has
/// landed and the drop to the floor has finished.
pub(super) const SPAWN_SETTLE: Duration = Duration::from_secs(3);

/// Drives the stock team/weapon menu handshake under `--save-playerstate` and
/// keeps what the fixture header needs.
pub(super) struct JoinProbe {
    /// What the team menu is answered with: `allies`, `axis`, `autoassign`
    /// or `spectator`, the four the stock gametypes accept.
    pub(super) team: String,
    /// The menu retail last named in `v g_scriptMainMenu`; the `t` that follows
    /// opens it.
    main_menu: String,
    /// Menu indices already answered, so a reopened menu is not answered twice.
    pub(super) answered: Vec<i32>,
    /// `--probe-weapon`'s answer to the weapon menu.
    weapon_pick: Option<String>,
    pub(super) weapon: String,
    /// When the weapon answer went out.
    answered_weapon: Option<Instant>,
    /// Every serverCommand since the gamestate, verbatim and in order.
    pub(super) commands: Vec<String>,
}

impl JoinProbe {
    pub(super) fn new(team: Option<&str>, weapon: Option<&str>) -> Self {
        Self {
            team: team.unwrap_or(DEFAULT_JOIN_TEAM).to_string(),
            main_menu: String::new(),
            answered: Vec::new(),
            weapon_pick: weapon.map(str::to_string),
            weapon: String::new(),
            answered_weapon: None,
            commands: Vec::new(),
        }
    }

    /// `v g_scriptMainMenu <menu>` names the menu, `t <index>` opens it, and
    /// `mr <serverId> <index> <response>` answers the index `t` named
    /// (docs/research/cod11-hud-protocol.md, section 0.1).
    pub(super) fn on_server_command(
        &mut self,
        tokens: &[String],
        client: &mut NetClient<UdpTransport>,
        now: Instant,
    ) {
        match tokens.first().map(String::as_str) {
            Some("v") if tokens.get(1).map(String::as_str) == Some("g_scriptMainMenu") => {
                self.main_menu = tokens.get(2).cloned().unwrap_or_default();
            }
            Some("t") => {
                let Some(idx) = tokens.get(1).and_then(|t| t.parse::<i32>().ok()) else {
                    return;
                };
                if self.answered.contains(&idx) {
                    return;
                }
                // `t` names its menu by script-menu index; 1.5 opens
                // `serverinfo_<gametype>` there before `g_scriptMainMenu`.
                let first = client.protocol().cs.bounds(net::protocol::CsRange::Menu).0;
                let menu = usize::try_from(idx)
                    .ok()
                    .map(|i| client.configstring(first + i))
                    .filter(|m| !m.is_empty())
                    .unwrap_or(&self.main_menu)
                    .to_string();
                let Some(reply) = menu_reply(&menu, &self.team, self.weapon_pick.as_deref()) else {
                    println!("JOIN: menu {idx} ({menu:?}) has no scripted reply");
                    return;
                };
                println!("JOIN: answering menu {idx} ({menu}) with {reply}");
                client.send_reliable(&format!("mr {} {idx} {reply}", client.server_id()));
                self.answered.push(idx);
                if menu.starts_with("weapon_") {
                    self.weapon = reply.to_string();
                    self.answered_weapon = Some(now);
                }
            }
            _ => {}
        }
    }

    /// A reopened menu carries the old indices, so a probe that keeps them
    /// never answers it. On `sd`, whose `pers[]` survives a restart, no menu
    /// reopens and this does nothing.
    pub(super) fn reopen_menus(&mut self) {
        self.main_menu.clear();
        self.answered.clear();
    }

    /// A new gamestate reruns `ClientConnect` too, so the last weapon answer is
    /// no spawn this run has settled on.
    pub(super) fn rearm(&mut self) {
        self.reopen_menus();
        self.answered_weapon = None;
        self.commands.clear();
    }

    pub(super) fn settled(&self, now: Instant) -> bool {
        self.answered_weapon
            .is_some_and(|t| now.duration_since(t) >= SPAWN_SETTLE)
    }
}

/// The weapon menu takes a weapon `_teams::restrict` allows for its nationality, so one
/// literal cannot serve both gate maps. The server reopens the menu for one it refuses
/// and the probe answers once: a wrong pick never spawns.
fn menu_reply<'a>(menu: &str, team: &'a str, weapon: Option<&'a str>) -> Option<&'a str> {
    if menu.starts_with("team_") {
        return Some(team);
    }
    // 1.5's stock gametypes open `serverinfo_<gametype>` first and the team
    // menu once it answers "close" (docs/research/cod15-protocol-diff.md).
    if menu.starts_with("serverinfo_") {
        return Some("close");
    }
    if let Some(w) = weapon {
        return menu.starts_with("weapon_").then_some(w);
    }
    match menu.strip_prefix("weapon_")? {
        "american" => Some("m1carbine_mp"),
        "british" => Some("enfield_mp"),
        "russian" => Some("mosin_nagant_mp"),
        "german" => Some("kar98k_mp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both rerun retail's `ClientConnect` and offer the team menu again under
    /// the old indices.
    #[test]
    fn a_restart_and_a_gamestate_reopen_the_menus() {
        let t0 = Instant::now();
        let mut join = JoinProbe::new(Some("allies"), None);
        join.main_menu = "weapon_american".to_string();
        join.answered = vec![0, 1];
        join.weapon = "m1carbine_mp".to_string();
        join.answered_weapon = Some(t0);
        assert!(join.settled(t0 + SPAWN_SETTLE));

        // A map restart reopens the menu without unspawning the run: the sd
        // pair crosses four of them and its script must not pause.
        join.reopen_menus();
        assert!(join.answered.is_empty());
        assert!(join.main_menu.is_empty());
        assert!(join.settled(t0 + SPAWN_SETTLE));

        join.answered = vec![0, 1];
        join.answered_weapon = Some(t0);
        join.rearm();
        assert!(join.answered.is_empty());
        assert!(!join.settled(t0 + SPAWN_SETTLE));
        // The team is the run's, not the map's: it survives.
        assert_eq!(join.team, "allies");
    }
}
