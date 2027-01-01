//! A CoD2 player's HUD (docs/research/cod2-hud.md): the stock `ui_mp/hud.menu` owner draws
//! (`CG_OwnerDraw`, Mac 0x18cc30), the crosshair (`CG_DrawCrosshair`, Mac 0x1d0784) and the damage
//! flash and direction icons (`CG_Draw2D`, Mac 0x1d114a).

use vcod_common::fguard;

use vcod_cod2::net::{EntityView, Frame, PlayerView, SnapshotView};
use vcod_cod2::pmove::weapon::spread_for_weapon;
use vcod_cod2::ps;
use vcod_common::asset_source::{AssetSource, PakCache};
use vcod_common::localize::Localized;
use vcod_common::net::snapshot::ViewOwner;
use vcod_common::ui_menu::{Limits, UiItem};

use crate::frontend::{Painter, Ui};
use crate::hud::cod2elem::ScreenPlacement;
use crate::hud::font::{self, Slot, UiFonts};
use crate::hud::friends::{CompassFriends, Mark, Sighting, decode_friend_info};
use crate::hud::grenades::{ICON, Marker, POINTER, draw_indicator, in_range, pulse_alpha};
use crate::hud::{HudQuad, angle_normalize_180, angle_normalize_360};
use crate::play::cod2_events::Event2;
use crate::play::cod2_view::{DamageKick, SightLatch};
use crate::play::cod2_weapons::{LevelWeapon, LevelWeapons};
use vcod_cod2::net::events::ET_MISSILE;
use vcod_cod2::net::flags::{
    EF_CROUCHING, EF_DEAD, EF_FRIEND_PING, EF_PING, EF_PRONE, EF_TURRET_STANCE as EF_TURRET,
    PMF_DUCKED as PMF_CROUCH, PMF_PRONE, PMF_SIGHT, TEAM_SPECTATOR,
};
use vcod_cod2::pmove::pm_type::{DEAD as PM_DEAD, SPECTATOR as PM_SPECTATOR};
use vcod_common::pmove::aim::angle_subtract;

/// The owner draws `ui/menudefinition.h` numbers and `hud.menu` uses.
mod od {
    pub const AMMO_VALUE: i32 = 5;
    pub const AMMO_BACKDROP: i32 = 6;
    pub const STANCE: i32 = 20;
    pub const AMMOCLIP_VALUE: i32 = 70;
    pub const CURSORHINT: i32 = 72;
    pub const BAR_HEALTH: i32 = 79;
    pub const MANTLE_HINT: i32 = 80;
    pub const WEAPON_NAME: i32 = 81;
    pub const WEAPON_MODE_ICON: i32 = 83;
    pub const COMPASS: i32 = 84;
    pub const COMPASS_BACK: i32 = 85;
    pub const COMPASS_POINTERS: i32 = 86;
    pub const COMPASS_FRIENDS: i32 = 89;
    pub const BAR_HEALTH_BACK: i32 = 95;
    pub const OFFHAND_ICON_FRAG: i32 = 100;
    pub const OFFHAND_ICON_SMOKE: i32 = 101;
    pub const OFFHAND_AMMO_FRAG: i32 = 102;
    pub const OFFHAND_AMMO_SMOKE: i32 = 103;
    pub const OFFHAND_NAME_FRAG: i32 = 104;
    pub const OFFHAND_NAME_SMOKE: i32 = 105;
    pub const LOW_HEALTH_OVERLAY: i32 = 109;
    /// `UI_AMITALKING` and `UI_TALKER1`..`UI_TALKER4`, the `amitalking`
    /// and `talkers` menus' (UI owner draws, `UI_OwnerDraw` Mac 0x1536b2).
    pub const AM_TALKING: i32 = 266;
    pub const TALKER1: i32 = 267;
    pub const TALKER4: i32 = 270;
}

/// cod2-voice.md 5: the local talk icon, the talking clients by number, the muted ones as bits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VoiceShown {
    /// `UI_AMITALKING`'s test ([`crate::voice::cod2_own_talking`]).
    pub own: bool,
    /// `CL_IsPlayerTalking`'s clients, ascending.
    pub talkers: Vec<u32>,
    /// `CL_IsPlayerMuted`: bit `n` for client `n`.
    pub muted: u64,
}

impl VoiceShown {
    /// `CG_DrawClientScore` (Mac 0x1c51b2): `voice_off` muted, else `voice_on` talking.
    pub fn board_icon(&self, client: u32) -> Option<&'static str> {
        if client < 64 && self.muted >> client & 1 != 0 {
            Some("voice_off")
        } else if self.talkers.contains(&client) {
            Some("voice_on")
        } else {
            None
        }
    }
}

/// `pm_flags` 0x400000: the view follows another client.
const PMF_FOLLOW: i32 = 0x400000;
/// `pm_flags` 0x1000000 and 0x2000000: a spectator may cycle whom he
/// follows, and may stop following.
const PMF_FOLLOW_NEXT: i32 = 0x1000000;
const PMF_FOLLOW_STOP: i32 = 0x2000000;
/// `pm_flags` 0x100000: the crosshair is on a teammate (it draws green).
const PMF_FRIENDLY_CROSSHAIR: i32 = 0x10_0000;
/// `objective_t.state` 4, `"current"`: the compass points at it.
const OBJST_CURRENT: u32 = 4;
/// `objective_t.entNum` for none.
const ENTITYNUM_NONE: i32 = 0x3ff;
/// Configstring 11, the map's `northyaw` (`CG_NorthDirectionChanged`).
const CS_NORTH_YAW: usize = 11;
/// The compass and objective cvars at their defaults.
const COMPASS_SIZE: f32 = 1.0;
const COMPASS_MAX_RANGE: f32 = 1500.0;
const COMPASS_MIN_RANGE: f32 = 0.0;
const COMPASS_MIN_RADIUS: f32 = 0.0;
const OBJECTIVE_MAX_RANGE: f32 = 2048.0;
const OBJECTIVE_MIN_ALPHA: f32 = 1.0;
/// At full range, grid units (`CG_ApplyCompassPointerRadiusScale`'s 43.75).
const COMPASS_RADIUS: f32 = 43.75;
/// `hud_fade_stance`: the stance icon goes 1.7 s after the last cmd with a stance button.
const STANCE_SHOW_MS: i32 = 1700;
/// The weapon name stays 1.8 s after a spawn or a select (`CG_OwnerDraw` 0x51).
const WEAPON_NAME_MS: i32 = 1800;
/// `CG_FadeColor`'s fade for every timed HUD piece.
pub(crate) const FADE_MS: i32 = 700;
/// Low ammo and an empty offhand draw in this (`CG_OwnerDraw`).
const LOW_AMMO_RGB: [f32; 3] = [0.89, 0.18, 0.01];
/// A teammate's chat flash on the compass.
const CHAT_FLASH_MS: i32 = 3000;
/// `cg_hudCompassSoundPingFadeTime`: a ping fades over 2 s past its end.
const PING_FADE_MS: f32 = 2000.0;
/// An MG42's fire ping lasts 50 ms past the event (`CG_EntityEvent` 175).
const MG42_PING_MS: i32 = 50;
/// `cg_hudProneY`: the prone-blocked line's height.
const PRONE_Y: f32 = -160.0;
/// `pm_flags` 0x10000: the cmd's stance change was refused.
const PMF_REFUSED: i32 = 0x1_0000;
/// `cg_hudDamageIconWidth`, `-Height`, `-Offset`, `-Time` defaults.
const DAMAGE_ICON_W: f32 = 128.0;
const DAMAGE_ICON_H: f32 = 64.0;
const DAMAGE_ICON_OFFSET: f32 = 128.0;
const DAMAGE_ICON_MS: i32 = 2000;
/// `hud_healthOverlay_*` defaults (`CG_PulseLowHealthOverlay`).
const PULSE_START: f32 = 0.35;
const PULSE_REGEN_PAUSE_MS: i32 = 5000;
const PULSE_MS: [i32; 3] = [150, 320, 400];
const PULSE_TWO_MUL: f32 = 0.7;
const PULSE_THREE_MUL: f32 = 0.6;
const PULSE_END_MS: i32 = 700;
/// `pulseMags`, one per pulse of the overlay.
const PULSE_MAGS: [f32; 4] = [1.0, 0.8, 0.6, 0.3];

/// One item, its rect already offset by its menu's.
#[derive(Clone, Debug)]
struct Item {
    /// Its `align` is the menu's where it has none.
    ui: UiItem,
    /// What its `dvarTest` said this frame ([`PlayerHud::read_gates`]).
    shown: bool,
    /// Its text as the file has it, else its dvar's this frame.
    text: String,
}

/// The visible items of the visible menus `ui_mp/hud.txt` lists.
fn load_items(fs: &dyn AssetSource) -> Vec<Item> {
    let menus = crate::hud::hudmenu::load_menus(fs, Limits::COD2);
    if menus.is_empty() {
        log::warn!("cod2 hud: no ui_mp/hud.menu");
    }
    menus
        .into_iter()
        .filter(|m| m.visible)
        .flat_map(|m| {
            let align = m.align;
            m.items.into_iter().map(move |i| (align, i))
        })
        .filter(|(_, i)| i.visible)
        .map(|(menu_align, mut ui)| {
            if ui.align == [0, 0] {
                ui.align = menu_align;
            }
            Item {
                text: ui.text.clone(),
                ui,
                shown: true,
            }
        })
        .collect()
}

/// The weapon file's keys that name a HUD image.
const WEAPON_IMAGES: [&str; 6] = [
    "hudIcon",
    "modeIcon",
    "killIcon",
    "reticleCenter",
    "reticleSide",
    "adsOverlayShader",
];

/// `ps.weapons[]`'s bit for `w`.
fn holds(ps: &PlayerView, w: i32) -> bool {
    let (word, b) = (w / 32, w % 32);
    (0..2).contains(&word)
        && w > 0
        && (ps.raw.i32_at(ps!(2 "weapons")[word as usize]) >> b) & 1 != 0
}

/// `ps.ammoclip[slot]`. The wire carries 64 slots; a weapon list with more
/// clip names (a mod's) reads 0 past them.
fn clip_in(ps: &PlayerView, slot: usize) -> i32 {
    ps.raw.ammoclip.get(slot).copied().unwrap_or(0)
}

/// `ps.ammo[slot]`, as [`clip_in`].
fn ammo_in(ps: &PlayerView, slot: usize) -> i32 {
    ps.raw.ammo.get(slot).copied().unwrap_or(0)
}

/// `BG_GetTotalAmmoReserve` (Mac 0x7a9d0) without shared ammo caps (no
/// stock weapon has one): a clip-only weapon's clip, else its ammo.
fn reserve(ps: &PlayerView, w: &LevelWeapon) -> i32 {
    if w.def.flag("clipOnly") {
        clip_in(ps, w.params.clip_index)
    } else {
        ammo_in(ps, w.params.ammo_index)
    }
}

/// `CG_CheckPlayerForLowAmmo` (Mac 0x18b852): the reserve at a fifth of
/// `maxAmmo` or under.
fn low_ammo(ps: &PlayerView, w: &LevelWeapon) -> bool {
    let max = w.def.int("maxAmmo");
    max >= 0 && reserve(ps, w).min(999) as f32 <= max.min(999) as f32 * 0.2
}

/// `CG_CheckPlayerForLowClip` (Mac 0x18b932): the clip at a third of its
/// size or under.
fn low_clip(ps: &PlayerView, w: &LevelWeapon) -> bool {
    let size = w.def.int("clipSize");
    let clip = clip_in(ps, w.params.clip_index);
    !w.def.flag("clipOnly") && clip >= 0 && size >= 1 && clip.min(999) as f32 <= size as f32 * 0.33
}

/// `CG_FadeColor` (Mac 0x1a1b0e)'s alpha: 1 for `total - fade` ms past
/// `start`, then down to 0 at `total`; `None` once over or unset.
pub(crate) fn fade(start: i32, now: i32, total: i32, fade: i32) -> Option<f32> {
    let t = now.wrapping_sub(start);
    if start == 0 || t >= total {
        return None;
    }
    let left = total.wrapping_sub(t);
    Some(if left < fade {
        left as f32 / fade as f32
    } else {
        1.0
    })
}

/// `vectoyaw`, degrees.
fn vectoyaw(x: f32, y: f32) -> f32 {
    if x == 0.0 && y == 0.0 {
        0.0
    } else {
        angle_normalize_360(y.atan2(x).to_degrees())
    }
}

/// `CG_PulseLowHealthOverlay` (Mac 0x18b2ae): four pulses after the health drops under
/// `hud_healthOverlay_pulseStart`.
#[derive(Default)]
struct Pulse {
    last_frac: f32,
    hurt_time: i32,
    index: usize,
    active: bool,
    phase_start: i32,
    alpha_from: f32,
    alpha_to: f32,
    phase_ms: i32,
    phase: u8,
}

impl Pulse {
    /// `CG_ResetLowHealthOverlay` (Mac 0x18a650), from `CG_Respawn`: the end phase's alpha
    /// (`hud_healthOverlay_phaseEnd_toAlpha` 0) held, the health read as full.
    fn reset(&mut self) {
        self.active = false;
        self.alpha_to = 0.0;
        self.phase_ms = 0;
        self.phase = 0;
        self.index = 0;
        self.last_frac = 1.0;
    }

    fn step(&mut self, frac: f32, now: i32) {
        if frac < self.last_frac && frac < PULSE_START {
            self.hurt_time = now;
            self.index = 0;
        }
        self.last_frac = frac;
        if self
            .phase_start
            .wrapping_add(self.phase_ms)
            .wrapping_sub(now)
            > 0
        {
            return;
        }
        if frac < PULSE_START {
            self.active = true;
        } else if !self.active {
            return;
        }
        self.phase_start = now;
        self.alpha_from = self.alpha_to;
        if self.index > 3 {
            self.active = false;
            self.alpha_to = 0.0;
            self.phase_ms = PULSE_END_MS;
            self.phase = 0;
            return;
        }
        let mag = PULSE_MAGS[self.index];
        match self.phase {
            0 => {
                self.alpha_to = fguard::clamp(mag, 0.0, 1.0);
                self.phase_ms = PULSE_MS[0];
                self.phase = 1;
            }
            1 => {
                self.alpha_to = fguard::clamp(mag * PULSE_TWO_MUL, 0.0, 1.0);
                self.phase_ms = PULSE_MS[1];
                self.phase = 2;
            }
            _ => {
                self.alpha_to = fguard::clamp(mag * PULSE_THREE_MUL, 0.0, 1.0);
                self.phase_ms = PULSE_MS[2];
                self.phase = 0;
                let cycle: i32 = PULSE_MS.iter().sum();
                if now.wrapping_sub(self.hurt_time) >= PULSE_REGEN_PAUSE_MS - 3 * cycle {
                    self.index += 1;
                }
            }
        }
    }

    /// `CG_OwnerDraw` 0x6d.
    fn alpha(&self, now: i32) -> f32 {
        let t = now.wrapping_sub(self.phase_start).max(0);
        if self.phase_ms < 1 || self.phase_ms <= t {
            self.alpha_to
        } else {
            self.alpha_from + (self.alpha_to - self.alpha_from) * t as f32 / self.phase_ms as f32
        }
    }
}

/// What an offhand owner draw paints.
#[derive(Clone, Copy)]
enum Offhand {
    Icon,
    Count,
    Name,
}

/// One `hit_direction` icon: its start, length and the damage's yaw.
#[derive(Clone, Copy, Default)]
struct DamageIcon {
    start: i32,
    ms: i32,
    yaw: f32,
}

/// `CG_UpdateCompassOrientation` (Mac 0x1a1bbc): `cg + 0x2c5b0` (the face's angle), `0x2c5b4` (its
/// speed), `0x2c5a8` (the clock).
#[derive(Clone, Copy, Debug, Default)]
struct CompassSpring {
    last: i32,
    angle: f32,
    speed: f32,
}

