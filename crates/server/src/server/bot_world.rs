//! CoD1's bots on the driver (`crate::bots::driver`): what the brains see
//! of a 1.1, 1.5 or UO level, read off the clients' sims, the weapon table,
//! the script's objectives and the world.

use super::*;

/// A gametype script's side name as a team, -1 for any other.
fn team(t: &str) -> i32 {
    match t {
        "axis" => script::TEAM_AXIS,
        "allies" => script::TEAM_ALLIES,
        _ => -1,
    }
}

/// `d` as the bots' view reads it. The rechamber is left out: a bolt
/// rifle's cycle reads as its `fireTime`, which the brain takes for a
/// semi-automatic's.
fn gun_facts(d: &vcod_common::weapon::WeaponDef) -> crate::bots::GunFacts {
    let ms = |s: f32| (s * 1000.0) as i32;
    crate::bots::GunFacts {
        fire_ms: ms(d.fire_time),
        rechamber_ms: 0,
        bolt: d.bolt_action,
        automatic: !d.semi_auto,
        has_ads: d.aim_down_sight,
        scope: d.ads_overlay_shader.is_some(),
        clip_size: d.clip_size.min(i16::MAX as u32) as i32,
        segmented_reload: d.segmented_reload,
        reload_start_ms: ms(d.reload_start_time),
        reload_ms: ms(d.reload_time),
        reload_empty_ms: ms(d.reload_empty_time),
        drop_ms: ms(d.drop_time),
        raise_ms: ms(d.raise_time),
    }
}

/// The middle of a box.
fn mid((lo, hi): script::Bounds) -> [f32; 3] {
    std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5)
}

/// Whether a retrieval pickup whose trigger's middle is `c` lies buried in
/// the world's solid (`ReObjView::buried`), and the sides from which a
/// standing eye sees the middle (`ReObjView::sides`): the side's point
/// reaches the middle at its height, a standing box fits on the floor
/// under it (but under the middle, which is tapped from anywhere near),
/// and the use pick's trace from the eye over that floor reaches the
/// middle too (`item::activate_ent`'s mask, items doc 2.1). A floor under a sheet of ground
/// (`nav::under_ground`) is none: a middle over one with no side left is
/// buried too.
fn pickup_reach(w: &vcod_common::collision::CollisionWorld, c: [f32; 3]) -> (bool, u16) {
    use vcod_common::collision::{CONTENTS_GLASS, CONTENTS_SOLID};
    use vcod_common::pmove::{HALF_WIDTH, HEIGHT_STAND, VIEW_STAND};
    let mask = CONTENTS_SOLID | CONTENTS_GLASS;
    if w.point_contents(c.into()) & mask != 0 {
        return (true, 0);
    }
    let clear = |a: glam::Vec3, b: glam::Vec3| {
        let tr = w.point_trace(a, b, mask, false);
        !tr.startsolid
            && (tr.fraction >= 1.0 || w.entity_num(&tr) != crate::game::entity::ENTITYNUM_WORLD)
    };
    let mid = glam::Vec3::from(c);
    let (lo, hi) = (
        glam::Vec3::new(-HALF_WIDTH, -HALF_WIDTH, 0.0),
        glam::Vec3::new(HALF_WIDTH, HALF_WIDTH, HEIGHT_STAND),
    );
    let stands = |f: glam::Vec3| !w.box_trace(f, f, lo, hi).startsolid;
    let floor = |p: glam::Vec3| w.point_trace(p, p - glam::Vec3::Z * 128.0, mask, false);
    let under = |f: &vcod_common::collision::Trace| {
        f.fraction < 1.0 && crate::nav::under_ground(w, f.endpos)
    };
    let sides = (0..crate::bots::PICKUP_SIDES)
        .filter(|&k| {
            let p = glam::Vec3::from(crate::bots::pickup_side(c, k));
            let floor = floor(p);
            let eye = floor.endpos + glam::Vec3::Z * VIEW_STAND;
            (k == 0 || clear(mid, p) && stands(floor.endpos))
                && !under(&floor)
                && clear(p, eye)
                && clear(eye, mid)
        })
        .fold(0, |m, k| m | 1 << k);
    (sides == 0 && under(&floor(mid)), sides)
}

/// `slot`'s team in a tick's team list, 0 past its end.
pub(super) fn team_of(teams: &[i32], slot: usize) -> i32 {
    teams.get(slot).copied().unwrap_or(0)
}

impl Server {
    /// The bots' pass of the tick ([`crate::bots::driver::step`]).
    pub(super) fn step_bots(&mut self) {
        crate::bots::driver::step(self);
    }

