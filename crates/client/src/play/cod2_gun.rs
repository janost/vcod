//! Where a CoD2 view weapon sits off the view: `CG_AddViewWeapon` (Mac 0x1da2f8), constants in
//! docs/research/cod2-hud.md 18. The sway and the angles are the server's
//! ([`vcod_cod2::pmove::aim`]).

use vcod_cod2::pmove::aim::{self, AimInput, AimState};
use vcod_cod2::pmove::{VIEW_CROUCH, VIEW_PRONE};
use vcod_cod2::weapon::WeaponDef;
use vcod_common::pmove::aim::lean_fraction;

/// The weapon file's keys only the drawn gun reads.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GunKeys {
    /// `stand`, `ducked`, `prone` `Move{F,R,U}` with their `*MoveMinSpeed`, and `Ofs{F,R,U}`
    /// (stand has none).
    pub moves: [[f32; 3]; 3],
    pub move_min: [f32; 3],
    pub ofs: [[f32; 3]; 2],
    pub pos_move_rate: f32,
    pub pos_prone_move_rate: f32,
    pub sway_shellshock_scale: f32,
}

impl GunKeys {
    pub fn of(d: &WeaponDef) -> GunKeys {
        let v3 =
            |p: &str, a: &str, b: &str, c: &str| [a, b, c].map(|s| d.float(&format!("{p}{s}")));
        let stances = ["stand", "ducked", "prone"];
        GunKeys {
            moves: stances.map(|s| v3(s, "MoveF", "MoveR", "MoveU")),
            move_min: stances.map(|s| d.float(&format!("{s}MoveMinSpeed"))),
            ofs: ["ducked", "prone"].map(|s| v3(s, "OfsF", "OfsR", "OfsU")),
            pos_move_rate: d.float("posMoveRate"),
            pos_prone_move_rate: d.float("posProneMoveRate"),
            sway_shellshock_scale: d.float("swayShellShockScale"),
        }
    }
}

/// `offset` along (forward, left, up), `angles` (pitch, yaw, roll) in the view's frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GunPose {
    pub offset: [f32; 3],
    pub angles: [f32; 3],
}

/// Fades the movement offset out over the first half of the sight's rise.
fn sight_fade(pos: f32) -> f32 {
    if pos == 0.0 {
        1.0
    } else if pos >= 0.5 {
        0.0
    } else {
        pos * -2.0 + 1.0
    }
}

/// The view's and the gun's sway, and the gun's movement offset (`cg + 0x284a8`).
#[derive(Clone, Copy, Debug, Default)]
pub struct GunState {
    pub aim: AimState,
    move_pos: [f32; 3],
}

impl GunState {
    /// `CG_Respawn` (Mac 0x1e3c56), which keeps the idle clock (`cg + 0x2beec`). Our `own` starts
    /// where `ClientSpawn` leaves the server's, 100 ms in, so a scoped round leaves along the drift
    /// on the picture (cod2-combat.md 9.6).
    pub fn respawn(&mut self, own: bool) {
        let idle_time = if own { 100 } else { self.aim.idle_time };
        *self = GunState::default();
        self.aim.idle_time = idle_time;
    }

    /// `CG_AddViewWeapon`'s movement offset: the stance's `*Move` scaled past its `*MoveMinSpeed`
    /// (none while reloading), eased at `posMoveRate` (`posProneMoveRate` at the prone height),
    /// faded by the sight.
    fn move_offset(&mut self, inp: &AimInput, k: &GunKeys, xyspeed: f32) -> [f32; 3] {
        let mut target = aim::stance_target(inp, &k.moves, &k.move_min, xyspeed);
        let ofs = match inp.ps.view_height_target {
            VIEW_CROUCH => Some(k.ofs[0]),
            VIEW_PRONE => Some(k.ofs[1]),
            _ => None,
        };
        if let Some(o) = ofs {
            for (t, o) in target.iter_mut().zip(o) {
                *t += o;
            }
        }
        let rate = if inp.ps.view_height_current == VIEW_PRONE as f32 {
            k.pos_prone_move_rate
        } else {
            k.pos_move_rate
        };
        let dt = inp.msec as f32 * 0.001;
        for (cur, t) in self.move_pos.iter_mut().zip(target) {
            *cur = aim::ease(*cur, t, rate, dt);
        }
        let f = sight_fade(inp.ws.pos_frac);
        self.move_pos.map(|p| p * f)
    }

