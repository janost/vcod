//! CoD4 bots on the stock maps' mounted SAWs and on a live frag at their feet, rules of vcod's own
//! (cod4-gsc.md 9.2, 9.3). Where no objective deals out roles a bot takes a free gun whose arc
//! holds the enemy it fights or a lane its team saw one in, straight or over the graph
//! ([`BotView::post`]), fires at the nearest enemy in the arc, and lets go flanked or idle. A live
//! frag under the cursor hint with [`THROW_BACK_MS`] left is thrown back toward its thrower.

use std::collections::HashMap;

use glam::Vec3;
use vcod_cod4::net::delta::ENTITYNUM_NONE;
use vcod_cod4::pmove::ef;
use vcod_gsc::EntId;

use super::{Cod4Bots, eye};
use crate::bots::BotView;
use crate::bots::body::BotCmd;
use crate::bots::gun::{
    self, GUN_STEP, GunCmd, MIN_RANGE, aim_barrel, arc_enemy, floor_spot, in_arc, look_at,
    mount_spot, straight_walk,
};
use crate::game::cod2_turret::GunInfo;
use crate::game::cod4::level::Cod4Level;
use crate::game::combat::Attacker;

/// How far from the spot behind a gun a bot walks straight to it.
const GUN_REACH: f32 = 400.0;
/// How far from the spot a bot with no enemy in sight sets off over the graph for a gun on another
/// floor (its post, [`BotView::post`]).
const GUN_PATH_REACH: f32 = 800.0;
/// The graph's node nearest the spot must lie this near it, about a step
/// up or down, for the walk over the graph to end there.
const GUN_NODE_REACH: f32 = 48.0;
/// How long a team remembers an enemy seen in a gun's arc, ms.
const LANE_MS: i32 = 8_000;
/// A gun a team's bot set off for over the graph, or let go with nobody
/// in its arc, takes no other walk over the graph from that team for this
/// long, ms.
const FAR_REST_MS: i32 = 180_000;
/// A bot walks over the graph to a gun only this long past the last
/// enemy it saw, ms.
const CALM_MS: i32 = 20_000;
/// A bot that let a gun go takes none for this long, ms.
const REST_MS: i32 = 20_000;
/// The walk to a gun gives up after this, ms; one over the graph after
/// [`PATH_APPROACH_MS`].
const APPROACH_MS: i32 = 5000;
const PATH_APPROACH_MS: i32 = 15_000;
/// A gunner with nobody in the arc this long lets go, ms.
const IDLE_RELEASE_MS: i32 = 3000;
/// An enemy outside the arc this near flanks the gunner.
const FLANK_RANGE: f32 = 1200.0;
/// A hit this recent from outside the arc flanks the gunner, ms.
const FLANK_HIT_MS: i32 = 300;
/// How near the aim the gunner fires, degrees.
const FIRE_CONE: f32 = 2.0;
/// The spot a bot mounts from, behind the gun along its yaw (the retail capture's probe stood 50
/// behind).
const BACK: f32 = 48.0;
/// The least fuse a bot takes a live frag back with, ms: the pickup, the
/// throw's wind-up and the flight fit in it.
pub(super) const THROW_BACK_MS: i32 = 1500;
/// The throw back's loft over the line to its target, degrees up.
const THROW_LOFT: f32 = 12.0;
/// Ticks the view stays on the throw's line after the release.
const THROW_HOLD_TICKS: u8 = 6;
/// What a walk to a gun clips against.
const MASK: u32 = vcod_cod4::pmove::MASK_PLAYERSOLID;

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
    /// Walking to it over the graph, not straight, to the floor under
    /// the spot behind it.
    far: bool,
    spot: Vec3,
}

/// A throw back under way: the view to turn to, the frag key held
/// (taking the grenade) or let go (throwing it).
#[derive(Clone, Copy, Debug)]
pub(super) struct ThrowBack {
    view: [f32; 2],
    hold: bool,
}