    /// The boxes of every playing client but `skip` that `keep` passes,
    /// each grown by `grow` a side, in slot order.
    fn live_boxes(
        &self,
        skip: usize,
        keep: impl Fn(usize, &crate::spectate::ClientSim) -> bool,
        grow: f32,
    ) -> Vec<(glam::Vec3, glam::Vec3)> {
        let grow = glam::Vec3::splat(grow);
        self.core
            .clients
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != skip)
            .filter_map(|(i, c)| Some((i, c.as_ref()?.sim.as_ref()?)))
            .filter(|(i, o)| o.playing() && keep(*i, o))
            .map(|(_, o)| {
                (
                    o.ps.origin + o.ps.mins() - grow,
                    o.ps.origin + o.ps.maxs() + grow,
                )
            })
            .collect()
    }

    /// Whether the graph stands over the brushes the script links now, with
    /// no rebuild asked for or under way: a room behind a gametype's walls
    /// reads as a pit only until the rebuild over their removal lands.
    pub(super) fn nav_settled(&self) -> bool {
        let links = self
            .game
            .module
            .script
            .as_ref()
            .map_or(0, |rt| rt.host.brush_links);
        self.game.module.nav_rebuild.is_none()
            && self.game.module.nav_relink.is_none()
            && links == self.game.module.nav_links
    }

    /// Rebuilds the navigation graph over the brushes the script has linked
    /// and unlinked since it was built, once they have held still for
    /// [`NAV_RELINK_MS`]: United Offensive's `bas.gsc` deletes a base's
    /// walls when its health runs out (`BaseAssault_base_think`, the
    /// `script_idnumber` brushes), which opens the way to the charge. The
    /// bots keep the old graph until the new one lands.
    pub(super) fn relink_nav(&mut self, links: u32) {
        let Some(w) = self
            .game
            .world
            .as_ref()
            .filter(|_| self.game.module.driver.nav.is_some())
        else {
            return;
        };
        if self.game.module.nav_rebuild.is_none() && links != self.game.module.nav_links {
            match self.game.module.nav_relink {
                Some((l, at)) if l == links => {
                    if self.core.sv_time_ms.wrapping_sub(at) >= NAV_RELINK_MS {
                        let rules = self.move_rules();
                        self.game.module.nav_rebuild =
                            Some(crate::nav::NavJob::start(&self.game.cfg.map, w, rules));
                        self.game.module.nav_links = links;
                        self.game.module.nav_relink = None;
                    }
                }
                _ => self.game.module.nav_relink = Some((links, self.core.sv_time_ms)),
            }
        }
        if let Some(job) = self.game.module.nav_rebuild.as_mut()
            && let Some(g) = job.poll(!self.game.module.driver.nav_background)
        {
            log::info!("bots: navigation graph rebuilt over the script's brushes");
            self.game.module.driver.swap_graph(g);
            self.game.module.nav_rebuild = None;
            self.game.module.bot_breach_stands.clear();
        }
    }

    /// [`crate::bots::BotView::lob`] for the body in `slot` throwing grenade
    /// `weapon` at `target`: of the throws from 10 degrees down to 85 up,
    /// every 5, the one whose frag, flown by the missile code to its burst
    /// (`Missiles::predict_flight`), goes off nearest `target`, within
    /// [`crate::bots::LOB_MISS`]. The aim as (pitch, yaw), wire degrees.
    /// A frag leaves at `projectileSpeed` whatever the pitch, so the pitch
    /// alone sets where it comes down: lobbed 5 to 40 degrees over the
    /// line, frags flew on to a median 1.8 times the range and went off a
    /// median 490 units from where they went. A throw
    /// whose early arc meets a body is not taken: a UO frag bounces off one
    /// at full speed. With friendly fire on, None while a live teammate,
    /// where he stands or where his pace takes him, is within the frag's
    /// `explosionRadius` of `target` or of where it may go off. The flight
    /// meets a `bas` base's models as the world (`bot_lob_models`).
    ///
    /// A held room's frag ([`crate::bots::Bot::room_frag`], `room`) goes in
    /// by its stair: it is also tried along the
    /// way the bot walks (`toward`), every throw is flown, bounces and all,
    /// it may go off anywhere in the room ([`crate::bots::ROOM_MISS`] off
    /// the charge, [`crate::bots::ROOM_DEPTH`] up or down), and a point of
    /// its flight inside the radius is clear when `CanDamage` finds no line
    /// from it to the thrower.
    ///
    /// Each bot's flights are kept while it and the world hold bit for bit
    /// ([`super::lob_memo`]): a fight asks again every tick.
    pub(super) fn lob_probe(
        &self,
        slot: usize,
        weapon: u8,
        target: [f32; 3],
        teams: &[i32],
        room: bool,
        toward: Option<[f32; 3]>,
    ) -> Option<[f32; 2]> {
        use crate::bots::{LOB_MISS, LOB_REACH_SLACK, LOB_SLACK};
        use vcod_common::net::trajectory::DEFAULT_GRAVITY;
        let sim = self.core.clients[slot].as_ref()?.sim.as_ref()?;
        let def = self.game.module.weapon_table.get(weapon as usize)?;
        let rt = self.game.module.script.as_ref()?;
        let my_team = team_of(teams, slot);
        let radius = def.explosion_radius;
        let target = glam::Vec3::from(target);
        // Teammates matter only with friendly fire on (1.1's `tdm` ships
        // with it off; 2 and 3 hurt the thrower or both).
        let teamplay = (my_team == script::TEAM_AXIS || my_team == script::TEAM_ALLIES)
            && crate::game::builtins::cvar::atoi(&self.live_cvar("scr_friendlyfire", "0")) != 0;
        let mates: Vec<(glam::Vec3, glam::Vec3)> = self
            .core
            .clients
            .iter()
            .enumerate()
            .filter(|(i, _)| teamplay && *i != slot && teams.get(*i).copied() == Some(my_team))
            .filter_map(|(_, c)| c.as_ref()?.sim.as_ref())
            .filter(|o| o.playing())
            .map(|o| (o.ps.origin, o.ps.velocity))
            .collect();
        // A teammate where he stands or where his pace takes him while the
        // frag flies: one running after the same enemy came into the blast.
        let mate_near = |at: glam::Vec3| {
            mates.iter().any(|(m, v)| {
                (0..=crate::bots::MATE_LEAD_S).any(|t| (*m + *v * t as f32).distance(at) < radius)
            })
        };
        if mate_near(target) {
            return None;
        }
        let world = &self.game.world.as_ref()?.collision;
        let models = &self.game.module.bot_lob_models;
        let eye = crate::game::combat::muzzle_point(&sim.ps);
        let to = target - eye;
        let range = to.truncate().length();
        let yaw = to.y.atan2(to.x).to_degrees();
        let bodies = self.live_boxes(slot, |_, _| true, crate::bots::LOB_BODY_GROW);
        // When it goes off: a 1.1 or 1.5 fuse runs in full from the
        // release; a UO cook burns `COOK_MEAN_MS` of it in the hand on the
        // mean and up to `COOK_MOST_MS`, so a burst near the thrower is
        // looked for from that much short of the full fuse on. On
        // mp_cassino a UO stick grenade lobbed at an enemy 550 off met a
        // wall, came back and went off 340 from the wounded thrower, whose
        // run from it fell short of the 350 radius (seed 19).
        let fuse = vcod_common::weapon::stored_ms(def.fuse_time);
        let (burst_ms, earliest) = if def.cook_off_hold {
            (
                fuse - crate::bots::COOK_MEAN_MS,
                fuse - crate::bots::COOK_MOST_MS,
            )
        } else {
            (fuse, fuse)
        };
        let (lo, hi) = (sim.ps.origin + sim.ps.mins(), sim.ps.origin + sim.ps.maxs());
        let me = crate::game::combat::BlastVictim {
            slot,
            origin: sim.ps.origin,
            link_origin: sim.ps.origin,
            mins: sim.ps.mins(),
            maxs: sim.ps.maxs(),
            eye,
        };
        let hidden = |p: glam::Vec3| {
            crate::game::combat::can_damage(p, &me, world, models, &[], None) == 0.0
        };
        let half_g = 0.5 * DEFAULT_GRAVITY;
        // The flights from where the thrower stands, kept across ticks
        // while he and the world hold (`lob_memo`).
        let mut memo = self.game.module.bot_lobs.borrow_mut();
        let key = super::lob_memo::ThrowerKey::new(
            eye,
            sim.ps.origin,
            (sim.ps.mins(), sim.ps.maxs()),
            sim.ps.velocity,
            weapon,
        );
        let mut kept = memo.throws(world, models, slot, key);
        let late = |(i, _): &(usize, &glam::Vec3)| (*i as i32 + 1) * FRAME_MS >= earliest;
        // Where a throw along `aim` goes off, and whether it stays clear of
        // the thrower and the teammates from `earliest` on, wherever a cook
        // that long or short leaves the burst; None when the flight is cut
        // short (out of the world, or onto the sky).
        let fly = |kept: &mut super::lob_memo::Kept, aim: [f32; 2]| {
            let t = kept.throw(aim);
            let flight = t.flight.get_or_insert_with(|| {
                let (origin, velocity) = crate::game::missile::throw_velocity(&sim.ps, aim, def);
                rt.missiles().predict_flight(
                    world,
                    models,
                    weapon,
                    origin,
                    velocity,
                    sim.ps.velocity,
                    fuse,
                )
            });
            let burst = *flight.get((burst_ms / FRAME_MS).max(1) as usize - 1)?;
            let mine = *t.clear[usize::from(room)].get_or_insert_with(|| {
                flight
                    .iter()
                    .enumerate()
                    .filter(late)
                    .all(|(_, p)| p.clamp(lo, hi).distance(*p) > radius || room && hidden(*p))
            });
            let clear = mine
                && flight
                    .iter()
                    .enumerate()
                    .filter(late)
                    .all(|(_, p)| !mate_near(*p));
            Some((burst, clear))
        };
        // How far off `target` a burst lands, None outside what it takes.
        let miss = |burst: glam::Vec3| {
            let m = burst.distance(target);
            if !room {
                return (m < LOB_MISS).then_some(m);
            }
            let flat = (burst - target).truncate().length();
            (flat < crate::bots::ROOM_MISS && (burst.z - target.z).abs() < crate::bots::ROOM_DEPTH)
                .then_some(m)
        };
        let way = toward
            .filter(|_| room)
            .map(|w| (glam::Vec3::from(w) - eye).truncate())
            .filter(|d| d.length() > 1.0)
            .map(|d| d.y.atan2(d.x).to_degrees());
        let mut best: Option<([f32; 2], f32)> = None;
        let throws = (-2..=17).flat_map(|i| {
            let up = i as f32 * 5.0;
            std::iter::once([-up, yaw]).chain(way.map(|w| [-up, w]))
        });
        for aim in throws {
            let (origin, velocity) = crate::game::missile::throw_velocity(&sim.ps, aim, def);
            // Where the arc comes down to the target's height with nothing
            // in its way: only a throw that lands near the range is flown,
            // but for a room's, which goes in off the walls.
            let disc = velocity.z * velocity.z - 4.0 * half_g * (target.z - origin.z);
            if !room && disc < 0.0 {
                continue;
            }
            let down = (velocity.z + disc.max(0.0).sqrt()) / (2.0 * half_g);
            if !room && (velocity.truncate().length() * down - range).abs() > LOB_REACH_SLACK {
                continue;
            }
            // The arc's first 1.5 s meets a body before the world.
            let arc = kept.throw(aim).arc.get_or_insert_with(|| {
                let at = |t: f32| origin + velocity * t - glam::Vec3::Z * (half_g * t * t);
                let mut legs = Vec::new();
                let mut from = origin;
                for i in 1..=30 {
                    let next = at(i as f32 * 0.05);
                    let tr = world.missile_trace(from, next);
                    legs.push((from, next, tr.fraction));
                    if tr.fraction < 1.0 {
                        break;
                    }
                    from = next;
                }
                legs
            });
            let body = arc.iter().any(|&(from, next, fraction)| {
                bodies
                    .iter()
                    .filter_map(|(lo, hi)| crate::game::combat::ray_box(from, next, *lo, *hi))
                    .any(|f| f < fraction)
            });
            if body {
                continue;
            }
            let Some((burst, true)) = fly(&mut kept, aim) else {
                continue;
            };
            let Some(miss) = miss(burst) else {
                continue;
            };
            // The release may be `LOB_SLACK` off the probed pitch: a frag
            // let go half a degree under a lob the probe flew clear struck
            // something 110 units out and went off 220 behind its thrower.
            let slack = [-LOB_SLACK, LOB_SLACK];
            if !slack
                .iter()
                .all(|d| fly(&mut kept, [aim[0] + d, aim[1]]).is_some_and(|(_, c)| c))
            {
                continue;
            }
            if best.is_none_or(|(_, m)| miss < m) {
                best = Some((aim, miss));
            }
        }
        best.map(|(aim, _)| aim)
    }

    /// The rocket launchers lying about, on a `bas` level only: what a bot
    /// breaches a base with; and the bullet
    /// weapons, what a bot with nothing left to fire takes up. Each with a
    /// round in its clip or its reserve.
    pub(super) fn bot_launchers(
        &mut self,
        uo: Option<&script::UoObjectives>,
    ) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
        if !matches!(uo, Some(script::UoObjectives::Bas(_))) {
            return (Vec::new(), Vec::new());
        }
        let weapons = self.game.module.weapon_table.clone();
        let Some(rt) = self.game.module.script.as_mut() else {
            return (Vec::new(), Vec::new());
        };
        let (mut launchers, mut guns) = (Vec::new(), Vec::new());
        for (w, at, empty) in rt.weapon_items() {
            match weapons.get(w as usize) {
                _ if empty => {}
                Some(d) if d.weapon_class == "rocketlauncher" => launchers.push(at),
                Some(d) if d.weapon_type == "bullet" => guns.push(at),
                _ => {}
            }
        }
        (launchers, guns)
    }

    /// Where a rocket from `slot`'s muzzle is aimed to burst within
    /// [`crate::bots::BREACH_NEAR`] of a base at `at`, between
    /// [`crate::bots::BREACH_MIN`] and [`crate::bots::BREACH_RANGE`] off:
    /// the base's origin, or a point under it on the floor it sits on. A
    /// script model links as a point, so a rocket aimed at the origin flies
    /// through it and bursts on what lies behind.
    pub(super) fn breach_shot(
        &self,
        slot: usize,
        at: [f32; 3],
        models: &[crate::game::combat::PlacedModel],
    ) -> Option<[f32; 3]> {
        let sim = self.core.clients[slot].as_ref()?.sim.as_ref()?;
        let world = &self.game.world.as_ref()?.collision;
        let muzzle = crate::game::combat::muzzle_point(&sim.ps);
        let spot = breach_aim(world, models, muzzle, at.into())?;
        // A body on the way bursts the rocket there, on the shooter as
        // often as not: no shot while any other player's box crosses the
        // line.
        let bodies = self.live_boxes(slot, |_, _| true, 0.0);
        (!crate::bots::friend_in_line(muzzle, spot.into(), &bodies)).then_some(spot)
    }

    /// A tank driver's view of a `bas` base at `at`: where its shell is
    /// aimed to burst on the base from the muzzle as it stands
    /// ([`shell_aim`]), and whether a shell fired now along the gun's line
    /// does, with no other body on foot across that line.
    pub(super) fn shell_view(
        &self,
        slot: usize,
        (gun, hull): (crate::bots::GunSight, vcod_gsc::EntId),
        at: [f32; 3],
        models: &[crate::game::combat::PlacedModel],
    ) -> (Option<[f32; 3]>, bool) {
        let Some(world) = self.game.world.as_ref().map(|w| &w.collision) else {
            return (None, false);
        };
        let muzzle = glam::Vec3::from(gun.muzzle);
        let shot = shell_aim(world, models, hull, muzzle, gun.speed, at.into());
        let dir = glam::Vec3::from(gun.dir);
        if !shell_lands(world, models, hull, muzzle, dir, gun.speed, at.into()) {
            return (shot, false);
        }
        let bodies = self.live_boxes(slot, |_, o| o.seat.is_none(), 0.0);
        let near = muzzle.distance(at.into()) + crate::bots::BREACH_NEAR;
        let laid = !crate::bots::friend_in_line(muzzle, muzzle + dir * near, &bodies);
        (shot, laid)
    }

    /// The script models and vehicles within [`BREACH_MODEL_NEAR`] of a
    /// `bas` base, on such a level only: what a rocket fired at one meets
    /// besides the world, the base's own model among them.
    pub(super) fn bot_breach_models(
        &mut self,
        uo: Option<&script::UoObjectives>,
    ) -> Vec<crate::game::combat::PlacedModel> {
        let Some(script::UoObjectives::Bas(bases)) = uo else {
            return Vec::new();
        };
        let Some(rt) = self.game.module.script.as_mut() else {
            return Vec::new();
        };
        rt.shot_models()
            .into_iter()
            .filter(|m| {
                bases
                    .iter()
                    .any(|b| m.origin.distance(glam::Vec3::from(b.at)) < BREACH_MODEL_NEAR)
            })
            .collect()
    }

    /// Up to one graph node in each of [`BREACH_SECTORS`] sectors round a
    /// base, [`crate::bots::BREACH_MIN`] to [`BREACH_STAND_FAR`] off, from
    /// whose standing eye [`breach_aim`] finds a shot: where a bot with a
    /// rocket walks to. Empty until the graph is up.
    pub(super) fn breach_stands(
        &mut self,
        at: [f32; 3],
        models: &[crate::game::combat::PlacedModel],
    ) -> Vec<[f32; 3]> {
        use crate::bots::BREACH_MIN;
        if let Some((_, s)) = self
            .game
            .module
            .bot_breach_stands
            .iter()
            .find(|(b, _)| *b == at)
        {
            return s.clone();
        }
        let (Some(g), Some(w)) = (
            self.game.module.driver.nav.clone(),
            self.game.world.as_ref(),
        ) else {
            return Vec::new();
        };
        let base = glam::Vec3::from(at);
        // On the graph's main component, as `site_stand`'s.
        let comp = g.component_ids();
        let mut sizes: BTreeMap<u32, usize> = BTreeMap::new();
        for c in comp {
            *sizes.entry(*c).or_default() += 1;
        }
        let main = sizes
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
            .map(|(c, _)| *c);
        // Each sector's node of least score, the first in graph order on a
        // tie, among those with a shot: the candidates go by sector, score
        // and order, and each sector takes the first whose `breach_aim`
        // finds one, so the traces stop there. Tracing every node in range
        // held a `bas` tick 240-290 ms after each rebuild; the sectors now
        // search on threads of their own (`first_passes`, map-cycle doc
        // 4.9).
        let mut candidates: Vec<(usize, f32, usize)> = Vec::new();
        for (i, n) in g.nodes.iter().enumerate() {
            let d = n.truncate().distance(base.truncate());
            if !(BREACH_MIN..=BREACH_STAND_FAR).contains(&d) || Some(comp[i]) != main {
                continue;
            }
            let a = (n.y - base.y)
                .atan2(n.x - base.x)
                .rem_euclid(std::f32::consts::TAU);
            let k = ((a / std::f32::consts::TAU * BREACH_SECTORS as f32) as usize)
                .min(BREACH_SECTORS - 1);
            candidates.push((k, (d - BREACH_STAND_IDEAL).abs(), i));
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let sectors: Vec<&[(usize, f32, usize)]> = candidates.chunk_by(|a, b| a.0 == b.0).collect();
        let collision = &w.collision;
        let eye = |i: usize| g.nodes[i] + glam::Vec3::Z * vcod_common::pmove::VIEW_STAND;
        let found = first_passes(&sectors, |&(_, _, i)| {
            breach_aim(collision, models, eye(i), base).is_some()
        });
        let mut best: [Option<glam::Vec3>; BREACH_SECTORS] = [None; BREACH_SECTORS];
        for (run, f) in sectors.iter().zip(found) {
            best[run[0].0] = f.map(|f| g.nodes[run[f].2]);
        }
        let stands: Vec<[f32; 3]> = best.iter().flatten().map(|n| (*n).into()).collect();
        self.game
            .module
            .bot_breach_stands
            .push((at, stands.clone()));
        stands
    }

    /// What one bot's body sees this tick, from its sim and the weapon
    /// table. `None` between levels, where the null cmd is all a bot can
    /// send.
    pub(super) fn bot_view(
        &self,
        slot: usize,
        enemy: Option<crate::bots::EnemyView>,
    ) -> Option<crate::bots::BotView> {
        let sim = self.core.clients[slot].as_ref()?.sim.as_ref()?;
        let weapons = self.game.module.weapon_table.clone();
        let def = weapons.get(sim.ps.weapon as usize);
        let held = |pick: &dyn Fn(&vcod_common::weapon::WeaponDef) -> bool| {
            (1u8..64).find(|i| {
                sim.ps.weapons_held >> i & 1 == 1 && weapons.get(*i as usize).is_some_and(pick)
            })
        };
        // A frag: UO's smoke grenades and satchel charge are grenades too,
        // in slots of their own.
        let grenade = held(&|d| d.weapon_type == "grenade" && d.weapon_slot == "grenade");
        let pistol = held(&|d| d.weapon_slot == "pistol");
        let loaded = (1u8..64)
            .filter(|&i| sim.ps.weapons_held >> i & 1 == 1)
            .filter(|&i| {
                weapons.get(i as usize).is_some_and(|d| {
                    let reserve = if d.clip_only {
                        0
                    } else {
                        sim.ps.ammo[d.ammo_index]
                    };
                    sim.ps.ammoclip[d.clip_index] as i32 + reserve as i32 > 0
                })
            })
            .fold(0u64, |m, i| m | 1 << i);
        // The one in hand first: with two launchers carried, the other
        // read as the rocket and the one in hand fired at players. Else
        // any loaded one: an empty bazooka carried beside a loaded
        // panzerschreck read as no rocket, and the bot traded launcher
        // after launcher away fetching more (mp_foy, seed 15).
        let is_launcher = |w: u8| {
            weapons
                .get(w as usize)
                .is_some_and(|d| d.weapon_class == "rocketlauncher")
        };
        let rocket = held_rocket(sim.ps.weapon, sim.ps.weapons_held & loaded, is_launcher);
        let launchers = (1u8..64)
            .filter(|&w| sim.ps.weapons_held >> w & 1 == 1 && is_launcher(w))
            .fold(0u64, |m, w| m | 1 << w);
        let gun = (1u8..64).find(|&i| {
            loaded >> i & 1 == 1
                && weapons
                    .get(i as usize)
                    .is_some_and(|d| d.weapon_type == "bullet" && d.weapon_slot != "pistol")
        });
        let frags = self.game.module.script.as_ref().map_or(Vec::new(), |rt| {
            let eye = glam::Vec3::from(sim.eye_origin());
            let frags = (rt.missiles().armed()).filter_map(|(id, at, w, owner)| {
                let d = weapons.get(w as usize)?;
                let blast = d.explosion_radius;
                (blast > 0.0 && d.explosion_inner_damage > 0).then_some(crate::bots::LiveFrag {
                    id,
                    at,
                    blast,
                    known: owner == Some(slot),
                })
            });
            let bot = self.game.module.driver.bots.get(&slot);
            let kept = bot.map_or(&[][..], |b| b.frags());
            crate::bots::live_frags(frags, kept, |o| {
                self.game.world.as_ref().is_none_or(|w| {
                    crate::bots::notices_frag(eye, sim.view_angles()[1], o, |a, b| {
                        w.collision.shot_trace(a, b).fraction >= 1.0
                    })
                })
            })
        });
        let mut view = crate::bots::BotView {
            origin: sim.ps.origin.into(),
            eye_height: sim.ps.view_height(),
            eye_settled: sim.ps.view_height_settled(),
            lean_offset: vcod_common::pmove::aim::lean_offset(sim.ps.yaw, sim.ps.lean).into(),
            delta_angles: sim.delta_angles(),
            view: sim.view_angles(),
            gun_offset: sim.gun_offset(),
            weapon: sim.ps.weapon,
            weapons_held: sim.ps.weapons_held,
            busy_ms: sim.ps.weapon_time_ms,
            lmg: sim.ps.rules == vcod_common::pmove::MoveRules::Uo
                && def.is_some_and(|d| d.is_lmg()),
            deployed: sim.ps.deployed(),
            deploy_yaw: sim.ps.prone_direction,
            lmg_pitch_from: if sim.ps.deployed()
                || sim.ps.stance == vcod_common::pmove::Stance::Prone
            {
                sim.ps.prone_torso_pitch
            } else {
                0.0
            },
            ads_frac: sim.ps.weapon_pos_frac,
            spread_scale: sim.ps.aim_spread_scale,
            speed: sim.ps.velocity.truncate().length(),
            velocity: sim.ps.velocity.into(),
            dead: sim.dead,
            playing: sim.playing(),
            enemy,
            hurt: self.bot_hurt(sim),
            use_takes_weapon: sim.cursor_hint >= self.game.proto.cursor_hints.weapon,
            grenade,
            grenade_cooks: grenade
                .and_then(|g| weapons.get(g as usize))
                .is_some_and(|d| d.cook_off_hold),
            grenade_ready: sim.ps.grenade_time_left_ms > 0 && sim.ps.weapon_delay_ms <= 1,
            frag_put_back: true,
            frag_near: crate::bots::frag_near(sim.ps.origin, &frags, crate::bots::FLEE_REACH),
            frag_wait: crate::bots::frag_near(sim.ps.origin, &frags, crate::bots::FLEE_WAIT),
            frags,
            wrecks: if sim.seat.is_none() {
                self.game.module.bot_parked.wrecks()
            } else {
                Vec::new()
            },
            stand_room: true,
            hazard_ahead: std::array::from_fn(|i| {
                self.game.world.as_ref().is_some_and(|w| {
                    let (s, c) = (i as f32 * 45.0).to_radians().sin_cos();
                    let ahead = glam::Vec3::new(c, s, 0.0) * crate::bots::HAZARD_LOOK;
                    crate::nav::hazard(&w.hazards, sim.ps.origin + ahead)
                })
            }),
            linked: sim.link_to.is_some(),
            stranded: self.game.module.driver.nav.as_ref().is_some_and(|g| {
                let at = sim.ps.origin.into();
                let spawns = self
                    .game
                    .world
                    .as_ref()
                    .map_or(&[][..], |w| &w.spawn_points);
                g.dead_end(at) || (self.nav_settled() && g.pit(at, spawns))
            }) || self
                .game
                .module
                .driver
                .paths
                .get(&slot)
                .is_some_and(|f| f.penned() || f.boxed_in(sim.ps.origin.into())),
            on_ladder: sim.ps.on_ladder,
            ladder_normal: sim.ps.ladder_normal.into(),
            tops_out: false,
            ladder_middle: self
                .game
                .module
                .driver
                .nav
                .as_ref()
                .filter(|_| sim.ps.on_ladder)
                .and_then(|g| g.ladder_middle(sim.ps.origin))
                .map(Into::into),
            on_ground: sim.ps.on_ground,
            sliding: sim.ps.sliding(),
            move_scale: def
                .map(|d| d.move_speed_scale)
                .filter(|&m| m > 0.0)
                .unwrap_or(1.0),
            breath: (sim.ps.rules == vcod_common::pmove::MoveRules::Uo)
                .then_some(crate::bots::Breath::Fatigue(sim.ps.fatigue)),
            sprinting: sim.ps.sprinting,
            pistol,
            rocket,
            primaries: [sim.ps.weapon_slots[1], sim.ps.weapon_slots[2]],
            launchers,
            gun,
            loaded,
            // Stock `sd.gsc` and `re.gsc` spawn the dead as spectators.
            one_life: self
                .game
                .level_cvars
                .as_ref()
                .is_some_and(|(g, _)| g == "sd" || g == "re"),
            survive: crate::bots::retreat::Vitals {
                health: sim.health,
                max_health: sim.max_health,
                enemy_eye: enemy.and_then(|e| {
                    let s = self.core.clients.get(e.slot)?.as_ref()?.sim.as_ref()?;
                    Some(s.ps.view().eye.into())
                }),
                ..Default::default()
            },
            // The rest starts empty; the driver's later passes fill what
            // the tick needs.
            ..Default::default()
        };
        view.read_gun(
            def.map(|d| (gun_facts(d), sim.ps.ammoclip[d.clip_index])),
            pistol.and_then(|p| weapons.get(p.into())).map(gun_facts),
        );
        Some(view)
    }

    /// The level running is `sd`.
    fn level_is_sd(&self) -> bool {
        (self.game.level_cvars.as_ref()).is_some_and(|(g, _)| g == "sd")
    }

    /// The S&D objectives for this frame's bot views, on an `sd` level only:
    /// the attacking and defending team values and the view with a
    /// placeholder role. Read fresh every frame, since a `map_restart`
    /// respawns the zones under new handles.
    pub(super) fn bot_sd(&mut self) -> Option<(i32, i32, crate::bots::SdView)> {
        if self
            .game
            .level_cvars
            .as_ref()
            .is_none_or(|(g, _)| g != "sd")
        {
            return None;
        }
        let o = self.game.module.script.as_mut()?.sd_objectives();
        let sites = o
            .sites
            .iter()
            .map(|&(mins, maxs)| crate::bots::SiteView {
                mins,
                maxs,
                stand: self.site_stand(mins, maxs),
            })
            .collect();
        let bomb = o.bomb.map(|(origin, (lo, hi))| crate::bots::BombView {
            origin,
            aim: std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5),
        });
        Some((
            team(&o.attackers),
            team(&o.defenders),
            crate::bots::SdView {
                role: crate::bots::ObjRole::Attack,
                sites,
                bomb,
                bomb_left_ms: None,
                rank: 0,
                lead: false,
                cover: None,
                key: None,
                hot: None,
                retake: None,
            },
        ))
    }

    /// Notes the frame each `bas` base's health fell, for
    /// [`crate::bots::BasBaseView::hit`]. A base's health only falls in a
    /// round; `map_restart` refills it.
    fn track_bas_hits(&mut self, bases: &[script::BasBase]) {
        let now = self.core.sv_time_ms;
        let hits = &mut self.game.module.bot_bas_hits;
        hits.retain(|h| bases.iter().any(|b| b.at == h.0));
        for b in bases {
            match hits.iter_mut().find(|h| h.0 == b.at) {
                Some(h) => {
                    if b.health < h.1 {
                        h.2 = now;
                    }
                    h.1 = b.health;
                }
                None => hits.push((b.at, b.health, now.wrapping_sub(crate::bots::BAS_HIT_MS))),
            }
        }
    }

    /// United Offensive's `ctf`, `dom`, `hq` and `bas` state for this
    /// frame's bot views, on such a level only. Test-facing too.
    pub fn bot_uo(&mut self) -> Option<script::UoObjectives> {
        let gametype = self.game.level_cvars.as_ref()?.0.clone();
        let clients = self.core.clients.len();
        self.game
            .module
            .script
            .as_mut()?
            .uo_objectives(&gametype, clients)
    }

    /// One bot's [`crate::bots::UoView`] off [`Self::bot_uo`]'s state: its
    /// team's objectives against the other's, each zone with the point the
    /// graph reaches in it.
    pub(super) fn bot_uo_view(
        &mut self,
        uo: &script::UoObjectives,
        slot: usize,
        team: i32,
        rank: usize,
        breach: &crate::bots::Breach,
    ) -> crate::bots::UoView {
        let rocket = breach.rocket;
        use crate::bots::*;
        let origin_of = |c: usize| -> Option<[f32; 3]> {
            Some(
                self.core
                    .clients
                    .get(c)?
                    .as_ref()?
                    .sim
                    .as_ref()?
                    .ps
                    .origin
                    .into(),
            )
        };
        let escort = match uo {
            script::UoObjectives::Ctf(flags) => flags
                .iter()
                .find(|f| f.team != team)
                .and_then(|f| f.carrier)
                .filter(|c| *c != slot)
                .and_then(origin_of),
            _ => None,
        };
        let mut site = |(mins, maxs): script::Bounds| SiteView {
            mins,
            maxs,
            stand: self.site_stand(mins, maxs),
        };
        match uo {
            script::UoObjectives::Ctf(flags) => {
                let mut flag = |f: &script::CtfFlag| CtfFlagView {
                    home: f.home.map(&mut site),
                    dropped: f.dropped.map(&mut site),
                    goal: site(f.goal),
                    carried: f.carrier.is_some(),
                    carrier: f.carrier,
                };
                let ours = flags.iter().find(|f| f.team == team);
                let theirs = flags.iter().find(|f| f.team != team);
                let (Some(ours), Some(theirs)) = (ours, theirs) else {
                    return UoView::Dom(DomView {
                        flags: Vec::new(),
                        rank,
                        koth: false,
                    });
                };
                UoView::Ctf(Box::new(CtfView {
                    ours: flag(ours),
                    theirs: flag(theirs),
                    carrying: theirs.carrier == Some(slot),
                    escort,
                    rank,
                    hunt: None,
                    lead: None,
                    watch: None,
                    alone: false,
                }))
            }
            script::UoObjectives::Dom(flags) => UoView::Dom(DomView {
                flags: flags
                    .iter()
                    .map(|f| DomFlagView {
                        site: site(f.bounds),
                        ours: f.team == team,
                        contested: false,
                        losing: f.team == team && f.taken,
                    })
                    .collect(),
                rank,
                koth: false,
            }),
            script::UoObjectives::Hq { radios, next } => UoView::Hq(HqView {
                radio: radios.first().map(|r| HqRadioView {
                    at: r.at,
                    radius: r.radius,
                    height: crate::bots::RADIO_HEIGHT,
                    stand: r.at,
                    ours: r.team == team,
                    losing: r.team == team && r.entered,
                }),
                next: *next,
                rank,
            }),
            script::UoObjectives::Bas(bases) => {
                let shell: Vec<(Option<[f32; 3]>, bool)> = bases
                    .iter()
                    .map(|b| match breach.tank {
                        Some(t) if b.team != team && !b.breached => {
                            self.shell_view(slot, t, b.at, breach.models)
                        }
                        _ => (None, false),
                    })
                    .collect();
                UoView::Bas(BasView {
                    bases: bases
                        .iter()
                        .enumerate()
                        .map(|(i, b)| BasBaseView {
                            at: b.at,
                            ours: b.team == team,
                            breached: b.breached,
                            hit: self.game.module.bot_bas_hits.iter().any(|h| {
                                h.0 == b.at
                                    && self.core.sv_time_ms.wrapping_sub(h.2)
                                        < crate::bots::BAS_HIT_MS
                            }),
                            planted: b.planted,
                            blows_in: b.blows_in,
                            charge: b.charge.map(|(bounds, model)| BombView {
                                origin: model,
                                aim: mid(bounds),
                            }),
                            shot: match breach.tank {
                                _ if b.team == team || b.breached => None,
                                Some(_) => shell[i].0,
                                None if rocket => self.breach_shot(slot, b.at, breach.models),
                                None => None,
                            },
                            stands: if rocket
                                && breach.tank.is_none()
                                && b.team != team
                                && !b.breached
                            {
                                let _p = crate::tick_profile::phase("uo/breach stands");
                                self.breach_stands(b.at, breach.models)
                            } else {
                                Vec::new()
                            },
                            laid: shell[i].1,
                        })
                        .collect(),
                    launchers: breach.launchers.to_vec(),
                    guns: breach.guns.to_vec(),
                    rank,
                })
            }
        }
    }

    /// The live objective records as `(index, teamNum, origin)`, on a `bel`
    /// level only: the allied players' compass markers.
    pub(super) fn bot_bel(&self) -> Option<Vec<(usize, i32, [f32; 3])>> {
        if self
            .game
            .level_cvars
            .as_ref()
            .is_none_or(|(g, _)| g != "bel")
        {
            return None;
        }
        let rt = self.game.module.script.as_ref()?;
        Some(
            rt.host
                .objectives
                .iter()
                .enumerate()
                .filter(|(_, o)| o.state != 0)
                .map(|(i, o)| (i, o.team_num, o.origin_f32()))
                .collect(),
        )
    }

    /// The retrieval objectives for this frame's bot views, on an `re` level
    /// only: the attacking and defending team values and each objective,
    /// with `mine` and the compass filter left for the caller.
    pub(super) fn bot_re(&mut self) -> Option<(i32, i32, Vec<ReObjCarried>)> {
        if self
            .game
            .level_cvars
            .as_ref()
            .is_none_or(|(g, _)| g != "re")
        {
            return None;
        }
        let clients = self.core.clients.len();
        let o = self.game.module.script.as_mut()?.re_objectives(clients);
        // `objective_timeout`'s wait (`re.gsc` 2425), from the first frame
        // an objective lies away from its start.
        const RE_TIMEOUT_S: f32 = 60.0;
        let now = self.core.sv_time_ms;
        let mut drops = std::mem::take(&mut self.game.module.bot_re_drops);
        drops.retain(|(start, _)| {
            o.objectives
                .iter()
                .any(|r| r.dropped.is_some_and(|d| d.0 == *start))
        });
        for r in &o.objectives {
            if let Some((start, _)) = r.dropped
                && !drops.iter().any(|d| d.0 == start)
            {
                drops.push((start, now));
            }
        }
        let objectives = o
            .objectives
            .iter()
            .map(|r| {
                // The trigger's middle back at its start.
                let returns = r.pickup.zip(r.dropped).and_then(|(b, (start, at))| {
                    let since = drops.iter().find(|d| d.0 == start)?.1;
                    let m = mid(b);
                    let left = RE_TIMEOUT_S - now.wrapping_sub(since) as f32 / 1000.0;
                    Some((
                        std::array::from_fn(|i| start[i] + m[i] - at[i]),
                        left.max(0.0),
                    ))
                });
                let (lo, hi) = r.goal;
                let goal = self.site_stand(lo, hi);
                // The farthest corner, flat, and a body's half width past it.
                let goal_clear = [lo[0], hi[0]]
                    .iter()
                    .flat_map(|&x| [lo[1], hi[1]].map(|y| (x - goal[0]).hypot(y - goal[1])))
                    .fold(0.0, f32::max)
                    + 16.0;
                let carrier_at = r.carrier.and_then(|slot| {
                    let sim = self.core.clients.get(slot)?.as_ref()?.sim.as_ref()?;
                    Some(sim.ps.origin.into())
                });
                let (buried, sides) = match (r.pickup.map(mid), self.game.world.as_ref()) {
                    (Some(c), Some(w)) => pickup_reach(&w.collision, c),
                    _ => (false, 0),
                };
                let view = crate::bots::ReObjView {
                    pickup: r.pickup.map(mid),
                    goal,
                    goal_clear,
                    carried: r.carrier.is_some(),
                    mine: false,
                    carrier_at,
                    laid: r.laid,
                    returns,
                    buried,
                    sides,
                };
                (view, r.carrier, r.shown_to)
            })
            .collect();
        self.game.module.bot_re_drops = drops;
        Some((team(&o.attackers), team(&o.defenders), objectives))
    }

    /// Where a bot stands in a zone (a bombzone, a retrieval goal): the
    /// graph node inside the bounds nearest their middle, from the
    /// component holding the most nodes so a bot anywhere can reach it,
    /// else the nearest such node to the middle. Cached per zone; the zones
    /// keep their bounds across rounds.
    pub(super) fn site_stand(&mut self, mins: [f32; 3], maxs: [f32; 3]) -> [f32; 3] {
        let mid = [
            (mins[0] + maxs[0]) * 0.5,
            (mins[1] + maxs[1]) * 0.5,
            mins[2],
        ];
        if let Some(&(_, _, p)) = self
            .game
            .module
            .driver
            .sites
            .iter()
            .find(|(lo, hi, _)| *lo == mins && *hi == maxs)
        {
            return p;
        }
        let Some(g) = self.game.module.driver.nav.clone() else {
            return mid;
        };
        let p = g.zone_stand(mins, maxs).unwrap_or(mid);
        self.game.module.driver.sites.push((mins, maxs, p));
        p
    }

    /// The live, playing client on another team with a clear eye line that
    /// the bot in `slot` fights: the one who hit it within
    /// [`crate::bots::HURT_MS`], else the target it tracks while in sight,
    /// unless a new one in the sight cone stands nearer than
    /// [`crate::bots::RETARGET_RATIO`] of its range, else the nearest in
    /// the cone ([`crate::bots::Skill::fov_deg`]). Team rules: axis and
    /// allies only fight each other; everyone else is fair game to everyone
    /// (`dm` carries no teams).
    pub(super) fn bot_enemy(&self, slot: usize, teams: &[i32]) -> Option<crate::bots::EnemyView> {
        if !self.game.module.bot_admin.shoot {
            return None;
        }
        let me = self.core.clients[slot].as_ref()?.sim.as_ref()?;
        if !me.playing() {
            return None;
        }
        let my_team = team_of(teams, slot);
        let team_enemy = |their: i32| match my_team {
            script::TEAM_AXIS => their != script::TEAM_AXIS,
            script::TEAM_ALLIES => their != script::TEAM_ALLIES,
            _ => true,
        };
        let my_eye: glam::Vec3 = me.eye_origin().into();
        let world = self.game.world.as_ref().map(|w| &w.collision);
        let bot = self.game.module.driver.bots.get(&slot);
        let tracked = bot.and_then(|b| b.target_slot());
        let aware = bot.is_none_or(|b| b.aware);
        let attacker = self.bot_hurt(me).map(|h| h.slot).filter(|_| aware);
        let tracked = tracked.filter(|_| aware);
        // A seat's view is the seat's (a tank's driver looks down the
        // hull), not where the bot turns its head: crews see all round.
        let fov = match bot {
            Some(b) if b.aware && me.seat.is_none() => b.skill.fov_deg,
            Some(_) => 360.0,
            None => crate::bots::Skill::default().fov_deg,
        };
        let looker = crate::bots::Looker {
            origin: me.ps.origin,
            eye: my_eye,
            view: me.view_angles(),
            fov,
            tracked,
            attacker,
            eyes: crate::bots::Eyes::of(bot, slot, self.core.sv_time_ms, me.ps.velocity.into()),
        };
        let foes = (self.core.clients.iter().enumerate())
            .filter(|&(i, _)| i != slot)
            .filter_map(|(i, c)| Some((i, c.as_ref()?.sim.as_ref()?)))
            .filter(|(_, s)| s.playing())
            .filter(|&(i, _)| team_enemy(team_of(teams, i)))
            // A tank's driver is out of every client's sight and every
            // round's reach (docs/research/coduo-vehicles.md 13).
            .filter(|&(i, _)| {
                !(self.game.module.script.as_ref())
                    .is_some_and(|rt| rt.host.vehicles.drives_tank(i))
            })
            .map(|(i, s)| crate::bots::Seen {
                slot: i,
                origin: s.ps.origin,
                eye: s.ps.view().eye,
                view_height: s.ps.view_height(),
                velocity: s.ps.velocity.into(),
            });
        crate::bots::sight_enemy(&looker, foes, |to| {
            world.is_none_or(|w| w.shot_trace(my_eye, to.into()).fraction >= 1.0)
        })
    }

    /// [`crate::bots::BotView::hurt`] for the body `sim`: its last hit by
    /// another client within [`crate::bots::HURT_MS`], while he still
    /// plays.
    pub(super) fn bot_hurt(&self, sim: &crate::spectate::ClientSim) -> Option<crate::bots::Hurt> {
        let (a, at, dir) = sim.last_hit?;
        let ago_ms = self.core.sv_time_ms.wrapping_sub(at);
        if !(0..crate::bots::HURT_MS).contains(&ago_ms) {
            return None;
        }
        let s = self.core.clients.get(a)?.as_ref()?.sim.as_ref()?;
        if !s.playing() {
            return None;
        }
        Some(crate::bots::Hurt {
            slot: a,
            ago_ms,
            dir,
        })
    }

    /// [`crate::bots::BotView::friend_in_line`] for the body in `slot`
    /// shooting at `target`: its live axis or allies teammates' boxes this
    /// tick (the enemy is cached, the friends are not); and when one is in
    /// the line and `step` asks for it, [`crate::bots::BotView::sidestep`],
    /// a graph node near whose eye clears it: `held`, the spot and pick time
    /// the bot is already walking to, while it still clears and is not yet
    /// reached.
    pub(super) fn bot_friend_in_line(
        &self,
        slot: usize,
        target: [f32; 3],
        teams: &[i32],
        held: Option<([f32; 3], i32)>,
        step: bool,
    ) -> (bool, Option<[f32; 3]>) {
        let my_team = team_of(teams, slot);
        if my_team != script::TEAM_AXIS && my_team != script::TEAM_ALLIES {
            return (false, None);
        }
        let Some(me) = self.core.clients[slot]
            .as_ref()
            .and_then(|c| c.sim.as_ref())
        else {
            return (false, None);
        };
        let friends = self.live_boxes(
            slot,
            |i, o| {
                teams.get(i).copied() == Some(my_team)
                    // A crew mate in the bot's own vehicle sits beside its gun.
                    && (me.seat.is_none()
                        || o.seat.map(|s| s.vehicle) != me.seat.map(|s| s.vehicle))
            },
            0.0,
        );
        let eye = crate::game::combat::muzzle_point(&me.ps);
        let target = glam::Vec3::from(target);
        if !crate::bots::friend_in_line(eye, target, &friends) {
            return (false, None);
        }
        if !step {
            return (true, None);
        }
        let (Some(g), Some(w)) = (
            self.game.module.driver.nav.as_ref(),
            self.game.world.as_ref(),
        ) else {
            return (true, None);
        };
        let lift = eye - me.ps.origin;
        let clear = |n: glam::Vec3| {
            let eye = n + lift;
            !crate::bots::friend_in_line(eye, target, &friends)
                && w.collision.shot_trace(eye, target).fraction >= 1.0
        };
        if let Some(p) = crate::bots::held_sidestep(held, self.core.sv_time_ms, me.ps.origin, clear)
        {
            return (true, Some(p));
        }
        let step = g.sidestep(me.ps.origin, target - me.ps.origin, clear);
        (true, step.map(Into::into))
    }
}

