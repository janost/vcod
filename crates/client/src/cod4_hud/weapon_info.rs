use vcod_cod4::hud as h;
use vcod_cod4::net::delta::PlayerState;
use vcod_cod4::net::parse::{Gamestate, Snapshot};
use vcod_cod4::ps_word;
use vcod_cod4::scriptmenu::LayoutItem;

use super::assets::Loaded;
use super::env::{HudEnv, action_slot};
use super::text::line;
use super::{Cod4Hud, PM_SPECTATOR, image_of, quad};
use super::{text_height, text_width};
use crate::console::shell::Shell;
use crate::hud::HudQuad;
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::font::Font;
use crate::play::cod4::Cod4Session;
use crate::play::cod4_input::held_weapons;

impl Cod4Hud {
    /// The `dpad` menu's owner draws (cod4-hud.md 15): each visible action slot's (166..169,
    /// `CG_DrawPlayerActionSlot`) and the `[key]` under it.
    pub(super) fn dpad<'a>(
        &self,
        l: &'a Loaded,
        s: &Cod4Session,
        snap: &Snapshot,
        env: &HudEnv,
    ) -> Vec<OwnerDraw<'a>> {
        use vcod_cod4::menuexp;
        let mut out = Vec::new();
        let Some(layout) = l.layout(DPAD_MENU) else {
            return out;
        };
        let fade = env.game.fade_dpad;
        let Some(gs) = s.gamestate().filter(|_| fade != 0.0) else {
            return out;
        };
        let list = crate::play::cod4::weapon_list(gs);
        let ps = &snap.ps;
        let selected = self.selection(s, ps);
        for it in &layout.items {
            if !it.visible(env) {
                continue;
            }
            match it.owner_draw {
                od @ 166..=169 => {
                    let slot = action_slot(s, snap, selected, (od - 166) as usize);
                    let mut rgba = it.fore_color;
                    if slot.active {
                        for c in &mut rgba[..3] {
                            *c *= 1.2;
                        }
                        rgba[3] = 1.0;
                    }
                    rgba[3] *= fade;
                    let r = layout.item_rect(it, env);
                    if slot.night_vision {
                        out.push(OwnerDraw::Pic {
                            item: it,
                            material: NVG_ICON.into(),
                            rect: r,
                            rgba,
                        });
                        continue;
                    }
                    let Some((d, (ammo, clip))) = l.weapon_slots(&list, slot.weapon.into()) else {
                        continue;
                    };
                    // The icon's ratio (cod4-hud.md 15.2): 4:1 twice as
                    // wide at half height, 2:1 twice as wide.
                    let [x, y, mut iw, mut ih] = r;
                    let mut iy = y;
                    match d.dpad_icon_ratio {
                        2 => {
                            iw *= 2.0;
                            iy += ih * 0.25;
                            ih *= 0.5;
                        }
                        1 => iw *= 2.0,
                        _ => {}
                    }
                    if let Some(m) = &d.dpad_icon {
                        out.push(OwnerDraw::Pic {
                            item: it,
                            material: m.clone(),
                            rect: [x, iy, iw, ih],
                            rgba,
                        });
                    }
                    // `BG_WeaponAmmo`: the clip and the reserve.
                    let rounds = ps.ammoclip.get(clip).copied().unwrap_or(0)
                        + ps.ammo.get(ammo).copied().unwrap_or(0);
                    if rounds == 0 {
                        rgba[..3].copy_from_slice(&LOW_AMMO_RGB);
                    }
                    // The count's place (cod4-hud.md 15.2).
                    let mut tx = x + r[2] - 13.0;
                    if matches!(d.dpad_icon_ratio, 1 | 2) {
                        tx += r[2];
                    }
                    out.push(OwnerDraw::Text {
                        item: it,
                        text: format!("{rounds:3}"),
                        at: [tx, y + r[3] + 3.0],
                        rgba,
                    });
                }
                0 if it.kind == 0 => {
                    let t = menuexp::string(&it.exps.text, env);
                    if t.is_empty() {
                        continue;
                    }
                    let mut rgba = it.fore_color;
                    if !it.exps.forecolor_a.is_empty() {
                        rgba[3] = menuexp::float(&it.exps.forecolor_a, env);
                    }
                    // Measured on the 640x480 grid.
                    let grid = ScreenPlacement::new(640.0, 480.0);
                    let f = l.fonts.pick(it.font, it.text_scale, &grid);
                    let tw = text_width(f, &t, it.text_scale);
                    let th = text_height(it.text_scale);
                    let at = crate::cod4_menu::text_origin(it, layout.item_rect(it, env), tw, th);
                    out.push(OwnerDraw::Text {
                        item: it,
                        text: t,
                        at,
                        rgba,
                    });
                }
                _ => {}
            }
        }
        out
    }

    /// The `talkers` menu's owner draws (`CG_DrawTalkerNum`, `iw3mp.exe` 0x443de4); `cg_drawTalk`
    /// picks whom. An enemy (0x443e43) heard through Eavesdrop (our `ps.perks` bit 9) draws
    /// `perk_parabolicIcon` in his team's colour (0x443eaf).
    pub(super) fn talkers<'a>(
        &self,
        l: &'a Loaded,
        s: &Cod4Session,
        snap: &Snapshot,
        shell: &Shell,
    ) -> Vec<OwnerDraw<'a>> {
        let mut out = Vec::new();
        let Some(layout) = l.layout(TALKERS_MENU) else {
            return out;
        };
        let draw_talk = shell.cvar("cg_drawTalk");
        let talkers = s.talkers();
        let own_team = s.own_team();
        let perks = snap.ps.word(ps_word!("perks"));
        let intermission = snap.ps.word(ps_word!("pm_type")) == h::PM_INTERMISSION;
        for it in &layout.items {
            let Some(n) = it
                .owner_draw
                .checked_sub(OD_TALKER)
                .filter(|n| (0..4).contains(n))
            else {
                continue;
            };
            let Some(&client) = talkers.get(n as usize) else {
                continue;
            };
            let Some(c) = snap.client(client) else {
                continue;
            };
            let name = crate::play::cod4::client_name(c);
            let team = crate::play::cod4::client_team(c);
            let enemy = own_team != 0 && own_team != team;
            if !draws_talker(draw_talk, enemy) {
                continue;
            }
            let mut text_rgba = it.fore_color;
            let material = if !intermission && enemy && perks >> 9 & 1 != 0 {
                let v = self
                    .server_dvar(s, "g_TeamColor_EnemyTeam")
                    .unwrap_or_default();
                let mut c = v.split_whitespace().map(|x| {
                    x.parse::<f32>()
                        .ok()
                        .filter(|c| c.is_finite())
                        .unwrap_or(1.0)
                });
                for t in &mut text_rgba[..3] {
                    *t = c.next().unwrap_or(1.0);
                }
                self.server_dvar(s, "perk_parabolicIcon")
                    .unwrap_or_else(|| PARABOLIC_ICON.into())
            } else {
                VOICE_ON.into()
            };
            let [x, y, w, hh] = it.rect;
            out.push(OwnerDraw::Pic {
                item: it,
                material,
                rect: it.rect,
                rgba: it.fore_color,
            });
            let th = text_height(it.text_scale);
            out.push(OwnerDraw::Text {
                item: it,
                text: name,
                at: [x + w + 2.0, th + y + (hh - th) / 2.0],
                rgba: text_rgba,
            });
        }
        out
    }

    /// A material's HUD texture once the zones load, to find its quads.
    #[cfg(test)]
    pub(crate) fn texture_of(&self, material: &str) -> Option<String> {
        image_of(self.loaded.as_ref()?, material)
    }

    /// `None` before the zones load.
    #[cfg(test)]
    pub(crate) fn weapon_hud(&self, weapon: &str) -> Option<&h::WeaponHud> {
        self.loaded.as_ref()?.weapon_hud.get(weapon)
    }

    #[cfg(test)]
    pub(crate) fn dpad_icon(&self, weapon: &str) -> Option<String> {
        self.loaded
            .as_ref()?
            .weapon_hud
            .get(weapon)?
            .dpad_icon
            .clone()
    }

    /// The held clip is low (`CG_CheckPlayerForLowClipSpecific`).
    pub(super) fn low_clip(&self, s: &Cod4Session) -> bool {
        let (Some(l), Some(snap)) = (&self.loaded, s.client().snapshots.last()) else {
            return false;
        };
        counted_ammo(l, s, snap).is_some_and(|w| w.low_clip())
    }
}

