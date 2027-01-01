//! The score list: its scroll keys, the `score` requests, the fade and the board's rows.

use vcod_cod4::hud::{self as h, Scores};
use vcod_cod4::net::parse::Snapshot;

use super::assets::Loaded;
use super::text::line;
use super::weapon_info::{VOICE_OFF, VOICE_ON};
use super::{Cod4Hud, image_of, quad};
use crate::cod4_scoreboard::PingGraph;
use crate::console::shell::Shell;
use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use crate::play::cod4::Cod4Session;

impl Cod4Hud {
    /// `CG_ScoresDown`, `CG_ScoresUp` at drawn time `now`; true when a `score` request is due.
    pub(crate) fn set_scores(&mut self, down: bool, now: i32) -> bool {
        if !down {
            if self.show_scores {
                self.show_scores = false;
                self.scores_top.set(0);
                self.score_fade_at = Some(now);
            }
            return false;
        }
        if !self.show_scores {
            self.scores_top.set(0);
        }
        self.show_scores = true;
        self.score_request(now)
    }

    /// `Scoreboard_HandleInput` (`iw3mp.exe` 0x44a2c0): the board scrolls only while `+scores` is
    /// held; true when the key is the board's, which then reaches no bind (`CL_KeyEvent`).
    pub(crate) fn scoreboard_key(&mut self, key: &str, step: i32) -> bool {
        if !self.show_scores {
            return false;
        }
        let top = self.scores_top.get();
        match key {
            "PGDN" | "KP_PGDN" | "MWHEELDOWN" => {
                let (off_bottom, total) = self.scores_off_bottom.get();
                if off_bottom {
                    self.scores_top.set((top + step).min(total));
                }
            }
            "PGUP" | "KP_PGUP" | "MWHEELUP" => {
                if top > 1 {
                    self.scores_top.set((top - step).max(1));
                }
            }
            _ => return false,
        }
        true
    }

    /// `UpdateScores`: while the board draws, a `score` every 2 s.
    pub(crate) fn score_request(&mut self, now: i32) -> bool {
        if self
            .scores_asked
            .is_some_and(|t| now.wrapping_sub(t) <= 2000)
        {
            return false;
        }
        self.scores_asked = Some(now);
        true
    }

    /// 1 while shown or at intermission, then a 100 ms fade (`CG_FadeColor(time, scoreFadeTime,
    /// 100, 100)`); `None` once gone.
    pub(crate) fn scoreboard_fade(&self, snap: &Snapshot, now: i32) -> Option<f32> {
        if self.show_scores || snap.ps.word(vcod_cod4::ps_word!("pm_type")) == h::PM_INTERMISSION {
            return Some(1.0);
        }
        let t = now.wrapping_sub(self.score_fade_at?);
        (0..100).contains(&t).then_some(1.0 - t as f32 / 100.0)
    }
}

