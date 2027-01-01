//! The game messages: kill lines, chat, message windows, centre print, say line, vote and the
//! killcam's text.

use vcod_cod4::es_word;
use vcod_cod4::net::delta::EntityState;
use vcod_cod4::net::parse::Snapshot;
use vcod_cod4::scriptmenu::LayoutItem;
use vcod_common::fguard;

use super::assets::Loaded;
use super::text::{MESSAGE_SCALE, line, styled, text, wrap_message};
use super::{
    CENTER_MS, CENTER_SCALE, CENTER_Y, CS_VOTE_NO, CS_VOTE_STRING, CS_VOTE_TIME, CS_VOTE_YES,
    Cod4Hud, EF_VOTED, FADE_IN_MS, FADE_OUT_MS, ICON_SIZE, Line, MSG_LINES, MSG_MS, MSG_SPARE,
    Piece, SCROLL_MS, image_of, in_killcam, quad,
};
use super::{text_height, text_width};
use crate::console::shell::Shell;
use crate::hud::HudQuad;
use crate::hud::chat::StripStyle;
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::font::{self, Font};
use crate::play::cod4::{Cod4Session, ET_EVENTS, client_name, client_team};

/// The hints' letters and their step, grid units.
const HINT_HEIGHT: f32 = 10.0;

/// One white line at a baseline, grid units.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FollowLine {
    pub(super) text: String,
    font: i32,
    height: f32,
    at: [f32; 2],
    align: [i32; 2],
}

impl Cod4Hud {
    /// `CG_Obituary`: a kill line, `^8` for the team of `own`, our client, and `^9` for the other,
    /// and a centre print for the drawn player's kill or death; nothing in the killcam
    /// (`ps.deltaTime` set).
    pub(super) fn obituary(&mut self, snap: &Snapshot, e: &EntityState, own: u32, now: i32) {
        let victim = e.0[es_word!(ET_EVENTS, "otherEntityNum")];
        let attacker = e.0[es_word!(ET_EVENTS, "attackerEntityNum")];
        let parm = e.0[es_word!(ET_EVENTS, "eventParm")];
        let in_killcam = in_killcam(snap);
        let Some(v) = snap.client(victim) else { return };
        let team = |c| client_team(c) as u32;
        let me = snap.client(own).map_or(0, team);
        let colour = |t: u32| match (t, me) {
            (1 | 2, 1 | 2) if t == me => '8',
            (1 | 2, 1 | 2) => '9',
            _ => '7',
        };
        let victim_name = client_name(v);
        let attacker_c = (attacker < 64).then(|| snap.client(attacker)).flatten();
        if attacker < 64 && attacker_c.is_none() {
            return;
        }
        let attacker_name = match attacker_c {
            Some(a) if attacker != victim => Some((client_name(a), colour(team(a)))),
            _ => None,
        };
        let icon = self.kill_icon(parm);
        if !in_killcam {
            let teammate = attacker_c.is_some_and(|a| team(a) != 0 && team(a) == team(v));
            let drawn = snap.ps.word(vcod_cod4::ps_word!("clientNum"));
            let print = match &attacker_name {
                Some(_) if attacker == drawn => {
                    Some(obituary_print("CGAME_YOUKILLED", &victim_name, teammate))
                }
                Some((name, _)) if victim == drawn => {
                    Some(obituary_print("CGAME_YOUWEREKILLED", name, teammate))
                }
                _ => None,
            };
            if let Some(p) = print {
                self.center = Some((self.message(&p), now));
            }
            let mut pieces = Vec::new();
            if let Some((n, c)) = attacker_name {
                pieces.push(Piece::Text(format!("^{c}{n}^7 ")));
            }
            pieces.push(icon);
            pieces.push(Piece::Text(format!(" ^{}{victim_name}", colour(team(v)))));
            push_lines(&mut self.windows[0], 0, vec![pieces], now);
        }
    }

    /// `window` 0 is `iPrintLn`, 1 `iPrintLnBold`: `cg_gameMessageWidth` in font 0,
    /// `cg_gameBoldMessageWidth` in font 4 (`iw3mp.exe` 0x43dda0, 0x43de00).
    pub(super) fn push_message(&mut self, window: usize, t: &str, now: i32, size: (f32, f32)) {
        let t = self.message(t);
        let lines = match &self.loaded {
            Some(l) => {
                let font = [0, 4][window];
                let sp = ScreenPlacement::cod4(size.0, size.1);
                let font = l.fonts.pick(font, MESSAGE_SCALE, &sp);
                wrap_message(font, &t, self.places.widths[window])
            }
            _ => t.split('\n').map(str::to_string).collect(),
        };
        let lines = lines.into_iter().map(|l| vec![Piece::Text(l)]).collect();
        push_lines(&mut self.windows[window], window, lines, now);
    }

    /// A means of death (`parm & 0x80`) picks one of the `killicon*` materials, else the weapon's
    /// `killIcon`.
    fn kill_icon(&self, parm: u32) -> Piece {
        let icon = |m: &str, w: f32| Piece::Icon {
            material: m.to_string(),
            w,
            h: ICON_SIZE,
            flip: false,
        };
        if parm & 0x80 != 0 {
            return icon(
                crate::hud::killfeed::iw_mod_icon(parm & 0x7f, true),
                ICON_SIZE,
            );
        }
        let weapon = self.weapon_name(parm);
        let Some(k) = self
            .loaded
            .as_ref()
            .and_then(|l| l.kill_icons.get(weapon.as_deref()?))
        else {
            return icon("killicondied", ICON_SIZE);
        };
        let (w, h) = match k.ratio {
            1 => (2.0 * ICON_SIZE, ICON_SIZE),
            2 => (2.0 * ICON_SIZE, 0.5 * ICON_SIZE),
            _ => (ICON_SIZE, ICON_SIZE),
        };
        Piece::Icon {
            material: k.material.clone(),
            w,
            h,
            flip: k.flip,
        }
    }

