//! The server half of bots in United Offensive vehicles
//! (`crate::bots::vehicle`): each bot's seat, and the vehicles it could
//! board, as the use key would find them (`game::vehicle::seat::usable`).

use super::bot_world::team_of;
use super::*;
use crate::bots::{ArmorView, Crowd, GunSight, SeatView, VehicleSpot};
use crate::game::vehicle::info::KIND_TANK;
use vcod_common::collision::{CollisionWorld, Reach};

/// `vc_bot_vehicles`: 0 keeps bots out of vehicles: none boards, and one
/// seated gets out.
pub(crate) const VEHICLES_CVAR: &str = "vc_bot_vehicles";

impl Server {
    /// Fills [`crate::bots::BotView::seat`], `vehicles` and `armor` for
    /// this tick's views. A level with no vehicle leaves them empty.
    pub(super) fn bot_vehicle_views(
        &mut self,
        views: &mut [(usize, crate::bots::BotView)],
        teams: &[i32],
    ) {
        let on = crate::game::builtins::cvar::atoi(&self.live_cvar(VEHICLES_CVAR, "1")) != 0;
        // Every body on foot, by slot and team: what a driver keeps off.
        let walkers: Vec<(usize, [f32; 3], i32)> = self
            .core
            .clients
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let s = c.as_ref()?.sim.as_ref()?;
                let up = s.playing() && s.seat.is_none();
                up.then(|| (i, s.ps.origin.into(), team_of(teams, i)))
            })
            .collect();
        let crewed = self.crewed_vehicles(teams);
        let nav = self.game.module.driver.nav.clone();
        let collision = self.game.world.as_ref().map(|w| &w.collision);
        let Some(rt) = self.game.module.script.as_mut() else {
            return;
        };
        if rt.host.vehicles.live.is_empty() {
            return;
        }
        let targets: Vec<(usize, u32)> = self
            .game
            .module
            .driver
            .bots
            .iter()
            .filter_map(|(s, b)| Some((*s, b.vehicle_target()?)))
            .collect();
        rt.with_host(|host, cx| {
            let order = host.vehicles.in_slot_order();
            for (slot, view) in views.iter_mut() {
                if !view.playing {
                    continue;
                }
                view.seat = seat_view(host, *slot, &targets);
                if let Some(seat) = view.seat.as_mut() {
                    seat.off = !on;
                }
                if let Some(seat) = view.seat.as_mut().filter(|s| s.seat == 1) {
                    let mine = team_of(teams, *slot);
                    seat.crowd = crowd(host, *slot, mine, &walkers);
                    if !seat.tank
                        && let (Some(w), Some((id, _))) = (collision, host.vehicles.seat_of(*slot))
                        && let Some(v) = host.vehicles.live.get(&id)
                    {
                        let vw = crate::game::vehicle::physics::CollisionVehicleWorld {
                            world: w,
                            skip: v
                                .collmap
                                .map(|_| vcod_common::collision::Pusher::Copy(id.0)),
                        };
                        let info = host.vehicles.info_of(v);
                        seat.room_behind = v.phys.room_behind(info, &vw, BACK_ROOM);
                    }
                    if let Some((id, _)) = host.vehicles.seat_of(*slot) {
                        seat.capturing = crate::game::vehicle::think::capturing(host, cx, id);
                    }
                    if seat.tank
                        && seat.gun_speed > 0.0
                        && let Some((id, _)) = host.vehicles.seat_of(*slot)
                    {
                        let speed = seat.gun_speed;
                        seat.sight = crate::game::vehicle::fire::main_gun_sight(host, cx, id).map(
                            |(muzzle, dir, eye)| GunSight {
                                muzzle,
                                dir,
                                eye,
                                speed,
                            },
                        );
                    }
                }
                if view.seat.is_some() || !on {
                    continue;
                }
                let reach = crate::bots::VEHICLE_SEEK_RANGE;
                for &id in &order {
                    if host.ents.get(id).is_none_or(|e| e.unlinked) {
                        continue;
                    }
                    let Some(v) = host.vehicles.live.get(&id) else {
                        continue;
                    };
                    let info = host.vehicles.info_of(v);
                    let spot = spot_of(id, v, info);
                    // The one the bot walks to stays listed past the reach:
                    // a walk that set off away from it dropped it at 900,
                    // the goal swung back, and it was picked again.
                    let walked_to = targets.contains(&(*slot, id.0));
                    // Nor one with no node near: no walk gets a waypoint to
                    // it, and none drives off it. Read after the reach test.
                    let off_graph = || {
                        nav.as_ref()
                            .is_some_and(|g| g.goal_node(spot.origin).is_none())
                    };
                    if (walked_to || spot.gap(view.origin) < reach)
                        && !off_graph()
                        && crate::game::vehicle::seat::usable(host, cx, id, *slot)
                    {
                        view.vehicles.push(spot);
                    }
                }
            }
        });
        if crewed.is_empty() {
            return;
        }
        // What a rocket meets by the muzzle, or a tank's shell on its way,
        // besides the world: the script models and the hulls.
        let models = if views.iter().any(|(_, v)| match v.seat {
            None => v.rocket.is_some(),
            Some(s) => s.sight.is_some(),
        }) {
            self.game
                .module
                .script
                .as_mut()
                .map(|rt| rt.shot_models())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        for (slot, view) in views.iter_mut() {
            view.armor = self.armor_view(*slot, view, &crewed, teams, &models);
        }
        // A tank's shell bursts on what it meets first: the gun holds for
        // one that would not reach an enemy on foot, and with friendly fire
        // on for one whose splash takes a teammate.
        for (slot, view) in views.iter_mut() {
            let (slot, enemy) = (*slot, view.enemy);
            let Some(seat) = view.seat.as_mut() else {
                continue;
            };
            let Some(gun) = seat.sight else {
                continue;
            };
            // UO's `default_mp.cfg` sets it 1 (coduo-vehicles.md 13.10).
            let friendly_fire =
                crate::game::builtins::cvar::atoi(&self.live_cvar("scr_friendlyfire", "0")) != 0;
            if let Some(e) = enemy
                && let Some(path) = self.shell_path(slot, gun, e.origin, &models)
            {
                seat.shell_on = self.shell_on_foe(&path, gun, &e, &models);
                view.friend_in_line |=
                    friendly_fire && self.friend_in_shell_splash(slot, &path, teams);
            }
            if friendly_fire
                && let Some(a) = view.armor.as_mut()
                && let Some(path) = self.shell_path(slot, gun, a.centre, &models)
            {
                a.friend_in_line |= self.friend_in_shell_splash(slot, &path, teams);
            }
        }
    }

    /// Each live vehicle with a rider: its box, its velocity, its riders as
    /// a slot mask and their teams.
    fn crewed_vehicles(&self, teams: &[i32]) -> Vec<Crewed> {
        let Some(rt) = self.game.module.script.as_ref() else {
            return Vec::new();
        };
        let host = &rt.host;
        host.vehicles
            .in_slot_order()
            .into_iter()
            .filter_map(|id| {
                let v = host.vehicles.live.get(&id)?;
                let riders: Vec<usize> = v.seats.iter().flatten().copied().collect();
                if riders.is_empty() || host.ents.get(id).is_none_or(|e| e.unlinked) {
                    return None;
                }
                let info = host.vehicles.info_of(v);
                let spot = spot_of(id, v, info);
                let mask = riders
                    .iter()
                    .filter(|s| **s < 64)
                    .fold(0u64, |m, s| m | 1 << s);
                let sides = riders.iter().map(|s| team_of(teams, *s)).collect();
                Some(Crewed {
                    spot,
                    velocity: v.velocity,
                    crew: mask,
                    sides,
                })
            })
            .collect()
    }

    /// [`crate::bots::BotView::armor`]: the nearest vehicle an enemy rides
    /// in, in a clear line from the eye, for a bot on foot with a loaded
    /// launcher (past a rocket's splash, inside its range) or one driving a
    /// tank (inside the gun's range), and whether the tank's shell fired
    /// now meets it ([`shell_on_hull`]).
    fn armor_view(
        &self,
        slot: usize,
        view: &crate::bots::BotView,
        crewed: &[Crewed],
        teams: &[i32],
        models: &[crate::game::combat::PlacedModel],
    ) -> Option<ArmorView> {
        if !self.game.module.bot_admin.shoot || !view.playing || view.dead {
            return None;
        }
        let (min, max, speed, launcher) = match view.seat {
            Some(s) if s.seat == 1 && s.tank => {
                (0.0, crate::bots::VEHICLE_GUN_RANGE, s.gun_speed, None)
            }
            Some(_) => return None,
            None => {
                let r = view.rocket?;
                let def = self.game.module.weapon_table.get(r as usize)?;
                (
                    crate::bots::VEHICLE_ROCKET_MIN,
                    crate::bots::VEHICLE_ROCKET_RANGE,
                    def.projectile_speed,
                    Some(def),
                )
            }
        };
        let mine = team_of(teams, slot);
        let hostile = |their: i32| match mine {
            script::TEAM_AXIS => their != script::TEAM_AXIS,
            script::TEAM_ALLIES => their != script::TEAM_ALLIES,
            _ => true,
        };
        let me = self.core.clients[slot].as_ref()?.sim.as_ref()?;
        let eye = glam::Vec3::from(me.eye_origin());
        let world = self.game.world.as_ref().map(|w| &w.collision);
        let (_, c) = crewed
            .iter()
            .filter(|c| {
                (slot >= 64 || c.crew >> slot & 1 == 0) && c.sides.iter().any(|t| hostile(*t))
            })
            .map(|c| (crate::bots::dist_sq(view.origin, c.spot.centre()), c))
            .filter(|(d, _)| *d >= min * min && *d <= max * max)
            .filter(|(_, c)| {
                world.is_none_or(|w| {
                    let to = glam::Vec3::from(c.spot.centre());
                    let t = w.shot_trace(eye, to);
                    let end: [f32; 3] = (eye + (to - eye) * t.fraction).into();
                    hull_met(&c.spot, t.fraction, end)
                })
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        // Along the view and the hip cone round it as a shot this cmd
        // would spread (`Bot::think_armor` fires from the hip), nothing
        // within the rocket's splash of the muzzle; and the same once the
        // cone has settled, his walk alone keeping it open.
        let (muzzle_clear, rest_clear) = match (launcher, world) {
            (Some(def), Some(w)) => {
                let clear = |spread| {
                    super::cone_clear(
                        w,
                        models,
                        crate::game::combat::muzzle_point(&me.ps),
                        crate::game::combat::aim_frame([view.view[0], view.view[1]])[0],
                        spread,
                        def.explosion_radius + crate::bots::ROCKET_CLEAR_MARGIN,
                    )
                };
                let now = clear(crate::game::combat::hip_spread_now(def, me));
                (
                    now,
                    now || clear(crate::game::combat::hip_spread_rest(def, me)),
                )
            }
            _ => (true, true),
        };
        let shell_on = match (view.seat.and_then(|s| s.sight), world) {
            (Some(g), Some(w)) => {
                let rt = self.game.module.script.as_ref()?;
                let own = rt.host.vehicles.seat_of(slot)?.0;
                shell_on_hull(w, models, own, g, &c.spot)
            }
            _ => true,
        };
        Some(ArmorView {
            num: c.spot.num,
            centre: c.spot.centre(),
            velocity: c.velocity,
            crew: c.crew,
            shot_speed: speed,
            friend_in_line: self
                .bot_friend_in_line(slot, c.spot.centre(), teams, None, false)
                .0,
            muzzle_clear,
            rest_clear,
            shell_on,
        })
    }

    /// The splash radius of the shell the bot in `slot` fires from a
    /// vehicle's driver's seat (its `turretWeapon`'s `explosionRadius`), and
    /// the vehicle.
    fn shell_splash(&self, slot: usize) -> Option<(f32, vcod_gsc::EntId)> {
        let host = &self.game.module.script.as_ref()?.host;
        let (id, seat) = host.vehicles.seat_of(slot)?;
        let gun = host.vehicles.live.get(&id)?.weapons[0];
        let def = self.game.module.weapon_table.get(gun)?;
        (seat == 1 && gun != 0 && def.weapon_type == "projectile" && def.explosion_radius > 0.0)
            .then_some((def.explosion_radius, id))
    }

    /// [`ShellPath`] of the shell the tank `slot` drives would fire now
    /// along `gun` at `target`; `None` when its gun fires none.
    fn shell_path(
        &self,
        slot: usize,
        gun: GunSight,
        target: [f32; 3],
        models: &[crate::game::combat::PlacedModel],
    ) -> Option<ShellPath> {
        let (radius, own) = self.shell_splash(slot)?;
        let world = self.game.world.as_ref().map(|w| &w.collision);
        Some(ShellPath::trace(world, models, own, radius, gun, target))
    }

    /// Whether the shell along `path` could hurt the enemy `e`
    /// ([`ShellPath::hurts`]), stood where the bot last saw him and led by
    /// the shell's flight.
    fn shell_on_foe(
        &self,
        path: &ShellPath,
        gun: GunSight,
        e: &crate::bots::EnemyView,
        models: &[crate::game::combat::PlacedModel],
    ) -> bool {
        let Some(o) = self.core.clients[e.slot]
            .as_ref()
            .and_then(|c| c.sim.as_ref())
        else {
            return true;
        };
        let led = crate::bots::shot_lead(gun.muzzle, e.origin, e.velocity, gun.speed);
        let feet = glam::Vec3::from(e.eye) - glam::Vec3::Z * o.ps.view_height();
        let foe = ShellFoe {
            body: (o.blast_victim(e.slot))
                .stood_at(feet + glam::Vec3::from(led) - glam::Vec3::from(e.origin)),
            ride: o.seat.map(|s| s.vehicle),
        };
        let world = self.game.world.as_ref().map(|w| &w.collision);
        path.hurts(world, models, &foe)
    }

    /// Whether a teammate outside the hull stands within the splash of the
    /// shell's `path`, out to where it bursts, else to the target. Along
    /// the way, not only at its end: a shell grazing a slope a degree lower
    /// burst 185 units out, by a teammate the traced line passed over
    /// (mp_berlin).
    fn friend_in_shell_splash(&self, slot: usize, path: &ShellPath, teams: &[i32]) -> bool {
        let mine = team_of(teams, slot);
        if mine != script::TEAM_AXIS && mine != script::TEAM_ALLIES {
            return false;
        }
        let mates: Vec<glam::Vec3> = self
            .core
            .clients
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != slot && team_of(teams, *i) == mine)
            .filter_map(|(_, c)| c.as_ref()?.sim.as_ref())
            .filter(|o| o.playing() && o.seat.is_none_or(|s| s.vehicle != path.own.0))
            .map(|o| o.ps.origin)
            .collect();
        let end = path.burst.unwrap_or(path.target);
        let near =
            |from, to| crate::bots::friend_in_splash(from, to, path.radius, mates.iter().copied());
        near(path.muzzle, end) || near(path.target, path.target)
    }

    /// Test-facing: the kind of the live vehicle `num` (`info::KIND_*`).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_vehicle_kind(&self, num: u32) -> Option<i32> {
        let host = &self.game.module.script.as_ref()?.host;
        let (_, v) = host.vehicles.live.iter().find(|(id, _)| id.0 == num)?;
        Some(host.vehicles.info_of(v).kind)
    }

    /// Test-facing: vehicles the seven-second stuck kill destroyed this
    /// level.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_stuck_kills(&self) -> u32 {
        self.game
            .module
            .script
            .as_ref()
            .map_or(0, |rt| rt.host.vehicles.stuck_kills)
    }

    /// Test-facing: the times a launcher's rocket damaged a vehicle this
    /// level, and those that killed it.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_rocket_hits(&self) -> [u32; 2] {
        self.game
            .module
            .script
            .as_ref()
            .map_or([0; 2], |rt| rt.host.vehicles.rocket_hits)
    }

    /// Test-facing: a blast of `damage` on vehicle `num` from itself, as
    /// the stock self-destruct's `doDamage` (`_tankdrive_gmi.gsc`); false
    /// when `num` is no live vehicle.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_damage_vehicle(&mut self, num: u32, damage: i32) -> bool {
        let Some(rt) = self.game.module.script.as_mut() else {
            return false;
        };
        let Some((&id, v)) = rt.host.vehicles.live.iter().find(|(id, _)| id.0 == num) else {
            return false;
        };
        let o = v.pose.origin;
        rt.damage_vehicle(
            id,
            damage,
            crate::game::combat::Attacker::Entity(id),
            id,
            [o[0], o[1], o[2] + 1.0],
            "MOD_EXPLOSIVE",
        );
        true
    }

    /// Test-facing: stands vehicle `num` at `origin` facing `yaw` degrees,
    /// as its spawn does: its next think settles it on its wheels. False
    /// when `num` is no live vehicle.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_place_vehicle(&mut self, num: u32, origin: [f32; 3], yaw: f32) -> bool {
        use crate::game::vehicle::{Pose, physics::Physics, pose_collmap};
        let Some(rt) = self.game.module.script.as_mut() else {
            return false;
        };
        let host = &mut rt.host;
        let Some((&id, v)) = (host.vehicles.live.iter_mut()).find(|(id, _)| id.0 == num) else {
            return false;
        };
        let angles = [0.0, yaw, 0.0];
        v.pose = Pose { origin, angles };
        v.phys = Physics::spawn(origin.into(), angles.into(), v.phys.model);
        v.initialized = false;
        pose_collmap(host, id);
        true
    }

    /// Test-facing: from now on, keep each vehicle step's record.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_log_vehicle_thinks(&mut self) {
        if let Some(rt) = self.game.module.script.as_mut() {
            rt.host.vehicles.think_log = Some(Vec::new());
        }
    }

    /// Test-facing: the steps logged since [`Self::test_log_vehicle_thinks`].
    #[cfg(any(test, feature = "testing"))]
    pub fn test_vehicle_thinks(&self) -> Vec<crate::game::vehicle::ThinkLog> {
        self.game
            .module
            .script
            .as_ref()
            .and_then(|rt| rt.host.vehicles.think_log.clone())
            .unwrap_or_default()
    }

    /// Test-facing: where the bots read a burning hull, by entity number.
    pub fn test_wrecks(&self) -> Vec<[f32; 3]> {
        self.game.module.bot_parked.wrecks()
    }

    /// Test-facing: the vehicle the bot in `slot` walks to board.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_vehicle_target(&self, slot: usize) -> Option<u32> {
        self.game.module.driver.bots.get(&slot)?.vehicle_target()
    }

    /// Test-facing: each live vehicle in pool order with its contact clock
    /// as its riders read it ([`SeatView::contact_ms`]).
    #[cfg(any(test, feature = "testing"))]
    pub fn test_vehicle_contacts(&self) -> Vec<VehicleContact> {
        let Some(rt) = self.game.module.script.as_ref() else {
            return Vec::new();
        };
        let host = &rt.host;
        host.vehicles
            .in_slot_order()
            .into_iter()
            .filter_map(|id| {
                let v = host.vehicles.live.get(&id)?;
                Some(VehicleContact {
                    spot: spot_of(id, v, host.vehicles.info_of(v)),
                    driven: v.seats[1].is_some(),
                    contact_ms: v.phys.contact_ms(host.level_time_ms),
                })
            })
            .collect()
    }

    /// Test-facing: the tanks' shells in flight and those just burst.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_tank_shells(&self) -> Vec<TankShell> {
        let Some(rt) = self.game.module.script.as_ref() else {
            return Vec::new();
        };
        rt.host
            .missiles
            .vehicle_shells()
            .map(|(id, driver, vehicle, weapon, burst)| TankShell {
                num: id.0,
                driver,
                vehicle: vehicle.0,
                radius: self
                    .game
                    .module
                    .weapon_table
                    .get(weapon as usize)
                    .map_or(0.0, |d| d.explosion_radius),
                burst: burst.map(Into::into),
            })
            .collect()
    }

    /// Test-facing: the live body in `slot` as a tank's shell meets him.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_shell_foe(&self, slot: usize) -> Option<ShellFoe> {
        let o = self.core.clients[slot].as_ref()?.sim.as_ref()?;
        (o.playing() && !o.dead).then(|| ShellFoe {
            body: o.blast_victim(slot),
            ride: o.seat.map(|s| s.vehicle),
        })
    }

    /// Test-facing: whether `shell`, burst this tick, struck `foe` or could
    /// hurt him by the rule a bot tank driver fires by.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_shell_hurts(&mut self, shell: &TankShell, foe: &ShellFoe) -> bool {
        let driver = crate::game::combat::Attacker::Client(shell.driver);
        let Some((at, direct)) = (self.game.module.pending_explosions.iter())
            .find(|x| x.inflictor.0 == shell.vehicle && x.owner == Some(driver))
            .map(|x| (x.at, x.direct))
        else {
            return false;
        };
        let models = (self.game.module.script.as_mut())
            .map(|rt| rt.shot_models())
            .unwrap_or_default();
        let world = self.game.world.as_ref().map(|w| &w.collision);
        direct.is_some_and(|(slot, _)| slot == foe.body.slot)
            || blast_hurts(world, &models, at, shell.radius, foe)
    }

    /// Test-facing: each live vehicle in pool order, as a bot would see it.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_vehicles(&self) -> Vec<VehicleSpot> {
        let Some(rt) = self.game.module.script.as_ref() else {
            return Vec::new();
        };
        let host = &rt.host;
        host.vehicles
            .in_slot_order()
            .into_iter()
            .filter_map(|id| {
                let v = host.vehicles.live.get(&id)?;
                let info = host.vehicles.info_of(v);
                Some(spot_of(id, v, info))
            })
            .collect()
    }
}