/// What the bots keep for the guns and throw backs across ticks.
#[derive(Default)]
pub(crate) struct GunState {
    tasks: HashMap<usize, GunTask>,
    /// When each bot last let a gun go.
    released: HashMap<usize, i32>,
    /// When a team last set off for each gun over the graph or let it go
    /// idle: no walk over the graph goes to it for [`FAR_REST_MS`].
    far_rest: HashMap<(EntId, i32), i32>,
    /// When each bot last saw an enemy ([`CALM_MS`]).
    last_enemy: HashMap<usize, i32>,
    /// The last time each team saw an enemy in each gun's arc.
    lanes: HashMap<(EntId, i32), i32>,
    /// Each bot's throw back: its line and the ticks left to hold it, more than
    /// [`THROW_HOLD_TICKS`] while the frag is in the hand.
    throws: HashMap<usize, ([f32; 2], u8)>,
    /// Guns manned and frags thrown back, for `bot_match`.
    pub mounts: u32,
    pub throw_backs: u32,
}

impl GunState {
    /// A new level's state keeps only the counts.
    pub(crate) fn carry_counts(&mut self, old: &GunState) {
        self.mounts = old.mounts;
        self.throw_backs = old.throw_backs;
    }

    /// A bot gone. Every field named, so a new one is placed.
    pub(crate) fn forget(&mut self, slot: usize) {
        let GunState {
            tasks,
            released,
            far_rest: _,
            last_enemy,
            lanes: _,
            throws,
            mounts: _,
            throw_backs: _,
        } = self;
        tasks.remove(&slot);
        released.remove(&slot);
        last_enemy.remove(&slot);
        throws.remove(&slot);
    }
}

/// Whether `at` lies down a lane the gun covers: in its arc and past
/// [`MIN_RANGE`] from it.
fn covers(gun: &GunInfo, at: Vec3) -> bool {
    in_arc(gun, at) && gun.origin.distance(at) > MIN_RANGE
}

impl Cod4Bots {
    /// Guns manned and live frags thrown back so far, over every level.
    pub fn gun_counts(&self) -> (u32, u32) {
        (self.own.gun.mounts, self.own.gun.throw_backs)
    }

    /// Test-facing: `team` saw an enemy down `gun`'s lane at `now_ms`
    /// (the level's time).
    #[cfg(any(test, feature = "testing"))]
    pub fn mark_lane_for_test(&mut self, gun: EntId, team: i32, now_ms: i32) {
        self.own.gun.lanes.insert((gun, team), now_ms);
    }

    /// The guns the bots may man this tick (`BotWorld::frame`): none where
    /// an objective deals out roles or [`Cod4Bots::man_guns`] is off.
    pub(super) fn read_guns(&mut self, level: &mut Cod4Level, free_play: bool) {
        self.own.pass.guns = if free_play && self.own.man_guns {
            level.gun_list()
        } else {
            Vec::new()
        };
    }

    /// Pass 3 after the route (`BotWorld::pre_think`): the gun step and
    /// the throw back, kept for [`Self::apply_steps`].
    pub(crate) fn pre_think(
        &mut self,
        level: &Cod4Level,
        slot: usize,
        view: &mut BotView,
        teams: &[i32],
    ) {
        let guns = std::mem::take(&mut self.own.pass.guns);
        let gun = self.gun_step(level, slot, view, &guns, teams);
        self.own.pass.guns = guns;
        let throw = if gun.is_none() {
            self.throw_back_step(level, slot, view, teams)
        } else {
            None
        };
        self.own.pass.steps = Some((slot, gun, throw));
    }