/// The clip graphic's pictures by `ammoCounterClip` 1..=5
/// (`CG_RegisterGraphics`).
pub(super) const CLIP_MATERIALS: [&str; 5] = [
    "ammo_counter_bullet",
    "ammo_counter_riflebullet",
    "ammo_counter_shotgunshell",
    "ammo_counter_rocket",
    "ammo_counter_beltbullet",
];

/// Whose clip and reserve the HUD counts: the held weapon's; for kind 6 its `altWeapon`'s, nothing
/// when that is missing or 6 too (`iw3mp.exe` 0x422a40, 0x422bb4, 0x422430; cod4-hud.md 9).
fn counted<'a, T>(
    held: (&'a h::WeaponHud, T),
    alt: impl FnOnce(&str) -> Option<(&'a h::WeaponHud, T)>,
) -> Option<(&'a h::WeaponHud, T)> {
    match held.0.ammo_counter_clip {
        0 => None,
        6 => alt(&held.0.alt_weapon).filter(|(a, _)| a.ammo_counter_clip != 6),
        _ => Some(held),
    }
}

/// vcod's own bound: a mod's weapon file names the count (cod4-hud.md 9).
const MAX_CLIP_ROUNDS: usize = 1000;

/// cod4-hud.md 9: the first nearest the item's corner `base`, each as a real-pixel rect `[x, y, w,
/// h]`. The sizes are physical pixels, not the 640x480 grid's. A clip past [`MAX_CLIP_ROUNDS`]
/// draws that many.
fn clip_rounds(kind: i32, size: i32, base: [f32; 2]) -> Vec<[f32; 4]> {
    let [bx, by] = base;
    let count = (size.max(0) as usize).min(MAX_CLIP_ROUNDS);
    // Kinds 1..=4 run leftward, centred on the corner's height:
    // (width, height, pitch from one round's left to the next).
    let row = match kind {
        1 => Some((4.0, 8.0, 4.0)),
        2 => Some((32.0, 8.0, 40.0)),
        3 => Some((16.0, 8.0, 20.0)),
        4 => Some((64.0, 16.0, 72.0)),
        _ => None,
    };
    if let Some((w, h, pitch)) = row {
        let top = by - 0.5 * h;
        return (0..count)
            .map(|n| [bx - w - pitch * n as f32, top, w, h])
            .collect();
    }
    if kind != 5 {
        return Vec::new();
    }
    // The belt (`iw3mp.exe` 0x4228d0): links in rows of 20, each row 2 above the last, the even
    // rows leftward and the odd ones back rightward.
    let top = by + (count / 20) as f32 - 2.0;
    (0..count)
        .map(|i| {
            let (row, col) = (i / 20, (i % 20) as f32);
            let left = if row % 2 == 0 { col + 1.0 } else { 20.0 - col };
            [bx - 8.0 * left, top - 2.0 * row as f32, 8.0, 4.0]
        })
        .collect()
}

/// The night vision slot's icon is `cgMedia.hudIconNVG`.
pub(super) const DPAD_MENU: &str = "dpad";
/// The low-health overlay's menu and its owner draw
/// (`CG_DrawPlayerLowHealthOverlay`, cod4-hud.md 19).
pub(super) const LOW_HEALTH_MENU: &str = "low health";
pub(super) const OD_LOW_HEALTH: i32 = 112;
pub(super) const NVG_ICON: &str = "hud_icon_nvg";
/// `CG_TALKER`, 193..196 (`CG_DrawTalkerNum`, `iw3mp.exe` 0x443de4), and the voice icons.
pub(super) const TALKERS_MENU: &str = "talkers";
const OD_TALKER: i32 = 193;
pub(super) const VOICE_ON: &str = "voice_on";
pub(super) const VOICE_OFF: &str = "voice_off";
/// `perk_parabolicIcon`'s default (`iw3mp.exe` 0x6c2000).
pub(super) const PARABOLIC_ICON: &str = "specialty_parabolic";

/// `colorLowAmmo` (1, 0.3, 0.3; `iw3mp.exe` rdata 0x6be598).
const LOW_AMMO_RGB: [f32; 3] = [1.0, 0.3, 0.3];

/// cod4-hud.md 15.5: `fore` eased toward [`LOW_AMMO_RGB`] by `sin(t / (40 pi)) / 2 + 1/2`, `t` the
/// ms since the clip last read not low.
fn low_clip_flash(fore: [f32; 4], since_ms: i32) -> [f32; 4] {
    let period = 40.0 * std::f32::consts::PI;
    let wave = (since_ms as f32 / period).sin();
    let toward = 0.5 + wave * 0.5;
    let mut rgba = fore;
    for (c, red) in rgba[..3].iter_mut().zip(LOW_AMMO_RGB) {
        *c += toward * (red - *c);
    }
    rgba
}

/// The red of an offhand's 0 and of owner draw 5 (`iw3mp.exe` 0x70b8b0, 0x70b8ac, 0x6df494).
const SPENT_RGB: [f32; 3] = [0.89, 0.18, 0.01];
const OD_AMMO_VALUE: i32 = 5;

/// `CG_DrawPlayerWeaponName` (0x441770): opaque until 700 ms before its end.
fn name_alpha(since_ms: i32) -> f32 {
    vcod_common::fguard::clamp(1800i32.wrapping_sub(since_ms) as f32 / 700.0, 0.0, 1.0)
}

/// `CG_CheckPlayerForLowAmmoSpecific`: of the player's maximum.
const LOW_RESERVE: f32 = 0.2;

/// The [`counted`] weapon's ammo, as the counter and the low-ammo checks read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CountedAmmo {
    /// `ammoCounterClip`.
    kind: i32,
    pub(super) clip: i32,
    clip_size: i32,
    clip_only: bool,
    threshold: f32,
    /// 0x416b40: a clip-only weapon's clip.
    reserve: i32,
    /// `BG_GetAmmoPlayerMax`.
    pub(super) max: i32,
}

