//! The kicks CoD4 1.7 gives the own view and gun (docs/research/cod4-client-view.md 14). A shot's
//! recoil rides the cmd's angles; a hit's damage kick only turns the drawn view and gun. The
//! recoil's state and steps are CoD1's (`play::recoil::Recoil`): 1.7's `CG_KickAngles` (`iw3mp.exe`
//! 0x44fe20) and the gun spring keep its constants.

use glam::Vec3;
use vcod_cod4::pmove::aim::{self, AimKeys, AimState, DamageKick, ViewKick};
use vcod_cod4::pmove::weapon::WeaponDefs;
use vcod_cod4::pmove::{Bob, PlayerState};
use vcod_common::net::snapshot::ViewOwner;

use crate::play::recoil::{KickDef, Kicker};
use crate::play::shock::sway_scale;

/// CoD1's names at their 1.7 `WeaponDef` offsets (`vcod_cod4::weapon_file::FIELDS`), and
/// `hipGunKickReducedKickPercent` (+1828), `adsGunKickReducedKickPercent` (+1756).
pub fn kick_def(raw: &[u8]) -> KickDef {
    let word = |o: u16| {
        raw.get(o as usize..o as usize + 4)
            .map_or([0; 4], |b| b.try_into().unwrap())
    };
    let field = |name: &str| {
        vcod_cod4::weapon_file::FIELDS
            .iter()
            .find(|f| f.0 == name)
            .map(|&(_, o, kind)| match kind {
                6 => f32::from_le_bytes(word(o)).to_string(),
                _ => i32::from_le_bytes(word(o)).to_string(),
            })
            .unwrap_or_default()
    };
    KickDef::from_lookup(&field, [1828, 1756].map(|o| f32::from_le_bytes(word(o))))
}

/// `G_PlayerEvent`'s list, whose events run `CG_FireWeapon`'s recoil for the own body.
pub fn is_fire(name: &str) -> bool {
    matches!(
        name,
        "EV_FIRE_WEAPON" | "EV_FIRE_WEAPON_LASTSHOT" | "EV_FIRE_WEAPON_MG42"
    )
}

/// `otherFlags` 4: the playerstate is our own view, whose kick steps
/// (0x4529fb); 6, ours or followed, whose shots kick (0x457cc7).
const OF_OWN_VIEW: u32 = 4;
const OF_VIEW_BODY: u32 = 6;

/// `cg.kickAngles` and the gun spring, and `cg.landChange` /
/// `cg.landTime`.
#[derive(Default)]
pub struct Cod4Kick {
    kicker: Kicker,
    /// `landChange` and `landTime` (cg time).
    land: (f32, i32),
    spawn: Option<ViewOwner>,
    /// The aim block the gun and an unpredicted view sway by, and the cg time it stands at.
    sway: AimState,
    sway_time: i32,
}

impl Cod4Kick {
    /// `CG_Respawn`: both kicks and the sway zeroed.
    pub fn check_respawn(&mut self, spawn: ViewOwner) {
        if self.spawn.replace(spawn) != Some(spawn) {
            self.kicker.zero();
            self.sway = AimState::default();
        }
    }

    /// One own shot (`CG_FireWeapon`, 0x457d2e) of a body whose `otherFlags` are `other`:
    /// `BG_WeaponFireRecoil`, cut to the reduced percent while `weaponRestrictKickTime` runs.
    pub fn fire(&mut self, def: &KickDef, other: u32, frac: f32, restrict_kick_time: i32) {
        if other & OF_VIEW_BODY == 0 {
            return;
        }
        self.kicker.fire(def, frac, restrict_kick_time);
    }

    /// `CG_KickAngles` while `other` names our own view, else the view kick zeroed; then the gun
    /// spring.
    pub fn step(&mut self, now: i32, def: Option<&KickDef>, frac: f32, other: u32) {
        self.kicker.step(now, def, frac, other & OF_OWN_VIEW != 0);
    }

