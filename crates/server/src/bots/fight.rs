//! The fight: tracking the target, the aim's turn, the trigger, footwork, the bipod and the weapon
//! swaps.

use super::*;
use vcod_common::fguard;

/// The view's pitch either way of level: past pmove's 16000-short clamp
/// (87.9) no further, and high enough for a lob that comes down 250 off
/// (`Server::lob_probe` tries 85).
pub(super) const PITCH_MOST: f32 = 85.0;
/// Half the width of what a shot has to land in (chest or head), units; the
/// fire cone is the angle it subtends at the target's range.
const HIT_RADIUS: f32 = 10.0;
/// A semi-automatic whose shots lie at least this far apart works a bolt.
const BOLT_MS: i32 = 500;
/// How far off its line the trigger may go down, in fire cones: past one
/// the chance falls to none at this ([`Bot::trigger`]). An automatic
/// sprays early, a bolt rifle waits for its one round.
const REACH_AUTO: f32 = 4.5;
const REACH_SEMI: f32 = 3.0;
const REACH_BOLT: f32 = 2.0;
/// Inside this an automatic fires from the hip while its sights come up.
const AUTO_HIP_RANGE: f32 = 700.0;
/// A give way's spot this near across is reached.
const GIVE_WAY_ARRIVE: f32 = 12.0;
/// Inside this a bolt rifle's footwork backs away from the target.
const BACK_OFF_RANGE: f32 = 300.0;
/// Past this a footwork spell may lie down; inside three quarters of it
/// the body gets up again.
const PRONE_RANGE: f32 = 900.0;

/// A hit [`BotView::hurt`] reports for this long, ms: the attacker is
/// preferred as a target and, out of sight, looked for along the hit.
pub(crate) const HURT_MS: i32 = 2000;
/// How long a hit from an unseen enemy turns the view toward it, ms.
pub(super) const HURT_LOOK_MS: i32 = 1500;
/// A target taken again after [`Bot::prior`] keeps its error times this;
/// one who just hit the bot starts at this share of `error_start`. Both
/// take a third and a half of the reaction delay.
const REACQUIRE_ERROR: f32 = 1.25;
const HIT_BY_ERROR: f32 = 0.75;

/// Salts [`lost_hold`]'s draw.
const HOLD_SALT: u32 = 0x686f_6c64;

/// How many ticks the bot in `slot` holds a target it lost at `clock`: a
/// fifth of `forget` to all of it, its own draw each time, so teammates
/// who lose one target together (he dies, or steps behind a wall) let go
/// of him apart.
fn lost_hold(slot: usize, clock: u32, forget: u32) -> u32 {
    let least = forget / 5;
    least + (super::posts::draw(slot, clock, HOLD_SALT) % u64::from(forget - least + 1)) as u32
}

/// The enemy the bot is engaging and how settled its aim on it is.
pub(super) struct Target {
    pub(super) slot: usize,
    /// Ticks before the bot turns toward it at all.
    pub(super) react: u32,
    /// Aim error, units at the target.
    pub(super) error: f32,
    /// The old aim's error direction, (pitch, yaw), unit length; resampled
    /// every `wobble` ticks ([`Bot::human_aim`] off).
    dir: [f32; 2],
    wobble: u32,
    /// The human aim's state.
    hand: aim::Hand,
    /// Ticks out of sight.
    lost: u32,
    /// Ticks out of sight it is held before it is dropped ([`lost_hold`]).
    hold: u32,
    /// The bot's `clock` when it was taken: a switch waits on its hold
    /// ([`super::eyes::SWITCH_HOLD_TICKS`]).
    pub(super) since: u32,
    /// The enemies in sight beside it when it was taken
    /// ([`EnemyView::beside`]).
    pub(super) known: u64,
}

impl Bot {
    /// An enemy in sight whom no round has gone at for [`FUTILE_TICKS`] is
    /// given up on for [`IGNORE_TICKS`]: a UO bot with only an LMG it
    /// could not deploy on a stair, and one with a dry pistol and rockets
    /// (none go at players), stood facing each other for twenty minutes.
    pub(super) fn count_futile(&mut self, view: &BotView, cmd: &UserCmd) {
        if let Some((slot, left)) = self.ignored {
            self.ignored = (left > 1).then_some((slot, left - 1));
        }
        match view.enemy {
            Some(e) if cmd.buttons & msg::BUTTON_ATTACK == 0 => {
                self.futile += 1;
                if self.futile >= FUTILE_TICKS {
                    self.futile = 0;
                    self.ignored = Some((e.slot, IGNORE_TICKS));
                }
            }
            _ => self.futile = 0,
        }
        self.gun_failed = view.enemy.map(|e| {
            let last = self.gun_failed.filter(|(slot, _)| *slot == e.slot);
            let ticks = last.map_or(0, |(_, ticks)| ticks);
            let cycling = self.fire_cooldown > 0 || (view.busy_ms != 0 && view.clip > 0);
            let ticks = if cmd.buttons & msg::BUTTON_ATTACK != 0 {
                0
            } else if cycling {
                ticks
            } else {
                ticks + 1
            };
            (e.slot, ticks)
        });
    }

    /// Whether the server leaves the enemy in `slot` out of this bot's
    /// view ([`Bot::count_futile`]).
    pub fn ignores(&self, slot: usize) -> bool {
        self.ignored.is_some_and(|(s, _)| s == slot)
    }

    /// A held rocket launcher fires at no player (`trigger`): rockets are
    /// for the bases and for vehicles (`Bot::think_armor`). With a 320-unit floor on the range, a rocket at a
    /// moving body still burst on cover by the shooter often enough that a
    /// bot killed itself in most four-bot rounds.
    fn launcher_in_hand(view: &BotView) -> bool {
        view.rocket.is_some_and(|r| r == view.weapon)
    }

    /// The gun, else the pistol, comes out over a held rocket launcher
    /// with an enemy in sight: rockets are for the bases and vehicles,
    /// and one at an enemy is a splash on the shooter as often as not. The
    /// breach and a vehicle draw the launcher again.
    pub(super) fn off_launcher(&mut self, view: &BotView) {
        if view.enemy.is_none()
            || self.rider.at_armor
            || view.rocket.is_none_or(|r| r != view.weapon)
        {
            return;
        }
        let loaded = |w: u8| w < 64 && view.loaded >> w & 1 == 1;
        let to = view.gun.or(view.pistol.filter(|p| loaded(*p)));
        if let Some(to) = to
            && self.switch_to.is_none()
        {
            self.primary = view.weapon;
            self.calm_ticks = 0;
            self.switch_to = Some(to);
        }
    }

    /// The held weapon and the pistol both spent (a launcher fired dry):
    /// the gun comes out, or the bot stands with nothing to fire.
    pub(super) fn off_dry(&mut self, view: &BotView) {
        let loaded = |w: u8| w != 0 && w < 64 && view.loaded >> w & 1 == 1;
        if self.switch_to.is_some()
            || view.weapon == 0
            || loaded(view.weapon)
            || view.pistol.is_some_and(loaded)
            || view.grenade == Some(view.weapon)
        {
            return;
        }
        if let Some(g) = view.gun {
            self.switch_to = Some(g);
        }
    }

    /// The pistol comes out when the held weapon runs dry with an enemy
    /// close and the draw beats the reload to the next shot, or when the
    /// held weapon has nothing left to reload. It goes back once no enemy
    /// has been in sight for [`HOLSTER_TICKS`], or at once when the pistol
    /// is spent, as long as the primary has a round left.
    pub(super) fn sidearm(&mut self, view: &BotView) {
        let Some(pistol) = view.pistol else {
            return;
        };
        if self.switch_to.is_some() {
            return;
        }
        let loaded = |w: u8| w != 0 && w < 64 && view.loaded >> w & 1 == 1;
        if view.weapon != pistol {
            let held = view.weapon != 0 && view.weapons_held >> view.weapon & 1 == 1;
            if !held || view.grenade == Some(view.weapon) || !loaded(pistol) {
                return;
            }
            let close = view
                .enemy
                .is_some_and(|e| dist_sq(view.origin, e.origin) < PISTOL_RANGE * PISTOL_RANGE);
            let quicker = view.draw_ms < view.reload_ms;
            // An LMG can be put away only with the bipod up, and its deploy
            // takes as long as a fight at pistol range.
            let bipod_off = view.lmg && !view.deployed && (close || self.lmg_rest > 0);
            if (view.clip == 0 && close && quicker)
                || !loaded(view.weapon)
                || (bipod_off && view.enemy.is_some())
            {
                self.primary = view.weapon;
                self.calm_ticks = 0;
                self.switch_to = Some(pistol);
            }
            return;
        }
        self.calm_ticks = if view.enemy.is_some() {
            0
        } else {
            self.calm_ticks + 1
        };
        let back = Some(self.primary).filter(|w| loaded(*w)).or(view.gun);
        if let Some(back) = back
            && (self.calm_ticks >= HOLSTER_TICKS || !loaded(pistol))
        {
            self.switch_to = Some(back);
        }
    }

    /// Keeps [`Bot::target`] in step with the server's enemy: a new slot is
    /// a new target, one out of sight past its hold ([`lost_hold`], at most
    /// `forget_ticks`) is dropped. A new target starts with the full
    /// reaction delay, stretched by its [`EnemyView::slow`], and aim error,
    /// less for one the bot let go of
    /// within `forget_ticks` (it keeps most of the error it had) or one who
    /// just hit it.
    pub(super) fn track(&mut self, view: &BotView) {
        if let Some(p) = self.prior.as_mut() {
            p.2 += 1;
            if p.2 > self.skill.forget_ticks {
                self.prior = None;
            }
        }
        let Some(e) = view.enemy else {
            // Out of sight behind its own cover the bot still knows where
            // the target is.
            let covering = self.covering();
            let (slot, clock, forget) = (self.slot, self.clock, self.skill.forget_ticks);
            if let Some(t) = self.target.as_mut().filter(|_| !covering) {
                t.lost += 1;
                if t.lost == 1 {
                    t.hold = lost_hold(slot, clock, forget);
                }
                if t.lost > t.hold {
                    self.disengage();
                }
            }
            return;
        };
        if let Some(t) = self.target.as_mut().filter(|t| t.slot == e.slot) {
            t.lost = 0;
            return;
        }
        let full = self.skill.reaction_min
            + self.rand_below(self.skill.reaction_spread)
            + u32::from(e.slow);
        let again = self.prior.filter(|p| p.0 == e.slot && self.aware);
        let (react, error) = if let Some((_, error, _)) = again {
            (
                full / 3,
                fguard::clamp(
                    error * REACQUIRE_ERROR,
                    self.skill.error_floor,
                    self.skill.error_start,
                ),
            )
        } else if view.hurt.is_some_and(|h| h.slot == e.slot) && self.aware {
            (full / 2, self.skill.error_start * HIT_BY_ERROR)
        } else {
            (full, self.skill.error_start)
        };
        if again.is_none() {
            self.want_yell(yell::Yell::Spotted);
        }
        if let Some(t) = self.target.take() {
            self.prior = Some((t.slot, t.error, 0));
        }
        self.burst_ticks = 0;
        let floor = self.skill.error_floor;
        let hand = aim::Hand::new(&e, self.human_aim.then_some((&mut self.rng, floor)));
        self.target = Some(Target {
            slot: e.slot,
            react,
            error,
            dir: [0.0, 1.0],
            wobble: 0,
            hand,
            lost: 0,
            hold: self.skill.forget_ticks,
            since: self.clock,
            known: e.beside,
        });
    }

