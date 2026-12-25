//! The kick a CoD2 shot gives the client's own view and gun: CoD1's code ([`Recoil`]) with the
//! reduced kick added (docs/research/cod2-weapons.md, "The recoil"). `CL_CreateCmd` (Mac 0x189f0e)
//! adds the view kick to the cmd's angles, so the server and the predictor read it like any turn.

use vcod_cod2::net::PlayerView;
use vcod_cod2::net::events as ev;
use vcod_cod2::ps;

use crate::play::cod2_events::Event2;
use crate::play::recoil::{KickDef, Kicker};

use vcod_cod2::net::flags::{PMF_FIRST_PERSON, PMF_OFFHAND, PMF_OWN_VIEW};

/// One weapon's kick keys off its parsed weapon file.
pub fn kick_def(def: &vcod_cod2::weapon::WeaponDef) -> KickDef {
    KickDef::from_lookup(
        &|k| {
            if k == "aimDownSight" {
                u8::from(def.flag(k)).to_string()
            } else {
                def.float(k).to_string()
            }
        },
        [
            def.float("hipGunKickReducedKickPercent"),
            def.float("adsGunKickReducedKickPercent"),
        ],
    )
}

/// How many times `event` runs `CG_FireWeapon` (`CG_EntityEvent`, Mac 0x1e4650): twice for the quad
/// barrel's 176 and 177.
pub fn fire_calls(event: i32) -> usize {
    match event {
        ev::EV_FIRE_WEAPON
        | ev::EV_FIRE_WEAPONB
        | ev::EV_FIRE_WEAPON_LASTSHOT
        | ev::EV_FIRE_WEAPON_MG42 => 1,
        ev::EV_FIRE_QUADBARREL_1 | ev::EV_FIRE_QUADBARREL_2 => 2,
        _ => 0,
    }
}

/// `BG_GetViewmodelWeaponIndex` less the binoculars, which fire nothing.
pub fn kick_weapon(ps: &PlayerView) -> i32 {
    if ps.pm_flags & PMF_OFFHAND != 0 {
        ps.raw.i32_at(ps!("offHandIndex"))
    } else {
        ps.weapon
    }
}

/// The recoil of a CoD2 connection's own body.
#[derive(Default)]
pub struct Cod2Recoil {
    kicker: Kicker,
}

impl Cod2Recoil {
    /// One frame at `time_ms` (`cg.time`): each own shot in `events` kicks, then both kicks step by
    /// the frame's length. `def` is the held weapon's.
    pub fn frame(
        &mut self,
        events: &[Event2],
        ps: &PlayerView,
        def: Option<&KickDef>,
        time_ms: i32,
    ) {
        let frac = ps.raw.f32_at(ps!("fWeaponPosFrac"));
        if let Some(def) = def
            && ps.pm_flags & PMF_FIRST_PERSON != 0
        {
            let restrict = ps.raw.i32_at(ps!("weaponRestrictKickTime"));
            let shots: usize = events
                .iter()
                .filter(|e| e.entity as i32 == ps.client_num)
                .map(|e| fire_calls(e.event))
                .sum();
            for _ in 0..shots {
                self.kicker.fire(def, frac, restrict);
            }
        }
        self.kicker
            .step(time_ms, def, frac, ps.pm_flags & PMF_OWN_VIEW != 0);
    }

    /// Degrees (pitch positive down, yaw, roll).
    pub fn view_kick(&self) -> [f32; 3] {
        self.kicker.view_kick()
    }

    /// The gun spring's pitch and yaw, degrees.
    pub fn gun_kick(&self) -> [f32; 2] {
        self.kicker.gun_kick()
    }
}

