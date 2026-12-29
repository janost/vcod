//! A watched CoD4 session's 2D layer (docs/research/cod4-hud.md). [`Cod4Hud::update`] takes in what
//! the session brought, [`Cod4Hud::build`] draws it on the snapshot's clock.

mod menus;

mod fullmap;

pub(crate) mod connect;

pub(crate) mod hints;

pub(crate) mod grenades;

mod assets;
mod board;
mod compass;
mod elems;
mod env;
mod fonts;
mod level_images;
mod messages;
mod text;
mod ticker;
mod weapon_info;
mod world;

use assets::Loaded;
pub(crate) use assets::{LevelZones, MenuAssets};
pub(crate) use fonts::console_font;
use messages::draw_say;
use text::draw_interrupted;
pub(crate) use text::{glow_text, line_break, styled};
use vcod_common::net::Msec;
use weapon_info::{DPAD_MENU, LOW_HEALTH_MENU, TALKERS_MENU};

#[cfg(test)]
pub(crate) use menus::Hint;

use std::collections::HashMap;

use vcod_cod4::hud::{self as h, Command, HudElem, Scores};
use vcod_cod4::net::delta::EntityState;
use vcod_cod4::net::parse::Snapshot;

use crate::cod4_fly::ServerPath;
use crate::cod4_radar::MapAxes;
use crate::console::shell::{Shell, dvar_vec2};
use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::font::{self, Font};
use crate::play::cod4::{Cod4Session, ET_HELICOPTER, ET_PLANE, EV_OBITUARY, Fired, client_u32};

/// Per window (`iw3mp.exe` 0x6bdc7c, 0x6bdc8c); fade in 0.25 s (0.75 s for window 2), fade out 0.5
/// s (0.01 s for window 1).
const MSG_MS: [i32; 4] = [5000, 8000, 5000, 5000];
const MSG_LINES: [usize; 4] = [4, 5, 7, 5];
const FADE_IN_MS: [i32; 4] = [250, 250, 750, 250];
const FADE_OUT_MS: [i32; 4] = [500, 10, 500, 500];
/// `con_gameMsgWindow<n>ScrollTime`.
const SCROLL_MS: f32 = 250.0;
/// Windows 0 and 1.
const MESSAGE_MENUS: [&str; 2] = ["gamemessages", "boldgamemessages"];
/// `cg_centertime` 5 s; the centre print sits 150 under the screen's
/// middle in the `centerobituary` menu's font scale.
const CENTER_MS: i32 = 5000;
const CENTER_Y: f32 = 150.0;
const CENTER_SCALE: f32 = 0.4583;
/// The vote configstrings (`CG_ConfigStringModified`, `iw3mp.exe`
/// 0x44afd0): 13 `<end> <sv_serverid>`, 14 the text, 15 and 16 the counts.
const CS_VOTE_TIME: u16 = 13;
const CS_VOTE_STRING: u16 = 14;
const CS_VOTE_YES: u16 = 15;
const CS_VOTE_NO: u16 = 16;
/// `CS_GAMEENDTIME`: when the match ends, in level time.
const CS_GAME_END_TIME: u16 = 11;
/// `eFlags`: this player voted.
const EF_VOTED: u32 = 0x10_0000;
/// `eFlags`: on a turret.
const EF_TURRET_ACTIVE: u32 = 0x2_0000;
/// `eFlags` on the body and the playerstate's on `iCompassPlayerInfo`'s player: `pingPlayer`'s
/// flash (`iw3mp.exe` 0x429717, 0x429856).
const EF_PING: u32 = 0x40_0000;
const EF_COMPASS_PING: u32 = 0x80_0000;

/// A line of text at `scale`, grid units: the 48-unit font height,
/// truncated as the layouts read it.
fn text_height(scale: f32) -> f32 {
    (48.0 * scale) as i32 as f32
}

/// `UI_TextWidth` (`iw3mp.exe` 0x542ee0): whole grid units.
pub(crate) fn text_width(f: &Font, t: &str, scale: f32) -> f32 {
    font::measure(f, t, scale / f.unit_scale()).trunc()
}

/// `CG_Obituary`'s icon: 1.4 font heights square, twice as wide for a
/// 2:1 or 4:1 icon, half as tall for 4:1.
const ICON_SIZE: f32 = 1.4;

