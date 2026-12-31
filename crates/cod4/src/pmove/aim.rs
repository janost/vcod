//! The server's aim block and the shot's eye (docs/research/cod4-combat.md 3.2).
//!
//! `ClientThink_real` (`cod4_lnxded` 0x80a5c1a) works out, before `Pmove`, the pitch and yaw a
//! cmd's rounds leave along (gclient +0x30a4, +0x30a8): the view as the last cmd left it plus
//! `BG_CalculateViewAngles` (0x806523e), and on a sighted `aimDownSight` weapon without an overlay
//! that turned by `BG_CalculateWeaponAngles` (0x80659d0). `BG_WeaponFireRecoil` (0x80609fc) kicks
//! the spring off each fire event; `BG_GetPlayerViewOrigin` (0x805399c) is the eye a round starts
//! at.

use glam::Vec3;

use super::breath::diff_track;
use super::fpu::{angle_delta, d};
use super::{Bob, PlayerState, ef, pmf};
use vcod_common::fguard::{clamp, near, turns};

/// `PWF_USING_OFFHAND`: the view weapon is the offhand.
const USING_OFFHAND: u32 = 2;

/// The `WeaponDef` fields the block reads, at their 1.7 offsets (the reads
/// in the functions above).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AimKeys {
    /// +0x4ec `aimDownSight`, +0x438 `overlayReticle` not none.
    pub ads: bool,
    pub overlay: bool,
    /// +0x6cc.
    pub ads_aim_pitch: f32,
    /// +0x240, +0x264, +0x288: `standRot`, `duckedRot`, `proneRot`.
    pub rots: [[f32; 3]; 3],
    /// +0x2b0..+0x2b8: their `*RotMinSpeed`.
    pub rot_min: [f32; 3],
    /// +0x2a8, +0x2ac.
    pub pos_rot_rate: f32,
    pub pos_prone_rot_rate: f32,
    /// +0x48c, +0x490, +0x494, +0x498, +0x49c, +0x4a0.
    pub ads_idle_amount: f32,
    pub hip_idle_amount: f32,
    pub ads_idle_speed: f32,
    pub hip_idle_speed: f32,
    pub idle_crouch: f32,
    pub idle_prone: f32,
    /// +0x448, +0x44c.
    pub ads_bob_factor: f32,
    pub ads_view_bob_mult: f32,
    /// +0x4a4, +0x4a8: `gunMaxPitch`, `gunMaxYaw`.
    pub gun_max: [f32; 2],
    /// +0x4ac.. and +0x4c8..: `MaxAngle`, `LerpSpeed`, `PitchScale`,
    /// `YawScale`, `HorizScale`, `VertScale`.
    pub sway: [f32; 6],
    pub ads_sway: [f32; 6],
    /// +0x4c4.
    pub sway_shellshock_scale: f32,
    /// `GunKick` `Accel`, `SpeedMax`, `SpeedDecay`, `StaticDecay`: ads
    /// +0x6f0.., hip +0x738...
    pub ads_spring: [f32; 4],
    pub hip_spring: [f32; 4],
    /// `GunKickPitchMin/Max`, `YawMin/Max`: ads +0x6e0.., hip +0x728...
    pub ads_gun_kick: [f32; 4],
    pub hip_gun_kick: [f32; 4],
    /// +0x6dc, +0x724: `*GunKickReducedKickPercent`.
    pub ads_reduced_percent: f32,
    pub hip_reduced_percent: f32,
}

impl AimKeys {
    /// Off a zone weapon's 0x878-byte struct.
    pub fn from_raw(raw: &[u8; 0x878]) -> AimKeys {
        let i = |o: usize| i32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
        let f = |o: usize| f32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
        let v = |o: usize| [f(o), f(o + 4), f(o + 8)];
        let n6 = |o: usize| std::array::from_fn(|k| f(o + 4 * k));
        let n4 = |o: usize| std::array::from_fn(|k| f(o + 4 * k));
        AimKeys {
            ads: i(0x4ec) != 0,
            overlay: i(0x438) != 0,
            ads_aim_pitch: f(0x6cc),
            rots: [v(0x240), v(0x264), v(0x288)],
            rot_min: [f(0x2b0), f(0x2b4), f(0x2b8)],
            pos_rot_rate: f(0x2a8),
            pos_prone_rot_rate: f(0x2ac),
            ads_idle_amount: f(0x48c),
            hip_idle_amount: f(0x490),
            ads_idle_speed: f(0x494),
            hip_idle_speed: f(0x498),
            idle_crouch: f(0x49c),
            idle_prone: f(0x4a0),
            ads_bob_factor: f(0x448),
            ads_view_bob_mult: f(0x44c),
            gun_max: [f(0x4a4), f(0x4a8)],
            sway: n6(0x4ac),
            ads_sway: n6(0x4c8),
            sway_shellshock_scale: f(0x4c4),
            ads_spring: n4(0x6f0),
            hip_spring: n4(0x738),
            ads_gun_kick: n4(0x6e0),
            hip_gun_kick: n4(0x728),
            ads_reduced_percent: f(0x6dc),
            hip_reduced_percent: f(0x724),
        }
    }
}

