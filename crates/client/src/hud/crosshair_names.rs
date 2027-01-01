//! The name of the player under the crosshair (`CG_DrawCrosshairNames`: cgame 1.1 0x30016f70, 1.5
//! 0x30018000, UO 0x3001a610, docs/research/cod11-hud-protocol.md 9.18; CoD2 Mac 0x1cddb4,
//! cod2-hud.md 19.6). The games differ in the scan and the place alone.

use std::collections::HashMap;

use glam::Vec3;
use vcod_common::collision::CollisionWorld;
use vcod_common::fguard;
use vcod_common::movetrace::{CONTENTS_BODY, MoveWorld};
use vcod_common::net::flags::{ET_VEHICLE_V22, TEAM_SPECTATOR};
use vcod_common::net::msg::{EntityState, EsField};
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::net::snapshot::EntityMap;

/// The trace's reach (cgame 0x30069688, CoD2 Mac 0x3265c8).
pub const RANGE: f32 = 8192.0;
/// `CG_FadeColor(time, 150)`: gone 150 ms past the last find, fading over the last 100.
const SHOW_MS: i32 = 150;
const FADE_MS: i32 = 100;
/// `ps.stats[3]`'s "nobody" in six bits.
const NO_IDENTIFY: i32 = 63;

/// CoD1's scan (1.1 0x30016e50, UO 0x3001a4d0): the client under the crosshair, or on UO the driver
/// of the vehicle there. `own` is the drawn playerstate's client; `world` has the snapshot's brush
/// models placed.
pub fn scan(
    p: &Cod1Wire,
    entities: &EntityMap<EntityState>,
    own: u32,
    lerped: &HashMap<u32, Vec3>,
    world: &CollisionWorld,
    (eye, forward): (Vec3, Vec3),
) -> Option<u32> {
    let mask = CONTENTS_BODY | if p.is_uo() { 0x211 } else { 1 };
    let bodies = crate::play::predict::solid_bodies(p, entities, own, lerped);
    let w = MoveWorld::new(world, &bodies, own);
    let t = w.cg_trace(eye, eye + forward * RANGE, Vec3::ZERO, Vec3::ZERO, mask);
    let hit = w.entity_num(&t);
    let client = match entities.get(&hit) {
        Some(e) if p.is_uo() && e.get(p, EsField::EType) == ET_VEHICLE_V22 => {
            e.get(p, EsField::OtherEntityNum) as u32
        }
        _ => hit,
    };
    (t.fraction < 1.0 && client < 64 && client != own).then_some(client)
}

/// The client the scan last found and when.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CrosshairNames(Option<(u32, i32)>);

impl CrosshairNames {
    /// `now` is the cgame time.
    pub fn update(&mut self, hit: Option<u32>, now: i32) {
        if let Some(client) = hit {
            self.0 = Some((client, now));
        }
    }

    /// The name to draw and its colour, white, or for the client in `ps.stats[3]` his `stats[4]`
    /// health as red through yellow to green; the alpha 0.6 of the fade's. `None` off the viewer's
    /// team unless he spectates. `client` gives a listed client's team and name.
    pub fn shown(
        &self,
        now: i32,
        own: u32,
        [identify, health]: [i32; 2],
        client: impl Fn(u32) -> Option<(i32, String)>,
    ) -> Option<(String, [f32; 4])> {
        let (found, time) = self.0?;
        let since = now.wrapping_sub(time);
        if since >= SHOW_MS {
            return None;
        }
        let fade = (SHOW_MS.wrapping_sub(since) as f32 / FADE_MS as f32).min(1.0);
        let (viewer, _) = client(own)?;
        let (team, name) = client(found)?;
        if viewer == 0 || viewer != TEAM_SPECTATOR && viewer != team {
            return None;
        }
        let name = vcod_common::net::strip_colors(&name);
        if name.is_empty() {
            return None;
        }
        let [r, g, b] = if identify != NO_IDENTIFY && identify as u32 == found {
            health_rgb(health)
        } else {
            [1.0; 3]
        };
        Some((name, [r, g, b, 0.6 * fade]))
    }
}

/// A health of 0..100 as red (0) through yellow (50) to green (100).
fn health_rgb(health: i32) -> [f32; 3] {
    let h = fguard::clamp(health as f32 / 100.0, 0.0, 1.0);
    if h <= 0.5 {
        [1.0, h * 2.0, 0.0]
    } else {
        [(1.0 - h) * 2.0, 1.0, 0.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::flags::{ET_PLAYER, SOLID_BMODEL};
    use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V22};

    #[test]
    fn the_scan_finds_a_player_in_sight_and_a_uo_driver() {
        let world = vcod_common::collision::submodel_test_world(
            "{\n\"classname\" \"script_vehicle_collmap\"\n\"model\" \"*1\"\n}",
            &[([-32.0, -32.0, 0.0], [32.0, 32.0, 96.0])],
        );
        let entity = |p: &Cod1Wire, n: u32, fields: &[(&str, i32)], x: f32| {
            let mut e = EntityState::null(p);
            e.number = n;
            let at = ("pos.trBase[0]", x.to_bits() as i32);
            for (name, v) in fields.iter().copied().chain([at]) {
                e.fields[EntityState::field_index(p, name).unwrap()] = v;
            }
            (n, e)
        };
        let player = [("eType", ET_PLAYER), ("solid", 6684943), ("eFlags", 16)];
        // Player 1 past a vehicle that client 9 drives.
        let see = |p: &Cod1Wire, vehicle: bool, own: u32, forward: Vec3| {
            let mut ents = EntityMap::from_iter([entity(p, 1, &player, 400.0)]);
            if vehicle {
                let etype = if p.is_uo() { ET_VEHICLE_V22 } else { 8 };
                let tank = [
                    ("eType", etype),
                    ("solid", SOLID_BMODEL),
                    ("index", 1),
                    ("otherEntityNum", 9),
                ];
                let (n, e) = entity(p, 186, &tank, 200.0);
                ents.insert(n, e);
            }
            vcod_common::pmove::movers::SnapshotMovers::from_entities(p, &ents).place(&world, 0);
            let view = (Vec3::new(0.0, 0.0, 60.0), forward);
            scan(p, &ents, own, &HashMap::new(), &world, view)
        };
        for p in [&PROTOCOL_V1, &PROTOCOL_V22] {
            assert_eq!(see(p, false, 0, Vec3::X), Some(1));
            let corner = Vec3::new(385.0, 13.0, 8.0).normalize();
            assert_eq!(see(p, false, 0, corner), Some(1), "his box's corner");
            assert_eq!(see(p, false, 0, Vec3::Y), None, "beside the view");
            assert_eq!(see(p, false, 1, Vec3::X), None, "the viewer's own body");
        }
        assert_eq!(
            see(&PROTOCOL_V1, true, 0, Vec3::X),
            None,
            "a mover hides him"
        );
        assert_eq!(see(&PROTOCOL_V22, true, 0, Vec3::X), Some(9), "the driver");
        assert_eq!(see(&PROTOCOL_V22, true, 9, Vec3::X), None, "our own seat");
    }

    #[test]
    fn health_runs_red_through_yellow_to_green() {
        assert_eq!(health_rgb(0), [1.0, 0.0, 0.0]);
        assert_eq!(health_rgb(25), [1.0, 0.5, 0.0]);
        assert_eq!(health_rgb(50), [1.0, 1.0, 0.0]);
        assert_eq!(health_rgb(75), [0.5, 1.0, 0.0]);
        assert_eq!(health_rgb(150), [0.0, 1.0, 0.0]);
    }
}