/// The objective state [`Server`]'s bots read once a tick: S&D, retrieval,
/// Behind Enemy Lines' markers, UO's four, and a `bas` level's launchers
/// and guns lying about.
pub(crate) struct Cod1Frame {
    sd: Option<(i32, i32, crate::bots::SdView)>,
    re: Option<(i32, i32, Vec<ReObjCarried>)>,
    bel: Option<Vec<(usize, i32, [f32; 3])>>,
    uo: Option<script::UoObjectives>,
    launchers: Vec<[f32; 3]>,
    guns: Vec<[f32; 3]>,
}

/// CoD1's game under the bots' driver (1.1, 1.5 and UO, vehicles included).
impl crate::bots::driver::BotWorld for Server {
    type Frame = Cod1Frame;
    type Cmd = UserCmd;

    const YIELDS: bool = true;
    /// Off: [`Self::YIELDS`] prices the shared paths.
    const SPREADS: bool = false;
    const SHUNS_BODIES: bool = true;
    /// Off, with its three parts: [`Self::SHUNS_BODIES`] plans round a
    /// still teammate as round any body.
    const PARTS_MATES: bool = false;
    const PARTS_MATES_ALOFT: bool = false;
    const PARTS_MATES_FLAT: bool = false;
    const PARTS_MATES_BOX: bool = false;
    const PMOVE_PROBES: bool = true;
    /// Off, with the three below: CoD1 and UO have no mantle.
    const LONG_MANTLES: bool = false;
    const MANTLE_AIMS: bool = false;
    const MANTLE_RESTS: bool = false;
    const MANTLE_YIELDS: bool = false;
    /// Off: not measured here.
    const FOOT_SLACK: bool = false;
    /// Off: not measured here.
    const GIVES_UP_GOALS: bool = false;
    const HOLDS_LADDER_HEADS: bool = true;
    /// 0: not measured here.
    const JUMP_COST: f32 = 0.0;
    /// Off: the script's movers and doors move in the bots' world.
    const STILL_WORLD: bool = false;
    /// Off: not measured here. The wire too carries a key's sign alone
    /// (`fr_bucket`), but a bot's cmd never crosses it.
    const WHOLE_KEYS: bool = false;
    const DOM_TAKERS: u8 = 2;
    /// Off: the switch back puts a frag away ([`crate::bots::BotView::frag_put_back`]).
    const FANS_AWAY: bool = false;
    const YELLS: &'static crate::bots::yell::Rows = &crate::bots::yell::COD1;

