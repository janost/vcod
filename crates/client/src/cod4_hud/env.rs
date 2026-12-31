//! What the HUD menus' expressions read ([`HudEnv`]), and the action slots.

use std::collections::HashMap;
use std::sync::Arc;
use vcod_common::net::Msec;

use vcod_cod4::hud as h;
use vcod_cod4::net::parse::Snapshot;
use vcod_cod4::ps_word;
use vcod_common::localize::Localized;

use super::{CS_GAME_END_TIME, Cod4Hud, PM_DEAD, in_killcam, menus};
use crate::console::shell::Shell;
use crate::play::cod4::Cod4Session;

impl Cod4Hud {
    /// What the menus' cgame calls read (cod4-hud.md 12.2). The HUD's fades read 1, or 0 on a
    /// hidden HUD: vcod fades none of the three (`hud_fade_*` 0, never).
    pub(crate) fn menu_game(&self, s: &Cod4Session, now: i32) -> vcod_cod4::menuexp::GameView {
        use vcod_cod4::menuexp::{GameView, ScoreRow};
        let fade = if self.hidden(s) { 0.0 } else { 1.0 };
        let mut g = GameView {
            fade_dpad: fade,
            fade_weapon: fade,
            fade_compass: fade,
            ..GameView::default()
        };
        let own = s.gamestate().map_or(0, |gs| gs.client_num);
        g.team_scores = self.team_scores;
        if let Some(sc) = &self.scores {
            g.ranked = sc.rows.iter().map(|r| r.score).collect();
            g.own = sc.rows.iter().find(|r| r.client == own).map(|r| ScoreRow {
                score: r.score,
                ping: r.ping,
                deaths: r.deaths,
                kills: r.kills,
            });
        }
        let Some(snap) = s.client().snapshots.last() else {
            return g;
        };
        let u = |w: usize| snap.ps.word(w);
        // The time left: configstring 11, `setGameEndTime`'s
        // level time (`CG_ParseGameEndTime`), against the snapshot's.
        let end = vcod_common::text::atoi(&s.configstring(CS_GAME_END_TIME));
        g.time_left = Some((Msec::from_raw(end) - snap.server_time) / 1000);
        g.scoreboard = self.scoreboard_fade(snap, now).is_some();
        g.killcam = in_killcam(snap);
        g.dead = u(ps_word!("pm_type")) >= PM_DEAD;
        g.intermission = u(ps_word!("pm_type")) == h::PM_INTERMISSION;
        g.following = u(ps_word!("otherFlags")) & 2 != 0;
        g.selecting_location = u(ps_word!("locationSelectionInfo")) != 0;
        let weap_flags = u(ps_word!("weapFlags"));
        g.night_vision = crate::cod4_look::night_vision(weap_flags, s.night_vision_off);
        // `CG_GetPlayerClipAmmoCount`: the held weapon's clip slot.
        if let (Some(l), Some(gs)) = (&self.loaded, s.gamestate()) {
            let list = crate::play::cod4::weapon_list(gs);
            let slots = l.ammo_slots(&list);
            let w = u(ps_word!("weapon")) as usize;
            if let Some(&(_, clip)) = w.checked_sub(1).and_then(|i| slots.get(i)) {
                g.clip_ammo = snap.ps.ammoclip.get(clip).copied().unwrap_or(0);
            }
        }
        let selected = self.selection(s, &snap.ps);
        g.action_slots = std::array::from_fn(|k| action_slot(s, snap, selected, k).usable);
        (g.flashbanged, g.scoped) = self.flashed_and_scoped(s, now);
        if weap_flags & 0x80 != 0 {
            g.fade_dpad = 0.0;
        }
        g
    }