/// `bg_viewKickScale`, `bg_viewKickMin` and `bg_viewKickMax` (cod4-combat.md 3.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewKick {
    pub scale: f32,
    pub min: f32,
    pub max: f32,
}

impl Default for ViewKick {
    fn default() -> Self {
        ViewKick {
            scale: 0.2,
            min: 5.0,
            max: 90.0,
        }
    }
}

impl ViewKick {
    /// Under the least first, as 1.7 tests it (0x445d25): a `min` over `max` wins.
    fn of(&self, count: i32) -> f32 {
        let kick = count as f32 * self.scale;
        if kick < self.min {
            self.min
        } else {
            kick.min(self.max)
        }
    }
}

/// What `P_DamageFeedback` (0x80a5156) leaves in the gclient: `damageTime` (+0x310c), `v_dmg_roll`
/// (+0x3110), `v_dmg_pitch` (+0x3114).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DamageKick {
    /// `level.time - 20` at the hit; 0 for none.
    pub time: i32,
    pub pitch: f32,
    pub roll: f32,
}

impl DamageKick {
    /// `count` is the damage's share of the max health, at most 127. The kick lies along the view's
    /// forward as pitch and against its left as roll; with no direction (`damage_fromWorld`) the
    /// pitch is `-kick`.
    pub fn feedback(
        count: i32,
        from: Option<Vec3>,
        view: [f32; 3],
        level_time: i32,
        kicks: &ViewKick,
    ) -> Self {
        let kick = kicks.of(count);
        let (pitch, roll) = match from {
            None => (-kick, 0.0),
            Some(from) => {
                let axis = vcod_common::x87::angles_to_axis(Vec3::from(view));
                let dot = |v: Vec3| vcod_common::x87::dot(from, v);
                (
                    (dot(axis[0]) * d(kick)) as f32,
                    (dot(axis[1]) * -d(kick)) as f32,
                )
            }
        };
        DamageKick {
            time: level_time - 20,
            pitch,
            roll,
        }
    }

    /// The kick's share at `t` ms past the hit: `GetLeanFraction` up over
    /// `deflect`, down over `ret`; `None` once it is over.
    fn ramp(t: f32, deflect: f32, ret: f32) -> Option<f64> {
        if t < deflect {
            return Some(lean_fraction(t / deflect));
        }
        let r = 1.0 - (t - deflect) / ret;
        (r > 0.0).then(|| 1.0 - lean_fraction(1.0 - r))
    }

    /// `BG_CalculateView_DamageKick` (inlined in 0x806523e): in over 100 ms, out over 400; pitch
    /// and roll.
    fn view(&self, a: &mut [f32; 3], frac: f32, overlay: bool, time: i32) {
        if self.time == 0 {
            return;
        }
        let mut f = -0.5 * frac + 1.0;
        if frac != 0.0 && overlay {
            f *= frac * 0.5 + 1.0;
        }
        let Some(l) = Self::ramp((time - self.time) as f32, 100.0, 400.0) else {
            return;
        };
        a[0] = (l * d(f) * d(self.pitch) + d(a[0])) as f32;
        a[2] = (l * d(f) * d(self.roll) + d(a[2])) as f32;
    }

    /// `BG_CalculateWeaponPosition_DamageKick` (inlined in 0x80659d0): in over `100 k` ms, out over
    /// `400 k`, with `k = frac / 2 + 0.5`; half the pitch, the roll against the yaw, half the roll.
    fn gun(&self, a: &mut [f32; 3], frac: f32, overlay: bool, time: i32) {
        if self.time == 0 {
            return;
        }
        let k = 0.5 * frac + 0.5;
        let scale = if frac != 0.0 && overlay {
            (frac * -0.75 + 1.0) * k
        } else {
            k
        };
        let Some(l) = Self::ramp((time - self.time) as f32, 100.0 * k, 400.0 * k) else {
            return;
        };
        let l = l * d(scale);
        a[0] = (d(self.pitch) * l * 0.5 + d(a[0])) as f32;
        a[1] = (d(a[1]) - d(self.roll) * l) as f32;
        a[2] = (l * d(self.roll) * 0.5 + d(a[2])) as f32;
    }
}