    /// Drops the target, remembered for a while as [`Bot::prior`].
    pub(super) fn disengage(&mut self) {
        if let Some(t) = self.target.take() {
            self.prior = Some((t.slot, t.error, 0));
        }
        self.burst_ticks = 0;
        self.crouch_ticks = 0;
        self.prone_ticks = 0;
    }

    /// Hit by an enemy not in sight: the view turns toward where the hit
    /// came from, at the bot's turn rate, for [`HURT_LOOK_MS`], so the
    /// sight cone sweeps over him. The path's keys follow the turn. Not on
    /// a mantle edge, whose climb wants the view on the wall.
    pub(super) fn face_hurt(
        &self,
        view: &BotView,
        cmd: &mut UserCmd,
        yaw: f32,
    ) -> Option<[f32; 2]> {
        let h = view
            .hurt
            .filter(|h| h.ago_ms < HURT_LOOK_MS && self.aware && !view.mantle)?;
        let [x, y, z] = h.dir;
        if x == 0.0 && y == 0.0 {
            return None;
        }
        // Back along the direction the damage travelled.
        let want = [
            fguard::clamp(z.atan2(x.hypot(y)).to_degrees(), -45.0, 45.0),
            (-y).atan2(-x).to_degrees(),
        ];
        let look = self.turn_toward(view, want);
        (cmd.forward, cmd.right) = rekey(cmd.forward, cmd.right, yaw, look[1]);
        Some(look)
    }

    /// One tick against the tracked target: turn toward it at a bounded
    /// rate, sights, trigger and footwork into `cmd`. Returns the commanded
    /// (pitch, yaw), or `None` while the reaction delay still runs.
    pub(super) fn engage(
        &mut self,
        view: &BotView,
        e: EnemyView,
        cmd: &mut UserCmd,
    ) -> Option<[f32; 2]> {
        let mut t = self.target.take()?;
        if self.human_aim {
            t.hand.see(&e);
            self.gun_kept.rotate_right(1);
            self.gun_kept[0] = view.gun_offset;
        }
        if t.react > 0 {
            t.react -= 1;
            self.target = Some(t);
            return None;
        }
        t.error = (t.error * self.skill.error_decay).max(self.skill.error_floor);
        if !self.human_aim {
            if t.wobble == 0 {
                let a = (self.rand() % 360) as f32;
                t.dir = [a.to_radians().sin(), a.to_radians().cos()];
                t.wobble = 4 + self.rand_below(5);
            }
            t.wobble -= 1;
        }
        let dist = dist_sq(view.origin, e.origin).sqrt().max(1.0);
        let moving =
            1.0 + (self.skill.error_moving - 1.0) * (view.speed / RUN_SPEED).min(1.0).powi(2);
        let (tp, ty) = aim_angles(view, e.origin);
        let g = view.gun_offset;
        let aim = if self.human_aim {
            let eye = [0, 1, 2].map(|i| {
                view.origin[i] + view.lean_offset[i] + if i == 2 { view.eye_height } else { 0.0 }
            });
            let (pp, py) = aim_angles(view, t.hand.perceived(eye, self.skill.track_lag));
            let miss = t.error * (1.0 + dist / self.skill.error_range) * moving;
            let err_deg = (miss / dist).atan().to_degrees();
            let d = t.hand.drift(&mut self.rng);
            let back = aim::pulled(&self.gun_kept, &self.skill);
            let want = [pp + d[0] * err_deg - back[0], py + d[1] * err_deg - back[1]];
            let now = [yaw_diff(view.view[0], 0.0), view.view[1]];
            let aim = t
                .hand
                .steer(now, want, self.clock, &self.skill, &mut self.rng);
            self.target = Some(t);
            aim
        } else {
            // The target's speed across the line: the aim trails it.
            let to = [0, 1, 2].map(|i| (e.origin[i] - view.origin[i]) / dist);
            let along: f32 = (0..3).map(|i| e.velocity[i] * to[i]).sum();
            let across = (0..3)
                .map(|i| (e.velocity[i] - along * to[i]).powi(2))
                .sum::<f32>()
                .sqrt();
            let miss = (t.error + across * self.skill.track_lag)
                * (1.0 + dist / self.skill.error_range)
                * moving;
            let err_deg = (miss / dist).atan().to_degrees();
            let dir = t.dir;
            self.target = Some(t);
            // The view goes where it puts the gun on the line.
            self.turn_toward(
                view,
                [tp - g[0] + dir[0] * err_deg, ty - g[1] + dir[1] * err_deg],
            )
        };
        // This cmd's round leaves along the view the last one left, not
        // this cmd's turn: the gun's miss of the true chest point from it.
        let off = yaw_diff(view.view[0] + g[0], tp).hypot(yaw_diff(view.view[1] + g[1], ty));
        let cone = (HIT_RADIUS / dist).atan().to_degrees();

        log::trace!(
        target: "vcod_server::bots::engage",
        "BOT org={:?} e={} dist={:.0} off={:.3} cone={:.3} err={:.1} cd={} busy={} ads_frac={} fil={} clip={} view={:?} aim={:?}",
            view.origin,
            e.slot,
            dist,
            off,
            cone,
            self.target.as_ref().map_or(0.0, |t| t.error),
            self.fire_cooldown,
            view.busy_ms,
            view.ads_frac,
            view.friend_in_line,
            view.clip,
            view.view,
            aim
        );
        if view.lmg {
            let ready = self.bipod(view, [tp - g[0], ty], cmd);
            self.trigger(view, dist, off, cone, ready, cmd);
            return Some(aim);
        }
        let ads = view.has_ads
            && if view.sniper {
                dist > SCOPE_MIN_RANGE
            } else {
                dist > self.skill.ads_range
            };
        if ads {
            cmd.buttons |= msg::BUTTON_ADS;
        }
        // A scope or sights still coming up would waste the shot on hip
        // spread; an automatic inside `AUTO_HIP_RANGE` sprays it anyway.
        let rising = view.automatic && dist < AUTO_HIP_RANGE;
        let ready = (!ads || view.ads_frac >= 1.0 || rising) && view.eye_settled;
        self.trigger(view, dist, off, cone, ready, cmd);
        self.footwork(view, dist, ads, cmd);
        self.footwork_left = Some((cmd.forward, cmd.right));
        // A teammate held up behind the bot: step to the give way's spot,
        // fighting on, and hold there.
        if let Some(p) = view.give_way {
            let to = [p[0] - view.origin[0], p[1] - view.origin[1]];
            if to[0].hypot(to[1]) > GIVE_WAY_ARRIVE {
                let d = yaw_diff(to[1].atan2(to[0]).to_degrees(), aim[1]).to_radians();
                (cmd.forward, cmd.right) = super::walk::full_keys(d);
            } else {
                (cmd.forward, cmd.right) = (0, 0);
            }
            self.stand(cmd);
            self.cover.let_go();
        } else if view.friend_in_line
            && let Some(p) = view.sidestep
        {
            // A teammate across the line: step aside, standing and off the
            // sights, until the line clears.
            let toward = (p[1] - view.origin[1])
                .atan2(p[0] - view.origin[0])
                .to_degrees();
            let d = yaw_diff(toward, aim[1]).to_radians();
            (cmd.forward, cmd.right) = super::walk::full_keys(d);
            cmd.buttons &= !msg::BUTTON_ADS;
            self.stand(cmd);
        } else {
            self.cover_engage(view, e, dist, aim[1], cmd);
        }
        Some(aim)
    }

    /// A United Offensive LMG fires only with its bipod down and the sight
    /// fully up (coduo-movement.md 6, 7): the sight button deploys it where
    /// the bot stands, on a mount or prone, and the body holds still. A
    /// deploy the engine refuses, or a target past the yaw cap round the
    /// deploy's facing, lets the button go for a while: the breakdown, then
    /// a fresh deploy facing the target. A target past the deploy's pitch
    /// clamp rests the button too, so the pistol comes out: the pinned view
    /// fires under the line. Whether the trigger may go down.
    fn bipod(&mut self, view: &BotView, want: [f32; 2], cmd: &mut UserCmd) -> bool {
        self.lmg_linger = LMG_LINGER_TICKS;
        cmd.forward = 0;
        cmd.right = 0;
        // A pistol draw under way: the sight would hold the LMG out.
        if self.lmg_rest > 0 || self.switch_to.is_some() {
            return false;
        }
        // Laid down where a standing box starts solid, the body never rose
        // again: the deploy is refused up front.
        if !view.deployed && Self::no_rise(view) {
            self.lmg_rest = LMG_REST_TICKS;
            return false;
        }
        if yaw_diff(want[0], view.lmg_pitch_from).abs() > LMG_PITCH_DEG
            || (view.deployed && yaw_diff(want[1], view.deploy_yaw).abs() > LMG_ARC_DEG)
        {
            self.lmg_rest = LMG_REST_TICKS;
            return false;
        }
        self.lmg_tries = if view.deployed { 0 } else { self.lmg_tries + 1 };
        if self.lmg_tries > LMG_TRY_TICKS {
            self.lmg_tries = 0;
            self.lmg_rest = LMG_REST_TICKS;
            return false;
        }
        cmd.buttons |= msg::BUTTON_ADS;
        view.deployed && view.ads_frac >= LMG_READY_FRAC
    }

    /// The (pitch, yaw) one tick's turn takes the view to on its way to
    /// `want`, at most `turn_deg` along the straight line between them.
    pub(super) fn turn_toward(&self, view: &BotView, want: [f32; 2]) -> [f32; 2] {
        let cur = [yaw_diff(view.view[0], 0.0), view.view[1]];
        let d = [yaw_diff(want[0], cur[0]), yaw_diff(want[1], cur[1])];
        let len = d[0].hypot(d[1]);
        let k = if len > self.skill.turn_deg {
            self.skill.turn_deg / len
        } else {
            1.0
        };
        [
            fguard::clamp(cur[0] + d[0] * k, -PITCH_MOST, PITCH_MOST),
            cur[1] + d[1] * k,
        ]
    }

    /// Ticks the trigger stays up past a burst or a tap's spacing
    /// ([`Skill::fire_pause`]); no draw where the level has none.
    fn fire_pause(&mut self) -> u32 {
        match self.skill.fire_pause {
            (least, 0) => least,
            (least, spread) => least + self.rand_below(spread),
        }
    }

