//! The native player HUD: crosshair, damage direction and the owner draws of
//! the loaded `hud.menu` (health, ammo, weapon name and fire-mode icon,
//! stance, compass with teammates and objectives, cursor hint), at the
//! file's rects. How the cgame draws each:
//! docs/research/cod11-hud-protocol.md, section 9.

use super::HudQuad;
use super::font::{self, Font, TextStyle, UiFonts, trap_height, trap_width};
use super::friends::{CompassFriends, Sighting};
use super::hudelem::{self, Virtual};
use super::hudmenu::{HudMenu, OwnerDraw};
use super::scope::{self, GunAim, GunPose};
use super::uo::{self, CompassVehicles, UoView};
use super::weapstrip::{StripView, WeaponStrip};
use crate::frontend::ui_font;
use crate::turret::EF_MOUNTED;
use vcod_common::fguard;
use vcod_common::localize::Localized;
use vcod_common::net::msg::{Objective, PsField};
use vcod_common::pmove::aim::DamageKick;
use vcod_common::pmove::weapon::{SpreadStance, hip_spread_min};
use vcod_common::rng::MsvcRand;
use vcod_common::ui_menu::UiItem;
use vcod_common::weapon::{SightDirection, WeaponDef};

pub use vcod_common::net::protocol::CS_NORTHYAW;
use vcod_common::net::protocol::CsLayout;

/// `cg_crosshairAlpha` and `cg_crosshairAlphaMin` at their cvar-table defaults.
const CROSSHAIR_ALPHA: f32 = 1.0;
const CROSSHAIR_ALPHA_MIN: f32 = 0.7;
const WHITE: [f32; 4] = [1.0; 4];

/// The playerstate's damage-feedback fields; they never clear, so only a
/// changed `event` is a new hit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamageFeedback {
    pub event: i32,
    pub yaw: i32,
    pub pitch: i32,
    pub count: i32,
}

impl DamageFeedback {
    pub fn from_ps(
        p: &vcod_common::net::protocol::Cod1Wire,
        ps: &vcod_common::net::msg::PlayerState,
    ) -> DamageFeedback {
        let int = |name: PsField| ps.get(p, name);
        DamageFeedback {
            event: int(PsField::DamageEvent),
            yaw: int(PsField::DamageYaw),
            pitch: int(PsField::DamagePitch),
            count: int(PsField::DamageCount),
        }
    }
}

/// What the native HUD reads off the playerstate being drawn.
pub struct PlayerView<'a> {
    pub client_num: i32,
    pub health: i32,
    pub max_health: i32,
    pub eflags: i32,
    pub weapon: Option<&'a WeaponDef>,
    /// `weapon`'s number, the predicted `ps.weapon` the hint's swap
    /// sentence reads (cgame 0x3020720c).
    pub weapon_index: usize,
    /// The weapon the name and the mode icon show: the selection while it
    /// is carried, else `weapon` (0x30023c30 and 0x30023e90 read
    /// `cg_weaponSelect`).
    pub name_weapon: Option<&'a WeaponDef>,
    /// The weapon the ammo count reads: the selection from our own view,
    /// carried or not, else `weapon` (0x30025ab0).
    pub ammo_weapon: Option<&'a WeaponDef>,
    /// The mounted gun's def, while riding one.
    pub turret: Option<&'a WeaponDef>,
    pub ammo: &'a [i16],
    pub ammoclip: &'a [i16],
    /// 0..255.
    pub aim_spread_scale: f32,
    /// What the hip minimum is read off, timed against retail's
    /// `cg.snap->serverTime`.
    pub spread_stance: SpreadStance,
    pub ads_frac: f32,
    /// World degrees.
    pub view_yaw: f32,
    pub eye: [f32; 3],
    /// Horizontal and vertical, degrees.
    pub fov: (f32, f32),
    /// The gun's (forward, left, up) in the drawn view, which the scope overlay is centred on;
    /// `None` centres it.
    pub gun_dir: Option<[f32; 3]>,
    pub objectives: &'a [Objective],
    /// Teammates seen this frame, for the compass.
    pub friends: &'a [Sighting],
    /// `pm_type` below 4: the crosshair and a mounted gun's reticle draw.
    pub alive: bool,
    pub cursor_hint: i32,
    /// Signed; below 0 is none.
    pub cursor_hint_string: i32,
    /// `stats[5]`, the server's spawn counter; a new value is a respawn.
    pub spawn_count: i32,
    /// `pm_flags` 0x8000, the server refusing a dive to prone.
    pub prone_blocked: bool,
    /// `cg_weaponSelect`, and the predicted playerstate's `weaponslots` and
    /// `weapons`, which the weapon-slot strip reads.
    pub selected: u8,
    pub slots: [u8; 8],
    pub held: u128,
    /// United Offensive's sprint, fatigue, seat and compass vehicles; `None`
    /// on 1.1 and 1.5.
    pub uo: Option<UoView>,
}

/// What the native HUD reads from outside the playerstate.
pub struct Context<'a> {
    /// Configstring 7's defs, index = weapon number (`weapon_table`).
    pub weapons: &'a [Option<WeaponDef>],
    pub configstrings: &'a [String],
    /// Where its blocks sit (`Cod1Wire::cs`).
    pub cs: &'a CsLayout,
    pub loc: &'a Localized,
    pub fonts: &'a UiFonts,
    pub menu: &'a HudMenu,
    /// A client cvar, the server's mirrored ones in it.
    pub cvar: &'a dyn Fn(&str) -> Option<String>,
    /// An entity's current origin, for objectives placed on one.
    pub entity_origin: &'a dyn Fn(i32) -> Option<[f32; 3]>,
    /// The key text a command is bound to, `None` while unbound.
    pub bound_key: &'a dyn Fn(&str) -> Option<String>,
    pub draw: super::DrawToggles,
    pub scope: scope::Layout,
}

impl Context<'_> {
    /// The font the UI picks for an item's text at its drawn size (cod11-hud-protocol.md 8.2).
    fn font(&self, item: &UiItem, v: &Virtual) -> &Font {
        let screen_h = 480.0 * v.scale;
        ui_font(self.fonts, item.text_font, item.text_scale, screen_h)
    }
}

/// The state the native HUD keeps across frames.
#[derive(Default)]
pub struct PlayerHud {
    pub damage: DamageIndicators,
    health_lag: HealthLag,
    sight: SightDirection,
    pub gun: GunAim,
    /// This frame's [`GunAim::step`], made before the view weapon is posed.
    pub gun_pose: Option<GunPose>,
    friends: CompassFriends,
    vehicles: CompassVehicles,
    pub stance: StanceFlash,
    pub weapon_name: WeaponNameFade,
    pub strip: WeaponStrip,
    compass_spring: CompassSpring,
    prone_blocked: ProneBlocked,
}

impl PlayerHud {
    /// The HUD is not drawn this frame. The damage feedback, fed whether
    /// the HUD draws or not, the stance flash, the weapon name's stamp and
    /// the compass spring keep their own, as retail's statics do.
    pub fn hidden(&mut self) {
        *self = PlayerHud {
            damage: std::mem::take(&mut self.damage),
            stance: std::mem::take(&mut self.stance),
            weapon_name: std::mem::take(&mut self.weapon_name),
            strip: std::mem::take(&mut self.strip),
            compass_spring: std::mem::take(&mut self.compass_spring),
            ..PlayerHud::default()
        };
    }

    /// `now` is the client's clock in ms. Whether to draw at all is the
    /// caller's call.
    pub fn build(
        &mut self,
        p: &PlayerView,
        cx: &Context,
        now: i32,
        v: &Virtual,
        out: &mut Vec<HudQuad>,
    ) {
        let v = *v;
        let lit = v.faded(cx.draw.alpha);
        let screen = v.screen();
        let raising = self.sight.step(p.weapon, p.ads_frac);
        // Drawn first, so the menu HUD sits on top of it.
        let scoped = p
            .weapon
            .filter(|_| p.eflags & EF_MOUNTED == 0)
            .filter(|def| scope::overlay_frac(def, p.ads_frac, raising).is_some());
        if let Some(def) = scoped {
            let at = scope::gun_point(p.gun_dir.unwrap_or([1.0, 0.0, 0.0]), p.fov, screen);
            scope::build(def, cx.scope, at, screen, out);
        }
        // The 2D pass draws the flash ahead of the hit icons (0x3001884a).
        self.damage.build_flash(now, &v, out);

        // `cg_drawStatus` gates the `hud.menu` pass and every owner draw (0x30026bb0),
        // `cg_drawCrosshair` only the reticles. The name's stamp is set outside the draw.
        let name_alpha = self.weapon_name.step((p.client_num, p.spawn_count), now);
        let seat = p.uo.as_ref().and_then(|uo| uo.seat.as_ref());
        if let Some(seat) = seat.filter(|s| !s.jeep_passenger()) {
            if cx.draw.crosshair && p.alive {
                uo::vehicle_crosshair(seat, &v, out);
            }
        } else if cx.draw.crosshair && p.alive {
            if p.eflags & EF_MOUNTED == 0 {
                if let Some(def) = p.weapon {
                    crosshair(def, p, raising, &v, out);
                }
            } else if let Some(def) = p.turret {
                // Mounted, the gun's reticle replaces the weapon's, carried
                // weapon or not.
                turret_reticle(def, &v, out);
            }
        }
        // 1.1 draws the slot strip without `cg_drawStatus` (0x30018896); UO's
        // 2D pass gates it (uo cgame 0x3001c066).
        if p.alive && (p.uo.is_none() || cx.draw.status) {
            let view = StripView {
                selected: p.selected,
                slots: p.slots,
                held: p.held,
                weapons: cx.weapons,
                alpha: name_alpha,
                uo: p.uo.is_some(),
            };
            self.strip.build(
                &view,
                now,
                &cx.fonts.console,
                cx.bound_key,
                cx.loc,
                &lit.right(),
                out,
            );
        }
        if cx.draw.status {
            self.owner_draws(p, cx, name_alpha, now, &v, out);
        }
        // `cg_hudDamageIconInScope` 0.
        if scoped.is_none() {
            self.damage.build(p.view_yaw, now, &v, out);
        }
    }
}

impl PlayerHud {
    /// The `hud.menu` pass (0x3004a6f0). `cg_hudAlpha` scales each item's colour, not the
    /// colours a draw makes itself (cod11-hud-protocol.md 9.17).
    fn owner_draws(
        &mut self,
        p: &PlayerView,
        cx: &Context,
        name_alpha: Option<f32>,
        now: i32,
        v: &Virtual,
        out: &mut Vec<HudQuad>,
    ) {
        let north = cx.configstrings.get(CS_NORTHYAW);
        let north = north.map_or(0.0, |s| vcod_common::text::cvar_float(s));
        // UO flashes a ping 4 s (0x30016570), 1.1 3 s.
        let ping_ms = if p.uo.is_some() { 4000 } else { 3000 };
        self.friends.feed(now, p.friends.iter().copied(), ping_ms);
        if let Some(uo) = &p.uo {
            self.vehicles.feed(now, uo.vehicles.iter().copied());
        }
        let face_yaw = self.compass_spring.step(p.view_yaw - north, now);
        let seat = p.uo.as_ref().and_then(|uo| uo.seat.as_ref());
        // From a seat the weapon HUD is the jeep passenger's alone, the ammo and the mode by
        // items of their own (0x30030c60).
        let passenger = seat.is_some_and(uo::Seat::jeep_passenger);
        // UO's ammo and mode go behind a mounted gun too, its name stays (0x3002ec10).
        let gunner = p.uo.is_some() && p.eflags & EF_MOUNTED != 0;
        let armed = |vehicle: bool| {
            if vehicle {
                passenger
            } else {
                seat.is_none() && !gunner
            }
        };
        let named = p.name_weapon.filter(|_| seat.is_none() || passenger);
        let whole = v;
        let mut owner = |draw: OwnerDraw, item: &UiItem, v: Virtual, out: &mut Vec<HudQuad>| {
            let lit = v.faded(cx.draw.alpha);
            let [x, y, w, h] = item.rect;
            let centre = (x + w / 2.0, y + h / 2.0);
            let art = item.background.as_deref();
            match (draw, art) {
                (OwnerDraw::Ammo(vehicle), _) if armed(vehicle) => ammo(p, cx, item, &lit, out),
                (OwnerDraw::ModeIcon(vehicle), _) if armed(vehicle) => {
                    if (p.weapon.is_some() || name_alpha.is_some())
                        && let Some(icon) = p.name_weapon.and_then(|d| d.mode_icon.as_ref())
                    {
                        out.push(lit.quad(x, y, w, h, item.fore, icon));
                    }
                }
                (OwnerDraw::AmmoBack(vehicle), Some(art))
                    if armed(vehicle) && p.weapon.is_some() =>
                {
                    out.push(lit.quad(x, y, w, h, item.fore, art));
                }
                (OwnerDraw::WeaponName | OwnerDraw::WeaponNameBack, _) => {
                    if let (Some(alpha), Some(def)) = (name_alpha, named) {
                        weapon_name(def, cx, (draw, item), alpha, &lit, out);
                    }
                }
                (OwnerDraw::CursorHint, _) => cursor_hint(p, cx, item, now, &lit, out),
                (OwnerDraw::Stance, _) if seat.is_none() => {
                    self.stance_draw(p, cx, item, now, (&v, whole), out);
                }
                (OwnerDraw::Compass, Some(art)) => {
                    out.push(lit.turned(item.rect, face_yaw, item.fore, art));
                }
                (OwnerDraw::CompassStill | OwnerDraw::Shader, Some(art)) => {
                    out.push(lit.quad(x, y, w, h, item.fore, art));
                }
                (OwnerDraw::Objectives, _) => objectives(p, cx, item, &v, out),
                (OwnerDraw::Friends, _) => {
                    let at = (centre, opaque(item.fore));
                    let view = (p.view_yaw, p.eye);
                    self.friends.build(now, p.client_num, view, at, &v, out);
                }
                (OwnerDraw::Vehicles, _) => {
                    self.vehicles
                        .build(now, (p.view_yaw, p.eye), centre, &v, out);
                }
                (OwnerDraw::HealthBar, Some(art)) => {
                    let frac = health_fraction(p.health, p.max_health);
                    let lag = self.health_lag.step(p.client_num, frac, now);
                    health(frac, lag, (item, art), &lit, out);
                }
                (OwnerDraw::VehicleBody, _) => {
                    if let Some(seat) = seat {
                        uo::vehicle_body(seat, p.view_yaw, item, &lit, out);
                    }
                }
                (OwnerDraw::VehicleBarrel, _) => {
                    if let Some(seat) = seat {
                        uo::vehicle_barrel(seat, p.view_yaw, item, &lit, out);
                    }
                }
                (OwnerDraw::VehicleSeat, _) => {
                    let taken = 1i32.wrapping_shl(item.text_style as u32);
                    if let Some(seat) = seat.filter(|s| s.seats_taken & taken != 0) {
                        uo::vehicle_body(seat, p.view_yaw, item, &lit, out);
                    }
                }
                _ => {}
            }
        };
        cx.menu.build(
            p.uo.is_some(),
            cx.fonts,
            v,
            cx.loc,
            cx.cvar,
            &mut owner,
            out,
        );
    }