    /// `CG_EntityEvent` (0x435e43 and 0x435eb7): a plain landing dips by its parm, a hurt one by
    /// the fall height its parm's share of the fall damage range gives.
    pub fn land(&mut self, name: &str, parm: u32, fall_heights: (f32, f32), now: i32) {
        if name.starts_with("EV_LANDING_PAIN_") {
            let (lo, hi) = fall_heights;
            let h = (hi - lo) * parm as f32 * 0.01 + lo;
            if h > 12.0 {
                let dip = (((h - 12.0) / 26.0 * 4.0 + 4.0) as i32).min(24);
                if dip > 0 {
                    self.land = (-(dip as f32), now);
                }
            }
        } else if name.starts_with("EV_LANDING_") {
            self.land = (-(parm as f32), now);
        }
    }

    /// Degrees (pitch positive down, yaw, roll); the next cmd's angles carry it (0x463aa9).
    pub fn view_kick(&self) -> [f32; 3] {
        self.kicker.view_kick()
    }

    /// The frame's aim block on `ps` (cod4-client-view.md 4.3, 17), its kick eased from `hit`. The
    /// view turns by `predicted`'s idle clock, the server's, where there is one. `shock_left_ms`
    /// widens the turn sway.
    pub fn sway(
        &mut self,
        ps: &PlayerState,
        bob: &Bob,
        defs: Option<&dyn WeaponDefs>,
        predicted: Option<AimState>,
        hit: DamageKick,
        shock_left_ms: i32,
        now: i32,
    ) -> Swayed {
        let none = AimKeys::default();
        let def = defs.and_then(|d| d.def(aim::view_weapon(ps)));
        let keys = def.map_or(&none, |d| &d.aim);
        // A level's first frame is as long as the server time (`cg.frametime`, 0x4527df).
        let msec = now.wrapping_sub(self.sway_time).max(0);
        self.sway_time = now;
        let dt = msec as f32 * 0.001;
        let xyspeed = aim::get_speed(ps, now);
        self.sway.kick = DamageKick {
            // The newest snapshot's hit can lie ahead of the drawn time.
            time: hit.time.min(now),
            ..hit
        };
        let own = self.sway.view_offsets(ps, bob, keys, xyspeed, dt, now);
        let view = predicted.map_or(own, |mut p| {
            p.kick = self.sway.kick;
            p.view_offsets(ps, bob, keys, xyspeed, 0.0, now)
        });
        let shock = sway_scale(keys.sway_shellshock_scale, shock_left_ms);
        self.sway.sway(ps, keys, msec, shock);
        let [pitch, yaw] = self.kicker.gun_kick();
        Swayed {
            view,
            gun: (self.sway).weapon_angles(ps, bob, keys, xyspeed, dt, now, [pitch, yaw, 0.0]),
            gun_lag: self.sway.sway_offset,
        }
    }

    /// `landChange` and the ms since `landTime`.
    pub fn landing(&self, now: i32) -> (f32, i32) {
        (self.land.0, now.wrapping_sub(self.land.1))
    }
}

/// What a frame's aim block turns by, degrees (pitch, yaw, roll).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Swayed {
    /// Added to the view's angles.
    pub view: [f32; 3],
    /// The gun's off `ps.viewangles`, and the offset it trails a turn by (left at 1, up at 2).
    pub gun: [f32; 3],
    pub gun_lag: [f32; 3],
}

/// `CG_OffsetFirstPersonView`'s dip of the eye (0x4502b2).
pub fn eye_dip((change, t): (f32, i32)) -> f32 {
    let t = t as f32;
    if t > 0.0 && t < 150.0 {
        change * t / 150.0
    } else if (150.0..450.0).contains(&t) {
        change * (1.0 - (t - 150.0) / 300.0)
    } else {
        0.0
    }
}

/// The weapon position step's dip of the gun (0x455500): a quarter of
/// the eye's, over the same times.
pub fn gun_dip((change, t): (f32, i32)) -> f32 {
    if t < 150 {
        change * 0.25 * t as f32 / 150.0
    } else if t < 450 {
        change * 0.25 * (450 - t) as f32 / 300.0
    } else {
        0.0
    }
}