    /// Semi-autos tap, at least `fire_time_ms` apart (combat doc 1.4); automatics
    /// hold the bit for a burst, shorter at range.
    /// Inside the cone the trigger goes down; past it, with a chance that
    /// falls to none at the weapon's reach ([`REACH_AUTO`]), so a settling
    /// aim fires before it has settled.
    fn trigger(
        &mut self,
        view: &BotView,
        dist: f32,
        off: f32,
        cone: f32,
        ready: bool,
        cmd: &mut UserCmd,
    ) {
        if view.clip == 0 || view.friend_in_line || Self::launcher_in_hand(view) {
            self.burst_ticks = 0;
            return;
        }

        let reach = if view.automatic {
            REACH_AUTO
        } else if view.fire_time_ms >= BOLT_MS {
            REACH_BOLT
        } else {
            REACH_SEMI
        };
        if view.automatic && self.burst_ticks > 0 {
            // A burst rides out recoil and wobble, but not a lost line.
            if off <= cone * reach {
                cmd.buttons |= msg::BUTTON_ATTACK;
                self.burst_ticks -= 1;
            } else {
                self.burst_ticks = 0;
            }
            if self.burst_ticks == 0 {
                self.fire_cooldown = 3 + self.rand_below(4) + self.fire_pause();
            }
            return;
        }
        if self.fire_cooldown > 0 || view.busy_ms != 0 || !ready || off >= cone * reach {
            return;
        }
        if off > cone {
            let chance = (reach - off / cone) / (reach - 1.0);
            if (self.rand_below(1000) as f32) >= chance * 1000.0 {
                return;
            }
        }
        cmd.buttons |= msg::BUTTON_ATTACK;
        if view.automatic {
            let long = dist > 800.0;
            self.burst_ticks = if long { 1 } else { 2 } + self.rand_below(if long { 3 } else { 6 });
        } else {
            let fire = if view.fire_time_ms > 0 {
                view.fire_time_ms
            } else {
                200
            };
            // Rounded up, and never under two ticks: the bit has to come up
            // between taps for the next to read as a press.
            let ticks = ((fire + FRAME_MS - 1) / FRAME_MS).max(2) as u32;
            self.fire_cooldown = ticks + self.rand_below(3) + self.fire_pause();
        }
    }

    /// Strafe in spells and crouch now and then while engaging; close in
    /// only past the weapon's working range. On the sights a spell moves
    /// only with [`Skill::footwork`]'s chance: a slow strafe, or with a bolt
    /// rifle inside [`BACK_OFF_RANGE`] a step back; at range it may lie
    /// down instead. A scope holds still. Off ([`Bot::footwork`]), sighted
    /// shots always stand still, since moving widens the error.
    pub(super) fn footwork(&mut self, view: &BotView, dist: f32, ads: bool, cmd: &mut UserCmd) {
        if self.strafe_ticks == 0 {
            self.strafe = if self.rand() % 2 == 0 { 127 } else { -127 };
            self.strafe_ticks = 8 + self.rand_below(16);
            let roll = self.rand_below(1000) as f32 / 1000.0;
            self.shuffle = self.footwork && roll < self.skill.footwork;
            if self.shuffle
                && self.prone_ticks == 0
                && dist > PRONE_RANGE
                && roll < self.skill.footwork / 4.0
            {
                self.prone_ticks = 40 + self.rand_below(40);
            } else if self.crouch_ticks == 0
                && self.prone_ticks == 0
                && self.rand_below(if view.sniper { 2 } else { 4 }) == 0
            {
                self.crouch_ticks = 20 + self.rand_below(30);
            }
        } else {
            self.strafe_ticks -= 1;
        }
        let range = if view.sniper {
            f32::INFINITY
        } else if view.automatic {
            350.0
        } else {
            700.0
        };
        let bolt = !view.automatic && view.fire_time_ms >= BOLT_MS;
        self.footwork_side = if ads { self.strafe / 2 } else { self.strafe };
        cmd.forward = if dist > range {
            127
        } else if self.shuffle && bolt && dist < BACK_OFF_RANGE {
            -127
        } else {
            0
        };
        cmd.right = if !ads {
            self.strafe
        } else if self.shuffle && !view.sniper {
            self.strafe / 2
        } else {
            0
        };
        if self.prone_ticks > 0 && dist < PRONE_RANGE * 0.75 {
            self.prone_ticks = 0;
        }
        if self.prone_ticks > 0 {
            self.prone_ticks -= 1;
            // Held like the crouch, with `upmove` -127 (protocol doc,
            // "Usercmd input bits"); a prone body fires from where it lies.
            cmd.wbuttons |= msg::WBUTTON_PRONE;
            cmd.up = -127;
            cmd.forward = 0;
            cmd.right = 0;
        } else if self.crouch_ticks > 0 {
            self.crouch_ticks -= 1;
            // The stance is a held level; retail sends `upmove` -127 with it
            // (protocol doc, "Usercmd input bits").
            cmd.wbuttons |= msg::WBUTTON_CROUCH;
            cmd.up = -127;
        }
    }

    /// The view yaw the last think's keys run along when they are the
    /// footwork's own and move a body on the ground off a ladder: the
    /// ticks [`turn_off_drop`] feels.
    pub(crate) fn footwork_yaw(&self) -> Option<f32> {
        self.footwork_yaw
    }

    /// The footwork's spell keeps the strafe [`turn_off_drop`] turned to.
    pub(crate) fn footwork_turned(&mut self, right: i8) {
        if right != 0 {
            self.strafe = if right > 0 { 127 } else { -127 };
        }
    }

    /// The strafe of the footwork's spell, 127 or -127, halved on the
    /// sights as the footwork's own sighted strafe is.
    pub(crate) fn footwork_strafe(&self) -> i8 {
        self.footwork_side
    }
}

/// The footwork's keys `(forward, right)` at view `yaw`, turned off a
/// drop: `clear` says whether a flat unit heading is free of one. The keys
/// stand if their own heading is clear; else the strafe turns the other
/// way, then the close-in or back-off alone, then a strafe alone either
/// way (`side` when the keys hold none). With none clear the body stands.
/// A body moving over [`BRAKE_PACE`] more than an octant off the keys'
/// heading, at a drop along its `velocity`, brakes instead, the keys
/// against it. The keys' heading probes on every such tick, and so does
/// the velocity's on every tick the body drifts over [`BRAKE_PACE`] more
/// than an octant off it; the other tries probe only at a drop. Closing in
/// or strafing at an enemy below, bots ran off mp_ship's decks away from
/// its ladder heads.
pub(crate) fn turn_off_drop(
    yaw: f32,
    (forward, right): (i8, i8),
    side: i8,
    [vx, vy]: [f32; 2],
    mut clear: impl FnMut([f32; 2]) -> bool,
) -> (i8, i8) {
    let pace = vx.hypot(vy);
    let going = vy.atan2(vx).to_degrees();
    let off = yaw_diff(going, key_heading(yaw, forward, right)).abs() > 45.0;
    if pace > BRAKE_PACE && off && !clear([vx / pace, vy / pace]) {
        return super::walk::full_keys(yaw_diff(going + 180.0, yaw).to_radians());
    }
    let side = if right != 0 { right } else { side };
    let tries = [
        (forward, right),
        (forward, -right),
        (forward, 0),
        (0, side),
        (0, -side),
    ];
    for (i, &keys) in tries.iter().enumerate() {
        if keys == (0, 0) || tries[..i].contains(&keys) {
            continue;
        }
        let h = key_heading(yaw, keys.0, keys.1).to_radians();
        if clear([h.cos(), h.sin()]) {
            return keys;
        }
    }
    (0, 0)
}

/// The keys against the `velocity` of a body whose own momentum takes it at
/// a drop: over [`BRAKE_PACE`] faster than its keys `(forward, right)` ask
/// for under view `yaw`, full ones the pace `run`, or that much on a way
/// more than an octant off theirs, and the way it coasts not `clear`, a flat
/// unit heading and how far along it to look. `None` leaves the keys. Let go
/// at 190 units/s a body coasts some 20 units: bots that stopped or turned
/// on a node by a lip, stood to shoot or put a frag away there slid over it.
pub(crate) fn brake_at_drop(
    yaw: f32,
    (forward, right): (i8, i8),
    [vx, vy]: [f32; 2],
    run: f32,
    clear: impl FnOnce([f32; 2], f32) -> bool,
) -> Option<(i8, i8)> {
    let pace = vx.hypot(vy);
    let going = vy.atan2(vx).to_degrees();
    let key = f32::from(forward.unsigned_abs().max(right.unsigned_abs()));
    let along = yaw_diff(going, key_heading(yaw, forward, right)).abs() <= 45.0;
    let asked = if along { key / 127.0 * run } else { 0.0 };
    if pace - asked <= BRAKE_PACE || clear([vx / pace, vy / pace], pace * COAST + COAST_LIP) {
        return None;
    }
    Some(super::walk::full_keys(
        yaw_diff(going + 180.0, yaw).to_radians(),
    ))
}

/// How far a body coasts, seconds of its pace: friction takes 27 percent of
/// it a tick.
const COAST: f32 = 0.12;

/// How far past where it comes to rest [`brake_at_drop`] looks, units.
const COAST_LIP: f32 = 8.0;

/// The world heading in degrees that `forward` and `right` move a body
/// whose view is at `yaw`.
fn key_heading(yaw: f32, forward: i8, right: i8) -> f32 {
    let (s, c) = yaw.to_radians().sin_cos();
    let (f, r) = (f32::from(forward), f32::from(right));
    // `right` moves along (sin, -cos) of the yaw (`AngleVectors`).
    (f * s - r * c).atan2(f * c + r * s).to_degrees()
}

/// The last keys, whatever set them (footwork, cover, a give way, retreat,
/// flight, a duck, a frag's dodge), turned to `yaw`, by a ladder's head
/// with a drop that hurts ([`BotView::brink`]): keys toward the drop, or any
/// but keys against a drift toward it, stand still without a jump, and a
/// body moving at it over
/// [`BRAKE_PACE`] brakes, the keys against its velocity. On mp_ship's deck
/// by the ladder heads at x 3354 every one of those ran bots off into the
/// shaft, 296 to the floor; keys only let go at the lip slid a run off it.
pub(super) fn keep_off_brink(view: &BotView, yaw: f32, cmd: &mut UserCmd) {
    if !view.brink.contains(&true) {
        return;
    }
    // The octants either side of a heading: a step 26 degrees off one runs
    // off its drop too.
    let toward = |heading: f32| {
        let at = heading.rem_euclid(360.0) / 45.0;
        view.brink[at.floor() as usize % 8] || view.brink[at.ceil() as usize % 8]
    };
    let [vx, vy, _] = view.velocity;
    let pace = vx.hypot(vy);
    let going = vy.atan2(vx).to_degrees();
    if pace > BRAKE_PACE && toward(going) {
        let d = yaw_diff(going + 180.0, yaw).to_radians();
        (cmd.forward, cmd.right) = super::walk::full_keys(d);
        cmd.up = cmd.up.min(0);
        return;
    }
    if cmd.forward == 0 && cmd.right == 0 {
        return;
    }
    let keyed = key_heading(yaw, cmd.forward, cmd.right);
    let against = yaw_diff(keyed, going).abs() > 90.0;
    if toward(keyed) || (pace > 1.0 && toward(going) && !against) {
        cmd.forward = 0;
        cmd.right = 0;
        cmd.up = cmd.up.min(0);
    }
}