/// The archived dvars that place the chat, the say field and the vote and wrap the messages
/// (`iw3mp.exe` 0x43ba5f..0x43d23f), in grid units.
#[derive(Clone, Debug)]
struct Places {
    /// `cg_hudChatPosition`, and `cg_hudChatIntermissionPosition` while the score list shows
    /// (`iw3mp.exe` 0x42d0ef).
    chat: [f32; 2],
    chat_scores: [f32; 2],
    say: [f32; 2],
    vote: [f32; 2],
    /// By message window: `cg_gameMessageWidth`, `cg_gameBoldMessageWidth`.
    widths: [f32; 2],
}

impl Default for Places {
    fn default() -> Self {
        Places {
            chat: [5.0, 204.0],
            chat_scores: [5.0, 110.0],
            say: [5.0, 180.0],
            vote: [5.0, 220.0],
            widths: [455.0, 390.0],
        }
    }
}

impl Places {
    /// `shell` holds each to its domain.
    fn read(shell: &Shell) -> Places {
        let vec2 = |name: &str| dvar_vec2(shell.cvar(name).unwrap_or_default());
        Places {
            chat: vec2("cg_hudChatPosition"),
            chat_scores: vec2("cg_hudChatIntermissionPosition"),
            say: vec2("cg_hudSayPosition"),
            vote: vec2("cg_hudVotePosition"),
            widths: [
                shell.cvar_f32("cg_gameMessageWidth"),
                shell.cvar_f32("cg_gameBoldMessageWidth"),
            ],
        }
    }
}

/// One piece of a message line.
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Text(String),
    /// A kill icon: its material and size in font heights.
    Icon {
        material: String,
        w: f32,
        h: f32,
        flip: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct Line {
    pieces: Vec<Piece>,
    at: i32,
}

/// What [`Cod4Hud`] took in, for the replay gate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HudCounts {
    pub(crate) kill_lines: usize,
    pub(crate) game_messages: usize,
    pub(crate) bold_messages: usize,
    pub(crate) chat_lines: usize,
    pub(crate) center_prints: usize,
    pub(crate) scores: usize,
    pub(crate) config_strings: usize,
    pub(crate) dvars: usize,
}

#[derive(Default)]
pub(crate) struct Cod4Hud {
    /// Loaded on first use; `None` inside once that failed.
    loaded: Option<Option<Box<Loaded>>>,
    /// The search path `loaded` was loaded under.
    at: ServerPath,
    /// `None` for the front end's or the connect screen's zones.
    zones_map: Option<String>,
    /// Configstrings `d` changed since the gamestate, and the session's gamestate count they were
    /// read under (a capture's gamestate takes no `d`).
    cs: HashMap<u16, String>,
    level_gamestates: u32,
    /// The server's `v` dvars, by lowercased name.
    dvars: HashMap<String, String>,
    /// The level's last `v hud_drawHud` was 0 (cod4-hud.md 2.1).
    server_hides: bool,
    /// `cl_hudDrawsBehindUI` is 0.
    menus_hide: bool,
    /// `cg_chatHeight` and `cg_chatTime` are its rules
    /// ([`Self::read_cvars`]).
    chat: crate::hud::chat::Chat,
    places: Places,
    /// `cg_teamChatsOnly`: public chat is dropped.
    team_chats_only: bool,
    /// Game message windows 0 (game messages, kill lines) and 1 (bold).
    windows: [Vec<Line>; 2],
    center: Option<(String, i32)>,
    pub(crate) scores: Option<Scores>,
    /// `cg.teamScores` by `team_t` (`iw3mp.exe` 0x79dbe4): `b` writes all
    /// four, `G` axis's and `H` allies' (cod4-hud.md 2).
    team_scores: [i32; 4],
    /// The gamestate's weapon list, which `eventParm` indexes 1-based.
    weapons: std::sync::Arc<[String]>,
    pub(crate) counts: HudCounts,
    /// `cg.showScores`: `+scores` held.
    show_scores: bool,
    /// `cg.scoreFadeTime`: when `-scores` let the board go.
    score_fade_at: Option<i32>,
    /// `cg.scoresRequestTime`: the last `score` asked for.
    scores_asked: Option<i32>,
    /// `cg.scoresTop`, 0 until the next draw centres it; the draw sets it, so it lives in a cell.
    scores_top: std::cell::Cell<i32>,
    /// `scoresOffBottom` and the board's total lines, for the scroll keys.
    scores_off_bottom: std::cell::Cell<(bool, i32)>,
    /// The chat field `chatmodepublic` / `chatmodeteam` opened.
    pub(crate) chat_field: Option<crate::hud::ChatField>,
    /// The `s` (true) and `k` (false) commands, each as the alias its slot named when it came.
    local_sounds: Vec<(String, bool)>,
    /// The compass's enemy pings (cod4-hud.md 15).
    radar: crate::cod4_radar::Radar,
    /// The helicopters and planes the compass draws.
    vehicles: crate::cod4_radar::Vehicles,
    /// `cg.lastClipFlashTime`: the last update the held clip was not low.
    clip_flash_from: i32,
    /// `clientNum` and `stats[4]`, whose change is `CG_Respawn`, and `cg.weaponSelectTime`.
    selected: Option<((u32, i32), i32)>,
    /// The low-health overlay and the hit direction icons (cod4-hud.md 19).
    damage: crate::cod4_damage::Cod4Damage,
    /// `cg.invalidCmdHintType` and its time (cod4-hud.md 23).
    invalid_cmd: Option<(u8, i32)>,
    /// The cursor hint's fade (cod4-hud.md 20).
    hint: hints::CursorHint,
    /// vcod's own lines for the game message window (`App::tell_player`).
    pub(crate) notices: Vec<String>,
}