    fn driver(&self) -> &crate::bots::driver::BotDriver {
        &self.game.module.driver
    }

    fn driver_mut(&mut self) -> &mut crate::bots::driver::BotDriver {
        &mut self.game.module.driver
    }

    fn now(&self) -> i32 {
        self.core.sv_time_ms
    }

    fn server_id(&self) -> i32 {
        i32::from(self.game.server_id)
    }

    fn spawn_gametype(&self) -> (crate::nav::SpawnGame, String) {
        let gametype = (self.game.level_cvars.as_ref()).map(|(g, _)| g.clone());
        (crate::nav::SpawnGame::Cod1, gametype.unwrap_or_default())
    }

    fn world(&self) -> Option<&World> {
        self.game.world.as_deref()
    }

    fn connected(&self, slot: usize) -> bool {
        self.core.clients[slot].is_some()
    }

    /// `sd.gsc`'s `bomb_countdown` waits a local `countdowntime = 60`
    /// (1.1 line 1963, 1.5 2126, UO 2305), which no level field holds.
    fn bomb_fuse_ms(&self) -> Option<i32> {
        self.level_is_sd().then_some(60_000)
    }

    /// `sd.gsc`'s `bombzones`: `level.defusetime = 10` (1.1 line 1801).
    fn defuse_ms(&self) -> Option<i32> {
        self.level_is_sd().then_some(10_000)
    }