impl CompassSpring {
    /// In 5 ms steps; a clock gone back or 500 ms unseen snaps to `target`.
    fn step(&mut self, target: f32, now: i32) -> f32 {
        let mut dt = now.wrapping_sub(self.last);
        if dt < 0 || dt as f32 > 500.0 {
            *self = CompassSpring {
                last: now,
                angle: target,
                speed: 0.0,
            };
            return self.angle;
        }
        self.last = now;
        let mut d = angle_subtract(self.angle, target);
        loop {
            if dt < 1 {
                self.angle = angle_normalize_360(d + target);
                return self.angle;
            }
            let step = if dt < 6 {
                let s = dt as f32 * 0.001;
                dt = 0;
                s
            } else {
                dt -= 5;
                5.0 * 0.001
            };
            if d.abs() < 0.25 && self.speed.abs() < 1.0 {
                self.angle = target;
                self.speed = 0.0;
                return self.angle;
            }
            d = angle_normalize_180(step * self.speed + d);
            if d > 0.0 {
                self.speed -= step * 1000.0;
            } else if d < 0.0 {
                self.speed += step * 1000.0;
            }
            let mut v = self.speed - (self.speed + self.speed) * step;
            if v <= 0.0 {
                if d < 0.0 {
                    v -= v * 3.5 * step;
                }
                let w = step + v;
                v = if w > 0.0 { 0.0 } else { w };
            } else {
                if d > 0.0 {
                    v -= v * 3.5 * step;
                }
                v -= step;
                if v < 0.0 {
                    v = 0.0;
                }
            }
            self.speed = fguard::clamp(v, -30000.0, 30000.0);
        }
    }
}

/// `cg + 0x2c5d0 + n * 0x1c`: the end of his last shot's ping, whether he is an enemy, and where he
/// fired from.
#[derive(Clone, Copy, Debug, Default)]
struct Ping {
    until: i32,
    enemy: bool,
    pos: [f32; 2],
}

/// A command's bound keys as a hint prints them.
pub type KeyLookup = dyn Fn(&str) -> Option<String>;

/// The drawn body's feet, view yaw and `viewHeightCurrent`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stand {
    pub feet: glam::Vec3,
    pub yaw: f32,
    pub view_height: f32,
}

impl From<vcod_cod2::pmove::PlayerState> for Stand {
    fn from(ps: vcod_cod2::pmove::PlayerState) -> Self {
        Stand {
            feet: ps.origin,
            yaw: ps.view_angles[1],
            view_height: ps.view_height_current,
        }
    }
}

/// What the caller knows that the playerstate does not.
pub struct HudInput<'a> {
    /// `cg.refdef`'s eye and angles.
    pub view: (glam::Vec3, [f32; 3]),
    pub stand: Stand,
    /// The shellshock's, on the refdef's axis alone.
    pub shock_kick: [f32; 2],
    /// `cg.predictedPlayerState`'s `fWeaponPosFrac`.
    pub sight: f32,
    pub weapons: &'a LevelWeapons,
    /// `cg_weaponSelect`, the weapon the keys asked for; 0 in a demo.
    pub selected: u8,
    /// `cg + 0x2be54`: `cg.time` at the last select or weapon key.
    pub selected_at: i32,
    /// `+activate`'s key, for the hints' `&&1`.
    pub use_key: &'a str,
    /// The mantle hint's.
    pub jump_key: Option<&'a str>,
    /// `cg_drawMantleHint`.
    pub mantle_hint: bool,
    /// `cg_drawGun`: off, the crosshair stays up through the sight
    /// (`CG_DrawCrosshair`).
    pub draw_gun: bool,
    /// `cg_drawCrosshair`: off, the held weapon's reticle goes; the scope's
    /// overlay and a mounted gun's reticle stay (`CoD2MP_s.exe` 0x4c9617).
    pub draw_crosshair: bool,
    /// `hud_enable`: off, most owner draws go.
    pub enabled: bool,
    /// As [`crate::cod2_hud::Cod2Hud::hidden`]: the scope's overlay alone stays (0x4c9500).
    pub hidden: bool,
    /// A command's bound keys as the hints print them, `None` when it has none. `None` while
    /// `cg_hudStanceHintPrints` is 0.
    pub stance_keys: Option<&'a KeyLookup>,
    /// A stance button in either of our newest two cmds (`CG_CheckTimedMenus`, `CoD2MP_s.exe`
    /// 0x4ca250).
    pub stance_button: bool,
    /// `cg_hintFadeTime`, ms: a cursor hint's life past its last frame.
    pub hint_fade_ms: i32,
    /// The grenade icon's dvars.
    pub grenade: Marker,
    /// Voice chat's icons and talkers.
    pub voice: &'a VoiceShown,
}

/// `UI_OwnerDraw` 267..270 (Mac 0x1536b2, cod2-voice.md 5): `voice_on` in the item's rect, the
/// talker's name 2 past it. A talker the player list lacks gets the icon alone.
fn talker(item: &UiItem, frame: &Frame, client: u32, cx: &Ctx, out: &mut Vec<HudQuad>) {
    let [x, y, w, h] = item.rect;
    cx.pic(item.rect, item.align, item.fore, "voice_on", out);
    let Some(c) = frame.snap.clients.iter().find(|c| c.number == client) else {
        return;
    };
    let name = vcod_common::text::clean_str(&c.name());
    let th = cx.height(item.text_scale);
    let base = th + y + (h - th) * 0.5;
    cx.text(
        &name,
        x + w + 2.0,
        base,
        item.align,
        item.text_scale,
        item.fore,
        item.text_style,
        out,
    );
}

/// `CG_DrawPlayerStance`'s hint commands (Mac 0x36de80, 0x36de20, 0x36ddc0) by the stance held, for
/// the stand, crouch and prone lines: the first with a key prints.
const STANCE_HINT_COMMANDS: [[&[&str]; 3]; 3] = [
    [
        &[],
        &["gocrouch", "togglecrouch", "lowerstance", "+movedown"],
        &["goprone", "+prone"],
    ],
    [
        &["+gostand", "raisestance", "+moveup"],
        &[],
        &["goprone", "lowerstance", "toggleprone", "+prone"],
    ],
    [
        &["+gostand", "toggleprone"],
        &[
            "gocrouch",
            "togglecrouch",
            "raisestance",
            "+movedown",
            "+moveup",
        ],
        &[],
    ],
];
pub fn stance_hint_commands() -> impl Iterator<Item = &'static str> {
    let mut all: Vec<&'static str> = STANCE_HINT_COMMANDS
        .iter()
        .flatten()
        .flat_map(|r| r.iter().copied())
        .collect();
    all.sort_unstable();
    all.dedup();
    all.into_iter()
}

/// Each line's text: `&&1` is the key.
const STANCE_HINT_KEYS: [&str; 3] = [
    "PLATFORM_STANCEHINT_STAND",
    "PLATFORM_STANCEHINT_CROUCH",
    "PLATFORM_STANCEHINT_PRONE",
];

#[derive(Default)]
pub struct PlayerHud {
    items: PakCache<Option<Vec<Item>>>,
    /// `cg + 0x2c5cc` (`CoD2MP_s.exe` 0x151a64c): the stance icon's clock, 0 while hidden.
    stance_shown_at: i32,
    pulse: Pulse,
    last_damage_event: Option<i32>,
    /// The `serverTime` of the last snapshot taken.
    taken_ms: i32,
    damage: [DamageIcon; 8],
    rng: u32,
    /// The `cod2_input::spawn_key` the clocks were set for, and when.
    spawn: Option<ViewOwner>,
    spawned_at: i32,
    /// `CG_DamageFeedback`'s kick and red flash.
    kick: DamageKick,
    /// The zoom's in-or-out latch, for the scope overlay.
    latch: SightLatch,
    compass: CompassSpring,
    /// The fire pings by client number.
    pings: Vec<Ping>,
    /// `cg + 0x2be30`: when the prone-blocked line goes.
    prone_blocked_until: i32,
    /// `cg + 0x2be34`, `0x2be38`: the stance the hints last saw and when
    /// it changed under `cg_hudStanceHintPrints` (0 with it off).
    hint_stance: i32,
    stance_hint_at: i32,
    /// `cg + 0x2bde8..0x2bdf4`: the cursor hint and its string last seen,
    /// when, and `cg_hintFadeTime` then.
    cursor_hint: (i32, i32, i32, i32),
    /// The teammates' half of the same records.
    friends: CompassFriends,
}

/// One HUD frame's drawing context.
struct Ctx<'a> {
    fonts: &'a UiFonts,
    /// The `UI_GetFontHandle` handle text draws with: 0 `Default`, 4
    /// `BigFixed`.
    slot: Slot,
    sp: ScreenPlacement,
    /// Real pixels per grid unit, vertically.
    k: f32,
    screen_w: f32,
    screen_h: f32,
    loc: &'a Localized,
    now: i32,
}

impl<'a> Ctx<'a> {
    /// A context for a `w` by `h` window.
    fn new(
        fonts: &'a UiFonts,
        slot: Slot,
        (w, h): (f32, f32),
        loc: &'a Localized,
        now: i32,
    ) -> Self {
        Ctx {
            fonts,
            slot,
            sp: ScreenPlacement::new(w, h),
            k: h / 480.0,
            screen_w: w,
            screen_h: h,
            loc,
            now,
        }
    }

    /// `Window_Paint` and `Item_Text_Paint` (Mac 0x169784) of an item; returns where its text
    /// ends on its rect's grid.
    fn plain(&self, item: &Item, out: &mut Vec<HudQuad>) -> f32 {
        let v = crate::frontend::cod2::grid(self.screen_w, self.screen_h);
        let p = Painter {
            v,
            fonts: Some(self.fonts),
            exact: true,
        };
        let placed = UiItem {
            rect: crate::frontend::cod2::on_grid(&self.sp, &v, item.ui.rect, item.ui.align),
            ..item.ui.clone()
        };
        p.window(&placed, (placed.back, placed.border_color), None, out);
        let text = self.loc.translate(&item.text);
        let w = p.width(&text, &placed);
        let (x, y) = Ui::text_origin(&placed, w, false);
        p.text(&text, x, y, &placed, placed.fore, placed.text_style, out);
        Ui::text_origin(&item.ui, w, false).0 + w
    }

    /// `UI_DrawHandlePic`: `rect` placed by `align`, `uv` its corners.
    fn pic(
        &self,
        rect: [f32; 4],
        align: [i32; 2],
        rgba: [f32; 4],
        m: &str,
        out: &mut Vec<HudQuad>,
    ) {
        self.rotated(rect, align, 0.0, rgba, m, out);
    }

    /// `CL_DrawStretchPicPhysical`: real pixels, texture corners `uv`
    /// (`s0, t0, s1, t1`).
    fn physical(&self, r: [f32; 4], uv: [f32; 4], rgba: [f32; 4], m: &str, out: &mut Vec<HudQuad>) {
        out.push(HudQuad::rect_uv(r, uv, rgba, m));
    }

    /// `CL_DrawStretchPic`: `r` placed by `align`, texture corners `uv`.
    fn stretch(
        &self,
        r: [f32; 4],
        align: [i32; 2],
        uv: [f32; 4],
        rgba: [f32; 4],
        m: &str,
        out: &mut Vec<HudQuad>,
    ) {
        let (x, w) = self.sp.axis(0, r[0], r[2], align[0]);
        let (y, h) = self.sp.axis(1, r[1], r[3], align[1]);
        self.physical([x, y, w, h], uv, rgba, m, out);
    }

    /// `CG_DrawRotatedPic` (Mac 0x1a242e): placed whole, then turned
    /// `angle` degrees about its centre in real pixels.
    fn rotated(
        &self,
        r: [f32; 4],
        align: [i32; 2],
        angle: f32,
        rgba: [f32; 4],
        m: &str,
        out: &mut Vec<HudQuad>,
    ) {
        if rgba[3] <= 0.0 {
            return;
        }
        let (x, w) = self.sp.axis(0, r[0], r[2], align[0]);
        let (y, h) = self.sp.axis(1, r[1], r[3], align[1]);
        out.push(crate::hud::cod2elem::rotated_pic(
            [x, y, w, h],
            angle,
            rgba,
            m,
        ));
    }

    fn font(&self, scale: f32) -> &font::Font {
        self.fonts.pick(self.slot, scale, self.screen_h)
    }

    /// `UI_TextWidth`, grid units.
    fn width(&self, s: &str, scale: f32) -> f32 {
        font::text_units(self.font(scale), s, scale).trunc()
    }

    /// `UI_TextHeight`, grid units.
    fn height(&self, scale: f32) -> f32 {
        (self.font(scale).line_advance * scale).trunc()
    }

    /// `UI_DrawText`: the baseline at grid `(x, y)` under `align`; an owner draw's `style` is its
    /// item's `textstyle` (`Item_OwnerDraw_Paint`, CoD2MP_s.exe 0x5417d4).
    fn text(
        &self,
        s: &str,
        x: f32,
        y: f32,
        align: [i32; 2],
        scale: f32,
        rgba: [f32; 4],
        style: i32,
        out: &mut Vec<HudQuad>,
    ) {
        if s.is_empty() || rgba[3] <= 0.0 {
            return;
        }
        let f = self.font(scale);
        let px = self.sp.axis(0, x, 0.0, align[0]).0;
        let py = self.sp.axis(1, y, 0.0, align[1]).0;
        let style = font::TextStyle::Cod2 { style, snap: true };
        let px_scale = scale / f.unit_scale() * self.k;
        font::layout_on(f, s, [px, py], px_scale, rgba, style, self.k, out);
    }
}

/// `CG_DrawCrosshair` (Mac 0x1d0784, cod2-hud.md 10): `alpha` is `cg_crosshairAlpha` (1) times `1
/// -` the scope overlay's (0x1d0320).
#[derive(Clone, Copy, Debug, PartialEq)]
struct CrosshairParts {
    alpha: f32,
    /// The crosshair itself, the centre and the sides.
    crosshair: bool,
    /// `cg_drawGun 0`'s second centre, its size over `reticleCenterSize`.
    extra: Option<f32>,
}

impl CrosshairParts {
    /// `pos` is the sight fraction, `overlay` a scope's alpha, `scale` the crosshair's shrink past
    /// the sight's crosshair fraction (1 short of it).
    fn of(pos: f32, overlay: Option<f32>, draw_gun: bool, scale: f32) -> Option<Self> {
        let alpha = 1.0 - overlay.unwrap_or(0.0);
        if alpha < 0.01 || (pos == 1.0 && draw_gun) {
            return None;
        }
        Some(CrosshairParts {
            alpha,
            crosshair: pos != 1.0,
            extra: (!draw_gun && scale < 1.0).then_some(1.5 - scale),
        })
    }
}

fn rgba(rgb: [f32; 4], a: f32) -> [f32; 4] {
    [rgb[0], rgb[1], rgb[2], a]
}