impl Cod4Hud {
    /// The frame's `cg_chatHeight`, `cg_chatTime`, `cg_teamChatsOnly` and [`Places`].
    pub(crate) fn read_cvars(&mut self, shell: &Shell) {
        use crate::hud::chat;
        self.chat.set_rules(chat::Rules {
            width: chat::WRAP_COD4,
            ..chat::Rules::read(shell, false)
        });
        self.team_chats_only = shell.cvar_bool("cg_teamChatsOnly");
        self.places = Places::read(shell);
        self.menus_hide = !shell.cvar_bool("cl_hudDrawsBehindUI");
    }

    /// The HUD test 0x440f00 (cod4-hud.md 2.1). A quick message menu never hides it.
    fn hidden(&self, s: &Cod4Session) -> bool {
        let menu = s.menus.open().is_some() && !s.menus.bypass_mouse();
        self.server_hides || self.menus_hide && (menu || self.show_scores)
    }

    /// Since the last call, in order; true starts an alias, false stops it.
    pub(crate) fn take_local_sounds(&mut self) -> Vec<(String, bool)> {
        std::mem::take(&mut self.local_sounds)
    }

    /// `CL_ParseGamestate` restarts the cgame: what the last level left on the HUD goes.
    fn new_level(&mut self) {
        self.cs.clear();
        self.selected = None;
        self.scores = None;
        self.team_scores = [0; 4];
        self.windows = Default::default();
        self.center = None;
        self.radar = Default::default();
        self.damage = Default::default();
        self.invalid_cmd = None;
        self.hint = Default::default();
        self.server_hides = false;
    }