    fn take_noises(&mut self) -> Vec<crate::bots::Noise> {
        let mut noises = std::mem::take(&mut self.game.module.driver.noises);
        // A script's `radiusDamage` (the S&D bomb, an exploder) is nobody's,
        // unless it names a client its attacker: a UO tank's death blast is
        // the rocket's shooter's, who hunted it into the wreck's second
        // blast otherwise.
        if let Some(rt) = self.game.module.script.as_mut() {
            noises.extend(
                rt.take_blast_noises()
                    .into_iter()
                    .map(|(at, by)| crate::bots::Noise {
                        at: [at[0], at[1], at[2] + 40.0],
                        source: by.unwrap_or(usize::MAX),
                        radius: crate::bots::HEAR_BLAST,
                        line: None,
                        kind: crate::bots::NoiseKind::Blast,
                    }),
            );
            let plants = rt.take_objective_noises();
            noises.extend(self.game.module.driver.objective_noises(plants));
        }
        noises
    }

    fn take_calls(&mut self) -> Vec<(usize, crate::game::builtins::sound::QuickCall, i32)> {
        (self.game.module.script.as_mut()).map_or_else(Vec::new, |rt| rt.take_quick_calls())
    }

    fn manage(&mut self) {
        bot_admin::manage(self);
    }

