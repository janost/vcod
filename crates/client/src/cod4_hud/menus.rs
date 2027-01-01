//! The HUD's zone menus drawn item by item off their expressions (docs/research/cod4-hud.md 23),
//! and the hint menus' owner draws: 20 the prone-blocked line, 71 the hold breath line, 80 the
//! mantle line and its icon, 113 the invalid command line.

use vcod_cod4::menuexp;
use vcod_cod4::net::events::Event;
use vcod_cod4::net::parse::Snapshot;
use vcod_cod4::pmove::pmf;
use vcod_cod4::ps_word;
use vcod_cod4::scriptmenu::{ITEM_TYPE_OWNERDRAW, LayoutItem};

use super::assets::{Loaded, MenuAssets};
use super::env::HudEnv;
use super::text::line;
use super::{Cod4Hud, image_of, quad, text_height, text_width};
use crate::cod2_player_hud::{self, FADE_MS};
use crate::console::shell::Shell;
use crate::hud::HudQuad;
use crate::hud::cod2elem::{ScreenPlacement, placed};
use crate::hud::player::ProneBlocked;
use crate::play::cod4::{Cod4Session, Fired};

/// The bar menus, in the zone's menu list order (`common_mp`).
pub(super) const BAR_MENUS: [&str; 3] = ["xpbar", "scorebars", "scorebar"];
/// The hint menus, in the zone's menu list order.
pub(super) const HINT_MENUS: [&str; 3] = ["mantlehint", "invalidcmdhint", "holdbreathhint"];
/// The UI menu `+scores` opens (`iw3mp.exe` 0x42aaa0, string 0x6e8f3c).
pub(super) const SCOREBOARD_MENU: &str = "scoreboard";

/// [`SCOREBOARD_MENU`] comes up with the board where the server precached it, and never beside an
/// open script menu (cod4-hud.md 23).
pub(super) fn board_menu(s: &Cod4Session) -> bool {
    let slot = |gs| crate::play::cod4_menus::menu_slot(gs, SCOREBOARD_MENU);
    s.menus.open().is_none() && s.gamestate().and_then(slot).is_some()
}

/// The stance indicator's menu. The stock item stands off the screen; mods bring it in.
pub(super) const STANCE_MENU: &str = "stance";
const OD_STANCE: i32 = 20;
const OD_HOLD_BREATH: i32 = 71;
const OD_MANTLE: i32 = 80;
const OD_INVALID_CMD: i32 = 113;

/// `cg_invalidCmdHintDuration` 1800 and `cg_invalidCmdHintBlinkInterval`
/// 600 (`iw3mp.exe` 0x43da20, 0x43da68).
const INVALID_CMD_MS: i32 = 1800;
const INVALID_CMD_BLINK_MS: i32 = 600;
/// `mantleState.flags`: a mantle is offered (`MANTLE_HINT`).
const MANTLE_HINT: u32 = 0x8;
/// `usercmd.buttons`: `+holdbreath`.
const BUTTON_HOLD_BREATH: u32 = 0x2000;
/// `weapClass` 9, an item.
const WEAPCLASS_ITEM: i32 = 9;

/// `CG_SetInvalidCmdHint`'s type.
fn invalid_cmd_of_event(event: Event) -> Option<u8> {
    Some(match event {
        Event::NoFragGrenadeHint => 2,
        Event::NoSpecialGrenadeHint => 3,
        Event::TargetTooCloseHint => 7,
        Event::TargetNotEnoughClearance => 9,
        Event::LockonRequiredHint => 8,
        _ => return None,
    })
}

/// `CG_DrawInvalidCmdHint`'s string by type (`iw3mp.exe` 0x443c60, its
/// jump table at 0x443dbc); 4 draws nothing.
fn invalid_cmd_key(kind: u8) -> Option<&'static str> {
    Some(match kind {
        1 => "WEAPON_NO_AMMO",
        2 => "WEAPON_NO_FRAG_GRENADE",
        3 => "WEAPON_NO_SPECIAL_GRENADE",
        5 => "GAME_STAND_BLOCKED",
        6 => "GAME_CROUCH_BLOCKED",
        7 => "WEAPON_TARGET_TOO_CLOSE",
        8 => "WEAPON_LOCKON_REQUIRED",
        9 => "WEAPON_TARGET_NOT_ENOUGH_CLEARANCE",
        _ => return None,
    })
}