    /// The steps [`Self::pre_think`] kept, over the cmd the brain asked
    /// for; a throw back ends the brain's own throw.
    pub(super) fn apply_steps(&mut self, slot: usize, c: &mut BotCmd, view: &BotView) {
        let Some((s, gun, throw)) = self.own.pass.steps.take() else {
            return;
        };
        if s != slot {
            return;
        }
        if let Some(step) = &gun {
            gun::apply(c, step, view);
        }
        if let (Some(t), Some(bot)) = (&throw, self.driver.bots.get(&slot)) {
            self.own.throwing.remove(&slot);
            apply_throw(c, t, view, bot.skill.turn_deg);
        }
    }

    /// The gun step for the bot in `slot` this tick, after its route: a
    /// walk to a gun sets `view`'s waypoint. `guns` is empty where the
    /// gametype has objectives or the bots man none.
    pub(super) fn gun_step(
        &mut self,
        level: &Cod4Level,
        slot: usize,
        view: &mut BotView,
        guns: &[GunInfo],
        teams: &[i32],
    ) -> Option<GunCmd> {
        let now = self.own.pass.now;
        if guns.is_empty() || !self.playing(level, slot) {
            self.own.gun.tasks.remove(&slot);
            return None;
        }
        let ps = self.ps(slot)?.clone();
        let mine = teams.get(slot).copied().unwrap_or(0);
        // The lanes: an enemy this bot sees in a gun's arc marks it for
        // its team.
        if view.enemy.is_some() {
            self.own.gun.last_enemy.insert(slot, now);
        }
        if let Some(e) = view.enemy {
            for g in guns.iter().filter(|g| covers(g, Vec3::from(e.origin))) {
                self.own.gun.lanes.insert((g.id, mine), now);
            }
        }
        let mut task = self.own.gun.tasks.get(&slot).copied().unwrap_or_default();
        let out = if ps.e_flags & ef::TURRET != 0 {
            let gun = guns.iter().find(|g| g.owner == Some(slot))?;
            let my_eye = eye(&ps);
            let target = self.arc_enemy(level, slot, gun, my_eye, teams);
            if !task.manning || task.gun != Some(gun.id) {
                self.own.gun.mounts += 1;
                task.seen = now;
            }
            if target.is_some() {
                task.seen = now;
            }
            task.gun = Some(gun.id);
            task.manning = true;
            let cur = [ps.view_angles[0], ps.view_angles[1]];
            let (aim, fire) = aim_barrel(cur, my_eye, target, FIRE_CONE);
            let flanked = self.flanked(gun, view);
            let idle = now - task.seen >= IDLE_RELEASE_MS;
            let release = (flanked || idle) && !task.pressed;
            task.pressed = release;
            if release {
                self.own.gun.released.insert(slot, now);
                if idle && !flanked {
                    self.own.gun.far_rest.insert((gun.id, mine), now);
                }
            }
            Some(GunCmd::Man {
                view: aim,
                fire: fire && !release,
                release,
            })
        } else {
            if let Some(id) = task.gun {
                let gun = guns.iter().find(|g| g.id == id);
                let lost = gun.is_none_or(|g| g.owner.is_some());
                let limit = if task.far {
                    PATH_APPROACH_MS
                } else {
                    APPROACH_MS
                };
                if task.manning || lost || now - task.since > limit {
                    task = GunTask::default();
                }
            }
            let rested = (self.own.gun.released.get(&slot)).is_none_or(|&t| now - t >= REST_MS);
            if task.gun.is_none()
                && rested
                && let Some((gun, spot, far)) = self.pick_gun(slot, view, guns, teams)
            {
                if far {
                    self.own.gun.far_rest.insert((gun, mine), now);
                }
                task = GunTask {
                    gun: Some(gun),
                    since: now,
                    far,
                    spot,
                    ..GunTask::default()
                };
            }
            match task.gun.and_then(|id| guns.iter().find(|g| g.id == id)) {
                Some(gun) => {
                    // Over the graph the route walks to the post; the last
                    // of it is straight.
                    if !task.far || self.straight_walk(Vec3::from(view.origin), task.spot) {
                        view.waypoint = Some(mount_spot(gun, BACK).to_array());
                        view.stop = false;
                    }
                    let hint = ps.cursor_hint_ent_index == gun.id.0 as i32;
                    let press = hint && !task.pressed;
                    task.pressed = press;
                    Some(GunCmd::Approach { press })
                }
                None => None,
            }
        };
        if task.gun.is_some() {
            self.own.gun.tasks.insert(slot, task);
        } else {
            self.own.gun.tasks.remove(&slot);
        }
        out
    }