impl CountedAmmo {
    /// `CG_CheckPlayerForLowClipSpecific`: not a clip-only weapon, and a
    /// clip at or under `lowAmmoWarningThreshold` of its size.
    pub(super) fn low_clip(&self) -> bool {
        let clip = self.clip.min(999);
        let size = self.clip_size.min(999);
        !self.clip_only && clip >= 0 && size > 0 && clip as f32 <= self.threshold * size as f32
    }

    fn low_reserve(&self) -> bool {
        self.max >= 0 && self.max.min(999) as f32 * LOW_RESERVE >= self.reserve.min(999) as f32
    }
}

/// Whether our own keys select the weapon of `ps`: no demo, no followed view.
fn selects(s: &Cod4Session, ps: &PlayerState) -> bool {
    let own = |g: &Gamestate| ps.word(ps_word!("clientNum")) == g.client_num as u32;
    s.is_live() && s.gamestate().is_some_and(own)
}

/// `cg.weaponSelect` while held, else `ps.weapon` (0x440fa0). 1.7 counts a stale selection in a
/// demo and a followed view; here it is the weapon in the hand.
fn selected_weapon(s: &Cod4Session, ps: &PlayerState) -> u32 {
    let selected = s.input.weapons().0;
    match selects(s, ps) && held_weapons(ps).any(|w| w == selected) {
        true => selected.into(),
        false => ps.word(ps_word!("weapon")),
    }
}

impl Cod4Hud {
    /// `cg.weaponSelect`, held or not.
    pub(super) fn selection(&self, s: &Cod4Session, ps: &PlayerState) -> u8 {
        match self.selected {
            Some(x) if !selects(s, ps) => x.weapon,
            _ => s.input.weapons().0,
        }
    }
}

/// Off [`selected_weapon`]; `None` for no counter, a spectator or a dead player.
fn counted_ammo(l: &Loaded, s: &Cod4Session, snap: &Snapshot) -> Option<CountedAmmo> {
    let ps = &snap.ps;
    if ps.word(ps_word!("pm_type")) >= PM_SPECTATOR {
        return None;
    }
    let list = crate::play::cod4::weapon_list(s.gamestate()?);
    let held = l.weapon_slots(&list, selected_weapon(s, ps))?;
    let weapon = counted(held, |n| {
        let i = list
            .iter()
            .position(|w| !n.is_empty() && w.eq_ignore_ascii_case(n))?;
        l.weapon_slots(&list, i as u32 + 1)
    })?;
    Some(ammo_of(l, &list, ps, weapon))
}