/// `CG_DrawPlayerStance`'s icon (0x441b30).
fn stance_icon(pm_flags: u32) -> &'static str {
    match pm_flags {
        f if f & pmf::PRONE != 0 => "stance_prone",
        f if f & pmf::DUCKED != 0 => "stance_crouch",
        _ => "stance_stand",
    }
}

/// `CG_DrawPlayerStance`'s clocks (cod4-hud.md 23).
#[derive(Default)]
pub(super) struct StanceClock {
    /// The last frame with a stance button in its two newest cmds (0x42e490), or on a gun manned
    /// prone or crouched (0x42e9d0). 0 before the first.
    key_at: i32,
    blocked: ProneBlocked,
    /// The prone-blocked line's alpha while it runs.
    blocked_alpha: Option<f32>,
}

impl StanceClock {
    pub(super) fn update(&mut self, s: &Cod4Session, now: i32) {
        use vcod_cod4::net::flags::{EF_CROUCH, EF_PRONE};
        use vcod_cod4::pmove::button;
        const STANCE: u32 = button::STANCE_HELD | button::PRONE | button::CROUCH;
        let Some(v) = &s.level.drawn_view else {
            return;
        };
        let manned = [EF_PRONE | 0x100, EF_CROUCH | 0x200]
            .iter()
            .any(|gun| v.eflags & gun == *gun);
        let mut newest = s.level.sent_cmds.iter().rev().take(2);
        if manned || newest.any(|c| c.buttons & STANCE != 0) {
            self.key_at = now;
        }
        let blocked = v.pm_flags & pmf::PRONE_REFUSED != 0;
        self.blocked_alpha = self.blocked.step(blocked, false, now);
    }

    /// The owner draw's fade (0x440f30) under a `hud_fade_stance` of `secs`; `None` draws nothing.
    fn fade(&self, secs: f32, now: i32) -> Option<f32> {
        if secs == 0.0 {
            return Some(1.0);
        }
        cod2_player_hud::fade(self.key_at, now, (secs * 1000.0).round() as i32, FADE_MS)
    }
}

/// The event is stamped with the newest snapshot's time, up to a frame past the drawn one, so
/// `since` can be negative.
fn blink_alpha(since: i32) -> f32 {
    (since.max(0) % INVALID_CMD_BLINK_MS) as f32 / INVALID_CMD_BLINK_MS as f32
}

/// On the 640x480 grid, placed by `align`: a line with its baseline at `at`, and a picture.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hint {
    pub(crate) text: String,
    pub(crate) at: [f32; 2],
    align: [i32; 2],
    pub(crate) rgba: [f32; 4],
    pub(crate) pic: Option<(&'static str, [f32; 4])>,
}

impl Cod4Hud {
    /// `CG_SetInvalidCmdHint`: stamped only when its type changes, cleared past
    /// `cg_invalidCmdHintDuration`.
    pub(super) fn update_hints(&mut self, fired: &[Fired], now: i32) {
        for f in fired.iter().filter(|f| f.entity.is_none()) {
            if let Some(k) = invalid_cmd_of_event(f.event)
                && self.invalid_cmd.map(|(old, _)| old) != Some(k)
            {
                self.invalid_cmd = Some((k, now));
            }
        }
        if self
            .invalid_cmd
            .is_some_and(|(_, at)| now.wrapping_sub(at) > INVALID_CMD_MS)
        {
            self.invalid_cmd = None;
        }
    }

