//! CoD2's own pass of [`crate::compass`]: over its players and playerstates.

use std::cell::OnceCell;

use super::cod2::{Cod2Level, set_bit};
use super::script::{TEAM_NONE, TEAM_SPECTATOR};
use crate::compass::{Candidate, NO_FRIEND, next_friend};
use crate::follow::SessionState;
use crate::world::{Viewer, link_in_view};
use vcod_cod2::net::flags::{EF_FRIEND_PING, EF_PING};
use vcod_cod2::pmove::pm_type;

impl Cod2Level {
    /// The last of `ClientEndFrame` (Mac 0x1a47a8) for a client in the game, off the bodies this
    /// frame's end left: into his playerstate goes a teammate his snapshot lacks, each frame the
    /// next one.
    pub(super) fn pack_compass_friends(&mut self) {
        let now = self.level_time();
        let teams: Vec<i32> = (0..self.players.len())
            .map(|slot| self.rt.client_team(slot).wire())
            .collect();
        let on_side = |slot: usize| !matches!(teams[slot], TEAM_NONE | TEAM_SPECTATOR);
        let playing: Vec<bool> = (0..self.players.len())
            .map(|slot| {
                self.rt.client_session(slot).map(|s| s.state) == Some(SessionState::Playing)
            })
            .collect();
        let bodies = self.rt.host.clients.iter().map(|c| c.entity_state.as_ref());
        let mates = bodies
            .take(teams.len())
            .enumerate()
            .filter(|&(n, _)| on_side(n) && playing[n])
            .filter_map(|(n, body)| Some((n as u32, body?, false)));
        let mates = self.prepare_cull(mates, now);
        let fog = self.fog_cull();
        for slot in (0..self.players.len()).filter(|&s| on_side(s)) {
            let Some(p) = &self.players[slot] else {
                continue;
            };
            if matches!(p.ps.pm_type, pm_type::SPECTATOR | pm_type::INTERMISSION) {
                continue;
            }
            let eye = Self::player_view_origin(&p.ps, &self.rules.bob, now);
            let vis = &self.world.vis;
            let viewer = OnceCell::new();
            let at = || *viewer.get_or_init(|| Viewer::at(vis, eye.to_array()));
            let found = next_friend(p.last_friend, [eye.x, eye.y], |n| {
                let mate = mates.iter().find(|c| c.n as usize == n)?;
                if n == slot || teams[n] != teams[slot] {
                    return None;
                }
                if link_in_view(vis, at, mate.link.as_ref()?, false, fog) {
                    return None;
                }
                let ps = &self.players[n].as_ref()?.ps;
                Some(Candidate {
                    at: [ps.origin.x, ps.origin.y],
                    yaw: ps.view_angles[1],
                })
            });
            let pinged = found
                .and_then(|(_, n)| self.players[n as usize].as_ref())
                .is_some_and(|f| f.ps.e_flags & EF_PING as u32 != 0);
            let p = self.players[slot].as_mut().expect("read above");
            p.compass_friend = found.map_or(0, |f| f.0);
            p.last_friend = found.map_or(NO_FRIEND, |f| f.1);
            set_bit(&mut p.ps.e_flags, EF_FRIEND_PING as u32, pinged);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::game::script::TEAM_AXIS;
    use vcod_cod2::net::flags::{EF_FRIEND_PING, EF_PING};
    use vcod_cod2::net::protocol::PROTOCOL_118;
    use vcod_cod2::ps;

    #[test]
    fn the_compass_names_a_teammate_only_when_the_snapshot_lacks_him() {
        let Some(mut f) = crate::game::cod2_fight::fight() else {
            return;
        };
        f.join_side("axis");
        let spots = f.level.world.spawn_points.clone();
        let eye = f.level.players[0].as_ref().unwrap().ps.origin;
        // `setCullFog(0, 600, ...)`, and a fog that hides nobody.
        for fog in ["0", "0 600 1 0.5 0.5 0.5 0"] {
            f.level.rt.host.configstrings.set(PROTOCOL_118.cs.fog, fog);
            let mut met = [0; 2];
            for (n, &spot) in spots.iter().enumerate() {
                f.level.players[1].as_mut().unwrap().ps.origin = spot.into();
                let pinged = n % 2 == 0;
                f.level.rt.host.clients[1].life.ping_until = if pinged { i32::MAX } else { 0 };
                f.frame();
                let world = f.level.world_entities(0);
                let live = world.iter().map(|(n, (e, b))| (*n, e, *b));
                let live = f.level.prepare_cull(live, f.level.level_time());
                let w = f.level.wire_playerstate(0, TEAM_AXIS).unwrap();
                let (sent, _) = f.level.snapshot_entities(&live, 0, &w);
                let seen = sent.iter().find(|e| e.number == 1);
                let info = w.f[ps!("iCompassFriendInfo")];
                assert_eq!(info != 0, seen.is_none(), "at {spot:?}");
                met[usize::from(seen.is_some())] += 1;
                let past_fog = fog != "0" && eye.distance(spot.into()) > 700.0;
                assert!(
                    seen.is_none() || !past_fog,
                    "past the fog's end at {spot:?}"
                );
                let flags = w.f[ps!("eFlags")] as i32;
                assert_eq!(flags & EF_FRIEND_PING != 0, pinged && info != 0);
                if let Some(e) = seen {
                    let flags = e.f[vcod_cod2::es!("eFlags")] as i32;
                    assert_eq!(flags & EF_PING != 0, pinged);
                    continue;
                }
                assert_eq!(info & 0x3f, 1);
            }
            assert!(
                met[0] > 3 && met[1] > 3,
                "out of sight and in it, fog {fog}: {met:?}"
            );
        }
    }
}