impl Cod4Hud {
    /// The board's pieces on the grid (`cod4_scoreboard::layout`).
    pub(super) fn scoreboard(
        &self,
        l: &Loaded,
        s: &Cod4Session,
        snap: &Snapshot,
        sp: &ScreenPlacement,
        fade: f32,
        shell: &Shell,
    ) -> Vec<crate::cod4_scoreboard::Piece> {
        // `CG_DrawScoreboard` draws the backdrop whether or not a `b`
        // came: until one does, the board has no rows.
        let none = Scores::default();
        let scores = self.scores.as_ref().unwrap_or(&none);
        let gs = s.gamestate();
        let cs = |i: u16| s.configstring(i);
        let dvar = |n: &str| self.server_dvar(s, n);
        let localize = |k: &str| match self.localized() {
            Some(loc) => loc.get(k).map_or_else(|| k.to_string(), str::to_string),
            None => k.to_string(),
        };
        let font = |scale: f32| l.fonts.pick(h::scoreboard::FONT, scale, sp);
        let rank_icon =
            |r: i32, p: i32| l.rank_icons.get(&(r, p)).filter(|m| !m.is_empty()).cloned();
        let rank_level = |r: i32| l.rank_levels.get(&r).cloned();
        let talk_icon = |c: u32| {
            if s.menus.is_muted(c) {
                Some(VOICE_OFF)
            } else {
                s.is_talking(c).then_some(VOICE_ON)
            }
        };
        let host = gs
            .and_then(|g| crate::play::cod4::info_value(g.configstring(0), "sv_hostname"))
            .unwrap_or_default();
        let address = s.server();
        let mut inputs = crate::cod4_scoreboard::Inputs {
            scores,
            snap,
            own: gs.map_or(0, |g| g.client_num as u32),
            grid_width: sp.real_size[0] / sp.virtual_to_real[0],
            fade,
            host_name: host,
            address: address.map_or_else(|| localize("CGAME_LISTENSERVER"), |a| a.to_string()),
            configstring: &cs,
            dvar: &dvar,
            localize: &localize,
            font: &font,
            rank_icon: &rank_icon,
            rank_level: &rank_level,
            talk_icon: &talk_icon,
            top: self.scores_top.get(),
            height: shell.cvar_f32("cg_scoreboardHeight"),
            ping_graph: PingGraph::read(shell),
        };
        let entries = crate::cod4_scoreboard::entries(&inputs);
        inputs.top = crate::cod4_scoreboard::first_line(&inputs, &entries);
        self.scores_top.set(inputs.top);
        let board = crate::cod4_scoreboard::layout(&inputs, &entries);
        let total = crate::cod4_scoreboard::total_lines(&inputs, &entries);
        self.scores_off_bottom.set((board.off_bottom, total));
        board.pieces
    }

    /// The board's pieces on the newest snapshot, as `build` draws them.
    #[cfg(test)]
    pub(crate) fn board_pieces(
        &self,
        s: &Cod4Session,
        shell: &Shell,
    ) -> Vec<crate::cod4_scoreboard::Piece> {
        let (Some(l), Some(snap)) = (&self.loaded, s.client().snapshots.last()) else {
            return Vec::new();
        };
        let sp = ScreenPlacement::new(1280.0, 960.0);
        self.scoreboard(l, s, snap, &sp, 1.0, shell)
    }

    /// As `build` puts them on a `size` window.
    #[cfg(test)]
    pub(crate) fn board_quads(
        &self,
        s: &Cod4Session,
        size: (f32, f32),
        shell: &Shell,
    ) -> Vec<HudQuad> {
        let (Some(l), Some(snap)) = (&self.loaded, s.client().snapshots.last()) else {
            return Vec::new();
        };
        let sp = ScreenPlacement::cod4(size.0, size.1);
        let mut out = Vec::new();
        for p in self.scoreboard(l, s, snap, &sp, 1.0, shell) {
            self.draw_piece(l, &sp, &p, &mut out);
        }
        out
    }

