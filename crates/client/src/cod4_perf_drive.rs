//! What `tools/cod4_perf.sh` has a live CoD4 client do on its own: turn its
//! view (`VCOD_PERF_TURN=<deg/s>`, cod4-client-perf.md 36), aim at the
//! nearest enemy (`VCOD_PERF_AIM=1`) and fight from a mounted gun
//! (`VCOD_PERF_MG="x y z yaw pitch"`, 44). The last two act only while the
//! server's `sv_cheats` is on: a public build must hold no aimbot.

use glam::Vec3;
use vcod_common::pmove::angle_normalize180;

use crate::play::cod4::{Cod4Session, ET_PLAYER, client_team, ent_f32, ent_u32, ps_f32, vec3};
use crate::play::input::Action;

/// The switches, read once a client, and the gunner's state.
#[derive(Default)]
pub(crate) struct PerfDrive {
    turn: Option<f32>,
    aim: bool,
    /// The spot behind the gun, `setviewpos`' arguments.
    mg: Option<String>,
    /// The gunner's next try, its use press and that key's release, ms.
    at: [f64; 3],
    /// The refusal without `sv_cheats` was logged.
    warned: bool,
}

impl PerfDrive {
    pub(crate) fn from_env() -> PerfDrive {
        let var = |name: &str| std::env::var(name).ok();
        PerfDrive {
            turn: var("VCOD_PERF_TURN").and_then(|v| v.parse().ok()),
            aim: var("VCOD_PERF_AIM").is_some_and(|v| v == "1"),
            mg: var("VCOD_PERF_MG"),
            ..PerfDrive::default()
        }
    }

    /// A frame of `dt` seconds at `now` ms, before the session's step;
    /// `on_gun` while the view is locked to a mounted gun.
    pub(crate) fn run(&mut self, s: &mut Cod4Session, on_gun: bool, dt: f32, now: f64) {
        if let Some(rate) = self.turn {
            s.turn([0.0, rate * dt]);
        }
        // The server's own word, not the console's copy, which a systeminfo
        // without the key leaves as it was.
        let Some(cheats) = s.gamestate().map(|g| g.systeminfo("sv_cheats")) else {
            return;
        };
        if !self.unlocked(cheats.as_deref()) {
            return;
        }
        let target = aim_at_nearest(s);
        if self.aim
            && let Some(v) = target
        {
            s.view = v;
        }
        if let Some(spot) = &self.mg {
            gunner(s, spot, &mut self.at, on_gun, target.is_some(), now);
        }
    }

    /// Whether the aim or the gunner is set and `cheats`, the server's
    /// `sv_cheats`, lets it act.
    fn unlocked(&mut self, cheats: Option<&str>) -> bool {
        let set = self.aim || self.mg.is_some();
        let on = cheats.is_some_and(|v| vcod_common::text::atoi(v) != 0);
        if set && !on && !std::mem::replace(&mut self.warned, true) {
            log::warn!("VCOD_PERF_AIM and VCOD_PERF_MG need sv_cheats 1 on the server");
        }
        set && on
    }
}

/// Alive and off a gun, `setviewpos` to `spot` and a use press 300 ms on,
/// again each 2 s until mounted (a bot may hold the gun); on it, the trigger
/// held while there is a `target`.
fn gunner(
    s: &mut Cod4Session,
    spot: &str,
    at: &mut [f64; 3],
    on_gun: bool,
    target: bool,
    now: f64,
) {
    let alive = s.client().snapshots.last().is_some_and(|s| {
        (s.ps.word(vcod_cod4::ps_word!("pm_type")) as i32) < vcod_cod4::pmove::pm_type::DEAD
    });
    s.input.key(Action::Attack, on_gun && alive && target);
    if at[1] > 0.0 && now >= at[1] {
        s.input.key(Action::Use, true);
        at[1] = 0.0;
    }
    if at[2] > 0.0 && now >= at[2] {
        s.input.key(Action::Use, false);
        at[2] = 0.0;
    }
    if alive && !on_gun && now >= at[0] {
        s.command(&format!("setviewpos {spot}"));
        *at = [now + 2000.0, now + 300.0, now + 500.0];
    }
}

/// `VCOD_PERF_AIM`'s view (pitch, yaw degrees, as [`Cod4Session::view`]) onto
/// the chest of the enemy player in the level's newest snapshot nearest the
/// view's line that the world leaves in sight within 3000 units, for
/// `tools/cod4_perf.sh`'s fights (`MG=1`). None without one.
fn aim_at_nearest(s: &Cod4Session) -> Option<[f32; 2]> {
    let snap = s.level_snapshot()?;
    let world = s.world()?;
    let ps = &snap.ps;
    let me = ps.word(vcod_cod4::ps_word!("clientNum"));
    let team = s.own_team();
    let eye = vec3(|k| ps_f32(ps, &format!("origin[{k}]")))
        + Vec3::new(0.0, 0.0, ps_f32(ps, "viewHeightCurrent"));
    let view = s.view;
    let team_of = |c: u32| {
        snap.clients
            .iter()
            .find(|r| r.0[0] == c)
            .map_or(0, client_team)
    };
    snap.entities
        .iter()
        .filter(|e| e.etype() == ET_PLAYER)
        .filter_map(|e| {
            let c = ent_u32(e, "clientNum");
            // 0 is free-for-all: everyone else is an enemy
            if c == me || (team != 0 && team_of(c) == team) {
                return None;
            }
            let at =
                vec3(|k| ent_f32(e, &format!("lerp.pos.trBase[{k}]"))) + Vec3::new(0.0, 0.0, 40.0);
            let d = at - eye;
            if d.length() > 3000.0
                || world
                    .clip
                    .trace(eye, at, Vec3::ZERO, Vec3::ZERO, 1)
                    .fraction
                    < 1.0
            {
                return None;
            }
            let yaw = d.y.atan2(d.x).to_degrees();
            let pitch = -d.z.atan2(d.truncate().length()).to_degrees();
            let off = angle_normalize180(pitch - view[0]).hypot(angle_normalize180(yaw - view[1]));
            Some((off, [pitch, yaw]))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, t)| t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_aim_and_the_gunner_need_the_servers_cheats() {
        let aim = || PerfDrive {
            aim: true,
            ..PerfDrive::default()
        };
        let mg = || PerfDrive {
            mg: Some("0 0 0 0 0".into()),
            ..PerfDrive::default()
        };
        for (cheats, on) in [(None, false), (Some("0"), false), (Some("1"), true)] {
            assert_eq!(aim().unlocked(cheats), on, "{cheats:?}");
            assert_eq!(mg().unlocked(cheats), on, "{cheats:?}");
            assert!(!PerfDrive::default().unlocked(cheats));
        }
    }
}