    /// Menu `name` when its `visible when` holds. Returns the texts drawn.
    pub(super) fn draw_zone_menu(
        &self,
        l: &Loaded,
        name: &str,
        env: &HudEnv,
        s: &Cod4Session,
        snap: &Snapshot,
        shell: &Shell,
        sp: &ScreenPlacement,
        now: i32,
        out: &mut Vec<HudQuad>,
    ) -> Vec<String> {
        let mut texts = Vec::new();
        let Some(layout) = l.layout(name).filter(|m| m.shows(env)) else {
            return texts;
        };
        let a = MenuAssets { fonts: &l.fonts, l };
        let f = |st: &vcod_cod4::assets::ui::Statement| menuexp::float(st, env);
        let strip = strip_align(&layout.items, sp);
        for it in &layout.items {
            if !it.visible(env) {
                continue;
            }
            let e = &it.exps;
            let mut r = layout.item_rect(it, env);
            // `vc_windowAspect 1`: the strip and what lies along it widen
            // to the window.
            if strip == Some(it.align) {
                r[0] *= sp.strip_scale;
                r[2] *= sp.strip_scale;
            }
            let mut fore = it.fore_color;
            if !e.forecolor_a.is_empty() {
                fore[3] = f(&e.forecolor_a);
            }
            if it.kind == ITEM_TYPE_OWNERDRAW {
                if it.owner_draw == OD_STANCE
                    && let Some(v) = &s.level.drawn_view
                    && let Some(fade) = self.stance.fade(shell.cvar_f32("hud_fade_stance"), now)
                    && let Some(tex) = image_of(l, stance_icon(v.pm_flags))
                {
                    fore[3] *= fade;
                    let [x, y, w, h] = placed(sp, (r, it.align));
                    out.push(quad(x, y, w, h, fore, tex, false));
                }
                if let Some(h) = self.hint(l, it, r, s, snap, shell, now) {
                    draw_hint(l, it, &h, sp, out);
                    texts.push(h.text);
                }
                continue;
            }
            let material = if e.material.is_empty() {
                it.background.clone()
            } else {
                Some(menuexp::string(&e.material, env))
            }
            .map(|m| material_name(l, &m));
            let text = match (&it.text, e.text.is_empty()) {
                (Some(t), _) => Some(t.clone()),
                (None, false) if matches!(it.kind, 0 | 1) => Some(menuexp::string(&e.text, env)),
                _ => None,
            };
            let drawn = crate::cod4_menu::hud_item(
                &a,
                it,
                r,
                fore,
                material.as_deref(),
                text.as_deref().filter(|t| !t.is_empty()),
                sp,
                out,
            );
            texts.extend(drawn.map(|(t, _)| t));
        }
        texts
    }

    /// The texts menu `name` draws this frame, for the gates.
    #[cfg(test)]
    pub(crate) fn zone_menu_texts(
        &self,
        s: &Cod4Session,
        name: &str,
        shell: &Shell,
        now: i32,
    ) -> Vec<String> {
        self.zone_menu_test(s, name, shell, now).0
    }

    /// The quads the bar menus draw this frame, for the gates.
    #[cfg(test)]
    pub(crate) fn bar_quads(&self, s: &Cod4Session, shell: &Shell, now: i32) -> usize {
        BAR_MENUS
            .iter()
            .map(|m| self.zone_menu_test(s, m, shell, now).1)
            .sum()
    }

    #[cfg(test)]
    fn zone_menu_test(
        &self,
        s: &Cod4Session,
        name: &str,
        shell: &Shell,
        now: i32,
    ) -> (Vec<String>, usize) {
        let (Some(l), Some(snap)) = (&self.loaded, s.client().snapshots.last()) else {
            return Default::default();
        };
        let env = self.env(s, now, shell);
        let sp = ScreenPlacement::new(640.0, 480.0);
        let mut out = Vec::new();
        let texts = self.draw_zone_menu(l, name, &env, s, snap, shell, &sp, now, &mut out);
        (texts, out.len())
    }

    /// For the gates; `None` when it draws nothing.
    #[cfg(test)]
    pub(crate) fn hint_at(
        &self,
        s: &Cod4Session,
        menu: &str,
        shell: &Shell,
        now: i32,
    ) -> Option<Hint> {
        let l = self.loaded.as_ref()?;
        let snap = s.client().snapshots.last()?;
        let mut items = l.layout(menu)?.items.iter();
        let it = items.find(|it| it.kind == ITEM_TYPE_OWNERDRAW)?;
        self.hint(l, it, it.rect, s, snap, shell, now)
    }

