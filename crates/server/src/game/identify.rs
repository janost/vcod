//! `ps.stats[3]` and `stats[4]`, the client under a viewer's crosshair and his health, which the
//! crosshair names colour by: `TeamplayInfoMessage` from `CheckTeamStatus` (1.1d 0x64910, 1.5b
//! 0x69c12, UO 0x75ec2; docs/protocol-1.1.md, "Whom `stats[3]` names"), CoD2's lnxded 0x811c148 from
//! `G_RunFrame`'s pass 0x811c382 (cod2-hud.md 19.6).

use glam::Vec3;
use vcod_common::collision::CollisionWorld;
use vcod_common::movetrace::{Body, CONTENTS_BODY, body_trace};
use vcod_common::x87::angle_vectors;

use super::cod2::Cod2Level;
use super::script::{ScriptRuntime, TEAM_NONE, TEAM_SPECTATOR};
use crate::client::Client;
use crate::follow::SessionState;

/// The scan's reach (0x46000000 at 0x811c1c4; 1.1d rodata 0x79920).
const RANGE: f32 = 8192.0;
/// `CONTENTS_SOLID`: the world half of the trace's mask 0x2000001, whose `CONTENTS_BODY` half the
/// bodies take.
const CONTENTS_SOLID: u32 = 1;

struct Target {
    body: Body,
    team: i32,
    health: i32,
}

/// What a client not playing whose `viewHeightCurrent` is under 8 is raised by (0x811c1f2, rodata
/// 0x815eac8; 1.1d 0x649f7, rodata 0x7991c).
fn raise(playing: bool, view_height: f32) -> Vec3 {
    let short = if playing {
        0.0
    } else {
        (8.0 - view_height).max(0.0)
    };
    Vec3::Z * short
}

/// The nearest body but the viewer's own on the segment, ahead of the world, when the cgame would
/// draw his name: any to a spectator's team, else the viewer's own team's. Retail also sends an
/// enemy's health, which nothing draws (protocol-1.1.md, "Whom `stats[3]` names").
fn pick(
    (eye, end): (Vec3, Vec3),
    (own, team): (usize, i32),
    targets: &[Target],
    world: Option<&CollisionWorld>,
) -> Option<(u8, i32)> {
    if team == TEAM_NONE {
        return None;
    }
    let (at, hit) = targets
        .iter()
        .filter(|t| t.body.entity != own as u32)
        .filter(|t| {
            let (lo, hi) = (t.body.origin + t.body.mins, t.body.origin + t.body.maxs);
            super::combat::ray_box(eye, end, lo, hi).is_some()
        })
        .map(|t| {
            (
                body_trace(eye, end, Vec3::ZERO, Vec3::ZERO, &t.body).fraction,
                t,
            )
        })
        .filter(|(at, _)| *at < 1.0)
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    let named = team == TEAM_SPECTATOR || hit.team == team;
    // No further than the body: a trace of the whole reach costs many times this one.
    let clear = |w: &CollisionWorld| {
        let to = eye.lerp(end, at);
        w.point_trace(eye, to, CONTENTS_SOLID, false).fraction >= 1.0
    };
    (named && world.is_none_or(clear)).then_some((hit.body.entity as u8, hit.health))
}

/// The CoD1 engines' pass after the end frames: each client with a sim but a follower, whose
/// playerstate is the copy of another's. `sessions` and `teams` are by slot.
pub(crate) fn identify_clients(
    clients: &mut [Option<Client>],
    rt: &ScriptRuntime,
    world: Option<&CollisionWorld>,
    sessions: &[Option<SessionState>],
    teams: &[i32],
) {
    let targets: Vec<Target> = clients
        .iter()
        .enumerate()
        .filter_map(|(slot, c)| {
            let body = c.as_ref()?.sim.as_ref()?.body(slot as u32)?;
            (body.contents & CONTENTS_BODY != 0).then(|| Target {
                body,
                team: teams[slot],
                health: rt.client_vitals(slot).health,
            })
        })
        .collect();
    for (slot, c) in clients.iter_mut().enumerate() {
        let Some(sim) = c.as_mut().and_then(|c| c.sim.as_mut()) else {
            continue;
        };
        if sim.follow.on {
            continue;
        }
        let playing = sessions[slot] == Some(SessionState::Playing);
        // A player's is the swayed gun's line (`CalcMuzzlePoints`), another's the view's.
        let aim = if playing {
            sim.aim_angles()
        } else {
            let [pitch, yaw, _] = sim.view_angles();
            [pitch, yaw]
        };
        let bipod = world.map(|world| super::combat::MuzzleWorld { world, boxes: &[] });
        let eye =
            super::combat::muzzle_point_in(&sim.ps, bipod) + raise(playing, sim.ps.view_height());
        let end = eye + super::combat::aim_frame(aim)[0] * RANGE;
        sim.identify = pick((eye, end), (slot, teams[slot]), &targets, world);
    }
}