fn ammo_of(
    l: &Loaded,
    list: &std::sync::Arc<[String]>,
    ps: &PlayerState,
    (d, (ammo, clip)): (&h::WeaponHud, (usize, usize)),
) -> CountedAmmo {
    let clip_n = ps.ammoclip.get(clip).copied().unwrap_or(0);
    // `BG_GetAmmoPlayerMax`: a shared cap, a clip-only weapon's clip, else
    // the sum over every held weapon on this ammo slot.
    let max = if d.shared_ammo_cap > 0 {
        d.shared_ammo_cap
    } else if d.def.clip_only {
        d.def.clip_size
    } else {
        held_weapons(ps)
            .filter_map(|w| l.weapon_slots(list, w.into()))
            .filter(|(_, slots)| slots.0 == ammo)
            .map(|(d, _)| d.def.max_ammo)
            .sum()
    };
    CountedAmmo {
        kind: d.ammo_counter_clip,
        clip: clip_n,
        clip_size: d.def.clip_size,
        clip_only: d.def.clip_only,
        threshold: d.low_ammo_threshold,
        reserve: if d.def.clip_only {
            clip_n
        } else {
            ps.ammo.get(ammo).copied().unwrap_or(0)
        },
        max,
    }
}

/// Owner draw 5 (`iw3mp.exe` 0x441260): the clip at the rect's left, the reserve at its right and a
/// bar between them, or the only one of them in the middle: each text, how far along the rect it
/// starts, and its colour.
fn ammo_value(
    f: &Font,
    item: &LayoutItem,
    w: &CountedAmmo,
    since_ms: i32,
) -> Vec<(String, f32, [f32; 4])> {
    let [r, g, b, _] = item.fore_color;
    let fore = [r, g, b, 1.0];
    let red = |a: f32| [SPENT_RGB[0], SPENT_RGB[1], SPENT_RGB[2], a];
    let stock = if w.low_reserve() { red(1.0) } else { fore };
    let left = |t: &str| item.rect[2] - text_width(f, t, item.text_scale);
    let clip = (!w.clip_only && w.clip >= 0).then(|| format!("{:2}", w.clip.min(999)));
    let reserve = (w.reserve >= 0).then(|| format!("{:3}", w.reserve.min(999)));
    let both = clip.is_some() && reserve.is_some();
    let mut out = Vec::new();
    if let Some(c) = clip {
        let x = if both { 0.0 } else { 0.5 * left(&c) };
        out.push((c.clone(), x, fore));
        if w.low_clip() {
            let pulse = (800 - since_ms.rem_euclid(800)) as f32 / 800.0;
            out.push((c, x, red(pulse)));
        }
    }
    if let Some(r) = reserve {
        let x = if both { left(&r) } else { 0.5 * left(&r) };
        out.push((r, x, stock));
    }
    if both {
        out.push(("|".into(), 0.5 * left("|") - 5.0, stock));
    }
    out
}

/// One owner draw, with its menu item's font and alignment.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum OwnerDraw<'a> {
    /// A line with its baseline at `at`.
    Text {
        item: &'a LayoutItem,
        text: String,
        at: [f32; 2],
        rgba: [f32; 4],
    },
    /// The rounds run leftward of `at`, those fired grey.
    Clip {
        item: &'a LayoutItem,
        kind: i32,
        size: i32,
        rounds: i32,
        at: [f32; 2],
        /// Flashing on a low clip (cod4-hud.md 15.5).
        rgba: [f32; 4],
    },
    /// [`ammo_value`]'s, `since_ms` after the clip last read not low.
    AmmoValue {
        item: &'a LayoutItem,
        at: [f32; 2],
        ammo: CountedAmmo,
        since_ms: i32,
    },
    /// `CG_DrawPlayerWeaponName`: ending 28 left of `right`.
    Name {
        item: &'a LayoutItem,
        text: String,
        right: f32,
        y: f32,
        alpha: f32,
    },
    Pic {
        item: &'a LayoutItem,
        material: String,
        rect: [f32; 4],
        rgba: [f32; 4],
    },
}