    /// The first window's lines with an icon, for the replay gates.
    #[cfg(test)]
    pub(crate) fn kill_lines(&self) -> usize {
        let icon = |p: &Piece| matches!(p, Piece::Icon { .. });
        let lines = self.windows[0].iter();
        lines.filter(|l| l.pieces.iter().any(icon)).count()
    }

    fn weapon_name(&self, n: u32) -> Option<String> {
        self.weapons.get((n as usize).checked_sub(1)?).cloned()
    }
}

/// `iw3mp.exe` 0x435819, before localization: the other player's name alone, or for a teammate
/// `&&2`, his word, first.
fn obituary_print(key: &str, name: &str, teammate: bool) -> String {
    if teammate {
        format!("{key}\u{15}^1&&2^7 {name}^7\u{14}CGAME_TEAMMATE")
    } else {
        format!("{key}\u{15}{name}")
    }
}

/// One print's lines onto window `i` (`iw3mp.exe` 0x45d610, cod4-hud.md 4): each fades out the
/// print of the line [`MSG_LINES`] above it, and [`MSG_SPARE`] more lines have room to do so.
fn push_lines(window: &mut Vec<Line>, i: usize, lines: Vec<Vec<Piece>>, now: i32) {
    let gone = window
        .iter()
        .take_while(|l| now.wrapping_sub(l.end) >= 0)
        .count();
    window.drain(..gone);
    let print = window.last().map_or(0, |l| l.print.wrapping_add(1));
    let mut end = now.wrapping_add(MSG_MS[i]);
    for pieces in lines {
        if window.len() == MSG_LINES[i] + MSG_SPARE {
            window.remove(0);
        }
        window.push(Line {
            pieces,
            at: now,
            end,
            print,
        });
        if let Some(out) = window.len().checked_sub(MSG_LINES[i] + 1) {
            let out = window[out].print;
            let cut = now.wrapping_add(FADE_OUT_MS[i]);
            let sooner = |at: i32| if cut.wrapping_sub(at) < 0 { cut } else { at };
            for l in window.iter_mut().filter(|l| l.print == out) {
                l.end = sooner(l.end);
            }
            if out == print {
                end = sooner(end);
            }
        }
    }
}

impl Line {
    /// 0x460e50: the fade in times the fade out.
    fn alpha(&self, i: usize, now: i32) -> f32 {
        let step = |ms: i32, over: i32| fguard::clamp(ms as f32 / over as f32, 0.0, 1.0);
        let since = now.wrapping_sub(self.at);
        step(since, FADE_IN_MS[i]) * step(self.end.wrapping_sub(now), FADE_OUT_MS[i])
    }
}

/// In grid units: smaller on a window over 768 lines (`iw3mp.exe` 0x42d121, 0x45cb00, 0x42ed76).
fn font_size(sp: &ScreenPlacement) -> f32 {
    if sp.real_size[1] > 768.0 { 10.0 } else { 16.0 }
}

/// `Con_DrawSay`: white, font 0 at [`font_size`], its top 24 under `cg_hudSayPosition` (`pos`).
pub(super) fn draw_say(
    l: &Loaded,
    field: &crate::hud::ChatField,
    sp: &ScreenPlacement,
    pos: [f32; 2],
    out: &mut Vec<HudQuad>,
) {
    let scale = font_size(sp) / 48.0;
    let key = if field.team { "EXE_SAYTEAM" } else { "EXE_SAY" };
    let label = format!("{}: ", l.localized.get(key).unwrap_or(key));
    let f = l.fonts.pick(0, scale, sp);
    let px = scale / f.unit_scale();
    let th = text_height(scale);
    let (x, _) = sp.axis(0, pos[0], 0.0, 1);
    let (y, _) = sp.axis(1, pos[1] + 24.0, th, 1);
    let k = sp.virtual_to_real[1];
    let y = y + f.ascent(px * k);
    let w = text(f, &label, x, y, px * k, [1.0; 4], out);
    let shown = field.shown(|t| font::measure(f, t, px));
    text(f, &format!("{shown}_"), x + w, y, px * k, [1.0; 4], out);
}

impl Cod4Hud {
    /// `CG_DrawVote` (`iw3mp.exe` 0x42ed50, cod4-hud.md 14): the running vote's two lines, with the
    /// bound keys until the player voted (`eFlags` 0x100000).
    pub(super) fn draw_vote(
        &self,
        l: &Loaded,
        s: &Cod4Session,
        snap: &Snapshot,
        sp: &ScreenPlacement,
        now: i32,
        shell: &Shell,
        out: &mut Vec<HudQuad>,
    ) {
        let Some(end) = self.vote_end(s) else {
            return;
        };
        let loc = |k: &str| l.localized.get(k).unwrap_or(k).to_string();
        let count = |i: u16| vcod_common::text::atoi(&s.configstring(i));
        let what = self.message(&s.configstring(CS_VOTE_STRING));
        let secs = (end.wrapping_sub(now) / 1000).max(0);
        let first = format!("{}({secs}):{what}", loc("CGAME_VOTE"));
        let (yes, no) = (count(CS_VOTE_YES), count(CS_VOTE_NO));
        let second = if snap.ps.word(vcod_cod4::ps_word!("eFlags")) & EF_VOTED != 0 {
            format!("{}:{yes}, {}:{no}", loc("CGAME_YES"), loc("CGAME_NO"))
        } else {
            let key = |cmd: &str| match shell.key_text(cmd, &l.localized) {
                Some(_) => self.key_binding(shell, cmd),
                None => cmd.to_string(),
            };
            format!(
                "{}({}):{yes}, {}({}):{no}",
                loc("CGAME_YES"),
                key("vote yes"),
                loc("CGAME_NO"),
                key("vote no")
            )
        };
        let size = font_size(sp);
        let [x, y] = self.places.vote;
        for (k, said) in [first, second].iter().enumerate() {
            // UI_DrawText's y is the baseline, a font size under the last.
            let at = [x, y + size * (k + 1) as f32];
            line(l, sp, (0, size / 48.0), said, at, [1, 1], [1.0; 4], out);
        }
    }