    /// `CG_PLAYER_STANCE` (0x30023f50, UO 0x3002efc0): the notice, in the middle of the `whole`
    /// grid, the key hints, the icon and the flash.
    fn stance_draw(
        &mut self,
        p: &PlayerView,
        cx: &Context,
        item: &UiItem,
        now: i32,
        (v, whole): (&Virtual, &Virtual),
        out: &mut Vec<HudQuad>,
    ) {
        let bits = (p.spread_stance.prone, p.spread_stance.ducked);
        let flash = self.stance.step(bits, now);
        // Within the drawn HUD, not alive is `pm_type` 6 or 7, `EF_DEAD`.
        let dead = p.uo.is_some() && !p.alive;
        if let Some(alpha) = self.prone_blocked.step(p.prone_blocked, dead, now) {
            prone_blocked(cx, item, alpha, whole, out);
        }
        if let Some(alpha) = self.stance.hint_alpha(now) {
            stance_hints(bits, p.uo.is_some(), cx, item, alpha, v, out);
        }
        match &p.uo {
            Some(uo) => uo::stance(uo, bits, flash, item, cx.draw.alpha, v, out),
            None => stance(bits, flash, item, cx.draw.alpha, v, out),
        }
    }
}

/// An item's colour under an alpha of the draw's own.
fn with_alpha([r, g, b, _]: [f32; 4], a: f32) -> [f32; 4] {
    [r, g, b, a]
}

/// What a compass mark draws in: its alpha goes by distance, 1 at the cvars' defaults.
fn opaque(rgba: [f32; 4]) -> [f32; 4] {
    with_alpha(rgba, 1.0)
}

/// Text at a virtual baseline and a menu `textscale` in `rgba`, which a `^N` code overrides and
/// `^7` restores.
pub(crate) fn menu_text_rgba(
    font: &Font,
    s: &str,
    (x, baseline): (f32, f32),
    textscale: f32,
    rgba: [f32; 4],
    style: TextStyle,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let top = baseline - text_height(font, textscale);
    let px_scale = textscale * v.scale / font.unit_scale();
    hudelem::text(font, s, (x, top), px_scale, rgba, style, v, out);
}

/// [`menu_text_rgba`] in the item's `forecolor`, `textscale` and `textstyle`, at `alpha`.
fn item_text(
    font: &Font,
    s: &str,
    at: (f32, f32),
    item: &UiItem,
    alpha: f32,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let style = TextStyle::Retail(item.text_style);
    let rgba = with_alpha(item.fore, alpha);
    menu_text_rgba(font, s, at, item.text_scale, rgba, style, v, out);
}

pub(crate) fn text_width(font: &Font, s: &str, textscale: f32) -> f32 {
    font::measure(font, s, textscale / font.unit_scale())
}

pub(super) fn text_height(font: &Font, textscale: f32) -> f32 {
    font.max_height as f32 * font.glyph_scale * textscale
}

/// The icon for `pm_flags`' prone and ducked bits at `cg_hudAlpha`, and the flash over it
/// at `flash` alpha.
fn stance(
    (prone, ducked): (bool, bool),
    flash: Option<f32>,
    item: &UiItem,
    hud_alpha: f32,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let [x, y, w, h] = item.rect;
    let material = if prone {
        "hudStanceProne"
    } else if ducked {
        "hudStanceCrouch"
    } else {
        "hudStanceStand"
    };
    let lit = v.faded(hud_alpha);
    out.push(lit.quad(x, y, w, h, item.fore, material));
    if let Some(alpha) = flash {
        // `cg_hudStanceFlash_r`, `_g` and `_b`.
        let rgba = [1.0, 1.0, 0.3, alpha];
        out.push(v.quad(x, y, w, h, rgba, "hudStanceFlash"));
    }
}

/// When the stance last changed. Kept across the HUD hiding, as retail's
/// statics are, so a stance changed meanwhile flashes on return.
#[derive(Default)]
pub struct StanceFlash {
    changed: i32,
    last: Option<(bool, bool)>,
}

impl StanceFlash {
    /// The flash's alpha this frame: 0.8 at the change, gone a second later.
    /// The first stance seen counts as a change. Assumes
    /// `cg_hudStanceHintPrints` 1, which pak0's `configure_mp.cfg` sets.
    pub fn step(&mut self, bits: (bool, bool), now: i32) -> Option<f32> {
        if now < self.changed || self.last.replace(bits) != Some(bits) {
            self.changed = now;
        }
        let left = self.changed + 1000 - now;
        (left > 0).then_some(left as f32 * 0.001 * 0.8)
    }

    /// The key hints' alpha after [`StanceFlash::step`]: 1 for 2 s from the
    /// change, then fading out over the third.
    pub fn hint_alpha(&self, now: i32) -> Option<f32> {
        let left = self.changed + 3000 - now;
        (left > 0).then(|| (left as f32 * 0.001).min(1.0))
    }
}

/// `CGAME_STANCEHINT_JUMP`, `_STAND`, `_CROUCH` and `_PRONE`, each with the
/// commands it names in that stance, tried in order until one is bound
/// (0x30023f50's tables).
const STANCE_HINTS: [&str; 4] = [
    "CGAME_STANCEHINT_JUMP",
    "CGAME_STANCEHINT_STAND",
    "CGAME_STANCEHINT_CROUCH",
    "CGAME_STANCEHINT_PRONE",
];

fn stance_hint_commands((prone, ducked): (bool, bool)) -> [&'static [&'static str]; 4] {
    if prone {
        [
            &[],
            &["+gostand", "toggleprone"],
            &[
                "gocrouch",
                "togglecrouch",
                "raisestance",
                "+movedown",
                "+moveup",
            ],
            &[],
        ]
    } else if ducked {
        [
            &[],
            &["+gostand", "raisestance", "+moveup"],
            &[],
            &["goprone", "lowerstance", "toggleprone", "+prone"],
        ]
    } else {
        [
            &["+gostand", "+moveup"],
            &[],
            &["gocrouch", "togglecrouch", "lowerstance", "+movedown"],
            &["goprone", "+prone"],
        ]
    }
}

/// The stance moves the bound keys offer, printed right of the stance icon
/// and centred on it, one line each; UO prints them 35 higher (0x3002efc0).
fn stance_hints(
    bits: (bool, bool),
    uo: bool,
    cx: &Context,
    item: &UiItem,
    alpha: f32,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let lines = stance_hint_lines(bits, cx.bound_key, cx.loc);
    let [x, y, w, rect_h] = item.rect;
    let font = cx.font(item, v);
    let h = trap_height(font, item.text_scale);
    let mut y = y + rect_h * 0.5 - 1.5;
    if uo {
        y -= 35.0;
    }
    match lines.len() {
        1 => y += h * 0.5,
        3 => y -= h * 0.5 + 1.5,
        _ => {}
    }
    for line in lines {
        item_text(font, &line, (x + w, y), item, alpha, v, out);
        y += h + 1.5;
    }
}

/// The hint lines for the stance's moves, in jump, stand, crouch, prone
/// order, each with the key of its first bound command.
fn stance_hint_lines(
    bits: (bool, bool),
    bound_key: &dyn Fn(&str) -> Option<String>,
    loc: &Localized,
) -> Vec<String> {
    STANCE_HINTS
        .iter()
        .zip(stance_hint_commands(bits))
        .filter_map(|(label, cmds)| {
            let key = cmds.iter().find_map(|c| bound_key(c))?;
            let text = loc.get(label).unwrap_or(label);
            Some(text.replacen("%s", &key, 1))
        })
        .collect()
}

/// `CGAME_PRONE_BLOCKED` across the screen centre, blinking three times.
fn prone_blocked(cx: &Context, item: &UiItem, alpha: f32, v: &Virtual, out: &mut Vec<HudQuad>) {
    let text = cx
        .loc
        .get("CGAME_PRONE_BLOCKED")
        .unwrap_or("CGAME_PRONE_BLOCKED");
    let font = cx.font(item, v);
    let x = 320.0 - trap_width(font, text, item.text_scale) * 0.5;
    item_text(font, text, (x, 270.0), item, alpha, v, out);
}

/// When the prone-blocked notice runs out: 1.5 s after the flag is seen
/// with no notice running.
#[derive(Default)]
struct ProneBlocked {
    until: i32,
}

impl ProneBlocked {
    /// `dead`: UO's draw drops a running notice while the predicted body is
    /// dead (coduo-diff.md 19.4.3); 1.1's has no such test.
    fn step(&mut self, blocked: bool, dead: bool, now: i32) -> Option<f32> {
        if blocked && self.until < now {
            self.until = now + 1500;
        }
        if dead && self.until > now {
            self.until = -1;
        }
        let left = self.until - now;
        // 0.36 degrees a ms: |sin| peaks three times in 1.5 s.
        (left > 0).then(|| (left as f32 * 0.36f32.to_radians()).sin().abs())
    }
}

/// The weapon name's stamp (0x3020c920): set by a respawn, a new followed
/// client and every weapon-select bind; the name shows for 1.8 s from it.
#[derive(Default)]
pub struct WeaponNameFade {
    stamp: Option<i32>,
    spawn: Option<(i32, i32)>,
    selected: bool,
    /// The clock of the last [`WeaponNameFade::step`], the HUD's (snapshot
    /// server time), which the stamp is on.
    now: i32,
}

impl WeaponNameFade {
    /// A weapon-select bind or the server's `a` command; stamps at the next
    /// [`WeaponNameFade::step`].
    pub fn select(&mut self) {
        self.selected = true;
    }

    /// The weapon-select binds' gate (0x30038096, 0x30038110, 0x3003832f):
    /// `cg_weaponCycleDelay` since the name's stamp, on the clock the stamp was
    /// taken on.
    pub fn cycle_allowed(&self, delay_ms: i32) -> bool {
        let now = self.now;
        let stamp = if self.selected { Some(now) } else { self.stamp };
        stamp.is_none_or(|s| now - s >= delay_ms)
    }

    /// `CG_MapRestart` sets `cg.mapRestart` (0x30207154), so the next
    /// snapshot runs the respawn reset and its stamp whatever its spawn
    /// count.
    pub fn map_restart(&mut self) {
        self.spawn = None;
    }

    /// The name's alpha this frame for the drawn `(clientNum, stats[5])`.
    pub fn step(&mut self, spawn: (i32, i32), now: i32) -> Option<f32> {
        self.now = now;
        if self.spawn.replace(spawn) != Some(spawn) || std::mem::take(&mut self.selected) {
            self.stamp = Some(now);
        }
        fade_color_alpha(self.stamp, 1800, now)
    }
}

/// `0x30019a30`: full for `total` ms from `start`, the last 100 fading out.
pub fn fade_color_alpha(start: Option<i32>, total: i32, now: i32) -> Option<f32> {
    let start = start.filter(|&s| s != 0)?;
    let left = total - (now - start);
    (now - start < total).then_some(if left < 100 { left as f32 * 0.01 } else { 1.0 })
}

/// `ANGLE2SHORT` then `SHORT2ANGLE`: the angle wrapped into 0..360 on a
/// 1/65536 turn grid, truncated as the cgame's `_ftol` does.
fn angle_mod(a: f32) -> f32 {
    let short = (f64::from(a) * f64::from(65536.0f32 / 360.0)) as i32 & 0xffff;
    short as f32 * (360.0 / 65536.0)
}

/// `a - b` in -180..180.
fn angle_sub(a: f32, b: f32) -> f32 {
    let mut d = vcod_common::fguard::turns(a - b);
    while d > 180.0 {
        d -= 360.0;
    }
    while d < -180.0 {
        d += 360.0;
    }
    d
}

/// The compass face's spring (0x30019bd0): the drawn yaw chases the view's
/// in 5 ms steps, pulled at 1000 deg/s/s, damped at 2/s and at a further
/// 3.5/s while it swings away. More than 500 ms since the last step snaps it.
#[derive(Default)]
pub struct CompassSpring {
    last: i32,
    yaw: f32,
    /// Degrees a second.
    speed: f32,
}