impl Cod4Hud {
    /// The `weaponinfo` menu's owner draws (cod4-hud.md 9): the stock (119), the clip (117), both as
    /// numbers (5), the weapon's name (81), and the offhands' icons (103, 104) and counts (105, 106). None for a
    /// spectator, the dead, a turret gunner or `weapFlags` 0x80.
    pub(super) fn weapon_info<'a>(
        &self,
        l: &'a Loaded,
        s: &Cod4Session,
        snap: &Snapshot,
        env: &HudEnv,
        now: i32,
    ) -> Vec<OwnerDraw<'a>> {
        let mut out = Vec::new();
        let ps = &snap.ps;
        if ps.word(ps_word!("pm_type")) >= PM_SPECTATOR
            || ps.word(ps_word!("weapFlags")) & 0x80 != 0
            || ps.word(ps_word!("eFlags")) & 0x20000 != 0
        {
            return out;
        }
        let Some(gs) = s.gamestate() else {
            return out;
        };
        let list = crate::play::cod4::weapon_list(gs);
        let def = |w: u32| l.weapon_slots(&list, w);
        let clip = |slot: usize| ps.ammoclip.get(slot).copied().unwrap_or(0);
        let stock = |slot: usize| ps.ammo.get(slot).copied().unwrap_or(0);
        let Some(layout) = l.layout(h::WEAPON_INFO_MENU) else {
            return out;
        };
        let [dx, dy] = layout.moved(env);
        let item = |name: &str| {
            let it = layout.item(name).filter(|it| it.visible(env))?;
            Some((it, [it.rect[0] + dx, it.rect[1] + dy]))
        };
        let weapon = selected_weapon(s, ps);
        if let Some(w) = counted_ammo(l, s, snap) {
            if let Some((it, at)) = item("ammoStock") {
                // `CG_CheckPlayerForLowAmmoSpecific`: the reserve in red.
                let mut rgba = it.fore_color;
                if w.low_reserve() {
                    rgba[..3].copy_from_slice(&LOW_AMMO_RGB);
                }
                out.push(OwnerDraw::Text {
                    item: it,
                    text: format!("{:3}", w.reserve),
                    at,
                    rgba,
                });
            }
            if let Some((it, at)) = item("clipGraphic") {
                let rgba = if w.low_clip() {
                    low_clip_flash(it.fore_color, now.wrapping_sub(self.clip_flash_from))
                } else {
                    it.fore_color
                };
                out.push(OwnerDraw::Clip {
                    kind: w.kind,
                    size: w.clip_size,
                    rounds: w.clip,
                    item: it,
                    at,
                    rgba,
                });
            }
        }
        if let Some(held) = def(weapon) {
            let w = ammo_of(l, &list, ps, held);
            let of = |it: &&LayoutItem| it.owner_draw == OD_AMMO_VALUE && it.visible(env);
            if let Some(it) = layout.items.iter().find(of) {
                out.push(OwnerDraw::AmmoValue {
                    item: it,
                    at: [it.rect[0] + dx, it.rect[1] + dy],
                    ammo: w,
                    since_ms: now.wrapping_sub(self.clip_flash_from),
                });
            }
        }
        if let Some((d, _)) = def(weapon) {
            let alpha = self
                .selected
                .map_or(0.0, |x| name_alpha(now.wrapping_sub(x.at)));
            if let Some((it, [x, y])) = item("weapname").filter(|_| alpha > 0.0) {
                let mut name = self.message(&d.display_name);
                if !d.mode_name.is_empty() {
                    name = format!("{name} / {}", self.message(&d.mode_name));
                }
                out.push(OwnerDraw::Name {
                    item: it,
                    text: name,
                    right: it.rect[2] + x,
                    y,
                    alpha,
                });
            }
        }
        let second = match ps.word(ps_word!("offhandSecondary")) {
            1 => 3,
            _ => 2,
        };
        for (icon, count, class) in [
            ("offhandFragIcon", "offHandFragAmmo", 1),
            ("offhandSmokeIcon", "offHandSmokeAmmo", second),
        ] {
            let of_class: Vec<(u32, i32, i32)> = held_weapons(ps)
                .map(u32::from)
                .filter_map(|w| {
                    let (d, (ammo, cl)) = def(w)?;
                    (d.def.offhand_class == class).then_some((w, clip(cl), stock(ammo)))
                })
                .collect();
            let Some(&(first, ..)) = of_class.first() else {
                continue;
            };
            // The equipped offhand when it is of the class, else the
            // class's first with rounds, else its first (cod4-hud.md 9).
            let equipped = ps.word(ps_word!("offHandIndex"));
            let throwback = ps.word(ps_word!("throwBackGrenadeTimeLeft")) as i32 > 0;
            let best = if equipped != 0
                && def(equipped).is_some_and(|(d, _)| d.def.offhand_class == class)
            {
                equipped
            } else {
                of_class
                    .iter()
                    .find(|&&(_, c, a)| throwback || c + a > 0)
                    .map_or(first, |&(w, ..)| w)
            };
            if let (Some((it, [x, y])), Some(m)) =
                (item(icon), def(best).and_then(|(d, _)| d.hud_icon.clone()))
            {
                out.push(OwnerDraw::Pic {
                    item: it,
                    material: m,
                    rect: [x, y, it.rect[2], it.rect[3]],
                    rgba: it.fore_color,
                });
            }
            if let Some((it, at)) = item(count) {
                let n: i32 = of_class.iter().map(|(_, n, _)| n).sum();
                let rgba = if n != 0 {
                    it.fore_color
                } else {
                    [SPENT_RGB[0], SPENT_RGB[1], SPENT_RGB[2], it.fore_color[3]]
                };
                out.push(OwnerDraw::Text {
                    item: it,
                    text: n.to_string(),
                    at,
                    rgba,
                });
            }
        }
        out
    }

    /// One owner draw at its item's rect and alignment.
    pub(super) fn draw_owner(
        &self,
        l: &Loaded,
        sp: &ScreenPlacement,
        d: &OwnerDraw,
        out: &mut Vec<HudQuad>,
    ) {
        let put_text = |out: &mut Vec<HudQuad>, it: &LayoutItem, t: &str, at: [f32; 2], rgba| {
            line(l, sp, (it.font, it.text_scale), t, at, it.align, rgba, out);
        };
        match d {
            OwnerDraw::Text {
                item,
                text: t,
                at,
                rgba,
            } => put_text(out, item, t, *at, *rgba),
            OwnerDraw::Clip {
                item,
                kind,
                size,
                rounds,
                at,
                rgba: live,
            } => {
                let (bx, _) = sp.axis(0, at[0], 0.0, item.align[0]);
                let (by, _) = sp.axis(1, at[1], 0.0, item.align[1]);
                // On whole pixels: half a pixel off, a round 4 wide blends with its neighbours.
                let base = [bx.floor(), by.floor()];
                for (i, [x, y, w, h]) in clip_rounds(*kind, *size, base).into_iter().enumerate() {
                    let mut rgba = *live;
                    if i as i32 >= *rounds {
                        rgba[..3].copy_from_slice(&[0.3; 3]);
                    }
                    if let Some(tex) = image_of(l, CLIP_MATERIALS[*kind as usize - 1]) {
                        out.push(quad(x, y, w, h, rgba, tex, false));
                    }
                }
            }
            OwnerDraw::AmmoValue {
                item,
                at: [x, y],
                ammo,
                since_ms,
            } => {
                let f = l.fonts.pick(item.font, item.text_scale, sp);
                for (t, along, rgba) in ammo_value(f, item, ammo, *since_ms) {
                    put_text(out, item, &t, [x + along, *y], rgba);
                }
            }
            OwnerDraw::Name {
                item,
                text: t,
                right,
                y,
                alpha,
            } => {
                let f = l.fonts.pick(item.font, item.text_scale, sp);
                let x = right - text_width(f, t, item.text_scale) - 28.0;
                let [r, g, b, _] = item.fore_color;
                put_text(out, item, t, [x, *y], [r, g, b, *alpha]);
            }
            OwnerDraw::Pic {
                item,
                material,
                rect: [x, y, w, h],
                rgba,
            } => {
                if let Some(tex) = image_of(l, material) {
                    let (rx, rw) = sp.axis(0, *x, *w, item.align[0]);
                    let (ry, rh) = sp.axis(1, *y, *h, item.align[1]);
                    out.push(quad(rx, ry, rw, rh, *rgba, tex, false));
                }
            }
        }
    }
}