/// A live vehicle's contact clock ([`Server::test_vehicle_contacts`]).
#[cfg(any(test, feature = "testing"))]
pub struct VehicleContact {
    pub spot: VehicleSpot,
    /// Somebody sits in the driver's seat.
    pub driven: bool,
    pub contact_ms: i32,
}

/// A tank's shell ([`Server::test_tank_shells`]).
#[cfg(any(test, feature = "testing"))]
pub struct TankShell {
    /// Its entity number, which a later missile takes again.
    pub num: u32,
    /// The driver's slot, and his vehicle's entity number.
    pub driver: usize,
    pub vehicle: u32,
    /// Its splash (`explosionRadius`), and where it burst, once it has.
    pub radius: f32,
    pub burst: Option<[f32; 3]>,
}

/// Half the narrower side of a vehicle's box: what its fits are keyed by.
fn half_width(info: &crate::game::vehicle::info::VehicleInfo) -> f32 {
    (info.maxs[0] - info.mins[0]).min(info.maxs[1] - info.mins[1]) * 0.5
}

/// A hull's sizes as its route reads them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct HullSize {
    /// Half the box's narrower side ([`half_width`]).
    half: f32,
    /// Half its length as its collision probes reach: the farther of
    /// `collisionFrontDist` and `collisionBackDist`, plus the probe box's
    /// 24 (`physics` `PROBES`; coduo-vehicles.md 12). A Panzer IV's is
    /// 136, a jeep's 84.
    long: f32,
}

impl HullSize {
    fn of(info: &crate::game::vehicle::info::VehicleInfo) -> Self {
        let half = half_width(info);
        HullSize {
            half,
            long: (info.collision_front_dist.max(info.collision_back_dist) + 24.0).max(half),
        }
    }

    /// The fit radii a plan tests: the hard fit, the full width, the length.
    fn radii(self) -> [f32; 3] {
        [self.half * FIT_SHARE, self.half, self.long]
    }
}

/// Vehicle `id` as a bot sees it: where it stands, its box, whether a tank.
fn spot_of(
    id: vcod_gsc::EntId,
    v: &crate::game::vehicle::Vehicle,
    info: &crate::game::vehicle::info::VehicleInfo,
) -> VehicleSpot {
    VehicleSpot {
        num: id.0,
        origin: v.pose.origin,
        yaw: v.pose.angles[1],
        mins: info.mins,
        maxs: info.maxs,
        tank: info.kind == KIND_TANK,
    }
}

/// The seat `slot` sits in, off the vehicle's record and wire fields.
fn seat_view(
    host: &crate::game::host::GameHost,
    slot: usize,
    targets: &[(usize, u32)],
) -> Option<SeatView> {
    let (id, seat) = host.vehicles.seat_of(slot)?;
    let v = host.vehicles.live.get(&id)?;
    let info = host.vehicles.info_of(v);
    let tank = info.kind == KIND_TANK;
    let yaw = v.pose.angles[1];
    // The turret's yaw is off the hull and the gunner's off the turret, both
    // in the hull's own frame (coduo-vehicles.md 2): on a slope their sum
    // with the hull's yaw is not where the gun points.
    let [pitch, turret, gunner_pitch] = v.phys.angles2;
    let gun_yaw = match seat {
        1 if tank => Some(v.phys.world_yaw(pitch, turret)),
        2 if info.has_gunner => Some(v.phys.world_yaw(gunner_pitch, turret + v.phys.gunner_yaw)),
        _ => None,
    };
    // The seat's gun's round: a tank's shell flies, the MGs' are bullets.
    let gun = match seat {
        1 => v.weapons[0],
        2 => v.weapons[2],
        _ => 0,
    };
    let gun_speed = host
        .weapons
        .get(gun)
        .filter(|d| gun != 0 && d.weapon_type == "projectile")
        .map_or(0.0, |d| d.projectile_speed);
    Some(SeatView {
        seat,
        tank,
        origin: v.pose.origin,
        yaw,
        speed: v.forward_speed,
        gun_yaw,
        driven: v.seats[1].is_some(),
        boarding: targets.iter().any(|&(s, n)| s != slot && n == id.0),
        gun_speed,
        crowd: Crowd::default(),
        room_behind: false,
        contact_ms: v.phys.contact_ms(host.level_time_ms),
        level_ms: host.level_time_ms,
        sight: None,
        shell_on: true,
        loaded: v.guns.timers[0] < 1,
        traverse: info.turret.horiz_left != 0.0 || info.turret.horiz_right != 0.0,
        short: false,
        capturing: false,
        off: false,
    })
}

/// How much further back than its back probes reach a four-wheel's way back
/// has to be clear for its driver to back round ([`SeatView::room_behind`]).
const BACK_ROOM: f32 = 96.0;

/// A trace toward a vehicle's middle that stops this near its box met the
/// hull.
const ARMOR_REACH: f32 = 24.0;

/// Whether a trace toward `spot`'s middle that stopped at `fraction`, at
/// `end`, met the hull: clear through, or stopped within [`ARMOR_REACH`] of
/// its box, the hull's own clip being able to stop it short of the middle.
fn hull_met(spot: &VehicleSpot, fraction: f32, end: [f32; 3]) -> bool {
    let up = end[2] - spot.origin[2];
    fraction >= 1.0
        || spot.gap(end) < ARMOR_REACH
            && up > spot.mins[2] - ARMOR_REACH
            && up < spot.maxs[2] + ARMOR_REACH
}

/// Whether a shell from the tank gun `gun` (its own hull `own`) strikes
/// the hull `spot` before anything else, or bursts on the world within
/// [`ARMOR_REACH`] of its box. A line the driver's eye had over a wall
/// flew the shell over the hull it aimed at, into a wall 800 units past
/// it, on mp_cassino.
fn shell_on_hull(
    world: &CollisionWorld,
    models: &[crate::game::combat::PlacedModel],
    own: vcod_gsc::EntId,
    gun: GunSight,
    spot: &VehicleSpot,
) -> bool {
    let muzzle = glam::Vec3::from(gun.muzzle);
    let half = spot
        .mins
        .iter()
        .chain(&spot.maxs)
        .fold(0.0f32, |m, v| m.max(v.abs()));
    let reach = muzzle.distance(spot.centre().into()) + half + ARMOR_REACH;
    let strike =
        super::breach::shell_strike(world, models, own, muzzle, gun.dir.into(), gun.speed, reach);
    match strike.map(|s| (s.at, s.model)) {
        Some((_, Some(m))) => m.id.0 == spot.num,
        Some((at, None)) => hull_met(spot, 0.0, at.into()),
        None => false,
    }
}

/// The way a shell fired from a tank's gun now would take at a target.
struct ShellPath {
    /// The tank's own hull, and the shell's splash radius.
    own: vcod_gsc::EntId,
    radius: f32,
    muzzle: glam::Vec3,
    target: glam::Vec3,
    /// Where it first strikes the world or a model, short of a splash's
    /// radius past the target, and the normal of that face; and where it is
    /// that far out else.
    burst: Option<glam::Vec3>,
    face: glam::Vec3,
    end: glam::Vec3,
}