    /// `None` when it draws nothing this frame. It reads the newest snapshot's playerstate where
    /// retail reads the predicted one.
    fn hint(
        &self,
        l: &Loaded,
        it: &LayoutItem,
        rect: [f32; 4],
        s: &Cod4Session,
        snap: &Snapshot,
        shell: &Shell,
        now: i32,
    ) -> Option<Hint> {
        let u = |w: usize| snap.ps.word(w);
        let tr = |k: &str| l.localized.get(k).unwrap_or(k).to_string();
        let grid = ScreenPlacement::new(640.0, 480.0);
        let fnt = l.fonts.pick(it.font, it.text_scale, &grid);
        let width = |t: &str| text_width(fnt, t, it.text_scale);
        let key = |cmds: &[&str]| self.first_key(shell, cmds);
        let [x, y, w, h] = rect;
        match it.owner_draw {
            OD_STANCE => {
                // `CG_DrawPlayerStance`'s line, off the item's rect (0x442211).
                let alpha = self.stance.blocked_alpha?;
                self.stance.fade(shell.cvar_f32("hud_fade_stance"), now)?;
                let [red, green, blue, _] = it.fore_color;
                let held = l.weapon(&self.weapons, s.level.drawn_view?.weapon);
                let t = tr(match held.is_some_and(|d| d.def.blocks_prone) {
                    true => "CGAME_PRONE_BLOCKED_WEAPON",
                    false => "CGAME_PRONE_BLOCKED",
                });
                Some(Hint {
                    at: [width(&t).trunc() * -0.5, shell.cvar_f32("cg_hudProneY")],
                    align: [7, 3],
                    text: t,
                    rgba: [red, green, blue, alpha],
                    pic: None,
                })
            }
            OD_HOLD_BREATH => {
                // `CG_DrawHoldBreathHint` (0x443900).
                if !shell.cvar_bool("cg_drawBreathHint") || u(ps_word!("weapFlags")) & 4 != 0 {
                    return None;
                }
                let held = if u(ps_word!("weapFlags")) & 2 != 0 {
                    u(ps_word!("offHandIndex"))
                } else {
                    u(ps_word!("weapon"))
                };
                let def = l.weapon(&self.weapons, held)?;
                let scoped = snap.ps.word_f32(ps_word!("fWeaponPosFrac")) == 1.0;
                let pm_type = u(ps_word!("pm_type")) as i32;
                let holding = s.input.buttons(pm_type, s.talking) & BUTTON_HOLD_BREATH != 0;
                if def.def.overlay_reticle == 0
                    || def.def.weap_class == WEAPCLASS_ITEM
                    || !scoped
                    || holding
                    || u(ps_word!("holdBreathTimer")) != 0
                {
                    return None;
                }
                let t = tr("PLATFORM_HOLD_BREATH").replace(
                    "&&1",
                    &key(&["+holdbreath", "+melee_breath", "+breath_sprint"]),
                );
                Some(Hint {
                    at: [x - (width(&t) * 0.5).round(), y],
                    align: it.align,
                    text: t,
                    rgba: [1.0; 4],
                    pic: None,
                })
            }
            OD_MANTLE => {
                // `CG_DrawMantleHint` (0x443ab0).
                if u(ps_word!("mantleState.flags")) & MANTLE_HINT == 0 {
                    return None;
                }
                let t = tr("PLATFORM_MANTLE").replace("&&1", &key(&["+gostand", "+moveup"]));
                let tw = width(&t);
                let th = text_height(it.text_scale);
                let tx = x - (w + tw) * 0.5;
                Some(Hint {
                    at: [tx, th * 0.5 + y],
                    align: it.align,
                    text: t,
                    rgba: it.fore_color,
                    pic: Some(("hint_mantle", [tx + tw, y - h * 0.5, w, h])),
                })
            }
            OD_INVALID_CMD => {
                // `CG_DrawInvalidCmdHint` (0x443c60): blinks up from 0
                // every `cg_invalidCmdHintBlinkInterval`.
                let (kind, at) = self.invalid_cmd?;
                if now.wrapping_sub(at) > INVALID_CMD_MS {
                    return None;
                }
                let t = tr(invalid_cmd_key(kind)?);
                let mut rgba = it.fore_color;
                rgba[3] = blink_alpha(now.wrapping_sub(at));
                Some(Hint {
                    at: [x - (width(&t) * 0.5).round(), y],
                    align: it.align,
                    text: t,
                    rgba,
                    pic: None,
                })
            }
            _ => None,
        }
    }
}

/// The alignment of a menu's strip, a `LEFT` item across the whole screen its pieces were made for
/// (640 grid units at 4:3, 854 at 16:9; cod4-front-end.md 10.2), when `vc_windowAspect 1` widens
/// strips. Items of that alignment scale with it.
fn strip_align(items: &[LayoutItem], sp: &ScreenPlacement) -> Option<[i32; 2]> {
    if sp.strip_scale <= 1.0 {
        return None;
    }
    items
        .iter()
        .find(|it| it.align[0] == 1 && it.rect[0] <= 0.0 && it.rect[0] + it.rect[2] >= 640.0)
        .map(|it| it.align)
}

/// A name the images lack is read without its leading `,` (`,white`, the engine's own image).
pub(super) fn material_name(l: &Loaded, m: &str) -> String {
    let m = m.to_ascii_lowercase();
    match image_of(l, &m) {
        Some(_) => m,
        None => m.trim_start_matches(',').to_string(),
    }
}