    /// Whether the gunner in `slot` is flanked: the enemy the brain sees,
    /// or the one that just hit it, outside the gun's arc and near.
    fn flanked(&self, gun: &GunInfo, view: &BotView) -> bool {
        let near_out = |at: Vec3| !in_arc(gun, at) && gun.origin.distance(at) < FLANK_RANGE;
        let seen = view.enemy.is_some_and(|e| near_out(Vec3::from(e.origin)));
        let hit = view
            .hurt
            .filter(|h| h.ago_ms <= FLANK_HIT_MS)
            .and_then(|h| self.ps(h.slot))
            .is_some_and(|p| near_out(p.origin));
        seen || hit
    }

    /// On a gun, not walking to it ([`crate::bots::BotView::mounted`]).
    pub(crate) fn manning(&self, slot: usize) -> bool {
        self.own.gun.tasks.get(&slot).is_some_and(|t| t.manning)
    }

    /// The post a bot walking to a gun over the graph makes for
    /// (`BotWorld::pre_route`): the floor behind the gun.
    pub(crate) fn gun_post(&self, slot: usize) -> Option<[f32; 3]> {
        let t = self.own.gun.tasks.get(&slot)?;
        (t.gun.is_some() && t.far && !t.manning).then_some(t.spot.to_array())
    }

    /// The floor under the spot behind `gun`. `None` with no world or no
    /// floor there.
    fn floor_spot(&self, gun: &GunInfo) -> Option<Vec3> {
        let (world, _) = self.own.world.as_ref()?;
        floor_spot(&world.collision, mount_spot(gun, BACK), MASK)
    }

    /// Whether feet at `feet` walk straight to `spot`: within
    /// [`GUN_REACH`], level with it and unblocked.
    fn straight_walk(&self, feet: Vec3, spot: Vec3) -> bool {
        (self.own.world.as_ref())
            .is_some_and(|(w, _)| straight_walk(&w.collision, feet, spot, GUN_REACH, MASK))
    }

    /// Whether the bot in `slot` stands nearer `spot` than every other
    /// client on its team: humans and the dead too, and a follower at the
    /// followed client's origin.
    fn nearest_mate_to(&self, slot: usize, teams: &[i32], spot: Vec3) -> bool {
        let Some(me) = self.ps(slot).map(|p| p.origin.distance(spot)) else {
            return false;
        };
        (0..teams.len())
            .filter(|&s| s != slot && teams[s] == teams[slot])
            .filter_map(|s| self.ps(s))
            .all(|p| p.origin.distance(spot) >= me)
    }

    /// Whether the graph's node nearest `spot` stands within
    /// [`GUN_NODE_REACH`] of it and about a step up or down: a walk over
    /// the graph ends beside the gun.
    fn graph_reaches(&self, spot: Vec3) -> bool {
        let Some(g) = self.driver.nav.as_ref() else {
            return false;
        };
        g.nearest(spot.to_array()).is_some_and(|n| {
            let d = g.nodes[n as usize] - spot;
            d.truncate().length() <= GUN_NODE_REACH && d.z.abs() <= vcod_common::pmove::STEPSIZE
        })
    }