impl CompassSpring {
    /// The face's yaw for a view yaw less `northyaw` of `target`.
    pub fn step(&mut self, target: f32, now: i32) -> f32 {
        let target = angle_mod(target);
        let elapsed = now - self.last;
        if self.last > now || elapsed > 500 {
            self.last = now;
            self.yaw = target;
            self.speed = 0.0;
            return self.yaw;
        }
        self.last = now;
        let mut delta = angle_sub(self.yaw, target);
        let mut left = elapsed;
        while left > 0 {
            let ms = left.min(5);
            left -= ms;
            let dt = ms as f32 * 0.001;
            if delta.abs() < 0.25 && self.speed.abs() < 1.0 {
                self.speed = 0.0;
                self.yaw = target;
                return target;
            }
            delta = angle_mod(self.speed * dt + delta);
            if delta > 180.0 {
                delta -= 360.0;
            }
            if delta > 0.0 {
                self.speed -= dt * 1000.0;
            } else if delta < 0.0 {
                self.speed += dt * 1000.0;
            }
            self.speed -= self.speed * dt * 2.0;
            // A small constant drag, then a stop rather than a reversal.
            if self.speed > 0.0 {
                if delta > 0.0 {
                    self.speed -= self.speed * dt * 3.5;
                }
                self.speed -= dt;
                if self.speed < 0.0 {
                    self.speed = 0.0;
                    continue;
                }
            } else {
                if delta < 0.0 {
                    self.speed -= self.speed * dt * 3.5;
                }
                self.speed += dt;
                if self.speed > 0.0 {
                    self.speed = 0.0;
                    continue;
                }
            }
            self.speed = fguard::clamp(self.speed, -30000.0, 30000.0);
        }
        self.yaw = angle_mod(delta + target);
        self.yaw
    }
}

/// The health bar's filled share, 0..1.
pub fn health_fraction(health: i32, max_health: i32) -> f32 {
    if health == 0 || max_health == 0 {
        return 0.0;
    }
    fguard::clamp(health as f32 / max_health as f32, 0.0, 1.0)
}

/// `lag` is the red tail left by health just lost.
fn health(frac: f32, lag: f32, (item, art): (&UiItem, &str), v: &Virtual, out: &mut Vec<HudQuad>) {
    let [x, y, w, h] = item.rect;
    if frac > 0.0 {
        let mut rgba = item.fore;
        if frac > 0.5 {
            rgba[0] *= 2.0 * (1.0 - frac);
            rgba[2] *= 2.0 * (1.0 - frac);
        } else {
            rgba[1] = (frac + 0.2) * rgba[1] + 0.3;
        }
        let uvs = [[0.0, 0.0], [frac, 0.0], [frac, 1.0], [0.0, 1.0]];
        out.push(v.quad_uv(x, y, w * frac, h, uvs, rgba, art));
    }
    if lag > frac {
        let uvs = [[frac, 0.0], [lag, 0.0], [lag, 1.0], [frac, 1.0]];
        out.push(v.quad_uv(
            x + w * frac,
            y,
            w * (lag - frac),
            h,
            uvs,
            [1.0, 0.0, 0.0, item.fore[3]],
            art,
        ));
    }
}

impl HealthLag {
    /// The tail holds a frame, then drains at 1.2 bars a second.
    fn step(&mut self, client: i32, frac: f32, now: i32) -> f32 {
        let dt = self.last_now.map_or(0, |last| (now - last).max(0));
        self.last_now = Some(now);
        if self.client != Some(client) || self.shown <= frac {
            self.client = Some(client);
            self.shown = frac;
            self.hold = 1;
        } else if self.hold == 0 {
            self.shown -= dt as f32 * 0.0012;
            if self.shown <= frac {
                self.shown = frac;
                self.hold = 1;
            }
        } else {
            self.hold = (self.hold - dt).max(0);
        }
        self.shown
    }
}

/// The weapon's name at `alpha`, 28 short of the rect's right, or the art behind it, 36 wider
/// than the name (0x30023c30, 0x30023d50).
fn weapon_name(
    def: &WeaponDef,
    cx: &Context,
    (draw, item): (OwnerDraw, &UiItem),
    alpha: f32,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let translate = |key: &str| cx.loc.get(key).unwrap_or(key).to_string();
    let name = match def.mode_name.as_str() {
        "" => translate(&def.display_name),
        mode => format!("{} / {}", translate(&def.display_name), translate(mode)),
    };
    let font = cx.font(item, v);
    let width = trap_width(font, &name, item.text_scale);
    let [x, y, w, h] = item.rect;
    if draw == OwnerDraw::WeaponName {
        item_text(font, &name, (x + w - width - 28.0, y), item, alpha, v, out);
    } else if let Some(art) = &item.background {
        let back = width + 36.0;
        let rgba = with_alpha(item.fore, alpha);
        out.push(v.quad(x + w - back, y, back, h, rgba, art));
    }
}

/// The clip and the reserve either side of a bar, a `clipOnly` weapon's clip alone, nothing
/// without a `ps.weapon` (0x30025ab0).
fn ammo(p: &PlayerView, cx: &Context, item: &UiItem, v: &Virtual, out: &mut Vec<HudQuad>) {
    let (Some(_), Some(def)) = (p.weapon, p.ammo_weapon) else {
        return;
    };
    let [x, y, w, _] = item.rect;
    let font = cx.font(item, v);
    let clip = p.ammoclip.get(def.clip_index).copied().unwrap_or(0) as i32;
    let reserve = if def.clip_only {
        clip
    } else {
        p.ammo.get(def.ammo_index).copied().unwrap_or(0) as i32
    };
    let reserve = reserve.min(999).to_string();
    let spare = |s: &str| w - trap_width(font, s, item.text_scale);
    let mut text = |s: &str, x: f32| item_text(font, s, (x, y), item, item.fore[3], v, out);
    if def.clip_only {
        text(&reserve, x + spare(&reserve) / 2.0);
        return;
    }
    text(&format!("{:2}", clip.min(999)), x);
    text("|", x + spare("|") / 2.0);
    text(&reserve, x + spare(&reserve));
}

/// How far each crosshair arm sits off the centre, in virtual pixels. `fov` is
/// the drawn view's; the side arms read the fov of a 4:3 view as tall, since
/// the grid is the window's height.
pub fn arm_offset(
    def: &WeaponDef,
    stance: &SpreadStance,
    aim_spread_scale: f32,
    shrink: f32,
    (_, fov_y): (f32, f32),
) -> (f32, f32) {
    let fov_x = crate::camera::fov_x(fov_y, 4.0 / 3.0);
    let min = hip_spread_min(def, stance);
    let spread = (aim_spread_scale / 255.0 * (def.hip_spread_max - min) + min) * shrink;
    (
        (640.0 / fov_x * spread).max(def.reticle_min_ofs),
        (480.0 / fov_y * spread).max(def.reticle_min_ofs),
    )
}

/// The images are sized in window pixels; only the arms' travel scales with the
/// screen. `raising` picks `adsCrosshairInFrac` over `adsCrosshairOutFrac`.
/// Under a scope overlay it fades with the zoom tail.
pub fn crosshair(
    def: &WeaponDef,
    p: &PlayerView,
    raising: bool,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let fade = 1.0 - scope::overlay_frac(def, p.ads_frac, raising).unwrap_or(0.0);
    if fade * CROSSHAIR_ALPHA < 0.01 || p.ads_frac >= 1.0 {
        return;
    }
    let mut shrink = 1.0;
    let tail = if raising {
        def.ads_crosshair_in_frac
    } else {
        def.ads_crosshair_out_frac
    };
    if p.ads_frac > 0.0 && tail > 0.0 {
        let into = p.ads_frac - (1.0 - tail);
        if into > 0.0 {
            shrink = 1.0 - 0.5 * into / tail;
        }
    }
    let [cx, cy] = v.point(320.0, 240.0);
    let px_quad = |x: f32, y: f32, s: f32, uvs: [[f32; 2]; 4], rgba, texture: &str| HudQuad {
        uvs,
        ..HudQuad::rect([x, y, s, s], rgba, texture)
    };

    if let Some(center) = &def.reticle_center {
        let s = def.reticle_center_size * shrink;
        let uvs = HudQuad::UNIT_UVS;
        let rgba = [1.0, 1.0, 1.0, CROSSHAIR_ALPHA * fade];
        out.push(px_quad(cx - s / 2.0, cy - s / 2.0, s, uvs, rgba, center));
    }
    let Some(side) = &def.reticle_side else {
        return;
    };
    let (ox, oy) = arm_offset(def, &p.spread_stance, p.aim_spread_scale, shrink, p.fov);
    let arm_rgba = [1.0, 1.0, 1.0, arm_alpha(p.aim_spread_scale, fade)];
    let s = def.reticle_side_size * shrink;
    // Top, right, bottom, left: direction, the arm's corner in sizes, and a
    // one-pixel nudge on the top and left arms.
    const DIR: [[f32; 2]; 4] = [[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]];
    const CORNER: [[f32; 2]; 4] = [[-0.5, -1.0], [0.0, -0.5], [-0.5, 0.0], [-1.0, -0.5]];
    const NUDGE: [[f32; 2]; 4] = [[0.0, -1.0], [0.0, 0.0], [0.0, 0.0], [-1.0, 0.0]];
    for i in 0..4 {
        let [dx, dy] = DIR[i];
        let pull = def.hip_reticle_side_pos * s;
        let x = cx + dx * ox * v.scale + s * CORNER[i][0] + NUDGE[i][0] - dx * pull;
        let y = cy + dy * oy * v.scale + s * CORNER[i][1] + NUDGE[i][1] - dy * pull;
        // The bottom and left arms flip the image; the side arms turn it.
        let (t0, t1) = if i < 2 { (0.0, 1.0) } else { (1.0, 0.0) };
        let uvs = if i % 2 == 0 {
            [[0.0, t0], [1.0, t0], [1.0, t1], [0.0, t1]]
        } else {
            [[0.0, t1], [0.0, t0], [1.0, t0], [1.0, t1]]
        };
        out.push(px_quad(x, y, s, uvs, arm_rgba, side));
    }
}

/// 0x30016610: the mounted gun's `reticleCenter`, `reticleCenterSize`
/// virtual units square on the screen's centre, at `cg_crosshairAlpha`.
/// Unlike the weapon reticle's, the size takes the screen scale.
pub fn turret_reticle(def: &WeaponDef, v: &Virtual, out: &mut Vec<HudQuad>) {
    let Some(center) = &def.reticle_center else {
        return;
    };
    let s = def.reticle_center_size;
    let rgba = [1.0, 1.0, 1.0, CROSSHAIR_ALPHA];
    out.push(v.quad(320.0 - s / 2.0, 240.0 - s / 2.0, s, s, rgba, center));
}

/// The arms fade as the spread opens and as a scope comes up, down to
/// `cg_crosshairAlphaMin`.
pub fn arm_alpha(aim_spread_scale: f32, fade: f32) -> f32 {
    ((1.0 - aim_spread_scale / 255.0) * fade * CROSSHAIR_ALPHA).max(CROSSHAIR_ALPHA_MIN)
}

/// How far from the centre a mark at `cg_hudCompassMaxRange` or beyond sits.
pub const COMPASS_RADIUS: f32 = 43.75;

/// The objective pointers round the middle of the item's rect (0x30024d20).
fn objectives(p: &PlayerView, cx: &Context, item: &UiItem, v: &Virtual, out: &mut Vec<HudQuad>) {
    let [x, y, w, h] = item.rect;
    let from =
        p.uo.as_ref()
            .and_then(|uo| uo.objective_from)
            .unwrap_or(p.eye);
    for obj in p.objectives.iter().filter(|o| o.state == 4) {
        let target = match obj.ent_num {
            0x3ff => None,
            n => (cx.entity_origin)(n),
        }
        .unwrap_or_else(|| obj.origin_f32());
        let Some(icon) = objective_icon(cx.configstrings, cx.cs, obj.icon, target[2] - from[2])
        else {
            continue;
        };
        let (dx, dy) = compass_offset(p.view_yaw, from, target);
        let (ix, iy) = (x + w / 2.0 + dx, y + h / 2.0 + dy);
        let rgba = opaque(item.fore);
        out.push(v.quad(ix - 10.0, iy - 10.0, 20.0, 20.0, rgba, &icon));
    }
}

/// The objective's material with its extension dropped and `_up` or
/// `_down` added when it sits more than 70 units above or below the eye.
fn objective_icon(cs: &[String], layout: &CsLayout, icon: i32, dz: f32) -> Option<String> {
    let name = cs
        .get(layout.shaders() + icon.max(0) as usize)
        .map(String::as_str)?;
    if icon == 0 || name.is_empty() {
        return None;
    }
    let stem = name.split('.').next().unwrap_or(name);
    let suffix = if dz > 70.0 {
        "_up"
    } else if dz < -70.0 {
        "_down"
    } else {
        ""
    };
    Some(format!("{stem}{suffix}"))
}

/// The names [`objective_icon`] draws of an icon whose `_up` image a script announced: the stock
/// ones announce the three of an icon together.
pub fn objective_images(name: &str) -> impl Iterator<Item = String> {
    let stem = name.split('.').next().and_then(|n| n.strip_suffix("_up"));
    stem.into_iter()
        .flat_map(|stem| ["", "_up", "_down"].map(|s| format!("{stem}{s}")))
}

/// A compass mark's offset from the compass centre for a viewer at `eye` looking along
/// `view_yaw`: bearing off straight up, counter-clockwise for a bearing to the left, out to
/// 43.75 at 1024 units and beyond.
pub fn compass_offset(view_yaw: f32, eye: [f32; 3], target: [f32; 3]) -> (f32, f32) {
    let (dx, dy) = (target[0] - eye[0], target[1] - eye[1]);
    let bearing = (dy.atan2(dx).to_degrees() - view_yaw).to_radians();
    let r = COMPASS_RADIUS * fguard::clamp((dx * dx + dy * dy).sqrt() / 1024.0, 0.0, 1.0);
    (-bearing.sin() * r, -bearing.cos() * r)
}

/// A game's `serverCursorHint` numbering (cod11-hud-protocol.md "Cursor
/// hint"): the named icons from 2, then `weapons` weapons' icons from the
/// one after them, then those weapons' ammo icons.
pub struct HintLayout {
    pub(super) named: &'static [&'static str],
    pub(super) weapons: i32,
    /// `hintHealth`'s number.
    pub(super) health: i32,
}

/// 1.1's and 1.5's cursor hints: 64 weapons' icons from 10, their ammo's
/// from 74.
pub const HINTS_V1: HintLayout = HintLayout {
    named: &[
        "hintActivate",
        "hintNoActivate",
        "hintDoor",
        "hintNoDoor",
        "hintMg42",
        "hintHealth",
        "hintLadder",
        "hintFriendly",
    ],
    weapons: 64,
    health: 7,
};