impl PlayerHud {
    /// Which items their `dvarTest` shows, off `dvar`'s values (`Item_EnableShowViaDvar`).
    pub fn read_gates<'a>(&mut self, fs: &dyn AssetSource, dvar: impl Fn(&str) -> Option<&'a str>) {
        for item in self.items.of(fs).get_or_insert_with(|| load_items(fs)) {
            let gate = item.ui.gate.as_ref();
            item.shown = gate.is_none_or(|g| g.passes(dvar(&g.cvar)));
            if let Some(name) = item.ui.cvar.as_ref().filter(|_| item.ui.text.is_empty()) {
                dvar(name).unwrap_or_default().clone_into(&mut item.text);
            }
        }
    }

    /// Steps the clocks and draws the crosshair, on a `w` x `h` window at cgame time `now`.
    pub fn build_first(
        &mut self,
        frame: &Frame,
        loc: &Localized,
        fonts: &UiFonts,
        (w, h): (f32, f32),
        now: i32,
        input: &HudInput,
        out: &mut Vec<HudQuad>,
    ) {
        self.track(frame, now, input);
        if frame.snap.ps.pm_type < PM_SPECTATOR {
            let cx = Ctx::new(fonts, Slot::Default, (w, h), loc, now);
            self.crosshair(frame, &cx, input, out);
        }
    }

    /// `Menu_PaintAll` of the HUD menus, over the background hudelems.
    pub fn build_menus(
        &mut self,
        frame: &Frame,
        fs: &dyn AssetSource,
        loc: &Localized,
        fonts: &UiFonts,
        (w, h): (f32, f32),
        now: i32,
        input: &HudInput,
        out: &mut Vec<HudQuad>,
    ) {
        self.time_stance(frame.snap.ps.eflags, input.stance_button, now);
        if input.hidden {
            return;
        }
        let cx = Ctx::new(fonts, Slot::Default, (w, h), loc, now);
        let items = self.items.of(fs).take();
        let items = items.unwrap_or_else(|| load_items(fs));
        for item in items.iter().filter(|i| i.shown) {
            if item.ui.ownerdraw == 0 {
                cx.plain(item, out);
            } else if item.ui.text.is_empty() {
                self.owner_draw(&item.ui, frame, &cx, input, out);
            } else {
                // `Item_OwnerDraw_Paint` (Mac 0x16a712): 8 past the item's text.
                let mut after = item.ui.clone();
                after.rect[0] = cx.plain(item, out) + 8.0;
                self.owner_draw(&after, frame, &cx, input, out);
            }
        }
        *self.items.of(fs) = Some(items);
    }

    /// `CG_Draw2D`'s line for a free spectator (`pm_type` 4, Mac 0x1d114a), before the hudelems.
    pub fn spectator(
        &self,
        frame: &Frame,
        fonts: &UiFonts,
        (w, h): (f32, f32),
        loc: &Localized,
        out: &mut Vec<HudQuad>,
    ) {
        if frame.snap.ps.pm_type != PM_SPECTATOR {
            return;
        }
        let cx = Ctx::new(fonts, Slot::BigFixed, (w, h), loc, 0);
        let s = loc.get("CGAME_SPECTATOR").unwrap_or("CGAME_SPECTATOR");
        let x = -cx.width(s, 0.5) * 0.5;
        cx.text(s, x, -27.0, [7, 3], 0.5, [1.0; 4], 3, out);
    }

    /// `CG_DrawCrosshairNames`' line (Mac 0x1cddb4, CoD2MP_s.exe 0x4c99c8) at
    /// `cg_drawCrosshairNamesPosX` and 16 under `cg_drawCrosshairNamesPosY`.
    pub fn crosshair_name(
        &self,
        s: &str,
        rgba: [f32; 4],
        (x, y): (i32, i32),
        fonts: &UiFonts,
        (w, h): (f32, f32),
        loc: &Localized,
        out: &mut Vec<HudQuad>,
    ) {
        let cx = Ctx::new(fonts, Slot::Default, (w, h), loc, 0);
        cx.text(
            s,
            x as f32,
            (y + 16) as f32,
            [0, 0],
            1.0 / 3.0,
            rgba,
            3,
            out,
        );
    }

    /// The spectator's follow keys (`CG_DrawSpectatorMessage`, Mac 0x1cfeba), then `following` and
    /// the name outside the killcam (`CG_DrawFollow`, Mac 0x1ced8a). `keys` are the bound keys of
    /// `+attack`, `toggleads` and `+melee`, empty when unbound, `None` under a menu.
    pub fn follow(
        &self,
        frame: &Frame,
        fonts: &UiFonts,
        (w, h): (f32, f32),
        loc: &Localized,
        keys: Option<&[String; 3]>,
        out: &mut Vec<HudQuad>,
    ) {
        let ps = &frame.snap.ps;
        let cx = Ctx::new(fonts, Slot::Default, (w, h), loc, 0);
        if ps.pm_flags & (PMF_FOLLOW_NEXT | PMF_FOLLOW_STOP) != 0
            && let Some(keys) = keys
        {
            const SCALE: f32 = 0.208_333_33;
            let line = cx.height(SCALE);
            let mut y = line * -2.0 + 436.0;
            let mut lines = Vec::new();
            if ps.pm_flags & PMF_FOLLOW_NEXT != 0 {
                lines.push(("PLATFORM_FOLLOWNEXTPLAYER", &keys[0]));
                lines.push(("PLATFORM_FOLLOWPREVIOUSPLAYER", &keys[1]));
            }
            if ps.pm_flags & PMF_FOLLOW_STOP != 0 {
                lines.push(("PLATFORM_FOLLOWSTOP", &keys[2]));
            }
            for (text, key) in lines {
                let key = if key.is_empty() {
                    loc.get("KEY_UNBOUND").unwrap_or("KEY_UNBOUND")
                } else {
                    key.as_str()
                };
                let s = loc.get(text).unwrap_or(text).replacen("&&1", key, 1);
                cx.text(&s, 240.0, y, [0, 0], SCALE, [1.0; 4], 3, out);
                y += line;
            }
        }
        if ps.pm_flags & PMF_FOLLOW != 0 && !ps.in_killcam() {
            const SCALE: f32 = 1.0 / 3.0;
            let name = frame
                .snap
                .clients
                .iter()
                .find(|c| c.number as i32 == ps.client_num)
                .map_or_else(|| "?".to_string(), |c| c.name());
            let following = loc.get("CGAME_FOLLOWING").unwrap_or("CGAME_FOLLOWING");
            for (s, y) in [(following, 40.0), (name.as_str(), 65.0)] {
                let x = -cx.width(s, SCALE) * 0.5;
                cx.text(s, x, y, [7, 1], SCALE, [1.0; 4], 3, out);
            }
        }
    }

    /// What `CG_Draw2D` paints after the scoreboard.
    pub fn build_late(
        &mut self,
        frame: &Frame,
        input: &HudInput,
        fonts: &UiFonts,
        (w, h): (f32, f32),
        now: i32,
        loc: &Localized,
        out: &mut Vec<HudQuad>,
    ) {
        let weapons = input.weapons;
        let ps = &frame.snap.ps;
        if ps.pm_type >= PM_SPECTATOR && ps.pm_type != PM_DEAD {
            return;
        }
        let cx = Ctx::new(fonts, Slot::Default, (w, h), loc, now);
        if let Some(c) = self.kick.flash(now) {
            cx.physical(
                [-10.0, -10.0, w + 10.0, h + 10.0],
                [0.0, 0.0, 1.0, 1.0],
                c,
                "white",
                out,
            );
        }
        if !self.under_overlay(ps, input) {
            self.damage_icons(input, &cx, out);
            grenades(frame, input, &cx, out);
        }
        if let Some(weap) = weapons.get(weapons.in_view(ps)) {
            let ads = weap.sight.0.ads;
            self.latch.step(ads, input.sight);
        }
    }

    /// `CG_DamageFeedback`'s view kick, for the drawn view.
    pub fn damage_kick(&self) -> DamageKick {
        self.kick
    }

    /// Fire pings on the compass (`CG_FireWeapon`, Mac 0x1d823c, `CG_CompassAddWeaponPingInfo`,
    /// 0x18f060): an enemy's keeps his spot; an MG42 pings its gunner, the event's parm, for 50 ms
    /// at the turret (0x1e4650), but for the gun the view rides.
    pub fn on_events(&mut self, events: &[Event2], frame: &Frame, now: i32) {
        use vcod_cod2::net::events::EV_FIRE_WEAPON_MG42;
        let ps = &frame.snap.ps;
        // `cg.clientNum`, not the followed client's: his shots ping.
        let own = ps.own_client_num;
        for ev in events {
            let (n, until) = if ev.event == EV_FIRE_WEAPON_MG42 {
                let gunner = frame
                    .snap
                    .entities
                    .iter()
                    .find(|e| e.number as i32 == ev.parm);
                let ridden = ps.raw.i32_at(ps!("viewlocked_entNum"));
                if gunner.is_none_or(|g| g.etype != 1) || ev.entity as i32 == ridden {
                    continue;
                }
                (ev.parm, now.wrapping_add(MG42_PING_MS))
            } else if ev.is_player_shot() {
                (ev.entity as i32, now)
            } else {
                continue;
            };
            if n == own || !(0..64).contains(&n) {
                continue;
            }
            let Some(team) = frame.snap.client(n).map(|c| c.team()) else {
                continue;
            };
            if team == TEAM_SPECTATOR {
                continue;
            }
            let ours = frame.snap.client(own).map_or(0, |c| c.team());
            if self.pings.len() < 64 {
                self.pings.resize(64, Ping::default());
            }
            let p = &mut self.pings[n as usize];
            p.until = until;
            p.enemy = ours == 0 || ours != team;
            if p.enemy {
                p.pos = [ev.pos.x, ev.pos.y];
            }
        }
    }

    /// Keeps the ping of a shot `client` fired this frame whole until its sound ends
    /// (`CG_PlaySoundAlias` returns the length).
    pub fn hold_shot(&mut self, client: u32, until: i32) {
        let ping = self.pings.get_mut(client as usize);
        if let Some(p) = ping.filter(|p| p.until != 0) {
            p.until = until;
        }
    }

    /// `CG_DrawWeapReticle` (Mac 0x1d0320): the overlay centred, whole when wider than 320 or
    /// taller than 240, else as four mirrored quarters; `CG_DrawFrameOverlay` (0x1cdbf2) fills the
    /// screen round it with the texture's edge.
    fn scope_overlay(
        &self,
        weap: &LevelWeapon,
        ps: &PlayerView,
        input: &HudInput,
        cx: &Ctx,
        out: &mut Vec<HudQuad>,
    ) {
        let pos = input.sight;
        let Some(a) = weap.sight.0.overlay_alpha(pos, self.latch.zooming_in) else {
            return;
        };
        let m = weap.def.str("adsOverlayShader");
        if m.is_empty() {
            return;
        }
        let c = [1.0, 1.0, 1.0, a];
        let (w, h) = (
            weap.def.float("adsOverlayWidth"),
            weap.def.float("adsOverlayHeight"),
        );
        // `CG_CalcCrosshairPosition`: a scope's gun points down the view before the kick.
        let gun = crate::play::shock::unkicked(input.shock_kick).x_axis;
        let fov = crate::play::cod2_view::view_fov(
            crate::camera::DEFAULT_FOV_DEG,
            ps.pm_type,
            ps.eflags,
            Some(&weap.sight.0),
            pos,
            self.latch,
        );
        let fov = (fov, crate::camera::fov_y(fov, 4.0 / 3.0));
        let [x, y] = crate::hud::scope::gun_point(gun.to_array(), fov, (640.0, 480.0));
        let (x, y) = (x - 320.0, y - 240.0);
        let al = [2, 2];
        let rect = if w > 320.0 || h > 240.0 {
            let r = [x + w * -0.5, y + h * -0.5, w, h];
            cx.stretch(r, al, [0.0, 0.0, 1.0, 1.0], c, m, out);
            r
        } else {
            for (r, uv) in [
                ([x - w, y - h, w, h], [0.0, 0.0, 1.0, 1.0]),
                ([x, y - h, w, h], [1.0, 0.0, 0.0, 1.0]),
                ([x - w, y, w, h], [0.0, 1.0, 1.0, 0.0]),
                ([x, y, w, h], [1.0, 1.0, 0.0, 0.0]),
            ] {
                cx.stretch(r, al, uv, c, m, out);
            }
            [x - w, y - h, w + w, h + h]
        };
        let (x0, pw) = cx.sp.axis(0, rect[0], rect[2], 2);
        let (y0, ph) = cx.sp.axis(1, rect[1], rect[3], 2);
        let (x1, y1) = (x0 + pw, y0 + ph);
        let (sw, sh) = (cx.screen_w, cx.screen_h);
        if x0 > 0.0 {
            cx.physical([0.0, 0.0, x0, sh], [0.0, 0.0, 0.0, 1.0], c, m, out);
        }
        if x1 < sw {
            cx.physical([x1, 0.0, sw - x1, sh], [0.0, 0.0, 0.0, 1.0], c, m, out);
        }
        if y0 > 0.0 {
            cx.physical([x0, 0.0, x1 - x0, y0], [0.0, 0.0, 1.0, 0.0], c, m, out);
        }
        if y1 < sh {
            cx.physical([x0, y1, x1 - x0, sh - y1], [0.0, 0.0, 1.0, 0.0], c, m, out);
        }
    }

    /// `CG_Respawn` (Mac 0x1e3c56), run when `(clientNum, stats[5])` changes, after `cg.snap` took
    /// the new playerstate: its `damageEvent` is the baseline.
    fn reset_for_spawn(&mut self, spawn: ViewOwner, now: i32) {
        if self.spawn.replace(spawn) == Some(spawn) {
            return;
        }
        self.spawned_at = now;
        self.damage = Default::default();
        self.last_damage_event = None;
        self.prone_blocked_until = 0;
        self.kick = DamageKick {
            flash_until: self.kick.flash_until,
            ..DamageKick::default()
        };
        self.pulse.reset();
    }

    /// `CG_CheckTimedMenus` (Mac 0x1ce0ae) for the stance menu: a stance button, or a gun manned
    /// prone or crouched, shows the icon.
    fn time_stance(&mut self, eflags: i32, button: bool, now: i32) {
        let manned = [EF_PRONE | 0x100, EF_CROUCHING | 0x200]
            .iter()
            .any(|&gun| eflags & gun == gun);
        if button || manned {
            self.stance_shown_at = now;
        } else if now.wrapping_sub(self.stance_shown_at) < 0 {
            // Another level's clock: a fresh `cg` starts at 0.
            self.stance_shown_at = 0;
        }
    }

    /// The snapshots a frame went through but its last, of a view nothing predicts:
    /// `CG_SetNextSnap` runs `CG_TransitionPlayerState` for each (cod2-protocol.md 18.5). `view` is
    /// the drawn view's angles.
    pub fn pass<'a>(
        &mut self,
        passed: impl Iterator<Item = &'a SnapshotView>,
        view: [f32; 3],
        now: i32,
    ) {
        let mut passed = passed.peekable();
        while let Some(s) = passed.next()
            && passed.peek().is_some()
        {
            self.reset_for_spawn(crate::play::cod2_input::spawn_key(&s.ps.raw), now);
            self.damaged(&s.ps, self.taken_ms, view, now);
            self.taken_ms = s.server_time.raw();
        }
    }

    /// `CG_DamageFeedback` (Mac 0x1e3e10) on a new `damageEvent`; `snap_ms` is `cg.snap`'s time.
    fn damaged(&mut self, ps: &PlayerView, snap_ms: i32, view: [f32; 3], now: i32) {
        let event = ps.raw.i32_at(ps!("damageEvent"));
        let last = self.last_damage_event.replace(event);
        if last.is_none_or(|l| l == event) || ps.raw.i32_at(ps!("damageCount")) == 0 {
            return;
        }
        let (yaw, pitch) = (
            ps.raw.i32_at(ps!("damageYaw")),
            ps.raw.i32_at(ps!("damagePitch")),
        );
        let axis = vcod_common::pmove::aim::angles_to_axis_msvc(view).map(glam::Vec3::from);
        let count = ps.raw.i32_at(ps!("damageCount"));
        self.kick = DamageKick::feedback(yaw, pitch, count, axis, snap_ms, now);
        if (yaw, pitch) != (255, 255) {
            let slot = (0..8)
                .min_by_key(|&i| self.damage[i].start)
                .expect("eight slots");
            self.rng = self.rng.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let r = (self.rng >> 16 & 0x7fff) as f32 / 32768.0;
            self.damage[slot] = DamageIcon {
                start: snap_ms,
                ms: DAMAGE_ICON_MS,
                yaw: angle_normalize_360(yaw as f32 / 255.0 * 360.0 + (r - 0.5) * 20.0),
            };
        }
    }

    /// The clocks the HUD fades on.
    fn track(&mut self, frame: &Frame, now: i32, input: &HudInput) {
        let ps = &frame.snap.ps;
        self.reset_for_spawn(crate::play::cod2_input::spawn_key(&ps.raw), now);
        if ps.pm_flags & PMF_REFUSED != 0 && now.wrapping_sub(self.prone_blocked_until) > 0 {
            self.prone_blocked_until = now.wrapping_add(1500);
        }
        // `CG_DrawPlayerStance` (Mac 0x18bbbc): the hints' clock.
        let held = ps.pm_flags & 3;
        if input.stance_keys.is_none() {
            self.stance_hint_at = 0;
        } else if self.hint_stance != held {
            self.stance_hint_at = now;
        }
        self.hint_stance = held;
        self.friends
            .feed(now, sightings(frame, input.view.0), CHAT_FLASH_MS);
        // `CG_DrawCursorhint` (Mac 0x18a7a6): a hint outlives the playerstate's by
        // `cg_hintFadeTime`, its last 100 ms fading.
        let hint = ps.raw.i32_at(ps!("cursorHint"));
        if hint != 0 {
            let string = ps.raw.i32_at(ps!("cursorHintString"));
            self.cursor_hint = (hint, string, now, input.hint_fade_ms);
        }
        let frac = health_frac(ps);
        if ps.raw.stats[0] != 0 && ps.raw.stats[2] != 0 && ps.pm_type != PM_DEAD && frac > 0.0 {
            self.pulse.step(frac, now);
        }
        self.damaged(ps, frame.older_ms().raw(), input.view.1, now);
        self.taken_ms = frame.snap.server_time.raw();
    }

    /// What the probe prints: -1 for a part not drawn, `None` without a weapon.
    pub fn counter(
        &self,
        frame: &Frame,
        weapons: &LevelWeapons,
        selected: u8,
    ) -> Option<(i32, i32)> {
        let ps = &frame.snap.ps;
        let input = HudInput {
            view: (glam::Vec3::ZERO, [0.0; 3]),
            stand: Stand::default(),
            shock_kick: [0.0; 2],
            sight: 0.0,
            weapons,
            selected,
            selected_at: 0,
            use_key: "",
            jump_key: None,
            mantle_hint: true,
            draw_gun: true,
            draw_crosshair: true,
            enabled: true,
            hidden: false,
            stance_keys: None,
            stance_button: false,
            hint_fade_ms: 100,
            grenade: Default::default(),
            voice: &VoiceShown::default(),
        };
        let weap = weapons.get(self.shown_weapon(ps, &input))?;
        let clip = if weap.def.flag("clipOnly") {
            -1
        } else {
            clip_in(ps, weap.params.clip_index)
        };
        Some((clip, reserve(ps, weap)))
    }

    /// The selection while our own playerstate holds it, else the playerstate's weapon.
    fn shown_weapon(&self, ps: &PlayerView, input: &HudInput) -> i32 {
        let sel = i32::from(input.selected);
        if ps.followed().is_none() && holds(ps, sel) {
            sel
        } else {
            ps.weapon
        }
    }

    fn owner_draw(
        &mut self,
        item: &UiItem,
        frame: &Frame,
        cx: &Ctx,
        input: &HudInput,
        out: &mut Vec<HudQuad>,
    ) {
        let ps = &frame.snap.ps;
        let [x, y, w, h] = item.rect;
        let al = item.align;
        let bg = item.background.as_deref().unwrap_or("white");
        let now = cx.now;
        // cod2-hud.md 1.2.
        let always = matches!(
            item.ownerdraw,
            od::CURSORHINT
                | od::MANTLE_HINT
                | od::WEAPON_NAME
                | od::LOW_HEALTH_OVERLAY
                | od::AM_TALKING
                | od::TALKER1..=od::TALKER4
        );
        if !input.enabled && !always {
            return;
        }
        match item.ownerdraw {
            od::AMMO_VALUE | od::AMMOCLIP_VALUE => self.ammo_value(item, ps, cx, input, out),
            od::AMMO_BACKDROP => {
                let Some(weap) = input.weapons.get(self.shown_weapon(ps, input)) else {
                    return;
                };
                if ps.weapon == 0 {
                    return;
                }
                let c = if low_ammo(ps, weap) {
                    [LOW_AMMO_RGB[0], LOW_AMMO_RGB[1], LOW_AMMO_RGB[2], 1.0]
                } else {
                    item.fore
                };
                cx.pic(item.rect, al, c, bg, out);
            }
            od::STANCE => {
                let Some(a) = fade(self.stance_shown_at, now, STANCE_SHOW_MS, FADE_MS) else {
                    return;
                };
                let m = if ps.pm_flags & PMF_PRONE != 0 {
                    "stance_prone"
                } else if ps.pm_flags & PMF_CROUCH != 0 {
                    "stance_crouch"
                } else {
                    "stance_stand"
                };
                cx.pic(item.rect, al, rgba(item.fore, a), m, out);
                // `stance_flash` in `cg_hudStanceFlash` over the icon for 1 s after a change, from
                // 0.8.
                let flash_left = self.stance_hint_at.wrapping_add(1000).wrapping_sub(now);
                if input.stance_keys.is_some() && flash_left > 0 {
                    let f = flash_left as f32 / 1000.0 * 0.8;
                    cx.pic(
                        item.rect,
                        al,
                        [1.0, 1.0, 1.0, f.min(a)],
                        "stance_flash",
                        out,
                    );
                }
                // `CGAME_PRONE_BLOCKED` at `cg_hudProneY`, pulsing `|sin|` one and a half times
                // over its 1.5 s.
                let left = self.prone_blocked_until.wrapping_sub(now);
                if left > 0 {
                    let s = cx
                        .loc
                        .get("CGAME_PRONE_BLOCKED")
                        .unwrap_or("CGAME_PRONE_BLOCKED");
                    let tw = cx.width(s, item.text_scale);
                    let a = (left as f32 / 1500.0 * 540.0).to_radians().sin().abs();
                    let c = rgba(item.fore, a);
                    cx.text(
                        s,
                        tw * -0.5,
                        PRONE_Y,
                        [7, 3],
                        item.text_scale,
                        c,
                        item.text_style,
                        out,
                    );
                }
                self.stance_hints(item, a, cx, input, out);
            }
            od::CURSORHINT => self.cursor_hint(item, frame, cx, input, out),
            od::MANTLE_HINT => {
                // `CG_DrawMantleHint` (Mac 0x18ae44): under
                // `cg_drawMantleHint`, while `mantleState.flags & 8`.
                if !input.mantle_hint || ps.raw.i32_at(ps!("mantleState.flags")) & 8 == 0 {
                    return;
                }
                let s = cx.loc.get("PLATFORM_MANTLE").unwrap_or("PLATFORM_MANTLE");
                let unbound = cx.loc.get("KEY_UNBOUND").unwrap_or("KEY_UNBOUND");
                let s = s.replace("&&1", input.jump_key.unwrap_or(unbound));
                let tw = cx.width(&s, item.text_scale);
                let th = cx.height(item.text_scale);
                let tx = (tw + w) * -0.5 + x;
                let c = [1.0; 4];
                cx.text(
                    &s,
                    tx,
                    th * 0.5 + y,
                    al,
                    item.text_scale,
                    c,
                    item.text_style,
                    out,
                );
                cx.pic([tx + tw, h * -0.5 + y, w, h], al, c, "hint_mantle", out);
            }
            od::WEAPON_NAME => {
                let at = self.spawned_at.max(input.selected_at);
                let Some(a) = fade(at, now, WEAPON_NAME_MS, FADE_MS) else {
                    return;
                };
                let Some(weap) = input.weapons.get(self.shown_weapon(ps, input)) else {
                    return;
                };
                let name = |k: &str| {
                    let key = weap.def.str(k);
                    cx.loc.get(key).unwrap_or(key).to_string()
                };
                let s = if weap.def.str("modeName").is_empty() {
                    name("displayName")
                } else {
                    format!("{} / {}", name("displayName"), name("modeName"))
                };
                let tx = x + w - cx.width(&s, item.text_scale) - 28.0;
                cx.text(
                    &s,
                    tx,
                    y,
                    al,
                    item.text_scale,
                    rgba(item.fore, a),
                    item.text_style,
                    out,
                );
            }
            od::WEAPON_MODE_ICON => {
                let Some(weap) = input.weapons.get(self.shown_weapon(ps, input)) else {
                    return;
                };
                let m = weap.def.str("modeIcon");
                if !m.is_empty() {
                    cx.pic(item.rect, al, item.fore, m, out);
                }
            }
            od::COMPASS_BACK => {
                let r = [
                    x,
                    y - h * (COMPASS_SIZE - 1.0),
                    w * COMPASS_SIZE,
                    h * COMPASS_SIZE,
                ];
                cx.pic(r, al, item.fore, bg, out);
            }
            od::COMPASS => {
                let north = vcod_common::text::cvar_float(frame.configstrings.get(CS_NORTH_YAW));
                let yaw = input.view.1[1];
                let r = [
                    x,
                    y - h * (COMPASS_SIZE - 1.0),
                    w * COMPASS_SIZE,
                    h * COMPASS_SIZE,
                ];
                let angle = self.compass.step(angle_normalize_360(yaw - north), now);
                cx.rotated(r, al, angle, item.fore, bg, out);
            }
            od::COMPASS_POINTERS => self.compass_pointers(item, frame, input.view, cx, out),
            od::COMPASS_FRIENDS => self.compass_friends(item, frame, input.view, cx, out),
            // `cg_drawHealth` is 0 by default: CoD2 MP shows no health bar.
            od::BAR_HEALTH | od::BAR_HEALTH_BACK => {}
            od::LOW_HEALTH_OVERLAY => {
                let frac = health_frac(ps);
                if ps.raw.stats[0] == 0 || ps.raw.stats[2] == 0 || ps.pm_type == PM_DEAD {
                    return;
                }
                if frac <= 0.0 {
                    return;
                }
                let a = self.pulse.alpha(now);
                cx.pic(item.rect, al, rgba(item.fore, a), bg, out);
            }
            od::OFFHAND_ICON_FRAG => {
                self.offhand(item, ps, input.weapons, cx, 1, Offhand::Icon, out)
            }
            od::OFFHAND_ICON_SMOKE => {
                self.offhand(item, ps, input.weapons, cx, 2, Offhand::Icon, out)
            }
            od::OFFHAND_AMMO_FRAG => {
                self.offhand(item, ps, input.weapons, cx, 1, Offhand::Count, out)
            }
            od::OFFHAND_AMMO_SMOKE => {
                self.offhand(item, ps, input.weapons, cx, 2, Offhand::Count, out)
            }
            od::OFFHAND_NAME_FRAG => {
                self.offhand(item, ps, input.weapons, cx, 1, Offhand::Name, out)
            }
            od::OFFHAND_NAME_SMOKE => {
                self.offhand(item, ps, input.weapons, cx, 2, Offhand::Name, out)
            }
            // `voice_on` while the talk key is held with voice on.
            od::AM_TALKING if input.voice.own => cx.pic(item.rect, al, item.fore, "voice_on", out),
            od::TALKER1..=od::TALKER4 => {
                let n = (item.ownerdraw - od::TALKER1) as usize;
                if let Some(&client) = input.voice.talkers.get(n) {
                    talker(item, frame, client, cx, out);
                }
            }
            _ => {}
        }
    }

    /// `CG_DrawPlayerAmmoValue` (Mac 0x18c440): a clip-only weapon (a grenade) shows its count
    /// centred.
    fn ammo_value(
        &self,
        item: &UiItem,
        ps: &PlayerView,
        cx: &Ctx,
        input: &HudInput,
        out: &mut Vec<HudQuad>,
    ) {
        if ps.weapon == 0 {
            return;
        }
        let Some(weap) = input.weapons.get(self.shown_weapon(ps, input)) else {
            return;
        };
        let [x, y, w, _] = item.rect;
        let (al, sc) = (item.align, item.text_scale);
        let clip = (!weap.def.flag("clipOnly"))
            .then(|| clip_in(ps, weap.params.clip_index))
            .filter(|&c| c >= 0)
            .map(|c| format!("{:2}", c.min(999)));
        let rsv = Some(reserve(ps, weap))
            .filter(|&r| r >= 0)
            .map(|r| format!("{:3}", r.min(999)));
        let lowclip = clip.is_some() && low_clip(ps, weap);
        let rsv_c = if rsv.is_some() && low_ammo(ps, weap) {
            rgba(
                [LOW_AMMO_RGB[0], LOW_AMMO_RGB[1], LOW_AMMO_RGB[2], 0.0],
                item.fore[3],
            )
        } else {
            item.fore
        };
        // The red pulse: 1 to 0 over each 800 ms.
        let pulse = rgba(
            [LOW_AMMO_RGB[0], LOW_AMMO_RGB[1], LOW_AMMO_RGB[2], 0.0],
            (800 - cx.now.rem_euclid(800)) as f32 / 800.0 * item.fore[3],
        );
        match (clip, rsv) {
            (Some(c), Some(r)) => {
                cx.text(&c, x, y, al, sc, item.fore, item.text_style, out);
                if lowclip {
                    cx.text(&c, x, y, al, sc, pulse, item.text_style, out);
                }
                cx.text(
                    &r,
                    x + w - cx.width(&r, sc),
                    y,
                    al,
                    sc,
                    rsv_c,
                    item.text_style,
                    out,
                );
                let bar = (w - cx.width("|", sc)) * 0.5 + x - 5.0;
                cx.text("|", bar, y, al, sc, rsv_c, item.text_style, out);
            }
            (Some(c), None) => {
                let tx = (w - cx.width(&c, sc)) * 0.5 + x;
                cx.text(&c, tx, y, al, sc, item.fore, item.text_style, out);
                if lowclip {
                    cx.text(&c, tx, y, al, sc, pulse, item.text_style, out);
                }
            }
            (None, Some(r)) => {
                let tx = (w - cx.width(&r, sc)) * 0.5 + x;
                cx.text(&r, tx, y, al, sc, rsv_c, item.text_style, out);
            }
            (None, None) => {}
        }
    }

    /// `CG_DrawOffHandIcon`, `-Ammo` and `-Name` (Mac 0x1b4f62, 0x1b5332, 0x1b4c6c); `class` is 1
    /// frag, 2 smoke.
    fn offhand(
        &self,
        item: &UiItem,
        ps: &PlayerView,
        weapons: &LevelWeapons,
        cx: &Ctx,
        class: i32,
        what: Offhand,
        out: &mut Vec<HudQuad>,
    ) {
        if ps.pm_type >= PM_DEAD {
            return;
        }
        let held = || {
            let held = weapons.iter().filter(|(i, _)| holds(ps, *i));
            held.filter(move |(_, w)| w.def.int("offhandClass") == class)
        };
        let available = held().find(|(_, w)| {
            ammo_in(ps, w.params.ammo_index) + clip_in(ps, w.params.clip_index) != 0
        });
        let Some(first) = available.or_else(|| held().next()) else {
            return;
        };
        let (x, y, al, sc) = (item.rect[0], item.rect[1], item.align, item.text_scale);
        match what {
            Offhand::Icon => {
                let equipped = ps.raw.i32_at(ps!("offHandIndex"));
                let w = weapons
                    .get(equipped)
                    .filter(|w| w.def.int("offhandClass") == class)
                    .unwrap_or(first.1);
                let m = w.def.str("hudIcon");
                if !m.is_empty() {
                    cx.pic(item.rect, al, item.fore, m, out);
                }
            }
            Offhand::Count => {
                let n: i32 = held().map(|(_, w)| clip_in(ps, w.params.clip_index)).sum();
                let c = if n == 0 {
                    rgba(
                        [LOW_AMMO_RGB[0], LOW_AMMO_RGB[1], LOW_AMMO_RGB[2], 0.0],
                        item.fore[3],
                    )
                } else {
                    item.fore
                };
                cx.text(&n.to_string(), x, y, al, sc, c, item.text_style, out);
            }
            Offhand::Name => {
                let key = ["", "WEAPON_FRAGGRENADE", "WEAPON_SMOKEGRENADE"][class as usize];
                let s = cx.loc.get(key).unwrap_or(key);
                cx.text(s, x, y, al, sc, item.fore, item.text_style, out);
            }
        }
    }

    /// `CG_DrawPlayerStance`'s hint prints (Mac 0x18bbbc) beside the icon, 3 s after a change, a
    /// line for each other stance with a bound command. They never draw above the icon's `fade`.
    fn stance_hints(
        &self,
        item: &UiItem,
        fade: f32,
        cx: &Ctx,
        input: &HudInput,
        out: &mut Vec<HudQuad>,
    ) {
        let Some(keys) = input.stance_keys else {
            return;
        };
        let (at, now) = (self.stance_hint_at, cx.now);
        let since = now.wrapping_sub(at);
        if since >= 3000 {
            return;
        }
        let row = if self.hint_stance & PMF_PRONE != 0 {
            2
        } else if self.hint_stance & PMF_CROUCH != 0 {
            1
        } else {
            0
        };
        let lines: Vec<String> = (0..3)
            .filter_map(|i| {
                let key = STANCE_HINT_COMMANDS[row][i].iter().find_map(|c| keys(c))?;
                let s = cx
                    .loc
                    .get(STANCE_HINT_KEYS[i])
                    .unwrap_or(STANCE_HINT_KEYS[i]);
                Some(s.replace("&&1", &key))
            })
            .collect();
        let a = if since < 2000 {
            1.0
        } else {
            (3000 - since) as f32 / 1000.0
        };
        let c = rgba(item.fore, a.min(fade));
        let [x, y, w, h] = item.rect;
        let th = cx.height(item.text_scale);
        let mut ty = h * 0.5 + y - 1.5;
        match lines.len() {
            1 => ty += 0.5 * th,
            3 => ty -= 0.5 * th + 1.5,
            _ => {}
        }
        for line in &lines {
            cx.text(
                line,
                x + w,
                ty,
                item.align,
                item.text_scale,
                c,
                item.text_style,
                out,
            );
            ty += th + 1.5;
        }
    }

    /// `CG_DrawCursorhint` (Mac 0x18a7a6) at `cg_cursorHints` 4: a use trigger's string (`&&1` its
    /// key), the health and pickup hints, or a weapon on the ground's icon.
    fn cursor_hint(
        &self,
        item: &UiItem,
        frame: &Frame,
        cx: &Ctx,
        input: &HudInput,
        out: &mut Vec<HudQuad>,
    ) {
        let ps = &frame.snap.ps;
        let (hint, string, start, total) = self.cursor_hint;
        let Some(alpha) = fade(start, cx.now, total, 100) else {
            return;
        };
        let [x, y, w, h] = item.rect;
        let (al, sc) = (item.align, item.text_scale);
        let c = rgba(item.fore, item.fore[3] * alpha);
        let use_string = || {
            let s = frame
                .configstrings
                .get(0x4fe + usize::try_from(string).ok()?);
            (!s.is_empty()).then(|| cx.loc.message(s).replace("&&1", input.use_key))
        };
        let (icon, wide, text) = match hint {
            2 => ("gfx/icons/hint_usable".to_string(), false, use_string()),
            3 if string < 0 => {
                let s = cx
                    .loc
                    .get("PLATFORM_PICKUPHEALTH")
                    .unwrap_or("PLATFORM_PICKUPHEALTH");
                (
                    "hint_health".to_string(),
                    false,
                    Some(s.replace("&&1", input.use_key)),
                )
            }
            3 => ("hint_health".to_string(), false, use_string()),
            4 => ("hint_friendly".to_string(), false, use_string()),
            5..=132 => {
                let Some(weap) = input.weapons.get(hint - 4) else {
                    return;
                };
                let text = if weap.def.weap_class() == 7 {
                    use_string()
                } else {
                    let key = if holds(ps, hint - 4) {
                        None
                    } else if (1..=2).any(|s| slot_weapon(ps, s) == 0) {
                        Some("PLATFORM_PICKUPNEWWEAPON")
                    } else {
                        Some("PLATFORM_SWAPWEAPONS")
                    };
                    key.map(|k| cx.loc.get(k).unwrap_or(k).replace("&&1", input.use_key))
                };
                (
                    weap.def.str("hudIcon").to_string(),
                    weap.def.flag("wideListIcon"),
                    text,
                )
            }
            _ => return,
        };
        if icon.is_empty() {
            return;
        }
        let iw = if wide { 2.0 * w } else { w };
        match text.filter(|t| !t.is_empty()) {
            Some(t) => {
                let tw = cx.width(&t, sc);
                let tx = (iw + tw) * -0.5 + x;
                cx.text(
                    &t,
                    tx,
                    cx.height(sc) * 0.5 + y,
                    al,
                    sc,
                    c,
                    item.text_style,
                    out,
                );
                cx.pic([tx + tw, -0.5 * h + y, iw, h], al, c, &icon, out);
            }
            None => {
                let shift = if wide { -0.5 * w } else { 0.0 };
                cx.pic([(w + shift) * -0.5 + x, y, iw, h], al, c, &icon, out);
            }
        }
    }

    /// Every image of the menu's items and of configstring 7's weapons.
    pub fn level_images(&mut self, weapons: &LevelWeapons, fs: &dyn AssetSource) -> Vec<String> {
        let items = self.items.of(fs).get_or_insert_with(|| load_items(fs));
        let mut out: Vec<String> = items
            .iter()
            .filter_map(|i| i.ui.background.clone())
            .collect();
        for (_, w) in weapons.iter() {
            let images = WEAPON_IMAGES.into_iter().map(|k| w.def.str(k));
            out.extend(images.filter(|m| !m.is_empty()).map(str::to_string));
        }
        out
    }

    /// `CG_OwnerDraw` 0x56: out to the compass's rim at `cg_hudCompassMaxRange`.
    fn compass_pointers(
        &self,
        item: &UiItem,
        frame: &Frame,
        (eye, [_, yaw, _]): (glam::Vec3, [f32; 3]),
        cx: &Ctx,
        out: &mut Vec<HudQuad>,
    ) {
        let ps = &frame.snap.ps;
        let [x, y, w, h] = item.rect;
        let centre = (
            x + 0.5 * COMPASS_SIZE * w,
            y + 0.5 * COMPASS_SIZE * h - h * (COMPASS_SIZE - 1.0),
        );
        for o in &ps.raw.objectives {
            if o.state != OBJST_CURRENT {
                continue;
            }
            let ent = o.f[4] as i32;
            let pos = if ent == ENTITYNUM_NONE {
                [f32::from_bits(o.f[0]), f32::from_bits(o.f[1])]
            } else {
                match frame.snap.entity(ent as u32) {
                    Some(e) => {
                        let p = frame.entity_origin(e);
                        [p.x, p.y]
                    }
                    None => continue,
                }
            };
            let (dx, dy) = (pos[0] - eye[0], pos[1] - eye[1]);
            let dist = (dx * dx + dy * dy).sqrt();
            let alpha = if dist <= COMPASS_MAX_RANGE {
                1.0
            } else if dist < OBJECTIVE_MAX_RANGE {
                let f = (dist - COMPASS_MAX_RANGE) / (OBJECTIVE_MAX_RANGE - COMPASS_MAX_RANGE);
                1.0 - (1.0 - OBJECTIVE_MIN_ALPHA) * f
            } else {
                OBJECTIVE_MIN_ALPHA
            };
            let r = COMPASS_SIZE * COMPASS_RADIUS * radius_frac(dist);
            let a = angle_normalize_360(vectoyaw(dx, dy) - yaw).to_radians();
            let size = 16.0 * COMPASS_SIZE;
            let icon = o.f[3] as i32;
            let m = (1..=127)
                .contains(&icon)
                .then(|| frame.configstrings.material(icon))
                .flatten()
                .filter(|m| !m.is_empty() && m.len() < 64)
                .unwrap_or("objective");
            let rect = [
                centre.0 - 0.5 * size - a.sin() * r,
                centre.1 - 0.5 * size - a.cos() * r,
                size,
                size,
            ];
            cx.pic(
                rect,
                item.align,
                rgba(item.fore, alpha.min(item.fore[3])),
                m,
                out,
            );
        }
    }

    /// Teammates and fire pings on the compass (`CG_DrawCompassFriendlies`, Mac 0x18f13e). No
    /// teammates in a free-for-all, nothing for a spectator.
    fn compass_friends(
        &mut self,
        item: &UiItem,
        frame: &Frame,
        (eye, [_, yaw, _]): (glam::Vec3, [f32; 3]),
        cx: &Ctx,
        out: &mut Vec<HudQuad>,
    ) {
        let ps = &frame.snap.ps;
        let Some(team) = frame.snap.client(ps.client_num).map(|c| c.team()) else {
            return;
        };
        if team == TEAM_SPECTATOR {
            return;
        }
        let [x, y, w, h] = item.rect;
        let centre = (x + 0.5 * COMPASS_SIZE * w, y + h - 0.5 * COMPASS_SIZE * h);
        let now = cx.now;
        let size = 10.0 * COMPASS_SIZE;
        let place = |dx: f32, dy: f32, dist: f32| {
            let r = COMPASS_SIZE * COMPASS_RADIUS * radius_frac(dist);
            let a = angle_normalize_360(vectoyaw(dx, dy) - yaw).to_radians();
            [
                centre.0 - 0.5 * size - a.sin() * r,
                centre.1 - 0.5 * size - a.cos() * r,
                size,
                size,
            ]
        };
        let ping_alpha = |p: &Ping| {
            let past = now.wrapping_sub(p.until);
            if p.until == 0 || past as f32 > PING_FADE_MS {
                None
            } else if past > 0 {
                Some(past as f32 / -PING_FADE_MS + 1.0)
            } else {
                Some(1.0)
            }
        };
        let friends = match team {
            0 => Vec::new(),
            _ => self.friends.live(now, ps.client_num),
        };
        for s in friends {
            let rect = match s.at {
                Mark::At([x, y]) => {
                    let (dx, dy) = (x - eye[0], y - eye[1]);
                    place(dx, dy, (dx * dx + dy * dy).sqrt())
                }
                Mark::Toward([x, y]) => place(x, y, COMPASS_MAX_RANGE),
            };
            let turn = angle_normalize_360(yaw - s.yaw);
            // In place of his icon and ping, unturned.
            if s.pinged {
                cx.pic(rect, item.align, item.fore, "objective_friendly_chat", out);
                continue;
            }
            let ping = self.pings.get(s.client as usize).and_then(ping_alpha);
            if ping != Some(1.0) {
                cx.rotated(rect, item.align, turn, item.fore, "objective_friendly", out);
            }
            if let Some(a) = ping {
                let c = rgba(item.fore, a.min(item.fore[3]));
                cx.rotated(rect, item.align, turn, c, "compassping_friendlyfiring", out);
            }
        }
        for p in self.pings.iter().filter(|p| p.enemy) {
            let Some(a) = ping_alpha(p) else {
                continue;
            };
            let (dx, dy) = (p.pos[0] - eye[0], p.pos[1] - eye[1]);
            let dist = (dx * dx + dy * dy).sqrt().min(COMPASS_MAX_RANGE);
            let rect = place(dx, dy, dist);
            let c = rgba(item.fore, a.min(item.fore[3]));
            cx.pic(rect, item.align, c, "compassping_enemyfiring", out);
        }
    }

    /// `CG_DrawCrosshair` (Mac 0x1d0784, cod2-hud.md 10): the crosshair at the weapon's spread,
    /// fading under a scope. With `cg_drawGun` off it stays up through the sight.
    fn crosshair(&self, frame: &Frame, cx: &Ctx, input: &HudInput, out: &mut Vec<HudQuad>) {
        let ps = &frame.snap.ps;
        if ps.eflags & EF_TURRET != 0 {
            if !input.hidden {
                self.turret_crosshair(frame, input.weapons, cx, out);
            }
            return;
        }
        let Some(weap) = input.weapons.get(input.weapons.in_view(ps)) else {
            return;
        };
        self.scope_overlay(weap, ps, input, cx, out);
        let state = ps.raw.i32_at(ps!("weaponstate"));
        if input.hidden || !input.draw_crosshair || matches!(state, 1 | 2 | 5 | 10 | 11) {
            return;
        }
        let pos = input.sight;
        // `CG_DrawWeapReticle` hands back `1 - ` its overlay's alpha, which
        // `cg_crosshairAlpha` (1) scales.
        let overlay = weap.sight.0.overlay_alpha(pos, self.latch.zooming_in);
        let green = ps.pm_flags & PMF_FRIENDLY_CROSSHAIR != 0;
        let rb = if green { 0.25 } else { 1.0 };
        let fov_y = crate::camera::fov_y(crate::camera::DEFAULT_FOV_DEG, 4.0 / 3.0);
        let (mut scale, mut y_off) = (1.0, 0.0);
        if pos != 0.0 {
            // `adsCrosshairInFrac` while the sight comes up, the out one
            // while it goes down.
            let key = if ps.pm_flags & PMF_SIGHT != 0 {
                "adsCrosshairInFrac"
            } else {
                "adsCrosshairOutFrac"
            };
            let in_frac = weap.def.float(key);
            let f = pos - (1.0 - in_frac);
            if f > 0.0 && in_frac > 0.0 && f / in_frac > 0.0 {
                let f = f / in_frac;
                scale = 1.0 - 0.5 * f;
                y_off = 480.0 / fov_y * f * weap.def.float("adsAimPitch");
            }
        }
        let Some(parts) = CrosshairParts::of(pos, overlay, input.draw_gun, scale) else {
            return;
        };
        let base = parts.alpha;
        let center = weap.def.str("reticleCenter");
        let size = weap.def.int("reticleCenterSize") as f32;
        let c = [rb, 1.0, rb, base];
        if let Some(k) = parts.extra
            && !center.is_empty()
        {
            let s = size * k;
            cx.pic([-0.5 * s, -0.5 * s, s, s], [2, 2], c, center, out);
        }
        if !parts.crosshair {
            return;
        }
        if !center.is_empty() {
            let s = size * scale;
            cx.pic([-0.5 * s, y_off - 0.5 * s, s, s], [2, 2], c, center, out);
        }
        let side = weap.def.str("reticleSide");
        if side.is_empty() {
            return;
        }
        let spread_scale = ps.raw.f32_at(ps!("aimSpreadScale")) / 255.0;
        let alpha = (base * (1.0 - spread_scale)).max(0.0);
        let s = weap.def.int("reticleSideSize") as f32 * scale;
        let (min, max) = spread_for_weapon(ps.view_height, &weap.params);
        let spread = (min + (max - min) * spread_scale) * scale;
        let mut d = spread.to_radians().tan() * 240.0 / (0.5 * fov_y).to_radians().tan();
        d = d.max(weap.def.int("reticleMinOfs") as f32);
        d -= s * weap.def.float("hipReticleSidePos");
        let e = s * 0.125;
        let c = [rb, 1.0, rb, alpha];
        let y = y_off;
        for (r, angle) in [
            ([-0.5 * s, y - s - d - e, s, s], 0.0),
            ([d, y - 0.5 * s, s, s], 90.0),
            ([-0.5 * s - e, y + d, s, s], 180.0),
            ([-s - d - e, y - 0.5 * s - e, s, s], 270.0),
        ] {
            cx.rotated(r, [2, 2], angle, c, side, out);
        }
    }

    /// `CG_DrawTurretCrossHair` (Mac 0x1cf59c, cod2-turrets.md 12): the gun's weapon's
    /// `reticleCenter`, green on a friendly. `cg_drawTurretCrosshair` is 1.
    fn turret_crosshair(
        &self,
        frame: &Frame,
        weapons: &LevelWeapons,
        cx: &Ctx,
        out: &mut Vec<HudQuad>,
    ) {
        let ps = &frame.snap.ps;
        let gun = ps.raw.i32_at(ps!("viewlocked_entNum"));
        if gun == ENTITYNUM_NONE {
            return;
        }
        let Some(weap) = frame
            .snap
            .entity(gun as u32)
            .and_then(|e| weapons.get(e.weapon))
        else {
            return;
        };
        let center = weap.def.str("reticleCenter");
        if center.is_empty() {
            return;
        }
        let rb = if ps.pm_flags & PMF_FRIENDLY_CROSSHAIR != 0 {
            0.25
        } else {
            1.0
        };
        let s = weap.def.int("reticleCenterSize") as f32;
        cx.pic(
            [-0.5 * s, -0.5 * s, s, s],
            [2, 2],
            [rb, 1.0, rb, 1.0],
            center,
            out,
        );
    }

    /// Whether a scope's overlay shows (`CoD2MP_s.exe` 0x4c8780), which hides the damage and the
    /// grenade icons: `cg_hudDamageIconInScope` and `cg_hudGrenadeIconInScope` are 0.
    fn under_overlay(&self, ps: &PlayerView, input: &HudInput) -> bool {
        let weap = input.weapons.get(input.weapons.in_view(ps));
        let zooming_in = self.latch.zooming_in;
        weap.is_some_and(|w| w.sight.0.overlay_alpha(input.sight, zooming_in).is_some())
    }

    /// `CG_Draw2D`'s `hit_direction` quads: whole for half their time, then fading.
    fn damage_icons(&self, input: &HudInput, cx: &Ctx, out: &mut Vec<HudQuad>) {
        let (cx0, cy0) = (
            cx.sp.axis(0, 320.0, 0.0, 0).0,
            cx.sp.axis(1, 240.0, 0.0, 0).0,
        );
        let yaw = input.view.1[1];
        let hw = 0.5 * DAMAGE_ICON_W;
        let near = DAMAGE_ICON_OFFSET;
        let far = DAMAGE_ICON_OFFSET + DAMAGE_ICON_H;
        let quad = [[hw, far], [-hw, far], [-hw, near], [hw, near]];
        for d in &self.damage {
            let t = cx.now.wrapping_sub(d.start);
            if t < 1 || t >= d.ms {
                continue;
            }
            let a = (t as f32 * -2.0 / d.ms as f32 + 2.0).min(1.0);
            let (s, c) = (yaw - d.yaw).to_radians().sin_cos();
            out.push(HudQuad {
                verts: quad.map(|[px, py]| [c * px + cx0 - s * py, s * px + cy0 + c * py]),
                uvs: HudQuad::UNIT_UVS,
                rgba: [1.0, 1.0, 1.0, a],
                texture: "hit_direction".into(),
            });
        }
    }
}