    /// The nearest free gun the bot in `slot` should go for, the floor behind it and whether the
    /// walk goes over the graph: one covering the enemy it fights, or down a lane its team saw one
    /// in lately, a straight walk away; or over the graph once calm ([`CALM_MS`], [`FAR_REST_MS`]).
    fn pick_gun(
        &self,
        slot: usize,
        view: &BotView,
        guns: &[GunInfo],
        teams: &[i32],
    ) -> Option<(EntId, Vec3, bool)> {
        let team = teams.get(slot).copied().unwrap_or(0);
        let now = self.own.pass.now;
        let enemy = view.enemy.map(|e| Vec3::from(e.origin));
        let feet = Vec3::from(view.origin);
        let calm = (self.own.gun.last_enemy.get(&slot)).is_none_or(|&t| now - t >= CALM_MS);
        let taken: Vec<EntId> = (self.own.gun.tasks.iter())
            .filter(|(s, _)| **s != slot)
            .filter_map(|(_, t)| t.gun)
            .collect();
        guns.iter()
            .filter(|g| g.owner.is_none() && !taken.contains(&g.id))
            .filter(|g| match enemy {
                Some(at) => covers(g, at),
                None => self
                    .own
                    .gun
                    .lanes
                    .get(&(g.id, team))
                    .is_some_and(|&t| now - t <= LANE_MS),
            })
            .filter_map(|g| {
                let spot = self.floor_spot(g)?;
                let d = (spot - feet).truncate().length();
                if self.straight_walk(feet, spot) {
                    return Some((d, g.id, spot, false));
                }
                let far = enemy.is_none()
                    && calm
                    && (spot.z - feet.z).abs() > GUN_STEP
                    && d <= GUN_PATH_REACH
                    && (self.own.gun.far_rest.get(&(g.id, team)))
                        .is_none_or(|&t| now - t >= FAR_REST_MS)
                    && self.nearest_mate_to(slot, teams, spot)
                    && self.graph_reaches(spot);
                far.then_some((d, g.id, spot, true))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id, spot, far)| (id, spot, far))
    }

    /// The nearest foe whose chest is in `gun`'s arc, in range and in
    /// clear sight of `my_eye`.
    fn arc_enemy(
        &self,
        level: &Cod4Level,
        slot: usize,
        gun: &GunInfo,
        my_eye: Vec3,
        teams: &[i32],
    ) -> Option<Vec3> {
        if !self.shoots() {
            return None;
        }
        let mine = teams.get(slot).copied().unwrap_or(0);
        let (world, _) = self.own.world.as_ref()?;
        let w = &world.collision;
        let dm = self.own.pass.dm;
        let foes = (self.own.pass.states.iter())
            .filter(|&(&i, _)| i != slot && self.playing(level, i))
            .filter(|&(&i, _)| crate::bots::foe(dm, mine, teams.get(i).copied().unwrap_or(0)))
            .map(|(&i, p)| {
                let chest = crate::bots::chest(p.origin.into(), p.view_height_current);
                (i, Vec3::from(chest))
            });
        arc_enemy(gun, my_eye, foes, |chest| self.shot_clear(w, my_eye, chest))
    }