impl HintLayout {
    /// The number before the first weapon's icon.
    fn weapon_base(&self) -> i32 {
        1 + self.named.len() as i32
    }

    /// The weapon whose icon `hint` shows.
    pub fn weapon(&self, hint: i32) -> Option<usize> {
        Self::slot(hint, self.weapon_base(), self.weapons)
    }

    /// The weapon whose ammo icon `hint` shows.
    pub fn ammo(&self, hint: i32) -> Option<usize> {
        Self::slot(hint, self.weapon_base() + self.weapons, self.weapons)
    }

    fn slot(hint: i32, base: i32, count: i32) -> Option<usize> {
        (base + 1..=base + count)
            .contains(&hint)
            .then(|| (hint - base) as usize)
    }

    /// The icon `hint` shows, `None` for none.
    pub fn material(&self, hint: i32, weapons: &[Option<WeaponDef>]) -> Option<String> {
        // A weapon never set up leaves its slot 0 and draws nothing; one with
        // a blank icon key holds `hintActivate` (cod11-hud-protocol.md "Cursor hint").
        let weapon_icon = |w: usize, icon: fn(&WeaponDef) -> &Option<String>| {
            let def = weapons.get(w).and_then(Option::as_ref)?;
            Some(
                icon(def)
                    .clone()
                    .unwrap_or_else(|| "hintActivate".to_string()),
            )
        };
        if let Some(name) = usize::try_from(hint - 2)
            .ok()
            .and_then(|i| self.named.get(i))
        {
            return Some(name.to_string());
        }
        if let Some(w) = self.weapon(hint) {
            return weapon_icon(w, |d| &d.hud_icon);
        }
        weapon_icon(self.ammo(hint)?, |d| &d.ammo_icon)
    }
}

/// The hint icon, pulsing, and the hint string above it, key-bound
/// (0x300229b0) and with its `[%s]` filled with the use key
/// ([`hint_use_key`]).
fn cursor_hint(
    p: &PlayerView,
    cx: &Context,
    item: &UiItem,
    now: i32,
    v: &Virtual,
    out: &mut Vec<HudQuad>,
) {
    let hints = hint_layout(p);
    let Some(material) = hints.material(p.cursor_hint, cx.weapons) else {
        return;
    };
    let text = match hint_text(p, cx) {
        HintText::Hidden => return,
        HintText::Text(text) => Some(text),
        HintText::Server => None,
    };
    let [x, y, w, h] = item.rect;
    let pulse = (super::wave(now, 0.006_666_667) + 1.0) * 0.5;
    let wide = hints
        .weapon(p.cursor_hint)
        .and_then(|w| cx.weapons.get(w))
        .and_then(Option::as_ref)
        .is_some_and(|d| d.wide_list_icon);
    let (qx, qw) = if wide { (x - w / 2.0, w * 2.0) } else { (x, w) };
    out.push(v.quad(qx, y, qw, h, [1.0, 1.0, 1.0, pulse], &material));

    let s = match text {
        Some(text) => text,
        None => {
            if p.cursor_hint_string < 0 {
                return;
            }
            let key = cx
                .configstrings
                .get(cx.cs.hint_strings + p.cursor_hint_string as usize)
                .map(String::as_str)
                .unwrap_or("");
            if key.is_empty() {
                return;
            }
            // The configstring is a packed message (`RE_PRESS_TO_PICKUP\x14...`),
            // localized and key-bound the way a game message is (0x300229b0).
            let s = super::bind_keys(&cx.loc.message(key), cx.bound_key);
            hint_use_key(&s, cx.bound_key, cx.loc)
        }
    };
    let (font, scale) = (cx.font(item, v), item.text_scale);
    let at = (
        x + (w - trap_width(font, &s, scale)) / 2.0,
        y - trap_height(font, scale),
    );
    let style = TextStyle::Retail(item.text_style);
    menu_text_rgba(font, &s, at, scale, WHITE, style, v, out);
}

/// The cursor hint numbering `p`'s game sends.
fn hint_layout(p: &PlayerView) -> &'static HintLayout {
    match p.uo {
        Some(_) => &uo::HINTS,
        None => &HINTS_V1,
    }
}

/// What a cursor hint prints over its icon.
#[derive(Debug, PartialEq)]
enum HintText {
    /// Neither the sentence nor the icon: the weapon on the ground is the
    /// one the swap would give up.
    Hidden,
    /// The cgame's own sentence.
    Text(String),
    /// The server's hint string, if it sent one.
    Server,
}

/// The cgame's own sentence for a weapon, ammo or health hint (`0x300251f0`,
/// 1.5 `0x30026560`, UO `0x300303a0`; cod11-hud-protocol.md "Cursor hint").
/// Health prints it only while the server sends none.
fn hint_text(p: &PlayerView, cx: &Context) -> HintText {
    let uo = p.uo.is_some();
    let hints = hint_layout(p);
    let hint = p.cursor_hint;
    let loc = |k: &str| cx.loc.get(k).unwrap_or(k).to_string();
    // 0x30046940 with no unbound fallback of its own: `KEY_UNBOUND`.
    let key = || {
        (cx.bound_key)("+activate").unwrap_or_else(|| cx.loc.translate("@KEY_UNBOUND").into_owned())
    };
    let def = |w: usize| cx.weapons.get(w).and_then(Option::as_ref);
    let name = |w: usize| def(w).map_or(String::new(), |d| loc(&d.display_name));
    let slot = |w: usize| def(w).map_or(0, WeaponDef::slot_type);
    if let Some(w) = hints.weapon(hint) {
        if free_slot(slot(w), &p.slots, uo) {
            let text = fill_use_key(&loc("CGAME_PICKUPNEWWEAPON"), &key());
            return HintText::Text(text.replacen("%s", &name(w), 1));
        }
        // The held weapon when it shares the slot type, else the one in
        // the slot the new weapon names.
        let old = if slot(p.weapon_index) == slot(w) {
            p.weapon_index
        } else {
            usize::from(p.slots.get(slot(w)).copied().unwrap_or(0))
        };
        if old == w {
            return HintText::Hidden;
        }
        let swap = loc("CGAME_SWAPWEAPONS").replacen("%s", &key(), 1);
        return HintText::Text(format!(
            "{swap} {} {} {}",
            name(old),
            loc("CGAME_FOR"),
            name(w)
        ));
    }
    if let Some(w) = hints.ammo(hint) {
        let text = fill_use_key(&loc("CGAME_PICKUPAMMO"), &key());
        return HintText::Text(text.replacen("%s", &name(w), 1));
    }
    if hint == hints.health && p.cursor_hint_string < 0 {
        return HintText::Text(loc("CGAME_PICKUPHEALTH").replacen("%s", &key(), 1));
    }
    HintText::Server
}

/// Whether the predicted `weaponslots` have room for slot type `slot` (cgame
/// 0x3000f680, 1.5 0x30010460, UO 0x30011520): either primary slot for a
/// primary, else the type's own.
fn free_slot(slot: usize, slots: &[u8; 8], uo: bool) -> bool {
    match slot {
        1 | 2 => slots[1] == 0 || slots[2] == 0,
        3..=5 => slots[slot] == 0,
        6 | 7 => uo && slots[slot] == 0,
        _ => false,
    }
}

/// The weapon and ammo sentences' `[%s]`, found as written (not
/// case-folded, 0x3002549d): the key text spliced between the brackets.
fn fill_use_key(text: &str, key: &str) -> String {
    match text.find("[%s]") {
        Some(at) => format!("{}{key}{}", &text[..=at], &text[at + 3..]),
        None => text.to_string(),
    }
}

/// The hint string's `[%s]` (0x300257cd), found case-folded: the key text
/// of `+activate`, or `KEY_USE` ("use") while nothing is bound to it.
fn hint_use_key(text: &str, bound: &dyn Fn(&str) -> Option<String>, loc: &Localized) -> String {
    let Some(at) = text.to_ascii_lowercase().find("[%s]") else {
        return text.to_string();
    };
    let key = bound("+activate").unwrap_or_else(|| loc.translate("@KEY_USE").into_owned());
    format!("{}{key}{}", &text[..=at], &text[at + 3..])
}

/// What `CG_DamageFeedback` (`0x300287f0`) keeps: up to eight hit-direction
/// icons for 2 s each, the red flash and the damage kick (hud doc "Damage
/// direction").
pub struct DamageIndicators {
    last: Option<DamageFeedback>,
    /// `0x3020c9a8`, `0x3020c9e4`, `0x3020c9e8`.
    kick: DamageKick,
    /// (start ms, world yaw degrees the damage travelled along).
    slots: [Option<(i32, f32)>; 8],
    /// MSVC `rand`'s state, for the yaw jitter.
    seed: MsvcRand,
    /// The red flash's end and the kick it scales by (`0x3020c9e0`,
    /// `0x3020c9e4`).
    flash: Option<(i32, f32)>,
}

impl Default for DamageIndicators {
    fn default() -> Self {
        DamageIndicators {
            last: None,
            kick: DamageKick::default(),
            slots: [None; 8],
            // Seeded 0, not the CRT's 1.
            seed: MsvcRand::seed(0),
            flash: None,
        }
    }
}

const DAMAGE_ICON_MS: i32 = 2000;
/// How long a hit's flash lasts, ms (`0x300287f0`'s `cg.time + 500`).
const FLASH_MS: i32 = 500;

impl DamageIndicators {
    /// A changed `event` with a count is a hit. The first playerstate is only
    /// the baseline; a follow switch is not (`0x3002fc37`). `view` is last
    /// frame's (wire degrees), `now` `cg.time`, `kick_ms` the kick's stamp.
    pub fn feed(&mut self, fb: DamageFeedback, view: [f32; 3], now: i32, kick_ms: i32) -> bool {
        let last = self.last.replace(fb);
        if last.is_none_or(|l| l.event == fb.event) || fb.count == 0 {
            return false;
        }
        // `0x300287f0` ends with `cg.time + 500` at `0x3020c9e0`, after
        // either arm wrote the kick along the view at `0x3020c9e4`.
        self.kick = scope::damage_kick(fb, view, kick_ms);
        self.flash = Some((now + FLASH_MS, self.kick.pitch));
        if fb.yaw == 255 && fb.pitch == 255 {
            return true;
        }
        let slot = (0..self.slots.len())
            .min_by_key(|&i| self.slots[i].map_or(i32::MIN, |(start, _)| start))
            .expect("eight slots");
        let yaw = fb.yaw as f32 / 255.0 * 360.0;
        let jitter = (self.seed.unit() - 0.5) * 20.0;
        self.slots[slot] = Some((now, angle_mod(jitter + yaw)));
        true
    }

    /// The respawn reset (`0x30028a70`) and `CG_MapRestart` (0x3002ca60) zero
    /// the icons and the kick, the restart the flash too. The feedback baseline
    /// goes on.
    pub fn clear(&mut self, flash: bool) {
        self.slots = Default::default();
        self.kick = DamageKick::default();
        if flash {
            self.flash = None;
        }
    }

    /// The last hit's kick on `cg.time`, for tests.
    #[cfg(test)]
    pub fn kick(&self) -> DamageKick {
        self.kick
    }

    /// The kick on a clock `shift` ms ahead of `cg.time`: vcod's gun aim runs
    /// on the prediction's clock, retail's on `cg.time` (combat doc 17.1).
    pub fn kick_on(&self, shift: i32) -> DamageKick {
        let mut k = self.kick;
        if k.time_ms != 0 {
            k.time_ms += shift;
        }
        k
    }

    /// A feed on one clock, for tests.
    #[cfg(test)]
    pub fn hit(&mut self, fb: DamageFeedback, view: [f32; 3], now: i32) {
        let _ = self.feed(fb, view, now, now);
    }

    /// `0x30017250`: a (0.2, 0, 0) fill at alpha `min(5, |left * 0.002 * kick|)
    /// * 0.2 * 0.7` until the flash's end.
    pub fn flash_alpha(&self, now: i32) -> Option<f32> {
        let (end, kick) = self.flash?;
        (now < end).then(|| ((end - now) as f32 * 0.002 * kick).abs().min(5.0) * 0.2 * 0.7)
    }

    fn build_flash(&self, now: i32, v: &Virtual, out: &mut Vec<HudQuad>) {
        if let Some(a) = self.flash_alpha(now) {
            out.push(v.quad_fill(-10.0, -10.0, 650.0, 490.0, [0.2, 0.0, 0.0, a], "white"));
        }
    }

    #[cfg(test)]
    pub(super) fn live_count(&self, now: i32) -> usize {
        self.live(now).count()
    }

    fn live(&self, now: i32) -> impl Iterator<Item = (i32, f32)> + '_ {
        self.slots
            .iter()
            .flatten()
            .map(move |&(start, yaw)| (now - start, yaw))
            .filter(|&(age, _)| (0..DAMAGE_ICON_MS).contains(&age))
    }

    /// Each icon below the screen centre turned by the view against the
    /// hit's direction, opaque for the first second and fading over the
    /// second.
    pub fn build(&self, view_yaw: f32, now: i32, v: &Virtual, out: &mut Vec<HudQuad>) {
        let corners = [[-64.0, 32.0], [64.0, 32.0], [64.0, 96.0], [-64.0, 96.0]];
        for (age, yaw) in self.live(now) {
            let alpha = (2.0 - 2.0 * age as f32 / DAMAGE_ICON_MS as f32).min(1.0);
            let rgba = [1.0, 1.0, 1.0, alpha];
            let mut q = v.rotated(
                (320.0, 240.0),
                corners,
                view_yaw - yaw,
                rgba,
                "hudHitDirection",
            );
            // The art turned half round: its wide top edge faces out (hud doc
            // "Damage direction").
            q.uvs = [[1.0, 1.0], [0.0, 1.0], [0.0, 0.0], [1.0, 0.0]];
            out.push(q);
        }
    }
}