    /// `now` is the server time; `size` is the window's.
    pub(crate) fn update(
        &mut self,
        s: &mut Cod4Session,
        fired: &[Fired],
        now: i32,
        size: (f32, f32),
    ) {
        if let Some(gs) = s.gamestate() {
            self.weapons = crate::play::cod4::weapon_list(gs);
        }
        if self.level_gamestates != s.gamestate_count() {
            self.level_gamestates = s.gamestate_count();
            self.new_level();
            for i in h::CS_CODINFO..h::CS_CODINFO_VALUE {
                let name = self.configstring(s, i).to_ascii_lowercase();
                self.dvars.remove(&name);
            }
        }
        for text in std::mem::take(&mut self.notices) {
            self.push_message(0, &text, now, size);
        }
        if let Some(ps) = s.client().snapshots.last().map(|x| &x.ps) {
            let spawn = (ps.word(vcod_cod4::ps_word!("clientNum")), ps.stats[4]);
            let was = self.selected.filter(|x| x.0 == spawn).map_or(now, |x| x.1);
            self.selected = Some((spawn, was.max(s.input.keys.selected_at)));
        }
        for text in s.take_commands() {
            // `CG_MapRestart` of a restart that keeps nothing (iw3mp.exe
            // 0x44b509..0x44b52d); an `n` keeps the scores.
            if text.split(|&b| b == b' ').next() == Some(b"B".as_slice()) {
                self.scores = None;
                self.team_scores = [0; 4];
                continue;
            }
            // `switchToWeapon` (0x44be88)
            if let (true, Some(x)) = (text.starts_with(b"a "), &mut self.selected) {
                x.1 = now;
            }
            let Some(cmd) = Command::parse(&text) else {
                continue;
            };
            match cmd {
                Command::Chat { team, text } => {
                    if self.team_chats_only && !team {
                        continue;
                    }
                    let t = self.message(&text).replace('\u{15}', "");
                    // Mute Players' pick (`play::cod4_menus`).
                    if s.menus.chat_muted(&t, &s.players()) {
                        continue;
                    }
                    self.counts.chat_lines += 1;
                    self.chat.push(&t, now);
                }
                Command::GameMessage(t) => {
                    self.counts.game_messages += 1;
                    self.push_message(0, &t, now, size);
                }
                Command::BoldMessage(t) => {
                    self.counts.bold_messages += 1;
                    self.push_message(1, &t, now, size);
                }
                Command::Scores(sc) => {
                    self.counts.scores += 1;
                    // `CG_ParseScores`: a first list centres the board again.
                    if self.scores.as_ref().is_none_or(|s| s.rows.is_empty()) {
                        self.scores_top.set(0);
                    }
                    // `b`'s team 1 is axis (opfor), team 2 allies (marines).
                    self.team_scores = [0, sc.team_scores[0], sc.team_scores[1], 0];
                    self.scores = Some(sc);
                }
                Command::ConfigString(i, v) => {
                    self.counts.config_strings += 1;
                    let values = h::CS_CODINFO_VALUE..2 * h::CS_CODINFO_VALUE - h::CS_CODINFO;
                    if values.contains(&i) {
                        let name = self.configstring(s, i + h::CS_CODINFO - h::CS_CODINFO_VALUE);
                        self.dvars.remove(&name.to_ascii_lowercase());
                    }
                    self.cs.insert(i, v);
                }
                Command::Dvars(d) => {
                    self.counts.dvars += d.len();
                    for (_, v) in d.iter().filter(|d| d.0.eq_ignore_ascii_case("hud_drawHud")) {
                        self.server_hides = vcod_common::text::atoi(v) == 0;
                    }
                    let d = d.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v));
                    self.dvars.extend(d);
                }
                // `G` and `H` (`iw3mp.exe` 0x44c38a, 0x44c3ac): what the
                // bars read between `score` replies.
                Command::TeamScore { team, score } => self.team_scores[team & 3] = score,
                Command::Unmute(n) => s.menus.unmute(n),
                Command::LocalSound(i) | Command::StopLocalSound(i) => {
                    let start = matches!(cmd, Command::LocalSound(_));
                    let alias = self.configstring(s, crate::cod4_audio::CS_SOUND_ALIASES + i);
                    if !alias.is_empty() {
                        self.local_sounds.push((alias, start));
                    }
                }
            }
        }
        for f in fired.iter().filter(|f| f.id == EV_OBITUARY) {
            let c = s.client();
            let Some(snap) = c
                .snapshots
                .iter()
                .rev()
                .find(|x| x.server_time == Msec::from_raw(f.server_time))
            else {
                continue;
            };
            let Some(e) = f
                .entity
                .and_then(|n| snap.entities.iter().find(|e| e.number() == n))
            else {
                continue;
            };
            let own = c.gamestate.as_ref().map_or(0, |g| g.client_num as u32);
            self.obituary(snap, e, own, now);
        }
        self.chat.expire(now);
        self.step_radar(s, fired, now);
        self.update_hints(fired, now);
        self.damage.update(&s.client().snapshots, now, s.view);
        self.step_cursor_hint(s, now);
        if !self.low_clip(s) {
            self.clip_flash_from = now;
        }
    }
}

/// `CG_TransitionKillcam`: `ps.deltaTime` is set.
fn in_killcam(snap: &Snapshot) -> bool {
    snap.ps.word(vcod_cod4::ps_word!("deltaTime")) != 0
}

use vcod_cod4::net::flags::{PM_DEAD, PM_SPECTATOR};