impl Cod2Level {
    /// The pass after the end frames (0x811c382): each connected client not following. Script
    /// models' xmodel collision does not stop the trace here.
    pub(super) fn identify_clients(&mut self) {
        let now = self.level_time();
        let mut targets = Vec::new();
        for slot in 0..self.players.len() {
            if !self.playing(slot) {
                continue;
            }
            let Some(p) = self.players[slot].as_ref() else {
                continue;
            };
            let (origin, (mins, maxs)) = (p.ps.origin, p.ps.stance_box());
            targets.push(Target {
                body: Body {
                    entity: slot as u32,
                    origin,
                    mins,
                    maxs,
                    contents: CONTENTS_BODY,
                },
                team: self.rt.client_team(slot),
                health: self.rt.client_vitals(slot).health,
            });
        }
        for slot in 0..self.players.len() {
            let Some(p) = self.players[slot].as_ref() else {
                continue;
            };
            if p.follow.is_some() {
                self.rt.host.cod2_mut().clients[slot].identify = None;
                continue;
            }
            let playing = self.rt.client_field(slot, "sessionstate").as_deref() == Some("playing");
            let team = self.rt.client_team(slot);
            let eye = Self::player_view_origin(&p.ps, &self.rules.bob, now)
                + raise(playing, p.ps.view_height_current);
            let end = eye + angle_vectors(Vec3::from_array(p.ps.view_angles))[0] * RANGE;
            let world = Some(&self.world.collision);
            let found = pick((eye, end), (slot, team), &targets, world);
            self.rt.host.cod2_mut().clients[slot].identify = found;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::script::{TEAM_ALLIES, TEAM_AXIS};

    fn target(slot: u32, x: f32, team: i32, health: i32) -> Target {
        Target {
            body: Body {
                entity: slot,
                origin: Vec3::new(x, 0.0, 0.0),
                mins: Vec3::new(-15.0, -15.0, 0.0),
                maxs: Vec3::new(15.0, 15.0, 70.0),
                contents: CONTENTS_BODY,
            },
            team,
            health,
        }
    }

    #[test]
    fn the_scan_names_the_nearest_teammate_before_the_wall() {
        let line = (Vec3::new(0.0, 0.0, 40.0), Vec3::new(8192.0, 0.0, 40.0));
        let see = |team, targets: &[Target], world| pick(line, (0, team), targets, world);
        let mates = [
            target(2, 400.0, TEAM_AXIS, 80),
            target(3, 200.0, TEAM_AXIS, 55),
        ];
        assert_eq!(see(TEAM_AXIS, &mates, None), Some((3, 55)));
        let wall = vcod_common::collision::test_world(&[(
            Vec3::new(100.0, -64.0, 0.0),
            Vec3::new(110.0, 64.0, 128.0),
        )]);
        assert_eq!(see(TEAM_AXIS, &mates, Some(&wall)), None, "past a wall");
        // The nearest is an enemy: nothing, the teammate behind him is not reached past him.
        let enemy = [
            target(2, 400.0, TEAM_AXIS, 80),
            target(3, 200.0, TEAM_ALLIES, 55),
        ];
        assert_eq!(see(TEAM_AXIS, &enemy, None), None, "an enemy");
        assert_eq!(
            see(TEAM_SPECTATOR, &enemy, None),
            Some((3, 55)),
            "a spectator"
        );
        let free = [target(3, 200.0, TEAM_NONE, 55)];
        assert_eq!(see(TEAM_NONE, &free, None), None, "dm");
    }

    #[test]
    fn a_teammate_under_the_crosshair_rides_stats_3_and_4() {
        let Some(mut f) = crate::game::cod2_fight::fight() else {
            return;
        };
        f.face_off();
        assert_eq!(f.level.rt.host.cod2().clients[0].identify, None, "dm");
        for slot in 0..2 {
            let id = f.level.rt.client_entity(slot).unwrap();
            f.level.rt.with_host(|h, cx| {
                use vcod_gsc::Host;
                let v = vcod_gsc::Value::String(cx.intern_exact("axis"));
                let atom = cx.intern_folded("sessionteam");
                h.set_field(cx, id, atom, v).unwrap();
            });
        }
        f.frame();
        let health = f.health(1);
        assert_eq!(
            f.level.rt.host.cod2().clients[0].identify,
            Some((1, health))
        );
        let w = f.level.wire_playerstate(0, TEAM_AXIS).unwrap();
        assert_eq!((w.stats[3], w.stats[4]), (1, health));
    }
}