/// The gclient's aim state, zeroed by `ClientSpawn`: the damage kick, then the sway's last view,
/// offset and angles (+0x3118, +0x3124, +0x3130), the tilt (+0x313c), the idle factor (+0x3148),
/// the spring's angles and speeds (+0x314c, +0x3158) and the idle clock (+0x3164).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AimState {
    pub kick: DamageKick,
    pub sway_view: [f32; 3],
    pub sway_offset: [f32; 3],
    pub sway_angles: [f32; 3],
    pub move_ang: [f32; 3],
    pub idle_factor: f32,
    pub gun_offset: [f32; 3],
    pub gun_speed: [f32; 3],
    pub idle_time: i32,
}

/// `BG_GetViewmodelWeaponIndex`: the offhand while it is in hand.
pub fn view_weapon(ps: &PlayerState) -> u32 {
    if ps.weap_flags & USING_OFFHAND != 0 {
        ps.off_hand_index
    } else {
        ps.weapon
    }
}

/// `BG_GetSpeed` (0x8056c38): the flat speed, or on a ladder the climb once
/// 500 ms past the last jump.
pub fn get_speed(ps: &PlayerState, time: i32) -> f32 {
    if ps.pm_flags & pmf::LADDER != 0 {
        if time - ps.jump_time > 499 {
            return ps.velocity.z;
        }
        return 0.0;
    }
    (d(ps.velocity.y) * d(ps.velocity.y) + d(ps.velocity.x) * d(ps.velocity.x)).sqrt() as f32
}

/// `BG_GetBobCycle` (0x805f8ca): the byte as a turn, plus one.
pub fn bob_cycle(ps: &PlayerState) -> f32 {
    let x = std::f32::consts::PI * ((ps.bob_cycle & 0xff) as f32 / 255.0);
    x + x + std::f32::consts::TAU
}

/// The stance's `bg_bobAmplitude*` off `viewHeightTarget` and the sprint
/// flag.
fn amplitude(ps: &PlayerState, bob: &Bob) -> [f32; 2] {
    match ps.view_height_target {
        super::VIEW_PRONE => bob.prone,
        super::VIEW_CROUCH => bob.ducked,
        _ if ps.pm_flags & pmf::SPRINTING != 0 => bob.sprinting,
        _ => bob.standing,
    }
}

/// `BG_GetVerticalBobFactor` (0x805fac4): `(sinf(2c) + 0.2 sin(4c + pi/2))
/// * 0.75` of the capped amplitude, on the stack.
fn vertical_bob(ps: &PlayerState, bob: &Bob, cycle: f32, speed: f32, max: f32) -> f64 {
    let amp = (speed * amplitude(ps, bob)[1]).min(max);
    let a = (cycle + cycle).sin();
    let b = f64::from(std::f32::consts::FRAC_PI_2 + cycle * 4.0).sin() as f32;
    d(amp) * (d(a) + d(b) * d(0.2f32)) * 0.75
}

/// `BG_GetHorizontalBobFactor` (0x805fa4c): `sinf(c)` of the capped
/// amplitude.
fn horizontal_bob(ps: &PlayerState, bob: &Bob, cycle: f32, speed: f32, max: f32) -> f64 {
    let amp = (speed * amplitude(ps, bob)[0]).min(max);
    d(amp) * d(cycle.sin())
}

/// `GetLeanFraction` (0x81a91e8): `(2 - |f|) * f`, on the stack.
fn lean_fraction(f: f32) -> f64 {
    (2.0 - d(f.abs())) * d(f)
}

/// The pitch and yaw a round leaves along (`cg.gunPitch`, `iw3mp.exe` 0x45728f): the gun's, turned
/// by `weapon` off the `view`, up a sight without an overlay, else the view's.
pub fn gun_angles(ps: &PlayerState, held: &AimKeys, weapon: [f32; 3], view: [f32; 3]) -> [f32; 2] {
    if held.ads && ps.weapon_pos_frac != 0.0 && !held.overlay {
        let a = vcod_common::x87::angles_to_axis(Vec3::from(weapon));
        let b = vcod_common::x87::angles_to_axis(Vec3::from(view));
        // `AxisToAngles` (0x81951fe): the forward's pitch and yaw (cod4-combat.md 6.1).
        let forward = matrix_multiply(a, b)[0].to_array();
        let [pitch, yaw, _] = vcod_common::x87::vectoangles_1_7(forward);
        return [pitch, yaw];
    }
    [view[0], view[1]]
}