impl Cod4Hud {
    /// At server time `now`; empty until the fonts load or a snapshot arrives.
    pub(crate) fn build(
        &self,
        s: &Cod4Session,
        size: (f32, f32),
        now: i32,
        view: Option<(glam::Vec3, f32)>,
        shell: &Shell,
    ) -> Vec<HudQuad> {
        let mut out = Vec::new();
        let Some(Some(l)) = &self.loaded else {
            return out;
        };
        let Some(snap) = s.client().snapshots.last() else {
            return out;
        };
        let sp = ScreenPlacement::cod4(size.0, size.1);
        let dvar = |n: &str| self.server_dvar(s, n);
        // `^8` our own team's colour, `^9` the other's (0x45c740, cod4-hud.md 3).
        let axis = s.own_team() == 1;
        font::set_team_colours(true, &|n: &str| {
            dvar(match n {
                "g_TeamColor_Allies" if axis => "g_TeamColor_Axis",
                "g_TeamColor_Axis" if axis => "g_TeamColor_Allies",
                n => n,
            })
        });
        let pm_type = snap.ps.word(vcod_cod4::ps_word!("pm_type"));
        // `CG_Draw2D`'s intermission arm (`DrawIntermission`):
        // the board and the chat, then the say field, nothing else.
        if pm_type == h::PM_INTERMISSION {
            for p in self.scoreboard(l, s, snap, &sp, 1.0, shell) {
                self.draw_piece(l, &sp, &p, &mut out);
            }
            let env = self.env(s, now, shell);
            let board = menus::SCOREBOARD_MENU;
            self.draw_zone_menu(l, board, &env, s, snap, shell, &sp, now, &mut out);
            self.draw_chat(l, &sp, self.places.chat_scores, now, &mut out);
            if let Some(field) = &self.chat_field {
                draw_say(l, field, &sp, self.places.say, &mut out);
            }
            return out;
        }
        let dead = pm_type >= PM_DEAD;
        let in_menu = s.menus.open().is_some();
        let elems: Vec<HudElem> = h::hud_elems(&snap.ps)
            .into_iter()
            .filter(|e| !(dead && e.flags & h::HE_FLAG_HIDE_WHEN_DEAD != 0))
            .filter(|e| !(in_menu && e.flags & h::HE_FLAG_HIDE_WHEN_IN_MENU != 0))
            .collect();
        let board = self.scoreboard_fade(snap, now);
        let env = self.env(s, now, shell);
        let draw_board = |fade: f32, out: &mut Vec<HudQuad>| {
            for p in self.scoreboard(l, s, snap, &sp, fade, shell) {
                self.draw_piece(l, &sp, &p, out);
            }
            if self.show_scores {
                let board = menus::SCOREBOARD_MENU;
                self.draw_zone_menu(l, board, &env, s, snap, shell, &sp, now, out);
            }
        };
        if self.hidden(s) {
            if pm_type != PM_SPECTATOR {
                self.draw_elems(l, s, &elems, true, &sp, now, shell, &mut out);
            }
            if let Some(fade) = board {
                draw_board(fade, &mut out);
            }
            return out;
        }
        // Under everything else (cod4-hud.md 11).
        if in_killcam(snap) {
            self.draw_killcam(l, &sp, &mut out);
        }
        self.draw_elems(l, s, &elems, false, &sp, now, shell, &mut out);
        // cod4-hud.md 15: the compass draws also in hardcore while our team's UAV is up;
        // `ui_hud_hardcore` alone when a menu's expression does not evaluate.
        let hardcore = self.hardcore(s);
        let shown = |m: &str| self.menu_visible(l, m, &env).unwrap_or(!hardcore);
        if shown(LOW_HEALTH_MENU) {
            self.draw_low_health(l, &sp, now, &mut out);
        }
        // Its items hide under the location selector.
        let compass = l
            .script_menus
            .get(h::COMPASS_MENU)
            .and_then(|m| m.layout.as_ref());
        if let Some(v) = view
            && shown(h::COMPASS_MENU)
            && compass.is_some_and(|x| x.items.iter().any(|it| it.visible(&env)))
        {
            self.draw_compass(l, s, v, now, &sp, &mut out);
        }
        if shown(h::WEAPON_INFO_MENU) {
            for d in self.weapon_info(l, s, snap, &env, now) {
                self.draw_owner(l, &sp, &d, &mut out);
            }
        }
        if shown(DPAD_MENU) {
            for d in self.dpad(l, s, snap, &env) {
                self.draw_owner(l, &sp, &d, &mut out);
            }
        }
        if shown(TALKERS_MENU) {
            for d in self.talkers(l, s, snap, shell) {
                self.draw_owner(l, &sp, &d, &mut out);
            }
        }
        // The bar and hint menus, item by item (cod4-hud.md 23).
        for m in menus::BAR_MENUS.into_iter().chain(menus::HINT_MENUS) {
            self.draw_zone_menu(l, m, &env, s, snap, shell, &sp, now, &mut out);
        }
        if shown(hints::CURSOR_HINTS_MENU) {
            self.draw_cursor_hint(l, s, &env, &sp, now, &mut out);
        }
        // The location selector's full map (cod4-hud.md 15.8).
        self.draw_fullscreen_map(l, s, &env, (shell, now), view, &sp, &mut out);
        for (i, m) in MESSAGE_MENUS.into_iter().enumerate() {
            let layout = l.script_menus.get(m).and_then(|m| m.layout.as_ref());
            if shown(m) && layout.is_some_and(|x| x.items.iter().any(|it| it.visible(&env))) {
                self.draw_window(l, i, &sp, now, &mut out);
            }
        }
        if board.is_none() {
            self.draw_chat(l, &sp, self.places.chat, now, &mut out);
        }
        self.draw_center(l, &sp, now, &mut out);
        if let Some(field) = &self.chat_field {
            draw_say(l, field, &sp, self.places.say, &mut out);
        }
        self.draw_elems(l, s, &elems, true, &sp, now, shell, &mut out);
        if let Some(fade) = board {
            draw_board(fade, &mut out);
            // The chat draws over the board (`chatOverScoreboard`).
            let at = if self.show_scores {
                self.places.chat_scores
            } else {
                self.places.chat
            };
            self.draw_chat(l, &sp, at, now, &mut out);
        }
        let red = self.damage.flash(now);
        if red[3] > 0.0 {
            out.push(quad(0.0, 0.0, size.0, size.1, red, "white".into(), false));
        }
        let told = dvar("cg_drawSpectatorMessages").is_none_or(|v| v != "0");
        if board.is_none() && told {
            let lines = self.follow_lines(snap, in_menu, shell);
            self.draw_follow(l, &lines, &sp, &mut out);
        }
        self.draw_vote(l, s, snap, &sp, now, shell, &mut out);
        if s.interrupted() {
            draw_interrupted(l, &sp, now, &mut out);
        }
        out
    }
}

