//! The playing client's own first-person weapon: the rig for `ps.weapon`
//! with the hands `ps.viewmodelIndex` names, posed from `ps.weapAnim`.

use super::quake::{Quake, Quakes};
use super::recoil::Recoil;
use crate::fx::sim::TagPose;
use crate::hud::scope;
use crate::renderer::VmDraw;
use crate::viewmodel::{self, ViewWeapon};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use vcod_common::collision::{CONTENTS_WATER, CollisionWorld};
use vcod_common::movetrace::MoveWorld;
use vcod_common::net::msg;
use vcod_common::net::msg::PsField;
use vcod_common::net::protocol::{CS_LAYOUT_V1, Cod1Wire};
use vcod_common::net::snapshot::{Snapshot, ViewOwner};
use vcod_common::pk3::Pk3Fs;
use vcod_common::pmove::aim;
use vcod_common::pmove::predict::Predicted;
use vcod_common::pmove::weapon::{NUM_AMMO, PMF_ADS};
use vcod_common::weapon::{self, SightDirection, ViewAnimClock, WeaponAnim, WeaponDef};
use vcod_common::weapon_table;

/// From the prediction when there is one, else from the newest snapshot.
pub struct ViewPs {
    pub weapon: u8,
    pub viewmodel_index: i32,
    pub weap_anim: i32,
    pub ads_frac: f32,
    /// `leanf`, -1 (left) to 1 (right).
    pub lean: f32,
    pub ammoclip: [i16; NUM_AMMO],
    pub weaponstate: u8,
    pub weapon_time_ms: i32,
    /// On a mounted gun: `eFlags & 0xc000` on the wire.
    pub mounted: bool,
    /// 0x40000 the client's own view, 0x10000 a follow (`play::recoil`), and the sight, 0x20, which
    /// rests a UO bipod weapon on its deployed clip.
    pub pm_flags: i32,
    /// `origin` raised by `viewHeightCurrent`.
    pub eye: Vec3,
    /// Degrees.
    pub prone_direction: f32,
    /// A UO vehicle seat; the caller sets it.
    pub seat: Option<super::seat::Seat>,
}

/// `pm_type` at intermission.
use vcod_common::net::flags::{PM_INTERMISSION, PM_NOCLIP, PMF_OWN_VIEW, PMF_VIEW_BODY};

/// Over the drawn origin. An intermission's view (`CG_CalcViewValues`, cgame 0x300333f2) is
/// `ps.origin` itself, although retail sends a standing `viewHeightCurrent`.
pub fn eye_height(pm_type: i32, view_height: f32) -> f32 {
    if pm_type == PM_INTERMISSION {
        0.0
    } else {
        view_height
    }
}

/// UO's `CG_CalcViewValues` (cgame 0x30041cdc): an eye with water 8 below it draws from the water's
/// top, where a box of 8 dropped from 200 above the eye lands (coduo-diff.md 28). `None`: it stays.
pub fn above_water(p: &Cod1Wire, pm_type: i32, eye: Vec3, world: &CollisionWorld) -> Option<Vec3> {
    if !p.is_uo() || pm_type == PM_NOCLIP || pm_type == PM_INTERMISSION {
        return None;
    }
    let world = MoveWorld::new(world, &[], u32::MAX);
    let low = eye - Vec3::Z * 8.0;
    if world.point_contents(low) & CONTENTS_WATER == 0 {
        return None;
    }
    let half = Vec3::splat(8.0);
    let t = world.box_trace(eye + Vec3::Z * 200.0, low, -half, half, CONTENTS_WATER);
    (t.fraction < 1.0).then_some(t.endpos)
}

impl ViewPs {
    /// `viewmodel_index` comes from the snapshot: prediction does not carry it.
    pub fn from_predicted(pred: &Predicted, viewmodel_index: i32) -> ViewPs {
        ViewPs {
            weapon: pred.ps.weapon,
            viewmodel_index,
            weap_anim: pred.ps.weap_anim,
            ads_frac: pred.ps.weapon_pos_frac,
            lean: pred.ps.lean,
            ammoclip: pred.ps.ammoclip,
            weaponstate: pred.ps.weaponstate,
            weapon_time_ms: pred.ps.weapon_time_ms,
            mounted: pred.ps.mounted.is_some(),
            pm_flags: PMF_OWN_VIEW | if pred.ps.ads_active { PMF_ADS } else { 0 },
            eye: pred.ps.origin + Vec3::Z * pred.ps.view_height(),
            prone_direction: pred.ps.prone_direction,
            seat: None,
        }
    }

    pub fn from_snapshot(p: &Cod1Wire, ps: &msg::PlayerState) -> ViewPs {
        let f = |name: PsField| ps.get_f32(p, name);
        let mut ammoclip = [0; NUM_AMMO];
        ammoclip[..64].copy_from_slice(&ps.arrays.ammoclip);
        ViewPs {
            weapon: ps.get(p, PsField::Weapon) as u8,
            viewmodel_index: ps.get(p, PsField::ViewmodelIndex),
            weap_anim: ps.get(p, PsField::WeapAnim),
            ads_frac: f(PsField::FWeaponPosFrac),
            lean: f(PsField::Leanf),
            ammoclip,
            weaponstate: ps.get(p, PsField::Weaponstate) as u8,
            weapon_time_ms: ps.get(p, PsField::WeaponTime),
            mounted: ps.get(p, PsField::EFlags) & vcod_common::net::flags::EF_MOUNTED != 0,
            pm_flags: ps.get(p, PsField::PmFlags),
            eye: Vec3::new(
                f(PsField::Origin0),
                f(PsField::Origin1),
                f(PsField::Origin2) + f(PsField::ViewHeightCurrent),
            ),
            prone_direction: f(PsField::ProneDirection),
            seat: None,
        }
    }

    /// Whether a UO lmg moves the eye (coduo-movement.md 7.1): not at a mounted gun or in a seat.
    fn holds_lmg(&self, weapons: &[Option<WeaponDef>]) -> bool {
        !self.mounted
            && self.seat.is_none()
            && (weapons.get(usize::from(self.weapon)))
                .is_some_and(|w| w.as_ref().is_some_and(WeaponDef::is_lmg))
    }

    /// `eye` moved forward as the bipod goes down (uo cgame 0x3003fc4a), before the walk's bob.
    pub fn bipod_eye(
        &self,
        weapons: &[Option<WeaponDef>],
        eye: Vec3,
        world: &CollisionWorld,
    ) -> Vec3 {
        if self.ads_frac == 0.0 || !self.holds_lmg(weapons) {
            return eye;
        }
        let reach = self.ads_frac * aim::BIPOD_REACH;
        aim::bipod_point(&MoveWorld::bare(world), eye, self.prone_direction, reach)
    }

    /// How far the gun's draw takes a deployed lmg's eye back along the finished view
    /// (uo cgame 0x300468e2).
    pub fn bipod_back(&self, weapons: &[Option<WeaponDef>]) -> f32 {
        match self.pm_flags & PMF_ADS != 0 && self.holds_lmg(weapons) {
            true => aim::BIPOD_REACH,
            false => 0.0,
        }
    }
}

/// `cg.snap`'s playerstate once `CG_SetNextSnap` (cgame 0x3002ffda) took `next` in: of another
/// player or life it copies the whole, the hudelems with it.
pub fn snap_ps<'a>(p: &Cod1Wire, snap: &'a Snapshot, next: &'a Snapshot) -> &'a msg::PlayerState {
    match ViewOwner::of(p, next).starts_over(ViewOwner::of(p, snap)) {
        true => &next.ps,
        false => &snap.ps,
    }
}