/// A hint's line, then its picture.
fn draw_hint(l: &Loaded, it: &LayoutItem, h: &Hint, sp: &ScreenPlacement, out: &mut Vec<HudQuad>) {
    let font = (it.font, it.text_scale);
    line(l, sp, font, &h.text, h.at, h.align, h.rgba, out);
    if let Some((m, [x, y, w, hh])) = h.pic
        && let Some(tex) = image_of(l, m)
    {
        let (rx, rw) = sp.axis(0, x, w, h.align[0]);
        let (ry, rh) = sp.axis(1, y, hh, h.align[1]);
        out.push(quad(rx, ry, rw, rh, h.rgba, tex, false));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::replay;
    use super::*;
    use vcod_cod4::pmove::{Cmd, button};

    /// The capture's player holds prone where he does not fit. A demo has no stance button, so
    /// only a server's `hud_fade_stance` 0 brings the line up in one.
    #[test]
    fn a_refused_prone_shows_its_line() {
        let shell = |fade: &str| {
            let mut shell = Shell::cod4();
            shell.server_set("hud_fade_stance", fade);
            shell
        };
        let (mut kept, faded) = (shell("0"), shell("1.7"));
        let (mut shown, mut last) = (Vec::new(), 0);
        let (mut hud, mut s) = replay("play-1.7-walk.txt", |hud, s, now| {
            let line = hud.hint_at(s, STANCE_MENU, &faded, now);
            assert_eq!(line, None, "no stance button was down");
            shown.extend(hud.hint_at(s, STANCE_MENU, &kept, now));
            last = now;
        });
        if hud.loaded.is_none() {
            return;
        }
        let first = shown.first().expect("the refusal shows no line");
        assert_eq!(first.text, "Prone Blocked");
        assert_eq!((first.at, first.align), ([-62.0, -160.0], [7, 3]));
        let bright = shown.iter().map(|h| h.rgba[3]).fold(0.0, f32::max);
        assert!(bright > 0.99, "{bright}");
        let at = last + 10_000;
        s.level.drawn_view.as_mut().unwrap().pm_flags |= pmf::PRONE_REFUSED;
        for (buttons, t) in [(button::PRONE, 1000), (0, 1000), (0, 0)] {
            s.level.sent_cmds.push_back(Cmd {
                buttons,
                ..Cmd::default()
            });
            hud.stance.update(&s, at - t);
        }
        let line = |hud: &Cod4Hud, shell: &Shell, now| hud.hint_at(&s, STANCE_MENU, shell, now);
        assert!(line(&hud, &faded, at + 699).is_some(), "1699 ms after it");
        assert_eq!(line(&hud, &faded, at + 700), None, "1700 ms after it");
        let icon = |now| {
            let q = hud.build(&s, (1280.0, 960.0), now, None, &faded);
            let of = hud.texture_of("stance_stand");
            (q.iter().find(|q| Some(&*q.texture) == of.as_deref())).map(|q| q.rgba[3])
        };
        let alphas = [at, at + 350, at + 700].map(icon);
        assert_eq!(alphas, [Some(0.65), Some(0.325), None], "the icon's fade");
        for w in hud.loaded.as_mut().unwrap().weapon_hud.values_mut() {
            w.def.blocks_prone = true;
        }
        kept.server_set("cg_hudProneY", "-100");
        let line = line(&hud, &kept, at).unwrap();
        assert_eq!(line.text, "Can't Go Prone With This Weapon");
        assert_eq!(line.at[1], -100.0, "cg_hudProneY");
    }

    /// Also on a frame drawn before the snapshot its event came in.
    #[test]
    fn the_invalid_command_hint_blinks_up_from_nothing() {
        let at = [-40, 0, 300, 600].map(blink_alpha);
        assert_eq!(at, [0.0, 0.0, 0.5, 0.0]);
        let edge = i32::MAX - 100;
        let mut hud = Cod4Hud {
            invalid_cmd: Some((2, edge)),
            ..Default::default()
        };
        hud.update_hints(&[], edge.wrapping_add(200));
        assert!(hud.invalid_cmd.is_some(), "across the wrap");
        hud.update_hints(&[], edge.wrapping_add(INVALID_CMD_MS + 1));
        assert_eq!(hud.invalid_cmd, None);
    }
}