/// The icon and the pointer of each frag at rest near our own body (`CoD2MP_s.exe` 0x4ca030, its
/// test 0x4c9f30, cod2-hud.md 20), whoever threw it.
fn grenades(frame: &Frame, input: &HudInput, cx: &Ctx, out: &mut Vec<HudQuad>) {
    /// `projExplosionType` `grenade`; a smoke grenade's is `none`.
    const FRAG: i32 = 0;
    if frame.snap.ps.pm_flags & PMF_FOLLOW != 0 {
        return;
    }
    let stand = input.stand;
    // The height's scale on both axes (0x4c9ca0).
    let marker = &input.grenade;
    let ring = [cx.sp.virtual_to_real[1] * marker.offset; 2];
    let rgba = [1.0, 1.0, 1.0, pulse_alpha(cx.now)];
    for e in &frame.snap.entities {
        let frag = e.etype == ET_MISSILE
            && e.pos.delta.length_squared() <= 1.0
            && (input.weapons.get(e.weapon)).is_some_and(|w| w.params.proj_explosion_type == FRAG);
        let toward = e.pos.base - stand.feet;
        if frag && in_range(toward, marker.reach(0), stand.view_height, f32::MAX) {
            let images = [POINTER, ICON].map(|m| Some(m.to_string()));
            draw_indicator(&cx.sp, marker, ring, toward, stand.yaw, rgba, images, out);
        }
    }
}