    /// The throw back for the bot in `slot` this tick: a live frag under its hint with
    /// [`THROW_BACK_MS`] left is taken with the frag key, the view on the line back to its thrower
    /// (else the enemy in sight, else ahead) lofted [`THROW_LOFT`]; let go, the key throws it. The
    /// gun going down, the pin and the throw take longer than the slowest bot's half turn.
    pub(super) fn throw_back_step(
        &mut self,
        level: &Cod4Level,
        slot: usize,
        view: &BotView,
        teams: &[i32],
    ) -> Option<ThrowBack> {
        let ps = self.ps(slot)?.clone();
        let none = ENTITYNUM_NONE as i32;
        if !self.own.throw_back || !self.playing(level, slot) || ps.e_flags & ef::TURRET != 0 {
            self.own.gun.throws.remove(&slot);
            return None;
        }
        if ps.throw_back_grenade_owner != none && ps.grenade_time_left > 0 {
            // In hand: let the key go along the line taken.
            let line = self
                .own
                .gun
                .throws
                .get(&slot)
                .map_or([ps.view_angles[0], ps.view_angles[1]], |t| t.0);
            (self.own.gun.throws).insert(slot, (line, THROW_HOLD_TICKS + 1));
            return Some(ThrowBack {
                view: line,
                hold: false,
            });
        }
        if let Some((line, left)) = self.own.gun.throws.get(&slot).copied() {
            if left > 0 {
                self.own.gun.throw_backs += u32::from(left > THROW_HOLD_TICKS);
                let left = left.min(THROW_HOLD_TICKS) - 1;
                self.own.gun.throws.insert(slot, (line, left));
                return Some(ThrowBack {
                    view: line,
                    hold: false,
                });
            }
            self.own.gun.throws.remove(&slot);
        }
        let hint = ps.cursor_hint_ent_index;
        if hint == none || ps.throw_back_grenade_time_left < THROW_BACK_MS {
            return None;
        }
        let missile = (level.rt.host.cod4().missiles.iter()).find(|m| m.id.0 as i32 == hint)?;
        let thrower = missile
            .owner
            .and_then(Attacker::client)
            .filter(|&o| {
                o != slot
                    && !crate::bots::same_team(teams.get(slot).copied(), teams.get(o).copied())
            })
            .and_then(|o| self.ps(o))
            .map(|p| p.origin + Vec3::Z * 40.0);
        let target = thrower.or(view.enemy.map(|e| Vec3::from(e.origin)));
        let mut line = match target {
            Some(at) => look_at(eye(&ps), at),
            None => [ps.view_angles[0], ps.view_angles[1]],
        };
        line[0] -= THROW_LOFT;
        self.own.gun.throws.insert(slot, (line, THROW_HOLD_TICKS));
        Some(ThrowBack {
            view: line,
            hold: true,
        })
    }
}

/// The throw back's cmd over the brain's: the frag key alone of the
/// offhand keys, the view turned toward the throw's line by at most
/// `turn_deg`, the keys following.
pub(super) fn apply_throw(c: &mut BotCmd, t: &ThrowBack, view: &BotView, turn_deg: f32) {
    let bits = &c.rules.bits;
    c.set(bits.frag | bits.smoke | bits.attack, false);
    if t.hold {
        c.set(bits.frag, true);
    }
    c.turn_toward(view, t.view, turn_deg);
}

#[cfg(test)]
mod tests {
    use super::super::RULES;
    use super::*;
    use crate::bots::body::MoveKeys;
    use vcod_common::net::msg::{NULL_USERCMD, UserCmd};

    fn gun() -> GunInfo {
        GunInfo {
            id: EntId(393, 0),
            origin: Vec3::new(-720.0, 68.0, 290.0),
            yaw: 0.0,
            yaw_range: [-45.0, 45.0],
            pitch_range: [-15.0, 30.0],
            owner: None,
        }
    }

    #[test]
    fn a_lane_is_down_the_arc_past_the_near_range() {
        let g = gun();
        assert!(covers(&g, Vec3::new(-200.0, 100.0, 290.0)));
        assert!(!covers(&g, Vec3::new(-600.0, 68.0, 290.0)));
        assert!(!covers(&g, Vec3::new(-200.0, 700.0, 290.0)));
        assert!(!covers(&g, Vec3::new(-1200.0, 68.0, 290.0)));
        let spot = mount_spot(&g, BACK);
        assert!((spot - Vec3::new(-768.0, 68.0, 290.0)).length() < 1e-3);
    }

    /// A bot that joins in the slot is calm.
    #[test]
    fn a_bot_gone_leaves_nothing_in_its_slot() {
        let mut g = GunState::default();
        for slot in [2, 3] {
            g.tasks.insert(slot, GunTask::default());
            g.released.insert(slot, 0);
            g.last_enemy.insert(slot, 0);
            g.throws.insert(slot, ([0.0; 2], 0));
        }
        g.forget(2);
        let left = |m: Vec<&usize>| assert_eq!(m, [&3]);
        left(g.tasks.keys().collect());
        left(g.released.keys().collect());
        left(g.last_enemy.keys().collect());
        left(g.throws.keys().collect());
    }