    /// In server time, when configstring 13 names a vote of this server (`sv_serverid` in the
    /// system info).
    fn vote_end(&self, s: &Cod4Session) -> Option<i32> {
        let cs = s.configstring(CS_VOTE_TIME);
        let mut w = cs.split_whitespace().map(vcod_common::text::atoi);
        let (end, id) = (w.next()?, w.next()?);
        let ours = crate::play::cod4::info_value(s.configstring(1).as_bytes(), "sv_serverid")
            .map_or(0, |v| vcod_common::text::atoi(&v));
        (end != 0 && id == ours).then_some(end)
    }

    /// 150 under the screen's middle, for `cg_centertime`.
    pub(super) fn draw_center(
        &self,
        l: &Loaded,
        sp: &ScreenPlacement,
        now: i32,
        out: &mut Vec<HudQuad>,
    ) {
        let Some((said, at)) = &self.center else {
            return;
        };
        if now.wrapping_sub(*at) >= CENTER_MS {
            return;
        }
        let w = text_width(l.fonts.pick(0, CENTER_SCALE, sp), said, CENTER_SCALE);
        let at = [-0.5 * w, CENTER_Y];
        line(l, sp, (0, CENTER_SCALE), said, at, [2, 2], [1.0; 4], out);
    }

    /// What a follower reads over the player's view: the keys his `otherFlags` allow and whom he
    /// watches (`iw3mp.exe` 0x42f180, 0x42f3e0, cod4-hud.md 26).
    pub(super) fn follow_lines(
        &self,
        snap: &Snapshot,
        menu: bool,
        shell: &Shell,
    ) -> Vec<FollowLine> {
        let flags = snap.ps.word(vcod_cod4::ps_word!("otherFlags"));
        let mut out = Vec::new();
        let hint = |key: &str, cmds: &[&str], row: usize| FollowLine {
            text: self
                .message(key)
                .replace("&&1", &self.first_key(shell, cmds)),
            font: 0,
            height: HINT_HEIGHT,
            at: [240.0, 416.0 + row as f32 * HINT_HEIGHT],
            align: [0, 0],
        };
        if flags & 8 != 0 && !menu {
            let previous = ["+toggleads_throw", "+speed_throw", "+speed", "toggleads"];
            out.push(hint("PLATFORM_FOLLOWNEXTPLAYER", &["+attack"], 0));
            out.push(hint("PLATFORM_FOLLOWPREVIOUSPLAYER", &previous, 1));
        }
        if flags & 0x10 != 0 && !menu {
            let stop = ["+melee", "+melee_breath"];
            out.push(hint("PLATFORM_FOLLOWSTOP", &stop, out.len()));
        }
        let viewed = snap.ps.word(vcod_cod4::ps_word!("clientNum"));
        if flags & 2 != 0
            && !in_killcam(snap)
            && let Some(c) = snap.client(viewed)
        {
            let head = |text: String, y: f32| FollowLine {
                text,
                font: 6,
                height: 16.0,
                at: [0.0, y],
                align: [7, 1],
            };
            out.push(head(self.message("CGAME_FOLLOWING"), 20.0));
            out.push(head(client_name(c), 36.0));
        }
        out
    }

    /// What the live gate reads.
    #[cfg(test)]
    pub(crate) fn follow_texts(&self, s: &Cod4Session, shell: &Shell) -> Vec<String> {
        let snap = s.client().snapshots.last().unwrap();
        let lines = self.follow_lines(snap, false, shell);
        lines.into_iter().map(|p| p.text).collect()
    }

    pub(super) fn draw_follow(
        &self,
        l: &Loaded,
        lines: &[FollowLine],
        sp: &ScreenPlacement,
        out: &mut Vec<HudQuad>,
    ) {
        for p in lines {
            let scale = p.height / 48.0;
            let f = l.fonts.pick(p.font, scale, sp);
            let px = scale / f.unit_scale();
            let w = text_width(f, &p.text, scale);
            let x = p.at[0] - if p.align[0] == 7 { 0.5 * w } else { 0.0 };
            let (rx, _) = sp.axis(0, x, w, p.align[0]);
            let (ry, _) = sp.axis(1, p.at[1], 0.0, p.align[1]);
            let px = px * sp.virtual_to_real[1];
            text(f, &p.text, rx, ry, px, [1.0; 4], out);
        }
    }