#[derive(Default)]
struct HealthLag {
    client: Option<i32>,
    shown: f32,
    hold: i32,
    last_now: Option<i32>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hud::hudelem::tests::test_fonts;
    use crate::hud::hudmenu::tests::{menu, stock_menu};
    use crate::play::input::EF_PRONE;

    fn carbine() -> WeaponDef {
        WeaponDef {
            reticle_side: Some("gfx/reticle/side_skinny.tga".into()),
            reticle_side_size: 8.0,
            reticle_center_size: 4.0,
            hip_spread_stand_min: 1.5,
            hip_spread_ducked_min: 1.0,
            hip_spread_prone_min: 0.5,
            hip_spread_max: 5.0,
            ads_crosshair_in_frac: 1.0,
            ads_crosshair_out_frac: 0.2,
            display_name: "WEAPON_M1A1CARBINE".into(),
            hud_icon: Some("gfx/icons/hud@m1carbine.tga".into()),
            ammo_icon: Some("gfx/icons/hud@ammo2.tga".into()),
            clip_index: 10,
            ammo_index: 10,
            ..Default::default()
        }
    }

    fn view<'a>(ammo: &'a [i16], objectives: &'a [Objective]) -> PlayerView<'a> {
        PlayerView {
            client_num: 0,
            health: 100,
            max_health: 100,
            eflags: 0,
            weapon: None,
            weapon_index: 0,
            name_weapon: None,
            ammo_weapon: None,
            turret: None,
            ammo,
            ammoclip: ammo,
            aim_spread_scale: 0.0,
            spread_stance: SpreadStance::default(),
            ads_frac: 0.0,
            view_yaw: 0.0,
            eye: [0.0; 3],
            fov: (80.0, 64.0),
            gun_dir: None,
            objectives,
            friends: &[],
            alive: true,
            cursor_hint: 0,
            cursor_hint_string: -1,
            spawn_count: 0,
            prone_blocked: false,
            selected: 0,
            slots: [0; 8],
            held: 0,
            uo: None,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    /// The stock file's.
    pub(crate) fn stance_item() -> UiItem {
        UiItem {
            rect: [100.0, 434.375, 40.0, 40.0],
            text_scale: 0.21,
            text_style: 6,
            ..UiItem::default()
        }
    }

    #[test]
    fn crosshair_arms_open_with_the_spread_scale() {
        let def = carbine();
        // Standing, 1.5 degrees at scale 0 and 5 at 255, 640/80 px a degree
        // across and 480/64.37 down, the refdef at `cg_fov 80` and 4:3.
        let fov = (80.0, crate::camera::fov_y(80.0, 4.0 / 3.0));
        let stand = SpreadStance::default();
        let (x, y) = arm_offset(&def, &stand, 0.0, 1.0, fov);
        assert!(close(x, 12.0) && close(y, 11.185), "{x} {y}");
        let (x, y) = arm_offset(&def, &stand, 255.0, 1.0, fov);
        assert!(close(x, 40.0) && close(y, 37.287), "{x} {y}");
        // Hor+ at 16:9 draws 96.4 wide and as tall: the same arms.
        let wide = crate::camera::view_fov_x(80.0, 16.0 / 9.0, true);
        let (wx, wy) = arm_offset(&def, &stand, 255.0, 1.0, (wide, fov.1));
        assert!(close(wx, x) && close(wy, y), "{wx} {wy}");
        // Prone reads its own minimum, and `reticleMinOfs` floors it.
        let prone = SpreadStance {
            prone: true,
            ..stand
        };
        let (x, _) = arm_offset(&def, &prone, 0.0, 1.0, fov);
        assert!(close(x, 4.0), "{x}");
        let floored = WeaponDef {
            reticle_min_ofs: 17.0,
            ..carbine()
        };
        assert_eq!(arm_offset(&floored, &prone, 0.0, 1.0, fov).0, 17.0);
    }

    #[test]
    fn crosshair_arms_neither_overlap_at_zero_nor_leave_the_screen_at_full() {
        let def = carbine();
        let ammo = [0i16; 64];
        let v = Virtual::new((1920.0, 1080.0));
        for spread in [0.0, 255.0] {
            let p = PlayerView {
                aim_spread_scale: spread,
                ..view(&ammo, &[])
            };
            let mut out = Vec::new();
            crosshair(&def, &p, false, &v, &mut out);
            assert_eq!(out.len(), 4, "four arms, no centre image");
            let (cx, cy) = (960.0, 540.0);
            let top = &out[0].verts;
            assert!(top[2][1] <= cy && top[3][1] <= cy, "top arm below centre");
            let right = &out[1].verts;
            assert!(right[0][0] >= cx, "right arm left of centre");
            for q in &out {
                for [x, y] in q.verts {
                    assert!((0.0..=1920.0).contains(&x) && (0.0..=1080.0).contains(&y));
                }
            }
        }
    }

    #[test]
    fn crosshair_hides_at_full_sight() {
        let ammo = [0i16; 64];
        let p = PlayerView {
            ads_frac: 1.0,
            ..view(&ammo, &[])
        };
        let mut out = Vec::new();
        crosshair(
            &carbine(),
            &p,
            false,
            &Virtual::new((640.0, 480.0)),
            &mut out,
        );
        assert!(out.is_empty());
    }

    #[test]
    fn a_prone_raise_shrinks_by_the_in_frac() {
        let def = WeaponDef {
            aim_down_sight: true,
            ads_crosshair_in_frac: 0.5,
            ads_crosshair_out_frac: 0.2,
            ..carbine()
        };
        let mut sight = SightDirection::default();
        // Prone never sets pm_flags 0x80; only the fraction leaving 0 counts.
        assert!(!sight.step(Some(&def), 0.0));
        assert!(sight.step(Some(&def), 0.6));
        assert!(sight.step(Some(&def), 0.8), "held while the sight moves");
        let ammo = [0i16; 64];
        let p = PlayerView {
            eflags: EF_PRONE,
            ads_frac: 0.8,
            ..view(&ammo, &[])
        };
        let v = Virtual::new((640.0, 480.0));
        let side = |raising: bool| {
            let mut out = Vec::new();
            crosshair(&def, &p, raising, &v, &mut out);
            out[0].verts[1][0] - out[0].verts[0][0]
        };
        // 0.3 into the in-frac's 0.5 tail shrinks it to 0.7; 0.8 is not yet
        // inside the out-frac's 0.2 tail.
        assert!(
            close(side(true), def.reticle_side_size * 0.7),
            "{}",
            side(true)
        );
        assert!(close(side(false), def.reticle_side_size));

        // Leaving 1 downward clears it; a weapon without a sight holds it.
        assert!(sight.step(Some(&def), 1.0));
        assert!(!sight.step(Some(&def), 0.9));
        assert!(!sight.step(None, 0.0));
        assert!(!sight.step(None, 0.5));
    }

    #[test]
    fn a_mounted_gun_draws_no_weapon_crosshair() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let def = carbine();
        let arms = |eflags: i32| {
            let p = PlayerView {
                eflags,
                weapon: Some(&def),
                name_weapon: Some(&def),
                ammo_weapon: Some(&def),
                ..view(&ammo, &[])
            };
            let mut out = Vec::new();
            PlayerHud::default().build(&p, &cx, 0, &Virtual::new((640.0, 480.0)), &mut out);
            out.iter()
                .filter(|q| Some(&*q.texture) == def.reticle_side.as_deref())
                .count()
        };
        assert_eq!(arms(0), 4);
        assert_eq!(arms(0xC000), 0);
    }

    #[test]
    fn draw_toggles_split_the_crosshair_from_the_status_hud() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let def = carbine();
        let p = PlayerView {
            weapon: Some(&def),
            name_weapon: Some(&def),
            ammo_weapon: Some(&def),
            ..view(&ammo, &[])
        };
        let draw = |crosshair: bool, status: bool| {
            let cx = Context {
                weapons: &[],
                configstrings: &cs,
                cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
                loc: &Localized::default(),
                fonts: &fonts,
                menu: &menu,
                cvar: &|_| None,
                entity_origin: &origin,
                bound_key: &|_| None,
                draw: super::super::DrawToggles {
                    crosshair,
                    status,
                    alpha: 1.0,
                    ..Default::default()
                },
                scope: Default::default(),
            };
            let mut out = Vec::new();
            PlayerHud::default().build(&p, &cx, 0, &Virtual::new((640.0, 480.0)), &mut out);
            let arms = out
                .iter()
                .filter(|q| Some(&*q.texture) == def.reticle_side.as_deref())
                .count();
            (arms, out.len() - arms)
        };
        let (arms, rest) = draw(true, true);
        assert_eq!(arms, 4);
        assert!(rest > 0);
        assert_eq!(draw(false, true), (0, rest));
        assert_eq!(draw(true, false), (4, 0));
    }

