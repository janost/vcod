//! The smoke behind a flying rocket: `CG_Missile` (1.1 cgame 0x3001b3f0, UO's 0x3001edb0)
//! plays its weapon's `projTrailEffect` once on the missile's `tag_origin`
//! (docs/research/cod11-events-and-fx.md 5e).

use crate::fx::sim::TagPose;
use std::collections::HashSet;
use vcod_common::net::flags::{EF_NODRAW, ET_MISSILE};
use vcod_common::net::msg::EsField;
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::net::snapshot::Snapshot;
use vcod_common::weapon::WeaponDef;

#[derive(Default)]
pub struct MissileTrails {
    /// The missiles that play theirs (`cent + 0x1f0`, cleared as an entity enters the snapshot).
    made: HashSet<u32>,
}

impl MissileTrails {
    /// The drawn snapshot's missiles whose trail starts now, with its path and where `pose` has
    /// their tag; one not drawn yet waits. `passed` are the snapshots since the last frame's.
    pub fn frame(
        &mut self,
        snap: &Snapshot,
        passed: &[&Snapshot],
        p: &Cod1Wire,
        weapons: &[Option<WeaponDef>],
        mut pose: impl FnMut(u32) -> Option<TagPose>,
    ) -> Vec<(u32, String, TagPose)> {
        let made = &mut self.made;
        made.retain(|n| passed.iter().all(|s| s.entities.contains_key(n)));
        snap.entities
            .iter()
            .filter(|(_, e)| {
                e.get(p, EsField::EType) == ET_MISSILE && e.get(p, EsField::EFlags) & EF_NODRAW == 0
            })
            .filter_map(|(&n, e)| {
                let weapon = usize::try_from(e.get(p, EsField::Weapon)).ok()?;
                let trail = weapons.get(weapon)?.as_ref()?.proj_trail_effect.clone()?;
                if made.contains(&n) {
                    return None;
                }
                let at = pose(n)?;
                made.insert(n);
                Some((n, trail, at))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use vcod_common::net::msg::EntityState;
    use vcod_common::net::protocol::PROTOCOL_V22;

    #[test]
    fn a_rocket_plays_its_trail_once_while_it_is_drawn() {
        let p = &PROTOCOL_V22;
        let launcher = WeaponDef {
            proj_trail_effect: Some("fx/trail.efx".into()),
            ..WeaponDef::default()
        };
        let weapons = [None, Some(launcher), Some(WeaponDef::default())];
        let missile = |weapon: i32, eflags: i32| {
            let mut e = EntityState::null(p);
            e.set(p, EsField::EType, ET_MISSILE);
            e.set(p, EsField::Weapon, weapon);
            e.set(p, EsField::EFlags, eflags);
            e
        };
        let rocket = missile(1, 0);
        let frames = [
            // a grenade and a hidden rocket play none, a rocket not drawn yet waits
            (
                vec![(7, missile(2, 0)), (8, missile(1, EF_NODRAW))],
                true,
                0,
            ),
            (vec![(9, rocket.clone())], false, 0),
            (vec![(9, rocket.clone())], true, 1),
            (vec![(9, rocket.clone())], true, 0),
            // the number comes back on a new rocket
            (vec![], true, 0),
            (vec![(9, rocket.clone())], true, 1),
            (vec![(9, rocket)], true, 1),
        ];
        let mut trails = MissileTrails::default();
        for (i, (entities, drawn, plays)) in frames.into_iter().enumerate() {
            let snap = Snapshot {
                entities: entities.into_iter().collect(),
                ..Snapshot::default()
            };
            let pose = TagPose::along(Vec3::ZERO, Vec3::X);
            // the last frame is long: the number was gone and came back in it
            let gone = Snapshot::default();
            let passed = if i == 6 {
                vec![&gone, &snap]
            } else {
                vec![&snap]
            };
            let out = trails.frame(&snap, &passed, p, &weapons, |_| drawn.then_some(pose));
            assert_eq!(out.len(), plays, "frame {i}");
        }
    }
}