/// `BG_GetPlayerViewOrigin` (0x805399c) off a turret: the eye, the vertical bob on z, the
/// horizontal along the view's right, then `AddLeanToPosition` (0x81a9f8e), never under 8 above the
/// feet.
pub fn view_origin(ps: &PlayerState, bob: &Bob, time: i32) -> Vec3 {
    let mut o = ps.origin;
    o.z += ps.view_height_current;
    let cycle = bob_cycle(ps);
    let speed = get_speed(ps, time);
    o.z = (vertical_bob(ps, bob, cycle, speed, bob.max) + d(o.z)) as f32;
    let h = horizontal_bob(ps, bob, cycle, speed, bob.max) as f32;
    let right = vcod_common::x87::angle_vectors_libm(Vec3::from(ps.view_angles))[1];
    o = Vec3::new(
        (d(right.x) * d(h) + d(o.x)) as f32,
        (d(right.y) * d(h) + d(o.y)) as f32,
        (d(right.z) * d(h) + d(o.z)) as f32,
    );
    if ps.leanf != 0.0 {
        let f = lean_fraction(ps.leanf) as f32;
        let ang = Vec3::new(0.0, ps.view_angles[1], 16.0 * f);
        let right = vcod_common::x87::angle_vectors_libm(ang)[1];
        let s = f * 20.0;
        o = Vec3::new(
            (d(right.x) * d(s) + d(o.x)) as f32,
            (d(right.y) * d(s) + d(o.y)) as f32,
            (d(right.z) * d(s) + d(o.z)) as f32,
        );
    }
    let floor = d(ps.origin.z) + 8.0;
    if floor > d(o.z) {
        o.z = floor as f32;
    }
    o
}

/// The stance index off `eFlags`: 0 standing, 1 crouched, 2 prone.
fn stance(ps: &PlayerState) -> usize {
    if ps.e_flags & ef::PRONE != 0 {
        2
    } else if ps.e_flags & ef::CROUCH != 0 {
        1
    } else {
        0
    }
}

/// `cur` toward `goal` by `rate * dt` of the gap, at least 0.1 a second, never past it.
pub fn ease(cur: f32, goal: f32, rate: f32, dt: f32) -> f32 {
    if cur == goal {
        return cur;
    }
    let step = (goal - cur) * dt * rate;
    if cur < goal {
        let v = cur + step.max(0.1 * dt);
        if goal < v { goal } else { v }
    } else {
        let v = cur + step.min(-0.1 * dt);
        if v < goal { goal } else { v }
    }
}

/// The idle drift's amount and speed: blended by the sight on an
/// `aimDownSight` weapon, 80 and 1 for a weapon with no hip amount.
fn idle_amount(k: &AimKeys, frac: f32) -> (f32, f32) {
    if k.ads {
        (
            (k.ads_idle_amount - k.hip_idle_amount) * frac + k.hip_idle_amount,
            (k.ads_idle_speed - k.hip_idle_speed) * frac + k.hip_idle_speed,
        )
    } else if k.hip_idle_amount == 0.0 {
        (80.0, 1.0)
    } else {
        (k.hip_idle_amount, k.hip_idle_speed)
    }
}

/// The idle factor's stance target.
fn idle_target(k: &AimKeys, ps: &PlayerState) -> f32 {
    match stance(ps) {
        2 => k.idle_prone,
        1 => k.idle_crouch,
        _ => 1.0,
    }
}

/// The idle factor eased toward its target at 0.5 a second.
fn ease_idle_factor(cur: &mut f32, target: f32, dt: f32) {
    if *cur == target {
        return;
    }
    if *cur < target {
        *cur = (d(0.5f32) * d(dt) + d(*cur)) as f32;
        if target < *cur {
            *cur = target;
        }
    } else {
        *cur = (d(-0.5f32) * d(dt) + d(*cur)) as f32;
        if *cur < target {
            *cur = target;
        }
    }
}

/// The weapon bob's angles (`..._BobOffset`, `View_BobAngles`): the cycle a quarter turn on, 0.16
/// of the speed, capped at 10, scaled by `adsBobFactor` up the sight; the roll never up.
fn bob_angles(ps: &PlayerState, bob: &Bob, k: &AimKeys, xyspeed: f32) -> [f64; 3] {
    let cycle =
        (f64::from(std::f32::consts::FRAC_PI_4) + d(bob_cycle(ps)) + std::f64::consts::TAU) as f32;
    let cycle = (d(cycle) + std::f64::consts::TAU) as f32;
    let speed = xyspeed * 0.16;
    let mut p = -(vertical_bob(ps, bob, cycle, speed, 10.0) as f32);
    let mut y = -horizontal_bob(ps, bob, cycle, speed, 10.0) as f32 as f64;
    let c2 = (d(cycle) - 0.471_238_94) as f32;
    let h = horizontal_bob(ps, bob, c2, speed * 1.5, 10.0);
    let mut r = if -h < 0.0 { 0.0 } else { h };
    let frac = d(ps.weapon_pos_frac);
    if frac != 0.0 {
        let s = 1.0 - (1.0 - d(k.ads_bob_factor)) * frac;
        p = (d(p) * s) as f32;
        y *= s;
        r *= s;
    }
    [d(p), y, r]
}