/// `CG_InterpolatePlayerState(0)` (cgame 1.1 0x300291d0, 1.5 0x3002a540, UO 0x300354b0), the
/// playerstate a follower or a demo draws. A pair whose times do not rise is `next`'s as it is
/// (cod11-spectator-follow.md 11.3).
pub fn interpolated_ps(
    p: &Cod1Wire,
    snap: &Snapshot,
    next_snap: &Snapshot,
    time: i32,
) -> msg::PlayerState {
    let next = &next_snap.ps;
    let prev = snap_ps(p, snap, next_snap);
    let span = next_snap.server_time - snap.server_time;
    let mut out = next.clone();
    if span <= 0 {
        return out;
    }
    let since = time.wrapping_sub(snap.server_time.raw());
    let f = f64::from((f64::from(since) / f64::from(span)) as f32);
    let float = |ps: &msg::PlayerState, i: usize| f64::from(f32::from_bits(ps.fields[i] as u32));
    if let Some(i) = PsField::BobCycle.slot(p) {
        let (a, mut b) = (prev.fields[i], next.fields[i]);
        if b < a {
            b += 256;
        }
        out.fields[i] = a + (f64::from(b - a) * f) as i32;
    }
    let lerped = [
        PsField::AimSpreadScale,
        PsField::Origin0,
        PsField::Origin1,
        PsField::Origin2,
        PsField::Velocity0,
        PsField::Velocity1,
        PsField::Velocity2,
        PsField::ViewHeightCurrent,
        PsField::Leanf,
        PsField::FWeaponPosFrac,
    ];
    for i in lerped.into_iter().filter_map(|n| n.slot(p)) {
        let a = float(prev, i);
        out.fields[i] = ((a + (float(next, i) - a) * f) as f32).to_bits() as i32;
    }
    // `LerpAngle` (0x3003c2a0): the short way round, unwrapped.
    for i in PsField::VIEWANGLES.into_iter().filter_map(|n| n.slot(p)) {
        let (a, mut b) = (float(prev, i) as f32, float(next, i) as f32);
        if b - a > 180.0 {
            b -= 360.0;
        }
        if b - a < -180.0 {
            b += 360.0;
        }
        let v = f64::from(a) + (f64::from(b) - f64::from(a)) * f;
        out.fields[i] = (v as f32).to_bits() as i32;
    }
    out
}

/// What a rig is built from: the weapon file and the hands model override.
#[derive(Clone, Debug, PartialEq)]
struct RigKey {
    weapon: String,
    hands: Option<String>,
}

/// The weapon file and hands model `ps` names. `None` for weapon 0 or an index configstring 7
/// (1-based, empty tokens skipped) does not name. Hands index 0 keeps the weapon file's own
/// `handModel`.
fn rig_names(
    configstrings: &[String],
    models: usize,
    weapon: u8,
    viewmodel_index: i32,
) -> Option<(&str, Option<&str>)> {
    let cs = |i: usize| configstrings.get(i).map(String::as_str).unwrap_or("");
    let name = weapon_table::names(cs(7)).nth(usize::from(weapon).checked_sub(1)?)?;
    let hands = usize::try_from(viewmodel_index)
        .ok()
        .filter(|&i| i > 0)
        .map(|i| cs(models + i))
        .filter(|h| !h.is_empty());
    Some((name, hands))
}

/// `CG_RegisterItems`' walk of configstring 8 (cgame 0x30036150): item `i` is bit `i & 3` of the
/// hex digit at `i >> 2`, items 1..0x46.
pub fn registered_items(cs8: &str) -> impl Iterator<Item = usize> + '_ {
    let digits = cs8.as_bytes();
    (1..0x46).filter(move |&i| {
        let d = digits.get(i >> 2).and_then(|&c| (c as char).to_digit(16));
        d.is_some_and(|d| d & 1 << (i & 3) != 0)
    })
}

/// Every (weapon file, hands) pair a rig can be asked for on this map: retail registers
/// configstring 8's weapons at the gamestate (`CG_RegisterItemVisuals` 0x30036080,
/// `CG_RegisterWeapon` 0x30034cf0).
fn prewarm_names(configstrings: &[String], models: usize) -> Vec<(&str, Option<&str>)> {
    let cs = |i: usize| configstrings.get(i).map(String::as_str).unwrap_or("");
    let weapons: Vec<&str> = weapon_table::names(cs(7)).collect();
    let mut hands: Vec<Option<&str>> = configstrings
        .iter()
        .skip(models)
        .take(256)
        .map(String::as_str)
        .filter(|m| m.contains("viewmodel_hands"))
        .map(Some)
        .collect();
    if hands.is_empty() {
        hands.push(None);
    }
    registered_items(cs(8))
        .filter_map(|i| weapons.get(i - 1).copied())
        .flat_map(|w| hands.iter().map(move |&h| (w, h)))
        .collect()
}

impl RigKey {
    fn names(&self) -> (&str, Option<&str>) {
        (&self.weapon, self.hands.as_deref())
    }
}

/// cgame `0x30036990` (combat doc 15.5): along the right vector of `(0, 0, f * -2)`, `f` being
/// `GetLeanFraction(leanf)`. View space, X right and Y up.
fn lean_offset(leanf: f32, frac: f32) -> Vec3 {
    if leanf == 0.0 || frac >= 1.0 {
        return Vec3::ZERO;
    }
    let f = aim::lean_fraction(leanf);
    let d = (1.0 - frac) * f * 1.6;
    // `AngleVectors`' right of a pure roll is (0, -cos, -sin) in
    // (forward, left, up).
    let (sr, cr) = (f * -2.0).to_radians().sin_cos();
    Vec3::new(cr * d, -sr * d, 0.0)
}

/// A (forward, left, up) vector in view space (X right, Y up, -Z forward);
/// docs/research/xmodel-v14-format.md, "Model space and the view basis".
pub(crate) fn view_from_ful(v: Vec3) -> Vec3 {
    Vec3::new(-v.y, v.z, -v.x)
}

/// The model's axes are `AnglesToAxis(angles)` in the view's frame (`0x30037480`-`0x300374aa`), at
/// `pos`, in view space.
fn gun_transform(pos: Vec3, angles: [f32; 3]) -> Mat4 {
    axis_transform(pos, aim::angles_to_axis_msvc(angles).map(Vec3::from))
}

/// [`gun_transform`] by the model's axes themselves.
pub(crate) fn axis_transform(pos: Vec3, axis: [Vec3; 3]) -> Mat4 {
    let [f, l, u] = axis.map(view_from_ful);
    Mat4::from_translation(pos)
        * Mat4::from_cols(f.extend(0.0), l.extend(0.0), u.extend(0.0), glam::Vec4::W)
}

/// The hands' `tag_camera` is the view (cod4-client-view.md 17.1): the eye and its angles (wire
/// degrees) moved by `camera`, the bone's pose in their own frame.
pub(crate) fn ride_camera(eye: &mut Vec3, angles: &mut [f32; 3], camera: Mat4) {
    if camera == Mat4::IDENTITY {
        return;
    }
    let [f, l, u] = aim::angles_to_axis_msvc(*angles).map(Vec3::from);
    let view = glam::Mat3::from_cols(f, l, u);
    *eye += view * camera.w_axis.truncate();
    let axes = view * glam::Mat3::from_mat4(camera);
    *angles = crate::play::seat::axis_to_angles([axes.x_axis, axes.y_axis, axes.z_axis]);
}

/// `cg_drawGun` as `0x300371f0` reads it (combat doc 17.4): 0 never draws the view weapon, 2
/// always, anything else unless a scope overlay is up. The pose runs either way.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum DrawGun {
    Never,
    #[default]
    Unscoped,
    Always,
}

impl DrawGun {
    pub fn from_cvar(v: i32) -> DrawGun {
        match v {
            0 => DrawGun::Never,
            2 => DrawGun::Always,
            _ => DrawGun::Unscoped,
        }
    }
}

#[derive(Default)]
pub struct OnlineView {
    /// `cg_drawGun`, set by the caller each frame.
    pub draw_gun: DrawGun,
    /// UO's eye is in water or was lifted out of it: no gun, no flash, no case. Set by the caller.
    pub submerged: bool,
    /// `pm_type` is `PM_INTERMISSION`, set by the caller each frame.
    pub intermission: bool,
    /// The playerstate's shellshock and the console's `cg_shellshock`.
    pub shock: super::shock::ShellShock,
    /// A `cg_shellshock` typed since the last frame, its arguments.
    pub shock_command: Option<Vec<String>>,
    /// What the current rig was built for; `Some` with no rig when that load failed, so it is not
    /// retried every frame.
    built_for: Option<Option<RigKey>>,
    rig: Option<Box<ViewWeapon>>,
    rigs: viewmodel::RigCache,
    /// By weapon index; a respawn and a new followed client leave them.
    trees: HashMap<u8, ViewTree>,
    life: ViewLife,
    /// `tag_flash` as last drawn, view space: position and the tag's forward, left and up.
    flash: Option<(Vec3, [Vec3; 3])>,
    /// `tag_brass` as last posed; kept under a scope, as `CG_EjectBrass` reads the tag whether the
    /// viewmodel is drawn.
    brass: Option<(Vec3, Vec3)>,
    /// A scope overlay is up, which hides the gun and its flash.
    scoped: bool,
    recoil: Recoil,
    /// The cgame time of the last [`Self::step_recoil`].
    last_cg_time: Option<i32>,
    quakes: Quakes,
    land: Land,
    /// The connection's `CS_MODELS` (`Cod1Wire::cs`), 1.1's until set.
    cs_models: Option<usize>,
}

/// `cg_weapons`' own anim tree and last `weapAnim` (cgame 0x301a69d8).
#[derive(Default)]
struct ViewTree {
    clip: ViewAnimClock,
    sight: viewmodel::SightWeights,
}