    fn nav_tick(&mut self) {
        let links = self
            .game
            .module
            .script
            .as_ref()
            .map_or(0, |rt| rt.host.brush_links);
        if self.game.module.driver.nav.is_none()
            && let Some(w) = self.game.world.as_ref()
        {
            let rules = self.move_rules();
            let job = self.game.module.driver.nav_job.get_or_insert_with(|| {
                self.game.module.nav_links = links;
                crate::nav::NavJob::start(&self.game.cfg.map, w, rules)
            });
            self.game.module.driver.nav = job.poll(!self.game.module.driver.nav_background);
        }
        self.relink_nav(links);
        self.park_vehicles();
        self.warm_hull_fits();
    }

    fn teams(&mut self) -> Vec<i32> {
        (0..self.core.clients.len())
            .map(|slot| {
                self.game
                    .module
                    .script
                    .as_mut()
                    .map_or(0, |rt| rt.client_team(slot))
            })
            .collect()
    }

    fn read_commands(
        &mut self,
        slot: usize,
        sid: i32,
        replies: &mut Vec<(usize, String)>,
    ) -> crate::bots::driver::Joining {
        use crate::bots::driver::Joining;
        // `_teams::restrict` reads `!getcvar(...)`, a numeric coercion; with
        // no script nothing restricts.
        let cvars = self.game.module.script.as_ref().map(|rt| rt.cvars());
        let allowed = |name: &str| {
            cvars.is_none_or(|c| crate::game::builtins::cvar::atof(c.get(name)) != 0.0)
        };
        let Some(c) = self.core.clients[slot].as_ref() else {
            return Joining::No;
        };
        let Some(bot) = self.game.module.driver.bots.get_mut(&slot) else {
            return Joining::No;
        };
        let fresh: Vec<(i32, &str)> = (bot.last_seen_seq + 1
            ..=c.link.netchan.reliable_sequence as i32)
            .map(|seq| {
                (
                    seq,
                    c.link.netchan.reliable[seq as usize & (MAX_RELIABLE_COMMANDS - 1)].as_str(),
                )
            })
            .collect();
        bot.last_seen_seq = c.link.netchan.reliable_sequence as i32;
        // 1.5's gametypes open `serverinfo_<gametype>` first and the team
        // menu once it answers `close` (cod15-protocol-diff.md 7).
        let (serverinfo, fresh): (Vec<_>, Vec<_>) = fresh.into_iter().partition(|(_, text)| {
            text.strip_prefix("t ")
                .and_then(|i| i.trim().parse::<usize>().ok())
                .and_then(|i| {
                    self.core
                        .configstrings
                        .get(self.game.proto.cs.bounds(configstrings::CsRange::Menu).0 + i)
                })
                .is_some_and(|m| m.starts_with("serverinfo_"))
        });
        for (_, text) in serverinfo {
            replies.push((slot, format!("mr {sid} {} close", &text[2..])));
        }
        // 1.5's `map_restart` sends `B` where 1.1 sends `n`.
        if fresh.iter().any(|(_, text)| *text == "B") {
            bot.rearm();
        }
        // The menu a `t` opens is the one its configstring names: UO's
        // stock scripts send the weapon menu's `t` ahead of the
        // `g_scriptMainMenu` that names it, so the bot is told first.
        let menus = self.game.proto.cs.bounds(configstrings::CsRange::Menu).0;
        let named: Vec<(i32, String)> = fresh
            .iter()
            .flat_map(|&(seq, text)| {
                let menu = text
                    .strip_prefix("t ")
                    .and_then(|i| i.trim().parse::<usize>().ok())
                    .and_then(|i| self.core.configstrings.get(menus + i))
                    .filter(|m| !m.is_empty())
                    .map(|m| (seq, format!("v g_scriptMainMenu {m}")));
                menu.into_iter().chain([(seq, text.to_string())])
            })
            .collect();
        let named: Vec<(i32, &str)> = named.iter().map(|(q, t)| (*q, t.as_str())).collect();
        replies.extend(
            bot.observe(sid, &named, &allowed)
                .into_iter()
                .map(|r| (slot, r)),
        );
        match c.state {
            ClientState::Connected => Joining::Joined,
            // Primed and no sim yet: the entering cmd, which is not
            // simulated (enter_world consumes it).
            ClientState::Primed if c.sim.is_none() => Joining::Entering,
            _ => Joining::No,
        }
    }

    fn frame(&mut self) -> Cod1Frame {
        let sd = self.bot_sd();
        let re = self.bot_re();
        let bel = self.bot_bel();
        let uo = self.bot_uo();
        if let Some(script::UoObjectives::Bas(bases)) = uo.as_ref() {
            self.track_bas_hits(bases);
        }
        let (launchers, guns) = self.bot_launchers(uo.as_ref());
        Cod1Frame {
            sd,
            re,
            bel,
            uo,
            launchers,
            guns,
        }
    }

    /// [`Server::bot_view`] and [`Server::bot_enemy`] read the hit off the
    /// sim.
    fn feel(&mut self, _: usize) {}

    fn health_packs(&mut self) -> Vec<[f32; 3]> {
        self.game
            .module
            .script
            .as_mut()
            .map_or(Vec::new(), |rt| rt.health_items())
    }

    fn body(&self, slot: usize) -> Option<crate::bots::driver::Body> {
        let sim = self.core.clients.get(slot)?.as_ref()?.sim.as_ref()?;
        Some(crate::bots::driver::Body {
            origin: sim.ps.origin,
            velocity: sim.ps.velocity,
            yaw: sim.view_angles()[1],
            playing: sim.playing(),
            on_ground: sim.ps.on_ground,
            on_ladder: sim.ps.on_ladder,
        })
    }

    fn enemy(&self, slot: usize, teams: &[i32]) -> Option<crate::bots::EnemyView> {
        self.bot_enemy(slot, teams)
    }

    fn view(
        &self,
        slot: usize,
        enemy: Option<crate::bots::EnemyView>,
    ) -> Option<crate::bots::BotView> {
        self.bot_view(slot, enemy)
    }

    fn friend_in_line(
        &self,
        slot: usize,
        target: [f32; 3],
        teams: &[i32],
        held: Option<([f32; 3], i32)>,
    ) -> (bool, Option<[f32; 3]>) {
        self.bot_friend_in_line(slot, target, teams, held, true)
    }

    fn cover_body(&self, slot: usize, threat: usize) -> Option<crate::bots::driver::CoverBody> {
        let me = self.core.clients[slot].as_ref()?.sim.as_ref()?;
        let threat = self.core.clients[threat].as_ref()?.sim.as_ref()?;
        Some(crate::bots::driver::CoverBody {
            origin: me.ps.origin,
            threat_eye: threat.ps.view().eye,
            mask: vcod_common::collision::MASK_PLAYERSOLID,
        })
    }