impl AimState {
    /// `BG_CalculateViewAngles` (0x806523e); the client's 0x41bf10 is the same
    /// (cod4-client-view.md 17).
    pub fn view_offsets(
        &mut self,
        ps: &PlayerState,
        bob: &Bob,
        k: &AimKeys,
        xyspeed: f32,
        dt: f32,
        time: i32,
    ) -> [f32; 3] {
        let mut a = [0f32; 3];
        let frac = ps.weapon_pos_frac;
        self.kick.view(&mut a, frac, k.overlay, time);
        if k.overlay {
            let (amount, speed) = idle_amount(k, frac);
            let target = idle_target(k, ps);
            // Both callers drop the eased factor: only the gun's half keeps
            // one (0x80a5fda reads the gclient's again).
            let mut factor = self.idle_factor;
            if frac != 0.0 {
                ease_idle_factor(&mut factor, target, dt);
            }
            let scale = amount * factor * frac * ps.hold_breath_scale;
            let ran = (ps.hold_breath_scale * dt * 1000.0 * speed) as i32;
            self.idle_time = self.idle_time.wrapping_add(ran);
            let t = self.idle_time as f32;
            a[1] = (d((0.0007f32 * t).sin()) * d(scale) * 0.01 + d(a[1])) as f32;
            a[0] = (d(scale) * d((0.001f32 * t).sin()) * 0.01 + d(a[0])) as f32;
            let [p, y, r] = bob_angles(ps, bob, k, xyspeed);
            let f = d(frac);
            a[0] = (p * f + d(a[0])) as f32;
            a[1] = (y * f + d(a[1])) as f32;
            a[2] = (r * f + d(a[2])) as f32;
        }
        if ps.e_flags & ef::TURRET == 0 && frac != 0.0 && k.ads_view_bob_mult != 0.0 {
            let cycle = bob_cycle(ps);
            let v = vertical_bob(ps, bob, cycle, xyspeed, 45.0) as f32;
            a[0] -= frac * k.ads_view_bob_mult * v;
            let h = horizontal_bob(ps, bob, cycle, xyspeed, 45.0);
            a[1] = (d(a[1]) - d(frac) * d(k.ads_view_bob_mult) * h) as f32;
        }
        a
    }

    /// `BG_CalculateWeaponPosition_Sway` (0x8060f20), its targets times `shock`: 1 on a server, the
    /// client's `swayShellShockScale` eased in a shellshock (cod4-client-view.md 4.3). The view's
    /// turn counts per 60th of a second.
    pub fn sway(&mut self, ps: &PlayerState, k: &AimKeys, msec: i32, shock: f32) {
        if msec == 0 {
            return;
        }
        let f = ps.weapon_pos_frac;
        let s = if k.ads {
            if f > 0.0 && k.overlay {
                return;
            }
            std::array::from_fn::<f32, 6, _>(|i| (k.ads_sway[i] - k.sway[i]) * f + k.sway[i])
        } else {
            k.sway
        };
        let [max, lerp, targets @ ..] = s;
        let [pitch, yaw, horiz, vert] = targets.map(|t| t * shock);
        let dt = 0.001f32 * msec as f32;
        let scale = 1.0 / (dt * 60.0);
        let delta: [f32; 2] = std::array::from_fn(|i| {
            let mut x = turns(ps.view_angles[i] - self.sway_view[i]);
            while x > 180.0 {
                x -= 360.0;
            }
            while x < -180.0 {
                x += 360.0;
            }
            clamp(x * scale, -max, max)
        });
        self.sway_offset[1] = diff_track(horiz * delta[1], self.sway_offset[1], lerp, dt);
        self.sway_offset[2] = diff_track(vert * delta[0], self.sway_offset[2], lerp, dt);
        self.sway_angles[0] = diff_track_angle(pitch * delta[0], self.sway_angles[0], lerp, dt);
        self.sway_angles[1] = diff_track_angle(yaw * delta[1], self.sway_angles[1], lerp, dt);
        self.sway_view = ps.view_angles;
    }

