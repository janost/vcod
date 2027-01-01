//! What a CoD2 session's drawn view adds over the predicted eye and angles
//! (docs/research/cod2-hud.md 16-18), in `CG_CalcViewValues`' order (Mac 0x1d3b28):
//! `BG_CalculateViewAngles` (0x8033a), `CG_ShakeCamera` (0x1cea88), `CG_PerturbCamera` (0x1d6c10),
//! `CG_CalcFov` (0x1d351e).

use crate::audio::alias::ChannelVolumes;
use crate::play::cod2_weapons::LevelWeapons;
use vcod_common::fguard;

use glam::{Mat3, Mat4, Vec3};
use vcod_cod2::net::Frame;
use vcod_cod2::net::events::{EV_EARTHQUAKE, EV_FIRE_WEAPON_MG42};
use vcod_cod2::ps;
use vcod_cod2::weapon::WeaponDef;
use vcod_common::pk3::Pk3Fs;

use crate::play::cod2_events::Event2;
use crate::play::cod2_gun::{GunKeys, GunState};
use crate::play::cod2_input::spawn_key;
use crate::play::cod2_predict::interpolated;
use crate::play::cod2_shock;
use crate::play::quake::{Quake, Quakes};
use crate::play::shock::{ShellShock, ShockFrame, kicked_angles, unkicked};

use vcod_cod2::net::flags::EF_TURRET_STANCE as EF_TURRET;
use vcod_cod2::pmove::aim::{self, AimInput};
use vcod_cod2::pmove::pm_type::{INTERMISSION as PM_INTERMISSION, SPECTATOR as PM_SPECTATOR};
use vcod_cod2::pmove::weapon::WeaponState;
use vcod_cod2::pmove::{Bob, PlayerState};

/// What the view reads of the weapon `BG_GetViewmodelWeaponIndex` names.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SightDef {
    /// `aimDownSight` (0x32c), `BG_IsAimDownSightWeapon`.
    pub ads: bool,
    /// The reticle draws and the gun hides (`CG_GetWeapReticleZoom`).
    pub overlay: bool,
    pub zoom_fov: f32,
    pub zoom_in_frac: f32,
    pub zoom_out_frac: f32,
}

impl SightDef {
    pub fn of(d: &WeaponDef) -> SightDef {
        SightDef {
            ads: d.flag("aimDownSight"),
            overlay: !d.str("adsOverlayShader").is_empty() || d.int("adsOverlayReticle") != 0,
            zoom_fov: d.float("adsZoomFov"),
            zoom_in_frac: d.float("adsZoomInFrac"),
            zoom_out_frac: d.float("adsZoomOutFrac"),
        }
    }

    /// The zoom's fraction (`CG_GetViewFov`, `CG_GetWeapReticleZoom`): `pos` past `1 - frac` over
    /// `frac`, unscaled when not past.
    pub fn zoom(&self, pos: f32, zooming_in: bool) -> f32 {
        let frac = if zooming_in {
            self.zoom_in_frac
        } else {
            self.zoom_out_frac
        };
        let f = pos - (1.0 - frac);
        if f > 0.0 { f / frac } else { f }
    }

    /// `CG_GetWeapReticleZoom` (Mac 0x1d0f8a): the overlay's alpha, `None`
    /// at 0.01 or under (no overlay, gun drawn).
    pub fn overlay_alpha(&self, pos: f32, zooming_in: bool) -> Option<f32> {
        if !self.overlay || pos == 0.0 {
            return None;
        }
        let f = self.zoom(pos, zooming_in);
        (f > 0.01).then(|| f.min(1.0))
    }
}

/// `cg + 0x28494`, set by `CG_AddViewWeapon` (Mac 0x1da2f8) on an ADS weapon: cleared once the
/// sight is all the way up, set once all the way down.
#[derive(Clone, Copy, Debug, Default)]
pub struct SightLatch {
    pub zooming_in: bool,
}

impl SightLatch {
    pub fn step(&mut self, ads: bool, pos: f32) {
        if !ads {
            return;
        }
        if pos == 1.0 {
            self.zooming_in = false;
        } else if pos == 0.0 {
            self.zooming_in = true;
        }
    }
}

/// `CG_GetViewFov` (Mac 0x1d33ca), with `cg_fovScale` at 1 and `cg_fovMin` at 10.
pub fn view_fov(
    cg_fov: f32,
    pm_type: i32,
    eflags: i32,
    def: Option<&SightDef>,
    pos: f32,
    latch: SightLatch,
) -> f32 {
    let mut fov = 90.0;
    if pm_type != PM_INTERMISSION {
        fov = cg_fov;
        if let Some(d) = def.filter(|d| d.ads) {
            if pos == 1.0 {
                fov = d.zoom_fov;
            } else if pos != 0.0 {
                let f = d.zoom(pos, latch.zooming_in);
                if f > 0.0 {
                    fov = cg_fov - (cg_fov - d.zoom_fov) * f;
                }
            }
        }
    }
    if eflags & EF_TURRET != 0 {
        fov = 55.0;
    }
    fov.max(10.0)
}

/// `CG_DamageFeedback`'s view kick (Mac 0x1e3e10): `cg + 0x2bed4` (the snapshot's time), `0x2bf10`
/// and `0x2bf14` (pitch and roll, degrees), `0x2bf0c` (the red flash's end).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DamageKick {
    pub time: i32,
    pub pitch: f32,
    pub roll: f32,
    pub flash_until: i32,
}