/// A material's colour map as the HUD's texture name; `white`, whose image is the engine's
/// `$white`, is the HUD's own white.
fn image_of(l: &Loaded, material: &str) -> Option<String> {
    if material.eq_ignore_ascii_case("white") {
        return Some("white".into());
    }
    let name = material.to_ascii_lowercase();
    let img = l.images.get(&name)?;
    let blend = match l.additive.contains(&name) {
        true => crate::hud::ADDITIVE,
        false => "",
    };
    Some(format!("{blend}images/{img}.iwi"))
}

pub(crate) fn quad(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rgba: [f32; 4],
    texture: String,
    flip: bool,
) -> HudQuad {
    let (u0, u1) = if flip { (1.0, 0.0) } else { (0.0, 1.0) };
    HudQuad::rect_uv([x, y, w, h], [u0, 0.0, u1, 1.0], rgba, texture)
}

#[cfg(test)]
pub(crate) mod tests {
    //! The HUD half of the CoD4 replay gate: the committed captures at 60 frames a second; with
    //! `COD4_DIR` the HUD is built too.

    use super::*;

    pub(crate) fn close<const N: usize>(got: [f32; N], want: [f32; N]) {
        let off = got.iter().zip(&want).any(|(g, w)| (g - w).abs() > 1e-3);
        assert!(!off, "{got:?} != {want:?}");
    }

    pub(super) static FIXTURES: vcod_common::manifest::ManifestPath =
        vcod_common::manifest_const!("/../cod4/tests/fixtures/net");

    /// The capture replayed; `build` gets every built frame's quads.
    pub(super) fn replay(
        name: &str,
        build: impl FnMut(&Cod4Hud, &mut Cod4Session, i32),
    ) -> (Cod4Hud, Cod4Session) {
        replay_in(name, false, build)
    }

    /// `world` loads mp_crash's (the level's weapon defs, which the alt mode's action slot reads).
    pub(super) fn replay_in(
        name: &str,
        world: bool,
        build: impl FnMut(&Cod4Hud, &mut Cod4Session, i32),
    ) -> (Cod4Hud, Cod4Session) {
        replay_on(Cod4Hud::default(), name, world, build)
    }