/// The enemy a tank's shell is meant for, as its blast meets him.
#[derive(Clone, Copy, Debug)]
pub struct ShellFoe {
    body: crate::game::combat::BlastVictim,
    /// The vehicle he rides in, by entity number.
    ride: Option<u32>,
}

/// Whether a shell's blast at `at` could hurt `foe`: within `radius` of his
/// feet, with a line to him past the world and `models`
/// ([`crate::game::combat::can_damage`]). The hull he rides is no cover, the
/// blast hurting it too. Left out: the bodies between, and the tenth a
/// covered man still takes close by (`Blast::hit`).
fn blast_hurts(
    world: Option<&CollisionWorld>,
    models: &[crate::game::combat::PlacedModel],
    at: glam::Vec3,
    radius: f32,
    foe: &ShellFoe,
) -> bool {
    if at.distance(foe.body.origin) >= radius {
        return false;
    }
    let bare: Vec<_>;
    let models = match foe.ride {
        Some(ride) => {
            bare = (models.iter().filter(|m| m.id.0 != ride))
                .cloned()
                .collect();
            &bare
        }
        None => models,
    };
    world.is_none_or(|w| crate::game::combat::can_damage(at, &foe.body, w, models, &[], None) > 0.0)
}

impl ShellPath {
    fn trace(
        world: Option<&CollisionWorld>,
        models: &[crate::game::combat::PlacedModel],
        own: vcod_gsc::EntId,
        radius: f32,
        gun: GunSight,
        target: [f32; 3],
    ) -> ShellPath {
        let (muzzle, dir) = (glam::Vec3::from(gun.muzzle), glam::Vec3::from(gun.dir));
        let target = glam::Vec3::from(target);
        let reach = muzzle.distance(target) + radius;
        let strike = world.and_then(|w| {
            super::breach::shell_strike(w, models, own, muzzle, dir, gun.speed, reach)
        });
        let burst = strike.as_ref().map(|s| s.at);
        ShellPath {
            own,
            radius,
            muzzle,
            target,
            burst,
            face: strike.map_or(glam::Vec3::ZERO, |s| s.normal),
            end: burst.unwrap_or_else(|| {
                super::breach::shell_at(muzzle, dir, gun.speed, reach / gun.speed)
            }),
        }
    }

    /// Whether the shell strikes `foe`'s box on its way or its blast could
    /// hurt him ([`blast_hurts`]).
    fn hurts(
        &self,
        world: Option<&CollisionWorld>,
        models: &[crate::game::combat::PlacedModel],
        foe: &ShellFoe,
    ) -> bool {
        let b = &foe.body;
        let (lo, hi) = (b.origin + b.mins, b.origin + b.maxs);
        crate::game::combat::ray_box(self.muzzle, self.end, lo, hi).is_some()
            || self.burst.is_some_and(|at| {
                let at = crate::game::missile::uo_blast_point(world, at, self.face);
                blast_hurts(world, models, at, self.radius, foe)
            })
    }
}

/// A vehicle with a rider, for [`Server::armor_view`].
struct Crewed {
    spot: VehicleSpot,
    velocity: [f32; 3],
    /// The riders' slots as a mask, and each rider's team.
    crew: u64,
    sides: Vec<i32>,
}
/// How far past the hull's front or back a driver keeps teammates clear,
/// at rest and per unit/s of speed, and how wide of its sides.
const CROWD_REACH: f32 = 120.0;
const CROWD_REACH_PER_SPEED: f32 = 0.6;
const CROWD_MARGIN: f32 = 40.0;

/// [`Crowd`] round the vehicle `slot` drives, of the bodies on foot on
/// team `mine` (an axis or allies one; nobody is a teammate in `dm`).
fn crowd(
    host: &crate::game::host::GameHost,
    slot: usize,
    mine: i32,
    walkers: &[(usize, [f32; 3], i32)],
) -> Crowd {
    let Some((id, _)) = host.vehicles.seat_of(slot) else {
        return Crowd::default();
    };
    let Some(v) = host.vehicles.live.get(&id) else {
        return Crowd::default();
    };
    let info = host.vehicles.info_of(v);
    let hull = spot_of(id, v, info);
    crowd_round(&hull, v.forward_speed, slot, mine, walkers)
}

/// [`crowd`]'s strips round `hull` moving at `speed`: the teammates of
/// `mine` (an axis or allies team) on foot other than `slot` in the strip ahead or behind, out to
/// [`CROWD_REACH`] and more with speed, or within a corner's turn.
fn crowd_round(
    hull: &VehicleSpot,
    speed: f32,
    slot: usize,
    mine: i32,
    walkers: &[(usize, [f32; 3], i32)],
) -> Crowd {
    let mut c = Crowd::default();
    if mine != script::TEAM_AXIS && mine != script::TEAM_ALLIES {
        return c;
    }
    let (s, k) = hull.yaw.to_radians().sin_cos();
    let reach = CROWD_REACH + speed.abs() * CROWD_REACH_PER_SPEED;
    let (mins, maxs) = (hull.mins, hull.maxs);
    let corner = mins[0].abs().max(maxs[0]).hypot(mins[1].abs().max(maxs[1]));
    for &(_, p, _) in walkers.iter().filter(|w| w.0 != slot && w.2 == mine) {
        let (dx, dy) = (p[0] - hull.origin[0], p[1] - hull.origin[1]);
        if (p[2] - hull.origin[2]).abs() > maxs[2] + 64.0 {
            continue;
        }
        let (x, y) = (dx * k + dy * s, -dx * s + dy * k);
        let wide = y > mins[1] - CROWD_MARGIN && y < maxs[1] + CROWD_MARGIN;
        c.ahead |= wide && x > 0.0 && x < maxs[0] + reach;
        c.behind |= wide && x < 0.0 && x > mins[0] - reach;
        c.beside |= dx.hypot(dy) < corner + CROWD_MARGIN;
    }
    c
}

/// How far ahead along its route a driver steers: a hull turns wide, and
/// the graph's nodes stand a grid pitch apart.
const LOOK_AHEAD: f32 = 220.0;
/// A route node this near the hull is passed.
const PASS: f32 = 110.0;
/// A route goes again when its goal moves this far, when it makes no
/// headway on its next node for `HEADWAY_MS`, or after `REPLAN_MS`.
const RETARGET: f32 = 300.0;
const HEADWAY_MS: i32 = 5000;
const REPLAN_MS: i32 = 15_000;
/// A roam drives to a node at least this far off, found in this many
/// draws, the first `ROAM_AHEAD_DRAWS` of them ahead of the hull.
const ROAM_MIN: f32 = 1200.0;
const ROAM_DRAWS: usize = 16;
const ROAM_AHEAD_DRAWS: usize = 12;
/// The node expansions one plan may take.
const PLAN_EXPANSIONS: usize = 30_000;
/// Fit tests a worker takes at a time in [`Server::warm_hull_fits`].
const WARM_CHUNK: usize = 512;
/// Cache lookups a tick of the background pass takes ([`HullFits::warm_off_tick`]).
const WARM_LOOKUPS: usize = 16_384;
/// A node a hull fits on: its box, this share of the vehicle's half
/// width, clear of the world and the vehicle clip from `FIT_LIFT` over the
/// feet up `FIT_HEIGHT`, and no edge on the way steeper than a step.
const FIT_SHARE: f32 = 0.75;
const FIT_LIFT: f32 = 18.0;
const FIT_HEIGHT: f32 = 48.0;
/// What entering a node costs, in grid steps, where a box of the hull's
/// full half width does not fit, or one of its half length
/// ([`HullSize`]): a route keeps to open ground, where the hull's long
/// ends turn clear of the walls.
const TIGHT_STEPS: f32 = 2.0;
const NARROW_STEPS: f32 = 1.0;
/// What entering a node costs, in grid steps, where the hull's side would
/// meet another vehicle's box where that one stood at the plan, and how far up or down that reaches.
const OTHER_HULL_STEPS: f32 = 2.0;
const OTHER_HULL_RISE: f32 = 128.0;

/// One driver's route over the navigation graph.
pub(super) struct DriveRoute {
    path: Vec<u32>,
    next: usize,
    /// The goal point it was planned for, `None` for a roam.
    goal: Option<[f32; 3]>,
    /// Its last node stands more than [`PASS`] off the goal: the hull
    /// cannot reach it.
    short: bool,
    planned_ms: i32,
    /// Nearest the hull has come to the next node, and when.
    best: f32,
    best_ms: i32,
    /// For a goal the plan found no route to, what it failed on.
    failed: Option<PlanInputs>,
}

/// What a plan toward a goal answers from: its start and goal nodes, the
/// fit key and the fits' link epoch. The same inputs replay the same A*
/// over the same cached fits, so a failure stands until one moves.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PlanInputs {
    from: u32,
    to: u32,
    key: u32,
    links: u64,
}

impl PlanInputs {
    fn of(
        g: &crate::nav::NavGraph,
        half: f32,
        at: glam::Vec3,
        want: [f32; 3],
        links: u64,
    ) -> Option<Self> {
        Some(PlanInputs {
            from: g.nearest(at.into())?,
            to: g.goal_node(want).or_else(|| g.nearest(want))?,
            key: (half * FIT_SHARE) as u32,
            links,
        })
    }
}

/// The drivers' routes, for the graph they were found on, and where a hull
/// of a given half width fits.
#[derive(Default)]
pub(super) struct BotDrives {
    routes: BTreeMap<usize, DriveRoute>,
    fits: HullFits,
    /// The graph generation the routes were found on (`BotDriver::graph`).
    graph: u64,
}

impl BotDrives {
    /// A restart of the level: the routes ran over the old level's
    /// vehicles; the fits stay, the map being the same.
    pub(super) fn restart(&mut self) {
        self.routes.clear();
    }
}

/// Fit tests by node point and box half width, kept across graph
/// rebuilds: a rebuild follows a script brush link change, and a fit
/// reads only what its box meets, so only the fits whose box meets where a
/// relinked or moved submodel clipped before or clips now are dropped. A
/// `bas` restart relinks the walls, the graph is rebuilt, and every driver
/// plans again at once (cod11-map-cycle.md 4.9).
#[derive(Default)]
struct HullFits {
    fit: FitCache,
    /// Per lump-27 model, the world box its prims cover where the map
    /// placed them, taken on the map's first relink.
    spawn: Vec<Reach>,
    /// Each lump-27 model's link, and the posed models
    /// ([`CollisionWorld::model_poses`]), when the fits were taken.
    linked: Vec<bool>,
    poses: Vec<(usize, [u32; 12], Reach)>,
    /// The fit keys every node of the graph generation `warm_graph` has a
    /// fit for, since the last relink that saw a link change.
    warmed: Vec<u32>,
    warm_graph: u64,
    /// The background pass ([`HullFits::warm_off_tick`]): the keys it
    /// fills, for which graph generation and link epoch, its next node,
    /// and the thread testing what it found missing.
    pass: Vec<(u32, f32)>,
    pass_at: (u64, u64),
    warm: usize,
    worker: Option<FitWorker>,
    /// The graph generation whose background pass a dead worker ended:
    /// its plans take their own tests.
    dead: Option<u64>,
    /// Counts the relinks that dropped fits.
    links: u64,
}

impl HullFits {
    /// Drops the fits a submodel linked, unlinked or moved since the last
    /// call can change; all of them on a new map. A change that drops no
    /// fit keeps the link epoch, unless the background pass's worker tests
    /// on a copy taken before it.
    fn relink(&mut self, collision: &CollisionWorld) {
        let linked: Vec<bool> = (0..collision.model_count())
            .map(|m| collision.model_linked(m))
            .collect();
        let poses = collision.model_poses();
        if linked.len() != self.linked.len() {
            self.fit.clear();
            self.warmed.clear();
            self.links += 1;
            self.spawn = collision.model_boxes();
        } else if linked != self.linked || poses != self.poses {
            // Where model `m` clips: unlinked nowhere, else its pose's box
            // or its spawn box.
            let clip = |linked: &[bool], poses: &[(usize, [u32; 12], Reach)], m: usize| {
                linked[m].then(|| {
                    (poses.iter().find(|p| p.0 == m))
                        .map_or((None, self.spawn[m]), |p| (Some(p.1), p.2))
                })
            };
            let moved: Vec<Reach> = (0..linked.len())
                .map(|m| (clip(&self.linked, &self.poses, m), clip(&linked, &poses, m)))
                .filter(|(was, now)| was != now)
                .flat_map(|(was, now)| [was, now])
                .flatten()
                .map(|(_, at)| at)
                .collect();
            let before = self.fit.len();
            self.fit.retain(|(p, key), _| {
                let (lo, hi) = fit_box(glam::Vec3::from(p.map(f32::from_bits)), *key as f32);
                !moved.iter().any(|at| at.meets(&Reach { lo, hi }, 2.0))
            });
            if self.fit.len() != before || self.worker.is_some() {
                self.warmed.clear();
                self.links += 1;
            }
        }
        (self.linked, self.poses) = (linked, poses);
    }
}