/// `CG_CalcPlayerHealth` (Mac 0x18a5e4): `stats[0] / stats[2]` in 0..1, 0
/// for a dead body or an unset stat.
fn health_frac(ps: &PlayerView) -> f32 {
    let (hp, max) = (ps.raw.stats[0], ps.raw.stats[2]);
    if hp == 0 || max == 0 || ps.pm_type == PM_DEAD {
        return 0.0;
    }
    fguard::clamp(hp as f32 / max as f32, 0.0, 1.0)
}

/// 0 at `cg_hudCompassMinRange`, 1 at the max range and past it.
fn radius_frac(dist: f32) -> f32 {
    let d = fguard::clamp(dist, COMPASS_MIN_RANGE, COMPASS_MAX_RANGE);
    COMPASS_MIN_RADIUS
        + (1.0 - COMPASS_MIN_RADIUS) * (d - COMPASS_MIN_RANGE)
            / (COMPASS_MAX_RANGE - COMPASS_MIN_RANGE)
}

/// The drawn player's live teammates in the snapshot, and the one out of it that
/// `iCompassFriendInfo` names. None for a player on no side.
fn sightings(frame: &Frame, eye: glam::Vec3) -> Vec<Sighting> {
    let ps = &frame.snap.ps;
    let own_team = frame.snap.client(ps.client_num).map(|c| c.team());
    let Some(team) = own_team.filter(|&t| t != 0 && t != TEAM_SPECTATOR) else {
        return Vec::new();
    };
    let mate = |e: &&EntityView| {
        e.etype == 1
            && e.eflags & EF_DEAD == 0
            && e.number < 64
            && frame.snap.client(e.number as i32).map(|c| c.team()) == Some(team)
    };
    let mates = frame.snap.entities.iter().filter(mate).map(|e| {
        let (at, angles) = frame.entity_place(e);
        Sighting {
            client: e.number,
            at: Mark::At([at.x, at.y]),
            yaw: angles.y,
            pinged: e.eflags & EF_PING != 0,
        }
    });
    let info = ps.raw.i32_at(ps!("iCompassFriendInfo"));
    let pinged = ps.eflags & EF_FRIEND_PING != 0;
    mates
        .chain(decode_friend_info(info, eye.to_array(), pinged))
        .collect()
}