    /// `BG_CalculateWeaponAngles` (0x80659d0), an `aimDownSight` weapon turned by `spring`, the gun
    /// spring's angles; the client's 0x41b760 is the same (cod4-client-view.md 4.3).
    pub fn weapon_angles(
        &mut self,
        ps: &PlayerState,
        bob: &Bob,
        k: &AimKeys,
        xyspeed: f32,
        dt: f32,
        time: i32,
        spring: [f32; 3],
    ) -> [f32; 3] {
        let mut a = [0f32; 3];
        if ps.leanf != 0.0 {
            a[2] = (lean_fraction(ps.leanf) * -2.0 + d(a[2])) as f32;
        }
        let frac = ps.weapon_pos_frac;
        if k.ads {
            a[0] += frac * k.ads_aim_pitch;
        }
        // The movement tilt: the stance's turn past its min speed, eased.
        let st = stance(ps);
        let min = k.rot_min[st];
        let mut target = if xyspeed <= min || ps.weapon_state == super::weapon::state::RELOAD {
            [0.0; 3]
        } else {
            let t = clamp((xyspeed - min) / (ps.speed as f32 - min), 0.0, 1.0);
            k.rots[st].map(|r| r * t)
        };
        if frac != 0.0 {
            target = target.map(|t| t * (1.0 - frac));
        }
        let rate = if ps.view_height_current == super::VIEW_PRONE as f32 {
            k.pos_prone_rot_rate
        } else {
            k.pos_rot_rate
        };
        for (last, tgt) in self.move_ang.iter_mut().zip(target) {
            *last = ease(*last, tgt, rate, dt);
        }
        if frac == 0.0 {
            (0..3).for_each(|i| a[i] += self.move_ang[i]);
        } else if frac < 0.5 {
            let s = frac * -2.0 + 1.0;
            (0..3).for_each(|i| a[i] += self.move_ang[i] * s);
        }
        let (amount, speed) = idle_amount(k, frac);
        if !k.overlay || frac == 0.0 {
            ease_idle_factor(&mut self.idle_factor, idle_target(k, ps), dt);
        }
        let mut scale = amount * self.idle_factor;
        if k.overlay {
            scale *= 1.0 - frac;
        }
        self.idle_time = self.idle_time.wrapping_add((dt * 1000.0 * speed) as i32);
        let t = self.idle_time as f32;
        a[2] = (d((0.0005f32 * t).sin()) * d(scale) * 0.01 + d(a[2])) as f32;
        a[1] = (d((0.0007f32 * t).sin()) * d(scale) * 0.01 + d(a[1])) as f32;
        a[0] = (d(scale) * d((0.001f32 * t).sin()) * 0.01 + d(a[0])) as f32;
        // The walk bob, gone up an overlay's sight.
        let [mut p, mut y, mut r] = bob_angles(ps, bob, k, xyspeed);
        if k.overlay {
            let s = 1.0 - d(frac);
            p *= s;
            y *= s;
            r *= s;
        }
        a[0] = (d(a[0]) + p) as f32;
        a[1] = (y + d(a[1])) as f32;
        a[2] = (r + d(a[2])) as f32;
        self.kick.gun(&mut a, frac, k.overlay, time);
        // The gun spring, on a sight weapon.
        if k.ads {
            (0..3).for_each(|i| a[i] += spring[i]);
        }
        a[0] = angle_delta(a[0], self.sway_angles[0]);
        a[1] = angle_delta(a[1], self.sway_angles[1]);
        a
    }

    /// `BG_CalculateWeaponPosition_GunRecoil`: the spring in 5 ms slices until both axes rest.
    fn spring_step(&mut self, k: &AimKeys, frac: f32, dt: f32) {
        let lerp = |i: usize| (k.ads_spring[i] - k.hip_spring[i]) * frac + k.hip_spring[i];
        let spring = [lerp(0), lerp(1), lerp(2), lerp(3)];
        let mut total = dt;
        while total > 0.0 {
            let step = if total <= 0.005 {
                std::mem::replace(&mut total, 0.0)
            } else {
                total -= 0.005;
                0.005
            };
            let p = spring_axis(
                &mut self.gun_offset[0],
                &mut self.gun_speed[0],
                step,
                k.gun_max[0],
                spring,
            );
            let y = spring_axis(
                &mut self.gun_offset[1],
                &mut self.gun_speed[1],
                step,
                k.gun_max[1],
                spring,
            );
            if p && y {
                break;
            }
        }
    }

    /// `ClientThink_real`'s block before `Pmove`: the pitch and yaw the cmd's rounds leave along.
    /// `msec` is the cmd's (1..200); `view` and `held` are the view weapon's and `ps.weapon`'s
    /// keys.
    pub fn fire_angles(
        &mut self,
        ps: &PlayerState,
        bob: &Bob,
        view: &AimKeys,
        held: &AimKeys,
        level_time: i32,
        msec: i32,
    ) -> [f32; 2] {
        let xyspeed = get_speed(ps, level_time);
        let dt = 0.001f32 * msec as f32;
        let off = self.view_offsets(ps, bob, view, xyspeed, dt, level_time);
        let sum: [f32; 3] = std::array::from_fn(|i| ps.view_angles[i] + off[i]);
        self.sway(ps, view, msec, 1.0);
        if view.ads {
            self.spring_step(view, ps.weapon_pos_frac, dt);
        }
        let w = self.weapon_angles(ps, bob, view, xyspeed, dt, level_time, self.gun_offset);
        gun_angles(ps, held, w, sum)
    }