impl HullFits {
    /// The warm pass of a server whose graph lands in the background, which
    /// no tick may wait on: a tick looks up [`WARM_LOOKUPS`] fits of `keys`
    /// from node `warm` on and sends the missing ones to a thread that
    /// tests them over a copy of the collision, and files the answers that
    /// came back. A relink or a new graph drops the thread and its answers
    /// still out, and the pass starts over. Until it ends a plan runs the
    /// tests it finds missing itself.
    fn warm_off_tick(
        &mut self,
        g: &std::sync::Arc<crate::nav::NavGraph>,
        collision: &vcod_common::collision::CollisionWorld,
        keys: Vec<(u32, f32)>,
        graph: u64,
    ) {
        if self.dead == Some(graph) {
            return;
        }
        if (self.worker.as_ref()).is_some_and(|w| w.graph != graph || w.links != self.links) {
            self.stop_worker();
        }
        let bits = |n: u32| g.nodes[n as usize].to_array().map(f32::to_bits);
        if let Some(w) = self.worker.as_mut() {
            loop {
                match w.done.try_recv() {
                    Ok(done) => {
                        w.out -= 1;
                        for (n, key, fit) in done {
                            self.fit.entry((bits(n), key)).or_insert(fit);
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        return self.worker_died(graph);
                    }
                }
            }
        }
        if self.pass != keys || self.pass_at != (graph, self.links) {
            (self.pass, self.pass_at, self.warm) = (keys, (graph, self.links), 0);
        }
        if self.pass.is_empty() {
            return;
        }
        if self.warm < g.nodes.len() {
            let mut missing = Vec::new();
            let mut lookups = 0;
            while self.warm < g.nodes.len() && lookups < WARM_LOOKUPS {
                let n = self.warm as u32;
                for &(key, r) in &self.pass {
                    lookups += 1;
                    if !self.fit.contains_key(&(bits(n), key)) {
                        missing.push((n, key, r));
                    }
                }
                self.warm += 1;
            }
            if !missing.is_empty() {
                let links = self.links;
                let w = (self.worker).get_or_insert_with(|| {
                    FitWorker::start(g.clone(), collision.clone(), graph, links)
                });
                if w.jobs.send(missing).is_err() {
                    return self.worker_died(graph);
                }
                w.out += 1;
            }
        } else if self.worker.as_ref().is_none_or(|w| w.out == 0) {
            self.warmed.extend(self.pass.drain(..).map(|k| k.0));
            self.worker = None;
        }
    }

    /// Drops the background worker and the answers it still owes; the pass
    /// looks its nodes up again.
    fn stop_worker(&mut self) {
        (self.worker, self.warm) = (None, 0);
    }

    /// A worker that panicked ends the background pass for graph
    /// generation `graph`: a new one would meet the same fit again.
    fn worker_died(&mut self, graph: u64) {
        log::warn!("bots: the hull fit thread died; drivers test their own fits on this graph");
        self.stop_worker();
        self.pass.clear();
        self.dead = Some(graph);
    }
}

/// A thread testing fits for [`HullFits::warm_off_tick`] over a copy of the
/// collision taken at the graph generation `graph` and the fits' link
/// epoch `links`. Dropped, it ends after the batch in hand.
struct FitWorker {
    graph: u64,
    links: u64,
    jobs: std::sync::mpsc::Sender<Vec<(u32, u32, f32)>>,
    done: std::sync::mpsc::Receiver<Vec<(u32, u32, bool)>>,
    /// Batches sent and not yet back.
    out: usize,
}

impl FitWorker {
    fn start(
        g: std::sync::Arc<crate::nav::NavGraph>,
        collision: vcod_common::collision::CollisionWorld,
        graph: u64,
        links: u64,
    ) -> Self {
        let (jobs, todo) = std::sync::mpsc::channel::<Vec<(u32, u32, f32)>>();
        let (answer, done) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("hull fits".into())
            .spawn(move || {
                for batch in todo {
                    let fits: Vec<(u32, u32, bool)> = (batch.into_iter())
                        .map(|(n, key, r)| (n, key, test_fit(&collision, g.nodes[n as usize], r)))
                        .collect();
                    if answer.send(fits).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn the hull fit thread");
        FitWorker {
            graph,
            links,
            jobs,
            done,
            out: 0,
        }
    }
}

/// Whether a hull of fit radius `r` fits on a node at `node`.
fn test_fit(collision: &vcod_common::collision::CollisionWorld, node: glam::Vec3, r: f32) -> bool {
    let p = node + glam::Vec3::Z * FIT_LIFT;
    !collision.box_position_test(
        p,
        glam::Vec3::new(-r, -r, 0.0),
        glam::Vec3::new(r, r, FIT_HEIGHT),
        vcod_common::collision::CONTENTS_SOLID | vcod_common::collision::CONTENTS_VEHICLE_CLIP,
    )
}

/// The box a hull of fit radius `r` is tested in on a node at `node`.
fn fit_box(node: glam::Vec3, r: f32) -> (glam::Vec3, glam::Vec3) {
    let p = node + glam::Vec3::Z * FIT_LIFT;
    (
        p + glam::Vec3::new(-r, -r, 0.0),
        p + glam::Vec3::new(r, r, FIT_HEIGHT),
    )
}

impl BotDrives {
    pub(super) fn forget(&mut self, slot: usize) {
        self.routes.remove(&slot);
    }

    /// Whether `slot`'s route toward `want` (`None` a roam) is to be
    /// planned again at `now`: none kept, the goal moved, a roam driven
    /// out, no headway, or old.
    fn stale(&self, slot: usize, want: Option<[f32; 3]>, now: i32) -> bool {
        self.routes.get(&slot).is_none_or(|r| {
            let moved = match (r.goal, want) {
                (Some(a), Some(b)) => glam::Vec3::from(a).distance(b.into()) > RETARGET,
                (None, None) => false,
                _ => true,
            };
            moved
                || r.next >= r.path.len() && want.is_none()
                || now.wrapping_sub(r.best_ms) > HEADWAY_MS
                || now.wrapping_sub(r.planned_ms) > REPLAN_MS
        })
    }

    /// Keeps a plan's route, or for a goal no route reached an empty one
    /// with the inputs it `failed` on.
    fn keep(
        &mut self,
        slot: usize,
        path: Option<Vec<u32>>,
        want: Option<[f32; 3]>,
        short: bool,
        failed: Option<PlanInputs>,
        now: i32,
    ) {
        let failed = if path.is_some() { None } else { failed };
        if path.is_none() && failed.is_none() {
            return;
        }
        let route = DriveRoute {
            path: path.unwrap_or_default(),
            next: 0,
            goal: want,
            short,
            planned_ms: now,
            best: f32::INFINITY,
            best_ms: now,
            failed,
        };
        self.routes.insert(slot, route);
    }
}

impl Server {
    /// The point a bot driving a vehicle steers at toward `goal`, along a
    /// route over the graph's nodes its hull fits on (no ladder, jump or
    /// step-high edge); `None` with nothing to drive to, `seat.short` set
    /// when that is a route run out short of the goal.
    pub(super) fn drive_waypoint(
        &mut self,
        slot: usize,
        goal: crate::bots::Goal,
        seat: &mut SeatView,
    ) -> Option<[f32; 3]> {
        use crate::bots::Goal;
        let g = self.game.module.driver.nav.clone()?;
        let graph = self.game.module.driver.graph;
        let drives = &mut self.game.module.bot_drives;
        if drives.graph != graph {
            drives.graph = graph;
            drives.routes.clear();
        }
        let hull = self.seated_hull(slot)?;
        let half = hull.half;
        let now = self.core.sv_time_ms;
        let at = glam::Vec3::from(seat.origin);
        let flat = |p: glam::Vec3| (p - at).truncate().length();
        let want = match goal {
            Goal::Hold => {
                self.game.module.bot_drives.routes.remove(&slot);
                return None;
            }
            Goal::To(p) => Some(p),
            Goal::Roam | Goal::Away(_) | Goal::Clear(_) => None,
        };
        let mut stale = self.game.module.bot_drives.stale(slot, want, now);
        // A failure stands while its inputs do: the same A* would fail again.
        if !stale
            && let Some(failed) = self
                .game
                .module
                .bot_drives
                .routes
                .get(&slot)
                .and_then(|r| r.failed)
        {
            let links = self.fit_links();
            stale = want.and_then(|p| PlanInputs::of(&g, half, at, p, links)) != Some(failed);
        }
        if stale {
            self.game.module.bot_drives.routes.remove(&slot);
            let mut rng = self.game.module.driver.bots.get(&slot).map_or(1, |b| b.rng);
            let path = self.plan_drive(slot, &g, hull, at, seat.yaw, want, &mut rng);
            if let Some(b) = self.game.module.driver.bots.get_mut(&slot) {
                b.rng = rng;
            }
            let short = want.is_some_and(|p| ends_short(&g, path.as_deref(), at, p));
            let links = self.game.module.bot_drives.fits.links;
            let failed = want.and_then(|p| PlanInputs::of(&g, half, at, p, links));
            self.game
                .module
                .bot_drives
                .keep(slot, path, want, short, failed, now);
        }
        let r = self.game.module.bot_drives.routes.get_mut(&slot)?;
        let on = gone_past(
            &r.path,
            r.next,
            |n| flat(g.nodes[n as usize]),
            |a, b| {
                (g.nodes[a as usize] - g.nodes[b as usize])
                    .truncate()
                    .length()
            },
        );
        if on != r.next {
            r.next = on;
            r.best = f32::INFINITY;
            r.best_ms = now;
        }
        while r.next < r.path.len() && flat(g.nodes[r.path[r.next] as usize]) < PASS {
            r.next += 1;
            r.best = f32::INFINITY;
            r.best_ms = now;
        }
        let Some(&n) = r.path.get(r.next) else {
            // Driven out: a goal is there, or as near as the hull goes; a
            // roam plans again next tick.
            seat.short = r.short;
            return None;
        };
        let d = flat(g.nodes[n as usize]);
        if d < r.best - 8.0 {
            r.best = d;
            r.best_ms = now;
        }
        let ahead = r.path[r.next..]
            .iter()
            .map(|&n| g.nodes[n as usize])
            .find(|p| flat(*p) >= LOOK_AHEAD)
            .unwrap_or(g.nodes[*r.path.last()? as usize]);
        Some(ahead.into())
    }

    /// Fills the hull fit cache for every node and every live vehicle's
    /// box: when the graph lands, after a link change, and when a vehicle
    /// of a new size spawns. Where the graph is built on the tick it is all
    /// at once, on the bots' threads, and a driver's plan then never runs a
    /// test itself: a plan into fits never
    /// taken ran up to 21k tests, 96 ms, in one tick (cod11-map-cycle.md
    /// 4.9). Taking a fit early changes no answer a plan reads
    /// (cod4-server-frame.md 15.4). A server whose graph lands in the
    /// background fills it off the tick over ticks instead
    /// ([`HullFits::warm_off_tick`]), and its plans run the tests they find
    /// missing until that pass ends.
    pub(super) fn warm_hull_fits(&mut self) {
        let background = self.game.module.driver.nav_background;
        let (Some(g), Some(world), Some(rt)) = (
            self.game.module.driver.nav.as_ref(),
            self.game.world.as_ref(),
            self.game.module.script.as_ref(),
        ) else {
            return;
        };
        let host = &rt.host;
        if host.vehicles.live.is_empty()
            || crate::game::builtins::cvar::atoi(&self.live_cvar(VEHICLES_CVAR, "1")) == 0
        {
            // No thread idles on a copy of the collision with no hull to fill.
            self.game.module.bot_drives.fits.stop_worker();
            return;
        }
        let hull = &mut self.game.module.bot_drives.fits;
        hull.relink(&world.collision);
        let graph = self.game.module.driver.graph;
        if hull.warm_graph != graph {
            hull.warm_graph = graph;
            hull.warmed.clear();
            hull.worker = None;
        }
        // Each box's fit radii, as `plan_route` keys them, not yet warmed.
        let mut keys: Vec<(u32, f32)> = host
            .vehicles
            .live
            .values()
            .flat_map(|v| HullSize::of(host.vehicles.info_of(v)).radii())
            .map(|r| (r as u32, r))
            .filter(|k| !hull.warmed.contains(&k.0))
            .collect();
        keys.sort_by_key(|k| k.0);
        keys.dedup_by_key(|k| k.0);
        if background {
            hull.warm_off_tick(g, &world.collision, keys, graph);
            return;
        }
        if keys.is_empty() {
            return;
        }
        let bits = |n: u32| g.nodes[n as usize].to_array().map(f32::to_bits);
        let todo: Vec<(u32, u32, f32)> = (0..g.nodes.len() as u32)
            .flat_map(|n| keys.iter().map(move |&(key, r)| (n, key, r)))
            .filter(|&(n, key, _)| !hull.fit.contains_key(&(bits(n), key)))
            .collect();
        let chunks: Vec<&[(u32, u32, f32)]> = todo.chunks(WARM_CHUNK).collect();
        let collision = &world.collision;
        let fits = crate::bots::driver::par::map(&chunks, |c| {
            c.iter()
                .map(|&(n, _, r)| test_fit(collision, g.nodes[n as usize], r))
                .collect::<Vec<bool>>()
        });
        for (&(n, key, _), fit) in todo.iter().zip(fits.into_iter().flatten()) {
            hull.fit.insert((bits(n), key), fit);
        }
        hull.warmed.extend(keys.iter().map(|k| k.0));
    }

    /// The sizes of the vehicle `slot` sits in.
    fn seated_hull(&self, slot: usize) -> Option<HullSize> {
        let host = &self.game.module.script.as_ref()?.host;
        let (id, _) = host.vehicles.seat_of(slot)?;
        let info = host.vehicles.info_of(host.vehicles.live.get(&id)?);
        Some(HullSize::of(info))
    }

    /// The fits' link epoch, once they have dropped what the brush links
    /// since moved.
    fn fit_links(&mut self) -> u64 {
        let hull = &mut self.game.module.bot_drives.fits;
        if let Some(world) = self.game.world.as_ref() {
            hull.relink(&world.collision);
        }
        hull.links
    }

    /// [`plan_route`] for the vehicle's hull, on the fits cache once it has
    /// dropped what the brush links since moved.
    fn plan_drive(
        &mut self,
        slot: usize,
        g: &crate::nav::NavGraph,
        hull: HullSize,
        at: glam::Vec3,
        yaw: f32,
        want: Option<[f32; 3]>,
        rng: &mut u64,
    ) -> Option<Vec<u32>> {
        let world = self.game.world.as_ref()?;
        let fits = &mut self.game.module.bot_drives.fits;
        fits.relink(&world.collision);
        let others = self.other_hulls(slot, hull);
        let fits = &mut self.game.module.bot_drives.fits;
        plan_route(
            g,
            &world.collision,
            &mut fits.fit,
            hull,
            at,
            yaw,
            want,
            &others,
            rng,
        )
    }

    /// Every live vehicle but the one `slot` sits in, as [`plan_route`]'s
    /// `others`: its origin, and how near it a node puts `hull`'s side on
    /// its box (its farthest corner across, plus `hull`'s half width).
    fn other_hulls(&self, slot: usize, hull: HullSize) -> Vec<(glam::Vec3, f32)> {
        let Some(rt) = self.game.module.script.as_ref() else {
            return Vec::new();
        };
        let host = &rt.host;
        let own = host.vehicles.seat_of(slot).map(|s| s.0);
        (host.vehicles.live.iter())
            .filter(|(id, _)| Some(**id) != own)
            .map(|(_, v)| {
                let info = host.vehicles.info_of(v);
                let (lo, hi) = (info.mins, info.maxs);
                let corner = lo[0].abs().max(hi[0]).hypot(lo[1].abs().max(hi[1]));
                (glam::Vec3::from(v.pose.origin), corner + hull.half)
            })
            .collect()
    }
}

/// The fit cache: whether a hull fits, by node point bits and fit radius.
/// A plan looks up about three fits a node it expands, so the hash is the
/// cheap one; nothing iterates the map where its order shows.
type FitCache = vcod_gsc::fxhash::FxHashMap<([u32; 3], u32), bool>;

/// A* from the node nearest `at` to the node nearest `want` (for a roam a
/// random far node with room to turn the hull, [`roam_node`] off the
/// hull's `yaw`) over the nodes
/// `hull` fits on, through `fit`, a node
/// with no room for the full width or the length, or within reach of one
/// of `others` (an origin and its reach across), costing more to enter.
/// A goal out of reach routes to the reached node nearest it. A hull with
/// no room to turn round where it stands sets off ahead when a route that
/// does reaches the goal. A roam keeps to the nodes with room for the full
/// width as far as they go, and a route short of its goal ends where that
/// room does ([`keep_to_room`]).
#[allow(clippy::too_many_arguments)]
fn plan_route(
    g: &crate::nav::NavGraph,
    collision: &vcod_common::collision::CollisionWorld,
    fit: &mut FitCache,
    hull: HullSize,
    at: glam::Vec3,
    yaw: f32,
    want: Option<[f32; 3]>,
    others: &[(glam::Vec3, f32)],
    rng: &mut u64,
) -> Option<Vec<u32>> {
    let long = hull.long;
    let mut test = |n: u32, r: f32| {
        let node = g.nodes[n as usize];
        *fit.entry((node.to_array().map(f32::to_bits), r as u32))
            .or_insert_with(|| test_fit(collision, node, r))
    };
    let from = g.nearest(at.into())?;
    let to = match want {
        Some(p) => g.goal_node(p).or_else(|| g.nearest(p))?,
        // Ended where the hull's length did not turn, in a pocket or by the
        // map's edge, the next roam turned it round against the walls.
        None => roam_node(g, at, yaw, rng, |n| test(n, long))?,
    };
    // Where the hull's length has no room, the route leaves ahead of it if
    // any does: one that set off behind turned the hull in place against
    // the walls.
    let facing = glam::Vec2::from_angle(yaw.to_radians());
    let behind = |q: glam::Vec3| {
        let off = (q - at).truncate();
        off.length() < LOOK_AHEAD && off.dot(facing) < 0.0
    };
    let room = test_fit(collision, at, long);
    let mut plan = |roomy: bool| {
        let ahead = (!room)
            .then(|| search(g, from, to, &mut test, hull, others, roomy, behind))
            .flatten()
            .filter(|p| p.last() == Some(&to));
        ahead.or_else(|| search(g, from, to, &mut test, hull, others, roomy, |_| false))
    };
    // A tank sent down a lane on a roam, or toward a spot past it, met the
    // walls at the lane's first bend and turned round between them
    // (mp_cassino's lane by (2850, -550)).
    if want.is_none() {
        return plan(true).or_else(|| plan(false));
    }
    let path = plan(false)?;
    if path.last() == Some(&to) {
        return Some(path);
    }
    let wide = hull.half;
    keep_to_room(path, |n| test(n, wide))
}

/// A route cut at its first node with no room for the full width past one
/// with room, the start included; `None` cut to its start.
fn keep_to_room(mut path: Vec<u32>, mut roomy: impl FnMut(u32) -> bool) -> Option<Vec<u32>> {
    let mut had_room = false;
    if let Some(i) = path.iter().position(|&n| {
        let room = roomy(n);
        had_room |= room;
        had_room && !room
    }) {
        path.truncate(i);
    }
    (path.len() > 1).then_some(path)
}

/// [`plan_route`]'s A* from `from` to `to` through no node `shun` names,
/// and with `roomy` none past `from` without room for the full width.
#[allow(clippy::too_many_arguments)]
fn search(
    g: &crate::nav::NavGraph,
    from: u32,
    to: u32,
    test: &mut impl FnMut(u32, f32) -> bool,
    hull: HullSize,
    others: &[(glam::Vec3, f32)],
    roomy: bool,
    shun: impl Fn(glam::Vec3) -> bool,
) -> Option<Vec<u32>> {
    let [r, wide, long] = hull.radii();
    let tight = TIGHT_STEPS * g.spacing;
    let narrow = NARROW_STEPS * g.spacing;
    // By x, so a node reads only the hulls whose reach (a unit over, for
    // rounding) spans its x; then the rise and each axis before the
    // length, which is never under either axis's run.
    let mut others = others.to_vec();
    others.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    let span = others.iter().fold(0.0f32, |s, o| s.max(o.1)) + 1.0;
    let crowded = |n: u32| {
        let p = g.nodes[n as usize];
        let first = others.partition_point(|o| o.0.x <= p.x - span);
        let near = others[first..].iter().take_while(|o| o.0.x < p.x + span);
        near.copied().any(|(o, reach)| {
            let d = p - o;
            d.z.abs() < OTHER_HULL_RISE
                && d.x.abs() < reach
                && d.y.abs() < reach
                && d.truncate().length() < reach
        })
    };
    let goal = g.nodes[to as usize];
    let h = |n: u32| g.nodes[n as usize].distance(goal);
    let mut open = std::collections::BinaryHeap::new();
    // Each node's best cost so far and the node it came from;
    // infinite while unreached.
    let mut cost = vec![(f32::INFINITY, u32::MAX); g.nodes.len()];
    cost[from as usize] = (0.0, from);
    // What entering each node costs over its edge's length, once tested.
    let mut extra: Vec<Option<f32>> = vec![None; g.nodes.len()];
    extra[from as usize] = Some(0.0);
    open.push(std::cmp::Reverse((ordered(h(from)), from)));
    let (mut best, mut best_h) = (from, h(from));
    let mut expanded = 0;
    while let Some(std::cmp::Reverse((f, n))) = open.pop() {
        // A node met again cheaper since this entry went on.
        if f != ordered(cost[n as usize].0 + h(n)) {
            continue;
        }
        // A node is tested as it comes off the heap, not as it goes
        // on: the frontier left at the goal is never tested.
        if n != from && (!test(n, r) || roomy && !test(n, wide)) {
            continue;
        }
        // Its room is read as it first comes off too; a cost found goes
        // on and the node waits its turn again.
        if extra[n as usize].is_none() {
            let room = if !test(n, wide) {
                tight
            } else if !test(n, long) {
                narrow
            } else {
                0.0
            };
            let e = room
                + if crowded(n) {
                    OTHER_HULL_STEPS * g.spacing
                } else {
                    0.0
                };
            extra[n as usize] = Some(e);
            if e > 0.0 {
                cost[n as usize].0 += e;
                open.push(std::cmp::Reverse((ordered(cost[n as usize].0 + h(n)), n)));
                continue;
            }
        }
        if n == to {
            best = to;
            break;
        }
        expanded += 1;
        if expanded > PLAN_EXPANSIONS {
            break;
        }
        let here = cost[n as usize].0;
        let p = g.nodes[n as usize];
        if h(n) < best_h {
            (best, best_h) = (n, h(n));
        }
        // A node has one edge to each node it links (`NavGraph::link_as`).
        for e in &g.edges[n as usize] {
            let m = e.to;
            let q = g.nodes[m as usize];
            if e.jump || e.leap || (q.z - p.z).abs() > vcod_common::pmove::STEPSIZE || shun(q) {
                continue;
            }
            let c = here + p.distance(q) + extra[m as usize].unwrap_or(0.0);
            if c < cost[m as usize].0 {
                cost[m as usize] = (c, n);
                open.push(std::cmp::Reverse((ordered(c + h(m)), m)));
            }
        }
    }
    let mut path = vec![best];
    // `best` was expanded, so its chain runs back to `from`, its own
    // parent.
    loop {
        let last = path[path.len() - 1];
        let prev = cost[last as usize].1;
        if prev == last {
            break;
        }
        path.push(prev);
    }
    path.reverse();
    (path.len() > 1).then_some(path)
}

/// Whether a route (`None` none found) leaves the hull at `at` more than
/// [`PASS`] short of `want`: run out at its last node, or, found none, at
/// the node it stands by. A failed plan read as never short held a driver
/// idle where no node a hull fits on comes nearer.
fn ends_short(
    g: &crate::nav::NavGraph,
    path: Option<&[u32]>,
    at: glam::Vec3,
    want: [f32; 3],
) -> bool {
    path.and_then(|p| p.last().copied())
        .or_else(|| g.nearest(at.into()))
        .is_some_and(|n| g.nodes[n as usize].distance(glam::Vec3::from(want)) > PASS)
}

/// A roam's goal: a node at least [`ROAM_MIN`] off `at` that `fits`, drawn
/// at random, on the first [`ROAM_AHEAD_DRAWS`] draws only ahead of a hull
/// facing `yaw` (degrees). Drawn anywhere, a roam redrawn where the last
/// one ended turned a tank round in a lane it had no room to turn in.
fn roam_node(
    g: &crate::nav::NavGraph,
    at: glam::Vec3,
    yaw: f32,
    rng: &mut u64,
    mut fits: impl FnMut(u32) -> bool,
) -> Option<u32> {
    let facing = glam::Vec2::from_angle(yaw.to_radians());
    (0..ROAM_DRAWS).find_map(|i| {
        let n = (rand_from(rng) as usize % g.nodes.len()) as u32;
        let off = (g.nodes[n as usize] - at).truncate();
        let ahead = i >= ROAM_AHEAD_DRAWS || off.dot(facing) > 0.0;
        (ahead && off.length() > ROAM_MIN && fits(n)).then_some(n)
    })
}

/// The route node from `next` on that the hull is to steer by: the one
/// nearest it (`away`) within a look-ahead's run along the route (`step`
/// between two nodes). A hull off its route nearer a later node than the
/// next has gone past those between, wider than [`PASS`]: kept, the
/// look-ahead took one of them behind it as the waypoint once it was
/// [`LOOK_AHEAD`] off, and a tank turned round in a lane too short for it.
fn gone_past(
    path: &[u32],
    next: usize,
    away: impl Fn(u32) -> f32,
    step: impl Fn(u32, u32) -> f32,
) -> usize {
    let Some(&first) = path.get(next) else {
        return next;
    };
    let (mut on, mut near, mut run) = (next, away(first), 0.0);
    for i in next + 1..path.len() {
        run += step(path[i - 1], path[i]);
        if run > LOOK_AHEAD {
            break;
        }
        let d = away(path[i]);
        if d < near {
            (on, near) = (i, d);
        }
    }
    on
}

/// An f32 cost as a heap key; costs are finite and non-negative.
fn ordered(c: f32) -> u32 {
    c.to_bits()
}

/// How long a vehicle holds its pose before its nodes are tested: a
/// second. A tank on the move is met by the walk's own stall handling.
const PARK_TICKS: u32 = 20;
/// How far, across and up or down, from a parked vehicle's origin its
/// collmap can cover a node: the tanks' (`script_vehicle_collmap` *28,
/// x -136..124, y -72..72) reach 154 at a corner, and a body 15 more.
const PARK_REACH: f32 = 192.0;
/// What a parked vehicle may drift off the pose it parked in, in units and
/// degrees, and still be parked.
const PARK_SLACK: f32 = 1.0;
/// How far a parked vehicle may move before the nodes it covered are let
/// go: a tank at mp_cassino's stair foot at (440, -1088, 13) parked again
/// a few units off three times, and each move let the stair go for a
/// second (seed 1).
const PARK_SHOVE: f32 = 48.0;

/// One live vehicle's pose, the ticks it has held it within
/// [`PARK_SLACK`], and the graph's nodes its collmap covered where it last
/// parked.
struct Parked {
    pose: crate::game::vehicle::Pose,
    still: u32,
    at: [f32; 3],
    nodes: Vec<u32>,
    /// Once it burns ([`crate::game::vehicle::Vehicle::dead`]).
    wreck: Option<Wreck>,
}

/// A burning hull where it died, and the graph's nodes inside
/// [`crate::bots::WRECK_REACH`] of it with their distance across.
struct Wreck {
    at: [f32; 3],
    nodes: Vec<(u32, f32)>,
}

/// Each live vehicle's [`Parked`]; the union of their nodes, sorted, is
/// what the followers plan round (`nav::Follower::blocked`), with the burning hulls' added
/// ([`Self::blocked_at`]).
#[derive(Default)]
pub(super) struct ParkedVehicles {
    /// The graph generation the nodes are on (`BotDriver::graph`).
    graph: u64,
    each: HashMap<vcod_gsc::EntId, Parked>,
    pub(super) blocked: std::sync::Arc<[u32]>,
    /// [`Self::blocked`] and every burning hull's nodes, sorted.
    round_wrecks: std::sync::Arc<[u32]>,
}

/// A bot inside a burning hull's reach plans round the hull's nodes this
/// much nearer it than his own feet, one grid pitch at its coarsest: the
/// way out never turns in past the hull.
const WRECK_DEEPER: f32 = 48.0;

impl ParkedVehicles {
    /// The burning hulls, in entity order (`bots::BotView::wrecks`).
    pub(super) fn wrecks(&self) -> Vec<[f32; 3]> {
        let mut w: Vec<_> = (self.each.iter())
            .filter_map(|(id, p)| Some((id.0, p.wreck.as_ref()?.at)))
            .collect();
        w.sort_unstable_by_key(|w| w.0);
        w.into_iter().map(|w| w.1).collect()
    }

    /// What the follower of a bot at `at` plans round: the parked
    /// vehicles' nodes and the burning hulls'; of a hull whose reach he
    /// stands in, only those [`WRECK_DEEPER`] nearer it than he is.
    pub(super) fn blocked_at(&self, at: Option<[f32; 3]>) -> std::sync::Arc<[u32]> {
        let reach = crate::bots::WRECK_REACH;
        let inside = |w: &[f32; 3], a: [f32; 3]| {
            let d = (w[0] - a[0]).hypot(w[1] - a[1]);
            (d < reach && (w[2] - a[2]).abs() < reach).then_some(d)
        };
        let Some(a) = at else {
            return self.blocked.clone();
        };
        let wrecks = || self.each.values().filter_map(|p| p.wreck.as_ref());
        if wrecks().all(|w| inside(&w.at, a).is_none()) {
            return self.round_wrecks.clone();
        }
        let mut all = self.blocked.to_vec();
        for w in wrecks() {
            let keep = inside(&w.at, a).map_or(f32::MAX, |d| d - WRECK_DEEPER);
            all.extend(w.nodes.iter().filter(|n| n.1 < keep).map(|n| n.0));
        }
        all.sort_unstable();
        all.dedup();
        all.into()
    }
}

impl Server {
    /// Updates [`ParkedVehicles`] for this tick's vehicle poses. The graph
    /// is built without the vehicles; one standing over its nodes covers
    /// them, and a bot walking that way wedged between mp_cassino's stair
    /// at (426, -958, 60) and a Panzer IV's rear (seed 23).
    pub(super) fn park_vehicles(&mut self) {
        let (Some(g), Some(world), Some(rt)) = (
            self.game.module.driver.nav.as_ref(),
            self.game.world.as_ref(),
            self.game.module.script.as_ref(),
        ) else {
            return;
        };
        let host = &rt.host;
        let live: Vec<LiveHull> = (host.vehicles.live.iter())
            .map(|(id, v)| LiveHull {
                id: *id,
                pose: v.pose,
                dead: v.dead,
                linked: host.ents.get(*id).is_some_and(|e| !e.unlinked),
            })
            .collect();
        let graph = self.game.module.driver.graph;
        self.game
            .module
            .bot_parked
            .update(g, graph, &world.collision, &live);
    }
}

/// What [`ParkedVehicles::update`] reads of one live vehicle.
struct LiveHull {
    id: vcod_gsc::EntId,
    pose: crate::game::vehicle::Pose,
    dead: bool,
    /// Its entity is linked: a dead one burns until its second blast
    /// unlinks it.
    linked: bool,
}

impl ParkedVehicles {
    /// One tick of the live vehicles on graph `g` (`graph` its generation): a
    /// pose held [`PARK_TICKS`] covers the nodes its collmap blocks, a move
    /// past [`PARK_SHOVE`] lets them go, and a dead linked hull burns where
    /// it died.
    fn update(
        &mut self,
        g: &crate::nav::NavGraph,
        graph: u64,
        collision: &vcod_common::collision::CollisionWorld,
        live: &[LiveHull],
    ) {
        if self.graph != graph {
            *self = ParkedVehicles {
                graph,
                ..Default::default()
            };
        }
        let mut changed = false;
        self.each.retain(|id, p| {
            let keep = live.iter().any(|v| v.id == *id);
            changed |= !keep && (!p.nodes.is_empty() || p.wreck.is_some());
            keep
        });
        for v in live {
            let p = self.each.entry(v.id).or_insert(Parked {
                pose: v.pose,
                still: 0,
                at: v.pose.origin,
                nodes: Vec::new(),
                wreck: None,
            });
            // A live hull is no wreck, whatever a record of its number left
            // (a restart reissues map vehicles under the same handles).
            if !v.dead && p.wreck.take().is_some() {
                changed = true;
            }
            // A hull burns where it died until its second blast deletes it.
            if p.wreck.is_none() && v.dead && v.linked {
                let at = v.pose.origin;
                let reach = crate::bots::WRECK_REACH;
                let nodes = g
                    .nodes_in_box(at.into(), reach, reach)
                    .into_iter()
                    .map(|n| {
                        let d = g.nodes[n as usize] - glam::Vec3::from(at);
                        (n, d.truncate().length())
                    })
                    .filter(|n| n.1 < reach)
                    .collect();
                p.wreck = Some(Wreck { at, nodes });
                changed = true;
            }
            let near = |a: [f32; 3], b: [f32; 3], d: f32| (0..3).all(|i| (a[i] - b[i]).abs() <= d);
            if !(near(p.pose.origin, v.pose.origin, PARK_SLACK)
                && near(p.pose.angles, v.pose.angles, PARK_SLACK))
            {
                (p.pose, p.still) = (v.pose, 0);
                if !p.nodes.is_empty() && !near(p.at, v.pose.origin, PARK_SHOVE) {
                    p.nodes.clear();
                    changed = true;
                }
                continue;
            }
            p.still = p.still.saturating_add(1);
            if p.still == PARK_TICKS {
                let nodes = g.blocked_near(collision, v.pose.origin.into(), PARK_REACH);
                changed |= nodes != p.nodes;
                (p.at, p.nodes) = (v.pose.origin, nodes);
            }
        }
        if changed {
            let mut all: Vec<u32> = (self.each.values())
                .flat_map(|p| p.nodes.iter().copied())
                .collect();
            all.sort_unstable();
            all.dedup();
            let mut round = all.clone();
            for w in self.each.values().filter_map(|p| p.wreck.as_ref()) {
                round.extend(w.nodes.iter().map(|n| n.0));
            }
            round.sort_unstable();
            round.dedup();
            self.blocked = all.into();
            self.round_wrecks = round.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use vcod_common::collision::{submodel_test_world, test_world};

    use super::*;
    use crate::nav::NavGraph;

    /// A tank's shell meets an enemy hull (here a world box in its place)
    /// along a level line; pitched 4 degrees up it flies over it into the
    /// wall behind, and a high wall between takes a level one.
    #[test]
    fn a_shell_over_the_hull_or_into_a_wall_is_not_on_it() {
        let spot = VehicleSpot {
            num: 7,
            origin: [800.0, 0.0, 0.0],
            yaw: 0.0,
            mins: [-100.0, -50.0, 0.0],
            maxs: [100.0, 50.0, 80.0],
            tank: true,
        };
        let hull = (Vec3::new(700.0, -50.0, 0.0), Vec3::new(900.0, 50.0, 80.0));
        let behind = (
            Vec3::new(1000.0, -512.0, 0.0),
            Vec3::new(1016.0, 512.0, 400.0),
        );
        let between = (
            Vec3::new(400.0, -512.0, 0.0),
            Vec3::new(416.0, 512.0, 300.0),
        );
        let gun = |pitch: f32| GunSight {
            muzzle: [0.0, 0.0, 60.0],
            dir: [pitch.to_radians().cos(), 0.0, pitch.to_radians().sin()],
            speed: 10000.0,
            eye: [-100.0, 0.0, 160.0],
        };
        let own = vcod_gsc::EntId(1, 0);
        let open = test_world(&[hull, behind]);
        assert!(shell_on_hull(&open, &[], own, gun(0.0), &spot));
        assert!(!shell_on_hull(&open, &[], own, gun(4.0), &spot));
        let walled = test_world(&[hull, behind, between]);
        assert!(!shell_on_hull(&walled, &[], own, gun(0.0), &spot));
    }

    /// Whether a shell along a gun 60 over the floor at the origin,
    /// `pitch` degrees up along +x, would hurt a standing man at `at` in a
    /// test world of `boxes`.
    fn shell_hurts(boxes: &[(Vec3, Vec3)], pitch: f32, at: Vec3) -> bool {
        let gun = GunSight {
            muzzle: [0.0, 0.0, 60.0],
            dir: [pitch.to_radians().cos(), 0.0, pitch.to_radians().sin()],
            speed: 10000.0,
            eye: [-100.0, 0.0, 160.0],
        };
        let own = vcod_gsc::EntId(1, 0);
        let world = test_world(boxes);
        let foe = ShellFoe {
            body: crate::game::combat::BlastVictim {
                slot: 3,
                origin: at,
                link_origin: at,
                mins: Vec3::new(-15.0, -15.0, 0.0),
                maxs: Vec3::new(15.0, 15.0, 72.0),
                eye: at + Vec3::Z * 60.0,
            },
            ride: None,
        };
        let chest = (at + Vec3::Z * 40.0).into();
        ShellPath::trace(Some(&world), &[], own, 200.0, gun, chest).hurts(Some(&world), &[], &foe)
    }

    /// A wall across the lane, `high`, its near face at `x`.
    fn lane_wall(x: f32, high: f32) -> (Vec3, Vec3) {
        (Vec3::new(x, -512.0, 0.0), Vec3::new(x + 16.0, 512.0, high))
    }

    /// A tank's shell at an enemy on foot goes when it bursts within its
    /// splash of him or strikes him on its way, and not when it meets a
    /// wall well short of him or flies past him.
    #[test]
    fn a_shell_hurts_an_enemy_on_foot_in_its_splash_or_its_way() {
        let foe = Vec3::new(1000.0, 0.0, 0.0);
        let behind = lane_wall(1100.0, 400.0);
        assert!(shell_hurts(&[behind], 0.0, foe), "the wall behind him");
        // The same burst with him 60 to its side: his box is out of the way.
        let aside = foe + Vec3::Y * 60.0;
        assert!(shell_hurts(&[behind], 0.0, aside), "in its splash");
        let beside_tank = lane_wall(180.0, 400.0);
        assert!(!shell_hurts(&[beside_tank], 0.0, foe), "by the tank");
        let short = lane_wall(700.0, 400.0);
        assert!(!shell_hurts(&[short], 0.0, foe), "300 short of him");
        // Nothing behind him: a shell through his box, one over his head
        // and one past his side.
        assert!(shell_hurts(&[], 0.0, foe), "straight at him");
        assert!(!shell_hurts(&[], 4.0, foe), "over him");
        assert!(!shell_hurts(&[], 0.0, aside), "past him");
    }

    /// A shell into the wall a man stands behind, his head over it, takes
    /// nothing off him however near it bursts; one into the ground as near
    /// to him in the open does.
    #[test]
    fn a_shell_into_a_mans_cover_does_not_hurt_him() {
        let foe = Vec3::new(1000.0, 0.0, 0.0);
        // The gun strikes the wall 40 up, 68 short of him.
        let cover = lane_wall(932.0, 50.0);
        assert!(!shell_hurts(&[cover], -1.0, foe), "his cover takes it");
        // The floor at 930, the same 70 short of him, no wall.
        let down = -(60.0f32 / 930.0).atan().to_degrees();
        assert!(shell_hurts(&[], down, foe), "in the open");
    }

    /// A `nx` by `ny` grid of nodes `pitch` apart from the origin, each
    /// joined both ways to its four neighbours.
    fn grid(nx: usize, ny: usize, pitch: f32) -> NavGraph {
        let id = |x: usize, y: usize| (y * nx + x) as u32;
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        for y in 0..ny {
            for x in 0..nx {
                nodes.push(Vec3::new(x as f32 * pitch, y as f32 * pitch, 0.0));
                let mut e = Vec::new();
                if x > 0 {
                    e.push(id(x - 1, y));
                }
                if x + 1 < nx {
                    e.push(id(x + 1, y));
                }
                if y > 0 {
                    e.push(id(x, y - 1));
                }
                if y + 1 < ny {
                    e.push(id(x, y + 1));
                }
                edges.push(e);
            }
        }
        NavGraph::from_parts(nodes, edges)
    }

    fn plan(
        g: &NavGraph,
        world: &vcod_common::collision::CollisionWorld,
        half: f32,
        from: u32,
        to: u32,
    ) -> Vec<u32> {
        plan_among(g, world, half, from, to, &[])
    }

    fn plan_among(
        g: &NavGraph,
        world: &vcod_common::collision::CollisionWorld,
        half: f32,
        from: u32,
        to: u32,
        others: &[(Vec3, f32)],
    ) -> Vec<u32> {
        let goal = g.nodes[to as usize].to_array();
        let at = g.nodes[from as usize];
        let hull = HullSize { half, long: half };
        let path = plan_route(
            g,
            world,
            &mut FitCache::default(),
            hull,
            at,
            0.0,
            Some(goal),
            others,
            &mut 1,
        );
        let path = path.expect("no route");
        // A chain of the graph's own edges from the start.
        assert_eq!(path[0], from);
        for w in path.windows(2) {
            assert!(g.linked(w[0], w[1]), "{w:?} is no edge");
        }
        path
    }

    /// A route, or the node a hull stands by when none was found, ends
    /// short of a goal more than `PASS` off it.
    #[test]
    fn a_hull_beside_its_route_steers_by_the_node_it_has_come_level_with() {
        // Seed 444's route along y -1292 to -1348, the hull driven east
        // 100 to 160 south of it, by the nodes the look-ahead would
        // otherwise turn it back to.
        let nodes: [[f32; 2]; 6] = [
            [960.0, -1292.0],
            [1008.0, -1292.0],
            [1056.0, -1344.0],
            [1103.0, -1348.0],
            [1199.0, -1392.0],
            [1343.0, -1393.0],
        ];
        let path: Vec<u32> = (0..nodes.len() as u32).collect();
        let at: [f32; 2] = [1127.0, -1445.0];
        let away = |n: u32| {
            let p = nodes[n as usize];
            (p[0] - at[0]).hypot(p[1] - at[1])
        };
        let step = |a: u32, b: u32| {
            let (p, q) = (nodes[a as usize], nodes[b as usize]);
            (p[0] - q[0]).hypot(p[1] - q[1])
        };
        assert_eq!(gone_past(&path, 0, away, step), 3);
        // Short of the route the next node is the nearest: nothing goes.
        let away = |n: u32| {
            let p = nodes[n as usize];
            (p[0] - 900.0_f32).hypot(p[1] + 1292.0)
        };
        assert_eq!(gone_past(&path, 0, away, step), 0);
        // Only a look-ahead's run along the route is read: a route that
        // comes back by the hull further on is not cut short.
        let away = |n: u32| if n == 5 { 0.0 } else { 300.0 };
        assert_eq!(gone_past(&path, 0, away, step), 0);
    }

    /// A hull in a lane its length does not turn in leaves ahead, round a
    /// ring, for a goal behind it; with room it turns back for it.
    #[test]
    fn a_hull_with_no_room_to_turn_sets_off_ahead() {
        // A ring of lanes one node wide round a block, the grid's rim.
        let g = grid(21, 7, 48.0);
        let wall =
            |x0: f32, y0: f32, x1: f32, y1: f32| (Vec3::new(x0, y0, 0.0), Vec3::new(x1, y1, 200.0));
        let ring = test_world(&[
            wall(24.0, 24.0, 936.0, 264.0),
            wall(-200.0, -200.0, 1160.0, -30.0),
            wall(-200.0, 318.0, 1160.0, 500.0),
            wall(-200.0, -30.0, -30.0, 318.0),
            wall(990.0, -30.0, 1160.0, 318.0),
        ]);
        let hull = HullSize {
            half: 20.0,
            long: 100.0,
        };
        let route = |world: &vcod_common::collision::CollisionWorld| {
            let path = plan_route(
                &g,
                world,
                &mut FitCache::default(),
                hull,
                Vec3::new(480.0, 0.0, 0.0),
                0.0,
                Some([240.0, 0.0, 0.0]),
                &[],
                &mut 1,
            )
            .expect("no route");
            assert_eq!(path.last().map(|&n| g.nodes[n as usize].x), Some(240.0));
            path.iter()
                .map(|&n| g.nodes[n as usize])
                .collect::<Vec<_>>()
        };
        assert!(route(&ring)[1].x > 480.0, "{:?}", route(&ring));
        assert!(route(&test_world(&[]))[1].x < 480.0);
    }

    #[test]
    fn a_roam_is_drawn_ahead_of_the_hull() {
        // A row 19200 long, the hull in its middle: every far node is
        // straight ahead or straight behind.
        let g = grid(401, 1, 48.0);
        let at = Vec3::new(9600.0, 0.0, 0.0);
        for seed in 1..100 {
            let mut rng = seed;
            let east = roam_node(&g, at, 0.0, &mut rng, |_| true).unwrap();
            assert!(g.nodes[east as usize].x > at.x, "seed {seed}");
            let west = roam_node(&g, at, 180.0, &mut rng, |_| true).unwrap();
            assert!(g.nodes[west as usize].x < at.x, "seed {seed}");
        }
        // With nothing ahead fitting, the later draws take one behind.
        let behind = (1..100)
            .filter_map(|seed| roam_node(&g, at, 0.0, &mut { seed }, |n| n < 150))
            .count();
        assert!(behind > 0);
    }

    /// A roam ends on a node with room to turn the hull round, the box of
    /// its half length: ended in a lane or a pocket, the next roam turned
    /// the hull round against its walls.
    #[test]
    fn a_roam_ends_where_the_hull_has_room_to_turn() {
        // A row 2832 long; past x 1500 a lane 120 wide, room for the hull's
        // width (40) but not its length (136).
        let g = grid(60, 1, 48.0);
        let walls = [
            (Vec3::new(1500.0, 60.0, 0.0), Vec3::new(3000.0, 96.0, 200.0)),
            (
                Vec3::new(1500.0, -96.0, 0.0),
                Vec3::new(3000.0, -60.0, 200.0),
            ),
        ];
        let world = test_world(&walls);
        let hull = HullSize {
            half: 40.0,
            long: 136.0,
        };
        let ends: Vec<f32> = (1..60)
            .filter_map(|seed| {
                let path = plan_route(
                    &g,
                    &world,
                    &mut FitCache::default(),
                    hull,
                    Vec3::ZERO,
                    0.0,
                    None,
                    &[],
                    &mut { seed },
                )?;
                Some(g.nodes[*path.last()? as usize].x)
            })
            .collect();
        assert!(!ends.is_empty());
        assert!(
            ends.iter().all(|&x| x > 1200.0 && x + 136.0 < 1500.0),
            "{ends:?}"
        );
    }

    #[test]
    fn a_failed_plan_far_from_its_goal_ends_short() {
        let g = grid(5, 1, 48.0);
        let at = Vec3::new(2.0, 0.0, 0.0);
        let far = [192.0, 0.0, 0.0];
        assert!(ends_short(&g, None, at, far), "no route, 192 off");
        assert!(
            !ends_short(&g, None, at, [48.0, 0.0, 0.0]),
            "no route, 48 off"
        );
        assert!(!ends_short(&g, Some(&[0, 1, 2]), at, far), "ends 96 off");
        assert!(ends_short(&g, Some(&[0, 1]), at, far), "ends 144 off");
    }

    /// A goal no route reaches is planned for again only when the plan's
    /// inputs move or the headway runs out; a roam that found none draws
    /// again the next tick.
    #[test]
    fn a_failed_plan_stands_while_its_inputs_do() {
        let failed = PlanInputs {
            from: 1,
            to: 9,
            key: 40,
            links: 0,
        };
        let plans = |want: Option<[f32; 3]>, moves_at: Option<i32>| {
            let mut drives = BotDrives::default();
            (0..=100)
                .filter(|tick| {
                    let now = tick * 50;
                    let inputs = PlanInputs {
                        from: if moves_at.is_some_and(|t| *tick >= t) {
                            2
                        } else {
                            1
                        },
                        ..failed
                    };
                    let stale = drives.stale(3, want, now)
                        || drives.routes[&3].failed.is_some_and(|f| f != inputs);
                    if stale {
                        drives.keep(3, None, want, false, want.and(Some(inputs)), now);
                    }
                    stale
                })
                .count()
        };
        let goal = Some([1000.0, 0.0, 0.0]);
        assert_eq!(plans(goal, None), 1);
        assert_eq!(plans(goal, Some(40)), 2);
        assert_eq!(plans(None, None), 101);
    }

    /// A pillar 40 wide on the middle of a 5 x 3 grid's first row, 48
    /// apart: a hull whose fit radius clears the gaps beside it drives
    /// past it, a wider one goes round by the next row, and a goal on the
    /// far side of a wall no hull fits round is driven to the node nearest
    /// it.
    #[test]
    fn a_route_keeps_to_the_nodes_its_hull_fits_on() {
        let g = grid(5, 3, 48.0);
        let pillar = (Vec3::new(76.0, -20.0, 0.0), Vec3::new(116.0, 20.0, 200.0));
        let world = test_world(&[pillar]);
        // Fit radius 0.75 x half: 7.5 stands beside the pillar on node 2's
        // neighbours; 30 meets it from nodes 1 and 3 too.
        let narrow = plan(&g, &world, 10.0, 0, 4);
        assert!(!narrow.contains(&2), "{narrow:?}");
        assert_eq!(narrow.len(), 7, "{narrow:?}");
        let wide = plan(&g, &world, 40.0, 0, 4);
        assert!(wide.iter().all(|&n| n >= 5 || n == 0 || n == 4), "{wide:?}");

        // A wall across x 96 on every row: the plan stops at the node of
        // the near side nearest the goal.
        let wall = (Vec3::new(86.0, -100.0, 0.0), Vec3::new(106.0, 200.0, 200.0));
        let world = test_world(&[wall]);
        let short = plan(&g, &world, 10.0, 0, 4);
        assert_eq!(short.last(), Some(&1), "{short:?}");
    }

    /// The plan takes plain edges within a step: a jump edge, a leap edge
    /// and one up to a node more than a step high are no road for a hull.
    #[test]
    fn a_route_takes_no_jump_leap_or_step_high_edge() {
        let world = test_world(&[]);
        let mut g = grid(4, 2, 64.0);
        // The direct row 0 -> 1 -> 2 -> 3 and its detour by row 1.
        assert_eq!(plan(&g, &world, 10.0, 0, 3), [0, 1, 2, 3]);
        g.edge_mut(1, 2).unwrap().jump = true;
        let p = plan(&g, &world, 10.0, 0, 3);
        assert!(!p.windows(2).any(|w| w == [1, 2]), "{p:?}");
        g.edges.iter_mut().flatten().for_each(|k| k.jump = false);
        g.edge_mut(1, 2).unwrap().leap = true;
        let p = plan(&g, &world, 10.0, 0, 3);
        assert!(!p.windows(2).any(|w| w == [1, 2]), "{p:?}");
        g.edges.iter_mut().flatten().for_each(|k| k.leap = false);
        g.nodes[2].z = vcod_common::pmove::STEPSIZE + 1.0;
        let p = plan(&g, &world, 10.0, 0, 3);
        assert!(!p.contains(&2), "{p:?}");
        g.nodes[2].z = vcod_common::pmove::STEPSIZE;
        assert_eq!(plan(&g, &world, 10.0, 0, 3), [0, 1, 2, 3]);
    }

    /// Round a pillar on a 5 x 3 grid's middle row, 64 apart, the two
    /// ways are as long; the one by a post too near for the hull's full
    /// width costs more, and the route takes the other.
    #[test]
    fn a_route_keeps_off_a_node_with_no_room_for_the_full_width() {
        let g = grid(5, 3, 64.0);
        let pillar = (Vec3::new(112.0, 56.0, 0.0), Vec3::new(144.0, 72.0, 200.0));
        // 34 from node 2 (128, 0) or node 12 (128, 128): room for the
        // fit's 30, none for the half width's 40.
        let post_by = |y: f32| {
            let lo = if y < 64.0 { y - 70.0 } else { y + 34.0 };
            (
                Vec3::new(112.0, lo, 0.0),
                Vec3::new(144.0, lo + 36.0, 200.0),
            )
        };
        let p = plan(&g, &test_world(&[pillar, post_by(0.0)]), 40.0, 5, 9);
        assert!(p.contains(&12) && !p.contains(&2), "{p:?}");
        let p = plan(&g, &test_world(&[pillar, post_by(128.0)]), 40.0, 5, 9);
        assert!(p.contains(&2) && !p.contains(&12), "{p:?}");
    }

    /// A goal the hull reaches neither way: the route stops where the room
    /// for its full width ends, not down the lane toward it.
    #[test]
    fn a_route_short_of_its_goal_stops_where_the_room_ends() {
        let g = grid(9, 5, 48.0);
        let wall =
            |x0: f32, y0: f32, x1: f32, y1: f32| (Vec3::new(x0, y0, 0.0), Vec3::new(x1, y1, 200.0));
        // A lane along y 96 from x 192, 34 to either wall: room for the
        // fit's 30, none for the half width's 40; its end node blocked.
        let lane = test_world(&[
            wall(200.0, -100.0, 500.0, 62.0),
            wall(200.0, 130.0, 500.0, 300.0),
            wall(370.0, 80.0, 400.0, 112.0),
        ]);
        let p = plan(&g, &lane, 40.0, 18, 26);
        let last = g.nodes[*p.last().unwrap() as usize];
        assert_eq!((last.x, last.y), (144.0, 96.0), "{p:?}");
    }

    /// A hull in a lane drives out of it and stops at the next one; one
    /// standing at a lane's mouth has nowhere to go.
    #[test]
    fn a_cut_route_leaves_the_lane_it_starts_in() {
        let path: Vec<u32> = (0..8).collect();
        let roomy = |n: u32| (2..=4).contains(&n);
        assert_eq!(keep_to_room(path.clone(), roomy), Some(vec![0, 1, 2, 3, 4]));
        assert_eq!(keep_to_room(path, |n| n == 0), None);
    }

    /// A roam keeps to the room for the full width, short of a lane that
    /// would take it through.
    #[test]
    fn a_roam_keeps_to_the_room_for_the_full_width() {
        let g = grid(30, 5, 48.0);
        let wall =
            |x0: f32, y0: f32, x1: f32, y1: f32| (Vec3::new(x0, y0, 0.0), Vec3::new(x1, y1, 200.0));
        // A lane along y 96 from x 192 to 1000, room for the fit only.
        let lane = test_world(&[
            wall(200.0, -100.0, 1000.0, 62.0),
            wall(200.0, 130.0, 1000.0, 300.0),
        ]);
        let hull = HullSize {
            half: 40.0,
            long: 40.0,
        };
        let mut rng = 1;
        let path = plan_route(
            &g,
            &lane,
            &mut FitCache::default(),
            hull,
            Vec3::new(0.0, 96.0, 0.0),
            0.0,
            None,
            &[],
            &mut rng,
        )
        .expect("no route");
        assert!(
            path.iter().all(|&n| g.nodes[n as usize].x < 192.0),
            "{path:?}"
        );
    }

    /// A route goes round the nodes another vehicle's box reaches, and
    /// through them when that is the only way.
    #[test]
    fn a_route_keeps_off_another_vehicle() {
        // A grid pitch apart, as the graph's spacing: the tank's reach
        // covers node 12 and its four neighbours.
        let g = grid(5, 5, 32.0);
        let world = test_world(&[]);
        let tank = [(Vec3::new(64.0, 64.0, 0.0), 40.0)];
        assert_eq!(plan(&g, &world, 10.0, 10, 14), [10, 11, 12, 13, 14]);
        let p = plan_among(&g, &world, 10.0, 10, 14, &tank);
        assert!(!p.contains(&12), "{p:?}");
        let g = grid(5, 1, 32.0);
        let tank = [(Vec3::new(64.0, 0.0, 0.0), 40.0)];
        assert_eq!(plan_among(&g, &world, 10.0, 0, 4, &tank), [0, 1, 2, 3, 4]);
    }

    /// A link change drops only the fits whose box (2 wider) meets where a
    /// toggled submodel clips; a different model count drops them all.
    #[test]
    fn a_relink_drops_the_fits_a_toggled_model_can_change() {
        let door = ([200.0, -8.0, 0.0], [216.0, 8.0, 96.0]);
        let world = submodel_test_world("", &[door]);
        let mut fits = HullFits::default();
        let key = |x: f32| ([x, 0.0, 0.0].map(f32::to_bits), 15u32);
        let fill = |fits: &mut HullFits| {
            for x in [0.0f32, 190.0, 230.0, 260.0] {
                fits.fit.insert(key(x), true);
            }
        };
        // The first call is a new map: nothing kept.
        fill(&mut fits);
        fits.relink(&world);
        assert!(fits.fit.is_empty());
        fill(&mut fits);
        fits.relink(&world);
        assert_eq!(fits.fit.len(), 4, "nothing toggled");

        // The door unlinked: a radius 15 box on x 190 or 230 reaches it.
        world.set_model_linked(1, false);
        fits.relink(&world);
        let mut left: Vec<f32> = fits.fit.keys().map(|k| f32::from_bits(k.0[0])).collect();
        left.sort_by(f32::total_cmp);
        assert_eq!(left, [0.0, 260.0]);
    }

    /// A submodel placed by an entity origin clips there, not where its
    /// lump-27 bounds sit about 0: its unlink drops the fits at the origin.
    /// A pose drops those where it clipped and where it clips now.
    #[test]
    fn an_unlinked_or_posed_model_drops_the_fits_at_its_world_place() {
        let world = submodel_test_world(
            "{\n\"classname\" \"script_brushmodel\"\n\"model\" \"*1\"\n\"origin\" \"400 0 0\"\n}\n",
            &[([-8.0, -8.0, 0.0], [8.0, 8.0, 96.0])],
        );
        let xs = [0.0f32, 400.0, 600.0];
        let key = |x: f32| ([x, 0.0, 0.0].map(f32::to_bits), 15u32);
        let fill = |fits: &mut HullFits| {
            for x in xs {
                let fit = test_fit(&world, Vec3::new(x, 0.0, 0.0), 15.0);
                fits.fit.insert(key(x), fit);
            }
        };
        let kept = |fits: &HullFits| -> Vec<f32> {
            xs.into_iter()
                .filter(|&x| fits.fit.contains_key(&key(x)))
                .collect()
        };
        let mut fits = HullFits::default();
        fits.relink(&world);
        fill(&mut fits);
        assert!(!fits.fit[&key(400.0)] && fits.fit[&key(0.0)]);

        world.set_model_linked(1, false);
        fits.relink(&world);
        assert_eq!(kept(&fits), [0.0, 600.0]);

        world.set_model_linked(1, true);
        fits.relink(&world);
        fill(&mut fits);
        world.set_model_pose(1, Vec3::new(600.0, 0.0, 0.0), Vec3::ZERO);
        fits.relink(&world);
        assert_eq!(kept(&fits), [0.0]);
    }

    /// The background pass files the answers a test gives for every node
    /// and key, over ticks, and a relink partway starts it over: the
    /// door's fits are the unlinked world's.
    #[test]
    fn the_background_pass_fills_every_fit_off_the_tick() {
        let door = ([88.0, -8.0, 0.0], [104.0, 8.0, 96.0]);
        let world = submodel_test_world("", &[door]);
        let g = std::sync::Arc::new(grid(128, 128, 32.0));
        let keys = vec![(15, 15.0), (30, 30.0)];
        let mut fits = HullFits::default();
        fits.relink(&world);
        let until_done = |fits: &mut HullFits| {
            let start = std::time::Instant::now();
            while !fits.warmed.contains(&15) {
                fits.relink(&world);
                let missing = if fits.warmed.is_empty() {
                    keys.clone()
                } else {
                    vec![]
                };
                fits.warm_off_tick(&g, &world, missing, 1);
                assert!(start.elapsed().as_secs() < 30, "the pass never ended");
            }
        };
        // Half the nodes looked up and sent with the door linked.
        fits.warm_off_tick(&g, &world, keys.clone(), 1);
        assert_eq!(fits.warm, g.nodes.len() / 2);
        world.set_model_linked(1, false);
        until_done(&mut fits);
        assert_eq!(fits.fit.len(), g.nodes.len() * keys.len());
        for (i, &p) in g.nodes.iter().enumerate() {
            for &(key, r) in &keys {
                let at = (p.to_array().map(f32::to_bits), key);
                assert_eq!(fits.fit[&at], test_fit(&world, p, r), "node {i} key {key}");
            }
        }
        assert!(fits.worker.is_none());
    }

    /// A worker that died ends the background pass for its graph: no new
    /// thread, no copy of the collision, until the graph changes.
    #[test]
    fn a_dead_fit_thread_ends_the_background_pass() {
        let world = submodel_test_world("", &[]);
        let g = std::sync::Arc::new(grid(4, 4, 32.0));
        let keys = vec![(15, 15.0)];
        let mut fits = HullFits::default();
        fits.relink(&world);
        let (jobs, _) = std::sync::mpsc::channel();
        let (_, done) = std::sync::mpsc::channel();
        fits.worker = Some(FitWorker {
            graph: 1,
            links: fits.links,
            jobs,
            done,
            out: 1,
        });
        for _ in 0..3 {
            fits.warm_off_tick(&g, &world, keys.clone(), 1);
            assert!(fits.worker.is_none() && fits.fit.is_empty());
        }
        assert!(fits.warmed.is_empty());
        // A new graph runs a pass again.
        fits.warm_off_tick(&g, &world, keys.clone(), 2);
        assert!(fits.worker.is_some());
    }

    /// A seat's gun is read along the world yaw it points at, however its
    /// hull is tilted. The turret's yaw is kept in the hull's own frame, and
    /// added to the hull's it read up to 5 degrees off on a slope: a tank's
    /// driver kept his trigger off an enemy his shell would have hit.
    #[test]
    fn a_seats_gun_reads_true_on_a_slope() {
        use crate::game::vehicle::{Vehicle, info, physics};
        let span = info::Spans {
            horiz_left: 180.0,
            horiz_right: 180.0,
            vert_up: 45.0,
            vert_down: 45.0,
            rot_rate: 360.0,
        };
        let tank = info::VehicleInfo {
            kind: info::KIND_TANK,
            has_gunner: true,
            turret: span,
            gunner: span,
            ..Default::default()
        };
        let model = physics::VehicleModel {
            has_barrel: true,
            has_secondary_gun: true,
            ..Default::default()
        };
        let id = vcod_gsc::EntId(100, 0);
        let mut host = crate::game::host::GameHost::new(
            &crate::game::profile::COD1_UO,
            vec![String::new(); 2048],
        );
        host.vehicles
            .infos
            .list
            .push(std::rc::Rc::new(tank.clone()));
        host.vehicles.slots[0] = Some(id);
        for (pitch, roll) in [(0.0, 0.0), (-13.0, -14.5), (19.0, 8.0), (-7.0, 22.0)] {
            for heading in [0.0, 100.0, -140.0] {
                for off in [0.0f32, 45.0, 90.0, 180.0, -60.0] {
                    let view = [8.0, heading + off, 0.0];
                    let hull = Vec3::new(pitch, heading, roll);
                    let mut v = Vehicle::for_test(0);
                    v.phys = physics::Physics::spawn(Vec3::ZERO, hull, model);
                    let drive = physics::DriveInput {
                        view,
                        ..Default::default()
                    };
                    let input = physics::StepInput {
                        driver: Some(drive),
                        gunner_view: Some(view),
                        ..Default::default()
                    };
                    for _ in 0..40 {
                        let mut out = physics::StepOutput::default();
                        v.phys.finish(&tank, &input, &mut out);
                    }
                    v.pose.angles = hull.into();
                    (v.seats[1], v.seats[2]) = (Some(3), Some(4));
                    host.vehicles.live.insert(id, v);
                    for slot in [3, 4] {
                        let gun = seat_view(&host, slot, &[]).unwrap().gun_yaw.unwrap();
                        let d = (gun - view[1] + 540.0).rem_euclid(360.0) - 180.0;
                        let at = format!("slot {slot}, hull {hull}, {off} off it");
                        assert!(d.abs() < 0.1, "{d:.1} degrees off: {at}");
                    }
                }
            }
        }
    }

    fn pose(x: f32, y: f32, yaw: f32) -> crate::game::vehicle::Pose {
        crate::game::vehicle::Pose {
            origin: [x, y, 0.0],
            angles: [0.0, yaw, 0.0],
        }
    }

    fn hull(id: u32, pose: crate::game::vehicle::Pose, dead: bool) -> LiveHull {
        LiveHull {
            id: vcod_gsc::EntId(id, 0),
            pose,
            dead,
            linked: true,
        }
    }

    /// A hull covers the nodes its collmap blocks once it has held its
    /// pose a second, keeps them through a shove of less than 48 and lets
    /// them go past it or when it leaves the level.
    #[test]
    fn a_parked_hull_blocks_its_nodes_until_it_moves_off() {
        let g = grid(9, 3, 32.0);
        // The collmap, as the world clips it, over nodes x 96..160 of row 0.
        let body = (Vec3::new(90.0, -10.0, 0.0), Vec3::new(166.0, 10.0, 60.0));
        let world = test_world(&[body]);
        let mut parked = ParkedVehicles::default();
        let tick = |p: &mut ParkedVehicles, live: &[LiveHull]| p.update(&g, 1, &world, live);
        let at = pose(128.0, 0.0, 0.0);
        for _ in 0..PARK_TICKS - 1 {
            tick(&mut parked, &[hull(5, at, false)]);
        }
        assert!(parked.blocked.is_empty(), "blocked before a second");
        tick(&mut parked, &[hull(5, at, false)]);
        let covered: Vec<u32> = (0..g.nodes.len() as u32)
            .filter(|&n| {
                let p = g.nodes[n as usize];
                p.y == 0.0 && (96.0..=160.0).contains(&p.x)
            })
            .collect();
        assert_eq!(*parked.blocked, covered[..]);

        // Shoved 30: still its nodes, even once it parks again there.
        let shoved = pose(158.0, 0.0, 0.0);
        tick(&mut parked, &[hull(5, shoved, false)]);
        assert_eq!(*parked.blocked, covered[..]);
        // Driven 100 off: let go.
        tick(&mut parked, &[hull(5, pose(228.0, 0.0, 0.0), false)]);
        assert!(parked.blocked.is_empty());
        // Parked again (the first tick back is the move), then gone from
        // the level.
        for _ in 0..=PARK_TICKS {
            tick(&mut parked, &[hull(5, at, false)]);
        }
        assert!(!parked.blocked.is_empty());
        tick(&mut parked, &[]);
        assert!(parked.blocked.is_empty() && parked.each.is_empty());
    }

    /// A burning hull's nodes: all of them for a bot outside its reach,
    /// for one inside only those [`WRECK_DEEPER`] nearer it than he is, and
    /// none once the hull lives again under its handle.
    #[test]
    fn a_wreck_is_planned_round_by_where_the_bot_stands() {
        let g = grid(30, 1, 32.0);
        let world = test_world(&[]);
        let mut parked = ParkedVehicles::default();
        let wreck = pose(0.0, 0.0, 0.0);
        parked.update(&g, 1, &world, &[hull(7, wreck, true)]);
        assert_eq!(parked.wrecks(), [[0.0, 0.0, 0.0]]);
        let reach = crate::bots::WRECK_REACH;
        let all: Vec<u32> = (0..g.nodes.len() as u32)
            .filter(|&n| g.nodes[n as usize].x < reach)
            .collect();
        assert!(parked.blocked_at(None).is_empty(), "no parked hull");
        assert_eq!(*parked.blocked_at(Some([reach + 10.0, 0.0, 0.0])), all[..]);
        // 200 off: the nodes nearer the hull than 152.
        let near: Vec<u32> = all
            .iter()
            .copied()
            .filter(|&n| g.nodes[n as usize].x < 200.0 - WRECK_DEEPER)
            .collect();
        assert_eq!(*parked.blocked_at(Some([200.0, 0.0, 0.0])), near[..]);
        // Under it in height reach and over it: out of reach above.
        assert_eq!(*parked.blocked_at(Some([200.0, 0.0, reach + 1.0])), all[..]);
        // The level restarted under the same handle: no wreck.
        parked.update(&g, 1, &world, &[hull(7, wreck, false)]);
        assert!(parked.wrecks().is_empty());
        assert!(parked.blocked_at(Some([200.0, 0.0, 0.0])).is_empty());
    }

    fn tank_at(origin: [f32; 3], yaw: f32) -> VehicleSpot {
        VehicleSpot {
            num: 1,
            origin,
            yaw,
            mins: [-130.0, -70.0, 0.0],
            maxs: [120.0, 70.0, 90.0],
            tank: true,
        }
    }

    /// The driver's crowd strips: a teammate ahead within the reach (more
    /// with speed), behind, within a corner's turn; never himself, an
    /// enemy, one far above, or anyone in a team-less game.
    #[test]
    fn the_crowd_reads_teammates_ahead_behind_and_beside() {
        let (axis, allies) = (script::TEAM_AXIS, script::TEAM_ALLIES);
        // Turned to face +y: ahead is +y.
        let t = tank_at([0.0, 0.0, 0.0], 90.0);
        let c =
            |p: [f32; 3], team: i32, speed: f32| crowd_round(&t, speed, 3, axis, &[(5, p, team)]);
        let ahead = c([0.0, 200.0, 0.0], axis, 0.0);
        assert!(ahead.ahead && !ahead.behind && !ahead.beside, "{ahead:?}");
        // Past 120 + 120 at rest, inside it at 300 units/s.
        assert!(!c([0.0, 280.0, 0.0], axis, 0.0).ahead);
        assert!(c([0.0, 280.0, 0.0], axis, 300.0).ahead);
        let behind = c([0.0, -200.0, 0.0], axis, 0.0);
        assert!(behind.behind && !behind.ahead, "{behind:?}");
        // Off to the side: past the strip's 40 margin, inside the corner's.
        let side = c([150.0, 0.0, 0.0], axis, 0.0);
        assert!(side.beside && !side.ahead && !side.behind, "{side:?}");
        assert_eq!(c([0.0, 200.0, 0.0], allies, 0.0), Crowd::default());
        assert_eq!(c([0.0, 200.0, 200.0], axis, 0.0), Crowd::default());
        let me = crowd_round(&t, 0.0, 3, axis, &[(3, [0.0, 200.0, 0.0], axis)]);
        assert_eq!(me, Crowd::default());
        let dm = crowd_round(&t, 0.0, 3, 0, &[(5, [0.0, 200.0, 0.0], 0)]);
        assert_eq!(dm, Crowd::default());
    }

    /// A shot line toward the hull's middle meets it clear through, or
    /// stopped within 24 of its box and its height; short of that it met
    /// the world.
    #[test]
    fn a_shot_line_meets_the_hull_at_its_box() {
        let t = tank_at([0.0, 0.0, 0.0], 0.0);
        assert!(hull_met(&t, 1.0, [0.0, 0.0, 45.0]));
        assert!(hull_met(&t, 0.5, [140.0, 0.0, 45.0]));
        assert!(!hull_met(&t, 0.5, [150.0, 0.0, 45.0]));
        assert!(hull_met(&t, 0.5, [0.0, 90.0, 45.0]));
        assert!(!hull_met(&t, 0.5, [0.0, 0.0, 120.0]));
        assert!(!hull_met(&t, 0.5, [0.0, 0.0, -30.0]));
    }
}