/// Over this horizontal pace (units/s) a body heading for a brink brakes
/// rather than coasts: a 50 ms frame's friction takes 27.5 off a body
/// under `PM_STOPSPEED`, so one at 40 comes to rest within 3 units.
const BRAKE_PACE: f32 = 40.0;

/// The pistol comes out against an enemy this close with the primary dry.
const PISTOL_RANGE: f32 = 500.0;
/// Ticks with no enemy in sight before the pistol goes back.
const HOLSTER_TICKS: u32 = 40;
/// A scope inside this is a liability: the zoomed view cannot track a
/// target this close, so the shot goes from the hip.
const SCOPE_MIN_RANGE: f32 = 200.0;

/// In sight this long with no round fired, an enemy is left out of the
/// view for [`IGNORE_TICKS`] ([`Bot::count_futile`]).
pub(super) const FUTILE_TICKS: u32 = 200;
/// How long an enemy given up on stays out of the view.
pub(super) const IGNORE_TICKS: u32 = 600;
/// An LMG's deploy that has not taken this many ticks after the press was
/// refused (a wall ahead, no room to go prone).
const LMG_TRY_TICKS: u32 = 10;
/// Ticks the button rests after a refused deploy before the next try.
const LMG_REST_TICKS: u32 = 40;
/// Ticks the bipod stays down once the target is gone.
const LMG_LINGER_TICKS: u32 = 60;
/// The shot waits on the sight this far up (coduo-movement.md 6).
const LMG_READY_FRAC: f32 = 0.99;
/// A target more than this far round the deploy's facing is past
/// `bg_lmg_yawcap`'s 55 degrees, near enough.
const LMG_ARC_DEG: f32 = 50.0;
/// The pitch clamp of a deployed LMG's view, either way of
/// `proneTorsoPitch` (`PM_UpdateViewAngles`, coduo-movement.md 7;
/// [`BotView::lmg_pitch_from`]).
const LMG_PITCH_DEG: f32 = 45.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::tests::*;
    use crate::bots::walk::QUIET_RELOAD_TICKS;
    use vcod_common::net::msg::{BUTTON_ADS, BUTTON_ATTACK, WBUTTON_PRONE, WBUTTON_RELOAD};
    use vcod_common::pmove::SPEED_RUN;

    /// Teammates who lose one target on the same tick let go of it on ticks
    /// of their own, each within its hold's bounds.
    #[test]
    fn teammates_let_go_of_one_lost_target_on_their_own_ticks() {
        let let_go = |slot: usize| {
            let (mut bot, mut v) = engaged(1);
            bot.slot = slot;
            bot.track(&v);
            assert_eq!(bot.target_slot(), Some(3));
            v.enemy = None;
            let forget = bot.skill.forget_ticks;
            let tick = (1..=forget + 1)
                .find(|_| {
                    bot.track(&v);
                    bot.target_slot().is_none()
                })
                .expect("the target was held past forget_ticks");
            assert!(tick > forget / 5, "slot {slot} let go after {tick} ticks");
            tick
        };
        assert_ne!(let_go(1), let_go(2));
    }

    /// A lost target is held from a fifth of `forget_ticks` to all of it,
    /// every tick count in between drawn.
    #[test]
    fn a_lost_targets_hold_stays_within_its_bounds() {
        for forget in [0, 16, 20, 30, 40] {
            let holds: std::collections::BTreeSet<u32> = (0..64)
                .flat_map(|slot| (0..256).map(move |clock| lost_hold(slot, clock, forget)))
                .collect();
            let want: std::collections::BTreeSet<u32> = (forget / 5..=forget).collect();
            assert_eq!(holds, want, "forget_ticks {forget}");
        }
    }

    /// The sight button stays down through a rechamber: 1.1 keeps the
    /// scope up through it, and 1.5 and UO lower it for the bolt and raise
    /// it again on the held button (cod15-movement.md 6), as a player's.
    /// No round leaves while the sight comes back up.
    #[test]
    fn a_scoped_bot_holds_the_sight_through_a_rechamber() {
        let (mut bot, mut v) = engaged(3);
        v.sniper = true;
        v.enemy.as_mut().unwrap().origin = [1000.0, 0.0, 64.0];
        for (busy, frac) in [(0, 1.0), (900, 1.0), (500, 0.0), (0, 0.4)] {
            v.busy_ms = busy;
            v.ads_frac = frac;
            let cmd = bot.think(&v);
            assert_ne!(cmd.buttons & BUTTON_ADS, 0, "sight let go at busy {busy}");
            if frac < 1.0 {
                assert_eq!(
                    cmd.buttons & BUTTON_ATTACK,
                    0,
                    "fired with the sight at {frac}"
                );
            }
        }
    }

    /// A scoped bot puts the swayed gun on the target, not the view, and
    /// fires on the view its last cmd left, which the round leaves along
    /// (combat doc 15.1). The old aim took the whole offset back at once;
    /// the hand takes `recoil_share` of it, `recoil_ticks` late, and fires
    /// once that brings the gun inside the cone.
    #[test]
    fn a_scoped_bot_aims_the_swayed_gun() {
        for human in [false, true] {
            let (mut bot, mut v) = engaged(3);
            bot.human_aim = human;
            bot.skill.error_start = 0.0;
            bot.skill.error_floor = 0.0;
            v.sniper = true;
            v.fire_time_ms = 1300;
            v.ads_frac = 1.0;
            v.enemy.as_mut().unwrap().origin = [1000.0, 0.0, 64.0];
            let (tp, ty) = aim_angles(&v, [1000.0, 0.0, 64.0]);
            v.gun_offset = [1.0, -1.2];
            // The view on the chest: the gun is off it past a bolt rifle's
            // reach, so no shot.
            v.view = [tp, ty, 0.0];
            let mut fired = None;
            for tick in 0..20 {
                let cmd = bot.think(&v);
                if cmd.buttons & BUTTON_ATTACK != 0 {
                    fired = Some((tick, v.view));
                    break;
                }
                let a = cmd.angles.map(|a| a as f32 / ANGLE2SHORT);
                v.view = [a[0], a[1], 0.0];
            }
            let (tick, at) = fired.expect("never fired");
            let miss = yaw_diff(at[0] + 1.0, tp).hypot(yaw_diff(at[1] - 1.2, ty));
            if human {
                assert!(
                    tick > bot.skill.recoil_ticks as usize,
                    "fired on tick {tick}"
                );
                let cone = (HIT_RADIUS / 1000.0).atan().to_degrees();
                assert!(miss < cone, "the gun missed the chest by {miss} degrees");
                assert!(miss > 0.1, "took the whole offset back: {miss}");
            } else {
                assert!(tick > 0, "fired with the gun off the chest");
                assert!(miss < 0.01, "the gun missed the chest by {miss} degrees");
            }
        }
    }

    /// An LMG bot holds the sight button to deploy, keeps its feet still,
    /// and fires only once the bipod is down and the sight up; a deploy
    /// the engine refuses lets the button go for a rest.
    #[test]
    fn an_lmg_bot_deploys_its_bipod_before_it_fires() {
        let (mut bot, mut v) = engaged(3);
        v.lmg = true;
        v.automatic = true;
        v.enemy.as_mut().unwrap().origin = [800.0, 0.0, 60.0];
        let cmd = bot.think(&v);
        assert_ne!(cmd.buttons & BUTTON_ADS, 0, "the press deploys");
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "no shot off the bipod");
        assert_eq!((cmd.forward, cmd.right), (0, 0));
        v.deployed = true;
        v.ads_frac = 1.0;
        let fired = (0..20).any(|_| {
            let cmd = bot.think(&v);
            // The sim takes the view where the cmd points it.
            let a = cmd.angles.map(|a| a as f32 / ANGLE2SHORT);
            v.view = [a[0], a[1], 0.0];
            cmd.buttons & BUTTON_ATTACK != 0
        });
        assert!(fired, "a deployed LMG fires");
        // Refused: the button rests, then tries again.
        v.deployed = false;
        v.ads_frac = 0.0;
        let held: Vec<bool> = (0..LMG_TRY_TICKS + 3)
            .map(|_| bot.think(&v).buttons & BUTTON_ADS != 0)
            .collect();
        assert!(held[0] && !*held.last().unwrap(), "{held:?}");
    }

    /// A standing LMG bot whose standing box starts solid where it stands
    /// presses no deploy: laid down there, it could not rise again. One already deployed keeps the button.
    #[test]
    fn an_lmg_bot_does_not_deploy_where_it_could_not_stand_again() {
        let (mut bot, mut v) = engaged(3);
        v.lmg = true;
        v.automatic = true;
        v.enemy.as_mut().unwrap().origin = [800.0, 0.0, 60.0];
        v.stand_room = false;
        for _ in 0..LMG_TRY_TICKS + 3 {
            let cmd = bot.think(&v);
            assert_eq!(
                cmd.buttons & BUTTON_ADS,
                0,
                "no deploy without room to rise"
            );
            assert_eq!(cmd.wbuttons & WBUTTON_PRONE, 0);
        }
        v.deployed = true;
        v.ads_frac = 1.0;
        bot.lmg_rest = 0;
        assert_ne!(
            bot.think(&v).buttons & BUTTON_ADS,
            0,
            "a deployed bipod stays down"
        );
    }

    /// A target that left the yaw cap round the deploy's facing breaks the
    /// bipod down, for a fresh deploy facing it.
    #[test]
    fn an_lmg_target_past_the_yaw_cap_breaks_the_bipod_down() {
        let (mut bot, mut v) = engaged(3);
        v.lmg = true;
        v.deployed = true;
        v.ads_frac = 1.0;
        v.deploy_yaw = -90.0;
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & (BUTTON_ADS | BUTTON_ATTACK), 0);
    }

    /// A target past the deployed view's pitch clamp breaks the bipod down
    /// rather than firing from the pinned view under the line: on mp_foy
    /// (bas, seed 21) a planter in the allied charge room emptied an MG34
    /// at a defender 53 degrees up through the hole over it, every round
    /// into the lip.
    #[test]
    fn an_lmg_target_past_the_pitch_clamp_breaks_the_bipod_down() {
        let (mut bot, mut v) = engaged(3);
        v.lmg = true;
        v.automatic = true;
        v.deployed = true;
        v.ads_frac = 1.0;
        v.enemy.as_mut().unwrap().origin = [150.0, 0.0, 324.0];
        for _ in 0..20 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.buttons & (BUTTON_ADS | BUTTON_ATTACK), 0);
            // The clamp pins the view 45 up.
            let a = cmd.angles.map(|a| a as f32 / ANGLE2SHORT);
            v.view = [a[0].max(-45.0), a[1], 0.0];
        }
    }

    /// The clamp measures from `proneTorsoPitch`, not level: prone on a
    /// slope rising toward him, a target 53 degrees up lies 33 off the
    /// torso and is fired at; laid down a slope, one 35 up lies 55 off and
    /// breaks the bipod down (coduo-movement.md 7).
    #[test]
    fn an_lmg_pitch_clamp_measures_from_the_prone_torso() {
        let fire = |torso: f32, z: f32| {
            let (mut bot, mut v) = engaged(3);
            v.lmg = true;
            v.automatic = true;
            v.deployed = true;
            v.ads_frac = 1.0;
            v.lmg_pitch_from = torso;
            v.enemy.as_mut().unwrap().origin = [150.0, 0.0, z];
            (0..20).any(|_| {
                let cmd = bot.think(&v);
                let a = cmd.angles.map(|a| a as f32 / ANGLE2SHORT);
                v.view = [fguard::clamp(a[0], torso - 45.0, torso + 45.0), a[1], 0.0];
                cmd.buttons & BUTTON_ATTACK != 0
            })
        };
        assert!(fire(-20.0, 324.0));
        assert!(!fire(0.0, 324.0));
        assert!(!fire(20.0, 229.0));
        assert!(fire(0.0, 229.0));
    }

    #[test]
    fn a_new_target_holds_fire_through_the_reaction_delay() {
        let (_, v) = engaged(7);
        let mut bot = Bot::new("allies", true, 7);
        // Settled aim from the start: without the delay the first tick fires.
        bot.skill.error_start = bot.skill.error_floor;
        let react = bot.skill.reaction_min as usize;
        for tick in 0..react {
            let cmd = bot.think(&v);
            assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired on tick {tick}");
        }
        let fired = (0..40).any(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0);
        assert!(fired, "never fired once the delay ran out");
        // A switch to another enemy restarts the delay.
        let e = v.enemy.unwrap();
        let mut other = v;
        other.enemy = Some(EnemyView { slot: 4, ..e });
        bot.fire_cooldown = 0;
        bot.burst_ticks = 0;
        for tick in 0..react {
            let cmd = bot.think(&other);
            assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired on tick {tick}");
        }
    }

    /// Back to a target it let go of, the bot keeps most of its settled
    /// aim and a third of the delay; onto one who just hit it, half the
    /// delay and three quarters of the first error.
    #[test]
    fn a_known_target_is_taken_again_quicker() {
        let (mut bot, v) = engaged(7);
        bot.skill.reaction_min = 9;
        let e = v.enemy.unwrap();
        bot.track(&v);
        bot.target.as_mut().unwrap().error = bot.skill.error_floor;
        let mut other = engaged(7).1;
        other.enemy = Some(EnemyView { slot: 4, ..e });
        bot.track(&other);
        let t = bot.target.as_ref().unwrap();
        assert_eq!((t.slot, t.react, t.error), (4, 9, bot.skill.error_start));
        bot.track(&v);
        let t = bot.target.as_ref().unwrap();
        assert_eq!((t.slot, t.react), (3, 3));
        assert_eq!(t.error, bot.skill.error_floor * REACQUIRE_ERROR);

        let (mut bot, mut v) = engaged(7);
        bot.skill.reaction_min = 9;
        v.hurt = Some(Hurt {
            slot: 3,
            ago_ms: 50,
            dir: [0.0, 1.0, 0.0],
        });
        bot.track(&v);
        let t = bot.target.as_ref().unwrap();
        assert_eq!(t.react, 4);
        assert_eq!(t.error, bot.skill.error_start * HIT_BY_ERROR);
    }

    /// The eyes' `held` counts the thinks since the target started, only
    /// with the switch part on: a new target starts it again.
    #[test]
    fn the_switch_holds_from_the_target_s_start() {
        use crate::bots::eyes::{Part, Parts};
        let (mut bot, v) = engaged(7);
        bot.eyes = true;
        let held =
            |bot: &Bot| crate::bots::Eyes::of(Some(bot), 0, 0, [0.0; 3]).and_then(|e| e.held);
        assert_eq!(held(&bot), None, "no target");
        bot.track(&v);
        bot.clock += 40;
        assert_eq!(held(&bot), Some(40));
        let mut other = v.clone();
        other.enemy = Some(EnemyView {
            slot: 4,
            ..v.enemy.unwrap()
        });
        bot.track(&other);
        assert_eq!(held(&bot), Some(0));
        bot.eyes_parts = Parts::default().with([None, None, None, None, None, Some(false)]);
        assert!(!bot.sees(Part::Switch));
        assert_eq!(held(&bot), None, "switch off");
    }

    /// A target seen by its eye alone ([`EnemyView::slow`] 4) stretches
    /// the full delay by 4 ticks, before the third a known target takes
    /// and the half the attacker does.
    #[test]
    fn an_eye_only_target_reacts_four_ticks_later() {
        let react = |slow: u8, again: bool, hurt: bool| {
            let (mut bot, mut v) = engaged(7);
            bot.skill.reaction_min = 9;
            if again {
                bot.track(&v);
                let mut other = v.clone();
                other.enemy = Some(EnemyView {
                    slot: 4,
                    ..v.enemy.unwrap()
                });
                bot.track(&other);
            }
            if hurt {
                v.hurt = Some(Hurt {
                    slot: 3,
                    ago_ms: 50,
                    dir: [0.0, 1.0, 0.0],
                });
            }
            v.enemy = Some(EnemyView {
                slow,
                ..v.enemy.unwrap()
            });
            bot.track(&v);
            bot.target.as_ref().unwrap().react
        };
        assert_eq!((react(0, false, false), react(4, false, false)), (9, 13));
        assert_eq!((react(0, true, false), react(4, true, false)), (3, 4));
        assert_eq!((react(0, false, true), react(4, false, true)), (4, 6));
    }

    /// Shot from behind by nobody in sight, the bot comes round toward
    /// where the round came from at its turn rate.
    #[test]
    fn a_hit_from_out_of_sight_turns_the_view_toward_it() {
        let (mut bot, mut v) = engaged(3);
        v.enemy = None;
        v.view = [0.0, 0.0, 0.0];
        // From an attacker at -x toward the body.
        v.hurt = Some(Hurt {
            slot: 5,
            ago_ms: 50,
            dir: [1.0, 0.0, 0.0],
        });
        let mut yaw = 0.0f32;
        for _ in 0..20 {
            v.view = [0.0, yaw, 0.0];
            let next = bot.think(&v).angles[1] as f32 / ANGLE2SHORT;
            assert!(yaw_diff(next, yaw).abs() <= bot.skill.turn_deg + 0.01);
            yaw = next;
        }
        assert!(yaw_diff(180.0, yaw).abs() < 1.0, "never came round: {yaw}");
        // Past the look window the hit no longer steers.
        v.hurt.as_mut().unwrap().ago_ms = HURT_LOOK_MS;
        let mut cmd = NULL_USERCMD;
        assert!(bot.face_hurt(&v, &mut cmd, 0.0).is_none());
    }

    /// A flick turns `turn_deg` a tick on the mean and 1.875 times that
    /// at its peak (the drift moves the want a little besides).
    #[test]
    fn the_view_turns_a_bounded_step_per_tick() {
        let (mut bot, mut v) = engaged(3);
        // The enemy is behind: yaw 180 from a view at 0.
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [-500.0, 0.0, 124.0],
            eye: [-500.0, 0.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        let step = 1.875 * bot.skill.turn_deg + 1.0;
        let mut yaw = 0.0f32;
        for _ in 0..30 {
            v.view = [0.0, yaw, 0.0];
            let cmd = bot.think(&v);
            let next = cmd.angles[1] as f32 / ANGLE2SHORT;
            assert!(
                yaw_diff(next, yaw).abs() <= step + 0.01,
                "turned {} in one tick",
                yaw_diff(next, yaw)
            );
            yaw = next;
        }
        assert!(yaw_diff(180.0, yaw).abs() < 5.0, "never came round: {yaw}");
    }

    /// A crouched bot's round leaves 40 over its feet, not 60: aimed off
    /// the standing eye, a crouched sniper put every round 20 units low at
    /// 900 and hit legs and low walls.
    #[test]
    fn a_crouched_bot_aims_from_its_own_eye() {
        let mut v = view();
        v.eye_height = vcod_common::pmove::VIEW_CROUCH;
        let level = [0.0, 900.0, 64.0 + vcod_common::pmove::VIEW_CROUCH];
        let (pitch, yaw) = aim_angles(&v, level);
        assert!(pitch.abs() < 0.01, "level with the crouched eye: {pitch}");
        assert!((yaw - 90.0).abs() < 0.01);
        // The chest follows the enemy's stance too.
        assert_eq!(chest([0.0; 3], vcod_common::pmove::VIEW_STAND)[2], 40.0);
        assert!(chest([0.0; 3], vcod_common::pmove::VIEW_CROUCH)[2] < 30.0);
    }

    #[test]
    fn the_aim_error_shrinks_on_a_held_target() {
        let (mut bot, v) = engaged(5);
        bot.think(&v);
        let first = bot.target.as_ref().unwrap().error;
        for _ in 0..40 {
            bot.think(&v);
        }
        let later = bot.target.as_ref().unwrap().error;
        assert!(later < first / 4.0, "{first} -> {later}");
        assert_eq!(later, bot.skill.error_floor);
    }

    #[test]
    fn an_automatic_holds_the_trigger_and_a_semi_auto_taps() {
        let (mut bot, mut v) = engaged(9);
        v.automatic = true;
        let held: Vec<bool> = (0..40)
            .map(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0)
            .collect();
        assert!(
            held.windows(2).any(|w| w[0] && w[1]),
            "an automatic never held across two ticks"
        );

        let (mut bot, v) = engaged(9);
        let mut last = None;
        let mut count = 0;
        let gap = (v.fire_time_ms / FRAME_MS).max(2);
        for tick in 0..60 {
            if bot.think(&v).buttons & BUTTON_ATTACK != 0 {
                if let Some(l) = last {
                    assert!(tick - l >= gap, "taps {l} and {tick} too close");
                }
                last = Some(tick);
                count += 1;
            }
        }
        assert!(count >= 3, "a semi-auto tapped {count} times in 3 s");
    }

    /// Easy lets the trigger up past a semi-auto's tap spacing; normal
    /// taps again as soon as it allows.
    #[test]
    fn an_easy_bot_lets_the_trigger_up_between_taps() {
        let least_gap = |level: u8| {
            let (mut bot, v) = engaged(9);
            bot.skill.fire_pause = Skill::level(level).fire_pause;
            let taps: Vec<u32> = (0..200u32)
                .filter(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0)
                .collect();
            assert!(taps.len() >= 3, "level {level} tapped {}", taps.len());
            taps.windows(2).map(|w| w[1] - w[0]).min().unwrap()
        };
        let spacing = (engaged(9).1.fire_time_ms / FRAME_MS).max(2) as u32;
        assert!(least_gap(0) >= spacing + 4, "{}", least_gap(0));
        assert!(least_gap(1) < spacing + 4, "{}", least_gap(1));
    }

    #[test]
    fn a_teammate_across_the_line_holds_fire() {
        use glam::Vec3;
        let body = (Vec3::new(40.0, -15.0, 0.0), Vec3::new(70.0, 15.0, 70.0));
        let (eye, chest) = (Vec3::new(0.0, 0.0, 60.0), Vec3::new(100.0, 0.0, 40.0));
        assert!(friend_in_line(eye, chest, &[body]));
        // Beside the line by more than the margin, or behind the target.
        let beside = (body.0 + Vec3::Y * 40.0, body.1 + Vec3::Y * 40.0);
        let behind = (body.0 + Vec3::X * 100.0, body.1 + Vec3::X * 100.0);
        assert!(!friend_in_line(eye, chest, &[beside, behind]));

        for automatic in [false, true] {
            let (mut bot, mut v) = engaged(9);
            v.automatic = automatic;
            v.friend_in_line = true;
            for tick in 0..40 {
                let cmd = bot.think(&v);
                assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired on tick {tick}");
            }
            v.friend_in_line = false;
            assert!((0..40).any(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0));
        }
    }

    /// Blocked by a teammate with a clear spot to the left (+y, the enemy
    /// down +x): the bot holds fire and walks there off its sights, every
    /// tick, instead of strafing at random.
    #[test]
    fn a_blocked_bot_steps_aside_to_clear_the_line() {
        for seed in [3, 9, 21] {
            let (mut bot, mut v) = engaged(seed);
            v.enemy = Some(EnemyView {
                slot: 3,
                origin: [900.0, 0.0, 124.0],
                eye: [900.0, 0.0, 124.0],
                velocity: [0.0; 3],
                slow: 0,
                beside: 0,
            });
            v.friend_in_line = true;
            v.sidestep = Some([0.0, 64.0, 64.0]);
            for tick in 0..30 {
                let cmd = bot.think(&v);
                assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired on tick {tick}");
                assert_eq!(cmd.buttons & BUTTON_ADS, 0, "sighted on tick {tick}");
                assert!(
                    cmd.right < -100,
                    "seed {seed} tick {tick}: right {}",
                    cmd.right
                );
                assert!(cmd.forward.abs() < 20, "forward {}", cmd.forward);
            }
        }
    }

    /// A spot off the view's diagonal is walked to at full speed: the
    /// larger key at 127, the keys still pointing at the spot.
    #[test]
    fn a_sidestep_off_the_diagonal_runs_at_full_speed() {
        let (mut bot, mut v) = engaged(3);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [900.0, 0.0, 124.0],
            eye: [900.0, 0.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        v.friend_in_line = true;
        v.sidestep = Some([40.0, 64.0, 64.0]);
        for tick in 0..10 {
            let cmd = bot.think(&v);
            assert_eq!(cmd.forward.abs().max(cmd.right.abs()), 127, "tick {tick}");
            let yaw = f32::from(cmd.right)
                .atan2(f32::from(cmd.forward))
                .to_degrees();
            let want = -(64.0f32.atan2(40.0).to_degrees() - v.view[1]);
            assert!((yaw - want).abs() < 6.0, "tick {tick}: {yaw} vs {want}");
        }
    }

    /// A fresh target behind a teammate: the step aside starts through the
    /// reaction delay, at full speed, and the trigger still waits on it.
    #[test]
    fn a_sidestep_starts_through_the_reaction_delay() {
        let (_, mut v) = engaged(7);
        let mut bot = Bot::new("allies", true, 7);
        v.friend_in_line = true;
        v.sidestep = Some([40.0, 64.0, 64.0]);
        let toward = (64.0 - v.origin[1]).atan2(40.0 - v.origin[0]).to_degrees();
        for tick in 0..bot.skill.reaction_min {
            let cmd = bot.think(&v);
            assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired on tick {tick}");
            assert_eq!(cmd.forward.abs().max(cmd.right.abs()), 127, "tick {tick}");
            // The keys' heading off the cmd's own view, counter-clockwise.
            let view = (cmd.angles[1] + v.delta_angles[1]) as f32 / ANGLE2SHORT;
            let keys = -f32::from(cmd.right)
                .atan2(f32::from(cmd.forward))
                .to_degrees();
            let off = yaw_diff(view + keys, toward);
            assert!(off.abs() < 6.0, "tick {tick}: {off} off the spot");
        }
    }

    /// The old aim: a target running across the line widens the miss by
    /// its speed times `track_lag`; one running along the line adds
    /// nothing. The hand trails a crossing target instead: its yaw sits
    /// behind his run by about his speed times `track_lag`.
    #[test]
    fn a_target_crossing_the_line_is_missed_by_more() {
        // Mean (unsigned miss, signed yaw lead) over ticks 10..40, degrees.
        let miss = |velocity: [f32; 3], human: bool| {
            let (mut bot, mut v) = engaged(5);
            bot.human_aim = human;
            bot.skill.error_start = bot.skill.error_floor;
            if human {
                // The drift off, to read the trail alone.
                (bot.skill.error_start, bot.skill.error_floor) = (0.0, 0.0);
            }
            let mut at = [900.0, 0.0, 64.0];
            let (mut sum, mut lead) = (0.0, 0.0);
            for tick in 0..40 {
                // The old aim read only the velocity; the hand sees him move.
                if human {
                    (0..3).for_each(|i| at[i] += velocity[i] * 0.05);
                }
                v.enemy = Some(EnemyView {
                    slot: 3,
                    origin: at,
                    eye: at,
                    velocity,
                    slow: 0,
                    beside: 0,
                });
                let (tp, ty) = aim_angles(&v, at);
                let a = bot.think(&v).angles.map(|a| a as f32 / ANGLE2SHORT);
                v.view = [a[0], a[1], 0.0];
                if tick >= 10 {
                    sum += yaw_diff(a[0], tp).hypot(yaw_diff(a[1], ty));
                    lead += yaw_diff(a[1], ty);
                }
            }
            (sum / 30.0, lead / 30.0)
        };
        let still = miss([0.0; 3], false).0;
        let along = miss([190.0, 0.0, 0.0], false).0;
        let across = miss([0.0, 190.0, 0.0], false).0;
        assert!(along < still * 1.3, "along {along} still {still}");
        assert!(across > still * 1.8, "across {across} still {still}");

        let lag = Skill::default().track_lag;
        let (_, lead) = miss([0.0, 190.0, 0.0], true);
        // At 900 the target runs to +y (yaw up): the aim trails at less.
        let want = -(190.0 * lag / 900.0f32).atan().to_degrees();
        assert!(
            lead < want * 0.5 && lead > want * 2.0,
            "lead {lead} want {want}"
        );
        let (_, lead) = miss([0.0, -190.0, 0.0], true);
        assert!(
            lead > -want * 0.5 && lead < -want * 2.0,
            "lead {lead} want {}",
            -want
        );
    }

    /// Off the cone the trigger may still go down: an automatic sprays at a
    /// line a bolt rifle waits on.
    #[test]
    fn an_automatic_fires_off_the_cone_where_a_bolt_rifle_waits() {
        let fired = |automatic: bool, fire_time_ms: i32| {
            let (mut bot, mut v) = engaged(7);
            bot.skill.error_start = 0.0;
            bot.skill.error_floor = 0.0;
            v.automatic = automatic;
            v.fire_time_ms = fire_time_ms;
            v.ads_frac = 1.0;
            let at = [700.0, 0.0, 64.0];
            v.enemy = Some(EnemyView {
                slot: 3,
                origin: at,
                eye: at,
                velocity: [0.0; 3],
                slow: 0,
                beside: 0,
            });
            let (tp, ty) = aim_angles(&v, at);
            // The gun 2.5 cones off a view held on the chest.
            let cone = (HIT_RADIUS / 700.0).atan().to_degrees();
            v.gun_offset = [0.0, 2.5 * cone];
            v.view = [tp, ty, 0.0];
            (0..40)
                .filter(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0)
                .count()
        };
        assert_eq!(fired(false, 1300), 0, "a bolt rifle fired 2.5 cones off");
        assert!(fired(true, 100) > 0, "an automatic never fired");
    }

    /// The fight's keys are off the path: a body that holds its ground
    /// strafing and firing starts no spell and gives up no edge; once the
    /// walk has the keys again the stall circle counts.
    #[test]
    fn a_fight_on_the_spot_is_no_stall() {
        let (mut bot, mut v) = engaged(9);
        v.waypoint = Some([30.0, 30.0, 64.0]);
        for _ in 0..200 {
            bot.think(&v);
            assert!(bot.engaged());
            assert!(!bot.unsticking());
            assert!(!bot.take_stuck());
        }
        assert!(bot.keys_off());
        v.enemy = None;
        bot.disengage();
        let stuck = (0..40).any(|_| {
            bot.think(&v);
            bot.take_stuck()
        });
        assert!(!bot.keys_off());
        assert!(stuck, "the walk never counted the stall");
    }

    /// Footwork on the sights: a bolt rifle backs off a close target and
    /// lies down at range; off, the body never does either.
    #[test]
    fn footwork_backs_a_bolt_rifle_off_and_lies_down_at_range() {
        let keys = |on: bool, dist: f32| {
            let (mut bot, mut v) = engaged(9);
            bot.footwork = on;
            bot.skill.footwork = 1.0;
            v.fire_time_ms = 1300;
            v.enemy = Some(EnemyView {
                slot: 3,
                origin: [dist, 0.0, 64.0],
                eye: [dist, 0.0, 64.0],
                velocity: [0.0; 3],
                slow: 0,
                beside: 0,
            });
            (0..200).map(|_| bot.think(&v)).collect::<Vec<_>>()
        };
        let prone = |c: &UserCmd| c.wbuttons & msg::WBUTTON_PRONE != 0;
        assert!(
            keys(true, 200.0).iter().any(|c| c.forward < 0),
            "never backed off"
        );
        assert!(keys(false, 200.0).iter().all(|c| c.forward >= 0));
        assert!(keys(true, 1200.0).iter().any(prone), "never lay down");
        assert!(!keys(false, 1200.0).iter().any(prone));
    }

    /// By a ladder's head the footwork steps no way a drop that hurts
    /// lies (`BotView::brink`): mp_ship's shaft beside the heads at x 3354
    /// lies east of the deck, and bots closing in or strafing ran off into
    /// it.
    #[test]
    fn footwork_steps_no_way_a_drop_lies_by_a_ladders_head() {
        let keys = |dist: f32, brink: &[usize]| {
            let (mut bot, mut v) = engaged(9);
            v.enemy = Some(EnemyView {
                slot: 3,
                origin: [dist, 0.0, 64.0],
                eye: [dist, 0.0, 64.0],
                velocity: [0.0; 3],
                slow: 0,
                beside: 0,
            });
            for &o in brink {
                v.brink[o] = true;
            }
            (0..200).map(|_| bot.think(&v)).collect::<Vec<_>>()
        };
        // Past the gun's range the footwork closes in, east at the enemy.
        assert!(
            keys(1200.0, &[]).iter().any(|c| c.forward > 0),
            "never closed in"
        );
        assert!(
            keys(1200.0, &[0]).iter().all(|c| c.forward <= 0),
            "closed in off the head"
        );
        assert!(
            keys(1200.0, &[4]).iter().any(|c| c.forward > 0),
            "held from a drop behind"
        );
        // Inside it, a strafe from the hip, north or south.
        assert!(
            keys(200.0, &[]).iter().any(|c| c.right != 0),
            "never strafed"
        );
        assert!(
            keys(200.0, &[2, 6]).iter().all(|c| c.right == 0),
            "strafed off the head"
        );
    }

    /// By a ladder's head a body already moving at a drop brakes, the keys
    /// against its velocity, and one drifting at it takes no strafe: let go
    /// at the lip, a run slid off mp_ship's deck short of the ledge.
    #[test]
    fn by_a_ladders_head_a_body_moving_at_the_drop_brakes() {
        let keys = |velocity: [f32; 3], brink: &[usize]| {
            let (mut bot, mut v) = engaged(9);
            v.velocity = velocity;
            v.speed = velocity[0].hypot(velocity[1]);
            for &o in brink {
                v.brink[o] = true;
            }
            (0..200).map(|_| bot.think(&v)).collect::<Vec<_>>()
        };
        // Running east at the drop east: the keys pull back west.
        assert!(
            keys([150.0, 0.0, 0.0], &[0])
                .iter()
                .all(|c| c.forward < 0 && c.right.abs() < 40 && c.up <= 0),
            "never braked"
        );
        // The same run with the drop behind it: the footwork's strafe.
        assert!(
            keys([150.0, 0.0, 0.0], &[4]).iter().any(|c| c.right != 0),
            "braked off a drop behind"
        );
        // Drifting north at a drop north: no key north or across, only a
        // strafe south against the drift (`right` moves south at yaw 0).
        assert!(
            keys([0.0, 20.0, 0.0], &[2])
                .iter()
                .all(|c| c.forward == 0 && c.right >= 0),
            "stepped at the drop while drifting at it"
        );
        // Held or braked at the brink, the fight is still no stall.
        let (mut bot, mut v) = engaged(9);
        v.waypoint = Some([30.0, 30.0, 64.0]);
        v.velocity = [150.0, 0.0, 0.0];
        v.brink[0] = true;
        for _ in 0..200 {
            bot.think(&v);
            assert!(!bot.take_stuck(), "a brake at the brink read as stuck");
        }
        assert!(bot.keys_off());
    }

    /// Keys against a drift toward the drop are kept; keys across it are
    /// not.
    #[test]
    fn by_a_ladders_head_keys_against_a_drift_at_the_drop_stand() {
        let mut v = crate::bots::tests::view();
        v.brink[2] = true;
        v.velocity = [0.0, 20.0, 0.0];
        // Facing north: `forward` -127 backs south, `right` 127 steps east.
        let keyed = |forward: i8, right: i8| {
            let mut cmd = UserCmd {
                forward,
                right,
                ..UserCmd::default()
            };
            keep_off_brink(&v, 90.0, &mut cmd);
            (cmd.forward, cmd.right)
        };
        assert_eq!(keyed(-127, 0), (-127, 0), "backing off the drop");
        assert_eq!(keyed(0, 127), (0, 0), "stepping across the drift");
        assert_eq!(keyed(127, 0), (0, 0), "stepping at the drop");
    }

    /// The brink holds whatever set the keys, not the footwork alone: a
    /// give way's step east, toward a drop east, stands still. On mp_ship's
    /// deck by the ladder heads a duck's, a frag dodge's and a retreat's
    /// keys walked bots off into the shaft.
    #[test]
    fn by_a_ladders_head_no_key_source_steps_at_the_drop() {
        let keys = |brink: bool| {
            let (mut bot, mut v) = engaged(9);
            v.give_way = Some([v.origin[0] + 200.0, v.origin[1], v.origin[2]]);
            v.brink[0] = brink;
            (0..50).map(|_| bot.think(&v)).collect::<Vec<_>>()
        };
        assert!(keys(false).iter().any(|c| c.forward > 0), "never gave way");
        assert!(
            keys(true).iter().all(|c| c.forward <= 0),
            "gave way off the head"
        );
    }

    /// A body faster than its keys ask for, or running on past a turn,
    /// brakes where it coasts at a drop, whatever way its view is turned; one
    /// at a run on its keys, a slow one and one with floor ahead keep theirs.
    #[test]
    fn a_body_coasting_at_a_drop_brakes() {
        let drop = |_: [f32; 2], _: f32| false;
        let east = [190.0, 0.0];
        let back = Some((-127, 0));
        assert_eq!(brake_at_drop(0.0, (0, 0), east, SPEED_RUN, drop), back);
        assert_eq!(
            brake_at_drop(0.0, (24, 0), east, SPEED_RUN, drop),
            back,
            "a stop"
        );
        assert_eq!(
            brake_at_drop(0.0, (0, 127), east, SPEED_RUN, drop),
            back,
            "a turn"
        );
        let left = Some((0, -127));
        assert_eq!(
            brake_at_drop(90.0, (0, 0), east, SPEED_RUN, drop),
            left,
            "looking north"
        );
        assert_eq!(brake_at_drop(0.0, (127, 0), east, SPEED_RUN, drop), None);
        assert_eq!(brake_at_drop(0.0, (127, 100), east, SPEED_RUN, drop), None);
        // A United Offensive sprint is its keys' own pace.
        let sprint = SPEED_RUN * vcod_common::pmove::SCALE_SPRINT;
        assert_eq!(
            brake_at_drop(0.0, (127, 0), [sprint, 0.0], sprint, drop),
            None
        );
        assert_eq!(
            brake_at_drop(0.0, (0, 0), [30.0, 0.0], SPEED_RUN, drop),
            None
        );
        assert_eq!(
            brake_at_drop(0.0, (0, 0), [0.0, 0.0], SPEED_RUN, drop),
            None
        );
        let mut felt = None;
        let floor = |dir: [f32; 2], look: f32| {
            felt = Some((dir, look));
            true
        };
        assert_eq!(
            brake_at_drop(0.0, (0, 0), [0.0, -190.0], SPEED_RUN, floor),
            None
        );
        let (dir, look) = felt.expect("it looked");
        assert_eq!(dir, [0.0, -1.0]);
        assert!((20.0..40.0).contains(&look), "{look}");
    }

    /// Footwork keys that would step off a drop turn rather than stop: a
    /// strafe at the drop flips and keeps the flip for its spell, a
    /// diagonal gives way to the close-in alone, the close-in to a strafe
    /// (halved on the sights), a drift at a drop brakes, and only a drop
    /// every way stands the body. A clear heading costs one probe; the
    /// walk's keys are never felt.
    #[test]
    fn footwork_turns_off_a_drop_rather_than_standing() {
        // At yaw 0, `right` 127 steps south and -127 north.
        let east = |[x, _]: [f32; 2]| x < 0.5;
        let north = |[_, y]: [f32; 2]| y < 0.5;
        assert_eq!(turn_off_drop(0.0, (127, 0), 127, [0.0; 2], east), (0, 127));
        assert_eq!(
            turn_off_drop(0.0, (127, -127), 127, [0.0; 2], east),
            (0, -127)
        );
        assert_eq!(
            turn_off_drop(0.0, (0, -127), 127, [0.0; 2], north),
            (0, 127)
        );
        assert_eq!(
            turn_off_drop(0.0, (0, 127), 127, [0.0; 2], |_| false),
            (0, 0)
        );
        // A plank east-west: both diagonals drop, the close-in alone not.
        let plank = |[_, y]: [f32; 2]| y.abs() < 0.3;
        assert_eq!(
            turn_off_drop(0.0, (127, 127), 127, [0.0; 2], plank),
            (127, 0)
        );
        // Drifting east at the drop while the keys strafe south: a brake.
        let drift = [100.0, 0.0];
        assert_eq!(turn_off_drop(0.0, (0, 127), 127, drift, east), (-127, 0));
        assert_eq!(turn_off_drop(0.0, (0, 127), 127, drift, north), (0, 127));
        let mut felt = 0;
        let clear = |_| {
            felt += 1;
            true
        };
        assert_eq!(turn_off_drop(0.0, (127, 0), 127, [0.0; 2], clear), (127, 0));
        assert_eq!(felt, 1);

        // Past the gun's range at an enemy east, a drop east: the body
        // strafes along the lip, never closing in, never standing.
        let (mut bot, mut v) = engaged(9);
        v.enemy.as_mut().unwrap().origin = [1200.0, 0.0, 64.0];
        let (mut moved, mut flips) = (0, 0);
        for _ in 0..200 {
            let cmd = bot.think(&v);
            let Some(yaw) = bot.footwork_yaw() else {
                continue;
            };
            let side = bot.footwork_strafe();
            let sights = cmd.buttons & BUTTON_ADS != 0;
            assert_eq!(side.abs(), if sights { 63 } else { 127 });
            let keys = turn_off_drop(yaw, (cmd.forward, cmd.right), side, [0.0; 2], east);
            bot.footwork_turned(keys.1);
            assert!(keys.0 <= 0, "closed in at the drop");
            assert_ne!(keys, (0, 0), "stood at the drop");
            moved += 1;
            flips += usize::from(keys.1 != cmd.right && cmd.right != 0);
        }
        assert!(moved > 100, "moved on {moved} ticks");
        // A spell turned off the drop stays turned: one flip a spell at most.
        assert!(flips < moved / 8, "{flips} flips over {moved} ticks");

        // No enemy, a waypoint ahead: the walk's keys are not felt.
        let (mut bot, mut v) = engaged(9);
        v.enemy = None;
        v.waypoint = Some([300.0, 0.0, 64.0]);
        let cmd = bot.think(&v);
        assert!(cmd.forward > 0, "never walked");
        assert_eq!(bot.footwork_yaw(), None);
    }

    #[test]
    fn sights_go_up_at_range_and_hold_fire_until_they_are() {
        let (mut bot, mut v) = engaged(11);
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [900.0, 0.0, 124.0],
            eye: [900.0, 0.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        for _ in 0..40 {
            let cmd = bot.think(&v);
            assert!(cmd.buttons & BUTTON_ADS != 0, "no sights at 900 units");
            assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "fired from the hip");
            assert!(cmd.right.abs() <= 64, "ran while sighted: {}", cmd.right);
        }
        v.ads_frac = 1.0;
        assert!((0..40).any(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0));
    }

    /// The eye easing up out of a crouch: a round fired now leaves above
    /// the eye the aim was taken from, so the trigger waits for it.
    #[test]
    fn the_trigger_waits_for_the_eye_to_settle() {
        let (mut bot, mut v) = engaged(11);
        v.eye_settled = false;
        for tick in 0..40 {
            assert_eq!(
                bot.think(&v).buttons & BUTTON_ATTACK,
                0,
                "fired on tick {tick}"
            );
        }
        v.eye_settled = true;
        assert!((0..40).any(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0));
    }

    #[test]
    fn an_engaging_bot_strafes() {
        let (mut bot, v) = engaged(13);
        let rights: Vec<i8> = (0..200).map(|_| bot.think(&v).right).collect();
        assert!(
            rights.contains(&127) && rights.contains(&-127),
            "{rights:?}"
        );
    }

    #[test]
    fn a_dry_primary_draws_the_pistol_against_a_close_enemy() {
        let (mut bot, mut v) = engaged(21);
        v.pistol = Some(2);
        v.weapons_held |= 1 << 2;
        v.loaded |= 1 << 2;
        v.clip = 0;
        bot.fire_cooldown = 20;
        let cmd = bot.think(&v);
        assert_eq!(cmd.weapon, 2, "kept the dry rifle up");
        assert_eq!(cmd.wbuttons & WBUTTON_RELOAD, 0, "reloaded instead");
        // The byte rides every cmd until `ps.weapon` reads it.
        assert_eq!(bot.think(&v).weapon, 2);
        v.weapon = 2;
        v.clip = 7;
        let cmd = bot.think(&v);
        assert_eq!(cmd.weapon, 2);
        assert_ne!(
            cmd.buttons & BUTTON_ATTACK,
            0,
            "the rifle's bolt held the pistol"
        );
        // Nobody in sight for a while: the rifle goes back up.
        v.enemy = None;
        let back = (0..HOLSTER_TICKS + 1).any(|_| bot.think(&v).weapon == 10);
        assert!(back, "the pistol stayed out");
    }

    /// A reload quicker than the draw (a Garand's 1.6 s against a slow
    /// putaway) keeps the primary up even point blank.
    #[test]
    fn a_quick_reload_beats_a_slow_draw() {
        let (mut bot, mut v) = engaged(21);
        v.pistol = Some(2);
        v.weapons_held |= 1 << 2;
        v.loaded |= 1 << 2;
        v.clip = 0;
        (v.reload_ms, v.draw_ms) = (700, 750);
        let cmd = bot.think(&v);
        assert_eq!(cmd.weapon, 10);
        assert!(cmd.wbuttons & WBUTTON_RELOAD != 0);
    }

    /// A primary with nothing left goes away for the pistol with nobody in
    /// sight, presses no reload, and is not drawn again while it stays
    /// empty; a spent pistol hands back to a primary that has rounds.
    #[test]
    fn an_empty_primary_is_swapped_and_not_redrawn() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.pistol = Some(2);
        v.weapons_held |= 1 << 2;
        (v.clip, v.loaded) = (0, 1 << 2);
        let cmd = bot.think(&v);
        assert_eq!(cmd.weapon, 2);
        assert_eq!(cmd.wbuttons & WBUTTON_RELOAD, 0, "reloaded an empty gun");
        (v.weapon, v.clip) = (2, 7);
        for _ in 0..HOLSTER_TICKS * 2 {
            assert_eq!(bot.think(&v).weapon, 2, "the empty primary came back");
        }
        // A pickup refills the primary: the calm spell hands it back.
        v.loaded |= 1 << 10;
        assert_eq!(bot.think(&v).weapon, 10);
        // The pistol runs out mid-fight with the primary loaded: back at
        // once.
        let (mut bot, mut v) = engaged(21);
        v.pistol = Some(2);
        v.weapons_held |= 1 << 2;
        v.loaded |= 1 << 2;
        v.clip = 0;
        assert_eq!(bot.think(&v).weapon, 2);
        (v.weapon, v.clip, v.loaded) = (2, 0, 1 << 10);
        assert_eq!(bot.think(&v).weapon, 10, "kept the spent pistol up");
    }

    #[test]
    fn a_dry_primary_at_range_reloads_instead() {
        let (mut bot, mut v) = engaged(21);
        v.pistol = Some(2);
        v.clip = 0;
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [900.0, 0.0, 124.0],
            eye: [900.0, 0.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        let cmd = bot.think(&v);
        assert_eq!(cmd.weapon, 10);
        assert!(cmd.wbuttons & WBUTTON_RELOAD != 0);
    }

    #[test]
    fn a_scope_stays_down_at_point_blank() {
        let (mut bot, mut v) = engaged(23);
        v.sniper = true;
        for _ in 0..20 {
            assert_eq!(bot.think(&v).buttons & BUTTON_ADS, 0, "scoped at 100");
        }
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [900.0, 0.0, 124.0],
            eye: [900.0, 0.0, 124.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        assert!(bot.think(&v).buttons & BUTTON_ADS != 0, "no scope at 900");
    }

    #[test]
    fn an_empty_clip_is_reloaded() {
        let mut bot = Bot::new("allies", true, 1);
        let mut v = view();
        v.clip = 0;
        let cmd = bot.think(&v);
        assert!(cmd.wbuttons & WBUTTON_RELOAD != 0, "a dry clip reloads");
    }

    /// A clip under half reloads once no enemy has been in sight for
    /// [`QUIET_RELOAD_TICKS`]; half or more, or in a fight, it does not.
    #[test]
    fn a_bot_reloads_a_short_clip_between_fights() {
        let mut v = view();
        v.grenade = None;
        v.survive.clip_size = 8;
        v.clip = 3;
        let mut bot = Bot::new("allies", true, 1);
        let reloads = |bot: &mut Bot, v: &BotView| {
            (0..QUIET_RELOAD_TICKS + 1).any(|_| bot.think(v).wbuttons & WBUTTON_RELOAD != 0)
        };
        assert!(reloads(&mut bot, &v), "a short clip reloads");
        v.clip = 4;
        assert!(
            !reloads(&mut Bot::new("allies", true, 1), &v),
            "half a clip reloaded"
        );
        v.clip = 3;
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [2000.0, 0.0, 40.0],
            eye: [2000.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        assert!(
            !reloads(&mut Bot::new("allies", true, 1), &v),
            "reloaded mid-fight"
        );
    }

    /// A short clip reloaded with an enemy in sight, over many bots at
    /// `level`.
    fn open_reloads(level: u8) -> usize {
        let mut v = view();
        v.grenade = None;
        v.survive.clip_size = 8;
        v.clip = 3;
        v.enemy = Some(EnemyView {
            slot: 3,
            origin: [2000.0, 0.0, 40.0],
            eye: [2000.0, 0.0, 40.0],
            velocity: [0.0; 3],
            slow: 0,
            beside: 0,
        });
        (0..200)
            .filter(|&seed| {
                let mut bot = Bot::new("allies", true, seed);
                bot.skill = Skill::level(level);
                (0..QUIET_RELOAD_TICKS).any(|_| bot.think(&v).wbuttons & WBUTTON_RELOAD != 0)
            })
            .count()
    }

    #[test]
    fn a_level_one_bot_never_reloads_in_the_open() {
        assert_eq!(open_reloads(1), 0);
    }

    #[test]
    fn a_level_zero_bot_sometimes_reloads_in_the_open() {
        let n = open_reloads(0);
        assert!((70..=130).contains(&n), "{n} of 200 at a chance of 0.5");
    }

    /// An enemy no round goes at (an LMG that will not deploy, here) is
    /// given up on after [`FUTILE_TICKS`] for [`IGNORE_TICKS`]; one being
    /// shot at is not.
    #[test]
    fn an_enemy_no_round_goes_at_is_given_up_on() {
        let (mut bot, mut v) = engaged(21);
        let fired = (0..FUTILE_TICKS).any(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0);
        assert!(fired && !bot.ignores(3), "a rifle fires");

        let (mut bot, mut v2) = engaged(21);
        v2.lmg = true;
        v2.automatic = true;
        for _ in 0..FUTILE_TICKS - 1 {
            assert_eq!(bot.think(&v2).buttons & BUTTON_ATTACK, 0);
        }
        assert!(!bot.ignores(3));
        bot.think(&v2);
        assert!(bot.ignores(3), "nothing fired in {FUTILE_TICKS} ticks");
        v.enemy = None;
        for _ in 0..IGNORE_TICKS - 1 {
            bot.think(&v);
        }
        assert!(bot.ignores(3));
        bot.think(&v);
        assert!(!bot.ignores(3), "back in view after {IGNORE_TICKS} ticks");
    }

    /// A rocket launcher in hand fires at no enemy, near or far; the
    /// pistol comes out against one, the gun first when there is one.
    #[test]
    fn no_rocket_goes_at_an_enemy() {
        let (mut bot, mut v) = engaged(21);
        v.rocket = Some(10);
        v.pistol = Some(2);
        v.weapons_held |= 1 << 2;
        v.loaded |= 1 << 2;
        v.clip = 1;
        let cmd = bot.think(&v);
        assert_eq!(cmd.buttons & BUTTON_ATTACK, 0, "a rocket at 100 units");
        assert_eq!(cmd.weapon, 2, "the pistol comes out");

        let (mut bot, mut v) = engaged(21);
        v.rocket = Some(10);
        v.clip = 1;
        v.has_ads = false;
        v.enemy.as_mut().unwrap().origin = [900.0, 0.0, 124.0];
        let fired = (0..20).any(|_| bot.think(&v).buttons & BUTTON_ATTACK != 0);
        assert!(!fired, "a rocket at 900 units");

        v.gun = Some(4);
        v.weapons_held |= 1 << 4;
        v.loaded |= 1 << 4;
        assert_eq!(bot.think(&v).weapon, 4);
    }

    #[test]
    fn a_lead_runs_ahead_by_the_rounds_flight() {
        // A rocket at 2800 on a hull crossing at 200: about a second's
        // flight, a little over for the longer way to the led point.
        let p = vehicle::lead([0.0; 3], [2800.0, 0.0, 0.0], [0.0, 200.0, 50.0], 2800.0);
        assert!((p[1] - 200.5).abs() < 0.5, "{p:?}");
        assert_eq!(p[2], 0.0, "a rise or fall of the target is not led");
        // A bullet goes at the body.
        let at = [500.0, 0.0, 0.0];
        assert_eq!(vehicle::lead([0.0; 3], at, [0.0, 100.0, 0.0], 0.0), at);
    }
}