    /// `BG_WeaponFireRecoil` (0x80609fc) off a fire event: four `G_random` draws, the view's pitch
    /// and yaw (which the client keeps), then the gun's. The gun takes the sight's ranges at any
    /// sight above 0, the view only at a full one.
    pub fn fire_recoil(&mut self, ps: &PlayerState, k: &AimKeys, mut random: impl FnMut() -> f64) {
        let frac = ps.weapon_pos_frac;
        let scale = if ps.weapon_restrict_kick_time < 1 {
            1.0
        } else if frac == 1.0 {
            0.01 * k.ads_reduced_percent
        } else {
            0.01 * k.hip_reduced_percent
        };
        // The view kick's two draws.
        random();
        random();
        let kick = if frac > 0.0 {
            k.ads_gun_kick
        } else {
            k.hip_gun_kick
        };
        let p = (d(kick[0]) + random() * d(kick[1] - kick[0])) as f32;
        let y = random() * d(kick[3] - kick[2]) + d(kick[2]);
        self.gun_speed[0] += p * scale;
        self.gun_speed[1] = (y * d(scale) + d(self.gun_speed[1])) as f32;
    }
}

/// `DiffTrackAngle`: [`diff_track`] the short way round, back into
/// -180..180.
fn diff_track_angle(tgt: f32, cur: f32, rate: f32, dt: f32) -> f32 {
    let mut tgt = near(tgt, cur);
    while tgt - cur > 180.0 {
        tgt -= 360.0;
    }
    while tgt - cur < -180.0 {
        tgt += 360.0;
    }
    let a = diff_track(tgt, cur, rate, dt) / 360.0;
    (a - (a + 0.5).floor()) * 360.0
}

/// `BG_CalculateWeaponPosition_GunRecoil_SingleAngle`: one slice of one
/// axis; true when the axis was at rest and is zeroed.
fn spring_axis(angle: &mut f32, speed: &mut f32, dt: f32, max: f32, k: [f32; 4]) -> bool {
    let [accel, speed_max, speed_decay, static_decay] = k;
    if angle.abs() < 0.25 && speed.abs() < 1.0 {
        *angle = 0.0;
        *speed = 0.0;
        return true;
    }
    *angle += *speed * dt;
    if *angle > max {
        *angle = max;
        if *speed > 0.0 {
            *speed = 0.0;
        }
    } else if *angle < -max {
        *angle = -max;
        if *speed < 0.0 {
            *speed = 0.0;
        }
    }
    if *angle > 0.0 {
        *speed -= accel * dt;
    } else if *angle < 0.0 {
        *speed += accel * dt;
    }
    *speed -= *speed * speed_decay * dt;
    if *speed > 0.0 {
        *speed = (*speed - dt * static_decay).max(0.0);
    } else {
        *speed = (dt * static_decay + *speed).min(0.0);
    }
    *speed = clamp(*speed, -speed_max, speed_max);
    false
}