/// `NONE`, `ALL`, `FRIENDLY`, `ENEMY` or 0..3; unset or unknown is `ALL`.
fn draws_talker(cg_draw_talk: Option<&str>, enemy: bool) -> bool {
    match cg_draw_talk.map(str::to_ascii_uppercase).as_deref() {
        Some("NONE") | Some("0") => false,
        Some("FRIENDLY") | Some("2") => !enemy,
        Some("ENEMY") | Some("3") => enemy,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::tests::replay;

    #[test]
    fn draw_talk_picks_whom_the_talker_list_shows() {
        for (v, mate, enemy) in [
            (None, true, true),
            (Some("ALL"), true, true),
            (Some("1"), true, true),
            (Some("none"), false, false),
            (Some("0"), false, false),
            (Some("Friendly"), true, false),
            (Some("2"), true, false),
            (Some("ENEMY"), false, true),
            (Some("3"), false, true),
            (Some("7"), true, true),
        ] {
            assert_eq!(
                (draws_talker(v, false), draws_talker(v, true)),
                (mate, enemy),
                "{v:?}"
            );
        }
    }

    /// cod4-hud.md 15: he empties his M16 to 9 of 30; the reload leaves 30 of 180, a fifth or
    /// under.
    #[test]
    fn kill_capture_pulses_the_shooters_low_clip() {
        if vcod_cod4::testing::cod4_install().is_none() {
            return;
        }
        let (mut low, mut pulsed, mut white_low, mut red_high) = (0, 0, 0, 0);
        let (mut stock_red, mut stock_wrong) = (0, 0);
        replay("play-1.7-kill-shooter.txt", |hud, s, now| {
            let (Some(l), Some(snap)) = (&hud.loaded, s.client().snapshots.last()) else {
                return;
            };
            let held = counted_ammo(l, s, snap);
            let is_low = held.is_some_and(|w| w.low_clip());
            let reserve_low = held.is_some_and(|w| w.low_reserve());
            for d in hud.weapon_info(l, s, snap, &hud.env(s, now, &Shell::cod4()), now) {
                match d {
                    OwnerDraw::Clip { rgba, item, .. } => {
                        let red = rgba[1] < item.fore_color[1] - 0.01;
                        match (is_low, red) {
                            (true, true) => pulsed += 1,
                            (true, false) => white_low += 1,
                            (false, true) => red_high += 1,
                            _ => {}
                        }
                        low += usize::from(is_low);
                    }
                    OwnerDraw::Text { item, rgba, .. } if item.owner_draw == 119 => {
                        let red = rgba != item.fore_color;
                        stock_red += usize::from(red);
                        stock_wrong += usize::from(red != reserve_low);
                    }
                    _ => {}
                }
            }
        });
        println!("low {low} pulsed {pulsed} white {white_low} red_high {red_high}");
        assert!(low > 150, "{low}");
        assert_eq!(red_high, 0);
        // The pulse is a sine: it reads red most of a low span, white at
        // its troughs.
        assert!(pulsed > low / 2 && white_low > 0, "{pulsed} {white_low}");
        assert!(stock_red > 0);
        assert_eq!(stock_wrong, 0);
        // The stamps before the wrap, the draw after it.
        let (mut hud, s) = replay("play-1.7-kill-shooter.txt", |_, _, _| {});
        let stamp = i32::MAX - 10;
        hud.clip_flash_from = stamp;
        if let Some(x) = &mut hud.selected {
            x.at = stamp;
        }
        let (l, snap) = (
            hud.loaded.as_deref().unwrap(),
            s.client().snapshots.last().unwrap(),
        );
        let now = stamp.wrapping_add(100);
        let shell = Shell::cod4();
        let env = hud.env(&s, now, &shell);
        assert!(!hud.weapon_info(l, &s, snap, &env, now).is_empty());
    }

    /// cod4-hud.md 9: 60 in stock, both offhands one each.
    #[test]
    fn kill_capture_draws_the_targets_weapon_info() {
        let shell = Shell::cod4();
        // Each piece's kind, text or rounds, and quads at 1280x960.
        type Seen = Vec<(&'static str, String, Vec<[[f32; 2]; 2]>)>;
        let mut seen: Seen = Vec::new();
        let name_alpha = |hud: &Cod4Hud, s: &Cod4Session, at: i32| {
            let (l, snap) = (hud.loaded.as_ref()?, s.client().snapshots.last()?);
            let draws = hud.weapon_info(l, s, snap, &hud.env(s, at, &shell), at);
            draws.iter().find_map(|d| match d {
                OwnerDraw::Name { alpha, .. } => Some(*alpha),
                _ => None,
            })
        };
        let mut names = Vec::new();
        let mut spawns = std::collections::BTreeMap::new();
        let (mut hud, mut s) = replay("play-1.7-kill-target.txt", |hud, s, now| {
            let (Some(l), Some(snap)) = (&hud.loaded, s.client().snapshots.last()) else {
                return;
            };
            for x in &s.client().snapshots {
                let spawn = (x.ps.stats[4], x.ps.word(ps_word!("clientNum")));
                spawns.entry(spawn).or_insert(x.server_time.raw());
            }
            if snap.ps.word(ps_word!("weapon")) == 27 && snap.ps.word(ps_word!("pm_type")) == 0 {
                names.push((now, name_alpha(hud, s, now)));
                let sp = ScreenPlacement::new(1280.0, 960.0);
                let draws = hud.weapon_info(l, s, snap, &hud.env(s, 0, &shell), 0);
                let piece = |d: &OwnerDraw| {
                    let mut q = Vec::new();
                    hud.draw_owner(l, &sp, d, &mut q);
                    let boxes = q.iter().map(|q| [q.verts[0], q.verts[2]]).collect();
                    match d {
                        OwnerDraw::Text { text, .. } | OwnerDraw::Name { text, .. } => {
                            ("text", text.clone(), boxes)
                        }
                        OwnerDraw::Clip { rounds, .. } => ("clip", rounds.to_string(), boxes),
                        OwnerDraw::Pic { material, .. } => ("pic", material.clone(), boxes),
                        OwnerDraw::AmmoValue { .. } => ("numbers", String::new(), boxes),
                    }
                };
                // `gl_m16_mp` up, its one grenade fired: the counter stays the rifle's.
                let counter = |snap: &Snapshot| -> Vec<OwnerDraw> {
                    let draws = hud.weapon_info(l, s, snap, &hud.env(s, 0, &shell), 0);
                    let of_ammo = |d: &OwnerDraw| match d {
                        OwnerDraw::Text { item, .. } => item.owner_draw == 119,
                        OwnerDraw::Clip { .. } => true,
                        _ => false,
                    };
                    draws.into_iter().filter(of_ammo).collect()
                };
                let mut up = snap.clone();
                up.ps.words[ps_word!("weapon")] = 28;
                up.ps.ammoclip[28] = 0;
                assert_eq!(counter(&up), counter(snap));
                seen = draws.iter().map(piece).collect();
            }
        });
        if hud.loaded.is_none() {
            return;
        }
        println!("{seen:#?}");
        let of = |kind| seen.iter().filter(move |d| d.0 == kind);
        let texts: Vec<&str> = of("text").map(|d| d.1.as_str()).collect();
        assert_eq!(texts[0], " 60", "{texts:?}");
        assert!(texts[1].starts_with("M16"), "{texts:?}");
        assert_eq!(&texts[2..], ["1", "1"], "{texts:?}");
        assert_eq!(of("pic").count(), 2, "{seen:?}");
        // From the first snapshot of his life, of the killcam and of his respawn on the name stands
        // 1.1 s and fades over 0.7 s (0x441770). The server's `a` and a select show it again.
        assert_eq!(spawns.len(), 4, "the spectator's and these three");
        for spawn in spawns.into_values().skip(1) {
            let last = |least: f32| {
                let life = names
                    .iter()
                    .filter(|n| (-100..2000).contains(&(n.0 - spawn)));
                let shown = life.filter(|n| n.1.is_some_and(|a| a >= least));
                shown.map(|n| n.0 - spawn).max().unwrap()
            };
            assert!((1080..=1120).contains(&last(1.0)), "{spawn} {names:?}");
            assert!((1780..=1820).contains(&last(0.0)), "{spawn} {names:?}");
        }
        let end = names.last().unwrap().0;
        s.add_command_for_test("a 27");
        hud.update(&mut s, &[], end + 1, (1280.0, 960.0));
        assert_eq!(name_alpha(&hud, &s, end + 1), Some(1.0), "a");
        s.input.keys.time = end + 5000;
        s.input.select(27);
        hud.update(&mut s, &[], end + 5000, (1280.0, 960.0));
        assert_eq!(name_alpha(&hud, &s, end + 5000), Some(1.0), "a select");
        // The clip as the magazine's 30 bullets, not a count.
        let [(_, rounds, bullets)] = of("clip").collect::<Vec<_>>()[..] else {
            panic!("one clip: {seen:?}");
        };
        assert!((1..=30).contains(&rounds.parse().unwrap()), "{rounds}");
        assert_eq!(bullets.len(), 30);
        // An online game lifts the menu by its `rectYExp`, 10 units.
        assert_eq!(bullets[0].map(|v| v[1]), [916.0, 924.0]);
        // the bomb in hand shows no reserve
        let Some(l) = &hud.loaded else { return };
        let mut snap = s.client().snapshots.last().unwrap().clone();
        let bomb = (hud.weapons.iter()).position(|w| w == "briefcase_bomb_mp");
        snap.ps.words[ps_word!("weapon")] = bomb.unwrap() as u32 + 1;
        snap.ps.words[ps_word!("pm_type")] = 0;
        let drawn = hud.weapon_info(l, &s, &snap, &hud.env(&s, 0, &shell), 0);
        let zero = |d: &OwnerDraw| matches!(d, OwnerDraw::Text { text, .. } if text == "  0");
        assert!(!drawn.iter().any(zero), "{drawn:?}");
        // a mod's numbers in place of the bullets, a grenade's own count alone in the middle
        let frag = hud.weapons.iter().position(|w| w == "frag_grenade_mp");
        let menus = &mut hud.loaded.as_mut().unwrap().script_menus;
        let menu = menus.get_mut(h::WEAPON_INFO_MENU).unwrap();
        let menu = std::sync::Arc::make_mut(menu.layout.as_mut().unwrap());
        menu.items.retain(|it| it.owner_draw == 119);
        menu.items[0].name = "ammotext".into();
        (menu.items[0].owner_draw, menu.items[0].rect[2]) = (OD_AMMO_VALUE, 72.0);
        let l = hud.loaded.as_ref().unwrap();
        let mut numbers = |weapon: u32| {
            snap.ps.words[ps_word!("weapon")] = weapon;
            let draws = hud.weapon_info(l, &s, &snap, &hud.env(&s, 0, &shell), 0);
            let [OwnerDraw::AmmoValue { item, ammo, .. }] = &draws[..] else {
                panic!("{draws:?}");
            };
            let f = l
                .fonts
                .pick(6, item.text_scale, &ScreenPlacement::new(640.0, 480.0));
            ammo_value(f, item, &CountedAmmo { clip: 9, ..*ammo }, 200)
        };
        let (white, red) = ([1.0; 4], |a| [0.89, 0.18, 0.01, a]);
        let of = |t: &str, x, rgba| (t.to_string(), x, rgba);
        let rifle = [
            of(" 9", 0.0, white),
            of(" 9", 0.0, red(0.75)),
            of(" 60", 45.0, white),
            of("|", 29.0, white),
        ];
        assert_eq!(numbers(27), rifle);
        assert_eq!(numbers(frag.unwrap() as u32 + 1), [of("  1", 26.0, white)]);
        // The bullets touch no other piece.
        for d in seen.iter().filter(|d| d.0 != "clip") {
            for [a0, a1] in &d.2 {
                for [b0, b1] in bullets {
                    let apart =
                        a1[0] <= b0[0] || b1[0] <= a0[0] || a1[1] <= b0[1] || b1[1] <= a0[1];
                    assert!(apart, "{d:?} {a0:?}..{a1:?} meets a bullet {b0:?}..{b1:?}");
                }
            }
        }
    }

    /// Halfway at the start, the full red 197 ms (20 pi squared) on.
    #[test]
    fn the_low_clip_flash_eases_toward_red() {
        for (ms, want) in [(0, [1.0, 0.65, 0.65, 0.5]), (197, [1.0, 0.3, 0.3, 0.5])] {
            super::super::tests::close(low_clip_flash([1.0, 1.0, 1.0, 0.5], ms), want);
        }
    }

    /// cod4-hud.md 9: 1.7 refuses a missing alt and one set to 6 itself.
    #[test]
    fn the_launcher_counts_its_rifles_rounds() {
        let hud = |kind, alt: &str| h::WeaponHud {
            ammo_counter_clip: kind,
            alt_weapon: alt.into(),
            ..Default::default()
        };
        let (gl, rifle, other_gl) = (
            hud(6, "m16_gl_mp"),
            hud(1, "gl_m16_mp"),
            hud(6, "gl_m16_mp"),
        );
        let lookup = |n: &str| match n {
            "m16_gl_mp" => Some((&rifle, 27)),
            "gl_m16_mp" => Some((&other_gl, 28)),
            _ => None,
        };
        let kind = |r: Option<(&h::WeaponHud, i32)>| r.map(|(d, slot)| (d.ammo_counter_clip, slot));
        assert_eq!(kind(counted((&gl, 28), lookup)), Some((1, 27)));
        assert_eq!(kind(counted((&rifle, 27), lookup)), Some((1, 27)));
        assert_eq!(kind(counted((&other_gl, 28), lookup)), None);
        let (no_alt, no_kind) = (hud(6, ""), hud(0, "m16_gl_mp"));
        assert_eq!(kind(counted((&no_alt, 3), lookup)), None);
        assert_eq!(kind(counted((&no_kind, 3), lookup)), None);
    }

    /// A magazine's bullets are 4 by 8 pixels and touch.

    #[test]
    fn the_clip_graphic_lays_out_its_rounds() {
        let m = clip_rounds(1, 3, [100.0, 50.0]);
        assert_eq!(
            m,
            [
                [96.0, 46.0, 4.0, 8.0],
                [92.0, 46.0, 4.0, 8.0],
                [88.0, 46.0, 4.0, 8.0]
            ]
        );
        let b = clip_rounds(5, 2, [100.0, 50.0]);
        assert_eq!(b, [[92.0, 48.0, 8.0, 4.0], [84.0, 48.0, 8.0, 4.0]]);
        // Two rows put the first a unit lower.
        let b = clip_rounds(5, 42, [100.0, 50.0]);
        assert_eq!(b.len(), 42);
        for (i, at) in [
            (0, [92.0, 50.0]),
            (19, [-60.0, 50.0]),
            (20, [-60.0, 48.0]),
            (39, [92.0, 48.0]),
            (40, [92.0, 46.0]),
            (41, [84.0, 46.0]),
        ] {
            assert_eq!(b[i], [at[0], at[1], 8.0, 4.0], "round {i}");
        }
        assert!(clip_rounds(6, 1, [0.0, 0.0]).is_empty());
        assert!(clip_rounds(0, 4, [0.0, 0.0]).is_empty());
        assert!(clip_rounds(1, 0, [10.0, 10.0]).is_empty());
        assert!(clip_rounds(3, -2, [10.0, 10.0]).is_empty());
        for kind in [1, 5] {
            assert_eq!(clip_rounds(kind, i32::MAX, [0.0; 2]).len(), MAX_CLIP_ROUNDS);
        }
        let base = [612.5, 431.25];
        assert_eq!(
            clip_rounds(2, 2, base),
            [[580.5, 427.25, 32.0, 8.0], [540.5, 427.25, 32.0, 8.0]]
        );
        assert_eq!(
            clip_rounds(3, 3, base),
            [
                [596.5, 427.25, 16.0, 8.0],
                [576.5, 427.25, 16.0, 8.0],
                [556.5, 427.25, 16.0, 8.0]
            ]
        );
        assert_eq!(
            clip_rounds(4, 2, base),
            [[548.5, 423.25, 64.0, 16.0], [476.5, 423.25, 64.0, 16.0]]
        );
        assert_eq!(
            clip_rounds(5, 5, base),
            [
                [604.5, 429.25, 8.0, 4.0],
                [596.5, 429.25, 8.0, 4.0],
                [588.5, 429.25, 8.0, 4.0],
                [580.5, 429.25, 8.0, 4.0],
                [572.5, 429.25, 8.0, 4.0]
            ]
        );
    }
}