impl DamageKick {
    /// `axes` are the view's `[forward, left, up]` as last drawn: the kick splits along the hit's
    /// forward and left parts. Both angles 255 kick the pitch alone.
    pub fn feedback(
        yaw: i32,
        pitch: i32,
        count: i32,
        axis: [Vec3; 3],
        snap_time: i32,
        now: i32,
    ) -> DamageKick {
        let k = count as f32 * 0.2;
        let (front, side) = if k < 5.0 {
            (5.0, -5.0)
        } else if k > 90.0 {
            (90.0, -90.0)
        } else {
            (k, -k)
        };
        let (p, r) = if (yaw, pitch) == (255, 255) {
            (side, 0.0)
        } else {
            let angles = Vec3::new(
                pitch as f32 / 255.0 * 360.0,
                yaw as f32 / 255.0 * 360.0,
                0.0,
            );
            let [dir, _, _] = vcod_common::x87::angle_vectors(angles);
            (dir.dot(axis[0]) * front, dir.dot(axis[1]) * side)
        };
        DamageKick {
            time: snap_time,
            pitch: p,
            roll: r,
            flash_until: now.wrapping_add(500),
        }
    }

    /// `CG_Draw2D`'s red flash (Mac 0x1d114a), over the whole screen.
    pub fn flash(&self, now: i32) -> Option<[f32; 4]> {
        if now >= self.flash_until {
            return None;
        }
        let f = (self.flash_until.wrapping_sub(now) as f32 * self.pitch / 500.0).abs();
        let a = if f <= 5.0 { f / 5.0 } else { 1.0 };
        Some([0.2, 0.0, 0.0, a * 0.7])
    }
}

/// The change a landing of the own body sets (`CG_EntityEvent`, Mac 0x1e4650, cg+0x284d8):
/// `EV_LANDING_*` sinks by its parm, `EV_LANDING_PAIN_*` by the fall height its damage percent
/// stands for between the heights `fall`.
pub fn land_change(event: i32, parm: i32, fall: (f32, f32)) -> Option<f32> {
    use vcod_cod2::net::events::{EV_LANDING, EV_LANDING_PAIN, SURFACE_EVENTS};
    let group = |base: i32| (base..base + SURFACE_EVENTS).contains(&event);
    if group(EV_LANDING) {
        return Some(0.0 - parm as f32);
    }
    if !group(EV_LANDING_PAIN) {
        return None;
    }
    let (min, max) = fall;
    let h = parm as f32 * 0.01 * (max - min) + min;
    if h <= 12.0 {
        return None;
    }
    let n = ((h - 12.0) / 26.0 * 4.0 + 4.0) as i32;
    match n {
        ..1 => None,
        1..25 => Some(0.0 - n as f32),
        _ => Some(-24.0),
    }
}

/// `cg + 0x284dc` (its cg.time) and `0x284d8` (the change, negative down).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Land {
    pub time_ms: i32,
    pub change: f32,
}

impl Land {
    pub fn land(&mut self, change: f32, now: i32) {
        *self = Land {
            time_ms: now,
            change,
        };
    }

    /// `CG_CalcViewValues`' dip of the eye (Mac 0x1d3b28). A landing ahead of the clock is moved
    /// 450 ms back, that frame still dipping by its negative time.
    pub fn eye(&mut self, now: i32) -> f32 {
        let dt = now.wrapping_sub(self.time_ms) as f32;
        if dt < 0.0 {
            self.time_ms = now.wrapping_sub(450);
        }
        if dt < 150.0 {
            dt / 150.0 * self.change
        } else if dt < 450.0 {
            ((dt - 150.0) / -300.0 + 1.0) * self.change
        } else {
            0.0
        }
    }

    /// `CG_AddViewWeapon`'s further drop of the gun (Mac 0x1da2f8) on the world z of its origin, in
    /// whole milliseconds.
    pub fn gun(&self, now: i32) -> f32 {
        let dt = now.wrapping_sub(self.time_ms);
        if dt < 150 {
            0.25 * self.change * dt as f32 / 150.0
        } else if dt < 450 {
            0.25 * self.change * (450 - dt) as f32 / 300.0
        } else {
            0.0
        }
    }
}

/// `cg + 0x284d4` (its cg.time) and `0x284d0` (the change, units up), set by `EV_STEP_VIEW`
/// (cod2-movement.md 18).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Step {
    pub time_ms: i32,
    pub change: f32,
}

impl Step {
    /// `CG_EntityEvent`'s `EV_STEP_VIEW` arm (Mac 0x1e4650): `parm - 128` on top of 0.9 of what is
    /// left of the last step.
    pub fn step(&mut self, parm: i32, now: i32) {
        let dt = now.wrapping_sub(self.time_ms);
        let left = if dt < 100 {
            (100 - dt) as f32 * self.change / 100.0 * 0.9
        } else {
            0.0
        };
        self.change = fguard::clamp(left + (parm - 128) as f32, -16.0, 24.0);
        self.time_ms = now;
    }

    /// `CG_CalcViewValues`' offset of the eye's z (Mac 0x1d3b28). A step ahead of the clock is
    /// restamped `now`, that frame still offset by its negative time.
    pub fn eye(&mut self, now: i32) -> f32 {
        let dt = now.wrapping_sub(self.time_ms);
        if dt < 0 {
            self.time_ms = now;
        } else if dt >= 100 {
            return 0.0;
        }
        (100 - dt) as f32 * self.change / -100.0
    }
}