    /// The session's menus' context with the HUD's dvars (the configstring mirror, then `v`), our
    /// team and [`Self::menu_game`].
    pub(super) fn env<'a>(&'a self, s: &'a Cod4Session, now: i32, shell: &'a Shell) -> HudEnv<'a> {
        let intermission = s
            .client()
            .snapshots
            .last()
            .is_some_and(|x| x.ps.word(ps_word!("pm_type")) == h::PM_INTERMISSION);
        HudEnv {
            hud: self,
            s,
            game: self.menu_game(s, now),
            team: s.own_team(),
            shell,
            board_menu: self.show_scores || intermission,
        }
    }

    /// `SEH_LocalizeTextMessage`; the key as itself before the strings are loaded.
    pub(super) fn message(&self, text: &str) -> String {
        match self.localized() {
            Some(l) => l.message(text),
            None => text.replace(['\u{14}', '\u{15}'], ""),
        }
    }

    /// `GetKeyBindingLocalizedString` (`iw3mp.exe` 0x552460): the one or two keys bound to `cmd`,
    /// else `KEY_UNBOUND` (0x4380a8).
    pub(super) fn key_binding(&self, shell: &Shell, cmd: &str) -> String {
        let empty = Localized::default();
        let loc = self.localized().unwrap_or(&empty);
        shell.key_text_or_unbound(cmd, loc)
    }

    /// [`Self::key_binding`] of the first of `cmds` with a key.
    pub(super) fn first_key(&self, shell: &Shell, cmds: &[&str]) -> String {
        let empty = Localized::default();
        let loc = self.localized().unwrap_or(&empty);
        let bound = cmds.iter().find_map(|c| shell.key_text(c, loc));
        bound.unwrap_or_else(|| self.key_binding(shell, cmds[0]))
    }

    /// A `v` command's since the name's last configstring change, else the configstrings' mirror.
    pub(super) fn server_dvar(&self, s: &Cod4Session, name: &str) -> Option<String> {
        let (key, mirror) = (name.to_ascii_lowercase(), self.mirrored_dvars(s));
        self.dvars.get(&key).or_else(|| mirror.get(&key)).cloned()
    }

    /// `gameType()`, `gameTypeName()` and `gameTypeDescription()` (cod4-hud.md 12.2): `g_gametype`,
    /// its display name (the name itself for a game type the zones do not list) and
    /// `cg_objectiveText` localized.
    pub(crate) fn gametype_strings(&self, s: &Cod4Session) -> (String, String, String) {
        let info = s.configstring(0);
        let parts: Vec<&str> = info.split('\\').collect();
        let gametype = parts
            .iter()
            .skip(1)
            .step_by(2)
            .zip(parts.iter().skip(2).step_by(2))
            .find(|(k, _)| k.eq_ignore_ascii_case("g_gametype"))
            .map_or_else(String::new, |(_, v)| v.to_string());
        let name = self
            .loaded
            .as_ref()
            .and_then(|l| {
                let key = l.gametypes.get(&gametype.to_ascii_lowercase())?;
                Some(l.localized.get(key).unwrap_or(key).to_string())
            })
            .unwrap_or_else(|| gametype.clone());
        let objective = self
            .server_dvar(s, "cg_objectiveText")
            .map(|t| self.message(&t))
            .unwrap_or_default();
        (gametype, name, objective)
    }

    /// The configstrings' dvar mirror by lowercased name: names at `CS_CODINFO`..=147, each value
    /// 128 slots on.
    pub(crate) fn mirrored_dvars(&self, s: &Cod4Session) -> Arc<HashMap<String, String>> {
        let Some(g) = s.gamestate() else {
            return Arc::default();
        };
        let mut mirror = self.mirror.borrow_mut();
        if mirror.0 != g.mirror_version {
            let by_name = (h::CS_CODINFO..h::CS_CODINFO_VALUE)
                .filter(|&i| !g.configstring(i).is_empty())
                .map(|i| {
                    let v = g.text(i + h::CS_CODINFO_VALUE - h::CS_CODINFO);
                    (g.text(i).to_ascii_lowercase(), v)
                })
                .collect();
            *mirror = (g.mirror_version, Arc::new(by_name));
        }
        mirror.1.clone()
    }
}

/// As `CG_ActionSlotIsUsable` and the slot's active test read it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ActionSlot {
    usable: bool,
    pub(super) active: bool,
    /// The weapon it shows, 0 for none.
    pub(super) weapon: u8,
    pub(super) night_vision: bool,
}

/// `k` is 0..4. A weapon slot is active while selected; an alt slot is usable while the selection
/// or a held primary has an alt mode; a night vision slot always is, active while the goggles are
/// on.
pub(super) fn action_slot(s: &Cod4Session, snap: &Snapshot, selected: u8, k: usize) -> ActionSlot {
    use crate::play::cod4_input::{held_words, holds, slot_kind};
    let ps = &snap.ps;
    match ps.word(ps_word!(4 "actionSlotType")[k]) {
        slot_kind::WEAPON => {
            let w = ps.word(ps_word!(4 "actionSlotParam")[k]) as u8;
            let usable = holds(held_words(ps), w);
            ActionSlot {
                usable,
                active: w != 0 && w == selected,
                weapon: if usable { w } else { 0 },
                night_vision: false,
            }
        }
        slot_kind::ALT_WEAPON => {
            let (w, active) = s.alt_toggle_weapon(selected);
            ActionSlot {
                usable: w != 0,
                active,
                weapon: w,
                night_vision: false,
            }
        }
        slot_kind::NIGHT_VISION => ActionSlot {
            usable: true,
            active: crate::cod4_look::night_vision(
                ps.word(ps_word!("weapFlags")),
                s.night_vision_off,
            ),
            weapon: 0,
            night_vision: true,
        },
        _ => ActionSlot::default(),
    }
}