/// What the respawn reset starts anew (`0x30028a70`), but for the kicks and quakes, which keep
/// their `rand` state.
#[derive(Default)]
struct ViewLife {
    /// The newest snapshot's `(clientNum, stats[5])`.
    spawn: Option<(i32, i32)>,
    /// 0x30209454.
    sight: SightDirection,
}

/// cgame `0x302094e8` (the time) and `0x302094e4` (the change; combat doc 17.5).
#[derive(Default)]
struct Land {
    time_ms: i32,
    change: f32,
    /// The eye's dip this frame, which the gun takes a quarter of again.
    dip: f32,
}

/// `CG_EntityEvent` `0x3001dd93`, `0x3001ddfb` (combat doc 17.5): `EV_LANDING_*` sinks by its parm,
/// `EV_LANDING_PAIN_*` by the fall height its damage percent stands for between the heights `fall`.
pub fn land_change(event: i32, parm: i32, fall: vcod_common::pmove::FallHeights) -> Option<f32> {
    use vcod_common::net::event_ids::{EV_LANDING_BASE, EV_LANDING_PAIN_BASE, SURFACE_GROUP_SIZE};
    let group = |base: i32| (base..base + SURFACE_GROUP_SIZE).contains(&event);
    if group(EV_LANDING_BASE) {
        return Some(-(parm as f32));
    }
    if !group(EV_LANDING_PAIN_BASE) {
        return None;
    }
    let h = (fall.max - fall.min) * parm as f32 * 0.01 + fall.min;
    if h <= 12.0 {
        return None;
    }
    let n = (((h - 12.0) * (1.0 / 26.0) + 1.0) * 4.0) as i32;
    (n > 0).then(|| -(n.min(24) as f32))
}

impl OnlineView {
    /// The connection's protocol, whose model block the hands index.
    pub fn set_protocol(&mut self, p: &Cod1Wire) {
        self.cs_models = Some(p.cs.models());
    }

    fn models(&self) -> usize {
        self.cs_models.unwrap_or(CS_LAYOUT_V1.models())
    }

    /// A download reopened the search path: a pak can replace a model under the same name, so the
    /// next `sync_rig` rebuilds the rig.
    pub fn reopen(&mut self) {
        self.built_for = None;
        self.rigs.clear();
    }

    /// Swaps the rig when the weapon or hands `ps` names changed. Returns the new models (hands,
    /// gun) for the renderer to draw.
    pub fn sync_rig(
        &mut self,
        fs: &Pk3Fs,
        configstrings: &[String],
        ps: &ViewPs,
    ) -> Option<viewmodel::ViewModels> {
        let names = rig_names(configstrings, self.models(), ps.weapon, ps.viewmodel_index);
        if let Some(built) = &self.built_for
            && built.as_ref().map(RigKey::names) == names
        {
            return None;
        }
        self.built_for = Some(names.map(|(weapon, hands)| RigKey {
            weapon: weapon.to_string(),
            hands: hands.map(str::to_string),
        }));
        self.rig = None;
        let (weapon, hands) = names?;
        let (models, rig) = self.rigs.load(fs, weapon, hands)?;
        if rig.is_none() {
            log::warn!("viewmodel {weapon}: no anim rig, not drawing it");
        }
        self.rig = rig;
        self.rig.is_some().then_some(models)
    }

    /// Loads every rig this map can ask for, so the first switch to a weapon does not stall.
    /// Returns the models for the renderer to upload.
    pub fn prewarm(&mut self, fs: &Pk3Fs, configstrings: &[String]) -> Vec<viewmodel::ViewModels> {
        prewarm_names(configstrings, self.models())
            .into_iter()
            .filter_map(|(weapon, hands)| Some(self.rigs.load(fs, weapon, hands)?.0))
            .collect()
    }

    /// `CG_FireWeapon`'s recoil call (`0x30038bd2`), made under `pm_flags` 0x50000, own view or a
    /// follow.
    pub fn fire(&mut self, weapons: &[Option<WeaponDef>], ps: &ViewPs) {
        if let Some(def) = weapons.get(usize::from(ps.weapon)).and_then(Option::as_ref)
            && ps.pm_flags & PMF_VIEW_BODY != 0
        {
            self.recoil.fire(def, ps.ads_frac);
        }
    }

    /// The newest snapshot's `(clientNum, stats[5])`: a change, or the first snapshot after a
    /// gamestate or a restart, clears both kicks and the quakes (`0x30028a70`, called at
    /// `0x300300cd`).
    pub fn track_spawn(&mut self, spawn: (i32, i32)) {
        if self.life.spawn != Some(spawn) {
            self.life = ViewLife {
                spawn: Some(spawn),
                ..ViewLife::default()
            };
            self.recoil.reset();
            self.quakes.reset();
        }
    }

    /// `CG_MapRestart` sets `cg.mapRestart` (0x30207154): the next snapshot
    /// runs the respawn reset whatever its spawn count.
    pub fn map_restart(&mut self) {
        self.life.spawn = None;
    }

    /// A map load or `vid_restart` starts the cgame again (docs/research/cod11-front-end.md section
    /// 17, "The cgame restart"). The cvars, the connection's configstring layout and the loaded
    /// rigs, which are assets, stay.
    pub fn restart_cgame(&mut self) {
        *self = OnlineView {
            draw_gun: self.draw_gun,
            shock: self.shock.restart_cgame(),
            shock_command: self.shock_command.take(),
            rigs: std::mem::take(&mut self.rigs),
            cs_models: self.cs_models,
            ..OnlineView::default()
        };
    }

    /// Runs before this frame's view; `now_ms` is the render clock.
    pub fn start_quake(&mut self, q: Quake, now_ms: i32) {
        self.quakes.start(q, now_ms);
    }

    /// Wire degrees, and the eye's offset, which only United Offensive's shake moves (`uo`).
    pub fn shake(&mut self, now_ms: i32, eye: Vec3, uo: bool) -> ([f32; 3], Vec3) {
        self.quakes.shake(now_ms, eye, uo)
    }

    /// A landing of the drawn client ([`land_change`]) at the render clock.
    pub fn land(&mut self, change: f32, now_ms: i32) {
        self.land.time_ms = now_ms;
        self.land.change = change;
    }

    /// `CG_OffsetFirstPersonView`'s dip of the eye (`0x30032ca1`-`0x30032db3`). A landing stamped
    /// ahead of the clock is moved 450 ms back.
    pub fn land_dip(&mut self, now_ms: i32) -> f32 {
        let l = &mut self.land;
        let dt = now_ms.wrapping_sub(l.time_ms);
        if dt < 0 {
            l.time_ms = now_ms.wrapping_sub(450);
        }
        let dt = dt as f32;
        l.dip = if dt < 150.0 {
            l.change * (dt / 150.0)
        } else if dt < 450.0 {
            l.change * (1.0 - (dt - 150.0) / 300.0)
        } else {
            0.0
        };
        l.dip
    }

    /// Degrees, wire convention.
    pub fn view_kick(&self) -> [f32; 3] {
        self.recoil.view_kick()
    }

    /// The gun spring's pitch and yaw, degrees, wire convention.
    pub fn gun_kick(&self) -> [f32; 2] {
        self.recoil.gun_kick()
    }

    /// Whether last frame's sight put a scope overlay up.
    pub fn scoped(&self) -> bool {
        self.scoped
    }

    /// Runs before the view that reads the kicks. `cg_time` is `cl.serverTime`; `cg.frametime` is
    /// its step, never below 0 (cgame 0x300339dc). `ps` `None`, dead or not in the world, clears
    /// both kicks.
    pub fn step_recoil(
        &mut self,
        weapons: &[Option<WeaponDef>],
        ps: Option<&ViewPs>,
        cg_time: Option<i32>,
    ) {
        let held = ps.and_then(|ps| weapons.get(usize::from(ps.weapon))?.as_ref());
        let frametime = match (self.last_cg_time, cg_time) {
            (Some(last), Some(now)) => now.wrapping_sub(last).clamp(0, 1000),
            _ => 0,
        };
        self.last_cg_time = cg_time;
        match ps {
            Some(ps) => self.recoil.step(
                frametime,
                held,
                ps.ads_frac,
                ps.pm_flags & PMF_OWN_VIEW != 0,
            ),
            None => self.recoil.reset(),
        }
    }