/// `CG_EntityEvent` (Mac 0x1e4650); an `EV_EARTHQUAKE`'s `angles2[0]` is the scale and `angles2[1]`
/// the radius, as `GScr_Earthquake` (lnxded 0x81161ba) writes them.
pub fn quake_of(ev: &Event2) -> Option<Quake> {
    let (scale, duration_ms, radius) = match ev.event {
        EV_FIRE_WEAPON_MG42 => (0.05, 100, 100.0),
        EV_EARTHQUAKE => (ev.angles2[0], ev.time, ev.angles2[1]),
        _ => return None,
    };
    Some(Quake {
        start_ms: 0,
        scale,
        duration_ms: duration_ms as f32,
        radius,
        origin: ev.pos,
    })
}

/// What one frame of [`ViewFx`] hands the camera, the HUD and the sound.
pub struct ViewOut {
    pub eye: Vec3,
    /// The drawn angles (pitch, yaw, roll degrees).
    pub angles: [f32; 3],
    /// `CG_GetViewFov`'s horizontal fov at 4:3.
    pub fov: f32,
    /// The scope overlay's alpha; the view weapon is not drawn while it is `Some`.
    pub overlay: Option<f32>,
    pub shock: ShockFrame,
    /// The view weapon's model to view space.
    pub gun: Mat4,
    /// `None` with no view weapon up.
    pub breath: Option<cod2_shock::BreathFrame>,
}

pub struct ViewFx {
    quakes: Quakes,
    shock: ShellShock,
    latch: SightLatch,
    gun: GunState,
    /// The life `gun` sways in (`spawn_key`).
    spawn: Option<vcod_common::net::snapshot::ViewOwner>,
    pub breath: cod2_shock::HoldBreath,
    /// The last frame's `cg.time`, for `cg.frametime` (Mac 0x1d4a50).
    last_ms: Option<i32>,
    /// A console `cg_shellshock`'s arguments, run on the next frame's
    /// clock.
    pub shock_command: Option<Vec<String>>,
}

impl Default for ViewFx {
    fn default() -> Self {
        ViewFx {
            quakes: Quakes::default(),
            shock: cod2_shock::state(),
            latch: SightLatch::default(),
            gun: GunState::default(),
            spawn: None,
            breath: cod2_shock::HoldBreath::default(),
            last_ms: None,
            shock_command: None,
        }
    }
}

impl ViewFx {
    /// A map load is a fresh cgame: no quake carries over, the shock records reload off the new
    /// configstrings.
    pub fn reset(&mut self) {
        self.breath.reset();
        *self = ViewFx {
            shock: self.shock.restart_cgame(),
            breath: std::mem::take(&mut self.breath),
            shock_command: self.shock_command.take(),
            ..ViewFx::default()
        };
    }

    /// The view weapon's sight keys.
    pub fn sight_def(f: &Frame, weapons: &LevelWeapons) -> Option<(SightDef, GunKeys)> {
        Some(weapons.get(weapons.in_view(&f.snap.ps))?.sight)
    }

    /// The shellshock at cg.time `now`, once a frame and before [`Self::frame`]: the HUD's scope
    /// leaves the view by its kick.
    pub fn shellshock(&mut self, f: &Frame, fs: &Pk3Fs, now: i32) -> ShockFrame {
        // `CG_ShellShock_f` (Mac 0x1d2e3c): record 0 at cg.time.
        if let Some(args) = self.shock_command.take() {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            match self.shock.command(fs, &args, now) {
                Err(e) if !e.is_empty() => crate::console::log::print(&e),
                _ => {}
            }
        }
        // `CG_DrawActiveFrame` (Mac 0x1d4a50) reads `cg.snap`'s; index 0 is the console's record.
        let raw = &f.older_ps().raw;
        let fields = (
            raw.i32_at(ps!("shellshockIndex")),
            raw.i32_at(ps!("shellshockTime")),
            raw.i32_at(ps!("shellshockDuration")),
        );
        let cs = f.configstrings;
        self.shock.frame(
            fs,
            |i| {
                (1..16)
                    .contains(&i)
                    .then(|| cs.get(cod2_shock::CS_SHELLSHOCKS + i as usize))
            },
            fields,
            now,
        )
    }

    /// The channel volumes `setChannelVolumes` takes off shellshock record `index`.
    pub fn shock_volumes(
        &mut self,
        cs: &[String],
        fs: &Pk3Fs,
        index: usize,
    ) -> Option<ChannelVolumes> {
        let name = cs.get(cod2_shock::CS_SHELLSHOCKS + index)?;
        self.shock.volumes(fs, index, name)
    }