    /// Left and top aligned (`UI_DrawText`, `UI_DrawHandlePic` with `horzAlign` 1, `vertAlign` 0).
    pub(super) fn draw_piece(
        &self,
        l: &Loaded,
        sp: &ScreenPlacement,
        p: &crate::cod4_scoreboard::Piece,
        out: &mut Vec<HudQuad>,
    ) {
        use crate::cod4_scoreboard::Piece as P;
        match p {
            P::Text {
                text: t,
                x,
                y,
                scale,
                rgba,
            } => {
                let font = (h::scoreboard::FONT, *scale);
                line(l, sp, font, t, [*x, *y], [1, 0], *rgba, out);
            }
            P::Pic {
                material,
                x,
                y,
                w,
                h,
                rgba,
            } => {
                if let Some(tex) = image_of(l, material) {
                    let (rx, rw) = sp.axis(0, *x, *w, 1);
                    let (ry, rh) = sp.axis(1, *y, *h, 0);
                    out.push(quad(rx, ry, rw, rh, *rgba, tex, false));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::tests::{FIXTURES, not_prewarmed, replay};

    /// `Scoreboard_HandleInput`.
    #[test]
    fn the_scoreboard_scrolls_only_while_held_and_within_its_lines() {
        let mut hud = Cod4Hud::default();
        assert!(!hud.scoreboard_key("PGDN", 4), "a hidden board");
        hud.show_scores = true;
        hud.scores_off_bottom.set((false, 20));
        assert!(hud.scoreboard_key("MWHEELDOWN", 4));
        assert_eq!(hud.scores_top.get(), 0, "nothing below");
        hud.scores_off_bottom.set((true, 6));
        assert!(hud.scoreboard_key("KP_PGDN", 4));
        assert_eq!(hud.scores_top.get(), 4);
        assert!(hud.scoreboard_key("PGDN", 4));
        assert_eq!(hud.scores_top.get(), 6, "to the last line");
        assert!(hud.scoreboard_key("PGUP", 4));
        assert_eq!(hud.scores_top.get(), 2);
        assert!(hud.scoreboard_key("MWHEELUP", 4));
        assert_eq!(hud.scores_top.get(), 1, "the first line");
        assert!(!hud.scoreboard_key("TAB", 4));
        let edge = i32::MAX - 10;
        assert!(hud.score_request(edge));
        assert!(
            !hud.score_request(edge.wrapping_add(1000)),
            "across the wrap"
        );
        assert!(hud.score_request(edge.wrapping_add(2001)));
        hud.show_scores = false;
        hud.score_fade_at = Some(edge);
        let mut snap = crate::cod4_scoreboard::tests::snapshot(Vec::new());
        snap.ps.words.resize(vcod_cod4::ps_word!("pm_type") + 1, 0);
        let fade = hud.scoreboard_fade(&snap, edge.wrapping_add(50));
        assert_eq!(fade, Some(0.5));
    }

    /// As a live server that has not answered `score` leaves it; the bars hide under the board's
    /// menu (`uiActive()`).
    #[test]
    fn cod4_scores_held_with_no_list_draws_the_board() {
        if vcod_cod4::testing::cod4_install().is_none() {
            return;
        }
        let mut last = 0;
        let (mut hud, s) = replay("play-1.7-kill-target.txt", |_, _, now| last = now);
        assert!(hud.scores.is_none(), "the capture carries no `b`");
        let shell = Shell::cod4();
        let size = (1280.0, 960.0);
        let bars = hud.bar_quads(&s, &shell, last);
        let without = hud.build(&s, size, last, None, &shell).len() - bars;
        hud.set_scores(true, last);
        let with = hud.build(&s, size, last, None, &shell).len();
        assert_eq!(
            hud.bar_quads(&s, &shell, last),
            0,
            "the bars under the board"
        );
        assert!(with > without + 4, "{without} quads, {with} with the board");
    }

    /// The target holds `+scores` from the first frame (cod4-hud.md 7).
    #[test]
    fn score_capture_draws_both_players_on_the_board() {
        let mut held = false;
        let mut board: Vec<crate::cod4_scoreboard::Piece> = Vec::new();
        let mut quads = 0;
        let mut images = None;
        let text =
            std::fs::read_to_string(format!("{FIXTURES}/play-1.7-score-target.txt")).unwrap();
        let mut s = Cod4Session::open_capture(&text).unwrap();
        let mut hud = Cod4Hud::default();
        if let Some(install) = vcod_cod4::testing::cod4_install() {
            hud.load(install.home(), "mp_crash");
        }
        let mut ms = 0.0;
        while !s.finished() {
            ms += 1000.0 / 60.0;
            s.step(ms).unwrap();
            let fired = s.take_fired();
            let Some(scene) = s.scene() else { continue };
            if !held {
                held = true;
                hud.set_scores(true, scene.render_time);
            }
            hud.update(&mut s, &fired, scene.server_time, (1280.0, 960.0));
            if let (Some(l), Some(snap)) = (&hud.loaded, s.client().snapshots.last()) {
                let sp = ScreenPlacement::new(1280.0, 960.0);
                board = hud.scoreboard(l, &s, snap, &sp, 1.0, &Shell::cod4());
                let q = hud.build(&s, (1280.0, 960.0), scene.render_time, None, &Shell::cod4());
                let images = images.get_or_insert_with(|| hud.level_images(&s, &Shell::cod4()));
                assert_eq!(not_prewarmed(images, &q), [""; 0], "read in play");
                quads = q.len();
            }
        }
        // `b 2 10 0 750 1 10 <ping> 0 0 1 0 0 0 <ping> 1 0 0 0`: the
        // shooter (client 1) 10 points and a kill, the target a death.
        let sc = hud.scores.as_ref().expect("a `b` came");
        assert_eq!(sc.team_scores, [10, 0]);
        let row = |c: i32| sc.rows.iter().find(|r| r.client == c).unwrap();
        assert_eq!((row(1).score, row(1).kills, row(1).deaths), (10, 1, 0));
        assert_eq!((row(0).score, row(0).kills, row(0).deaths), (0, 0, 1));
        if hud.loaded.is_none() {
            return;
        }
        let texts: Vec<(&str, f32, f32)> = board
            .iter()
            .filter_map(|p| match p {
                crate::cod4_scoreboard::Piece::Text { text, x, y, .. } => {
                    Some((text.as_str(), *x, *y))
                }
                _ => None,
            })
            .collect();
        println!("{texts:?}, {quads} quads");
        let at = |t: &str| {
            texts
                .iter()
                .find(|x| x.0 == t)
                .unwrap_or_else(|| panic!("no {t}: {texts:?}"))
        };
        // Both banners (`MPUI_MARINES_SHORT`, `MPUI_OPFOR_SHORT`), our
        // own (allies) first, each with its one player.
        let (allies, opfor) = (at("Marines"), at("OpFor"));
        assert!(allies.2 < opfor.2, "{texts:?}");
        let (target, shooter) = (at("target"), at("shooter"));
        assert!(allies.2 < target.1.max(target.2) && target.2 < opfor.2 && opfor.2 < shooter.2);
        // The server's line stands on the board's foot, the board in the screen's middle.
        let mut shell = Shell::cod4();
        let foot = |shell: &Shell| match hud.board_pieces(&s, shell).first() {
            Some(crate::cod4_scoreboard::Piece::Text { y, .. }) => *y,
            other => panic!("{other:?}"),
        };
        let own = foot(&shell);
        shell.server_set("cg_scoreboardHeight", "300");
        assert_eq!(own - foot(&shell), 67.5, "cg_scoreboardHeight 300");
        assert!(
            texts.iter().any(|t| t.0 == "10" && t.2 == shooter.2),
            "{texts:?}"
        );
        assert!(
            texts.iter().filter(|t| t.0 == "( 1 )").count() == 2,
            "{texts:?}"
        );
        // A capture has no server.
        for h in [
            "Score",
            "Kills",
            "Assists",
            "Deaths",
            "Ping",
            "Listen Server",
        ] {
            at(h);
        }
        let pics = board
            .iter()
            .filter(|p| matches!(p, crate::cod4_scoreboard::Piece::Pic { .. }))
            .count();
        assert!(pics >= 4, "{board:?}");
        // The board's menu: not beside the script menu a match ends with, nor on a server that
        // precaches none (cod4-hud.md 23).
        let shell = Shell::cod4();
        let menu = |s: &Cod4Session| {
            use vcod_cod4::menuexp::Env;
            let drawn = hud.build(s, (1280.0, 960.0), 0, None, &shell).len();
            (hud.env(s, 0, &shell).menu_open("scoreboard"), drawn)
        };
        let (defs, tables) = hud.script_menus().unwrap();
        s.menus.set_defs(defs.clone(), tables.clone());
        let gs = s.gamestate().unwrap().clone();
        let slot = |name| crate::play::cod4_menus::menu_slot(&gs, name).unwrap();
        let (open, with_menu) = menu(&s);
        assert!(open);
        let popup = format!("t {}", slot("popup_unlock"));
        s.menus.command(popup.as_bytes(), &gs);
        assert!(!menu(&s).0, "beside popup_unlock");
        s.menus.command(b"u", &gs);
        assert_eq!(menu(&s), (true, with_menu));
        let precached = crate::play::cod4_menus::CS_SCRIPT_MENUS + slot("scoreboard");
        s.set_configstring_for_test(precached, "");
        let (open, without) = menu(&s);
        assert!(!open && without < with_menu, "{without} of {with_menu}");
        assert!(quads > 100, "{quads}");
    }
}