    /// The viewmodel, `None` under a scope overlay or off the client's own living view, and the
    /// horizontal fov for it and the world. `world_up` is world +Z in the drawn view's (forward,
    /// left, up) frame, for the landing's term, `kick` its shellshock's.
    pub fn frame(
        &mut self,
        cg_fov: f32,
        weapons: &[Option<WeaponDef>],
        ps: Option<&ViewPs>,
        frame_ms: f64,
        gun: Option<scope::GunPose>,
        kick: [f32; 2],
        world_up: Vec3,
    ) -> (Option<VmDraw>, f32) {
        self.flash = None;
        self.brass = None;
        let held = ps.and_then(|ps| weapons.get(usize::from(ps.weapon))?.as_ref());
        // A UO seat draws no gun but the jeep passenger's, and zooms only
        // the driver's sight (uo cgame 0x30046570, 0x3003ffc0).
        if let Some(ps) = ps
            && let Some(seat) = ps.seat
            && let Some(fov) = seat.fov(cg_fov, ps.ads_frac, held.is_some_and(|d| d.aim_down_sight))
        {
            self.scoped = false;
            return (None, fov);
        }
        let mut zooming_in = false;
        if let Some(ps) = ps {
            zooming_in = self.life.sight.step(held, ps.ads_frac);
        }
        let fov = weapon::view_fov_x(
            cg_fov,
            held,
            ps.map_or(0.0, |ps| ps.ads_frac),
            zooming_in,
            self.intermission,
            ps.is_some_and(|ps| ps.mounted),
        );
        self.scoped = ps.zip(held).is_some_and(|(ps, def)| {
            !ps.mounted && scope::overlay_frac(def, ps.ads_frac, zooming_in).is_some()
        });
        // No view weapon on a mounted gun (`0x300371f0`'s `eFlags & 0xc000`
        // test); the gun itself is the turret entity.
        if ps.is_some_and(|ps| ps.mounted) {
            return (None, fov);
        }
        let (Some(ps), Some(w)) = (ps, self.rig.as_deref_mut()) else {
            return (None, fov);
        };
        let clip_empty = held.is_some_and(|d| ps.ammoclip.get(d.clip_index) == Some(&0));
        let frac = ps.ads_frac;

        let def = &w.def;
        let sighted = ps.pm_flags & PMF_ADS != 0;
        // A clip not named or not loaded plays idle.
        let mut wanted = weapon::view_anim(def, ps.weap_anim, clip_empty, sighted);
        for next in [
            weapon::view_anim(def, 0, clip_empty, sighted),
            WeaponAnim::Idle,
        ] {
            if !w.anims.contains_key(&wanted) {
                wanted = next;
            }
        }
        let clip_ms = |a| f64::from(w.anims[&a].0.duration()) * 1000.0;
        let rate = |a| weapon::clip_rate(def, a, clip_ms(a));
        let tree = self.trees.entry(ps.weapon).or_default();
        let (anim, ms) = (tree.clip).clip(ps.weap_anim, wanted, frame_ms, |a| clip_ms(a) / rate(a));
        let clip = &w.anims[&anim].0;
        let pos = clip.frame_pos((ms * rate(anim) / 1000.0) as f32, clip.looping);
        let up = weapon::sight_up(def, sighted, ps.weaponstate, ps.weapon_time_ms);
        let sight = tree.sight.step(up, (frame_ms / 1000.0) as f32);
        w.pose(frac, sight, anim, pos);
        // two models, hands then gun, in set_viewmodel order
        let bone_sets = (0..2)
            .map(|m| w.pose.skin_matrices(&w.skeleton, m))
            .collect();

        // `0x30036990`'s position, then the landing's quarter along world up
        // (`0x30036b3b`-`0x30036bb7`).
        let gun = gun.unwrap_or_default();
        let [f, l, u] = gun.offset;
        let pos = lean_offset(ps.lean, frac) + view_from_ful(Vec3::new(f, l, u));
        let landed = view_from_ful(world_up * (0.25 * self.land.dip));
        let transform = Mat4::from_translation(landed)
            * crate::play::shock::unkicked_gun(kick)
            * gun_transform(pos, gun.angles);
        let tag = |name: &str| {
            let (pos, rot) = w.pose.bone_world(&w.skeleton, w.skeleton.bone_index(name)?);
            Some((
                transform.transform_point3(pos),
                [Vec3::X, Vec3::Y, Vec3::Z].map(|v| transform.transform_vector3(rot * v)),
            ))
        };
        self.flash = tag("tag_flash");
        self.brass = tag("tag_brass")
            .filter(|_| !self.submerged)
            .map(|(pos, axis)| (pos, axis[0]));
        // Posed all the same, so the clips run on under the scope.
        let drawn = match self.draw_gun {
            DrawGun::Never => false,
            DrawGun::Unscoped => !self.scoped,
            DrawGun::Always => true,
        };
        if !drawn || self.submerged {
            self.flash = None;
            return (None, fov);
        }
        (
            Some(VmDraw {
                transform,
                light_origin: ps.eye,
                fov_x: fov,
                bone_sets,
            }),
            fov,
        )
    }

    /// `tag_flash` in world space, for the camera at `eye` with basis `(forward, right, up)`: the
    /// viewmodel shares the world's fov.
    pub fn muzzle(&self, eye: Vec3, basis: (Vec3, Vec3, Vec3)) -> Option<TagPose> {
        self.flash.map(|(pos, axis)| TagPose {
            origin: view_to_world((pos, axis[0]), eye, basis).0,
            axis: axis.map(|v| view_to_world((Vec3::ZERO, v), eye, basis).1),
        })
    }

    /// The posed viewmodel's `tag_brass` and its forward in world space.
    pub fn brass(&self, eye: Vec3, basis: (Vec3, Vec3, Vec3)) -> Option<(Vec3, Vec3)> {
        self.brass.map(|tag| view_to_world(tag, eye, basis))
    }
}