    /// One frame. `first_person` false (a turret's or a free spectator's view) skips
    /// `BG_CalculateViewAngles`; the view kick is already in `angles`; `land_z` is [`Land::gun`]'s
    /// drop, `camera` [`crate::cod2_viewmodel::ViewTags::camera`], `kick` the HUD's damage kick.
    #[expect(clippy::too_many_arguments)]
    pub fn frame(
        &mut self,
        f: &Frame,
        fs: &Pk3Fs,
        weapons: &LevelWeapons,
        events: &[Event2],
        kick: &DamageKick,
        (mut eye, angles): (Vec3, [f32; 3]),
        camera: Mat4,
        shock: ShockFrame,
        first_person: bool,
        cg_fov: f32,
        gun_kick: [f32; 2],
        predicted: bool,
        held: bool,
        land_z: f32,
        bob: Bob,
    ) -> ViewOut {
        let now = f.time_ms;
        // `cg.oldTime` starts at 0, so a demo's first frame is as long as the server time, a held
        // one's 0 (cod2-hud.md 18). Our own clock starts with the life ([`GunState::respawn`]).
        let first = if predicted || held { now } else { 0 };
        let last = self.last_ms.replace(now).unwrap_or(first);
        let msec = now.saturating_sub(last).max(0);
        for ev in events {
            if let Some(q) = quake_of(ev) {
                self.quakes.start(q, now);
            }
        }
        let defs = Self::sight_def(f, weapons);
        let def = defs.map(|(d, _)| d);
        let ps = &f.snap.ps;
        let pos = crate::cod2_viewmodel::pos_frac(f, predicted);
        let mut pm = match predicted {
            true => PlayerState::from_wire(&ps.raw),
            false => interpolated(f),
        };
        pm.view_angles = angles;
        let mut ws = WeaponState::from_wire(&ps.raw);
        ws.pos_frac = pos;
        let inp = AimInput {
            ps: &pm,
            ws: &ws,
            defs: weapons.params(),
            level_time: now,
            msec,
            bob: &bob,
        };
        let spawn = spawn_key(&ps.raw);
        if self.spawn.replace(spawn) != Some(spawn) {
            self.gun.respawn(predicted);
            self.quakes.reset();
        }
        self.gun.aim.kick_time = kick.time;
        self.gun.aim.kick_pitch = kick.pitch;
        self.gun.aim.kick_roll = kick.roll;
        let mut out = angles;
        if first_person && ps.eflags & EF_TURRET == 0 && ps.pm_type < PM_INTERMISSION {
            let a = self.gun.aim.view_offsets(&inp, aim::get_speed(&pm, now));
            for (o, d) in out.iter_mut().zip(a) {
                *o += d;
            }
        }
        let shake = self.quakes.shake(now, eye, false).0;
        for (o, d) in out.iter_mut().zip(shake) {
            *o += d;
        }
        // The gun hangs off the view before `camera` and the kick turn it (cod2-hud.md 17.5).
        let hung = out;
        crate::play::view::ride_camera(&mut eye, &mut out, camera);
        out = kicked_angles(out, shock.kick);
        let mut breath = None;
        let mut place = Mat4::IDENTITY;
        match defs {
            Some((_, keys))
                if first_person && ps.eflags & EF_TURRET == 0 && ps.pm_type < PM_SPECTATOR =>
            {
                let recoil = [gun_kick[0], gun_kick[1], 0.0];
                let mut g = self.gun.step(&inp, &keys, shock.left_ms, recoil);
                // `CG_AddPlayerWeapon` (Mac 0x1d9c8e) runs the breath off the
                // view weapon whether or not it draws.
                let vols = self.breath.volumes(fs);
                breath = Some(self.breath.step(
                    cod2_shock::BreathDvars::COD2,
                    ps.pm_flags & cod2_shock::PMF_BREATH != 0,
                    msec,
                    vols,
                ));
                if land_z != 0.0 {
                    // Along (forward, left, up) of the gun's view.
                    let [f, r, u] = vcod_common::x87::angle_vectors(Vec3::from(hung));
                    g.offset[0] += land_z * f.z;
                    g.offset[1] -= land_z * r.z;
                    g.offset[2] += land_z * u.z;
                }
                let [f, l, u] =
                    vcod_common::pmove::aim::angles_to_axis_msvc(g.angles).map(Vec3::from);
                place = Mat4::from_translation(Vec3::from(g.offset))
                    * Mat4::from_mat3(Mat3::from_cols(f, l, u));
            }
            _ => {}
        }
        let fov = view_fov(cg_fov, ps.pm_type, ps.eflags, def.as_ref(), pos, self.latch);
        let overlay = def
            .as_ref()
            .and_then(|d| d.overlay_alpha(pos, self.latch.zooming_in));
        // `CG_AddViewWeapon` steps the latch after the view is set.
        self.latch.step(def.is_some_and(|d| d.ads), pos);
        let gun = crate::cod2_viewmodel::view_axes()
            * Mat4::from_mat3(unkicked(shock.kick))
            * camera.inverse()
            * place;
        ViewOut {
            eye,
            angles: out,
            fov,
            overlay,
            shock,
            gun,
            breath,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_cod2::net::PlayerState2;

    #[test]
    fn a_step_lowers_the_eye_and_eases_back() {
        let mut s = Step::default();
        assert_eq!(s.eye(1000), 0.0);
        s.step(128 + 8, 1000);
        assert_eq!(s.change, 8.0);
        assert_eq!(s.eye(1000), -8.0);
        assert_eq!(s.eye(1050), -4.0);
        assert_eq!(s.eye(1100), 0.0);
        s.step(128 + 8, 2000);
        s.step(128 + 18, 2050);
        assert!((s.change - 21.6).abs() < 1e-5, "{}", s.change);
        s.step(128 + 18, 2050);
        assert_eq!(s.change, 24.0);
        s.step(128 - 20, 3000);
        assert_eq!(s.change, -16.0);
        assert!((s.eye(3020) - 12.8).abs() < 1e-5);
    }

    /// `(h - 12) / 26 * 4 + 4` for heights between 256 and 480, capped at 24.
    #[test]
    fn a_landing_sinks_by_its_parm_or_height() {
        use vcod_cod2::net::events::{EV_FOOTSTEP_RUN, EV_LANDING, EV_LANDING_PAIN};
        let fall = (256.0, 480.0);
        assert_eq!(land_change(EV_LANDING + 5, 9, fall), Some(-9.0));
        assert_eq!(land_change(EV_LANDING_PAIN, 0, fall), Some(-24.0));
        assert_eq!(
            land_change(EV_LANDING_PAIN + 22, 50, (12.0, 50.0)),
            Some(-6.0)
        );
        assert_eq!(land_change(EV_LANDING_PAIN, 0, (10.0, 20.0)), None);
        assert_eq!(land_change(EV_FOOTSTEP_RUN, 9, fall), None);
    }

    #[test]
    fn the_landing_dips_the_eye_and_the_gun() {
        let mut l = Land::default();
        l.land(-12.0, 1000);
        assert_eq!(l.eye(1000), 0.0);
        assert_eq!(l.eye(1075), -6.0);
        assert_eq!(l.gun(1075), -1.5);
        assert_eq!(l.eye(1150), -12.0);
        assert_eq!(l.eye(1300), -6.0);
        assert_eq!(l.gun(1300), -1.5);
        assert_eq!(l.eye(1450), 0.0);
        assert_eq!(l.gun(1450), 0.0);
        l.land(-12.0, 2000);
        assert_eq!(l.eye(1925), 6.0);
        assert_eq!(l.time_ms, 1925 - 450);
        assert_eq!((l.eye(1925), l.gun(1925)), (0.0, 0.0));
        l.land(-12.0, 0);
        let at = [0; 2].map(|_| l.eye(i32::MIN + 5));
        assert_eq!(at[1], 0.0, "the clock far below the landing: {at:?}");
    }

    fn scope() -> SightDef {
        SightDef {
            ads: true,
            overlay: true,
            zoom_fov: 20.0,
            zoom_in_frac: 0.05,
            zoom_out_frac: 0.05,
        }
    }

    #[test]
    fn the_fov_zooms_past_the_fraction() {
        let d = scope();
        let l = SightLatch { zooming_in: true };
        assert_eq!(view_fov(80.0, 0, 0, Some(&d), 0.0, l), 80.0);
        assert_eq!(view_fov(80.0, 0, 0, Some(&d), 0.9, l), 80.0);
        let half = view_fov(80.0, 0, 0, Some(&d), 0.975, l);
        assert!((half - 50.0).abs() < 1e-3, "{half}");
        assert_eq!(view_fov(80.0, 0, 0, Some(&d), 1.0, l), 20.0);
        assert_eq!(view_fov(80.0, 0, 0x100, Some(&d), 1.0, l), 55.0);
        assert_eq!(view_fov(80.0, 5, 0, Some(&d), 1.0, l), 90.0);
        // A hip-only weapon never zooms.
        let hip = SightDef { ads: false, ..d };
        assert_eq!(view_fov(80.0, 0, 0, Some(&hip), 1.0, l), 80.0);
    }

    #[test]
    fn the_overlay_follows_the_zoom() {
        let d = scope();
        let mut l = SightLatch::default();
        l.step(true, 0.0);
        assert!(l.zooming_in);
        l.step(true, 0.5);
        assert!(l.zooming_in);
        l.step(true, 1.0);
        assert!(!l.zooming_in);
        assert_eq!(d.overlay_alpha(0.95, true), None);
        assert_eq!(d.overlay_alpha(1.0, true), Some(1.0));
        let a = d.overlay_alpha(0.975, true).unwrap();
        assert!((a - 0.5).abs() < 1e-4, "{a}");
        let plain = SightDef {
            overlay: false,
            ..d
        };
        assert_eq!(plain.overlay_alpha(1.0, true), None);
    }

    /// `damageCount * 0.2`, at least 5 and at most 90.
    #[test]
    fn the_damage_kick_splits_along_the_view() {
        let axis = [Vec3::X, Vec3::Y, Vec3::Z];
        let k = DamageKick::feedback(255, 255, 100, axis, 1000, 2000);
        assert_eq!(
            (k.pitch, k.roll, k.time, k.flash_until),
            (-20.0, 0.0, 1000, 2500)
        );
        // Travelling along +x (yaw 0): all pitch, `count` 10 floored at 5.
        let k = DamageKick::feedback(0, 0, 10, axis, 0, 0);
        assert!((k.pitch - 5.0).abs() < 1e-5 && k.roll.abs() < 1e-5, "{k:?}");
        // Along +y (yaw 90, byte 63.75 is not a byte: 64 is 90.35).
        let k = DamageKick::feedback(64, 0, 1000, axis, 0, 0);
        assert!(k.pitch.abs() < 1.0 && (k.roll + 90.0).abs() < 0.1, "{k:?}");
    }

    #[test]
    fn the_red_flash_fades_with_the_kick() {
        let k = DamageKick {
            time: 0,
            pitch: -20.0,
            roll: 0.0,
            flash_until: 1500,
        };
        assert_eq!(k.flash(1000), Some([0.2, 0.0, 0.0, 0.7]));
        // 125 ms left: 125 * 20 / 500 = 5, still full.
        assert_eq!(k.flash(1375), Some([0.2, 0.0, 0.0, 0.7]));
        let a = k.flash(1450).unwrap()[3];
        assert!((a - 0.28).abs() < 1e-5, "{a}");
        assert_eq!(k.flash(1500), None);
        let _ = k.flash(i32::MIN);
        let k = DamageKick::feedback(0, 0, 10, [Vec3::X, Vec3::Y, Vec3::Z], 0, i32::MAX);
        assert_eq!(k.flash_until, i32::MIN + 499, "a hit as the clock wraps");
    }

    fn scoped_rifle() -> LevelWeapons {
        crate::play::cod2_weapons::tests::level(&[(
            "scope_mp",
            "\\aimDownSight\\1\\adsOverlayReticle\\crosshair\\adsIdleAmount\\20\\hipIdleAmount\\40\\\
             adsIdleSpeed\\1\\hipIdleSpeed\\1\\idleCrouchFactor\\0.6\\adsBobFactor\\1",
        )])
    }

    /// A body in its `life` with the scope in hand, `words` in its playerstate.
    fn body(life: i32, words: &[(&str, u32)]) -> PlayerState2 {
        use vcod_cod2::net::delta::field_index;
        use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;
        let mut raw = PlayerState2::default();
        for (n, v) in [("weapon", 1)].iter().chain(words) {
            raw.f[field_index(&PLAYER_STATE_FIELDS, n)] = *v;
        }
        raw.stats[5] = life;
        raw
    }

    /// One frame of an own [`body`]: what the view adds to the predicted angles.
    fn turned(
        fx: &mut ViewFx,
        life: i32,
        words: &[(&str, u32)],
        kick: &DamageKick,
        now: i32,
    ) -> [f32; 3] {
        let still = (Mat4::IDENTITY, [0.0; 2]);
        drawn(fx, &body(life, words), None, still, kick, (now, false)).angles
    }

    /// One frame on `raw`, halfway from `from` when the body is a followed one.
    fn drawn(
        fx: &mut ViewFx,
        raw: &PlayerState2,
        from: Option<&PlayerState2>,
        (camera, shock_kick): (Mat4, [f32; 2]),
        kick: &DamageKick,
        (now, held): (i32, bool),
    ) -> ViewOut {
        use vcod_cod2::net::view::{PlayerView, SnapshotView};
        let weapons = scoped_rifle();
        let snap = |raw| SnapshotView {
            message_num: 0,
            server_time: vcod_common::net::Msec::from_raw(now),
            snap_flags: 0,
            ps: PlayerView::new(raw, 0),
            entities: Vec::new(),
            clients: Vec::new(),
        };
        let prev = from.map(snap);
        let f = Frame {
            snap: &snap(raw),
            prev: prev.as_ref(),
            time_ms: now,
            frac: 0.5,
            configstrings: &crate::play::cod2_weapons::tests::cs_weapons("scope_mp"),
        };
        let view = (Vec3::ZERO, [0.0; 3]);
        let (fs, bob) = (Pk3Fs::empty(), Bob::default());
        fx.frame(
            &f,
            &fs,
            &weapons,
            &[],
            kick,
            view,
            camera,
            ShockFrame {
                kick: shock_kick,
                ..ShockFrame::rest()
            },
            true,
            80.0,
            [0.0; 2],
            from.is_none(),
            held,
            0.0,
            bob,
        )
    }

    /// `CG_InterpolatePlayerState` (Mac 0x1dd8b2).
    #[test]
    fn a_followed_players_gun_moves_between_snapshots() {
        let at = |bob: u32, height: f32, lean: f32, speed: f32| {
            let words = [
                ("bobCycle", bob),
                ("viewHeightCurrent", height.to_bits()),
                ("viewHeightTarget", 60),
                ("leanf", lean.to_bits()),
                ("velocity[0]", speed.to_bits()),
            ];
            body(1, &words)
        };
        let gun = |raw: &PlayerState2, from: Option<&PlayerState2>| {
            let kick = DamageKick::default();
            let still = (Mat4::IDENTITY, [0.0; 2]);
            drawn(
                &mut ViewFx::default(),
                raw,
                from,
                still,
                &kick,
                (1000, false),
            )
            .gun
        };
        let (old, new) = (at(40, 40.0, 0.0, 100.0), at(80, 60.0, 1.0, 200.0));
        let half = at(60, 50.0, 0.5, 150.0);
        let mid = gun(&half, Some(&half));
        assert_ne!(gun(&new, Some(&new)), mid);
        assert_eq!(gun(&new, Some(&old)), mid, "halfway, followed");
    }

    /// `CG_DrawShellShockSavedScreenBlend` (Mac 0x1d6e64) off `cg.snap`'s playerstate.
    #[test]
    fn a_blasts_shock_starts_once_cg_snap_has_it() {
        use vcod_cod2::net::view::{PlayerView, SnapshotView};
        let mut fs = Pk3Fs::empty();
        let file = cod2_shock::tests::DEFAULT_SHOCK.as_bytes().to_vec();
        fs.overlay("shock/default.shock", file);
        let mut cs = crate::play::cod2_weapons::tests::cs_weapons("scope_mp");
        cs.apply_command(format!("d {} default", cod2_shock::CS_SHELLSHOCKS + 1).as_bytes());
        let snap = |ms: i32, life: i32, shocked: bool| {
            let words = [
                ("shellshockIndex", 1),
                ("shellshockTime", 1050),
                ("shellshockDuration", 1500),
            ];
            let raw = body(life, if shocked { &words } else { &[] });
            SnapshotView {
                message_num: 0,
                server_time: vcod_common::net::Msec::from_raw(ms),
                snap_flags: 0,
                ps: PlayerView::new(&raw, 0),
                entities: Vec::new(),
                clients: Vec::new(),
            }
        };
        let mut fx = ViewFx::default();
        let mut blend = |older: &SnapshotView, newer: &SnapshotView, time_ms: i32| {
            let f = Frame {
                snap: newer,
                prev: Some(older),
                time_ms,
                frac: 0.5,
                configstrings: &cs,
            };
            fx.shellshock(&f, &fs, time_ms).blend_ms
        };
        let (calm, hit) = (snap(1000, 1, false), snap(1050, 1, true));
        assert_eq!(blend(&calm, &hit, 1020), None, "the blast's first pictures");
        let next = snap(1100, 1, true);
        assert_eq!(blend(&hit, &next, 1066), Some(0), "the first copy");
        assert_eq!(blend(&hit, &next, 1083), Some(400), "the trail");
        // A respawn's playerstate replaces `cg.snap`'s.
        let spawned = snap(1150, 2, false);
        assert_eq!(blend(&next, &spawned, 1120), None, "a new life");
    }

    #[test]
    fn the_hands_tag_camera_and_a_shock_turn_the_view_and_not_the_gun() {
        let kick = DamageKick {
            time: 900,
            pitch: -10.0,
            roll: 0.0,
            flash_until: 0,
        };
        let raw = body(1, &[("velocity[0]", 100f32.to_bits())]);
        let at = |camera, shock| {
            let turn = (camera, shock);
            drawn(
                &mut ViewFx::default(),
                &raw,
                None,
                turn,
                &kick,
                (1000, false),
            )
        };
        let axes = crate::cod2_viewmodel::view_axes();
        let world = |o: &ViewOut| {
            let view = vcod_common::pmove::aim::angles_to_axis_msvc(o.angles).map(Vec3::from);
            let turn = Mat4::from_mat3(Mat3::from_cols(view[0], view[1], view[2]));
            (o.eye, turn * axes.inverse() * o.gun)
        };
        // 10 degrees to the left, 2 units along the view.
        let camera = Mat4::from_translation(Vec3::X * 2.0) * Mat4::from_rotation_z(0.1745);
        let (rest, ridden) = (at(Mat4::IDENTITY, [0.0; 2]), at(camera, [0.0; 2]));
        assert!((rest.angles[0] + 10.0).abs() < 1e-3, "{:?}", rest.angles);
        let forward = |o: &ViewOut| vcod_common::x87::angle_vectors(Vec3::from(o.angles))[0];
        assert!((ridden.eye - forward(&rest) * 2.0).length() < 1e-4);
        let turn = forward(&ridden).angle_between(forward(&rest));
        assert!((turn - 0.1745).abs() < 1e-3, "{turn}");
        assert!(
            ridden.angles[2].abs() > 1.0,
            "a turn off a raised view rolls"
        );
        let shaken = at(camera, [0.03, -0.04]);
        let kicked = forward(&shaken).angle_between(forward(&ridden));
        assert!((kicked - 0.05).abs() < 1e-3, "{kicked}");
        let (_, gun) = world(&rest);
        for (what, out) in [("ridden", &ridden), ("in a shock", &shaken)] {
            let (eye, moved) = world(out);
            let moved = Mat4::from_translation(eye) * moved;
            assert!(moved.abs_diff_eq(gun, 1e-3), "{what}: {moved} for {gun}");
        }
    }

    #[test]
    fn the_view_kick_rises_and_falls() {
        let kick = DamageKick {
            time: 1000,
            pitch: -10.0,
            roll: 4.0,
            flash_until: 0,
        };
        let mut fx = ViewFx::default();
        let mut at = |t: i32| turned(&mut fx, 1, &[], &kick, t);
        assert_eq!(at(1000), [0.0; 3]);
        let peak = at(1100);
        assert!((peak[0] + 10.0).abs() < 1e-5 && (peak[2] - 4.0).abs() < 1e-5);
        // r = 0.5: 1 - lean(0.5) = 0.25.
        let mid = at(1300);
        assert!((mid[0] + 2.5).abs() < 1e-5, "{mid:?}");
        assert_eq!(at(1500), [0.0; 3]);
    }

    #[test]
    fn a_scope_sways_while_sighted() {
        let none = DamageKick::default();
        let mut fx = ViewFx::default();
        let one = 1.0f32.to_bits();
        let breath = ("holdBreathScale", one);
        let sighted = [breath, ("fWeaponPosFrac", one)];
        let mut peak = |life: i32, words: &[(&str, u32)], frames: std::ops::Range<i32>| {
            frames
                .map(|t| turned(&mut fx, life, words, &none, t * 16)[0].abs())
                .fold(0.0, f32::max)
        };
        assert_eq!(peak(1, &[breath], 0..200), 0.0, "at the hip");
        // `adsIdleAmount` 20 * 0.01: at most 0.2 degrees.
        let steady = peak(1, &sighted, 200..600);
        assert!(steady > 0.19 && steady <= 0.2 + 1e-5, "{steady}");
        assert_eq!(peak(1, &sighted[1..], 600..610), 0.0, "the breath held");
        let fresh = peak(2, &sighted, 610..1000);
        assert!(fresh < 0.01, "a new life sways up from 0: {fresh}");
        let mut last = || turned(&mut fx, 2, &sighted, &none, 999 * 16);
        assert_eq!(last(), last(), "a held demo's gun stands still");

        // The server's rounds in the third life, from `ClientSpawn`'s own 100 ms on.
        let (weapons, mut server) = (scoped_rifle(), aim::AimState::default());
        let mut round = |raw: &PlayerState2, msec: i32| {
            server.fire_angles(&AimInput {
                ps: &PlayerState::from_wire(raw),
                ws: &WeaponState::from_wire(raw),
                defs: weapons.params(),
                level_time: 0,
                msec,
                bob: &Bob::default(),
            })
        };
        round(&PlayerState2::default(), 100);
        for t in 1000..1400 {
            // At the hip until both stance factors, 100 ms apart, stand at 1; the sight keeps them.
            let words = if t < 1150 { &[breath][..] } else { &sighted };
            let drawn = turned(&mut fx, 3, words, &none, t * 16);
            let shot = round(&body(3, words), 16);
            if t >= 1150 {
                assert_eq!(drawn[..2], shot, "a round leaves along the drawn drift");
            }
        }
    }

    /// cod2-hud.md 18: `cg.oldTime` is 0 before the first frame, and `CG_Respawn` keeps the clock.
    #[test]
    fn a_demos_gun_drifts_on_the_server_time() {
        let breath = ("holdBreathScale", 1.0f32.to_bits());
        let sighted = [breath, ("fWeaponPosFrac", 1.0f32.to_bits())];
        let step = |fx: &mut ViewFx, life: i32, words: &[(&str, u32)], at: (i32, bool)| {
            let (raw, still) = (body(life, words), (Mat4::IDENTITY, [0.0; 2]));
            drawn(fx, &raw, Some(&raw), still, &DamageKick::default(), at).angles[0]
        };
        let mut fx = ViewFx::default();
        let mut pitch = |life, words: &[_], now| step(&mut fx, life, words, (now, false));
        // `adsIdleAmount` 20 at one 100th. A scope's clock is stepped by the view and by the gun.
        let drift = |clock: i32| 0.2 * (clock as f32 * 0.001).sin();
        let opened = pitch(1, &sighted, 10_000);
        assert!((opened - drift(10_000)).abs() < 1e-3, "opened: {opened}");
        for now in (10_050..13_000).step_by(50) {
            pitch(2, &[breath], now);
        }
        let second = pitch(2, &sighted, 13_000);
        assert!(
            (second - drift(25_950)).abs() < 1e-3,
            "his next life: {second}"
        );
        let mut fx = ViewFx::default();
        for _ in 0..2 {
            assert_eq!(step(&mut fx, 1, &sighted, (10_000, true)), 0.0, "held");
        }
    }

    #[test]
    fn an_earthquake_event_is_a_quake() {
        let ev = Event2 {
            entity: 70,
            event: EV_EARTHQUAKE,
            parm: 0,
            etype: 0,
            eflags: 0,
            weapon: 0,
            surf: 0,
            other_entity: 0,
            attacker: 1022,
            time: 2000,
            scale: 0,
            angles2: [0.3, 850.0],
            pos: Vec3::new(1.0, 2.0, 3.0),
            angles: Vec3::ZERO,
            from_ps: false,
        };
        let q = quake_of(&ev).unwrap();
        assert_eq!(
            (q.scale, q.duration_ms, q.radius, q.origin),
            (0.3, 2000.0, 850.0, ev.pos)
        );
        let mg = Event2 {
            event: EV_FIRE_WEAPON_MG42,
            ..ev
        };
        let q = quake_of(&mg).unwrap();
        assert_eq!((q.scale, q.duration_ms, q.radius), (0.05, 100.0, 100.0));

        let (mut fx, still) = (ViewFx::default(), DamageKick::default());
        let mut at = |life, now| turned(&mut fx, life, &[], &still, now);
        let rest = at(1, 1000);
        fx.quakes.start(q, 1000);
        let mut at = |life, now| turned(&mut fx, life, &[], &still, now);
        assert_ne!(at(1, 1016), rest, "it shakes");
        assert_eq!(at(2, 1032), rest, "`CG_Respawn` ends it");
    }

    /// A 15 degree zoom past 0.42 of the way in, `scope_overlay_german`.
    #[test]
    fn the_stock_sniper_rifle_zooms_under_its_overlay() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        let def = vcod_cod2::weapon::load(&fs, "kar98k_sniper_mp")
            .unwrap()
            .def;
        let d = SightDef::of(&def);
        assert!(d.ads && d.overlay);
        assert_eq!(
            (d.zoom_fov, d.zoom_in_frac, d.zoom_out_frac),
            (15.0, 0.42, 0.08)
        );
        let l = SightLatch { zooming_in: true };
        assert_eq!(view_fov(80.0, 0, 0, Some(&d), 1.0, l), 15.0);
        // `(1 - 0.58) / 0.42` in floats: a hair under 1, as retail's.
        assert!(d.overlay_alpha(1.0, true).is_some_and(|a| a > 0.9999));
        assert_eq!(d.overlay_alpha(0.5, true), None);
        // A plain rifle sights without an overlay.
        let plain = SightDef::of(&vcod_cod2::weapon::load(&fs, "kar98k_mp").unwrap().def);
        assert!(plain.ads && !plain.overlay);
        // The binoculars in front of the rifle.
        use vcod_cod2::net::delta::field_index;
        use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;
        use vcod_cod2::net::view::{PlayerView, SnapshotView};
        let cs = crate::play::cod2_weapons::tests::cs_weapons("kar98k_mp binoculars_mp");
        let mut weapons = LevelWeapons::default();
        weapons.ensure(&fs, &cs);
        let mut ps = PlayerState2::default();
        let mut set = |n: &str, v: i32| ps.f[field_index(&PLAYER_STATE_FIELDS, n)] = v as u32;
        set("weapon", 1);
        set("pm_flags", vcod_cod2::net::flags::PMF_BINOCULARS);
        let snap = SnapshotView {
            message_num: 0,
            server_time: vcod_common::net::Msec::from_raw(1000),
            snap_flags: 0,
            ps: PlayerView::new(&ps, 0),
            entities: Vec::new(),
            clients: Vec::new(),
        };
        let frame = Frame {
            snap: &snap,
            prev: None,
            time_ms: 1000,
            frac: 0.0,
            configstrings: &cs,
        };
        let d = ViewFx::sight_def(&frame, &weapons).map(|(d, _)| d);
        assert_eq!(view_fov(80.0, 0, 0, d.as_ref(), 1.0, l), 10.0);
    }
}