    /// The window item `it` names, at its rect (`iw3mp.exe` 0x553b00): the lines grow up from it in
    /// mode 1, a new one pushing the rest up as it comes, and down in mode 0 (0x460f30, cod4-hud.md
    /// 4).
    pub(super) fn draw_window(
        &self,
        l: &Loaded,
        it: &LayoutItem,
        sp: &ScreenPlacement,
        now: i32,
        out: &mut Vec<HudQuad>,
    ) {
        let [i, mode] = it.msg_window;
        let Some((i, lines)) =
            (usize::try_from(i).ok()).and_then(|i| Some((i, self.windows.get(i)?)))
        else {
            return;
        };
        let lines: Vec<&Line> = lines
            .iter()
            .filter(|x| x.end.wrapping_sub(now) > 0)
            .collect();
        let f = l.fonts.pick(it.font, it.text_scale, sp);
        let h = (48.0 * it.text_scale).round();
        let n = lines.len();
        let slid: f32 = lines
            .iter()
            .map(|x| {
                (h * fguard::clamp(1.0 - now.wrapping_sub(x.at) as f32 / SCROLL_MS, 0.0, 1.0))
                    .round()
            })
            .sum();
        for (row, line) in lines.iter().enumerate() {
            let y = match mode {
                1 => it.rect[1] + slid - (n - row) as f32 * h,
                _ => it.rect[1] + row as f32 * h,
            };
            self.draw_line(l, f, it, [y, h], line, line.alpha(i, now), sp, out);
        }
    }

    /// `y` is the baseline and `h` the font height, grid units; an icon is font heights wide and
    /// tall, centred on the text.
    fn draw_line(
        &self,
        l: &Loaded,
        f: &Font,
        it: &LayoutItem,
        [y, h]: [f32; 2],
        line: &Line,
        alpha: f32,
        sp: &ScreenPlacement,
        out: &mut Vec<HudQuad>,
    ) {
        let px = h / 48.0 / f.unit_scale();
        let width: f32 = line
            .pieces
            .iter()
            .map(|p| match p {
                Piece::Text(t) => font::measure(f, t, px),
                Piece::Icon { w, .. } => w * h,
            })
            .sum();
        let x = match it.text_align {
            1 => it.rect[0] - (0.5 * width).trunc(),
            2 => it.rect[0] - width.trunc(),
            _ => it.rect[0],
        };
        let (mut rx, _) = sp.axis(0, x, width, it.align[0]);
        let (ry, rh) = sp.axis(1, y - h, h, it.align[1]);
        let k = sp.virtual_to_real[1];
        let top = ry + rh - f.ascent(px * k);
        for p in &line.pieces {
            match p {
                Piece::Text(t) => {
                    let rgba = [1.0, 1.0, 1.0, alpha];
                    rx += styled(f, t, [rx, top], px * k, rgba, out);
                }
                Piece::Icon {
                    material,
                    w: iw,
                    h: ih,
                    flip,
                } => {
                    let (qw, qh) = (iw * rh, ih * rh);
                    if let Some(tex) = image_of(l, material) {
                        let qy = ry + 0.5 * (rh - qh);
                        out.push(quad(rx, qy, qw, qh, [1.0, 1.0, 1.0, alpha], tex, *flip));
                    }
                    rx += qw;
                }
            }
        }
    }