/// A viewmodel tag `(position, forward)` from view space to world space.
fn view_to_world(
    (pos, dir): (Vec3, Vec3),
    eye: Vec3,
    (forward, right, up): (Vec3, Vec3, Vec3),
) -> (Vec3, Vec3) {
    let world = |v: Vec3| right * v.x + up * v.y - forward * v.z;
    (eye + world(pos), world(dir).normalize_or_zero())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::flags::{EF_TELEPORT_BIT, PMF_FOLLOW, SNAPFLAG_SERVERCOUNT};
    use vcod_common::weapon::CG_FOV;
    use vcod_common::x87::SHORT_PER_DEG;

    /// 0x300291d0: the view angles go the short way round, the bob cycle across its 8-bit wrap.
    /// `CG_SetNextSnap` (0x3002ffda) then says which changes lerp nothing.
    #[test]
    fn a_followed_playerstate_lerps_retails_fields() {
        for p in [
            &vcod_common::net::protocol::PROTOCOL_V1,
            &vcod_common::net::protocol::PROTOCOL_V22,
        ] {
            let snap = |time: i32, yaw: f32, x: f32, bob: i32, weapon: i32| {
                let mut ps = msg::PlayerState::null(p);
                let mut set = |name: &str, v: i32| {
                    ps.fields[msg::PlayerState::field_index(p, name).expect(name)] = v;
                };
                set("viewangles[1]", yaw.to_bits() as i32);
                set("origin[0]", x.to_bits() as i32);
                set("fWeaponPosFrac", (x / 100.0).to_bits() as i32);
                set("bobCycle", bob);
                set("weapon", weapon);
                Snapshot {
                    server_time: vcod_common::net::Msec::from_raw(time),
                    ps,
                    ..Snapshot::default()
                }
            };
            let mut prev = snap(1000, 350.0, 0.0, 250, 1);
            let next = snap(1050, 10.0, 100.0, 4, 2);
            let mid = interpolated_ps(p, &prev, &next, 1025);
            let f = |name: &str| mid.field_f32(p, name);
            assert_eq!(f("viewangles[1]"), 360.0);
            assert_eq!(f("origin[0]"), 50.0);
            assert_eq!(f("fWeaponPosFrac"), 0.5);
            assert_eq!(mid.field_i32(p, "bobCycle"), 255);
            assert_eq!(mid.field_i32(p, "weapon"), 2);
            let set = |s: &mut Snapshot, name: &str, v: i32| {
                s.ps.fields[msg::PlayerState::field_index(p, name).expect(name)] = v;
            };
            let teleported = |view: i32| {
                move |s: &mut Snapshot| {
                    set(s, "pm_flags", view);
                    set(s, "eFlags", EF_TELEPORT_BIT);
                }
            };
            type Change<'a> = &'a dyn Fn(&mut Snapshot);
            let cases: [(&str, f32, Change); 6] = [
                ("teleported, followed", 100.0, &teleported(PMF_FOLLOW)),
                ("teleported, own body", 100.0, &teleported(PMF_OWN_VIEW)),
                ("teleported, in no body", 50.0, &teleported(0)),
                ("another player", 100.0, &|s| set(s, "clientNum", 3)),
                ("a respawn", 100.0, &|s| s.ps.arrays.stats[5] = 1),
                ("a restart", 100.0, &|s| s.snap_flags = SNAPFLAG_SERVERCOUNT),
            ];
            for (case, x, change) in cases {
                let mut next = next.clone();
                change(&mut next);
                let drawn = interpolated_ps(p, &prev, &next, 1025);
                assert_eq!(drawn.field_f32(p, "origin[0]"), x, "{case}");
            }
            // A pair that does not rise in time draws `next` as it is.
            prev.server_time = next.server_time;
            let held = interpolated_ps(p, &prev, &next, 1050);
            assert_eq!(held.fields, next.ps.fields);
            let at = |a: i32, b: i32, time: i32| {
                let (mut prev, mut next) = (snap(a, 0.0, 0.0, 0, 1), next.clone());
                next.server_time = vcod_common::net::Msec::from_raw(b);
                prev.ps.fields[0] = next.ps.fields[0];
                interpolated_ps(p, &prev, &next, time).field_f32(p, "origin[0]")
            };
            assert_eq!(at(i32::MAX - 24, i32::MIN + 25, i32::MIN), 50.0, "the wrap");
            assert_eq!(at(i32::MIN, i32::MAX, 0), 100.0, "the whole range apart");
        }
    }

    #[test]
    fn the_intermission_view_sits_at_the_origin() {
        assert_eq!(eye_height(PM_INTERMISSION, 60.0), 0.0);
        assert_eq!(eye_height(4, 0.0), 0.0);
        assert_eq!(eye_height(6, 8.0), 8.0);
    }

    fn configstrings() -> Vec<String> {
        let mut cs = vec![String::new(); CS_LAYOUT_V1.models() + 90];
        cs[7] = "m1carbine_mp colt_mp mosin_nagant_mp".to_string();
        cs[CS_LAYOUT_V1.models() + 52] = "xmodel/viewmodel_hands_russian".to_string();
        cs[CS_LAYOUT_V1.models() + 82] = "xmodel/viewmodel_hands_us".to_string();
        cs
    }

    fn ps(weapon: u8, viewmodel_index: i32) -> ViewPs {
        ViewPs {
            weapon,
            viewmodel_index,
            weap_anim: 0,
            ads_frac: 0.0,
            lean: 0.0,
            ammoclip: [0; NUM_AMMO],
            weaponstate: 0,
            weapon_time_ms: 0,
            mounted: false,
            pm_flags: PMF_OWN_VIEW,
            eye: Vec3::ZERO,
            prone_direction: 0.0,
            seat: None,
        }
    }

    /// A landing dip in flight goes; the layout and `cg_drawGun` stay.
    #[test]
    fn a_cgame_restart_drops_the_view_state() {
        let uo = vcod_common::net::protocol::PROTOCOL_V22;
        let mut v = OnlineView {
            draw_gun: DrawGun::Never,
            ..OnlineView::default()
        };
        v.set_protocol(&uo);
        v.land(-24.0, 1000);
        assert!(v.land_dip(1100) < 0.0);
        v.restart_cgame();
        assert_eq!(v.land_dip(1100), 0.0);
        assert_eq!(v.models(), uo.cs.models());
        assert_eq!(v.draw_gun, DrawGun::Never);
    }

    /// coduo-movement.md 7.1: forward along the body, back along the view.
    #[test]
    fn a_uo_bipod_moves_the_eye_as_it_goes_down() {
        let solid = vcod_common::collision::CONTENTS_SOLID;
        let world = vcod_common::collision::synthetic_world(
            &[("textures/a/wall", solid, 0)],
            &[(0, [-100.0, 118.0, -100.0], [100.0, 200.0, 100.0])],
        );
        let class = |c: &str| WeaponDef {
            weapon_class: c.into(),
            ..WeaponDef::default()
        };
        let weapons = [None, Some(class("lmg")), Some(class("rifle"))];
        let eye = |ads_frac, weapon, mounted, y: f32| {
            let held = ViewPs {
                ads_frac,
                mounted,
                pm_flags: PMF_ADS,
                prone_direction: 90.0,
                ..ps(weapon, 82)
            };
            let at = held.bipod_eye(&weapons, Vec3::Y * y, &world);
            (at.y - y, held.bipod_back(&weapons))
        };
        for (got, (forward, back), what) in [
            (eye(0.0, 1, false, 0.0), (0.0, 19.0), "going down"),
            (eye(0.5, 1, false, 0.0), (9.5, 19.0), "half way"),
            (eye(1.0, 1, false, 0.0), (19.0, 19.0), "down"),
            (eye(1.0, 1, false, 100.0), (10.0, 19.0), "8 off a wall"),
            (eye(1.0, 2, false, 0.0), (0.0, 0.0), "a rifle's sight"),
            (eye(1.0, 1, true, 0.0), (0.0, 0.0), "at a mounted gun"),
        ] {
            assert!((got.0 - forward).abs() < 0.2, "{what}: {got:?}");
            assert_eq!(got.1, back, "{what}");
        }
    }

    /// cgame 0x30041cdc: the box stops with its underside on the water at z 36.
    #[test]
    fn a_uo_eye_draws_from_above_the_water() {
        use vcod_common::net::flags::PM_SPECTATOR;
        use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22 as UO};
        let world = vcod_common::collision::synthetic_world(
            &[("textures/common/water", CONTENTS_WATER, 0)],
            &[(0, [100.0, -100.0, -316.0], [300.0, 100.0, 36.0])],
        );
        let eye = |p: &Cod1Wire, pm_type, x: f32, z: f32| {
            above_water(p, pm_type, Vec3::new(x, 0.0, z), &world).map(|at| at.z)
        };
        for (z, want, what) in [
            (-60.0, Some(44.0), "under water"),
            (43.0, Some(44.0), "just above it"),
            (45.0, None, "clear of it"),
            (-250.0, Some(-50.0), "water still 200 above"),
        ] {
            for pm_type in [0, PM_SPECTATOR] {
                let got = eye(&UO, pm_type, 200.0, z);
                let near = match (got, want) {
                    (Some(got), Some(want)) => (got - want).abs() < 0.2,
                    _ => got.is_none() && want.is_none(),
                };
                assert!(near, "{what}: {got:?}, not {want:?}");
            }
        }
        assert_eq!(eye(&UO, 0, 0.0, 20.0), None, "beside the pool");
        assert_eq!(eye(&UO, PM_NOCLIP, 200.0, 0.0), None, "noclip");
        assert_eq!(eye(&UO, PM_INTERMISSION, 200.0, 0.0), None, "intermission");
        assert_eq!(eye(&PROTOCOL_V6, 0, 200.0, 0.0), None, "1.5");
        assert_eq!(eye(&PROTOCOL_V1, 0, 200.0, 0.0), None, "1.1");
    }

    #[test]
    fn rig_names_follow_weapon_and_hands() {
        let cs = configstrings();
        let carbine_us = Some(("m1carbine_mp", Some("xmodel/viewmodel_hands_us")));
        assert_eq!(rig_names(&cs, CS_LAYOUT_V1.models(), 1, 82), carbine_us);
        assert_ne!(
            rig_names(&cs, CS_LAYOUT_V1.models(), 2, 82),
            carbine_us,
            "weapon"
        );
        assert_ne!(
            rig_names(&cs, CS_LAYOUT_V1.models(), 1, 52),
            carbine_us,
            "hands"
        );
        assert_eq!(
            rig_names(&cs, CS_LAYOUT_V1.models(), 1, 0),
            Some(("m1carbine_mp", None))
        );
    }

    #[test]
    fn prewarm_names_every_registered_weapon_with_every_hands_model() {
        let mut cs = configstrings();
        // Items 0, 1 and 3 (the colt is not registered), and 68, health.
        cs[8] = "b00000000000000001".to_string();
        assert_eq!(registered_items(&cs[8]).collect::<Vec<_>>(), [1, 3, 68]);
        assert_eq!(
            prewarm_names(&cs, CS_LAYOUT_V1.models()),
            [
                ("m1carbine_mp", Some("xmodel/viewmodel_hands_russian")),
                ("m1carbine_mp", Some("xmodel/viewmodel_hands_us")),
                ("mosin_nagant_mp", Some("xmodel/viewmodel_hands_russian")),
                ("mosin_nagant_mp", Some("xmodel/viewmodel_hands_us")),
            ]
        );
    }

    #[test]
    fn weapon_zero_draws_nothing() {
        let cs = configstrings();
        assert_eq!(rig_names(&cs, CS_LAYOUT_V1.models(), 0, 82), None);
        assert_eq!(
            rig_names(&cs, CS_LAYOUT_V1.models(), 9, 82),
            None,
            "past the end of CS 7"
        );

        let mut view = OnlineView::default();
        let fs = Pk3Fs::empty();
        assert!(view.sync_rig(&fs, &cs, &ps(0, 82)).is_none());
        assert_eq!(view.built_for, Some(None));
        let (draw, fov) = view.frame(CG_FOV, &[], Some(&ps(0, 82)), 0.0, None, [0.0; 2], Vec3::Z);
        assert!(draw.is_none());
        assert_eq!(fov, CG_FOV);
        view.intermission = true;
        let (_, fov) = view.frame(CG_FOV, &[], None, 0.0, None, [0.0; 2], Vec3::Z);
        assert_eq!(fov, 90.0, "the end of a match");
    }

    #[test]
    fn a_failed_rig_is_not_retried_until_the_key_changes() {
        let cs = configstrings();
        let fs = Pk3Fs::empty();
        let mut view = OnlineView::default();
        assert!(view.sync_rig(&fs, &cs, &ps(1, 82)).is_none());
        let built = view.built_for.clone();
        assert!(built.as_ref().is_some_and(Option::is_some));
        view.sync_rig(&fs, &cs, &ps(1, 82));
        assert_eq!(view.built_for, built);
        view.sync_rig(&fs, &cs, &ps(2, 82));
        assert_ne!(view.built_for, built);
    }

    #[test]
    fn a_new_life_starts_with_the_sight_and_the_kick_at_rest() {
        let mut view = OnlineView::default();
        let mut def = WeaponDef::default();
        def.aim.view_kick_pitch = [[40.0; 2]; 2];
        let kicked = |view: &mut OnlineView| {
            view.recoil.fire(&def, 0.0);
            view.recoil.step(5, None, 0.0, true);
            assert_ne!(view.view_kick(), [0.0; 3]);
        };
        view.track_spawn((0, 1));
        kicked(&mut view);
        let kick = view.view_kick();
        view.track_spawn((0, 1));
        assert_eq!(view.view_kick(), kick, "same life");
        view.track_spawn((0, 2));
        assert_eq!(view.view_kick(), [0.0; 3], "respawn");
        assert_eq!(view.gun_kick(), [0.0; 2]);
        kicked(&mut view);
        view.track_spawn((3, 2));
        assert_eq!(view.view_kick(), [0.0; 3], "a new followed client");
        kicked(&mut view);
        view.restart_cgame();
        assert_eq!(view.view_kick(), [0.0; 3], "map load");

        // Raised, this sight zooms in the last tenth of its way, lowered on all of it.
        let sighted = WeaponDef {
            aim_down_sight: true,
            ads_zoom_fov: 40.0,
            ads_zoom_in_frac: 0.1,
            ads_zoom_out_frac: 1.0,
            ..WeaponDef::default()
        };
        let weapons = [None, Some(sighted)];
        let mut fov = |spawn, ads_frac| {
            view.track_spawn(spawn);
            let state = ViewPs {
                ads_frac,
                ..ps(1, 82)
            };
            let drawn = view.frame(
                CG_FOV,
                &weapons,
                Some(&state),
                16.0,
                None,
                [0.0; 2],
                Vec3::Z,
            );
            drawn.1
        };
        assert_eq!(fov((0, 1), 1.0), 40.0);
        assert!(fov((0, 1), 0.5) < CG_FOV, "he lowers it");
        fov((0, 1), 1.0);
        assert_eq!(fov((3, 1), 0.5), CG_FOV, "the next one raises his");
    }

    /// 1.6 units right and a little up at the hip, rolled 2 degrees; the sight takes the offset
    /// away but not the roll.
    #[test]
    fn the_lean_moves_and_rolls_the_gun() {
        let at_hip = lean_offset(1.0, 0.0);
        assert!((at_hip.x - 1.6 * 2f32.to_radians().cos()).abs() < 1e-6);
        assert!((at_hip.y - 1.6 * 2f32.to_radians().sin()).abs() < 1e-6);
        assert_eq!(at_hip.z, 0.0);
        let left = lean_offset(-1.0, 0.0);
        assert!((left.x + at_hip.x).abs() < 1e-6 && (left.y - at_hip.y).abs() < 1e-6);
        // GetLeanFraction(0.5) = 0.75, halved again by the sight.
        assert!((lean_offset(0.5, 0.5).x - 0.6 * 1.5f32.to_radians().cos()).abs() < 1e-6);
        assert_eq!(lean_offset(1.0, 1.0), Vec3::ZERO);
        assert_eq!(lean_offset(0.0, 0.0), Vec3::ZERO);
    }

    /// Wire yaw swings the muzzle left, wire pitch drops it, wire roll drops the right side.
    #[test]
    fn the_gun_angles_turn_the_model_in_view_space() {
        let at = |angles: [f32; 3], v: Vec3| gun_transform(Vec3::ZERO, angles).transform_vector3(v);
        let close = |a: Vec3, b: Vec3| a.abs_diff_eq(b, 1e-5);
        assert!(close(at([0.0; 3], Vec3::X), Vec3::NEG_Z), "forward");
        assert!(close(at([0.0; 3], Vec3::Y), Vec3::NEG_X), "left");
        assert!(close(at([0.0; 3], Vec3::Z), Vec3::Y), "up");
        assert!(at([0.0, 10.0, 0.0], Vec3::X).x < 0.0);
        assert!(at([10.0, 0.0, 0.0], Vec3::X).y < 0.0);
        assert!(at([0.0, 0.0, 10.0], Vec3::NEG_Y).y < 0.0);
        let moved = gun_transform(Vec3::new(1.0, 2.0, 3.0), [0.0; 3]);
        assert_eq!(moved.w_axis.truncate(), Vec3::new(1.0, 2.0, 3.0));
    }

    /// `(h - 12) / 26 * 4 + 4`, capped at 24; down over 150 ms and back over 300.
    #[test]
    fn a_landing_dips_the_eye() {
        use vcod_common::net::event_ids::{
            EV_FOOTSTEP_RUN_BASE, EV_LANDING_BASE, EV_LANDING_PAIN_BASE,
        };
        let fall = vcod_common::pmove::FallHeights {
            min: 256.0,
            max: 480.0,
        };
        assert_eq!(land_change(EV_LANDING_BASE + 6, 8, fall), Some(-8.0));
        // 50% is 368 units: (356 / 26 + 1) * 4 = 58.8, capped.
        assert_eq!(land_change(EV_LANDING_PAIN_BASE, 50, fall), Some(-24.0));
        let low = vcod_common::pmove::FallHeights {
            min: 0.0,
            max: 100.0,
        };
        // 25 units: (13 / 26 + 1) * 4 = 6.
        assert_eq!(land_change(EV_LANDING_PAIN_BASE + 22, 25, low), Some(-6.0));
        assert_eq!(land_change(EV_LANDING_PAIN_BASE, 12, low), None);
        assert_eq!(land_change(EV_FOOTSTEP_RUN_BASE, 8, fall), None);

        let mut view = OnlineView::default();
        view.land(-12.0, 1000);
        assert_eq!(view.land_dip(1000), 0.0);
        assert_eq!(view.land_dip(1075), -6.0);
        assert_eq!(view.land_dip(1150), -12.0);
        assert_eq!(view.land_dip(1300), -6.0);
        assert_eq!(view.land_dip(1450), 0.0);
        view.land(-12.0, 0);
        let at = [0; 2].map(|_| view.land_dip(i32::MIN + 5));
        assert_eq!(at[1], 0.0, "the clock far below the landing: {at:?}");
    }

    /// The viewmodel's projection differs from the world's only in a nearer near plane.
    #[test]
    fn muzzle_lands_where_the_viewmodel_draws_it() {
        let aspect = 16.0 / 9.0;
        let at = Vec3::new(3.0, -2.5, -22.0);
        let mut view = OnlineView {
            flash: Some((at, [Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y])),
            ..OnlineView::default()
        };
        let eye = Vec3::new(100.0, -40.0, 60.0);
        let (yaw, pitch) = (0.7_f32, -0.3_f32);
        let basis = crate::camera::basis(yaw, pitch);
        for fov in [CG_FOV, 50.0] {
            let want = crate::camera::perspective(fov, aspect, crate::renderer::VM_NEAR, 500.0)
                .project_point3(at);
            let TagPose { origin, axis } = view.muzzle(eye, basis).expect("drawn");
            let got = crate::camera::view_proj_from(eye, yaw, pitch, 0.0, fov, aspect)
                .project_point3(origin);
            assert!(
                (got.truncate() - want.truncate()).length() < 1e-4,
                "{fov}: {got} {want}"
            );
            assert!(axis[0].dot(basis.0) > 0.999, "along the view: {axis:?}");
        }
        view.flash = None;
        assert!(view.muzzle(eye, basis).is_none());
    }

    #[test]
    fn prewarmed_rigs_serve_the_first_switch() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let mut cs = configstrings();
        cs[8] = "e".to_string(); // items 1..=3
        let mut view = OnlineView::default();
        let t0 = std::time::Instant::now();
        let rigs = view.prewarm(&fs, &cs);
        eprintln!("prewarm: {} rigs in {:?}", rigs.len(), t0.elapsed());
        assert_eq!(rigs.len(), 6, "three weapons with two hands each");
        let colt_us = view.sync_rig(&fs, &cs, &ps(2, 82)).expect("colt rig");
        assert!(rigs.iter().any(|m| std::sync::Arc::ptr_eq(m, &colt_us)));
    }

    #[test]
    fn real_carbine_poses_through_a_shot_and_the_sight() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            return;
        };
        let mut cs = configstrings();
        let mut view = OnlineView::default();
        let models = view
            .sync_rig(&fs, &cs, &ps(1, 82))
            .expect("carbine rig with the US hands");
        assert_eq!(models.len(), 2);
        assert!(view.sync_rig(&fs, &cs, &ps(1, 82)).is_none(), "no rebuild");
        let weapons = vcod_common::weapon_table::from_configstring(&fs, &cs[7]);

        let pose = |view: &mut OnlineView, state: &ViewPs, ms: f64| {
            let (draw, fov) =
                view.frame(CG_FOV, &weapons, Some(state), ms, None, [0.0; 2], Vec3::Z);
            let draw = draw.expect("drawn");
            assert_eq!(draw.bone_sets.len(), 2);
            assert!(draw.bone_sets.iter().flatten().all(|m| m.is_finite()));
            (draw.bone_sets[1].clone(), fov)
        };

        // The same clock driven once at hip idle and once through one shot,
        // a single edge onto 514 held from there.
        let mut idle = OnlineView::default();
        idle.sync_rig(&fs, &cs, &ps(1, 82));
        let hip = ps(1, 82);
        let mut shot = ps(1, 82);
        shot.weap_anim = 2 | 512;
        pose(&mut view, &hip, 600.0);
        pose(&mut idle, &hip, 600.0);
        let mut fired = Vec::new();
        for i in 1..=10 {
            let (fire, _) = pose(&mut view, &shot, 16.0);
            assert_ne!(
                fire,
                pose(&mut idle, &hip, 16.0).0,
                "fire, not idle, in frame {i}"
            );
            fired.push(fire);
        }
        assert_ne!(fired[0], fired[9], "the fire clip plays");
        // Back at `weapAnim` 0 the shot plays out before idle (cgame 0x30034420).
        let mut held = OnlineView::default();
        held.sync_rig(&fs, &cs, &ps(1, 82));
        pose(&mut held, &hip, 600.0);
        pose(&mut held, &shot, 160.0);
        for ms in [16.0, 24.0, 32.0] {
            let (rest, _) = pose(&mut view, &hip, ms);
            assert_eq!(rest, pose(&mut held, &shot, ms).0, "{ms} ms on");
            assert_ne!(rest, pose(&mut idle, &hip, ms).0, "{ms} ms on");
        }
        // The gun keeps what it last played (cgame 0x301a69d8) over free flight and a new followed
        // client with the same `weapAnim`.
        let flash = |view: &mut OnlineView, state: &ViewPs, ms: f64| {
            pose(view, state, ms);
            view.flash.expect("the gun has a tag_flash").0
        };
        let end = flash(&mut held, &shot, 700.0);
        held.frame(CG_FOV, &weapons, None, 5000.0, None, [0.0; 2], Vec3::Z);
        assert!(held.sync_rig(&fs, &cs, &ps(0, 82)).is_none());
        held.track_spawn((4, 1));
        held.sync_rig(&fs, &cs, &ps(1, 82))
            .expect("the carbine again");
        let again = flash(&mut held, &shot, 16.0).distance(end);
        shot.weap_anim = 2;
        let next = flash(&mut held, &shot, 16.0).distance(end);
        assert!(again < 0.001 && next > 0.1, "{again}, his next {next}");
        pose(&mut view, &hip, 700.0);
        pose(&mut idle, &hip, 700.0);
        let (over, _) = pose(&mut view, &hip, 16.0);
        assert_eq!(over, pose(&mut idle, &hip, 16.0).0, "the shot is over");

        assert!(view.flash.is_some(), "the gun has a tag_flash");
        assert!(view.brass.is_some(), "and a tag_brass");
        // uo cgame 0x30042620: no gun is added with the eye in water.
        view.submerged = true;
        let (draw, _) = view.frame(CG_FOV, &weapons, Some(&hip), 16.0, None, [0.0; 2], Vec3::Z);
        assert!(draw.is_none() && view.flash.is_none() && view.brass.is_none());
        view.submerged = false;

        let mut sighted = ps(1, 82);
        sighted.ads_frac = 1.0;
        let (up, fov) = pose(&mut view, &sighted, 100.0);
        assert_eq!(fov, 65.0, "the sight zooms to the carbine's adsZoomFov");
        for i in 1..=30 {
            assert_eq!(
                pose(&mut view, &sighted, 16.0).0,
                up,
                "a raised sight holds, frame {i}"
            );
        }

        // Half way up, the gun leaves the down clip's pose for the up clip's over 0.5 s, and a
        // reload holds it down (cgame 0x30034240, 0x30034452).
        let mut half = ps(1, 82);
        half.ads_frac = 0.5;
        let down = flash(&mut view, &half, 600.0);
        half.pm_flags |= PMF_ADS;
        half.weaponstate = vcod_common::pmove::weapon::WEAPON_RELOADING;
        half.weapon_time_ms = 60_000;
        let reload = flash(&mut view, &half, 600.0).distance(down);
        half.weapon_time_ms = 0;
        let way = [16.0, 234.0, 250.0, 16.0].map(|ms| flash(&mut view, &half, ms).distance(down));
        assert_eq!(reload, 0.0, "a reload");
        assert!(
            way[0] < 0.1 * way[2] && way[1] < 0.9 * way[2] && way[2] > 0.5 && way[3] == way[2],
            "the way up: {way:?}"
        );

        // The scoped kar98k hides the gun once its overlay is up, and the
        // clips keep running under it.
        cs[7] = "kar98k_sniper_mp".to_string();
        let weapons = vcod_common::weapon_table::from_configstring(&fs, &cs[7]);
        let mut scoped = OnlineView::default();
        assert!(scoped.sync_rig(&fs, &cs, &ps(1, 82)).is_some());
        let mut up = ps(1, 82);
        for frac in [0.0, 0.3, 0.9, 1.0] {
            up.ads_frac = frac;
            let (draw, _) =
                scoped.frame(CG_FOV, &weapons, Some(&up), 16.0, None, [0.0; 2], Vec3::Z);
            assert_eq!(draw.is_none(), frac >= 0.9, "at {frac}");
            assert_eq!(scoped.scoped(), frac >= 0.9);
        }
        // `cg_drawGun 2` keeps it under the overlay, 0 hides it always.
        scoped.draw_gun = DrawGun::from_cvar(2);
        let (draw, _) = scoped.frame(CG_FOV, &weapons, Some(&up), 16.0, None, [0.0; 2], Vec3::Z);
        assert!(draw.is_some() && scoped.scoped());
        scoped.draw_gun = DrawGun::from_cvar(0);
        up.ads_frac = 0.0;
        let (draw, _) = scoped.frame(CG_FOV, &weapons, Some(&up), 16.0, None, [0.0; 2], Vec3::Z);
        assert!(draw.is_none() && !scoped.scoped());
        cs[7] = "m1carbine_mp colt_mp mosin_nagant_mp".to_string();

        // A team change swaps the hands and rebuilds.
        cs[CS_LAYOUT_V1.models() + 82] = "xmodel/viewmodel_hands_russian".to_string();
        assert!(view.sync_rig(&fs, &cs, &ps(1, 82)).is_some());
    }

    /// One retail shot of `tests/fixtures/kick-1.1-retail-client.txt`; the angles are signed
    /// shorts.
    struct Shot {
        st: Vec<i32>,
        angles: Vec<[i32; 3]>,
        fired: usize,
    }

    fn retail_shots() -> Vec<Shot> {
        let text = include_str!("../../tests/fixtures/kick-1.1-retail-client.txt");
        let field = |line: &str, key: &str| {
            line.split(' ')
                .find_map(|t| t.strip_prefix(key))
                .unwrap_or_else(|| panic!("{key} in {line}"))
                .to_string()
        };
        let mut shots = Vec::new();
        for block in text.split("\n\n").filter(|b| !b.starts_with('#')) {
            let mut shot = Shot {
                st: Vec::new(),
                angles: Vec::new(),
                fired: usize::MAX,
            };
            for line in block.lines() {
                if line.starts_with("cmd ") {
                    shot.st.push(field(line, "st=").parse().unwrap());
                    let a: Vec<i32> = field(line, "a=")
                        .split(',')
                        .map(|v| i32::from(v.parse::<u16>().unwrap() as i16))
                        .collect();
                    shot.angles.push([a[0], a[1], a[2]]);
                } else if line.starts_with("ran ") {
                    assert_eq!(
                        field(line, "st=").parse::<i32>().unwrap(),
                        shot.st[shot.st.len() - 1]
                    );
                    shot.fired = shot.st.len() - 1;
                }
            }
            assert_ne!(shot.fired, usize::MAX, "a shot without its ran line");
            shots.push(shot);
        }
        shots
    }

    /// A CRT seed whose second `rand` (the view kick's yaw, after its pitch) is `r`.
    fn seed_drawing(r: u32) -> u32 {
        const A: u32 = 214_013;
        const C: u32 = 2_531_011;
        let mut inv = A;
        for _ in 0..5 {
            inv = inv.wrapping_mul(2u32.wrapping_sub(A.wrapping_mul(inv)));
        }
        let back = |s: u32| s.wrapping_sub(C).wrapping_mul(inv);
        back(back(r << 16))
    }

    /// Retail's order (combat doc 15.7.2): `CL_FinishMove` sends the cmd with last frame's kick,
    /// then the cgame predicts the shot's cmd, fires and steps. `each` stops the run by returning
    /// false.
    fn run_kick(
        shot: &Shot,
        weapons: &[Option<WeaponDef>],
        view: &mut OnlineView,
        mut each: impl FnMut(usize, [f32; 3]) -> bool,
    ) {
        let held = ps(12, 0);
        let mut kick = [0.0; 3];
        for k in 0..shot.st.len() {
            if !each(k, kick) {
                return;
            }
            if k == shot.fired {
                view.fire(weapons, &held);
            }
            view.step_recoil(weapons, Some(&held), shot.st.get(k + 1).copied());
            kick = view.view_kick();
        }
    }

    /// The views (shorts, open range) under which `CL_FinishMove`'s one
    /// truncation of view plus kick gives `m`.
    fn view_range(m: i32, kick_deg: f32) -> (f64, f64) {
        let (lo, hi) = match m.signum() {
            1 => (m, m + 1),
            -1 => (m - 1, m),
            _ => (-1, 1),
        };
        let k = f64::from(kick_deg) * f64::from(SHORT_PER_DEG);
        (f64::from(lo) - k, f64::from(hi) - k)
    }

    fn meet(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
        (a.0.max(b.0), a.1.min(b.1))
    }

    /// Eight m1carbine hip shots at 1 ms frames. The yaw's CRT draw is not known, so each shot
    /// searches the draw that explains its whole trail; the view's sub-short rest is fitted.
    #[test]
    fn the_retail_clients_kick_rides_its_cmds() {
        let shots = retail_shots();
        assert_eq!(shots.len(), 8);
        // The capture's `w=12`: m1carbine_mp.
        let mut weapons = vec![None; 13];
        weapons[12] = Some(crate::play::recoil::tests::carbine());
        let mut rests: std::collections::HashMap<i32, (f64, f64)> = Default::default();
        for shot in &shots {
            let at = shot.st[shot.fired];
            let mut pitch = (f64::MIN, f64::MAX);
            run_kick(shot, &weapons, &mut OnlineView::default(), |k, kick| {
                pitch = meet(pitch, view_range(shot.angles[k][0], kick[0]));
                true
            });
            assert!(pitch.0 < pitch.1, "shot {at}: no view fits the pitch trail");
            let base = shot.angles[shot.fired][0];
            let rest = rests.entry(base).or_insert((f64::MIN, f64::MAX));
            *rest = meet(*rest, pitch);
            assert!(rest.0 < rest.1, "shot {at}: the pitch view moved");

            let fits = |r: u32| {
                let mut view = OnlineView {
                    recoil: Recoil::seeded(seed_drawing(r)),
                    ..OnlineView::default()
                };
                let mut yaw = (f64::MIN, f64::MAX);
                let mut roll_ok = true;
                run_kick(shot, &weapons, &mut view, |k, kick| {
                    yaw = meet(yaw, view_range(shot.angles[k][1], kick[1]));
                    roll_ok = (f64::from(kick[2]) * f64::from(SHORT_PER_DEG)).trunc() as i32
                        == shot.angles[k][2];
                    roll_ok && yaw.0 < yaw.1
                });
                (roll_ok && yaw.0 < yaw.1).then_some(yaw)
            };
            let draws: Vec<u32> = (0..32768).filter(|&r| fits(r).is_some()).collect();
            assert!(
                !draws.is_empty(),
                "shot {at}: no yaw draw fits the yaw and roll trail"
            );
            let r = draws[draws.len() / 2];
            let yaw = fits(r).unwrap();

            // The same cmds again through `PlayInput`, the view put at the
            // fitted rest.
            let mut input = crate::play::input::PlayInput::default();
            let mid = |(lo, hi): (f64, f64)| ((lo + hi) / 2.0) as f32 / SHORT_PER_DEG;
            input.mouse([mid(pitch), mid(yaw)]);
            let mut view = OnlineView {
                recoil: Recoil::seeded(seed_drawing(r)),
                ..OnlineView::default()
            };
            run_kick(shot, &weapons, &mut view, |k, kick| {
                input.kick = kick;
                assert_eq!(
                    input.cmd_angles(),
                    shot.angles[k],
                    "shot {at}, cmd {} ({} ms on)",
                    k as i64 - shot.fired as i64,
                    shot.st[k] - at
                );
                true
            });
        }
    }

    mod uo {
        use super::*;

        /// `mp_carentan-dm-slope-8ms-sprint-uo.txt`: deploy, deployed rest, a shot and a breakdown
        /// (`coduo-movement.md` 7.1).
        #[test]
        fn a_deployed_uo_lmg_rests_at_its_sight() {
            let Some(fs) = vcod_common::testing::uo_fs() else {
                return;
            };
            let mut cs = configstrings();
            cs[7] = "mg30cal_mp".to_string();
            let weapons = vcod_common::weapon_table::from_configstring(&fs, &cs[7]);
            let mut view = OnlineView::default();
            view.sync_rig(&fs, &cs, &ps(1, 82)).expect("mg30cal rig");
            let mut flash = |state: &ViewPs, ms: f64| {
                view.frame(CG_FOV, &weapons, Some(state), ms, None, [0.0; 2], Vec3::Z);
                view.flash.expect("the mg30cal has a tag_flash").0
            };
            let at = |weap_anim: i32, deployed: bool, frac: f32| {
                let mut s = ps(1, 82);
                s.weap_anim = weap_anim;
                s.ads_frac = frac;
                s.ammoclip[1] = 100;
                if deployed {
                    s.pm_flags |= vcod_common::pmove::weapon::PMF_ADS;
                }
                s
            };
            let near = |a: Vec3, b: Vec3, what: &str| {
                assert!(a.distance(b) < 0.5, "{what}: {a} against {b}");
            };
            let hip = flash(&at(0, false, 0.0), 16.0);
            // The deploy (ct 48091 on): `weapAnim` 19, 1800 ms of `adsTransInTime`.
            let deploy = at(19 | 512, true, 0.0);
            near(flash(&deploy, 16.0), hip, "the deploy starts at the hip");
            let mid = flash(&deploy, 900.0);
            let end = flash(&deploy, 890.0);
            assert!(mid.distance(end) > 1.0, "mid-deploy {mid}, its end {end}");
            // Deployed and still (ct 49890): `weapAnim` 0 with 0x20.
            let rest = flash(&at(0, true, 1.0), 110.0);
            near(rest, end, "the deploy ends where the deployed rest holds");
            assert!(rest.distance(hip) > 3.0, "rest {rest}, hip {hip}");
            near(flash(&at(0, true, 1.0), 7000.0), rest, "the rest holds");
            // A shot (ct 57584, `weapAnim` 5) and its end (ct 57941).
            let shot = flash(&at(5 | 512, true, 1.0), 16.0);
            assert!(
                shot.distance(rest) < 2.0,
                "the shot {shot} kicks from {rest}"
            );
            near(flash(&at(0, true, 1.0), 400.0), rest, "after the shot");
            // The breakdown (ct 58582): `weapAnim` 20, back at the hip.
            let breakdown = at(20 | 512, false, 1.0);
            near(
                flash(&breakdown, 16.0),
                rest,
                "the breakdown starts sighted",
            );
            let off = flash(&at(0, false, 0.0), 2000.0);
            near(off, hip, "broken down");
        }
    }
}