    /// `shock_left_ms` is the shellshock's ms left: `swayShellShockScale` scales the sway over the
    /// kick's last 3 s. `recoil` is the recoil spring's pitch, yaw and roll.
    pub fn step(
        &mut self,
        inp: &AimInput,
        k: &GunKeys,
        shock_left_ms: i32,
        recoil: [f32; 3],
    ) -> GunPose {
        let pos = inp.ws.pos_frac;
        let xyspeed = aim::get_speed(inp.ps, inp.level_time);
        let scale = crate::play::shock::sway_scale(k.sway_shellshock_scale, shock_left_ms);
        self.aim.sway(inp, scale);

        // The offset: movement, the lean along the rolled right, the sway.
        let mut off = self.move_offset(inp, k, xyspeed);
        let leanf = inp.ps.leanf;
        if leanf != 0.0 && pos < 1.0 {
            let f = lean_fraction(leanf);
            let d = (1.0 - pos) * f * 1.6;
            // `AngleVectors((0, 0, -2f))`'s right, (0, -cos, -sin), added
            // straight onto the (forward, left, up) offset.
            let (sr, cr) = (f * -2.0).to_radians().sin_cos();
            off[1] -= cr * d;
            off[2] -= sr * d;
        }
        off[1] -= self.aim.sway_offset[1];
        off[2] += self.aim.sway_offset[2];
        GunPose {
            offset: off,
            angles: self.aim.weapon_angles(inp, xyspeed, recoil),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_cod2::pmove::aim::AimKeys;
    use vcod_cod2::pmove::weapon::{WeaponParams, WeaponState};
    use vcod_cod2::pmove::{Bob, PlayerState};

    fn rifle() -> AimKeys {
        AimKeys {
            ads: true,
            sway: [30.0, 6.0, 0.1, 0.1, 0.1, 0.1],
            ads_sway: [15.0, 3.0, 0.1, 0.1, 0.1, 0.1],
            ..AimKeys::default()
        }
    }

    /// `frames` of 16 ms on weapon 1.
    fn run(
        st: &mut GunState,
        (aim, k): (&AimKeys, &GunKeys),
        (view, speed, pos_frac): ([f32; 3], f32, f32),
        shock_left_ms: i32,
        frames: i32,
    ) -> GunPose {
        let defs = vec![
            None,
            Some(WeaponParams {
                aim: aim.clone(),
                ..WeaponParams::default()
            }),
        ];
        let ps = PlayerState {
            view_angles: view,
            velocity: glam::Vec3::X * speed,
            ..PlayerState::default()
        };
        let ws = WeaponState {
            weapon: 1,
            pos_frac,
            ..WeaponState::default()
        };
        let mut pose = GunPose::default();
        for i in 0..frames {
            let inp = AimInput {
                ps: &ps,
                ws: &ws,
                defs: &defs,
                level_time: i * 16,
                msec: 16,
                bob: &Bob::default(),
            };
            pose = st.step(&inp, k, shock_left_ms, [0.0; 3]);
        }
        pose
    }

    /// Negative, NaN, 1e30 and infinite keys, and a view as large.
    #[test]
    fn hostile_sway_keys_return_a_pose() {
        let aim = AimKeys {
            sway: [-1.0, 6.0, 1e30, f32::INFINITY, 0.1, 0.1],
            ads_sway: [f32::NAN, 3.0, 0.1, 1e30, 0.1, 0.1],
            ..rifle()
        };
        for pos_frac in [0.0, 0.5, f32::NAN] {
            let mut st = GunState::default();
            for view in [[0.0, 0.0, 0.0], [30.0, -60.0, 0.0], [1e30, -1e30, 0.0]] {
                run(
                    &mut st,
                    (&aim, &GunKeys::default()),
                    (view, 0.0, pos_frac),
                    0,
                    3,
                );
            }
        }
    }

    #[test]
    fn a_turn_lags_the_gun() {
        let k = GunKeys {
            sway_shellshock_scale: 5.0,
            ..GunKeys::default()
        };
        // One 16 ms frame turning 2 degrees of yaw: 2.08 a 60th, under 30.
        let turn = |shock_left_ms: i32| {
            let mut st = GunState::default();
            run(&mut st, (&rifle(), &k), ([0.0; 3], 0.0, 0.0), 0, 2);
            let turned = ([0.0, 2.0, 0.0], 0.0, 0.0);
            run(&mut st, (&rifle(), &k), turned, shock_left_ms, 1);
            st
        };
        let mut st = turn(0);
        // Target 2.08 * 0.1 eased 6 * 0.016 of the way: 0.02, the angle
        // truncated to three 65536ths.
        assert!((st.aim.sway_offset[1] - 0.02).abs() < 1e-3, "{st:?}");
        assert_eq!(st.aim.sway_angles[1], 3.0 * 360.0 / 65536.0);
        let shocked = turn(5000);
        assert!(
            (shocked.aim.sway_offset[1] - 0.1).abs() < 1e-3,
            "a shellshock scales the lag by 5: {shocked:?}"
        );
        // Held still, it eases back.
        run(&mut st, (&rifle(), &k), ([0.0, 2.0, 0.0], 0.0, 0.0), 0, 200);
        assert!(st.aim.sway_angles[1].abs() < 0.01, "{st:?}");
        let scope = AimKeys {
            overlay: true,
            ..rifle()
        };
        let mut scoped = GunState::default();
        run(
            &mut scoped,
            (&scope, &k),
            ([0.0, 30.0, 0.0], 0.0, 1.0),
            0,
            5,
        );
        assert_eq!(scoped.aim.sway_angles, [0.0; 3]);
    }

    #[test]
    fn running_moves_the_gun() {
        let aim = AimKeys {
            rots: [[2.0, 3.0, 4.0]; 3],
            pos_rot_rate: 6.0,
            ..rifle()
        };
        let k = GunKeys {
            moves: [[-1.0, -2.0, -0.5]; 3],
            pos_move_rate: 6.0,
            ..GunKeys::default()
        };
        let mut st = GunState::default();
        let at = |st: &mut GunState, pos: f32, frames: i32| {
            run(st, (&aim, &k), ([0.0; 3], 190.0, pos), 0, frames).offset
        };
        assert_eq!(at(&mut st, 0.0, 300), [-1.0, -2.0, -0.5]);
        assert_eq!(st.aim.move_rot, [2.0, 3.0, 4.0]);
        assert_eq!(at(&mut st, 0.25, 1), [-0.5, -1.0, -0.25]);
        assert_eq!(at(&mut st, 0.5, 1), [0.0; 3]);
    }
}