    fn deal(
        &mut self,
        frame: Cod1Frame,
        teams: &[i32],
        solo: &[usize],
        round: u32,
        views: &mut Vec<(usize, crate::bots::BotView)>,
    ) {
        let Cod1Frame {
            sd,
            re,
            bel,
            uo,
            launchers,
            guns,
        } = frame;
        if let Some((attackers, defenders, objectives)) = &re {
            let team = |slot: usize| team_of(teams, slot);
            let slots: Vec<usize> = views.iter().map(|(s, _)| *s).collect();
            // The attackers by each carrier who keep by him (`team::escorts`).
            let escorts: Vec<usize> = objectives
                .iter()
                .filter_map(|(o, carrier, _)| Some((o.carrier_at?, (*carrier)?)))
                .flat_map(|(at, carrier)| {
                    let mates: Vec<(usize, [f32; 3])> = views
                        .iter()
                        .filter(|(s, v)| {
                            *s != carrier && team(*s) == team(carrier) && v.playing && !v.dead
                        })
                        .map(|(s, v)| (*s, v.origin))
                        .collect();
                    crate::bots::team::escorts(at, &mates)
                })
                .collect();
            // Per carried objective, the playing defender nearest its goal
            // holds it, by a margin.
            let open: Vec<(usize, [f32; 3])> = views
                .iter()
                .filter(|(s, v)| {
                    team(*s) == *defenders && v.playing && !v.dead && !solo.contains(s)
                })
                .map(|(s, v)| (*s, v.origin))
                .collect();
            let held = std::mem::take(&mut self.driver_mut().re_holders);
            let holders: Vec<Option<usize>> = objectives
                .iter()
                .enumerate()
                .map(|(i, (o, _, _))| {
                    let held = held.get(i).copied().flatten();
                    o.carried
                        .then(|| crate::bots::team::goal_holder(o.goal, &open, held))
                        .flatten()
                })
                .collect();
            self.driver_mut().re_holders = holders.clone();
            for (slot, view) in views.iter_mut() {
                let mine = team(*slot);
                let role = if mine == *attackers {
                    crate::bots::ObjRole::Attack
                } else if mine == *defenders {
                    crate::bots::ObjRole::Defend
                } else {
                    continue;
                };
                let mates: Vec<usize> =
                    slots.iter().copied().filter(|s| team(*s) == mine).collect();
                let alone = solo.contains(slot);
                let rank = if alone {
                    mates.iter().filter(|s| *s < slot).count()
                } else {
                    crate::bots::team::round_rank(*slot, &mates, mine, round)
                };
                view.re = Some(crate::bots::ReView {
                    role,
                    rank,
                    // Team play off: the first by rank, as before.
                    holds_goal: if alone {
                        rank == 0
                    } else {
                        holders.contains(&Some(*slot))
                    },
                    escort: alone || escorts.contains(slot),
                    objectives: objectives
                        .iter()
                        .map(|(o, carrier, shown_to)| crate::bots::ReObjView {
                            mine: *carrier == Some(*slot),
                            // What the bot's compass shows.
                            carrier_at: o
                                .carrier_at
                                .filter(|_| *shown_to == 0 || *shown_to == mine),
                            ..*o
                        })
                        .collect(),
                });
            }
        }
        if let Some(markers) = &bel {
            for (slot, view) in views.iter_mut() {
                let mine = team_of(teams, *slot);
                if mine != script::TEAM_AXIS && mine != script::TEAM_ALLIES {
                    continue;
                }
                view.bel = Some(crate::bots::BelView {
                    hunted: mine == script::TEAM_ALLIES,
                    // What the compass shows the team (`objectives_for`).
                    markers: markers
                        .iter()
                        .filter(|(_, t, _)| *t == 0 || *t == mine)
                        .map(|(_, _, at)| *at)
                        .collect(),
                    // `make_obj_marker` numbers a player's record
                    // entnum + 1 (`bel.gsc` 1574).
                    trail: markers
                        .iter()
                        .find(|(n, _, _)| *n == *slot + 1)
                        .map(|(_, _, at)| *at),
                });
            }
        }
        let p = crate::tick_profile::phase("deal/vehicles");
        self.bot_vehicle_views(views, teams);
        drop(p);
        let p = crate::tick_profile::phase("deal/breach models");
        // A frag's lob probe flies against them too: the charge rooms are
        // the bases' models.
        let breach_models = if views.iter().any(|(_, v)| {
            v.rocket.is_some() || v.grenade.is_some() || v.seat.is_some_and(|s| s.sight.is_some())
        }) {
            self.bot_breach_models(uo.as_ref())
        } else {
            Vec::new()
        };
        drop(p);
        let p = crate::tick_profile::phase("deal/uo");
        if let Some(uo) = &uo {
            let team = |slot: usize| team_of(teams, slot);
            let slots: Vec<usize> = views.iter().map(|(s, _)| *s).collect();
            for (slot, view) in views.iter_mut() {
                let mine = team(*slot);
                if mine != script::TEAM_AXIS && mine != script::TEAM_ALLIES {
                    continue;
                }
                // Dealt per round as `re`'s.
                let mates: Vec<usize> =
                    slots.iter().copied().filter(|s| team(*s) == mine).collect();
                let rank = if solo.contains(slot) {
                    mates.iter().filter(|s| *s < slot).count()
                } else {
                    crate::bots::team::round_rank(*slot, &mates, mine, round)
                };
                // The hull a tank's own shell passes.
                let tank = view.seat.and_then(|s| s.sight).and_then(|g| {
                    let rt = self.game.module.script.as_ref()?;
                    Some((g, rt.host.vehicles.seat_of(*slot)?.0))
                });
                let breach = crate::bots::Breach {
                    rocket: view.rocket.is_some(),
                    tank,
                    launchers: &launchers,
                    guns: &guns,
                    models: &breach_models,
                };
                view.uo = Some(self.bot_uo_view(uo, *slot, mine, rank, &breach));
                if let Some(crate::bots::UoView::Ctf(c)) = view.uo.as_mut() {
                    c.alone = teams.iter().filter(|t| **t == mine).count() == 1;
                }
            }
        }
        self.game.module.bot_lob_models = breach_models;
        drop(p);
        if let Some((attackers, defenders, sd)) = &sd {
            let team = |slot: usize| team_of(teams, slot);
            // The team's bots that play, by slot, and each one's distance
            // to the bomb.
            let bomb_dist = |v: &crate::bots::BotView| {
                sd.bomb
                    .map_or(0.0, |b| crate::bots::dist_sq(v.origin, b.origin))
            };
            let side: Vec<(usize, i32, f32, bool)> = views
                .iter()
                .map(|(slot, v)| (*slot, team(*slot), bomb_dist(v), v.playing))
                .collect();
            // Who the script holds planting in a zone (`team::cover`).
            let planting: Vec<(usize, [f32; 3], bool)> = views
                .iter()
                .map(|(slot, v)| {
                    let held = v.playing
                        && v.linked
                        && sd
                            .sites
                            .iter()
                            .any(|z| crate::bots::inside_site(v.origin, z));
                    (*slot, v.origin, held)
                })
                .collect();
            for (slot, view) in views.iter_mut() {
                let mine = team(*slot);
                let role = if mine == *attackers {
                    crate::bots::ObjRole::Attack
                } else if mine == *defenders {
                    crate::bots::ObjRole::Defend
                } else {
                    continue;
                };
                let mates: Vec<usize> = side.iter().filter(|s| s.1 == mine).map(|s| s.0).collect();
                let attack = role == crate::bots::ObjRole::Attack;
                let alone = solo.contains(slot);
                let rank = if alone {
                    mates.iter().filter(|s| *s < slot).count()
                } else {
                    crate::bots::team::site_rank(attack, *slot, &mates, mine, round)
                };
                let cover = (attack && !alone)
                    .then(|| {
                        let mates: Vec<_> = planting
                            .iter()
                            .filter(|p| team(p.0) == mine)
                            .copied()
                            .collect();
                        crate::bots::team::cover(*slot, view.origin, &mates)
                    })
                    .flatten();
                // Nearest first, the lower slot on a tie.
                let lead = side
                    .iter()
                    .filter(|s| s.1 == mine && s.3)
                    .min_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)))
                    .is_some_and(|s| s.0 == *slot);
                view.sd = Some(crate::bots::SdView {
                    role,
                    rank,
                    lead,
                    cover,
                    ..sd.clone()
                });
            }
        }
    }

    fn move_ps(&self, slot: usize) -> Option<vcod_common::pmove::PlayerState> {
        self.core.clients[slot]
            .as_ref()
            .and_then(|c| c.sim.as_ref())
            .map(|sim| sim.ps)
    }

    fn fall_kills(&self, slot: usize) -> Option<f32> {
        self.core.clients[slot]
            .as_ref()
            .and_then(|c| c.sim.as_ref())
            .map(|sim| {
                crate::nav::fall_that_kills(
                    sim.health,
                    sim.max_health,
                    self.game.module.fall_heights,
                )
            })
    }

    /// CoD1's pmove has no mantle.
    fn climbing(&self, _: usize) -> bool {
        false
    }

    fn blocked_nodes(&self, slot: usize) -> std::sync::Arc<[u32]> {
        let at = self.body(slot).map(|b| b.origin.into());
        self.game.module.bot_parked.blocked_at(at)
    }

    fn cmd(&mut self, _: usize, cmd: UserCmd, _: &crate::bots::BotView) -> Option<UserCmd> {
        Some(cmd)
    }

    fn weapon_defs(&self) -> &[Option<vcod_common::weapon::WeaponDef>] {
        self.game.module.weapon_table.defs()
    }

    fn drive_waypoint(
        &mut self,
        slot: usize,
        goal: crate::bots::Goal,
        seat: &mut crate::bots::SeatView,
    ) -> Option<[f32; 3]> {
        Server::drive_waypoint(self, slot, goal, seat)
    }

    fn forget_drive(&mut self, slot: usize) {
        self.game.module.bot_drives.forget(slot);
    }

    fn lob_probe(
        &self,
        slot: usize,
        weapon: u8,
        target: [f32; 3],
        teams: &[i32],
        _traces: &mut u32,
    ) -> Option<[f32; 2]> {
        Server::lob_probe(self, slot, weapon, target, teams, false, None)
    }

    fn room_lob_probe(
        &self,
        slot: usize,
        weapon: u8,
        target: [f32; 3],
        teams: &[i32],
        toward: Option<[f32; 3]>,
        _traces: &mut u32,
    ) -> Option<[f32; 2]> {
        Server::lob_probe(self, slot, weapon, target, teams, true, toward)
    }

    fn take_orders(&mut self) -> Vec<(usize, String)> {
        std::mem::take(&mut self.game.module.bot_admin.orders)
    }

    fn bot_command(&mut self, slot: usize, text: String) {
        if let Some(bot) = self.game.module.driver.bots.get_mut(&slot) {
            let seq = bot.next_command_seq;
            bot.next_command_seq += 1;
            // Consumes its own ack bookkeeping; a bot is its own client.
            self.client_command(slot, seq, text);
        }
    }

    fn menu_index(&self, name: &str) -> Option<usize> {
        configstrings::script_menu_index(&self.core.configstrings, &self.game.proto.cs, name)
    }

    fn menu_wait_ms(&self) -> i32 {
        crate::bots::yell::MENU_WAIT_MS
    }

    fn hurt_of(&self, slot: usize) -> Option<crate::bots::Hurt> {
        self.bot_hurt(self.core.clients.get(slot)?.as_ref()?.sim.as_ref()?)
    }

    fn killer(&self, slot: usize) -> Option<usize> {
        let (a, at, _) = self
            .core
            .clients
            .get(slot)?
            .as_ref()?
            .sim
            .as_ref()?
            .last_hit?;
        (0..1000)
            .contains(&self.core.sv_time_ms.wrapping_sub(at))
            .then_some(a)
    }

    fn begin(&mut self, slot: usize) {
        self.send_gamestate(slot);
    }

    fn bot_packet(&mut self) {
        self.game.packet_seq += 1;
    }

    fn send_cmd(&mut self, slot: usize, cmd: UserCmd, split: bool) {
        // Stamped here, not in the brain: the cmd rides the server's own
        // clock, one 50 ms step per tick, three to six split.
        let cmds = crate::nav::tick_times(self.core.sv_time_ms.wrapping_sub(FRAME_MS), split)
            .map(|server_time| UserCmd { server_time, ..cmd })
            .collect();
        // Enters the world on the Primed pass, queues on Active.
        self.user_move(slot, cmds);
    }

    fn enter(&mut self, slot: usize) {
        // The entering cmd carries the tick's clock: entry sets the
        // client's cmd base to it, so the first simulated cmd steps a
        // sane 50 ms.
        self.user_move(
            slot,
            vec![UserCmd {
                server_time: self.core.sv_time_ms,
                ..NULL_USERCMD
            }],
        );
    }

    fn ack(&mut self, slot: usize) {
        if let Some(c) = self.core.clients[slot].as_mut() {
            c.link.reliable_ack = c.link.netchan.reliable_sequence as i32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::LOB_MISS;

    /// An objective dropped just south of a thin wall, as on mp_pavlov: the sides past the wall (north-east,
    /// north, north-west) see no middle, nor do the east and west ones, where
    /// a standing box would overlap it; one inside a brush is
    /// buried.
    #[test]
    fn a_pickup_is_seen_from_the_sides_on_its_side_of_a_wall() {
        use vcod_common::collision::{CONTENTS_SOLID, synthetic_world};
        let world = synthetic_world(
            &[("textures/test/solid", CONTENTS_SOLID, 0)],
            &[
                (0, [-1024.0, -1024.0, -16.0], [1024.0, 1024.0, 0.0]),
                (0, [-64.0, 1.0, 0.0], [64.0, 9.0, 128.0]),
                (0, [200.0, -16.0, 0.0], [232.0, 16.0, 32.0]),
            ],
        );
        let (buried, sides) = pickup_reach(&world, [0.0, 0.0, 2.0]);
        assert!(!buried);
        let seen: Vec<u32> = (0..crate::bots::PICKUP_SIDES)
            .filter(|k| sides & 1 << k != 0)
            .collect();
        assert_eq!(seen, [0, 6, 7, 8]);
        assert_eq!(pickup_reach(&world, [216.0, 0.0, 16.0]), (true, 0));
    }

    /// mp_pavlov's documents dropped into the crack at a slope's foot under
    /// the overhang by (-8593, 10120): the floor under the middle and under
    /// its southern sides is the base under the terrain, and every eye on
    /// the ground ends on the world short of the middle.
    #[test]
    fn a_pickup_over_the_grounds_underside_is_buried() {
        let Some(fs) = vcod_common::testing::game_fs() else {
            return;
        };
        let entry = fs.resolve_map("mp_pavlov").unwrap();
        let bsp = vcod_common::bsp::parse(&fs.read(&entry).unwrap()).unwrap();
        let world = crate::world::World::from_bsp(&bsp, Some(&fs));
        let c = [-8593.448, 10119.974, -86.597496];
        assert_eq!(pickup_reach(&world.collision, c), (true, 0));
    }

    /// Two bots on 1.1's mp_carentan tdm, spawned.
    fn tdm_pair() -> Option<Server> {
        let fs = vcod_common::testing::game_fs_11()?;
        let bsp_path = fs.resolve_map("mp_carentan").expect("the map in the paks");
        let bsp = vcod_common::bsp::parse(&fs.read(&bsp_path).unwrap()).unwrap();
        let cfg = ServerConfig {
            map: "mp_carentan".into(),
            hostname: "vcod test".into(),
            max_clients: 8,
            gametype: "tdm".into(),
            test_entities: 0,
            trace: false,
            bots: 2,
            bots_shoot: false,
        };
        let mut now = Instant::now();
        let mut sv = Server::new(cfg, now);
        sv.set_cvar("sv_pure", "0");
        sv.load_world(crate::world::World::from_bsp(&bsp, Some(&fs)));
        sv.load_scripts(std::rc::Rc::new(fs))
            .expect("load the scripts");
        for _ in 0..100 {
            now += std::time::Duration::from_millis(50);
            sv.tick(now);
        }
        Some(sv)
    }

    /// Where a throw along `aim` goes off: the same flight the probe flies.
    fn burst(sv: &Server, slot: usize, weapon: u8, aim: [f32; 2]) -> glam::Vec3 {
        let sim = sv.core.clients[slot]
            .as_ref()
            .unwrap()
            .sim
            .as_ref()
            .unwrap();
        let def = sv.game.module.weapon_table.get(weapon as usize).unwrap();
        let (origin, velocity) = crate::game::missile::throw_velocity(&sim.ps, aim, def);
        let fuse = vcod_common::weapon::stored_ms(def.fuse_time);
        let flight = sv
            .game
            .module
            .script
            .as_ref()
            .unwrap()
            .missiles()
            .predict_flight(
                &sv.game.world.as_ref().unwrap().collision,
                &[],
                weapon,
                origin,
                velocity,
                sim.ps.velocity,
                fuse,
            );
        flight[(fuse / FRAME_MS) as usize - 1]
    }

    /// A lob at an enemy on open ground 500 units off goes off within
    /// `LOB_MISS` of him; with friendly fire on, a teammate 100 to his side,
    /// inside the frag's radius, holds it, and with it off it flies again.
    #[test]
    fn a_lob_goes_off_by_its_target_and_spares_a_teammate_beside_it() {
        let Some(mut sv) = tdm_pair() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let slots: Vec<usize> = sv.game.module.driver.bots.keys().copied().collect();
        let (slot, mate) = (slots[0], slots[1]);
        let origin = sv.core.clients[slot]
            .as_ref()
            .and_then(|c| c.sim.as_ref())
            .expect("a spawned bot")
            .ps
            .origin;
        let frag = crate::defs::V1.weapon_index("fraggrenade_mp").unwrap() as u8;
        let (yaw, target) = (0..16)
            .find_map(|i| {
                let yaw = i as f32 * 22.5;
                let dir = glam::Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
                let at = origin + dir * 500.0;
                let ground = sv.test_ground_under([at.x, at.y, at.z + 64.0])?;
                ((ground[2] - origin.z).abs() < 32.0
                    && sv.test_clear_line(origin.into(), yaw, 500.0))
                .then_some((yaw, glam::Vec3::from(ground)))
            })
            .expect("open ground 500 units off the spawn");
        let mut teams = vec![0; 8];
        teams[slot] = script::TEAM_ALLIES;
        teams[mate] = script::TEAM_ALLIES;
        sv.set_cvar("scr_friendlyfire", "0");
        let aim = sv
            .lob_probe(slot, frag, target.into(), &teams, false, None)
            .expect("a lob at open ground");
        let miss = burst(&sv, slot, frag, aim).distance(target);
        assert!(miss < LOB_MISS, "the lob went off {miss} from its target");

        let side = glam::Vec3::new(-yaw.to_radians().sin(), yaw.to_radians().cos(), 0.0);
        sv.place_client(mate, (target + side * 100.0).into(), 0.0);
        sv.set_cvar("scr_friendlyfire", "1");
        assert_eq!(
            sv.lob_probe(slot, frag, target.into(), &teams, false, None),
            None
        );
        sv.set_cvar("scr_friendlyfire", "0");
        assert!(
            sv.lob_probe(slot, frag, target.into(), &teams, false, None)
                .is_some()
        );
    }

    /// A probe asked again from where the bot stands answers as a fresh
    /// one, plain or a room's, and keeps two asks' throws at most; a round
    /// restart, a new level and the bot's leaving drop what it kept.
    #[test]
    fn a_kept_lob_answers_as_a_fresh_one_until_the_round_or_level_ends() {
        let Some(mut sv) = tdm_pair() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let slot = *sv.game.module.driver.bots.keys().next().unwrap();
        let origin = sv.core.clients[slot]
            .as_ref()
            .and_then(|c| c.sim.as_ref())
            .expect("a spawned bot")
            .ps
            .origin;
        let frag = crate::defs::V1.weapon_index("fraggrenade_mp").unwrap() as u8;
        let target = (0..16)
            .find_map(|i| {
                let yaw = i as f32 * 22.5;
                let dir = glam::Vec3::new(yaw.to_radians().cos(), yaw.to_radians().sin(), 0.0);
                let at = origin + dir * 500.0;
                let ground = sv.test_ground_under([at.x, at.y, at.z + 64.0])?;
                ((ground[2] - origin.z).abs() < 32.0
                    && sv.test_clear_line(origin.into(), yaw, 500.0))
                .then_some(glam::Vec3::from(ground))
            })
            .expect("open ground 500 units off the spawn");
        let teams = vec![script::TEAM_ALLIES; 8];
        let held = |sv: &Server| sv.game.module.bot_lobs.borrow().bots_held();
        let probe =
            |sv: &Server, at: glam::Vec3| sv.lob_probe(slot, frag, at.into(), &teams, false, None);
        let fresh = probe(&sv, target);
        assert!(fresh.is_some(), "a lob at open ground");
        assert_eq!(held(&sv), 1);
        assert_eq!(probe(&sv, target), fresh);
        // A target a little off flies most of the same throws.
        for off in [8.0, 40.0, -40.0] {
            let at = target + glam::Vec3::new(off, off * 0.5, 0.0);
            let kept = probe(&sv, at);
            sv.game.module.bot_lobs = Default::default();
            assert_eq!(probe(&sv, at), kept, "{off} off");
        }

        // A room's probe keeps its own clear test, `CanDamage` and all.
        let room =
            |sv: &Server, at: glam::Vec3| sv.lob_probe(slot, frag, at.into(), &teams, true, None);
        let first = room(&sv, target);
        let kept = room(&sv, target);
        assert_eq!(kept, first);
        sv.game.module.bot_lobs = Default::default();
        assert_eq!(room(&sv, target), kept);

        // A target that moves round the still thrower: two asks' throws at
        // most, 20 pitches and their two slack throws each.
        for i in 0..20 {
            let yaw = (i as f32 * 3.0).to_radians();
            let at = target + glam::Vec3::new(yaw.cos(), yaw.sin(), 0.0) * 40.0;
            probe(&sv, at);
            let held = sv.game.module.bot_lobs.borrow().throws_held(slot);
            assert!(held <= 2 * 60, "{held} throws held after {i} asks");
        }

        sv.map_restart().expect("the round restarts");
        assert_eq!(held(&sv), 0);

        // Filled by hand: the restart's bots stand wherever it put them.
        let fill = |sv: &Server| {
            sv.game
                .module
                .bot_lobs
                .borrow_mut()
                .throws(
                    &sv.game.world.as_ref().unwrap().collision,
                    &[],
                    slot,
                    super::super::lob_memo::ThrowerKey::new(
                        glam::Vec3::ZERO,
                        glam::Vec3::ZERO,
                        (glam::Vec3::ZERO, glam::Vec3::ZERO),
                        glam::Vec3::ZERO,
                        frag,
                    ),
                )
                .throw([0.0, 0.0]);
        };
        fill(&sv);
        assert_eq!(held(&sv), 1);
        sv.drop_client(slot, "EXE_DISCONNECTED");
        assert_eq!(held(&sv), 0);

        fill(&sv);
        assert_eq!(held(&sv), 1);
        sv.load_world(crate::world::World {
            collision: vcod_common::collision::test_world(&[]),
            vis: vcod_common::mapworld::Visibility::none(),
            spawn: ([0.0, 0.0, 64.0], 0.0),
            spawn_points: Vec::new(),
            spawns: Vec::new(),
            hazards: Vec::new(),
            rubble: Vec::new(),
            nav_cover: Vec::new(),
            nav_goals: Vec::new(),
            prop_areas: None,
        });
        assert_eq!(held(&sv), 0);
    }

    /// CoD1's and UO's bolt rifles read their `fireTime` alone.
    #[test]
    fn each_games_stock_guns_read_as_what_they_are() {
        type Row = (&'static str, std::ops::Range<i32>, bool, bool);
        let check = |game: &str, facts: &dyn Fn(&str) -> crate::bots::GunFacts, rows: &[Row]| {
            for (gun, cycle, automatic, scoped) in rows {
                let mut v = crate::bots::BotView::default();
                v.read_gun(Some((facts(gun), 5)), None);
                let ms = v.fire_time_ms;
                assert!(cycle.contains(&ms), "{game} {gun}: {ms} ms");
                assert_eq!(
                    (v.automatic, v.sniper),
                    (*automatic, *scoped),
                    "{game} {gun}"
                );
            }
        };
        if let Some(fs) = vcod_common::testing::game_fs() {
            let facts = |name: &str| gun_facts(&vcod_common::weapon::load(&fs, name).unwrap());
            let rows = [
                ("kar98k_mp", 300..400, false, false),
                ("mp40_mp", 50..200, true, false),
                ("colt_mp", 50..300, false, false),
                ("kar98k_sniper_mp", 300..400, false, true),
            ];
            check("cod1", &facts, &rows);
        }
        if let Some(fs) = vcod_common::testing::cod2_fs() {
            let facts = |name: &str| {
                let def = vcod_cod2::weapon::load(&fs, name).unwrap().def;
                let p = vcod_cod2::pmove::weapon::WeaponParams::from_def(&def, 0, 0, 0);
                crate::bots::cod2::gun_facts(&p)
            };
            let rows = [
                ("kar98k_mp", 1200..1500, false, false),
                ("mp40_mp", 50..200, true, false),
                ("colt_mp", 50..300, false, false),
                ("kar98k_sniper_mp", 1200..1500, false, true),
                ("shotgun_mp", 100..500, false, false),
            ];
            check("cod2", &facts, &rows);
        }
        if let Some(install) = vcod_cod4::testing::cod4_install() {
            use vcod_cod4::walk::{WalkOptions, walk};
            let z = vcod_cod4::zone::Zone::open_path(&install.zone("english", "common_mp"));
            let assets = walk(z.unwrap(), WalkOptions { keep_bulk: true })
                .unwrap()
                .assets;
            let facts = |name: &str| {
                let w = assets.weapons.iter().find(|w| w.name == name).unwrap();
                let d = vcod_cod4::pmove::weapon::WeaponDef::of(w).unwrap();
                crate::bots::cod4::gun_facts(&d)
            };
            let rows = [
                ("m40a3_mp", 800..1100, false, true),
                ("ak47_mp", 50..200, true, false),
                ("colt45_mp", 20..300, false, false),
            ];
            check("cod4", &facts, &rows);
        }
    }
}