/// What the HUD menus' expressions read (`Cod4Hud::env`).
pub(super) struct HudEnv<'a> {
    pub(super) hud: &'a Cod4Hud,
    pub(super) s: &'a Cod4Session,
    pub(super) game: vcod_cod4::menuexp::GameView,
    pub(super) team: i32,
    pub(super) shell: &'a Shell,
    /// `+scores` held or the intermission (cod4-hud.md 23).
    board_menu: bool,
}

impl vcod_cod4::menuexp::Env for HudEnv<'_> {
    fn dvar(&self, name: &str) -> Option<String> {
        self.hud
            .server_dvar(self.s, name)
            .or_else(|| self.s.menus.env().dvar(name))
            .or_else(|| self.shell.cvar(name).map(str::to_string))
    }
    fn local(&self, name: &str) -> Option<vcod_cod4::menuexp::Value> {
        self.s.menus.env().local(name)
    }
    fn stat(&self, index: i32) -> i32 {
        self.s.menus.env().stat(index)
    }
    fn team(&self) -> i32 {
        self.team
    }
    fn table_lookup(&self, table: &str, column: i32, value: &str, ret: i32) -> String {
        self.s.menus.env().table_lookup(table, column, value, ret)
    }
    fn millis(&self) -> i32 {
        crate::frame_clock::wall_ms()
    }
    fn game(&self) -> Option<&vcod_cod4::menuexp::GameView> {
        Some(&self.game)
    }
    /// `UI_GetKeyBindingLocalizedStringSingle`: `KEY_UNBOUND`'s text with no key.
    fn key_binding(&self, cmd: &str) -> String {
        let empty = Localized::default();
        let loc = self.hud.localized().unwrap_or(&empty);
        match self.shell.keys_bound_to(cmd).first() {
            Some(k) => loc.get(&format!("KEY_{k}")).unwrap_or(k).to_string(),
            None => loc.get("KEY_UNBOUND").unwrap_or("KEY_UNBOUND").to_string(),
        }
    }
    fn localize(&self, text: &str) -> String {
        self.hud.message(text)
    }
    fn gametype(&self) -> String {
        self.hud.gametype_strings(self.s).0
    }
    fn gametype_name(&self) -> String {
        self.hud.gametype_strings(self.s).1
    }
    fn gametype_description(&self) -> String {
        self.hud.gametype_strings(self.s).2
    }
    fn ui_active(&self) -> bool {
        self.s.menus.open().is_some() || self.board_menu
    }
    fn menu_open(&self, name: &str) -> bool {
        (self.board_menu
            && name.eq_ignore_ascii_case(menus::SCOREBOARD_MENU)
            && menus::board_menu(self.s))
            || self.s.menus.env().menu_open(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::tests::{replay, replay_in};
    use super::super::weapon_info::{DPAD_MENU, NVG_ICON, OwnerDraw};

    /// Slot 1's goggles and slot 3's launcher with its rounds. Under a sniper's scope the `dpad`
    /// goes, and the compass too.
    #[test]
    fn walk_capture_draws_the_action_slots() {
        if vcod_cod4::testing::cod4_install().is_none() {
            return;
        }
        let (mut pics, mut texts) = (Vec::new(), Vec::new());
        let mut scoped = 0;
        let mut shell = Shell::cod4();
        shell.use_stock_binds(vcod_common::game::Game::Cod4, false, false);
        replay_in("play-1.7-walk.txt", true, |hud, s, now| {
            let (Some(l), Some(snap)) = (&hud.loaded, s.client().snapshots.last()) else {
                return;
            };
            let env = hud.env(s, now, &shell);
            let shown = |menu, env: &HudEnv| l.layout(menu).unwrap().shows(env);
            if shown(DPAD_MENU, &env) {
                let d = hud.dpad(l, s, snap, &env);
                if !d.is_empty() {
                    (pics, texts) = Default::default();
                }
                for d in d {
                    match d {
                        OwnerDraw::Pic { material, .. } => pics.push(material),
                        OwnerDraw::Text { text, .. } => texts.push(text),
                        _ => {}
                    }
                }
                if !shown(h::COMPASS_MENU, &env) {
                    return;
                }
                scoped += 1;
                let list = crate::play::cod4::weapon_list(s.gamestate().unwrap());
                let m40 = list.iter().position(|w| w == "m40a3_mp").unwrap();
                s.level.drawn_view = s.level.drawn_view.map(|v| crate::cod4_viewmodel::ViewPs {
                    weapon: m40 as u32 + 1,
                    weap_flags: 0,
                    pos_frac: 1.0,
                    ..v
                });
                let env = hud.env(s, now, &shell);
                for menu in [DPAD_MENU, h::COMPASS_MENU] {
                    assert!(!shown(menu, &env), "{menu} under the M40A3's scope");
                }
            }
        });
        println!("{pics:?} {texts:?}");
        assert!(scoped > 0, "no frame with both the dpad and the compass");
        assert_eq!(pics.len(), 2, "{pics:?}");
        assert_eq!(pics[0], NVG_ICON);
        // `BG_WeaponAmmo`: the launcher's clip and its reserve, one each.
        for t in ["  2", "[N]", "[5]"] {
            assert!(texts.iter().any(|x| x == t), "no {t:?} in {texts:?}");
        }
        // The dead hold no weapon and keep the launcher's slot, empty (0x457840).
        let mut dead = Vec::new();
        replay_in("play-1.7-kill-target.txt", true, |hud, s, now| {
            let (Some(l), Some(snap)) = (&hud.loaded, s.client().snapshots.last()) else {
                return;
            };
            if snap.ps.word(ps_word!("pm_type")) == PM_DEAD {
                let slots = hud.dpad(l, s, snap, &hud.env(s, now, &shell));
                let text = |d| match d {
                    OwnerDraw::Text { text, .. } => Some(text),
                    _ => None,
                };
                dead.push(slots.into_iter().filter_map(text).collect::<Vec<_>>());
            }
        });
        let empty = ["[N]", "  0", "[5]"];
        assert!(
            !dead.is_empty() && dead.iter().all(|t| *t == empty),
            "{dead:?}"
        );
    }

    /// The stock `scorebars` with 20 s to the blast, over a second of the wall clock.
    #[test]
    fn the_bomb_clocks_tenths_run_on_the_wall_clock() {
        use crate::harness::sim;
        let mut last = 0;
        let (hud, mut s) = replay("play-1.7-kill-target.txt", |_, _, now| last = now);
        if hud.loaded.is_none() {
            return;
        }
        let newest = s.client().snapshots.last().unwrap().server_time.raw();
        s.set_configstring_for_test(CS_GAME_END_TIME, &(newest + 20_000).to_string());
        let mut shell = Shell::cod4();
        shell.server_set("ui_bomb_timer", "1");
        let clock = sim::Clock::new();
        sim::install(Some(clock.clone()));
        let tenths: Vec<i32> = (0..10)
            .map(|_| {
                clock.stand_still(std::time::Duration::from_millis(100));
                let texts = hud.zone_menu_texts(&s, "scorebars", &shell, last);
                let tenth = texts.iter().find_map(|t| t.trim().strip_prefix("0:20."));
                tenth
                    .unwrap_or_else(|| panic!("{texts:?}"))
                    .parse()
                    .unwrap()
            })
            .collect();
        sim::install(None);
        let down = tenths.windows(2).all(|t| t[1] == (t[0] + 9) % 10);
        assert!(down, "a tenth each 100 ms: {tenths:?}");
    }

    /// vcod's default bind, F (cod4-hud.md 8).
    #[test]
    fn kill_capture_names_the_activate_key() {
        let shell = Shell::cod4();
        let mut texts = std::collections::BTreeSet::new();
        let (hud, _) = replay("play-1.7-kill-target.txt", |hud, s, now| {
            let Some(snap) = s.client().snapshots.last() else {
                return;
            };
            for e in h::hud_elems(&snap.ps) {
                if let Some(t) = hud.elem_text(s, &e, now, &shell) {
                    texts.insert(t);
                }
            }
        });
        if hud.loaded.is_none() {
            return;
        }
        println!("{texts:?}");
        assert!(texts.iter().all(|t| !t.contains("[{")), "{texts:?}");
        assert!(texts.contains("Press^3 F ^7to respawn"), "{texts:?}");
    }
}