    /// [`replay_in`] on a HUD that has its cvars.
    pub(super) fn replay_on(
        mut hud: Cod4Hud,
        name: &str,
        world: bool,
        mut build: impl FnMut(&Cod4Hud, &mut Cod4Session, i32),
    ) -> (Cod4Hud, Cod4Session) {
        let text = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
        let mut s = Cod4Session::open_capture(&text).unwrap();
        if let Some(w) = world.then(crate::play::cod4::live::crash_world).flatten() {
            s.set_world(w);
        }
        if let Some(install) = vcod_cod4::testing::cod4_install() {
            hud.load(install.home(), "mp_crash");
            assert!(matches!(hud.loaded, Some(Some(_))), "the HUD's zones load");
            s.menus.startup = hud.startup_dvars().unwrap().clone();
        }
        let mut ms = 0.0;
        while !s.finished() {
            ms += 1000.0 / 60.0;
            s.step(ms).unwrap();
            let fired = s.take_fired();
            let Some(scene) = s.scene() else { continue };
            hud.update(&mut s, &fired, scene.server_time, (1280.0, 960.0));
            build(&hud, &mut s, scene.render_time);
        }
        (hud, s)
    }

    #[test]
    fn a_new_gamestate_drops_the_last_levels_d_strings() {
        let (mut hud, mut s) = replay("play-1.7-prematch.txt", |_, _, _| {});
        let own = s.gamestate().unwrap().text(11);
        hud.cs.insert(11, "last level".into());
        hud.update(&mut s, &[], 0, (1280.0, 960.0));
        assert_eq!(hud.configstring(&s, 11), "last level");
        s.add_gamestate_for_test();
        hud.update(&mut s, &[], 0, (1280.0, 960.0));
        assert_eq!(hud.configstring(&s, 11), own);
    }

