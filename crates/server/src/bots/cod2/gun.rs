//! CoD2 bots on the mounted guns (cod2-turrets.md 17), a rule of vcod's own: in `dm` and `tdm` a
//! bot that sees an enemy in a free gun's arc, past [`MIN_RANGE`] from it, walks to the spot behind
//! it and taps use once the cursor hint names it. It fires at the nearest enemy in the arc it can
//! see and lets go after [`IDLE_RELEASE_MS`] without one.

use std::sync::Arc;

use glam::Vec3;
use vcod_cod2::pmove::ef;
use vcod_gsc::EntId;

use super::{Cod2Bots, eye, playing};
use crate::bots::BotView;
use crate::bots::gun::{
    GunCmd, aim_barrel, arc_enemy, covers, floor_spot, mount_spot, straight_walk,
};
use crate::game::cod2::Cod2Level;
use crate::game::cod2_turret::GunInfo;

/// How far from the spot behind a gun a bot sets off for it.
const GUN_REACH: f32 = 320.0;
/// The walk to a gun gives up after this, ms.
const APPROACH_MS: i32 = 5000;
/// A gunner with no enemy in the arc this long lets go, ms.
const IDLE_RELEASE_MS: i32 = 4000;
/// How near the aim the gunner fires, degrees.
const FIRE_CONE: f32 = 3.0;
/// The spot a bot mounts from, behind the gun along its yaw: where the
/// stock probes stand (cod2-turrets.md 10).
const BACK: f32 = 40.0;
/// What a walk to a gun clips against.
const MASK: u32 = vcod_cod2::pmove::MASK_PLAYERSOLID;

/// One bot's business with a gun.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct GunTask {
    gun: Option<EntId>,
    /// When the walk began, and when the gunner last had a target.
    since: i32,
    seen: i32,
    /// The last cmd held use: a press is its rising edge.
    pressed: bool,
    manning: bool,
}

impl GunTask {
    /// On the gun, not walking to it ([`crate::bots::BotView::mounted`]).
    pub(super) fn manning(&self) -> bool {
        self.manning
    }
}

impl Cod2Bots {
    /// The gun step for the bot in `slot` this tick, after its route:
    /// a walk to a gun sets `view`'s waypoint. `guns` is empty where the
    /// gametype has objectives.
    pub(super) fn gun_step(
        &mut self,
        level: &Cod2Level,
        slot: usize,
        view: &mut BotView,
        guns: &[GunInfo],
        teams: &[i32],
        dm: bool,
    ) -> Option<GunCmd> {
        let now = level.level_time();
        let p = level.players.get(slot)?.as_ref()?;
        if guns.is_empty() || !playing(level, slot) {
            self.own.guns.remove(&slot);
            return None;
        }
        let mut task = self.own.guns.get(&slot).copied().unwrap_or_default();
        let mounted = p.ps.e_flags & ef::TURRET != 0;
        let out = if mounted {
            let gun = guns.iter().find(|g| g.owner == Some(slot))?;
            let my_eye = eye(&p.ps);
            let target = self.arc_enemy(level, slot, gun, my_eye, teams, dm);
            if target.is_some() || !task.manning || task.gun != Some(gun.id) {
                task.seen = now;
            }
            task.gun = Some(gun.id);
            task.manning = true;
            let cur = [p.ps.view_angles[0], p.ps.view_angles[1]];
            let (aim, fire) = aim_barrel(cur, my_eye, target, FIRE_CONE);
            let release = now - task.seen >= IDLE_RELEASE_MS && !task.pressed;
            task.pressed = release;
            Some(GunCmd::Man {
                view: aim,
                fire,
                release,
            })
        } else {
            if let Some(id) = task.gun {
                let gun = guns.iter().find(|g| g.id == id);
                let lost = gun.is_none_or(|g| g.owner.is_some());
                if task.manning || lost || now - task.since > APPROACH_MS {
                    task = GunTask::default();
                }
            }
            // In a climb or a jump the walk is clear over a wall the body lands behind.
            if task.gun.is_none()
                && view.on_ground
                && let Some(gun) = self.pick_gun(level, slot, view, guns)
            {
                task = GunTask {
                    gun: Some(gun),
                    since: now,
                    ..GunTask::default()
                };
            }
            match task.gun.and_then(|id| guns.iter().find(|g| g.id == id)) {
                Some(gun) => {
                    view.waypoint = Some(mount_spot(gun, BACK).to_array());
                    view.stop = false;
                    view.gun_walk = (view.enemy).is_some_and(|e| covers(gun, e.origin.into()));
                    let press = p.gunner.hint_ent == Some(gun.id) && !task.pressed;
                    task.pressed = press;
                    Some(GunCmd::Approach { press })
                }
                None => None,
            }
        };
        if task.gun.is_some() {
            self.own.guns.insert(slot, task);
        } else {
            self.own.guns.remove(&slot);
        }
        out
    }