/// `CG_DamageFeedback`'s kick (0x445d00) for a hit from `yaw` and `pitch` (bytes, 255 and 255 none)
/// on a view at `view` (degrees); `time` is `cg.snap->serverTime`.
pub fn damage_kick(
    count: u32,
    (yaw, pitch): (u32, u32),
    view: Vec3,
    time: i32,
    kicks: &ViewKick,
) -> DamageKick {
    let from = ((yaw, pitch) != (255, 255)).then(|| {
        let a = |b: u32| b as f32 / 255.0 * 360.0;
        vcod_common::x87::angle_vectors(Vec3::new(a(pitch), a(yaw), 0.0))[0]
    });
    DamageKick {
        time,
        ..DamageKick::feedback(count as i32, from, view.to_array(), time, kicks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The push toward -y is yaw byte 191.
    #[test]
    fn a_side_hit_rolls_the_view() {
        let d = damage_kick(50, (191, 0), Vec3::ZERO, 1000, &ViewKick::default());
        assert!((d.roll - 10.0).abs() < 0.05 && d.pitch.abs() < 0.1, "{d:?}");
        let mut k = Cod4Kick::default();
        let s = k.sway(
            &PlayerState::default(),
            &Bob::default(),
            None,
            None,
            d,
            0,
            1050,
        );
        assert!(s.view[2] > 0.0, "{s:?}");
        assert!(s.gun[1] < 0.0 && s.gun[2] > 0.0, "{s:?}");
        // The kick is at least 5, at most 90.
        let d = damage_kick(1, (255, 255), Vec3::ZERO, 1000, &ViewKick::default());
        assert_eq!((d.pitch, d.roll, d.time), (-5.0, 0.0, 1000));
    }

    #[test]
    fn a_new_life_starts_the_guns_sway_over() {
        let mut k = Cod4Kick::default();
        let mut now = 0;
        let mut drift = |k: &mut Cod4Kick, frames: i32| {
            let mut most = 0.0f32;
            for _ in 0..frames {
                now += 16;
                let s = k.sway(
                    &PlayerState::default(),
                    &Bob::default(),
                    None,
                    None,
                    Default::default(),
                    0,
                    now,
                );
                most = most.max(s.gun[0].abs());
            }
            most
        };
        k.check_respawn(ViewOwner::life(0, 1));
        // No idle amount in the file reads 80, a hundredth of it in degrees.
        assert!(drift(&mut k, 300) > 0.7);
        k.check_respawn(ViewOwner::life(0, 2));
        assert!(drift(&mut k, 5) < 0.01);
        // A demo opens in the middle of a life: the drift is whole on its first frame.
        let still = PlayerState::default();
        let s = Cod4Kick::default().sway(
            &still,
            &Bob::default(),
            None,
            None,
            Default::default(),
            0,
            18550,
        );
        let want = 0.8 * 18.55f32.sin();
        assert!((s.gun[0] - want).abs() < 1e-3, "{s:?} for {want}");
    }

    /// The eye is back by 450 ms; a fall of 200 units would dip 28, capped to 24.
    #[test]
    fn the_landing_dips() {
        let mut k = Cod4Kick::default();
        k.land("EV_LANDING_DIRT", 8, (128.0, 300.0), 1000);
        assert_eq!(eye_dip(k.landing(1150)), -8.0);
        assert_eq!(gun_dip(k.landing(1150)), -2.0);
        assert_eq!(eye_dip(k.landing(1450)), 0.0);
        k.land("EV_LANDING_PAIN_DIRT", 100, (128.0, 300.0), 2000);
        assert_eq!(k.landing(2000).0, -24.0);
        k.land("EV_LANDING_DIRT", 8, (128.0, 300.0), i32::MAX);
        assert_eq!(eye_dip(k.landing(i32::MIN + 149)), -8.0, "over the wrap");
    }
}