    /// cod4-hud.md 2.1, piece by piece over whole captures.
    #[test]
    fn a_server_or_a_menu_hides_all_but_the_foreground_elements_the_board_and_a_sights_overlay() {
        if vcod_cod4::testing::cod4_install().is_none() {
            return;
        }
        const TEAM: &str = "team_marinesopfor";
        let size = (1280.0, 960.0);
        let run = |capture: &str, command: &str, menu: &str, behind_ui: &str| {
            let mut shell = Shell::cod4();
            shell.server_set("cl_hudDrawsBehindUI", behind_ui);
            let mut set = Cod4Hud::default();
            set.read_cvars(&shell);
            let mut sent = false;
            let mut seen = [0; 9];
            let (mut hud, mut s) = replay_on(set, capture, false, |hud, s, now| {
                if !std::mem::replace(&mut sent, true) {
                    s.add_command_for_test(command);
                    let (defs, tables) = hud.script_menus().unwrap();
                    s.menus.set_defs(defs.clone(), tables.clone());
                    return;
                }
                if s.menus.open().is_none() && !menu.is_empty() {
                    let gs = s.gamestate().unwrap().clone();
                    match menu {
                        "quickmessage" => s.menus.open_quick_message(&gs),
                        _ => s.menus.open_by_name(menu, &gs),
                    };
                    assert!(s.menus.open().is_some(), "{menu}");
                }
                let (Some(Some(l)), Some(ps)) = (&hud.loaded, s.drawn_view) else {
                    return;
                };
                let snap = s.client().snapshots.last().unwrap();
                let sp = ScreenPlacement::cod4(size.0, size.1);
                let mut foreground = Vec::new();
                let mut elems = h::hud_elems(&snap.ps);
                elems.retain(|e| menu.is_empty() || e.flags & h::HE_FLAG_HIDE_WHEN_IN_MENU == 0);
                hud.draw_elems(l, s, &elems, true, &sp, now, &shell, &mut foreground);
                let eye = crate::cod4_waypoints::Eye {
                    origin: ps.origin,
                    forward: glam::Vec3::X,
                    left: glam::Vec3::Y,
                    up: glam::Vec3::Z,
                    tan: [1.0, 0.75],
                    size: [size.0, size.1],
                };
                // Every sprite of the map lands in the window.
                let view = crate::cod2_world_hud::WorldView {
                    view_proj: glam::Mat4::from_scale(glam::Vec3::splat(1e-5)),
                    right: glam::Vec3::X,
                    up: glam::Vec3::Y,
                    size,
                };
                let name = crate::cod4_names::Name {
                    client: snap.ps.word(vcod_cod4::ps_word!("clientNum")),
                    alpha: 1.0,
                    head: None,
                    origin: ps.origin + glam::Vec3::X * 200.0,
                    crosshair: true,
                };
                let list = crate::play::cod4::weapon_list(s.gamestate().unwrap());
                let m40 = list.iter().position(|w| w == "m40a3_mp").unwrap();
                let scoped = crate::cod4_viewmodel::ViewPs {
                    weapon: m40 as u32 + 1,
                    weap_flags: 0,
                    pos_frac: 1.0,
                    ..ps
                };
                let tan = [0.75, 0.5];
                let names = crate::cod4_names::Dvars::read(&shell);
                let drawn = [
                    foreground.len(),
                    hud.crosshair(s, &scoped, tan, size, now, &shell).len(),
                    hud.build(s, size, now, None, &shell).len() - foreground.len(),
                    hud.crosshair(s, &ps, tan, size, now, &shell).len(),
                    hud.overhead_names(s, &[name], &eye, &names).len(),
                    hud.damage_icons(s, size, now, 0.0).len(),
                    hud.grenade_indicators(s, &ps, &|| f32::MAX, size, now)
                        .len(),
                    hud.waypoints(s, &view, now).len(),
                    hud.menu_game(s, now).fade_compass as usize,
                ];
                for (sum, n) in seen.iter_mut().zip(drawn) {
                    *sum += n;
                }
            });
            let now = s.client().snapshots.last().unwrap().server_time.raw();
            hud.show_scores = true;
            let board = hud.build(&s, size, now, None, &shell).len();
            assert!(board > 50, "{capture}: a board of {board} quads");
            s.add_gamestate_for_test();
            hud.update(&mut s, &[], now, size);
            hud.show_scores = false;
            assert_eq!(hud.hidden(&s), menu == TEAM && behind_ui == "0");
            seen
        };
        let both = |command, menu, behind_ui| -> [usize; 9] {
            // The second has the grenades.
            let captures = ["play-1.7-kill-target.txt", "play-1.7-throwback-target.txt"];
            let [a, b] = captures.map(|c| run(c, command, menu, behind_ui));
            std::array::from_fn(|i| a[i] + b[i])
        };
        const SHOW: &str = "v hud_drawHud 1";
        let quick = both(SHOW, "quickmessage", "0");
        assert!(quick.iter().all(|&n| n > 0), "the quick menu: {quick:?}");
        for (menu, command, behind_ui) in [("", "v HUD_drawhud 0", "1"), (TEAM, SHOW, "0")] {
            let shown = both(SHOW, menu, "1");
            assert!(shown.iter().all(|&n| n > 0), "{menu:?}: {shown:?}");
            let hidden = both(command, menu, behind_ui);
            let left = [shown[0], shown[1], 0, 0, 0, 0, 0, 0, 0];
            assert_eq!(hidden, left, "{menu:?}");
        }
    }

    /// Each `s <index>` follows the `d` naming its alias.
    #[test]
    fn prematch_leader_dialog_plays_as_local_sounds() {
        let (mut hud, _) = replay("play-1.7-prematch.txt", |_, _, _| {});
        let sounds: Vec<(String, bool)> = hud.take_local_sounds();
        let names: Vec<&str> = sounds.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(
            names,
            ["mp_spawn_usa", "US_1mc_team_deathmtch", "US_1mc_boost"]
        );
        assert!(sounds.iter().all(|s| s.1));
    }

    /// What `quads` draw that [`Cod4Hud::level_images`] lacks.
    pub(super) fn not_prewarmed(
        images: &std::collections::BTreeSet<String>,
        quads: &[HudQuad],
    ) -> Vec<String> {
        let name = |q: &HudQuad| {
            q.texture
                .trim_start_matches(crate::hud::ADDITIVE)
                .to_string()
        };
        let names = quads.iter().map(name);
        names.filter(|n| !images.contains(n)).collect()
    }

    /// A quad's middle off the screen's, in grid units.
    pub(crate) fn middle(q: &HudQuad, sp: &ScreenPlacement) -> [f32; 2] {
        std::array::from_fn(|k| {
            let sum: f32 = q.verts.iter().map(|v| v[k]).sum();
            (sum / 4.0 - sp.real_size[k] / 2.0) / sp.virtual_to_real[k]
        })
    }
}
