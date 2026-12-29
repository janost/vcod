//! CoD2's own pass of [`super::identify`]: over its players and playerstates.

use glam::Vec3;
use vcod_common::movetrace::{Body, CONTENTS_BODY};
use vcod_common::x87::angle_vectors;

use super::cod2::Cod2Level;
use super::identify::{RANGE, Target, pick, raise};
use crate::follow::SessionState;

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
                team: self.rt.client_team(slot).wire(),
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
            let playing =
                self.rt.client_session(slot).map(|s| s.state) == Some(SessionState::Playing);
            let team = self.rt.client_team(slot).wire();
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
    use crate::game::script::TEAM_AXIS;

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