    /// 1.7 rounds `view - delta_angles` to the short (cmd base `cod4_lnxded` 0x8130adc).
    #[test]
    fn a_gunner_s_cmd_angles_round_off_the_float_delta() {
        let view = view_over([0.0, 90.0, 0.0]);
        let sent = |look: [f32; 2]| {
            let mut c = BotCmd::new(&NULL_USERCMD, &RULES);
            c.turn_cmd(&view, look, MoveKeys::Off);
            c.cmd4(0).angles
        };
        assert_eq!(sent([13.0, 103.0]), [2367, 2367, 0]);
        assert_eq!(sent([-45.0, 45.0]), [0xe001, 0xe001, 0]);
    }

    /// A view over 1.7's float `delta`.
    fn view_over(delta: [f32; 3]) -> BotView {
        BotView {
            delta_angles: delta.map(|d| crate::nav::cod4::cmd_angle(f64::from(d))),
            delta_deg: Some(delta),
            ..Default::default()
        }
    }

    #[test]
    fn a_throw_back_holds_the_frag_key_then_lets_it_go() {
        let view = view_over([0.0; 3]);
        let brain = UserCmd {
            buttons: vcod_common::net::msg::BUTTON_ATTACK,
            forward: 127,
            ..NULL_USERCMD
        };
        let mut c = BotCmd::new(&brain, &RULES);
        let take = ThrowBack {
            view: [-12.0, 45.0],
            hold: true,
        };
        apply_throw(&mut c, &take, &view, 90.0);
        assert_eq!(c.buttons, RULES.bits.frag);
        let sent = c.cmd4(0);
        assert_eq!(sent.angles[1], 8192);
        assert_eq!((sent.forwardmove, sent.rightmove), (127, 127), "the way");
        let throw = ThrowBack {
            hold: false,
            ..take
        };
        apply_throw(&mut c, &throw, &view, 90.0);
        assert_eq!(c.buttons, 0);
    }

    /// The slowest bot, its back to the thrower.
    #[test]
    fn a_frag_is_thrown_back_on_a_turn_and_not_a_snap() {
        use vcod_cod4::pmove::weapon::state;
        let Some(mut rig) = super::super::rig::Cod4Rig::start(2) else {
            return;
        };
        let (slot, foe) = (rig.slots[0], rig.slots[1]);
        let turn_deg = 10.0;
        let bots = rig.sv.bots_mut().unwrap().bots_mut();
        bots.get_mut(&slot).unwrap().skill.turn_deg = turn_deg;
        let ps = rig.ps(slot);
        let mut yaw = look_at(ps.origin, rig.ps(foe).origin)[1] + 175.0;
        let level = rig.sv.level_mut().unwrap();
        level.set_view_pos(slot, eye(&ps).into(), [0.0, yaw, 0.0]);
        let frag = ps.origin + Vec3::Z * 2.0;
        assert!(
            (level.rest_grenade_for_test(foe, "frag_grenade_mp", frag, 2500)).is_some(),
            "no frag"
        );
        let mut line = None;
        for _ in 0..40 {
            rig.step();
            let ps = rig.ps(slot);
            let own = &rig.sv.bots_mut().unwrap().own.gun;
            line = own.throws.get(&slot).map(|t| t.0).or(line);
            let turned = crate::bots::yaw_diff(ps.view_angles[1], yaw).abs();
            yaw = ps.view_angles[1];
            if let Some([_, to]) = line {
                assert!(turned <= turn_deg + 0.1, "turned {turned} in a tick");
                if ps.weapon_state == state::GRENADE_GONE {
                    let off = crate::bots::yaw_diff(yaw, to).abs();
                    assert!(off < 0.1, "thrown {off} off the line");
                    return;
                }
            }
        }
        panic!("never threw it back: {line:?}");
    }
}