fn matrix_multiply(a: [Vec3; 3], b: [Vec3; 3]) -> [Vec3; 3] {
    let el = |i: usize, j: usize| {
        (d(a[i][0]) * d(b[0][j]) + d(a[i][1]) * d(b[1][j]) + d(a[i][2]) * d(b[2][j])) as f32
    };
    std::array::from_fn(|i| Vec3::new(el(i, 0), el(i, 1), el(i, 2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_unleaned_eye_sits_at_the_view_height() {
        let ps = PlayerState {
            origin: Vec3::new(10.0, 20.0, 30.0),
            view_height_current: 60.0,
            ..PlayerState::default()
        };
        assert_eq!(
            view_origin(&ps, &Bob::default(), 0),
            Vec3::new(10.0, 20.0, 90.0)
        );
    }

    #[test]
    fn a_full_lean_right_moves_the_eye_twenty_units_less_the_roll() {
        let ps = PlayerState {
            view_height_current: 60.0,
            leanf: 1.0,
            ..PlayerState::default()
        };
        // Facing +x, the right is -y; rolled 16 degrees it dips.
        let o = view_origin(&ps, &Bob::default(), 0);
        let r = 16f32.to_radians();
        assert!((o.y + 20.0 * r.cos()).abs() < 1e-3, "{o}");
        assert!((o.z - (60.0 - 20.0 * r.sin())).abs() < 1e-3, "{o}");
    }

    #[test]
    fn a_hip_shot_with_no_damage_leaves_along_the_view() {
        let ps = PlayerState {
            view_angles: [3.0, 40.0, 0.0],
            ..PlayerState::default()
        };
        let k = AimKeys::default();
        let mut s = AimState {
            sway_view: ps.view_angles,
            ..AimState::default()
        };
        assert_eq!(
            s.fire_angles(&ps, &Bob::default(), &k, &k, 0, 16),
            [3.0, 40.0]
        );
    }

    /// The hit's clock is its `level.time - 20`.
    #[test]
    fn a_hit_kicks_the_next_hip_shots_and_eases_out() {
        let ps = PlayerState {
            view_angles: [3.0, 40.0, 0.0],
            ..PlayerState::default()
        };
        let k = AimKeys::default();
        let mut s = AimState {
            sway_view: ps.view_angles,
            kick: DamageKick::feedback(40, None, ps.view_angles, 1000, &ViewKick::default()),
            ..AimState::default()
        };
        assert_eq!(s.kick.pitch, -8.0);
        assert_eq!(
            s.fire_angles(&ps, &Bob::default(), &k, &k, 1080, 16),
            [-5.0, 40.0]
        );
        let mid = s.fire_angles(&ps, &Bob::default(), &k, &k, 1280, 16)[0];
        assert!(-5.0 < mid && mid < 3.0, "{mid}");
        assert_eq!(
            s.fire_angles(&ps, &Bob::default(), &k, &k, 1480, 16),
            [3.0, 40.0]
        );
        let right = vcod_common::x87::angle_vectors_libm(Vec3::from(ps.view_angles))[1];
        let kick =
            DamageKick::feedback(40, Some(right), ps.view_angles, 1000, &ViewKick::default());
        assert!(
            kick.pitch.abs() < 1e-5 && (kick.roll - 8.0).abs() < 1e-5,
            "{kick:?}"
        );
    }

    #[test]
    fn the_walk_bob_only_rolls_the_gun_down() {
        let k = AimKeys::default();
        let rolls = (0..256).map(|bob_cycle| {
            let ps = PlayerState {
                bob_cycle,
                ..PlayerState::default()
            };
            AimState::default().weapon_angles(&ps, &Bob::default(), &k, 190.0, 0.0, 0, [0.0; 3])[2]
        });
        let (lo, hi) = rolls.fold((0.0f32, 0.0f32), |(lo, hi), r| (lo.min(r), hi.max(r)));
        assert!(lo < -0.3 && hi == 0.0, "{lo}..{hi}");
    }

    /// Crouching up a scope does not steady it: the factor stays the one
    /// the hip left (cod4-client-view.md 17).
    #[test]
    fn a_scope_keeps_the_idle_factor_of_the_hip() {
        let k = AimKeys {
            ads: true,
            overlay: true,
            idle_crouch: 0.5,
            ..AimKeys::default()
        };
        let crouched = |frac: f32| {
            let mut s = AimState {
                idle_factor: 1.0,
                ..AimState::default()
            };
            let ps = PlayerState {
                e_flags: ef::CROUCH,
                weapon_pos_frac: frac,
                ..PlayerState::default()
            };
            for t in 0..100 {
                s.fire_angles(&ps, &Bob::default(), &k, &k, 1000 + 16 * t, 16);
            }
            s.idle_factor
        };
        assert_eq!((crouched(1.0), crouched(0.0)), (1.0, 0.5));
    }

    /// Negative or NaN sway and spring maxima too, and a view of 1e30.
    #[test]
    fn hostile_fractions_and_keys_fire() {
        let k = AimKeys {
            ads: true,
            sway: [-1.0, 6.0, 1e30, 1.0, 1.0, 1.0],
            ads_sway: [f32::NAN, 6.0, 1.0, f32::INFINITY, 1.0, 1.0],
            hip_spring: [100.0, -5.0, 1.0, 1.0],
            ads_spring: [100.0, f32::NAN, 1.0, 1.0],
            hip_gun_kick: [10.0, 20.0, -5.0, 5.0],
            ads_gun_kick: [10.0, 20.0, -5.0, 5.0],
            gun_max: [10.0, 10.0],
            overlay: true,
            ads_idle_speed: 1.0,
            hip_idle_speed: 1.0,
            ..AimKeys::default()
        };
        for frac in [0.0, 0.5, 5.0, -1.0, f32::NAN] {
            for view in [[3.0, 40.0, 0.0], [1e30, -1e30, 0.0]] {
                let ps = PlayerState {
                    view_angles: view,
                    weapon_pos_frac: frac,
                    hold_breath_scale: 1e30,
                    ..PlayerState::default()
                };
                let mut s = AimState::default();
                s.fire_recoil(&ps, &k, || 0.5);
                for t in [1000, 1016, 1032] {
                    s.fire_angles(&ps, &Bob::default(), &k, &k, t, 16);
                }
            }
        }
    }
}