    /// The graph nodes at the guns teammates of `slot` man, sorted: within [`BACK`], the gun and the
    /// gunner behind it leave no way past. An enemy's is left out: the bot may not know of him.
    pub(crate) fn manned_nodes(&self, slot: usize, teams: &[i32]) -> Arc<[u32]> {
        let (Some(g), false) = (self.driver.nav.as_ref(), self.own.pass.dm) else {
            return Arc::default();
        };
        let mut nodes: Vec<u32> = (self.own.pass.guns.iter())
            .filter(|gun| {
                gun.owner
                    .is_some_and(|o| o != slot && teams.get(o) == teams.get(slot))
            })
            .filter_map(|gun| {
                let n = g.nearest(gun.origin.to_array())?;
                (g.nodes[n as usize].distance(gun.origin) <= BACK).then_some(n)
            })
            .collect();
        nodes.sort_unstable();
        nodes.into()
    }

    /// The nearest free gun a bot in `slot` should go for: an enemy it
    /// sees in the gun's arc and past [`MIN_RANGE`] from it, the spot
    /// behind within reach, level with its feet and walked to unblocked.
    fn pick_gun(
        &self,
        level: &Cod2Level,
        slot: usize,
        view: &BotView,
        guns: &[GunInfo],
    ) -> Option<EntId> {
        let enemy = Vec3::from(view.enemy?.origin);
        let feet = Vec3::from(view.origin);
        let taken: Vec<EntId> = (self.own.guns.iter())
            .filter(|(s, _)| **s != slot)
            .filter_map(|(_, t)| t.gun)
            .collect();
        let w = &level.world.collision;
        guns.iter()
            .filter(|g| g.owner.is_none() && !taken.contains(&g.id))
            .filter(|g| covers(g, enemy))
            .filter_map(|g| {
                let spot = floor_spot(w, mount_spot(g, BACK), MASK)?;
                let d = (spot - feet).truncate().length();
                straight_walk(w, feet, spot, GUN_REACH, MASK).then_some((d, g.id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }

    /// The nearest foe whose chest is in `gun`'s arc, in range and in
    /// clear sight of `my_eye`.
    fn arc_enemy(
        &self,
        level: &Cod2Level,
        slot: usize,
        gun: &GunInfo,
        my_eye: Vec3,
        teams: &[i32],
        dm: bool,
    ) -> Option<Vec3> {
        if !self.shoots() {
            return None;
        }
        let mine = teams.get(slot).copied().unwrap_or(0);
        let w = &level.world.collision;
        let foes = (level.players.iter().enumerate())
            .filter(|&(i, _)| i != slot && playing(level, i))
            .filter(|&(i, _)| crate::bots::foe(dm, mine, teams.get(i).copied().unwrap_or(0)))
            .filter_map(|(i, p)| {
                let p = p.as_ref()?;
                let chest = crate::bots::chest(p.ps.origin.into(), p.ps.view_height_current);
                Some((i, Vec3::from(chest)))
            });
        arc_enemy(gun, my_eye, foes, |chest| w.sight_clear(my_eye, chest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The foe, who cannot shoot, stands in the arc 400 ahead, then out of it. The gunner is held
    /// 150 to the side of the gun, in the air and then on the floor, until he sets off for it.
    #[test]
    fn a_bot_walks_to_a_free_gun_mans_it_and_lets_go_with_no_foe_in_its_arc() {
        use crate::bots::cod2::rig::Cod2Rig;
        use crate::bots::gun::in_arc;
        use vcod_cod2::pmove::{PLAYER_MAXS, PLAYER_MINS};
        let Some(mut rig) = Cod2Rig::start("mp_toujane", "dm", 2, true) else {
            return;
        };
        let (gunner, foe) = (rig.slots[0], rig.slots[1]);
        rig.all_play();
        // A gun with a floor behind it, one 400 ahead in clear sight and a straight walk of 150 to it.
        let level = rig.sv.level_mut().unwrap();
        let guns = level.rt.gun_list();
        let w = &level.world.collision;
        let (gun, away, front) = guns
            .iter()
            .find_map(|g| {
                let back = floor_spot(w, mount_spot(g, BACK), MASK)?;
                let front = floor_spot(w, mount_spot(g, -400.0), MASK)?;
                let seen = w.line_clear(g.origin, front + Vec3::Z * 48.0);
                let away = (0..8).find_map(|i| {
                    let way = glam::Vec2::from_angle(i as f32 * std::f32::consts::FRAC_PI_4);
                    let at = floor_spot(w, back + way.extend(0.0) * 150.0, MASK)?;
                    // Closing in on the foe does not lead to the gun.
                    let aside = way.dot((at - front).truncate().normalize()) < 0.5;
                    let fits = !w
                        .move_trace(at + Vec3::Z, at + Vec3::Z, PLAYER_MINS, PLAYER_MAXS, MASK)
                        .startsolid;
                    let sees = w.line_clear(at + Vec3::Z * 60.0, front + Vec3::Z * 48.0);
                    (aside && fits && sees && straight_walk(w, at, back, GUN_REACH, MASK))
                        .then_some(at)
                })?;
                (seen && in_arc(g, front)).then_some((*g, away, front))
            })
            .expect("a gun with room before and behind");
        let behind = floor_spot(w, mount_spot(&gun, 300.0), MASK).unwrap_or(away);
        // The foe's gun runs dry, so only the gunner shoots.
        rig.dry(foe);
        let mounted = |rig: &Cod2Rig| rig.ps(gunner).e_flags & ef::TURRET != 0;
        let (mut off, mut hit, mut gone) = (None, false, None);
        for i in 0..1200 {
            if off.is_none() {
                let air = i < 40;
                rig.pin(gunner, away + Vec3::Z * if air { 30.0 } else { 1.0 });
                let sets_off = rig.sv.bots_mut().unwrap().own.guns.contains_key(&gunner);
                assert!(!(air && sets_off), "set off in the air");
                off = sets_off.then_some(rig.tick);
            }
            if !hit && !mounted(&rig) {
                let level = rig.sv.level_mut().unwrap();
                (level.rt).with_host(|host, _| host.clients[foe].vitals.health = 100);
                let walk = off.map_or(0, |t| (rig.tick - t) * 50);
                assert!(walk <= APPROACH_MS as u64, "not on the gun in {walk} ms");
            }
            rig.pin(foe, if gone.is_some() { behind } else { front } + Vec3::Z);
            rig.step();
            let health = rig.sv.level().unwrap().rt.client_vitals(foe).health;
            hit |= mounted(&rig) && health < 100;
            if hit && gone.is_none() {
                gone = Some(rig.tick);
            }
            if let Some(t) = gone
                && !mounted(&rig)
            {
                let held = (rig.tick - t) * 50;
                assert!(held >= IDLE_RELEASE_MS as u64, "let go after {held} ms");
                assert!(
                    held <= IDLE_RELEASE_MS as u64 + 1000,
                    "let go after {held} ms"
                );
                return;
            }
        }
        panic!("hit {hit}, foe gone at {gone:?}, mounted {}", mounted(&rig));
    }

    /// The gun stands on the sill of the room's window, and its gunner has a foe in the arc all
    /// along.
    #[test]
    fn a_bot_goes_round_a_gun_a_teammate_mans() {
        use crate::bots::cod2::rig::Cod2Rig;
        use crate::bots::gun::{floor_spot, mount_spot};
        let Some(mut rig) = Cod2Rig::start("mp_burgundy", "tdm", 3, true) else {
            return;
        };
        rig.all_play();
        let level = rig.sv.level_mut().unwrap();
        let team = [0, 1, 2].map(|i| level.rt.client_team(rig.slots[i]));
        let lone = (0..3)
            .find(|&i| team.iter().filter(|t| **t == team[i]).count() == 1)
            .expect("two on one side");
        let foe = rig.slots[lone];
        let (gunner, walker) = (rig.slots[(lone + 1) % 3], rig.slots[(lone + 2) % 3]);
        let gun = (level.rt.gun_list().into_iter())
            .find(|g| g.origin.distance(Vec3::new(353.0, 2243.0, 211.0)) < 8.0)
            .expect("the window's gun");
        let back = floor_spot(&level.world.collision, mount_spot(&gun, BACK), MASK).unwrap();
        let front = Vec3::new(423.7, 1696.0, 0.125);
        rig.dry(foe);
        rig.dry(walker);
        let mounted = |rig: &Cod2Rig| rig.ps(gunner).e_flags & ef::TURRET != 0;
        let step = |rig: &mut Cod2Rig| {
            rig.pin(foe, front);
            let level = rig.sv.level_mut().unwrap();
            level
                .rt
                .with_host(|host, _| host.clients[foe].vitals.health = 100);
            rig.step();
        };
        for _ in 0..200 {
            if !mounted(&rig) {
                rig.pin(gunner, back + Vec3::Z);
            }
            step(&mut rig);
        }
        assert!(mounted(&rig), "nobody on the gun");
        let to = Vec3::new(326.0, 2208.0, 1.0);
        rig.place(walker, Vec3::new(384.0, 2273.5, 184.1));
        let bots = rig.sv.bots_mut().unwrap();
        (bots.bots_mut().get_mut(&walker).unwrap()).force_goal(Some(to.into()));
        let sill = Vec3::new(352.0, 2254.0, 212.1);
        let there = (0..300).any(|_| {
            step(&mut rig);
            let driver = &rig.sv.bots_mut().unwrap().driver;
            let g = driver.nav.as_ref().unwrap();
            let over =
                (driver.paths[&walker].ahead()).any(|e| g.nodes[e.1 as usize].distance(sill) < 1.0);
            assert!(!over, "a way over the manned sill");
            rig.ps(walker).origin.distance(to) < 48.0
        });
        assert!(mounted(&rig), "the gunner left");
        assert!(there, "still at {:?}", rig.ps(walker).origin);
    }

    /// Both guns of mp_farmhouse stand 59 and 112 units from the graph.
    #[test]
    fn a_manned_gun_shuts_only_a_node_it_stands_at() {
        use crate::bots::cod2::rig::Cod2Rig;
        for (map, shut) in [("mp_burgundy", 2), ("mp_farmhouse", 0)] {
            let Some(mut rig) = Cod2Rig::start(map, "tdm", 1, false) else {
                return;
            };
            rig.step();
            let mut guns = rig.sv.level_mut().unwrap().rt.gun_list();
            assert_eq!(guns.len(), 2, "{map}");
            guns.iter_mut().for_each(|g| g.owner = Some(1));
            let bots = rig.sv.bots_mut().unwrap();
            bots.own.pass.guns = guns;
            assert_eq!(bots.manned_nodes(0, &[1, 1]).len(), shut, "{map}, a mate");
            assert_eq!(bots.manned_nodes(0, &[1, 2]).len(), 0, "{map}, an enemy");
        }
    }
}