/// A recoil 20 ms after a BAR shot at the hip, its view kick off zero.
#[cfg(test)]
pub(crate) fn kicked() -> Cod2Recoil {
    let def = tests::bar();
    let ps = tests::own_ps(PMF_OWN_VIEW, 0.0);
    let mut r = Cod2Recoil::default();
    r.frame(&[], &ps, Some(&def), 1000);
    r.frame(&[tests::shot(0)], &ps, Some(&def), 1000);
    r.frame(&[], &ps, Some(&def), 1020);
    r
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::play::recoil::kick_scale;
    use glam::Vec3;
    use vcod_cod2::net::PlayerState2;
    use vcod_cod2::net::delta::field_index;
    use vcod_cod2::net::fields::PLAYER_STATE_FIELDS;

    /// `bar_mp`'s kick keys as the 1.3 `iw_13.iwd` spells them.
    const BAR: &str = "WEAPONFILE\\aimDownSight\\1\\\
        gunMaxPitch\\3\\gunMaxYaw\\3\\fireTime\\0.11\\\
        hipGunKickReducedKickBullets\\0\\hipGunKickReducedKickPercent\\0\\\
        hipGunKickPitchMin\\55\\hipGunKickPitchMax\\60\\hipGunKickYawMin\\-30\\hipGunKickYawMax\\30\\\
        hipGunKickAccel\\1000\\hipGunKickSpeedMax\\500\\hipGunKickSpeedDecay\\16\\\
        hipGunKickStaticDecay\\20\\\
        adsGunKickReducedKickBullets\\0\\adsGunKickReducedKickPercent\\0\\\
        adsGunKickPitchMin\\55\\adsGunKickPitchMax\\60\\adsGunKickYawMin\\-30\\adsGunKickYawMax\\30\\\
        adsGunKickAccel\\1000\\adsGunKickSpeedMax\\1000\\adsGunKickSpeedDecay\\100\\\
        adsGunKickStaticDecay\\2\\\
        hipViewKickPitchMin\\60\\hipViewKickPitchMax\\65\\hipViewKickYawMin\\-70\\\
        hipViewKickYawMax\\60\\hipViewKickCenterSpeed\\1700\\\
        adsViewKickPitchMin\\60\\adsViewKickPitchMax\\65\\adsViewKickYawMin\\-70\\\
        adsViewKickYawMax\\60\\adsViewKickCenterSpeed\\1700";

    pub(super) fn bar() -> KickDef {
        let p = vcod_cod2::weapon::parse("bar_mp", BAR.as_bytes(), &[]).expect("parses");
        kick_def(&p.def)
    }

    pub(super) fn own_ps(pm_flags: i32, frac: f32) -> PlayerView {
        let mut raw = PlayerState2::default();
        let mut set = |n: &str, v: u32| raw.f[field_index(&PLAYER_STATE_FIELDS, n)] = v;
        set("pm_flags", pm_flags as u32);
        set("weapon", 3);
        set("fWeaponPosFrac", frac.to_bits());
        PlayerView::new(&raw, 0)
    }

    pub(in crate::play) fn shot(entity: u32) -> Event2 {
        Event2 {
            entity,
            event: ev::EV_FIRE_WEAPON,
            parm: 0,
            etype: 1,
            eflags: 0,
            weapon: 3,
            surf: 0,
            other_entity: 0,
            time: 0,
            scale: 0,
            pos: Vec3::ZERO,
            angles: Vec3::ZERO,
            angles2: [0.0; 2],
            from_ps: true,
        }
    }

    #[test]
    fn the_kick_keys_carry_over() {
        let k = bar().keys;
        assert!(k.aim_down_sight);
        assert_eq!(k.aim.view_kick_pitch, [[60.0, 65.0]; 2]);
        assert_eq!(k.aim.view_kick_yaw, [[-70.0, 60.0]; 2]);
        assert_eq!(k.aim.view_kick_center_speed, [1700.0; 2]);
        assert_eq!(k.aim.gun_kick_pitch, [[55.0, 60.0]; 2]);
        assert_eq!(k.aim.gun_kick_accel, [1000.0; 2]);
        assert_eq!(k.aim.gun_kick_speed_max, [500.0, 1000.0]);
        assert_eq!([k.aim.gun_max_pitch, k.aim.gun_max_yaw], [3.0, 3.0]);
    }

    #[test]
    fn the_reduced_kick_scale() {
        assert_eq!(kick_scale(0, 1.0, [25.0, 50.0]), 1.0);
        assert_eq!(kick_scale(1, 0.0, [25.0, 50.0]), 0.25);
        assert_eq!(kick_scale(1, 0.99, [25.0, 50.0]), 0.25);
        assert_eq!(kick_scale(1, 1.0, [25.0, 50.0]), 0.5);
    }

    #[test]
    fn fire_calls_in_cod2_numbering() {
        assert_eq!(fire_calls(158), 1);
        assert_eq!(fire_calls(160), 1);
        assert_eq!(fire_calls(175), 1);
        assert_eq!(fire_calls(176), 2);
        assert_eq!(fire_calls(161), 0);
    }

    /// The BAR kicks 60 to 65 degrees a second; the centring speed of 1700 stops it within 40 ms.
    #[test]
    fn a_bar_shot_kicks_the_view_up_and_back() {
        let def = bar();
        let ps = own_ps(PMF_OWN_VIEW, 0.0);
        let mut r = Cod2Recoil::default();
        r.frame(&[], &ps, Some(&def), 1000);
        r.frame(&[shot(0)], &ps, Some(&def), 1010);
        let mut peak = 0.0f32;
        for t in (1020..2000).step_by(10) {
            r.frame(&[], &ps, Some(&def), t);
            peak = peak.min(r.view_kick()[0]);
            assert!(r.view_kick()[0] <= 0.0);
        }
        assert!((-1.3..-0.9).contains(&peak), "peak {peak}");
        assert_eq!(r.view_kick(), [0.0; 3]);
    }

    #[test]
    fn only_the_own_body_kicks() {
        let def = bar();
        let mut r = Cod2Recoil::default();
        let ps = own_ps(PMF_OWN_VIEW, 0.0);
        r.frame(&[shot(5)], &ps, Some(&def), 1000);
        r.frame(&[], &ps, Some(&def), 1020);
        assert_eq!(r.view_kick(), [0.0; 3]);
        // Followed (0x400000): the kick fires but the view zeroes it.
        let ps = own_ps(0x40_0000, 0.0);
        r.frame(&[shot(0)], &ps, Some(&def), 1040);
        assert_eq!(r.view_kick(), [0.0; 3]);
        let mut r = Cod2Recoil::default();
        let ps = own_ps(0, 0.0);
        r.frame(&[shot(0)], &ps, Some(&def), 1060);
        assert_eq!(r.gun_kick(), [0.0; 2]);
    }

    /// Pitch positive is nose down. The spring's 1000 a second squared turns the speed by 5 a 5 ms
    /// slice, so it never falls under the 1 a second that zeroes it.
    #[test]
    fn the_gun_spring_kicks_and_settles() {
        let def = bar();
        let ps = own_ps(PMF_OWN_VIEW, 0.0);
        let mut r = Cod2Recoil::default();
        r.frame(&[], &ps, Some(&def), 0);
        let mut top = 0.0f32;
        for t in (10..3000).step_by(10) {
            let evs = if t % 110 == 0 && t < 1000 {
                vec![shot(0)]
            } else {
                vec![]
            };
            r.frame(&evs, &ps, Some(&def), t);
            top = top.max(r.gun_kick()[0]);
            assert!(r.gun_kick()[0] <= 3.0);
        }
        assert!(top > 1.0, "the gun moved, {top}");
        assert!(r.gun_kick()[0].abs() < 0.15, "{:?}", r.gun_kick());
    }
}