    #[test]
    fn a_raised_scope_draws_the_overlay_under_the_hud() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let def = WeaponDef {
            aim_down_sight: true,
            ads_zoom_in_frac: 0.05,
            ads_zoom_out_frac: 0.05,
            ads_overlay_shader: Some("ui/assets/reticle_circle_quarter".into()),
            ads_overlay_reticle: vcod_common::weapon::OverlayReticle::Springfield,
            ads_overlay_width: 220.0,
            ads_overlay_height: 220.0,
            ..carbine()
        };
        let p = PlayerView {
            weapon: Some(&def),
            name_weapon: Some(&def),
            ammo_weapon: Some(&def),
            ads_frac: 1.0,
            ..view(&ammo, &[])
        };
        let mut hud = PlayerHud::default();
        let hit = |event| DamageFeedback {
            event,
            count: 10,
            ..Default::default()
        };
        hud.damage.hit(hit(0), [0.0; 3], 0);
        hud.damage.hit(hit(1), [0.0; 3], 0);
        let mut out = Vec::new();
        hud.build(&p, &cx, 0, &Virtual::new((640.0, 480.0)), &mut out);
        assert_eq!(&*out[0].texture, "ui/assets/reticle_circle_quarter");
        let has = |t: &str| out.iter().any(|q| *q.texture == *t);
        assert!(has("hudSoftLineH"));
        assert!(has("gfx/hud/hud@health_back.tga"));
        assert!(!has("gfx/reticle/side_skinny.tga"), "no crosshair");
        assert!(!has("hudHitDirection"), "no damage icon in the scope");
    }

    #[test]
    fn a_mounted_gun_draws_its_own_reticle_on_the_centre() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let mg = WeaponDef {
            reticle_center: Some("gfx/reticle/mg42_cross.tga".into()),
            reticle_center_size: 32.0,
            ..Default::default()
        };
        let reticles = |eflags: i32, turret: Option<&WeaponDef>| {
            let p = PlayerView {
                eflags,
                turret,
                ..view(&ammo, &[])
            };
            let mut out = Vec::new();
            PlayerHud::default().build(&p, &cx, 0, &Virtual::new((1920.0, 1080.0)), &mut out);
            out.into_iter()
                .filter(|q| Some(&*q.texture) == mg.reticle_center.as_deref())
                .collect::<Vec<_>>()
        };
        let drawn = reticles(0xC000, Some(&mg));
        let [q] = drawn.as_slice() else {
            panic!("{} reticles", drawn.len());
        };
        // 32 virtual units at 1080/480, centred on 960x540.
        assert_eq!(q.verts[0], [924.0, 504.0]);
        assert_eq!(q.verts[2], [996.0, 576.0]);
        assert!(reticles(0, Some(&mg)).is_empty(), "not mounted");
        assert!(reticles(0xC000, None).is_empty(), "no gun def");
    }

    #[test]
    fn crosshair_arms_fade_with_the_spread_down_to_the_floor() {
        assert_eq!(arm_alpha(0.0, 1.0), 1.0);
        assert!(close(arm_alpha(51.0, 1.0), 0.8));
        assert_eq!(arm_alpha(255.0, 1.0), CROSSHAIR_ALPHA_MIN);
        assert_eq!(arm_alpha(0.0, 0.5), CROSSHAIR_ALPHA_MIN, "a scope's fade");
        let ammo = [0i16; 64];
        let p = PlayerView {
            aim_spread_scale: 255.0,
            ..view(&ammo, &[])
        };
        let mut out = Vec::new();
        crosshair(
            &carbine(),
            &p,
            false,
            &Virtual::new((640.0, 480.0)),
            &mut out,
        );
        assert!(out.iter().all(|q| q.rgba[3] == CROSSHAIR_ALPHA_MIN));
    }

    /// What `menu` paints for `p` on a 640 by 480 window.
    fn painted(p: &PlayerView, menu: &HudMenu) -> Vec<HudQuad> {
        painted_in(p, menu, &test_fonts(), &Virtual::new((640.0, 480.0)))
    }

    fn painted_in(p: &PlayerView, menu: &HudMenu, fonts: &UiFonts, v: &Virtual) -> Vec<HudQuad> {
        let cs = vec![String::new(); 2048];
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts,
            menu,
            cvar: &|_| None,
            entity_origin: &|_| None,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let mut out = Vec::new();
        PlayerHud::default().build(p, &cx, 10_000, v, &mut out);
        out
    }

    /// BraXi's zombies: the stance and the health at the lower left, a compass of pointers alone
    /// and no weapon name.
    #[test]
    fn a_mods_file_places_colours_and_leaves_out_the_owner_draws() {
        let art = |n: &str| format!(r#"background "gfx/hud/hud@{n}.tga""#);
        let file = menu(&format!(
            "itemDef {{ visible 1 rect 8 415 50 40 forecolor 0 1 0 1 ownerdraw 20 }}
             itemDef {{ visible 1 rect 22 461 100 10 forecolor 0 .5 1 .5 {} ownerdraw 89 }}
             itemDef {{ visible 0 rect 8 460 12 12 {} ownerdraw 91 }}
             itemDef {{ visible 1 rect 50 415 96 40 {} ownerdraw 6 }}
             itemDef {{ visible 1 rect 70 440 55 40 textscale .5 forecolor 1 0 0 1 ownerdraw 5 }}",
            art("health_bar"),
            art("health_cross"),
            art("ammocounterback"),
        ));
        let def = carbine();
        let ammo = [0i16; 64];
        let p = PlayerView {
            health: 50,
            weapon: Some(&def),
            name_weapon: Some(&def),
            ammo_weapon: Some(&def),
            ..view(&ammo, &[])
        };
        let quads = painted(&p, &file);
        let of = |t: &str| -> Vec<_> { quads.iter().filter(|q| *q.texture == *t).collect() };
        let rect = |q: &HudQuad| [q.verts[0], q.verts[2]];
        let stance = of("hudStanceStand");
        assert_eq!(rect(stance[0]), [[8.0, 415.0], [58.0, 455.0]]);
        assert_eq!(stance[0].rgba, [0.0, 1.0, 0.0, 1.0]);
        let bar = of("gfx/hud/hud@health_bar.tga");
        assert_eq!(rect(bar[0]), [[22.0, 461.0], [72.0, 471.0]], "half of it");
        assert!(close(bar[0].rgba[1], 0.65) && bar[0].rgba[3] == 0.5);
        let back = of("gfx/hud/hud@ammocounterback.tga");
        assert_eq!(rect(back[0]), [[50.0, 415.0], [146.0, 455.0]]);
        // Style 0 has no shadow; the clip starts at the rect's left, on its top.
        let text = of("fonts/test");
        assert_eq!(text[0].verts[3], [70.0, 440.0]);
        assert_eq!(text[0].rgba, [1.0, 0.0, 0.0, 1.0]);
        for gone in ["health_cross", "weaponnameback", "compassback"] {
            assert!(of(&format!("gfx/hud/hud@{gone}.tga")).is_empty(), "{gone}");
        }
    }

    #[test]
    fn compass_draws_in_the_menu_item_order() {
        let ammo = [0i16; 64];
        let out = painted(&view(&ammo, &[]), &stock_menu(false));
        let order: Vec<&str> = out.iter().map(|q| &*q.texture).collect();
        let order: Vec<&str> = order
            .into_iter()
            .filter(|t| t.contains("@compass"))
            .collect();
        assert_eq!(
            order,
            [
                "gfx/hud/hud@compassback.tga",
                "gfx/hud/hud@compasshighlight.tga",
                "gfx/hud/hud@compassface.tga",
                "gfx/hud/hud@compass_arrow.tga",
            ]
        );
    }

    /// 0x30031d50, 0x30031e20 and 0x30031f70.
    #[test]
    fn a_tank_draws_its_body_turret_and_taken_seats() {
        let ammo = [0i16; 64];
        let p = PlayerView {
            view_yaw: 90.0,
            uo: Some(UoView {
                seat: Some(uo::Seat {
                    pos: 1,
                    kind: 2,
                    vehicle_kind: 2,
                    body_yaw: 90.0,
                    turret_yaw: Some(0.0),
                    seats_taken: 0b10,
                }),
                ..UoView::default()
            }),
            ..view(&ammo, &[])
        };
        let mut out = painted(&p, &stock_menu(true));
        assert!(out.iter().all(|q| !q.texture.starts_with("hudStance")));
        out.retain(|q| q.verts[2][0] <= 200.0 && !q.texture.contains("compass"));
        let names: Vec<_> = out.iter().map(|q| &*q.texture).collect();
        assert_eq!(
            names,
            [
                "gfx/hud/hud@tankbody.tga",
                "gfx/hud/hud@tankbarrel.tga",
                "gfx/hud/hud@tank_maingun.tga"
            ]
        );
        // Facing along the body: upright about the stance slot's centre.
        assert_eq!(out[0].verts[0], [100.0, 434.375]);
        // A turret 90 degrees right of the view turns clockwise on screen by
        // the view's yaw less its own: its top points right.
        let top = out[1].verts[1];
        assert!(close(top[0], 150.0) && close(top[1], 434.375), "{top:?}");
    }

    #[test]
    fn the_stance_flash_fades_over_a_second_from_each_change() {
        let mut f = StanceFlash::default();
        let close_to = |a: Option<f32>, b: f32| a.is_some_and(|a| close(a, b));
        // The first stance seen is a change.
        assert!(close_to(f.step((false, false), 10_000), 0.8));
        assert!(close_to(f.step((false, false), 10_500), 0.4));
        assert_eq!(f.step((false, false), 11_000), None);
        // Crouching restarts it; going prone from there again.
        assert!(close_to(f.step((false, true), 20_000), 0.8));
        assert!(close_to(f.step((true, true), 20_250), 0.8));
        assert!(close_to(f.step((true, true), 20_500), 0.6));
        // A clock that ran backward restarts it too.
        assert!(close_to(f.step((true, true), 5_000), 0.8));
    }

    #[test]
    fn stance_hints_show_for_three_seconds_fading_over_the_last() {
        let mut f = StanceFlash::default();
        f.step((false, false), 10_000);
        assert_eq!(f.hint_alpha(10_000), Some(1.0));
        assert_eq!(f.hint_alpha(11_999), Some(1.0));
        assert!(f.hint_alpha(12_500).is_some_and(|a| close(a, 0.5)));
        assert_eq!(f.hint_alpha(13_000), None);
    }

    #[test]
    fn stance_hints_name_the_first_bound_command_of_each_move() {
        let mut loc = Localized::default();
        loc.parse_into(
            "cgame",
            "REFERENCE STANCEHINT_JUMP\nLANG_ENGLISH \"Press [%s] to jump\"\n\
             REFERENCE STANCEHINT_STAND\nLANG_ENGLISH \"Press [%s] to stand\"\n\
             REFERENCE STANCEHINT_CROUCH\nLANG_ENGLISH \"Press [%s] to crouch\"\n\
             REFERENCE STANCEHINT_PRONE\nLANG_ENGLISH \"Press [%s] to go prone\"\n",
            "english",
        );
        // The stock binds.
        let stock = |cmd: &str| {
            let key = match cmd {
                "+gostand" => "SPACE",
                "gocrouch" => "C",
                "goprone" => "CTRL",
                _ => return None,
            };
            Some(key.to_string())
        };
        assert_eq!(
            stance_hint_lines((false, false), &stock, &loc),
            [
                "Press [SPACE] to jump",
                "Press [C] to crouch",
                "Press [CTRL] to go prone"
            ]
        );
        assert_eq!(
            stance_hint_lines((false, true), &stock, &loc),
            ["Press [SPACE] to stand", "Press [CTRL] to go prone"]
        );
        assert_eq!(
            stance_hint_lines((true, false), &stock, &loc),
            ["Press [SPACE] to stand", "Press [C] to crouch"]
        );
        // A later command in a row stands in for an unbound first one.
        let moveup = |cmd: &str| (cmd == "+moveup").then(|| "U".to_string());
        assert_eq!(
            stance_hint_lines((true, false), &moveup, &loc),
            ["Press [U] to crouch"]
        );
    }

    /// The test font's line is 6.3 units high.
    #[test]
    fn stance_hints_step_by_whole_lines_and_sit_35_higher_on_uo() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &[],
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| Some("K".into()),
            draw: Default::default(),
            scope: Default::default(),
        };
        let item = stance_item();
        let baselines = |bits: (bool, bool), uo: bool, h: f32| {
            let mut out = Vec::new();
            let v = Virtual::new((h * 4.0 / 3.0, h));
            stance_hints(bits, uo, &cx, &item, 1.0, &v, &mut out);
            let mut y: Vec<f32> = out
                .iter()
                .filter(|q| q.rgba == [1.0; 4])
                .map(|q| q.verts[2][1] * 480.0 / h)
                .collect();
            y.dedup();
            y
        };
        let near = |a: Vec<f32>, b: &[f32]| {
            assert_eq!(a.len(), b.len(), "{a:?}");
            assert!(a.iter().zip(b).all(|(a, b)| close(*a, *b)), "{a:?} {b:?}");
        };
        for h in [480.0, 600.0, 1080.0] {
            near(baselines((false, true), false, h), &[452.875, 460.375]);
            near(baselines((false, true), true, h), &[417.875, 425.375]);
            let standing = [413.375, 420.875, 428.375];
            near(baselines((false, false), true, h), &standing);
        }
    }

    #[test]
    fn the_prone_blocked_notice_blinks_for_a_second_and_a_half() {
        let mut b = ProneBlocked::default();
        assert_eq!(b.step(false, false, 1_000), None);
        // Armed when the flag is seen; held flags do not re-arm it early.
        assert!(b.step(true, false, 2_000).is_some_and(|a| close(a, 0.0)));
        assert!(b.step(true, false, 2_250).is_some_and(|a| close(a, 1.0)));
        assert!(b.step(false, false, 2_500).is_some_and(|a| close(a, 0.0)));
        assert_eq!(b.step(false, false, 3_500), None);
        assert!(
            b.step(true, false, 3_600).is_some(),
            "re-armed once it ran out"
        );
    }

    /// 0x3002f09e.
    #[test]
    fn a_uo_death_ends_the_prone_blocked_notice() {
        let mut b = ProneBlocked::default();
        assert!(b.step(true, false, 2_000).is_some());
        assert_eq!(b.step(false, true, 2_300), None);
        assert_eq!(b.step(true, true, 2_400), None);
        assert_eq!(b.until, -1);
        let alpha = b.step(true, false, 2_500).expect("armed again");
        assert!(close(alpha, 0.0));
        assert_eq!(b.until, 4_000);
    }

    #[test]
    fn the_weapon_name_shows_for_1800_ms_from_each_stamp() {
        assert_eq!(fade_color_alpha(None, 1800, 5_000), None);
        assert_eq!(fade_color_alpha(Some(1_000), 1800, 1_000), Some(1.0));
        assert_eq!(fade_color_alpha(Some(1_000), 1800, 2_700), Some(1.0));
        assert!(fade_color_alpha(Some(1_000), 1800, 2_750).is_some_and(|a| close(a, 0.5)));
        assert_eq!(fade_color_alpha(Some(1_000), 1800, 2_800), None);

        let mut w = WeaponNameFade::default();
        // The first playerstate is a spawn.
        assert_eq!(w.step((0, 1), 10_000), Some(1.0));
        assert_eq!(w.step((0, 1), 12_000), None);
        w.select();
        assert_eq!(w.step((0, 1), 13_000), Some(1.0));
        assert_eq!(w.step((0, 1), 15_000), None);
        // A respawn, and a new followed client.
        assert_eq!(w.step((0, 2), 16_000), Some(1.0));
        assert_eq!(w.step((3, 2), 20_000), Some(1.0));
    }

    /// On the HUD's own clock: gated on another one than the stamp's, the binds
    /// refuse forever.
    #[test]
    fn the_cycle_delay_counts_from_the_name_stamp() {
        let mut w = WeaponNameFade::default();
        assert!(w.cycle_allowed(500), "never stamped");
        w.step((0, 1), 100_000);
        assert!(w.cycle_allowed(0), "a stamp on a server clock past ours");
        assert!(!w.cycle_allowed(500));
        w.step((0, 1), 100_499);
        assert!(!w.cycle_allowed(500));
        w.step((0, 1), 100_500);
        assert!(w.cycle_allowed(500));
        w.select();
        assert!(!w.cycle_allowed(500), "stamped by the pending select");
        assert!(w.cycle_allowed(0));
    }

    #[test]
    fn a_faded_weapon_name_drops_name_and_backdrop_but_not_the_ammo() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let def = carbine();
        let p = PlayerView {
            weapon: Some(&def),
            name_weapon: Some(&def),
            ammo_weapon: Some(&def),
            ..view(&ammo, &[])
        };
        let mut hud = PlayerHud::default();
        let has = |out: &[HudQuad], t: &str| out.iter().any(|q| *q.texture == *t);
        let mut out = Vec::new();
        hud.build(&p, &cx, 10_000, &Virtual::new((640.0, 480.0)), &mut out);
        let at = |t: &str| out.iter().find(|q| *q.texture == *t).map(|q| q.verts[0][0]);
        // 18 letters of 7.2 units: 129 whole ones.
        assert_eq!(
            at("gfx/hud/hud@weaponnameback.tga"),
            Some(562.5 - 129.0 - 36.0)
        );
        // The name's first shadow, a unit right of its glyph.
        assert_eq!(at("fonts/test"), Some(562.5 - 129.0 - 28.0 + 1.0));
        out.clear();
        hud.build(&p, &cx, 12_000, &Virtual::new((640.0, 480.0)), &mut out);
        assert!(!has(&out, "gfx/hud/hud@weaponnameback.tga"));
        assert!(has(&out, "gfx/hud/hud@ammocounterback.tga"));
    }

    #[test]
    fn hud_text_draws_in_the_font_of_its_size_on_the_window() {
        let named = |name: &str| Font {
            page: name.into(),
            pages: vec![name.into()],
            ..crate::hud::hudelem::tests::test_font()
        };
        let fonts = UiFonts {
            small: named("small"),
            big: named("big"),
            ..test_fonts()
        };
        let def = carbine();
        let ammo = [0i16; 64];
        let p = PlayerView {
            weapon: Some(&def),
            name_weapon: Some(&def),
            ammo_weapon: Some(&def),
            ..view(&ammo, &[])
        };
        // The name at 0.3 and the ammo at 0.21 of the lines over 480.
        for (h, name, count) in [
            (480.0, "fonts/test", "small"),
            (600.0, "fonts/test", "fonts/test"),
            (720.0, "big", "fonts/test"),
        ] {
            let v = Virtual::new((h * 4.0 / 3.0, h));
            let quads = painted_in(&p, &stock_menu(false), &fonts, &v);
            let at = |x: f32| {
                let texts = quads.iter().filter(|q| q.rgba == WHITE);
                let mut on = texts.filter(|q| {
                    let [qx, qy] = q.verts[3].map(|c| c * 480.0 / h);
                    (qx - x).abs() < 1.0 && (440.0..450.0).contains(&qy)
                });
                on.next().expect("a glyph").texture.to_string()
            };
            assert_eq!(at(562.5 - 129.0 - 28.0), name, "the name at {h}");
            assert_eq!(at(570.0), count, "the ammo at {h}");
        }
    }

    /// A climber, or a respawn with nothing raised yet (0x30023be0,
    /// 0x30025ab0).
    #[test]
    fn empty_hands_name_the_selection_and_draw_no_ammo() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let def = WeaponDef {
            mode_icon: Some("gfx/hud/hud@weaponmode_full.tga".into()),
            ..carbine()
        };
        let p = PlayerView {
            name_weapon: Some(&def),
            ammo_weapon: Some(&def),
            ..view(&ammo, &[])
        };
        let has = |out: &[HudQuad], t: &str| out.iter().any(|q| *q.texture == *t);
        let mut out = Vec::new();
        let mut hud = PlayerHud::default();
        hud.build(&p, &cx, 10_000, &Virtual::new((640.0, 480.0)), &mut out);
        assert!(has(&out, "gfx/hud/hud@weaponnameback.tga"));
        assert!(has(&out, "gfx/hud/hud@weaponmode_full.tga"), "while fading");
        assert!(!has(&out, "gfx/hud/hud@ammocounterback.tga"));
        out.clear();
        hud.build(&p, &cx, 12_000, &Virtual::new((640.0, 480.0)), &mut out);
        assert!(out.is_empty() || !has(&out, "gfx/hud/hud@weaponmode_full.tga"));
    }

    #[test]
    fn the_compass_spring_swings_past_and_settles() {
        let mut s = CompassSpring::default();
        // The first step snaps.
        assert_eq!(s.step(0.0, 10_000), 0.0);
        // A 90-degree turn: the face lags, then overshoots, then settles.
        let mut yaws = Vec::new();
        for t in (10_016..=14_000).step_by(16) {
            yaws.push(angle_sub(s.step(90.0, t), 0.0));
        }
        assert!(yaws[0] < 1.0, "lags the view: {}", yaws[0]);
        let peak = yaws.iter().copied().fold(f32::MIN, f32::max);
        assert!(peak > 90.5, "overshoots: {peak}");
        assert_eq!(
            *yaws.last().unwrap(),
            angle_mod(90.0),
            "settles on the view"
        );
        // A gap over 500 ms snaps it.
        assert_eq!(s.step(200.0, 14_600), angle_mod(200.0));
        // Within the window, a split frame steps as one: 5 ms at a time.
        let mut a = CompassSpring::default();
        let mut b = CompassSpring::default();
        a.step(0.0, 0);
        b.step(0.0, 0);
        a.step(45.0, 10);
        assert_eq!(a.step(45.0, 30), {
            b.step(45.0, 15);
            b.step(45.0, 30)
        });
    }

    #[test]
    fn the_compass_spring_turns_the_short_way_round() {
        let mut s = CompassSpring::default();
        s.step(350.0, 0);
        let y = s.step(10.0, 100);
        assert!(!(10.0..=350.0).contains(&y), "went the long way: {y}");
    }

    #[test]
    fn damage_icons_jitter_within_ten_degrees() {
        let mut d = DamageIndicators::default();
        d.hit(DamageFeedback::default(), [0.0; 3], 0);
        let mut seen = Vec::new();
        for event in 1..=8 {
            d.hit(
                DamageFeedback {
                    event,
                    yaw: 64,
                    pitch: 0,
                    count: 10,
                },
                [0.0; 3],
                event,
            );
        }
        for (_, yaw) in d.live(10) {
            assert!((yaw - 64.0 / 255.0 * 360.0).abs() <= 10.0, "{yaw}");
            seen.push(yaw);
        }
        assert_eq!(seen.len(), 8);
        assert!(seen.iter().any(|&y| y != seen[0]), "not jittered");
    }

    #[test]
    fn the_stance_icon_reads_pm_flags_and_the_flash_sits_on_it() {
        let v = Virtual::new((640.0, 480.0));
        let mut out = Vec::new();
        let item = stance_item();
        stance((true, true), Some(0.5), &item, 1.0, &v, &mut out);
        assert_eq!(&*out[0].texture, "hudStanceProne");
        assert_eq!(&*out[1].texture, "hudStanceFlash");
        assert_eq!(out[1].rgba, [1.0, 1.0, 0.3, 0.5]);
        assert_eq!(out[0].verts, out[1].verts);
        out.clear();
        stance((false, true), None, &item, 1.0, &v, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(&*out[0].texture, "hudStanceCrouch");
    }

    #[test]
    fn a_select_fire_gun_shows_its_mode_icon_beside_the_ammo() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let icons = |def: &WeaponDef| {
            let p = PlayerView {
                weapon: Some(def),
                name_weapon: Some(def),
                ammo_weapon: Some(def),
                ..view(&ammo, &[])
            };
            let mut out = Vec::new();
            PlayerHud::default().build(&p, &cx, 0, &Virtual::new((640.0, 480.0)), &mut out);
            out.into_iter()
                .filter(|q| q.texture.contains("weaponmode"))
                .collect::<Vec<_>>()
        };
        let thompson = WeaponDef {
            mode_icon: Some("gfx/hud/hud@weaponmode_full.tga".into()),
            ..carbine()
        };
        let drawn = icons(&thompson);
        let [q] = drawn.as_slice() else {
            panic!("{} icons", drawn.len());
        };
        assert_eq!(q.verts[0], [537.5, 430.375]);
        assert_eq!(q.verts[2], [557.5, 450.375]);
        assert!(icons(&carbine()).is_empty());
    }

    /// UO's ammo 0x30030c60, its back 0x3002eb90 and the name 0x3002ec10.
    #[test]
    fn a_uo_gunner_loses_the_ammo_and_keeps_the_weapon_name() {
        let def = carbine();
        let ammo = [0i16; 64];
        let shown = |uo: Option<UoView>, eflags: i32| {
            let p = PlayerView {
                weapon: Some(&def),
                name_weapon: Some(&def),
                ammo_weapon: Some(&def),
                eflags,
                uo,
                ..view(&ammo, &[])
            };
            let out = painted(&p, &stock_menu(p.uo.is_some()));
            let has = |n: &str| {
                let art = format!("gfx/hud/hud@{n}.tga");
                out.iter().any(|q| *q.texture == *art)
            };
            (has("ammocounterback"), has("weaponnameback"))
        };
        let tank = UoView {
            seat: Some(uo::Seat {
                pos: 1,
                kind: 2,
                vehicle_kind: 2,
                body_yaw: 0.0,
                turret_yaw: None,
                seats_taken: 0,
            }),
            ..UoView::default()
        };
        let uo = || Some(UoView::default());
        assert_eq!(shown(uo(), 0), (true, true), "on foot");
        assert_eq!(shown(uo(), EF_MOUNTED), (false, true), "on a mounted gun");
        assert_eq!(shown(Some(tank), 0), (false, false), "in a tank");
        assert_eq!(shown(None, EF_MOUNTED), (true, true), "1.1 has no test");
    }

    #[test]
    fn a_dead_view_keeps_the_hud_but_not_the_crosshair() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let def = carbine();
        let p = PlayerView {
            weapon: Some(&def),
            name_weapon: Some(&def),
            ammo_weapon: Some(&def),
            alive: false,
            ..view(&ammo, &[])
        };
        let mut out = Vec::new();
        PlayerHud::default().build(&p, &cx, 0, &Virtual::new((640.0, 480.0)), &mut out);
        let has = |t: &str| out.iter().any(|q| *q.texture == *t);
        assert!(has("gfx/hud/hud@health_back.tga"));
        assert!(!has("gfx/reticle/side_skinny.tga"));
    }

    #[test]
    fn health_bar_is_the_health_share() {
        assert_eq!(health_fraction(50, 100), 0.5);
        assert_eq!(health_fraction(100, 100), 1.0);
        assert_eq!(health_fraction(130, 100), 1.0);
        assert_eq!(health_fraction(-5, 100), 0.0);
        assert_eq!(health_fraction(50, 0), 0.0);

        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let p = PlayerView {
            health: 50,
            ..view(&ammo, &[])
        };
        let mut out = Vec::new();
        PlayerHud::default().build(&p, &cx, 0, &Virtual::new((640.0, 480.0)), &mut out);
        let bar = out
            .iter()
            .find(|q| *q.texture == *"gfx/hud/hud@health_bar.tga")
            .expect("health bar");
        assert!(close(bar.verts[1][0] - bar.verts[0][0], 64.0));
        assert!(close(bar.uvs[1][0], 0.5), "cropped, not squeezed");
    }

    #[test]
    fn a_north_yaw_of_nan_draws_the_compass_as_none_does() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let compass = |north: &str| {
            let mut cs = vec![String::new(); 2048];
            cs[CS_NORTHYAW] = north.into();
            let cx = Context {
                weapons: &[],
                configstrings: &cs,
                cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
                loc: &Localized::default(),
                fonts: &fonts,
                menu: &menu,
                cvar: &|_| None,
                entity_origin: &|_| None,
                bound_key: &|_| None,
                draw: Default::default(),
                scope: Default::default(),
            };
            let p = PlayerView {
                view_yaw: 90.0,
                ..view(&ammo, &[])
            };
            let mut out = Vec::new();
            PlayerHud::default().build(&p, &cx, 1000, &Virtual::new((640.0, 480.0)), &mut out);
            out.iter().map(|q| q.verts).collect::<Vec<_>>()
        };
        assert_ne!(compass("45"), compass("0"));
        assert_eq!(compass("nan"), compass("0"));
    }

    #[test]
    fn a_wide_window_moves_the_side_pieces_to_its_edges() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let ammo = [0i16; 64];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &Localized::default(),
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let def = carbine();
        let p = PlayerView {
            weapon: Some(&def),
            ..view(&ammo, &[])
        };
        let span = |v: Virtual, texture: &str| {
            let mut out = Vec::new();
            PlayerHud::default().build(&p, &cx, 0, &v, &mut out);
            let q = out.iter().find(|q| *q.texture == *texture).expect(texture);
            let xs = q.verts.map(|[x, _]| x);
            (
                xs.iter().copied().fold(f32::MAX, f32::min),
                xs.iter().copied().fold(f32::MIN, f32::max),
            )
        };
        let wide = Virtual::new((2520.0, 1080.0));
        // The compass from -25 on the grid, as far past the window's left
        // as retail's is past a 4:3 screen's.
        let compass = "gfx/hud/hud@compasshighlight.tga";
        assert!(close(span(wide, compass).0, -25.0 * 2.25));
        assert!(close(span(wide, "hudStanceStand").0, 100.0 * 2.25));
        let (_, r) = span(wide, "gfx/hud/hud@health_back.tga");
        assert!(r > 1980.0, "{r}");
        let (_, r) = span(wide, "gfx/hud/hud@ammocounterback.tga");
        assert!(close(r, 2520.0 - 2.5 * 2.25), "{r}");
        let boxed = wide.boxed();
        assert!(close(span(boxed, compass).0, 540.0 - 25.0 * 2.25));
        assert!(span(boxed, "gfx/hud/hud@health_back.tga").1 <= 1980.0);
    }

    #[test]
    fn objective_due_north_of_a_player_facing_east_sits_left() {
        // World yaw 0 is +x (east here) and 90 is +y (north).
        let (x, y) = compass_offset(0.0, [0.0; 3], [0.0, 512.0, 0.0]);
        // Half the 1024-unit range: half the 43.75 radius.
        assert!(close(x, -21.875) && close(y, 0.0), "{x} {y}");
        let (x, y) = compass_offset(90.0, [0.0; 3], [0.0, 4096.0, 0.0]);
        assert!(close(x, 0.0) && close(y, -43.75), "{x} {y}");
    }

    /// 0x3002fe70.
    #[test]
    fn a_seated_uo_objective_pointer_measures_from_the_vehicle() {
        let layout = &vcod_common::net::protocol::CS_LAYOUT_V22;
        let mut cs = vec![String::new(); 2048];
        cs[layout.shaders() + 1] = "objective.tga".into();
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let loc = Localized::default();
        let origin = |_: i32| None;
        let cx = Context {
            weapons: &[],
            configstrings: &cs,
            cs: layout,
            loc: &loc,
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &|_| None,
            draw: Default::default(),
            scope: Default::default(),
        };
        let bits = |v: [f32; 3]| v.map(|f| f.to_bits() as i32);
        let objective = Objective {
            state: 4,
            origin: bits([0.0, 512.0, 100.0]),
            icon: 1,
            ent_num: 0x3ff,
            team_num: 0,
        };
        let ammo = [0i16; 64];
        let icon = |from: Option<[f32; 3]>| {
            let p = PlayerView {
                eye: [0.0, 0.0, 60.0],
                uo: Some(UoView {
                    objective_from: from,
                    ..Default::default()
                }),
                ..view(&ammo, std::slice::from_ref(&objective))
            };
            let mut out = Vec::new();
            let item = UiItem {
                rect: [-25.0, 345.0, 160.0, 160.0],
                ..UiItem::default()
            };
            objectives(&p, &cx, &item, &Virtual::new((640.0, 480.0)), &mut out);
            let q = out.pop().expect("the pointer");
            let c = (q.verts[0][0] + 10.0, q.verts[0][1] + 10.0);
            (q.texture.to_string(), c)
        };
        // On foot: 512 ahead-left of the eye, 40 up.
        let (tex, (x, y)) = icon(None);
        assert_eq!(tex, "objective");
        assert!(close(x, 55.0 - 21.875) && close(y, 425.0), "{x} {y}");
        // Seated in a vehicle 256 along y and 100 below: half the range,
        // and 200 below the objective, so `_up`.
        let (tex, (x, y)) = icon(Some([0.0, 256.0, -100.0]));
        assert_eq!(tex, "objective_up");
        assert!(close(x, 55.0 - 10.9375) && close(y, 425.0), "{x} {y}");
    }

    /// `0x30017250`.
    #[test]
    fn a_hit_flashes_red_for_half_a_second() {
        let ahead = |event: i32| DamageFeedback {
            event,
            yaw: 0,
            pitch: 0,
            count: 100,
        };
        let mut d = DamageIndicators::default();
        d.hit(ahead(1), [0.0; 3], 1_000);
        assert_eq!(d.flash_alpha(1_000), None, "the baseline is no hit");
        d.hit(ahead(2), [0.0; 3], 1_000);
        // count 100 kicks 20 along the view: 20 * left * 0.002 > 5 until
        // 125 ms are left.
        assert!((d.flash_alpha(1_300).unwrap() - 0.7).abs() < 1e-6);
        let late = d.flash_alpha(1_450).unwrap();
        assert!((late - 20.0 * 50.0 * 0.002 * 0.14).abs() < 1e-5, "{late}");
        assert_eq!(d.flash_alpha(1_500), None);

        let mut out = Vec::new();
        d.hit(ahead(3), [0.0; 3], 2_000);
        d.build_flash(2_100, &Virtual::new((640.0, 480.0)), &mut out);
        let q = out.pop().expect("a flash quad");
        assert_eq!(&*q.texture, "white");
        assert_eq!(&q.rgba[..3], &[0.2, 0.0, 0.0]);
        d.clear(false);
        assert!(d.flash_alpha(2_100).is_some());
        d.clear(true);
        assert_eq!(d.flash_alpha(2_100), None);

        // From the side (yaw 64 of 255, about 90 degrees) along a view
        // looking down x: no kick along it.
        d.hit(
            DamageFeedback {
                yaw: 64,
                ..ahead(4)
            },
            [0.0; 3],
            3_000,
        );
        assert!(d.flash_alpha(3_100).unwrap() < 0.05);
    }

    #[test]
    fn damage_icon_only_on_an_event_change() {
        let mut d = DamageIndicators::default();
        let hit = |event: i32, count: i32| DamageFeedback {
            event,
            yaw: 64,
            pitch: 0,
            count,
        };
        // The first playerstate seen is the baseline, not a hit.
        d.hit(hit(3, 20), [0.0; 3], 1_000);
        assert_eq!(d.live(1_000).count(), 0);
        d.hit(hit(4, 20), [0.0; 3], 1_050);
        assert_eq!(d.live(1_100).count(), 1);
        // The same fields again: no new hit.
        d.hit(hit(4, 20), [0.0; 3], 1_100);
        assert_eq!(d.live(1_150).count(), 1);
        // A change with no damage, and damage from nowhere, add nothing.
        d.hit(hit(5, 0), [0.0; 3], 1_200);
        d.hit(
            DamageFeedback {
                event: 6,
                yaw: 255,
                pitch: 255,
                count: 10,
            },
            [0.0; 3],
            1_250,
        );
        assert_eq!(d.live(1_300).count(), 1);
        assert_eq!(d.live(3_100).count(), 0, "gone 2 s after the hit");
    }

    #[test]
    fn damage_from_the_left_points_left() {
        let mut d = DamageIndicators::default();
        d.hit(DamageFeedback::default(), [0.0; 3], 0);
        // Viewer faces yaw 0; the hit travelled along yaw 270 (toward -y),
        // so it came from +y, the viewer's left.
        d.hit(
            DamageFeedback {
                event: 1,
                yaw: 191,
                pitch: 0,
                count: 30,
            },
            [0.0; 3],
            0,
        );
        let mut out = Vec::new();
        d.build(0.0, 100, &Virtual::new((640.0, 480.0)), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(&*out[0].texture, "hudHitDirection");
        let mx = out[0].verts.iter().map(|v| v[0]).sum::<f32>() / 4.0;
        let my = out[0].verts.iter().map(|v| v[1]).sum::<f32>() / 4.0;
        // Up to 10 degrees of jitter either way.
        assert!(mx < 320.0 - 50.0 && (my - 240.0).abs() < 12.0, "{mx} {my}");
    }

    #[test]
    fn damage_icon_art_top_faces_away_from_the_centre() {
        let mut d = DamageIndicators::default();
        d.hit(DamageFeedback::default(), [0.0; 3], 0);
        d.hit(
            DamageFeedback {
                event: 1,
                yaw: 0,
                pitch: 0,
                count: 30,
            },
            [0.0; 3],
            0,
        );
        let mut out = Vec::new();
        d.build(0.0, 100, &Virtual::new((640.0, 480.0)), &mut out);
        let q = &out[0];
        let dist = |i: usize| (q.verts[i][0] - 320.0).hypot(q.verts[i][1] - 240.0);
        // hit_direction's wide end is the art's top row (v = 0).
        for i in 0..4 {
            for j in 0..4 {
                if q.uvs[i][1] < q.uvs[j][1] {
                    assert!(dist(i) > dist(j), "v {:?} vs {:?}", q.uvs[i], q.uvs[j]);
                }
            }
        }
    }

    #[test]
    fn hint_fills_its_placeholder_with_the_use_key() {
        let loc = Localized::default();
        let bound = |c: &str| (c == "+activate").then(|| "F or G".to_string());
        assert_eq!(
            hint_use_key("Press [%S] to pick up", &bound, &loc),
            "Press [F or G] to pick up"
        );
        assert_eq!(
            hint_use_key("Press [%s] to use", &|_| None, &loc),
            "Press [KEY_USE] to use"
        );
        assert_eq!(hint_use_key("no key", &bound, &loc), "no key");
    }

    /// 0x300251f0.
    #[test]
    fn cursor_hints_compose_the_pickup_and_swap_sentences() {
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let mut loc = Localized::default();
        loc.parse_into(
            "cgame",
            r#"
REFERENCE PICKUPNEWWEAPON
LANG_ENGLISH "Hold USE [%s] to pick up the %s"
REFERENCE SWAPWEAPONS
LANG_ENGLISH "Hold USE [%s] to swap"
REFERENCE FOR
LANG_ENGLISH "for"
REFERENCE PICKUPAMMO
LANG_ENGLISH "Press USE [%s] to pickup the %s ammo"
REFERENCE PICKUPHEALTH
LANG_ENGLISH "Press USE [%s] to pickup health"
"#,
            "english",
        );
        loc.parse_into(
            "weapon",
            "REFERENCE KAR\nLANG_ENGLISH \"Kar98k\"\n",
            "english",
        );
        let gun = |name: &str, slot: &str| {
            Some(WeaponDef {
                display_name: name.into(),
                weapon_slot: slot.into(),
                ..Default::default()
            })
        };
        // 1 carbine, 2 kar98k, 3 colt.
        let weapons = vec![
            None,
            gun("WEAPON_M1A1CARBINE", "primary"),
            gun("WEAPON_KAR", "primary"),
            gun("Colt", "pistol"),
        ];
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let key = |cmd: &str| (cmd == "+activate").then(|| "F".to_string());
        let cx = Context {
            weapons: &weapons,
            configstrings: &cs,
            cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
            loc: &loc,
            fonts: &fonts,
            menu: &menu,
            cvar: &|_| None,
            entity_origin: &origin,
            bound_key: &key,
            draw: Default::default(),
            scope: Default::default(),
        };
        let ammo = [0i16; 64];
        let text = |hint: i32, held: usize, slots: [u8; 8], string: i32| {
            let p = PlayerView {
                cursor_hint: hint,
                cursor_hint_string: string,
                weapon_index: held,
                slots,
                ..view(&ammo, &[])
            };
            hint_text(&p, &cx)
        };
        let t = |s: &str| HintText::Text(s.to_string());
        // A free primary slot: the pick-up sentence.
        assert_eq!(
            text(9 + 2, 1, [0, 1, 0, 0, 0, 0, 0, 0], -1),
            t("Hold USE [F] to pick up the Kar98k")
        );
        // Both primaries full, holding one: swap the held one.
        let full = [0, 1, 2, 3, 0, 0, 0, 0];
        assert_eq!(
            text(9 + 1, 2, full, -1),
            t("Hold USE [F] to swap Kar98k for WEAPON_M1A1CARBINE")
        );
        // Holding the pistol: the swap names the slot's weapon.
        assert_eq!(
            text(9 + 2, 3, full, -1),
            t("Hold USE [F] to swap WEAPON_M1A1CARBINE for Kar98k")
        );
        // The same weapon as the one it would swap out: nothing at all.
        assert_eq!(text(9 + 2, 2, full, -1), HintText::Hidden);
        assert_eq!(text(9 + 3, 1, full, -1), HintText::Hidden);
        assert_eq!(
            text(73 + 2, 1, full, 3),
            t("Press USE [F] to pickup the Kar98k ammo")
        );
        assert_eq!(text(7, 1, full, -1), t("Press USE [F] to pickup health"));
        assert_eq!(text(7, 1, full, 0), HintText::Server);
        assert_eq!(text(2, 1, full, -1), HintText::Server);
        // UO numbers its weapons from 11 and health 8, and has room in the
        // satchel slot.
        let uo = |hint: i32, slots: [u8; 8]| {
            let p = PlayerView {
                cursor_hint: hint,
                weapon_index: 1,
                slots,
                uo: Some(Default::default()),
                ..view(&ammo, &[])
            };
            hint_text(&p, &cx)
        };
        assert_eq!(
            uo(10 + 2, [0, 1, 0, 0, 0, 0, 0, 0]),
            t("Hold USE [F] to pick up the Kar98k")
        );
        assert_eq!(uo(8, full), t("Press USE [F] to pickup health"));
        assert_eq!(uo(7, full), HintText::Server);
        assert!(free_slot(6, &full, true) && !free_slot(6, &full, false));
    }

    /// The captured edge is the first lit column, past the art's clear columns
    /// and dark outline.
    #[test]
    fn the_hint_capture_draws_wide_only_an_unowned_weapon() {
        let fixture = include_str!("../../tests/fixtures/retail-client-hint.txt");
        let (fonts, menu) = (test_fonts(), stock_menu(false));
        let cs = vec![String::new(); 2048];
        let origin = |_: i32| None;
        let loc = Localized::default();
        let ammo = [0i16; 64];
        let mut rows = 0;
        for line in fixture.lines().filter(|l| !l.starts_with('#')) {
            let [game, phase, hint, weapon, wide, edge] =
                line.split_whitespace().collect::<Vec<_>>()[..]
            else {
                panic!("{line}")
            };
            let (hint, edge): (i32, f32) = (hint.parse().unwrap(), edge.parse().unwrap());
            let uo = (game == "uo").then(Default::default);
            let hints = if uo.is_some() { &uo::HINTS } else { &HINTS_V1 };
            let w = hints.weapon(hint).or(hints.ammo(hint)).expect(line);
            let mut weapons = vec![None; w + 1];
            weapons[w] = Some(WeaponDef {
                display_name: weapon.into(),
                weapon_slot: if wide == "1" { "primary" } else { "pistol" }.into(),
                wide_list_icon: wide == "1",
                hud_icon: Some(format!("{weapon}_icon")),
                ammo_icon: Some(format!("{weapon}_ammo")),
                ..Default::default()
            });
            let cx = Context {
                weapons: &weapons,
                configstrings: &cs,
                cs: &vcod_common::net::protocol::CS_LAYOUT_V1,
                loc: &loc,
                fonts: &fonts,
                menu: &menu,
                cvar: &|_| None,
                entity_origin: &origin,
                bound_key: &|_| None,
                draw: Default::default(),
                scope: Default::default(),
            };
            let p = PlayerView {
                cursor_hint: hint,
                uo: uo.clone(),
                ..view(&ammo, &[])
            };
            let mut out = Vec::new();
            PlayerHud::default().build(&p, &cx, 0, &Virtual::new((640.0, 480.0)), &mut out);
            let icon = out
                .iter()
                .find(|q| q.texture.starts_with(weapon))
                .unwrap_or_else(|| panic!("{line}"));
            let [left, top] = icon.verts[0];
            let width = icon.verts[1][0] - left;
            // 292 splits the edges analyze.py reads: wide from 280, narrow from 300.
            let want = if edge < 292.0 { 80.0 } else { 40.0 };
            assert_eq!((width, top), (want, 325.0), "{game} {phase}");
            assert!(
                (0.0..4.0).contains(&(edge - left)),
                "{game} {phase}: {left} for {edge}"
            );
            rows += 1;
        }
        assert_eq!(rows, 8);
    }

    #[test]
    fn hint_layouts_number_the_health_hint() {
        for hints in [&HINTS_V1, &uo::HINTS] {
            assert_eq!(
                hints.material(hints.health, &[]).as_deref(),
                Some("hintHealth")
            );
        }
    }

    #[test]
    fn cursor_hint_maps_health_weapons_and_none() {
        let weapons = vec![None, Some(carbine())];
        assert_eq!(
            HINTS_V1.material(7, &weapons).as_deref(),
            Some("hintHealth")
        );
        assert_eq!(
            HINTS_V1.material(2, &weapons).as_deref(),
            Some("hintActivate")
        );
        assert_eq!(HINTS_V1.material(0, &weapons), None);
        assert_eq!(HINTS_V1.material(1, &weapons), None);
        assert_eq!(HINTS_V1.material(255, &weapons), None);
        assert_eq!(
            HINTS_V1.material(9 + 1, &weapons).as_deref(),
            Some("gfx/icons/hud@m1carbine.tga")
        );
        assert_eq!(
            HINTS_V1.material(73 + 1, &weapons).as_deref(),
            Some("gfx/icons/hud@ammo2.tga")
        );
        // A weapon with a blank icon key shows the use hint, one never set
        // up nothing (0x30035c71, 0x30025255).
        let bare = vec![None, None, Some(WeaponDef::default())];
        assert_eq!(
            HINTS_V1.material(9 + 2, &bare).as_deref(),
            Some("hintActivate")
        );
        assert_eq!(
            HINTS_V1.material(73 + 2, &bare).as_deref(),
            Some("hintActivate")
        );
        assert_eq!(HINTS_V1.material(9 + 1, &bare), None);
        assert_eq!(HINTS_V1.material(73 + 1, &bare), None);
        assert_eq!(HINTS_V1.material(9 + 3, &bare), None);
    }
}