/// `weaponslots` byte `slot` (1 primary, 2 primaryb).
fn slot_weapon(ps: &PlayerView, slot: usize) -> u8 {
    let word = ps
        .raw
        .i32_at(crate::play::cod2_input::PS_WEAPONSLOTS[slot / 4]) as u32;
    (word >> (8 * (slot % 4))) as u8
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::play::cod2_weapons::tests::level;
    use vcod_cod2::net::ConfigStrings;
    use vcod_cod2::net::delta::field_index;
    use vcod_cod2::net::fields::CLIENT_STATE_FIELDS;
    use vcod_common::net::Msec;

    #[test]
    fn a_slot_past_the_wire_arrays_reads_zero() {
        let files: Vec<(String, String)> = (1..=70)
            .map(|n| {
                (
                    format!("w{n}"),
                    format!("\\clipSize\\30\\maxAmmo\\90\\ammoName\\{n}\\clipName\\{n}"),
                )
            })
            .collect();
        let files: Vec<_> = files.iter().map(|(n, k)| (&**n, &**k)).collect();
        let weapons = level(&files);
        let w = weapons.get(70).unwrap();
        assert_eq!((w.params.ammo_index, w.params.clip_index), (70, 70));
        let ps = PlayerView::new(&vcod_cod2::net::delta::PlayerState2::default(), 0);
        assert_eq!(reserve(&ps, w), 0);
        assert!(low_clip(&ps, w));
    }

    #[test]
    fn fade_holds_then_falls() {
        assert_eq!(fade(0, 100, 1700, 700), None, "unset");
        assert_eq!(fade(1000, 1500, 1700, 700), Some(1.0));
        assert_eq!(fade(1000, 2350, 1700, 700), Some(0.5));
        assert_eq!(fade(1000, 2700, 1700, 700), None);
        let start = i32::MAX - 999;
        let now = start.wrapping_add(1350);
        assert_eq!(fade(start, now, 1700, 700), Some(0.5), "across the wrap");
    }

    #[test]
    fn the_low_health_overlay_pulses_four_times_then_clears() {
        let mut p = Pulse::default();
        let mut peak = 0.0f32;
        let mut t = 1000;
        // Hurt to a fifth, then held there.
        while t < 1000 + 5000 {
            p.step(0.2, t);
            peak = peak.max(p.alpha(t));
            t += 10;
        }
        assert_eq!(peak, 1.0, "the first pulse is whole");
        assert!(p.index > 3 || !p.active, "four pulses, then the end phase");
        let mut t2 = t;
        while t2 < t + 2000 {
            p.step(0.2, t2);
            t2 += 10;
        }
        assert_eq!(p.alpha(t2), 0.0, "cleared after the pulses");
        let run = |from: i32| {
            let mut p = Pulse::default();
            p.reset();
            let times = (0..7000).step_by(10).map(|k| from.wrapping_add(k));
            let alphas = times.map(|t| {
                p.step(0.2, t);
                p.alpha(t)
            });
            alphas.collect::<Vec<_>>()
        };
        assert_eq!(run(i32::MAX - 2000), run(1000), "across the wrap");
    }

    #[test]
    fn a_respawn_clears_the_overlay_and_the_damage_icons() {
        let mut hud = PlayerHud::default();
        for t in (1000..1400).step_by(10) {
            hud.pulse.step(0.2, t);
        }
        assert!(hud.pulse.alpha(1400) > 0.0, "pulsing while hurt");
        hud.damage[0] = DamageIcon {
            start: 1300,
            ms: DAMAGE_ICON_MS,
            yaw: 90.0,
        };
        hud.prone_blocked_until = 2800;
        hud.spawn = Some(ViewOwner::life(0, 2));
        // The next spawn's playerstate: `stats[5]` counted up, health full.
        hud.reset_for_spawn(ViewOwner::life(0, 3), 1500);
        assert_eq!(hud.pulse.alpha(1500), 0.0);
        assert!(hud.damage.iter().all(|d| d.start == 0));
        assert!(hud.prone_blocked_until < 1500, "the prone notice ends");
        hud.pulse.step(1.0, 1510);
        assert_eq!(hud.pulse.alpha(1600), 0.0, "full health stays clear");
        let edge = i32::MAX - 100;
        hud.damage[0] = DamageIcon {
            start: edge,
            ms: DAMAGE_ICON_MS,
            yaw: 90.0,
        };
        let (voice, none) = (VoiceShown::default(), LevelWeapons::default());
        let icons = draw(edge.wrapping_add(500), |cx, out| {
            hud.damage_icons(&input(&none, None, &voice), cx, out)
        });
        assert_eq!(icons.len(), 1, "an icon across the wrap");
    }

    /// With `cg_drawGun 0` it stays up, a second centre growing past the crosshair fraction, alone
    /// at the top.
    #[test]
    fn the_crosshair_hides_at_the_sight_unless_the_gun_does() {
        let parts = |alpha, crosshair, extra| {
            Some(CrosshairParts {
                alpha,
                crosshair,
                extra,
            })
        };
        assert_eq!(
            CrosshairParts::of(0.0, None, true, 1.0),
            parts(1.0, true, None)
        );
        assert_eq!(
            CrosshairParts::of(0.6, None, true, 0.75),
            parts(1.0, true, None)
        );
        assert_eq!(CrosshairParts::of(1.0, None, true, 0.5), None);
        assert_eq!(
            CrosshairParts::of(0.6, Some(0.25), true, 1.0),
            parts(0.75, true, None)
        );
        assert_eq!(CrosshairParts::of(0.9, Some(1.0), false, 0.5), None);
        assert_eq!(
            CrosshairParts::of(0.0, None, false, 1.0),
            parts(1.0, true, None)
        );
        assert_eq!(
            CrosshairParts::of(0.6, None, false, 0.75),
            parts(1.0, true, Some(0.75))
        );
        assert_eq!(
            CrosshairParts::of(1.0, None, false, 0.5),
            parts(1.0, false, Some(1.0))
        );
    }

    use vcod_cod2::net::SnapshotView;
    use vcod_cod2::net::delta::{ClientState2, EntityState2, PlayerState2};
    use vcod_cod2::net::fields::{ENTITY_STATE_FIELDS, PLAYER_STATE_FIELDS};
    use vcod_cod2::net::parse::{Gamestate2, Snapshot2};

    fn set_ps(ps: &mut PlayerState2, name: &str, v: u32) {
        ps.f[field_index(&PLAYER_STATE_FIELDS, name)] = v;
    }

    fn configstrings(entries: &[(u16, &str)]) -> ConfigStrings {
        let mut gs = Gamestate2 {
            server_command_sequence: 0,
            configstrings: Default::default(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        for &(i, v) in entries {
            gs.configstrings.insert(i, v.into());
        }
        ConfigStrings::from_gamestate(&gs)
    }

    /// Players `0..teams.len()` on those teams and a live player entity for each but the viewer,
    /// client 0.
    fn snap(ps: &PlayerState2, t: i32, teams: &[u32]) -> SnapshotView {
        let team = field_index(&CLIENT_STATE_FIELDS, "team");
        let clients = (0..teams.len() as u32)
            .map(|n| {
                let mut c = ClientState2::null(n);
                c.f[team] = teams[n as usize];
                c
            })
            .collect();
        let entities = (1..teams.len() as u32)
            .map(|n| {
                let mut e = EntityState2::null(n);
                e.f[field_index(&ENTITY_STATE_FIELDS, "eType")] = 1;
                e
            })
            .collect();
        SnapshotView::new(
            &Snapshot2 {
                message_num: 1,
                server_time: Msec::from_raw(t),
                delta_num: -1,
                snap_flags: 0,
                valid: true,
                ps_lc: 0,
                ps: ps.clone(),
                entities,
                clients,
            },
            0,
        )
    }

    fn frame<'a>(snap: &'a SnapshotView, cs: &'a ConfigStrings) -> Frame<'a> {
        Frame {
            snap,
            prev: None,
            time_ms: snap.server_time.raw(),
            frac: 1.0,
            configstrings: cs,
        }
    }

    fn input<'a>(
        weapons: &'a LevelWeapons,
        stance_keys: Option<&'a KeyLookup>,
        voice: &'a VoiceShown,
    ) -> HudInput<'a> {
        HudInput {
            view: (glam::Vec3::ZERO, [0.0; 3]),
            stand: Stand::default(),
            shock_kick: [0.0; 2],
            sight: 0.0,
            weapons,
            selected: 0,
            selected_at: 0,
            use_key: "F",
            jump_key: None,
            mantle_hint: true,
            draw_gun: true,
            draw_crosshair: true,
            enabled: true,
            hidden: false,
            stance_keys,
            stance_button: false,
            hint_fade_ms: 300,
            grenade: Default::default(),
            voice,
        }
    }

    fn item(ownerdraw: i32) -> UiItem {
        UiItem {
            ownerdraw,
            rect: [0.0, 0.0, 64.0, 32.0],
            text_scale: 0.5,
            ..UiItem::default()
        }
    }

    /// Over the test fonts on a 640 by 480 context, shadows left out.
    fn draw(now: i32, f: impl FnOnce(&Ctx, &mut Vec<HudQuad>)) -> Vec<HudQuad> {
        let fonts = crate::hud::hudelem::tests::test_fonts();
        let loc = Localized::default();
        let cx = Ctx::new(&fonts, Slot::Default, (640.0, 480.0), &loc, now);
        let mut out = Vec::new();
        f(&cx, &mut out);
        // the text's drop shadows
        out.retain(|q| q.rgba != [0.0, 0.0, 0.0, 0.8]);
        out
    }

    /// Rifles from weapon 1 up, all on clip slot 1 and ammo slot 1.
    fn rifles(extra: &[&str]) -> LevelWeapons {
        let slots = "\\clipSize\\30\\maxAmmo\\90\\ammoName\\a\\clipName\\a";
        let keys: Vec<String> = extra.iter().map(|e| format!("{slots}{e}")).collect();
        let keys = keys.iter().map(String::as_str);
        let files: Vec<_> = ["w1", "w2"].into_iter().zip(keys).collect();
        level(&files)
    }

    fn holding(clip: i32, ammo: i32) -> PlayerState2 {
        let mut ps = PlayerState2::default();
        set_ps(&mut ps, "weapon", 1);
        set_ps(&mut ps, "weapons[0]", 0b10);
        ps.ammoclip[1] = clip;
        ps.ammo[1] = ammo;
        ps
    }

    /// `CG_UpdateCompassOrientation`: one long frame lands where many short ones do.
    #[test]
    fn the_compass_spring_steps_5ms_at_a_time_and_snaps_past_500ms() {
        let start = CompassSpring {
            last: 1000,
            angle: 0.0,
            speed: 0.0,
        };
        let mut long = start;
        long.step(90.0, 1050);
        let mut short = start;
        for t in (1005..=1050).step_by(5) {
            short.step(90.0, t);
        }
        assert!(
            (long.angle - short.angle).abs() < 1e-3,
            "{long:?} {short:?}"
        );
        assert!(
            (long.speed - short.speed).abs() < 1e-2,
            "{long:?} {short:?}"
        );
        assert!(long.angle > 0.0 && long.angle < 90.0, "{long:?}");
        let mut s = long;
        // it overshoots and rings for about 3.5 s
        for t in (1066..6000).step_by(16) {
            s.step(90.0, t);
        }
        assert_eq!((s.angle, s.speed), (90.0, 0.0), "settled");
        let mut s = start;
        s.step(90.0, 1500);
        assert_ne!(s.angle, 90.0, "500 ms still springs");
        let mut s = start;
        s.step(90.0, 1501);
        assert_eq!((s.angle, s.speed), (90.0, 0.0), "past 500 ms snaps");
        let mut s = long;
        s.step(45.0, 1040);
        assert_eq!(
            (s.angle, s.speed, s.last),
            (45.0, 0.0, 1040),
            "a clock back snaps"
        );
    }

    /// A clip-only weapon's reserve is its clip, and its clip is never low.
    #[test]
    fn low_ammo_is_a_fifth_of_max_and_low_clip_a_third_of_the_clip() {
        let weapons = rifles(&["", "\\clipOnly\\1"]);
        let w = weapons.get(1).unwrap();
        let view = |clip, ammo| PlayerView::new(&holding(clip, ammo), 0);
        assert!(low_ammo(&view(30, 18), w));
        assert!(!low_ammo(&view(30, 19), w));
        assert!(low_clip(&view(9, 90), w));
        assert!(!low_clip(&view(10, 90), w));
        let pistol = weapons.get(2).unwrap();
        assert_eq!(reserve(&view(4, 90), pistol), 4);
        assert!(!low_clip(&view(1, 0), pistol));
    }

    /// `CG_DrawPlayerAmmoValue`: a low clip draws a second copy in red at the 800 ms pulse's alpha.
    #[test]
    fn the_ammo_counter_reddens_what_runs_low() {
        let hud = PlayerHud::default();
        let red = |q: &HudQuad| q.rgba[..3] == LOW_AMMO_RGB;
        let shown = |weapons: &LevelWeapons, clip, ammo, now| {
            let ps = PlayerView::new(&holding(clip, ammo), 0);
            let voice = VoiceShown::default();
            draw(now, |cx, out| {
                let input = input(weapons, None, &voice);
                hud.ammo_value(&item(od::AMMO_VALUE), &ps, cx, &input, out)
            })
        };
        // "25", "|", " 90"
        let rifle = rifles(&[""]);
        let full = shown(&rifle, 25, 90, 200);
        assert_eq!(full.len(), 6, "{}", full.len());
        assert!(!full.iter().any(red));
        let low_clip = shown(&rifle, 5, 90, 200);
        let reds: Vec<_> = low_clip.iter().filter(|q| red(q)).collect();
        assert_eq!(reds.len(), 2, "the clip's pulse copy");
        assert!(reds.iter().all(|q| q.rgba[3] == 0.75), "{:?}", reds[0].rgba);
        let low_reserve = shown(&rifle, 25, 10, 200);
        assert_eq!(
            low_reserve.iter().filter(|q| red(q)).count(),
            4,
            "the bar and reserve"
        );
        let pistol = rifles(&["\\clipOnly\\1"]);
        // " 25", the clip as the reserve
        assert_eq!(shown(&pistol, 25, 90, 200).len(), 3, "the reserve alone");
    }

    /// `CoD2MP_s.exe` 0x4ca030 and its test 0x4c9f30.
    #[test]
    fn a_frag_at_rest_near_the_feet_draws_its_icon_on_its_bearing() {
        let weapons = rifles(&[
            "\\aimDownSight\\1\\adsZoomInFrac\\1\\adsZoomOutFrac\\1\\adsOverlayShader\\scope",
            "\\projExplosionType\\none",
        ]);
        let cs = configstrings(&[]);
        let voice = VoiceShown::default();
        let stand = Stand {
            feet: glam::Vec3::new(100.0, 100.0, 0.0),
            yaw: 90.0,
            view_height: 60.0,
        };
        type Change<'a> = &'a dyn Fn(&mut PlayerState2, &mut EntityState2);
        let quads = |change: Change| {
            let mut ps = holding(30, 90);
            let mut e = EntityState2::null(70);
            let ent = |name: &str| field_index(&ENTITY_STATE_FIELDS, name);
            e.f[ent("eType")] = ET_MISSILE as u32;
            e.f[ent("weapon")] = 1;
            e.f[ent("pos.trBase[0]")] = 300f32.to_bits();
            e.f[ent("pos.trBase[1]")] = 100f32.to_bits();
            change(&mut ps, &mut e);
            let mut snap = snap(&ps, 0, &[0]);
            snap.entities.push(EntityView::new(&e));
            let input = HudInput {
                stand,
                sight: ps.f32_at(ps!("fWeaponPosFrac")),
                ..input(&weapons, None, &voice)
            };
            let (loc, fonts) = (
                Localized::default(),
                crate::hud::hudelem::tests::test_fonts(),
            );
            let mut out = Vec::new();
            // A 5:4 window: the grid is 2 wide and 2.133 high.
            let size = (1280.0, 1024.0);
            let f = frame(&snap, &cs);
            PlayerHud::default().build_late(&f, &input, &fonts, size, 0, &loc, &mut out);
            out
        };
        let ent = |name: &'static str, v: u32| {
            move |_: &mut PlayerState2, e: &mut EntityState2| {
                e.f[field_index(&ENTITY_STATE_FIELDS, name)] = v
            }
        };
        let ps = |name: &'static str, v: u32| {
            move |ps: &mut PlayerState2, _: &mut EntityState2| set_ps(ps, name, v)
        };
        let shown = quads(&|_, _| ());
        let art: Vec<&str> = shown.iter().map(|q| &*q.texture).collect();
        assert_eq!(art, [POINTER, ICON]);
        // On the right, 50 of the height's units out.
        let mid = |k: usize| shown[1].verts.iter().map(|v| v[k]).sum::<f32>() / 4.0;
        crate::cod4_hud::tests::close([mid(0), mid(1)], [746.6667, 512.0]);
        let z = |v: f32| ent("pos.trBase[2]", v.to_bits());
        let cases: [(&str, bool, Change); 10] = [
            ("a slow roll", true, &ent("pos.trDelta[0]", 1f32.to_bits())),
            ("in flight", false, &ent("pos.trDelta[0]", 1.1f32.to_bits())),
            ("a smoke grenade", false, &ent("weapon", 2)),
            ("an item", false, &ent("eType", 3)),
            ("250 away", false, &ent("pos.trBase[0]", 351f32.to_bits())),
            ("on the floor above", true, &z(120.0)),
            ("a dead man", true, &ps("pm_type", PM_DEAD as u32)),
            ("a spectator", false, &ps("pm_type", PM_SPECTATOR as u32)),
            ("following", false, &ps("pm_flags", PMF_FOLLOW as u32)),
            ("a scope up", false, &ps("fWeaponPosFrac", 1f32.to_bits())),
        ];
        for (case, seen, change) in cases {
            assert_eq!(!quads(change).is_empty(), seen, "{case}");
        }
    }

    /// `CoD2MP_s.exe` 0x4c9617.
    #[test]
    fn the_crosshair_cvar_drops_the_reticle_alone() {
        let hud = PlayerHud::default();
        let text = "\\reticleCenter\\dot\\reticleCenterSize\\8\\adsOverlayShader\\scope\
                    \\adsOverlayWidth\\100\\adsOverlayHeight\\100\\aimDownSight\\1\\adsZoomInFrac\\1\\adsZoomOutFrac\\1";
        let lenses = text.replace("\\scope", "\\lenses") + "\\weaponType\\binoculars";
        let weapons = rifles(&[text, &lenses]);
        let mut ps = holding(30, 90);
        let cs = configstrings(&[]);
        let voice = VoiceShown::default();
        // `cg_drawCrosshair`, and whether a menu hides the HUD.
        const OFF: (bool, bool) = (false, false);
        const MENU: (bool, bool) = (true, true);
        let quads = |ps: &mut PlayerState2, sight: f32, (on, hidden), shock_kick| {
            // Up in the newer snapshot; the frame draws `sight`.
            set_ps(ps, "fWeaponPosFrac", 1f32.to_bits());
            let snap = snap(ps, 1000, &[0]);
            let input = HudInput {
                draw_crosshair: on,
                hidden,
                shock_kick,
                sight,
                ..input(&weapons, None, &voice)
            };
            draw(1000, |cx, out| {
                hud.crosshair(&frame(&snap, &cs), cx, &input, out)
            })
        };
        let shown = |ps: &mut PlayerState2, sight: f32, on| -> Vec<String> {
            let quads = quads(ps, sight, on, [0.0; 2]);
            quads.into_iter().map(|q| q.texture.to_string()).collect()
        };
        assert_eq!(shown(&mut ps, 0.0, (true, false)), ["dot"]);
        for off in [OFF, MENU] {
            assert!(shown(&mut ps, 0.0, off).is_empty());
            let sighted = shown(&mut ps, 1.0, off);
            assert!(sighted.iter().any(|t| t.contains("scope")));
        }
        // A shellshock's kick down and to the left leaves the scope up and to the right.
        let mut corner = |kick| quads(&mut ps, 1.0, OFF, kick)[0].verts[0];
        let (still, kicked) = (corner([0.0; 2]), corner([0.01, -0.01]));
        assert!(kicked[0] > still[0] + 5.0 && kicked[1] < still[1] - 5.0);
        set_ps(
            &mut ps,
            "pm_flags",
            vcod_cod2::net::flags::PMF_BINOCULARS as u32,
        );
        let quads = shown(&mut ps, 1.0, OFF);
        assert!(quads.iter().any(|t| t.contains("lenses")), "{quads:?}");
    }

    /// Whole until the last 100 ms of `cg_hintFadeTime`, then fading.
    #[test]
    fn a_cursor_hint_outlives_the_playerstate_by_the_fade_time() {
        let cs = configstrings(&[(0x4fe, "Open")]);
        let (voice, none) = (VoiceShown::default(), LevelWeapons::default());
        let mut hud = PlayerHud::default();
        let mut ps = PlayerState2::default();
        set_ps(&mut ps, "cursorHint", 2);
        let s = snap(&ps, 1000, &[2]);
        hud.track(&frame(&s, &cs), 1000, &input(&none, None, &voice));
        let s = snap(&PlayerState2::default(), 1100, &[2]);
        hud.track(&frame(&s, &cs), 1100, &input(&none, None, &voice));
        assert_eq!(hud.cursor_hint, (2, 0, 1000, 300), "the latch holds");
        let icon = |now| {
            let s = snap(&PlayerState2::default(), now, &[2]);
            let q = draw(now, |cx, out| {
                hud.cursor_hint(
                    &item(od::CURSORHINT),
                    &frame(&s, &cs),
                    cx,
                    &input(&none, None, &voice),
                    out,
                )
            });
            q.iter()
                .find(|q| *q.texture == *"gfx/icons/hint_usable")
                .map(|q| q.rgba[3])
        };
        assert_eq!(icon(1199), Some(1.0));
        assert_eq!(icon(1250), Some(0.5));
        assert_eq!(icon(1300), None);
    }

    #[test]
    fn the_stance_icon_shows_for_a_stance_button_not_a_stance() {
        let cs = configstrings(&[]);
        let (voice, none) = (VoiceShown::default(), LevelWeapons::default());
        let mut hud = PlayerHud::default();
        let mut icon = |stance: i32, eflags: i32, button: bool, now: i32| {
            let mut ps = PlayerState2::default();
            set_ps(&mut ps, "pm_flags", stance as u32);
            let s = snap(&ps, now, &[2]);
            let input = input(&none, None, &voice);
            hud.track(&frame(&s, &cs), now, &input);
            hud.time_stance(eflags, button, now);
            let q = draw(now, |cx, out| {
                hud.owner_draw(&item(od::STANCE), &frame(&s, &cs), cx, &input, out)
            });
            q.first().map(|q| (q.texture.to_string(), q.rgba[3]))
        };
        let at = |name: &str, alpha: f32| Some((name.to_string(), alpha));
        assert_eq!(icon(0, 0, false, 1000), None, "a join");
        assert_eq!(icon(PMF_CROUCH, 0, false, 2000), None, "a demo's crouch");
        assert_eq!(icon(PMF_CROUCH, 0, true, 3000), at("stance_crouch", 1.0));
        assert_eq!(icon(PMF_CROUCH, 0, true, 9000), at("stance_crouch", 1.0));
        assert_eq!(icon(0, 0, false, 10_000), at("stance_stand", 1.0));
        assert_eq!(icon(0, 0, false, 10_350), at("stance_stand", 0.5));
        assert_eq!(icon(0, 0, false, 10_700), None);
        assert_eq!(icon(0, 0, true, 10_800), at("stance_stand", 1.0));
        assert_eq!(icon(0, 0, false, 500), None, "the next level's clock");
        for (eflags, shown) in [
            (EF_PRONE, false),
            (EF_PRONE | 0x200, false),
            (EF_PRONE | 0x100, true),
            (EF_CROUCHING | 0x200, true),
        ] {
            let seen = icon(0, eflags, false, 20_000 + eflags * 10);
            assert_eq!(seen.is_some(), shown, "eFlags {eflags:#x}");
        }
    }

    /// Whole for 2 s and gone at 3 s, never above the icon's fade.
    #[test]
    fn stance_hints_show_for_three_seconds_after_a_stance_change() {
        let cs = configstrings(&[]);
        let (voice, none) = (VoiceShown::default(), LevelWeapons::default());
        let keys: &KeyLookup = &|c: &str| (c == "goprone").then(|| "Z".to_string());
        let mut hud = PlayerHud::default();
        let s = snap(&PlayerState2::default(), 1000, &[2]);
        hud.track(&frame(&s, &cs), 1000, &input(&none, Some(keys), &voice));
        let mut ps = PlayerState2::default();
        set_ps(&mut ps, "pm_flags", PMF_CROUCH as u32);
        let s = snap(&ps, 2000, &[2]);
        hud.track(&frame(&s, &cs), 2000, &input(&none, Some(keys), &voice));
        assert_eq!(hud.stance_hint_at, 2000);
        let alpha = |now, fade, keys: Option<&KeyLookup>| {
            let q = draw(now, |cx, out| {
                hud.stance_hints(
                    &item(od::STANCE),
                    fade,
                    cx,
                    &input(&none, keys, &voice),
                    out,
                )
            });
            q.first().map(|q| q.rgba[3])
        };
        assert_eq!(alpha(3999, 1.0, Some(keys)), Some(1.0));
        assert_eq!(alpha(4500, 1.0, Some(keys)), Some(0.5));
        assert_eq!(alpha(3000, 0.25, Some(keys)), Some(0.25));
        assert_eq!(alpha(5000, 1.0, Some(keys)), None);
        assert_eq!(alpha(3000, 1.0, None), None);
        // Across the wrap: the notice, the flash over the icon and the hints.
        let edge = i32::MAX - 100;
        set_ps(&mut ps, "pm_flags", (PMF_CROUCH | PMF_REFUSED) as u32);
        let s = snap(&ps, edge, &[2]);
        let mut hud = PlayerHud::default();
        hud.track(&frame(&s, &cs), edge, &input(&none, Some(keys), &voice));
        assert_eq!(hud.prone_blocked_until, edge.wrapping_add(1500));
        hud.time_stance(0, true, edge);
        hud.stance_hint_at = edge;
        let later = edge.wrapping_add(200);
        let q = draw(later, |cx, out| {
            let input = input(&none, Some(keys), &voice);
            hud.owner_draw(&item(od::STANCE), &frame(&s, &cs), cx, &input, out)
        });
        let flash = q.iter().find(|q| *q.texture == *"stance_flash").unwrap();
        assert!((flash.rgba[3] - 0.64).abs() < 1e-3, "{}", flash.rgba[3]);
        assert!(q.len() > 3, "the prone notice's text: {}", q.len());
        let hints = draw(edge.wrapping_add(2500), |cx, out| {
            let input = input(&none, Some(keys), &voice);
            hud.stance_hints(&item(od::STANCE), 1.0, cx, &input, out)
        });
        assert_eq!(hints[0].rgba[3], 0.5, "the hints across the wrap");
    }

    /// `CG_OwnerDraw` 0x51: `CG_Respawn` and `CG_SelectWeaponIndex` stamp its clock alone.
    #[test]
    fn the_weapon_name_shows_after_a_spawn_or_a_select() {
        let cs = configstrings(&[]);
        let voice = VoiceShown::default();
        let weapons = rifles(&["\\displayName\\one", "\\displayName\\second"]);
        let mut hud = PlayerHud::default();
        // The name's letters at `now`, `num`'s `weapon` up in his `life`, our keys on `selected`.
        let mut name = |now, (num, life), weapon, selected: (u8, i32)| {
            let mut ps = holding(30, 90);
            set_ps(&mut ps, "clientNum", num);
            set_ps(&mut ps, "weapon", weapon);
            set_ps(&mut ps, "weapons[0]", 0b110);
            ps.stats[5] = life;
            let s = snap(&ps, now, &[2, 2]);
            let input = HudInput {
                selected: selected.0,
                selected_at: selected.1,
                ..input(&weapons, None, &voice)
            };
            hud.track(&frame(&s, &cs), now, &input);
            draw(now, |cx, out| {
                hud.owner_draw(&item(od::WEAPON_NAME), &frame(&s, &cs), cx, &input, out)
            })
            .len()
        };
        let (one, second, none) = (3, 6, 0);
        assert_eq!(name(1000, (0, 1), 1, (1, 1000)), one, "a spawn");
        assert_eq!(name(2799, (0, 1), 1, (1, 1000)), one);
        assert_eq!(name(2800, (0, 1), 1, (1, 1000)), none);
        assert_eq!(name(4000, (0, 1), 0, (1, 1000)), none, "on a ladder");
        assert_eq!(name(5000, (0, 1), 1, (1, 1000)), none, "off it");
        assert_eq!(name(6000, (0, 1), 1, (2, 6000)), second, "a select");
        assert_eq!(name(9000, (0, 1), 2, (0, 0)), none, "a demo's select");
        assert_eq!(name(10_000, (0, 2), 1, (0, 0)), one, "his next life");
        assert_eq!(name(20_000, (1, 2), 2, (1, 0)), second, "following");
        assert_eq!(name(24_000, (1, 2), 1, (1, 0)), none, "he changes guns");
    }

    /// `UI_TextWidth` (CoD2MP_s.exe 0x532250) truncates: 28.8 units are 28 off the right edge.
    #[test]
    fn a_right_aligned_text_stands_a_whole_width_off_its_edge() {
        let cs = configstrings(&[]);
        let voice = VoiceShown::default();
        let weapons = rifles(&["\\displayName\\one"]);
        let s = snap(&holding(30, 90), 1000, &[2]);
        let stock = UiItem {
            rect: [-385.0, -15.0, 290.0, 40.0],
            align: [3, 3],
            text_scale: 0.4,
            ..item(od::WEAPON_NAME)
        };
        let input = HudInput {
            selected_at: 1000,
            ..input(&weapons, None, &voice)
        };
        let fonts = crate::hud::hudelem::tests::test_fonts();
        let loc = Localized::default();
        let cx = Ctx::new(&fonts, Slot::Default, (800.0, 600.0), &loc, 1000);
        let mut out = Vec::new();
        PlayerHud::default().owner_draw(&stock, &frame(&s, &cs), &cx, &input, &mut out);
        // 800 - (123 + 28) * 1.25 rounded, and half a texel of 1.5 px to the left.
        let left = out.iter().map(|q| q.verts[0][0]);
        assert_eq!(left.fold(f32::MAX, f32::min), 611.0 - 0.75);
    }

    fn fire(entity: u32, event: i32, parm: i32, pos: glam::Vec3) -> Event2 {
        Event2 {
            entity,
            event,
            parm,
            etype: 1,
            eflags: 0,
            weapon: 0,
            surf: 0,
            other_entity: 0,
            attacker: 1022,
            time: 0,
            scale: 0,
            pos,
            angles: glam::Vec3::ZERO,
            angles2: [0.0; 2],
            from_ps: false,
        }
    }

    /// `CG_CompassAddWeaponPingInfo`: a turret pings its gunner for 50 ms.
    #[test]
    fn fire_pings_latch_an_enemys_spot_and_fade_over_two_seconds() {
        use vcod_cod2::net::events::{EV_FIRE_WEAPON, EV_FIRE_WEAPON_MG42};
        let cs = configstrings(&[]);
        // viewer allies; 1 allies, 2 axis, 3 spectator
        let s = snap(&PlayerState2::default(), 1000, &[2, 2, 1, 3]);
        let f = frame(&s, &cs);
        let mut hud = PlayerHud::default();
        let at = glam::Vec3::new(300.0, 0.0, 0.0);
        let own = fire(0, EV_FIRE_WEAPON, 0, at);
        hud.on_events(
            &[
                fire(1, EV_FIRE_WEAPON, 0, at),
                fire(2, EV_FIRE_WEAPON, 0, at),
                fire(3, EV_FIRE_WEAPON, 0, at),
                own,
            ],
            &f,
            1000,
        );
        assert_eq!(
            (hud.pings[1].until, hud.pings[1].enemy, hud.pings[1].pos),
            (1000, false, [0.0; 2])
        );
        assert_eq!(
            (hud.pings[2].until, hud.pings[2].enemy, hud.pings[2].pos),
            (1000, true, [300.0, 0.0])
        );
        assert_eq!(hud.pings[3].until, 0, "a spectator");
        assert_eq!(hud.pings[0].until, 0, "the viewer");
        hud.on_events(&[fire(9, EV_FIRE_WEAPON_MG42, 2, at)], &f, 1500);
        assert_eq!(hud.pings[2].until, 1500 + MG42_PING_MS, "the gunner");
        let mut riding = PlayerState2::default();
        set_ps(&mut riding, "viewlocked_entNum", 9);
        let s = snap(&riding, 1600, &[2, 2, 1, 3]);
        let ridden = [fire(9, EV_FIRE_WEAPON_MG42, 2, at)];
        hud.on_events(&ridden, &frame(&s, &cs), 1600);
        assert_eq!(hud.pings[2].until, 1550, "the gun the view rides");
        hud.on_events(&[fire(2, EV_FIRE_WEAPON, 0, at)], &f, 1700);
        hud.hold_shot(2, 1700 + 900);
        hud.hold_shot(0, 1700 + 900);
        assert_eq!(hud.pings[2].until, 2600, "as long as the shot sounds");
        assert_eq!(hud.pings[0].until, 0, "ours still pings nothing");
        // We are on no side and follow an ally: his shots are an enemy's at his own spot.
        let mut following = PlayerState2::default();
        set_ps(&mut following, "clientNum", 1);
        let s = snap(&following, 1800, &[3, 2, 1, 3]);
        let mut shot = fire(1, EV_FIRE_WEAPON, 0, at);
        shot.from_ps = true;
        hud.on_events(&[shot], &frame(&s, &cs), 1800);
        assert_eq!((hud.pings[1].until, hud.pings[1].enemy), (1800, true));
        hud.pings[1] = Ping::default();
        hud.pings[2].until = 1000;
        let mut enemy = |now| {
            let q = draw(now, |cx, out| {
                let view = (glam::Vec3::ZERO, [0.0; 3]);
                hud.compass_friends(&item(od::COMPASS_FRIENDS), &f, view, cx, out)
            });
            q.iter()
                .find(|q| *q.texture == *"compassping_enemyfiring")
                .map(|q| q.rgba[3])
        };
        assert_eq!(enemy(1000), Some(1.0));
        assert_eq!(enemy(2000), Some(0.5));
        assert_eq!(enemy(3001), None);
        let edge = i32::MAX - 10;
        let mut hud = PlayerHud::default();
        hud.on_events(&[fire(9, EV_FIRE_WEAPON_MG42, 2, at)], &f, edge);
        let until = edge.wrapping_add(MG42_PING_MS);
        assert_eq!(hud.pings[2].until, until, "across the wrap");
        let q = draw(until.wrapping_add(500), |cx, out| {
            let view = (glam::Vec3::ZERO, [0.0; 3]);
            hud.compass_friends(&item(od::COMPASS_FRIENDS), &f, view, cx, out)
        });
        let ping = q.iter().find(|q| *q.texture == *"compassping_enemyfiring");
        assert_eq!(
            ping.map(|q| q.rgba[3]),
            Some(0.75),
            "fading across the wrap"
        );
    }

    /// Packed as the server packs it (`G_GetNonPVSFriendlyInfo`, Mac 0x192a7e).
    #[test]
    fn a_teammate_out_of_sight_stays_on_the_compass() {
        let cs = configstrings(&[]);
        let (voice, none) = (VoiceShown::default(), LevelWeapons::default());
        let mut hud = PlayerHud::default();
        // His icon and its place off the item's centre, client 1 out of the snapshot.
        let mut shown = |now, team, x: i32, pinged: bool| {
            let info = 1 | ((x / 4 + 255) as u32) << 6 | 255 << 15;
            let mut ps = PlayerState2::default();
            set_ps(&mut ps, "iCompassFriendInfo", if x == 0 { 0 } else { info });
            set_ps(
                &mut ps,
                "eFlags",
                (EF_FRIEND_PING as u32) * u32::from(pinged),
            );
            let mut s = snap(&ps, now, &[team, 2]);
            s.entities.clear();
            let f = frame(&s, &cs);
            hud.track(&f, now, &input(&none, None, &voice));
            let view = (glam::Vec3::ZERO, [0.0; 3]);
            let q = draw(now, |cx, out| {
                hud.compass_friends(&item(od::COMPASS_FRIENDS), &f, view, cx, out)
            });
            q.first().map(|q| {
                let mid = [0, 1].map(|i| q.verts.iter().map(|v| v[i]).sum::<f32>() / 4.0);
                (
                    q.texture.to_string(),
                    [mid[0] - 32.0, mid[1] - 16.0].map(f32::round),
                )
            })
        };
        let at = |icon: &str, up: f32| Some((icon.to_string(), [0.0, -up]));
        assert_eq!(shown(1000, 2, 600, false), at("objective_friendly", 18.0));
        assert_eq!(shown(1800, 2, 0, false), at("objective_friendly", 18.0));
        assert_eq!(shown(1801, 2, 0, false), None, "800 ms after his last word");
        let rim = at("objective_friendly", 44.0);
        assert_eq!(shown(2000, 2, 1024, false), rim, "past the packed range");
        assert_eq!(shown(2100, 0, 1024, false), None, "on no side");
        shown(3000, 2, 600, true);
        assert_eq!(
            shown(3100, 2, 600, true),
            at("objective_friendly_chat", 18.0)
        );
    }

    /// A followed `(clientNum, damageEvent)` in `cg.snap` and in the newest snapshot, a frame on
    /// them: the icons, the flash and the kick on screen.
    pub(crate) fn follow(hud: &mut PlayerHud, pair: [(u32, u32); 2], now: i32) -> [bool; 3] {
        let cs = configstrings(&[]);
        let (voice, none) = (VoiceShown::default(), LevelWeapons::default());
        let of = |(client, event): (u32, u32), time| {
            let mut ps = PlayerState2::default();
            set_ps(&mut ps, "clientNum", client);
            set_ps(&mut ps, "damageEvent", event);
            set_ps(&mut ps, "damageCount", 100);
            snap(&ps, time, &[2])
        };
        let [older, newest] = [of(pair[0], now - 50), of(pair[1], now)];
        hud.pass([&older, &newest].into_iter(), [0.0; 3], now);
        let f = Frame {
            prev: Some(&older),
            ..frame(&newest, &cs)
        };
        hud.track(&f, now, &input(&none, None, &voice));
        let flash = hud.kick.flash(now).is_some_and(|c| c[3] > 0.0);
        let icon = hud.damage.iter().any(|d| d.ms > 0);
        [icon, flash, hud.kick.time != 0]
    }

    /// `CG_DamageFeedback`, timed from `cg.snap`, the older of the two drawn between.
    #[test]
    fn a_new_damage_icon_takes_the_oldest_slot() {
        let cs = configstrings(&[]);
        let (voice, none) = (VoiceShown::default(), LevelWeapons::default());
        let mut hud = PlayerHud::default();
        let mut ps = PlayerState2::default();
        ps.stats[0] = 50;
        ps.stats[2] = 100;
        set_ps(&mut ps, "damageCount", 10);
        set_ps(&mut ps, "damageYaw", 64);
        let s = snap(&ps, 1000, &[2]);
        hud.track(&frame(&s, &cs), 1000, &input(&none, None, &voice));
        for (d, start) in hud
            .damage
            .iter_mut()
            .zip([500, 300, 800, 100, 900, 700, 600, 400])
        {
            d.start = start;
        }
        set_ps(&mut ps, "damageEvent", 1);
        let new = snap(&ps, 1050, &[2]);
        let f = Frame {
            prev: Some(&s),
            ..frame(&new, &cs)
        };
        hud.track(&f, 1010, &input(&none, None, &voice));
        let starts: Vec<i32> = hud.damage.iter().map(|d| d.start).collect();
        assert_eq!(starts, [500, 300, 800, 1000, 900, 700, 600, 400]);
        assert_eq!(hud.damage_kick().time, 1000, "the kick is under way");
        assert_eq!(hud.damage[3].ms, DAMAGE_ICON_MS);

        // A followed player hit in each of two snapshots of one frame, the first hit timed from the
        // snapshot of the last frame (0x1dee08).
        let hit = |event, time| {
            let mut ps = ps.clone();
            set_ps(&mut ps, "damageEvent", event);
            snap(&ps, time, &[2])
        };
        let (first, second) = (hit(2, 1100), hit(3, 1150));
        hud.pass([&first, &second].into_iter(), [0.0; 3], 1120);
        let f = Frame {
            prev: Some(&first),
            ..frame(&second, &cs)
        };
        hud.track(&f, 1120, &input(&none, None, &voice));
        let starts: Vec<i32> = hud.damage.iter().map(|d| d.start).collect();
        assert_eq!(starts, [500, 1050, 800, 1000, 900, 700, 600, 1100]);
    }

    /// `Item_Paint` (Mac 0x16fe0e), and every file `ui_mp/hud.txt` lists.
    #[test]
    fn a_mods_hud_items_show_by_their_dvars() {
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        let menu =
            |items: &str| format!("{{ menuDef {{ name m visible 1 {items} }} }}").into_bytes();
        let item = |draw: i32, gate: &str| {
            format!("itemDef {{ name i rect 0 0 9 9 visible 1 ownerdraw {draw} {gate} }}")
        };
        let list = r#"{ loadMenu { "ui_mp/hud.menu" } loadMenu { "ui_mp/b.menu" } }"#;
        fs.overlay("ui_mp/hud.txt", list.as_bytes().to_vec());
        let medic = item(81, r#"dvartest "ui_class" showDvar { "medic" }"#);
        let sniper = item(82, r#"dvartest "ui_class" showDvar { "sniper" }"#);
        fs.overlay("ui_mp/hud.menu", menu(&format!("{medic} {sniper}")));
        fs.overlay("ui_mp/b.menu", menu(&item(83, "")));
        let mut hud = PlayerHud::default();
        hud.read_gates(&fs, |c| (c == "ui_class").then_some("sniper"));
        let items = hud.items.of(&fs).take().unwrap();
        let shown = items.iter().filter(|i| i.shown).map(|i| i.ui.ownerdraw);
        assert_eq!(shown.collect::<Vec<_>>(), [82, 83]);
    }

    /// The labels of Demon's `dpadhud.menu`.
    #[test]
    fn a_mods_hud_text_reads_its_dvar_each_frame() {
        let mut fs = vcod_common::pk3::Pk3Fs::empty();
        let keys = "visible 1 rect 0 50 70 70 textalignx 14 textscale .25 forecolor 1 1 1 .5";
        let menu = format!(
            "{{ menuDef {{ visible 1 rect 300 100 640 40
                itemDef {{ {keys} dvar ui_hint }}
                itemDef {{ {keys} text \"ab\" ownerdraw 85 background dot }} }} }}"
        );
        fs.overlay("ui_mp/hud.menu", menu.into_bytes());
        let mut hud = PlayerHud::default();
        let mut paint = |hint: Option<&str>| {
            hud.read_gates(&fs, |c| hint.filter(|_| c == "ui_hint"));
            let items = hud.items.of(&fs).clone().unwrap();
            draw(0, |cx, out| {
                cx.plain(&items[0], out);
            })
        };
        assert!(paint(None).is_empty());
        let quads = paint(Some("[ M ]"));
        assert_eq!(quads.len(), 5);
        assert_eq!(quads[0].rgba, [1.0, 1.0, 1.0, 0.5]);
        // The scale's glyph is 6 wide and 7.5 high, half a texel up and left.
        assert_eq!(quads[0].verts[3], [313.625, 149.625]);
        assert_eq!(paint(Some("a")).len(), 1);

        let cs = configstrings(&[]);
        let s = snap(&PlayerState2::default(), 1000, &[2]);
        let (voice, none) = (VoiceShown::default(), LevelWeapons::default());
        let mut out = Vec::new();
        hud.build_menus(
            &frame(&s, &cs),
            &fs,
            &Localized::default(),
            &crate::hud::hudelem::tests::test_fonts(),
            (640.0, 480.0),
            1000,
            &input(&none, None, &voice),
            &mut out,
        );
        let art = out.iter().find(|q| *q.texture == *"dot").expect("the art");
        assert_eq!(art.verts[0], [300.0 + 14.0 + 12.0 + 8.0, 150.0]);
    }

    #[test]
    fn stock_hud_menu_owner_draws() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let items = load_items(&fs);
        let find = |od: i32| items.iter().map(|i| &i.ui).find(|i| i.ownerdraw == od);
        let ammo = find(od::AMMO_VALUE).expect("the ammo counter");
        // `weaponinfo` sits at the window's bottom right.
        assert_eq!(ammo.rect, [-85.0, -15.0, 70.0, 40.0]);
        assert_eq!(ammo.align, [3, 3]);
        assert_eq!(ammo.text_scale, 0.5);
        let back = find(od::COMPASS_BACK).expect("the compass");
        assert_eq!(back.rect, [-20.0, -140.0, 160.0, 160.0]);
        assert_eq!(back.align, [1, 3]);
        assert_eq!(
            back.background.as_deref(),
            Some("gfx/hud/hud@compassback.tga")
        );
        for od in [
            od::STANCE,
            od::CURSORHINT,
            od::WEAPON_NAME,
            od::COMPASS,
            od::COMPASS_POINTERS,
            od::COMPASS_FRIENDS,
            od::LOW_HEALTH_OVERLAY,
            od::OFFHAND_ICON_FRAG,
            od::OFFHAND_AMMO_SMOKE,
            od::OFFHAND_NAME_FRAG,
        ] {
            assert!(find(od).is_some(), "owner draw {od}");
        }
    }
}