    /// The chat at `pos`, 1.7's strips and letter sizes (cod4-hud.md 4).
    pub(super) fn draw_chat(
        &self,
        l: &Loaded,
        sp: &ScreenPlacement,
        pos: [f32; 2],
        now: i32,
        out: &mut Vec<HudQuad>,
    ) {
        let size = font_size(sp);
        let f = l.fonts.pick(0, size / 48.0, sp);
        let bar = image_of(l, "hudcolorbar");
        let strips = StripStyle {
            font: f,
            size,
            pad: if sp.real_size[0] > 768.0 { 24.0 } else { 36.0 },
            bar: bar.as_deref(),
            text: &|s, [x, y], px, rgba, out| {
                text(f, s, x, y, px, rgba, out);
            },
        };
        self.chat.build_strips(&strips, now, sp, pos, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::tests::{not_prewarmed, replay, replay_on};

    /// Configstring 13's second number is `sv_serverid`; one naming another server draws nothing.
    #[test]
    fn cod4_vote_draws_while_it_runs() {
        if vcod_cod4::testing::cod4_install().is_none() {
            return;
        }
        let mut last = 0;
        let (mut hud, mut s) = replay("play-1.7-kill-target.txt", |_, _, now| last = now);
        let shell = Shell::cod4();
        let size = (1280.0, 960.0);
        let without = hud.build(&s, size, last, None, &shell).len();
        let id =
            crate::play::cod4::info_value(s.configstring(1).as_bytes(), "sv_serverid").unwrap();
        s.set_configstring_for_test(13, &format!("{} {id}", last + 20_000));
        s.set_configstring_for_test(14, "GAME_VOTE_MAPRESTART");
        s.set_configstring_for_test(15, "1");
        s.set_configstring_for_test(16, "0");
        let with = hud.build(&s, size, last, None, &shell).len();
        assert!(with > without + 20, "{without} quads, {with} with the vote");
        s.set_configstring_for_test(
            13,
            &format!("{} {}", last + 20_000, vcod_common::text::atoi(&id) + 1),
        );
        assert_eq!(hud.build(&s, size, last, None, &shell).len(), without);
        // The vote's count, then a centre print, across the wrap.
        let edge = i32::MAX - 100;
        let end = format!("{} {id}", edge.wrapping_add(20_000));
        s.set_configstring_for_test(13, &end);
        assert!(hud.build(&s, size, edge, None, &shell).len() > 20);
        hud.center = Some(("CGAME_YOUKILLED".into(), edge));
        hud.build(&s, size, edge.wrapping_add(200), None, &shell);
    }

    #[test]
    fn kill_capture_prints_one_kill_line_and_the_victims_centre_print() {
        let mut most = 0;
        let mut textures = std::collections::BTreeSet::new();
        let mut dead_maps = Vec::new();
        let (mut hud, mut s) = replay("play-1.7-kill-target.txt", |hud, s, now| {
            let dead = (s.client().snapshots.last()).is_some_and(|x| {
                x.ps.word(vcod_cod4::ps_word!("pm_type")) >= vcod_cod4::net::flags::PM_DEAD
            });
            let q = hud.build(
                s,
                (1280.0, 960.0),
                now,
                Some((glam::Vec3::ZERO, 90.0)),
                &Shell::cod4(),
            );
            most = most.max(q.len());
            if dead {
                let map = |q: &HudQuad| *q.texture == *"images/compass_map_mp_crash.iwi";
                dead_maps.push(q.iter().any(map));
            }
            textures.extend(q.into_iter().map(|q| q.texture));
        });
        // The killcam replays the obituary; only the live one prints
        // (`ps.deltaTime`, cod4-hud.md 3).
        assert_eq!(hud.kill_lines(), 1);
        assert!(hud.windows[1].is_empty() && hud.chat.held().is_empty());
        assert!(hud.scores.is_none(), "the capture carries no `b`");
        let line = &hud.windows[0][0].pieces;
        assert_eq!(line[0], Piece::Text("^9shooter^7 ".into()));
        assert!(matches!(&line[1], Piece::Icon { .. }), "{line:?}");
        assert_eq!(line[2], Piece::Text(" ^8target".into()));
        if let Some(l) = &hud.loaded {
            // `^8` is our own team's colour, `^9` the other's (0x45c740).
            let f = l.fonts.pick(0, 1.0, &ScreenPlacement::cod4(800.0, 600.0));
            let codes = font::coloured(f, "^8a^9b", [1.0; 4]);
            let codes: Vec<_> = codes.map(|(_, c)| [c[0], c[1], c[2]]).collect();
            let mut teams = ["g_TeamColor_Axis", "g_TeamColor_Allies"].map(|n| hud.team_rgb(&s, n));
            assert_ne!(teams[0], teams[1]);
            if s.own_team() == 2 {
                teams.reverse();
            }
            assert_eq!(codes, teams);
            let (center, _) = hud.center.as_ref().unwrap();
            assert_eq!(center, "Killed by shooter");
            assert!(
                matches!(&line[1], Piece::Icon { material, flip: true, .. } if material == "hud_icon_m16a4_grenade")
            );
            println!("most quads {most}, textures {textures:?}");
            assert!(
                textures.contains("$mip:images/gamefonts_pc.iwi"),
                "{textures:?}"
            );
            assert!(textures.iter().any(|t| t.contains("m16a4")), "{textures:?}");
            assert!(most > 100, "{most} quads");
            // cod4-hud.md 6: dead on the ground, before the killcam follows the killer.
            assert!(dead_maps.contains(&true), "{} dead frames", dead_maps.len());
            assert!(
                textures.contains("images/compass_map_mp_crash.iwi"),
                "{textures:?}"
            );
        }
        // The name in another case (cod4-hud.md 2).
        s.add_command_for_test("v cg_objectivetext hunt");
        hud.update(&mut s, &[], 0, (1280.0, 960.0));
        assert_eq!(hud.gametype_strings(&s).2, "hunt", "v cg_objectivetext");
        // A mirrored dvar (its value at 175) has the newer of its `v` and its `d`.
        s.set_configstring_for_test(175, "0 1 0");
        for (command, want) in [
            ("v g_teamcolor_myteam \"1 0 0\"", "1 0 0"),
            ("d 175 0 1 0", "0 1 0"),
        ] {
            s.add_command_for_test(command);
            hud.update(&mut s, &[], 0, (1280.0, 960.0));
            let got = hud.server_dvar(&s, "g_TeamColor_MyTeam");
            assert_eq!(got.as_deref(), Some(want), "{command}");
        }
    }

    /// cod4-hud.md 11 and 17.2: over the killer's view, on every frame of the killcam and never
    /// outside, with the victim's own body marked.
    #[test]
    fn kill_capture_draws_the_killcam_letterbox_title_and_timer() {
        let (mut frames, mut drawn, mut outside, mut marked) = (0, 0, 0, 0);
        let mut timers = std::collections::BTreeSet::new();
        let mut images = None;
        let shell = Shell::cod4();
        let (hud, _) = replay("play-1.7-kill-target.txt", |hud, s, now| {
            let (Some(l), Some(snap)) = (&hud.loaded, s.client().snapshots.last()) else {
                return;
            };
            let images = images.get_or_insert_with(|| hud.level_images(s, &shell));
            let sp = ScreenPlacement::new(1280.0, 960.0);
            let mut q = Vec::new();
            if in_killcam(snap) {
                frames += 1;
                let (menu, env) = (vcod_cod4::hud::KILLCAM_MENU, hud.env(s, now, &shell));
                hud.draw_zone_menu(l, menu, &env, s, snap, &shell, &sp, now, &mut q);
                for e in vcod_cod4::hud::hud_elems(&snap.ps)
                    .iter()
                    .filter(|e| e.kind == 9)
                {
                    timers.extend(hud.elem_text(s, e, now, &shell));
                }
            }
            let all = hud.build(s, (1280.0, 960.0), now, None, &shell);
            let view = crate::cod2_world_hud::WorldView {
                view_proj: glam::Mat4::from_scale(glam::Vec3::splat(1e-3)),
                right: glam::Vec3::X,
                up: glam::Vec3::Y,
                size: (1280.0, 960.0),
            };
            let mut signs = Cod4Hud::signs(s, false, &|_| None, &|_| glam::Vec3::ZERO);
            let own = hud.draw_signs(s, &signs, &view);
            let you = |q: &&crate::fx::sim::FxQuad| *q.shader == *"headiconyouinkillcam";
            let me = |e: &&EntityState| in_killcam(snap) && Some(e.number()) == s.own_client();
            let alive = snap.entities.iter().filter(me).count();
            assert_eq!(own.iter().filter(you).count(), alive);
            marked += alive;
            for p in &mut signs {
                (p.you, p.eflags, p.icon) = (false, 0x20_0000, 0);
            }
            let talking = hud.draw_signs(s, &signs, &view).len();
            let mates = signs.iter().filter(|p| p.team == p.viewer).count();
            assert_eq!(talking, mates, "a talk balloon over an enemy");
            // `talkingicon` is a `2d` material, which 1.7 draws nowhere in the scene.
            for (slot, name, drawn) in [(1, "headicon_american", true), (3, "talkingicon", false)] {
                assert_eq!(s.configstring(vcod_cod4::hud::CS_HEAD_ICONS + slot), name);
                for p in &mut signs {
                    (p.eflags, p.icon, p.icon_team) = (0, i32::from(slot), 0);
                }
                let q = hud.draw_signs(s, &signs, &view).len();
                assert_eq!(q, if drawn { signs.len() } else { 0 }, "{name}");
            }
            assert_eq!(not_prewarmed(images, &all), [""; 0], "read in play");
            let bars = |q: &[HudQuad]| {
                q.iter()
                    .filter(|q| q.rgba == [0.49, 0.05, 0.03, 0.5])
                    .count()
            };
            if in_killcam(snap) {
                let title = q.iter().filter(|q| q.rgba == [1.0; 4]).count();
                if bars(&q) == 2 && title == 7 && bars(&all) == 2 {
                    drawn += 1;
                    // The bars span the window: 112 of 480 rows each.
                    assert_eq!(
                        q[0].verts,
                        [[0.0, 0.0], [1280.0, 0.0], [1280.0, 224.0], [0.0, 224.0]]
                    );
                    // The title's baseline is its rect's y, 45.
                    let f = l.fonts.pick(6, 0.9, &sp);
                    let scale = 0.9 / f.unit_scale() * 2.0;
                    let style = font::TextStyle::cod4(6, 1.0, true);
                    let mut k = Vec::new();
                    font::layout_on(f, "K", [0.0, 90.0], scale, [1.0; 4], style, 1.0, &mut k);
                    let ys = |q: &HudQuad| q.verts.map(|v| v[1]);
                    let title = |q: &&HudQuad| q.rgba == [1.0; 4] && ys(q) == ys(&k[1]);
                    assert!(all.iter().any(|q| title(&q)), "its K on the baseline");
                }
            } else if bars(&all) != 0 {
                outside += 1;
            }
        });
        if hud.loaded.is_none() {
            return;
        }
        println!("{frames} killcam frames, timers {timers:?}");
        assert!(frames > 200 && marked > 50, "{frames} {marked}");
        assert_eq!(drawn, frames);
        assert_eq!(outside, 0);
        assert!(
            timers.contains("0:02.5") && timers.contains("0:00.0"),
            "{timers:?}"
        );
    }

    /// cod4-hud.md 3 and 4: from the death on, the line up to the killcam, which starts 2 s on, or
    /// to a menu.
    #[test]
    fn kill_capture_draws_the_obituary_line_and_centre_print() {
        let (mut icon, mut centre) = (Vec::new(), Vec::new());
        let (hud, _) = replay("play-1.7-kill-target.txt", |hud, s, now| {
            let q = hud.build(s, (1280.0, 960.0), now, None, &Shell::cod4());
            // `hud_icon_m16a4_grenade`'s image.
            let killed = |q: &&HudQuad| *q.texture == *"images/hud_m16a4_m203.iwi";
            if let Some(i) = q.iter().find(killed) {
                assert!(!in_killcam(s.client().snapshots.last().unwrap()));
                icon.push((now, i.verts[0][1], i.verts[2][1] - i.verts[0][1]));
            }
            let Some(l) = &hud.loaded else { return };
            let mut c = Vec::new();
            hud.draw_center(l, &ScreenPlacement::new(1280.0, 960.0), now, &mut c);
            // Every quad of it in the frame's HUD.
            if !c.is_empty()
                && c.iter().all(|c| {
                    q.iter()
                        .any(|x| x.verts == c.verts && *x.texture == *c.texture)
                })
            {
                centre.push(now);
            }
        });
        if hud.loaded.is_none() {
            return;
        }
        let span = |v: &[i32]| v.last().unwrap() - v.first().unwrap();
        println!(
            "icon {:?}..{:?}, centre {:?}..{:?}",
            icon.first(),
            icon.last(),
            centre.first(),
            centre.last()
        );
        // Up a line of 14 over 0.25 s; the icon is 0.7 lines tall, its middle on the text's.
        let (first, last) = (icon[0], *icon.last().unwrap());
        assert!((1500..=2500).contains(&(last.0 - first.0)), "{icon:?}");
        let near = |y: f32, h: f32| (last.1 - y).abs() < 0.1 && (last.2 - h).abs() < 0.1;
        assert!(near(778.2, 19.6), "{last:?}");
        assert!(first.1 > last.1 + 20.0, "{first:?}");
        assert!((4900..=5100).contains(&span(&centre)), "{}", span(&centre));
        assert!(first.0 < 50_000 && centre[0] < 50_000);
    }

    /// cod4-hud.md 4: a line every 0.2 s leaves four and those on their way out, and a print of
    /// two lines goes as one.
    #[test]
    fn a_line_pushed_off_its_window_fades_with_its_print() {
        let (mut hud, mut s) = replay("play-1.7-kill-target.txt", |_, _, _| {});
        let mut alphas_from = |from: i32, texts: &[&str], after: i32| {
            hud.windows = Default::default();
            for (k, t) in texts.iter().enumerate() {
                s.add_command_for_test(&format!("f \"{t}\""));
                let at = from.wrapping_add(200 * k as i32);
                hud.update(&mut s, &[], at, (1280.0, 960.0));
            }
            let now = from.wrapping_add(200 * (texts.len() as i32 - 1) + after);
            let shown = hud.windows[0]
                .iter()
                .filter(|l| l.end.wrapping_sub(now) > 0);
            shown.map(|l| l.alpha(0, now)).collect::<Vec<_>>()
        };
        let six = ["a", "b", "c", "d", "e", "f"];
        assert_eq!(
            alphas_from(i32::MAX - 500, &six, 100),
            [0.4, 0.8, 1.0, 1.0, 1.0, 0.4],
            "across the wrap"
        );
        let mut alphas = |texts: &[&str], after: i32| alphas_from(100_000, texts, after);
        assert_eq!(alphas(&six[..4], 200), [1.0, 1.0, 1.0, 0.8]);
        assert_eq!(alphas(&six, 100), [0.4, 0.8, 1.0, 1.0, 1.0, 0.4]);
        assert_eq!(alphas(&six, 500), [1.0; 4]);
        assert_eq!(
            alphas(&["a\nb", "c", "d", "e"], 300),
            [0.4, 0.4, 1.0, 1.0, 1.0]
        );
        let all_at_once = "a\nb\nc\nd\ne\nf\ng\nh";
        assert_eq!(alphas(&[all_at_once], 250), [0.5; 7], "the window's most");
    }

    /// `iw3mp.exe` 0x435819..0x4358bc.
    #[test]
    fn the_centre_print_goes_to_the_drawn_player() {
        use crate::cod4_scoreboard::tests::{client, snapshot};
        let drawn = vcod_cod4::ps_word!("clientNum");
        // Client 1 kills client 0; client 2 is ours.
        let print = |victims_team: u32, by: u32| {
            let mut snap = snapshot(vec![
                client(0, victims_team, 0, "Victim"),
                client(1, 2, 0, "Killer"),
                client(2, 2, 0, "Me"),
            ]);
            snap.ps.words.resize(drawn + 1, 0);
            snap.ps.words[drawn] = by;
            let mut e = EntityState::default();
            e.0[1] = 17;
            let f = EntityState::table(17).iter();
            let attacker = f.clone().find(|f| f.name == "attackerEntityNum");
            e.0[attacker.unwrap().word()] = 1;
            let mut hud = Cod4Hud::default();
            hud.obituary(&snap, &e, 2, 0);
            let line = &hud.windows[0][0].pieces;
            assert_eq!(line[0], Piece::Text("^8Killer^7 ".into()), "our team");
            hud.center.map(|(t, _)| t)
        };
        assert_eq!(print(1, 1).as_deref(), Some("CGAME_YOUKILLEDVictim"));
        assert_eq!(print(1, 0).as_deref(), Some("CGAME_YOUWEREKILLEDKiller"));
        assert_eq!(print(1, 2), None, "neither of them");
        assert!(print(2, 1).unwrap().ends_with("Victim^7CGAME_TEAMMATE"));
        let mut loc = vcod_common::localize::Localized::default();
        loc.insert("CGAME_YOUKILLED", "You killed &&1");
        loc.insert("CGAME_TEAMMATE", "TEAMMATE");
        let team_kill = loc.message(&obituary_print("CGAME_YOUKILLED", "Bob", true));
        assert_eq!(team_kill, "You killed ^1TEAMMATE^7 Bob^7", "a team kill");
    }

    #[test]
    fn spectator_capture_carries_the_walkers_chat_line() {
        // The line on the frame it came, under `cvars`.
        let shown = |cvars: &str| {
            let mut shell = Shell::cod4();
            shell.execute(cvars);
            let mut hud = Cod4Hud::default();
            hud.read_cvars(&shell);
            let mut line = None;
            let (hud, _) = replay_on(hud, "play-1.7-spec.txt", false, |hud, _, _| {
                line = line.take().or_else(|| hud.chat.held().pop());
            });
            assert_eq!(hud.kill_lines(), 0);
            line.map(|(_, text, _)| text)
        };
        let text = "^9walker^7: ^7vcod probe here";
        assert_eq!(shown("").as_deref(), Some(text));
        for off in ["cg_chatHeight 0", "cg_chatTime 0", "cg_teamChatsOnly 1"] {
            assert_eq!(shown(off), None, "{off}");
        }
    }

    /// Each dvar moves its own piece by what was set and nothing else, and what a server sends
    /// off the domain moves nothing.
    #[test]
    fn the_hud_dvars_place_the_chat_the_say_field_and_the_vote_and_wrap_the_messages() {
        if vcod_cod4::testing::cod4_install().is_none() {
            return;
        }
        let mut last = 0;
        let (mut hud, mut s) = replay("play-1.7-spec.txt", |_, _, now| last = now);
        let id = crate::play::cod4::info_value(s.configstring(1).as_bytes(), "sv_serverid");
        s.set_configstring_for_test(13, &format!("{} {}", last + 20_000, id.unwrap()));
        s.set_configstring_for_test(14, "GAME_VOTE_MAPRESTART");
        hud.chat = Default::default();
        hud.chat_field = Some(crate::hud::ChatField {
            team: false,
            text: "typed".into(),
        });
        let size = (1280.0, 960.0);
        let mut run = |systeminfo: &str, scores: bool| {
            let mut shell = Shell::cod4();
            shell.apply_systeminfo(systeminfo);
            hud.read_cvars(&shell);
            hud.show_scores = scores;
            hud.chat.push("said", last);
            let quads = hud.build(&s, size, last, None, &shell);
            hud.chat = Default::default();
            let lines = [0, 1].map(|window| {
                hud.windows = Default::default();
                hud.push_message(window, &"word ".repeat(30), last, size);
                hud.windows[window].len()
            });
            hud.windows = Default::default();
            (quads, lines)
        };
        for (set, scores, by) in [
            (r"\cg_hudChatPosition\5 104", false, [0.0, -100.0]),
            (r"\cg_hudChatIntermissionPosition\5 210", true, [0.0, 100.0]),
            (r"\cg_hudSayPosition\55 80", false, [50.0, -100.0]),
            (r"\cg_hudVotePosition\25 320", false, [20.0, 100.0]),
        ] {
            let ((stock, _), (moved, _)) = (run("", scores), run(set, scores));
            assert_eq!(stock.len(), moved.len(), "{set}");
            let mut shifts: Vec<[f32; 2]> = (stock.iter().zip(&moved))
                .filter(|(a, b)| a.verts != b.verts)
                .map(|(a, b)| [0, 1].map(|k| ((b.verts[0][k] - a.verts[0][k]) / 2.0).round()))
                .collect();
            assert!(shifts.len() >= 4, "{set} moves {} quads", shifts.len());
            shifts.dedup();
            assert_eq!(shifts, [by], "{set}");
        }
        let (stock, lines) = run("", false);
        let (_, narrow) = run(r"\cg_gameMessageWidth\130", false);
        assert!(narrow[0] > lines[0] && narrow[1] == lines[1], "{narrow:?}");
        let (_, narrow) = run(r"\cg_gameBoldMessageWidth\130", false);
        assert!(narrow[1] > lines[1] && narrow[0] == lines[0], "{narrow:?}");
        let (hostile, wrapped) = run(
            r"\cg_gameMessageWidth\0\cg_gameBoldMessageWidth\-2147483648\cg_hudChatPosition\1e999 -1\cg_hudSayPosition\5 641\cg_hudVotePosition\1e39 5",
            false,
        );
        assert_eq!(wrapped, lines);
        let verts = |q: &[HudQuad]| q.iter().map(|q| q.verts).collect::<Vec<_>>();
        assert!(
            verts(&hostile) == verts(&stock),
            "a value off the domain moved a piece"
        );
        // The last line's baseline is one line, 14 high, over the window's y (0x460f30).
        hud.push_message(0, "H", last - 1000, size);
        let built = hud.build(&s, size, last, None, &Shell::cod4());
        let at = built
            .iter()
            .position(|q| q.rgba[0] > 0.0 && !verts(&stock).contains(&q.verts))
            .expect("the message");
        assert_eq!(built[at - 1].rgba, [0.0, 0.0, 0.0, 1.0], "its shadow");
        let foot = built[at].verts[2][1];
        let l = hud.loaded.as_ref().unwrap();
        let y = l.layout("gamemessages").unwrap().items[0].rect[1];
        let base = 2.0 * (480.0 + y - 14.0);
        assert!(
            (base - 14.0..=base).contains(&foot),
            "{foot}, not over {base}"
        );
    }

    /// `iw3mp.exe` 0x42d0d0.
    #[test]
    fn chat_lines_stack_upward_on_their_strips() {
        if vcod_cod4::testing::cod4_install().is_none() {
            return;
        }
        let mut last = 0;
        let (mut hud, _) = replay("play-1.7-spec.txt", |_, _, now| last = now);
        hud.chat = Default::default();
        hud.chat.push("older", last);
        hud.chat.push("^1red", last);
        let l = hud.loaded.as_ref().unwrap();
        for (h, size) in [(720.0, 16.0), (960.0, 10.0)] {
            let sp = ScreenPlacement::scr_place(h * 4.0 / 3.0, h, 1.0);
            let mut q = Vec::new();
            hud.draw_chat(l, &sp, [5.0, 204.0], last, &mut q);
            let k = h / 480.0;
            let strips: Vec<_> = q.iter().filter(|q| q.verts[0][0] == 0.0).collect();
            let tops: Vec<f32> = strips.iter().map(|q| q.verts[0][1]).collect();
            assert_eq!(tops, [(204.0 - size) * k, (204.0 - 2.0 * size) * k]);
            assert_eq!(strips[0].verts[2][1], 204.0 * k);
            // 1.7's `^1` is no pure red, on the strip and in the letters
            assert_eq!(strips[0].rgba, [0.25, 0.09, 0.09, 0.6]);
            assert!(q.iter().any(|q| q.rgba == [1.0, 0.36, 0.36, 1.0]));
            assert_eq!(strips[1].rgba, [0.25, 0.25, 0.25, 0.6]);
        }
    }
}
